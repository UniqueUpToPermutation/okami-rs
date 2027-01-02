//! A terrain sculpted in the scene editor (docs/design/terrain-brushes.md
//! §4): strokes worked out on the GPU, undone, saved into the picture, kept
//! in a backup, played on; one scene at a time.

use std::path::PathBuf;

use okami_editor::{Session, pictures::Picture};
use okami_geometry::{Heights, Points};
use okami_sim::brush::{BrushMade, Ground, ID, MadeKey};
use okami_protocol::scene::{BrushBase, EditChange, MadeRef, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, SculptKind, SculptTip};
use okami_visual::{DensityTexture, TextureCollection, Transform, WeightTexture, glam::{UVec2, Vec2, Vec3, Vec3Swizzles}};

pub const SCENE: &str = r#"[[entity]]
name = "land"
[entity.Transform]
[entity.TextureCollection]
textures.height = { file = "terrain/hills.heightmap.png", use = "height" }
[entity.Terrain]
material = "terrain/ground.material.toml#ground.material"
size = [4.0, 4.0]
height = 0.5
[entity.Collider]
shape = "terrain"
[entity.Ambient]
intensity = 1.0
"#;
const PICTURE: &str = "terrain/hills.heightmap.png";
const SIZE: Vec2 = Vec2::new(320.0, 200.0);

fn pointer(kind: PointerKind, at: Vec2, ctrl: bool) -> SceneCommand {
    SceneCommand::Pointer(Pointer { kind, x: at.x, y: at.y, button: PointerButton::Left, shift: false, ctrl, space: false, alt: false, delta: 0.0 })
}

/// The heights the entity `index` shows.
fn heights(s: &Session, index: usize) -> Heights {
    let land = s.entity(index).unwrap();
    s.world().get::<TextureCollection>(land).unwrap().heights().unwrap().clone()
}

fn changed(s: &Session) -> Option<Picture> {
    s.edited_scene().pictures.get(PICTURE).cloned()
}

/// Draw until `done` (a few frames, as the helper would).
fn frames(s: &mut Session, mut done: impl FnMut(&Session, &[SceneEvent]) -> bool) {
    for _ in 0..400 {
        s.render().unwrap();
        let said = s.step(false);
        if done(s, &said) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("it never came");
}

/// A stroke across the middle, until it's an edit of the scene's.
fn stroke(s: &mut Session, ctrl: bool) {
    pull(s, ctrl);
    let step = changed(s);
    frames(s, |s, _| changed(s) != step);
}

fn pull(s: &mut Session, ctrl: bool) {
    let middle = SIZE / 2.0;
    s.command(pointer(PointerKind::Down, middle, ctrl));
    for i in 1..=6 {
        s.command(pointer(PointerKind::Move, middle + Vec2::X * 5.0 * i as f32, ctrl));
        s.render().unwrap();
    }
    s.command(pointer(PointerKind::Up, middle + Vec2::X * 30.0, ctrl));
}

fn ready(s: &mut Session) {
    frames(s, |s, _| s.entity(0).is_some_and(|land| s.world().get::<TextureCollection>(land).is_some_and(|t| t.heights().is_some())));
    s.select(Some(0));
    s.set_brush(true);
    s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Raise, radius: 0.4, strength: 1.0, softness: 0.7, layer: String::new(), ..SculptTip::default() }));
    s.step(false);
}

fn saved(said: &[SceneEvent]) -> bool {
    said.iter().any(|e| matches!(e, SceneEvent::Saved { .. }))
}

#[test]
fn a_terrain_is_sculpted_undone_and_saved() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, |_| Ok(()));
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let project = tmp.join("projects/sculpt");
    _ = std::fs::remove_dir_all(&project);
    crate::copy(&okami_examples::project_dir("terrain"), &project);
    let (file, picture) = (project.join("content/scenes/small.scene.toml"), project.join("content").join(PICTURE));
    std::fs::write(&file, SCENE).unwrap();
    let original = std::fs::read(&picture).unwrap();

    let out = tmp.join("content").join("sculpt");
    _ = std::fs::remove_dir_all(&out);
    let mut s = Session::start(&project, &registry, Some(&out), Some("scenes/small.scene.toml")).unwrap();
    s.resize(SIZE.x as u32, SIZE.y as u32);
    s.load_file(&file, Some("scenes/small.scene.toml"));
    ready(&mut s);
    assert_eq!(s.paint_bases.last(), Some(&Some(BrushBase::Terrain)));
    assert!(s.gizmo().is_none(), "no gizmo while sculpting");
    let was = heights(&s, 0);
    let orbit = s.orbit();
    let plain = s.render().unwrap();

    // Raised where it was pulled, and nowhere else; the view stays.
    stroke(&mut s, false);
    let raised = heights(&s, 0);
    assert_eq!(s.orbit(), orbit);
    let higher = raised.iter().zip(was.iter()).filter(|(now, was)| now > was).count();
    assert!(raised.iter().zip(was.iter()).all(|(now, was)| now >= was) && higher > 200, "{higher} higher");
    let sections = raised.changed(&was).unwrap();
    assert!(!sections.is_empty() && sections.len() < 40, "{} sections", sections.len());
    assert!(changed(&s) == Some(Picture::Heights(raised.clone())));
    let drawn = s.render().unwrap();
    let differ = drawn.pixels.as_chunks::<4>().0.iter().zip(plain.pixels.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
    assert!(differ > 300, "{differ} pixels");

    // Ctrl: lower. Undone one by one, and done again.
    stroke(&mut s, true);
    let lowered = heights(&s, 0);
    assert!(lowered.iter().zip(raised.iter()).all(|(now, was)| now <= was) && lowered != raised);
    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(heights(&s, 0) == raised);
    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(heights(&s, 0) == was);
    s.command(SceneCommand::Redo);
    s.step(false);
    assert!(heights(&s, 0) == raised);

    // Undo asked while the last stroke is on its way back: that one is undone.
    pull(&mut s, false);
    s.command(SceneCommand::Undo);
    frames(&mut s, |s, _| !s.edited_scene().pictures.is_empty() && s.world().get::<okami_editor::blocks::SculptState>(s.tab_entity().unwrap()).is_some_and(|t| !t.is_busy() && t.count == 3));
    s.step(false);
    assert!(heights(&s, 0) == raised);
    s.command(SceneCommand::Redo);
    s.step(false);
    assert!(heights(&s, 0) != raised, "it was a step of its own");
    s.command(SceneCommand::Undo);

    // Saved, with the scene; undone and saved, the file is as it was, byte for byte.
    assert!(saved(&s.command(SceneCommand::Save { file: None })));
    let there = image::open(&picture).unwrap().into_luma16();
    assert!(there.as_raw().iter().copied().eq(raised.iter()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), SCENE);

    // Another scene shows what was saved, and can't sculpt it.
    s.open_tab("other", Some("scenes/other.scene.toml"));
    s.resize(SIZE.x as u32, SIZE.y as u32);
    let other = project.join("content/scenes/other.scene.toml");
    std::fs::write(&other, SCENE).unwrap();
    s.load_file(&other, Some("scenes/other.scene.toml"));
    ready(&mut s);
    assert!(heights(&s, 0) == raised);
    let said = s.command(pointer(PointerKind::Down, SIZE / 2.0, false));
    assert!(said.iter().any(|e| matches!(e, SceneEvent::Refused { message } if message.contains("another open scene"))), "{said:?}");
    s.command(pointer(PointerKind::Up, SIZE / 2.0, false));
    s.use_tab("");

    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(heights(&s, 0) == was);
    assert!(saved(&s.command(SceneCommand::Save { file: None })));
    assert!(std::fs::read(&picture).unwrap() == original, "byte for byte");

    // Kept in a backup, and there again when it's opened with it.
    stroke(&mut s, false);
    let unsaved = heights(&s, 0);
    let backup = tmp.join("sculpt.backup").to_string_lossy().into_owned();
    assert!(saved(&s.command(SceneCommand::Backup { file: backup.clone(), save_as: false })));
    assert!(std::fs::read(&picture).unwrap() == original, "its own file is left alone");
    s.command(SceneCommand::LoadFile { file: file.to_string_lossy().into_owned(), path: Some("scenes/small.scene.toml".into()), backup: Some(backup) });
    ready(&mut s);
    s.step(false);
    assert!(heights(&s, 0) == unsaved);

    // Played as it's sculpted; the scene is the same after.
    assert!(s.play());
    s.render().unwrap(); // (the play has taken a step: the world is still)
    let played = s.all::<TextureCollection>();
    assert_eq!(played.len(), 1);
    assert!(s.world().get::<TextureCollection>(played[0]).unwrap().heights() == Some(&unsaved));
    s.stop_play();
    assert!(heights(&s, 0) == unsaved);

    // A change of the entity leaves the ground as it's sculpted.
    s.command(SceneCommand::Edit { step: 900, changes: vec![EditChange::Set { entity: 0, component: "Transform".into(), value: "translation = [0, 1, 0]".into() }] });
    s.step(false);
    assert!(heights(&s, 0) == unsaved);
    s.command(SceneCommand::Undo);
    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(heights(&s, 0) == was, "undone to the file's");
}

/// Ground that can be painted: three layers of plain colours.
const LAYERED: &str = r#"
[generators.field]
size = 16
[generators.field.nodes]
ground = { op = "engine:functions/layers" }
[generators.field.outputs]
grass = { op = "mix", a = [0.05, 0.4, 0.05], b = [0.05, 0.3, 0.05], t = "uv.x" }
rock = { op = "mix", a = [0.3, 0.3, 0.3], b = [0.4, 0.4, 0.4], t = "uv.x" }
snow = { op = "mix", a = [0.8, 0.8, 0.9], b = [0.9, 0.9, 1.0], t = "uv.x" }
[generators.field.outputs.material]
op = "material"
domain = "terrain"
color = "ground.color"
[[generators.field.layers]]
name = "grass"
color = "grass"
[[generators.field.layers]]
name = "rock"
color = "rock"
[[generators.field.layers]]
name = "snow"
color = "snow"
"#;

fn paint(s: &Session) -> Option<WeightTexture> {
    s.world().get::<TextureCollection>(s.entity(0)?)?.weights().cloned()
}

fn tip(s: &mut Session, layer: &str) {
    s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Paint, radius: 0.5, strength: 1.0, softness: 0.3, layer: layer.into(), ..SculptTip::default() }));
}

/// How much of `layer` there is in the middle.
fn much(s: &Session, layer: &str) -> f32 {
    let Some(paint) = paint(s) else { return 0.0 };
    let Some(number) = paint.layers.iter().position(|l| l == layer) else { return 0.0 };
    let weights = paint.weights().unwrap();
    weights.weight(weights.samples() / 2, number as u8 + 1)
}

/// Ground never painted is painted with its material's layers: the scene says so and the file is made
/// when it's saved; undone, done again, kept in a backup, played.
#[test]
fn a_terrain_is_painted_undone_and_saved() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, |_| Ok(()));
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let project = tmp.join("projects/paint_ground");
    _ = std::fs::remove_dir_all(&project);
    crate::copy(&okami_examples::project_dir("terrain"), &project);
    let scene = SCENE.replace("ground.material.toml#ground.material", "field.material.toml#field.material");
    std::fs::write(project.join("content/terrain/field.material.toml"), LAYERED).unwrap();
    let (file, made) = (project.join("content/scenes/small.scene.toml"), project.join("content/terrain/hills.weights.ktx2"));
    std::fs::write(&file, &scene).unwrap();
    let out = tmp.join("content").join("paint_ground");
    _ = std::fs::remove_dir_all(&out);
    let start = |path: &str| {
        let mut s = Session::start(&project, &registry, Some(&out), Some(path)).unwrap();
        s.resize(SIZE.x as u32, SIZE.y as u32);
        s
    };
    let mut s = start("scenes/small.scene.toml");
    s.load_file(&file, Some("scenes/small.scene.toml"));
    ready(&mut s);
    frames(&mut s, |s, _| s.ground_layers == ["grass", "rock", "snow"]);
    let plain = s.render().unwrap();
    let pixels = |a: &okami_editor::Image, b: &okami_editor::Image| a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0).filter(|(a, b)| a != b).count();

    // No layer chosen: it says so.
    tip(&mut s, "");
    let said = s.command(pointer(PointerKind::Down, SIZE / 2.0, false));
    assert!(said.iter().any(|e| matches!(e, SceneEvent::Refused { message } if message.contains("Brush Palette"))), "{said:?}");
    s.command(pointer(PointerKind::Up, SIZE / 2.0, false));

    tip(&mut s, "snow");
    pull(&mut s, false);
    s.step(false);
    assert!(much(&s, "snow") > 0.9, "{}", much(&s, "snow"));
    assert_eq!(paint(&s).unwrap().layers, ["grass", "snow"]);
    let snowy = s.render().unwrap();
    assert!(pixels(&snowy, &plain) > 1000, "{} pixels", pixels(&snowy, &plain));
    // Another layer, then Ctrl: the first again.
    tip(&mut s, "rock");
    pull(&mut s, false);
    s.step(false);
    assert!(much(&s, "rock") > 0.9 && much(&s, "snow") < 0.1);
    assert_eq!(paint(&s).unwrap().layers, ["grass", "snow", "rock"]);
    pull(&mut s, true);
    s.step(false);
    assert!(much(&s, "grass") > 0.9);

    // Each one step back: the picture and what the scene says of it.
    for (layer, listed) in [("rock", 3), ("snow", 2)] {
        s.command(SceneCommand::Undo);
        s.step(false);
        assert!(much(&s, layer) > 0.9 && paint(&s).unwrap().layers.len() == listed, "{layer}");
    }
    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(paint(&s).is_none());
    s.command(pointer(PointerKind::Leave, SIZE / 2.0, false)); // (without the tip's circle)
    s.render().unwrap();
    assert_eq!(pixels(&s.render().unwrap(), &plain), 0);
    // All undone: saved, there's no file.
    assert!(saved(&s.command(SceneCommand::Save { file: None })));
    assert!(!made.exists() && std::fs::read_to_string(&file).unwrap() == scene);
    s.command(SceneCommand::Redo);
    s.step(false);
    assert!(much(&s, "snow") > 0.9);

    // In a backup before there's a file.
    let backup = tmp.join("paint_ground.backup").to_string_lossy().into_owned();
    assert!(saved(&s.command(SceneCommand::Backup { file: backup.clone(), save_as: false })));
    assert!(!made.exists());
    s.command(SceneCommand::LoadFile { file: file.to_string_lossy().into_owned(), path: Some("scenes/small.scene.toml".into()), backup: Some(backup) });
    ready(&mut s);
    s.step(false);
    assert!(much(&s, "snow") > 0.9);

    // Played as it's painted.
    let painted = paint(&s).unwrap().weights().unwrap().clone();
    assert!(s.play());
    s.render().unwrap();
    let played = s.all::<TextureCollection>();
    assert!(s.world().get::<TextureCollection>(played[0]).unwrap().weights().unwrap().weights() == Some(&painted));
    s.stop_play();

    assert!(saved(&s.command(SceneCommand::Save { file: None })));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("hills.weights.ktx2") && text.contains(r#""snow""#), "{text}");
    drop(s);

    // Opened again, from its files; and sculpting it leaves its paint.
    let mut s = start("scenes/small.scene.toml");
    s.load_file(&file, Some("scenes/small.scene.toml"));
    frames(&mut s, |s, _| paint(s).is_some_and(|p| p.weights().is_some()));
    ready(&mut s);
    assert!(paint(&s).unwrap().weights() == Some(&painted) && painted.samples() == UVec2::splat(heights(&s, 0).size().x));
    // (A low rise: a high one hides the middle from the pointer.)
    s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Raise, radius: 0.4, strength: 0.3, softness: 0.7, ..SculptTip::default() }));
    stroke(&mut s, false);
    assert!(paint(&s).unwrap().weights() == Some(&painted));
    tip(&mut s, "snow");
    pull(&mut s, true);
    // (Pressed while the stroke before was still coming back: done once it has.)
    frames(&mut s, |s, _| much(s, "snow") < 0.1);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
}

const GROWN: &str = r#"[entity.GroundCover]
kinds = [
    { name = "pebbles", mesh = "terrain/field.gen.toml#field.ball", material = "terrain/ground.material.toml#stone.material", grows_on = ["ground"], spacing = 0.2 },
    { name = "tufts", mesh = "terrain/field.gen.toml#field.tuft", material = "terrain/ground.material.toml#stone.material", spacing = 0.1, distance = 20.0 },
]
"#;
const MESHES: &str = r#"
[generators.field.outputs]
ball = { op = "sphere", radius = 0.05 }
tuft = { op = "tuft", height = 0.2, width = 0.02 }
"#;

fn plants(s: &Session) -> Option<DensityTexture> {
    s.world().get::<TextureCollection>(s.entity(0)?)?.density().cloned()
}

/// How much of `kind` there is in the middle: 0 as it grows by itself, 1 as thick as can be, -1 none.
fn planted(s: &Session, kind: &str) -> f32 {
    let Some(plants) = plants(s) else { return 0.0 };
    let Some(plane) = plants.kinds.iter().position(|k| k == kind) else { return 0.0 };
    let density = plants.density().unwrap();
    density.painted(plane, density.samples() / 2)
}

/// What grows on a terrain is planted, more or less of it; undone, saved into a file of its own.
#[test]
fn a_terrain_is_planted_undone_and_saved() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, |_| Ok(()));
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let project = tmp.join("projects/plant_ground");
    _ = std::fs::remove_dir_all(&project);
    crate::copy(&okami_examples::project_dir("terrain"), &project);
    let scene = SCENE.replace("[entity.Collider]", &format!("{GROWN}[entity.Collider]"));
    std::fs::write(project.join("content/terrain/field.gen.toml"), MESHES).unwrap();
    let stone = project.join("content/terrain/ground.material.toml");
    let materials = std::fs::read_to_string(&stone).unwrap();
    let plain = "\n[generators.stone.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\ncolor = [1.0, 0.0, 1.0]\n";
    std::fs::write(&stone, materials + plain).unwrap();
    let (file, made) = (project.join("content/scenes/small.scene.toml"), project.join("content/terrain/hills.density.ktx2"));
    std::fs::write(&file, &scene).unwrap();
    let out = tmp.join("content").join("plant_ground");
    _ = std::fs::remove_dir_all(&out);
    let start = || {
        let mut s = Session::start(&project, &registry, Some(&out), Some("scenes/small.scene.toml")).unwrap();
        s.resize(SIZE.x as u32, SIZE.y as u32);
        s.load_file(&file, Some("scenes/small.scene.toml"));
        ready(&mut s);
        s
    };
    let seen = |s: &mut Session| {
        s.render().unwrap();
        s.render().unwrap().pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 200 && p[1] < 60 && p[2] > 200).count()
    };
    let mut s = start();
    frames(&mut s, |s, _| s.ground_plants == ["pebbles", "tufts"]);
    assert_eq!(seen(&mut s), 0, "nothing by itself: it has no such layer");

    let plant = |s: &mut Session, kind: &str, less: bool| {
        s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Plant, radius: 0.5, strength: 1.0, softness: 0.3, plant: kind.into(), ..SculptTip::default() }));
        pull(s, less);
        s.step(false);
    };
    s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Plant, ..SculptTip::default() }));
    let said = s.command(pointer(PointerKind::Down, SIZE / 2.0, false));
    assert!(said.iter().any(|e| matches!(e, SceneEvent::Refused { message } if message.contains("Brush Palette"))), "{said:?}");
    s.command(pointer(PointerKind::Up, SIZE / 2.0, false));
    plant(&mut s, "tufts", false);
    assert!(planted(&s, "tufts") > 0.9, "{}", planted(&s, "tufts"));
    assert_eq!(plants(&s).unwrap().kinds, ["tufts"]);
    assert!(seen(&mut s) > 100, "{}", seen(&mut s));
    plant(&mut s, "pebbles", true);
    assert!(planted(&s, "pebbles") < -0.9 && planted(&s, "tufts") > 0.9);
    assert_eq!(plants(&s).unwrap().kinds, ["tufts", "pebbles"]);

    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(planted(&s, "pebbles") == 0.0 && plants(&s).unwrap().kinds == ["tufts"]);
    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(plants(&s).is_none());
    assert_eq!(seen(&mut s), 0);
    s.command(SceneCommand::Redo);
    s.step(false);
    assert!(!made.exists());
    assert!(saved(&s.command(SceneCommand::Save { file: None })));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("hills.density.ktx2") && text.contains(r#""tufts""#) && !text.contains("hills.weights"), "{text}");
    let now = plants(&s).unwrap().density().unwrap().clone();
    drop(s);

    let mut s = start();
    frames(&mut s, |s, _| plants(s).is_some_and(|p| p.density().is_some()));
    assert!(plants(&s).unwrap().density() == Some(&now));
    frames(&mut s, |s, _| s.ground_plants.len() == 2);
    assert!(seen(&mut s) > 100);

    // Of one group: each takes the other's place. Less of one is no more of the other.
    drop(s);
    let grouped = scene.replace("spacing = 0.2 }", "spacing = 0.2, group = \"low\" }").replace("spacing = 0.1,", "spacing = 0.1, group = \"low\",");
    std::fs::write(&file, &grouped).unwrap();
    let mut s = start();
    frames(&mut s, |s, _| s.ground_plants.len() == 2);
    plant(&mut s, "tufts", false);
    assert!(planted(&s, "tufts") > 0.9 && planted(&s, "pebbles") < -0.9, "{} {}", planted(&s, "tufts"), planted(&s, "pebbles"));
    plant(&mut s, "pebbles", false);
    assert!(planted(&s, "pebbles") > 0.9 && planted(&s, "tufts") < -0.9);
    plant(&mut s, "pebbles", true);
    assert!(planted(&s, "pebbles") < -0.9 && planted(&s, "tufts") < -0.9);
    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(planted(&s, "pebbles") > 0.9);
}

const PLACED: &str = r#"[entity.PointBrushes]
palette.1 = { type = "prefab", prefab = "terrain/post.prefab.toml", spacing = 0.3, size = [0.5, 1.5] }
"#;
/// Something tall and pink.
const POST: &str = r#"[[entity]]
name = "post"
[entity.MeshDraw]
mesh = "terrain/post.gen.toml#post.ball"
material = "terrain/ground.material.toml#stone.material"
"#;
const POST_MESH: &str = "[generators.post.outputs]\nball = { op = \"sphere\", radius = 0.12 }\n";

/// Held still a stroke goes on, and VS Code's backup of the scene, which comes a second after any edit,
/// doesn't end it; one begun before the last is back isn't lost; and rain.
#[test]
fn strokes_on_a_terrain_go_on_until_let_go() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, |_| Ok(()));
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let project = tmp.join("projects/hold_ground");
    _ = std::fs::remove_dir_all(&project);
    crate::copy(&okami_examples::project_dir("terrain"), &project);
    std::fs::write(project.join("content/terrain/field.material.toml"), LAYERED).unwrap();
    let file = project.join("content/scenes/small.scene.toml");
    std::fs::write(&file, SCENE.replace("ground.material.toml#ground.material", "field.material.toml#field.material")).unwrap();
    let out = tmp.join("content").join("hold_ground");
    _ = std::fs::remove_dir_all(&out);
    let mut s = Session::start(&project, &registry, Some(&out), Some("scenes/small.scene.toml")).unwrap();
    s.resize(SIZE.x as u32, SIZE.y as u32);
    s.load_file(&file, Some("scenes/small.scene.toml"));
    ready(&mut s);
    frames(&mut s, |s, _| s.ground_layers.len() == 3);
    let middle = SIZE / 2.0;
    let backup = tmp.join("hold_ground.backup").to_string_lossy().into_owned();
    let backup = || SceneCommand::Backup { file: backup.clone(), save_as: false };
    let strokes = |s: &Session| s.world().get::<okami_editor::blocks::SculptState>(s.tab_entity().unwrap()).map_or(0, |t| t.count);
    let sum = |h: &Heights| h.iter().map(u64::from).sum::<u64>();

    // Up and up, the pointer still.
    let was = heights(&s, 0);
    s.command(pointer(PointerKind::Down, middle, false));
    frames(&mut s, |s, _| sum(&heights(s, 0)) > sum(&was));
    let first = heights(&s, 0);
    frames(&mut s, |s, _| sum(&heights(s, 0)) > sum(&first));
    // A backup meanwhile is made at once, and it goes on.
    assert!(saved(&s.command(backup())));
    let second = heights(&s, 0);
    frames(&mut s, |s, _| sum(&heights(s, 0)) > sum(&second));
    assert_eq!(strokes(&s), 0, "still the one stroke");
    // Let go, and pressed again at once: two strokes.
    s.command(pointer(PointerKind::Up, middle, false));
    s.command(pointer(PointerKind::Down, middle, true));
    s.command(pointer(PointerKind::Up, middle, true));
    frames(&mut s, |s, _| strokes(s) == 2);
    s.step(false);
    // The second stroke lowers it by one dab, which can be all the first added since `second`.
    assert!(sum(&heights(&s, 0)) > sum(&first));
    s.command(SceneCommand::Undo);
    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(heights(&s, 0) == was);

    // Rain takes ground away from a hill, and leaves some of it.
    s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Erode, radius: 1.0, strength: 1.0, softness: 0.5, ..SculptTip::default() }));
    stroke(&mut s, false);
    let worn = heights(&s, 0);
    let (lower, higher) = worn.iter().zip(was.iter()).fold((0, 0), |(l, h), (now, was)| (l + u32::from(now < was), h + u32::from(now > was)));
    assert!(lower > 100 && higher > 20, "{lower} lower, {higher} higher");
    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(heights(&s, 0) == was);

    // Paint too: a faint tip, held, covers all there is.
    s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Paint, radius: 0.5, strength: 0.2, softness: 0.3, layer: "snow".into(), ..SculptTip::default() }));
    s.command(pointer(PointerKind::Down, middle, false));
    frames(&mut s, |s, _| much(s, "snow") > 0.3);
    assert!(much(&s, "snow") < 0.9);
    assert!(saved(&s.command(backup())));
    frames(&mut s, |s, _| much(s, "snow") > 0.95);
    s.command(pointer(PointerKind::Up, middle, false));
    s.step(false);
    assert_eq!(strokes(&s), 4);
    s.command(SceneCommand::Undo);
    s.step(false);
    assert!(paint(&s).is_none(), "one stroke, one step back");
}

/// What's placed on the terrain: each thing's number, its entity and where it is.
fn posts(s: &Session) -> Vec<(u32, okami_ecs::Entity, Transform)> {
    let world = s.world();
    let made = world.entities().filter_map(|e| {
        let MadeKey::PointId { id } = world.get::<BrushMade>(e)?.key else { return None };
        Some((id, e, *world.get::<Transform>(e)?))
    });
    let mut made: Vec<_> = made.collect();
    made.sort_by_key(|(id, ..)| *id);
    made
}

fn points(s: &Session) -> Points {
    s.world().get::<Points>(s.entity(0).unwrap()).cloned().unwrap_or_default()
}

/// By its X arrow.
fn drag_gizmo(s: &mut Session) {
    let (from, tip) = s.gizmo().unwrap().line(0).unwrap();
    let to = tip + (tip - from).normalize() * 40.0;
    for (kind, at) in [(PointerKind::Down, tip), (PointerKind::Move, tip.lerp(to, 0.5)), (PointerKind::Move, to), (PointerKind::Up, to)] {
        s.command(pointer(kind, at, false));
    }
}

/// Things placed on a terrain are points of it: placed, moved by the gizmo and by sculpting, taken
/// away, undone, saved.
#[test]
fn prefabs_are_placed_on_a_terrain_moved_and_saved() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, |_| Ok(()));
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let project = tmp.join("projects/place_on_ground");
    _ = std::fs::remove_dir_all(&project);
    crate::copy(&okami_examples::project_dir("terrain"), &project);
    std::fs::write(project.join("content/terrain/post.prefab.toml"), POST).unwrap();
    std::fs::write(project.join("content/terrain/post.gen.toml"), POST_MESH).unwrap();
    let stone = project.join("content/terrain/ground.material.toml");
    let materials = std::fs::read_to_string(&stone).unwrap();
    let plain = "\n[generators.stone.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\ncolor = [1.0, 0.0, 1.0]\n";
    std::fs::write(&stone, materials + plain).unwrap();
    let file = project.join("content/scenes/small.scene.toml");
    std::fs::write(&file, SCENE.replace("[entity.Collider]", &format!("{PLACED}[entity.Collider]"))).unwrap();
    let out = tmp.join("content").join("place_on_ground");
    _ = std::fs::remove_dir_all(&out);
    let start = || {
        let mut s = Session::start(&project, &registry, Some(&out), Some("scenes/small.scene.toml")).unwrap();
        s.resize(SIZE.x as u32, SIZE.y as u32);
        s.load_file(&file, Some("scenes/small.scene.toml"));
        ready(&mut s);
        s
    };
    let seen = |s: &mut Session| {
        s.render().unwrap();
        s.render().unwrap().pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 200 && p[1] < 60 && p[2] > 200).count()
    };
    // A few steps: the edit taken, its brushes run, what they made placed.
    let settle = |s: &mut Session| (0..4).for_each(|_| _ = s.step(false));
    let tip = |s: &mut Session, brush: u32| _ = s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Place, radius: 0.8, strength: 1.0, softness: 0.3, brush, ..SculptTip::default() }));
    let mut s = start();
    frames(&mut s, |s, _| s.ground_placed.len() == 1);
    assert_eq!((s.ground_placed[0].number, s.ground_placed[0].name.as_str()), (1, "post"));
    tip(&mut s, 5);
    let said = s.command(pointer(PointerKind::Down, SIZE / 2.0, false));
    assert!(said.iter().any(|e| matches!(e, SceneEvent::Refused { message } if message.contains("Brush Palette"))), "{said:?}");
    s.command(pointer(PointerKind::Up, SIZE / 2.0, false));

    // Placed: no nearer than they should be, on the ground, of the sizes asked for.
    tip(&mut s, 1);
    pull(&mut s, false);
    settle(&mut s);
    let placed = posts(&s);
    assert!(placed.len() > 5 && placed.len() == points(&s).positions.len(), "{}", placed.len());
    let size = Vec3::new(4.0, 0.5, 4.0);
    for (id, _, at) in &placed {
        let ground = Ground::of(heights(&s, 0), size).unwrap();
        let over = at.translation.xz();
        assert!((at.translation.y - ground.height(over)).abs() < 1e-3 && (0.5..=1.5).contains(&at.scale.x), "{at:?}");
        assert!(placed.iter().all(|(other, _, there)| other == id || there.translation.xz().distance(over) >= 0.299));
    }
    frames(&mut s, |s, _| s.world().get::<okami_visual::static_mesh::MeshDraw>(placed[0].1).is_some());
    let all = seen(&mut s);
    assert!(all > 100, "{all}");
    // One step, undone and done again.
    s.command(SceneCommand::Undo);
    settle(&mut s);
    assert!(posts(&s).is_empty() && s.edited_scene().get(okami_editor::scene::SceneId(0)).unwrap().component("Points").is_none());
    s.command(SceneCommand::Redo);
    settle(&mut s);
    let placed = posts(&s);
    assert_eq!(placed.len(), points(&s).positions.len());

    assert_eq!(s.made.as_ref().map(|made| made.iter().filter(|m| m.made.point.is_some()).count()), Some(placed.len()), "listed");

    // One moved by the gizmo (as it says it): its point is there, and it's the same entity still.
    let (id, post, was) = placed[1];
    let made = MadeRef { grid: 0, cell: None, chunk: None, generator: None, point: Some(id), name: "post".into() };
    s.set_brush(false);
    s.command(SceneCommand::Select { entity: None, entities: Vec::new(), made: Some(made), face: None, elements: Vec::new() });
    settle(&mut s);
    frames(&mut s, |s, _| s.gizmo_drawn().is_some());
    drag_gizmo(&mut s);
    settle(&mut s);
    let moved = posts(&s).into_iter().find(|(other, ..)| *other == id).unwrap();
    assert!(moved.1 == post && moved.2.translation.distance(was.translation) > 0.05, "{was:?} {moved:?}");
    let ids = points(&s).channels.get::<u32>(ID).unwrap().to_vec();
    let at = points(&s).positions[ids.iter().position(|i| *i == id).unwrap()];
    assert!((at.xz() - moved.2.translation.xz()).length() < 2e-3);
    assert_eq!(s.edited_scene().entities.len(), 1, "no override");

    // The ground raised under them: they go up with it.
    s.select(Some(0));
    s.set_brush(true);
    s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Raise, radius: 1.5, strength: 1.0, ..SculptTip::default() }));
    stroke(&mut s, false);
    settle(&mut s);
    let raised = posts(&s);
    assert!(raised.iter().zip(&placed).all(|(now, was)| now.1 == was.1), "the same entities");
    let higher = raised.iter().zip(&placed).filter(|(now, was)| now.2.translation.y > was.2.translation.y + 0.01).count();
    assert!(higher > 3, "{higher}");

    // One taken away by name, then a stroke of Ctrl.
    s.command(SceneCommand::Edit { step: 77, changes: vec![EditChange::RemovePoint { entity: 0, point: id }] });
    settle(&mut s);
    assert!(posts(&s).len() == raised.len() - 1 && posts(&s).iter().all(|(other, ..)| *other != id));
    assert!(saved(&s.command(SceneCommand::Save { file: None })));
    let kept: Vec<_> = posts(&s).into_iter().map(|(id, _, at)| (id, at)).collect();
    tip(&mut s, 1);
    pull(&mut s, true);
    settle(&mut s);
    assert!(posts(&s).len() < kept.len());
    drop(s);

    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("[entity.Points]") && !text.contains("BrushOverride"), "{text}");
    let mut s = start();
    settle(&mut s);
    let again: Vec<_> = posts(&s).into_iter().map(|(id, _, at)| (id, at)).collect();
    assert_eq!(again.len(), kept.len());
    assert!(again.iter().zip(&kept).all(|(a, b)| a.0 == b.0 && a.1.translation.distance(b.1.translation) < 2e-3), "{again:?} {kept:?}");
}
