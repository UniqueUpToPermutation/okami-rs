//! Named targets added to the renderer while it runs (`TargetMail`), each
//! drawn by the view naming it, its own scene's background, read back
//! together (`Readback::views`); a scene's own debug drawing in its view only; a disabled scene's view not drawn; a
//! target taken away no longer drawn. (A GPU adapter is needed, as for
//! the golden tests.)

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use okami_block::{Delivery, Engine, MailReceiver, MailSender, WorkstreamId};
use okami_ecs::{Disabled, Ecs, Entity, Parent, WorldTransform};
use okami_preview::{
    AssetMail, Image, Preview,
    viewport::{Viewport, add_render, render_ports},
};
use okami_visual::{
    Camera, OffscreenTarget, ParticleEmitter, RenderDelta, RenderSceneGlobals, TargetMail, TimeFrom, View,
    glam::{Mat4, Vec3, Vec4},
    runtime::{FRAME_DELTA, RenderSettings},
    wgpu,
};

struct Rendering {
    engine: Engine,
    render: WorkstreamId,
    deltas: MailSender<RenderDelta>,
    views: MailReceiver<Vec<Image>>,
    targets: MailSender<TargetMail>,
    gpu: okami_visual::Gpu,
}

impl Rendering {
    fn new() -> Self {
        Self::with(&RenderSettings::default())
    }

    fn with(settings: &RenderSettings) -> Self {
        let mut engine = Engine::new();
        let viewport = Viewport::new((64, 64)).expect("a GPU");
        let (render, _) = add_render(&mut engine, &viewport, settings).unwrap();
        let ports = render_ports(&engine, render).unwrap();
        let views = engine.listen(ports.views, Delivery::default()).unwrap();
        let targets = engine.sender(ports.targets).unwrap();
        let deltas = engine.sender_tag(FRAME_DELTA).unwrap();
        Self { engine, render, deltas, views, targets, gpu: viewport.gpu }
    }

    /// One render step with `delta`: the pictures drawn, by target.
    fn step(&mut self, delta: RenderDelta) -> Vec<Image> {
        self.deltas.send(delta);
        self.engine.workstream_mut(self.render).unwrap().step();
        self.views.drain().last().expect("the views read back")
    }

    fn add(&self, name: &str, size: u32) {
        self.add_as(name, size, false);
    }

    fn add_as(&self, name: &str, size: u32, on_demand: bool) {
        let texture = Arc::new(OffscreenTarget::new(&self.gpu, size, size, wgpu::TextureFormat::Rgba8UnormSrgb));
        self.targets.send(TargetMail::Add { name: name.into(), texture, on_demand });
    }
}

/// A scene: a root with its background, and a camera in it drawn into `target`.
fn scene(delta: &mut RenderDelta, spawn: &mut impl FnMut() -> Entity, colour: Vec4, target: &str) -> Entity {
    let (root, camera) = (spawn(), spawn());
    delta.set(root, RenderSceneGlobals { clear_color: colour, ..Default::default() });
    delta.set(camera, Parent::new(root));
    delta.set(camera, Camera::default());
    delta.set(camera, View { target: target.into(), ..View::default() });
    root
}

fn centre(image: &Image) -> [u8; 3] {
    let i = (((image.height / 2) * image.width + image.width / 2) * 4) as usize;
    [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
}

fn targets(images: &[Image]) -> Vec<&str> {
    images.iter().filter_map(|image| image.target.as_deref()).collect()
}

/// Two scenes in one frame, each with the render profile it asks for; one
/// asking for none the project has, with the project's settings.
#[test]
fn each_scene_is_drawn_with_its_own_profile() {
    let low = "[shadows]\ncascades = 1\nmap_size = 256\n[terrain]\ndetail = 0.5\n".parse().unwrap();
    let settings = okami_engine::Settings::new("[terrain]\ndetail = 3.0\n".parse().unwrap()).with_profiles([("low".to_owned(), low)].into());
    let mut r = Rendering::with(&RenderSettings::read(&settings).unwrap());
    let ecs = Ecs::new();
    let mut spawn = || ecs.world_mut().spawn();
    let mut delta = RenderDelta::default();
    for (target, profile) in [("low", Some("low")), ("none", None), ("lost", Some("lwo"))] {
        r.add(target, 16);
        let root = scene(&mut delta, &mut spawn, Vec4::ONE, target);
        let sun = spawn();
        delta.set(sun, Parent::new(root));
        delta.set(sun, okami_visual::Light::directional(Vec3::ONE, 1.0).with_shadows());
        if let Some(name) = profile {
            delta.set(sun, okami_visual::RenderProfile::new(name));
        }
    }
    r.step(delta);
    let render = r.engine.workstream(r.render).unwrap();
    let frame = render.parallel::<okami_visual::RenderParallel>().unwrap().frame;
    let frame = render.read(render.get(frame).unwrap().frame).unwrap();
    let frame = frame.as_ref().expect("a frame");
    let drawn: Vec<_> = frame.views.iter().enumerate().map(|(i, view)| {
        let cascades = frame.frustums.iter().filter(|f| f.view == i && f.cascade.is_some()).count();
        (view.target.as_str(), cascades, view.terrain.detail)
    }).collect();
    assert_eq!(drawn, [("low", 1, 0.5), ("none", 4, 3.0), ("lost", 4, 3.0)]);
}

#[test]
fn named_targets_are_drawn_by_their_views_each_its_own_scene() {
    let mut r = Rendering::new();
    r.add("red", 16);
    r.add("blue", 24);
    let ecs = Ecs::new();
    let mut spawn = || ecs.world_mut().spawn();
    let mut delta = RenderDelta::default();
    scene(&mut delta, &mut spawn, Vec4::new(1.0, 0.0, 0.0, 1.0), "red");
    let blue = scene(&mut delta, &mut spawn, Vec4::new(0.0, 0.0, 1.0, 1.0), "blue");

    let images = r.step(delta);
    assert_eq!(targets(&images), ["red", "blue"], "both views drawn, in their targets");
    let (red, blue_image) = (&images[0], &images[1]);
    assert_eq!((red.width, blue_image.width), (16, 24), "each its target's size");
    let [r0, _, b0] = centre(red);
    assert!(r0 > 150 && b0 < 50, "the red scene's background: {:?}", centre(red));
    let [r1, _, b1] = centre(blue_image);
    assert!(b1 > 150 && r1 < 50, "the blue scene's background: {:?}", centre(blue_image));

    // A pick in the blue target's picture (24 px): (20, 20) is in it; in
    // the red one's (16 px) it wouldn't be.
    let picked = r.engine.listen_tag(okami_visual::PICKED, Delivery::default()).unwrap();
    let pick = |target: &str| okami_visual::PickRequest { x: 20, y: 20, radius: 0, target: Some(target.into()) };
    r.engine.sender_tag(okami_visual::PICK).unwrap().send(pick("blue"));
    r.step(RenderDelta::default());
    let answer = picked.drain().last().expect("answered");
    assert_eq!((answer.request.target.as_deref(), answer.region.width), (Some("blue"), 1), "in the blue picture");
    r.engine.sender_tag(okami_visual::PICK).unwrap().send(pick("red"));
    r.step(RenderDelta::default());
    let answer = picked.drain().last().expect("answered");
    assert_eq!((answer.request.target.as_deref(), answer.region.width), (Some("red"), 0), "outside the red picture");

    // Debug drawing of the blue scene's own: drawn in its view only.
    let mut draw = okami_visual::DebugDraw::default();
    let green = Vec4::new(0.0, 1.0, 0.0, 1.0);
    let corners = [(-10.0, -10.0), (10.0, -10.0), (0.0, 10.0)].map(|(x, y)| okami_visual::glam::Vec3::new(x, y, -2.0));
    draw.scene(blue).on_top.triangle(corners[0], corners[1], corners[2], green);
    r.engine.sender_tag(okami_visual::DEBUG_DRAW).unwrap().send(draw);
    let images = r.step(RenderDelta::default());
    let [r0, g0, _] = centre(&images[0]);
    assert!(r0 > 150 && g0 < 50, "not in the red picture: {:?}", centre(&images[0]));
    let [_, g1, b1] = centre(&images[1]);
    assert!(g1 > 150 && b1 < 50, "in the blue picture: {:?}", centre(&images[1]));

    // Disabled: the blue scene's view isn't drawn.
    let mut delta = RenderDelta::default();
    delta.set(blue, Disabled {});
    assert_eq!(targets(&r.step(delta)), ["red"], "a disabled scene isn't drawn");

    // Taken away: nothing draws into it.
    r.targets.send(TargetMail::Remove { name: "red".into() });
    let mut delta = RenderDelta::default();
    delta.remove::<Disabled>(blue);
    assert_eq!(targets(&r.step(delta)), ["blue"], "a removed target isn't drawn; the enabled one is");
}

#[test]
fn a_target_on_demand_is_drawn_only_when_asked_for() {
    let mut r = Rendering::new();
    let previews = {
        let ports = render_ports(&r.engine, r.render).unwrap();
        r.engine.listen(ports.previews, Delivery::default()).unwrap()
    };
    r.add_as("tab:a", 16, true);
    r.add_as("preview:b", 16, true);
    let ecs = Ecs::new();
    let mut spawn = || ecs.world_mut().spawn();
    let mut delta = RenderDelta::default();
    scene(&mut delta, &mut spawn, Vec4::new(1.0, 0.0, 0.0, 1.0), "tab:a");
    scene(&mut delta, &mut spawn, Vec4::new(0.0, 0.0, 1.0, 1.0), "preview:b");
    let step = |r: &mut Rendering, delta: RenderDelta, names: &[&str]| {
        r.targets.send(TargetMail::Draw { names: names.iter().map(|n| (*n).to_owned()).collect() });
        r.deltas.send(delta);
        r.engine.workstream_mut(r.render).unwrap().step();
        let named = |mail: Vec<Vec<Image>>| mail.iter().map(|images| targets(images).join(" ")).collect::<Vec<_>>();
        (named(r.views.drain().collect()), named(previews.drain().collect()))
    };
    let none: Vec<String> = Vec::new();
    // Not asked: nothing drawn, nobody told.
    assert_eq!(step(&mut r, delta, &[]), (none.clone(), none.clone()));
    // Each asked for alone: the other's side hears nothing.
    assert_eq!(step(&mut r, RenderDelta::default(), &["tab:a"]), (vec!["tab:a".to_owned()], none.clone()));
    assert_eq!(step(&mut r, RenderDelta::default(), &["preview:b"]), (none.clone(), vec!["preview:b".to_owned()]));
    assert_eq!(step(&mut r, RenderDelta::default(), &["tab:a", "preview:b"]), (vec!["tab:a".to_owned()], vec!["preview:b".to_owned()]));
    // For one step only.
    assert_eq!(step(&mut r, RenderDelta::default(), &[]), (none.clone(), none));

    // A pick in one not asked for waits until it's drawn.
    let picked = r.engine.listen_tag(okami_visual::PICKED, Delivery::default()).unwrap();
    let pick = okami_visual::PickRequest { x: 2, y: 2, radius: 0, target: Some("tab:a".into()) };
    r.engine.sender_tag(okami_visual::PICK).unwrap().send(pick);
    step(&mut r, RenderDelta::default(), &["preview:b"]);
    assert!(picked.drain().next().is_none(), "not drawn yet");
    step(&mut r, RenderDelta::default(), &["tab:a"]);
    assert_eq!(picked.drain().count(), 1, "answered once it is");
}

/// How many pixels of `image` aren't `background`'s.
fn lit(image: &Image, background: [u8; 3]) -> usize {
    image.pixels.chunks(4).filter(|p| p[..3].iter().zip(&background).any(|(a, b)| a.abs_diff(*b) > 8)).count()
}

/// On the renderer's clock an effect plays though nobody tells the renderer
/// anything, and its picture is said to be animated; a scene of its own
/// clock's stands still. Its emitter changed (an edit puts the component
/// there anew), it goes on with the particles it had.
#[test]
fn the_renderers_clock_plays_by_itself() {
    let mut r = Rendering::new();
    let content = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../okami-visual/examples");
    let mail = AssetMail::to_uploader(&r.engine, r.render).unwrap();
    // The effect, loaded by a preview (its scene goes nowhere).
    let mut preview = Preview::new(mail, &content, "particles/smoke.particles.toml").unwrap();
    let mut unused = RenderDelta::default();
    preview.frame(0.0, &mut unused);
    let emitter = unused.changes::<ParticleEmitter>().unwrap().iter().find_map(|(_, e)| e.cloned()).expect("its emitter");

    r.add("played", 64);
    r.add("looked at", 64);
    let ecs = Ecs::new();
    let mut spawn = || ecs.world_mut().spawn();
    let mut delta = RenderDelta::default();
    let black = Vec4::new(0.0, 0.0, 0.0, 1.0);
    let place = |delta: &mut RenderDelta, entity: Entity, root: Entity| {
        delta.set(entity, Parent::new(root));
        delta.set(entity, emitter.clone());
        delta.set(entity, WorldTransform(Mat4::from_translation(Vec3::new(0.0, -0.5, -3.0))));
    };
    let played = scene(&mut delta, &mut spawn, black, "played");
    let looked_at = scene(&mut delta, &mut spawn, black, "looked at");
    delta.set(looked_at, RenderSceneGlobals { time_from: TimeFrom::Renderer, clear_color: black, ..Default::default() });
    let edited = spawn();
    place(&mut delta, spawn(), played);
    place(&mut delta, edited, looked_at);
    r.step(delta);

    let start = Instant::now();
    let mut images = Vec::new();
    while start.elapsed() < Duration::from_millis(1200) {
        std::thread::sleep(Duration::from_millis(15));
        images = r.step(RenderDelta::default());
    }
    assert_eq!(targets(&images), ["played", "looked at"]);
    assert_eq!((lit(&images[0], [0; 3]), images[0].animated), (0, false), "its time stands still");
    let playing = lit(&images[1], [0; 3]);
    assert!(playing > 20 && images[1].animated, "{playing}");

    let mut delta = RenderDelta::default();
    delta.set(edited, ParticleEmitter { rate: Some(400.0), ..emitter.clone() });
    let images = r.step(delta);
    assert!(lit(&images[1], [0; 3]) > playing / 2, "{} of {playing}", lit(&images[1], [0; 3]));
}

/// A target asked for while the renderer already waits for the delta is
/// drawn in the step that delta wakes, not the one after: nobody would hear
/// back from it until then (the editor's frames stopped for two seconds).
#[test]
fn a_target_asked_for_while_the_renderer_waits_is_drawn_in_that_step() {
    let mut r = Rendering::new();
    r.add_as("tab:a", 16, true);
    let ecs = Ecs::new();
    let mut spawn = || ecs.world_mut().spawn();
    let mut delta = RenderDelta::default();
    scene(&mut delta, &mut spawn, Vec4::new(1.0, 0.0, 0.0, 1.0), "tab:a");
    r.deltas.send(delta);
    r.engine.workstream_mut(r.render).unwrap().step(); // the first step waits for nothing
    assert_eq!(r.views.drain().count(), 0, "not asked for");

    for other_mail in [false, true] {
        if other_mail {
            // Mail there before the step began, too.
            r.add_as("tab:b", 16, true);
        }
        let (asks, deltas) = (r.targets.clone(), r.deltas.clone());
        let asking = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100)); // the step waits by now
            asks.send(TargetMail::Draw { names: vec!["tab:a".into()] });
            deltas.send(RenderDelta::default());
        });
        r.engine.workstream_mut(r.render).unwrap().step();
        asking.join().unwrap();
        let drawn: Vec<_> = r.views.drain().collect();
        assert_eq!(drawn.iter().map(|images| targets(images)).collect::<Vec<_>>(), [["tab:a"]], "other mail: {other_mail}");
    }
}
