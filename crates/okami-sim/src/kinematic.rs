//! Kinematic bodies (docs/design/collision.md §11): an entity the game
//! moves by a **desired velocity**, which the collision world constrains.
//! Every surface the body touches, normal `n`, allows only `v · n ≥ 0`:
//! away from it or along it, never into it. What's left moves the body,
//! sliding along walls and floors; nothing pushes it (it's kinematic).
//!
//! ```text
//!  game blocks ── Store<KinematicBody> (velocity) ──▶ world
//!  sim Parallel: KinematicBody, Collider, Transform, KinematicMotion,
//!                Collision (COLLISION_WORLD), SimStep ──▶ MoveKinematicBodies
//!                MoveKinematicBodies ── Store<Transform>, Store<KinematicMotion>
//! ```
//!
//! - **Its shape is the entity's [`Collider`]**, a separate component (owner's
//!   decision); a body without one is skipped, warned once.
//! - **Gravity, jumping and acceleration are the game's** (owner: game
//!   gravity is often not physics gravity): the game reads
//!   [`KinematicMotion`] (what the velocity became, whether it's on the
//!   ground) and sets the next velocity.
//! - **Its `Transform` is the solver's**: a game block writing the same
//!   entity's `Transform` the same step would race it (last writer wins).
//! - **The world is a step behind**, as for every query: each body moves
//!   against the world as the step began, its own collider left out. Two
//!   bodies moving into each other the same step may overlap a little; the
//!   next step pushes them apart.

use std::collections::HashSet;

use glam::{Mat4, Vec3};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Component, Entity, Parent, Query, Store, WorldTransform};
use okami_geometry::{CollisionWorld, Contact, Flow, Hit, Placed, QueryContext, QueryFilter, Ray};
use okami_visual::Transform;
use serde::{Deserialize, Serialize};

use crate::{COLLISION_WORLD, Collider, Collision, SIM_STEP, SimStep};

/// A body the game moves by a desired velocity, constrained by the
/// collision world (see the module docs). Needs a [`Collider`] beside it.
///
/// In a scene file:
///
/// ```toml
/// [entity.KinematicBody]
/// velocity = [0.0, 0.0, 0.0]   # what the game asks for, world units per second
/// max_slope = 45.0             # the steepest ground it walks on, in degrees
/// step_height = 0.3            # the highest ledge it steps up, and snaps down to the ground by
/// skin = 0.01                  # the gap it keeps from what it touches
/// up = [0.0, 1.0, 0.0]         # which way is up, for ground and slopes
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct KinematicBody {
    pub velocity: Vec3,
    pub max_slope: f32,
    pub step_height: f32,
    pub skin: f32,
    pub up: Vec3,
}

impl Default for KinematicBody {
    fn default() -> Self {
        Self { velocity: Vec3::ZERO, max_slope: 45.0, step_height: 0.3, skin: 0.01, up: Vec3::Y }
    }
}

impl Component for KinematicBody {}

/// What a [`KinematicBody`]'s step did, written by [`MoveKinematicBodies`]:
/// for the game to set the next velocity from.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct KinematicMotion {
    /// The desired velocity with what blocked it taken out (landing on a
    /// floor takes out the fall; a wall, the push into it).
    pub velocity: Vec3,
    /// How far it really moved this step, in the world.
    pub moved: Vec3,
    /// Standing on ground no steeper than `max_slope`.
    pub grounded: bool,
    /// That ground's normal (zero when not grounded).
    pub ground_normal: Vec3,
    /// How many surfaces stopped or turned it this step.
    pub touched: u32,
}

impl Component for KinematicMotion {}

/// How many times a move slides along what it hits before giving up.
const MAX_SLIDES: usize = 4;
/// How many times it pushes itself out of what it overlaps.
const MAX_PUSHES: usize = 4;
/// An edge holds the body up only if it touches no further than about 75°
/// from straight under it (the contact normal's up part at least this):
/// a rounded foot on a ledge's rim stands; one past it, grazing the rim
/// with its side, slips off.
const EDGE_SUPPORT: f32 = 0.25;

/// One body's step against `world`: `shape` its collider as the step began,
/// `filter` what it meets (itself left out), `was_grounded` from its last
/// step. Returns its world displacement and what happened. Plain: no ECS.
pub fn move_body(
    world: &CollisionWorld,
    shape: &Placed,
    filter: QueryFilter,
    body: &KinematicBody,
    was_grounded: bool,
    dt: f32,
) -> KinematicMotion {
    let mut cx = QueryContext::new(filter);
    let up = body.up.try_normalize().unwrap_or(Vec3::Y);
    let skin = if body.skin.is_finite() { body.skin.max(1e-3) } else { 0.01 };
    let cos_slope = body.max_slope.clamp(0.0, 90.0).to_radians().cos();
    let walkable = |n: Vec3| n.dot(up) >= cos_slope - 1e-4;
    let solver = Solver { world, shape, up, skin, walkable: &walkable };
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    let desired = if body.velocity.is_finite() { body.velocity } else { Vec3::ZERO };

    // Out of anything it's in (a step behind, something may have moved into it).
    let start = solver.push_out(Vec3::ZERO, &mut cx);
    let mut slid = solver.slide(start, desired * dt, desired, &mut cx);

    // Blocked while walking on the ground: try stepping up onto what stopped it.
    let step = body.step_height.max(0.0);
    let flat = |v: Vec3| v - up * v.dot(up);
    if was_grounded && step > 0.0 && slid.blocked_by_wall {
        let wanted = flat(desired * dt);
        if let Some(stepped) = solver.step_up(start, wanted, desired, step, &mut cx)
            && flat(stepped.offset - start).length() > flat(slid.offset - start).length() + 1e-5
        {
            slid = stepped;
        }
    }

    // Ground: a short cast down; walking off a slope or a ledge no higher
    // than a step snaps back down to it.
    let mut offset = slid.offset;
    let mut ground = solver.ground(offset, 2.0 * skin, &mut cx);
    if ground.is_none()
        && was_grounded
        && step > 0.0
        && slid.velocity.dot(up) <= 1e-4
        && let Some(below) = solver.land(offset, step + skin, &mut cx)
    {
        offset -= up * (below.down - skin).max(0.0);
        ground = Some(below.normal);
    }
    let mut velocity = slid.velocity;
    if let Some(n) = ground {
        // Resting on it: nothing more into it.
        velocity -= n * velocity.dot(n).min(0.0);
    }
    KinematicMotion {
        velocity,
        moved: offset,
        grounded: ground.is_some(),
        ground_normal: ground.unwrap_or(Vec3::ZERO),
        touched: slid.touched,
    }
}

/// Walkable ground found below: its face's normal, a point on that face,
/// and how far down the body would go to rest on it.
#[derive(Clone, Copy, Debug)]
struct Ground {
    normal: Vec3,
    point: Vec3,
    down: f32,
}

/// A move's end: where it got to, the velocity left, what it hit.
#[derive(Clone, Copy, Debug)]
struct Slid {
    offset: Vec3,
    velocity: Vec3,
    touched: u32,
    /// Stopped by something too steep to walk on.
    blocked_by_wall: bool,
}

struct Solver<'a> {
    world: &'a CollisionWorld,
    shape: &'a Placed,
    up: Vec3,
    skin: f32,
    walkable: &'a dyn Fn(Vec3) -> bool,
}

impl Solver<'_> {
    /// Out of whatever the shape at `offset` overlaps: the deepest contact
    /// each time (a mesh's internal edges report shallower, tilted ones
    /// beside the real one), to `skin` away.
    fn push_out(&self, mut offset: Vec3, cx: &mut QueryContext) -> Vec3 {
        for _ in 0..MAX_PUSHES {
            let mut deepest: Option<Contact> = None;
            self.world.contacts(&self.shape.translated(offset), cx, |_, c| {
                if c.depth > 1e-5 && deepest.is_none_or(|d| c.depth > d.depth) {
                    deepest = Some(c);
                }
                Flow::Continue
            });
            let Some(c) = deepest else { break };
            offset += c.normal * (c.depth + self.skin);
        }
        offset
    }

    /// The first thing the shape at `offset` meets moving by `motion`.
    fn cast_hit(&self, offset: Vec3, motion: Vec3, cx: &mut QueryContext) -> Option<Hit> {
        if motion.length() < 1e-7 {
            return None;
        }
        self.world.shape_cast(&self.shape.translated(offset), motion, 1.0, cx)
    }

    /// [`cast_hit`](Self::cast_hit): its normal and how far along the
    /// motion (world units).
    fn cast(&self, offset: Vec3, motion: Vec3, cx: &mut QueryContext) -> Option<(Vec3, f32)> {
        let hit = self.cast_hit(offset, motion, cx)?;
        Some((hit.normal, hit.t * motion.length()))
    }

    /// The face under a contact, its normal and a point on it: a cast
    /// meeting an edge (a rounded foot on a ledge's rim) reports a tilted
    /// normal, though what it stands on is the flat top beyond it. A short
    /// ray straight down just past the contact, away from the body's
    /// middle, finds that face.
    fn face(&self, offset: Vec3, hit: &Hit, cx: &mut QueryContext) -> (Vec3, Vec3) {
        let middle = self.shape.translated(offset).bounds().center();
        let away = hit.point - middle;
        let out = (away - self.up * away.dot(self.up)).try_normalize().unwrap_or(Vec3::ZERO);
        let from = hit.point + out * 0.01 + self.up * 0.05;
        match self.world.raycast(Ray::new(from, -self.up), 0.1, cx) {
            Some(face) => (face.normal, face.point),
            None => (hit.normal, hit.point),
        }
    }

    /// Walkable ground under the shape at `offset` within `reach`.
    fn land(&self, offset: Vec3, reach: f32, cx: &mut QueryContext) -> Option<Ground> {
        let hit = self.cast_hit(offset, -self.up * reach, cx)?;
        if hit.normal.dot(self.up) < EDGE_SUPPORT {
            return None;
        }
        let (normal, point) = self.face(offset, &hit, cx);
        (self.walkable)(normal).then_some(Ground { normal, point, down: hit.t * reach })
    }

    /// Ground under the shape at `offset` within `reach`.
    fn ground(&self, offset: Vec3, reach: f32, cx: &mut QueryContext) -> Option<Vec3> {
        self.land(offset, reach, cx).map(|g| g.normal)
    }

    /// Moves by `motion` from `offset`, sliding along what it hits: each
    /// surface's constraint (`v · n ≥ 0`) clips what's left of the motion,
    /// and the velocity. A surface too steep to walk on is a wall while the
    /// move isn't falling: its normal is laid flat, so it isn't climbed.
    fn slide(&self, mut offset: Vec3, motion: Vec3, velocity: Vec3, cx: &mut QueryContext) -> Slid {
        let mut remaining = motion;
        let mut velocity = velocity;
        let mut planes: Vec<Vec3> = Vec::with_capacity(MAX_SLIDES);
        let mut blocked_by_wall = false;
        for _ in 0..MAX_SLIDES {
            let len = remaining.length();
            if len < 1e-7 {
                break;
            }
            let dir = remaining / len;
            let Some((normal, dist)) = self.cast(offset, remaining, cx) else {
                offset += remaining;
                remaining = Vec3::ZERO;
                break;
            };
            // Stop `skin` short of it, measured along its normal.
            let into = -dir.dot(normal);
            let back = if into > 1e-3 { self.skin / into } else { self.skin };
            let travel = (dist - back).max(0.0);
            offset += dir * travel;
            let mut n = normal;
            if !(self.walkable)(n) && n.dot(self.up) > 0.0 && remaining.dot(self.up) >= -1e-6 {
                blocked_by_wall = true;
                n = (n - self.up * n.dot(self.up)).try_normalize().unwrap_or(n);
            } else if !(self.walkable)(n) {
                blocked_by_wall |= n.dot(self.up).abs() < 0.5;
            }
            planes.push(n);
            remaining = clip(remaining - dir * travel, &planes);
            velocity = clip(velocity, &planes);
        }
        if remaining.length() >= 1e-7 {
            // Out of slides: what's left is lost (cornered).
            velocity = clip(velocity, &planes);
        }
        Slid { offset, velocity, touched: planes.len() as u32, blocked_by_wall }
    }

    /// Up by at most `step`, across by `across`, back down onto walkable
    /// ground no more than `step` above the ground it stands on now:
    /// `None` if there's none. (Measured face to face: a rounded foot
    /// catching a higher ledge's rim mustn't climb it stage by stage.)
    fn step_up(&self, start: Vec3, across: Vec3, velocity: Vec3, step: f32, cx: &mut QueryContext) -> Option<Slid> {
        let standing = self.land(start, 2.0 * self.skin + 1e-3, cx)?;
        let rise = match self.cast(start, self.up * step, cx) {
            Some((_, dist)) => (dist - self.skin).max(0.0),
            None => step,
        };
        if rise < 1e-4 {
            return None;
        }
        let raised = start + self.up * rise;
        let flat_velocity = velocity - self.up * velocity.dot(self.up);
        let moved = self.slide(raised, across, flat_velocity, cx);
        let onto = self.land(moved.offset, rise + self.skin, cx)?;
        if (onto.point - standing.point).dot(self.up) > step + 1e-3 {
            return None;
        }
        let landed = moved.offset - self.up * (onto.down - self.skin).max(0.0);
        Some(Slid { offset: landed, velocity: velocity - self.up * velocity.dot(self.up).min(0.0), ..moved })
    }
}

/// `v` with every plane's constraint (`v · n ≥ 0`) met, as little changed as
/// can be: along one plane, along the crease of two, or nothing.
fn clip(v: Vec3, planes: &[Vec3]) -> Vec3 {
    const EPS: f32 = 1e-6;
    let meets = |p: Vec3| planes.iter().all(|n| p.dot(*n) >= -EPS);
    if meets(v) {
        return v;
    }
    for &n in planes {
        let p = v - n * v.dot(n).min(0.0);
        if meets(p) {
            return p;
        }
    }
    for (i, &a) in planes.iter().enumerate() {
        for &b in &planes[i + 1..] {
            let Some(dir) = a.cross(b).try_normalize() else { continue };
            let p = dir * v.dot(dir);
            if meets(p) {
                return p;
            }
        }
    }
    Vec3::ZERO
}

type BodyQuery =
    Query<(KinematicBody, Option<Collider>, Transform, Option<WorldTransform>, Option<Parent>, Option<KinematicMotion>)>;

/// Moves every [`KinematicBody`] by its desired velocity, constrained by the
/// collision world ([`move_body`]); writes its `Transform` (its parent's
/// space) and its [`KinematicMotion`].
#[derive(Ports, Default)]
pub struct MoveKinematicBodies {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input(requests = COLLISION_WORLD)]
    pub collision: In<Collision>,
    #[input]
    pub bodies: In<BodyQuery>,
    #[input]
    pub parents: In<Query<(WorldTransform,)>>,
    #[output]
    pub transforms: Out<Store<Transform>>,
    #[output]
    pub motions: Out<Store<KinematicMotion>>,
    /// Bodies warned about having no `Collider`, so once each.
    #[state]
    warned: HashSet<Entity>,
}

impl Block for MoveKinematicBodies {
    fn process(&mut self, io: &Io) {
        let dt = io.read(self.step).dt;
        let (bodies, parents, collision) = (io.read(self.bodies), io.read(self.parents), io.read(self.collision));
        let parents = parents.view();
        let (mut transforms, mut motions) = (io.write(self.transforms), io.write(self.motions));
        for (entity, (body, collider, transform, world, parent, last)) in bodies.view().iter() {
            let Some(collider) = collider else {
                if self.warned.insert(entity) {
                    log::warn!("kinematic: entity {entity:?} has a KinematicBody but no Collider: skipped");
                }
                continue;
            };
            self.warned.remove(&entity);
            let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
            let Some(shape) = collider.shape.convex().and_then(|c| c.placed(world * collider.local())) else { continue };
            let filter = QueryFilter { layers: collider.layers, mask: collider.mask, exclude: Some(entity.to_bits()) };
            let was_grounded = last.is_some_and(|m| m.grounded);
            let motion = move_body(collision.world(), &shape, filter, body, was_grounded, dt);
            if motion.moved != Vec3::ZERO {
                // The move is in the world; the Transform is in the parent's space.
                let parent_world = parent
                    .and_then(|p| parents.get(p.get()))
                    .map_or(Mat4::IDENTITY, |(w,)| w.matrix());
                let local = parent_world.inverse().transform_vector3(motion.moved);
                if local.is_finite() {
                    transforms.set(entity, Transform { translation: transform.translation + local, ..*transform });
                }
            }
            motions.set(entity, motion);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_geometry::{Convex, CollisionWorldDelta, NodeCollider, Owner};

    const LEVEL: u64 = 1;

    /// A level: a floor (top at y 0) from x −10 to 10, a wall at x 3 (its
    /// face at x 2.5), a ramp of `ramp` degrees rising along −x from x −2,
    /// and a ledge `ledge` high at z 2 to 3, from x −1 to the wall.
    fn level(ramp: f32, ledge: f32) -> CollisionWorld {
        let mut world = CollisionWorld::new();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(LEVEL);
        let cuboid = |h: Vec3| NodeCollider::Primitive(Convex::Cuboid { half_extents: h });
        delta.set(LEVEL, 10, cuboid(Vec3::new(10.0, 0.5, 10.0)), at(0.0, -0.5, 0.0), 1, u32::MAX, Owner::Sim);
        delta.set(LEVEL, 11, cuboid(Vec3::new(0.5, 2.0, 10.0)), at(3.0, 2.0, 0.0), 1, u32::MAX, Owner::Sim);
        // A slab turned about z, its top face through (−2, 0, 0) rising to −x.
        let turn = Mat4::from_rotation_z(-ramp.to_radians());
        let slab = Mat4::from_translation(Vec3::new(-2.0, 0.0, 0.0)) * turn * Mat4::from_translation(Vec3::new(-3.0, -0.5, 0.0));
        delta.set(LEVEL, 12, cuboid(Vec3::new(3.0, 0.5, 1.0)), slab, 1, u32::MAX, Owner::Sim);
        delta.set(LEVEL, 13, cuboid(Vec3::new(1.75, ledge * 0.5, 0.5)), at(0.75, ledge * 0.5, 2.5), 1, u32::MAX, Owner::Sim);
        world.apply(&delta, |r| panic!("{r:?}"));
        world
    }

    fn at(x: f32, y: f32, z: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(x, y, z))
    }

    /// A capsule 1.6 tall (radius 0.3), its feet at `feet`.
    fn capsule(feet: Vec3) -> Placed {
        Convex::Capsule { half_height: 0.5, radius: 0.3 }.placed(Mat4::from_translation(feet + Vec3::Y * 0.8)).unwrap()
    }

    fn step(world: &CollisionWorld, feet: Vec3, velocity: Vec3, grounded: bool, dt: f32) -> KinematicMotion {
        let body = KinematicBody { velocity, ..KinematicBody::default() };
        move_body(world, &capsule(feet), QueryFilter::default(), &body, grounded, dt)
    }

    /// Steps a body from `feet` for `steps` steps of `dt`, its velocity from
    /// `velocity` plus the game's gravity: where its feet end, and its last motion.
    fn walk(world: &CollisionWorld, mut feet: Vec3, velocity: Vec3, steps: usize) -> (Vec3, KinematicMotion) {
        let mut motion = KinematicMotion::default();
        for _ in 0..steps {
            let fall = if motion.grounded { 0.0 } else { motion.velocity.y - 9.8 * 0.05 };
            motion = step(world, feet, Vec3::new(velocity.x, fall, velocity.z), motion.grounded, 0.05);
            feet += motion.moved;
        }
        (feet, motion)
    }

    #[test]
    fn a_body_falls_onto_the_floor_and_rests_a_skin_above_it() {
        let world = level(20.0, 0.2);
        let (feet, motion) = walk(&world, Vec3::new(0.0, 2.0, -3.0), Vec3::ZERO, 40);
        assert!(motion.grounded && motion.ground_normal.abs_diff_eq(Vec3::Y, 1e-4), "{motion:?}");
        assert!((feet.y - 0.01).abs() < 2e-3, "a skin above the floor: {feet}");
        assert!(motion.velocity.y.abs() < 1e-4, "the fall taken out: {motion:?}");
    }

    #[test]
    fn a_wall_takes_out_only_the_push_into_it() {
        let world = level(20.0, 0.2);
        // Feet on the floor, 0.3 from the wall's face (capsule radius 0.3), going +x and +z.
        let feet = Vec3::new(2.0, 0.01, -3.0);
        let motion = step(&world, feet, Vec3::new(2.0, 0.0, 1.0), true, 0.5);
        assert!(motion.velocity.x.abs() < 1e-4 && (motion.velocity.z - 1.0).abs() < 1e-4, "{motion:?}");
        assert!(feet.x + motion.moved.x <= 2.2 && (motion.moved.z - 0.5).abs() < 1e-3, "slid along it: {motion:?}");
        assert!(motion.grounded && motion.touched >= 1);
    }

    #[test]
    fn a_corner_stops_it() {
        // Where the wall (its face at x 2.5) meets a ledge too high to step
        // (its side at z 2): pushed into both, nothing is left.
        let world = level(20.0, 2.0);
        let feet = Vec3::new(2.19, 0.01, 1.69);
        let motion = step(&world, feet, Vec3::new(1.0, 0.0, 1.0), true, 0.5);
        assert!(motion.moved.length() < 0.02 && motion.velocity.length() < 1e-4, "{motion:?}");
        assert_eq!(motion.touched, 2);
    }

    #[test]
    fn it_walks_up_a_gentle_ramp_but_not_a_steep_one() {
        let gentle = level(20.0, 0.2);
        let (feet, motion) = walk(&gentle, Vec3::new(-1.0, 0.01, 0.0), Vec3::new(-2.0, 0.0, 0.0), 40);
        // 4 along at 20°: about 1.1 up (the capsule's round foot meets it a little later).
        assert!(feet.x < -4.5 && feet.y > 0.8, "up the ramp: {feet}");
        assert!(motion.grounded && motion.ground_normal.y < 0.99, "on the slope: {motion:?}");

        let steep = level(60.0, 0.2);
        let (feet, _) = walk(&steep, Vec3::new(-1.0, 0.01, 0.0), Vec3::new(-2.0, 0.0, 0.0), 40);
        assert!(feet.y < 0.2 && feet.x > -2.2, "a wall: {feet}");
    }

    #[test]
    fn it_steps_up_a_low_ledge_but_not_a_high_one() {
        let low = level(20.0, 0.2);
        let (feet, motion) = walk(&low, Vec3::new(0.0, 0.01, 1.0), Vec3::new(0.0, 0.0, 1.0), 30);
        assert!(feet.z > 2.2 && (feet.y - 0.21).abs() < 0.02, "on the ledge: {feet}");
        assert!(motion.grounded);

        let high = level(20.0, 0.5);
        let (feet, _) = walk(&high, Vec3::new(0.0, 0.01, 1.0), Vec3::new(0.0, 0.0, 1.0), 20);
        assert!(feet.z < 1.71 && feet.y < 0.05, "stopped at its side: {feet}");
    }

    #[test]
    fn walking_off_a_low_ledge_snaps_down_but_running_off_a_high_one_falls() {
        let low = level(20.0, 0.2);
        // On the ledge, walking off its far side (+z past 3).
        let (feet, motion) = walk(&low, Vec3::new(0.0, 0.21, 2.5), Vec3::new(0.0, 0.0, 1.0), 30);
        assert!(feet.z > 3.5 && (feet.y - 0.01).abs() < 0.02 && motion.grounded, "down on the floor: {feet}");
        let high = level(20.0, 0.5);
        let start = Vec3::new(0.0, 0.51, 2.5);
        let motion = step(&high, start + Vec3::Z * 0.75, Vec3::new(0.0, 0.0, 1.0), true, 0.05);
        assert!(!motion.grounded && motion.moved.y.abs() < 1e-4, "off the edge, not snapped 0.5 down: {motion:?}");
    }

    #[test]
    fn a_body_in_the_floor_is_pushed_out() {
        let world = level(20.0, 0.2);
        let motion = step(&world, Vec3::new(0.0, -0.1, -3.0), Vec3::ZERO, false, 0.05);
        assert!((motion.moved.y - 0.11).abs() < 2e-3 && motion.grounded, "{motion:?}");
    }

    #[test]
    fn constraints_clip_as_little_as_they_can() {
        let floor = Vec3::Y;
        let wall = Vec3::NEG_X;
        assert_eq!(clip(Vec3::new(1.0, -1.0, 2.0), &[floor]), Vec3::new(1.0, 0.0, 2.0));
        assert_eq!(clip(Vec3::new(1.0, -1.0, 2.0), &[floor, wall]), Vec3::new(0.0, 0.0, 2.0));
        assert_eq!(clip(Vec3::new(-1.0, 1.0, 0.0), &[floor, wall]), Vec3::new(-1.0, 1.0, 0.0), "away: kept");
        assert_eq!(clip(Vec3::new(0.0, 0.0, 1.0), &[Vec3::NEG_Z, Vec3::Z]), Vec3::ZERO);
    }
}
