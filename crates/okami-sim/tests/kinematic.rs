//! Kinematic bodies in a real sim: `MoveKinematicBodies` moves a body by
//! its desired velocity against the collision world, a step behind it
//! (docs/design/collision.md §11).

use std::sync::Arc;

use okami_ecs::{DynamicDelta, Ecs, Entity, Parent, Prefab, Scene, SceneBackend};
use okami_sim::{Collider, ColliderShape, KinematicBody, KinematicMotion, SimParallel, SimSettings, Teleport};
use okami_visual::okami_asset::{ContentPort, Registry};
use okami_visual::{Transform, glam::Vec3};

/// A level root (a `Prefab` of an empty scene), a floor under it (its top
/// at y 0), and a capsule body 1.6 tall standing 2 above it.
fn world(ecs: &Ecs, with_collider: bool) -> Entity {
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:level", Scene::default(), DynamicDelta::new());
    let mut world = ecs.world_mut();
    world.set_asset(scene.key(), SceneBackend::Loaded(Arc::new(DynamicDelta::new())));
    let level = world.spawn();
    world.insert(level, Prefab::new(scene));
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

/// A `Teleport` puts the body where it says (through the floor and all),
/// standing still, and is taken off; it falls and lands from there.
#[test]
fn a_teleport_puts_a_body_there_and_is_taken_off() {
    let ecs = Ecs::new();
    let body = world(&ecs, true);
    let mut ws = sim(&ecs);
    for _ in 0..20 {
        ws.step();
    }
    let to = Vec3::new(-3.0, -6.0, 1.5);
    ecs.world_mut().insert(body, Teleport { to });
    ws.step();
    {
        let world = ecs.world();
        assert_eq!(world.get::<Transform>(body).unwrap().translation, to, "under the floor: nothing in the way");
        assert!(world.get::<Teleport>(body).is_none(), "taken off");
        assert_eq!(world.get::<KinematicMotion>(body), Some(&KinematicMotion::default()), "its motion starts over");
    }
    ws.step();
    assert_ne!(ecs.world().get::<Transform>(body).unwrap().translation, to, "moved by its velocity again");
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
