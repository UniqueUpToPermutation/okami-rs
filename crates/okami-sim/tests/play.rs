//! Play (the scene editor's ▶): the play workstream runs the scene the
//! editor put in the world with the sim's blocks, a step each time it's
//! asked, places the editor's camera where it's told, and throws the scene
//! away when stopped.

use std::sync::Arc;

use okami_block::{Delivery, Engine};
use okami_ecs::{Ecs, EditorOnly, Entity, Name, PrefabInstance, Prefab, PrefabBackend, PrefabImporter, PrefabParams, WorldTransform};
use okami_sim::{
    SimParallel, SimSettings,
    play::{EditorLook, EditorView, PlayFrame, PlayMail, PlayRoot, play_workstream},
};
use okami_visual::{
    Camera, Transform, View,
    glam::Vec3,
    okami_asset::{
        ContentPort, Registry,
        import::{Importer, LoadContext},
    },
};

/// An entity whose behaviour moves it with the scene's time (x = 2 × time).
const SCENE: &str = r#"
[[entity]]
name = "cube"
[entity.Transform]
[entity.Behaviour]
graph = "move"

[behaviours.move.nodes]
tick = { op = "on_tick", then = "go" }
go = { op = "set", component = "Transform", field = "translation", value = { op = "vec3", x = { op = "mul", a = "tick.time", b = 2 }, y = 0, z = 0 } }
"#;

/// [`SCENE`] as a scene asset made in code, under its own path (a
/// registry hands out a path's first asset), and its data.
fn scene(path: &str) -> (okami_visual::okami_asset::Resource<Prefab>, Arc<okami_ecs::DynamicDelta>) {
    let cx = LoadContext::new(Registry::new());
    let compiled = PrefabImporter::compile(SCENE.as_bytes(), &PrefabParams::default()).unwrap();
    let (front, data) = PrefabImporter::load(&compiled, &cx).unwrap();
    let scene = Registry::new().insert(&ContentPort::made_in_code(|_| {}), path, front, data.clone());
    (scene, Arc::new(data))
}

/// Put [`SCENE`] in the world as the editor does before ▶: its data, and a
/// root with a `PrefabInstance` (expanded by the play's first database store).
fn place(ecs: &Ecs, path: &str) {
    let (scene, data) = scene(path);
    let mut world = ecs.world_mut();
    world.set_asset(scene.key(), PrefabBackend::Loaded(data));
    let root = world.spawn();
    world.insert(root, PrefabInstance::new(scene));
}

/// The editor's camera, as the editor makes it.
fn editor_camera(ecs: &Ecs) -> Entity {
    let mut world = ecs.world_mut();
    let camera = world.spawn();
    world.insert(camera, EditorOnly);
    world.insert(camera, View::default());
    world.insert(camera, Camera::default());
    world.insert(camera, Transform::default());
    camera
}

fn cube_x(ecs: &Ecs) -> Option<f32> {
    let world = ecs.world();
    let (cube, _) = world.storage::<Name>()?.iter().find(|(_, n)| n.as_str() == "cube")?;
    Some(world.get::<Transform>(cube)?.translation.x)
}

fn settings() -> SimSettings {
    SimSettings { fixed_dt: Some(0.5), paused: true, play: true, ..SimSettings::default() }
}

#[test]
fn plays_a_scene_a_step_at_a_time_and_stops() {
    let ecs = Ecs::new();
    let mut engine = Engine::new();
    let id = engine.add("play", play_workstream(&settings(), &ecs, SimParallel::default()).unwrap());
    let root = engine.root::<PlayRoot>(id).unwrap();
    let mail = engine.sender(engine.get(root.begin).unwrap().mail).unwrap();
    let played = engine.listen(engine.get(root.end).unwrap().played, Delivery::Queue(16)).unwrap();
    // Every step is asked for before it's taken (the play sleeps until then).
    let mut step = |message: PlayMail| -> PlayFrame {
        mail.send(message);
        engine.step_all();
        played.try_recv().expect("a step sends what it made")
    };

    // As in the game: the first step (time 0) places the scene, the second
    // (time 0.5) is its behaviours' first tick.
    place(&ecs, "gen:play/1");
    mail.send(PlayMail::Start { exclude: Vec::new() });
    let first = step(PlayMail::Step(None));
    assert_eq!((first.time, first.stopped), (0.0, false));
    assert!(first.delta.changes::<WorldTransform>().is_some_and(|c| !c.is_empty()), "the scene's cube, for the renderer");
    assert_eq!(cube_x(&ecs), Some(0.0));
    let second = step(PlayMail::Step(Some(first.delta)));
    assert_eq!(second.time, 0.5);
    assert_eq!(cube_x(&ecs), Some(1.0), "its behaviour ran: 2 × 0.5");

    // Stopped: the scene is gone, and the step's delta says so.
    let stop = step(PlayMail::Stop);
    assert!(stop.stopped);
    assert!(!stop.delta.despawned().is_empty());
    assert_eq!(cube_x(&ecs), None);
    assert!(ecs.world().entities().next().is_none(), "nothing left of it");

    // Started again: from the start.
    place(&ecs, "gen:play/2");
    mail.send(PlayMail::Start { exclude: Vec::new() });
    let again = step(PlayMail::Step(None));
    assert_eq!(again.time, 0.0);
    assert_eq!(cube_x(&ecs), Some(0.0));
    let _ = step(PlayMail::Step(Some(again.delta)));
    assert_eq!(cube_x(&ecs), Some(1.0));
}

/// The same scene in the game's sim and in Play, stepped alike, is the same
/// world step for step: the two workstreams are one step with different ends.
#[test]
fn play_steps_as_the_game_does() {
    let (game_scene, data) = scene("gen:play/game");
    let game = Ecs::new();
    game.world_mut().set_asset(game_scene.key(), PrefabBackend::Loaded(data));
    let game_settings = SimSettings { deltas: 1000, paused: false, play: false, ..settings() };
    let mut sim = okami_sim::workstream_with_parallel(&game_settings, &game, SimParallel::default().with_scene(Some(game_scene))).unwrap();

    let play = Ecs::new();
    let mut engine = Engine::new();
    let id = engine.add("play", play_workstream(&settings(), &play, SimParallel::default()).unwrap());
    let root = engine.root::<PlayRoot>(id).unwrap();
    let mail = engine.sender(engine.get(root.begin).unwrap().mail).unwrap();
    let played = engine.listen(engine.get(root.end).unwrap().played, Delivery::Queue(16)).unwrap();
    // The play's scene in the world, as the editor places it; the game's
    // made by its default scene (both expand in the first step).
    place(&play, "gen:play/played");
    mail.send(PlayMail::Start { exclude: Vec::new() });

    let mut delta = None;
    for n in 0..6 {
        sim.step();
        mail.send(PlayMail::Step(delta.take()));
        engine.step_all();
        delta = Some(played.try_recv().expect("a step sends what it made").delta);
        assert_eq!(cube_x(&play), cube_x(&game), "after step {n}");
    }
    assert_eq!(cube_x(&game), Some(2.0 * 2.5), "six steps: time 2.5");
}

/// The editor's view during Play: its camera placed where the editor says,
/// or the renderer looking through the scene's camera instead; after the
/// stop, through the editor's camera again (the scene's is gone).
#[test]
fn the_editors_view_follows_its_mail_and_comes_back_on_stop() {
    let ecs = Ecs::new();
    let camera = editor_camera(&ecs);
    let scene_camera = {
        let mut world = ecs.world_mut();
        let e = world.spawn();
        world.insert(e, Camera::default());
        world.insert(e, Transform::from_translation(Vec3::new(0.0, 5.0, 0.0)));
        e
    };
    let mut engine = Engine::new();
    let id = engine.add("play", play_workstream(&settings(), &ecs, SimParallel::default()).unwrap());
    let root = engine.root::<PlayRoot>(id).unwrap();
    let mail = engine.sender(engine.get(root.begin).unwrap().mail).unwrap();
    let played = engine.listen(engine.get(root.end).unwrap().played, Delivery::Queue(16)).unwrap();
    let mut step = |message: PlayMail| -> PlayFrame {
        mail.send(message);
        engine.step_all();
        played.try_recv().expect("a step sends what it made")
    };
    let marked = |e: Entity| ecs.world().get::<View>(e).is_some();

    mail.send(PlayMail::Start { exclude: Vec::new() });
    let at = Transform::from_translation(Vec3::new(1.0, 2.0, 3.0));
    mail.send(PlayMail::View(EditorView { camera, look: EditorLook::At { camera: Camera::default(), transform: at } }));
    let first = step(PlayMail::Step(None));
    assert_eq!(ecs.world().get::<Transform>(camera), Some(&at), "placed where the editor said");
    assert!(marked(camera) && !marked(scene_camera));
    assert_eq!(first.scene_camera, None);

    mail.send(PlayMail::View(EditorView { camera, look: EditorLook::Through(scene_camera) }));
    let _ = step(PlayMail::Step(Some(first.delta)));
    let through = step(PlayMail::Step(None));
    let eye = through.scene_camera.expect("where the scene's camera is, sent back").eye;
    assert!(eye.distance(Vec3::new(0.0, 5.0, 0.0)) < 1e-4);
    let placed = ecs.world().get::<Transform>(camera).unwrap().translation;
    assert!(marked(camera) && !marked(scene_camera), "the editor's camera stays the view...");
    assert!(placed.distance(eye) < 1e-4, "...put where the scene's camera is");

    let _ = step(PlayMail::Stop);
    assert!(marked(camera), "the editor's camera again");
    assert!(ecs.world().get::<EditorOnly>(camera).is_some(), "the editor's camera is kept");
}
