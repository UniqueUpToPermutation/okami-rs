//! # okami-editor
//!
//! The scene editor's **helper** (docs/design/scene-editor.md): the
//! project's own program, started by the VS Code scene editor with
//! [`EDITOR_VAR`] set, drawing the scene being edited. A project's app
//! calls [`main`] instead of `okami_engine::main`: without the variable, it
//! runs the project as ever.
//!
//! In editor mode it runs the project's `content` and `sim` modules (so the
//! game's components are registered, and what the scene names loads from
//! the project's content), but not the sim's steps: **the game is paused**
//! until ▶ (its `audio` too, for that). The scene comes as text from the editor (saved or not), is
//! placed in the world of the editor's workstream (an ECS workstream of
//! blocks, [`blocks`], on the play's world: docs/design/editor-blocks.md)
//! and drawn offscreen through the editor's orbit camera, the move gizmo
//! over it. JSON lines: commands on stdin, events and frames (JPEG) on
//! stdout ([`okami_protocol::scene`]).
//!
//! ```text
//!  main thread  the runtime's host loop: module updates (the engine to VS Code), until `quit`
//!  content      the project's (its own thread)
//!  editor       commands → the scene; frames asked for when due, the gizmo over each (blocks)
//!  render       the renderer, offscreen; each frame read back (viewport)
//!  vscode-link  commands in, events out, the engine to VS Code (okami-preview's)
//!  encode       frames as JPEG, mailed to the link
//!  stdin        reads stdin, mails the link
//! ```
//!
//! Everything but the main thread is a workstream (the `editor` module,
//! [`EditorModule`]), run by okami-engine's `Runtime` as a game's are.
//! [`Session`] is the same workstreams, the editor and the renderer
//! stepped by hand (tests).

pub mod blocks;
mod camera;
mod gizmo;
mod input;
mod module;
pub mod pictures;
pub mod scene;
pub mod thumbnails;

use std::{
    collections::BTreeMap,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};

use okami_block::{Engine, MailReceiver, MailSender};
use okami_ecs::{Ecs, Entity, World};
use okami_engine::{ConfigFiles, EngineConfig, ModuleConfig, Project, Registry, Runtime, Settings};
use okami_preview::vscode_link::{ErrorLog, VsCodeMail, Threads};
use okami_protocol::scene::{CsgMode, Pointer, SceneCommand, SceneEvent, ShownLayer, Snap, TabCommand, TabEvent};
use okami_visual::{PlacedCamera, glam::Vec3, runtime::RenderSettings};

pub use blocks::{AwaitEditor, EditorBegin, EditorEnd, EditorParallel, EditorRoot, Pace, PublishFrame};
pub use camera::OrbitCamera;
pub use gizmo::{Gizmo, Handle};
pub use module::{EditorHandles, EditorIo, EditorLook, EditorRun, EditorModule, SIZE, add_editor};
pub use thumbnails::THUMBNAILS_VAR;

/// Rendered pixels: RGBA8, sRGB, rows top-down.
pub type Image = okami_preview::Image;
pub use okami_preview::viewport::{MAX_SIZE, Readback, Viewport};
pub use okami_protocol::scene::GizmoMode;

/// Set (to the scene's path, shown in VS Code): run as the scene editor's
/// helper, not the project.
pub const EDITOR_VAR: &str = "OKAMI_EDITOR";

/// Set to `settings`: print what its modules' settings files have
/// (`Registry::configure`) as one JSON line, `{"type":"settings","settings":[...],"configs":[...]}`, and exit,
/// running nothing. VS Code's Project Settings asks this when no scene
/// editor has described them yet. Checked before [`EDITOR_VAR`]: the
/// extension sets both, so an app built before this mode existed starts
/// as the helper (whose `ready` carries the same list), never as the game.
pub const DESCRIBE_VAR: &str = "OKAMI_DESCRIBE";

/// A project app's `main`: the settings' description if [`DESCRIBE_VAR`]
/// is set, the scene editor's helper if [`EDITOR_VAR`] is, else the
/// project, as `okami_engine::main` runs it.
pub fn main(registry: Registry) -> ExitCode {
    let start = || {
        std::env::args_os()
            .nth(1)
            .or_else(|| std::env::var_os(okami_engine::PROJECT_VAR))
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    };
    if let Ok(what) = std::env::var(DESCRIBE_VAR) {
        return describe(&start(), &what, &registry);
    }
    if std::env::var_os(THUMBNAILS_VAR).is_some() {
        return run_thumbnails(&start(), registry);
    }
    match std::env::var(EDITOR_VAR) {
        Ok(scene) => run_editor(&start(), registry, &scene),
        Err(_) => okami_engine::main(registry),
    }
}

/// [`main`] for a program that knows its project (examples).
pub fn run_project(start: &Path, registry: Registry) -> ExitCode {
    if let Ok(what) = std::env::var(DESCRIBE_VAR) {
        return describe(start, &what, &registry);
    }
    if std::env::var_os(THUMBNAILS_VAR).is_some() {
        return run_thumbnails(start, registry);
    }
    match std::env::var(EDITOR_VAR) {
        Ok(scene) => run_editor(start, registry, &scene),
        Err(_) => okami_engine::run_project(start, registry),
    }
}

/// [`DESCRIBE_VAR`]'s mode: what `what` names, of the project containing
/// `start`, as one JSON line on stdout: `settings` (its live settings), or
/// `brush_types` (its game's content brush types, with their properties'
/// defaults: `registry`'s content and sim modules configured).
pub fn describe(start: &Path, what: &str, registry: &Registry) -> ExitCode {
    let project = match Project::find(start) {
        Ok(project) => project,
        Err(err) => {
            eprintln!("error: the project couldn't be described: {err}");
            return ExitCode::FAILURE;
        }
    };
    let line = match what {
        "settings" => describe_settings(registry),
        "brush_types" => match describe_brush_types(&project, registry) {
            Ok(line) => line,
            Err(err) => {
                eprintln!("error: the game's brush types couldn't be described: {err}");
                return ExitCode::FAILURE;
            }
        },
        _ => {
            eprintln!("error: {DESCRIBE_VAR}={what}: only `settings` and `brush_types` can be described");
            return ExitCode::FAILURE;
        }
    };
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// The settings description line for a project configured by `config`.
fn describe_settings(registry: &Registry) -> String {
    // `json!` builds a `serde_json::Value` from JSON-like syntax; the
    // sections are `Serialize` (they go in `ready` too), so they nest as-is.
    serde_json::json!({ "type": "settings", "settings": registry.config_sections(), "configs": registry.config_pages() }).to_string()
}

/// The game's content brush types, as one line (`{ type: "brush_types",
/// types: [{ name, grid, properties, layer_fields }], face_types, collision_layers }`;
/// `face_types` the CSG face brush types, the same shape, `grid` `"faces"`): the project's content and sim
/// modules configured (the sim paused, without Play or a scene: nothing
/// runs), which has the game register them.
fn describe_brush_types(project: &Project, registry: &Registry) -> Result<String, String> {
    let mut config: EngineConfig = project.engine().clone();
    // Content too: a game may load assets as it registers (they're only
    // asked for: nothing steps). Not built: what's built is enough.
    config.modules.retain(|m| m.kind == "content" || m.kind == "sim");
    if !config.modules.iter().any(|m| m.kind == "sim") {
        return Err("the project has no sim module".into());
    }
    for module in &mut config.modules {
        let table = module.settings.table_mut();
        if module.kind == "content" {
            table.insert("build".into(), false.into());
        } else {
            table.remove("scene");
            table.insert("paused".into(), true.into());
            table.insert("play".into(), false.into());
        }
    }
    let project = Project::in_memory(project.root(), project.name(), config).without_vscode();
    let mut runtime = okami_engine::Runtime::start(project, registry);
    let failed: Vec<String> = runtime.failed().iter().map(|f| f.to_string()).collect();
    runtime.shut_down();
    if !failed.is_empty() {
        return Err(failed.join("; "));
    }
    let types = okami_sim::brush::registered_content_types();
    let face_types = okami_sim::registered_face_types();
    // Declared by the sim module as it was configured.
    let layers = collision_layers();
    Ok(serde_json::json!({ "type": "brush_types", "types": types, "face_types": face_types, "collision_layers": layers }).to_string())
}

/// Errors logged (by the renderer) go to the editor.
static ERRORS: ErrorLog = ErrorLog::new();

/// The helper, on stdin and stdout, until stdin closes or the editor says
/// `quit`.
pub fn run_editor(start: &Path, registry: Registry, scene: &str) -> ExitCode {
    log::set_logger(&ERRORS).ok();
    log::set_max_level(log::LevelFilter::Warn);
    let input = Box::new(std::io::BufReader::new(std::io::stdin()));
    run_helper(start, registry, scene, None, Some(input), Box::new(std::io::stdout()))
}

/// The helper with commands read from `input` (`None`: nothing reads)
/// and everything said written to `output`, until `quit` (or `input`
/// ends); content built into `out` if given (tests), else where its
/// settings say. Runs the project's `content`, its `sim` paused (the
/// game's components registered) and the [`EditorModule`] in a `Runtime`.
pub fn run_helper(
    start: &Path,
    registry: Registry,
    scene: &str,
    out: Option<&Path>,
    input: Option<Box<dyn BufRead + Send>>,
    output: Box<dyn Write + Send>,
) -> ExitCode {
    let (project, clear_color, render, configs) = match editor_project(start, &registry, out, true) {
        Ok(found) => found,
        Err(message) => {
            eprintln!("error: the scene editor's helper didn't start: {message}");
            return ExitCode::FAILURE;
        }
    };
    let quit = Arc::new(AtomicBool::new(false));
    let app = format!("{} · scene editor · {scene}", project.name());
    let io = EditorIo { input, output, app, scene: scene.to_owned(), clear_color, render, configs, quit: quit.clone(), thumbnails: None };
    run_module(project, registry, io, "the scene editor's helper")
}

/// Where `project`'s content is compiled to.
pub(crate) fn compiled_content(project: &okami_engine::Project) -> Result<std::path::PathBuf, String> {
    let content = project.engine().modules.iter().find(|m| m.kind == "content");
    let settings = content.map_or_else(|| Ok(okami_content::ContentSettings::default()), |m| m.settings.parse::<okami_content::ContentSettings>());
    let settings = settings.map_err(|err| format!("[modules.content]: {err}"))?;
    Ok(project.root().join(settings.out))
}

/// [`THUMBNAILS_VAR`]'s mode ([`thumbnails`]): the thumbnails of every
/// scene of the project's content folder drawn as the game draws them
/// (its brushes, its in-editor blocks), into
/// `<out>/@thumbnails/game/`; what it did printed, as `okami-thumbnails`
/// prints it.
pub fn run_thumbnails(start: &Path, registry: Registry) -> ExitCode {
    log::set_logger(&ERRORS).ok();
    log::set_max_level(log::LevelFilter::Warn);
    let (project, clear_color, render, configs) = match editor_project(start, &registry, None, false) {
        Ok(found) => found,
        Err(message) => {
            eprintln!("error: the scene thumbnails weren't drawn: {message}");
            return ExitCode::FAILURE;
        }
    };
    let out = match compiled_content(&project) {
        Ok(out) => out,
        Err(err) => {
            eprintln!("error: the scene thumbnails weren't drawn: {err}");
            return ExitCode::FAILURE;
        }
    };
    let report = Arc::new(Mutex::new(okami_preview::thumbnails::Report::default()));
    let run = thumbnails::ThumbnailRun {
        content: project.content_dir(),
        out,
        stamp: app_stamp(),
        report: report.clone(),
    };
    let quit = Arc::new(AtomicBool::new(false));
    let app = format!("{} · scene thumbnails", project.name());
    let io = EditorIo {
        input: None,
        output: Box::new(std::io::sink()),
        app,
        scene: String::new(),
        clear_color,
        render,
        configs,
        quit,
        thumbnails: Some(run),
    };
    let code = run_module(project, registry, io, "the scene thumbnails");
    let report = report.lock().unwrap_or_else(|p| p.into_inner()).clone();
    for path in &report.drawn {
        println!("  drew     {path}");
    }
    for (path, why) in &report.failed {
        eprintln!("  failed   {path}: {why}");
    }
    println!("{} drawn, {} up to date, {} removed, {} failed", report.drawn.len(), report.kept, report.removed, report.failed.len());
    code
}

/// The app's build, for the scene thumbnails' keys (what brushes make is
/// the game's code): its executable's size and time.
fn app_stamp() -> String {
    let meta = std::env::current_exe().and_then(std::fs::metadata);
    let time = |m: &std::fs::Metadata| m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs());
    match meta {
        Ok(meta) => format!("{}-{}", meta.len(), time(&meta).unwrap_or(0)),
        Err(_) => "unknown".into(),
    }
}

/// Run `project` with the [`EditorModule`] talking through `io` until
/// it's told to quit (`io.quit`); `what` names it in errors.
fn run_module(project: Project, mut registry: Registry, io: EditorIo, what: &str) -> ExitCode {
    let quit = io.quit.clone();
    registry.add(module::KIND, EditorModule::factory(io));
    let mut config = project.engine().clone();
    config.modules.push(ModuleConfig { name: module::KIND.into(), kind: module::KIND.into(), settings: Settings::default() });
    let project = Project::in_memory(project.root(), project.name(), config).without_vscode();

    let mut runtime = Runtime::start(project, &registry);
    if runtime.failed().is_empty() && runtime.startup() {
        let period = runtime.update_period();
        while !quit.load(Ordering::SeqCst) && !runtime.finished() {
            let began = Instant::now();
            runtime.update();
            thread::sleep(period.saturating_sub(began.elapsed()));
        }
    }
    runtime.shut_down();
    let failures = runtime.failed();
    for failure in failures {
        eprintln!("error: {what}: {failure}");
    }
    if failures.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// The project containing `start` in editor mode: its `content` (built
/// first, into `out` if given) and its `sim`, paused (configured, so the
/// game registers its components, but never run), the sim's scene
/// left out (the scene is the editor's); never connecting to VS Code
/// itself (the helper speaks through its pipes). And the sim's
/// `clear_color` and the render module's settings (`config/render.toml`:
/// its shadows), for the editor's view to draw as the game does.
///
/// With `sound`, its `audio` too, for Play to be heard.
fn editor_project(start: &Path, registry: &Registry, out: Option<&Path>, sound: bool) -> Result<(Project, [f32; 3], RenderSettings, EditorConfigs), String> {
    let project = Project::find(start).map_err(|err| err.to_string())?;
    let mut config: EngineConfig = project.engine().clone();
    let configs = EditorConfigs::new(&project, registry)?;
    let render = configs.render()?;
    config.modules.retain(|m| m.kind == "content" || m.kind == "sim" || (sound && m.kind == "audio"));
    let mut clear_color = [0.0; 3];
    for module in &mut config.modules {
        let table = module.settings.table_mut();
        if module.kind == "content" {
            table.insert("build".into(), true.into());
            if let Some(out) = out {
                table.insert("out".into(), out.to_string_lossy().into_owned().into());
            }
        } else if module.kind == "sim" {
            table.remove("scene");
            table.insert("paused".into(), true.into());
            // Waiting for the scene editor's Play.
            table.insert("play".into(), true.into());
            if let Ok(settings) = module.settings.parse::<okami_sim::SimSettings>() {
                clear_color = settings.clear_color;
            }
        }
    }
    Ok((Project::in_memory(project.root(), project.name(), config).without_vscode(), clear_color, render, configs))
}

/// Every component name scene files can use in this program, sorted.
pub fn components() -> Vec<String> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry.names().into_iter().map(str::to_owned).collect()
}

/// For each component scene files can use, the words its enum fields take
/// (`okami_ecs::field_choices`); components with none left out. Where a
/// field names one of the project's render layers, those of `render`, or a
/// profile, or audio buses, those of `configs`.
pub fn choices(render: &RenderSettings, configs: &EditorConfigs) -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    let mut choices: BTreeMap<_, _> = registry.names().into_iter().map(|name| (name.to_owned(), registry.choices(name))).collect();
    let layers = render.stack.layers().to_vec();
    for (component, field, words) in [("Layer", "name", layers.clone()), ("LayerCamera", "layer", layers), ("RenderProfile", "name", configs.profiles("render")), ("AudioProfile", "name", configs.profiles("audio")), ("Sound", "bus", configs.buses().into_keys().collect())] {
        // (None: a field to type in, not an empty drop-down.)
        if !words.is_empty() && let Some(fields) = choices.get_mut(component) {
            fields.insert(field.to_owned(), words);
        }
    }
    choices.retain(|_, fields| !fields.is_empty());
    choices
}

/// The icons of the words in [`choices`] that have one: the project's buses.
pub fn choice_icons(configs: &EditorConfigs) -> okami_protocol::scene::ChoiceIcons {
    let icons: BTreeMap<String, String> = configs.buses().into_iter().filter_map(|(bus, icon)| Some((bus, icon?))).collect();
    if icons.is_empty() {
        return BTreeMap::new();
    }
    BTreeMap::from([("Sound".into(), BTreeMap::from([("bus".into(), icons)]))])
}

/// For each component scene files can use that has them, its fields'
/// defaults (`ComponentRegistry::defaults`) as TOML text. One with an empty
/// list has nothing to set (`Client`, or only fields a tool writes).
pub fn defaults() -> BTreeMap<String, Vec<okami_protocol::scene::FieldDefault>> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry
        .names()
        .into_iter()
        .filter(|name| registry.has_defaults(name))
        .map(|name| {
            let tool = registry.tool_fields(name);
            let fields = registry.defaults(name).into_iter().filter(|(field, _)| !tool.contains(field));
            let fields = fields.map(|(field, value)| okami_protocol::scene::FieldDefault { field, value: toml_text(&value) });
            (name.to_owned(), fields.collect::<Vec<_>>())
        })
        .collect()
}

/// For each component that has them, its fields a tool writes, not a
/// person (`ComponentRegistry::set_tool_fields`): Properties leaves them out.
pub fn tool_fields() -> BTreeMap<String, Vec<String>> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry
        .names()
        .into_iter()
        .map(|name| (name.to_owned(), registry.tool_fields(name).to_vec()))
        .filter(|(_, fields)| !fields.is_empty())
        .collect()
}

/// For each component that has them, what its fields' numbers mean
/// (`ComponentRegistry::set_mark`): the Timeline draws them by it.
pub fn field_marks() -> okami_protocol::scene::FieldMarks {
    use okami_protocol::scene::FieldMark;
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    let told = |mark| match mark {
        okami_ecs::FieldMark::Color => FieldMark::Color,
        okami_ecs::FieldMark::Range { min, max } => FieldMark::Range { min, max },
    };
    let marks = |name| registry.marks(name).into_iter().map(|(field, mark)| (field, told(mark))).collect();
    let all = registry.names().into_iter().map(|name| (name.to_owned(), marks(name)));
    all.filter(|(_, fields): &(_, BTreeMap<_, _>)| !fields.is_empty()).collect()
}

/// The icon of each component that has one (`ComponentRegistry::set_icon`),
/// a Codicon's name: Properties shows it beside the component.
pub fn component_icons() -> BTreeMap<String, String> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry.names().into_iter().filter_map(|name| Some((name.to_owned(), registry.icon(name)?.to_owned()))).collect()
}

/// For each component that has them, its fields of collision layers
/// (`okami_sim::CollisionLayers`, found by `field_types`): Properties
/// edits them as a set of the project's layers.
pub fn layer_fields() -> BTreeMap<String, Vec<String>> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    registry
        .names()
        .into_iter()
        .map(|name| {
            let fields = registry.field_types(name).into_iter().filter(|(_, t)| *t == okami_sim::layers::NAME);
            (name.to_owned(), fields.map(|(f, _)| f).collect::<Vec<_>>())
        })
        .filter(|(_, fields)| !fields.is_empty())
        .collect()
}

/// The project's collision layers as declared now, and each one's row of
/// the matrix.
pub fn collision_layers() -> okami_protocol::scene::CollisionLayersInfo {
    let names = okami_sim::declared_collision_layers();
    let hits = names
        .iter()
        .map(|name| {
            let row = okami_sim::CollisionLayers::named([name]).map(okami_sim::default_mask).ok().and_then(|m| m.names());
            (name.clone(), row.unwrap_or_default())
        })
        .collect();
    okami_protocol::scene::CollisionLayersInfo { names, hits }
}

/// The collision layers `text` (`config/engine.toml`, as edited) declares
/// in its sim module's settings, declared: a scene made from now on reads
/// them (what's already made keeps the bits it has until it's made again,
/// as Play does).
pub fn declare_collision_layers(text: &str) -> Result<okami_protocol::scene::CollisionLayersInfo, String> {
    let config = okami_engine::EngineConfig::parse(text)?;
    let settings = match config.modules.iter().find(|m| m.kind == "sim") {
        Some(module) => module.settings.parse::<okami_sim::SimSettings>().map_err(|err| format!("[modules.{}]: {err}", module.name))?,
        None => okami_sim::SimSettings::default(),
    };
    okami_sim::declare_collision_layers(&settings.collision_layers)?;
    Ok(collision_layers())
}

fn choice(choice: &okami_sim::okami_behaviour::Choice) -> okami_protocol::scene::BehaviourChoice {
    okami_protocol::scene::BehaviourChoice { name: choice.name.into(), doc: choice.doc.into() }
}

/// The game's signals ([`Game::signals`](okami_sim::Game::signals)).
pub fn signals() -> Vec<okami_protocol::scene::BehaviourChoice> {
    okami_sim::okami_behaviour::declared_signals().iter().flatten().map(choice).collect()
}

/// The words of the enums the game defines for the engine's nodes ([`Game::nav_costs`](okami_sim::Game::nav_costs)), by what they're for.
pub fn game_enums() -> std::collections::BTreeMap<String, Vec<okami_protocol::scene::BehaviourChoice>> {
    let mut all = std::collections::BTreeMap::<String, Vec<_>>::new();
    for (what, word) in okami_sim::okami_behaviour::declared_game_enums().iter().flatten() {
        all.entry((*what).to_owned()).or_default().push(choice(word));
    }
    all
}

/// The game's behaviours in Rust ([`Game::behaviour`](okami_sim::Game::behaviour)).
pub fn rust_behaviours() -> Vec<okami_protocol::scene::RustBehaviour> {
    let all = okami_sim::registered_behaviours().into_iter();
    all.map(|(name, info)| okami_protocol::scene::RustBehaviour { name, doc: info.doc.into(), type_name: info.type_name.into() })
        .collect()
}

/// The game's own blocks for behaviours
/// ([`Game::behaviour_value`](okami_sim::Game::behaviour_value)), described.
pub fn behaviour_blocks() -> Vec<okami_protocol::scene::BehaviourBlock> {
    use okami_protocol::scene::{BehaviourBlock, BehaviourPin};
    use okami_sim::behaviour_catalogue::{self as catalogue, NodeKind, PinKind};
    let pin = |p: &catalogue::PinInfo| BehaviourPin {
        name: p.name.into(),
        text: p.kind.is_name(),
        optional: p.optional,
        signal: p.kind == PinKind::Signal,
        game_enum: if let PinKind::GameEnum(what) = p.kind { what.into() } else { String::new() },
        choices: match p.kind {
            PinKind::Enum(choices) => choices.iter().map(choice).collect(),
            _ => Vec::new(),
        },
    };
    catalogue::registered()
        .into_iter()
        .map(|info| BehaviourBlock {
            op: info.op.into(),
            action: info.kind == NodeKind::Action,
            waits: info.waits,
            inputs: info.inputs.iter().map(pin).collect(),
            outputs: info.outputs.iter().map(|&o| o.into()).collect(),
            doc: info.doc.into(),
        })
        .collect()
}

/// `value` as a file would write it, numbers as `f32`s (the components'
/// own: `60°` in radians is `1.0471976`, not the `f64` of that `f32`).
pub(crate) fn toml_text(value: &toml::Value) -> String {
    match value {
        toml::Value::Float(x) => {
            let text = (*x as f32).to_string();
            if text.contains(['.', 'e', 'i', 'N']) { text } else { format!("{text}.0") }
        }
        toml::Value::Array(items) => format!("[{}]", items.iter().map(toml_text).collect::<Vec<_>>().join(", ")),
        other => other.to_string(),
    }
}

/// The helper's workstreams **stepped by hand**: the editor's (as the
/// helper makes it, [`add_editor`]) and the renderer's, stepped by
/// [`render`](Self::render) and the commands; the project's content, and
/// the play, on threads of their own. What tests drive: each command is
/// mailed to the editor and a step taken ([`command`](Self::command)),
/// what it says kept; what the blocks know is read back from them.
pub struct Session {
    pub project: String,
    runtime: Runtime,
    engine: Arc<Mutex<Engine>>,
    editor: EditorHandles,
    render: okami_block::WorkstreamId,
    commands: MailSender<TabCommand>,
    events: MailReceiver<VsCodeMail>,
    /// What the editor sends to be encoded: every tab's frames.
    frames: MailReceiver<Image>,
    /// The tab commands go to and events are read from (`""`: the
    /// default, the scene given at the start).
    tab: String,
    /// What clicks picked, in order (`picked`): taken by the caller.
    pub picks: Vec<Option<usize>>,
    /// The face each of `picks` selected too (a CSG primitive's), in order.
    pub picked_faces: Vec<Option<String>>,
    /// The CSG elements selected after each of `picks`, in order.
    pub picked_elements: Vec<Vec<okami_protocol::scene::CsgElement>>,
    /// What clicks picked that a brush made (`picked { made }`), with its
    /// components: taken by the caller.
    pub made_picks: Vec<(okami_protocol::scene::MadeRef, Vec<okami_protocol::scene::ComponentText>)>,
    /// Where drops landed, in order (`placed`: the point and the entity
    /// under it): taken by the caller.
    pub placed: Vec<(Vec3, Option<usize>, Option<String>)>,
    /// What brushes made, as last said (`made`).
    pub made: Option<Vec<okami_protocol::scene::MadeItem>>,
    /// The brush types' icons, as `ready` said them (the palette).
    pub voxel_icons: Vec<okami_protocol::scene::VoxelIcon>,
    /// The brush sets, as `ready` said them.
    pub voxel_sets: Vec<okami_protocol::scene::VoxelSet>,
    /// The painted grid's brush sets, every time they're said
    /// (`paint_sets`), in order.
    pub paint_sets: Vec<Vec<String>>,
    /// The layers the terrain is painted with, as last said.
    pub ground_layers: Vec<String>,
    /// What grows on it, likewise.
    pub ground_plants: Vec<String>,
    /// What can be placed on it, likewise.
    pub ground_placed: Vec<okami_protocol::scene::PlacedBrush>,
    /// The brush base said with each (`paint_sets`' `base`).
    pub paint_bases: Vec<Option<okami_protocol::scene::BrushBase>>,
    /// The modes the mesh it last named can be edited in (`paint_sets`' `modes`).
    pub paint_modes: Vec<CsgMode>,
    /// The content brush sets it said, with their tiles' icons
    /// (`brush_sets`), in order.
    pub brush_sets: Vec<(Vec<okami_protocol::scene::VoxelSet>, Vec<okami_protocol::scene::VoxelIcon>)>,
    /// Content's thread, the generators' and the play's.
    pub threads: Threads,
    stopped: bool,
}

impl Session {
    /// The project containing `start`, in editor mode (its content built
    /// into `out` if given, else where its settings say), the scene's path
    /// in its content folder `scene` (what its `#gen.out` parts are of).
    pub fn start(start: &Path, registry: &Registry, out: Option<&Path>, scene: Option<&str>) -> Result<Self, String> {
        let (project, clear_color, render_settings, configs) = editor_project(start, registry, out, false)?;
        let name = project.name().to_owned();
        let content = project.content_dir();
        let mut runtime = Runtime::start(project, registry);
        if let Some(failure) = runtime.failed().first() {
            let message = failure.to_string();
            runtime.shut_down();
            return Err(message);
        }
        let engine = runtime.engine().clone();
        let mut threads = Threads::default();
        let parts = (|| {
            let mut engine = engine.lock().unwrap_or_else(|p| p.into_inner());
            let viewport = Viewport::new(SIZE)?;
            let (render, _readback) = okami_preview::viewport::add_render(&mut engine, &viewport, &render_settings)?;
            let quit = Arc::new(AtomicBool::new(false));
            let run = EditorRun { quit, pace: Pace::ByHand, controllers: registry.controllers().clone(), content, configs };
            let editor = add_editor(&mut engine, viewport, scene, &render_settings, EditorLook::editing(clear_color), run)
                .map_err(|err| err.to_string())?;
            let delivery = okami_block::Delivery::default();
            let err = |err: okami_block::EngineError| err.to_string();
            let commands = engine.sender(editor.commands).map_err(err)?;
            let events = engine.listen(editor.events, delivery).map_err(err)?;
            let ports = okami_preview::viewport::render_ports(&engine, render)?;
            engine.connect_mail(ports.views, editor.frames).map_err(err)?;
            engine.connect_mail(editor.targets, ports.targets).map_err(err)?;
            let frames = engine.listen(editor.drawn, delivery).map_err(err)?;
            threads.start(&mut engine, "okami-editor", editor.generate, true);
            for label in [okami_content::runtime::WORKSTREAM, okami_sim::play::WORKSTREAM] {
                let id = engine.workstreams().find(|(_, l)| *l == label).map(|(id, _)| id);
                if let Some(id) = id {
                    threads.start(&mut engine, "okami-editor", id, true);
                }
            }
            Ok::<_, String>((editor, render, commands, events, frames))
        })();
        match parts {
            Ok((editor, render, commands, events, frames)) => Ok(Self {
                project: name,
                runtime,
                engine,
                editor,
                render,
                commands,
                events,
                frames,
                tab: String::new(),
                picks: Vec::new(),
                picked_faces: Vec::new(),
                picked_elements: Vec::new(),
                made_picks: Vec::new(),
                placed: Vec::new(),
                made: None,
                voxel_icons: Vec::new(),
                voxel_sets: Vec::new(),
                paint_sets: Vec::new(),
                ground_layers: Vec::new(),
                ground_plants: Vec::new(),
                ground_placed: Vec::new(),
                paint_bases: Vec::new(),
                paint_modes: Vec::new(),
                brush_sets: Vec::new(),
                threads,
                stopped: false,
            }),
            Err(message) => {
                threads.stop();
                runtime.shut_down();
                Err(message)
            }
        }
    }

    /// The engine (locked).
    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The world the scene is in (the editor's, and the play's).
    pub fn world(&self) -> okami_ecs::AtomicRef<'_, World> {
        self.editor.ecs.world()
    }

    /// The world, shared.
    pub fn ecs(&self) -> &Ecs {
        &self.editor.ecs
    }

    /// One step of the editor (asking for a frame, or not): what it said.
    pub fn step(&mut self, frame: bool) -> Vec<SceneEvent> {
        {
            let mut engine = self.engine();
            if let Some(ws) = engine.workstream_mut(self.editor.id) {
                let _ = ws.set(self.editor.ask_frame, frame);
                ws.step();
            }
        }
        // The tab's, and every tab's.
        let tab = self.tab.clone();
        let said: Vec<SceneEvent> = self
            .events
            .drain()
            .filter_map(|mail| match mail {
                VsCodeMail::Send(line) => serde_json::from_str::<TabEvent>(&line).ok(),
                _ => None,
            })
            .filter(|event| event.tab == tab || event.tab.is_empty())
            .map(|event| event.event)
            .collect();
        for event in &said {
            match event {
                SceneEvent::Picked { made: Some(made), components, .. } => self.made_picks.push((made.clone(), components.clone())),
                SceneEvent::Picked { entity, face, elements, .. } => {
                    self.picks.push(*entity);
                    self.picked_faces.push(face.clone());
                    self.picked_elements.push(elements.clone());
                }
                SceneEvent::Placed { point, entity, face } => self.placed.push((Vec3::from(*point), *entity, face.clone())),
                SceneEvent::Made { entities } => self.made = Some(entities.clone()),
                SceneEvent::Ready { voxel_icons, voxel_sets, .. } => {
                    self.voxel_icons = voxel_icons.clone();
                    self.voxel_sets = voxel_sets.clone();
                }
                SceneEvent::PaintSets { sets, base, layers, plants, placed, modes } => {
                    self.ground_placed.clone_from(placed);
                    self.ground_plants = plants.iter().map(|plant| plant.name.clone()).collect();
                    self.ground_layers = layers.iter().map(|layer| layer.name.clone()).collect();
                    self.paint_modes.clone_from(modes);
                    self.paint_sets.push(sets.clone());
                    self.paint_bases.push(*base);
                }
                SceneEvent::BrushSets { sets, icons } => self.brush_sets.push((sets.clone(), icons.clone())),
                _ => {}
            }
        }
        said
    }

    /// Mail `command` to the editor and take a step: what it said.
    pub fn command(&mut self, command: SceneCommand) -> Vec<SceneEvent> {
        self.commands.send(TabCommand { tab: self.tab.clone(), command });
        self.step(false)
    }

    /// Send `command` without stepping: the next [`render`](Self::render)
    /// takes it, as the helper does a command that comes between frames.
    pub fn queue(&mut self, command: SceneCommand) {
        self.commands.send(TabCommand { tab: self.tab.clone(), command });
    }

    /// Open the tab `tab` for the scene at `path` in the content folder
    /// (what its `#gen.out` parts are of; no scene in it yet:
    /// [`scene`](Self::scene) one) and talk to it from now on; two steps,
    /// its entity made.
    pub fn open_tab(&mut self, tab: &str, path: Option<&str>) {
        self.tab = tab.to_owned();
        self.command(SceneCommand::Open { path: path.map(str::to_owned) });
        self.step(false);
    }

    /// Talk to the tab `tab` from now on (`""`: the default).
    pub fn use_tab(&mut self, tab: &str) {
        self.tab = tab.to_owned();
    }

    /// The tab talked to.
    pub fn tab(&self) -> &str {
        &self.tab
    }

    /// The tab's entity (its camera), once it's open.
    pub fn tab_entity(&self) -> Option<Entity> {
        let world = self.world();
        world.storage::<blocks::EditorTab>()?.iter().find(|(_, tab)| tab.id == self.tab).map(|(e, _)| e)
    }

    /// The tab's `T` (a block's state on its entity), as the world is now.
    fn tab_state<T: okami_ecs::Component + Clone + Default>(&self) -> T {
        let Some(tab) = self.tab_entity() else { return T::default() };
        self.world().get::<T>(tab).cloned().unwrap_or_default()
    }

    /// A frame, as the helper's blocks make one: a step of the editor with
    /// a frame due (its delta, its drawing and any pick mailed to the
    /// renderer), one of the renderer, the frame read back; and a step of
    /// the editor to take what it picked (kept in [`picks`](Self::picks)
    /// and [`placed`](Self::placed)).
    pub fn render(&mut self) -> Result<Image, String> {
        self.step(true);
        self.render_step();
        self.step(false);
        // The tab's: its picture names it (none for the default).
        let tab = (!self.tab.is_empty()).then(|| self.tab.clone());
        self.frames.drain().filter(|frame| frame.target == tab).last().ok_or_else(|| "no frame came back (see the log)".to_string())
    }

    /// A step of the renderer alone: after a [`step`](Self::step) with a
    /// frame due, whose delta it draws, and before the one that takes its answers.
    pub fn render_step(&mut self) {
        let mut engine = self.engine();
        if let Some(render) = engine.workstream_mut(self.render) {
            render.step();
        }
        engine.collect_garbage();
    }

    /// Draw `text` (a scene file): the number of its entities, or why not.
    pub fn scene(&mut self, text: &str) -> Result<usize, String> {
        let said = self.command(SceneCommand::Scene { text: text.to_owned(), path: None });
        self.step(false); // its entities are in the world from the next step
        said.into_iter()
            .find_map(|event| match event {
                SceneEvent::Loaded { entities } => Some(Ok(entities)),
                SceneEvent::Error { message } => Some(Err(message)),
                _ => None,
            })
            .unwrap_or_else(|| Err("the editor said nothing of it".into()))
    }

    /// Open the scene in `file`, as VS Code does: what it said of it.
    pub fn load_file(&mut self, file: &Path, path: Option<&str>) -> Vec<SceneEvent> {
        let command = SceneCommand::LoadFile { file: file.to_string_lossy().into_owned(), path: path.map(str::to_owned), backup: None };
        let mut said = self.command(command);
        said.extend(self.step(false));
        said
    }

    /// The scene as its file would say it.
    pub fn edited_scene(&self) -> scene::SceneModel {
        self.tab_state::<blocks::EditedSceneState>().scene().clone()
    }

    /// Select the file's entity `index` alone, the gizmo on it.
    pub fn select(&mut self, index: Option<usize>) {
        self.select_many(index, index.as_slice());
    }

    /// Select the file's `entities`, the gizmo on `active`.
    pub fn select_many(&mut self, active: Option<usize>, entities: &[usize]) {
        self.command(SceneCommand::Select { entity: active, entities: entities.to_vec(), made: None, face: None, elements: Vec::new() });
        self.step(false); // marked: the gizmo and the outline see it next
    }

    /// The pointer over the file's entity `index` in the Scene panel, or over nothing.
    pub fn hover(&mut self, index: Option<usize>) {
        self.command(SceneCommand::Hover { entity: index, made: None, group: false });
        self.step(false); // marked: the outline sees it next
    }

    pub fn set_mode(&mut self, mode: GizmoMode) {
        self.command(SceneCommand::Gizmo { mode });
    }

    /// Brush mode on or off (B).
    pub fn set_brush(&mut self, on: bool) {
        self.command(SceneCommand::Brush { on });
    }

    /// Brush mode on a CSG object's mode, and vertex mode's X-ray.
    pub fn set_csg_edit(&mut self, mode: CsgMode, xray: bool) {
        self.command(SceneCommand::CsgEdit { mode, xray });
    }

    /// A tool used on the elements selected: what it said (`reshaped`, one per
    /// mesh, or `tool_refused`).
    pub fn mesh_tool(&mut self, tool: okami_protocol::scene::MeshTool) -> Vec<SceneEvent> {
        let said = self.command(SceneCommand::MeshTool { tool });
        said.into_iter().filter(|e| matches!(e, SceneEvent::Reshaped { .. } | SceneEvent::ToolRefused { .. })).collect()
    }

    /// What's selected transformed by keys (G, R, S), as they say now: what
    /// the gizmo said of it, as [`pointer`](Self::pointer)'s.
    pub fn transform(&mut self, keys: okami_protocol::scene::KeyTransform) -> Vec<SceneEvent> {
        let said = self.command(SceneCommand::Transform(keys));
        said.into_iter()
            .filter(|e| matches!(e, SceneEvent::Moving { .. } | SceneEvent::Moved { .. } | SceneEvent::Reshaped { .. } | SceneEvent::Transforming { .. }))
            .collect()
    }

    pub fn set_snap(&mut self, snap: Snap) {
        self.command(SceneCommand::Snap(snap));
    }

    pub fn home(&mut self) {
        self.command(SceneCommand::Home);
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.command(SceneCommand::Resize { width, height });
    }

    pub fn set_time(&mut self, seconds: f32, animation: Option<String>) {
        self.command(SceneCommand::Time { seconds, animation, playing: false });
    }

    /// The playhead moving by itself: sounds are heard as they're played.
    pub fn play_at(&mut self, seconds: f32, animation: Option<String>) {
        self.command(SceneCommand::Time { seconds, animation, playing: true });
    }

    pub fn show_layers(&mut self, layers: Vec<ShownLayer>) {
        self.command(SceneCommand::Layers { layers });
    }

    pub fn set_through(&mut self, on: bool) {
        self.command(SceneCommand::Through { on, entity: None });
    }

    /// Look through the camera of the file's `entity`, and move it by moving
    /// the view; `None`: no more.
    pub fn look_through(&mut self, entity: Option<usize>) {
        // (Off: of the one there is, whichever's named.)
        self.command(SceneCommand::Through { on: entity.is_some(), entity: Some(entity.unwrap_or_default()) });
    }

    /// The camera looked through by [`look_through`](Self::look_through).
    pub fn looked_through(&self) -> Option<usize> {
        self.tab_state::<blocks::ViewState>().looked_through()
    }

    /// Something dropped at pixel (`x`, `y`): asked with the next frame.
    pub fn place(&mut self, x: f32, y: f32) {
        self.command(SceneCommand::Place { x, y });
    }

    /// The pointer did something over the viewport: what the gizmo said of
    /// it (`moving`, `moved`, `reshaped`), or the painting tool (`voxels_painted`).
    pub fn pointer(&mut self, pointer: Pointer) -> Vec<SceneEvent> {
        let said = self.command(SceneCommand::Pointer(pointer));
        said.into_iter()
            .filter(|e| matches!(e, SceneEvent::Moving { .. } | SceneEvent::Moved { .. } | SceneEvent::Reshaped { .. } | SceneEvent::VoxelsPainted { .. }))
            .collect()
    }

    /// ▶: steps until the play has the world (`false`: it didn't start).
    pub fn play(&mut self) -> bool {
        let said = self.command(SceneCommand::Play { on: true });
        if said.contains(&SceneEvent::Playing { on: false }) {
            return false;
        }
        for _ in 0..4 {
            self.step(false);
        }
        true
    }

    /// `dump`: the world as a scene file (`dumped`). During Play it comes
    /// back with the play's next step: steps (each asking a frame, so a
    /// step of the play) until it does.
    pub fn dump(&mut self) -> Result<String, String> {
        let mut said = self.command(SceneCommand::Dump);
        for _ in 0..200 {
            let dumped = said.iter().find_map(|event| match event {
                SceneEvent::Dumped { text, .. } => Some(text.clone()),
                _ => None,
            });
            if let Some(text) = dumped {
                return Ok(text);
            }
            std::thread::sleep(std::time::Duration::from_millis(5)); // the play's on its own thread
            said = self.step(true);
        }
        Err("no dump came back".into())
    }

    /// ■: steps until the play has stopped, and the edited scene is back.
    pub fn stop_play(&mut self) {
        let mut said = self.command(SceneCommand::Play { on: false });
        for _ in 0..100 {
            if said.contains(&SceneEvent::Playing { on: false }) {
                break;
            }
            said = self.step(false);
        }
        self.step(false);
        self.step(false);
    }

    /// The world entity of the file's entity `index`.
    pub fn entity(&self, index: usize) -> Option<Entity> {
        let edited = self.tab_state::<blocks::EditedSceneState>().edited();
        let world = self.world();
        let found = world.storage::<okami_ecs::PrefabIndex>()?.iter().find(|(_, at)| {
            Some(at.instance) == edited.root && at.index as usize == index
        });
        found.map(|(e, _)| e).filter(|_| index < edited.entities)
    }

    /// The entities with a `T` that aren't left out ([`World::is_excluded`]): while
    /// playing, the play's, not those of the edited scene, which stands aside.
    pub fn all<T: okami_ecs::Component>(&self) -> Vec<Entity> {
        let world = self.world();
        let all = world.storage::<T>().map_or(&[][..], |all| all.entities());
        all.iter().copied().filter(|&e| !world.is_excluded(e)).collect()
    }

    /// How many entities the file has (as last loaded).
    pub fn len(&self) -> usize {
        self.tab_state::<blocks::EditedSceneState>().scene().order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The gizmo on the selected entity, as the world is now (a step taken
    /// to see it).
    pub fn gizmo(&mut self) -> Option<Gizmo> {
        self.step(false);
        self.tab_state::<blocks::GizmoState>().gizmo()
    }

    /// The gizmo as the last step left it (no step taken).
    pub fn gizmo_drawn(&self) -> Option<Gizmo> {
        self.tab_state::<blocks::GizmoState>().gizmo()
    }

    pub fn mode(&self) -> GizmoMode {
        self.tab_state::<blocks::GizmoState>().mode()
    }

    pub fn snap(&self) -> Snap {
        self.tab_state::<blocks::GizmoState>().snap()
    }

    pub fn orbit(&self) -> OrbitCamera {
        self.tab_state::<blocks::ViewState>().orbit()
    }

    /// What moving the free view by hand does.
    pub fn controller(&self) -> okami_protocol::scene::CameraController {
        self.tab_state::<blocks::ViewState>().controller()
    }

    /// The camera drawn through.
    pub fn view(&self) -> PlacedCamera {
        self.tab_state::<blocks::ViewState>().view()
    }

    /// The camera `side` is drawn through, shown or not.
    pub fn view_from(&self, side: okami_protocol::scene::ViewSide) -> PlacedCamera {
        self.tab_state::<blocks::ViewState>().view_from(side)
    }

    pub fn through(&self) -> bool {
        self.tab_state::<blocks::ViewState>().through()
    }

    pub fn has_camera(&self) -> bool {
        self.tab_state::<blocks::ViewState>().has_camera()
    }

    /// The active entity: the gizmo's.
    pub fn selected(&self) -> Option<usize> {
        self.tab_state::<blocks::SelectionState>().active()
    }

    /// Everything selected, the active one last.
    pub fn selection(&self) -> Vec<usize> {
        self.tab_state::<blocks::SelectionState>().selection().to_vec()
    }

    /// The tab's camera: its entity.
    pub fn camera(&self) -> Entity {
        self.tab_entity().expect("the tab is open")
    }

    /// Stop its threads and shut the engine down.
    pub fn stop(&mut self) {
        if !std::mem::replace(&mut self.stopped, true) {
            self.threads.stop();
            self.runtime.shut_down();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The project's settings files, for VS Code's Projects view and Properties:
/// what the modules registered say is in them, and what the files say now.
#[derive(Debug, Clone, Default)]
pub struct EditorConfigs {
    /// Those with a page.
    pub pages: Vec<okami_protocol::scene::ConfigPage>,
    /// What's in them. Sent in `ready`; edited there, the file's new text comes
    /// back as a `config` command.
    pub sections: Vec<okami_protocol::scene::SettingsSection>,
    /// By kind of module: their files, as they're written.
    pub files: BTreeMap<String, ConfigFiles>,
}

impl EditorConfigs {
    pub fn new(project: &Project, registry: &Registry) -> Result<Self, String> {
        let kinds: std::collections::BTreeSet<&String> = project.engine().modules.iter().map(|m| &m.kind).collect();
        let files = kinds.into_iter().map(|kind| Ok((kind.clone(), project.config_files(kind)?)));
        let files = files.collect::<Result<_, okami_engine::ProjectError>>().map_err(|err| err.to_string())?;
        Ok(Self { pages: registry.config_pages(), sections: registry.config_sections(), files })
    }

    /// The render settings they give.
    pub fn render(&self) -> Result<RenderSettings, String> {
        let settings = self.files.get("render").map(ConfigFiles::read).transpose()?;
        RenderSettings::read(&settings.unwrap_or_default())
    }

    /// `kind`'s profiles, sorted.
    fn profiles(&self, kind: &str) -> Vec<String> {
        self.files.get(kind).into_iter().flat_map(|files| files.profiles.keys().cloned()).collect()
    }

    /// The buses a sound can name, each with its icon if it's given one: the
    /// project's, and those a profile adds. None without an audio module.
    fn buses(&self) -> BTreeMap<String, Option<String>> {
        let Some(files) = self.files.get("audio") else { return BTreeMap::new() };
        let mut buses = BTreeMap::from([(okami_audio::MASTER.to_owned(), None)]);
        for table in files.profiles.values().chain([&files.settings]) {
            for (name, bus) in table.get("buses").and_then(toml::Value::as_table).into_iter().flatten() {
                let icon = bus.get("icon").and_then(toml::Value::as_str).map(str::to_owned);
                let known = buses.entry(name.clone()).or_default();
                *known = icon.or(known.take()); // the project's own, last
            }
        }
        buses
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each section says which file it's in, so an edit in Properties lands there.
    #[test]
    fn settings_are_described_with_their_file() {
        let mut registry = Registry::builtin();
        okami_visual::register(&mut registry);
        registry.configure("pulse", okami_engine::ConfigInfo::new("Pulse Settings").icon("pulse"));
        let line: serde_json::Value = serde_json::from_str(&describe_settings(&registry)).unwrap();
        assert_eq!(line["type"], "settings");
        assert_eq!((&line["settings"][0]["file"], &line["settings"][0]["path"][0]), (&"config/render.toml".into(), &"shadows".into()));
        let pages: Vec<_> = line["configs"].as_array().unwrap().iter().map(|p| (p["kind"].as_str().unwrap(), p["title"].as_str().unwrap())).collect();
        assert_eq!(pages, [("audio", "Audio Settings"), ("pulse", "Pulse Settings"), ("render", "Renderer Settings")], "a game's own module's too");
        let last = line["settings"].as_array().unwrap().iter().find(|s| s["path"][0] == "antialiasing").unwrap();
        assert_eq!((&last["path"][0], &last["properties"][0]["options"]), (&"antialiasing".into(), &serde_json::json!(["none", "fxaa", "msaa"])));
        assert_eq!((&last["properties"][1]["name"], &last["properties"][1]["options"]), (&"samples".into(), &serde_json::json!([2, 4, 8])));
    }
}
