//! Scenes: the file, the asset, instances (docs/design/scenes.md).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use okami_asset::{
    Asset, ContentPort, Loaded, Mesh, Registry, Release, Resource, Transform,
    glam::Vec3,
    import::{Importer, LoadContext, MeshImporter},
};
use okami_block::{Block, Engine, Io, Nothing, Out, Ports, Workstream};
use okami_ecs::{
    Children, Component, ComponentRegistry, DynamicDelta, Ecs, Entity, Instantiate, MAX_PREFAB_DEPTH, Name, Parent,
    PrefabInstance, Prefab, PrefabBackend, PrefabImporter, PrefabIndex, PrefabParams, PrefabUploader, World,
};

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("scenes").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

fn compile(text: &str) -> Result<Vec<u8>, String> {
    PrefabImporter::compile(text.as_bytes(), &PrefabParams::default()).map_err(|e| e.to_string())
}

/// A component that holds an asset, as draws do.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Model {
    mesh: Resource<Mesh>,
}
impl Component for Model {}

/// The tests' types, registered once, before any of them loads a scene, as a
/// program's are: loading a scene reads the registry, and reads it again for a
/// scene it places. Were one registered between the two, it would wait for the
/// first read, the second for it, and both for ever.
fn register() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut registry = ComponentRegistry::global().write().unwrap();
        registry.add::<Model>("Model").unwrap();
        registry.add::<Lamp>("Lamp").unwrap();
    });
}

/// An asset and a number: a draw with an animated colour.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, Component)]
#[serde(deny_unknown_fields)]
struct Lamp {
    mesh: Resource<Mesh>,
    glow: f32,
}

/// A track on a component that names an asset (`MeshDraw.color`): its
/// asset is looked up as the scene loads (its context, its file for
/// `#gen.out`), so its values are made on any thread, which has neither entered.
#[test]
fn animated_components_name_assets_as_their_scene_did() {
    register();
    let root = folder("animated assets");
    let file = "[[entity]]\nname = \"lamp\"\n[entity.Lamp]\nmesh = \"#box.mesh\"\nglow = 0.0\n\n\
                [[track]]\nentity = \"lamp\"\nfield = \"Lamp.glow\"\n\
                keys = [{ time = 0, value = 0, interpolation = \"linear\" }, { time = 2, value = 1 }]\n\n\
                [generators.box.outputs.mesh]\nvalue = { op = \"cube\", size = 1.0 }\n";
    write(&root, "lamp.scene.toml", file);
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::direct_in::<MeshImporter>(&root, &cx, |_| {}));
    let (_, data) = cx.within("lamp.scene.toml", || PrefabImporter::load(&compile(file).unwrap(), &cx)).unwrap();
    let animator = data.entities().find_map(|e| data.get::<okami_ecs::Animator>(e).cloned()).expect("an animator");
    let lamp = std::thread::spawn(move || {
        let (_, value) = animator.values_at(1.0, None).next().expect("the lamp's");
        value.into_any().downcast::<Lamp>().map(|l| *l).expect("a Lamp")
    })
    .join()
    .unwrap();
    assert_eq!(lamp.glow, 0.5);
    assert_eq!(lamp.mesh.get().unwrap().indices, 36, "the scene's own #box.mesh");
}

/// A generator's prefab output is a scene: loaded by its path, its entities
/// naming the generator's other outputs.
#[test]
fn a_prefab_a_generator_makes_loads_as_a_scene() {
    register();
    let root = folder("made prefab");
    let file = r##"
[generators.yard.parameters]
gap = { type = "f32", default = 3.0 }

[generators.yard.nodes]
box = { op = "entity", name = "box", components = { Model = { mesh = "#crate" } } }
row = { op = "repeat", prefab = "box", count = 3, step = { op = "vec3", x = "gap", y = 0.0, z = 0.0 } }

[generators.yard.outputs]
cubes = "row"
crate = { op = "cube", size = 1.0 }
"##;
    write(&root, "yard.gen.toml", file);
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::direct_in::<MeshImporter>(&root, &cx, |_| {}));
    // By the file's path alone: the prefab is what it's for, the mesh what it uses.
    let (scene, data) = okami_asset::import::load_file::<PrefabImporter>(&root, "yard.gen.toml", &cx).unwrap();
    let names: Vec<&str> = scene.entities.iter().filter_map(|e| e.name.as_deref()).collect();
    assert_eq!(names, ["box place", "box", "box place 2", "box 2", "box place 3", "box 3"]);
    assert_eq!(scene.entities[5].parent, Some(4));
    let ids: Vec<Entity> = data.entities().collect();
    assert_eq!(data.get::<Transform>(ids[4]).unwrap().translation, Vec3::X * 6.0);
    assert_eq!(data.get::<Model>(ids[5]).unwrap().mesh.get().unwrap().indices, 36);

    // A scene places a prefab its own generators make.
    let room = file.replace("[generators.yard.nodes]", "[[entity]]\nname = \"here\"\n[entity.PrefabInstance]\nprefab = \"#yard.cubes\"\n\n[generators.yard.nodes]");
    write(&root, "room.scene.toml", &room);
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::direct_in::<PrefabImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<MeshImporter>(&root, &cx, |_| {}));
    let compiled = compile(&room).unwrap();
    let (scene, data) = cx.within("room.scene.toml", || PrefabImporter::load(&compiled, &cx)).unwrap();
    assert_eq!(scene.entities.len(), 1, "only its own");
    let here = data.entities().next().unwrap();
    let placed = &data.get::<okami_ecs::PrefabInstance>(here).unwrap().prefab;
    assert_eq!(placed.path(), "room.scene.toml#yard.cubes");
    assert_eq!(placed.get().unwrap_or_else(|| panic!("{:?}", placed.state())).entities.len(), 6);
}

// ---- the file -------------------------------------------------------------------------

#[test]
fn a_scene_file_is_checked_when_it_builds() {
    assert!(compile("[[entity]]\nname = \"a\"\n[[entity]]\nparent = \"a\"\n[entity.Transform]\n").is_ok());
    assert!(compile("").is_ok(), "an empty scene");
    let err = |text: &str| compile(text).unwrap_err();
    assert!(err("title = \"x\"").contains("`title`"));
    assert!(err("[[entity]]\nname = \"a\"\n[[entity]]\nname = \"a\"").contains("taken"));
    assert!(err("[[entity]]\nparent = \"nobody\"").contains("`nobody`"));
    assert!(
        err("[[entity]]\nname = \"a\"\nparent = \"b\"\n[[entity]]\nname = \"b\"\nparent = \"a\"").contains("ancestor")
    );
    assert!(err("[[entity]]\nname = \"a\"\nTransform = 1").contains("[entity.Transform]"));
}

#[test]
fn loading_reads_components_and_the_assets_they_name() {
    register();
    let root = folder("load");
    // The scene's mesh is an output of its own generators.
    let file = "[[entity]]\nname = \"ring\"\n[entity.Transform]\ntranslation = [0.0, 2.0, 0.0]\n\
                [[entity]]\nname = \"box\"\nparent = \"ring\"\n[entity.Model]\nmesh = \"#box.mesh\"\n\n\
                [generators.box.outputs.mesh]\nvalue = { op = \"cube\", size = 1.0 }\n";
    write(&root, "room.scene.toml", file);
    let compiled = String::from_utf8(compile(file).unwrap()).unwrap();
    assert!(compiled.contains("ring") && !compiled.contains("generators"), "only its entities: {compiled}");
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::direct_in::<MeshImporter>(&root, &cx, |_| {}));

    let (scene, data) = cx.within("room.scene.toml", || PrefabImporter::load(&compile(file).unwrap(), &cx)).unwrap();
    assert_eq!(scene.find("box"), Some(1));
    assert_eq!(scene.entities[1].parent, Some(0));
    let ids: Vec<Entity> = data.entities().collect();
    assert_eq!(data.get::<Name>(ids[0]), Some(&Name::new("ring")));
    assert_eq!(data.get::<Parent>(ids[1]), Some(&Parent::new(ids[0])));
    assert_eq!(data.get::<Transform>(ids[0]).unwrap().translation, Vec3::Y * 2.0);
    assert_eq!(data.get::<Model>(ids[1]).unwrap().mesh.get().unwrap().indices, 36, "loaded through the context");

    let unknown = "[[entity]]\nname = \"x\"\n[entity.Teapot]\n[entity.Transform]\ntranslation = [1.0, 0.0, 0.0]\n\
                   [[entity]]\n[entity.Teapot]\nspout = 1\n";
    let err = PrefabImporter::load(&compile(unknown).unwrap(), &cx).unwrap_err().to_string();
    assert!(err.contains("entity `x`") && err.contains("Teapot"), "{err}");
    // A tool knowing only the engine's components skips the rest (thumbnails).
    let (scene, data, skipped) = PrefabImporter::load_known(&compile(unknown).unwrap(), &cx).unwrap();
    assert_eq!((scene.entities.len(), skipped), (2, vec!["Teapot".to_owned()]));
    let x = data.entities().next().unwrap();
    assert_eq!(data.get::<Transform>(x).unwrap().translation, Vec3::X);
}

// ---- instances ------------------------------------------------------------------------

/// A scene made in code, its data in `world`'s asset section.
fn scene(registry: &Registry, world: &mut World, path: &str, data: DynamicDelta) -> Resource<Prefab> {
    let resource = registry.insert(&ContentPort::made_in_code(|_| {}), path, Prefab::default(), data.clone());
    world.set_asset(resource.key(), PrefabBackend::Loaded(Arc::new(data)));
    resource
}

/// `ring` with a child `box`.
fn ring_and_box() -> DynamicDelta {
    let mut data = DynamicDelta::new();
    let (ring, b) = (data.spawn(), data.spawn());
    data.set(ring, Name::new("ring"));
    data.set(b, Name::new("box"));
    data.set(b, Parent::new(ring));
    data
}

fn named(world: &World, name: &str) -> Vec<Entity> {
    world
        .storage::<Name>()
        .map_or(Vec::new(), |s| s.iter().filter(|(_, n)| n.as_str() == name).map(|(e, _)| e).collect())
}

/// Instantiates `scene` once, placed at x = 5 the same step.
#[derive(Ports, Default)]
struct Place {
    scene: Option<Resource<Prefab>>,
    #[output]
    instantiate: Out<Instantiate>,
    #[output]
    transforms: Out<okami_ecs::Store<Transform>>,
}

#[okami_block::block]
impl Block for Place {
    fn process(&mut self, io: &Io) {
        let Some(scene) = self.scene.take() else { return };
        let root = io.write(self.instantiate).instantiate(&scene, None);
        io.write(self.transforms).set(root, Transform::from_translation(Vec3::X * 5.0));
    }
}

#[test]
fn an_instance_is_made_by_database_store_and_placed_the_same_step() {
    let registry = Registry::new();
    let ecs = Ecs::new();
    let resource = scene(&registry, &mut ecs.world_mut(), "gen:ring", ring_and_box());
    let place = Place { scene: Some(resource.clone()), ..Place::default() };
    let mut ws = Workstream::build(okami_ecs::phased(&ecs, Nothing, place, Nothing)).unwrap();
    ws.step();

    let world = ecs.world();
    let root = world.storage::<PrefabInstance>().unwrap().entities()[0];
    assert_eq!(world.get::<PrefabInstance>(root), Some(&PrefabInstance::new(resource)));
    assert_eq!(world.get::<Transform>(root).unwrap().translation.x, 5.0, "placed the step it was made");
    let (ring, b) = (named(&world, "ring")[0], named(&world, "box")[0]);
    assert_eq!(world.get::<Parent>(ring), Some(&Parent::new(root)), "the scene's root under the instance");
    assert_eq!(world.get::<Parent>(b), Some(&Parent::new(ring)), "the rest keep their parents");
    assert_eq!(world.len(), 3);
}

#[test]
fn an_instance_waits_for_its_scene_and_instances_are_separate() {
    let registry = Registry::new();
    let mut world = World::new();
    let resource = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:late", Prefab::default(), ring_and_box());
    let (a, b) = (world.spawn(), world.spawn());
    world.insert(a, PrefabInstance::new(resource.clone()));
    world.insert(b, PrefabInstance::new(resource.clone()));
    world.expand_prefabs();
    assert!(world.get::<Children>(a).is_none(), "nothing yet: the scene's data isn't here");

    world.set_asset(resource.key(), PrefabBackend::Loaded(Arc::new(ring_and_box())));
    world.expand_prefabs();
    assert_eq!(named(&world, "ring").len(), 2, "one ring each");
    assert_ne!(world.get::<Children>(a), world.get::<Children>(b));
    let before = world.len();
    world.expand_prefabs();
    world.insert(a, PrefabInstance::new(resource));
    world.expand_prefabs();
    assert_eq!(world.len(), before, "expanded once; setting the same scene again changes nothing");

    // Despawning an instance takes its scene's entities.
    world.despawn(a);
    assert_eq!(named(&world, "ring").len(), 1);
}

#[test]
fn scenes_nest_and_a_scene_in_itself_stops() {
    let registry = Registry::new();
    let mut world = World::new();
    let inner = scene(&registry, &mut world, "gen:inner", ring_and_box());
    let mut outer = DynamicDelta::new();
    let holder = outer.spawn();
    outer.set(holder, PrefabInstance::new(inner));
    let outer = scene(&registry, &mut world, "gen:outer", outer);
    let e = world.spawn();
    world.insert(e, PrefabInstance::new(outer));
    world.expand_prefabs();
    let ring = named(&world, "ring")[0];
    let holder = world.get::<Parent>(ring).unwrap().get();
    assert_eq!(world.get::<Parent>(holder), Some(&Parent::new(e)), "the inner scene under the outer's entity");

    // A scene holding itself: placeholder data first, then the real one.
    let looping =
        registry.insert(&ContentPort::made_in_code(|_| {}), "gen:loop", Prefab::default(), DynamicDelta::new());
    let mut data = DynamicDelta::new();
    let me = data.spawn();
    data.set(me, PrefabInstance::new(looping.clone()));
    world.set_asset(looping.key(), PrefabBackend::Loaded(Arc::new(data)));
    let start = world.spawn();
    world.insert(start, PrefabInstance::new(looping));
    let before = world.len();
    world.expand_prefabs();
    assert_eq!(world.len() - before, MAX_PREFAB_DEPTH as usize, "one entity per level, then it stops");
}

/// Each entity an instance makes says where it came from: its scene's
/// entity, by place in the file, and which instance; nested scenes' their
/// own scene's, of their own instance; an entity a scene's root becomes
/// keeps the one from the scene placing it.
#[test]
fn expanded_entities_know_their_place_in_their_file() {
    let registry = Registry::new();
    let mut world = World::new();
    let inner = scene(&registry, &mut world, "gen:inner", ring_and_box());
    let mut outer = DynamicDelta::new();
    let (lamp, holder) = (outer.spawn(), outer.spawn());
    outer.set(lamp, Name::new("lamp"));
    outer.set(holder, Name::new("holder"));
    outer.set(holder, PrefabInstance::new(inner.clone()));
    let outer = scene(&registry, &mut world, "gen:outer", outer);
    let e = world.spawn();
    world.insert(e, PrefabInstance::new(outer));
    world.expand_prefabs();
    let at = |name: &str| world.get::<PrefabIndex>(named(&world, name)[0]).copied();
    assert_eq!(world.get::<PrefabIndex>(e), None, "the instance itself is no scene's");
    assert_eq!(at("lamp"), Some(PrefabIndex { instance: e, index: 0 }));
    let holder = named(&world, "holder")[0];
    assert_eq!(at("holder"), Some(PrefabIndex { instance: e, index: 1 }));
    assert_eq!(at("ring"), Some(PrefabIndex { instance: holder, index: 0 }));
    assert_eq!(at("box"), Some(PrefabIndex { instance: holder, index: 1 }));

    // A scene with one top entity: the entity placing it becomes it.
    let mut rooted = ring_and_box();
    let ring = rooted.entities().next().unwrap();
    rooted.set_root(ring);
    let rooted = scene(&registry, &mut world, "gen:rooted", rooted);
    let mut placing = DynamicDelta::new();
    let (first, second) = (placing.spawn(), placing.spawn());
    placing.set(first, Name::new("first"));
    placing.set(second, PrefabInstance::new(rooted));
    let placing = scene(&registry, &mut world, "gen:placing", placing);
    let top = world.spawn();
    world.insert(top, PrefabInstance::new(placing));
    world.expand_prefabs();
    let second = world.get::<Children>(top).unwrap().iter().find(|&c| world.get::<PrefabInstance>(c).is_some()).unwrap();
    assert_eq!(world.get::<Name>(second).map(|n| n.as_str()), Some("ring"), "it became the ring");
    assert_eq!(world.get::<PrefabIndex>(second), Some(&PrefabIndex { instance: top, index: 1 }), "the placing scene's");
    let boxed = world.get::<Children>(second).unwrap().iter().next().unwrap();
    assert_eq!(world.get::<PrefabIndex>(boxed), Some(&PrefabIndex { instance: second, index: 1 }));
}

#[test]
fn the_scene_bridge_keeps_loaded_scenes_until_released() {
    let registry = Registry::new();
    let ecs = Ecs::new();
    let mut engine = Engine::new();
    let id = engine
        .add("sim", Workstream::build(okami_ecs::phased(&ecs, Nothing, PrefabUploader::default(), Nothing)).unwrap());
    // The uploader asks for content's mail (requests the tags): send to its inboxes.
    let uploader = engine.parallel::<PrefabUploader>(id).unwrap();
    let (loaded, released) = (uploader.loaded, uploader.released);
    let loaded = engine.sender(loaded).unwrap();
    let released = engine.sender(released).unwrap();

    let resource = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:a", Prefab::default(), ring_and_box());
    loaded.send(Loaded::inserted(&resource, Arc::new(ring_and_box())));
    let failed = registry.load(&ContentPort::<Prefab>::made_in_code(|_| {}), "scenes/missing.scene.toml");
    loaded.send(Loaded::settle(&failed, Err("no such file".into())));
    engine.step_all();
    {
        let world = ecs.world();
        assert!(matches!(world.asset::<PrefabBackend>(resource.key()), Some(PrefabBackend::Loaded(d)) if d.len() == 2));
        assert!(matches!(world.asset::<PrefabBackend>(failed.key()), Some(PrefabBackend::Failed(_))));
    }
    released.send(Release::new(resource.key(), resource.path().into()));
    engine.step_all();
    assert!(ecs.world().asset::<PrefabBackend>(resource.key()).is_none());
    let _ = <Prefab as Asset>::KIND;
}

/// Editors show what a file leaves out: a component's defaults, in its
/// fields' order, as a file writes them (and reading them gives the
/// type's `Default`).
#[test]
fn components_tell_editors_their_defaults() {
    #[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
    #[serde(default)]
    struct Spin {
        speed: f32,
        axis: [f32; 3],
    }
    impl okami_ecs::Component for Spin {}

    let mut registry = okami_ecs::ComponentRegistry::with_builtins();
    registry.add_with_defaults::<Spin>("Spin").unwrap();
    let fields: Vec<String> = registry.defaults("Spin").into_iter().map(|(f, _)| f).collect();
    assert_eq!(fields, ["speed", "axis"], "in the struct's order");

    let transform = registry.defaults("Transform");
    let names: Vec<&str> = transform.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(names, ["translation", "rotation_degrees", "scale"], "the file's form, not the quaternion");
    let table: toml::Table = transform.into_iter().collect();
    let read: okami_asset::Transform = toml::Value::Table(table).try_into().unwrap();
    assert_eq!(read, okami_asset::Transform::default());
    assert!(registry.defaults("PrefabInstance").is_empty(), "none given");

    // What its numbers mean, too; a mark that can't be is refused.
    use okami_ecs::FieldMark;
    registry.set_range("Spin", "speed", 0.0..=10.0).unwrap();
    registry.set_color("Spin", "axis").unwrap();
    let marks: Vec<_> = registry.marks("Spin").into_iter().collect();
    assert_eq!(marks, [("axis".to_owned(), FieldMark::Color), ("speed".to_owned(), FieldMark::Range { min: 0.0, max: 10.0 })]);
    assert!(registry.set_range("Spin", "sped", 0.0..=1.0).unwrap_err().to_string().contains("speed, axis"));
    for range in [1.0..=1.0, 2.0..=1.0, 0.0..=f32::INFINITY, f32::NAN..=1.0] {
        assert!(registry.set_range("Spin", "speed", range).is_err());
    }
    assert!(registry.set_color("Nothing", "x").is_err());
}
