//! A scene's animations in a world (docs/design/timeline.md §3):
//! [`Animator`], the component an instance's animations live in, and
//! [`TrackControl`], how game blocks play them (and fire the scene's state
//! machines' triggers: docs/design/state-machines.md). The sim's `Animate`
//! block advances and applies them; the editor samples them at its
//! playhead, or as a machine's preview says.

use std::{any::TypeId, sync::Arc};

use bumpalo::{Bump, collections::Vec as BumpVec};
use okami_animation::{Clip, Interpolation, Key, Layer, Machine, MachinePlayer, Pose, Running, Sample, Track, Value, blend_rotations, blend_values};
use okami_block::{Block, InterfaceKind, Mark, Marked, Merge, MergeMode, Phase, PortType, Ports, Registrar, Unlinked};

use okami_asset::import::LoadContext;

use okami_asset::Transform;

use crate::{Component, DynamicValue, Entity, registry::MakeFn};

/// The animations of one instance of a scene, on an entity of their own (a
/// child of the instance's entity): their tracks, what those animate (the
/// instance's entities), each animated component's base (its table in the
/// file), and each animation's playback. Made by loading a scene that has
/// tracks or state machines.
#[derive(Clone)]
pub struct Animator {
    data: Arc<AnimatorData>,
    /// The entities the tracks animate (mapped to each instance's own).
    targets: Vec<Entity>,
    playback: Vec<Playback>,
    /// Where each state machine is.
    players: Vec<MachinePlayer>,
    /// The scene's top entity, if it's the one placing the scene.
    placed: Option<Placed>,
    /// Its values were written at least once.
    shown: bool,
}

/// A scene's top entity placed somewhere ([`PrefabInstance`](crate::PrefabInstance)): its
/// `Transform` is the placement's, and the scene's tracks of it move it from
/// there as they would from where the file has it.
#[derive(Clone, Copy)]
struct Placed {
    entity: Entity,
    /// What turns the file's `Transform` into the placement's.
    turn: glam::Quat,
    scale: glam::Vec3,
    /// Where the file has it, and where it's placed.
    from: glam::Vec3,
    to: glam::Vec3,
}

impl Placed {
    fn new(entity: Entity, file: &Transform, at: &Transform) -> Self {
        // A scale of 0 can't be undone: left alone.
        let undo = |s: f32| if s == 0.0 { 1.0 } else { 1.0 / s };
        Self {
            entity,
            turn: (at.rotation * file.rotation.inverse()).normalize(),
            scale: at.scale * glam::Vec3::new(undo(file.scale.x), undo(file.scale.y), undo(file.scale.z)),
            from: file.translation,
            to: at.translation,
        }
    }

    fn place(&self, t: &Transform) -> Transform {
        Transform {
            translation: self.to + self.turn * (self.scale * (t.translation - self.from)),
            rotation: (self.turn * t.rotation).normalize(),
            scale: self.scale * t.scale,
        }
    }
}

/// What every instance of a scene shares.
#[derive(Clone)]
pub(crate) struct AnimatorData {
    pub tracks: Vec<Track>,
    /// The animations, each with its tracks (indices into `tracks`).
    pub clips: Vec<Clip>,
    /// Each track's animation (an index into `clips`).
    pub clip_of: Vec<usize>,
    /// The scene's state machines, and whether each animation is one's
    /// (then only machines play it).
    pub machines: Vec<Machine>,
    pub owned: Vec<bool>,
    pub groups: Vec<Group>,
    /// Where the scene was loaded (its context, and its file): an animated
    /// component's table may name assets (`MeshDraw`'s `mesh`, a
    /// `#gen.out`), read as they were when the scene loaded.
    pub load: Option<(LoadContext, Option<String>)>,
}

impl AnimatorData {
    /// `group`'s component: its base with each `(field, value)` set, made
    /// where the scene was loaded.
    pub(crate) fn make<'a>(
        &self,
        group: &Group,
        samples: impl IntoIterator<Item = (Option<&'a str>, Sample)>,
    ) -> Result<Box<dyn DynamicValue>, String> {
        match &self.load {
            Some((cx, path)) => cx.reenter(path.as_deref(), || group.make_with(samples)),
            None => group.make_with(samples),
        }
    }
}

/// One animated component of one entity: its tracks, applied together.
#[derive(Clone)]
pub(crate) struct Group {
    /// Index into `targets`.
    pub target: usize,
    /// Its registered name (`Transform`).
    pub component: String,
    /// The component as the file has it (empty if the entity has none).
    pub base: toml::Table,
    /// `base` as the `Transform` it is, if it's one: most of what's animated,
    /// made without going by TOML ([`transform`](Self::transform)).
    pub placed_by_file: Option<Transform>,
    pub make: MakeFn,
    /// Indices into `tracks`, and the field each sets (`None`: a
    /// `Transform` track, the parts its keys have).
    pub tracks: Vec<(usize, Option<String>)>,
}

/// A component as its tracks make it: a `Transform` as it is (no allocation),
/// any other boxed.
pub enum Animated {
    Transform(Transform),
    Other(Box<dyn DynamicValue>),
}

impl Animated {
    pub fn boxed(self) -> Box<dyn DynamicValue> {
        match self {
            Self::Transform(transform) => Box::new(transform),
            Self::Other(value) => value,
        }
    }
}

/// Where an animation is and whether it moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playback {
    /// Seconds since it started (its tracks' values are theirs at this
    /// time, wrapped when it loops).
    pub time: f32,
    pub playing: bool,
    /// Seconds of animation per second (1: as keyed; negative: backwards).
    pub speed: f32,
}

/// Where an [`Animator`] is ([`Animator::place_in_time`]): each animation's time, whether it plays
/// and its speed; each machine's state, its time in it, and the transition under way (none or one:
/// TOML has no null).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PlaceInTime(Vec<(f32, bool, f32)>, Vec<MachinePlace>);

/// An [`Animator`] as others are told of it: where it is and, if it was made while playing
/// ([`Animator::through`]; none or one), all it is, since the others haven't got it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SentAnimator(pub PlaceInTime, pub Vec<MadeThrough>);

/// What [`Animator::through`] made: what it moves, its scale, and its poses (seconds, where, degrees; together, as numbers alone are sent shortest).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MadeThrough(pub Entity, pub [f32; 3], pub Vec<[f32; 7]>);

/// A machine's state, its time in it, the transition under way and its time.
type MachinePlace = (u32, f32, Vec<(u32, f32)>);

impl Component for Animator {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        for target in &mut self.targets {
            *target = map(*target);
        }
    }
}

impl std::fmt::Debug for Animator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.data.clips.iter().map(|c| c.animation.name.as_str()).collect();
        f.debug_struct("Animator")
            .field("animations", &names)
            .field("tracks", &self.data.tracks.len())
            .field("targets", &self.targets)
            .finish()
    }
}

impl Animator {
    pub(crate) fn new(data: AnimatorData, targets: Vec<Entity>) -> Self {
        let playback = (data.clips.iter().zip(&data.owned))
            .map(|(c, &owned)| Playback { time: 0.0, playing: c.animation.autoplay && !owned, speed: 1.0 })
            .collect();
        let players = data.machines.iter().map(MachinePlayer::new).collect();
        Self { data: Arc::new(data), targets, playback, players, placed: None, shown: false }
    }

    /// An animator made while the game runs, of one entity's `Transform`:
    /// through `poses` (seconds from now, where it is, how it's turned: in
    /// its parent's space, as its `Transform` is), straight from each to
    /// the next, its `scale` kept. It plays once, at once. `None` if there
    /// are no poses, their times don't increase from 0, or one isn't finite.
    pub fn through(target: Entity, poses: &[(f32, glam::Vec3, glam::Quat)], scale: glam::Vec3) -> Option<Self> {
        let pose = |&(time, at, turned): &(f32, glam::Vec3, glam::Quat)| {
            let [x, y, z] = okami_animation::degrees(turned);
            [time, at.x, at.y, at.z, x, y, z]
        };
        let poses = poses.iter().map(pose).collect();
        Self::made(&MadeThrough(target, scale.to_array(), poses))
    }

    /// [`through`](Self::through), its poses as they're kept.
    fn made(MadeThrough(target, scale, poses): &MadeThrough) -> Option<Self> {
        let target = *target;
        let finite = |v: &[f32]| v.iter().all(|x| x.is_finite());
        let good = finite(scale) && poses.iter().all(|pose| finite(pose));
        if poses.is_empty() || !good || poses[0][0] < 0.0 || poses.windows(2).any(|w| w[0][0] >= w[1][0]) {
            return None;
        }
        let keys: Vec<Key> = poses
            .iter()
            .enumerate()
            .map(|(i, &[time, x, y, z, a, b, c])| Key {
                time,
                value: None,
                translation: Some([x, y, z]),
                rotation_degrees: Some([a, b, c]),
                scale: if i == 0 { Value::vector(scale) } else { None },
                interpolation: Interpolation::Linear,
            })
            .collect();
        // A name no scene's animation has: a `play` or `stop` never finds it.
        let animation = okami_animation::Animation::new("");
        let track = Track { animation: String::new(), entity: String::new(), field: "Transform".into(), keys };
        let clips = vec![Clip { animation, tracks: vec![0], length: track.end() }];
        let make = crate::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner()).maker("Transform")?;
        let group = Group::new(0, "Transform".into(), toml::Table::new(), make, vec![(0, None)]);
        let data = AnimatorData {
            tracks: vec![track],
            clips,
            clip_of: vec![0],
            machines: Vec::new(),
            owned: vec![false],
            groups: vec![group],
            load: None,
        };
        let mut animator = Self::new(data, vec![target]);
        animator.playback[0].playing = true;
        Some(animator)
    }

    /// What another program playing the same scene needs to show the same ([`received`](Self::received)).
    /// `None`: it's of no scene file, nor made [`through`](Self::through) poses.
    pub(crate) fn sent(&self) -> Option<SentAnimator> {
        let made = match self.data.load {
            Some(_) => Vec::new(),
            None => {
                let ([track], [target]) = (&self.data.tracks[..], &self.targets[..]) else { return None };
                let scale = track.keys.first()?.scale.as_ref()?.as_slice();
                let pose = |k: &Key| {
                    let ([x, y, z], [a, b, c]) = (k.translation?, k.rotation_degrees?);
                    Some([k.time, x, y, z, a, b, c])
                };
                let poses = track.keys.iter().map(pose).collect::<Option<_>>()?;
                vec![MadeThrough(*target, scale.try_into().ok()?, poses)]
            }
        };
        Some(SentAnimator(self.place_in_time(), made))
    }

    /// The animator another program [sent](Self::sent), `here` being this program's own from
    /// the scene file (`None`: it hasn't one). `None`: there's no such one.
    pub(crate) fn received(SentAnimator(place, made): SentAnimator, here: Option<&Self>) -> Option<Self> {
        let mut animator = match made.first() {
            Some(made) => Self::made(made)?,
            None => here?.clone(),
        };
        animator.go_to(place).then_some(animator)
    }

    /// Each component its tracks make of an entity `of` lets through, and its registered name: as
    /// anybody would work it out from the animator alone (a rotation fading out isn't
    /// [kept near](Self::values_near) what's shown).
    pub(crate) fn makes<'a>(
        &'a self,
        of: impl Fn(Entity) -> bool + 'a,
    ) -> impl Iterator<Item = (Entity, &'a str, Box<dyn DynamicValue>)> + 'a {
        let layers = self.layers();
        let groups = self.data.groups.iter().filter_map(move |group| Some((group, *self.targets.get(group.target)?)));
        groups.filter(move |(_, target)| of(*target)).filter_map(move |(group, target)| {
            let value = self.value_of(group, target, &layers, None, &Bump::new()).ok()?;
            Some((target, group.component.as_str(), value.boxed()))
        })
    }

    /// Where it is: each animation's playback, each machine's state.
    fn place_in_time(&self) -> PlaceInTime {
        let machine = |p: &MachinePlayer| (p.state as u32, p.time, p.running.map(|r| (r.transition as u32, r.time)).into_iter().collect());
        PlaceInTime(
            self.playback.iter().map(|p| (p.time, p.playing, p.speed)).collect(),
            self.players.iter().map(machine).collect(),
        )
    }

    /// Be where another program's is (what comes may be anything). Whether there is such a place
    /// here: else nothing changes.
    fn go_to(&mut self, PlaceInTime(playback, players): PlaceInTime) -> bool {
        let mut times = playback.iter().flat_map(|&(time, _, speed)| [time, speed]);
        let mut in_states = players.iter().flat_map(|(_, time, running)| running.iter().map(|&(_, time)| time).chain([*time]));
        let there = times.all(f32::is_finite)
            && in_states.all(f32::is_finite)
            && playback.len() == self.playback.len()
            && players.len() == self.players.len()
            && self.data.machines.iter().zip(&players).all(|(machine, (state, _, running))| {
                let state_is = (*state as usize) < machine.states.len() || (*state == 0 && machine.states.is_empty());
                state_is && running.iter().all(|(transition, _)| (*transition as usize) < machine.transitions.len())
            });
        if there {
            self.playback = playback.into_iter().map(|(time, playing, speed)| Playback { time, playing, speed }).collect();
            let running = |r: Vec<(u32, f32)>| r.first().map(|&(transition, time)| Running { transition: transition as usize, time });
            let player = |(state, time, r)| MachinePlayer { state: state as usize, time, running: running(r) };
            self.players = players.into_iter().map(player).collect();
        }
        there
    }

    /// Whether every animation has played to its end (one that loops never
    /// does; state machines never do).
    pub fn finished(&self) -> bool {
        self.players.is_empty()
            && self.data.clips.iter().zip(&self.playback).all(|(c, p)| !c.animation.looping && p.time >= c.length)
    }

    /// `entity` is the scene's top one, standing at `at` where the file has
    /// it at `file`: its tracks move it from there.
    pub(crate) fn place(&mut self, entity: Entity, file: &Transform, at: &Transform) {
        self.placed = (file != at).then(|| Placed::new(entity, file, at));
    }

    /// The scene's state machines.
    pub fn machines(&self) -> &[Machine] {
        &self.data.machines
    }

    /// Where machine `i` is.
    pub fn player(&self, i: usize) -> Option<MachinePlayer> {
        self.players.get(i).copied()
    }

    /// Whether the machine called `machine` is in `state`, or on its way to
    /// it. `None`: there's no such machine.
    pub fn in_state(&self, machine: &str, state: &str) -> Option<bool> {
        let at = self.data.machines.iter().position(|m| m.name == machine)?;
        let machine = &self.data.machines[at];
        let heading = self.players.get(at)?.heading(machine);
        Some(machine.states.get(heading).is_some_and(|s| s.name == state))
    }

    /// Fire `trigger` in the machine called `machine`: whether a
    /// transition started.
    pub fn fire(&mut self, machine: &str, trigger: &str) -> bool {
        let Some(at) = self.data.machines.iter().position(|m| m.name == machine) else { return false };
        self.players[at].fire(&self.data.machines[at], trigger)
    }

    /// Whether anything moves: an animation playing, or a machine (each
    /// plays its state's animations).
    pub fn moving(&self) -> bool {
        !self.players.is_empty() || self.playback.iter().any(|p| p.playing)
    }

    /// Whether its values were written at least once ([`set_shown`](Self::set_shown)):
    /// a new one's are, even when nothing plays.
    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn set_shown(&mut self) {
        self.shown = true;
    }

    /// Animation `name`'s index (for a [`Layer`]).
    pub fn animation_index(&self, name: &str) -> Option<usize> {
        self.data.clips.iter().position(|c| c.animation.name == name)
    }

    /// What's shown now: every animation no machine has at its playback's
    /// time, and each machine's layers.
    pub fn layers(&self) -> Vec<Layer> {
        let mut layers = Vec::new();
        self.each_layer(|layer| layers.push(layer));
        layers
    }

    fn each_layer(&self, mut each: impl FnMut(Layer)) {
        let free = (0..self.data.clips.len()).filter(|&c| !self.data.owned[c]);
        free.for_each(|clip| each(Layer { clip, time: self.playback[clip].time, weight: 1.0 }));
        for (machine, player) in self.data.machines.iter().zip(&self.players) {
            player.each_layer(machine, &mut each);
        }
    }

    pub fn tracks(&self) -> &[Track] {
        &self.data.tracks
    }

    /// The animations, in the file's order (those only tracks name last).
    pub fn animations(&self) -> &[Clip] {
        &self.data.clips
    }

    /// Animation `i`'s playback.
    pub fn playback(&self, i: usize) -> Option<Playback> {
        self.playback.get(i).copied()
    }

    /// The entities the tracks animate.
    pub fn targets(&self) -> &[Entity] {
        &self.targets
    }

    /// Move every playing animation on by `dt` seconds (times its speed),
    /// and every machine.
    pub fn advance(&mut self, dt: f32) {
        for p in &mut self.playback {
            if p.playing {
                p.time += dt * p.speed;
            }
        }
        for (machine, player) in self.data.machines.iter().zip(&mut self.players) {
            player.advance(machine, dt);
        }
    }

    /// Do `action` to the animation called `animation`. Whether there is one.
    pub fn control(&mut self, animation: &str, action: TrackAction) -> bool {
        let Some(at) = self.data.clips.iter().position(|c| c.animation.name == animation) else { return false };
        let p = &mut self.playback[at];
        match action {
            TrackAction::Play => p.playing = true,
            TrackAction::Stop => p.playing = false,
            TrackAction::Seek(time) => p.time = time,
            TrackAction::Speed(speed) => p.speed = speed,
        }
        true
    }

    /// Each animated component as its tracks make it now: the target, and
    /// the value (or why it couldn't be made: a key the component refuses).
    pub fn values(&self) -> impl Iterator<Item = (Entity, Result<Box<dyn DynamicValue>, String>)> + '_ {
        self.values_of(self.layers())
    }

    /// [`values`](Self::values), each target's rotation kept near what
    /// `shown` says it is now (its `Transform`'s, last frame's): a
    /// rotation fading out while it turns doesn't jump
    /// ([`blend_rotations`]). Worked out in `scratch` ([`Io::scratch`](okami_block::Io::scratch)):
    /// this is what the sim does for every animator that moves, every step.
    pub fn values_near<'a>(
        &'a self,
        scratch: &'a Bump,
        shown: impl Fn(Entity) -> Option<glam::Quat> + 'a,
    ) -> impl Iterator<Item = (Entity, Result<Animated, String>)> + 'a {
        let mut layers = BumpVec::new_in(scratch);
        self.each_layer(|layer| layers.push(layer));
        self.data.groups.iter().filter_map(move |group| {
            let entity = *self.targets.get(group.target)?;
            Some((entity, self.value_of(group, entity, &layers, shown(entity), scratch)))
        })
    }

    /// Whether a track sets a field of `entity`'s `component` (its
    /// registered name).
    pub fn animates(&self, entity: Entity, component: &str) -> bool {
        self.data.groups.iter().any(|g| g.component == component && self.targets.get(g.target) == Some(&entity))
    }

    /// The components its tracks set fields of: whose, and their registered names.
    pub fn animated(&self) -> impl Iterator<Item = (Entity, &str)> {
        self.data.groups.iter().filter_map(|g| Some((*self.targets.get(g.target)?, g.component.as_str())))
    }

    /// This one, with `base` as `entity`'s `component` as the file has it:
    /// what the fields its tracks don't set are (an edit in the scene
    /// editor). It plays on from where it is. `None`: it doesn't
    /// [animate](Self::animates) that.
    pub fn with_base(&self, entity: Entity, component: &str, base: toml::Table) -> Option<Self> {
        let at = self.data.groups.iter().position(|g| g.component == component && self.targets.get(g.target) == Some(&entity))?;
        let mut new = self.clone();
        let group = &mut Arc::make_mut(&mut new.data).groups[at];
        *group = Group::new(group.target, component.to_owned(), base, group.make, std::mem::take(&mut group.tracks));
        Some(new)
    }

    /// The same, as the editor's playhead shows it: animation `animation`
    /// (`None`: every one) at `time` seconds, whatever its playback; the
    /// other animations' fields at the file's values.
    pub fn values_at<'a>(
        &'a self,
        time: f32,
        animation: Option<&'a str>,
    ) -> impl Iterator<Item = (Entity, Result<Box<dyn DynamicValue>, String>)> + 'a {
        let layers = (0..self.data.clips.len())
            .filter(|&c| animation.is_none_or(|name| self.data.clips[c].animation.name == name))
            .map(|clip| Layer { clip, time, weight: 1.0 })
            .collect();
        self.values_of(layers)
    }

    /// Each animated component as `layers` make it: each field the
    /// layers' values blended by their weights (with the file's value,
    /// while they weigh less than 1: `blend_values`); a field no layer
    /// animates now as the file has it.
    pub fn values_of(&self, layers: Vec<Layer>) -> impl Iterator<Item = (Entity, Result<Box<dyn DynamicValue>, String>)> + '_ {
        self.values_of_near(layers, |_| None)
    }

    /// [`values_of`](Self::values_of), rotations kept near `shown`'s (see
    /// [`values_near`](Self::values_near)).
    pub fn values_of_near<'a>(
        &'a self,
        layers: Vec<Layer>,
        shown: impl Fn(Entity) -> Option<glam::Quat> + 'a,
    ) -> impl Iterator<Item = (Entity, Result<Box<dyn DynamicValue>, String>)> + 'a {
        self.data.groups.iter().filter_map(move |group| {
            let entity = *self.targets.get(group.target)?;
            let value = self.value_of(group, entity, &layers, shown(entity), &Bump::new());
            Some((entity, value.map(Animated::boxed)))
        })
    }

    /// `group`'s component, of `entity`, as `layers` make it (its rotation kept near `shown`), worked out in `scratch`.
    fn value_of(
        &self,
        group: &Group,
        entity: Entity,
        layers: &[Layer],
        shown: Option<glam::Quat>,
        scratch: &Bump,
    ) -> Result<Animated, String> {
        let placed = self.placed.filter(|p| p.entity == entity && group.component == "Transform");
        let near = shown.map(|now| placed.map_or(now, |p| p.turn.inverse() * now));
        let samples = self.blend(group, layers, near, scratch);
        let value = match group.transform(&samples) {
            Some(transform) => Animated::Transform(transform),
            None => {
                let value = self.data.make(group, samples)?;
                match value.as_any().downcast_ref::<Transform>() {
                    Some(transform) => Animated::Transform(*transform),
                    None => Animated::Other(value),
                }
            }
        };
        Ok(match (placed, value) {
            (Some(placed), Animated::Transform(t)) => Animated::Transform(placed.place(&t)),
            (_, value) => value,
        })
    }

    /// `group`'s fields as `layers` make them (a rotation kept near `near`).
    fn blend<'a, 's>(
        &self,
        group: &'a Group,
        layers: &[Layer],
        near: Option<glam::Quat>,
        scratch: &'s Bump,
    ) -> BumpVec<'s, (Option<&'a str>, Sample)>
    where
        'a: 's,
    {
        let mut fields: BumpVec<(&str, BumpVec<(f32, Value)>)> = BumpVec::new_in(scratch);
        let (mut moved, mut turned, mut scaled) = (BumpVec::new_in(scratch), BumpVec::new_in(scratch), BumpVec::new_in(scratch));
        for (i, field) in &group.tracks {
            let c = self.data.clip_of[*i];
            for layer in layers.iter().filter(|l| l.clip == c && l.weight > 0.0) {
                let Some(sample) = self.data.clips[c].value_at(&self.data.tracks[*i], layer.time) else { continue };
                match (field.as_deref(), sample) {
                    (Some(field), Sample::Value(v)) => match fields.iter_mut().find(|(f, _)| *f == field) {
                        Some((_, samples)) => samples.push((layer.weight, v)),
                        None => fields.push((field, bumpalo::vec![in scratch; (layer.weight, v)])),
                    },
                    (_, Sample::Pose(pose)) => {
                        if let Some(t) = pose.translation {
                            moved.push((layer.weight, Value::vector(&t.to_array()).expect("3 numbers")));
                        }
                        if let Some(r) = pose.rotation {
                            turned.push((layer.weight, r));
                        }
                        if let Some(s) = pose.scale {
                            scaled.push((layer.weight, s));
                        }
                    }
                    (None, Sample::Value(_)) => {}
                }
            }
        }
        let mut out: BumpVec<(Option<&str>, Sample)> = BumpVec::new_in(scratch);
        out.extend(fields.iter().filter_map(|(field, samples)| {
            Some((Some(*field), Sample::Value(blend_values(base_value(&group.base, field), samples)?)))
        }));
        if !(moved.is_empty() && turned.is_empty() && scaled.is_empty()) {
            // A Transform's parts the file leaves out: no move, no turn, size 1.
            let ones = scaled.first().map(|(_, s): &(f32, Value)| Value::from_slice(&[1.0; 4][..s.len()]).expect("1 to 4"));
            let pose = Pose {
                translation: blend_values(base_value(&group.base, "translation").or(Value::vector(&[0.0; 3])), &moved)
                    .map(|v| glam::Vec3::from_slice(v.as_slice())),
                rotation: blend_rotations(Some(base_rotation(&group.base)), &turned, near),
                scale: blend_values(base_value(&group.base, "scale").or(ones), &scaled),
            };
            out.push((None, Sample::Pose(pose)));
        }
        out
    }
}

/// A field's value as the file writes it: a number, 2–4 of them, or true
/// or false.
fn base_value(table: &toml::Table, field: &str) -> Option<Value> {
    let number = |v: &toml::Value| v.as_float().map(|x| x as f32).or_else(|| v.as_integer().map(|x| x as f32));
    match table.get(field)? {
        toml::Value::Array(list) => {
            let mut values = [0.0; 4];
            for (value, written) in values.get_mut(..list.len())?.iter_mut().zip(list) {
                *value = number(written)?;
            }
            Value::from_slice(&values[..list.len()])
        }
        toml::Value::Boolean(on) => Some(Value::bool(*on)),
        value => number(value).map(Value::number),
    }
}

/// A `Transform`'s rotation as the file writes it (`rotation`, a
/// quaternion; or `rotation_degrees`), else none.
fn base_rotation(table: &toml::Table) -> glam::Quat {
    if let Some(q) = base_value(table, "rotation").filter(|v| v.len() == 4) {
        return glam::Quat::from_slice(q.as_slice()).normalize();
    }
    match base_value(table, "rotation_degrees").filter(|v| v.len() == 3) {
        Some(d) => okami_animation::quat([d.as_slice()[0], d.as_slice()[1], d.as_slice()[2]]),
        None => glam::Quat::IDENTITY,
    }
}

impl Group {
    pub(crate) fn new(target: usize, component: String, base: toml::Table, make: MakeFn, tracks: Vec<(usize, Option<String>)>) -> Self {
        // One the component refuses is left to `make`, which says why.
        let placed_by_file = (component == "Transform").then(|| toml::Value::Table(base.clone()).try_into().ok()).flatten();
        Self { target, component, base, placed_by_file, make, tracks }
    }

    /// The component, if it's a `Transform`: what [`make_with`](Self::make_with)
    /// makes of `samples`, with no TOML in between. `None`: another component, or
    /// something `make_with` has to refuse.
    fn transform(&self, samples: &[(Option<&str>, Sample)]) -> Option<Transform> {
        let mut t = self.placed_by_file?;
        for (field, sample) in samples {
            match (field, sample) {
                (Some(field), Sample::Value(value)) if value.as_bool().is_none() => match (*field, value.as_slice()) {
                    ("translation", &[x, y, z]) => t.translation = glam::vec3(x, y, z),
                    ("rotation", &[x, y, z, w]) => t.rotation = Transform::rotation_from_file(glam::quat(x, y, z, w)),
                    ("rotation_degrees", &[x, y, z]) => t.rotation = Transform::rotation_from_degrees(glam::vec3(x, y, z)),
                    ("scale", &[s]) => t.scale = glam::Vec3::splat(s),
                    ("scale", &[x, y, z]) => t.scale = glam::vec3(x, y, z),
                    _ => return None,
                },
                (_, Sample::Pose(pose)) => {
                    t.translation = pose.translation.unwrap_or(t.translation);
                    t.rotation = pose.rotation.map_or(t.rotation, Transform::rotation_from_file);
                    t.scale = match pose.scale.as_ref().map(Value::as_slice) {
                        None => t.scale,
                        Some(&[s]) => glam::Vec3::splat(s),
                        Some(&[x, y, z]) => glam::vec3(x, y, z),
                        Some(_) => return None,
                    };
                }
                _ => return None,
            }
        }
        Some(t)
    }

    /// The component: its base with each `(field, sample)` set (a
    /// `Transform`'s parts, with no field).
    pub(crate) fn make_with<'a>(
        &self,
        samples: impl IntoIterator<Item = (Option<&'a str>, Sample)>,
    ) -> Result<Box<dyn DynamicValue>, String> {
        let mut table = self.base.clone();
        for (field, sample) in samples {
            match (field, sample) {
                (Some(field), Sample::Value(value)) => set_field(&mut table, field, match value.as_bool() {
                    Some(on) => toml::Value::Boolean(on),
                    None => numbers(value.as_slice()),
                }),
                (_, Sample::Pose(pose)) => {
                    if let Some(t) = pose.translation {
                        set_field(&mut table, "translation", numbers(&t.to_array()));
                    }
                    // As a quaternion: the slerped rotation, exactly.
                    if let Some(q) = pose.rotation {
                        set_field(&mut table, "rotation", numbers(&q.to_array()));
                    }
                    if let Some(s) = pose.scale {
                        set_field(&mut table, "scale", numbers(s.as_slice()));
                    }
                }
                (None, Sample::Value(_)) => {}
            }
        }
        (self.make)(toml::Value::Table(table))
    }
}

/// Numbers as a file writes them: one alone, more as a list.
fn numbers(values: &[f32]) -> toml::Value {
    match values {
        [x] => toml::Value::Float(*x as f64),
        _ => toml::Value::Array(values.iter().map(|&x| toml::Value::Float(x as f64)).collect()),
    }
}

/// Set `field` of a component's table to `value`, as a file writes it. A
/// rotation written one way replaces the other (`rotation_degrees`, a
/// `Transform`'s Euler angles, and `rotation`, its quaternion).
pub(crate) fn set_field(table: &mut toml::Table, field: &str, value: toml::Value) {
    match field {
        "rotation_degrees" => {
            table.remove("rotation");
        }
        "rotation" => {
            table.remove("rotation_degrees");
        }
        _ => {}
    }
    table.insert(field.to_owned(), value);
}

// ---- the game's control ------------------------------------------------------------------

/// Game blocks play a scene's animations through this output: any number
/// of blocks, each with an unlinked `Out<TrackControl>`, which
/// [`TrackControlLinks`] links to the sim's `Animate` block (as database
/// store gathers stores). Animations by name (an `[[animation]]`'s
/// `name`), in every instance, or in one ([`on`](Self::on)). Applied the
/// step they're written.
///
/// ```ignore
/// #[output]
/// pub tracks: Out<TrackControl>,
/// // in process:
/// io.write(&self.tracks).play("intro");
/// ```
#[derive(Debug, Clone, Default)]
pub struct TrackControl {
    commands: Vec<TrackCommand>,
    triggers: Vec<TriggerCommand>,
    cancelled: Vec<Entity>,
}

/// A trigger fired in a scene's state machine (docs/design/state-machines.md).
#[derive(Debug, Clone, PartialEq)]
pub struct TriggerCommand {
    /// The instance's entity; `None`: every instance.
    pub instance: Option<Entity>,
    /// The machine's name, and the trigger's.
    pub machine: String,
    pub trigger: String,
}

/// One thing done to an animation.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackCommand {
    /// The instance's entity (the one with the `PrefabInstance`); `None`: every
    /// instance.
    pub instance: Option<Entity>,
    /// The animation's name.
    pub animation: String,
    pub action: TrackAction,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackAction {
    /// Move from where it is.
    Play,
    /// Stay where it is (its value holds).
    Stop,
    /// Go to this many seconds.
    Seek(f32),
    /// Seconds of animation per second.
    Speed(f32),
}

impl TrackControl {
    fn push(&mut self, instance: Option<Entity>, animation: &str, action: TrackAction) -> &mut Self {
        self.commands.push(TrackCommand { instance, animation: animation.to_owned(), action });
        self
    }

    pub fn play(&mut self, animation: &str) -> &mut Self {
        self.push(None, animation, TrackAction::Play)
    }

    pub fn stop(&mut self, animation: &str) -> &mut Self {
        self.push(None, animation, TrackAction::Stop)
    }

    pub fn seek(&mut self, animation: &str, seconds: f32) -> &mut Self {
        self.push(None, animation, TrackAction::Seek(seconds))
    }

    pub fn set_speed(&mut self, animation: &str, speed: f32) -> &mut Self {
        self.push(None, animation, TrackAction::Speed(speed))
    }

    /// Fire `trigger` in every instance's state machine `machine`: the
    /// transition from its state waiting for it starts.
    pub fn fire(&mut self, machine: &str, trigger: &str) -> &mut Self {
        self.triggers.push(TriggerCommand { instance: None, machine: machine.to_owned(), trigger: trigger.to_owned() });
        self
    }

    /// The triggers fired, in order.
    pub fn triggers(&self) -> &[TriggerCommand] {
        &self.triggers
    }

    /// The timelines a behaviour made that move `entity` are gone, from this step on: it stays as it is, and what
    /// waited for their end never runs.
    pub fn cancel(&mut self, entity: Entity) -> &mut Self {
        self.cancelled.push(entity);
        self
    }

    /// What's [`cancel`](Self::cancel)led.
    pub fn cancelled(&self) -> &[Entity] {
        &self.cancelled
    }

    /// The same, for one instance's animations only.
    pub fn on(&mut self, instance: Entity) -> InstanceTracks<'_> {
        InstanceTracks { control: self, instance }
    }

    /// The commands, in order.
    pub fn commands(&self) -> &[TrackCommand] {
        &self.commands
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty() && self.triggers.is_empty() && self.cancelled.is_empty()
    }

    /// Take the commands out, leaving it empty.
    pub fn take(&mut self) -> Vec<TrackCommand> {
        std::mem::take(&mut self.commands)
    }
}

/// [`TrackControl::on`]: one instance's animations.
pub struct InstanceTracks<'a> {
    control: &'a mut TrackControl,
    instance: Entity,
}

impl InstanceTracks<'_> {
    pub fn play(&mut self, animation: &str) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Play);
        self
    }

    pub fn stop(&mut self, animation: &str) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Stop);
        self
    }

    pub fn seek(&mut self, animation: &str, seconds: f32) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Seek(seconds));
        self
    }

    pub fn set_speed(&mut self, animation: &str, speed: f32) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Speed(speed));
        self
    }

    pub fn fire(&mut self, machine: &str, trigger: &str) -> &mut Self {
        let instance = Some(self.instance);
        self.control.triggers.push(TriggerCommand { instance, machine: machine.to_owned(), trigger: trigger.to_owned() });
        self
    }
}

/// Marked, so [`TrackControlLinks`] finds every block's.
impl Marked for TrackControl {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<TrackControl>(), info: Arc::new(PortType::merging::<TrackControl>()) }
    }
}

/// Links every block's unlinked `Out<TrackControl>` in a workstream's
/// Parallel phase to every unlinked `In<TrackControl>` there (the sim's
/// `Animate`, which drains them): game blocks write [`TrackControl`]
/// without a tag, as many as like. A late block; it does nothing when it
/// runs.
#[derive(Default)]
pub struct TrackControlLinks;

impl Ports for TrackControlLinks {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "Links every game block's track control (play, stop, seek, speed) to the block that plays the tracks."
    }
}

#[okami_block::block]
impl Block for TrackControlLinks {
    fn register_late(&mut self, r: &mut Registrar<'_>, unlinked: &[Unlinked]) {
        let of = |kind: InterfaceKind| {
            unlinked
                .iter()
                .filter(move |u| u.kind == kind && u.phase == Some(Phase::Parallel))
                .filter(|u| u.type_id == TypeId::of::<TrackControl>())
        };
        for to in of(InterfaceKind::In) {
            for from in of(InterfaceKind::Out) {
                // Same type, so this can't fail but for a bug: never panic in a build.
                let _ = r.connect_late(from.port, to.port);
            }
        }
    }
}

/// Several game blocks may write it: `Animate` drains them all.
impl Merge for TrackControl {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        self.commands.clear();
        self.triggers.clear();
        self.cancelled.clear();
    }
    /// Never called: copying isn't supported (see `supports`).
    fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
    fn drain(&mut self, other: &mut Self) {
        self.commands.append(&mut other.commands);
        self.triggers.append(&mut other.triggers);
        self.cancelled.append(&mut other.cancelled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `Transform` made straight from its samples is, to the last digit, the
    /// one made through TOML; what one refuses, so does the other.
    #[test]
    fn a_transform_is_the_same_with_and_without_toml() {
        let make: MakeFn = |value| value.try_into::<Transform>().map(|t| Box::new(t) as Box<dyn DynamicValue>).map_err(|e| e.to_string());
        let v = |x: &[f32]| Sample::Value(Value::from_slice(x).unwrap());
        let pose = |translation, rotation, scale: Option<&[f32]>| {
            Sample::Pose(Pose { translation, rotation, scale: scale.and_then(Value::from_slice) })
        };
        let turned = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.3, -1.1, 2.0);
        let samples: Vec<Vec<(Option<&str>, Sample)>> = vec![
            vec![],
            vec![(Some("translation"), v(&[0.1, 2.0, -3.3]))],
            vec![(Some("rotation_degrees"), v(&[10.0, 20.0, 33.3])), (Some("scale"), v(&[0.7]))],
            vec![(Some("rotation"), v(&[0.1, 0.2, 0.3, 0.9])), (Some("scale"), v(&[1.0, 2.0, 3.0]))],
            vec![(Some("rotation"), v(&[0.0, 0.0, 0.0, 1.0])), (Some("rotation_degrees"), v(&[0.0, 90.0, 0.0]))],
            vec![(None, pose(Some(glam::vec3(1.0, 2.0, 3.0)), Some(turned), Some(&[2.0, 2.0, 0.5])))],
            vec![(None, pose(None, Some(turned * 1.5), Some(&[0.3])))],
            // Refused.
            vec![(Some("translation"), v(&[1.0]))],
            vec![(Some("size"), v(&[1.0]))],
            vec![(Some("scale"), Sample::Value(Value::bool(true)))],
        ];
        let mut refused = 0;
        for base in ["", "translation = [1, 2, 3]\nscale = 2", "rotation_degrees = [5, 6, 7]", "rotation = [0, 1, 0, 1]\nscale = [1, 2, 3]"] {
            let group = Group::new(0, "Transform".into(), base.parse().unwrap(), make, Vec::new());
            for samples in &samples {
                let by_toml = group.make_with(samples.iter().cloned()).ok().map(|v| *v.as_any().downcast_ref::<Transform>().unwrap());
                assert_eq!(group.transform(samples), by_toml, "{base:?} with {samples:?}");
                refused += usize::from(by_toml.is_none());
            }
        }
        assert_eq!(refused, 12, "three of them, whatever the base");
        // A base that's refused is left to `make`, which says why.
        let group = Group::new(0, "Transform".into(), "size = 1".parse().unwrap(), make, Vec::new());
        assert!(group.transform(&[]).is_none() && group.make_with([]).is_err());
    }
}
