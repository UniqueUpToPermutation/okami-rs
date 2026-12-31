//! An okami **project**: a folder (and Cargo workspace) holding
//!
//! ```text
//! my-show/
//! ├── okami.toml          marks the folder as a project: [project] name = "..."
//! ├── Cargo.toml         a Cargo workspace over crates/*
//! ├── config/
//! │   ├── engine.toml    which modules to create, and their settings
//! │   ├── render.toml    the renderer's settings
//! │   └── audio.toml     the audio's: its device and buses
//! ├── content/           textures, sounds, fonts, ... (read by modules)
//! └── crates/
//!     ├── app/           the binary: okami_editor::main(registry) (the project, or the scene editor's helper)
//!     └── ...            the project's own modules
//! ```
//!
//! `config/engine.toml`:
//!
//! ```toml
//! [engine]
//! modules = ["audio", "pulse"]   # created and configured in this order
//!
//! [modules.pulse]                # settings of the module instance "pulse";
//! rate = 60                      # its kind is the name unless `kind = ...`
//!
//! [vscode]
//! address = "127.0.0.1:7878"     # the VS Code extension; "off" to disable
//! ```
//!
//! The renderer's and the audio's settings are in files of their own
//! ([`SETTINGS_FILES`]), at the top (`[shadows]`, not `[modules.render.shadows]`).
//! A project without one has the module's defaults.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{Bundle, Files};
use serde::{Deserialize, de::DeserializeOwned};

/// The file that marks a folder as an okami project.
pub const MANIFEST: &str = "okami.toml";
/// The engine configuration, relative to the project folder.
pub const ENGINE_CONFIG: &str = "config/engine.toml";
/// The `render` module's settings, relative to the project folder.
pub const RENDER_CONFIG: &str = "config/render.toml";
/// The `audio` module's.
pub const AUDIO_CONFIG: &str = "config/audio.toml";
/// The kinds of modules whose settings are in a file of their own, not in
/// [`ENGINE_CONFIG`], and that file.
pub const SETTINGS_FILES: [(&str, &str); 2] = [("render", RENDER_CONFIG), ("audio", AUDIO_CONFIG)];

/// Loading a project failed. Messages name the file.
#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("no okami project ({MANIFEST}) in {0} or any folder above it")]
    NotFound(PathBuf),
    #[error("{path}: {source}")]
    Read { path: PathBuf, source: std::io::Error },
    #[error("{path}: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("{path}: {message}")]
    Invalid { path: PathBuf, message: String },
}

/// A loaded project: where it is, its manifest, and its engine config.
#[derive(Debug, Clone)]
pub struct Project {
    root: PathBuf,
    /// What it reads while it runs: `root`, or a bundle.
    files: Files,
    name: String,
    engine: EngineConfig,
    /// Never connect to VS Code ([`without_vscode`](Self::without_vscode)).
    no_vscode: bool,
}

/// `config/engine.toml`, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineConfig {
    /// In creation order.
    pub modules: Vec<ModuleConfig>,
    /// Where the VS Code extension listens (`None`: don't connect). The
    /// `OKAMI_VSCODE` environment variable overrides it.
    pub vscode: Option<String>,
    /// How often the host thread runs module updates, in Hz.
    pub update_rate: f64,
    /// Threads in the pool that runs every workstream's Parallel phase
    /// (`None`: the threads the machine runs at once, less one per
    /// workstream with a compute-heavy thread of its own, e.g. audio).
    /// Only a size: the pool is always used.
    pub workers: Option<usize>,
    /// Whether workstreams get threads of their own. `false`: those that
    /// can ([`Schedule::Turn`](crate::Schedule::Turn): the sim, content,
    /// the renderer) are stepped in turn on the program's entry thread, a
    /// round per frame, as they always are in the browser
    /// (docs/design/web.md). See [`takes_turns`](Self::takes_turns).
    pub threads: bool,
}

/// One module instance to create.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleConfig {
    /// The instance's name (its key in `[modules]`, and in `engine.modules`).
    pub name: String,
    /// Which registered module to create: `kind = ...`, or the name.
    pub kind: String,
    pub settings: Settings,
}

/// A module's settings: its `[modules.<name>]` table, minus `kind`, or
/// its file's ([`SETTINGS_FILES`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings(toml::Table);

impl Settings {
    pub fn new(table: toml::Table) -> Self {
        Self(table)
    }

    /// The settings as a module's own type (serde). Unknown or missing
    /// fields are up to `T`'s serde attributes (`#[serde(default)]`,
    /// `#[serde(deny_unknown_fields)]`).
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T, toml::de::Error> {
        toml::Value::Table(self.0.clone()).try_into()
    }

    pub fn table(&self) -> &toml::Table {
        &self.0
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    project: ProjectSection,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectSection {
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct EngineFile {
    #[serde(default)]
    engine: EngineSection,
    #[serde(default)]
    modules: BTreeMap<String, toml::Table>,
    #[serde(default)]
    vscode: VscodeSection,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
struct EngineSection {
    modules: Vec<String>,
    update_rate: f64,
    workers: Option<usize>,
    threads: bool,
}

impl Default for EngineSection {
    fn default() -> Self {
        Self { modules: Vec::new(), update_rate: 30.0, workers: None, threads: true }
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct VscodeSection {
    address: Option<String>,
}

impl Project {
    /// Load the project in `root` (the folder holding `okami.toml`).
    pub fn load(root: impl Into<PathBuf>) -> Result<Self, ProjectError> {
        let root = root.into();
        Self::read(root.clone(), root.into())
    }

    /// The project packed in `bundle` (its config and compiled content; the
    /// browser's). Its [`root`](Self::root) is empty: there's no folder.
    pub fn from_bundle(bundle: Bundle) -> Result<Self, ProjectError> {
        Self::read(PathBuf::new(), Files::Bundle { bundle: Arc::new(bundle), folder: String::new() })
    }

    fn read(root: PathBuf, files: Files) -> Result<Self, ProjectError> {
        let manifest: ManifestFile = toml::from_str(&read(&files, MANIFEST)?)
            .map_err(|e| ProjectError::Parse { path: files.path(MANIFEST), message: e.to_string() })?;
        let mut engine = EngineConfig::parse(&read(&files, ENGINE_CONFIG)?)
            .map_err(|message| ProjectError::Invalid { path: files.path(ENGINE_CONFIG), message })?;
        for (kind, file) in SETTINGS_FILES {
            if let Some(module) = engine.modules.iter().find(|m| m.kind == kind && !m.settings.0.is_empty()) {
                let name = &module.name;
                let message = format!("the settings in [modules.{name}] go in {file} now, without `modules.{name}`: `[modules.{name}.x]` is `[x]` there");
                return Err(ProjectError::Invalid { path: files.path(ENGINE_CONFIG), message });
            }
            let Some(text) = read_if_there(&files, file)? else { continue };
            if !engine.modules.iter().any(|m| m.kind == kind) {
                log::warn!("{file} isn't used: the project has no `{kind}` module (engine.modules in {ENGINE_CONFIG})");
            }
            let table: toml::Table =
                text.parse().map_err(|err: toml::de::Error| ProjectError::Parse { path: files.path(file), message: err.to_string() })?;
            for module in engine.modules.iter_mut().filter(|m| m.kind == kind) {
                module.settings = Settings(table.clone());
            }
        }
        Ok(Self { root, files, name: manifest.project.name, engine, no_vscode: false })
    }

    /// A bundle of this project's `okami.toml` and its files in `config/`, as
    /// they are on disk. `okami_content::bundle` adds the content.
    pub fn bundle_config(&self) -> Result<Bundle, ProjectError> {
        let mut bundle = Bundle::default();
        for file in [MANIFEST, ENGINE_CONFIG] {
            bundle.add(file, read(&self.files, file)?.as_bytes());
        }
        for (_, file) in SETTINGS_FILES {
            if let Some(text) = read_if_there(&self.files, file)? {
                bundle.add(file, text.as_bytes());
            }
        }
        Ok(bundle)
    }

    /// Load the project containing `start`: the nearest folder at or above
    /// it holding `okami.toml`.
    pub fn find(start: &Path) -> Result<Self, ProjectError> {
        let start = start.canonicalize().unwrap_or_else(|_| start.to_owned());
        let root =
            start.ancestors().find(|dir| dir.join(MANIFEST).is_file()).ok_or(ProjectError::NotFound(start.clone()))?;
        Self::load(root)
    }

    /// A project from parts, without files (tests, tools).
    pub fn in_memory(root: impl Into<PathBuf>, name: &str, engine: EngineConfig) -> Self {
        let root = root.into();
        Self { files: root.clone().into(), root, name: name.to_owned(), engine, no_vscode: false }
    }

    /// This project, never connecting to VS Code, whatever `OKAMI_VSCODE`
    /// or its config say: for a program that talks to VS Code its own way
    /// (the scene editor's helper, through its stdin and stdout).
    pub fn without_vscode(mut self) -> Self {
        self.no_vscode = true;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where modules read the project's files from while it runs: its
    /// folder, or the bundle it came in.
    pub fn files(&self) -> &Files {
        &self.files
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn engine(&self) -> &EngineConfig {
        &self.engine
    }

    /// This project starting `scene` instead of its `[modules.sim] scene`
    /// (every module of kind `sim`): a content path
    /// (`scenes/level.scene.toml`), or a file in its `content/` folder by
    /// any path (an editor's open file: [`SCENE_VAR`](crate::SCENE_VAR)).
    pub fn with_scene(mut self, scene: &Path) -> Result<Self, ProjectError> {
        let invalid = |message: String| ProjectError::Invalid { path: scene.to_owned(), message };
        let content = self.content_dir();
        // `has_root`, not `is_absolute`: on Windows `/a/b` has no drive, so it
        // isn't absolute, but it's a file's path all the same.
        let relative = if scene.has_root() {
            // Both resolved where they exist (symlinks, `..`), as they are where not.
            let resolve = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
            let (scene, content) = (resolve(scene), resolve(&content));
            scene
                .strip_prefix(&content)
                .map(Path::to_owned)
                .map_err(|_| invalid(format!("not in the project's content folder ({})", content.display())))?
        } else {
            scene.to_owned()
        };
        // Content paths use `/` on every platform.
        let path = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        // okami-asset's SCENE_EXTENSIONS: a scene or a prefab.
        if ![".scene.toml", ".prefab.toml"].iter().any(|suffix| path.ends_with(suffix)) {
            return Err(invalid(format!("{path:?} isn't a scene (a .scene.toml or .prefab.toml file)")));
        }
        let mut found = false;
        for module in self.engine.modules.iter_mut().filter(|m| m.kind == "sim") {
            module.settings.0.insert("scene".into(), path.clone().into());
            found = true;
        }
        if !found {
            return Err(invalid("the project has no sim module to start it (config/engine.toml)".into()));
        }
        Ok(self)
    }

    /// `content/`: where textures, sounds and the like live.
    pub fn content_dir(&self) -> PathBuf {
        self.root.join("content")
    }

    /// Where this project's programs (its app, the content builder) find
    /// the VS Code extension: `OKAMI_VSCODE` if set, else `[vscode] address`
    /// in `config/engine.toml`. `None`: don't connect (always, made
    /// [`without_vscode`](Self::without_vscode)).
    pub fn vscode_address(&self) -> Option<String> {
        // The browser can't open the socket.
        if self.no_vscode || cfg!(target_arch = "wasm32") {
            return None;
        }
        match std::env::var_os(okami_vscode::ADDRESS_VAR) {
            Some(_) => okami_vscode::address_from_env(),
            None => self.engine().vscode.clone(),
        }
    }

    pub fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }
}

impl EngineConfig {
    /// Parse the text of `config/engine.toml`. Errors are messages for
    /// people (they're shown with the file name).
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: EngineFile = toml::from_str(text).map_err(|e| e.to_string())?;
        if !(file.engine.update_rate.is_finite() && file.engine.update_rate > 0.0) {
            return Err(format!("engine.update_rate must be a positive number, not {}", file.engine.update_rate));
        }
        if file.engine.workers == Some(0) {
            return Err("engine.workers must be at least 1 (leave it out for the default: one per core, less one per compute-heavy workstream thread)".to_owned());
        }
        let mut modules = Vec::new();
        for name in &file.engine.modules {
            if modules.iter().any(|m: &ModuleConfig| &m.name == name) {
                return Err(format!("module {name:?} is listed twice in engine.modules"));
            }
            let mut table = file.modules.get(name).cloned().unwrap_or_default();
            let kind = match table.remove("kind") {
                None => name.clone(),
                Some(toml::Value::String(kind)) => kind,
                Some(other) => return Err(format!("modules.{name}.kind must be a string, not {other}")),
            };
            modules.push(ModuleConfig { name: name.clone(), kind, settings: Settings(table) });
        }
        for name in file.modules.keys().filter(|n| !file.engine.modules.contains(n)) {
            log::warn!("[modules.{name}] isn't listed in engine.modules, so it isn't created");
        }
        let vscode = match file.vscode.address.as_deref().map(str::trim) {
            None => Some(okami_vscode::DEFAULT_ADDRESS.to_owned()),
            Some("" | "off") => None,
            Some(address) => Some(address.to_owned()),
        };
        let EngineSection { update_rate, workers, threads, .. } = file.engine;
        Ok(Self { modules, vscode, update_rate, workers, threads })
    }

    /// Whether the engine runs without threads: `threads = false`, or in
    /// the browser, which has none.
    pub fn takes_turns(&self) -> bool {
        !self.threads || cfg!(target_arch = "wasm32")
    }
}

fn read(files: &Files, path: &str) -> Result<String, ProjectError> {
    let error = |source| ProjectError::Read { path: files.path(path), source };
    let bytes = files.read(path).map_err(error)?;
    String::from_utf8(bytes.into_owned()).map_err(|err| error(std::io::Error::new(std::io::ErrorKind::InvalidData, err)))
}

/// `None`: there's no such file.
fn read_if_there(files: &Files, path: &str) -> Result<Option<String>, ProjectError> {
    match read(files, path) {
        Ok(text) => Ok(Some(text)),
        Err(ProjectError::Read { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_sim(root: &str) -> Project {
        let engine = EngineConfig::parse(
            "[engine]\nmodules = [\"content\", \"sim\"]\n[modules.sim]\nscene = \"scenes/main.scene.toml\"\n",
        )
        .unwrap();
        Project::in_memory(root, "p", engine)
    }

    fn scene_of(project: &Project) -> Option<String> {
        let sim = project.engine().modules.iter().find(|m| m.kind == "sim")?;
        sim.settings.table().get("scene")?.as_str().map(str::to_owned)
    }

    #[test]
    fn a_scene_replaces_the_sims_by_content_path_or_by_its_file() {
        let project = with_sim("/nowhere/game").with_scene(Path::new("scenes/level.scene.toml")).unwrap();
        assert_eq!(scene_of(&project).as_deref(), Some("scenes/level.scene.toml"));
        let file = Path::new("/nowhere/game/content/scenes/two.scene.toml");
        let project = with_sim("/nowhere/game").with_scene(file).unwrap();
        assert_eq!(scene_of(&project).as_deref(), Some("scenes/two.scene.toml"));
    }

    #[test]
    fn only_scenes_in_the_content_folder_are_started() {
        let err = |p: &str| with_sim("/nowhere/game").with_scene(Path::new(p)).unwrap_err().to_string();
        assert!(err("/elsewhere/content/a.scene.toml").contains("not in the project's content folder"));
        assert!(err("blocks.gen.toml").contains("isn't a scene"));
        let no_sim = Project::in_memory("/g", "p", EngineConfig::parse("[engine]\nmodules = []\n").unwrap());
        assert!(no_sim.with_scene(Path::new("a.scene.toml")).unwrap_err().to_string().contains("no sim module"));
    }

    /// The render and audio settings come from files of their own, on disk
    /// and in a bundle; left in `engine.toml`, the error says where they go.
    #[test]
    fn render_and_audio_settings_have_files_of_their_own() {
        let bundle = |files: &[(&str, &str)]| {
            let mut bundle = Bundle::default();
            bundle.add(MANIFEST, b"[project]\nname = \"p\"\n");
            files.iter().for_each(|(name, text)| bundle.add(*name, text.as_bytes()));
            bundle
        };
        let engine = "[engine]\nmodules = [\"view\", \"audio\"]\n[modules.view]\nkind = \"render\"\n";
        let project = Project::from_bundle(bundle(&[(ENGINE_CONFIG, engine), (RENDER_CONFIG, "vsync = false\n[shadows]\ncascades = 2\n")])).unwrap();
        let settings = |project: &Project, at: usize| project.engine().modules[at].settings.table().to_string();
        assert_eq!(settings(&project, 0), "vsync = false\n\n[shadows]\ncascades = 2\n", "by its kind, whatever its name");
        assert_eq!(settings(&project, 1), "", "no file: its defaults");
        let again = Project::from_bundle(project.bundle_config().unwrap()).unwrap();
        assert_eq!(again.engine(), project.engine());

        let old = "[engine]\nmodules = [\"audio\"]\n[modules.audio]\ndevice = \"none\"\n";
        let err = Project::from_bundle(bundle(&[(ENGINE_CONFIG, old)])).unwrap_err().to_string();
        assert!(err.contains("config/engine.toml") && err.contains("go in config/audio.toml now"), "{err}");
        let err = Project::from_bundle(bundle(&[(ENGINE_CONFIG, engine), (AUDIO_CONFIG, "device =")])).unwrap_err().to_string();
        assert!(err.starts_with("config/audio.toml: "), "{err}");
    }

    #[test]
    fn parses_modules_in_order_with_kinds_and_settings() {
        let config = EngineConfig::parse(
            r#"
            [engine]
            modules = ["synth", "pulse"]

            [modules.synth]
            kind = "audio"
            device = "none"

            [modules.pulse]
            rate = 60

            [modules.unused]
            x = 1
            "#,
        )
        .unwrap();
        let names: Vec<(&str, &str)> = config.modules.iter().map(|m| (m.name.as_str(), m.kind.as_str())).collect();
        assert_eq!(names, [("synth", "audio"), ("pulse", "pulse")]);
        assert_eq!(config.modules[0].settings.table().get("device").and_then(|v| v.as_str()), Some("none"));
        assert!(config.modules[0].settings.table().get("kind").is_none());
        assert_eq!(config.vscode.as_deref(), Some(okami_vscode::DEFAULT_ADDRESS));
        assert_eq!(config.update_rate, 30.0);
    }

    #[test]
    fn reports_mistakes() {
        assert!(EngineConfig::parse("[engine]\nmodulez = []").unwrap_err().contains("modulez"));
        assert!(EngineConfig::parse("[engine]\nmodules = [\"a\", \"a\"]").unwrap_err().contains("twice"));
        assert!(EngineConfig::parse("[engine]\nupdate_rate = 0").unwrap_err().contains("positive"));
        assert_eq!(EngineConfig::parse("[vscode]\naddress = \"off\"").unwrap().vscode, None);
        assert!(EngineConfig::parse("").unwrap().modules.is_empty());
        assert!(EngineConfig::parse("[engine]\nworkers = 0").unwrap_err().contains("at least 1"));
    }

    #[test]
    fn a_project_without_vscode_never_connects() {
        let config = EngineConfig::parse("[vscode]\naddress = \"127.0.0.1:9\"").unwrap();
        let project = Project::in_memory(".", "test", config);
        // Whatever OKAMI_VSCODE says where the tests run.
        assert_eq!(project.without_vscode().vscode_address(), None);
    }

    #[test]
    fn workers_default_to_automatic() {
        assert_eq!(EngineConfig::parse("").unwrap().workers, None);
        assert_eq!(EngineConfig::parse("[engine]\nworkers = 3").unwrap().workers, Some(3));
    }

    #[test]
    fn workstreams_have_threads_unless_told_otherwise() {
        assert!(!EngineConfig::parse("").unwrap().takes_turns());
        assert!(EngineConfig::parse("[engine]\nthreads = false").unwrap().takes_turns());
    }
}
