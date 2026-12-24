//! CSG objects in a real sim (docs/design/csg.md steps 2–3): an object makes
//! a mesh per material when it's there, makes them again (and only them)
//! when a primitive moves, and takes them away when it stops being one; its
//! collider holds every face, drawn or not.

use std::sync::{Arc, Mutex};

use okami_block::{Block, In, Io, Ports};
use okami_ecs::{DynamicDelta, Ecs, Entity, Parent, Prefab, PrefabBackend, PrefabInstance};
use okami_geometry::Ray;
use okami_sim::{
    ALL_LAYERS, COLLISION_WORLD, Collider, ColliderShape, Collision, Csg, CsgMade, CsgShape, FaceMade, GameBlock, KinematicBody,
    KinematicMotion, SimParallel, SimSettings,
    voxel::{MadeEntity, VoxelTypes},
};
use okami_visual::okami_asset::{ContentPort, Registry};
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

/// Per step: the heights two rays straight down hit (at x = 0 and x = 2).
type Seen = Arc<Mutex<Vec<[Option<f32>; 2]>>>;

#[derive(Ports)]
struct Probe {
    #[input(requests = COLLISION_WORLD)]
    collision: In<Collision>,
    seen: Seen,
}

#[okami_block::block]
impl Block for Probe {
    fn process(&mut self, io: &Io) {
        let collision = io.read(self.collision);
        let down = |x: f32| collision.raycast(Ray::new(Vec3::new(x, 10.0, 0.0), Vec3::NEG_Y), 100.0, ALL_LAYERS).map(|h| h.point.y);
        self.seen.lock().unwrap().push([down(0.0), down(2.0)]);
    }
}

/// A floor (its top drawn by nothing: `emit = false`) with a pit cut in it
/// at x = 2: rays find the top where nothing's drawn, and the pit's bottom.
#[test]
fn an_objects_collider_is_every_face_drawn_or_not() {
    let ecs = Ecs::new();
    let room = {
        let registry = Registry::new();
        let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:root", Prefab::default(), DynamicDelta::new());
        let mut world = ecs.world_mut();
        world.set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(DynamicDelta::new())));
        let root = world.spawn();
        world.insert(root, Transform::default());
        world.insert(root, PrefabInstance::new(scene));
        let room = world.spawn();
        world.insert(room, Parent::new(root));
        world.insert(room, Transform::default());
        world.insert(room, Csg::default());
        let floor = world.spawn();
        world.insert(floor, Parent::new(room));
        world.insert(floor, Transform::from_translation(Vec3::new(0.0, -0.5, 0.0)));
        let shape = "shape = { box = { size = [6, 1, 6] } }\nfaces.top = { type = \"material\", emit = false }";
        world.insert(floor, toml::from_str::<CsgShape>(shape).unwrap());
        let pit = world.spawn();
        world.insert(pit, Parent::new(room));
        world.insert(pit, Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)));
        world.insert(pit, toml::from_str::<CsgShape>("op = \"subtract\"").unwrap());
        room
    };
    let seen: Seen = Arc::default();
    let probe = Probe { collision: In::default(), seen: seen.clone() };
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let parallel = SimParallel::default().with_game([GameBlock::new("probe", probe)]);
    let mut ws = okami_sim::workstream_with_parallel(&settings, &ecs, parallel).unwrap();
    for _ in 0..4 {
        ws.step();
    }
    let world = ecs.world();
    let colliders: Vec<_> = world.entities().filter(|&e| world.get::<CsgMade>(e).is_some() && world.get::<Collider>(e).is_some()).collect();
    assert_eq!(colliders.len(), 1, "one collider");
    assert_eq!(world.get::<Parent>(colliders[0]).map(|p| p.get()), Some(room));
    drop(world);
    let last = *seen.lock().unwrap().last().unwrap();
    assert_eq!(last, [Some(0.0), Some(-0.5)], "the undrawn top, and the pit's bottom");
}

/// A capsule body falls onto a CSG floor and walks up its ramp: the solver
/// meets the object's triangle mesh as it would a box.
#[test]
fn a_body_stands_on_a_csg_floor_and_walks_up_its_ramp() {
    let ecs = Ecs::new();
    let body = {
        let registry = Registry::new();
        let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:level", Prefab::default(), DynamicDelta::new());
        let mut world = ecs.world_mut();
        world.set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(DynamicDelta::new())));
        let level = world.spawn();
        world.insert(level, PrefabInstance::new(scene));
        let room = world.spawn();
        world.insert(room, Parent::new(level));
        world.insert(room, Transform::default());
        world.insert(room, Csg::default());
        let floor = world.spawn();
        world.insert(floor, Parent::new(room));
        world.insert(floor, Transform::from_translation(Vec3::new(0.0, -0.5, 0.0)));
        world.insert(floor, toml::from_str::<CsgShape>("shape = { box = { size = [20, 1, 20] } }").unwrap());
        // A ramp rising 1 over 4 towards -z, its foot at z = -1.
        let ramp = world.spawn();
        world.insert(ramp, Parent::new(room));
        world.insert(ramp, Transform::from_translation(Vec3::new(0.0, 0.5, -3.0)));
        world.insert(ramp, toml::from_str::<CsgShape>("shape = { wedge = { size = [2, 1, 4] } }").unwrap());
        let body = world.spawn();
        world.insert(body, Parent::new(level));
        world.insert(body, Transform::from_translation(Vec3::new(0.0, 2.0, 1.0)));
        let capsule = ColliderShape::Capsule { radius: 0.3, half_height: 0.5 };
        world.insert(body, Collider { shape: capsule, offset: Vec3::Y * 0.8, ..Collider::default() });
        world.insert(body, KinematicBody { velocity: Vec3::new(0.0, -4.0, 0.0), ..KinematicBody::default() });
        body
    };
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let mut ws = okami_sim::workstream_with_parallel(&settings, &ecs, SimParallel::default()).unwrap();
    for _ in 0..20 {
        ws.step();
    }
    {
        let world = ecs.world();
        let feet = world.get::<Transform>(body).unwrap().translation;
        let motion = world.get::<KinematicMotion>(body).unwrap().clone();
        assert!(feet.y.abs() < 0.02 && motion.grounded, "on the floor: {feet}, {motion:?}");
    }
    // Up the ramp: 1 a second towards -z (and down a little, to keep to it).
    let mut walk = *ecs.world().get::<KinematicBody>(body).unwrap();
    walk.velocity = Vec3::new(0.0, -1.0, -1.0);
    ecs.world_mut().insert(body, walk);
    for _ in 0..30 {
        ws.step();
    }
    let feet = ecs.world().get::<Transform>(body).unwrap().translation;
    // z = -2: a quarter of the way up the ramp from its foot at -1, so 0.25 high.
    assert!((feet.z + 2.0).abs() < 0.3, "walked to z = -2: {feet}");
    let height = (-1.0 - feet.z) / 4.0;
    assert!((feet.y - height).abs() < 0.08, "on the slope, {height} high: {feet}");
}

/// A marker a face brush type puts on what it makes: its face's name and
/// the type's `height` property.
#[derive(Debug, Clone, PartialEq)]
struct Tuft {
    face: String,
    height: f32,
}

impl okami_ecs::Component for Tuft {}

#[derive(serde::Deserialize, serde::Serialize, Default)]
#[serde(default)]
struct Grass {
    height: f32,
}

/// A game's face brush type: the face isn't drawn, and a tuft stands at its
/// middle, `height` above it. A face naming a type there isn't is drawn in
/// the default material.
#[test]
fn a_games_face_brush_type_makes_its_faces() {
    let ecs = Ecs::new();
    let room = {
        let mut world = ecs.world_mut();
        let room = world.spawn();
        world.insert(room, Transform::default());
        world.insert(room, Csg::default());
        let block = world.spawn();
        world.insert(block, Parent::new(room));
        world.insert(block, Transform::from_translation(Vec3::new(0.0, 0.5, 0.0)));
        let shape = "shape = { box = { size = [2, 1, 2] } }\nfaces.top = { type = \"grass\", height = 0.25 }\nfaces.left = { type = \"moss\" }";
        world.insert(block, toml::from_str::<CsgShape>(shape).unwrap());
        room
    };
    let mut types = VoxelTypes::default();
    types.faces.add::<Grass>("grass", |p, face| {
        let at = face.centre + face.normal * p.height;
        FaceMade::hidden().with(
            MadeEntity::new("tuft").with(Tuft { face: face.name.to_owned(), height: p.height }).with(Transform::from_translation(at)),
        )
    });
    // Listed for editors with its default properties.
    let infos = types.faces.infos();
    assert_eq!(infos.len(), 1);
    assert_eq!((infos[0].name.as_str(), infos[0].grid.as_str()), ("grass", "faces"));
    assert!(infos[0].properties.contains_key("height"), "{:?}", infos[0].properties);
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let mut ws = okami_sim::workstream_with_parallel(&settings, &ecs, SimParallel::default().with_voxels(types)).unwrap();
    ws.step();
    ws.step();
    let world = ecs.world();
    let tufts: Vec<_> = world.entities().filter(|&e| world.get::<Tuft>(e).is_some()).collect();
    assert_eq!(tufts.len(), 1);
    let tuft = tufts[0];
    assert_eq!(world.get::<Tuft>(tuft), Some(&Tuft { face: "top".into(), height: 0.25 }));
    assert_eq!(world.get::<Transform>(tuft).unwrap().translation, Vec3::new(0.0, 1.25, 0.0), "above the top's middle");
    assert_eq!(world.get::<Parent>(tuft).map(|p| p.get()), Some(room));
    assert_eq!(world.get::<CsgMade>(tuft).map(|m| m.object), Some(room));
    // The top isn't drawn: five faces of two triangles, three vertices each
    // (the left, an unknown type, in the default material like the rest).
    let drawn: u32 = world.entities().filter_map(|e| world.get::<MeshDraw>(e)?.mesh.get().map(|m| m.vertices)).sum();
    assert_eq!(drawn, 5 * 2 * 3);
}
