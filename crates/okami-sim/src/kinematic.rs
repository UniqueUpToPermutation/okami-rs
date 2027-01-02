//! Kinematic bodies (docs/design/collision.md §11): an entity the game
//! moves by a **desired velocity**, which the collision world constrains.
//! Every surface the body touches, normal `n`, allows only `v · n ≥ 0`:
//! away from it or along it, never into it. What's left moves the body,
//! sliding along walls and floors.
//!
//! ```text
//!  game blocks ── Out<BodyCommands> (velocity changes, teleports) ──┐
//!  KinematicBody, Collider, Transform, KinematicMotion,               │ linked to it,
//!  Collision (COLLISION_WORLD), SimStep ──▶ MoveKinematicBodies ◀─────┘ this step
//!  MoveKinematicBodies ── Store<Transform>, Store<KinematicMotion>, Store<KinematicBody>
//! ```
//!
//! - **Velocities go to the solver, not the world** (owner, 2026-12-22): a
//!   game block changes a body's velocity by a [`BodyCommands`] output,
//!   linked straight to [`MoveKinematicBodies`], which runs after every
//!   sender and moves the body by it **the same step**. (Through a
//!   `Store<KinematicBody>`, a velocity would land at the end of the step
//!   and move the body only the next: a step late, and a game reading
//!   [`KinematicMotion`] would see the move of the velocity before last.)
//! - **Commands are changes, and they add up**: `add_velocity(entity, dv)`
//!   from any number of blocks, summed onto the body's velocity, so a
//!   platform's push and the player's run don't fight. To ask for a
//!   velocity, add what it lacks: `want - body.velocity`.
//! - **`KinematicBody::velocity` is the solver's record**: the velocity
//!   the body goes at, what blocked it taken out (written each step); a
//!   scene file's is where it starts. Games read it, and don't write it.
//!
//! - **Its shape is the entity's [`Collider`]**, a separate component (owner's
//!   decision); a body without one is skipped, warned once. Only that
//!   collider meets things: the body's solid children are left out of its
//!   queries, and of every other body's.
//! - **Gravity, jumping and acceleration are the game's** (owner: game
//!   gravity is often not physics gravity): the game reads
//!   [`KinematicMotion`] (what the velocity became, whether it's on the
//!   ground, what it hit and how hard) and sets the next velocity.
//! - **Its `Transform` is the solver's**: a game block writing the same
//!   entity's `Transform` the same step would race it (last writer wins).
//!   To put a body somewhere (a respawn), `teleport(entity, to)`: the
//!   solver puts it there this step instead of moving it.
//! - **Bodies meet each other by mass** ([`KinematicBody::mass`]): where two
//!   overlap, each moves its share of the overlap by its inverse mass, so a
//!   heavy body shoves a light one and one of infinite mass (an elevator)
//!   goes where it's sent. The level counts as infinite mass.
//!
//! A step ([`move_bodies`]) goes:
//!
//! 1. **Each body alone**, against the collision world without any body in
//!    it: carried by what it stood on, out of what it's in, slid along what
//!    it meets, stepped up ledges, snapped down to the ground. A body of
//!    infinite mass moves exactly by its velocity instead. What carries goes
//!    first, so a rider moves by what it does in this very step: on somebody
//!    who jumps, it stays on their head.
//! 2. **The contact solve**: overlaps between bodies (where each is this
//!    step), and with the level, shared by inverse mass, a few rounds (a
//!    crate against a wall weighs as much as the wall), each round from the
//!    last round's places (Jacobi: no body goes first); then out of the
//!    level once more.
//! 3. **Ground and crushing**: the ground under each body (the level, or
//!    another body: it will carry it next step), and whether it's caught
//!    between things of infinite mass (crushed: the game decides).
//!
//! **On a client** a body that's as the host says ([`World::is_followed`]) is a
//! wall: what it does isn't stepped here, so it stands still, and gives way to
//! nobody until the host says so. (Another *player's* near one's own is stepped here
//! too: [`near`](crate::near).)
//!
//! **An animation's tracks** of a body's `Transform` have it while the animation goes on
//! ([`LAID`]): it goes where they say, through anything, as a body of infinite mass does, and
//! whoever stands on it rides along. What the game tells it meanwhile counts for nothing.
//!
//! It never writes the collision world: that changes between steps, as
//! everywhere.

use std::collections::{HashMap, HashSet};

use glam::{Mat4, Vec3};
use std::{any::TypeId, sync::Arc};

use okami_block::{
    Block, In, InterfaceKind, Io, Mark, Marked, Merge, MergeMode, Out, Phase, PortType, Ports, Registrar, Tag, Unlinked,
};
use okami_ecs::{Children, Component, Entity, Jump, Name, Parent, Query, Store, World, WorldTransform};
use okami_geometry::{
    Contact, Flow, Hit, Placed, QueryContext, QueryFilter, Ray, Within, contact, shape_cast,
};
use okami_visual::Transform;
use serde::{Deserialize, Serialize};

use crate::{COLLISION_WORLD, Collider, Collider2D, Collision, LAID, LaidOut, SIM_STEP, SimStep, effective_collider, flattened};

/// A body the game moves by a desired velocity, constrained by the
/// collision world and by other bodies, by mass (see the module docs).
/// Needs a [`Collider`] beside it.
///
/// In a scene file:
///
/// ```toml
/// [entity.KinematicBody]
/// velocity = [0.0, 0.0, 0.0]   # where it starts, world units per second (then the solver's)
/// mass = 80.0                  # against other bodies; inf for an elevator (nothing diverts it)
/// max_slope = 45.0             # the steepest ground it walks on, in degrees
/// step_height = 0.3            # the highest ledge it steps up, and snaps down to the ground by
/// skin = 0.01                  # the gap it keeps from what it touches
/// up = [0.0, 1.0, 0.0]         # which way is up, for ground and slopes
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, okami_ecs::Component)]
#[serde(deny_unknown_fields, default)]
pub struct KinematicBody {
    /// The velocity it goes at: the solver's record (what blocked it
    /// taken out), changed by the game only through [`BodyCommands`]; a
    /// write to it is overwritten by the solver's.
    pub velocity: Vec3,
    /// How hard it is to move: two overlapping bodies each move a share of
    /// the overlap by their inverse mass. `inf` (valid TOML): nothing moves
    /// it, and it moves exactly by its velocity, through the level too
    /// (an elevator, a platform on a path). A heavy character that still
    /// stops at walls wants a large finite mass. Zero, negative or NaN
    /// count as 1.
    pub mass: f32,
    pub max_slope: f32,
    pub step_height: f32,
    pub skin: f32,
    pub up: Vec3,
}

impl Default for KinematicBody {
    fn default() -> Self {
        Self { velocity: Vec3::ZERO, mass: 1.0, max_slope: 45.0, step_height: 0.3, skin: 0.01, up: Vec3::Y }
    }
}

impl KinematicBody {
    /// `1 / mass`: zero for infinite mass (see [`mass`](Self::mass)).
    pub fn inverse_mass(&self) -> f32 {
        if self.mass.is_nan() || self.mass <= 0.0 { 1.0 } else { 1.0 / self.mass }
    }
}


/// What a game block tells kinematic bodies this step: an output any
/// number of blocks have (`#[output] pub bodies: Out<BodyCommands>`),
/// each linked to [`MoveKinematicBodies`] (by [`BodyCommandLinks`]), which
/// runs after them and carries them out the same step. Each step starts
/// empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BodyCommands {
    commands: Vec<(Entity, BodyCommand)>,
}

/// One of [`BodyCommands`]'.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BodyCommand {
    /// Added to the body's velocity this step (every block's summed).
    AddVelocity(Vec3),
    /// Put the body at this translation (its `Transform`'s: its parent's
    /// space) this step instead of moving it; its [`KinematicMotion`]
    /// starts over (still, not on the ground). Its velocity is kept (with
    /// this step's changes). Two in a step: the last linked wins.
    Teleport(Vec3),
}

impl BodyCommands {
    /// Changes `entity`'s velocity by `change` this step, with every other
    /// block's changes.
    pub fn add_velocity(&mut self, entity: Entity, change: Vec3) -> &mut Self {
        if change != Vec3::ZERO {
            self.commands.push((entity, BodyCommand::AddVelocity(change)));
        }
        self
    }

    /// Puts `entity` at `to` (in its parent's space) this step.
    pub fn teleport(&mut self, entity: Entity, to: Vec3) -> &mut Self {
        self.commands.push((entity, BodyCommand::Teleport(to)));
        self
    }

    pub(crate) fn push(&mut self, entity: Entity, command: BodyCommand) {
        self.commands.push((entity, command));
    }

    /// The commands, in the order given.
    pub fn iter(&self) -> impl Iterator<Item = &(Entity, BodyCommand)> {
        self.commands.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

/// Many blocks write one: drained into the solver's.
impl Merge for BodyCommands {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        self.commands.clear();
    }
    /// Never called: copying isn't supported (see `supports`).
    fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
    fn drain(&mut self, other: &mut Self) {
        self.commands.append(&mut other.commands);
    }
}

/// Marked, so [`BodyCommandLinks`] finds every block's.
impl Marked for BodyCommands {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<BodyCommands>(), info: Arc::new(PortType::merging::<BodyCommands>()) }
    }
}

/// Links every block's unlinked `Out<BodyCommands>` in a workstream's
/// Parallel phase to its unlinked `In<BodyCommands>`
/// ([`MoveKinematicBodies`]'): blocks command bodies without a tag, as many
/// as like. A late block; it does nothing when it runs.
#[derive(Default)]
pub struct BodyCommandLinks;

impl Ports for BodyCommandLinks {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "Links every block's kinematic body commands to the block that moves the bodies."
    }
}

#[okami_block::block]
impl Block for BodyCommandLinks {
    fn register_late(&mut self, r: &mut Registrar<'_>, unlinked: &[Unlinked]) {
        let of = |kind: InterfaceKind| {
            unlinked
                .iter()
                .filter(move |u| u.kind == kind && u.phase == Some(Phase::Parallel))
                .filter(|u| u.type_id == TypeId::of::<BodyCommands>())
        };
        for to in of(InterfaceKind::In) {
            for from in of(InterfaceKind::Out) {
                // Same type, so this can't fail but for a bug: never panic in a build.
                let _ = r.connect_late(from.port, to.port);
            }
        }
    }
}

/// What a [`KinematicBody`]'s step did, written by [`MoveKinematicBodies`]:
/// for the game to set the next velocity from.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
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
    /// The body it stands on, if the ground is another kinematic body: it
    /// carries this one by its move next step (an elevator, a platform).
    pub ground: Option<Entity>,
    /// How many surfaces of the level stopped or turned it this step.
    pub touched: u32,
    /// What it met this step, one each (the hardest hit).
    pub contacts: Vec<KinematicContact>,
    /// Caught between things nothing moves (the level, bodies of infinite
    /// mass), still inside one: an elevator pressing it into a ceiling.
    /// The solver can't help; the game decides (see `contacts`' `crushing`).
    pub crushed: bool,
}

impl Component for KinematicMotion {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.ground = self.ground.map(&mut *map);
        for c in &mut self.contacts {
            c.other = map(c.other);
        }
    }
}

/// This step's motions, from [`MoveKinematicBodies`] ([`BODY_MOTIONS`]): in the
/// world only at the end of the step, here at once.
#[derive(Debug, Clone, Default)]
pub struct BodyMotions(pub HashMap<Entity, KinematicMotion>);

/// How each body moved **this** step: what a block that places something by it
/// asks for, to run after the bodies have moved.
pub const BODY_MOTIONS: Tag<BodyMotions> = Tag::named("okami_sim::body_motions");

/// Something a body met in its step ([`KinematicMotion::contacts`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KinematicContact {
    /// The entity whose collider it met (a body, or a piece of the level).
    pub other: Entity,
    /// From `other` towards this body (unit length).
    pub normal: Vec3,
    /// How bad the collision was: the impulse, `μ · how fast they closed
    /// along the normal`, `μ = m₁m₂/(m₁+m₂)` (the reduced mass; against
    /// the level or infinite mass, the body's own). Closing speeds are the
    /// bodies' last-step moves, so pressing against something that already
    /// stopped you is 0; landing from a fall is your mass times its speed.
    pub impulse: f32,
    /// This is one of the things crushing it ([`KinematicMotion::crushed`]).
    pub crushing: bool,
}

/// One body for [`move_bodies`].
#[derive(Debug, Clone, Copy)]
pub struct BodyInput {
    /// What other bodies' contacts call it (its entity's bits).
    pub id: u64,
    /// Its collider, as the step began.
    pub shape: Placed,
    /// Its collider's layers and mask: two bodies meet if each one's mask
    /// shares a bit with the other's layers.
    pub layers: u32,
    pub mask: u32,
    pub body: KinematicBody,
    /// From its last step: on the ground, and its velocity (`moved / dt`),
    /// for impulses.
    pub was_grounded: bool,
    pub was_velocity: Vec3,
    /// The body it stood on after its last step ([`id`](Self::id)): it rides along with what that
    /// one does in **this** step.
    pub on: Option<u64>,
    /// A 2D body ([`Collider2D`](crate::Collider2D)): it never moves along
    /// world z, whatever it meets.
    pub planar: bool,
}

impl BodyInput {
    /// `v` without what a planar body can't do (its z).
    fn in_plane(&self, v: Vec3) -> Vec3 {
        if self.planar { Vec3::new(v.x, v.y, 0.0) } else { v }
    }
}

/// How many times a move slides along what it hits before giving up.
const MAX_SLIDES: usize = 4;
/// How many times it pushes itself out of what it overlaps.
const MAX_PUSHES: usize = 4;
/// Rounds of the contact solve: each shares every overlap by mass, from the
/// places the round before left (a chain settles over several).
const SOLVE_ROUNDS: usize = 8;
/// Further than this in a second, metres, an animation puts a body somewhere else rather than
/// moving it there (a cut: it isn't drawn on its way).
const CUT: f32 = 50.0;
/// An edge holds the body up only if it touches no further than about 75°
/// from straight under it (the contact normal's up part at least this):
/// a rounded foot on a ledge's rim stands; one past it, grazing the rim
/// with its side, slips off.
const EDGE_SUPPORT: f32 = 0.25;

/// A body too slow to get its foot over a ledge's rim in one step (walking, or just starting)
/// steps up by going this much further on, in metres beyond its `skin`: enough for the rim to hold
/// it ([`EDGE_SUPPORT`]).
const STEP_ON: f32 = 0.02;

/// Every body's step against `world` and each other (the module docs'
/// three parts). `ignore`: the world's copies of the bodies, every node
/// that is a body or a body's solid child, left out of world queries (the
/// solve meets bodies where they are this step). Returns each body's
/// motion, in order. Plain: no ECS.
pub fn move_bodies<'w>(world: impl Into<Within<'w>>, bodies: &[BodyInput], ignore: &HashSet<u64>, dt: f32) -> Vec<KinematicMotion> {
    let world = world.into();
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    let mut cx = QueryContext::default();
    cx.ignore.clone_from(ignore);
    let on = carriers(bodies);
    let order = carriers_first(&on);
    let mut moving: Vec<Moving> = bodies.iter().map(|_| Moving::default()).collect();
    for &i in &order {
        let b = &bodies[i];
        let carried = on[i].map_or(Vec3::ZERO, |under| moving[under].offset);
        let m = move_alone(world, b, carried, &mut cx, dt);
        moving[i] = Moving { offset: b.in_plane(m.offset), motion: KinematicMotion { velocity: b.in_plane(m.motion.velocity), ..m.motion } };
    }
    solve_contacts(world, bodies, &on, &order, &mut moving, &mut cx);
    for i in 0..bodies.len() {
        if bodies[i].body.inverse_mass() > 0.0 {
            settle(world, bodies, &mut moving, i, &mut cx);
        }
    }
    moving
        .into_iter()
        .zip(bodies)
        .map(|(m, b)| KinematicMotion { moved: b.in_plane(m.offset), velocity: b.in_plane(m.motion.velocity), ..m.motion })
        .collect()
}

/// By body, the one it stands on ([`BodyInput::on`]), if that's among them.
fn carriers(bodies: &[BodyInput]) -> Vec<Option<usize>> {
    let index: HashMap<u64, usize> = bodies.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    bodies.iter().enumerate().map(|(i, b)| index.get(b.on.as_ref()?).copied().filter(|&under| under != i)).collect()
}

/// Every body, each after the one it stands on. (Two that stand on each other: as they come.)
fn carriers_first(on: &[Option<usize>]) -> Vec<usize> {
    let mut order = Vec::with_capacity(on.len());
    let mut seen = vec![false; on.len()];
    let mut stack = Vec::new();
    for i in 0..on.len() {
        let mut at = Some(i);
        while let Some(i) = at.filter(|&i| !std::mem::replace(&mut seen[i], true)) {
            stack.push(i);
            at = on[i];
        }
        order.extend(stack.drain(..).rev());
    }
    order
}

/// A body during its step: where it's got to, and its motion so far.
#[derive(Default)]
struct Moving {
    offset: Vec3,
    motion: KinematicMotion,
}

/// Its last-step velocity, for impulses: a body of infinite mass's own
/// velocity is exact.
fn closing_velocity(b: &BodyInput) -> Vec3 {
    let v = if b.body.inverse_mass() == 0.0 { b.body.velocity } else { b.was_velocity };
    if v.is_finite() { v } else { Vec3::ZERO }
}

/// Whether two bodies meet: each one's mask shares a bit with the other's layers.
fn meet(a: &BodyInput, b: &BodyInput) -> bool {
    a.layers & b.mask != 0 && b.layers & a.mask != 0
}

fn filter(b: &BodyInput) -> QueryFilter {
    QueryFilter { layers: b.layers, mask: b.mask, exclude: None }
}

/// Adds what a body met, keeping one per other entity: the hardest hit.
fn note(contacts: &mut Vec<KinematicContact>, other: u64, normal: Vec3, impulse: f32, crushing: bool) {
    let other = Entity::from_bits(other);
    match contacts.iter_mut().find(|c| c.other == other) {
        Some(c) => {
            if impulse > c.impulse {
                c.impulse = impulse;
                c.normal = normal;
            }
            c.crushing |= crushing;
        }
        None => contacts.push(KinematicContact { other, normal, impulse, crushing }),
    }
}

/// Part 1: one body against the level (the world without bodies), `carried` by what it stands on.
fn move_alone(world: Within<'_>, b: &BodyInput, carried: Vec3, cx: &mut QueryContext, dt: f32) -> Moving {
    cx.filter = filter(b);
    let desired = if b.body.velocity.is_finite() { b.in_plane(b.body.velocity) } else { Vec3::ZERO };
    let w = b.body.inverse_mass();
    if w == 0.0 {
        // Infinite mass: nothing diverts it.
        let offset = desired * dt;
        return Moving { offset, motion: KinematicMotion { velocity: desired, ..KinematicMotion::default() } };
    }
    let solver = Solver::new(world, b);
    let up = solver.up;
    let skin = solver.skin;
    let carried = if carried.is_finite() { carried } else { Vec3::ZERO };

    // Out of anything it's in (a step behind, something may have moved into it).
    let start = solver.push_out(carried, cx);
    let mut slid = solver.slide(start, desired * dt, desired, cx);

    // Blocked while walking on the ground: try stepping up onto what stopped it.
    let step = b.body.step_height.max(0.0);
    let flat = |v: Vec3| v - up * v.dot(up);
    if b.was_grounded && step > 0.0 && slid.blocked_by_wall {
        let wanted = flat(desired * dt);
        let least = wanted.normalize_or_zero() * (skin + STEP_ON);
        let mut stepped = solver.step_up(start, wanted, desired, step, cx);
        if stepped.is_none() && wanted.length_squared() < least.length_squared() {
            stepped = solver.step_up(start, least, desired, step, cx);
        }
        if let Some(stepped) = stepped
            && flat(stepped.offset - start).length() > flat(slid.offset - start).length() + 1e-5
        {
            slid = stepped;
        }
    }

    // Walking off a slope or a ledge no higher than a step snaps back down.
    let mut offset = slid.offset;
    if solver.ground(offset, 2.0 * skin, cx).is_none()
        && b.was_grounded
        && step > 0.0
        && slid.velocity.dot(up) <= 1e-4
        && let Some(below) = solver.land(offset, step + skin, cx)
    {
        offset -= up * (below.down - skin).max(0.0);
    }

    let mass = 1.0 / w;
    let closing = closing_velocity(b);
    let mut contacts = Vec::new();
    for &(other, normal) in &slid.hits {
        note(&mut contacts, other, normal, mass * (-closing.dot(normal)).max(0.0), false);
    }
    Moving {
        offset,
        motion: KinematicMotion { velocity: slid.velocity, touched: slid.touched, contacts, ..KinematicMotion::default() },
    }
}

/// Bodies `i` and `j` where they are now, overlapping: from `j` towards `i`.
fn overlap(bodies: &[BodyInput], moving: &[Moving], i: usize, j: usize) -> Option<Contact> {
    let a = bodies[i].shape.translated(moving[i].offset);
    let b = bodies[j].shape.translated(moving[j].offset);
    if !a.bounds().overlaps(b.bounds()) {
        return None;
    }
    contact(&a, &b).filter(|c| c.depth > 1e-5 && c.normal.is_finite())
}

/// How much of `by` body `i` can move before the level stops it, a skin
/// short (0 to 1). None for infinite mass: it doesn't give way.
fn room(world: Within<'_>, bodies: &[BodyInput], moving: &[Moving], i: usize, by: Vec3, cx: &mut QueryContext) -> f32 {
    let b = &bodies[i];
    if b.body.inverse_mass() == 0.0 {
        return 0.0;
    }
    let len = by.length();
    if len < 1e-7 {
        return 1.0;
    }
    cx.filter = filter(b);
    let solver = Solver::new(world, b);
    match solver.cast_hit(moving[i].offset, by, cx) {
        Some(hit) => ((hit.t * len - solver.skin) / len).clamp(0.0, 1.0),
        None => 1.0,
    }
}

/// How far up body `i` goes to stand on body `j` (both where they are
/// now), if that's a step it can take: it was on the ground, `j`'s top is
/// walkable and no more than its `step_height` above, and the level leaves
/// room above. The level's steps are `move_alone`'s; this is the same for
/// bodies, which the level's queries leave out.
fn step_onto(world: Within<'_>, bodies: &[BodyInput], moving: &[Moving], i: usize, j: usize, cx: &mut QueryContext) -> Option<Vec3> {
    let b = &bodies[i];
    let step = b.body.step_height;
    if !b.was_grounded || b.body.inverse_mass() == 0.0 || step.is_nan() || step <= 0.0 {
        return None;
    }
    let solver = Solver::new(world, b);
    let up = solver.up;
    let raised = b.shape.translated(moving[i].offset + up * step);
    let them = bodies[j].shape.translated(moving[j].offset);
    if contact(&raised, &them).is_some_and(|c| c.depth > 1e-5) {
        return None; // still inside it a step up: too high
    }
    let hit = shape_cast(&raised, -up * step, &them, 1.0)?;
    if hit.normal.dot(up) < EDGE_SUPPORT || !solver.walkable(hit.normal) {
        return None;
    }
    let lift = up * (step * (1.0 - hit.t) + solver.skin);
    (room(world, bodies, moving, i, lift, cx) > 0.999).then_some(lift)
}

/// Part 2: overlaps between bodies and with the level, shared by inverse
/// mass, in rounds; then each body of finite mass out of the level. What shoves a body across
/// takes along what stands on it (`on`, `order`: [`carriers`]).
fn solve_contacts(
    world: Within<'_>,
    bodies: &[BodyInput],
    on: &[Option<usize>],
    order: &[usize],
    moving: &mut [Moving],
    cx: &mut QueryContext,
) {
    let n = bodies.len();
    let w: Vec<f32> = bodies.iter().map(|b| b.body.inverse_mass()).collect();
    let mut met: HashSet<(usize, usize)> = HashSet::new();
    let mut correction = vec![Vec3::ZERO; n];
    // Of those, what didn't come from a body it stands on, or that stands on it.
    let mut shoved = vec![Vec3::ZERO; n];
    for _ in 0..SOLVE_ROUNDS {
        correction.fill(Vec3::ZERO);
        shoved.fill(Vec3::ZERO);
        let mut any = false;
        for i in 0..n {
            for j in i + 1..n {
                let total = w[i] + w[j];
                if total == 0.0 || !meet(&bodies[i], &bodies[j]) {
                    continue;
                }
                let Some(c) = overlap(bodies, moving, i, j) else { continue };
                any = true;
                // Walking into a body no higher than a step: up onto it, as
                // onto a ledge (a platform, an elevator that's down).
                if let Some(lift) = step_onto(world, bodies, moving, i, j, cx) {
                    correction[i] += lift;
                } else if let Some(lift) = step_onto(world, bodies, moving, j, i, cx) {
                    correction[j] += lift;
                } else {
                    let skin = Solver::skin_of(&bodies[i].body).max(Solver::skin_of(&bodies[j].body));
                    let push = c.normal * (c.depth + skin);
                    // Shares by inverse mass; what one can't take (the level
                    // is in the way: a crate against a wall) the other takes.
                    let (di, dj) = (push * (w[i] / total), -push * (w[j] / total));
                    let (ri, rj) = (room(world, bodies, moving, i, di, cx), room(world, bodies, moving, j, dj, cx));
                    let (by_i, by_j) = (di * ri - dj * (1.0 - rj), dj * rj - di * (1.0 - ri));
                    let riding = on[i] == Some(j) || on[j] == Some(i);
                    for (k, by) in [(i, by_i), (j, by_j)].into_iter().filter(|&(k, _)| w[k] > 0.0) {
                        correction[k] += by;
                        if !riding {
                            shoved[k] += by;
                        }
                    }
                }
                if met.insert((i, j)) {
                    let closing = (closing_velocity(&bodies[i]) - closing_velocity(&bodies[j])).dot(c.normal);
                    let impulse = (-closing).max(0.0) / total;
                    note(&mut moving[i].motion.contacts, bodies[j].id, c.normal, impulse, false);
                    note(&mut moving[j].motion.contacts, bodies[i].id, -c.normal, impulse, false);
                }
            }
        }
        for i in (0..n).filter(|&i| w[i] > 0.0) {
            cx.filter = filter(&bodies[i]);
            let solver = Solver::new(world, &bodies[i]);
            if let Some((_, c)) = solver.deepest(moving[i].offset, cx) {
                correction[i] += c.normal * (c.depth + solver.skin);
                any = true;
            }
        }
        if !any {
            break;
        }
        for &i in order.iter().filter(|&&i| w[i] > 0.0) {
            let Some(under) = on[i] else { continue };
            // (Up or down, the two sort it out by themselves.)
            let up = Solver::new(world, &bodies[i]).up;
            let along = shoved[under] - up * shoved[under].dot(up);
            let along = along * room(world, bodies, moving, i, along, cx);
            correction[i] += along;
            shoved[i] += along;
        }
        for ((m, c), b) in moving.iter_mut().zip(&correction).zip(bodies) {
            m.offset += b.in_plane(*c);
        }
    }
    for i in (0..n).filter(|&i| w[i] > 0.0) {
        cx.filter = filter(&bodies[i]);
        moving[i].offset = bodies[i].in_plane(Solver::new(world, &bodies[i]).push_out(moving[i].offset, cx));
    }
}

/// Part 3, for a body of finite mass: the ground under it where it ended
/// (the level, or another body), and whether it's crushed.
fn settle(world: Within<'_>, bodies: &[BodyInput], moving: &mut [Moving], i: usize, cx: &mut QueryContext) {
    let b = &bodies[i];
    cx.filter = filter(b);
    let solver = Solver::new(world, b);
    let offset = moving[i].offset;
    let reach = 2.0 * solver.skin;

    // The nearest ground: (normal, how far down, the body it is).
    let mut ground: Option<(Vec3, f32, Option<u64>)> = solver.stand(offset, reach, cx).map(|g| (g.normal, g.down, None));
    let me = b.shape.translated(offset);
    for (j, other) in bodies.iter().enumerate() {
        if j == i || !meet(b, other) {
            continue;
        }
        let them = other.shape.translated(moving[j].offset);
        let Some(hit) = shape_cast(&me, -solver.up * reach, &them, 1.0) else { continue };
        let normal = hit.normal;
        if !normal.is_finite() || normal.dot(solver.up) < EDGE_SUPPORT || !solver.walkable(normal) {
            continue;
        }
        let down = hit.t * reach;
        if ground.is_none_or(|g| down < g.1) {
            ground = Some((normal, down, Some(other.id)));
        }
    }
    let motion = &mut moving[i].motion;
    motion.grounded = ground.is_some();
    motion.ground_normal = ground.map_or(Vec3::ZERO, |g| g.0);
    motion.ground = ground.and_then(|g| g.2).map(Entity::from_bits);
    if let Some((n, ..)) = ground {
        // Resting on it: nothing more into it.
        motion.velocity -= n * motion.velocity.dot(n).min(0.0);
    }

    // Crushed: still inside something nothing moves, deeper than a few skins.
    let deep = (4.0 * solver.skin).max(0.02);
    let mut crushing: Vec<(u64, Vec3)> = Vec::new();
    for (j, other) in bodies.iter().enumerate() {
        if j != i && other.body.inverse_mass() == 0.0 && meet(b, other)
            && let Some(c) = overlap(bodies, moving, i, j)
            && c.depth > deep
        {
            crushing.push((other.id, c.normal));
        }
    }
    if let Some((part, c)) = solver.deepest(offset, cx)
        && c.depth > deep
        && let Some(id) = part
    {
        crushing.push((id, c.normal));
    }
    let motion = &mut moving[i].motion;
    motion.crushed = !crushing.is_empty();
    for (id, normal) in crushing {
        note(&mut motion.contacts, id, normal, 0.0, true);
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
#[derive(Clone, Debug)]
struct Slid {
    offset: Vec3,
    velocity: Vec3,
    touched: u32,
    /// Stopped by something too steep to walk on.
    blocked_by_wall: bool,
    /// What it hit: each collider's id, and its normal.
    hits: Vec<(u64, Vec3)>,
}

/// One body's queries against the level.
struct Solver<'a> {
    world: Within<'a>,
    shape: &'a Placed,
    up: Vec3,
    skin: f32,
    cos_slope: f32,
}

impl<'a> Solver<'a> {
    fn new(world: Within<'a>, b: &'a BodyInput) -> Self {
        let body = &b.body;
        Self {
            world,
            shape: &b.shape,
            up: body.up.try_normalize().unwrap_or(Vec3::Y),
            skin: Self::skin_of(body),
            cos_slope: body.max_slope.clamp(0.0, 90.0).to_radians().cos(),
        }
    }

    fn skin_of(body: &KinematicBody) -> f32 {
        if body.skin.is_finite() { body.skin.max(1e-3) } else { 0.01 }
    }

    /// Ground no steeper than `max_slope`.
    fn walkable(&self, n: Vec3) -> bool {
        n.dot(self.up) >= self.cos_slope - 1e-4
    }

    /// The deepest overlap of the shape at `offset` with the level, and the
    /// id of what it's in (a mesh's internal edges report shallower, tilted
    /// contacts beside the real one).
    fn deepest(&self, offset: Vec3, cx: &mut QueryContext) -> Option<(Option<u64>, Contact)> {
        let mut deepest: Option<(Option<u64>, Contact)> = None;
        self.world.contacts(&self.shape.translated(offset), cx, |part, c| {
            // (As deep in two: the lower id, however the level's tree is.)
            let deeper = |(id, d): (Option<u64>, Contact)| c.depth > d.depth || (c.depth == d.depth && part.last() < id);
            if c.depth > 1e-5 && deepest.is_none_or(deeper) {
                deepest = Some((part.last(), c));
            }
            Flow::Continue
        });
        deepest
    }

    /// Out of whatever the shape at `offset` overlaps, to `skin` away.
    fn push_out(&self, mut offset: Vec3, cx: &mut QueryContext) -> Vec3 {
        for _ in 0..MAX_PUSHES {
            let Some((_, c)) = self.deepest(offset, cx) else { break };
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
        self.walkable(normal).then_some(Ground { normal, point, down: hit.t * reach })
    }

    /// What the shape at `offset` stands on within `reach`: as [`land`](Self::land), or right under
    /// its middle, where its side grazes a ledge's rim before its foot gets to the ground.
    fn stand(&self, offset: Vec3, reach: f32, cx: &mut QueryContext) -> Option<Ground> {
        self.land(offset, reach, cx).or_else(|| {
            let bounds = self.shape.translated(offset).bounds();
            let half = (0.5 * (bounds.max - bounds.min)).dot(self.up.abs());
            let under = self.world.raycast(Ray::new(bounds.center(), -self.up), half + reach, cx)?;
            self.walkable(under.normal).then_some(Ground { normal: under.normal, point: under.point, down: (under.t - half).max(0.0) })
        })
    }

    /// Whether there's ground under the shape at `offset` within `reach`.
    fn ground(&self, offset: Vec3, reach: f32, cx: &mut QueryContext) -> Option<Vec3> {
        self.stand(offset, reach, cx).map(|g| g.normal)
    }

    /// Moves by `motion` from `offset`, sliding along what it hits: each
    /// surface's constraint (`v · n ≥ 0`) clips what's left of the motion,
    /// and the velocity. A surface too steep to walk on is a wall while the
    /// move isn't falling: its normal is laid flat, so it isn't climbed.
    fn slide(&self, mut offset: Vec3, motion: Vec3, velocity: Vec3, cx: &mut QueryContext) -> Slid {
        let mut remaining = motion;
        let mut velocity = velocity;
        let mut planes: Vec<Vec3> = Vec::with_capacity(MAX_SLIDES);
        let mut hits = Vec::new();
        let mut blocked_by_wall = false;
        for _ in 0..MAX_SLIDES {
            let len = remaining.length();
            if len < 1e-7 {
                break;
            }
            let dir = remaining / len;
            let Some(hit) = self.cast_hit(offset, remaining, cx) else {
                offset += remaining;
                remaining = Vec3::ZERO;
                break;
            };
            let (normal, dist) = (hit.normal, hit.t * len);
            if let Some(id) = hit.part.last() {
                hits.push((id, normal));
            }
            // Stop `skin` short of it, measured along its normal.
            let into = -dir.dot(normal);
            let back = if into > 1e-3 { self.skin / into } else { self.skin };
            let travel = (dist - back).max(0.0);
            offset += dir * travel;
            let mut n = normal;
            if !self.walkable(n) && n.dot(self.up) > 0.0 && remaining.dot(self.up) >= -1e-6 {
                blocked_by_wall = true;
                n = (n - self.up * n.dot(self.up)).try_normalize().unwrap_or(n);
            } else if !self.walkable(n) {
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
        Slid { offset, velocity, touched: planes.len() as u32, blocked_by_wall, hits }
    }

    /// Up by at most `step`, across by `across`, back down onto walkable
    /// ground no more than `step` above the ground it stands on now:
    /// `None` if there's none. (Measured face to face: a rounded foot
    /// catching a higher ledge's rim mustn't climb it stage by stage.)
    fn step_up(&self, start: Vec3, across: Vec3, velocity: Vec3, step: f32, cx: &mut QueryContext) -> Option<Slid> {
        let standing = self.stand(start, 2.0 * self.skin + 1e-3, cx)?;
        let rise = match self.cast_hit(start, self.up * step, cx) {
            Some(hit) => (hit.t * step - self.skin).max(0.0),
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

/// `v` with every plane's constraint (`v · n ≥ 0`) met, changed as little
/// as can be (the nearest such vector): `v` itself, along one plane, along
/// the crease of two, or nothing (three planes with independent normals
/// pushing back leave no way out: a corner of two walls and the floor).
fn clip(v: Vec3, planes: &[Vec3]) -> Vec3 {
    const EPS: f32 = 1e-6;
    let meets = |p: Vec3| planes.iter().all(|n| p.dot(*n) >= -EPS);
    if meets(v) {
        return v;
    }
    // Along one plane: right whenever it meets the rest (the plane pushes
    // back, since `v` went into it).
    for &n in planes {
        let p = v - n * v.dot(n).min(0.0);
        if meets(p) {
            return p;
        }
    }
    // Along a crease: the nearest when both planes push back (`v − p` a
    // non-negative mix of their normals); else, any that meets them all.
    let mut fallback = None;
    for (i, &a) in planes.iter().enumerate() {
        for &b in &planes[i + 1..] {
            let Some(dir) = a.cross(b).try_normalize() else { continue };
            let p = dir * v.dot(dir);
            if !meets(p) {
                continue;
            }
            let rest = v - p;
            let ab = a.dot(b);
            let det = 1.0 - ab * ab;
            let (ra, rb) = (rest.dot(a), rest.dot(b));
            let (la, lb) = ((ra - ab * rb) / det, (rb - ab * ra) / det);
            if la >= -EPS && lb >= -EPS {
                return p;
            }
            fallback.get_or_insert(p);
        }
    }
    fallback.unwrap_or(Vec3::ZERO)
}

type BodyQuery = Query<(
    KinematicBody,
    Option<Collider>,
    Transform,
    Option<WorldTransform>,
    Option<Parent>,
    Option<KinematicMotion>,
    Option<Collider2D>,
)>;

/// Moves every [`KinematicBody`] by its desired velocity, constrained by the
/// collision world and each other ([`move_bodies`]); writes its `Transform`
/// (its parent's space), its [`KinematicMotion`] and its velocity (the
/// record). This step's [`BodyCommands`] first: velocities changed, and a
/// teleported body put where it says instead (left out of the others'
/// way this step).
#[derive(Ports, Default)]
pub struct MoveKinematicBodies {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input(requests = COLLISION_WORLD)]
    pub collision: In<Collision>,
    /// Every block's commands this step ([`BodyCommandLinks`]).
    #[input(merge = Drain)]
    pub commands: In<BodyCommands>,
    /// Where animations have bodies.
    #[input(requests = LAID)]
    pub laid: In<LaidOut>,
    #[input]
    pub bodies: In<BodyQuery>,
    #[input]
    pub parents: In<Query<(WorldTransform,)>>,
    #[input]
    pub children: In<Query<(Children,)>>,
    #[output]
    pub transforms: Out<Store<Transform>>,
    #[output]
    pub motions: Out<Store<KinematicMotion>>,
    /// The same, for blocks after this one in the step (a camera on a body).
    #[output(provides = BODY_MOTIONS)]
    pub moved: Out<BodyMotions>,
    /// Teleported: put there, not moved (it isn't drawn on its way).
    #[output]
    pub jumps: Out<Store<Jump>>,
    /// Velocities: the record of what each goes at.
    #[output]
    pub velocities: Out<Store<KinematicBody>>,
    /// Bodies warned about having no `Collider`, so once each.
    #[state]
    warned: HashSet<Entity>,
    /// Bodies warned about being local, though a shared one met them: once each.
    #[state]
    warned_local: HashSet<Entity>,
}

/// The bodies a shared one ([`okami_ecs::Server`]) met that are local. Each program moves
/// its own of those, so they'd be somewhere else in each, and the shared one with them.
fn local_bodies_met(world: &World, entity: Entity, met: &[KinematicContact]) -> Vec<Entity> {
    if met.is_empty() || world.is_local(entity) {
        return Vec::new();
    }
    met.iter().map(|c| c.other).filter(|&e| world.get::<KinematicBody>(e).is_some() && world.is_local(e)).collect()
}

#[okami_block::block]
impl Block for MoveKinematicBodies {
    fn process(&mut self, io: &Io) {
        let SimStep { dt, index, .. } = *io.read(self.step);
        let (bodies, parents, children, collision) =
            (io.read(self.bodies), io.read(self.parents), io.read(self.children), io.read(self.collision));
        let (parents, children) = (parents.view(), children.view());
        let (mut transforms, mut motions) = (io.write(self.transforms), io.write(self.motions));
        let mut velocities = io.write(self.velocities);
        let mut body_motions = io.write(self.moved);
        body_motions.0.clear();

        // This step's commands: each body's velocity change, and where it's put.
        let mut changes: HashMap<Entity, Vec3> = HashMap::new();
        let mut teleports: HashMap<Entity, Vec3> = HashMap::new();
        for &(entity, command) in io.read(self.commands).iter() {
            match command {
                BodyCommand::AddVelocity(change) if change.is_finite() => {
                    *changes.entry(entity).or_default() += change;
                }
                BodyCommand::Teleport(to) if to.is_finite() => {
                    teleports.insert(entity, to);
                }
                _ => {}
            }
        }

        let laid = io.read(self.laid);

        // The bodies this step, and the world's copies of them and their children.
        let view = bodies.view();
        let mut inputs = Vec::new();
        let mut entities = Vec::new();
        let mut ignore = HashSet::new();
        for (entity, (body, collider, transform, world, parent, last, flat)) in view.iter() {
            let collider = effective_collider(collider, flat);
            let planar = collider.as_ref().is_some_and(|(_, planar)| *planar);
            let mut velocity = body.velocity + changes.get(&entity).copied().unwrap_or(Vec3::ZERO);
            if planar {
                velocity.z = 0.0;
            }
            if let Some(&to) = teleports.get(&entity) {
                transforms.set(entity, Transform { translation: to, ..*transform });
                motions.set(entity, KinematicMotion::default());
                body_motions.0.insert(entity, KinematicMotion::default());
                io.write(self.jumps).set(entity, Jump(index));
                if velocity != body.velocity {
                    velocities.set(entity, KinematicBody { velocity, ..*body });
                }
                continue;
            }
            let Some((collider, _)) = collider else {
                if self.warned.insert(entity) {
                    log::warn!("kinematic: entity {entity:?} has a KinematicBody but no Collider or Collider2D: skipped");
                }
                continue;
            };
            self.warned.remove(&entity);
            // Not placed yet (its first step: PropagateTransforms is late): next step.
            let Some(world) = world.map(|w| w.matrix()) else { continue };
            // A 2D body meets the level where its collider is: on z = 0.
            let world = if planar { flattened(world) } else { world };
            let Some(shape) = collider.shape.convex().and_then(|c| c.placed(world * collider.local())) else { continue };
            let mut stack = vec![entity];
            while let Some(e) = stack.pop() {
                ignore.insert(e.to_bits());
                if let Some((kids,)) = children.get(e) {
                    stack.extend_from_slice(kids.as_slice());
                }
            }
            let followed = view.world().is_some_and(|w| w.is_followed(entity));
            let was_velocity = match last {
                Some(m) if dt > 0.0 && !followed => m.moved / dt,
                _ => Vec3::ZERO,
            };
            let place = laid.place(entity).filter(|_| !followed);
            let body_now = match place {
                _ if followed => KinematicBody { velocity: Vec3::ZERO, mass: f32::INFINITY, ..*body },
                Some(place) => {
                    let above = parent.and_then(|p| parents.get(p.get())).map_or(Mat4::IDENTITY, |(w,)| w.matrix());
                    let by = above.transform_vector3(place.translation - transform.translation);
                    if by.length() > CUT * dt {
                        io.write(self.jumps).set(entity, Jump(index));
                    }
                    KinematicBody { velocity: if dt > 0.0 { by / dt } else { Vec3::ZERO }, mass: f32::INFINITY, ..*body }
                }
                None => KinematicBody { velocity, ..*body },
            };
            inputs.push(BodyInput {
                id: entity.to_bits(),
                shape,
                layers: collider.layers.bits(),
                mask: collider.hits().bits(),
                body: body_now,
                was_grounded: last.is_some_and(|m| m.grounded),
                was_velocity,
                on: last.and_then(|m| m.ground).map(Entity::to_bits),
                planar,
            });
            entities.push((entity, transform, parent, *body, place));
        }

        // Each scene's bodies on their own, against their own scene
        // (docs/design/scene-forest.md step 4): a world holds scenes side by
        // side, often in the same place (the editor's tabs). A body's scene
        // is the top one its collider is in; one not in the world yet goes
        // by its root's, and one under no scene at all against everything.
        let world = collision.world();
        let scope = |id: u64| {
            world.top_scene_of(id).or_else(|| {
                let root = parents.scene_of(Entity::from_bits(id)).to_bits();
                world.has_scene(root).then_some(root)
            })
        };
        let mut groups: Vec<(Option<u64>, Vec<usize>)> = Vec::new();
        for (i, input) in inputs.iter().enumerate() {
            let at = scope(input.id);
            match groups.iter_mut().find(|(s, _)| *s == at) {
                Some((_, members)) => members.push(i),
                None => groups.push((at, vec![i])),
            }
        }
        let mut moved = vec![KinematicMotion::default(); inputs.len()];
        for (at, members) in groups {
            let group: Vec<BodyInput> = members.iter().map(|&i| inputs[i]).collect();
            for (&i, motion) in members.iter().zip(move_bodies(world.within(at), &group, &ignore, dt)) {
                moved[i] = motion;
            }
        }
        for ((entity, transform, parent, body, place), mut motion) in entities.into_iter().zip(moved) {
            if let Some(place) = place {
                // (As the tracks say, not added up; and a character stands there.)
                motion.grounded = body.inverse_mass() > 0.0;
                if place != transform {
                    transforms.set(entity, *place);
                }
            }
            // The record: what it goes at now, what blocked it taken out.
            if motion.velocity != body.velocity && motion.velocity.is_finite() {
                velocities.set(entity, KinematicBody { velocity: motion.velocity, ..body });
            }
            if motion.moved != Vec3::ZERO && place.is_none() {
                // The move is in the world; the Transform is in the parent's space.
                let parent_world = parent
                    .and_then(|p| parents.get(p.get()))
                    .map_or(Mat4::IDENTITY, |(w,)| w.matrix());
                let local = parent_world.inverse().transform_vector3(motion.moved);
                if local.is_finite() {
                    transforms.set(entity, Transform { translation: transform.translation + local, ..*transform });
                }
            }
            for other in view.world().map_or_else(Vec::new, |world| local_bodies_met(world, entity, &motion.contacts)) {
                if self.warned_local.insert(other) {
                    let name = |e| view.world().and_then(|w| w.get::<Name>(e)).map_or_else(|| format!("{e:?}"), |n| format!("{:?}", n.0));
                    log::warn!(
                        "kinematic: {} is marked Server and met {}, which moves and isn't: playing together, each program would have it somewhere else. Mark it Server too",
                        name(entity),
                        name(other)
                    );
                }
            }
            body_motions.0.insert(entity, motion.clone());
            motions.set(entity, motion);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_geometry::{CollisionWorld, CollisionWorldDelta, Convex, NodeCollider, Owner};

    const LEVEL: u64 = 1;
    const DT: f32 = 0.05;

    /// A level: a floor (top at y 0) from x −10 to 10, a wall at x 3 (its
    /// face at x 2.5), a ramp of `ramp` degrees rising along −x from x −2,
    /// and a ledge `ledge` high at z 2 to 3, from x −1 to the wall; and a
    /// ceiling, its underside at `ceiling`, over z −8 to −6, if given.
    fn level_with(ramp: f32, ledge: f32, ceiling: Option<f32>) -> CollisionWorld {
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
        if let Some(y) = ceiling {
            delta.set(LEVEL, 14, cuboid(Vec3::new(3.0, 0.5, 1.0)), at(0.0, y + 0.5, -7.0), 1, u32::MAX, Owner::Sim);
        }
        world.apply(&delta, |r| panic!("{r:?}"));
        world
    }

    fn level(ramp: f32, ledge: f32) -> CollisionWorld {
        level_with(ramp, ledge, None)
    }

    fn at(x: f32, y: f32, z: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(x, y, z))
    }

    /// The test capsule: 1.6 tall, radius 0.3, placed by its feet.
    const CAPSULE: Convex = Convex::Capsule { half_height: 0.5, radius: 0.3 };
    const FEET: Vec3 = Vec3::new(0.0, 0.8, 0.0);

    fn capsule(feet: Vec3) -> Placed {
        CAPSULE.placed(Mat4::from_translation(feet + FEET)).unwrap()
    }

    fn input(shape: Placed, body: KinematicBody, was: &KinematicMotion, id: u64) -> BodyInput {
        BodyInput {
            id,
            shape,
            layers: 1,
            mask: u32::MAX,
            body,
            was_grounded: was.grounded,
            was_velocity: was.moved / DT,
            on: was.ground.map(Entity::to_bits),
            planar: false,
        }
    }

    /// One capsule's step, alone, from `feet`.
    fn step(world: &CollisionWorld, feet: Vec3, velocity: Vec3, grounded: bool, dt: f32) -> KinematicMotion {
        let was = KinematicMotion { grounded, ..KinematicMotion::default() };
        let body = KinematicBody { velocity, ..KinematicBody::default() };
        move_bodies(world, &[input(capsule(feet), body, &was, 100)], &HashSet::new(), dt).remove(0)
    }

    /// Steps a capsule from `feet` for `steps` steps of `DT`, its velocity
    /// from `velocity` plus the game's gravity: where its feet end, and its
    /// last motion.
    fn walk(world: &CollisionWorld, mut feet: Vec3, velocity: Vec3, steps: usize) -> (Vec3, KinematicMotion) {
        let mut motion = KinematicMotion::default();
        for _ in 0..steps {
            let fall = if motion.grounded { 0.0 } else { motion.velocity.y - 9.8 * DT };
            motion = step(world, feet, Vec3::new(velocity.x, fall, velocity.z), motion.grounded, DT);
            feet += motion.moved;
        }
        (feet, motion)
    }

    /// A body in a test with several: its shape at `at`, what the game
    /// wants (`walk`, plus gravity if it falls), its last motion.
    struct Thing {
        shape: Convex,
        at: Vec3,
        body: KinematicBody,
        walk: Vec3,
        falls: bool,
        motion: KinematicMotion,
    }

    impl Thing {
        fn new(shape: Convex, at: Vec3, mass: f32, walk: Vec3, falls: bool) -> Self {
            let body = KinematicBody { mass, ..KinematicBody::default() };
            Self { shape, at, body, walk, falls, motion: KinematicMotion::default() }
        }

        fn id(i: usize) -> u64 {
            100 + i as u64
        }
    }

    /// One step of every thing, as the block does it (riding included); ids 100, 101, ….
    fn tick(world: &CollisionWorld, things: &mut [Thing]) {
        for t in things.iter_mut() {
            let fall = if !t.falls || t.motion.grounded { t.walk.y } else { t.motion.velocity.y - 9.8 * DT };
            t.body.velocity = Vec3::new(t.walk.x, fall, t.walk.z);
        }
        let ignore: HashSet<u64> = (0..things.len()).map(Thing::id).collect();
        let inputs: Vec<BodyInput> = things
            .iter()
            .enumerate()
            .map(|(i, t)| input(t.shape.placed(Mat4::from_translation(t.at)).unwrap(), t.body, &t.motion, Thing::id(i)))
            .collect();
        for (t, m) in things.iter_mut().zip(move_bodies(world, &inputs, &ignore, DT)) {
            t.at += m.moved;
            t.motion = m;
        }
    }

    fn contact_with(m: &KinematicMotion, id: u64) -> Option<KinematicContact> {
        m.contacts.iter().copied().find(|c| c.other == Entity::from_bits(id))
    }

    #[test]
    fn a_shared_body_that_meets_a_local_one_says_so() {
        let mut world = World::new();
        let mut spawn = |server: bool, body: bool| {
            let e = world.spawn();
            if server {
                world.insert(e, okami_ecs::Server::default());
            }
            if body {
                world.insert(e, KinematicBody::default());
            }
            e
        };
        let (player, crate_, forgotten, wall) = (spawn(true, true), spawn(true, true), spawn(false, true), spawn(false, false));
        let met = [crate_, forgotten, wall].map(|other| KinematicContact { other, normal: Vec3::X, impulse: 0.0, crushing: false });
        assert_eq!(local_bodies_met(&world, player, &met), [forgotten]);
        assert_eq!(local_bodies_met(&world, forgotten, &met), [], "played alone, nothing's marked");
    }

    #[test]
    fn a_body_falls_onto_the_floor_and_rests_a_skin_above_it() {
        let world = level(20.0, 0.2);
        let (feet, motion) = walk(&world, Vec3::new(0.0, 2.0, -3.0), Vec3::ZERO, 40);
        assert!(motion.grounded && motion.ground_normal.abs_diff_eq(Vec3::Y, 1e-4), "{motion:?}");
        assert!((feet.y - 0.01).abs() < 2e-3, "a skin above the floor: {feet}");
        assert!(motion.velocity.y.abs() < 1e-4, "the fall taken out: {motion:?}");
        assert_eq!(motion.ground, None, "the level, not a body");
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

    /// Over rolling ground (slopes up to about 35°) at a run: always on it, neither sinking in nor leaving it.
    #[test]
    fn it_walks_over_hills() {
        let hill = |x: f32, z: f32| 3.0 + 2.0 * (x * 0.3).sin() * (z * 0.25).cos() + 0.15 * (x * 1.3 + z).sin();
        let size = Vec3::new(64.0, 6.0, 64.0);
        let heights: Vec<u16> = (0..129 * 129)
            .map(|i| hill((i % 129) as f32 * 0.5 - 32.0, (i / 129) as f32 * 0.5 - 32.0) / size.y * 65535.0)
            .map(|h| h as u16)
            .collect();
        let field = okami_geometry::HeightField::new(okami_geometry::Heights::new(129, 129, &heights).unwrap(), size).unwrap();
        let mut world = CollisionWorld::new();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(LEVEL);
        delta.set(LEVEL, 10, NodeCollider::Asset(std::sync::Arc::new(field)), Mat4::IDENTITY, 1, u32::MAX, Owner::Sim);
        world.apply(&delta, |r| panic!("{r:?}"));

        let dt = 1.0 / 60.0;
        for heading in 0..8 {
            let along = Vec3::new((heading as f32 * 0.785).cos(), 0.0, (heading as f32 * 0.785).sin());
            let mut feet = Vec3::new(1.0, hill(1.0, 2.0) + 0.1, 2.0);
            let mut motion = KinematicMotion::default();
            for i in 0..200 {
                let fall = if motion.grounded { 0.0 } else { motion.velocity.y - 9.8 * dt };
                let was = feet;
                // (Once it has landed.)
                let run = if i < 20 { 0.0 } else { 8.0 };
                motion = step(&world, feet, along * run + Vec3::Y * fall, motion.grounded, dt);
                feet += motion.moved;
                let over = feet.y - hill(feet.x, feet.z);
                if i > 20 {
                    // (A round foot on a slope touches beside its middle, so its middle is over the ground.)
                    assert!((-0.05..0.25).contains(&over), "{heading}, {i}: {feet} is {over} over the ground");
                    assert!(motion.grounded, "{heading}, {i}: {motion:?}");
                    let went = (feet - was).dot(along) / (8.0 * dt);
                    assert!(went > 0.5, "{heading}, {i}: caught on something: {went}");
                }
            }
        }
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
    fn however_slow_it_steps_up_a_low_ledge() {
        for speed in [0.05, 0.3, 1.5] {
            let low = level(20.0, 0.25);
            let mut feet = Vec3::new(0.0, 0.01, 1.69);
            let mut grounded = true;
            for _ in 0..(0.2 / (speed * 0.01)) as usize {
                let motion = step(&low, feet, Vec3::Z * speed, grounded, 0.01);
                (feet, grounded) = (feet + motion.moved, motion.grounded);
            }
            // (Its round foot may still be on the rim.)
            assert!((feet.y - 0.26).abs() < 0.05 && grounded, "at {speed} m/s, on the ledge: {feet}");
        }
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
    fn constraints_clip_to_the_nearest_allowed_velocity() {
        let floor = Vec3::Y;
        let wall = Vec3::NEG_X;
        assert_eq!(clip(Vec3::new(1.0, -1.0, 2.0), &[floor]), Vec3::new(1.0, 0.0, 2.0));
        assert_eq!(clip(Vec3::new(1.0, -1.0, 2.0), &[floor, wall]), Vec3::new(0.0, 0.0, 2.0));
        assert_eq!(clip(Vec3::new(-1.0, 1.0, 0.0), &[floor, wall]), Vec3::new(-1.0, 1.0, 0.0), "away: kept");
        assert_eq!(clip(Vec3::new(0.0, 0.0, 1.0), &[Vec3::NEG_Z, Vec3::Z]), Vec3::ZERO);
        // A corner of two walls and the floor: three planes pushing back.
        let corner = [floor, wall, Vec3::NEG_Z];
        assert_eq!(clip(Vec3::new(1.0, -1.0, 1.0), &corner), Vec3::ZERO, "falling into it: stopped");
        assert_eq!(clip(Vec3::new(1.0, 2.0, 1.0), &corner), Vec3::new(0.0, 2.0, 0.0), "jumping in it: up the corner");
    }

    #[test]
    fn equal_masses_walking_into_each_other_share_the_overlap() {
        let world = level(20.0, 0.2);
        let mut things = [
            Thing::new(CAPSULE, Vec3::new(-1.0, 0.81, -5.0), 1.0, Vec3::X * 2.0, true),
            Thing::new(CAPSULE, Vec3::new(1.0, 0.81, -5.0), 1.0, Vec3::NEG_X * 2.0, true),
        ];
        for _ in 0..30 {
            tick(&world, &mut things);
        }
        let (a, b) = (things[0].at, things[1].at);
        assert!((a.x + b.x).abs() < 1e-3, "met in the middle: {a} {b}");
        assert!(b.x - a.x >= 0.6 && b.x - a.x < 0.65, "touching, a skin apart, not inside: {a} {b}");
        assert!(things.iter().all(|t| t.motion.grounded && t.motion.ground.is_none()));
    }

    #[test]
    fn a_heavy_body_shoves_a_light_one_at_the_inelastic_speed() {
        let world = level(20.0, 0.2);
        let crate_ = Convex::Cuboid { half_extents: Vec3::splat(0.4) };
        let mut things = [
            Thing::new(CAPSULE, Vec3::new(2.0, 0.81, -5.0), 80.0, Vec3::NEG_X * 2.0, true),
            Thing::new(crate_, Vec3::new(1.0, 0.41, -5.0), 20.0, Vec3::ZERO, true),
        ];
        let mut first = None;
        for _ in 0..30 {
            tick(&world, &mut things);
            first = first.or(contact_with(&things[0].motion, Thing::id(1)).map(|c| (c, things[1].motion.clone())));
        }
        // Moving together at 2 · 80 / (80 + 20).
        for t in &things {
            let speed = -t.motion.moved.x / DT;
            assert!((speed - 1.6).abs() < 0.1, "{speed}");
        }
        assert!(things[0].at.x - things[1].at.x >= 0.7 - 1e-3, "not inside each other");
        // Their first touch: the reduced mass (16) times the closing speed (2).
        let (c, crate_motion) = first.unwrap();
        assert!((c.impulse - 32.0).abs() < 1.0 && c.normal.x > 0.9, "{c:?}");
        let back = contact_with(&crate_motion, Thing::id(0)).unwrap();
        assert!((back.impulse - c.impulse).abs() < 1e-4 && back.normal.abs_diff_eq(-c.normal, 1e-5), "{back:?}");
    }

    #[test]
    fn a_crate_against_a_wall_weighs_as_much_as_the_wall() {
        let world = level(20.0, 0.2);
        let crate_ = Convex::Cuboid { half_extents: Vec3::splat(0.4) };
        let mut things = [
            Thing::new(CAPSULE, Vec3::new(0.0, 0.81, -5.0), 80.0, Vec3::X * 2.0, true),
            Thing::new(crate_, Vec3::new(1.4, 0.41, -5.0), 1.0, Vec3::ZERO, true),
        ];
        for _ in 0..40 {
            tick(&world, &mut things);
            assert!(things[1].at.x <= 2.1 + 0.015, "the crate never goes into the wall: {}", things[1].at);
        }
        let (player, crate_at) = (things[0].at, things[1].at);
        assert!(crate_at.x > 2.07, "pushed up to it: {crate_at}");
        assert!(crate_at.x - player.x >= 0.7 - 0.02, "the player stopped behind it: {player} {crate_at}");
        assert!(!things[0].motion.crushed && !things[1].motion.crushed);
    }

    #[test]
    fn an_elevator_of_infinite_mass_carries_a_body_up_exactly() {
        let world = level(20.0, 0.2);
        let platform = Convex::Cuboid { half_extents: Vec3::new(1.0, 0.1, 1.0) };
        let mut things = [
            Thing::new(platform, Vec3::new(-5.0, 0.1, -5.0), f32::INFINITY, Vec3::Y, false),
            Thing::new(CAPSULE, Vec3::new(-5.0, 0.21 + 0.8, -5.0), 80.0, Vec3::ZERO, true),
        ];
        for i in 0..40 {
            tick(&world, &mut things);
            let (lift, rider) = (&things[0], &things[1]);
            if i > 0 {
                assert!(rider.motion.grounded && rider.motion.ground == Some(Entity::from_bits(Thing::id(0))), "step {i}: {:?}", rider.motion);
            }
            let feet = rider.at.y - 0.8;
            assert!((feet - (lift.at.y + 0.1)).abs() < 0.03, "step {i}: on top: {feet} vs {}", lift.at.y + 0.1);
        }
        assert!((things[0].at.y - 2.1).abs() < 1e-4, "nothing diverted it: {}", things[0].at);
        assert!(!things[1].motion.crushed);
        assert_eq!(contact_with(&things[1].motion, Thing::id(0)), None, "carried, not shoved up through it");
    }

    #[test]
    fn a_platform_moving_sideways_carries_what_stands_on_it() {
        let world = level(20.0, 0.2);
        let platform = Convex::Cuboid { half_extents: Vec3::new(1.0, 0.1, 1.0) };
        let mut things = [
            Thing::new(platform, Vec3::new(-5.0, 0.1, -5.0), f32::INFINITY, Vec3::Z * 1.5, false),
            Thing::new(CAPSULE, Vec3::new(-5.0, 0.21 + 0.8, -5.0), 80.0, Vec3::ZERO, true),
        ];
        for _ in 0..40 {
            tick(&world, &mut things);
        }
        let (lift, rider) = (things[0].at, things[1].at);
        assert!((lift.z - -2.0).abs() < 1e-4, "{lift}");
        // A step behind it (0.075): the first, before it knew what it stood on.
        assert!((rider.z - lift.z).abs() < 0.08 && (rider.x - lift.x).abs() < 1e-3, "rode along: {rider} on {lift}");
        assert!(things[1].motion.grounded && things[1].motion.ground == Some(Entity::from_bits(Thing::id(0))));
    }

    /// Somebody on another's head stays there: as that one jumps and lands, runs, and is run into.
    #[test]
    fn what_stands_on_a_body_goes_where_it_goes() {
        let world = level(20.0, 0.2);
        for rider_first in [true, false] {
            let (rider, under, other) = if rider_first { (0, 1, 2) } else { (2, 1, 0) };
            let one = |at, walk| Thing::new(CAPSULE, at, 80.0, walk, true);
            let feet = Vec3::new(-3.0, 0.81, -5.0);
            let mut things = [(); 3].map(|()| one(feet, Vec3::ZERO));
            things[rider] = one(feet + Vec3::Y * 1.62, Vec3::ZERO);
            things[other] = one(feet + Vec3::X * 4.0, Vec3::ZERO);
            let on_it = |things: &[Thing; 3], what: &str| {
                let (up, down) = (&things[rider], &things[under]);
                assert_eq!(up.motion.ground, Some(Entity::from_bits(Thing::id(under))), "{what}: {:?}", up.motion);
                let gap = up.at - down.at;
                assert!((gap.y - 1.61).abs() < 0.03 && gap.x.abs() < 0.02, "{what}: {gap} apart");
            };
            (0..5).for_each(|_| tick(&world, &mut things));
            on_it(&things, "standing");
            // A jump: up at 5, until it's on the ground again.
            things[under].motion = KinematicMotion { velocity: Vec3::Y * 5.0, ..KinematicMotion::default() };
            let mut highest = 0.0f32;
            for i in 0..30 {
                tick(&world, &mut things);
                on_it(&things, &format!("jumping, step {i}"));
                highest = highest.max(things[under].at.y);
            }
            assert!(highest > 1.7 && things[under].motion.grounded, "it did jump: {highest}");
            things[under].walk = Vec3::NEG_X * 3.0;
            for i in 0..10 {
                tick(&world, &mut things);
                on_it(&things, &format!("running, step {i}"));
            }
            // Run into from behind: shoved, and the rider with it.
            things[under].walk = Vec3::ZERO;
            things[other].walk = Vec3::NEG_X * 4.0;
            let from = things[under].at.x;
            for i in 0..40 {
                tick(&world, &mut things);
                on_it(&things, &format!("shoved, step {i}"));
            }
            assert!(things[under].at.x < from - 0.5, "it was: {} from {from}", things[under].at.x);
        }
    }

    #[test]
    fn walking_into_a_low_platform_steps_up_onto_it_but_not_a_high_one() {
        let world = level(20.0, 0.2);
        for (top, onto) in [(0.2, true), (0.5, false)] {
            let platform = Convex::Cuboid { half_extents: Vec3::new(1.0, top * 0.5, 1.0) };
            let mut things = [
                Thing::new(platform, Vec3::new(-5.0, top * 0.5, -5.0), f32::INFINITY, Vec3::ZERO, false),
                Thing::new(CAPSULE, Vec3::new(-7.0, 0.81, -5.0), 80.0, Vec3::X * 2.0, true),
            ];
            for _ in 0..30 {
                tick(&world, &mut things);
            }
            let (feet, motion) = (things[1].at - FEET, &things[1].motion);
            if onto {
                assert!(feet.x > -5.0 && (feet.y - (top + 0.01)).abs() < 0.02, "on it: {feet}");
                assert_eq!(motion.ground, Some(Entity::from_bits(Thing::id(0))), "{motion:?}");
            } else {
                assert!(feet.x < -6.25 && feet.y < 0.05, "stopped at its side: {feet}");
            }
            assert!(things[0].at.abs_diff_eq(Vec3::new(-5.0, top * 0.5, -5.0), 1e-5), "nothing moved it");
        }
    }

    #[test]
    fn an_elevator_pressing_a_body_into_a_ceiling_crushes_it() {
        // The ceiling at 2.2: a 1.6 tall capsule on a platform whose top
        // starts at 0.2 has room until the top passes 0.6.
        let world = level_with(20.0, 0.2, Some(2.2));
        let platform = Convex::Cuboid { half_extents: Vec3::new(1.0, 0.1, 1.0) };
        let mut things = [
            Thing::new(platform, Vec3::new(0.0, 0.1, -7.0), f32::INFINITY, Vec3::Y, false),
            Thing::new(CAPSULE, Vec3::new(0.0, 0.21 + 0.8, -7.0), 80.0, Vec3::ZERO, true),
        ];
        let mut crushed_at = None;
        for i in 0..20 {
            tick(&world, &mut things);
            if crushed_at.is_none() && things[1].motion.crushed {
                crushed_at = Some(i);
                let crushing: Vec<_> = things[1].motion.contacts.iter().filter(|c| c.crushing).collect();
                assert!(!crushing.is_empty(), "{:?}", things[1].motion);
            }
        }
        let i = crushed_at.expect("crushed");
        assert!((7..=12).contains(&i), "crushed once there's no room: step {i}");
        assert!((things[0].at.y - 1.1).abs() < 1e-4, "the elevator went on: {}", things[0].at);
    }

    #[test]
    fn landing_reports_an_impulse_and_standing_reports_none() {
        let world = level(20.0, 0.2);
        let mut things = [Thing::new(CAPSULE, Vec3::new(0.0, 2.8, -3.0), 80.0, Vec3::ZERO, true)];
        let mut landed = None;
        for _ in 0..40 {
            let speed = -things[0].motion.moved.y / DT;
            tick(&world, &mut things);
            if landed.is_none() && let Some(c) = contact_with(&things[0].motion, 10) {
                landed = Some((c, speed));
            }
        }
        let (c, speed) = landed.expect("hit the floor");
        assert!(speed > 4.0 && (c.impulse - 80.0 * speed).abs() < 1e-2 * 80.0 * speed, "m·v: {c:?} {speed}");
        assert!(c.normal.abs_diff_eq(Vec3::Y, 1e-4));
        let still = contact_with(&things[0].motion, 10).map_or(0.0, |c| c.impulse);
        assert!(still < 1e-3, "resting: {still}");
    }

    /// The maze's curb (a box scaled 4 × 0.25 × 1, as the maze builds
    /// them) and the place a player got stuck (a scene editor dump): its
    /// foot resting on the curb's rim, 0.0001 into it. Casts touching the
    /// rim stopped every move at once; now walking off, along and onto it
    /// all move, with or without a fall's push down.
    #[test]
    fn a_foot_resting_on_a_curbs_rim_walks_every_way() {
        let mut world = CollisionWorld::new();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(LEVEL);
        let unit = NodeCollider::Primitive(Convex::Cuboid { half_extents: Vec3::splat(0.5) });
        let scaled = |s: Vec3, t: Vec3| Mat4::from_scale_rotation_translation(s, glam::Quat::IDENTITY, t);
        delta.set(LEVEL, 10, unit.clone(), scaled(Vec3::new(17.0, 1.0, 13.0), Vec3::new(8.0, -0.5, 6.0)), 1, u32::MAX, Owner::Sim);
        delta.set(LEVEL, 11, unit, scaled(Vec3::new(4.0, 0.25, 1.0), Vec3::new(7.5, 0.125, 7.0)), 1, u32::MAX, Owner::Sim);
        world.apply(&delta, |r| panic!("{r:?}"));
        let feet = Vec3::new(6.324805, 0.24712439, 6.4580364);
        for walk in [Vec3::NEG_Z, Vec3::Z, Vec3::X, Vec3::NEG_X] {
            for down in [0.0, 0.5] {
                let m = step(&world, feet, walk * 4.0 - Vec3::Y * down, true, DT);
                let along = m.moved.dot(walk);
                assert!(along > 0.15, "walking {walk} (down {down}): moved {} of 0.2", m.moved);
            }
        }
    }
}
