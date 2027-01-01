//! # okami-engine
//!
//! The engine an okami **project** runs: built from **modules** (audio,
//! visuals, the project's own), each of which sets up workstreams in one
//! shared block engine at startup.
//!
//! ```text
//!  config/engine.toml ──▶ Registry ──▶ modules ──configure──▶ shared okami_block::Engine
//!   modules = [...]        (kinds)        │                     │ workstreams
//!                                         │ start / update      ▼
//!                                         │                  one thread each (Schedule::Thread, paced by Begin),
//!                                         ▼                  or the device's (audio)
//!                                      host thread: updates, garbage, → VS Code
//! ```
//!
//! - [`Project`]: the folder (`okami.toml`, `config/`, `content/`,
//!   `crates/`); [`create_project`] makes one from the template.
//! - [`Module`]: configure → start → update → stop, all on the host
//!   thread. Workstreams added with [`Configure::add_workstream`] each get
//!   a thread. (Later, a thread pool runs the graphs and these threads
//!   only control them; the audio workstream stays on the device's
//!   thread.) With `[engine] threads = false`, and in the browser, those
//!   that can take turns on the host thread instead ([`Schedule::Turn`]).
//! - **Startup and shutdown workstreams**: modules add blocks with
//!   [`Configure::add_startup`] / [`Configure::add_shutdown`]; they find
//!   each other by tag (e.g. the window: [`window::WINDOW`]) and run once
//!   on the entry thread, startup before the threads start, shutdown after
//!   they stop. Any failure skips the main loop.
//! - [`Registry`]: module kinds by name; [`Registry::builtin`] has
//!   `audio`. A project's app registers its own and calls [`main`].
//! - [`Runtime`]: does all of the above and connects to the VS Code
//!   extension (`okami-vscode`), which shows every workstream's graph.

mod config;
mod files;
mod module;
mod pace;
mod controllers;
pub mod input;
pub mod modules;
mod project;
mod runtime;
mod template;
#[cfg(target_arch = "wasm32")]
mod web;
pub mod window;
/// The debug visualizers turned on in VS Code, by tag.
pub use okami_vscode::visualizers;

#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::process::ExitCode;

pub use config::{ConfigFiles, ConfigInfo, PROFILES_DIR, PropertiesExt, config_file, config_of, infer_properties, overlay, profile_file};
pub use files::{Bundle, Files};
/// How a module's settings are described ([`ConfigInfo`]).
pub use okami_protocol::content::{PropertyEditor, PropertySchema, PropertyValue};
pub use controllers::{Controller, Controllers};
pub use module::{Configure, Context, HostLoop, Module, ModuleError, Registry, Schedule, Stage};
pub use project::{AUDIO_CONFIG, ENGINE_CONFIG, EngineConfig, MANIFEST, ModuleConfig, Project, ProjectError, RENDER_CONFIG, Settings};
pub use pace::{Every, TICK, Tick};
pub use runtime::{Host, ModuleFailure, Runtime, SHUTDOWN, STARTUP, StopHandle};
pub use template::{
    CreateError, OKAMI_FOLDER, OKAMI_REPOSITORY, SOURCE_VAR, create_project, find_okami_source, is_okami_source,
    okami_commit, project_okami,
};

/// The environment variable naming the project folder to run.
pub const PROJECT_VAR: &str = "OKAMI_PROJECT";

/// The environment variable naming a scene to start instead of the
/// project's `[modules.sim] scene`: a content path, or a file in its
/// `content/` folder by any path (VS Code's `${file}`: "launch the current
/// scene"). See [`Project::with_scene`].
pub const SCENE_VAR: &str = "OKAMI_SCENE";

/// Run a project until the process is stopped (Ctrl-C): the `main` of a
/// project's `app` crate.
///
/// The project is the folder given as the first argument, else
/// `OKAMI_PROJECT`, else the one containing the current directory (so
/// `cargo run -p app` works from anywhere in the project).
///
/// In the browser it's the [`Bundle`] `okami.bundle` beside the page,
/// starting the scene `?scene=` names in the page's address, if any. This
/// returns at once there, before it's downloaded.
#[cfg(target_arch = "wasm32")]
pub fn main(registry: Registry) -> ExitCode {
    start_logging();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(err) = web::run_page(registry).await {
            log::error!("the project didn't start: {err}");
            web::show(&format!("The game didn't start.\n{err}"));
        }
    });
    ExitCode::SUCCESS
}

/// Run a project until the process is stopped (Ctrl-C): the `main` of a
/// project's `app` crate.
///
/// The project is the folder given as the first argument, else
/// `OKAMI_PROJECT`, else the one containing the current directory (so
/// `cargo run -p app` works from anywhere in the project). In the browser,
/// it's downloaded instead (docs/design/web.md, step 4).
#[cfg(not(target_arch = "wasm32"))]
pub fn main(registry: Registry) -> ExitCode {
    let start = std::env::args_os()
        .nth(1)
        .or_else(|| std::env::var_os(PROJECT_VAR))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    run_project(&start, registry)
}

/// Run the project containing `start` until the process is stopped: what
/// [`main`] does once it knows where. For programs that know their
/// project (examples).
pub fn run_project(start: &std::path::Path, registry: Registry) -> ExitCode {
    start_logging();
    let project = match Project::find(start) {
        Ok(project) => match std::env::var_os(SCENE_VAR).filter(|s| !s.is_empty()) {
            Some(scene) => project.with_scene(std::path::Path::new(&scene)),
            None => Ok(project),
        },
        Err(err) => Err(err),
    };
    let project = match project {
        Ok(project) => project,
        Err(err) => {
            #[cfg(target_arch = "wasm32")]
            log::error!("{err}");
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    log::info!("{}: starting ({})", project.name(), project.root().display());
    if let Some(scene) = std::env::var_os(SCENE_VAR).filter(|s| !s.is_empty()) {
        log::info!("{SCENE_VAR}: starting {}", scene.to_string_lossy());
    }
    run(project, &registry)
}

/// Log to stderr (`RUST_LOG`; `info` unless it says), or in the browser to
/// its console, panics too. Set up already (a second run in one process): kept.
fn start_logging() {
    #[cfg(target_arch = "wasm32")]
    web::log_to_console();
    #[cfg(not(target_arch = "wasm32"))]
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).try_init();
}

/// Run `project` until it stops: [`run_project`] once it's loaded, for a
/// project that doesn't come from a folder ([`Project::in_memory`]).
///
/// In the browser it returns at once, with the engine running: the page's
/// own loop steps it from then on (docs/design/web.md).
pub fn run(project: Project, registry: &Registry) -> ExitCode {
    start_logging();
    let runtime = Runtime::start(project, registry);
    #[cfg(target_arch = "wasm32")]
    {
        runtime.spawn();
        ExitCode::SUCCESS
    }
    #[cfg(not(target_arch = "wasm32"))]
    report(runtime.run())
}

#[cfg(not(target_arch = "wasm32"))]
fn report(failures: Vec<ModuleFailure>) -> ExitCode {
    if failures.is_empty() {
        return ExitCode::SUCCESS;
    }
    eprintln!("error: the engine didn't run (shut down instead):");
    for failure in &failures {
        eprintln!("  {failure}");
    }
    ExitCode::FAILURE
}
