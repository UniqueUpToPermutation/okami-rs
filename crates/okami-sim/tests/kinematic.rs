//! Kinematic bodies in a real sim: `MoveKinematicBodies` moves a body by
//! its desired velocity against the collision world, a step behind it
//! (docs/design/collision.md §11).

use std::sync::Arc;

use okami_ecs::{DynamicDelta, Ecs, Entity, Parent, PrefabInstance, Prefab, PrefabBackend};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::Query;
use okami_sim::{
    BodyCommands, Collider, Collider2D, ColliderShape, ColliderShape2D, GameBlock, KinematicBody, KinematicMotion, SimParallel, SimSettings,
};
use okami_visual::okami_asset::{ContentPort, Registry};
use okami_visual::{Transform, glam::Vec3};

/// A level root (a `PrefabInstance` of an empty scene), a floor under it (its top
/// at y 0), and a capsule body 1.6 tall standing 2 above it.
fn world(ecs: &Ecs, with_collider: bool) -> Entity {
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:level", Prefab::default(), DynamicDelta::new());
    let mut world = ecs.world_mut();
    world.set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(DynamicDelta::new())));
    let level = world.spawn();
    world.insert(level, PrefabInstance::new(scene));
    let floor = world.spawn();
    world.insert(floor, Parent::new(level));
    world.insert(floor, Transform::from_translation(Vec3::new(0.0, -0.5, 0.0)));
    world.insert(floor, Collider::cuboid(Vec3::new(20.0, 1.0, 20.0)));
    let body = world.spawn();
    world.insert(body, Parent::new(level));
    world.insert(body, Transform::from_translation(Vec3::new(0.0, 2.0, 0.0)));
    if with_collider {
        let capsule = ColliderShape::Capsule { radius: 0.3, half_height: 0.5 };
        world.insert(body, Collider { shape: capsule, offset: Vec3::Y * 0.8, ..Collider::default() });
    }
    world.insert(body, KinematicBody { velocity: Vec3::new(0.0, -4.0, 0.0), ..KinematicBody::default() });
    body
}

fn sim(ecs: &Ecs) -> okami_block::Workstream {
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    okami_sim::workstream_with_parallel(&settings, ecs, SimParallel::default()).unwrap()
}

#[test]
fn a_body_falls_onto_the_floor_then_walks() {
    let ecs = Ecs::new();
    let body = world(&ecs, true);
    let mut ws = sim(&ecs);
    for _ in 0..20 {
        ws.step();
    }
    {
        let world = ecs.world();
        let feet = world.get::<Transform>(body).unwrap().translation;
        let motion = world.get::<KinematicMotion>(body).unwrap().clone();
        assert!((feet.y - 0.01).abs() < 2e-3, "a skin above the floor: {feet}");
        assert!(motion.grounded && motion.velocity.y.abs() < 1e-4, "{motion:?}");
    }
    // The game asks it to walk along x: 2 per second, 10 steps of 0.1.
    let mut walk = *ecs.world().get::<KinematicBody>(body).unwrap();
    walk.velocity = Vec3::new(2.0, 0.0, 0.0);
    ecs.world_mut().insert(body, walk);
    for _ in 0..10 {
        ws.step();
    }
    let feet = ecs.world().get::<Transform>(body).unwrap().translation;
    assert!((feet.x - 2.0).abs() < 0.25 && (feet.y - 0.01).abs() < 2e-3, "walked along the floor: {feet}");
}

/// Two scenes in one world, in the same place (the editor's tabs, levels
/// side by side): a body meets only its own scene's colliders and bodies
/// (docs/design/scene-forest.md step 4). Scene B has no floor: its body
/// falls through A's floor and through A's body.
#[test]
fn a_body_meets_only_its_own_scene() {
    let ecs = Ecs::new();
    let a_body = world(&ecs, true);
    let b_body = {
        let registry = Registry::new();
        let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:other", Prefab::default(), DynamicDelta::new());
        let mut world = ecs.world_mut();
        world.set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(DynamicDelta::new())));
        let level = world.spawn();
        world.insert(level, PrefabInstance::new(scene));
        let body = world.spawn();
        world.insert(body, Parent::new(level));
        world.insert(body, Transform::from_translation(Vec3::new(0.0, 4.0, 0.0)));
        let capsule = ColliderShape::Capsule { radius: 0.3, half_height: 0.5 };
        world.insert(body, Collider { shape: capsule, offset: Vec3::Y * 0.8, ..Collider::default() });
        world.insert(body, KinematicBody { velocity: Vec3::new(0.0, -4.0, 0.0), ..KinematicBody::default() });
        body
    };
    let mut ws = sim(&ecs);
    for _ in 0..20 {
        ws.step();
    }
    let world = ecs.world();
    let a_feet = world.get::<Transform>(a_body).unwrap().translation;
    let b_feet = world.get::<Transform>(b_body).unwrap().translation;
    assert!((a_feet.y - 0.01).abs() < 2e-3, "on its own scene's floor: {a_feet}");
    assert!(b_feet.y < -2.0 && b_feet.x.abs() < 1e-4 && b_feet.z.abs() < 1e-4, "straight through the other scene: {b_feet}");
    assert!(world.get::<KinematicMotion>(b_body).unwrap().contacts.is_empty(), "met nothing");
}

/// A game block commanding every body once, on its `at`th step: adding
/// `add` to its velocity, or putting it at `teleport`.
#[derive(Ports, Default)]
struct Command {
    #[input]
    bodies: In<Query<(KinematicBody,)>>,
    #[output]
    commands: Out<BodyCommands>,
    #[state]
    steps: u32,
    at: u32,
    add: Vec3,
    teleport: Option<Vec3>,
}

#[okami_block::block]
impl Block for Command {
    fn process(&mut self, io: &Io) {
        self.steps += 1;
        if self.steps != self.at {
            return;
        }
        let bodies = io.read(self.bodies);
        let mut commands = io.write(self.commands);
        for (entity, _) in bodies.view().iter() {
            commands.add_velocity(entity, self.add);
            if let Some(to) = self.teleport {
                commands.teleport(entity, to);
            }
        }
    }
}

fn sim_with(ecs: &Ecs, blocks: impl IntoIterator<Item = GameBlock>) -> okami_block::Workstream {
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    okami_sim::workstream_with_parallel(&settings, ecs, SimParallel::default().with_game(blocks)).unwrap()
}

/// Two blocks' velocity changes add up and move the body the step they're
/// sent; the velocity is kept (the solver's record) after.
#[test]
fn velocity_changes_add_up_and_move_the_body_that_step() {
    let ecs = Ecs::new();
    let body = world(&ecs, true);
    let push = |label| GameBlock::new(label, Command { at: 21, add: Vec3::X, ..Command::default() });
    let mut ws = sim_with(&ecs, [push("push"), push("another push")]);
    for _ in 0..20 {
        ws.step();
    }
    let x = |ecs: &Ecs| ecs.world().get::<Transform>(body).unwrap().translation.x;
    assert_eq!(ecs.world().get::<KinematicBody>(body).unwrap().velocity, Vec3::ZERO, "landed: the fall taken out");
    let before = x(&ecs);
    ws.step();
    assert!((x(&ecs) - before - 0.2).abs() < 1e-4, "2 per second this step: {}", x(&ecs) - before);
    assert_eq!(ecs.world().get::<KinematicBody>(body).unwrap().velocity, Vec3::X * 2.0, "the record");
    ws.step();
    assert!((x(&ecs) - before - 0.4).abs() < 1e-4, "and goes on: {}", x(&ecs) - before);
}

/// A teleport puts the body where it says that step (through the floor and
/// all), its motion started over; a velocity change sent with it is kept,
/// and moves it from there after.
#[test]
fn a_teleport_puts_a_body_there_that_step() {
    let ecs = Ecs::new();
    let body = world(&ecs, true);
    let to = Vec3::new(-3.0, -6.0, 1.5);
    let mut ws = sim_with(&ecs, [GameBlock::new("respawn", Command { at: 21, teleport: Some(to), add: Vec3::X, ..Command::default() })]);
    for _ in 0..21 {
        ws.step();
    }
    {
        let world = ecs.world();
        assert_eq!(world.get::<Transform>(body).unwrap().translation, to, "under the floor: nothing in the way");
        assert_eq!(world.get::<KinematicMotion>(body), Some(&KinematicMotion::default()), "its motion starts over");
    }
    assert_eq!(ecs.world().get::<KinematicBody>(body).unwrap().velocity, Vec3::X);
    ws.step();
    let moved = ecs.world().get::<Transform>(body).unwrap().translation - to;
    assert!((moved - Vec3::X * 0.1).length() < 1e-4, "moved by its velocity again: {moved}");
}

/// A 2D level: a floor (top at y 0) and a wall (its face at x 2), both
/// `Collider2D`s on entities at z 0; and a 2D body, a capsule, at z `z` (a
/// sprite layered in front): it meets them as though at z 0.
fn world_2d(ecs: &Ecs, z: f32) -> Entity {
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:level2d", Prefab::default(), DynamicDelta::new());
    let mut world = ecs.world_mut();
    world.set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(DynamicDelta::new())));
    let level = world.spawn();
    world.insert(level, PrefabInstance::new(scene));
    for (at, size) in [(Vec3::new(0.0, -0.5, 0.0), [20.0, 1.0]), (Vec3::new(2.5, 2.0, 0.0), [1.0, 4.0])] {
        let solid = world.spawn();
        world.insert(solid, Parent::new(level));
        world.insert(solid, Transform::from_translation(at));
        world.insert(solid, Collider2D::rect(size.into()));
    }
    let body = world.spawn();
    world.insert(body, Parent::new(level));
    world.insert(body, Transform::from_translation(Vec3::new(0.0, 1.0, z)));
    let capsule = ColliderShape2D::Capsule { radius: 0.3, half_height: 0.2 };
    world.insert(body, Collider2D { shape: capsule, offset: [0.0, 0.5].into(), ..Collider2D::default() });
    world.insert(body, KinematicBody { velocity: Vec3::new(0.0, -4.0, 0.0), ..KinematicBody::default() });
    body
}

/// A 2D body in front of the level (z 3) lands on its floor and stops at
/// its wall, and never moves along z, though asked to.
#[test]
fn a_2d_body_meets_the_level_on_its_plane_and_never_leaves_its_z() {
    let ecs = Ecs::new();
    let body = world_2d(&ecs, 3.0);
    let push = Command { at: 11, add: Vec3::new(4.0, 0.0, 5.0), ..Command::default() };
    let mut ws = sim_with(&ecs, [GameBlock::new("push", push)]);
    for _ in 0..10 {
        ws.step();
    }
    let at = |ecs: &Ecs| ecs.world().get::<Transform>(body).unwrap().translation;
    assert!((at(&ecs).y - 0.01).abs() < 2e-3 && at(&ecs).z == 3.0, "landed, though at z 3: {}", at(&ecs));
    for _ in 0..20 {
        ws.step();
    }
    let stopped = at(&ecs);
    assert!((stopped.x - 1.69).abs() < 0.02, "stopped by the wall (its face at 2, the capsule 0.3 round): {stopped}");
    assert_eq!(stopped.z, 3.0, "never along z");
    let velocity = ecs.world().get::<KinematicBody>(body).unwrap().velocity;
    assert_eq!(velocity.z, 0.0, "the z asked for taken out: {velocity}");
}

#[test]
fn a_body_without_a_collider_is_skipped() {
    let ecs = Ecs::new();
    let body = world(&ecs, false);
    let mut ws = sim(&ecs);
    for _ in 0..5 {
        ws.step();
    }
    let world = ecs.world();
    assert_eq!(world.get::<Transform>(body).unwrap().translation, Vec3::new(0.0, 2.0, 0.0));
    assert!(world.get::<KinematicMotion>(body).is_none());
}

#[test]
fn a_platform_of_infinite_mass_carries_a_rider_with_a_solid_hat() {
    let ecs = Ecs::new();
    let rider = world(&ecs, true);
    let (platform, hat) = {
        let mut world = ecs.world_mut();
        let level = world.get::<Parent>(rider).unwrap().get();
        // The platform on the floor, sliding along x at 1 per second; nothing diverts it.
        let platform = world.spawn();
        world.insert(platform, Parent::new(level));
        world.insert(platform, Transform::from_translation(Vec3::new(0.0, 0.1, 0.0)));
        world.insert(platform, Collider::cuboid(Vec3::new(2.0, 0.2, 2.0)));
        world.insert(platform, KinematicBody { velocity: Vec3::X, mass: f32::INFINITY, ..KinematicBody::default() });
        // The rider standing on it, still (no game here to give it gravity).
        world.insert(rider, Transform::from_translation(Vec3::new(0.0, 0.21, 0.0)));
        world.insert(rider, KinematicBody { mass: 80.0, ..KinematicBody::default() });
        // A hat sunk into its head: part of the rider, so it never pushes the rider.
        let hat = world.spawn();
        world.insert(hat, Parent::new(rider));
        world.insert(hat, Transform::from_translation(Vec3::new(0.0, 1.5, 0.0)));
        world.insert(hat, Collider::cuboid(Vec3::splat(0.4)));
        (platform, hat)
    };
    let mut ws = sim(&ecs);
    for _ in 0..20 {
        ws.step();
    }
    let world = ecs.world();
    let at = |e| world.get::<Transform>(e).unwrap().translation;
    let (lift, feet) = (at(platform), at(rider));
    // 19 steps of 0.1 (the first step's dt is 0).
    assert!((lift.x - 1.9).abs() < 1e-3, "nothing diverted it: {lift}");
    assert!((feet.x - lift.x).abs() < 0.11 && (feet.y - 0.21).abs() < 0.02, "rode along on top: {feet} on {lift}");
    let motion = world.get::<KinematicMotion>(rider).unwrap();
    assert!(motion.grounded && motion.ground == Some(platform), "{motion:?}");
    assert!(motion.contacts.iter().all(|c| c.other != hat), "never met its own hat: {motion:?}");
}
