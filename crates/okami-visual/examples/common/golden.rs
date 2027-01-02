//! Headless golden-image test (compiled only in test builds).
//!
//! Renders an example offscreen at a fixed simulation time and compares the
//! result with `examples/golden/<example>.png`. On mismatch it writes
//! `<example>.actual.png` and `<example>.diff.png` next to the golden and
//! fails, pointing at `cargo xtask golden` to review and accept.

use std::{path::PathBuf, sync::Arc};

use okami_block::{Delivery, MailReceiver, MailSender};
use okami_visual::{DEPTH, DEPTH_READ, DepthRead, DepthRequest, Gpu, IdRegion, OffscreenTarget, PICK, PICKED, PickRequest, Picked, RenderParallel, Target, Visible, terrain::{SCULPTED, Sculpted}};
use image::{Rgba, RgbaImage};

use super::{Example, GOLDEN_FPS, Simulation};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;

/// A pixel counts as different if any channel differs by more than this.
/// Absorbs rounding differences between GPUs and drivers.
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

/// Render `E` headless and compare it with its golden image.
pub fn assert_golden<E: Example>() {
    // The example binary's crate name, e.g. "mesh_pass".
    assert_golden_image(env!("CARGO_CRATE_NAME"), &Headless::<E>::new().image());
}

/// `E` drawn offscreen at `E::GOLDEN_TIME`, as the window would show it,
/// to look at or pick in.
pub struct Headless<E: Example> {
    gpu: Gpu,
    offscreen: Arc<OffscreenTarget>,
    /// Another target of the renderer's, by name (`with_target`).
    named: Option<Arc<OffscreenTarget>>,
    sim: Simulation<E>,
    pick: MailSender<PickRequest>,
    picked: MailReceiver<Picked>,
    /// None: no terrain among its kinds.
    sculpted: Option<MailReceiver<Sculpted>>,
    frame: u64,
    depth: MailSender<DepthRequest>,
    depth_read: MailReceiver<DepthRead>,
}

impl<E: Example> Headless<E> {
    pub fn new() -> Self {
        Self::made(None)
    }

    /// Also drawn into a target named `name`, by a camera whose `View` says so.
    pub fn with_target(name: &str) -> Self {
        Self::made(Some(name))
    }

    fn made(name: Option<&str>) -> Self {
        let gpu = Gpu::new_blocking(Gpu::create_instance(), None)
            .expect("golden-image tests need a GPU adapter, and none was found");
        let format = E::TARGET_FORMAT;
        let offscreen = Arc::new(OffscreenTarget::new(&gpu, WIDTH, HEIGHT, format));
        let mut target = Target::offscreen(gpu.clone(), offscreen.clone());
        let named = name.map(|_| Arc::new(OffscreenTarget::new(&gpu, WIDTH, HEIGHT, format)));
        if let (Some(name), Some(named)) = (name, &named) {
            target = target.with_named(name, named.clone());
        }
        let mut sim = Simulation::<E>::new(target);
        let pick = sim.engine.sender_tag(PICK).expect("the render workstream has an id pass");
        let picked = sim.engine.listen_tag(PICKED, Delivery::Queue(16)).expect("the id pass answers");
        let sculpted = sim.engine.listen_tag(SCULPTED, Delivery::Queue(16)).ok();
        let depth = sim.engine.sender_tag(DEPTH).expect("it's asked for depths too");
        let depth_read = sim.engine.listen_tag(DEPTH_READ, Delivery::Queue(16)).expect("and answers");

        // Frames at a steady rate, as a window would see them, up to
        // GOLDEN_TIME, each frame's delta mailed in turn; then one frame
        // drawn, with all of them applied (or each, `GOLDEN_DRAWS_ALL`). Multiplying (rather than summing
        // frame lengths) keeps time exact.
        let frames = (E::GOLDEN_TIME * GOLDEN_FPS).round() as u64;
        for frame in 0..=frames {
            sim.step(frame as f64 / GOLDEN_FPS);
            if E::GOLDEN_DRAWS_ALL && frame < frames {
                sim.draw();
            }
        }
        sim.draw();
        Self { gpu, offscreen, named, sim, pick, picked, sculpted, frame: frames, depth, depth_read }
    }

    /// One more frame, after `change` to the example: what strokes on the
    /// ground came to in it.
    pub fn next_frame(&mut self, change: impl FnOnce(&mut E)) -> Vec<Sculpted> {
        change(&mut self.sim.example);
        self.frame += 1;
        self.sim.step(self.frame as f64 / GOLDEN_FPS);
        self.sim.draw();
        std::iter::from_fn(|| self.sculpted.as_ref()?.try_recv()).collect()
    }

    /// The example, to know its entities.
    pub fn example(&self) -> &E {
        &self.sim.example
    }

    /// The picture.
    pub fn image(&self) -> RgbaImage {
        self.read(&self.offscreen)
    }

    /// The picture in the other target (`with_target`).
    pub fn named_image(&self) -> RgbaImage {
        self.read(self.named.as_ref().expect("made with a target"))
    }

    fn read(&self, target: &OffscreenTarget) -> RgbaImage {
        let pixels = target.read_pixels(&self.gpu).expect("failed to read back the rendered image");
        RgbaImage::from_raw(WIDTH, HEIGHT, pixels).expect("pixel buffer has the wrong size")
    }

    /// What each view saw in the last frame drawn (the `Visibility` block's
    /// output).
    pub fn visible(&self) -> Visible {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let visibility = render.get(parallel.visibility).expect("its visibility block");
        render.read(visibility.visible).expect("its output").clone()
    }

    /// How many static mesh instances a pass drawing `view` drew in the last
    /// frame (the mesh prep's list).
    pub fn mesh_instances(&self, view: usize) -> u32 {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let meshes = render.get(parallel.meshes.expect("a mesh kind")).expect("its mesh renderer");
        let prep = render.get(meshes.prep).expect("its prep");
        render.read(prep.list).expect("its output").instances(view)
    }

    /// How many triangles of static meshes a pass drawing `view` drew.
    pub fn mesh_triangles(&self, view: usize) -> u64 {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let meshes = render.get(parallel.meshes.expect("a mesh kind")).expect("its mesh renderer");
        let prep = render.get(meshes.prep).expect("its prep");
        render.read(prep.list).expect("its output").triangles(view)
    }

    /// How many patches of terrain the camera's passes drew in the last frame.
    pub fn terrain_patches(&self) -> u32 {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let terrain = render.get(parallel.terrain.expect("a terrain kind")).expect("its terrain renderer");
        let prep = render.get(terrain.prep).expect("its prep");
        render.read(prep.list).expect("its output").instances(0)
    }

    /// How many sections of ground were sent to the GPU in the last frame.
    pub fn sections_sent(&self) -> usize {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let terrain = render.get(parallel.terrain.expect("a terrain kind")).expect("its terrain renderer");
        let brush = render.get(terrain.brush).expect("its brush");
        render.read(brush.grounds).expect("its output").sections_sent
    }

    /// And of paint.
    pub fn painted_sent(&self) -> usize {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let terrain = render.get(parallel.terrain.expect("a terrain kind")).expect("its terrain renderer");
        let brush = render.get(terrain.brush).expect("its brush");
        render.read(brush.grounds).expect("its output").painted_sent
    }

    /// How many sections of plants were sent to the GPU in the last frame.
    pub fn plants_sent(&self) -> usize {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let terrain = render.get(parallel.terrain.expect("a terrain kind")).expect("its terrain renderer");
        let cover = render.get(terrain.cover).expect("its cover");
        *render.read(cover.sent).expect("its output")
    }

    /// Was ambient occlusion worked out in the last frame, for any view?
    pub fn occluded(&self) -> bool {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let occlusion = render.get(parallel.occlusion).expect("its occlusion pass");
        *render.read(occlusion.drawn).expect("its output")
    }

    /// How many sprites the camera's passes drew in the last frame.
    pub fn sprite_instances(&self) -> u32 {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let sprites = render.get(parallel.sprites.expect("a sprite kind")).expect("its sprite renderer");
        let prep = render.get(sprites.prep).expect("its prep");
        render.read(prep.list).expect("its output").instances(0)
    }

    /// How many glyphs the camera's passes drew in the last frame.
    pub fn glyph_instances(&self) -> u32 {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let texts = render.get(parallel.texts.expect("a text kind")).expect("its text renderer");
        let prep = render.get(texts.prep).expect("its prep");
        render.read(prep.list).expect("its output").instances(0)
    }

    /// How many entities have a box in the bounds tree.
    pub fn bounds_len(&self) -> usize {
        let render = self.sim.engine.workstream(self.sim.render).expect("the render workstream");
        let parallel = render.parallel::<RenderParallel>().expect("a render workstream");
        let bounds = render.get(parallel.bounds).expect("its bounds block");
        render.read(bounds.bounds).expect("its output").len()
    }

    /// Ask the id pass about a pixel: one more frame drawn (the scene
    /// unchanged: an empty delta, since the render workstream steps only
    /// when one arrives), answered in it.
    pub fn pick(&mut self, x: u32, y: u32, radius: u32) -> Picked {
        self.pick.send(PickRequest::at(x, y, radius));
        self.sim.frames.send(okami_visual::RenderDelta::default());
        self.sim.draw();
        self.picked.try_recv().expect("the id pass answers in the step that drew it")
    }

    /// Ask where the surface at a pixel is, as [`pick`](Self::pick) asks what it is.
    pub fn depth(&mut self, x: u32, y: u32, radius: u32) -> DepthRead {
        self.depth.send(DepthRequest::at(x, y, radius));
        self.sim.frames.send(okami_visual::RenderDelta::default());
        self.sim.draw();
        self.depth_read.try_recv().expect("the id pass answers in the step that drew it")
    }

    /// The whole ID image, each entity in a colour of its own (black:
    /// nothing). Entities are numbered by where they first appear, reading
    /// the image from the top left: their IDs come from a process-wide
    /// allocator, so they depend on what else the test binary spawned.
    pub fn ids_image(&mut self) -> RgbaImage {
        let picked = self.pick(WIDTH / 2, HEIGHT / 2, WIDTH.max(HEIGHT));
        let region: &IdRegion = &picked.region;
        assert_eq!((region.width, region.height), (WIDTH, HEIGHT), "the whole frame");
        let mut order = std::collections::HashMap::new();
        RgbaImage::from_fn(WIDTH, HEIGHT, |x, y| match region.at(x, y) {
            0 => id_colour(0),
            id => {
                let next = order.len() as u32 + 1;
                id_colour(*order.entry(id).or_insert(next))
            }
        })
    }
}

/// A colour of its own for each ID, far from its neighbours' (0: black).
fn id_colour(id: u32) -> Rgba<u8> {
    if id == 0 {
        return Rgba([0, 0, 0, 255]);
    }
    // The golden ratio around the hue circle: consecutive IDs far apart.
    let hue = (id as f32 * 0.618_034).fract() * 6.0;
    let x = 1.0 - (hue % 2.0 - 1.0).abs();
    let (r, g, b) = match hue as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    let channel = |c: f32| (55.0 + 200.0 * c) as u8;
    Rgba([channel(r), channel(g), channel(b), 255])
}

/// Compare `actual` with `examples/golden/<name>.png`.
pub fn assert_golden_image(name: &str, actual: &RgbaImage) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/golden");
    let golden_path = dir.join(format!("{name}.png"));
    let actual_path = dir.join(format!("{name}.actual.png"));
    let diff_path = dir.join(format!("{name}.diff.png"));

    // Results of a previous failed run are stale now.
    let _ = std::fs::remove_file(&actual_path);
    let _ = std::fs::remove_file(&diff_path);

    let review = "Review and accept with:  cargo xtask golden";

    if !golden_path.exists() {
        std::fs::create_dir_all(&dir).expect("failed to create examples/golden");
        actual.save(&actual_path).expect("failed to save actual image");
        panic!(
            "no golden image for `{name}` yet.\n  rendered: {}\n  {review}",
            actual_path.display()
        );
    }

    let golden = image::open(&golden_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", golden_path.display()))
        .to_rgba8();

    if golden.dimensions() != actual.dimensions() {
        actual.save(&actual_path).expect("failed to save actual image");
        panic!(
            "`{name}` is {:?}, golden image is {:?}.\n  rendered: {}\n  {review}",
            actual.dimensions(),
            golden.dimensions(),
            actual_path.display()
        );
    }

    let (channel_tolerance, max_fraction) = tolerance();
    let comparison = compare(&golden, actual, channel_tolerance);
    let total = u64::from(WIDTH) * u64::from(HEIGHT);
    let fraction = comparison.different_pixels as f64 / total as f64;
    if fraction > max_fraction {
        actual.save(&actual_path).expect("failed to save actual image");
        comparison.diff.save(&diff_path).expect("failed to save diff image");
        panic!(
            "`{name}` differs from its golden image: {} of {total} pixels ({:.3}%) differ, \
             max channel difference {} (allowed: {:.3}% of pixels beyond ±{channel_tolerance}).\n  \
             rendered: {}\n  diff:     {}\n  {review}",
            comparison.different_pixels,
            fraction * 100.0,
            comparison.max_channel_difference,
            max_fraction * 100.0,
            actual_path.display(),
            diff_path.display()
        );
    }
}

struct Comparison {
    different_pixels: u64,
    max_channel_difference: u8,
    /// Differing pixels in red over a dimmed greyscale of the golden image.
    diff: RgbaImage,
}

fn compare(golden: &RgbaImage, actual: &RgbaImage, channel_tolerance: u8) -> Comparison {
    let mut different_pixels = 0;
    let mut max_channel_difference = 0;
    let mut diff = RgbaImage::new(golden.width(), golden.height());

    for ((g, a), d) in golden.pixels().zip(actual.pixels()).zip(diff.pixels_mut()) {
        let channel_difference = g.0.iter().zip(a.0).map(|(x, y)| x.abs_diff(y)).max().unwrap_or(0);
        max_channel_difference = max_channel_difference.max(channel_difference);

        *d = if channel_difference > channel_tolerance {
            different_pixels += 1;
            Rgba([255, 0, 0, 255])
        } else {
            let luma = (u16::from(g[0]) * 3 + u16::from(g[1]) * 6 + u16::from(g[2])) / 10;
            let dim = (luma / 3) as u8;
            Rgba([dim, dim, dim, 255])
        };
    }

    Comparison { different_pixels, max_channel_difference, diff }
}
