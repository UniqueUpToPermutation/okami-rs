//! A terrain sculpted in the scene editor (docs/design/terrain-brushes.md
//! §4): strokes worked out on the GPU, undone, saved into the picture, kept
//! in a backup, played on; one scene at a time.

use std::path::PathBuf;

use okami_editor::Session;
use okami_geometry::Heights;
use okami_protocol::scene::{BrushBase, EditChange, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, SculptKind, SculptTip};
use okami_visual::{TextureCollection, glam::Vec2};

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
    let step = s.edited_scene().pictures.get(PICTURE).cloned();
    frames(s, |s, _| s.edited_scene().pictures.get(PICTURE).cloned() != step);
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
    s.command(SceneCommand::Sculpt(SculptTip { kind: SculptKind::Raise, radius: 0.4, strength: 1.0, softness: 0.7 }));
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
    assert_eq!(s.edited_scene().pictures[PICTURE], raised);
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
