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
/// In a scene file: `[entity.VisibleRange]` with `from = 60.0` and `to = 600.0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(default, deny_unknown_fields)]
pub struct VisibleRange {
    pub from: f32,
    /// Seen up to here, and from here on not. 0: however far.
    pub to: f32,
}

impl VisibleRange {
    pub fn new(from: f32, to: f32) -> Self {
        Self { from, to }
    }

    /// Whether it's seen from `distance` away.
    pub fn holds(&self, distance: f32) -> bool {
        distance >= self.from && (self.to <= 0.0 || distance < self.to)
    }

    /// Where the range of `entity` is measured from, and how many metres in
    /// the world one of its is.
    pub fn measured_from(world: &World, entity: Entity) -> (glam::Vec3, f32) {
        let parent = world.get::<Parent>(entity).map_or(entity, |p| p.get());
        let at = world.get::<WorldTransform>(parent).map_or(glam::Mat4::IDENTITY, |w| w.matrix());
        (at.w_axis.truncate(), crate::levels::scale_of(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat4, Quat, Vec3};

    #[test]
    fn two_sides_of_a_swap_never_both_or_neither() {
        let (near, far) = (VisibleRange::new(0.0, 60.0), VisibleRange::new(60.0, 0.0));
        for d in [0.0, 1.0, 59.99, 60.0, 60.01, 1e9] {
            assert!(near.holds(d) != far.holds(d), "{d}");
        }
        assert!(!VisibleRange::new(0.0, 10.0).holds(f32::NAN));
        assert!(VisibleRange::default().holds(1e9), "no end");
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
