//! Who begins to touch whom (docs/design/collision.md §13): what behaviours
//! hear as `on_collision`.
//!
//! ```text
//!  sim Parallel: CollisionWorldKeeper ── Collision ──┐
//!                database load ── Query<…> ──────────┴▶ FindCollisions ── Collisions (COLLISIONS) ──▶ RunBehaviours
//! ```
//!
//! - **Two entities touch** when a [`KinematicBody`] met the other's collider
//!   as it moved ([`KinematicMotion::contacts`]), or when one is a **trigger**
//!   ([`Collider::trigger`]) the other is inside. One of them is always a
//!   body: a trigger lying on the floor doesn't hear of the floor.
//! - **Once each time:** both hear it in the step they begin to, and not
//!   again until they've parted. What touches is kept in the world, a
//!   [`Touching`] on the trigger or the body, so that a step gone back to
//!   finds it so, and a host's players what the host has.
//! - **Seen a step later:** the bodies moved at the end of the last step.

use glam::Mat4;
use bumpalo::collections::{CollectIn, Vec as BumpVec};
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Component, Entity, Query, Store, WorldTransform};
use okami_geometry::{Convex, Flow, Placed, QueryContext, QueryFilter};
use serde::{Deserialize, Serialize};

use crate::{COLLISION_WORLD, Collider, Collider2D, Collision, KinematicBody, KinematicMotion, effective_collider, flattened};

/// The tag of [`FindCollisions`]' output.
pub const COLLISIONS: Tag<Collisions> = Tag::named("okami_sim::collisions");

/// A body that touched something still does this near it, beside its
/// [`skin`](KinematicBody::skin) (world units): one sliding along a wall
/// meets it in some steps and not in others.
const NEAR: f32 = 0.02;

/// Who began to touch whom in this step.
#[derive(Debug, Default)]
pub struct Collisions(Vec<(Entity, Entity)>);

impl Collisions {
    /// Those `entity` began to touch.
    pub fn of(&self, entity: Entity) -> impl Iterator<Item = Entity> + '_ {
        let from = self.0.partition_point(|&(e, _)| e < entity);
        self.0[from..].iter().take_while(move |&&(e, _)| e == entity).map(|&(_, other)| other)
    }

    /// Every pair, both ways round, in order.
    pub fn iter(&self) -> impl Iterator<Item = (Entity, Entity)> + '_ {
        self.0.iter().copied()
    }
}

/// What touches this entity (on a trigger: what's inside it; on a body: what
/// it met), in order. Kept by [`FindCollisions`]; none: no component.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Touching(pub Vec<Entity>);

impl Component for Touching {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.0.iter_mut().for_each(|e| *e = map(*e));
        self.0.sort_unstable();
    }
}

type Colliding = (Option<Collider>, Option<Collider2D>, Option<WorldTransform>, Option<KinematicBody>, Option<KinematicMotion>, Option<Touching>);

/// Finds who began to touch whom since the last step ([`COLLISIONS`]), and
/// keeps who does ([`Touching`]).
#[derive(Ports, Default)]
pub struct FindCollisions {
    #[input(requests = COLLISION_WORLD)]
    pub collision: In<Collision>,
    #[input]
    pub entities: In<Query<Colliding>>,
    #[input]
    pub colliders: In<Query<(Collider,)>>,
    #[input]
    pub colliders_2d: In<Query<(Collider2D,)>>,
    #[input]
    pub bodies: In<Query<(KinematicBody,)>>,
    #[input]
    pub touched: In<Query<(Touching,)>>,
    #[output]
    pub touching: Out<Store<Touching>>,
    #[output(provides = COLLISIONS)]
    pub began: Out<Collisions>,
}

/// `collider`'s shape where it is, for a query (`None`: a mesh, terrain, or no shape at all).
fn placed(collider: &Collider, flat: bool, world: Mat4, grown: f32) -> Option<Placed> {
    let world = if flat { flattened(world) } else { world };
    let shape = match collider.shape.convex()? {
        Convex::Sphere { radius } => Convex::Sphere { radius: radius + grown },
        Convex::Capsule { half_height, radius } => Convex::Capsule { half_height, radius: radius + grown },
        Convex::Cuboid { half_extents } => Convex::Cuboid { half_extents: half_extents + grown },
        other => other,
    };
    shape.placed(world * collider.local())
}

#[okami_block::block]
impl Block for FindCollisions {
    fn process(&mut self, io: &Io) {
        let scratch = io.scratch();
        let (collision, entities) = (io.read(self.collision), io.read(self.entities));
        let view = entities.view();
        let mut began = io.write(self.began);
        began.0.clear();
        let Some(world) = view.world() else { return };
        // One under the other goes where it goes (a sword's trigger, and who holds it).
        let related = |a: Entity, b: Entity| {
            let above = |e: Entity| std::iter::successors(Some(e), |&e| world.get::<okami_ecs::Parent>(e).map(|p| p.get()));
            above(a).any(|e| e == b) || above(b).any(|e| e == a)
        };
        let pair = |a: Entity, b: Entity| if a < b { (a, b) } else { (b, a) };
        // By pair: those who touched, whoever kept it, and those who do.
        let mut before: BumpVec<(Entity, Entity)> = BumpVec::new_in(scratch);
        let mut now: BumpVec<(Entity, Entity)> = BumpVec::new_in(scratch);
        let mut touching = io.write(self.touching);
        // Triggers, bodies, and what touched something.
        let (colliders, colliders_2d, bodies, were) = (io.read(self.colliders), io.read(self.colliders_2d), io.read(self.bodies), io.read(self.touched));
        let (colliders, colliders_2d, bodies, were) = (colliders.view(), colliders_2d.view(), bodies.view(), were.view());
        let triggers = colliders.iter().filter(|(_, (c,))| c.trigger).map(|(e, _)| e);
        let triggers = triggers.chain(colliders_2d.iter().filter(|(_, (c,))| c.trigger).map(|(e, _)| e));
        let rest = bodies.iter().map(|(e, _)| e).chain(were.iter().map(|(e, _)| e));
        let mut all: BumpVec<Entity> = triggers.chain(rest).collect_in(scratch);
        all.sort_unstable();
        all.dedup();
        for entity in all {
            let Some((collider, flat, at, body, motion, touched)) = view.get(entity) else { continue };
            let touched = touched.map_or(&[][..], |t| &t.0);
            // (A step stepped again leaves local entities as they are, and the host's are as it says.)
            if world.is_left_alone(entity) || world.is_followed(entity) {
                continue;
            }
            before.extend(touched.iter().map(|&other| pair(entity, other)));
            let mut found: BumpVec<Entity> = BumpVec::new_in(scratch);
            if let Some((collider, flat)) = effective_collider(collider, flat) {
                // What's near its shape in its scene, of what it meets.
                let near = |grown: f32, each: &mut dyn FnMut(Entity)| {
                    // (Not placed yet, in the step it's made: it would be at the origin.)
                    let Some(shape) = at.and_then(|at| placed(&collider, flat, at.matrix(), grown)) else { return };
                    let filter = QueryFilter { layers: collider.layers.bits(), mask: collider.hits().bits(), exclude: Some(entity.to_bits()) };
                    collision.in_scene(world.scene_of(entity)).within().overlap(&shape, &mut QueryContext::new(filter), |part| {
                        part.last().map(Entity::from_bits).into_iter().for_each(&mut *each);
                        Flow::Continue
                    });
                };
                if collider.trigger {
                    near(0.0, &mut |other| {
                        let moves = body.is_some() || world.get::<KinematicBody>(other).is_some();
                        let there = world.get::<WorldTransform>(other).is_some();
                        if moves && there && !related(entity, other) {
                            found.push(other);
                        }
                    });
                } else if let (Some(body), Some(motion)) = (body, motion) {
                    found.extend(motion.contacts.iter().map(|c| c.other).filter(|&other| world.contains(other)));
                    if touched.iter().any(|other| !found.contains(other)) {
                        near(body.skin + NEAR, &mut |other| {
                            if touched.contains(&other) {
                                found.push(other);
                            }
                        });
                    }
                }
            }
            found.sort_unstable();
            found.dedup();
            now.extend(found.iter().map(|&other| pair(entity, other)));
            if found.is_empty() && !touched.is_empty() {
                touching.remove(entity);
            } else if found[..] != *touched {
                touching.set(entity, Touching(found.to_vec()));
            }
        }
        before.sort_unstable();
        now.sort_unstable();
        now.dedup();
        let new: BumpVec<(Entity, Entity)> = now.into_iter().filter(|pair| before.binary_search(pair).is_err()).collect_in(scratch);
        began.0.extend(new.iter().flat_map(|&(a, b)| [(a, b), (b, a)]));
        began.0.sort_unstable();
    }
}
