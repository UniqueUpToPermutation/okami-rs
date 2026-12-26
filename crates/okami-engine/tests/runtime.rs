//! The runtime with small test modules: threads, ticks, failures, audio.

use std::time::{Duration, Instant};

use std::sync::{Arc, Mutex, atomic::{AtomicU32, Ordering}};

use okami_block::{Block, Delivery, In, Inbox, InterfaceKind, Io, MailReceiver, Out, Outbox, Ports, Tag, Workstream};
use okami_engine::{
    Configure, EngineConfig, Module, ModuleConfig, ModuleError, Project, Registry, Runtime, Schedule, Settings, Stage, TICK,
    Tick,
};

/// Mails the index of every tick (from the Begin phase, by tag).
#[derive(Ports, Default)]
struct Ticker {
    #[input(requests = TICK)]
    tick: In<Tick>,
    #[outbox]
    ticks: Outbox<u64>,
}

#[okami_block::block]
impl Block for Ticker {
    fn process(&mut self, io: &Io) {
        io.send(self.ticks, io.read(self.tick).index);
    }
}

struct TickerModule {
    rate: f64,
    listener: std::sync::Arc<std::sync::Mutex<Option<MailReceiver<u64>>>>,
}

impl Module for TickerModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let id = cx.add_paced(cx.name(), Ticker::default(), self.rate)?;
        let mut engine = cx.engine();
        let ticks = engine.parallel::<Ticker>(id)?.ticks;
        *self.listener.lock().unwrap() = Some(engine.listen(ticks, Delivery::Queue(10_000))?);
        Ok(())
    }
}

struct Failing;

impl Module for Failing {
    fn configure(&mut self, _cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        Err("deliberately broken".into())
    }
}

fn project(modules: &[(&str, &str, &str)]) -> Project {
    let modules = modules
        .iter()
        .map(|(name, kind, settings)| ModuleConfig {
            name: (*name).into(),
            kind: (*kind).into(),
            settings: Settings::new(toml::from_str(settings).unwrap()),
        })
        .collect();
    let config = EngineConfig { modules, vscode: None, update_rate: 30.0, workers: None, threads: true };
    Project::in_memory(std::env::temp_dir(), "test", config)
}

type Listener = std::sync::Arc<std::sync::Mutex<Option<MailReceiver<u64>>>>;

fn registry(listener: &Listener) -> Registry {
    let mut registry = Registry::builtin();
    let listener = listener.clone();
    registry.add("ticker", move |settings| {
        let rate = settings.table().get("rate").and_then(|v| v.as_float()).unwrap_or(200.0);
        Ok(Box::new(TickerModule { rate, listener: listener.clone() }))
    });
    registry.add("failing", |_| Ok(Box::new(Failing)));
    registry
}

#[test]
fn scheduled_workstreams_step_on_their_own_threads() {
    let listener = Listener::default();
    let mut runtime = Runtime::start(project(&[("clock", "ticker", "rate = 200.0")]), &registry(&listener));
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    // Threads start only once startup ran.
    assert_eq!(runtime.threads().count(), 0);
    assert!(runtime.startup());
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["clock"]);

    let receiver = listener.lock().unwrap().take().unwrap();
    let start = Instant::now();
    let mut seen = Vec::new();
    while seen.len() < 20 && start.elapsed() < Duration::from_secs(5) {
        seen.extend(receiver.drain());
        std::thread::sleep(Duration::from_millis(5));
    }
    // Ticks arrive in order, counted from 0, at about the rate asked for.
    assert!(seen.len() >= 20, "only {} ticks in 5 s", seen.len());
    assert_eq!(seen[..20], (0..20).collect::<Vec<u64>>()[..]);
    assert!(start.elapsed() >= Duration::from_millis(80), "200 Hz shouldn't give 20 ticks in {:?}", start.elapsed());

    // Dropping the runtime stops and joins the thread.
    drop(runtime);
    let after = receiver.drain().count();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(receiver.drain().count(), 0, "still ticking after shutdown ({after} drained)");
}

#[test]
fn workers_size_the_parallel_pool_or_are_ignored_once_it_runs() {
    // Rayon's pool is the process's: the first engine to start sizes it;
    // another engine (here: another test) asking for a different size is
    // only warned. Either way, startup succeeds.
    let listener = Listener::default();
    let mut config = project(&[("clock", "ticker", "rate = 200.0")]).engine().clone();
    config.workers = Some(3);
    let project = Project::in_memory(std::env::temp_dir(), "test", config);
    let mut runtime = Runtime::start(project, &registry(&listener));
    assert!(runtime.startup());
    assert!(okami_block::parallel_threads() >= 1);
}

/// Asks for an ECS in code: a paced workstream with one, and a first
/// entity in its world.
struct EcsModule;

impl Module for EcsModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let (_, ecs) = cx.add_paced_with_ecs(cx.name(), Ticker::default(), 100.0)?;
        ecs.world_mut().spawn();
        Ok(())
    }
}

#[test]
fn a_module_can_ask_for_an_ecs_in_code() {
    let mut registry = registry(&Listener::default());
    registry.add("with_ecs", |_| Ok(Box::new(EcsModule)));
    let runtime = Runtime::start(project(&[("world", "with_ecs", ""), ("clock", "ticker", "")]), &registry);
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    let snapshot = runtime.engine().lock().unwrap().snapshot();
    let paths = |label: &str| -> Vec<String> {
        let ws = snapshot.workstreams.iter().find(|w| w.label == label).expect("the workstream");
        ws.blocks.iter().map(|b| b.path.clone()).collect()
    };
    let with = paths("world");
    assert!(with.iter().any(|p| p == "ticker/database load") && with.iter().any(|p| p == "ticker/database store"), "{with:?}");
    let without = paths("clock");
    assert!(!without.iter().any(|p| p.contains("ecs")), "{without:?}");
}

#[test]
fn any_failure_skips_the_main_loop() {
    let listener = Listener::default();
    let mut runtime = Runtime::start(
        project(&[
            ("nope", "no-such-kind", ""),
            ("bad", "failing", ""),
            ("clock", "ticker", "rate = 0.0"),
            ("ok", "ticker", ""),
        ]),
        &registry(&listener),
    );
    let failed: Vec<&str> = runtime.failed().iter().map(|f| f.module.as_str()).collect();
    assert_eq!(failed, ["nope", "bad", "clock"]);
    assert!(runtime.failed()[0].error.contains("no module kind \"no-such-kind\""));
    assert!(runtime.failed()[2].error.contains("rate must be a positive number"));
    assert_eq!(runtime.modules().collect::<Vec<_>>(), ["ok"]);
    // The engine doesn't start: no threads, straight to shutdown.
    assert!(!runtime.startup());
    assert_eq!(runtime.threads().count(), 0);
    let failures = runtime.run();
    assert_eq!(failures.len(), 3);
}

#[test]
fn audio_module_joins_the_shared_engine() {
    let listener = Listener::default();
    let mut runtime = Runtime::start(
        project(&[("audio", "audio", r#"device = "none""#), ("clock", "ticker", "")]),
        &registry(&listener),
    );
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    assert!(runtime.startup());
    runtime.update();
    let snapshot = runtime.engine().lock().unwrap().snapshot();
    let labels: Vec<(&str, bool)> = snapshot.workstreams.iter().map(|w| (w.label.as_str(), w.realtime)).collect();
    assert_eq!(labels, [("audio", true), ("clock", false)]);
    // The synth patch is built: MIDI in → synth → gain → speakers.
    let audio = &snapshot.workstreams[0];
    let types: Vec<&str> = audio.blocks.iter().map(|b| b.type_name.rsplit("::").next().unwrap()).collect();
    for wanted in ["MidiFilter", "TestSynth", "Gain", "AudioOut"] {
        assert!(types.contains(&wanted), "{wanted} missing from {types:?}");
    }
    assert!(audio.blocks.iter().flat_map(|b| &b.interfaces).any(|i| i.kind == InterfaceKind::Inbox));
    // The audio thread isn't a runtime thread: the sound card steps it.
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["clock"]);
}

/// Talks to the real MIDI system; fine with no devices attached.
#[test]
fn midi_module_feeds_the_audio_synth_from_a_thread_of_its_own() {
    let listener = Listener::default();
    let mut runtime = Runtime::start(
        project(&[("audio", "audio", r#"device = "none""#), ("midi", "midi", r#"only = "no device is called this""#)]),
        &registry(&listener),
    );
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    assert!(runtime.startup());
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["midi"]);
    // midi's events outbox → audio's MIDI source inbox, linked by tag.
    let snapshot = runtime.engine().lock().unwrap().snapshot();
    let midi = snapshot.workstreams.iter().find(|w| w.label == "midi").unwrap();
    let events = midi.blocks[0].interfaces.iter().find(|i| i.label == "events").unwrap().id;
    assert!(snapshot.mail_links.iter().any(|l| l.from == events && l.to.is_some() && l.by_tag));
    // Its thread sleeps between refreshes; shutting down wakes it.
    let start = std::time::Instant::now();
    runtime.shut_down();
    assert!(start.elapsed() < std::time::Duration::from_secs(2), "took {:?}", start.elapsed());
}

/// Takes over the host thread's loop: runs `updates` host updates, then
/// returns (like a window being closed).
struct LoopModule {
    updates: usize,
    counted: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

struct CountingLoop {
    updates: usize,
}

impl okami_engine::HostLoop for CountingLoop {
    fn run(self: Box<Self>, host: &mut okami_engine::Host) {
        // The loop starts the engine once it's ready.
        if !host.startup() {
            return;
        }
        for _ in 0..self.updates {
            assert!(!host.is_stopped());
            host.update();
        }
    }
}

impl Module for LoopModule {
    fn configure(&mut self, _cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        Ok(())
    }

    fn update(&mut self, _cx: &mut okami_engine::Context<'_>) {
        self.counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn host_loop(&mut self) -> Option<Box<dyn okami_engine::HostLoop>> {
        Some(Box::new(CountingLoop { updates: self.updates }))
    }
}

fn looper_registry(counted: &Arc<std::sync::atomic::AtomicUsize>) -> Registry {
    let mut registry = Registry::new();
    let c = counted.clone();
    registry.add("looper", move |_| Ok(Box::new(LoopModule { updates: 3, counted: c.clone() })));
    registry
}

#[test]
fn a_module_can_run_the_host_loop() {
    let counted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let runtime = Runtime::start(project(&[("first", "looper", "")]), &looper_registry(&counted));
    assert!(runtime.has_host_loop());
    // `run` hands the thread to the module's loop, whose updates reach the
    // modules, and returns when the loop does.
    assert!(runtime.run().is_empty());
    assert_eq!(counted.load(std::sync::atomic::Ordering::Relaxed), 3);
}

#[test]
fn only_one_module_can_run_the_host_loop() {
    let counted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let runtime =
        Runtime::start(project(&[("first", "looper", ""), ("second", "looper", "")]), &looper_registry(&counted));
    assert_eq!(runtime.modules().collect::<Vec<_>>(), ["first"]);
    assert_eq!(runtime.failed().len(), 1);
    assert!(runtime.failed()[0].error.contains("already runs"), "{:?}", runtime.failed());
    // A failure: the loop never runs.
    assert_eq!(runtime.run().len(), 1);
    assert_eq!(counted.load(std::sync::atomic::Ordering::Relaxed), 0);
}

// ---- startup and shutdown ------------------------------------------------------------

const ANSWER: Tag<Option<u32>> = Tag::named("answer");
const ASKED: Tag<u32> = Tag::named("asked");
const SAVED: Tag<bool> = Tag::named("saved");

/// What happened, in order, across modules and phases.
type Log = Arc<Mutex<Vec<String>>>;

/// Startup: provides `ANSWER` (or fails, if `answer` is `None`).
/// Shutdown: requests `SAVED`, so it runs after whoever saves.
#[derive(Ports)]
struct Answering {
    answer: Option<u32>,
    log: Log,
    #[output(provides = ANSWER)]
    out: Out<Option<u32>>,
}

#[okami_block::block]
impl Block for Answering {
    fn process(&mut self, io: &Io) {
        self.log.lock().unwrap().push("answer".into());
        match self.answer {
            Some(answer) => *io.write(self.out) = Some(answer),
            None => io.fail("no answer today"),
        }
    }
}

#[derive(Ports)]
struct CloseAfterSave {
    log: Log,
    #[input(requests = SAVED)]
    saved: In<bool>,
}

#[okami_block::block]
impl Block for CloseAfterSave {
    fn process(&mut self, io: &Io) {
        self.log.lock().unwrap().push(format!("close (saved: {})", *io.read(self.saved)));
    }
}

struct Answerer {
    answer: Option<u32>,
    log: Log,
}

impl Module for Answerer {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        cx.add_startup(Answering { answer: self.answer, log: self.log.clone(), out: Out::default() });
        cx.add_shutdown(CloseAfterSave { log: self.log.clone(), saved: In::default() });
        Ok(())
    }
}

/// Startup: requests `ANSWER` and mails it (tag `ASKED`) to its running
/// workstream. Shutdown: provides `SAVED`.
#[derive(Ports)]
struct Asking {
    log: Log,
    #[input(requests = ANSWER)]
    answer: In<Option<u32>>,
    #[outbox(requests = ASKED)]
    to_running: Outbox<u32>,
}

#[okami_block::block]
impl Block for Asking {
    fn process(&mut self, io: &Io) {
        let answer = *io.read(self.answer);
        self.log.lock().unwrap().push(format!("ask: {answer:?}"));
        if let Some(answer) = answer {
            io.send(self.to_running, answer);
        }
    }
}

#[derive(Ports)]
struct Save {
    log: Log,
    #[output(provides = SAVED)]
    saved: Out<bool>,
}

#[okami_block::block]
impl Block for Save {
    fn process(&mut self, io: &Io) {
        self.log.lock().unwrap().push("save".into());
        *io.write(self.saved) = true;
    }
}

/// The running workstream: receives the answer (tag `ASKED`) and logs it.
#[derive(Ports)]
struct Running {
    log: Log,
    #[inbox(provides = ASKED)]
    asked: Inbox<u32>,
}

#[okami_block::block]
impl Block for Running {
    fn process(&mut self, io: &Io) {
        for answer in io.receive(self.asked) {
            self.log.lock().unwrap().push(format!("running got {answer}"));
        }
    }
}

/// The running workstream is dropped when its thread ends (it moved
/// there): this marks that the thread was joined.
impl Drop for Running {
    fn drop(&mut self) {
        self.log.lock().unwrap().push("running dropped".into());
    }
}

struct Asker {
    log: Log,
}

impl Module for Asker {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let log = self.log.clone();
        cx.add_paced("running", Running { log: log.clone(), asked: Inbox::default() }, 500.0)?;
        cx.add_startup(Asking { log: log.clone(), answer: In::default(), to_running: Outbox::default() });
        cx.add_shutdown(Save { log, saved: Out::default() });
        Ok(())
    }
}

fn phase_registry(log: &Log) -> Registry {
    let mut registry = Registry::new();
    let l = log.clone();
    registry.add("answerer", move |settings| {
        let answer = settings.table().get("answer").and_then(|v| v.as_integer()).map(|n| n as u32);
        Ok(Box::new(Answerer { answer, log: l.clone() }))
    });
    let l = log.clone();
    registry.add("asker", move |_| Ok(Box::new(Asker { log: l.clone() })));
    registry
}

fn wait_for(log: &Log, entry: &str) {
    let start = Instant::now();
    while !log.lock().unwrap().iter().any(|e| e == entry) {
        assert!(start.elapsed() < Duration::from_secs(5), "no {entry:?} in {:?}", log.lock().unwrap());
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn startup_and_shutdown_blocks_run_in_tag_order_and_mail_running_workstreams() {
    let log = Log::default();
    // The asker is listed first: tags, not the list, decide the order.
    let mut runtime =
        Runtime::start(project(&[("asker", "asker", ""), ("answers", "answerer", "answer = 42")]), &phase_registry(&log));
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    let labels: Vec<String> = runtime.engine().lock().unwrap().workstreams().map(|(_, l)| l.to_owned()).collect();
    assert_eq!(labels, ["running", "startup", "shutdown"]);
    assert!(log.lock().unwrap().is_empty(), "nothing steps before startup");

    assert!(runtime.startup());
    {
        // In tag order. The running workstream (its own thread, paced) may
        // already have logged the mail by now: that may come after, nothing
        // else.
        let log = log.lock().unwrap();
        assert_eq!(log[..2], ["answer", "ask: Some(42)"]);
        assert!(log[2..].iter().all(|e| e == "running got 42"), "{log:?}");
    }
    wait_for(&log, "running got 42");

    runtime.shut_down();
    let log = log.lock().unwrap();
    // Shutdown after the running thread was joined (its workstream
    // dropped), saving before closing.
    assert_eq!(
        log[log.len() - 3..],
        ["running dropped".to_owned(), "save".to_owned(), "close (saved: true)".to_owned()]
    );
}

#[test]
fn a_failing_startup_block_fails_its_module_and_skips_to_shutdown() {
    let log = Log::default();
    let runtime = Runtime::start(project(&[("answers", "answerer", ""), ("asker", "asker", "")]), &phase_registry(&log));
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    let failures = runtime.run();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].module, "answers");
    assert!(failures[0].error.contains("no answer today"), "{failures:?}");
    let log = log.lock().unwrap();
    // Startup ran to the end (the asker saw nothing), the running
    // workstream never did (no thread: it's dropped with the engine, after
    // everything), shutdown still ran.
    assert_eq!(*log, ["answer", "ask: None", "save", "close (saved: true)", "running dropped"]);
}

// ---- looping and finishing --------------------------------------------------------------

const LEFT: Tag<u32> = Tag::named("left");

/// Runs `steps` times, then finishes: End (`TaggedWhileLeft`) stops
/// asking once nothing is left (linked by tag `left`).
#[derive(Ports, Default)]
struct TaggedCountdown {
    #[output(provides = LEFT)]
    left: Out<u32>,
    #[state]
    seen: u32,
    steps: u32,
    log: Option<Log>,
}

#[okami_block::block]
impl Block for TaggedCountdown {
    fn process(&mut self, io: &Io) {
        self.seen += 1;
        *io.write(self.left) = self.steps.saturating_sub(self.seen);
        if let Some(log) = &self.log {
            log.lock().unwrap().push(format!("step {}", self.seen));
        }
    }
}

#[derive(Ports, Default)]
struct TaggedWhileLeft {
    #[input(requests = LEFT)]
    left: In<u32>,
    #[output(provides = okami_block::SHOULD_LOOP)]
    again: Out<bool>,
}

#[okami_block::block]
impl Block for TaggedWhileLeft {
    fn process(&mut self, io: &Io) {
        *io.write(self.again) = *io.read(self.left) > 0;
    }
}

struct Finite {
    steps: u32,
    log: Log,
}

impl Module for Finite {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let work = TaggedCountdown { steps: self.steps, log: Some(self.log.clone()), ..Default::default() };
        let workstream =
            Workstream::build(okami_block::Phased::new(okami_block::Nothing, work, TaggedWhileLeft::default()))?;
        cx.add_workstream(cx.name(), workstream, Schedule::Thread)?;
        Ok(())
    }
}

#[test]
fn a_workstream_steps_while_its_end_asks_and_the_engine_stops_when_none_are_left() {
    let log = Log::default();
    let mut registry = Registry::new();
    let l = log.clone();
    registry.add("finite", move |_| Ok(Box::new(Finite { steps: 3, log: l.clone() })));
    let runtime = Runtime::start(project(&[("three", "finite", "")]), &registry);
    // `run` returns by itself: the only workstream finished after 3 steps.
    let start = Instant::now();
    assert!(runtime.run().is_empty());
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(*log.lock().unwrap(), ["step 1", "step 2", "step 3"]);
}


/// A workstream whose Begin waits for mail that never comes (no timeout).
struct WaitsForever;

impl Module for WaitsForever {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        const NEVER: Tag<u32> = Tag::named("never");
        const LATEST: Tag<Option<u32>> = Tag::named("never, latest");
        let begin = okami_block::AwaitMail::new(NEVER, LATEST);
        let workstream =
            Workstream::build(okami_block::Phased::new(begin, okami_block::Nothing, okami_block::Repeat::default()))?;
        cx.add_workstream(cx.name(), workstream, Schedule::Thread)?;
        Ok(())
    }
}

#[test]
fn shutting_down_wakes_a_begin_waiting_for_mail() {
    let mut registry = Registry::new();
    registry.add("waits", |_| Ok(Box::new(WaitsForever)));
    let mut runtime = Runtime::start(project(&[("waits", "waits", "")]), &registry);
    assert!(runtime.startup());
    std::thread::sleep(Duration::from_millis(20)); // let it start waiting
    let start = Instant::now();
    runtime.shut_down(); // joins the thread: it must wake up
    assert!(start.elapsed() < Duration::from_secs(2), "shutdown took {:?}", start.elapsed());
}

/// Logs its name each step, `steps` times, at `schedule`.
struct Named {
    name: &'static str,
    steps: u32,
    schedule: Schedule,
    log: Log,
}

#[derive(Ports)]
struct Says {
    name: &'static str,
    steps: u32,
    log: Log,
    #[output(initial = true, provides = okami_block::SHOULD_LOOP)]
    again: Out<bool>,
}

#[okami_block::block]
impl Block for Says {
    fn process(&mut self, io: &Io) {
        self.log.lock().unwrap().push(self.name.to_owned());
        self.steps -= 1;
        *io.write(self.again) = self.steps > 0;
    }
}

impl Module for Named {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let says = Says { name: self.name, steps: self.steps, log: self.log.clone(), again: Out::default() };
        cx.add_workstream(self.name, Workstream::build(says)?, self.schedule)?;
        Ok(())
    }
}

/// `draw`, `load` and `simulate`, listed in that order.
fn in_turns(log: &Log, threads: bool) -> Runtime {
    let mut registry = Registry::new();
    let mut add = |name: &'static str, steps: u32, schedule: Schedule| {
        let log = log.clone();
        registry.add(name, move |_| Ok(Box::new(Named { name, steps, schedule, log: log.clone() })));
    };
    add("draw", 3, Schedule::Turn(Stage::Draw));
    add("load", 2, Schedule::Turn(Stage::Load));
    add("simulate", 3, Schedule::Turn(Stage::Simulate));
    let project = project(&[("draw", "draw", ""), ("load", "load", ""), ("simulate", "simulate", "")]);
    let config = EngineConfig { threads, ..project.engine().clone() };
    Runtime::start(Project::in_memory(std::env::temp_dir(), "test", config), &registry)
}

#[test]
fn without_threads_workstreams_step_in_the_order_of_their_stages_until_they_finish() {
    let log = Log::default();
    let mut runtime = in_turns(&log, false);
    assert!(runtime.startup());
    assert_eq!(runtime.threads().count(), 0);
    assert_eq!(runtime.turns().collect::<Vec<_>>(), ["simulate", "load", "draw"]);
    assert!(log.lock().unwrap().is_empty(), "nothing steps before a round");
    let rounds: [&[&str]; 4] = [&["simulate", "load", "draw"], &["simulate", "load", "draw"], &["simulate", "draw"], &[]];
    for expected in rounds {
        assert_eq!(runtime.finished(), expected.is_empty());
        runtime.round();
        assert_eq!(std::mem::take(&mut *log.lock().unwrap()), expected);
    }
}

#[test]
fn run_does_rounds_itself_without_a_window() {
    let log = Log::default();
    // It returns by itself: they all finished.
    assert!(in_turns(&log, false).run().is_empty());
    assert_eq!(log.lock().unwrap().len(), 8);
}

#[test]
fn with_threads_workstreams_that_could_take_turns_get_threads() {
    let mut runtime = in_turns(&Log::default(), true);
    assert!(runtime.startup());
    assert_eq!(runtime.threads().count(), 3);
    assert_eq!(runtime.turns().count(), 0);
}

#[test]
fn a_workstream_that_needs_a_thread_keeps_it_beside_the_rounds() {
    let listener = Listener::default();
    let project = project(&[("clock", "ticker", "rate = 200.0")]);
    let config = EngineConfig { threads: false, ..project.engine().clone() };
    let project = Project::in_memory(std::env::temp_dir(), "test", config);
    let mut runtime = Runtime::start(project, &registry(&listener));
    assert!(runtime.startup());
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["clock"]);
    assert_eq!(runtime.turns().count(), 0);
}

/// Asks for a step again (tag `STEP_AGAIN`) until it has made `more`.
#[derive(Ports)]
struct More {
    more: u32,
    steps: Arc<AtomicU32>,
    #[output(initial = true, provides = okami_block::SHOULD_LOOP)]
    on: Out<bool>,
    #[output(provides = okami_block::STEP_AGAIN)]
    again: Out<bool>,
}

#[okami_block::block]
impl Block for More {
    fn process(&mut self, io: &Io) {
        self.steps.fetch_add(1, Ordering::SeqCst);
        self.more = self.more.saturating_sub(1);
        *io.write(self.again) = self.more > 0;
    }
}

struct Catching(u32, Arc<AtomicU32>);

impl Module for Catching {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let more = More { more: self.0, steps: self.1.clone(), on: Out::default(), again: Out::default() };
        cx.add_workstream("catching", Workstream::build(more)?, Schedule::Turn(Stage::Simulate))?;
        Ok(())
    }
}

#[test]
fn a_workstream_that_asks_steps_again_in_the_same_round_a_few_times() {
    for (more, rounds) in [(3, [3, 4]), (100, [8, 16])] {
        let steps = Arc::new(AtomicU32::new(0));
        let mut registry = Registry::new();
        let count = steps.clone();
        registry.add("catching", move |_| Ok(Box::new(Catching(more, count.clone()))));
        let project = project(&[("catching", "catching", "")]);
        let config = EngineConfig { threads: false, ..project.engine().clone() };
        let mut runtime = Runtime::start(Project::in_memory(std::env::temp_dir(), "test", config), &registry);
        assert!(runtime.startup());
        for expected in rounds {
            runtime.round();
            assert_eq!(steps.load(Ordering::SeqCst), expected, "{more} due");
        }
    }
}
