//! [`VisibleRange`] (docs/design/lod.md §6): things shown only from some
//! distances.

use okami_ecs::{Entity, Parent, World, WorldTransform};

/// From how far an entity, and everything under it, is seen: nearer or
/// further it isn't drawn, casts no shadow and can't be picked. It's still
/// simulated, heard and solid. Two beside each other under one parent, one's
/// `to` the other's `from`, swap one thing for another: a tree's leaves for a card.
///
/// Distances are in metres from the eye to the **parent** (without one: to
/// the entity), so the two sides of a swap change at the same moment, seen through a lens
/// of 60°. What makes things look bigger counts as nearer: a narrower lens, the parent's scale, and
/// the project's `detail` for meshes ([`MeshSettings`](crate::MeshSettings); 0: all is as if it were
/// right here). An orthographic camera's height says how far it is. A
/// shadow goes by the view it's for. Under several, all have to hold.
///
/// It comes and goes over a short way ([`fade`](Self::fade)), pixel by pixel: the two sides of a
/// swap with the same `fade` share the pixels between them, so that together they're
/// always whole. Terrain, what grows on it and particles change at once, in the middle.
///
/// In a scene file: `[entity.VisibleRange]` with `from = 60.0` and `to = 600.0`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(default, deny_unknown_fields)]
pub struct VisibleRange {
    pub from: f32,
    /// Seen up to here, and from here on not. 0: however far.
    pub to: f32,
    /// How long it takes to come and go, as a part of how far away that is:
    /// at 0.1, something ending at 60 m fades from 57 to 63. 0: at once.
    pub fade: f32,
}

impl Default for VisibleRange {
    fn default() -> Self {
        Self { from: 0.0, to: 0.0, fade: 0.1 }
    }
}

impl VisibleRange {
    pub fn new(from: f32, to: f32) -> Self {
        Self { from, to, ..Self::default() }
    }

    /// The same, fading over `fade` of the distance.
    pub fn with_fade(self, fade: f32) -> Self {
        Self { fade, ..self }
    }

    /// How much of it is seen from `distance` away. `None`: nothing.
    pub fn seen_from(&self, distance: f32) -> Option<Fade> {
        if distance.is_nan() {
            return None;
        }
        // How far past `edge`, in steps. Both sides of a swap count the same ones.
        let past = |edge: f32| {
            if self.fade > 0.0 {
                (((distance / edge - 1.0) / self.fade + 0.5) * f32::from(Fade::STEPS)).round().clamp(0.0, f32::from(Fade::STEPS)) as u8
            } else if distance >= edge {
                Fade::STEPS
            } else {
                0
            }
        };
        let come = Fade::coming(if self.from > 0.0 { past(self.from) } else { Fade::STEPS })?;
        let gone = Fade::going(if self.to > 0.0 { past(self.to) } else { 0 })?;
        Some(come.least(gone))
    }

    /// Where the range of `entity` is measured from, and how many metres in
    /// the world one of its is.
    pub fn measured_from(world: &World, entity: Entity) -> (glam::Vec3, f32) {
        let parent = world.get::<Parent>(entity).map_or(entity, |p| p.get());
        let at = world.get::<WorldTransform>(parent).map_or(glam::Mat4::IDENTITY, |w| w.matrix());
        (at.w_axis.truncate(), crate::levels::scale_of(at))
    }
}

/// How much of something is drawn: all of it, or the pixels of a pattern
/// that has more and more of them as it comes, or fewer and fewer as it goes.
/// What goes at the same step as something else comes leaves it just its pixels.
///
/// In shaders, the high byte of an instance's `entity` (`okami_fade`, in
/// `fade.wgsl`): 0 all of it, else the step, 1 to 127, and 128 more if it's going.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fade(u8);

impl Fade {
    pub const WHOLE: Self = Self(0);
    const STEPS: u8 = 128;
    const GOING: u8 = 128;

    fn coming(step: u8) -> Option<Self> {
        (step > 0).then_some(Self(step % Self::STEPS))
    }

    fn going(step: u8) -> Option<Self> {
        (step < Self::STEPS).then_some(Self(if step == 0 { 0 } else { step | Self::GOING }))
    }

    pub(crate) fn bits(self) -> u8 {
        self.0
    }

    /// How many of the pattern's 128 steps are drawn.
    fn there(self) -> u8 {
        match self.0 {
            0 => Self::STEPS,
            going if going & Self::GOING != 0 => Self::STEPS - (going & !Self::GOING),
            coming => coming,
        }
    }

    /// The one with less to see.
    pub(crate) fn least(self, other: Self) -> Self {
        if other.there() < self.there() { other } else { self }
    }

    /// Whether it counts as there, where that's yes or no (a click on it, what
    /// can't fade). Of the two sides of a swap, always one.
    pub fn mostly(self) -> bool {
        let half = Self::STEPS / 2;
        if self.0 & Self::GOING != 0 { self.there() > half } else { self.there() >= half }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat4, Quat, Vec3};

    #[test]
    fn two_sides_of_a_swap_never_both_or_neither() {
        let (near, far) = (VisibleRange::new(0.0, 60.0), VisibleRange::new(60.0, 0.0));
        let there = |range: VisibleRange, d| range.seen_from(d).is_some_and(Fade::mostly);
        for fade in [0.0, 0.1, 1.0] {
            let (near, far) = (near.with_fade(fade), far.with_fade(fade));
            for d in (0..1200).map(|i| i as f32 * 0.1).chain([59.99, 60.01, 1e9, f32::INFINITY]) {
                assert!(there(near, d) != there(far, d), "{d}");
                let drawn = [near, far].map(|r| r.seen_from(d).map_or(0, Fade::there));
                assert_eq!(drawn[0] + drawn[1], Fade::STEPS, "at {d} its pixels are shared out: {drawn:?}");
            }
        }
        assert_eq!(VisibleRange::new(0.0, 10.0).seen_from(f32::NAN), None);
        assert_eq!(VisibleRange::default().seen_from(1e9), Some(Fade::WHOLE), "no end");
    }

    #[test]
    fn fades_round_where_it_changes() {
        let range = VisibleRange::new(20.0, 60.0);
        let there = |d| range.seen_from(d).map_or(0, Fade::there);
        assert_eq!([18.9, 21.1, 40.0, 56.9, 63.1].map(there), [0, 128, 128, 128, 0]);
        assert_eq!([20.0, 60.0].map(there), [64, 64]);
        assert!(there(19.5) < there(20.5) && there(58.0) > there(62.0));
        assert_eq!([19.9, 20.0, 59.9, 60.0].map(|d| range.with_fade(0.0).seen_from(d)), [None, Some(Fade::WHOLE), Some(Fade::WHOLE), None]);
    }

    #[test]
    fn measured_from_the_parent() {
        let mut world = World::new();
        let [tree, card] = std::array::from_fn(|_| world.spawn());
        world.insert(card, Parent::new(tree));
        world.insert(tree, WorldTransform(Mat4::from_scale_rotation_translation(Vec3::splat(2.0), Quat::from_rotation_y(1.0), Vec3::X * 5.0)));
        world.insert(card, WorldTransform(Mat4::from_translation(Vec3::Y * 9.0)));
        let (at, scale) = VisibleRange::measured_from(&world, card);
        assert_eq!(at, Vec3::X * 5.0);
        assert!((scale - 2.0).abs() < 1e-5);
        assert_eq!(VisibleRange::measured_from(&world, tree).0, Vec3::X * 5.0, "without one: itself");
    }
}
