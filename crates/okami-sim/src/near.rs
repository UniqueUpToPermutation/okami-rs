//! Which other players a client steps ahead of the host with its own
//! (docs/design/multiplayer.md §6, "Players who touch").
//!
//! A client's own player is ahead of the host's last word, the others are as of it: each in a
//! moment of their own, a fifth of a second apart. That does until they touch. Somebody who stands on
//! another's head would be carried off by somebody who hasn't moved there yet; who jumps under them would hit
//! somebody who's been lifted long since. So those who **may meet one's own player before the host
//! says more** are predicted as well ([`World::predict_players`]), as if they went on doing
//! what they do: both are of the same moment then, and the same bodies meet as at the host. The
//! others stay as the host says, smooth and right.
//!
//! Each goes forward in time as it comes near, and back as it leaves. The picture eases over that
//! ([`okami_ecs::Corrections`]).

use std::collections::{HashMap, HashSet};

use glam::Vec3;
use okami_ecs::{Entity, PlayedBy, Role, World, WorldTransform};
use okami_geometry::Aabb;

use crate::{Collider, Collider2D, KinematicBody, effective_collider, flattened};

/// For how many ticks somebody has to be out of reach to be the host's again: so that nobody at
/// the edge goes back and forth.
const AWAY: u32 = 30;

/// How near counts as touching, as a share of a body's size: what they do next isn't in how they move now.
const BESIDE: f32 = 0.25;

/// A body that may meet others.
struct Body {
    entity: Entity,
    bounds: Aabb,
    velocity: Vec3,
    layers: u32,
    mask: u32,
}

impl Body {
    fn of(world: &World, entity: Entity, body: &KinematicBody) -> Option<Self> {
        let (collider, planar) = effective_collider(world.get::<Collider>(entity), world.get::<Collider2D>(entity))?;
        let at = world.get::<WorldTransform>(entity)?.matrix();
        let at = if planar { flattened(at) } else { at };
        let bounds = collider.shape.convex()?.placed(at * collider.local())?.bounds();
        let velocity = if body.velocity.is_finite() { body.velocity } else { Vec3::ZERO };
        Some(Self { entity, bounds, velocity, layers: collider.layers.bits(), mask: collider.hits().bits() })
    }

    /// Whether the two may touch within `ahead` seconds, as they move now.
    fn may_meet(&self, other: &Self, ahead: f32) -> bool {
        let beside = self.bounds.size().max(other.bounds.size()).max_element() * BESIDE;
        let reach = (self.velocity - other.velocity).abs() * ahead + Vec3::splat(beside);
        self.layers & other.mask != 0 && other.layers & self.mask != 0 && self.bounds.expanded(reach).overlaps(other.bounds)
    }
}

/// The other players stepped ahead with one's own, and since when each was last near.
#[derive(Default)]
pub(crate) struct Near {
    away: HashMap<Entity, u32>,
}

impl Near {
    /// Who's near in the scene on `root` as it is now, this client being `ahead` seconds ahead of the host.
    /// Once a tick.
    pub fn look(&mut self, world: &World, root: Entity, ahead: f32) -> HashSet<Entity> {
        let here = within_reach(world, root, ahead);
        self.away.retain(|player, away| {
            *away += 1;
            *away < AWAY && world.contains(*player)
        });
        self.away.extend(here.into_iter().map(|player| (player, 0)));
        self.away.keys().copied().collect()
    }
}

/// The other players (their entities with the [`PlayedBy`]) who may meet this client's own within
/// `ahead` seconds: their bodies, or ones that may meet those in turn (a crate
/// between them, a third standing on the second).
fn within_reach(world: &World, root: Entity, ahead: f32) -> HashSet<Entity> {
    let Role::Client { player } = world.role() else { return HashSet::new() };
    let bodies = world.storage::<KinematicBody>().into_iter().flat_map(|s| s.iter());
    let bodies = bodies.filter(|&(e, _)| world.may_be_predicted(e) && !world.is_left_out(e) && world.scene_of(e) == root);
    let (mut met, mut rest): (Vec<Body>, Vec<Body>) =
        bodies.filter_map(|(e, body)| Body::of(world, e, body)).partition(|b| world.is_played_by(b.entity, player));
    let mut next = 0;
    while let Some(body) = met.get(next) {
        let (near, far) = rest.into_iter().partition::<Vec<_>, _>(|other| body.may_meet(other, ahead));
        rest = far;
        met.extend(near);
        next += 1;
    }
    let players = met.iter().filter(|b| !world.is_played_by(b.entity, player));
    players.filter_map(|b| world.marked_by::<PlayedBy>(b.entity)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;
    use okami_ecs::{Parent, Server};

    /// A scene of bodies a unit wide, each at an x, going by a velocity along it, and whose (0: nobody's).
    fn scene(bodies: &[(f32, f32, u32)]) -> (World, Entity, Vec<Entity>) {
        let mut world = World::new();
        world.set_role(Role::Client { player: 1 });
        let root = world.spawn();
        let mut made = Vec::new();
        for &(x, going, player) in bodies {
            let e = world.spawn();
            world.insert(e, Parent::new(root));
            world.insert(e, Server { predicted: true });
            world.insert(e, Collider::default());
            world.insert(e, KinematicBody { velocity: Vec3::X * going, ..KinematicBody::default() });
            world.insert(e, WorldTransform(Mat4::from_translation(Vec3::X * x)));
            if player > 0 {
                world.insert(e, PlayedBy { player });
            }
            made.push(e);
        }
        (world, root, made)
    }

    #[test]
    fn those_who_may_meet_ones_own_player_are_near() {
        // (Where the others are and how they go, and whether the second is near.)
        for (others, near) in [
            (vec![(1.1, 0.0, 2)], true),
            (vec![(3.0, 0.0, 2)], false),
            (vec![(3.0, -8.0, 2)], true),
            (vec![(3.0, 8.0, 2)], true),
            (vec![(3.0, -1.0, 2)], false),
            // Through a crate, or a third player; not through nothing.
            (vec![(1.1, 0.0, 0), (2.2, 0.0, 2)], true),
            (vec![(2.2, 0.0, 2), (1.1, 0.0, 3)], true),
            (vec![(1.1, 0.0, 0), (4.0, 0.0, 2)], false),
        ] {
            let bodies: Vec<_> = [(0.0, 0.0, 1)].into_iter().chain(others).collect();
            let (world, root, made) = scene(&bodies);
            let second = made[bodies.iter().position(|b| b.2 == 2).unwrap()];
            let found = within_reach(&world, root, 0.25);
            assert_eq!(found.contains(&second), near, "{bodies:?}");
            assert!(!found.contains(&made[0]) && found.iter().all(|&e| world.get::<PlayedBy>(e).is_some()));
        }
        // Side by side, as fast: as if they stood.
        let (world, root, _) = scene(&[(0.0, 7.0, 1), (2.0, 7.0, 2)]);
        assert!(within_reach(&world, root, 0.25).is_empty());
    }

    #[test]
    fn somebody_who_leaves_is_near_a_while_longer() {
        let (mut world, root, made) = scene(&[(0.0, 0.0, 1), (1.1, 0.0, 2)]);
        let mut near = Near::default();
        assert_eq!(near.look(&world, root, 0.1), HashSet::from([made[1]]));
        world.insert(made[1], WorldTransform(Mat4::from_translation(Vec3::X * 9.0)));
        let ticks = (1..100).find(|_| near.look(&world, root, 0.1).is_empty());
        assert_eq!(ticks, Some(AWAY as usize));
    }
}
