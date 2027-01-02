//! **Generators** (docs/design/scene-generators.md): graphs in a scene
//! (`A.scene.toml`, beside its `[[entity]]` tables) or a library
//! (`A.gen.toml`, or by the kind it makes, `A.mesh.toml`), each making named assets (its outputs): textures,
//! materials, meshes, brush sets, particles and prefabs (saved as scenes), from one graph. A scene names its own outputs as
//! `#generator.output`; anything names any file's by path
//! (`materials.gen.toml#stone.albedo`, `scenes/main.scene.toml#rock.mesh`).
//!
//! ```toml
//! # prefabs/rock.scene.toml (or a library, prefabs/rock.gen.toml)
//! [parameters]                      # what a placement may change: `scene.<name>` in its generators
//! tint = { type = "vec3", default = [0.42, 0.38, 0.33] }
//!
//! [generators.rock]
//! size = 256                        # its texture outputs' size, srgb, mips
//! [generators.rock.nodes]
//! face  = { op = "smoothstep", low = 0.0, high = 0.3, x = "uv.x" }
//! texel = { op = "sample", texture = "albedo", uv = "uv" }   # an output of its own, by name
//!
//! [generators.rock.outputs.albedo]  # a texture: baked
//! value = { op = "mix", a = [0.1, 0.1, 0.1], b = "scene.tint", t = "face" }
//!
//! [generators.rock.outputs.material]  # a material: a shader for `domain`
//! op     = "material"
//! domain = "mesh"
//! color  = "texel.rgb"
//!
//! [generators.rock.outputs.mesh]    # a mesh: built once, its primitives' sizes numbers
//! value = { op = "sphere", radius = 0.5 }
//! ```
//!
//! **An output is a value, and its type says what's saved**
//! ([`OutputKind`]): a number or a colour bakes a texture, a mesh is saved
//! as a mesh, a brush set (`brush_set`) as a brush set, a prefab (`entity`,
//! `scatter`, ...) as a scene. It names a node (`mesh = "ball"`), is one
//! written inline, or a table with it as its `value`, beside a texture's
//! settings. A `material` and `particles` are whole things, not values
//! other nodes read: an output is one, or names the node that is.
//!
//! [`GeneratorFile::parse`] reads the file, and [`GeneratorFile::split`]
//! checks it and splits each output out as the graph that makes it
//! ([`Split`]): a texture graph of one output, a material, or a mesh
//! graph of one output (domain `geometry`), each with only the nodes it reads, its references to
//! textures made texture parameters (defaulting to their part,
//! `#rock.albedo`) and `scene.<name>` a parameter `scene__<name>`. Those
//! graphs are checked as today's are; on top of that:
//!
//! - **a graph reads another output only if it's a texture** (its own by
//!   name, another generator's as `#generator.output`, another file's as
//!   `<path>.gen.toml#generator.output` or `<path>.scene.toml#…`);
//! - **baked values reach a shader only as textures** (G12): a node that
//!   both a material and a texture or mesh output read is an error;
//! - **no output reads itself**, through any others (a cycle names its
//!   path);
//! - a mesh output's value is a mesh: a primitive (`cube`, `quad`,
//!   `sphere`, `tube`), its sizes numbers computed from numbers and
//!   parameters ([`plan_mesh`](super::plan_mesh) builds it, a block per
//!   node).
//!
//! Errors name the generator, and the node and input when they're about
//! one ([`GeneratorError`]). Content builds every output
//! (`import::GeneratorImporter`); a preview one at a time
//! (`import::GeneratorBuild`).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;

use super::file::{
    RESOLUTION_ELSEWHERE, quoted, read_comments, read_input, read_layout, read_nodes_with, read_parameters,
    read_texture_setting,
};
use super::view::rewrite_node;
use super::{
    Comment, Domain, Functions, ParticlesOutput, Graph, GraphError, Input, LayerTextures, MaterialGraph, Node, ParamDefault, Parameter, Per,
    Ref, TextureOverride, TextureSettings, Type, check_material, is_identifier,
};
use crate::{BlendMode, ShaderKind, TextureFilter};

/// A generator file: generators and the parameters they read. See the
/// [module docs](self).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GeneratorFile {
    /// `[parameters]`: values a placement of its scene may change (later),
    /// read as `scene.<name>`.
    pub parameters: Vec<Parameter>,
    /// `[generators.<name>]`, by name.
    pub generators: Vec<Generator>,
}

/// One generator: a graph and the assets it makes.
#[derive(Debug, Clone, PartialEq)]
pub struct Generator {
    pub name: String,
    /// Its texture outputs' `size`, `srgb` and `mips`, unless one says
    /// otherwise.
    pub texture: TextureSettings,
    /// Its own knobs (`[generators.<name>.parameters]`), as a material's.
    pub parameters: Vec<Parameter>,
    /// The nodes (`[nodes]`; nodes written inline in an output get the id
    /// `output.<output>.<key>`). `graph.output` is empty: outputs are
    /// [`outputs`](Self::outputs).
    pub graph: Graph,
    pub outputs: Vec<GeneratorOutput>,
    /// Where the editor draws each node, as a material's `[layout]`.
    pub layout: Vec<(String, [f32; 2])>,
    pub comments: Vec<Comment>,
    /// `[[layers]]`: what its terrain materials' ground can be painted with.
    pub layers: Vec<LayerTextures>,
    /// `[preview]`: the colour (linear) a mesh output's pictures are drawn in, by its name. A
    /// mesh has none of its own: what draws it does, and a picture of it alone is clay without.
    pub preview: Vec<(String, [f32; 3])>,
}

impl Generator {
    pub fn output(&self, name: &str) -> Option<&GeneratorOutput> {
        self.outputs.iter().find(|o| o.name == name)
    }

    /// The output of this file `name` names as a setting does: one of this
    /// generator's by its name (`tile`, `#tile`), or any by part
    /// (`#tile.material`).
    fn names_output(&self, name: &str) -> Option<Part> {
        let bare = name.strip_prefix('#').unwrap_or(name);
        if self.output(bare).is_some() {
            return Some(Part::here(&self.name, bare));
        }
        Part::parse(name).ok().filter(|p| p.file.is_none())
    }

    /// The colour the pictures of its output `name` are drawn in, if it says.
    pub fn preview_color(&self, name: &str) -> Option<[f32; 3]> {
        self.preview.iter().find(|(output, _)| output == name).map(|(_, rgb)| *rgb)
    }

    /// The ids of the nodes `output` reads, through others: its graph's
    /// nodes (another output's aren't).
    pub fn reads(&self, output: &GeneratorOutput) -> BTreeSet<String> {
        self.names_read(output).into_iter().filter(|name| self.graph.node(name).is_some()).collect()
    }

    /// Every name `output` reads, through its nodes: the nodes, and the
    /// rest (parameters, built-in inputs, other outputs).
    pub fn names_read(&self, output: &GeneratorOutput) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut todo: Vec<String> = Vec::new();
        for (_, input) in &output.inputs {
            if let Input::Ref(r) = input {
                todo.push(r.base.clone());
            }
        }
        while let Some(name) = todo.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(node) = self.graph.node(&name) {
                todo.extend(node_refs(node).into_iter().map(|r| r.base));
            }
        }
        seen
    }
}

/// An asset a generator makes.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratorOutput {
    pub name: String,
    pub kind: OutputKind,
    /// What it's wired to: its `value`; a material's domain outputs
    /// (`color`, `opacity`, ...).
    pub inputs: Vec<(String, Input)>,
    /// Particles' settings.
    pub particles: Option<Box<ParticlesOutput>>,
}

/// What an output is, with its own settings: said by the value it's wired
/// to ([`OutputKind::of_op`]), never written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OutputKind {
    /// Baked, a texture at a time; its settings over the generator's.
    Texture(TextureOverride),
    /// A shader for a pass.
    Material { domain: ShaderKind, blend: BlendMode, double_sided: bool },
    /// Built when the content builds.
    Mesh,
    /// A brush set: its tileset's tiles as brushes, written when the
    /// content builds (docs/design/content-brushes.md).
    Brushes,
    /// Entities, saved as a scene when the content builds.
    Prefab,
    /// Particles: how they're born, move and look, its settings
    /// [`GeneratorOutput::particles`] (docs/design/particles.md).
    Particles,
}

impl OutputKind {
    /// What an output wired to a node of op `op` is: the type the op makes
    /// decides (a mesh, a brush set, a prefab), and a number or a colour is
    /// a texture's.
    pub fn of_op(op: &str) -> Self {
        match (op, super::ops::builtin(op).and_then(|o| o.makes())) {
            (MATERIAL, _) => Self::Material {
                domain: ShaderKind::Mesh,
                blend: BlendMode::default(),
                double_sided: false,
            },
            (PARTICLES, _) => Self::Particles,
            (_, Some(Type::Mesh)) => Self::Mesh,
            // (A tileset alone is refused, saying what it needs.)
            (_, Some(Type::Brushes | Type::Tileset)) => Self::Brushes,
            // (Lines alone are refused, saying what an output can be.)
            (_, Some(Type::Prefab | Type::Lines)) => Self::Prefab,
            _ => Self::Texture(TextureOverride::default()),
        }
    }

    /// The asset saved, as its [`Asset::KIND`](crate::Asset::KIND) says it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Texture(_) => "texture",
            Self::Material { .. } => "material",
            Self::Mesh => "mesh",
            Self::Brushes => "brushes",
            Self::Prefab => "scene",
            Self::Particles => "particles",
        }
    }
}

/// The op of a material: its inputs are its domain's (`color`, `opacity`),
/// computed per pixel, so it isn't a value other nodes read. Only an output
/// is wired to one.
const MATERIAL: &str = "material";
/// The op of particles: settings and functions, only an output's too.
const PARTICLES: &str = "particles";

/// A generator's output named by part: `#rock.albedo` (this file's), or
/// `materials.gen.toml#stone.albedo` (another file's, a library or a
/// scene).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Part {
    /// The file's path (a library's or a scene's); `None`: this one.
    pub file: Option<String>,
    pub generator: String,
    pub output: String,
}

impl Part {
    /// From its text (`#rock.albedo`, `<path>.gen.toml#rock.albedo`).
    pub fn parse(text: &str) -> Result<Part, String> {
        let r = Ref::parse_part(text)?;
        if let Some((file, _)) = r.part()
            && !file.is_empty()
            && !GeneratorFile::holds(file)
        {
            return Err(format!("`{text}`: `{file}` holds no generators (a `.gen.toml`, `.material.toml`, `.mesh.toml`, `.texture.toml`, `.brushes.toml`, `.particles.toml` or a scene does)"));
        }
        if r.path.len() != 1 {
            return Err(format!("`{text}` isn't an output: `#generator.output`, nothing after it"));
        }
        Part::of(&r).ok_or_else(|| format!("`{text}` isn't an output"))
    }

    /// A reference by part ([`Ref::parse_part`]), without what follows its
    /// output.
    fn of(r: &Ref) -> Option<Part> {
        let (file, generator) = r.part()?;
        Some(Part {
            file: (!file.is_empty()).then(|| file.to_owned()),
            generator: generator.to_owned(),
            output: r.path.first()?.clone(),
        })
    }

    /// This file's output `output` of `generator`.
    pub fn here(generator: &str, output: &str) -> Part {
        Part { file: None, generator: generator.to_owned(), output: output.to_owned() }
    }
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}.{}", self.file.as_deref().unwrap_or(""), self.generator, self.output)
    }
}

/// A problem with a generator file: the generator it's in (`None`: the
/// file's `[parameters]`, `[generators]` or other keys), then the node and
/// input, as a graph's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratorError {
    pub generator: Option<String>,
    pub error: GraphError,
}

impl GeneratorError {
    fn new(generator: &str, error: GraphError) -> Self {
        Self { generator: Some(generator.to_owned()), error }
    }

    fn file(message: impl Into<String>) -> Self {
        Self { generator: None, error: GraphError::file(message) }
    }
}

impl fmt::Display for GeneratorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.generator {
            Some(generator) => write!(f, "generator `{generator}`: {}", self.error),
            None => write!(f, "{}", self.error),
        }
    }
}

impl std::error::Error for GeneratorError {}

/// One output, split out of its generator as what makes it: see
/// [`GeneratorFile::split`].
#[derive(Debug, Clone, PartialEq)]
pub struct SplitOutput {
    /// Which it is.
    pub part: Part,
    pub made: Split,
    /// The outputs it reads (textures) or places (a prefab's), this file's
    /// and others', each once: what must be made first.
    pub reads: Vec<Part>,
}

/// What makes an output.
#[derive(Debug, Clone, PartialEq)]
pub enum Split {
    /// A texture graph (domain `texture`) of one output, named as the
    /// output is.
    Texture(MaterialGraph),
    /// A material graph for its pass.
    Material(MaterialGraph),
    /// A mesh graph (domain `geometry`) of one output, named as the
    /// output is.
    Mesh(MaterialGraph),
    /// A brush set's graph (domain `brushes`): its `brush_set` node
    /// (`material` in full: `#tile.material`), wired to its one output
    /// (named as the output is), and the tileset it reads.
    Brushes(MaterialGraph),
    /// A prefab graph (domain `prefab`) of one output, named as the output
    /// is; the outputs its components name in full.
    Prefab(MaterialGraph),
    /// Particles: their settings (`material` in full: `#embers.material`).
    /// `graph` (domain `particles`) has only their generator's parameters;
    /// `elsewhere`: the names its other outputs read.
    Particles { graph: MaterialGraph, particles: Box<ParticlesOutput>, elsewhere: BTreeSet<String> },
}

impl Split {
    /// The graph that makes it.
    pub fn graph(&self) -> &MaterialGraph {
        match self {
            Self::Texture(graph)
            | Self::Material(graph)
            | Self::Mesh(graph)
            | Self::Brushes(graph)
            | Self::Prefab(graph)
            | Self::Particles { graph, .. } => graph,
        }
    }
}

/// Names the split graphs make (`scene__tint`, `rock__albedo`): `__` is
/// refused in a generator's own names, so they can't clash.
const JOIN: &str = "__";

// ---- reading -------------------------------------------------------------------

impl GeneratorFile {
    /// What a file of generators and nothing else (a library) ends in:
    /// the kind it makes (`player.mesh.toml`; best one graph a file), or
    /// `gen.toml` for one making several kinds.
    pub const LIBRARIES: &[&str] = &["gen.toml", "material.toml", "mesh.toml", "texture.toml", "brushes.toml", "particles.toml"];
    /// The scenes generators may be in, beside their entities.
    const SCENES: &[&str] = &["scene.toml", "prefab.toml"];

    /// Whether `path` (without a part) is a file generators may be in: a
    /// library or a scene.
    pub fn holds(path: &str) -> bool {
        Self::is_library(path) || crate::import::has_extension(path, Self::SCENES)
    }

    /// Whether `path` is a library of generators ([`Self::LIBRARIES`]).
    pub fn is_library(path: &str) -> bool {
        crate::import::has_extension(path, Self::LIBRARIES)
    }

    /// The kind of asset a library's name says it makes: `player.mesh.toml`
    /// a `mesh`; `None` for a `.gen.toml`, or no library.
    pub fn named_kind(path: &str) -> Option<&'static str> {
        let ending = Self::LIBRARIES.iter().find(|ending| crate::import::has_extension(path, &[ending]))?;
        ending.strip_suffix(".toml").filter(|kind| *kind != "gen")
    }

    /// What the file's path alone names (`blocks/player.mesh.toml`): its
    /// only output, or the only one no other of its outputs uses (an
    /// effect's particles, beside the material they're drawn with; a
    /// prefab, beside the meshes it places).
    pub fn main_output(&self) -> Option<Part> {
        let mut used = BTreeSet::new();
        for generator in &self.generators {
            let here = |output: &str| Part::here(&generator.name, output);
            let mut refs: Vec<Ref> = generator.graph.nodes.iter().flat_map(node_refs).collect();
            for output in &generator.outputs {
                refs.extend(output.inputs.iter().filter_map(|(_, input)| match input {
                    Input::Ref(r) => Some(r.clone()),
                    _ => None,
                }));
                if let Some(material) = output.particles.as_ref().and_then(|p| p.material.as_deref()) {
                    used.extend(generator.names_output(material));
                }
            }
            for node in &generator.graph.nodes {
                let mut settings = node.settings.clone();
                for (key, value) in settings.iter_mut().filter(|(key, _)| *key != "tiles") {
                    super::prefab::strings_mut(value, &mut |s| {
                        if s.starts_with('#') || (node.op == "brush_set" && key == "material") {
                            used.extend(generator.names_output(s));
                        }
                    });
                }
            }
            used.extend(refs.iter().filter_map(|r| match Part::of(r) {
                Some(part) => part.file.is_none().then_some(part),
                None => generator.output(&r.base).map(|o| here(&o.name)),
            }));
        }
        let mut parts = self
            .generators
            .iter()
            .flat_map(|g| g.outputs.iter().map(|o| Part::here(&g.name, &o.name)))
            .filter(|part| !used.contains(part));
        let first = parts.next()?;
        parts.next().is_none().then_some(first)
    }

    /// The top-level keys of a scene's own (its entities, animations and
    /// state machines), not its generators': skipped here.
    pub const SCENE_KEYS: [&str; 10] = ["entity", "animation", "track", "sound", "clip", "timeline", "machine", "state", "transition", "behaviours"];

    /// What of a scene's (or library's) text is its generators: the file
    /// without its own tables ([`Self::SCENE_KEYS`]), but for the entities if
    /// one reads them (a `scene` node without a `path`), as TOML (`None`: no generators or
    /// parameters in it, or it doesn't parse). What a build checks to know
    /// whether a scene's generators changed.
    pub fn section(text: &str) -> Option<String> {
        let mut table = text.parse::<toml::Table>().ok()?;
        let reads_own = table.get("generators").is_some_and(reads_its_scene);
        for key in Self::SCENE_KEYS.into_iter().filter(|key| *key != "entity" || !reads_own) {
            table.remove(key);
        }
        if !table.contains_key("generators") && !table.contains_key("parameters") {
            return None;
        }
        toml::to_string(&table).ok()
    }

    /// Read a scene's or library's generators. Every problem found is
    /// returned. A scene's own tables ([`Self::SCENE_KEYS`]) aren't read here.
    pub fn parse(text: &str) -> Result<GeneratorFile, Vec<GeneratorError>> {
        let table = text.parse::<toml::Table>().map_err(|err| vec![GeneratorError::file(err.message())])?;
        let mut errors = Vec::new();
        for key in table.keys().filter(|k| !matches!(k.as_str(), "parameters" | "generators") && !Self::SCENE_KEYS.contains(&k.as_str())) {
            errors.push(GeneratorError::file(format!(
                "unknown key `{key}` (generators are in [parameters] and [generators]; a scene's entities in [[entity]], its animations in [[animation]], [[track]], [[sound]] and [timeline], its state machines in [[machine]], [[state]] and [[transition]])"
            )));
        }
        let mut file = GeneratorFile::default();
        if let Some(value) = table.get("parameters") {
            let mut found = Vec::new();
            match value.as_table() {
                Some(t) => file.parameters = read_parameters(t, &mut found),
                None => found.push(GraphError::file("`[parameters]` is a table")),
            }
            for parameter in &file.parameters {
                if parameter.ty == Type::Texture {
                    found.push(GraphError::file(format!(
                        "parameter `{}`: a placement's parameters are values (f32, vec2..vec4, bool), not textures",
                        parameter.name
                    )));
                }
                if parameter.per == Per::Instance {
                    found.push(GraphError::file(format!(
                        "parameter `{}`: `per` is a material's: these are set per placement",
                        parameter.name
                    )));
                }
            }
            errors.extend(found.into_iter().map(|error| GeneratorError { generator: None, error }));
        }
        if let Some(value) = table.get("generators") {
            match value.as_table() {
                Some(t) => {
                    for (name, value) in t {
                        if !is_identifier(name) || name.contains(JOIN) {
                            errors.push(GeneratorError::file(format!(
                                "generator `{name}`: not a name (letters, digits, `_`; no `__`)"
                            )));
                            continue;
                        }
                        let mut found = Vec::new();
                        let generator = match value.as_table() {
                            Some(t) => read_generator(name, t, &mut found),
                            None => {
                                found.push(GraphError::file("a generator is a table (`[generators.<name>]`)"));
                                None
                            }
                        };
                        errors.extend(found.into_iter().map(|e| GeneratorError::new(name, e)));
                        file.generators.extend(generator);
                    }
                }
                None => errors.push(GeneratorError::file("`[generators]` is a table: a generator by its name")),
            }
        }
        if errors.is_empty() { Ok(file) } else { Err(errors) }
    }

    pub fn generator(&self, name: &str) -> Option<&Generator> {
        self.generators.iter().find(|g| g.name == name)
    }

    /// This file's output `part` names (`None`: no such output, or another
    /// file's).
    pub fn output(&self, part: &Part) -> Option<&GeneratorOutput> {
        match part.file {
            Some(_) => None,
            None => self.generator(&part.generator)?.output(&part.output),
        }
    }
}

fn read_generator(name: &str, table: &toml::Table, errors: &mut Vec<GraphError>) -> Option<Generator> {
    let mut generator = Generator {
        name: name.to_owned(),
        texture: TextureSettings::default(),
        parameters: Vec::new(),
        graph: Graph::default(),
        outputs: Vec::new(),
        layout: Vec::new(),
        comments: Vec::new(),
        layers: Vec::new(),
        preview: Vec::new(),
    };
    let mut outputs = None;
    let written = table.get("nodes").and_then(|n| n.as_table()).cloned().unwrap_or_default();
    for (key, value) in table {
        let table_of = |what: &str, errors: &mut Vec<GraphError>| {
            let t = value.as_table();
            if t.is_none() {
                errors.push(GraphError::file(format!("`[{what}]` is a table")));
            }
            t
        };
        match key.as_str() {
            "size" | "srgb" | "mips" => {
                let mut set = TextureOverride::default();
                match read_texture_setting(key, value, &mut set) {
                    Ok(()) => generator.texture = generator.texture.with(set),
                    Err(message) => errors.push(GraphError::file(message)),
                }
            }
            "parameters" => {
                if let Some(t) = table_of("parameters", errors) {
                    generator.parameters = read_parameters(t, errors);
                }
            }
            "nodes" => {
                if let Some(t) = table_of("nodes", errors) {
                    // (A material or particles are their output's to read.)
                    let mut nodes = t.clone();
                    nodes.retain(|_, node| whole(node).is_none());
                    generator.graph.nodes = read_nodes_with(&nodes, true, errors);
                }
            }
            "outputs" => outputs = table_of("outputs", errors),
            "layout" => {
                if let Some(t) = table_of("layout", errors) {
                    generator.layout = read_layout(t, errors);
                }
            }
            "comments" => {
                if let Some(t) = table_of("comments", errors) {
                    generator.comments = read_comments(t, errors);
                }
            }
            "layers" => read_layers(value, &mut generator.layers, errors),
            "preview" => {
                for (output, color) in table_of("preview", errors).into_iter().flatten() {
                    let list = color.as_array().map(Vec::as_slice).unwrap_or_default();
                    let parts: Vec<f32> = list.iter().filter_map(|v| v.as_float().or(v.as_integer().map(|i| i as f64))).map(|f| f as f32).collect();
                    match <[f32; 3]>::try_from(parts) {
                        Ok(rgb) if rgb.iter().all(|c| c.is_finite() && *c >= 0.0) => generator.preview.push((output.clone(), rgb)),
                        _ => errors.push(GraphError::file(format!("`[preview]`: `{output}` is a colour, like [0.2, 0.5, 0.1]"))),
                    }
                }
            }
            "domain" | "output" | "textures" => errors.push(GraphError::file(format!(
                "`{key}` is a graph file's: a generator's outputs are in `[outputs]`, each a value by its name"
            ))),
            other => errors.push(GraphError::file(format!(
                "unknown key `{other}` (a generator has size, srgb, mips, [parameters], [nodes], [outputs], [[layers]], [preview], [layout], [comments])"
            ))),
        }
    }
    let none = toml::Table::new();
    let outputs = outputs.unwrap_or(&none);
    for (out, value) in outputs {
        if let Some(output) = read_output(out, value, &written, outputs, &mut generator.graph.nodes, errors) {
            generator.outputs.push(output);
        }
    }
    for (name, _) in &generator.preview {
        let mesh = generator.output(name).is_some_and(|o| o.kind.name() == "mesh");
        if !mesh && errors.is_empty() {
            errors.push(GraphError::file(format!("`[preview]`: `{name}` isn't one of its mesh outputs")));
        }
    }
    for (id, node) in written.iter().filter(|(_, node)| whole(node).is_some()) {
        let saved = |value: &toml::Value| value.get("value").unwrap_or(value).as_str() == Some(id);
        if !outputs.values().any(saved) {
            let op = whole(node).unwrap_or_default();
            errors.push(GraphError::node(id, format!("a `{op}` is for an output to save: none is wired to it (`[outputs]` {op} = \"{id}\")")));
        }
    }
    let terrain = |o: &GeneratorOutput| matches!(o.kind, OutputKind::Material { domain: ShaderKind::Terrain, .. });
    if !generator.layers.is_empty() && !generator.outputs.iter().any(terrain) {
        errors.push(GraphError::file("`[[layers]]` are a terrain material's: none of its outputs is one (`domain = \"terrain\"`)"));
    }
    if generator.outputs.is_empty() && errors.is_empty() {
        errors.push(GraphError::file("no `[outputs]`: a generator makes at least one asset"));
    }
    // One namespace inside a generator: its nodes, parameters and outputs.
    let mut names = BTreeMap::new();
    let nodes = generator.graph.nodes.iter().filter(|n| !n.inline).map(|n| (n.id.as_str(), "a node"));
    let parameters = generator.parameters.iter().map(|p| (p.name.as_str(), "a parameter"));
    let outputs = generator.outputs.iter().map(|o| (o.name.as_str(), "an output"));
    for (id, what) in nodes.chain(parameters).chain(outputs) {
        if id == "scene" {
            errors.push(GraphError::node(id, "`scene` is the file's parameters (`scene.<name>`): not a name to use"));
        } else if id.contains(JOIN) {
            errors.push(GraphError::node(id, "`__` is kept for the names the build makes"));
        } else if let Some(first) = names.insert(id, what) {
            errors.push(GraphError::node(id, format!("is both {first} and {what}: one name each")));
        }
    }
    errors.is_empty().then_some(generator)
}

/// Whether a `scene` node without a `path` is written anywhere in `value`.
fn reads_its_scene(value: &toml::Value) -> bool {
    match value {
        toml::Value::Table(t) => {
            let op = t.get("op").and_then(|op| op.as_str());
            (op == Some("scene") && !t.contains_key("path")) || t.values().any(reads_its_scene)
        }
        toml::Value::Array(list) => list.iter().any(reads_its_scene),
        _ => false,
    }
}

/// `[[layers]]`, in order.
fn read_layers(value: &toml::Value, layers: &mut Vec<LayerTextures>, errors: &mut Vec<GraphError>) {
    let Some(list) = value.as_array() else {
        errors.push(GraphError::file("`[[layers]]` is a list of tables"));
        return;
    };
    for value in list {
        match LayerTextures::read(value) {
            Ok(layer) if layers.iter().any(|l| l.name == layer.name) => errors.push(GraphError::file(format!("two layers are named `{}`", layer.name))),
            Ok(layer) => layers.push(layer),
            Err(message) => errors.push(GraphError::file(message)),
        }
    }
    if layers.len() > crate::MAX_LAYERS {
        errors.push(GraphError::file(format!("{} layers: a terrain's material takes at most {}", layers.len(), crate::MAX_LAYERS)));
    }
}

/// The op of `node` as written, if it's one only an output is wired to: a
/// material or particles.
fn whole(node: &toml::Value) -> Option<&str> {
    node.get("op")?.as_str().filter(|op| matches!(*op, MATERIAL | PARTICLES))
}

/// What an output wired to `value` saves, by the type of what it names:
/// the op of a node, found in the generator's `nodes` as written, or one of
/// its other `outputs`.
fn saved(value: &toml::Value, nodes: &toml::Table, outputs: &toml::Table, depth: usize) -> OutputKind {
    let texture = OutputKind::Texture(TextureOverride::default());
    if depth > outputs.len() + 1 {
        return texture; // outputs naming each other: an error of its own
    }
    match value {
        toml::Value::Table(t) => match (t.get("op").and_then(|op| op.as_str()), t.get("value")) {
            (Some(op), _) => OutputKind::of_op(op),
            (None, Some(value)) => saved(value, nodes, outputs, depth + 1),
            (None, None) => texture,
        },
        toml::Value::String(name) => {
            let base = name.split('.').next().unwrap_or(name);
            match nodes.get(base).or_else(|| outputs.get(base)) {
                Some(value) => saved(value, nodes, outputs, depth + 1),
                None => texture,
            }
        }
        _ => texture,
    }
}

/// `[outputs]`' `name`: a value, whose type says what's saved
/// ([`OutputKind`]). A node's name, a node written inline, a number; or a
/// table with it as `value`, beside a texture's settings. `written`: the
/// generator's nodes as the file has them, `outputs`: its outputs. Nodes
/// written inline go to `nodes`.
fn read_output(
    name: &str,
    value: &toml::Value,
    written: &toml::Table,
    outputs: &toml::Table,
    nodes: &mut Vec<Node>,
    errors: &mut Vec<GraphError>,
) -> Option<GeneratorOutput> {
    let fail = |message: String| GraphError::at("output", name, message);
    if !is_identifier(name) {
        errors.push(fail("not a name (letters, digits, `_`)".into()));
        return None;
    }
    // A material's or particles' node named: read as if written here.
    let named = value.get("value").unwrap_or(value).as_str().and_then(|id| written.get(id)).filter(|node| whole(node).is_some());
    let value = named.unwrap_or(value);
    let direct;
    let table = match value.as_table() {
        Some(t) if t.contains_key("kind") => {
            errors.push(fail(
                "`kind` isn't written any more: the value an output is wired to says what it saves. A material's or particles' `kind` is `op`; a texture or mesh has only its `value`; a brush set is a `brush_set` node".into(),
            ));
            return None;
        }
        // Settings and a `value`, or a material's or particles' own keys.
        Some(t) if !t.contains_key("op") || whole(value).is_some() => t,
        _ => {
            direct = toml::Table::from_iter([("value".to_owned(), value.clone())]);
            &direct
        }
    };
    let mut output = GeneratorOutput { name: name.to_owned(), kind: saved(value, written, outputs, 0), inputs: Vec::new(), particles: None };
    let mut particles = ParticlesOutput::default();
    let mut has_domain = false;
    for (key, value) in table {
        let mut wire = |errors: &mut Vec<GraphError>| {
            let owner = format!("output.{name}.{key}");
            if let Some(input) = read_input(value, &owner, true, nodes, errors, "output", &format!("{name}.{key}")) {
                output.inputs.push((key.clone(), input));
            }
        };
        match (&mut output.kind, key.as_str()) {
            (OutputKind::Material { .. } | OutputKind::Particles, "op") => {}
            (OutputKind::Texture(set), "size" | "srgb" | "mips") => {
                if let Err(message) = read_texture_setting(key, value, set) {
                    errors.push(fail(message));
                }
            }
            (OutputKind::Texture(_) | OutputKind::Mesh | OutputKind::Brushes | OutputKind::Prefab, "value") => wire(errors),
            (OutputKind::Particles, "material") => match value.as_str() {
                Some(m) if is_identifier(m) || GeneratorFile::is_library(m) || Part::parse(m).is_ok() => particles.material = Some(m.to_owned()),
                _ => errors.push(fail("`material` names a sprite material: an output beside it (`\"material\"`), or one by its path (`\"materials/glow.material.toml\"`)".into())),
            },
            (OutputKind::Particles, _) => {
                if let Err(message) = particles.read(key, value) {
                    errors.push(fail(message));
                }
            }
            (OutputKind::Material { domain, .. }, "domain") => {
                has_domain = true;
                match value.as_str().map(str::parse::<Domain>) {
                    Some(Ok(Domain::Shader(kind))) => *domain = kind,
                    _ => errors.push(fail(format!(
                        "a material's `domain` is the pass it draws in: one of {}",
                        quoted(Domain::ALL.iter().filter(|d| !d.is_texture()).map(|d| d.name()))
                    ))),
                }
            }
            (OutputKind::Material { blend, .. }, "blend") => match value.clone().try_into::<BlendMode>() {
                Ok(b) => *blend = b,
                Err(_) => errors.push(fail("`blend` is \"opaque\", \"alpha\" or \"additive\"".into())),
            },
            (OutputKind::Material { double_sided, .. }, "double_sided") => match value.as_bool() {
                Some(b) => *double_sided = b,
                None => errors.push(fail("`double_sided` is true or false".into())),
            },
            // A material's domain outputs (`color`, `opacity`, ...): which
            // its domain has is the material check's.
            (OutputKind::Material { .. }, _) if is_identifier(key) => wire(errors),
            (OutputKind::Texture(_), other) => {
                errors.push(fail(format!("unknown key `{other}` (a texture has value, size, srgb, mips)")))
            }
            (OutputKind::Mesh | OutputKind::Brushes | OutputKind::Prefab, other) => {
                errors.push(fail(format!("unknown key `{other}` (a {} has only its value)", output.kind.name())))
            }
            (OutputKind::Material { .. }, other) => errors.push(fail(format!("`{other}` isn't a name"))),
        }
    }
    if matches!(output.kind, OutputKind::Particles) {
        if particles.material.is_none() && !table.contains_key("material") {
            errors.push(fail("no `material`: the sprite material they're drawn with".into()));
        }
        output.particles = Some(Box::new(particles));
    }
    let needs_value = !matches!(output.kind, OutputKind::Material { .. } | OutputKind::Particles);
    if needs_value && output.inputs.is_empty() && !errors.iter().any(|e| e.input.as_deref() == Some(&format!("{name}.value"))) {
        errors.push(fail("no `value`: what it saves (a node's name, a node, a number)".into()));
    }
    if !has_domain && matches!(output.kind, OutputKind::Material { .. }) {
        errors.push(fail("no `domain`: the pass the material draws in (\"mesh\", \"sprite\", ...)".into()));
    }
    Some(output)
}

// ---- splitting and checking ----------------------------------------------------

/// What a reference in a generator names, outside its own nodes.
enum Named {
    /// One of its outputs, or another generator's or file's (`#g.o`).
    Output(Part),
    /// `scene.<name>`.
    Scene(String),
}

impl GeneratorFile {
    /// Check every generator and split each output out as what makes it
    /// ([`Split`]), in an order where what an output reads comes before it
    /// (this file's outputs; another file's are its build's). `functions`
    /// gives the functions the graphs call. Every problem found is
    /// returned.
    pub fn split(&self, functions: &dyn Functions) -> Result<Vec<SplitOutput>, Vec<GeneratorError>> {
        let (made, errors) = self.split_partly(functions);
        if errors.is_empty() { Ok(made) } else { Err(errors) }
    }

    /// As [`split`](Self::split), but what did split is kept beside the
    /// problems (an inspector shows one generator while another is
    /// broken).
    pub fn split_partly(&self, functions: &dyn Functions) -> (Vec<SplitOutput>, Vec<GeneratorError>) {
        let mut errors = Vec::new();
        let mut made = Vec::new();
        for generator in &self.generators {
            made.extend(self.split_generator(generator, functions, &mut errors));
        }
        let ordered = order(&made, &mut errors);
        let mut unique = Vec::new();
        for error in errors {
            if !unique.contains(&error) {
                unique.push(error);
            }
        }
        (ordered.into_iter().map(|i| made[i].clone()).collect(), unique)
    }

    fn split_generator(
        &self,
        generator: &Generator,
        functions: &dyn Functions,
        errors: &mut Vec<GeneratorError>,
    ) -> Vec<SplitOutput> {
        let name = generator.name.as_str();
        let mut fail = |error: GraphError| errors.push(GeneratorError::new(name, error));
        // Each output's nodes (every node it reads, through others).
        let reaches: Vec<BTreeSet<String>> = generator.outputs.iter().map(|o| generator.reads(o)).collect();

        // G12: a node a material reads isn't one a texture or mesh does.
        let mut baked: BTreeMap<&str, &str> = BTreeMap::new();
        let mut shaded: BTreeMap<&str, &str> = BTreeMap::new();
        for (output, nodes) in generator.outputs.iter().zip(&reaches) {
            let into = if matches!(output.kind, OutputKind::Material { .. }) { &mut shaded } else { &mut baked };
            for node in nodes {
                into.entry(node.as_str()).or_insert(output.name.as_str());
            }
        }
        for (node, material) in &shaded {
            if let Some(texture) = baked.get(node) {
                fail(GraphError::node(
                    node,
                    format!(
                        "read by material `{material}` and by `{texture}`, which is baked: a shader reads baked values only as textures. Make what `{material}` needs a texture output and sample it"
                    ),
                ));
            }
        }

        let mut out = Vec::new();
        for (output, nodes) in generator.outputs.iter().zip(&reaches) {
            let part = Part::here(name, &output.name);
            let mut reads = Vec::new();
            if let Some(particles) = &output.particles {
                if let Some(made) = self.particles_of(generator, output, particles, &mut fail) {
                    out.push(SplitOutput { part, made, reads });
                }
                continue;
            }
            let Some(made) = self.graph_of(generator, output, nodes, &mut reads, &mut fail) else { continue };
            if let Err(found) = check_material(made.graph(), functions) {
                for error in found {
                    fail(about_output(error, output));
                }
            }
            out.push(SplitOutput { part, made, reads });
        }
        out
    }

    /// Particles: their settings, the material they name in full, checked
    /// if it's this file's.
    fn particles_of(
        &self,
        generator: &Generator,
        output: &GeneratorOutput,
        particles: &ParticlesOutput,
        fail: &mut dyn FnMut(GraphError),
    ) -> Option<Split> {
        let mut particles = particles.clone();
        let named = particles.material.take()?;
        let named = if is_identifier(&named) { Part::here(&generator.name, &named).to_string() } else { named };
        if let Some(wrong) = self.not_a_sprite(&named, "particles") {
            fail(GraphError::at("output", &output.name, format!("`material`: `{named}`: {wrong}")));
            return None;
        }
        particles.material = Some(named);
        let others = generator.outputs.iter().filter(|o| o.name != output.name);
        let elsewhere = others.flat_map(|o| generator.names_read(o)).collect();
        let graph = MaterialGraph {
            domain: Domain::Particles,
            blend: BlendMode::default(),
            double_sided: false,
            texture: generator.texture,
            texture_outputs: BTreeMap::new(),
            parameters: generator.parameters.clone(),
            graph: Graph::default(),
            layout: Vec::new(),
            comments: Vec::new(),
            layers: Vec::new(),
        };
        Some(Split::Particles { graph, particles: Box::new(particles), elsewhere })
    }

    /// Why `named` (a material, in full) can't draw `what`, sprites, if
    /// it's this file's.
    fn not_a_sprite(&self, named: &str, what: &str) -> Option<String> {
        let part = Part::parse(named).ok().filter(|p| p.file.is_none())?;
        match self.output(&part).map(|o| o.kind) {
            Some(OutputKind::Material { domain: ShaderKind::Sprite, .. }) => None,
            Some(OutputKind::Material { domain, .. }) => {
                Some(format!("a `{domain}` material: {what} are drawn as sprites (`domain = \"sprite\"`)"))
            }
            Some(other) => Some(format!("a {}, not a material", other.name())),
            None => Some("no generator makes it".into()),
        }
    }

    /// What `node`'s settings name of this file, in full (`#ball`, the
    /// generator's own output, as `#rock.ball`), checked; an entity's go to
    /// `reads`.
    fn settings_in_full(&self, generator: &Generator, node: &mut Node, reads: &mut Vec<Part>, fail: &mut dyn FnMut(GraphError)) {
        if node.op == "brush_set" {
            if let Some(toml::Value::String(material)) = node.settings.get_mut("material") {
                if let Some(part) = generator.names_output(material) {
                    *material = part.to_string();
                } else if is_identifier(material) {
                    fail(GraphError::at(&node.id, "material", format!("the generator makes no `{material}`")));
                    return;
                }
                if let Some(wrong) = self.not_a_sprite(material, "tiles") {
                    fail(GraphError::at(&node.id, "material", format!("`{material}`: {wrong}")));
                }
            }
            return;
        }
        if !super::ops::builtin(&node.op).is_some_and(|o| o.makes_prefab()) {
            return;
        }
        let mut missing = Vec::new();
        for (key, value) in node.settings.iter_mut().filter(|(key, _)| *key != "name") {
            super::prefab::strings_mut(value, &mut |s| {
                if !s.starts_with('#') {
                    return;
                }
                let Some(part) = generator.names_output(s) else { return };
                *s = part.to_string();
                match self.output(&part) {
                    Some(_) if reads.contains(&part) => {}
                    Some(_) => reads.push(part),
                    None => missing.push((key.clone(), part)),
                }
            });
        }
        for (key, part) in missing {
            fail(GraphError::at(&node.id, &key, format!("`{part}`: no generator makes it")));
        }
    }

    /// The generator's layers, this file's textures they name in full; those go to `reads`.
    fn layers_in_full(&self, generator: &Generator, reads: &mut Vec<Part>, fail: &mut dyn FnMut(GraphError)) -> Vec<LayerTextures> {
        let mut layers = generator.layers.clone();
        for layer in &mut layers {
            let name = layer.name.clone();
            for (what, path) in layer.textures_mut() {
                let part = match generator.names_output(path) {
                    Some(part) => part,
                    None => match Part::parse(path) {
                        Ok(part) => part,
                        Err(_) if !path.contains(['#', '.']) => {
                            fail(GraphError::file(format!("layer `{name}`: `{what}`: the generator makes no `{path}`")));
                            continue;
                        }
                        Err(_) => continue, // a file's
                    },
                };
                *path = part.to_string();
                if part.file.is_none() {
                    let wrong = match self.output(&part) {
                        Some(o) if matches!(o.kind, OutputKind::Texture(_)) => None,
                        Some(o) => Some(format!("a {}, not a texture", o.kind.name())),
                        None => Some("no generator makes it".into()),
                    };
                    if let Some(wrong) = wrong {
                        fail(GraphError::file(format!("layer `{name}`: `{what}`: `{part}`: {wrong}")));
                        continue;
                    }
                }
                if !reads.contains(&part) {
                    reads.push(part);
                }
            }
        }
        layers
    }

    /// The graph that makes texture or material `output`: its nodes, its
    /// references to outputs made texture parameters and to the scene's
    /// parameters made `scene__<name>`.
    fn graph_of(
        &self,
        generator: &Generator,
        output: &GeneratorOutput,
        nodes: &BTreeSet<String>,
        reads: &mut Vec<Part>,
        fail: &mut dyn FnMut(GraphError),
    ) -> Option<Split> {
        let mut parameters = generator.parameters.clone();
        // Beside particles, each emitter's own: what it sets reaches its
        // particles' functions and what they're drawn with alike.
        if matches!(output.kind, OutputKind::Material { .. }) && generator.outputs.iter().any(|o| o.particles.is_some()) {
            parameters.iter_mut().filter(|p| p.ty != Type::Texture).for_each(|p| p.per = Per::Instance);
        }
        let found = RefCell::new(Vec::<(String, Named)>::new());
        let problems = RefCell::new(Vec::<String>::new());
        let rename = |input: &Input, shadow: &HashSet<String>| -> Result<Input, String> {
            let Input::Ref(r) = input else { return Ok(input.clone()) };
            if shadow.contains(&r.base) {
                return Ok(input.clone());
            }
            let named = if r.part().is_some() {
                match (Part::of(r), r.path.len()) {
                    (Some(part), 1) => Named::Output(part),
                    _ => {
                        problems.borrow_mut().push(format!("`{r}`: an output is read whole, as a texture"));
                        return Ok(input.clone());
                    }
                }
            } else if generator.output(&r.base).is_some() {
                Named::Output(Part::here(&generator.name, &r.base))
            } else if r.base == "scene" {
                match r.path.split_first() {
                    Some((param, rest)) => {
                        let base = format!("scene{JOIN}{param}");
                        found.borrow_mut().push((base.clone(), Named::Scene(param.clone())));
                        return Ok(Input::Ref(Ref { base, path: rest.to_vec() }));
                    }
                    None => {
                        problems.borrow_mut().push("`scene` alone: a scene parameter is `scene.<name>`".into());
                        return Ok(input.clone());
                    }
                }
            } else {
                return Ok(input.clone());
            };
            let Named::Output(part) = named else { unreachable!() };
            let base = parameter_of(&part, generator);
            found.borrow_mut().push((base.clone(), Named::Output(part)));
            Ok(Input::Ref(Ref { base, path: Vec::new() }))
        };

        let mut graph = Graph::default();
        for node in generator.graph.nodes.iter().filter(|n| nodes.contains(&n.id)) {
            let mut node = node.clone();
            rewrite_node(&mut node, &HashSet::new(), &rename).expect("renaming doesn't fail");
            for problem in problems.borrow_mut().drain(..) {
                fail(GraphError::node(&node.id, problem));
            }
            self.settings_in_full(generator, &mut node, reads, fail);
            graph.nodes.push(node);
        }
        let shader = matches!(output.kind, OutputKind::Material { .. });
        for (key, input) in &output.inputs {
            let input = rename(input, &HashSet::new()).expect("renaming doesn't fail");
            for problem in problems.borrow_mut().drain(..) {
                fail(GraphError::at("output", &format!("{}.{key}", output.name), problem));
            }
            // A texture's one output is named as the output is.
            let wired = if shader { key.clone() } else { output.name.clone() };
            graph.output.push((wired, input));
        }
        if !matches!(output.kind, OutputKind::Texture(_)) {
            for node in graph.nodes.iter().filter(|n| n.resolution.is_some()) {
                fail(GraphError::at(&node.id, "resolution", RESOLUTION_ELSEWHERE));
            }
        }
        // What's made when the content builds, only for what it's made for.
        for node in &graph.nodes {
            let made = super::ops::builtin(&node.op).and_then(|o| o.makes());
            let fits = match output.kind {
                // (From what's drawn in a scene: read, never saved with it.)
                OutputKind::Mesh => matches!(made, None | Some(Type::Mesh | Type::Prefab | Type::Lines)),
                OutputKind::Prefab => matches!(made, None | Some(Type::Prefab | Type::Lines)),
                OutputKind::Brushes => {
                    if made.is_none() {
                        // Its tiles are read as written: nothing computes them.
                        fail(GraphError::node(&node.id, format!("a brush set reads only its `tileset` node, not `{}`", node.op)));
                    }
                    matches!(made, None | Some(Type::Tileset | Type::Brushes))
                }
                _ => made.is_none(),
            };
            if let Some(made) = made.filter(|_| !fits) {
                fail(GraphError::node(&node.id, format!("`{}` makes a {made}, which a {} isn't made of", node.op, output.kind.name())));
            }
        }
        if shader {
            // As the compiler refuses them (checked here, before a build).
            for node in graph.nodes.iter().filter(|n| super::ops::builtin(&n.op).is_some_and(|o| o.whole_texture())) {
                fail(GraphError::node(
                    &node.id,
                    format!(
                        "`{}` works on whole textures: a material can't use it. Make it a texture output and sample that",
                        node.op
                    ),
                ));
            }
        }

        // What the references named: checked, and made parameters.
        for (base, named) in found.into_inner() {
            if parameters.iter().any(|p| p.name == base) {
                continue;
            }
            match named {
                Named::Scene(name) => match self.parameters.iter().find(|p| p.name == name) {
                    Some(p) => parameters.push(Parameter { name: base, ..p.clone() }),
                    None => fail(GraphError::file(format!(
                        "`scene.{name}`: the file has no parameter `{name}`{}",
                        if self.parameters.is_empty() { " (its `[parameters]`)".to_owned() } else {
                            format!(" (it has {})", quoted(self.parameters.iter().map(|p| p.name.as_str())))
                        }
                    ))),
                },
                Named::Output(part) => {
                    let places = matches!(output.kind, OutputKind::Prefab);
                    if part.file.is_none() {
                        match self.output(&part) {
                            Some(o) if matches!(o.kind, OutputKind::Prefab) == places && matches!(o.kind, OutputKind::Prefab | OutputKind::Texture(_)) => {}
                            Some(o) => {
                                fail(GraphError::at(
                                    "output",
                                    &output.name,
                                    format!(
                                        "reads `{part}`, a {}: {}",
                                        o.kind.name(),
                                        if places { "a prefab places only prefab outputs" } else { "a graph reads only texture outputs" }
                                    ),
                                ));
                                continue;
                            }
                            None => {
                                fail(GraphError::at("output", &output.name, format!("reads `{part}`, which no generator makes")));
                                continue;
                            }
                        }
                    }
                    if !reads.contains(&part) {
                        reads.push(part.clone());
                    }
                    if places {
                        // Another output's entities: that scene, placed.
                        if graph.node(&base).is_none() {
                            graph.nodes.push(Node {
                                id: base,
                                op: "prefab".into(),
                                inputs: Vec::new(),
                                body: None,
                                inline: true,
                                from_function: false,
                                left_to_default: false,
                                resolution: None,
                                settings: toml::Table::from_iter([("path".to_owned(), toml::Value::String(part.to_string()))]),
                            });
                        }
                        continue;
                    }
                    parameters.push(Parameter {
                        name: base,
                        ty: Type::Texture,
                        default: ParamDefault::Texture(Some(part.to_string())),
                        range: None,
                        per: Per::Material,
                        smooth: false,
                        filter: TextureFilter::default(),
                    });
                }
            }
        }

        let layers = match output.kind {
            OutputKind::Material { domain: ShaderKind::Terrain, .. } => self.layers_in_full(generator, reads, fail),
            _ => Vec::new(),
        };
        let made = MaterialGraph {
            layers,
            domain: match output.kind {
                OutputKind::Material { domain, .. } => Domain::Shader(domain),
                OutputKind::Mesh => Domain::Geometry,
                OutputKind::Brushes => Domain::Brushes,
                OutputKind::Prefab => Domain::Prefab,
                OutputKind::Particles => Domain::Particles,
                OutputKind::Texture(_) => Domain::Texture,
            },
            blend: match output.kind {
                OutputKind::Material { blend, .. } => blend,
                _ => BlendMode::default(),
            },
            double_sided: matches!(output.kind, OutputKind::Material { double_sided: true, .. }),
            texture: generator.texture,
            texture_outputs: match output.kind {
                OutputKind::Texture(set) => BTreeMap::from([(output.name.clone(), set)]),
                _ => BTreeMap::new(),
            },
            parameters,
            graph,
            layout: Vec::new(),
            comments: Vec::new(),
        };
        Some(match output.kind {
            OutputKind::Material { .. } => Split::Material(made),
            OutputKind::Mesh => Split::Mesh(made),
            OutputKind::Brushes => Split::Brushes(made),
            OutputKind::Prefab => Split::Prefab(made),
            OutputKind::Texture(_) => Split::Texture(made),
            OutputKind::Particles => return None, // `particles_of`'s
        })
    }
}

/// The texture parameter standing for `part` in a split graph: an output of
/// the generator's own by its name; another generator's `<gen>__<out>`;
/// another file's by a hash of its path.
fn parameter_of(part: &Part, generator: &Generator) -> String {
    match &part.file {
        None if part.generator == generator.name => part.output.clone(),
        None => format!("{}{JOIN}{}", part.generator, part.output),
        Some(file) => {
            format!("file_{:08x}{JOIN}{}{JOIN}{}", super::fnv1a(file.as_bytes()) as u32, part.generator, part.output)
        }
    }
}

/// An error from checking an output's split graph, as about the generator:
/// the split graph's outputs are this output's (`albedo`, `material.color`).
fn about_output(error: GraphError, output: &GeneratorOutput) -> GraphError {
    match (error.node.as_deref(), error.input.as_deref()) {
        (Some("output"), Some(input)) if matches!(output.kind, OutputKind::Material { .. }) => {
            GraphError::at("output", &format!("{}.{input}", output.name), error.message)
        }
        (Some("output"), _) => GraphError::at("output", &format!("{}.value", output.name), error.message),
        _ => error,
    }
}

/// Every reference a node's inputs make, its body's too (but not to the
/// body's own nodes, `item` or `acc`).
fn node_refs(node: &Node) -> Vec<Ref> {
    let found = RefCell::new(Vec::new());
    let mut copy = node.clone();
    let record = |input: &Input, shadow: &HashSet<String>| -> Result<Input, String> {
        if let Input::Ref(r) = input
            && !shadow.contains(&r.base)
        {
            found.borrow_mut().push(r.clone());
        }
        Ok(input.clone())
    };
    rewrite_node(&mut copy, &HashSet::new(), &record).expect("recording doesn't fail");
    found.into_inner()
}

/// The outputs in an order where each comes after what it reads of this
/// file's; a cycle is an error naming its path.
fn order(made: &[SplitOutput], errors: &mut Vec<GeneratorError>) -> Vec<usize> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        New,
        Going,
        Done,
    }
    fn visit(at: usize, made: &[SplitOutput], marks: &mut [Mark], path: &mut Vec<usize>, out: &mut Vec<usize>, errors: &mut Vec<GeneratorError>) {
        match marks[at] {
            Mark::Done => return,
            Mark::Going => {
                let from = path.iter().position(|&i| i == at).unwrap_or(0);
                let cycle: Vec<String> = path[from..].iter().chain([&at]).map(|&i| made[i].part.to_string()).collect();
                let part = &made[at].part;
                errors.push(GeneratorError::new(
                    &part.generator,
                    GraphError::at("output", &part.output, format!("reads itself: {}", cycle.join(" → "))),
                ));
                return;
            }
            Mark::New => {}
        }
        marks[at] = Mark::Going;
        path.push(at);
        for part in made[at].reads.iter().filter(|p| p.file.is_none()) {
            if let Some(next) = made.iter().position(|m| &m.part == part) {
                visit(next, made, marks, path, out, errors);
            }
        }
        path.pop();
        marks[at] = Mark::Done;
        out.push(at);
    }
    // Textures first, then meshes, then materials (design §3), each in
    // file order, unless what one reads says otherwise.
    let rank = |s: &SplitOutput| match s.made {
        Split::Texture(_) => 0,
        Split::Mesh(_) => 1,
        Split::Material(_) => 2,
        Split::Brushes(_) | Split::Particles { .. } => 3,
        Split::Prefab(_) => 4,
    };
    let mut starts: Vec<usize> = (0..made.len()).collect();
    starts.sort_by_key(|&i| rank(&made[i]));
    let mut marks = vec![Mark::New; made.len()];
    let mut out = Vec::new();
    for start in starts {
        visit(start, made, &mut marks, &mut Vec::new(), &mut out, errors);
    }
    out
}
