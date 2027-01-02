//! VS Code's *Ambient occlusion* visualizer (docs/design/ssao.md §5), in the scene editor.

use std::path::PathBuf;

use okami_editor::Session;
use okami_examples::{csg, project_dir};
use okami_protocol::scene::SceneCommand;

/// How open each pixel is, in grey, in the picture's place; the picture as it was once it's off.
#[test]
fn the_visualizer_shows_it_in_grey() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, csg::game);
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("csg occlusion");
    let mut session = Session::start(&project_dir("csg"), &registry, Some(&out), Some("scenes/main.scene.toml")).unwrap();
    session.resize(640, 360);
    session.load_file(&project_dir("csg").join("content/scenes/main.scene.toml"), Some("scenes/main.scene.toml"));
    session.set_through(true);
    // Until its wood is there.
    let started = std::time::Instant::now();
    while session.render().unwrap().pixels.chunks(4).filter(|p| p[0] > p[2].saturating_add(60)).count() < 2_000 {
        assert!(started.elapsed().as_secs() < 60, "the room never shows");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    (0..10).for_each(|_| drop(session.render().unwrap()));
    let mut shown = |names: &[&str]| {
        session.command(SceneCommand::Visualizers { shown: names.iter().map(|n| n.to_string()).collect() });
        (0..3).map(|_| session.render().unwrap()).last().unwrap()
    };
    let (off, on, off_again) = (shown(&[]), shown(&["occlusion"]), shown(&[]));
    if let Some(dir) = std::env::var_os("OKAMI_PICTURES") {
        let image = image::RgbaImage::from_raw(on.width, on.height, on.pixels.clone()).unwrap();
        image.save(PathBuf::from(dir).join("csg occlusion.png")).unwrap();
    }
    let grey = on.pixels.chunks(4).filter(|p| p[0] == p[1] && p[1] == p[2]).count();
    let (white, dark) = (on.pixels.chunks(4).filter(|p| p[0] > 250).count(), on.pixels.chunks(4).filter(|p| p[0] < 200).count());
    // (All but the gizmos and icons.)
    assert!(grey > 640 * 360 * 9 / 10 && white > 100_000 && dark > 500, "{grey} grey, {white} white, {dark} dark");
    assert_eq!(off.pixels, off_again.pixels, "the picture as it was");
}
