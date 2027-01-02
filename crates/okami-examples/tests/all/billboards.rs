//! The cards of `wood` (docs/design/lod.md §7) against what they're pictures of.

use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};
use okami_editor::Session;
use okami_examples::{headless, project_dir, wood};
use okami_protocol::scene::SceneCommand;

const SIZE: (u32, u32) = (640, 200);
/// The most a card may differ from the meshes, as [`difference`] says: their edges, mostly.
const APART: f64 = 18.0;

/// The project `wood` with another scene, changed by `edit`, drawn.
fn drawn(name: &str, edit: impl Fn(String) -> String) -> RgbaImage {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("billboards").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    crate::copy(&project_dir("wood"), &dir);
    let change = |file: &str, edit: &dyn Fn(String) -> String| {
        let path = dir.join(file);
        std::fs::write(&path, edit(std::fs::read_to_string(&path).unwrap())).unwrap();
    };
    change("config/engine.toml", &|text| text.replace("main.scene", "close.scene"));
    change("content/scenes/close.scene.toml", &edit);
    let image = headless::render_project(&dir, wood::game, 0.0, SIZE, Path::new(&dir.join("out"))).unwrap();
    RgbaImage::from_raw(image.width, image.height, image.pixels).unwrap()
}

/// How different two pictures are where either shows something: 0..255, a channel's mean.
fn difference(a: &RgbaImage, b: &RgbaImage) -> f64 {
    let sky = *a.get_pixel(0, 0);
    let seen: Vec<(&Rgba<u8>, &Rgba<u8>)> = a.pixels().zip(b.pixels()).filter(|&(a, b)| *a != sky || *b != sky).collect();
    assert!(seen.len() > 2000, "{} pixels of anything", seen.len());
    let sum: u64 = seen.iter().flat_map(|(a, b)| (0..3).map(|k| u64::from(a[k].abs_diff(b[k])))).sum();
    sum as f64 / (seen.len() * 3) as f64
}

/// Cabins turned each way, as cards and as meshes: the same side, lit alike.
#[test]
fn a_card_looks_like_what_it_is_of() {
    let _alone = crate::alone();
    let as_model = |text: String| text.replace("prefab = \"#cabin.card\"", "prefab = \"#cabin.model\"");
    let above = |text: String| text.replace("[0, 27.6, 298.9]", "[0, 300, 26.1]").replace("[-5, 0, 0]", "[-85, 0, 0]");
    let pairs = [
        ("level", drawn("level card", |t| t), drawn("level model", as_model)),
        ("above", drawn("above card", above), drawn("above model", |t| above(as_model(t)))),
    ];
    for (name, card, model) in &pairs {
        if let Some(dir) = std::env::var_os("OKAMI_PICTURES") {
            let at = |kind: &str| Path::new(&dir).join(format!("{name} {kind}.png"));
            card.save(at("card")).unwrap();
            model.save(at("model")).unwrap();
        }
        let apart = difference(card, model);
        println!("{name}: {apart:.1}");
        assert!(apart < APART, "{name}: {apart:.1} apart");
    }
    // Each is most like the cabin turned as it is: it shows the right side.
    let (_, cards, models) = &pairs[0];
    each_shows_its_side(cards, models);
}

/// The four cabins of a picture of cards each more like the same one of `models` than the others.
fn each_shows_its_side(cards: &RgbaImage, models: &RgbaImage) {
    for i in 0..4 {
        let apart = [0, 1, 2, 3].map(|other| difference(&cabin(cards, i), &cabin(models, other)));
        println!("cabin {i}: {apart:.1?}");
        assert!((0..4).all(|other| other == i as usize || apart[i as usize] < apart[other]), "cabin {i}: {apart:.1?}");
    }
}

fn cabin(picture: &RgbaImage, i: u32) -> RgbaImage {
    image::imageops::crop_imm(picture, 140 + 90 * i, 0, 90, SIZE.1).to_image()
}

/// Cabins with a corner towards the camera: four views have only their sides, eight that too.
#[test]
fn eight_views_are_right_where_four_are_between() {
    let _alone = crate::alone();
    let turned = |text: String| {
        let turn = |text: String, by: u32| text.replace(&format!("rotation_degrees = [0, {by}, 0]"), &format!("rotation_degrees = [0, {}, 0]", by + 45));
        [0, 90, 180, 270].into_iter().fold(text, turn)
    };
    let model = drawn("corner model", |t| turned(t).replace("prefab = \"#cabin.card\"", "prefab = \"#cabin.model\""));
    let four = drawn("corner four", turned);
    let eight = drawn("corner eight", |t| turned(t).replace("views = \"four\"", "views = \"eight\""));
    if let Some(dir) = std::env::var_os("OKAMI_PICTURES") {
        for (name, picture) in [("model", &model), ("four", &four), ("eight", &eight)] {
            picture.save(Path::new(&dir).join(format!("corner {name}.png"))).unwrap();
        }
    }
    let (far, near) = (difference(&four, &model), difference(&eight, &model));
    println!("four: {far:.1} apart, eight: {near:.1}");
    assert!(near < APART && near * 2.0 < far, "four: {far:.1} apart, eight: {near:.1}");
    each_shows_its_side(&eight, &model);
}

/// VS Code's *Mesh levels*, in the scene editor: near by the trees in their meshes'
/// colours, far away in the cards', and the picture as it was once it's off.
#[test]
fn mesh_levels_colours_meshes_and_cards() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, wood::game);
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("wood levels");
    let mut session = Session::start(&project_dir("wood"), &registry, Some(&out), Some("scenes/main.scene.toml")).unwrap();
    session.resize(640, 360);
    session.load_file(&project_dir("wood").join("content/scenes/main.scene.toml"), Some("scenes/main.scene.toml"));
    session.set_through(true);
    // Until the wood is there, its assets loaded.
    let started = std::time::Instant::now();
    while session.render().unwrap().pixels.chunks(4).filter(|p| p[1] > p[2].saturating_add(60)).count() < 50_000 {
        assert!(started.elapsed().as_secs() < 60, "the wood never shows");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    (0..10).for_each(|_| drop(session.render().unwrap()));
    let mut shown = |names: &[&str]| {
        session.command(SceneCommand::Visualizers { shown: names.iter().map(|n| n.to_string()).collect() });
        let image = (0..3).map(|_| session.render().unwrap()).last().unwrap();
        RgbaImage::from_raw(image.width, image.height, image.pixels).unwrap()
    };
    let (off, on, off_again) = (shown(&[]), shown(&["mesh_levels"]), shown(&[]));
    if let Some(dir) = std::env::var_os("OKAMI_PICTURES") {
        off.save(Path::new(&dir).join("wood.png")).unwrap();
        on.save(Path::new(&dir).join("wood levels.png")).unwrap();
    }
    let count = |image: &RgbaImage, is: &dyn Fn([i32; 3]) -> bool| image.pixels().filter(|p| is([p[0], p[1], p[2]].map(i32::from))).count();
    let cyan = |[r, g, b]: [i32; 3]| g > r + 60 && b > r + 60;
    // Meshes one or two levels down are yellow, as nothing in the wood is.
    let yellow = |[r, g, b]: [i32; 3]| r > 200 && g > 180 && b < 150;
    let [cards, cards_off] = [&on, &off].map(|i| count(i, &cyan));
    let [meshes, meshes_off] = [&on, &off].map(|i| count(i, &yellow));
    println!("cards {cards_off} to {cards}, meshes {meshes_off} to {meshes} pixels");
    assert!(cards > cards_off + 5000, "cards in cyan: {cards_off} to {cards} pixels");
    assert!(meshes > meshes_off + 2000, "meshes in yellow: {meshes_off} to {meshes} pixels");
    assert!(off == off_again, "as it was once it's off");
}
