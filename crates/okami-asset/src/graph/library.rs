//! Material functions by path: read, checked, cached
//! (docs/design/materials.md §2.2, §7).
//!
//! A path names a `.function.toml` file (a graph) or a `.wgsl` one without
//! its extension: `functions/glow` is `<content>/functions/glow.function.toml`
//! or `<content>/functions/glow.wgsl`; `engine:functions/lambert` is one of the files embedded in the engine
//! ([`ENGINE_FUNCTIONS`], [`ENGINE_WGSL_FUNCTIONS`]).

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    rc::Rc,
};

use super::{FunctionGraph, Functions, Signature, check_function};

/// The functions embedded in the engine, by path (without `engine:`).
pub static ENGINE_FUNCTIONS: &[(&str, &str)] = &[
    ("functions/unlit", include_str!("../../content/functions/unlit.function.toml")),
    ("functions/blinn_phong", include_str!("../../content/functions/blinn_phong.function.toml")),
    ("functions/fresnel_schlick", include_str!("../../content/functions/fresnel_schlick.function.toml")),
    ("functions/normal_from_map", include_str!("../../content/functions/normal_from_map.function.toml")),
    ("functions/rim", include_str!("../../content/functions/rim.function.toml")),
    ("functions/triplanar", include_str!("../../content/functions/triplanar.function.toml")),
    ("functions/remap", include_str!("../../content/functions/remap.function.toml")),
    ("functions/rotate_uv", include_str!("../../content/functions/rotate_uv.function.toml")),
    ("functions/hash", include_str!("../../content/functions/hash.function.toml")),
    ("functions/noise", include_str!("../../content/functions/noise.function.toml")),
    ("functions/hash2", include_str!("../../content/functions/hash2.function.toml")),
    ("functions/fbm", include_str!("../../content/functions/fbm.function.toml")),
    ("functions/voronoi", include_str!("../../content/functions/voronoi.function.toml")),
    ("functions/checker", include_str!("../../content/functions/checker.function.toml")),
    ("functions/tile", include_str!("../../content/functions/tile.function.toml")),
    ("functions/bricks", include_str!("../../content/functions/bricks.function.toml")),
    ("functions/disc", include_str!("../../content/functions/disc.function.toml")),
    ("functions/srgb_to_linear", include_str!("../../content/functions/srgb_to_linear.function.toml")),
    ("functions/linear_to_srgb", include_str!("../../content/functions/linear_to_srgb.function.toml")),
];

/// Those written in WGSL.
pub static ENGINE_WGSL_FUNCTIONS: &[(&str, &str)] = &[
    ("functions/lambert", include_str!("../../content/functions/lambert.wgsl")),
    ("functions/cook_torrance", include_str!("../../content/functions/cook_torrance.wgsl")),
];

/// The prefix of the engine's functions' paths.
pub const ENGINE: &str = "engine:";

/// The file extension of a function that's a graph, after its path.
pub const EXTENSION: &str = ".function.toml";

/// The file extension of a function written in WGSL, after its path.
pub const WGSL_EXTENSION: &str = ".wgsl";

/// A function file's text, by what it's written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FunctionText {
    Graph(String),
    Wgsl(String),
}

/// The file of the function at `path`, given which files there are: its
/// name in the content folder, and whether it's WGSL.
pub fn function_files(path: &str, exists: impl Fn(&str) -> bool) -> Result<(String, bool), String> {
    let (graph, wgsl) = (format!("{path}{EXTENSION}"), format!("{path}{WGSL_EXTENSION}"));
    match (exists(&graph), exists(&wgsl)) {
        (true, true) => Err(format!("both {graph} and {wgsl} are `{path}`: rename one")),
        (true, false) => Ok((graph, false)),
        (false, true) => Ok((wgsl, true)),
        (false, false) => Err(format!("no function at `{path}` ({graph} or {wgsl})")),
    }
}

/// Where a [`Library`] reads a project's function files.
pub trait FunctionSource {
    /// The text of the function at `path` (`functions/lambert`).
    fn read(&self, path: &str) -> Result<FunctionText, String>;
}

/// A content folder: `path` is `<folder>/<path>.function.toml`, or `.wgsl`.
pub struct Folder(pub PathBuf);

impl FunctionSource for Folder {
    fn read(&self, path: &str) -> Result<FunctionText, String> {
        let (file, wgsl) = function_files(path, |file| self.0.join(file).is_file())?;
        let file = self.0.join(file);
        let text = std::fs::read_to_string(&file).map_err(|err| format!("can't read {}: {err}", file.display()))?;
        Ok(if wgsl { FunctionText::Wgsl(text) } else { FunctionText::Graph(text) })
    }
}

/// Function texts by path (a WGSL one's with its `.wgsl`), for tests and tools.
impl FunctionSource for BTreeMap<String, String> {
    fn read(&self, path: &str) -> Result<FunctionText, String> {
        let wgsl = self.get(&format!("{path}{WGSL_EXTENSION}")).cloned().map(FunctionText::Wgsl);
        let graph = self.get(path).cloned().map(FunctionText::Graph);
        graph.or(wgsl).ok_or_else(|| format!("no function at `{path}`"))
    }
}

/// Only the engine's functions.
pub struct EngineOnly;

impl FunctionSource for EngineOnly {
    fn read(&self, path: &str) -> Result<FunctionText, String> {
        Err(format!("no function at `{path}` (only `{ENGINE}` ones here)"))
    }
}

/// Functions with their graphs: what expanding a graph needs
/// ([`expand_material`](super::expand_material)).
pub trait FunctionGraphs: Functions {
    /// The checked function at `path`.
    fn function(&self, path: &str) -> Result<Rc<FunctionGraph>, String>;
}

/// Functions read from a [`FunctionSource`] (and the engine's), each read
/// and checked once. A function that calls itself, through others or not,
/// is refused.
pub struct Library<S> {
    source: S,
    loaded: RefCell<HashMap<String, Result<Rc<FunctionGraph>, String>>>,
    /// The functions being checked, outermost first: a cycle's path.
    checking: RefCell<Vec<String>>,
    /// The project files read (not the engine's): what a material built
    /// with this library depends on.
    read: RefCell<BTreeSet<String>>,
}

impl<S: FunctionSource> Library<S> {
    pub fn new(source: S) -> Self {
        Self { source, loaded: RefCell::default(), checking: RefCell::default(), read: RefCell::default() }
    }

    /// The project's function files read so far (`functions/lambert`),
    /// sorted; the engine's aren't files.
    pub fn dependencies(&self) -> Vec<String> {
        self.read.borrow().iter().cloned().collect()
    }

    fn load(&self, path: &str) -> Result<Rc<FunctionGraph>, String> {
        if let Some(done) = self.loaded.borrow().get(path) {
            return done.clone();
        }
        if self.checking.borrow().iter().any(|p| p == path) {
            let mut chain = self.checking.borrow().clone();
            let start = chain.iter().position(|p| p == path).unwrap_or(0);
            chain.drain(..start);
            chain.push(path.to_owned());
            return Err(format!("calls itself ({})", chain.join(" → ")));
        }
        self.checking.borrow_mut().push(path.to_owned());
        let result = self.read_and_check(path);
        self.checking.borrow_mut().pop();
        self.loaded.borrow_mut().insert(path.to_owned(), result.clone());
        result
    }

    fn read_and_check(&self, path: &str) -> Result<Rc<FunctionGraph>, String> {
        let text = match path.strip_prefix(ENGINE) {
            Some(engine) => {
                let find = |list: &[(&str, &str)]| list.iter().find(|(p, _)| *p == engine).map(|(_, text)| text.to_string());
                let graph = find(ENGINE_FUNCTIONS).map(FunctionText::Graph);
                graph.or_else(|| find(ENGINE_WGSL_FUNCTIONS).map(FunctionText::Wgsl)).ok_or_else(|| {
                    let all = ENGINE_FUNCTIONS.iter().chain(ENGINE_WGSL_FUNCTIONS);
                    let names: Vec<_> = all.map(|(p, _)| format!("{ENGINE}{p}")).collect();
                    format!("the engine has no such function (it has {})", names.join(", "))
                })?
            }
            None => {
                if path.contains(':') || path.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
                    return Err(format!("`{path}` isn't a path in the content folder"));
                }
                self.read.borrow_mut().insert(path.to_owned());
                self.source.read(path)?
            }
        };
        let broken = |errors: Vec<super::GraphError>| {
            let list: Vec<String> = errors.iter().map(ToString::to_string).collect();
            format!("broken: {}", list.join("; "))
        };
        let text = match text {
            FunctionText::Graph(text) => text,
            FunctionText::Wgsl(text) => return FunctionGraph::parse_wgsl(path, &text).map(Rc::new).map_err(broken),
        };
        let function = FunctionGraph::parse(&text).map_err(broken)?;
        check_function(&function, self).map_err(broken)?;
        Ok(Rc::new(function))
    }
}

impl<S: FunctionSource> Functions for Library<S> {
    fn signature(&self, path: &str) -> Result<Signature, String> {
        self.load(path).map(|f| f.signature())
    }
}

impl<S: FunctionSource> FunctionGraphs for Library<S> {
    fn function(&self, path: &str) -> Result<Rc<FunctionGraph>, String> {
        self.load(path)
    }
}
