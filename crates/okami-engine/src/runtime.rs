//! [`Runtime`]: creates a project's modules, lets them configure the
//! shared block engine, runs the startup workstream on the entry thread,
//! then each scheduled workstream on its own thread, keeps the host side
//! going (module updates, freeing swapped-out graphs, publishing the graph
//! to VS Code), and at the end stops the threads and runs the shutdown
//! workstream.
//!
//! ```text
//!  start:  create → configure → start modules → build startup/shutdown workstreams
//!  run:    startup (entry thread) ──ok──▶ threads ─▶ main loop ───────────┐
//!            │ any failure                                     │
//!            └──────────────────────────────▶ halt + join threads ─▶ shutdown ─▶ stop modules
//! ```
//!
//! Every workstream thread runs its Begin and End phases itself; their
//! Parallel phases run on one pool they all share, rayon's global one
//! (okami-block does it, nothing to turn on; `[engine] workers` sizes it;
//! blocks.md §3a). Audio is real-time and never uses it.
//!
//! **Without threads** (`[engine] threads = false`, and always in the browser;
//! docs/design/web.md), the workstreams that can ([`Schedule::Turn`]) are
//! stepped on the entry thread instead, one after another in the order of
//! their [`Stage`]s: a **round** ([`Runtime::round`]), one per frame, started by the
//! window's loop ([`Host::round`]) or, without a window, by
//! [`Runtime::run`]'s own.
//!
//! The connection to VS Code (`[vscode] address`) is two workstreams of
//! the same engine, `vscode-writer` and `vscode-reader` (okami-vscode's
//! `Inspection`), running from [`Runtime::start`] until the runtime is
//! dropped, so a project that fails to start still shows up. They aren't
//! the modules' and don't count for [`Runtime::finished`].

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use okami_block::{Block, BlockFailure, Engine, Key, Ports, Registrar, Spec, Workstream, WorkstreamThread};
use okami_core::{Clock, Instant};
use okami_vscode::{ClientOptions, Inspection};

use crate::{
    Configure, Context, HostLoop, Module, Project, Registry, Schedule, Stage,
    module::{PhaseBlock, Scheduled, lock},
};

/// The labels of the two phase workstreams, in the engine (and VS Code).
pub const STARTUP: &str = "startup";
pub const SHUTDOWN: &str = "shutdown";

/// Rounds a second when there's no window to start them.
const ROUND_RATE: f64 = 60.0;

/// A module that couldn't be created, configured, started or start up
/// (or a problem of the engine's own, reported as module `"engine"`).
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleFailure {
    pub module: String,
    pub error: String,
}

impl std::fmt::Display for ModuleFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "module {:?}: {}", self.module, self.error)
    }
}

struct Instance {
    name: String,
    module: Box<dyn Module>,
}

/// The most steps a workstream takes in a round.
const STEPS_A_ROUND: usize = 8;

/// A workstream stepped in rounds ([`Schedule::Turn`]).
struct Turn {
    stage: Stage,
    label: String,
    workstream: Workstream,
}

impl Turn {
    /// None of its blocks asks for another step (it has made one).
    fn is_finished(&self) -> bool {
        self.workstream.steps() > 0 && !self.workstream.should_loop()
    }
}

/// Stops a running [`Runtime::run`] from anywhere (another thread, a
/// signal handler).
#[derive(Clone, Default)]
pub struct StopHandle(Arc<AtomicBool>);

impl StopHandle {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The root of the `startup` or `shutdown` workstream: one child per block
/// a module added (labelled with the module's name; numbered if it added
/// several).
///
/// It runs once, on the program's main thread: **startup** after every
/// module is configured and started, before the other workstreams get
/// their threads; **shutdown** after they've stopped. Modules hand each
/// other things here, linked by tag: the window opens in startup, and the
/// renderer finds it there. A block that fails in startup stops the
/// engine from running at all.
#[derive(Ports)]
struct PhaseRoot {
    blocks: Vec<PhaseBlock>,
}

#[okami_block::block]
impl Block for PhaseRoot {
    fn register(&mut self, r: &mut Registrar) {
        // The key is the module's name, numbered if it added several, so
        // block IDs are the same on every run.
        let mut count: HashMap<String, usize> = HashMap::new();
        for PhaseBlock { module, block, type_name } in std::mem::take(&mut self.blocks) {
            let n = count.entry(module.clone()).or_default();
            let key = if *n == 0 { Key::named(&module) } else { Key::named(&format!("{module}#{n}")) };
            *n += 1;
            r.child_boxed(Spec::new(key, module), block, type_name);
        }
    }
}

/// Where a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunStage {
    /// Modules started; startup hasn't run.
    Ready,
    /// Startup ran and the threads are going.
    Running,
    /// Startup failed (or something before it did): no main loop.
    Failed,
    /// Threads stopped, shutdown ran, modules stopped.
    Down,
}

/// A running engine. Dropping it shuts it down (see [`shut_down`](Self::shut_down)).
pub struct Runtime {
    project: Project,
    clock: Clock,
    engine: Arc<Mutex<Engine>>,
    /// The registry's.
    controllers: crate::Controllers,
    modules: Vec<Instance>,
    failed: Vec<ModuleFailure>,
    /// Workstreams waiting for their threads (until startup succeeded).
    scheduled: Vec<Scheduled>,
    startup: Option<Workstream>,
    shutdown: Option<Workstream>,
    stage: RunStage,
    workers: Vec<WorkstreamThread>,
    /// Those stepped in rounds, in order.
    turns: Vec<Turn>,
    /// Ends `run`.
    stop: StopHandle,
    /// The connection to VS Code: its own two workstreams, running.
    vscode: Option<Inspection>,
    published: Option<u64>,
    /// A module's loop for the host thread, run by `run` instead of ours.
    host_loop: Option<Box<dyn HostLoop>>,
}

impl Runtime {
    /// Create the project's modules (from `registry`), configure them in
    /// order, start them, and build the startup and shutdown workstreams
    /// from the blocks they added. Nothing steps yet: [`run`](Self::run)
    /// (or [`startup`](Self::startup)) does. Failures are logged and listed
    /// in [`failed`](Self::failed); with any, the engine won't run, only
    /// shut down.
    pub fn start(project: Project, registry: &Registry) -> Self {
        let mut runtime = Self {
            vscode: None,
            project,
            clock: Clock::new(),
            engine: Arc::new(Mutex::new(Engine::new())),
            controllers: registry.controllers().clone(),
            modules: Vec::new(),
            failed: Vec::new(),
            scheduled: Vec::new(),
            startup: None,
            shutdown: None,
            stage: RunStage::Ready,
            workers: Vec::new(),
            turns: Vec::new(),
            stop: StopHandle::default(),
            published: None,
            host_loop: None,
        };

        if let Some(address) = runtime.project.vscode_address() {
            let options = ClientOptions { app: runtime.project.name().to_owned(), ..Default::default() };
            let mut engine = lock(&runtime.engine);
            match Inspection::add(&mut engine, address, options) {
                Ok(mut vscode) => {
                    vscode.run(&mut engine);
                    runtime.vscode = Some(vscode);
                }
                // Not fatal: the engine runs on without inspection.
                Err(err) => log::error!("no connection to VS Code: {err}"),
            }
        }

        let (mut startup, mut shutdown) = (Vec::new(), Vec::new());
        let configs = runtime.project.engine().modules.clone();
        for config in &configs {
            let mut module = match registry.create(&config.kind, &config.settings) {
                Ok(module) => module,
                Err(err) => {
                    runtime.fail(&config.name, "be created", err.to_string());
                    continue;
                }
            };
            let mut cx = Configure {
                context: runtime.context(&config.name),
                scheduled: Vec::new(),
                startup: Vec::new(),
                shutdown: Vec::new(),
            };
            let result = module.configure(&mut cx);
            let Configure { scheduled, startup: mut ups, shutdown: mut downs, .. } = cx;
            match result {
                Ok(()) => {
                    runtime.scheduled.extend(scheduled);
                    startup.append(&mut ups);
                    shutdown.append(&mut downs);
                    runtime.modules.push(Instance { name: config.name.clone(), module });
                }
                // Its workstreams stay in the engine (visible when
                // inspecting) but nothing steps them.
                Err(err) => runtime.fail(&config.name, "configure", err.to_string()),
            }
        }

        let mut modules = std::mem::take(&mut runtime.modules);
        let mut host_loop: Option<(String, Box<dyn HostLoop>)> = None;
        modules.retain_mut(|instance| {
            let mut cx = runtime.context(&instance.name);
            if let Err(err) = instance.module.start(&mut cx) {
                runtime.fail(&instance.name, "start", err.to_string());
                return false;
            }
            if let Some(main) = instance.module.host_loop() {
                if let Some((owner, _)) = &host_loop {
                    let error = format!("it needs the host thread's loop, which {owner:?} already runs");
                    runtime.fail(&instance.name, "start", error);
                    instance.module.stop();
                    return false;
                }
                host_loop = Some((instance.name.clone(), main));
            }
            true
        });
        runtime.modules = modules;
        runtime.host_loop = host_loop.map(|(_, main)| main);

        // The phase workstreams go into the engine (so their mail links by
        // tag, and VS Code shows them), then back out: the entry thread
        // steps them.
        runtime.startup = runtime.phase(STARTUP, startup);
        runtime.shutdown = runtime.phase(SHUTDOWN, shutdown);

        // Every workstream is in: report how linking by tag across them
        // went (blocks.md §5a).
        let (check, unresolved) = {
            let engine = lock(&runtime.engine);
            (engine.check_tags(), engine.unresolved_tags())
        };
        if let Err(err) = check {
            runtime.fail("engine", "link by tag", err.to_string());
        }
        for warning in unresolved {
            log::warn!("{warning}");
        }
        if !runtime.failed.is_empty() {
            runtime.stage = RunStage::Failed;
        }
        runtime
    }

    /// Build a phase workstream from `blocks` (none: no workstream).
    fn phase(&mut self, label: &str, blocks: Vec<PhaseBlock>) -> Option<Workstream> {
        if blocks.is_empty() {
            return None;
        }
        let workstream = match Workstream::build(PhaseRoot { blocks }) {
            Ok(workstream) => workstream,
            Err(err) => {
                self.fail("engine", &format!("build the {label} workstream"), err.to_string());
                return None;
            }
        };
        let mut engine = lock(&self.engine);
        let id = engine.add(label, workstream);
        let icon = if label == STARTUP { "rocket" } else { "debug-stop" };
        engine.set_icon(id, icon).expect("just added");
        engine.take(id)
    }

    /// Run the startup workstream, once, on this thread (the program's
    /// entry thread), then start the workstream threads. Returns whether
    /// the engine is running: `false` if anything failed, now or before
    /// (see [`failed`](Self::failed)); the main loop mustn't run then.
    /// [`run`](Self::run) calls it, or a [`HostLoop`] through
    /// [`Host::startup`] once it's ready. Later calls just answer.
    pub fn startup(&mut self) -> bool {
        if self.stage != RunStage::Ready {
            return self.stage == RunStage::Running;
        }
        if let Some(startup) = &mut self.startup {
            startup.step();
            let failures = startup.failures();
            for failure in failures {
                // The root's children are labelled with their modules' names.
                let module = failure.path.split('/').next().unwrap_or_default().to_owned();
                let module = if module.is_empty() { "engine".to_owned() } else { module };
                self.fail(&module, "start up", format!("{}: {}", failure.path, failure.message));
            }
        }
        lock(&self.engine).collect_garbage();
        if !self.failed.is_empty() {
            self.stage = RunStage::Failed;
            return false;
        }

        // Size the Parallel phases' pool: `[engine] workers`, or every
        // thread the machine runs at once less one per workstream with a
        // compute-heavy thread of its own (audio). Only the first engine of
        // a process can; later ones share the pool as it is.
        let workers = self.project.engine().workers;
        let threads = workers.unwrap_or_else(|| okami_block::default_parallel_threads(lock(&self.engine).heavy_threads()));
        if let Err(why) = okami_block::configure_parallel_pool(Some(threads)) {
            match workers {
                Some(threads) => log::warn!("engine.workers = {threads} ignored: {why}"),
                None => log::debug!("parallel pool not sized ({threads} wanted): {why}"),
            }
        }
        let takes_turns = self.project.engine().takes_turns();
        for s in std::mem::take(&mut self.scheduled) {
            let Some(mut workstream) = lock(&self.engine).take(s.id) else {
                let error = format!("workstream {:?} was taken out of the engine before it could start", s.label);
                self.fail(&s.module, "start", error);
                continue;
            };
            match s.schedule {
                Schedule::Turn(stage) if takes_turns => {
                    workstream.take_turns();
                    self.turns.push(Turn { stage, label: s.label, workstream });
                    continue;
                }
                Schedule::Thread if cfg!(target_arch = "wasm32") => {
                    let error = format!("workstream {:?} needs a thread, and there are none in the browser", s.label);
                    self.fail(&s.module, "start", error);
                    continue;
                }
                Schedule::Thread | Schedule::Turn(_) => {}
            }
            let name = format!("okami:{}/{}", s.module, s.label);
            match WorkstreamThread::spawn(s.label.clone(), name, workstream) {
                Ok(thread) => self.workers.push(thread),
                Err(err) => self.fail(&s.module, "start", format!("no thread for {:?}: {err}", s.label)),
            }
        }
        if !self.failed.is_empty() {
            self.stage = RunStage::Failed;
            return false;
        }
        // Stable: in the order they were added within a stage.
        self.turns.sort_by_key(|turn| turn.stage);
        self.stage = RunStage::Running;
        log::info!(
            "{}: {} module(s) running, {} workstream thread(s): {}; taking turns: {}; {} parallel pool thread(s)",
            self.project.name(),
            self.modules.len(),
            self.workers.len(),
            self.workers.iter().map(WorkstreamThread::label).collect::<Vec<_>>().join(", "),
            if self.turns.is_empty() { "none".to_owned() } else { self.turns().collect::<Vec<_>>().join(", ") },
            okami_block::parallel_threads(),
        );
        true
    }

    /// One round: step every workstream that
    /// takes turns once, in order, on this thread. What the sim sends is
    /// drawn in the same round. Those that have finished are left out. One
    /// that asks ([`STEP_AGAIN`](okami_block::STEP_AGAIN): a sim with several
    /// ticks due) steps again before the next, a few times at most: if its
    /// steps take longer than they stand for, it would never be done.
    pub fn round(&mut self) {
        self.round_by(|_| {});
    }

    /// [`round`](Self::round), telling `stepped` each workstream's label once
    /// its turn is over: for measuring them apart.
    pub fn round_by(&mut self, mut stepped: impl FnMut(&str)) {
        for turn in self.turns.iter_mut().filter(|turn| !turn.is_finished()) {
            for _ in 0..STEPS_A_ROUND {
                turn.workstream.step();
                if !turn.workstream.step_again() {
                    break;
                }
            }
            stepped(&turn.label);
        }
    }

    /// One pass of host work: module updates, freeing what workstreams
    /// swapped out, and sending the graph to VS Code if it changed.
    pub fn update(&mut self) {
        let mut modules = std::mem::take(&mut self.modules);
        for instance in &mut modules {
            let mut cx = self.context(&instance.name);
            instance.module.update(&mut cx);
        }
        self.modules = modules;
        let mut engine = lock(&self.engine);
        engine.collect_garbage();
        if let Some(vscode) = &self.vscode
            && self.published != Some(engine.revision())
        {
            vscode.publish(engine.snapshot());
            self.published = Some(engine.revision());
        }
    }

    /// Run the engine on this thread (the program's entry thread) until
    /// it's stopped, then shut down. Returns every failure (empty: a clean
    /// run).
    ///
    /// If a module took over the host thread's loop
    /// ([`Module::host_loop`]), that loop runs and starts the engine
    /// itself ([`Host::startup`]); when it returns (the window was closed),
    /// the engine shuts down. Otherwise: [`startup`](Self::startup), then
    /// [`update`](Self::update) at the configured rate until
    /// [`stop_handle`](Self::stop_handle) is used, or every workstream
    /// thread has finished ([`finished`](Self::finished)). With any failure
    /// the main loop doesn't run at all: straight to shutdown.
    pub fn run(mut self) -> Vec<ModuleFailure> {
        if self.stage == RunStage::Ready {
            if let Some(main) = self.host_loop.take() {
                let mut host = Host { runtime: self };
                main.run(&mut host);
                self = host.runtime;
            } else if self.startup() {
                let update = self.update_period();
                let turns = !self.turns.is_empty();
                let period = if turns { update.min(Duration::from_secs_f64(1.0 / ROUND_RATE)) } else { update };
                let mut updated: Option<Instant> = None;
                while !self.stop.is_stopped() && !self.finished() {
                    let began = Instant::now();
                    if turns {
                        self.round();
                    }
                    if updated.is_none_or(|last| began.duration_since(last) >= update) {
                        self.update();
                        updated = Some(began);
                    }
                    thread::sleep(period.saturating_sub(began.elapsed()));
                }
            }
        }
        self.shut_down();
        std::mem::take(&mut self.failed)
    }

    /// [`run`](Self::run) in the browser, where nothing may keep the page's
    /// thread: starts the window module's loop, which owns the engine from
    /// then on, and returns. What fails is logged.
    #[cfg(target_arch = "wasm32")]
    pub fn spawn(mut self) {
        if self.stage != RunStage::Ready {
            return; // failed, and said so
        }
        match self.host_loop.take() {
            Some(main) => main.spawn(Host { runtime: self }),
            None => log::error!("the engine needs a window module (winit) in the browser: its loop starts the frames"),
        }
    }

    /// Stop the workstream threads (each is interrupted, finishes its
    /// current step and is **joined**), and only then run the shutdown
    /// workstream on this thread, then stop the modules in reverse order.
    /// Once; dropping the runtime does it too. (Workstreams stepped by
    /// someone else, audio by the sound card, stop with their module.)
    pub fn shut_down(&mut self) {
        if self.stage == RunStage::Down {
            return;
        }
        self.stage = RunStage::Down;
        // A Begin phase may be waiting (for mail, for its next tick): wake
        // them all first, so each step ends now, then wait for each.
        for worker in &self.workers {
            worker.halt();
        }
        for worker in self.workers.drain(..) {
            let label = worker.label().to_owned();
            if worker.stop().is_err() {
                log::error!("workstream thread {label:?} panicked");
            }
        }
        // Between rounds none is mid-step: nothing to interrupt.
        self.turns.clear();
        if let Some(shutdown) = &mut self.shutdown {
            shutdown.step();
            for failure in shutdown.failures() {
                log::error!("shutdown: {failure}");
            }
        }
        for instance in self.modules.iter_mut().rev() {
            instance.module.stop();
        }
        lock(&self.engine).collect_garbage();
    }

    /// Whether every workstream, on a thread or taking turns, has finished
    /// (their End phases stopped asking for steps): the engine has nothing left to run and
    /// shuts down (blocks.md decision 29). `false` without any (an
    /// engine stepped by a device or a window, e.g. audio only, runs until
    /// stopped).
    pub fn finished(&self) -> bool {
        let any = !self.workers.is_empty() || !self.turns.is_empty();
        any && self.workers.iter().all(WorkstreamThread::is_finished) && self.turns.iter().all(Turn::is_finished)
    }

    /// How often [`update`](Self::update) should run (`engine.update_rate`).
    pub fn update_period(&self) -> Duration {
        Duration::from_secs_f64(1.0 / self.project.engine().update_rate)
    }

    /// Whether a module runs the host thread's loop (see [`run`](Self::run)).
    pub fn has_host_loop(&self) -> bool {
        self.host_loop.is_some()
    }

    pub fn stop_handle(&self) -> StopHandle {
        self.stop.clone()
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn clock(&self) -> Clock {
        self.clock
    }

    /// The shared block engine (the control side of every workstream).
    pub fn engine(&self) -> &Arc<Mutex<Engine>> {
        &self.engine
    }

    /// What failed, and why. Any entry means the engine doesn't run.
    pub fn failed(&self) -> &[ModuleFailure] {
        &self.failed
    }

    /// Names of the modules that were configured and started, in order.
    pub fn modules(&self) -> impl Iterator<Item = &str> {
        self.modules.iter().map(|m| m.name.as_str())
    }

    /// Labels of the workstreams that have threads (after
    /// [`startup`](Self::startup)).
    pub fn threads(&self) -> impl Iterator<Item = &str> {
        self.workers.iter().map(WorkstreamThread::label)
    }

    /// Labels of the workstreams that take turns, in order (after
    /// [`startup`](Self::startup)).
    pub fn turns(&self) -> impl Iterator<Item = &str> {
        self.turns.iter().map(|turn| turn.label.as_str())
    }

    /// The blocks switched off in the workstreams that take turns, and why.
    pub fn round_failures(&self) -> impl Iterator<Item = BlockFailure> {
        self.turns.iter().flat_map(|turn| turn.workstream.failures())
    }

    fn context<'a>(&'a self, name: &'a str) -> Context<'a> {
        Context { name, project: &self.project, clock: self.clock, engine: &self.engine, controllers: &self.controllers }
    }

    fn fail(&mut self, module: &str, phase: &str, error: String) {
        log::error!("module {module:?} failed to {phase}: {error}");
        self.failed.push(ModuleFailure { module: module.to_owned(), error: format!("{phase}: {error}") });
    }
}

/// What a module's [`HostLoop`] gets: the runtime's host-side work, to do
/// between its own.
pub struct Host {
    runtime: Runtime,
}

impl Host {
    /// Start the engine: run the startup workstream here, then start the
    /// workstream threads (see [`Runtime::startup`]). Call it once the
    /// loop is ready (a window loop: once the window is open, or failed to
    /// open). `false`: something failed; return from the loop.
    pub fn startup(&mut self) -> bool {
        self.runtime.startup()
    }

    /// Whether some workstreams take turns here instead of having threads:
    /// the loop must then call [`round`](Self::round) once a frame.
    pub fn takes_turns(&self) -> bool {
        !self.runtime.turns.is_empty()
    }

    /// Step the workstreams that take turns, once each, in order: see
    /// [`Runtime::round`].
    pub fn round(&mut self) {
        self.runtime.round();
    }

    /// One pass of host work: see [`Runtime::update`].
    pub fn update(&mut self) {
        self.runtime.update();
    }

    /// How often to call [`update`](Self::update).
    pub fn update_period(&self) -> Duration {
        self.runtime.update_period()
    }

    /// The [`StopHandle`] was used, or every workstream thread has
    /// finished ([`Runtime::finished`]): return from the loop.
    pub fn is_stopped(&self) -> bool {
        self.runtime.stop.is_stopped() || self.runtime.finished()
    }

    /// End the loop from inside (it should then return).
    pub fn stop(&self) {
        self.runtime.stop.stop();
    }

    /// Shut down now, from inside the loop (see [`Runtime::shut_down`]),
    /// while the loop's own things (the window) still exist. Otherwise it
    /// happens after the loop returns.
    pub fn shut_down(&mut self) {
        self.runtime.shut_down();
    }

    pub fn clock(&self) -> Clock {
        self.runtime.clock
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.shut_down();
    }
}
