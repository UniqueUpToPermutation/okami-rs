//! Corrections eased (docs/design/multiplayer.md §6): what a client guessed and the host says
//! was otherwise is put right in the sim at once, and in the picture over the next
//! frames. The sim says what was put right ([`Corrections`]); the renderer's world keeps, for each
//! entity, how far it's drawn from where it is ([`Correction`]), and every frame takes a
//! fraction of that away ([`Easing`], [`World::ease`]). It's added as a
//! [`Shown`](crate::Shown) `WorldTransform` is read, so every kind of drawing has it.

use glam::{Mat3, Mat4, Quat, Vec3};

use crate::{Component, Entity, World, WorldTransform};

/// How far something is drawn from where it is: moved by `by`, turned by `turn` (about its
/// own origin).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Correction {
    pub by: Vec3,
    pub turn: Quat,
}

impl Correction {
    pub const NONE: Self = Self { by: Vec3::ZERO, turn: Quat::IDENTITY };

    /// What makes `is` be drawn where it `was`. Another size isn't eased, nor being mirrored.
    pub fn between(was: &WorldTransform, is: &WorldTransform) -> Self {
        let turned = |m: &WorldTransform| {
            let m = Mat3::from_mat4(m.0);
            let (scale, turn, _) = Mat4::from_mat3(m).to_scale_rotation_translation();
            (turn.is_finite() && scale.is_finite()).then_some((m.determinant() < 0.0, turn.normalize()))
        };
        let turn = match (turned(was), turned(is)) {
            (Some((a, was)), Some((b, is))) if a == b && was.angle_between(is) > 1e-3 => (was * is.inverse()).normalize(),
            _ => Quat::IDENTITY,
        };
        let by = was.0.w_axis.truncate() - is.0.w_axis.truncate();
        Self { by: if by.is_finite() { by } else { Vec3::ZERO }, turn }
    }

    /// Too little to see.
    pub fn is_over(&self) -> bool {
        self.by.length_squared() < 1e-8 && self.turn.angle_between(Quat::IDENTITY) < 1e-3
    }

    /// This one, with `more` put right since.
    pub fn and(self, more: Self) -> Self {
        Self { by: self.by + more.by, turn: (self.turn * more.turn).normalize() }
    }

    /// The share `left` (0 to 1) of it.
    pub fn part(self, left: f32) -> Self {
        Self { by: self.by * left, turn: Quat::IDENTITY.slerp(self.turn, left) }
    }

    /// Where what's drawn at `drawn` is.
    pub fn undone(&self, drawn: &WorldTransform) -> WorldTransform {
        let turn = self.turn.inverse();
        Self { by: -self.by, turn }.drawn(drawn)
    }

    /// `place` as it's drawn.
    pub fn drawn(&self, place: &WorldTransform) -> WorldTransform {
        let mut m = Mat4::from_quat(self.turn) * Mat4::from_mat3(Mat3::from_mat4(place.0));
        m.w_axis = place.0.w_axis + self.by.extend(0.0);
        WorldTransform(m)
    }
}

/// One entity put right: as of the tick before `tick`, it's now that far from where it was
/// thought to be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PutRight {
    pub tick: u64,
    pub entity: Entity,
    pub correction: Correction,
}

/// On a scene's root, in a client's sim and its renderer: what the host put right in the last
/// few ticks. (A few, not one: the renderer may take two ticks at once.) Written only when something is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Corrections(pub Vec<PutRight>);

impl Component for Corrections {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        for it in &mut self.0 {
            it.entity = map(it.entity);
        }
    }
}

/// For how many ticks [`Corrections`] says what was put right.
const KEPT: u64 = 8;

impl Corrections {
    /// As of `tick`, `more` were put right: what's old is forgotten.
    pub fn add(&mut self, tick: u64, more: impl IntoIterator<Item = PutRight>) {
        self.0.retain(|c| c.tick <= tick && c.tick + KEPT > tick);
        self.0.extend(more);
    }
}

/// How the renderer eases what the host puts right (`[corrections]` in `config/render.toml`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Easing {
    /// Seconds until half of a correction is gone: each frame takes away the fraction that
    /// makes it so, whatever the frame rate. 0: nothing is eased.
    pub half_life: f32,
    /// Further than this from where it is, nothing is eased: it's there at once.
    pub furthest: f32,
}

impl Default for Easing {
    fn default() -> Self {
        Self { half_life: 0.1, furthest: 4.0 }
    }
}

impl Easing {
    /// How much of a correction is left `passed` seconds later.
    pub fn left(&self, passed: f32) -> f32 {
        if self.half_life > 0.0 { 0.5f32.powf(passed.max(0.0) / self.half_life) } else { 0.0 }
    }
}

impl World {
    /// A frame is drawn, `passed` seconds after the last: a fraction of every
    /// [`Correction`] goes, and what the [`Corrections`] newly here say is added. So what's put
    /// right is drawn where it was, and from there eases to where it is.
    ///
    /// None for what [`Jump`](crate::Jump)ed: it was put there.
    pub fn ease(&mut self, easing: Easing, passed: f32) {
        let Some(frame) = self.frame else {
            if !self.eased.is_empty() {
                self.touch_eased();
                self.eased.clear();
            }
            self.eased_to = None;
            return;
        };
        // (What's eased changes, though nobody writes it: till it's there, and once more.)
        self.touch_eased();
        let left = easing.left(passed);
        for correction in self.eased.values_mut() {
            *correction = correction.part(left);
        }
        // (From the start, or from another game's ticks: what's said of them is old.)
        let to = self.eased_to.replace(frame).filter(|&to| to <= frame).unwrap_or(frame);
        if to < frame && easing.half_life > 0.0 {
            let said = self.storage::<Corrections>().into_iter().flat_map(|s| s.iter()).flat_map(|(_, said)| &said.0);
            let new: Vec<PutRight> = said.filter(|c| c.tick > to && c.tick <= frame).copied().collect();
            for PutRight { entity, correction, .. } in new {
                // Moving on from where it was: from where it turned out to have been.
                if !self.corrected_past(entity, frame, correction) {
                    continue;
                }
                let eased = self.eased.entry(entity).or_insert(Correction::NONE);
                *eased = eased.and(correction);
            }
        }
        let mut eased = std::mem::take(&mut self.eased);
        eased.retain(|&entity, correction| {
            !correction.is_over() && correction.by.length() <= easing.furthest && self.contains(entity) && !self.jumped(entity, frame)
        });
        self.eased = eased;
        self.touch_eased();
    }

    /// How far `entity` is drawn from where it is ([`ease`](Self::ease)).
    pub fn eased(&self, entity: Entity) -> Option<Correction> {
        self.eased.get(&entity).copied()
    }

    fn touch_eased(&mut self) {
        let ty = std::any::TypeId::of::<WorldTransform>();
        let Some(track) = self.tracks.iter_mut().find(|t| t.component == ty && !t.fresh) else { return };
        let storage = self.storages.get(&ty);
        let there = |e: &&Entity| storage.is_some_and(|s| s.contains_entity(**e));
        track.log.extend(self.eased.keys().filter(there).map(|&e| (e, true)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Changed, DatabaseDelta, Jump, Parent};

    type Set = (Parent, WorldTransform, Jump, Corrections);

    fn at(x: f32, turned: f32) -> WorldTransform {
        WorldTransform(Mat4::from_rotation_translation(Quat::from_rotation_z(turned), Vec3::X * x))
    }

    /// A sim's world, and the renderer's.
    struct Both {
        sim: World,
        scene: World,
        root: Entity,
        runner: Entity,
        changed: Changed<WorldTransform>,
    }

    impl Both {
        fn new() -> Self {
            let (mut sim, mut scene) = (World::new(), World::new());
            scene.keep_history::<WorldTransform>(1);
            scene.keep_history::<Jump>(1);
            let (root, runner) = (sim.spawn(), sim.spawn());
            sim.insert(runner, Parent::new(root));
            Self { sim, scene, root, runner, changed: Changed::default() }
        }

        /// Tick `frame`: the runner at `x`, what it was guessed to be a tick ago being `wrong` too far along.
        fn tick(&mut self, frame: u64, x: f32, wrong: f32) {
            self.sim.set_frame(frame);
            self.sim.insert(self.runner, at(x, 0.0));
            if wrong != 0.0 {
                let correction = Correction { by: Vec3::X * wrong, ..Correction::NONE };
                let mut said = self.sim.get::<Corrections>(self.root).cloned().unwrap_or_default();
                said.add(frame, [PutRight { tick: frame, entity: self.runner, correction }]);
                self.sim.insert(self.root, said);
            }
        }

        /// A picture, `passed` after the last, `between` the last two ticks: where the runner is in it.
        fn draw(&mut self, between: f32, passed: f32) -> f32 {
            let mut delta = DatabaseDelta::<Set>::new();
            self.sim.collect(&mut delta);
            if !delta.is_empty() {
                self.scene.apply_delta(&mut delta);
            }
            self.scene.show_between(between);
            self.scene.ease(Easing { half_life: 0.1, furthest: 4.0 }, passed);
            self.scene.take_changes(&mut self.changed);
            self.scene.shown::<WorldTransform>(self.runner).unwrap().0.w_axis.x
        }
    }

    #[test]
    fn a_correction_goes_by_a_fraction_each_frame() {
        let mut both = Both::new();
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a}, not {b}");
        for frame in 1..=3 {
            both.tick(frame, frame as f32, 0.0);
            both.draw(1.0, 0.0);
        }
        // It was guessed at 3, and was at 2 then; it goes on to 2.5.
        both.tick(4, 2.5, 1.0);
        near(both.draw(0.0, 0.01), 3.0);
        assert_eq!(both.scene.get::<WorldTransform>(both.runner).unwrap().0.w_axis.x, 2.5, "only what's drawn");
        // Half of it is gone after 0.1 s, in one frame or in ten; it moves on as it does meanwhile.
        near(both.draw(0.5, 0.1), 2.25 + 0.5);
        for _ in 0..9 {
            both.draw(1.0, 0.01);
        }
        near(both.draw(1.0, 0.01), 2.5 + 0.25);
        // Another on top of it.
        both.tick(5, 2.5, -0.5);
        near(both.draw(1.0, 0.0), 2.5 - 0.25);
        // Listed while it's eased, though nobody writes it, and once more when it's over.
        both.draw(1.0, 0.1);
        assert!(both.changed.set().contains(&both.runner));
        both.draw(1.0, 10.0);
        assert!(both.changed.set().contains(&both.runner) && both.scene.eased(both.runner).is_none());
        both.draw(1.0, 0.1);
        assert!(both.changed.set().is_empty());
    }

    /// Two ticks let in at once: nothing said in either is missed.
    #[test]
    fn corrections_of_ticks_taken_together_add_up() {
        let mut both = Both::new();
        (1..=3).for_each(|frame| {
            both.tick(frame, 0.0, 0.0);
            both.draw(1.0, 0.0);
        });
        both.tick(4, -1.0, 1.0);
        both.tick(5, -3.0, 2.0);
        let x = both.draw(0.0, 0.01);
        assert!(x.abs() < 1e-4, "where it was: {x}");
        assert!(both.draw(0.0, 0.0).abs() < 1e-4, "and added once");
    }

    #[test]
    fn what_jumps_or_is_far_off_is_there_at_once() {
        let mut both = Both::new();
        both.tick(1, 0.0, 0.0);
        both.draw(1.0, 0.0);
        both.tick(2, 9.0, -9.0);
        assert_eq!(both.draw(0.0, 0.01), 9.0, "too far");
        both.tick(3, 8.0, 1.0);
        both.sim.insert(both.runner, Jump(3));
        assert_eq!(both.draw(0.0, 0.01), 8.0, "put there");
        // Nothing of it's left once the ticks are over (it's played alone again).
        both.tick(4, 8.0, 1.0);
        both.draw(1.0, 0.0);
        assert!(both.scene.eased(both.runner).is_some());
        both.scene.stop_frames();
        both.scene.ease(Easing::default(), 0.01);
        assert!(both.scene.eased(both.runner).is_none());
    }

    #[test]
    fn a_turn_is_eased_too() {
        let (was, is) = (at(1.0, 1.0), at(0.0, 0.0));
        let correction = Correction::between(&was, &is);
        assert!(correction.drawn(&is).0.abs_diff_eq(was.0, 1e-5));
        assert!(correction.part(0.5).drawn(&is).0.abs_diff_eq(at(0.5, 0.5).0, 1e-5));
        // Turned to face the other way, or flat: only moved.
        for scale in [Vec3::new(-1.0, 1.0, 1.0), Vec3::new(1.0, 1.0, 0.0)] {
            let other = WorldTransform(Mat4::from_scale(scale));
            let drawn = Correction::between(&was, &other).drawn(&other);
            assert!(drawn.0.is_finite() && drawn.0.w_axis.x == 1.0);
        }
    }
}
