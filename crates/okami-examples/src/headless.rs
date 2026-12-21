//! A project rendered without a window, for golden-image tests: the real
//! `content` and `sim` modules (the game's blocks in the sim), and a render
//! workstream drawing into an offscreen target, all stepped by hand on
//! this thread, in turn (content, sim, render), at a fixed sim step.
//!
//! The project's `config/engine.toml` is used as it is, but for:
//! - the modules: only `content` and `sim` (no window, no audio; the
//!   render workstream is added here, offscreen);
//! - content: built into `out`, stepped without pacing;
//! - the sim: `fixed_dt` of 1/60 s, two deltas.

use std::{path::Path, sync::Arc};

use okami_block::Workstream;
use okami_ecs::Ecs;
use okami_engine::{Project, Runtime, Settings};
use okami_visual::{Gpu, OffscreenTarget, Passes, RenderSceneGlobals, Target, runtime::RenderSettings, wgpu};

use crate::GameFn;

/// The sim's step: frames at 60 per second.
pub const STEP: f64 = 1.0 / 60.0;

/// How many rounds (content, sim, render) to wait for the scene to reach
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
    let mut project = Project::load(dir).map_err(|err| err.to_string())?;
    // Another scene than the project's, as `okami_engine::main` does.
    if let Some(scene) = std::env::var_os(okami_engine::SCENE_VAR).filter(|s| !s.is_empty()) {
        project = project.with_scene(Path::new(&scene)).map_err(|err| err.to_string())?;
    }
    let mut config = project.engine().clone();
    config.vscode = None;
    // The render module isn't run (the harness draws offscreen), but its
    // settings are the project's, as in a window.
    let render_settings = match config.modules.iter().find(|m| m.kind == "render") {
        Some(module) => module.settings.parse::<RenderSettings>().map_err(|err| format!("[modules.render]: {err}"))?,
        None => RenderSettings::default(),
    };
    config.modules.retain(|m| m.kind == "content" || m.kind == "sim");
    for module in &mut config.modules {
        let mut table = module.settings.table().clone();
        match module.kind.as_str() {
            "content" => {
                table.insert("out".into(), out.to_string_lossy().into_owned().into());
                table.insert("build".into(), true.into());
                // Stepped by hand: no pacing to wait for.
                table.insert("rate".into(), 1.0e6.into());
            }
            _ => {
                table.insert("fixed_dt".into(), STEP.into());
                table.insert("deltas".into(), 2.into());
            }
        }
        module.settings = Settings::new(table);
    }
    let project = Project::in_memory(project.root(), project.name(), config);

    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    // For its components (scene files); its `render` module isn't used.
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, game);
    let mut runtime = Runtime::start(project, &registry);
    if let Some(failure) = runtime.failed().first() {
        return Err(failure.to_string());
    }

    let gpu = Gpu::new_blocking(Gpu::create_instance(), None).map_err(|err| format!("no GPU adapter: {err}"))?;
    let offscreen = Arc::new(OffscreenTarget::new(&gpu, width, height, wgpu::TextureFormat::Rgba8UnormSrgb));
    let scene = Ecs::new();
    let target = Target::offscreen(gpu.clone(), offscreen.clone());
    let root = okami_visual::runtime::root(&scene, target, Passes::ALL, &render_settings);
    let render = Workstream::build(root).map_err(|err| err.to_string())?;

    let mut workstreams = {
        let mut engine = runtime.engine().lock().unwrap_or_else(|p| p.into_inner());
        engine.add("render", render);
        let mut take = |label: &str| {
            let id = engine.workstreams().find(|(_, l)| *l == label).map(|(id, _)| id);
            id.and_then(|id| engine.take(id)).ok_or_else(|| format!("no {label} workstream"))
        };
        [take("content")?, take(okami_sim::WORKSTREAM)?, take("render")?]
    };

    let scene_time = || scene.world().storage::<RenderSceneGlobals>()?.iter().next().map(|(_, g)| g.time);
    let mut reached = false;
    for _ in 0..MAX_ROUNDS {
        for workstream in &mut workstreams {
            workstream.step();
        }
        if let Some(failure) = workstreams.iter().flat_map(Workstream::failures).next() {
            return Err(format!("{}: {}", failure.path, failure.message));
        }
        if scene_time().is_some_and(|t| t >= time - 1e-4) {
            reached = true;
            break;
        }
    }
    if !reached {
        return Err(format!(
            "the scene's time never reached {time} s in {MAX_ROUNDS} steps (at {:?}): did its scene load?",
            scene_time()
        ));
    }

    let pixels = offscreen.read_pixels(&gpu).map_err(|err| format!("reading the image back: {err}"))?;
    drop(workstreams);
    runtime.shut_down();
    Ok(Image { width, height, pixels })
}
