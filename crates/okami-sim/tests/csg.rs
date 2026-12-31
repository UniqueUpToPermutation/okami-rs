//! CSG objects in a real sim (docs/design/csg.md steps 2–3): an object makes
//! a mesh per material when it's there, makes them again (and only them)
//! when a primitive moves, and takes them away when it stops being one; its
//! collider holds every face, drawn or not.

use std::sync::{Arc, Mutex};

use okami_block::{Block, In, Io, Ports};
use okami_ecs::{Disabled, DynamicDelta, Ecs, Entity, Parent, Prefab, PrefabBackend, PrefabInstance, Server, World};
use okami_geometry::{BRUSH, Channels, CsgOp, EdgeTopology, FaceTopology, MeshRef, MeshShape, Points, PrimitiveShape, Ray};
use okami_sim::{
    ALL_LAYERS, COLLISION_WORLD, Collider, ColliderShape, Collision, Csg, CsgComposite, FaceChange, FaceMade, FaceOutput, GameBlock, KinematicBody,
    KinematicMotion, SimParallel, SimSettings,
    brush::{BrushMade, BrushSets, BrushTypes, MadeEntity},
    csg::{SOURCE_CHILD, SOURCE_FACE},
};
use okami_visual::okami_asset::{ContentPort, Registry};
use okami_visual::{Transform, glam::Vec3, static_mesh::MeshDraw};

/// `size`, a box or a wedge.
fn cube(size: [f32; 3]) -> PrimitiveShape {
    PrimitiveShape::Box { size: size.into() }
}

fn wedge(size: [f32; 3]) -> PrimitiveShape {
    PrimitiveShape::Wedge { size: size.into() }
}

/// `entity` made a piece: `shape`'s mesh data, its faces' brushes by name.
fn piece(world: &mut World, entity: Entity, shape: PrimitiveShape, op: CsgOp, brushes: &[(&str, u32)]) {
    let mut mesh = shape.to_mesh().data().unwrap();
    let mut numbers = vec![0u32; mesh.faces.len()];
    for &(name, number) in brushes {
        numbers[mesh.faces.find(name).unwrap() as usize] = number;
    }
    mesh.faces.channels.set(BRUSH, numbers);
    world.insert(entity, mesh.points);
    world.insert(entity, mesh.edges);
    world.insert(entity, mesh.faces);
    world.insert(entity, Csg::piece(op));
}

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
        piece(&mut world, block, cube([1.0; 3]), CsgOp::Union, &[]);
        let cutter = world.spawn();
        world.insert(cutter, Parent::new(room));
        world.insert(cutter, Transform::from_translation(Vec3::new(0.5, 0.5, 0.5)));
        piece(&mut world, cutter, cube([1.0; 3]), CsgOp::Subtract, &[]);
        (room, cutter)
    };
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let ws = okami_sim::workstream_with_parallel(&settings, &ecs, SimParallel::default()).unwrap();
    Game { ecs, ws, room, cutter }
}

/// What's drawn of the object: each entity, its parent and its mesh's vertex count.
fn made(g: &Game) -> Vec<(Entity, Entity, u32)> {
    let world = g.ecs.world();
    world
        .entities()
        .filter_map(|e| {
            let mark = world.get::<BrushMade>(e)?;
            let parent = world.get::<Parent>(e)?.get();
            assert_eq!(mark.grid, parent);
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
        dress(&mut world, room, "palette.1 = { type = \"material\", emit = false }");
        let floor = world.spawn();
        world.insert(floor, Parent::new(room));
        world.insert(floor, Transform::from_translation(Vec3::new(0.0, -0.5, 0.0)));
        piece(&mut world, floor, cube([6.0, 1.0, 6.0]), CsgOp::Union, &[("top", 1)]);
        let pit = world.spawn();
        world.insert(pit, Parent::new(room));
        world.insert(pit, Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)));
        piece(&mut world, pit, cube([1.0; 3]), CsgOp::Subtract, &[]);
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
    let colliders: Vec<_> = world.entities().filter(|&e| world.get::<BrushMade>(e).is_some() && world.get::<Collider>(e).is_some()).collect();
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
        piece(&mut world, floor, cube([20.0, 1.0, 20.0]), CsgOp::Union, &[]);
        // A ramp rising 1 over 4 towards -z, its foot at z = -1.
        let ramp = world.spawn();
        world.insert(ramp, Parent::new(room));
        world.insert(ramp, Transform::from_translation(Vec3::new(0.0, 0.5, -3.0)));
        piece(&mut world, ramp, wedge([2.0, 1.0, 4.0]), CsgOp::Union, &[]);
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
        dress(&mut world, room, "palette.1 = { type = \"grass\", height = 0.25 }\npalette.2 = { type = \"moss\" }");
        let block = world.spawn();
        world.insert(block, Parent::new(room));
        world.insert(block, Transform::from_translation(Vec3::new(0.0, 0.5, 0.0)));
        piece(&mut world, block, cube([2.0, 1.0, 2.0]), CsgOp::Union, &[("top", 1), ("left", 2)]);
        room
    };
    let mut types = BrushTypes::default();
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
    assert_eq!(world.get::<BrushMade>(tuft).map(|m| m.grid), Some(room));
    // The top isn't drawn: five faces of two triangles, three vertices each
    // (the left, an unknown type, in the default material like the rest).
    let drawn: u32 = world.entities().filter_map(|e| world.get::<MeshDraw>(e)?.mesh.get().map(|m| m.vertices)).sum();
    assert_eq!(drawn, 5 * 2 * 3);
}

/// The pieces' mesh on the object, a step after they're there, as are the
/// meshes made of it.
#[test]
fn the_composite_is_on_the_object() {
    let mut g = game();
    g.ws.step();
    assert_eq!(made(&g).len(), 1, "drawn in the step that composed it");
    let world = g.ecs.world();
    let read = |e| MeshRef::new(world.get::<Points>(e).unwrap(), world.get::<EdgeTopology>(e).unwrap(), world.get::<FaceTopology>(e).unwrap()).unwrap();
    assert_eq!(read(g.cutter).faces().len(), 6, "its own, as it was");
    let mesh = read(g.room);
    // A cube with a corner bitten out: its six faces, and three of the cutter's.
    assert!(mesh.is_closed());
    assert_eq!((mesh.points().positions.len(), mesh.edges().len(), mesh.faces().len()), (14, 21, 9));
    let sources = mesh.faces().channels.get::<u32>(SOURCE_CHILD).unwrap();
    assert_eq!(sources.iter().filter(|&&child| child == 1).count(), 3);
    assert_eq!(mesh.faces().channels.get::<u32>(SOURCE_FACE).unwrap().len(), 9);
    let composite = world.get::<CsgComposite>(g.room).unwrap();
    assert_eq!((composite.children().len(), composite.child(1)), (2, Some(g.cutter)));
    drop(world);

    // Its palette changed: finished again, not composed again.
    let (was, drawn) = (composite_of(&g), made(&g));
    dress(&mut g.ecs.world_mut(), g.room, "brush = 1\npalette.1 = { type = \"material\", uv = { scale = 2.0 } }");
    g.ws.step();
    g.ws.step();
    assert!(std::ptr::eq(&*composite_of(&g), &*was));
    assert_ne!(made(&g), drawn);

    // A piece no more: composed without it, its mesh still its own. The object gone: its mesh too.
    g.ecs.world_mut().remove::<Csg>(g.cutter);
    g.ws.step();
    g.ws.step();
    assert_eq!(made(&g).iter().map(|m| m.2).sum::<u32>(), 36, "a whole cube");
    assert!(g.ecs.world().get::<Points>(g.cutter).is_some());
    g.ecs.world_mut().remove::<Csg>(g.room);
    g.ws.step();
    g.ws.step();
    assert!(g.ecs.world().get::<CsgComposite>(g.room).is_none() && g.ecs.world().get::<Points>(g.room).is_none());
}

fn composite_of(g: &Game) -> CsgComposite {
    g.ecs.world().get::<CsgComposite>(g.room).unwrap().clone()
}

/// The composite's faces have their pieces' channels.
#[test]
fn a_pieces_channels_are_kept() {
    let mut g = game();
    let mut faces = g.ecs.world().get::<FaceTopology>(g.cutter).unwrap().clone();
    faces.channels = Channels::new(6);
    faces.channels.set("heat", vec![1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0]);
    g.ecs.world_mut().insert(g.cutter, faces);
    g.ws.step();
    g.ws.step();
    assert!(made(&g).iter().map(|m| m.2).sum::<u32>() > 36, "the corner's bitten out");
    let world = g.ecs.world();
    let channels = &world.get::<FaceTopology>(g.room).unwrap().channels;
    let (heat, faces, children) =
        (channels.get::<f32>("heat").unwrap(), channels.get::<u32>(SOURCE_FACE).unwrap(), channels.get::<u32>(SOURCE_CHILD).unwrap());
    for ((&heat, &face), &child) in heat.iter().zip(faces).zip(children) {
        assert_eq!(heat, if child == 1 { face as f32 + 1.0 } else { 0.0 }, "a face without one has the default");
    }
}

/// Gone back to before a move was composed: composed again, from what was then.
#[test]
fn going_back_composes_again() {
    let mut g = game();
    // (Only what's shared goes back.)
    g.ecs.world_mut().insert(g.room, Server::default());
    g.ws.step();
    g.ecs.world_mut().insert(g.cutter, Transform::from_translation(Vec3::new(5.0, 0.0, 0.0)));
    // The move is in, what comes of it isn't.
    let before = g.ecs.world_mut().snapshot();
    let triangles = |g: &Game| made(g).iter().map(|m| m.2).sum::<u32>();
    assert!(triangles(&g) > 36);
    for _ in 0..2 {
        g.ws.step();
        g.ws.step();
        assert_eq!(triangles(&g), 36, "a whole cube");
        g.ecs.world_mut().load_snapshot(&before);
        assert!(triangles(&g) > 36, "as it was");
    }
}

/// A mesh of more faces than a byte counts: each has its own brush.
#[test]
fn faces_past_256_have_their_own_brushes() {
    // A drum of 300 sides, `f0`..`f299`, its lids last; side 260 isn't drawn.
    let sides = 300;
    let round = |y: f32| (0..sides).map(move |i| (i as f32 / sides as f32 * std::f32::consts::TAU, y));
    let vertices: Vec<Vec3> = round(0.0).chain(round(1.0)).map(|(a, y)| Vec3::new(a.cos() * 10.0, y, -a.sin() * 10.0)).collect();
    let mut faces: Vec<Vec<u32>> = (0..sides).map(|i| vec![i, (i + 1) % sides, (i + 1) % sides + sides, i + sides]).collect();
    faces.push((0..sides).rev().collect());
    faces.push((sides..2 * sides).collect());
    let names: Vec<String> = (0..faces.len()).map(|i| format!("f{i}")).collect();
    let shape = PrimitiveShape::Mesh(MeshShape { vertices, faces, names });
    let ecs = Ecs::new();
    {
        let mut world = ecs.world_mut();
        let room = world.spawn();
        world.insert(room, Transform::default());
        // (Not snapped: that turns sides this narrow.)
        dress(&mut world, room, "grid = 0.0\npalette.1 = { type = \"marker\" }");
        let drum = world.spawn();
        world.insert(drum, Parent::new(room));
        piece(&mut world, drum, shape, CsgOp::Union, &[("f260", 1)]);
    }
    let seen: Arc<Mutex<Vec<(String, Vec3)>>> = Arc::default();
    let mut types = BrushTypes::default();
    let log = seen.clone();
    types.faces.add::<Grass>("marker", move |_, face| {
        log.lock().unwrap().push((face.name.to_owned(), face.normal));
        FaceMade::hidden()
    });
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let mut ws = okami_sim::workstream_with_parallel(&settings, &ecs, SimParallel::default().with_voxels(types)).unwrap();
    ws.step();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["f260"], "once, its own (not f4's too)");
    let middle = 260.5 / sides as f32 * std::f32::consts::TAU;
    assert!(seen[0].1.abs_diff_eq(Vec3::new(middle.cos(), 0.0, -middle.sin()), 1e-3), "{}", seen[0].1);
}

/// Two boxes apart, a lamp on the first's top. What its brush was run for,
/// and the lamps there are.
struct Lamps {
    ecs: Ecs,
    ws: okami_block::Workstream,
    room: Entity,
    lit: Entity,
    other: Entity,
    runs: Arc<Mutex<Vec<FaceChange>>>,
}

impl Lamps {
    fn new(reach: u32) -> Self {
        let ecs = Ecs::new();
        let (room, lit, other) = {
            let mut world = ecs.world_mut();
            let room = world.spawn();
            world.insert(room, Transform::default());
            dress(&mut world, room, "palette.1 = { type = \"lamp\" }\npalette.2 = { type = \"material\", uv = { scale = 2.0 } }");
            let mut spawn = |at: Vec3, brushes: &[(&str, u32)]| {
                let entity = world.spawn();
                world.insert(entity, Parent::new(room));
                world.insert(entity, Transform::from_translation(at));
                piece(&mut world, entity, cube([1.0; 3]), CsgOp::Union, brushes);
                entity
            };
            (room, spawn(Vec3::ZERO, &[("top", 1)]), spawn(Vec3::new(4.0, 0.0, 0.0), &[]))
        };
        let runs: Arc<Mutex<Vec<FaceChange>>> = Arc::default();
        let (mut types, log) = (BrushTypes::default(), runs.clone());
        types.faces.add_output::<Grass>("lamp", reach, move |_, face| {
            log.lock().unwrap().push(face.change);
            assert_eq!(face.neighbours.len(), if reach == 0 { 0 } else { 4 }, "the sides");
            if face.change == FaceChange::Touched {
                return FaceOutput::Keep;
            }
            let tuft = Tuft { face: face.name.to_owned(), height: face.centre.y };
            FaceMade::hidden().with(MadeEntity::new("lamp").with(tuft)).into()
        });
        let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
        let ws = okami_sim::workstream_with_parallel(&settings, &ecs, SimParallel::default().with_voxels(types)).unwrap();
        let mut lamps = Self { ecs, ws, room, lit, other, runs };
        lamps.step();
        assert_eq!(lamps.take_runs(), [FaceChange::Created]);
        lamps
    }

    fn step(&mut self) {
        self.ws.step();
        self.ws.step();
    }

    fn take_runs(&self) -> Vec<FaceChange> {
        std::mem::take(&mut self.runs.lock().unwrap())
    }

    fn all<T: okami_ecs::Component>(&self) -> Vec<Entity> {
        let world = self.ecs.world();
        world.entities().filter(|&e| world.get::<T>(e).is_some()).collect()
    }

    fn drawn(&self) -> u32 {
        let world = self.ecs.world();
        world.entities().filter_map(|e| world.get::<MeshDraw>(e)?.mesh.get().map(|m| m.vertices)).sum()
    }
}

/// Moving one box runs only the brushes on the faces that changes: a lamp
/// on another stays the entity it was, its face still drawn as it said.
#[test]
fn moving_a_box_leaves_a_distant_lamp() {
    let mut g = Lamps::new(1);
    let (lamp, meshes) = (g.all::<Tuft>(), g.all::<MeshDraw>());
    assert_eq!((lamp.len(), g.drawn()), (1, 11 * 6), "one top isn't drawn");

    g.ecs.world_mut().insert(g.other, Transform::from_translation(Vec3::new(4.0, 0.5, 1.0)));
    g.step();
    assert_eq!((g.all::<Tuft>(), g.take_runs()), (lamp.clone(), vec![]));
    assert_ne!(g.all::<MeshDraw>(), meshes);
    assert_eq!(g.drawn(), 11 * 6, "still not drawn");

    // Its own box moved: made again.
    g.ecs.world_mut().insert(g.lit, Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)));
    g.step();
    assert_eq!(g.take_runs(), [FaceChange::Changed]);
    let moved = g.all::<Tuft>();
    assert!(moved.len() == 1 && moved != lamp, "{moved:?}");
    assert_eq!(g.ecs.world().get::<Tuft>(moved[0]).unwrap().height, 1.5);

    // Its box gone, though another still stands: gone too. (The other is in
    // its place now, and has no lamp.)
    g.ecs.world_mut().despawn(g.lit);
    g.step();
    assert_eq!((g.all::<Tuft>(), g.drawn()), (vec![], 12 * 3));
}

/// A face beside one that changed runs its brush again if its type looks
/// that far, and may keep what it made; the collider stays the one it was
/// unless a shape changes, or the layers.
#[test]
fn a_face_beside_a_changed_one_is_touched() {
    for reach in [0, 1] {
        let mut g = Lamps::new(reach);
        let (lamp, collider, meshes) = (g.all::<Tuft>(), g.all::<Collider>(), g.all::<MeshDraw>());
        piece(&mut g.ecs.world_mut(), g.lit, cube([1.0; 3]), CsgOp::Union, &[("top", 1), ("left", 2)]);
        g.step();
        let touched = if reach == 0 { vec![] } else { vec![FaceChange::Touched] };
        assert_eq!((g.take_runs(), g.all::<Tuft>(), g.all::<Collider>()), (touched, lamp.clone(), collider.clone()));
        assert_ne!(g.all::<MeshDraw>(), meshes, "the left has another look");
        assert_eq!(g.drawn(), 11 * 6, "the top still not drawn");

        // The same brushes by other numbers: nothing changes.
        let meshes = g.all::<MeshDraw>();
        dress(&mut g.ecs.world_mut(), g.room, "palette.4 = { type = \"lamp\" }\npalette.7 = { type = \"material\", uv = { scale = 2.0 } }");
        piece(&mut g.ecs.world_mut(), g.lit, cube([1.0; 3]), CsgOp::Union, &[("top", 4), ("left", 7)]);
        g.step();
        assert_eq!((g.take_runs(), g.all::<Tuft>(), g.all::<MeshDraw>()), (vec![], lamp.clone(), meshes.clone()));

        let mut object = g.ecs.world().get::<Csg>(g.room).unwrap().clone();
        object.collision_layers = okami_sim::CollisionLayers::NONE;
        g.ecs.world_mut().insert(g.room, object);
        g.step();
        let moved = g.all::<Collider>();
        assert!(moved.len() == 1 && moved != collider, "{moved:?}");
        assert_eq!(g.ecs.world().get::<Collider>(moved[0]).unwrap().layers, okami_sim::CollisionLayers::NONE);
        assert_eq!((g.all::<Tuft>(), g.all::<MeshDraw>()), (lamp, meshes));
    }
}

/// Gone back to before a lamp's box moved: the lamp that was there then.
#[test]
fn going_back_takes_back_what_a_face_made() {
    let mut g = Lamps::new(1);
    // (Only what's shared goes back.)
    g.ecs.world_mut().insert(g.room, Server::default());
    let before = g.ecs.world_mut().snapshot();
    let height = |g: &Lamps| g.all::<Tuft>().iter().map(|&e| g.ecs.world().get::<Tuft>(e).unwrap().height).collect::<Vec<_>>();
    for _ in 0..2 {
        g.ecs.world_mut().insert(g.lit, Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)));
        g.step();
        assert_eq!((height(&g), g.take_runs()), (vec![1.5], vec![FaceChange::Changed]));
        g.ecs.world_mut().load_snapshot(&before);
        g.step();
        assert_eq!((height(&g), g.take_runs()), (vec![0.5], vec![]), "as it was, not made again");
        assert_eq!(g.drawn(), 11 * 6);
    }
}

/// `entity` made an object as `text` says: its `palette` the [`BrushSets`]', the
/// rest its [`Csg`]'s.
fn dress(world: &mut World, entity: Entity, text: &str) {
    let (brushes, csg): (Vec<&str>, Vec<&str>) = text.lines().partition(|line| line.starts_with("palette"));
    world.insert(entity, toml::from_str::<Csg>(&csg.join("\n")).unwrap());
    world.insert(entity, toml::from_str::<BrushSets>(&brushes.join("\n")).unwrap());
}

/// A face's number is its brush in its own object's palette; a number not
/// there is the default material, and 0 the object's own brush.
#[test]
fn a_faces_number_is_a_brush_of_its_objects_palette() {
    let mut g = game();
    dress(&mut g.ecs.world_mut(), g.room, "brush = 2\npalette.1 = { type = \"material\" }\npalette.2 = { type = \"material\", emit = false }");
    let steps = |g: &mut Game| {
        g.ws.step();
        g.ws.step();
        made(g).iter().map(|m| m.2).sum::<u32>()
    };
    assert_eq!(steps(&mut g), 0, "every face the object's brush: none drawn");
    // The hole's three faces are the cutter's bottom, left and back.
    piece(&mut g.ecs.world_mut(), g.cutter, cube([1.0; 3]), CsgOp::Subtract, &[("bottom", 1)]);
    assert_eq!(steps(&mut g), 6, "one of two triangles");
    let world = g.ecs.world();
    let brushes = world.get::<FaceTopology>(g.room).unwrap().channels.get::<u32>("brush").unwrap().to_vec();
    assert_eq!((brushes.iter().filter(|&&b| b == 1).count(), brushes.iter().filter(|&&b| b == 0).count()), (1, 8));
    drop(world);
    piece(&mut g.ecs.world_mut(), g.cutter, cube([1.0; 3]), CsgOp::Subtract, &[("bottom", 9)]);
    assert_eq!(steps(&mut g), 6, "no such brush: drawn all the same");
}

/// A piece's own children aren't combined, and what an entity is follows
/// what it's under: its mesh is its own as a piece, its pieces' as an object.
#[test]
fn objects_do_not_nest() {
    let mut g = game();
    let faces = |g: &Game, e| g.ecs.world().get::<FaceTopology>(e).map(|faces| faces.len());
    let steps = |g: &mut Game| (0..3).for_each(|_| g.ws.step());
    // A piece of the cutter, a piece itself.
    let deep = {
        let mut world = g.ecs.world_mut();
        let deep = world.spawn();
        world.insert(deep, Parent::new(g.cutter));
        world.insert(deep, Transform::default());
        piece(&mut world, deep, cube([5.0; 3]), CsgOp::Union, &[]);
        deep
    };
    steps(&mut g);
    assert_eq!((faces(&g, g.room), faces(&g, g.cutter), faces(&g, deep)), (Some(9), Some(6), Some(6)));
    assert!(g.ecs.world().get::<CsgComposite>(g.cutter).is_none());

    // Out of the object: one itself, of what's under it.
    g.ecs.world_mut().remove::<Parent>(g.cutter);
    steps(&mut g);
    assert_eq!((faces(&g, g.room), g.ecs.world().get::<CsgComposite>(g.cutter).unwrap().child(0)), (Some(6), Some(deep)));

    // And in again: what it was made is gone, a mesh of its own is its to give.
    g.ecs.world_mut().insert(g.cutter, Parent::new(g.room));
    steps(&mut g);
    assert!(faces(&g, g.cutter).is_none() && g.ecs.world().get::<CsgComposite>(g.cutter).is_none());
    piece(&mut g.ecs.world_mut(), g.cutter, cube([1.0; 3]), CsgOp::Subtract, &[]);
    steps(&mut g);
    assert_eq!((faces(&g, g.room), faces(&g, g.cutter)), (Some(9), Some(6)));

    // An object with no piece keeps its own mesh, and nothing's made of it.
    g.ecs.world_mut().despawn(deep);
    g.ecs.world_mut().remove::<Parent>(g.cutter);
    steps(&mut g);
    assert_eq!((faces(&g, g.room), faces(&g, g.cutter)), (Some(6), Some(6)));
    assert!(g.ecs.world().get::<CsgComposite>(g.cutter).is_none());
}

/// A dump writes the pieces' meshes, not the object's: that's combined again.
#[test]
fn a_dump_leaves_the_combined_mesh_out() {
    let mut g = game();
    g.ws.step();
    okami_sim::register_components();
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap();
    let dump = okami_ecs::dump_world(&g.ecs.world(), &registry, |world, e| world.get::<BrushMade>(e).is_none());
    let file: toml::Table = dump.text.parse().unwrap();
    let written: Vec<(bool, bool)> =
        file["entity"].as_array().unwrap().iter().map(|e| (e.get("Csg").is_some(), e.get("FaceTopology").is_some())).collect();
    assert_eq!(written, [(true, false), (true, true), (true, true)], "{}", dump.text);
}

/// Not simulated, but still seen: its mesh is made all the same, and
/// where it is is worked out.
#[test]
fn a_disabled_object_is_still_made_and_seen() {
    let mut g = game();
    {
        let mut world = g.ecs.world_mut();
        let scene = world.spawn();
        world.insert(scene, Transform::from_translation(Vec3::X));
        world.insert(g.room, Parent::new(scene));
        world.insert(g.room, Disabled {});
    }
    for _ in 0..3 {
        g.ws.step();
    }
    let first = made(&g);
    assert_eq!(first.len(), 1, "{first:?}");
    {
        let world = g.ecs.world();
        assert!(world.is_disabled(first[0].0) && !world.is_hidden(first[0].0));
        let at = world.get::<okami_ecs::WorldTransform>(first[0].0).map(|w| w.matrix().w_axis.x);
        assert_eq!(at, Some(1.0));
    }
    // Enabled again: the same mesh.
    g.ecs.world_mut().remove::<Disabled>(g.room);
    g.ws.step();
    g.ws.step();
    assert_eq!(made(&g), first);
}
