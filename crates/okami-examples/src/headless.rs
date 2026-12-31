//! A project rendered without a window, for golden-image tests: the real
//! `content` and `sim` modules (the game's blocks in the sim), and a render
//! workstream drawing into an offscreen target, all stepped on this thread
//! in the engine's rounds (`threads = false`, docs/design/web.md: sim,
//! content, render), at a fixed sim step.
//!
//! The project's `config/engine.toml` is used as it is, but for:
//! - the modules: only `content` and `sim` (no window, no audio; the
//!   render workstream is added here, offscreen, and a `ui` one, its input
//!   given by [`Headless::input`] and [`Headless::key`], with the game's controllers);
//! - content: built into `out`;
//! - the sim: `fixed_dt` of 1/60 s (a step a round), two deltas.

use std::{cell::RefCell, path::Path, rc::Rc, sync::Arc};

use okami_block::{MailSender, Message, Tag, Workstream};
use okami_core::{InputEvent, Key, KeyEvent, Modifiers, Timestamp, WindowEvent, WindowEventKind};
use okami_ecs::Ecs;
use okami_engine::{Configure, Module, ModuleConfig, ModuleError, Project, Registry, Runtime, Schedule, Settings, Stage};
use okami_sim::{TIMING, Timing};
use okami_ui::winit::Ui;
use okami_visual::{Gpu, OffscreenTarget, Passes, RenderSceneGlobals, Target, runtime::RenderSettings, wgpu};

use crate::GameFn;

/// The sim's step: frames at 60 per second.
pub const STEP: f64 = 1.0 / 60.0;

/// How many rounds (sim, content, render) to wait for the scene to reach
/// the time asked for, before giving up: its loading, then its time.
const MAX_ROUNDS: usize = 2000;

/// Rendered pixels: RGBA8, sRGB, rows top-down.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Render the project `name` with `game`'s blocks, offscreen at
/// `width` × `height`, at scene time `time` (seconds since its scene was
/// made), building its content into `out`.
pub fn render(name: &str, game: GameFn, time: f64, size: (u32, u32), out: &Path) -> Result<Image, String> {
    render_project(&crate::project_dir(name), game, time, size, out)
}

/// [`render`] for the project in `dir`, anywhere (a game's own project:
/// its snapshots and tests). `OKAMI_SCENE` starts another scene than its own.
pub fn render_project(
    dir: &Path,
    game: impl Fn(&mut okami_sim::Game<'_>) -> Result<(), okami_engine::ModuleError> + 'static,
    time: f64,
    (width, height): (u32, u32),
    out: &Path,
) -> Result<Image, String> {
    play_project(dir, game, |_| {}, time, (width, height), out, |_, _| {})
}

/// [`render_project`], played: with its `controllers`, and before each step
/// `play` called with the scene's time, to press keys ([`Headless::key`]) or
/// look at the sim.
pub fn play_project(
    dir: &Path,
    game: impl Fn(&mut okami_sim::Game<'_>) -> Result<(), okami_engine::ModuleError> + 'static,
    controllers: impl Fn(&mut Registry),
    time: f64,
    (width, height): (u32, u32),
    out: &Path,
    mut play: impl FnMut(&Headless, f64),
) -> Result<Image, String> {
    let mut headless = Headless::start_at(dir, game, controllers, (width, height), out, Pace::Rounds { step: STEP, deltas: 2 })?;
    let mut reached = false;
    for _ in 0..MAX_ROUNDS {
        if let Some(time) = headless.time() {
            play(&headless, time);
        }
        headless.round()?;
        if headless.time().is_some_and(|t| t >= time - 1e-4) {
            reached = true;
            break;
        }
    }
    if !reached {
        return Err(format!(
            "the scene's time never reached {time} s in {MAX_ROUNDS} steps (at {:?}): did its scene load?",
            headless.time()
        ));
    }

    let pixels = headless.pixels()?;
    headless.runtime.shut_down();
    Ok(Image { width, height, pixels })
}

/// When a [`Headless`] project's sim steps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pace {
    /// Once a round, `step` seconds long ([`STEP`], usually), with this many
    /// deltas passed between the sim and the renderer: the same rounds give
    /// the same pictures.
    Rounds { step: f64, deltas: i64 },
    /// This many times a second by the clock ([`Timing::Fixed`]),
    /// however often there's a round.
    Ticks(f64),
}

/// A project running without a window or threads: the engine's own rounds
/// (docs/design/web.md), its renderer drawing offscreen.
pub struct Headless {
    runtime: Runtime,
    gpu: Gpu,
    offscreen: Arc<OffscreenTarget>,
    scene: Ecs,
    sim: Ecs,
    input: MailSender<InputEvent>,
}

impl Headless {
    /// Start the project in `dir`, building its content into `out`, with
    /// `deltas` deltas passed between the sim and the renderer.
    pub fn start(
        dir: &Path,
        game: impl Fn(&mut okami_sim::Game<'_>) -> Result<(), ModuleError> + 'static,
        (width, height): (u32, u32),
        out: &Path,
        deltas: i64,
    ) -> Result<Self, String> {
        Self::start_at(dir, game, |_| {}, (width, height), out, Pace::Rounds { step: STEP, deltas })
    }

    /// [`start`](Self::start), its sim stepping at `pace`, with the
    /// `controllers` the game registers.
    pub fn start_at(
        dir: &Path,
        game: impl Fn(&mut okami_sim::Game<'_>) -> Result<(), ModuleError> + 'static,
        controllers: impl Fn(&mut Registry),
        size: (u32, u32),
        out: &Path,
        pace: Pace,
    ) -> Result<Self, String> {
        Self::start_with(dir, game, controllers, size, out, pace, None)
    }

    /// [`start_at`](Self::start_at), hosting or joining over the real network as
    /// `network` says (`[modules.network]`): its workstreams on threads of their own.
    /// Once the network tells the sim to tick, it does by the clock, not by the round.
    pub fn start_networked(
        dir: &Path,
        game: impl Fn(&mut okami_sim::Game<'_>) -> Result<(), ModuleError> + 'static,
        controllers: impl Fn(&mut Registry),
        size: (u32, u32),
        out: &Path,
        network: toml::Table,
    ) -> Result<Self, String> {
        Self::start_with(dir, game, controllers, size, out, Pace::Rounds { step: STEP, deltas: 2 }, Some(network))
    }

    fn start_with(
        dir: &Path,
        game: impl Fn(&mut okami_sim::Game<'_>) -> Result<(), ModuleError> + 'static,
        controllers: impl Fn(&mut Registry),
        (width, height): (u32, u32),
        out: &Path,
        pace: Pace,
        network: Option<toml::Table>,
    ) -> Result<Self, String> {
        let mut project = Project::load(dir).map_err(|err| err.to_string())?;
        // Another scene than the project's, as `okami_engine::main` does.
        if let Some(scene) = std::env::var_os(okami_engine::SCENE_VAR).filter(|s| !s.is_empty()) {
            project = project.with_scene(Path::new(&scene)).map_err(|err| err.to_string())?;
        }
        let mut config = project.engine().clone();
        config.vscode = None;
        config.threads = false;
        // The render module isn't run (the harness draws offscreen), but its
        // settings are the project's, as in a window.
        let render_settings = match config.modules.iter().find(|m| m.kind == "render") {
            Some(module) => module.settings.parse::<RenderSettings>().map_err(|err| format!("config/render.toml: {err}"))?,
            None => RenderSettings::default(),
        };
        config.modules.retain(|m| m.kind == "content" || m.kind == "sim");
        for module in &mut config.modules {
            let mut table = module.settings.table().clone();
            match module.kind.as_str() {
                "content" => {
                    table.insert("out".into(), out.to_string_lossy().into_owned().into());
                    table.insert("build".into(), true.into());
                }
                _ => {
                    // A step a round, whatever the project's: a picture mustn't
                    // depend on how long a round took.
                    table.remove("fixed_dt");
                    match pace {
                        Pace::Rounds { step, deltas } => {
                            table.insert("fixed_dt".into(), step.into());
                            table.insert("deltas".into(), deltas.into());
                        }
                        Pace::Ticks(_) => {}
                    }
                }
            }
            module.settings = Settings::new(table);
        }
        let offscreen_render = ModuleConfig { name: OFFSCREEN.into(), kind: OFFSCREEN.into(), settings: Settings::default() };
        config.modules.push(offscreen_render);
        if let Some(table) = network {
            config.modules.push(ModuleConfig { name: "network".into(), kind: "network".into(), settings: Settings::new(table) });
        }
        // First in a round, as the window's.
        config.modules.insert(0, ModuleConfig { name: HAND.into(), kind: HAND.into(), settings: Settings::default() });
        let project = Project::in_memory(project.root(), project.name(), config);

        let gpu = Gpu::new_blocking(Gpu::create_instance(), None).map_err(|err| format!("no GPU adapter: {err}"))?;
        let offscreen = Arc::new(OffscreenTarget::new(&gpu, width, height, wgpu::TextureFormat::Rgba8UnormSrgb));
        let scene = Ecs::new();

        let mut registry = Registry::new();
        controllers(&mut registry);
        let hand = Rc::new(RefCell::new(None));
        let given = hand.clone();
        registry.add(HAND, move |_| Ok(Box::new(Hand { input: given.clone() })));
        okami_content::register(&mut registry);
        okami_net::register(&mut registry);
        // For its components (scene files); its `render` module isn't used.
        okami_visual::register(&mut registry);
        // The sim's world, as it's made.
        let sim = Rc::new(RefCell::new(Ecs::new()));
        let made = sim.clone();
        okami_sim::register_with_game(&mut registry, move |g| {
            *made.borrow_mut() = g.ecs().clone();
            game(g)
        });
        let render =
            Offscreen { gpu: gpu.clone(), target: offscreen.clone(), scene: scene.clone(), settings: render_settings };
        registry.add(OFFSCREEN, move |_| Ok(Box::new(render.clone())));

        let mut runtime = Runtime::start(project, &registry);
        runtime.startup();
        if let Some(failure) = runtime.failed().first() {
            return Err(failure.to_string());
        }
        let sim = sim.borrow().clone();
        let input = hand.borrow_mut().take().ok_or("no input")?;
        let headless = Self { runtime, gpu, offscreen, scene, sim, input };
        let kind = WindowEventKind::Resized { width, height };
        headless.input(InputEvent::Window(WindowEvent { time: Timestamp::default(), kind }));
        if let Pace::Ticks(rate) = pace {
            headless.set_timing(Timing::Fixed { rate: Some(rate) })?;
        }
        Ok(headless)
    }

    /// Time the sim's steps so from the next round on, as a game that joins or
    /// leaves a server does.
    pub fn set_timing(&self, timing: Timing) -> Result<(), String> {
        self.send(TIMING, timing)
    }

    /// Mail to the inbox providing `tag`, as another workstream sends it.
    pub fn send<T: Message>(&self, tag: Tag<T>, mail: T) -> Result<(), String> {
        let engine = self.runtime.engine().lock().unwrap_or_else(|p| p.into_inner());
        engine.sender_tag(tag).map_err(|err| err.to_string())?.send(mail);
        Ok(())
    }

    /// The player's input, as the window's: heard in the next round.
    pub fn input(&self, event: InputEvent) {
        self.input.send(event);
    }

    /// `key` pressed, or let go.
    pub fn key(&self, key: Key, pressed: bool) {
        let (time, modifiers) = (Timestamp::default(), Modifiers::NONE);
        self.input(InputEvent::Key(KeyEvent { time, key, pressed, repeat: false, modifiers }));
    }

    /// One frame: the sim's step, content, the frame drawn. An error if a
    /// block failed.
    pub fn round(&mut self) -> Result<(), String> {
        self.round_by(|_| {})
    }

    /// [`round`](Self::round), telling `stepped` each workstream's label once its turn is over.
    pub fn round_by(&mut self, stepped: impl FnMut(&str)) -> Result<(), String> {
        self.runtime.round_by(stepped);
        match self.runtime.round_failures().next() {
            Some(failure) => Err(format!("{}: {}", failure.path, failure.message)),
            None => Ok(()),
        }
    }

    /// The scene's time in the frame last drawn (`None`: no scene yet).
    pub fn time(&self) -> Option<f64> {
        let world = self.scene.world();
        let scene = *world.storage::<RenderSceneGlobals>()?.entities().first()?;
        world.shown::<RenderSceneGlobals>(scene).map(|globals| globals.time)
    }

    /// The frame last drawn: RGBA8, sRGB, rows top-down.
    pub fn pixels(&self) -> Result<Vec<u8>, String> {
        self.offscreen.read_pixels(&self.gpu).map_err(|err| format!("reading the image back: {err}"))
    }

    /// The sim's world, to look at or go back between rounds
    /// ([`okami_ecs::World::snapshot`]).
    pub fn sim(&self) -> &Ecs {
        &self.sim
    }

    /// The renderer's world: the scene it last drew, and the GPU's assets.
    pub fn scene(&self) -> &Ecs {
        &self.scene
    }
}

/// The harness's window, which is none: its name and kind.
const HAND: &str = "hand";

/// The window's `ui` workstream, with the game's controllers, its input given
/// by hand.
struct Hand {
    input: Rc<RefCell<Option<MailSender<InputEvent>>>>,
}

impl Module for Hand {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let ui = Workstream::build(Ui::new(cx.controllers().clone()))?;
        let id = cx.add_workstream(okami_ui::winit::WORKSTREAM, ui, Schedule::Turn(Stage::Simulate))?;
        let engine = cx.engine();
        let window = engine.root::<Ui>(id)?.window;
        let input = engine.get(window)?.input;
        *self.input.borrow_mut() = Some(engine.sender(input)?);
        Ok(())
    }
}

/// The harness's render module: its name and kind.
const OFFSCREEN: &str = "offscreen";

/// Draws into an image, at the renderer's place in the round.
#[derive(Clone)]
struct Offscreen {
    gpu: Gpu,
    target: Arc<OffscreenTarget>,
    scene: Ecs,
    settings: RenderSettings,
}

impl Module for Offscreen {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let target = Target::offscreen(self.gpu.clone(), self.target.clone());
        let root = okami_visual::runtime::root(&self.scene, target, Passes::ALL, &self.settings);
        cx.add_workstream("render", Workstream::build(root)?, Schedule::Turn(Stage::Draw))?;
        Ok(())
    }
}
