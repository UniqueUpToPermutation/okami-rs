//! Material functions by path: read, checked, cached
//! (docs/design/materials.md §2.2, §7).
//!
//! A path names a `.function.toml` file (a graph), a `.wgsl` or a `.rs` one
//! without its extension: `functions/glow` is
//! `<content>/functions/glow.function.toml`, `glow.wgsl` or `glow.rs` there. `engine:functions/lambert` is one of the
//! engine's: a file embedded in it ([`ENGINE_FUNCTIONS`]), or written in Rust ([`functions::engine`]).

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    rc::Rc,
};

use super::{FunctionGraph, Functions, Signature, check_function};
use crate::functions;

/// The engine's functions written in WGSL, by path (without `engine:`).
/// (Those in Rust: [`functions::engine`].)
pub static ENGINE_FUNCTIONS: &[(&str, &str)] = &[
    ("functions/blinn_phong", include_str!("../../content/functions/blinn_phong.wgsl")),
    ("functions/lambert", include_str!("../../content/functions/lambert.wgsl")),
    ("functions/cook_torrance", include_str!("../../content/functions/cook_torrance.wgsl")),
    ("functions/layers", include_str!("../../content/functions/layers.wgsl")),
    ("functions/sample_inside", include_str!("../../content/functions/sample_inside.wgsl")),
    ("functions/triplanar", include_str!("../../content/functions/triplanar.wgsl")),
];

/// Every function of the engine's, by path (`engine:functions/lambert`).
pub fn engine_functions() -> Vec<String> {
    let files = ENGINE_FUNCTIONS.iter().map(|(path, _)| format!("{ENGINE}{path}"));
    let rust = functions::engine::FUNCTIONS.iter().map(|f| format!("{ENGINE}functions/{}", f.name));
    let mut all: Vec<String> = files.chain(rust).collect();
    all.sort();
    all
}

/// The prefix of the engine's functions' paths.
pub const ENGINE: &str = "engine:";

/// The file extension of a function that's a graph, after its path.
pub const EXTENSION: &str = FunctionKind::Graph.extension();

/// What a function's file is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionKind {
    Graph,
    Wgsl,
    Rust,
}

impl FunctionKind {
    pub const ALL: [Self; 3] = [Self::Graph, Self::Wgsl, Self::Rust];

    /// What its file's name ends in, after its path.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Graph => ".function.toml",
            Self::Wgsl => ".wgsl",
            Self::Rust => ".rs",
        }
    }
}

/// A function file's text, and what it's written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionText {
    pub kind: FunctionKind,
    pub text: String,
}

/// The file of the function at `path`, given which files there are: its
/// name in the content folder, and what it's written in.
pub fn function_files(path: &str, exists: impl Fn(&str) -> bool) -> Result<(String, FunctionKind), String> {
    let files = FunctionKind::ALL.map(|kind| (format!("{path}{}", kind.extension()), kind));
    let mut found = files.iter().filter(|(file, _)| exists(file));
    match (found.next(), found.next()) {
        (Some((a, _)), Some((b, _))) => Err(format!("both {a} and {b} are `{path}`: rename one")),
        (Some(file), None) => Ok(file.clone()),
        _ => {
            let [(graph, _), (wgsl, _), (rust, _)] = files;
            Err(format!("no function at `{path}` ({graph}, {wgsl} or {rust})"))
        }
    }
}

/// Where a [`Library`] reads a project's function files.
pub trait FunctionSource {
    /// The text of the function at `path` (`functions/lambert`).
    fn read(&self, path: &str) -> Result<FunctionText, String>;
}

/// A content folder: `path` is `<folder>/<path>.function.toml`, `.wgsl` or `.rs`.
pub struct Folder(pub PathBuf);

impl FunctionSource for Folder {
    fn read(&self, path: &str) -> Result<FunctionText, String> {
        let (file, kind) = function_files(path, |file| self.0.join(file).is_file())?;
        let file = self.0.join(file);
        let text = std::fs::read_to_string(&file).map_err(|err| format!("can't read {}: {err}", file.display()))?;
        Ok(FunctionText { kind, text })
    }
}

/// Function texts by path (one in code's with its `.wgsl` or `.rs`), for tests and tools.
impl FunctionSource for BTreeMap<String, String> {
    fn read(&self, path: &str) -> Result<FunctionText, String> {
        let file = |kind: FunctionKind| match kind {
            FunctionKind::Graph => self.get(path),
            _ => self.get(&format!("{path}{}", kind.extension())),
        };
        let found = FunctionKind::ALL.iter().find_map(|&kind| Some(FunctionText { kind, text: file(kind)?.clone() }));
        found.ok_or_else(|| format!("no function at `{path}`"))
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

    /// `function` at `path`, instead of what a file there says.
    pub fn with(self, path: &str, function: Rc<FunctionGraph>) -> Self {
        self.loaded.borrow_mut().insert(path.to_owned(), Ok(function));
        self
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
        let broken = |errors: Vec<super::GraphError>| {
            let list: Vec<String> = errors.iter().map(ToString::to_string).collect();
            format!("broken: {}", list.join("; "))
        };
        let text = match path.strip_prefix(ENGINE) {
            Some(engine) => {
                let find = |list: &[(&str, &str)]| list.iter().find(|(p, _)| *p == engine).map(|(_, text)| text.to_string());
                let rust = |name: &str| functions::engine::FUNCTIONS.iter().find(|f| f.name == name);
                if let Some(function) = engine.strip_prefix("functions/").and_then(rust) {
                    return FunctionGraph::from_rust(function).map(Rc::new).map_err(broken);
                }
                find(ENGINE_FUNCTIONS).map(|text| FunctionText { kind: FunctionKind::Wgsl, text }).ok_or_else(|| {
                    format!("the engine has no such function (it has {})", engine_functions().join(", "))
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
        let function = match text.kind {
            FunctionKind::Graph => FunctionGraph::parse(&text.text).map_err(broken)?,
            FunctionKind::Wgsl => return FunctionGraph::parse_wgsl(path, &text.text).map(Rc::new).map_err(broken),
            FunctionKind::Rust => return FunctionGraph::parse_rust(path, &text.text).map(Rc::new).map_err(broken),
        };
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
