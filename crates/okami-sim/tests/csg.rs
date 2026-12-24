//! CSG objects in a real sim (docs/design/csg.md step 2): an object makes
//! a mesh per material when it's there, makes them again (and only them)
//! when a primitive moves, and takes them away when it stops being one.

use okami_ecs::{Ecs, Entity, Parent};
use okami_sim::{Csg, CsgMade, CsgShape, SimParallel, SimSettings};
use okami_visual::{Transform, glam::Vec3, static_mesh::MeshDraw};

struct Game {
    ecs: Ecs,
    ws: okami_block::Workstream,
    room: Entity,
    cutter: Entity,
}

fn game() -> Game {
    let ecs = Ecs::new();
    let (room, cutter) = {
        let mut world = ecs.world_mut();
        let room = world.spawn();
        world.insert(room, Transform::default());
        world.insert(room, Csg::default());
        let block = world.spawn();
        world.insert(block, Parent::new(room));
        world.insert(block, Transform::default());
        world.insert(block, CsgShape::default());
        let cutter = world.spawn();
        world.insert(cutter, Parent::new(room));
        world.insert(cutter, Transform::from_translation(Vec3::new(0.5, 0.5, 0.5)));
        let shape: CsgShape = toml::from_str("op = \"subtract\"").unwrap();
        world.insert(cutter, shape);
        (room, cutter)
    };
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let ws = okami_sim::workstream_with_parallel(&settings, &ecs, SimParallel::default()).unwrap();
    Game { ecs, ws, room, cutter }
}

/// What the keeper made: each entity, its parent and its mesh's vertex count.
fn made(g: &Game) -> Vec<(Entity, Entity, u32)> {
    let world = g.ecs.world();
    world
        .entities()
        .filter_map(|e| {
            let mark = world.get::<CsgMade>(e)?;
            let parent = world.get::<Parent>(e)?.get();
            assert_eq!(mark.object, parent);
            let draw = world.get::<MeshDraw>(e)?;
            Some((e, parent, draw.mesh.get().map_or(0, |m| m.vertices)))
        })
        .collect()
}

#[test]
fn an_object_makes_its_mesh_and_makes_it_again_when_a_primitive_moves() {
    let mut g = game();
    g.ws.step();
    g.ws.step();
    let first = made(&g);
    // A cube with a corner bitten out: one mesh (every face the default material).
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].1, g.room);
    assert!(first[0].2 > 36, "more than a cube's triangles: {}", first[0].2);

    // Nothing changed: nothing made again.
    g.ws.step();
    assert_eq!(made(&g), first);

    // The cutter moves out of the cube: the plain cube, made again.
    g.ecs.world_mut().insert(g.cutter, Transform::from_translation(Vec3::new(5.0, 0.0, 0.0)));
    g.ws.step();
    g.ws.step();
    let second = made(&g);
    assert_eq!(second.len(), 1, "{second:?}");
    assert_ne!(second[0].0, first[0].0, "a new entity");
    assert_eq!(second[0].2, 36, "a cube: 12 triangles");
    assert!(!g.ecs.world().contains(first[0].0), "the old one went");

    // No longer an object: what it made goes.
    g.ecs.world_mut().remove::<Csg>(g.room);
    g.ws.step();
    g.ws.step();
    assert!(made(&g).is_empty());
}
