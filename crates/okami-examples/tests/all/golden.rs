//! Golden-image tests: a project rendered headless (`okami_examples::headless`)
//! and compared with `examples/golden/<name>.png`. On a mismatch it writes
//! `<name>.actual.png` and `<name>.diff.png` beside it and fails, pointing
//! at `cargo xtask golden` to review and accept.
//!
//! A test per project, one at a time ([`alone`](crate::alone)).

use std::path::PathBuf;

use okami_examples::{GameFn, headless};
use image::{Rgba, RgbaImage};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;
/// The scene's time when the image is taken, as the okami-visual examples'.
const TIME: f64 = 1.0;

/// A pixel counts as different if any channel differs by more than this.
const CHANNEL_TOLERANCE: u8 = 3;
/// The test fails if more than this fraction of pixels differ.
const MAX_DIFFERENT_FRACTION: f64 = 0.001;

/// On CI (`OKAMI_CI` set: GitHub's runners have no GPU) the images come
/// from a software renderer (Mesa's lavapipe, Windows' WARP), whose
/// sampling, filtering and anti-aliasing differ from a GPU's by more than
/// GPUs differ from each other: a looser check there, which still catches
/// what's missing, moved or the wrong colour.
const CI_CHANNEL_TOLERANCE: u8 = 16;
const CI_MAX_DIFFERENT_FRACTION: f64 = 0.02;

/// The channel tolerance and the fraction of pixels allowed beyond it:
/// strict, or on CI looser.
fn tolerance() -> (u8, f64) {
    if std::env::var_os("OKAMI_CI").is_some() {
        (CI_CHANNEL_TOLERANCE, CI_MAX_DIFFERENT_FRACTION)
    } else {
        (CHANNEL_TOLERANCE, MAX_DIFFERENT_FRACTION)
    }
}

fn assert_golden(name: &str, game: GameFn) {
    let _alone = crate::alone();
    // What went wrong loading (content's errors): seen with --nocapture.
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).is_test(true).try_init();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/golden");
    let golden_path = dir.join(format!("{name}.png"));
    let actual_path = dir.join(format!("{name}.actual.png"));
    let diff_path = dir.join(format!("{name}.diff.png"));
    let _ = std::fs::remove_file(&actual_path);
    let _ = std::fs::remove_file(&diff_path);

    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join(name);
    let image = headless::render(name, game, TIME, (WIDTH, HEIGHT), &out).unwrap_or_else(|err| panic!("{name}: {err}"));
    let actual = RgbaImage::from_raw(image.width, image.height, image.pixels).expect("pixel buffer has the wrong size");
    let review = "Review and accept with:  cargo xtask golden";

    if !golden_path.exists() {
        std::fs::create_dir_all(&dir).unwrap();
        actual.save(&actual_path).unwrap();
        panic!("no golden image for `{name}` yet.\n  rendered: {}\n  {review}", actual_path.display());
    }
    let golden = image::open(&golden_path).unwrap().to_rgba8();
    if golden.dimensions() != actual.dimensions() {
        actual.save(&actual_path).unwrap();
        panic!("`{name}` is {:?}, its golden image {:?}.\n  {review}", actual.dimensions(), golden.dimensions());
    }

    let (channel_tolerance, max_fraction) = tolerance();
    let mut different = 0u64;
    let mut max_difference = 0u8;
    let mut diff = RgbaImage::new(WIDTH, HEIGHT);
    for ((g, a), d) in golden.pixels().zip(actual.pixels()).zip(diff.pixels_mut()) {
        let difference = g.0.iter().zip(a.0).map(|(x, y)| x.abs_diff(y)).max().unwrap_or(0);
        max_difference = max_difference.max(difference);
        *d = if difference > channel_tolerance {
            different += 1;
            Rgba([255, 0, 0, 255])
        } else {
            let luma = (u16::from(g[0]) * 3 + u16::from(g[1]) * 6 + u16::from(g[2])) / 10;
            let dim = (luma / 3) as u8;
            Rgba([dim, dim, dim, 255])
        };
    }
    let total = u64::from(WIDTH) * u64::from(HEIGHT);
    let fraction = different as f64 / total as f64;
    if fraction > max_fraction {
        actual.save(&actual_path).unwrap();
        diff.save(&diff_path).unwrap();
        panic!(
            "`{name}` differs from its golden image: {different} of {total} pixels ({:.3}%), max channel \
             difference {max_difference}.\n  rendered: {}\n  diff:     {}\n  {review}",
            fraction * 100.0,
            actual_path.display(),
            diff_path.display()
        );
    }
}

/// The model isn't in the repository: without it (`cargo xtask models`
/// not run) there's nothing to compare, and the test says so.
#[test]
fn chess() {
    let model = okami_examples::project_dir("chess").join("content/models/ABeautifulGame.glb");
    if !model.exists() {
        eprintln!("chess: skipped, {} isn't downloaded (cargo xtask models)", model.display());
        return;
    }
    assert_golden("chess", okami_examples::chess::game);
}

#[test]
fn csg() {
    assert_golden("csg", okami_examples::csg::game);
}

#[test]
fn doorway() {
    assert_golden("doorway", okami_examples::doorway::game);
}

#[test]
fn fence() {
    assert_golden("fence", okami_examples::fence::game);
}

#[test]
fn cutscene() {
    assert_golden("cutscene", okami_examples::cutscene::game);
}

#[test]
fn third_person() {
    assert_golden("third_person", okami_examples::third_person::game);
}

#[test]
fn first_person() {
    assert_golden("first_person", okami_examples::first_person::game);
}

#[test]
fn terrain() {
    assert_golden("terrain", okami_examples::terrain::game);
}

#[test]
fn post() {
    assert_golden("post", okami_examples::post::game);
}

#[test]
fn garden() {
    assert_golden("garden", okami_examples::garden::game);
}

#[test]
fn lights() {
    assert_golden("lights", okami_examples::lights::game);
}

#[test]
fn locomotion() {
    assert_golden("locomotion", okami_examples::locomotion::game);
}

#[test]
fn mannequin() {
    assert_golden("mannequin", okami_examples::mannequin::game);
}

#[test]
fn notes() {
    assert_golden("notes", okami_examples::notes::game);
}

#[test]
fn signals() {
    assert_golden("signals", okami_examples::signals::game);
}

#[test]
fn sky() {
    assert_golden("sky", okami_examples::sky::game);
}

#[test]
fn sounds() {
    assert_golden("sounds", okami_examples::sounds::game);
}

#[test]
fn sprites() {
    assert_golden("sprites", okami_examples::sprites::game);
}

#[test]
fn static_mesh() {
    assert_golden("static_mesh", okami_examples::static_mesh::game);
}

#[test]
fn tentacles() {
    assert_golden("tentacles", okami_examples::tentacles::game);
}

#[test]
fn text() {
    assert_golden("text", okami_examples::text::game);
}

#[test]
fn wood() {
    assert_golden("wood", okami_examples::wood::game);
}
