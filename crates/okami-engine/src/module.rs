//! [`Module`]: a part of the engine (audio, visuals, a project's own
//! simulation) that sets up workstreams at startup, and the
//! [`Registry`] that creates modules by name from the project's config.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use okami_block::{Block, Engine, Phase, Phased, Repeat, Workstream, WorkstreamId};
use okami_core::Clock;

use okami_protocol::scene::{ConfigPage, SettingsSection};

use crate::{
    ConfigInfo, Controllers, Project, Settings,
    modules::audio::{AudioModule, AudioSettings},
};

/// Anything a module can fail with (boxed, so `?` works on any error).
pub type ModuleError = Box<dyn std::error::Error + Send + Sync>;

/// A part of the engine.
///
/// Lifecycle, all on the host thread (the program's entry thread, which
/// called [`Runtime::start`](crate::Runtime::start)):
/// 1. created by its [`Registry`] factory from its settings;
/// 2. [`configure`](Self::configure), in `engine.modules` order: add
///    workstreams to the shared block engine (each on its own thread,
///    see [`Schedule`]), and blocks to the **startup** and **shutdown**
///    workstreams ([`Configure::add_startup`]), which find other modules'
///    blocks by tag;
/// 3. [`start`](Self::start): open devices and the like;
/// 4. the startup workstream runs once (inside the host loop, if a module
///    owns it), then the runtime starts a thread per scheduled workstream;
/// 5. [`update`](Self::update), regularly (`engine.update_rate`, default
///    30 Hz): housekeeping on the host thread (work that's part of the
///    show belongs in a workstream);
/// 6. at shutdown: the threads stop, the shutdown workstream runs once,
///    then [`stop`](Self::stop), in reverse order.
///
/// A module that must own the host thread's loop (a window's event loop)
/// hands it over with [`host_loop`](Self::host_loop) after starting.
///
/// **Any failure stops the start** (a module that can't be created,
/// configured or started, or a startup block that fails): it's reported,
/// the main loop never runs, and the engine goes straight to shutdown. A
/// show that starts half-broken is worse than one that says why it
/// didn't start.
pub trait Module {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError>;

    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), ModuleError> {
        let _ = cx;
        Ok(())
    }

    fn update(&mut self, cx: &mut Context<'_>) {
        let _ = cx;
    }

    fn stop(&mut self) {}

    /// Take over the host thread's loop, if this module has to run it
    /// itself: a window system's event loop must run on the main thread
    /// on some platforms (macOS, iOS, the web), and windows belong to the
    /// thread that made them. Asked once, after [`start`](Self::start);
    /// at most one module may say yes (a second is reported and left
    /// out). The default is no: the runtime's own loop calls
    /// [`update`](Self::update).
    fn host_loop(&mut self) -> Option<Box<dyn HostLoop>> {
        None
    }
}

/// A module's loop for the host thread (see [`Module::host_loop`]), run by
/// [`Runtime::run`](crate::Runtime::run) in place of its own.
///
/// It must call [`Host::update`](crate::Host::update) about every
/// [`Host::update_period`](crate::Host::update_period) (module updates,
/// garbage, VS Code), and return soon after
/// [`Host::is_stopped`](crate::Host::is_stopped) turns true. Returning
/// (e.g. the window was closed) shuts the engine down.
pub trait HostLoop {
    fn run(self: Box<Self>, host: &mut crate::Host);

    /// In the browser, in place of [`run`](Self::run): start the loop and
    /// **return at once**. The page's own loop goes on calling it, so the
    /// loop owns the engine from here on.
    #[cfg(target_arch = "wasm32")]
    fn spawn(self: Box<Self>, host: crate::Host) {
        drop(host);
        log::error!("this module's loop can't run in the browser (HostLoop::spawn)");
    }
}

/// How a workstream added with [`Configure::add_workstream`] is stepped.
///
/// Workstreams stepped elsewhere (audio: by the sound card's callback)
/// aren't scheduled: the module takes the runner out of the engine itself
/// (`Engine::take`) and hands it to whatever steps it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Schedule {
    /// A thread of its own, stepping the workstream as long as any of its
    /// blocks asks for another step (`SHOULD_LOOP`, blocks.md decision
    /// 29), back to back: something in it **sets the pace** (e.g. an
    /// [`Every`], or a render Begin waiting for the next delta). A
    /// workstream where nothing asks steps once.
    /// The thread ends with the workstream, or when the engine shuts down.
    ///
    /// [`Every`]: crate::Every
    Thread,
    /// A thread, like [`Thread`](Self::Thread), unless the engine runs
    /// without threads (`[engine] threads = false`, and always in the
    /// browser: docs/design/web.md). Then it's stepped once a **round**, on
    /// the program's entry thread, in the order of the stages. For a
    /// workstream that waits for nothing but the others' mail: it must
    /// cope with finding none (`Waited::Interrupted`), since nothing may
    /// wait in a round.
    Turn(Stage),
}

/// Where a workstream comes in a round, when the engine runs without
/// threads ([`Schedule::Turn`]); in the order they were added within a
/// stage. The window's input (`ui`) comes before them all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Moves the world: the sim.
    Simulate,
    /// Serves what the step asked for (content): after the sim, so a mesh
    /// made in code reaches the renderer in the same round.
    Load,
    /// Draws the step just made, and hears it (the audio's scene).
    Draw,
}

/// A block a module added to the startup or shutdown workstream.
pub(crate) struct PhaseBlock {
    pub module: String,
    pub block: Box<dyn Block>,
    pub type_name: &'static str,
}

/// A scheduled workstream, waiting for its thread.
pub(crate) struct Scheduled {
    pub module: String,
    pub label: String,
    pub id: WorkstreamId,
    pub schedule: Schedule,
}

/// What [`Module::configure`] gets.
pub struct Configure<'a> {
    pub(crate) context: Context<'a>,
    pub(crate) scheduled: Vec<Scheduled>,
    pub(crate) startup: Vec<PhaseBlock>,
    pub(crate) shutdown: Vec<PhaseBlock>,
}

impl<'a> Configure<'a> {
    /// Add `workstream` to the shared engine, to be stepped as `schedule`
    /// says once every module is configured. Get the handles you need
    /// (`engine().root::<R>(id)`) before then: the runner moves to its
    /// thread.
    pub fn add_workstream(
        &mut self,
        label: &str,
        workstream: Workstream,
        schedule: Schedule,
    ) -> Result<WorkstreamId, ModuleError> {
        let id = self.context.engine().add(label, workstream);
        self.scheduled.push(Scheduled { module: self.context.name.to_owned(), label: label.to_owned(), id, schedule });
        Ok(id)
    }

    /// Schedule `id`, a workstream added to the engine some other way (a
    /// helper that adds and links several, like okami-preview's
    /// `add_network`), as [`add_workstream`](Self::add_workstream) would.
    pub fn schedule(&mut self, label: &str, id: WorkstreamId, schedule: Schedule) {
        self.scheduled.push(Scheduled { module: self.context.name.to_owned(), label: label.to_owned(), id, schedule });
    }

    /// The common case: a workstream on its own thread, stepping `parallel`
    /// `rate` times a second until the engine shuts down. Built as
    /// `Phased(Every(rate), work, Repeat)`: [`Every`](crate::Every) paces
    /// it and provides each step's [`Tick`](crate::Tick) (tag
    /// [`TICK`](crate::TICK)); [`Repeat`] keeps it looping. Reach `parallel`'s
    /// handles with `engine().parallel::<W>(id)`.
    pub fn add_paced<W: Block>(&mut self, label: &str, work: W, rate: f64) -> Result<WorkstreamId, ModuleError> {
        let every = crate::Every::new(rate, self.context.clock)
            .map_err(|err| -> ModuleError { format!("workstream {label:?}: {err}").into() })?;
        let workstream = Workstream::build(Phased::new(every, work, Repeat::default()).named(Phase::Begin, "pace"))?;
        self.add_workstream(label, workstream, Schedule::Thread)
    }

    /// Like [`add_paced`](Self::add_paced), **with an ECS**
    /// (docs/design/ecs.md): database load and database store run in the Parallel phase,
    /// around `parallel`, so query and store pins left unlinked in `parallel`
    /// reach the world (and delta pins, `DatabaseDelta`, other worlds). Returns the world too, to set up (spawn the
    /// first entities). A workstream built by hand gets one with
    /// `okami_ecs::phased`.
    pub fn add_paced_with_ecs<W: Block>(
        &mut self,
        label: &str,
        work: W,
        rate: f64,
    ) -> Result<(WorkstreamId, okami_ecs::Ecs), ModuleError> {
        let every = crate::Every::new(rate, self.context.clock)
            .map_err(|err| -> ModuleError { format!("workstream {label:?}: {err}").into() })?;
        let ecs = okami_ecs::Ecs::new();
        let workstream = Workstream::build(okami_ecs::phased(&ecs, every, work, Repeat::default()).named(Phase::Begin, "pace"))?;
        Ok((self.add_workstream(label, workstream, Schedule::Thread)?, ecs))
    }


    /// Add `block` to the **startup** workstream: it runs once, on the
    /// program's entry thread, after every module is configured and
    /// started and before any workstream thread starts. Every module's
    /// startup blocks are children of one root (labelled with the module's
    /// name), so they find each other **by tag** (`provides`/`requests`),
    /// and run in the order those links give. Outputs are usually
    /// `Option<T>` (`None`: not available). Results reach running
    /// workstreams by mail: an outbox requesting a tag an inbox there
    /// provides.
    ///
    /// A block that calls [`Io::fail`](okami_block::Io::fail) (or panics)
    /// fails its module, and the engine goes straight to shutdown.
    pub fn add_startup<B: Block>(&mut self, block: B) {
        let module = self.context.name.to_owned();
        self.startup.push(PhaseBlock { module, block: Box::new(block), type_name: std::any::type_name::<B>() });
    }

    /// Add `block` to the **shutdown** workstream: it runs once, on the
    /// program's entry thread, after every workstream thread has stopped
    /// and before the modules' [`stop`](Module::stop). Like startup blocks,
    /// they link by tag and run in that order. It runs even if startup
    /// didn't (a failure), so expect inputs to be `None`.
    pub fn add_shutdown<B: Block>(&mut self, block: B) {
        let module = self.context.name.to_owned();
        self.shutdown.push(PhaseBlock { module, block: Box::new(block), type_name: std::any::type_name::<B>() });
    }
}

impl<'a> std::ops::Deref for Configure<'a> {
    type Target = Context<'a>;
    fn deref(&self) -> &Context<'a> {
        &self.context
    }
}

/// What modules get in every phase: who they are, the project, the clock
/// and the shared block engine.
pub struct Context<'a> {
    pub(crate) name: &'a str,
    pub(crate) project: &'a Project,
    pub(crate) clock: Clock,
    pub(crate) engine: &'a Arc<Mutex<Engine>>,
    pub(crate) controllers: &'a Controllers,
}

impl<'a> Context<'a> {
    /// This instance's name (its `[modules.<name>]` key). Borrowed from the
    /// config, not from `self`, so `cx.add_workstream(cx.name(), ...)`
    /// compiles.
    pub fn name(&self) -> &'a str {
        self.name
    }

    pub fn project(&self) -> &'a Project {
        self.project
    }

    /// The project's `content/` folder.
    pub fn content_dir(&self) -> PathBuf {
        self.project.content_dir()
    }

    /// The one clock every thread stamps events with.
    pub fn clock(&self) -> Clock {
        self.clock
    }

    /// The game's controllers ([`Registry::controller`]), for a module that
    /// has the player's input.
    pub fn controllers(&self) -> &'a Controllers {
        self.controllers
    }

    /// Whether workstreams added with [`Schedule::Turn`] will be stepped in
    /// rounds, on one thread, rather than on threads of their own.
    pub fn takes_turns(&self) -> bool {
        self.project.engine().takes_turns()
    }

    /// The shared block engine, locked: add or rebuild workstreams, connect
    /// mailboxes, get handles and senders. Keep the guard short; never
    /// lock it from a real-time thread.
    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        lock(self.engine)
    }

    /// The shared block engine itself, for modules that keep changing their
    /// workstreams while running (the audio module's patch).
    pub fn shared_engine(&self) -> Arc<Mutex<Engine>> {
        self.engine.clone()
    }
}

/// Lock the engine, ignoring poisoning: what it guards is control-side
/// data that stays usable, and the show goes on.
pub(crate) fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

type Factory = Box<dyn Fn(&Settings) -> Result<Box<dyn Module>, ModuleError>>;

/// Module kinds by name: what `engine.modules` (or `kind = ...`) can ask
/// for. A project's app starts from [`Registry::builtin`] and adds its own:
///
/// ```ignore
/// let mut registry = okami_engine::Registry::builtin();
/// registry.add("pulse", |settings| Ok(Box::new(Pulse::new(settings.parse()?))));
/// okami_engine::main(registry)
/// ```
#[derive(Default)]
pub struct Registry {
    factories: BTreeMap<String, Factory>,
    configs: BTreeMap<String, ConfigInfo>,
    controllers: Controllers,
}

impl Registry {
    /// No modules.
    pub fn new() -> Self {
        Self::default()
    }

    /// The modules okami-engine provides: `audio`. (The window, `winit`, is in
    /// `okami-ui`: `okami_ui::register(&mut registry)`.)
    pub fn builtin() -> Self {
        let mut registry = Self::new();
        registry.add("audio", |settings| Ok(Box::new(AudioModule::new(AudioSettings::read(settings)?))));
        registry.configure("audio", ConfigInfo::new("Audio Settings").icon("unmute").about("The output device, and buses with their filters"));
        registry
    }

    /// Register (or replace) a module kind.
    pub fn add(
        &mut self,
        kind: &str,
        factory: impl Fn(&Settings) -> Result<Box<dyn Module>, ModuleError> + 'static,
    ) -> &mut Self {
        self.factories.insert(kind.to_owned(), Box::new(factory));
        self
    }

    /// Give the modules of `kind` a page in VS Code for their settings file
    /// (`config/<kind>.toml`) and its profiles: what's in it. Only for
    /// showing: the file and the profiles work the same without.
    ///
    /// ```
    /// # use okami_engine::{ConfigInfo, Registry};
    /// # let mut registry = Registry::new();
    /// registry.configure("pulse", ConfigInfo::new("Pulse Settings").icon("pulse").about("How fast it beats"));
    /// ```
    pub fn configure(&mut self, kind: &str, info: ConfigInfo) -> &mut Self {
        self.configs.insert(kind.to_owned(), info);
        self
    }

    /// The settings files that have a page ([`configure`](Self::configure)).
    pub fn config_pages(&self) -> Vec<ConfigPage> {
        self.configs.iter().map(|(kind, info)| info.page(kind)).collect()
    }

    /// What's in them, described.
    pub fn config_sections(&self) -> Vec<SettingsSection> {
        self.configs.iter().flat_map(|(kind, info)| info.sections(kind)).collect()
    }

    /// Add a block that turns the window's input into the game's signals,
    /// run beside the window (or the scene editor's viewport), labelled
    /// `label`, made by `make`. See [`Controller`](crate::Controller).
    pub fn controller<C: crate::Controller>(&mut self, label: &str, make: impl Fn() -> C + Send + Sync + 'static) -> &mut Self {
        self.controllers.add(label, make);
        self
    }

    pub fn controllers(&self) -> &Controllers {
        &self.controllers
    }

    pub fn kinds(&self) -> impl Iterator<Item = &str> {
        self.factories.keys().map(String::as_str)
    }

    pub(crate) fn create(&self, kind: &str, settings: &Settings) -> Result<Box<dyn Module>, ModuleError> {
        let factory = self.factories.get(kind).ok_or_else(|| {
            let known = self.kinds().collect::<Vec<_>>().join(", ");
            format!("no module kind {kind:?} is registered (known: {known})")
        })?;
        factory(settings)
    }
}
