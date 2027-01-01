//! The sim workstream: deltas circulate between it and the renderer.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use okami_block::{Block, Delivery, Engine, In, Interrupter, Io, MailReceiver, Out, Ports, Repeat, Workstream};
use okami_ecs::{Entity, Jump, Query, Shown, Store, WorldTransform};
use okami_sim::{GameBlock, SIM_STEP, SimParallel, SimRoot, SimSettings, SimStep, TIMING, TickClock, Timing};
use okami_visual::{
    MaterialValues, RenderDelta, RenderSceneGlobals, Transform,
    okami_asset::{ContentPort, Material, Mesh, Registry, Shader, ShaderData, ShaderKind, mesh::MeshData},
    runtime::{AwaitDeltas, DRAWN},
    static_mesh::MeshDraw,
};

/// A workstream stepped on its own thread until interrupted, as the
/// runtime's threads do.
struct Running {
    stop: Interrupter,
    thread: thread::JoinHandle<()>,
}

impl Running {
    fn start(mut ws: Workstream) -> Self {
        let stop = ws.interrupter();
        let stopping = stop.clone();
        let thread = thread::spawn(move || {
            while !stopping.is_interrupted() {
                ws.step();
                if !ws.should_loop() {
                    break;
                }
            }
        });
        Self { stop, thread }
    }

    /// Interrupt and join: fails the test if the thread doesn't stop.
    fn stop(self) {
        self.stop.interrupt();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.thread.is_finished() {
            assert!(Instant::now() < deadline, "the workstream didn't stop when interrupted");
            thread::sleep(Duration::from_millis(1));
        }
        self.thread.join().unwrap();
    }
}

fn settings(deltas: usize) -> SimSettings {
    SimSettings { deltas, clear_color: [0.25, 0.5, 0.75], ..SimSettings::default() }
}

/// The scene's time in `delta` (`None`: it didn't change).
fn time(delta: &RenderDelta) -> Option<f64> {
    delta.changes::<RenderSceneGlobals>()?.iter().last().and_then(|(_, g)| Some(g?.time))
}

/// Wait (up to a second) until `receiver` has `count` deltas in total, and no more.
fn receive(receiver: &MailReceiver<RenderDelta>, got: &mut Vec<RenderDelta>, count: usize) {
    receive_at_least(receiver, got, count);
    assert_eq!(got.len(), count, "deltas published");
}

/// As [`receive`], of a sim that ticks by the clock: it waits for nobody, so there are more
/// than `count` if this thread was held up.
fn receive_at_least(receiver: &MailReceiver<RenderDelta>, got: &mut Vec<RenderDelta>, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while got.len() < count && Instant::now() < deadline {
        got.extend(receiver.drain());
        thread::sleep(Duration::from_millis(1));
    }
    assert!(got.len() >= count, "deltas published: {} of {count}", got.len());
}

/// Wait a moment, then check that nothing more came.
fn nothing_more(receiver: &MailReceiver<RenderDelta>) {
    thread::sleep(Duration::from_millis(100));
    assert_eq!(receiver.drain().count(), 0, "the sim should be waiting for a delta");
}

/// The sim workstream, its world holding a scene's root made by hand (an
/// entity with globals and material values; the clock gives it the
/// settings' clear colour and its time).
fn with_scene(settings: &SimSettings) -> Workstream {
    let ecs = okami_ecs::Ecs::new();
    {
        let mut world = ecs.world_mut();
        let root = world.spawn();
        world.insert(root, RenderSceneGlobals::default());
        world.insert(root, MaterialValues::default());
    }
    okami_sim::workstream_with(settings, &ecs).unwrap()
}

/// The sim in an engine, with the test standing in for the renderer: it
/// receives the deltas (`FRAME_DELTA`) and hands them back (`DRAWN`).
fn sim(settings: &SimSettings) -> (Running, MailReceiver<RenderDelta>, okami_block::MailSender<RenderDelta>) {
    let mut engine = Engine::new();
    let id = engine.add("sim", with_scene(settings));
    let end = engine.root::<SimRoot>(id).unwrap().end;
    let out = engine.get(end).unwrap().render_delta;
    let deltas = engine.listen(out, Delivery::Queue(16)).unwrap();
    let drawn = engine.sender_tag(DRAWN).unwrap();
    (Running::start(engine.take(id).unwrap()), deltas, drawn)
}

#[test]
fn the_first_steps_go_at_once_then_the_sim_waits_for_a_delta() {
    let (running, deltas, drawn) = sim(&settings(3));
    let mut got = Vec::new();
    receive(&deltas, &mut got, 3);
    nothing_more(&deltas);
    // Only what changed: the whole scene first (its globals, with the
    // clear colour, and its material values), then the time every step.
    let globals = got[0].changes::<RenderSceneGlobals>().unwrap().iter().next().unwrap().1.cloned().unwrap();
    assert_eq!(globals.clear_color.to_array(), [0.25, 0.5, 0.75, 1.0]);
    assert_eq!(got[0].changes::<MaterialValues>().unwrap().len(), 1);
    assert_eq!(time(&got[0]), Some(0.0), "the first step has no time before it");
    for delta in &got[1..] {
        assert_eq!(delta.changes::<RenderSceneGlobals>().unwrap().len(), 1, "the time changed");
        assert!(delta.changes::<MaterialValues>().unwrap().is_empty(), "nothing else did");
    }

    drawn.send(got.remove(0));
    receive(&deltas, &mut got, 3);
    nothing_more(&deltas);
    running.stop();
}

#[test]
fn drawn_deltas_are_emptied_and_reused() {
    let (running, deltas, drawn) = sim(&settings(2));
    let mut got = Vec::new();
    receive(&deltas, &mut got, 2);

    let mut delta = got.remove(0);
    // A mark: its memory comes back.
    let registry = Registry::new();
    let shader = registry.insert(
        &ContentPort::made_in_code(|_| {}),
        "gen:shader",
        Shader { kind: ShaderKind::Mesh },
        ShaderData { source: String::new() },
    );
    let mesh = Mesh::insert(&registry, &ContentPort::made_in_code(|_| {}), "gen:cube", MeshData::cube(1.0));
    let material = Material::new(shader).insert(&registry, &ContentPort::made_in_code(|_| {}), "gen:material");
    let draw = MeshDraw::new(mesh, material);
    let fake: Entity = okami_ecs::World::new().spawn();
    for _ in 0..1000 {
        delta.set(fake, draw.clone());
    }
    drawn.send(delta);
    // Database store fills a returned delta in the step after it comes back.
    receive(&deltas, &mut got, 2);
    drawn.send(got.remove(0));
    receive(&deltas, &mut got, 2);
    let reused = &got[1];
    let meshes = reused.changes::<MeshDraw>().unwrap();
    assert!(meshes.capacity() >= 1000, "the same delta, memory kept");
    assert!(meshes.is_empty(), "refilled with the sim's changes only");
    assert!(time(reused).unwrap() < 1.0);
    running.stop();
}

#[test]
fn a_step_is_at_most_max_dt() {
    let settings = SimSettings { max_dt: 0.001, ..settings(2) };
    let (running, deltas, drawn) = sim(&settings);
    let mut got = Vec::new();
    receive(&deltas, &mut got, 2);
    thread::sleep(Duration::from_millis(50));
    drawn.send(got.remove(0));
    receive(&deltas, &mut got, 2);
    // Three steps: the first has no dt, the others at most 1 ms each,
    // though the last waited 50 ms.
    let t = time(&got[1]).unwrap();
    assert!(t > 0.0 && t <= 0.002 + 1e-6, "time {t}");
    running.stop();
}

#[test]
fn shutting_down_wakes_a_waiting_sim() {
    let (running, deltas, _drawn) = sim(&settings(2));
    receive(&deltas, &mut Vec::new(), 2);
    nothing_more(&deltas);
    running.stop();
    assert_eq!(deltas.drain().count(), 0, "nothing published while shutting down");
}

// ---- with a renderer ----------------------------------------------------------------

/// A stand-in for the render workstream's Parallel: records the scene's time
/// each frame (after database load applied every delta the real Begin joined).
#[derive(Ports)]
struct Draw {
    #[input]
    globals: In<Query<(RenderSceneGlobals,)>>,
    times: Arc<Mutex<Vec<f64>>>,
    frames: Arc<AtomicU64>,
}

#[okami_block::block]
impl Block for Draw {
    fn process(&mut self, io: &Io) {
        if let Some((_, (globals,))) = io.read(self.globals).view().iter().next() {
            self.times.lock().unwrap().push(globals.time);
        }
        self.frames.fetch_add(1, SeqCst);
        thread::sleep(Duration::from_millis(2)); // "vsync"
    }
}

#[test]
fn sim_and_renderer_step_each_other() {
    let times = Arc::new(Mutex::new(Vec::new()));
    let frames = Arc::new(AtomicU64::new(0));
    let scene = okami_ecs::Ecs::new();
    let mut engine = Engine::new();
    let sim = engine.add("sim", with_scene(&settings(2)));
    let draw = Draw { globals: In::default(), times: times.clone(), frames: frames.clone() };
    let root = okami_ecs::phased(&scene, AwaitDeltas::default(), draw, Repeat::default());
    let render = engine.add("render", Workstream::build(root).unwrap());
    // No content here, no window, no VS Code and a stand-in renderer: only the clicks' mouse, the behaviours' keys and text, the
    // visualizers VS Code turns on, the scene uploader's mail from content, the CSG objects' meshes and default material
    // to content and the debug drawing to the renderer go unmatched.
    let unresolved = engine.unresolved_tags();
    let expected = |path: &str| {
        path.starts_with("sim/simulate/main/scene uploader/")
            || path.starts_with("sim/simulate/main/clicks/")
            || path.starts_with("sim/simulate/main/csg/")
            // Whose brushes' things to hide: only the scene editor says.
            || path.starts_with("sim/simulate/main/mesh brushes/")
            || path == "sim/simulate/main/run behaviours/keys"
            || path == "sim/simulate/main/run behaviours/text"
            || path == "sim/simulate/main/draw visualizers/chosen"
            // No audio module.
            || path.starts_with("sim/simulate/main/play sounds/")
            || path == "sim/simulate/main/collect debug drawing/mail"
    };
    assert!(unresolved.iter().all(|u| expected(&u.path)), "{unresolved:?}");
    let parallel = engine.parallel::<SimParallel>(sim).unwrap();
    assert!(engine.get(parallel.scene_clock).is_ok() && engine.get(parallel.scene_uploader).is_ok());

    let render = Running::start(engine.take(render).unwrap());
    let sim = Running::start(engine.take(sim).unwrap());
    // Only for a sim and a renderer that wait for each other for ever: how fast they go isn't what's
    // tested, and a busy Windows runner drew 13 frames in 2 s.
    let deadline = Instant::now() + Duration::from_secs(10);
    while frames.load(SeqCst) < 20 {
        assert!(Instant::now() < deadline, "only {} frames", frames.load(SeqCst));
        thread::sleep(Duration::from_millis(1));
    }
    // The frames until now: once stopped, a renderer waiting for a delta goes on without one, and draws its last scene again.
    let times = times.lock().unwrap().clone();
    sim.stop();
    render.stop();

    // Every frame drew a newer scene than the one before, and the clear
    // colour, sent once, stayed.
    assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
    let world = scene.world();
    let globals = world.storage::<RenderSceneGlobals>().unwrap().iter().next().unwrap().1;
    assert_eq!(globals.clear_color.x, 0.25);
    assert!(world.storage::<Transform>().is_none(), "nothing else in the scene yet");
}

/// Counts the steps begun while a frame was drawn, once both are going.
#[derive(Ports)]
struct Overlaps {
    drawing: Arc<AtomicU64>,
    count: Arc<AtomicU64>,
}

#[okami_block::block]
impl Block for Overlaps {
    fn process(&mut self, _io: &Io) {
        // Odd: within a frame. (The first two may be: the first waits for no step.)
        let frame = self.drawing.load(SeqCst);
        if frame > 4 && frame % 2 == 1 {
            self.count.fetch_add(1, SeqCst);
        }
    }
}

/// A frame that takes a while; `frames` is odd in the meantime.
#[derive(Ports)]
struct SlowFrame {
    frames: Arc<AtomicU64>,
}

#[okami_block::block]
impl Block for SlowFrame {
    fn process(&mut self, _io: &Io) {
        self.frames.fetch_add(1, SeqCst);
        thread::sleep(Duration::from_millis(5));
        self.frames.fetch_add(1, SeqCst);
    }
}

/// With one delta a step begins once the renderer is at the next frame, so it has the
/// newest input; with two it's done while the frame before is drawn.
#[test]
fn with_one_delta_a_step_waits_for_its_frame() {
    let overlaps = |deltas: usize| {
        let (frames, count) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let mut engine = Engine::new();
        let game = Overlaps { drawing: frames.clone(), count: count.clone() };
        let parallel = SimParallel::default().with_game([GameBlock::new("overlaps", game)]);
        let sim = engine.add("sim", okami_sim::workstream_with_parallel(&settings(deltas), &okami_ecs::Ecs::new(), parallel).unwrap());
        let draw = SlowFrame { frames: frames.clone() };
        let root = okami_ecs::phased(&okami_ecs::Ecs::new(), AwaitDeltas::default(), draw, Repeat::default());
        let render = engine.add("render", Workstream::build(root).unwrap());
        let render = Running::start(engine.take(render).unwrap());
        let sim = Running::start(engine.take(sim).unwrap());
        let deadline = Instant::now() + Duration::from_secs(5);
        while frames.load(SeqCst) < 40 {
            assert!(Instant::now() < deadline, "{deltas} deltas: only {} frames", frames.load(SeqCst) / 2);
            thread::sleep(Duration::from_millis(1));
        }
        // Before stopping: a renderer waiting for a delta then goes on without.
        let count = count.load(SeqCst);
        sim.stop();
        render.stop();
        count
    };
    assert_eq!(overlaps(1), 0);
    assert!(overlaps(2) > 0);
}

// ---- with a fixed tick (docs/design/multiplayer.md §1) ------------------------------

fn ticking(rate: f64) -> SimSettings {
    SimSettings { timing: Timing::Fixed { rate: Some(rate) }, ..settings(2) }
}

#[test]
fn ticks_are_a_period_apart_and_a_long_stall_is_given_up() {
    let ms = Duration::from_millis;
    let (start, period, most) = (okami_core::Instant::now(), ms(20), ms(100));
    let mut clock = TickClock::default();
    assert_eq!(clock.take(start, period, most), start, "the first, at once");
    assert_eq!(clock.wait(start + ms(5)), ms(15));
    // Late by a little: due when it was, so the next isn't late too.
    assert_eq!(clock.take(start + ms(23), period, most), start + ms(20));
    assert_eq!(clock.wait(start + ms(23)), ms(17));
    // Three due.
    let now = start + ms(85);
    let due: Vec<_> = std::iter::from_fn(|| clock.wait(now).is_zero().then(|| clock.take(now, period, most))).collect();
    assert_eq!(due, [start + ms(40), start + ms(60), start + ms(80)]);
    // Behind by more than allowed: from now on.
    let now = start + ms(1000);
    assert_eq!(clock.take(now, period, most), now);
    assert_eq!(clock.wait(now), period);
}

/// The clock paces it, not the renderer: no delta ever comes back.
#[test]
fn a_ticking_sim_waits_for_nobody() {
    let (running, deltas, _drawn) = sim(&ticking(100.0));
    let began = Instant::now();
    let mut got = Vec::new();
    receive_at_least(&deltas, &mut got, 12);
    let took = began.elapsed();
    running.stop();
    assert!(took > Duration::from_millis(80), "12 ticks at 100 a second in {took:?}");
    // Numbered, and each exactly as long, however long it took.
    for (i, delta) in got.iter().enumerate() {
        assert_eq!(delta.frame(), Some(i as u64));
        assert!((time(delta).unwrap() - i as f64 * 0.01).abs() < 1e-6);
    }
}

/// Alone it waits for the renderer; on a server it doesn't; alone again, it
/// does again, with no more deltas on their way than before.
#[test]
fn the_timing_changes_while_it_runs() {
    let mut engine = Engine::new();
    let id = engine.add("sim", with_scene(&SimSettings { server_tick_rate: 100.0, ..settings(2) }));
    let end = engine.root::<SimRoot>(id).unwrap().end;
    let out = engine.get(end).unwrap().render_delta;
    let deltas = engine.listen(out, Delivery::Queue(64)).unwrap();
    let (drawn, timing) = (engine.sender_tag(DRAWN).unwrap(), engine.sender_tag(TIMING).unwrap());
    let running = Running::start(engine.take(id).unwrap());
    let mut got = Vec::new();
    receive(&deltas, &mut got, 2);
    nothing_more(&deltas);
    assert!(got.iter().all(|d| d.frame().is_none()), "a step per frame isn't numbered");

    // Heard at the next step.
    timing.send(Timing::Fixed { rate: None });
    drawn.send(got.remove(0));
    let mut ticks = Vec::new();
    receive_at_least(&deltas, &mut ticks, 12);
    let ticks_from = ticks.iter().position(|d| d.frame().is_some()).expect("ticks");
    for pair in ticks[ticks_from..].windows(2) {
        assert_eq!(pair[1].frame(), pair[0].frame().map(|f| f + 1));
        assert!((time(&pair[1]).unwrap() - time(&pair[0]).unwrap() - 0.01).abs() < 1e-6, "the project's rate");
    }

    // No such rate: said, and it goes on.
    timing.send(Timing::Fixed { rate: Some(0.0) });
    thread::sleep(Duration::from_millis(50));
    timing.send(Timing::Variable);
    thread::sleep(Duration::from_millis(50));
    ticks.extend(deltas.drain());
    nothing_more(&deltas);
    // All but the one a renderer keeps: one step, as there's room for one more.
    let kept = ticks.pop().unwrap();
    let last = time(&kept).unwrap();
    got.into_iter().chain(ticks).for_each(|delta| drawn.send(delta));
    let mut frames = Vec::new();
    receive(&deltas, &mut frames, 1);
    nothing_more(&deltas);
    assert_eq!(frames[0].frame(), None);
    assert!(time(&frames[0]).unwrap() > last, "the scene goes on from where it was");
    running.stop();
}

/// Goes right at 100 units a second; the 30th step puts it far away.
#[derive(Ports)]
struct Runs {
    entity: Entity,
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[output]
    transforms: Out<Store<Transform>>,
    #[output]
    jumps: Out<Store<Jump>>,
}

const JUMP: f32 = 10_000.0;

#[okami_block::block]
impl Block for Runs {
    fn process(&mut self, io: &Io) {
        let step = *io.read(self.step);
        let far = if step.index >= 30 { JUMP } else { 0.0 };
        let x = step.time as f32 * 100.0 + far;
        io.write(self.transforms).set(self.entity, Transform::from_translation(okami_visual::glam::Vec3::X * x));
        if step.index == 30 {
            io.write(self.jumps).set(self.entity, Jump(step.index));
        }
    }
}

/// Records what a renderer would draw: the scene's time and where it is.
#[derive(Ports)]
struct Watch {
    #[input]
    globals: In<Query<(Shown<RenderSceneGlobals>,)>>,
    #[input]
    placed: In<Query<(Shown<WorldTransform>,)>>,
    seen: Arc<Mutex<Vec<(f64, f32)>>>,
}

#[okami_block::block]
impl Block for Watch {
    fn process(&mut self, io: &Io) {
        let globals = io.read(self.globals).view().iter().next().map(|(_, (g,))| g.time);
        let x = io.read(self.placed).view().iter().map(|(_, (w,))| w.matrix().w_axis.x).last();
        if let (Some(time), Some(x)) = (globals, x) {
            self.seen.lock().unwrap().push((time, x));
        }
        thread::sleep(Duration::from_millis(3)); // "vsync"
    }
}

/// The real sim and the real renderer's Begin, at different rates: every frame
/// is somewhere between two ticks, and never in between where it jumped.
#[test]
fn frames_are_drawn_between_ticks() {
    let scene = okami_ecs::Ecs::new();
    {
        let mut world = scene.world_mut();
        world.keep_history::<WorldTransform>(1);
        world.keep_history::<RenderSceneGlobals>(1);
        world.keep_history::<Jump>(1);
    }
    let ecs = okami_ecs::Ecs::new();
    let entity = {
        let mut world = ecs.world_mut();
        let root = world.spawn();
        world.insert(root, RenderSceneGlobals::default());
        let entity = world.spawn();
        world.insert(entity, Transform::IDENTITY);
        entity
    };
    let runs = move || Runs { entity, step: In::default(), transforms: Out::default(), jumps: Out::default() };
    let parallel = SimParallel::default().with_game([GameBlock::new("runs", runs())]);
    let mut engine = Engine::new();
    let sim = engine.add("sim", okami_sim::workstream_with_parallel(&ticking(50.0), &ecs, parallel).unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let watch = Watch { globals: In::default(), placed: In::default(), seen: seen.clone() };
    let root = okami_ecs::phased(&scene, AwaitDeltas::default(), watch, Repeat::default());
    let render = engine.add("render", Workstream::build(root).unwrap());

    let render = Running::start(engine.take(render).unwrap());
    let sim = Running::start(engine.take(sim).unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while seen.lock().unwrap().last().is_none_or(|&(time, _)| time < 1.0) {
        assert!(Instant::now() < deadline, "{:?}", seen.lock().unwrap().last());
        thread::sleep(Duration::from_millis(5));
    }
    sim.stop();
    render.stop();

    let seen = seen.lock().unwrap();
    assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "never back");
    let tick = 0.02;
    let between = seen.iter().filter(|(t, _)| ((t / tick) - (t / tick).round()).abs() > 0.02).count();
    // Drawn as the ticks come, none ever is. How many are depends on the machine: one that's held up
    // has often only the newest tick to show (how evenly it goes on is `Playback`'s own tests').
    assert!(seen.len() > 10 && between > 0, "{between} of {} frames between ticks", seen.len());
    // One that keeps up draws several frames a tick, most of them between two.
    if seen.len() >= 150 {
        assert!(between * 2 > seen.len(), "{between} of {} frames between ticks", seen.len());
    }
    for &(time, x) in seen.iter() {
        // On its way in a straight line; jumped, it's at where it is by the end of the tick.
        let at = time as f32 * 100.0;
        let there = x - JUMP;
        assert!((x - at).abs() < 0.05 || (there - at) > -0.05 && there - at < 2.05, "at {time} s: {x}");
    }
    assert!(seen.iter().any(|&(_, x)| x > JUMP));
}
