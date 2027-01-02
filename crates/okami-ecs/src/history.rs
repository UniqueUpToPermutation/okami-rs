//! Components over time (docs/design/multiplayer.md §6): a [`World`] that
//! numbers its frames keeps what chosen component types were on the last few,
//! and can be looked at **between** the previous frame and the newest one
//! ([`Shown`]): how the renderer draws between a sim's ticks.

use std::{
    any::{Any, TypeId},
    borrow::Cow,
    collections::{HashMap, VecDeque},
    marker::PhantomData,
    sync::Arc,
};

use glam::{Mat3, Mat4, Quat, Vec3};
use okami_block::{Mark, Marked, Merge, MergeMode, PortType};

use crate::{
    Children, Component, Easing, Entity, Parent, SparseSet, Tags, Term, World, WorldTransform,
    delta::{DeltaInfo, DeltaKind},
    storage::AnyStorage,
};

/// What `T` was on past frames, for one component type: an entry per change,
/// not per frame. A value holds from the frame it was written on until the
/// next entry's, so a frame without an entry has the latest before it.
pub(crate) struct History<T> {
    /// How many frames back can be asked for.
    keep: u64,
    clone: fn(&T) -> T,
    /// The frame each entity's `T` last changed on (being taken away counts).
    /// None: before the history began.
    written: SparseSet<u64>,
    /// What it was before that, oldest first: from which frame, and the value
    /// (`None`: it had none).
    past: HashMap<Entity, Vec<(u64, Option<T>)>>,
    /// The entities written on this frame, each once.
    now: Vec<Entity>,
    /// Those of earlier frames, still within `keep`: what to trim, and when.
    earlier: VecDeque<(u64, Vec<Entity>)>,
}

impl<T: Component> History<T> {
    /// `entity`'s `T` changes on `frame`; it was `old`. Only what it was as
    /// the frame began counts, not what it was in the middle of it.
    fn record(&mut self, entity: Entity, frame: u64, old: impl FnOnce(fn(&T) -> T) -> Option<T>) {
        let written = self.written.get(entity).copied();
        if written == Some(frame) {
            return;
        }
        let old = old(self.clone);
        if written.is_some() || old.is_some() {
            self.past.entry(entity).or_default().push((written.unwrap_or(0), old));
        }
        self.written.insert(entity, frame);
        self.now.push(entity);
    }

    /// Forget what no frame from `oldest` on can ask for.
    fn trim(&mut self, entity: Entity, oldest: u64, there: bool) {
        let Some(&written) = self.written.get(entity) else { return };
        if let Some(past) = self.past.get_mut(&entity) {
            // An entry holds until the next one's frame.
            let until = |i: usize| past.get(i + 1).map_or(written, |&(from, _)| from);
            let gone = (0..past.len()).take_while(|&i| until(i) <= oldest).count();
            past.drain(..gone);
            if past.is_empty() {
                self.past.remove(&entity);
            }
        }
        if !there && written <= oldest {
            self.written.remove(entity);
        }
    }
}

pub(crate) trait AnyHistory: Send + Sync {
    /// The entities written on this frame.
    fn now(&self) -> &[Entity];
    /// The world goes on from `from` to `to`.
    fn advance(&mut self, from: u64, to: u64, storage: Option<&dyn AnyStorage>);
    /// Forget everything.
    fn clear(&mut self);
    /// `entity` is despawned on `frame`: what it had is kept.
    fn despawn(&mut self, entity: Entity, frame: u64, storage: &dyn AnyStorage);
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Component> AnyHistory for History<T> {
    fn now(&self) -> &[Entity] {
        &self.now
    }

    fn advance(&mut self, from: u64, to: u64, storage: Option<&dyn AnyStorage>) {
        if !self.now.is_empty() {
            self.earlier.push_back((from, std::mem::take(&mut self.now)));
        }
        let oldest = to.saturating_sub(self.keep);
        while self.earlier.front().is_some_and(|&(frame, _)| frame <= oldest) {
            let Some((_, entities)) = self.earlier.pop_front() else { break };
            for entity in entities {
                self.trim(entity, oldest, storage.is_some_and(|s| s.contains_entity(entity)));
            }
        }
    }

    fn clear(&mut self) {
        self.written = SparseSet::default();
        self.past.clear();
        self.now.clear();
        self.earlier.clear();
    }

    fn despawn(&mut self, entity: Entity, frame: u64, storage: &dyn AnyStorage) {
        let had = storage.as_any().downcast_ref::<SparseSet<T>>().and_then(|s| s.get(entity));
        if let Some(value) = had {
            self.record(entity, frame, |clone| Some(clone(value)));
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl World {
    /// Keep what `T` was on the last `frames` frames (at least one), for
    /// [`get_at`](Self::get_at): from now on, while the world's frames are
    /// numbered ([`set_frame`](Self::set_frame)); it costs next to nothing
    /// until they are. Kept already: keeps the longer of the two.
    ///
    /// Not for what the world keeps itself ([`Parent`], [`Children`],
    /// [`Tags`]): `false`.
    pub fn keep_history<T: Component + Clone>(&mut self, frames: u64) -> bool {
        let ty = TypeId::of::<T>();
        if [TypeId::of::<Parent>(), TypeId::of::<Children>(), TypeId::of::<Tags>()].contains(&ty) {
            return false;
        }
        let keep = frames.max(1);
        if let Some(history) = self.history_mut::<T>() {
            history.keep = history.keep.max(keep);
            return true;
        }
        let history = History::<T> {
            keep,
            clone: T::clone,
            written: SparseSet::default(),
            past: HashMap::new(),
            now: Vec::new(),
            earlier: VecDeque::new(),
        };
        self.histories.insert(ty, Box::new(history));
        true
    }

    fn history<T: Component>(&self) -> Option<&History<T>> {
        self.histories.get(&TypeId::of::<T>())?.as_any().downcast_ref()
    }

    fn history_mut<T: Component>(&mut self) -> Option<&mut History<T>> {
        self.histories.get_mut(&TypeId::of::<T>())?.as_any_mut().downcast_mut()
    }

    /// How to clone a `T`, if its history is kept.
    pub(crate) fn cloner<T: Component>(&self) -> Option<fn(&T) -> T> {
        Some(self.history::<T>()?.clone)
    }

    /// `entity`'s `T` changes now; `old` gives what it was, with a way to clone.
    pub(crate) fn remember<T: Component>(&mut self, entity: Entity, old: impl FnOnce(fn(&T) -> T) -> Option<T>) {
        let Some(frame) = self.frame else { return };
        if let Some(history) = self.history_mut::<T>() {
            history.record(entity, frame, old);
        }
    }

    /// The frame its changes are made on (`None`: not numbered). A delta
    /// carries it ([`DatabaseDelta::frame`](crate::DatabaseDelta::frame)), so
    /// a world mirroring this one has the same frames.
    pub fn frame(&self) -> Option<u64> {
        self.frame
    }

    /// The changes from now on are `frame`'s: the sim's step, say. Frames go
    /// up; going back (another sim's) forgets the histories.
    pub fn set_frame(&mut self, frame: u64) {
        self.note_frame(frame);
        let before = self.frame.replace(frame);
        let Some(before) = before.filter(|&b| b != frame) else { return };
        // What was shown on its way there has arrived.
        self.touch_shown();
        for (ty, history) in &mut self.histories {
            if frame < before {
                history.clear();
            } else {
                history.advance(before, frame, self.storages.get(ty).map(|s| &**s));
            }
        }
    }

    /// Its changes aren't on any frame from now on (steps as long as they
    /// take, that nobody goes back to). Forgets the histories.
    pub fn stop_frames(&mut self) {
        (self.newest, self.again) = (None, false);
        if self.frame.take().is_some() {
            self.touch_shown();
            self.histories.values_mut().for_each(|history| history.clear());
        }
    }

    /// `entity`'s `T` as of `frame`: the latest written on it or before.
    /// `None`: it had none then. Without a history ([`keep_history`](Self::keep_history))
    /// or further back than it goes: the oldest known.
    pub fn get_at<T: Component>(&self, entity: Entity, frame: u64) -> Option<&T> {
        let past = || {
            let history = self.history::<T>()?;
            let written = *history.written.get(entity)?;
            (written > frame).then(|| history.past.get(&entity).map_or(&[][..], Vec::as_slice))
        };
        match past() {
            None => self.get::<T>(entity),
            Some(past) => past.iter().rev().find(|&&(from, _)| from <= frame)?.1.as_ref(),
        }
    }

    /// The frame `entity`'s `T` last changed on, so how old it is (being
    /// taken away counts). `None`: not since the history began.
    pub fn written<T: Component>(&self, entity: Entity) -> Option<u64> {
        self.history::<T>()?.written.get(entity).copied()
    }

    /// Look at the world between the previous frame (0) and the newest (1):
    /// what [`Shown`] and [`shown`](Self::shown) read from now on.
    pub fn show_between(&mut self, by: f32) {
        let by = Some(by.clamp(0.0, 1.0));
        if self.between != by {
            self.between = by;
            self.touch_shown();
        }
    }

    /// What's written on this frame looks different: it moves on its way
    /// there, though nobody writes it.
    fn touch_shown(&mut self) {
        for (ty, history) in &self.histories {
            let Some(track) = self.tracks.iter_mut().find(|t| t.component == *ty && !t.fresh) else { continue };
            let storage = self.storages.get(ty);
            let there = |e: &&Entity| storage.is_some_and(|s| s.contains_entity(**e));
            track.log.extend(history.now().iter().filter(there).map(|&e| (e, true)));
        }
    }

    /// `entity`'s `T` as the world is looked at ([`show_between`](Self::show_between)):
    /// blended from the previous frame's to the newest's, if it was written on
    /// the newest. As it is: without a history, if it's new, and if the
    /// entity (or one above it) [`Jump`]ed there.
    ///
    /// A `WorldTransform` the host put right lately is still on its way there ([`ease`](Self::ease)).
    pub fn shown<T: Component + Blend>(&self, entity: Entity) -> Option<Cow<'_, T>> {
        let newest = self.get::<T>(entity)?;
        let blended = || {
            let (frame, by) = (self.frame?, self.between.filter(|&by| by < 1.0)?);
            if self.written::<T>(entity) != Some(frame) || self.jumped(entity, frame) {
                return None;
            }
            Some(T::blend(self.get_at::<T>(entity, frame.checked_sub(1)?)?, newest, by))
        };
        let shown = blended().map_or(Cow::Borrowed(newest), Cow::Owned);
        let eased = self.eased.get(&entity).and_then(|correction| shown.corrected(correction));
        Some(eased.map_or(shown, Cow::Owned))
    }

    /// What `entity`'s `WorldTransform` was before `frame`, the newest, turned out to be otherwise by
    /// `correction`. `false`: it isn't drawn on its way from there.
    pub(crate) fn corrected_past(&mut self, entity: Entity, frame: u64, correction: crate::Correction) -> bool {
        let Some(history) = self.history_mut::<WorldTransform>() else { return false };
        if history.written.get(entity) != Some(&frame) {
            return false;
        }
        let Some((_, Some(was))) = history.past.get_mut(&entity).and_then(|past| past.last_mut()) else { return false };
        *was = correction.undone(was);
        true
    }

    /// Whether `entity` or one above it [`Jump`]ed on `frame`, the newest.
    pub(crate) fn jumped(&self, entity: Entity, frame: u64) -> bool {
        let Some(jumps) = self.history::<Jump>().filter(|h| !h.now.is_empty()) else { return false };
        let mut at = Some(entity);
        while let Some(e) = at {
            if jumps.written.get(e) == Some(&frame) {
                return true;
            }
            at = self.get::<Parent>(e).map(|p| p.get());
        }
        false
    }
}

/// Says that an entity was **put** where it is, not moved there (a respawn, a
/// door to elsewhere): with a fixed tick, it and what's under it aren't drawn
/// on their way. Set it (to the step's index, say: being written is what
/// counts) in the step that does it. `BodyCommands::teleport` does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Jump(pub u64);

impl Component for Jump {}

/// A component that can be shown between two of its values.
pub trait Blend: Clone {
    /// `by` of the way (0 to 1) from `from` to `to`.
    fn blend(from: &Self, to: &Self, by: f32) -> Self;

    /// It, drawn `correction` from where it is. `None`: as it is (all but a place).
    fn corrected(&self, _correction: &crate::Correction) -> Option<Self> {
        None
    }
}

impl Blend for WorldTransform {
    /// Position in a straight line, rotation the shorter way round, scale
    /// evenly. A mirrored one (a sprite turned to face the other way) turns
    /// at once: on its way it would be squashed flat.
    fn blend(from: &Self, to: &Self, by: f32) -> Self {
        let (a, b) = (from.0, to.0);
        let position = a.w_axis.truncate().lerp(b.w_axis.truncate(), by);
        let (m, n) = (Mat3::from_mat4(a), Mat3::from_mat4(b));
        let turned = if m == n || m.determinant() * n.determinant() < 0.0 { n } else { blend_linear(m, n, by) };
        let mut world = Mat4::from_mat3(turned);
        world.w_axis = position.extend(1.0);
        Self(world)
    }

    fn corrected(&self, correction: &crate::Correction) -> Option<Self> {
        Some(correction.drawn(self))
    }
}

/// A rotation and scale between two. Those that are more than that (sheared, by
/// a stretched parent) or less (flat) are blended as they are.
fn blend_linear(from: Mat3, to: Mat3, by: f32) -> Mat3 {
    let parts = |m: Mat3| -> Option<(Vec3, Quat)> {
        let (scale, rotation, _) = Mat4::from_mat3(m).to_scale_rotation_translation();
        let again = Mat3::from_quat(rotation) * Mat3::from_diagonal(scale);
        let size = scale.abs().max_element();
        (rotation.is_finite() && scale.is_finite() && again.abs_diff_eq(m, 1e-4 * size)).then_some((scale, rotation))
    };
    match (parts(from), parts(to)) {
        (Some((s, r)), Some((t, q))) => Mat3::from_quat(r.slerp(q, by)) * Mat3::from_diagonal(s.lerp(t, by)),
        _ => from * (1.0 - by) + to * by,
    }
}

/// In a query: a `T` as the world is looked at, between two frames
/// ([`World::shown`]), instead of the newest. `Option<Shown<T>>` too.
///
/// ```ignore
/// #[input]
/// meshes: In<Query<(MeshDraw, Option<Shown<WorldTransform>>)>>,
/// ```
///
/// A [`Changed<T>`](crate::Changed) lists what's shown differently, too.
pub struct Shown<T>(PhantomData<fn() -> T>);

impl<T: Component + Blend> Term for Shown<T> {
    type Item<'w> = Cow<'w, T>;
    fn fetch(world: &World, entity: Entity) -> Option<Cow<'_, T>> {
        world.shown::<T>(entity)
    }
    fn matches(world: &World, entity: Entity) -> bool {
        world.get::<T>(entity).is_some()
    }
    fn candidates(world: &World) -> Option<&[Entity]> {
        Some(world.storage::<T>().map_or(&[], |s| s.entities()))
    }
    fn shape(world: &World) -> u64 {
        world.shape_of::<T>()
    }
}

impl<T: Component + Blend> Term for Option<Shown<T>> {
    type Item<'w> = Option<Cow<'w, T>>;
    fn fetch(world: &World, entity: Entity) -> Option<Option<Cow<'_, T>>> {
        Some(world.shown::<T>(entity))
    }
    fn matches(_world: &World, _entity: Entity) -> bool {
        true
    }
    fn shape(_world: &World) -> u64 {
        0
    }
}

/// When the world is, said by a Begin block (`#[output] time: Out<WorldTime>`,
/// left unlinked): database load applies it, after the step's deltas and
/// before the queries.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WorldTime {
    /// The frame this step's changes are ([`World::set_frame`]).
    pub frame: Option<u64>,
    /// How far from the previous frame to the newest it's looked at
    /// ([`World::show_between`]).
    pub between: Option<f32>,
    /// The frames aren't numbered (any more): [`World::stop_frames`].
    pub unnumbered: bool,
    /// What the host put right is eased, this many seconds after the last time ([`World::ease`]).
    pub eased: Option<(Easing, f32)>,
}

impl WorldTime {
    fn apply(&self, world: &mut World) {
        if self.unnumbered {
            world.stop_frames();
        }
        if let Some(frame) = self.frame {
            world.set_frame(frame);
        }
        if let Some(by) = self.between {
            world.show_between(by);
        }
        if let Some((easing, passed)) = self.eased {
            world.ease(easing, passed);
        }
    }
}

impl Merge for WorldTime {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        *self = Self::default();
    }
    fn merge(&mut self, other: &Self, _mode: MergeMode) {
        self.frame = other.frame.or(self.frame);
        self.between = other.between.or(self.between);
        self.unnumbered |= other.unnumbered;
        self.eased = other.eased.or(self.eased);
    }
    fn drain(&mut self, other: &mut Self) {
        self.merge(&std::mem::take(other), MergeMode::Drain);
    }
}

fn apply_time(value: &mut dyn Any, world: &mut World) {
    if let Some(time) = value.downcast_mut::<WorldTime>() {
        std::mem::take(time).apply(world);
    }
}

/// Goes the way deltas do, after them.
impl Marked for WorldTime {
    fn mark() -> Mark {
        let info = DeltaInfo {
            port: PortType::merging::<WorldTime>(),
            set: TypeId::of::<WorldTime>(),
            watch: |_| {},
            collect: |_, _| {},
            apply: apply_time,
            last: true,
        };
        Mark { kind: TypeId::of::<DeltaKind>(), info: Arc::new(info) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Changed, DatabaseDelta};

    #[derive(Debug, Clone, PartialEq)]
    struct At(f32);
    impl Component for At {}
    impl Blend for At {
        fn blend(from: &Self, to: &Self, by: f32) -> Self {
            Self(from.0 + (to.0 - from.0) * by)
        }
    }

    fn at(world: &World, e: Entity, frame: u64) -> Option<f32> {
        world.get_at::<At>(e, frame).map(|a| a.0)
    }

    #[test]
    fn a_frame_has_the_latest_value_written_by_then() {
        let mut world = World::new();
        world.keep_history::<At>(10);
        world.set_frame(1);
        let e = world.spawn();
        world.set_frame(2);
        world.insert(e, At(2.0));
        world.insert(e, At(2.5));
        world.set_frame(5);
        world.get_mut::<At>(e).unwrap().0 = 5.0;
        world.set_frame(7);
        world.remove::<At>(e);
        world.set_frame(8);
        world.insert(e, At(8.0));
        let values: Vec<_> = (1..=9).map(|f| at(&world, e, f)).collect();
        let (two, five) = (Some(2.5), Some(5.0));
        assert_eq!(values, [None, two, two, two, five, five, None, Some(8.0), Some(8.0)]);
        assert_eq!(world.written::<At>(e), Some(8));
        // Despawned, its past is still there.
        world.set_frame(9);
        world.despawn(e);
        assert_eq!((at(&world, e, 8), at(&world, e, 9)), (Some(8.0), None));
    }

    #[test]
    fn a_history_keeps_only_the_frames_asked_for() {
        let mut world = World::new();
        world.keep_history::<At>(2);
        let (e, gone) = (world.spawn(), world.spawn());
        world.set_frame(0);
        world.insert(gone, At(0.0));
        world.insert(e, At(0.0));
        for frame in 1..100 {
            world.set_frame(frame);
            world.insert(e, At(frame as f32));
            if frame == 3 {
                world.despawn(gone);
            }
            for back in 0..=frame.min(2) {
                assert_eq!(at(&world, e, frame - back), Some((frame - back) as f32));
            }
        }
        let history = world.history::<At>().unwrap();
        assert!(history.past[&e].len() <= 3 && history.earlier.len() <= 2, "it doesn't grow");
        assert!(!history.past.contains_key(&gone) && history.written.get(gone).is_none(), "what's gone is forgotten");
        // A still one costs nothing.
        for frame in 100..110 {
            world.set_frame(frame);
        }
        assert!(world.history::<At>().unwrap().past.is_empty());
        assert_eq!(at(&world, e, 108), Some(99.0));
    }

    #[test]
    fn unnumbered_worlds_keep_nothing() {
        let mut world = World::new();
        world.keep_history::<At>(2);
        let e = world.spawn();
        world.insert(e, At(1.0));
        world.insert(e, At(2.0));
        world.show_between(0.5);
        assert!(world.history::<At>().unwrap().past.is_empty());
        assert_eq!(world.shown::<At>(e).unwrap().0, 2.0);
    }

    /// A mirror fed deltas has the sender's frames, several joined in one too,
    /// and shows what's between the last two.
    #[test]
    fn a_mirror_is_shown_between_its_last_two_frames() {
        type Set = (Parent, At, Jump);
        let (mut sim, mut mirror) = (World::new(), World::new());
        mirror.keep_history::<At>(1);
        mirror.keep_history::<Jump>(1);
        let (moving, still, child) = (sim.spawn(), sim.spawn(), sim.spawn());
        sim.insert(child, Parent::new(moving));
        let mut changed = Changed::<At>::default();
        let mut joined = DatabaseDelta::<Set>::new();
        let mut delta = DatabaseDelta::<Set>::new();
        for frame in 0..=2 {
            sim.set_frame(frame);
            sim.insert(moving, At(frame as f32 * 10.0));
            sim.insert(child, At(frame as f32));
            if frame == 0 {
                sim.insert(still, At(7.0));
            }
            sim.collect(&mut delta);
            assert_eq!(delta.frame(), Some(frame));
            joined.append(&mut delta);
            assert!(delta.is_empty());
        }
        mirror.take_changes(&mut changed);
        mirror.apply_delta(&mut joined);
        assert!(joined.is_empty() && joined.frame().is_none());
        mirror.show_between(0.25);
        let shown = |world: &World, e| world.shown::<At>(e).unwrap().0;
        assert_eq!((shown(&mirror, moving), shown(&mirror, still)), (12.5, 7.0));
        assert_eq!(mirror.get_at::<At>(moving, 1), Some(&At(10.0)));
        mirror.take_changes(&mut changed);

        // Only looked at later: what moves is listed, nothing else.
        mirror.show_between(0.5);
        assert_eq!(shown(&mirror, moving), 15.0);
        mirror.take_changes(&mut changed);
        assert_eq!(changed.set().len(), 2);
        assert!(!changed.set().contains(&still));

        // The next frame, where it stands still: shown where it got to, and listed once more.
        sim.set_frame(3);
        sim.insert(still, At(8.0));
        sim.collect(&mut delta);
        mirror.apply_delta(&mut delta);
        mirror.show_between(0.0);
        assert_eq!((shown(&mirror, moving), shown(&mirror, still)), (20.0, 7.0));
        mirror.take_changes(&mut changed);
        assert!([moving, still].iter().all(|e| changed.set().contains(e)));

        // A jump: at once, what's under it too.
        sim.set_frame(4);
        sim.insert(moving, At(900.0));
        sim.insert(child, At(90.0));
        sim.insert(moving, Jump(4));
        sim.collect(&mut delta);
        mirror.apply_delta(&mut delta);
        mirror.show_between(0.5);
        assert_eq!((shown(&mirror, moving), shown(&mirror, child)), (900.0, 90.0));
        // And blended again after it.
        sim.set_frame(5);
        sim.insert(moving, At(910.0));
        sim.collect(&mut delta);
        mirror.apply_delta(&mut delta);
        assert_eq!(shown(&mirror, moving), 905.0);
    }

    #[test]
    fn transforms_blend_by_position_rotation_and_scale() {
        let world = |t: Vec3, angle: f32, s: Vec3| {
            WorldTransform(Mat4::from_scale_rotation_translation(s, Quat::from_rotation_z(angle), t))
        };
        let a = world(Vec3::ZERO, 0.0, Vec3::ONE);
        let half = WorldTransform::blend(&a, &world(Vec3::X * 2.0, 1.0, Vec3::splat(3.0)), 0.5);
        assert!(half.0.abs_diff_eq(world(Vec3::X, 0.5, Vec3::splat(2.0)).0, 1e-5));
        // Turned to face the other way: at once, moving on.
        let flipped = world(Vec3::X * 2.0, 0.0, Vec3::new(-1.0, 1.0, 1.0));
        let half = WorldTransform::blend(&a, &flipped, 0.5);
        assert!(half.0.abs_diff_eq(world(Vec3::X, 0.0, Vec3::new(-1.0, 1.0, 1.0)).0, 1e-5));
        // Sheared, or flat: never broken.
        let sheared = WorldTransform(Mat4::from_scale(Vec3::new(3.0, 1.0, 1.0)) * Mat4::from_rotation_z(0.7));
        for (from, to) in [(a, sheared), (world(Vec3::ZERO, 0.0, Vec3::ZERO), a)] {
            assert!(WorldTransform::blend(&from, &to, 0.5).0.is_finite());
            assert!(WorldTransform::blend(&from, &to, 1.0).0.abs_diff_eq(to.0, 1e-5));
        }
    }
}
