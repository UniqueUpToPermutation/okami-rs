//! A scene opened and edited by messages (docs/design/scene-session.md): the
//! same entities all along, undone, saved, read again and played.

use std::path::PathBuf;

use okami_animation::{SoundCue, edit::SoundEdit};
use okami_ecs::{Entity, Name, Parent, WorldTransform};
use okami_editor::{Session, scene::file};
use okami_protocol::scene::{CameraController, ComponentText, EditChange, Flight, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, Snap};
use okami_visual::{Light, Transform, glam::{Vec2, Vec3}, static_mesh::MeshDraw};

const SCENE: &str = r##"# Kept.
[[entity]]
name = "camera"
[entity.Transform]
translation = [0, 0, 4]
[entity.Camera]

[[entity]]
name = "cube" # the one that's seen
[entity.Transform]
[entity.MeshDraw]
mesh = "#cube.mesh"
material = "#cube.material"
color = [1, 0, 0, 1]

[[entity]]
name = "lamp"
parent = "cube"
[entity.Transform]
translation = [0, 1, 0]
[entity.Light]
color = [1, 0, 0]

[[entity]]
name = "slider"
[entity.Transform]
scale = 2.0

[[track]]
entity = "slider"
field = "Transform"
keys = [{ time = 0, translation = [1, 2, 3] }]

[behaviours.spin]
nodes.start = { op = "on_start", then = "tell" }
nodes.tell = { op = "send", signal = "hi", to = { op = "entity", name = "slider" } }
"##;

const CAMERA: u32 = 0;
const CUBE: u32 = 1;
const LAMP: u32 = 2;
const SLIDER: u32 = 3;

struct Opened {
    session: Session,
    file: PathBuf,
    step: u64,
}

impl Opened {
    /// Send `command`, draw frames as the helper would, and what was said.
    fn send(&mut self, command: SceneCommand) -> Vec<SceneEvent> {
        let said = self.session.command(command);
        for _ in 0..3 {
            self.session.render().unwrap();
        }
        said
    }

    /// An edit of its own step, done.
    fn edit(&mut self, changes: Vec<EditChange>) -> SceneEvent {
        self.step += 1;
        let said = self.send(SceneCommand::Edit { step: self.step, changes });
        said.into_iter().find(|e| matches!(e, SceneEvent::SceneChanged { .. } | SceneEvent::Refused { .. })).expect("told of it")
    }

    fn at(&self, id: u32) -> Entity {
        self.session.entity(id as usize).unwrap_or_else(|| panic!("entity {id}"))
    }

    fn get<T: okami_ecs::Component + Clone>(&self, id: u32) -> Option<T> {
        self.session.world().get::<T>(self.at(id)).cloned()
    }

    fn place(&self, id: u32) -> Vec3 {
        self.get::<WorldTransform>(id).unwrap().matrix().w_axis.truncate()
    }
}

fn component(name: &str, text: &str) -> ComponentText {
    ComponentText { name: name.into(), text: text.into() }
}

#[test]
fn a_scene_is_edited_by_messages_and_never_made_again() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, okami_examples::text::game);
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let out = tmp.join("content").join("scene_session");
    let mut session = Session::start(&okami_examples::project_dir("static_mesh"), &registry, Some(&out), Some("scenes/main.scene.toml")).unwrap();
    session.resize(160, 120);
    let file = tmp.join("session.scene.toml");
    std::fs::write(&file, SCENE).unwrap();

    // Opened: all of it told.
    let said = session.load_file(&file, Some("scenes/main.scene.toml"));
    let Some(SceneEvent::SceneOpened { entities, parts, step: None }) = said.iter().find(|e| matches!(e, SceneEvent::SceneOpened { .. })) else {
        panic!("{said:?}")
    };
    assert_eq!(entities.iter().map(|e| (e.id, e.name.as_deref().unwrap(), e.parent)).collect::<Vec<_>>(), [
        (CAMERA, "camera", None),
        (CUBE, "cube", None),
        (LAMP, "lamp", Some(CUBE)),
        (SLIDER, "slider", None)
    ]);
    assert_eq!(entities[0].components, [component("Transform", "translation = [0, 0, 4]"), component("Camera", "")]);
    assert_eq!(parts.keys().collect::<Vec<_>>(), ["behaviours", "track"]);
    let mut s = Opened { session, file, step: 0 };
    for _ in 0..3 {
        s.session.render().unwrap();
    }
    assert_eq!(s.place(LAMP), Vec3::Y);
    assert_eq!(s.get::<Transform>(SLIDER).unwrap().translation, Vec3::new(1.0, 2.0, 3.0), "where its track has it");
    let was: Vec<Entity> = (0..4).map(|id| s.at(id)).collect();
    let first = s.session.edited_scene();

    values(&mut s);
    structure(&mut s);
    parts_of_the_scene(&mut s);
    refused(&mut s);
    for (id, entity) in was.iter().enumerate() {
        assert_eq!(s.at(id as u32), *entity, "entity {id}, the same one through it all");
    }

    // Undone to the start, all of it, and done again.
    let last = s.session.edited_scene();
    let mut steps = 0;
    while s.send(SceneCommand::Undo).iter().any(|e| matches!(e, SceneEvent::SceneChanged { .. })) {
        steps += 1;
    }
    assert_eq!(u64::from(steps as u32), s.step - 1, "all but the one refused");
    assert_eq!((s.session.edited_scene().entities, s.session.edited_scene().parts), (first.entities, first.parts));
    assert_eq!(s.get::<Transform>(SLIDER).unwrap().translation, Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(s.get::<MeshDraw>(CUBE).unwrap().color.to_array(), [1.0, 0.0, 0.0, 1.0]);
    for _ in 0..steps {
        s.send(SceneCommand::Redo);
    }
    assert_eq!(s.session.edited_scene().entities, last.entities);
    dragged(&mut s);
    a_camera_is_flown(&mut s);
    saved_and_read_again(&mut s);
    copied(&mut s);
    played(&mut s);
}

fn values(s: &mut Opened) {
    let color = |value: &str| EditChange::SetField { entity: CUBE, component: "MeshDraw".into(), path: vec!["color".into()], value: Some(value.into()) };
    let SceneEvent::SceneChanged { entities, spawned, gone, order: None, parts, step: Some(1) } = s.edit(vec![color("[0, 1, 0, 1]")]) else { panic!() };
    assert_eq!(entities.iter().map(|e| e.id).collect::<Vec<_>>(), [CUBE], "only what changed is told");
    assert!(spawned.is_empty() && gone.is_empty() && parts.is_empty());
    assert_eq!(s.get::<MeshDraw>(CUBE).unwrap().color.to_array(), [0.0, 1.0, 0.0, 1.0]);

    // Taken away and added.
    s.edit(vec![EditChange::Remove { entity: LAMP, component: "Light".into() }]);
    assert!(s.get::<Light>(LAMP).is_none());
    s.edit(vec![EditChange::Set { entity: LAMP, component: "Light".into(), value: "color = [0, 0, 1]".into() }]);
    assert_eq!(s.get::<Light>(LAMP).unwrap().color.to_array(), [0.0, 0.0, 1.0]);
    // An animated one: its track goes on, the rest is as edited.
    s.edit(vec![EditChange::Set { entity: SLIDER, component: "Transform".into(), value: "scale = 3.0".into() }]);
    let slider = s.get::<Transform>(SLIDER).unwrap();
    assert_eq!((slider.scale, slider.translation), (Vec3::splat(3.0), Vec3::new(1.0, 2.0, 3.0)));
}

fn structure(s: &mut Opened) {
    // Added under the lamp, and drawn where it is.
    let post = EditChange::Spawn { id: None, name: Some("post".into()), parent: Some(LAMP), components: vec![component("Transform", "translation = [2, 0, 0]")], before: None };
    let SceneEvent::SceneChanged { spawned, order: Some(order), .. } = s.edit(vec![post]) else { panic!() };
    assert_eq!((spawned, order), (vec![4], vec![0, 1, 2, 3, 4]));
    assert_eq!(s.place(4), Vec3::new(2.0, 1.0, 0.0));
    let top = EditChange::Spawn { id: None, name: None, parent: None, components: vec![component("Transform", "")], before: Some(CAMERA) };
    s.edit(vec![top]);
    assert_eq!(s.place(5), Vec3::ZERO);

    // Under another, and what was above it under it, in one edit.
    let under = |entity, parent| EditChange::Reparent { entity, parent };
    s.edit(vec![under(LAMP, None), under(CUBE, Some(LAMP))]);
    assert_eq!(s.get::<Parent>(CUBE).unwrap().get(), s.at(LAMP));
    assert_eq!(s.place(CUBE), Vec3::Y);
    s.edit(vec![under(CUBE, None), under(LAMP, Some(CUBE))]);
    assert_eq!(s.get::<Parent>(LAMP).unwrap().get(), s.at(CUBE));

    // Renamed: what names it follows.
    let SceneEvent::SceneChanged { parts, .. } = s.edit(vec![EditChange::Rename { entity: SLIDER, name: Some("sledge".into()) }]) else { panic!() };
    assert!(parts["track"].as_ref().unwrap().contains("sledge") && parts["behaviours"].as_ref().unwrap().contains("sledge"), "{parts:?}");
    assert_eq!(s.get::<Name>(SLIDER).unwrap().as_str(), "sledge");

    // Deleted.
    let gone = s.at(4);
    let SceneEvent::SceneChanged { gone: ids, .. } = s.edit(vec![EditChange::Despawn { entity: 4 }]) else { panic!() };
    assert_eq!(ids, [4]);
    assert!(!s.session.world().contains(gone) && s.session.entity(4).is_none());
}

fn parts_of_the_scene(s: &mut Opened) {
    let tracks = |value: Option<&str>| vec![EditChange::SetPart { part: "track".into(), value: value.map(str::to_owned) }];
    s.edit(tracks(Some("[[track]]\nentity = \"sledge\"\nfield = \"Transform\"\nkeys = [{ time = 0, translation = [5, 0, 0] }]\n")));
    assert_eq!(s.get::<Transform>(SLIDER).unwrap().translation, Vec3::new(5.0, 0.0, 0.0));
    // No track any more: where the file has it, not where the track left it.
    s.edit(tracks(None));
    let slider = s.get::<Transform>(SLIDER).unwrap();
    assert_eq!((slider.translation, slider.scale), (Vec3::ZERO, Vec3::splat(3.0)));
}

fn refused(s: &mut Opened) {
    let before = s.session.edited_scene();
    let good = EditChange::Despawn { entity: LAMP };
    let bad = EditChange::Set { entity: CUBE, component: "MeshDraw".into(), value: "color = \"green\"".into() };
    let SceneEvent::Refused { message } = s.edit(vec![good, bad]) else { panic!() };
    assert!(message.contains("cube"), "{message}");
    assert_eq!(s.session.edited_scene(), before);
    assert!(s.get::<Light>(LAMP).is_some());
}

/// The gizmo's drag is an edit of the scene, one step.
fn dragged(s: &mut Opened) {
    s.session.set_snap(Snap { on: false, ..Snap::default() });
    let drag = |s: &mut Opened, id: u32| {
        s.session.select(Some(id as usize));
        s.session.render().unwrap();
        let (from, tip) = s.session.gizmo().expect("a gizmo").line(0).expect("the X arrow is seen");
        let to = tip + (tip - from).normalize() * 20.0;
        for (kind, at) in [(PointerKind::Down, tip), (PointerKind::Move, to), (PointerKind::Up, to)] {
            s.send(SceneCommand::Pointer(pointer(kind, at)));
        }
    };
    let (cube, before) = (s.at(CUBE), s.session.edited_scene());
    drag(s, CUBE);
    let scene = s.session.edited_scene();
    let transform = scene.get(okami_editor::scene::SceneId(CUBE)).unwrap().component("Transform").unwrap();
    let moved = transform["translation"][0].as_float().expect("written") as f32;
    assert!(moved > 0.05, "{moved}");
    assert!((s.place(CUBE).x - moved).abs() < 1e-3);
    s.send(SceneCommand::Undo);
    assert_eq!((s.session.edited_scene().entities, s.at(CUBE), s.place(CUBE)), (before.entities.clone(), cube, Vec3::ZERO));

    // An animated one: keyed where the playhead is.
    s.step += 1;
    let track = "[[track]]\nentity = \"sledge\"\nfield = \"Transform\"\nkeys = [{ time = 0, translation = [0, 0, 0] }]\n";
    let changes = vec![EditChange::SetPart { part: "track".into(), value: Some(track.into()) }];
    s.send(SceneCommand::Edit { step: s.step, changes });
    s.send(SceneCommand::Time { seconds: 1.0, animation: None, playing: false });
    drag(s, SLIDER);
    let keys = s.session.edited_scene().parts["track"][0]["keys"].clone();
    assert_eq!((keys.as_array().unwrap().len(), keys[1]["time"].as_integer()), (2, Some(1)), "{keys}");
    assert!(s.place(SLIDER).x > 0.05);
    s.send(SceneCommand::Time { seconds: 0.0, animation: None, playing: false });
    assert_eq!(s.place(SLIDER), Vec3::ZERO);
    s.send(SceneCommand::Undo);
    s.send(SceneCommand::Undo);
    s.session.select(None);
    assert_eq!(s.session.edited_scene().parts, before.parts);
}

/// The view put through a camera: moving the view moves it, keyed at the
/// playhead, one step a gesture; let go, the view is where it was.
fn a_camera_is_flown(s: &mut Opened) {
    let before = s.session.edited_scene();
    let free = s.session.view();
    s.send(SceneCommand::Time { seconds: 0.0, animation: None, playing: false });
    s.session.look_through(Some(CUBE as usize));
    assert_eq!(s.session.looked_through(), None, "no camera");
    s.session.look_through(Some(CAMERA as usize));
    s.session.render().unwrap();
    assert_eq!(s.session.looked_through(), Some(CAMERA as usize));
    let start = s.place(CAMERA);
    assert!(s.session.view().eye.distance(start) < 1e-4);

    // Dragged: turned around the scene, not yet an edit; let go, a key.
    let centre = Vec2::new(80.0, 60.0);
    let keys = |s: &Opened| {
        let parts = s.session.edited_scene().parts;
        let track = parts.get("track").and_then(|t| t.as_array()).and_then(|all| all.iter().find(|t| t["entity"].as_str() == Some("camera"))).cloned();
        track.map_or(Vec::new(), |t| t["keys"].as_array().unwrap().iter().map(|k| (k["time"].as_float().or(k["time"].as_integer().map(|t| t as f64)).unwrap(), k.clone())).collect())
    };
    let fly = |s: &mut Opened, by: Vec2| {
        let right = |kind, at| Pointer { button: PointerButton::Right, ..pointer(kind, at) };
        s.send(SceneCommand::Pointer(right(PointerKind::Down, centre)));
        s.send(SceneCommand::Pointer(right(PointerKind::Move, centre + by / 2.0)));
        let held = keys(s).len();
        s.send(SceneCommand::Pointer(right(PointerKind::Move, centre + by)));
        assert_eq!(keys(s).len(), held, "held: not written yet");
        s.send(SceneCommand::Pointer(right(PointerKind::Up, centre + by)));
    };
    fly(s, Vec2::new(40.0, 10.0));
    let there = s.place(CAMERA);
    assert!(there.distance(start) > 0.5 && there.y > start.y, "{start} -> {there}");
    assert!(s.session.view().eye.distance(there) < 1e-3, "still through it");
    let first = keys(s);
    assert_eq!(first.iter().map(|k| k.0).collect::<Vec<_>>(), [0.0], "a track of its own, which it hadn't: {first:?}");
    assert!(first[0].1.get("translation").is_some() && first[0].1.get("rotation_degrees").is_some(), "{first:?}");

    // At another time, another key; there again, the same one changed.
    s.send(SceneCommand::Time { seconds: 1.0, animation: None, playing: false });
    fly(s, Vec2::new(-60.0, 0.0));
    assert_eq!(keys(s).iter().map(|k| k.0).collect::<Vec<_>>(), [0.0, 1.0]);
    let (second, at_one) = (keys(s)[1].clone(), s.place(CAMERA));
    // The wheel's turns: a step to undo, all of them.
    let wheel = Pointer { kind: PointerKind::Wheel, delta: -1.0, ..pointer(PointerKind::Wheel, centre) };
    for _ in 0..3 {
        s.send(SceneCommand::Pointer(wheel));
    }
    assert_eq!(keys(s).iter().map(|k| k.0).collect::<Vec<_>>(), [0.0, 1.0]);
    assert_ne!(keys(s)[1], second);
    let closer = s.place(CAMERA);
    assert!(closer.distance(at_one) > 0.1);
    assert!(s.session.view().eye.distance(closer) < 1e-3);
    s.send(SceneCommand::Undo);
    assert_eq!(keys(s)[1], second, "the wheel undone at once");
    assert!(s.session.view().eye.distance(at_one) < 1e-3, "and seen");
    s.send(SceneCommand::Time { seconds: 0.0, animation: None, playing: false });
    assert!(s.session.view().eye.distance(there) < 1e-3, "it follows the playhead");

    // Flown through the scene: one flight, however it goes, is one key and one step to undo.
    let (written, place) = (keys(s), s.place(CAMERA));
    s.send(SceneCommand::Controller { controller: CameraController::Fly });
    s.send(SceneCommand::Fly(Flight { on: true, forward: 1.0, speed: 4.0, ..Flight::default() }));
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        s.send(SceneCommand::Motion { dx: 15.0, dy: 0.0 });
    }
    assert_eq!(keys(s), written, "flying: not written yet");
    s.send(SceneCommand::Fly(Flight::default()));
    assert_ne!(keys(s)[0], written[0]);
    assert!(s.place(CAMERA).distance(place) > 0.1);
    s.send(SceneCommand::Undo);
    assert_eq!(keys(s), written, "the flight undone at once");
    s.send(SceneCommand::Controller { controller: CameraController::Orbit });

    // Let go: the view where it was, and moving it moves no camera.
    s.session.look_through(None);
    assert_eq!((s.session.looked_through(), s.session.view().eye), (None, free.eye));
    fly(s, Vec2::new(30.0, 0.0));
    assert!(s.place(CAMERA).distance(there) < 1e-3);
    s.send(SceneCommand::Undo);
    s.send(SceneCommand::Undo);
    assert_eq!((s.session.edited_scene().entities, s.session.edited_scene().parts), (before.entities, before.parts));
}

fn pointer(kind: PointerKind, at: Vec2) -> Pointer {
    Pointer { kind, x: at.x, y: at.y, button: PointerButton::Left, shift: false, ctrl: false, space: false, alt: false, delta: 0.0 }
}

fn saved_and_read_again(s: &mut Opened) {
    let said = s.send(SceneCommand::Save { file: None });
    assert!(said.iter().any(|e| matches!(e, SceneEvent::Saved { backup: false, .. })), "{said:?}");
    let text = std::fs::read_to_string(&s.file).unwrap();
    assert!(text.contains("# Kept.\n") && text.contains("name = \"cube\" # the one that's seen"), "{text}");
    assert!(text.contains("color = [0, 1, 0, 1]"), "{text}");
    assert_eq!(file::read(&text).unwrap().entities.len(), s.session.edited_scene().entities.len());

    // Its own file, seen to change: nothing.
    assert!(!s.send(SceneCommand::Reload).iter().any(|e| matches!(e, SceneEvent::SceneChanged { .. })));
    // Changed by another: only that, undone as an edit is.
    let cube = s.at(CUBE);
    std::fs::write(&s.file, text.replace("color = [0, 1, 0, 1]", "color = [0, 0, 1, 1]")).unwrap();
    let said = s.send(SceneCommand::Reload);
    assert!(said.iter().any(|e| matches!(e, SceneEvent::SceneChanged { entities, .. } if entities.len() == 1)), "{said:?}");
    assert_eq!((s.at(CUBE), s.get::<MeshDraw>(CUBE).unwrap().color.to_array()), (cube, [0.0, 0.0, 1.0, 1.0]));
    s.send(SceneCommand::Undo);
    assert_eq!(s.get::<MeshDraw>(CUBE).unwrap().color.to_array(), [0.0, 1.0, 0.0, 1.0]);
}

fn copied(s: &mut Opened) {
    let said = s.send(SceneCommand::Copy { entities: vec![CUBE] });
    let Some(SceneEvent::Copied { text }) = said.into_iter().find(|e| matches!(e, SceneEvent::Copied { .. })) else { panic!() };
    s.step += 1;
    let said = s.send(SceneCommand::Paste { step: s.step, text, parent: Some(SLIDER) });
    let Some(SceneEvent::SceneChanged { entities, spawned, .. }) = said.iter().find(|e| matches!(e, SceneEvent::SceneChanged { .. })) else { panic!("{said:?}") };
    let named: Vec<_> = entities.iter().map(|e| (e.name.as_deref().unwrap(), e.parent)).collect();
    assert_eq!(named, [("cube 2", Some(SLIDER)), ("lamp 2", Some(spawned[0]))]);
    let said = s.send(SceneCommand::Paste { step: 99, text: "hello".into(), parent: None });
    assert!(said.iter().any(|e| matches!(e, SceneEvent::Refused { .. })), "{said:?}");
}

fn played(s: &mut Opened) {
    let (before, count) = (s.session.edited_scene(), s.session.len());
    let entities: Vec<Entity> = before.order.iter().map(|id| s.at(id.0)).collect();
    assert!(s.session.play());
    s.session.render().unwrap(); // (its step is back: the world is still)
    s.session.render().unwrap();
    assert!(entities.iter().all(|&e| s.session.world().is_excluded(e)), "the edited scene stands aside");
    assert!(!entities.contains(&s.session.entity(0).expect("the play's own")));
    let during = s.session.world().len();
    s.session.stop_play();
    assert!(s.session.world().len() < during, "the play's copy is gone");
    assert_eq!(before.order.iter().map(|id| s.at(id.0)).collect::<Vec<_>>(), entities, "the same entities, not made again");
    s.session.render().unwrap();
    assert_eq!((s.session.edited_scene(), s.session.len()), (before, count));
    assert_eq!(s.get::<MeshDraw>(CUBE).unwrap().color.to_array(), [0.0, 1.0, 0.0, 1.0]);
    // The undo list holds.
    s.send(SceneCommand::Undo);
    assert_eq!(s.session.len(), count - 2, "the paste undone");
}

/// The Timeline is told how a scene's sounds look, and adds one.
/// (Heard: `editor_helper.rs`.)
#[test]
fn a_scenes_sounds_are_shown_and_changed() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register(&mut registry);
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("scene_sounds");
    // (Its scene in a tab, opened once what's said of it is heard.)
    let mut session = Session::start(&okami_examples::project_dir("sounds"), &registry, Some(&out), None).unwrap();
    session.open_tab("sounds", Some("scenes/main.scene.toml"));

    // Its clip loads on a thread of its own, or is there at once.
    let file = okami_examples::project_dir("sounds").join("content/scenes/main.scene.toml");
    let mut said = session.load_file(&file, Some("scenes/main.scene.toml"));
    let waveforms = |said: &[SceneEvent]| said.iter().rev().find_map(|e| match e {
        SceneEvent::Waveforms { clips } => Some(clips.clone()),
        _ => None,
    });
    let began = std::time::Instant::now();
    while waveforms(&said).is_none() {
        assert!(began.elapsed().as_secs() < 30, "no waveforms: {said:?}");
        said.extend(session.step(false));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let clips = waveforms(&said).unwrap();
    let chord = &clips["sounds/chord.ogg"];
    assert!(clips.len() == 1 && chord.seconds > 1.0 && chord.peaks.len() > 400, "{} s", chord.seconds);

    // One added by the Timeline is the scene's, and the animator's.
    let sound = SoundCue { bus: "world".into(), ..SoundCue::new("round", 3.0, "sounds/music_box.ogg") };
    let mut said = session.command(SceneCommand::Edit { step: 1, changes: vec![EditChange::Sound { edit: SoundEdit::Add { sound } }] });
    assert!(said.iter().any(|e| matches!(e, SceneEvent::SceneChanged { .. })), "{said:?}");
    assert_eq!(session.edited_scene().parts["sound"].as_array().unwrap().len(), 3);
    while waveforms(&said).is_none_or(|clips| clips.len() < 2) {
        assert!(began.elapsed().as_secs() < 60, "not told of the new one");
        said.extend(session.step(false));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    session.command(SceneCommand::Undo);
    assert_eq!(session.edited_scene().parts["sound"].as_array().unwrap().len(), 2);
}
