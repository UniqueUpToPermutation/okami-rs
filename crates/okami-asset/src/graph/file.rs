//! Material and function files, read into graphs (docs/design/materials.md
//! §2). Reading checks the shape of the file (its keys, constants,
//! references, ids); whether the graph makes sense is
//! [`check`](super::check)'s.

use std::collections::BTreeMap;
use std::fmt;

use super::{Constant, Domain, GraphError, TextureOverride, TextureSettings, Type, ops};
use crate::{BlendMode, TextureFilter};

/// A material or texture graph: a graph and what it makes (its domain).
/// A generator file's output splits into one (`GeneratorFile::split`);
/// its text form (`domain`, `[parameters]`, `[nodes]`, `[output]`) is
/// what tests and the preview's views write.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialGraph {
    /// What it makes (`domain` in the file): a shader for a pass, or a
    /// texture.
    pub domain: Domain,
    pub blend: BlendMode,
    pub double_sided: bool,
    /// How its textures look magnified.
    /// A texture graph's `size`, `srgb` and `mips` (defaults otherwise):
    /// its outputs' unless `[textures]` says otherwise.
    pub texture: TextureSettings,
    /// A texture graph's `[textures]`: an output's own settings, by its
    /// name ([`output_settings`](Self::output_settings)).
    pub texture_outputs: BTreeMap<String, TextureOverride>,
    pub parameters: Vec<Parameter>,
    /// The nodes, and the domain's outputs wired to them.
    pub graph: Graph,
    /// Where the inspector draws each node (`[layout]`, optional): not
    /// read by the compiler.
    pub layout: Vec<(String, [f32; 2])>,
    /// Notes for people (`[comments]`, optional): not read by the
    /// compiler.
    pub comments: Vec<Comment>,
    /// A terrain material's layers (its generator's), the first what unpainted ground is.
    pub layers: Vec<LayerTextures>,
}

/// One of a terrain material's layers (`[[generators.<name>.layers]]`): what
/// [`GroundLayer`](crate::GroundLayer) is, its textures by path.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerTextures {
    pub name: String,
    pub color: String,
    pub normal: Option<String>,
    pub surface: Option<String>,
    pub scale: f32,
}

impl LayerTextures {
    /// Its textures, to change, by what they're for.
    pub fn textures_mut(&mut self) -> impl Iterator<Item = (&'static str, &mut String)> {
        [("color", Some(&mut self.color)), ("normal", self.normal.as_mut()), ("surface", self.surface.as_mut())]
            .into_iter()
            .filter_map(|(what, path)| Some((what, path?)))
    }

    /// Read from its table.
    pub(super) fn read(value: &toml::Value) -> Result<Self, String> {
        let table = value.as_table().ok_or("a layer is a table: `name`, `color`, `normal`, `surface`, `scale`")?;
        let text = |key: &str| match table.get(key) {
            None => Ok(None),
            Some(toml::Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
            Some(_) => Err(format!("a layer's `{key}` is text, and not empty")),
        };
        if let Some(other) = table.keys().find(|k| !matches!(k.as_str(), "name" | "color" | "normal" | "surface" | "scale")) {
            return Err(format!("a layer has no `{other}`: it has `name`, `color`, `normal`, `surface` and `scale`"));
        }
        let name = text("name")?.ok_or("a layer needs a `name`")?;
        let scale = match table.get("scale") {
            None => 4.0,
            Some(v) => v.as_float().or_else(|| v.as_integer().map(|i| i as f64)).unwrap_or(f64::NAN) as f32,
        };
        if !(scale.is_finite() && scale > 0.0) {
            return Err(format!("layer `{name}`: `scale` is how many metres it goes before it repeats, over 0"));
        }
        let color = text("color")?.ok_or_else(|| format!("layer `{name}` needs a `color`: a texture"))?;
        Ok(Self { color, normal: text("normal")?, surface: text("surface")?, scale, name })
    }
}

/// A note in a graph (`[comments]`): on a node (drawn above it), or free
/// (where `[layout]`'s `"#<id>"` puts it). In a `for_each`'s body, its id
/// starts with the node's (`light/why`), as the body's places do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub id: String,
    pub text: String,
    /// The node it's about, by id (`slope`; `light/diffuse` in a body).
    pub node: Option<String>,
}

/// A material's knob: set by name, from the file (its default) and from
/// code.
#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    pub name: String,
    /// `f32`, `vec2`..`vec4`, `bool` or `texture`.
    pub ty: Type,
    pub default: ParamDefault,
    /// For an editor's slider (`range = [0.0, 1.0]`).
    pub range: Option<[f32; 2]>,
    pub per: Per,
    /// Between a sim's fixed ticks, a value the game set is drawn on its way
    /// from the last tick's (`smooth = false`: it changes at once, as a
    /// bool always does).
    pub smooth: bool,
    /// A texture's: how it looks magnified.
    pub filter: TextureFilter,
}

/// A parameter's default: a value, or a texture by path (`None`: white).
#[derive(Debug, Clone, PartialEq)]
pub enum ParamDefault {
    Value(Constant),
    Texture(Option<String>),
}

/// Whose a parameter is: the material's (one value for every draw) or
/// each draw's (`per = "instance"`: a `struct Instance` field).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Per {
    #[default]
    Material,
    Instance,
}

/// A `.function.toml` file: a graph between typed inputs and outputs,
/// used in a material (or another function) as a node.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionGraph {
    pub inputs: Vec<FunctionInput>,
    pub outputs: Vec<(String, Type)>,
    pub graph: Graph,
    /// Where the inspector draws each node (`[layout]`, optional), as a
    /// material's.
    pub layout: Vec<(String, [f32; 2])>,
    /// Notes for people (`[comments]`, optional), as a material's.
    pub comments: Vec<Comment>,
    /// Written in code (a `.wgsl` or `.rs` file): then its graph is empty, and a
    /// call of it is one instruction.
    pub wgsl: Option<std::sync::Arc<super::WgslFunction>>,
}

/// One of a function's inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionInput {
    pub name: String,
    pub ty: Type,
    /// Used when a node leaves the input out.
    pub default: Option<InputDefault>,
}

/// A function input's default: a value, or a stage input of its type
/// (`position = { type = "vec3", default = "world_position" }`), so a
/// shading model lights the pixel it's on unless told otherwise.
#[derive(Debug, Clone, PartialEq)]
pub enum InputDefault {
    Value(Constant),
    Stage(String),
}

/// Nodes, and outputs wired to them. A `for_each` node's body is one too,
/// whose only output is `acc`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Graph {
    /// In file order (TOML tables are sorted by key), then the nodes
    /// written inline, each after the node it's inside.
    pub nodes: Vec<Node>,
    pub output: Vec<(String, Input)>,
}

impl Graph {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }
}

/// A node: an op and its inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// Its name in the file. A node written inline (`x = { op = "dot", .. }`)
    /// gets `<owner>.<input>` (`n_dot_l.x`), which no reference can spell,
    /// so it can't clash.
    pub id: String,
    /// A built-in op (`"mul"`), or a function's path
    /// (`"functions/lambert"`, `"engine:functions/cook_torrance"`).
    pub op: String,
    /// By name, sorted.
    pub inputs: Vec<(String, Input)>,
    /// A `for_each`'s body.
    pub body: Option<Graph>,
    /// Written inline in another node's input.
    pub inline: bool,
    /// Inlined from a function ([`expand_material`](super::expand_material)).
    pub from_function: bool,
    /// Stands for an input a material's call left to the function's
    /// default ([`expand_material`](super::expand_material)): its constant
    /// is a slot (docs/design/materials.md M18). Every other constant is
    /// written into the code (M9).
    pub left_to_default: bool,
    /// A texture graph's node: how big its texture is (`resolution`;
    /// `None`: its first texture input's size).
    pub resolution: Option<super::Resolution>,
    /// What's written on it beside its inputs ([`Op::settings`](super::ops::Op::settings)):
    /// a `tileset`'s `tiles` (docs/design/content-brushes.md), an
    /// `entity`'s `name` and `components`. Checked when it builds.
    pub settings: toml::Table,
}

impl Node {
    /// Whether `op` names a function (a path) rather than a built-in op.
    pub fn calls_function(&self) -> bool {
        is_function_path(&self.op)
    }

    pub fn input(&self, name: &str) -> Option<&Input> {
        self.inputs.iter().find(|(n, _)| n == name).map(|(_, i)| i)
    }
}

/// Whether an op is a function's path: it has a `/` or a `:`.
pub fn is_function_path(op: &str) -> bool {
    op.contains('/') || op.contains(':')
}

/// Where an input's value comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Constant(Constant),
    Ref(Ref),
}

/// A reference: `base` (a node, a parameter, a function's input, a stage
/// input, or `item`/`acc` in a body), then a path: a node's output, a
/// light's field, a swizzle (`"lit.color"`, `"item.color"`, `"texel.rgb"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ref {
    pub base: String,
    pub path: Vec<String>,
}

impl Ref {
    /// A reference to a node (or anything else) by name, with no path.
    pub fn to(base: impl Into<String>) -> Self {
        Self { base: base.into(), path: Vec::new() }
    }

    /// From its text: identifiers separated by dots.
    pub fn parse(text: &str) -> Result<Ref, String> {
        let mut parts = text.split('.');
        let base = parts.next().unwrap_or_default();
        if !is_identifier(base) {
            return Err(format!("`{text}` isn't a reference (`node`, `node.output`, `param.xyz`)"));
        }
        let path: Vec<String> = parts.map(str::to_owned).collect();
        if let Some(bad) = path.iter().find(|p| !is_identifier(p)) {
            return Err(format!("`{text}`: `{bad}` isn't a name"));
        }
        Ok(Ref { base: base.to_owned(), path })
    }

    /// A generator's output by part (docs/design/scene-generators.md):
    /// `#rock.albedo` (this scene's), `prefabs/rock.scene.toml#rock.albedo`
    /// (another's). Its base is everything up to the generator
    /// (`#rock`, `prefabs/rock.scene.toml#rock`), its path the output (and
    /// whatever follows), so no node's name can be one.
    pub fn parse_part(text: &str) -> Result<Ref, String> {
        let bad = || format!("`{text}` isn't an output (`#generator.output`, `<scene path>#generator.output`)");
        let (scene, part) = text.split_once('#').ok_or_else(bad)?;
        if part.contains('#') || scene.chars().any(char::is_whitespace) {
            return Err(bad());
        }
        let inner = Ref::parse(part).map_err(|_| bad())?;
        if inner.path.is_empty() {
            return Err(bad());
        }
        Ok(Ref { base: format!("{scene}#{}", inner.base), path: inner.path })
    }

    /// For a reference by part ([`parse_part`](Self::parse_part)): the
    /// scene's path (empty: this scene) and the generator.
    pub fn part(&self) -> Option<(&str, &str)> {
        self.base.split_once('#')
    }
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.base)?;
        for part in &self.path {
            write!(f, ".{part}")?;
        }
        Ok(())
    }
}

/// `[A-Za-z_][A-Za-z0-9_]*`.
pub fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

// ---- reading -------------------------------------------------------------------

impl MaterialGraph {
    /// Read a material file. Every problem found is returned, not only the
    /// first.
    pub fn parse(text: &str) -> Result<MaterialGraph, Vec<GraphError>> {
        let table = parse_table(text)?;
        let mut errors = Vec::new();
        let mut domain = None;
        let (mut blend, mut double_sided) = (BlendMode::default(), false);
        let mut texture = TextureSettings::default();
        let mut texture_outputs = BTreeMap::new();
        // Keys that only one kind of graph has, to check against its domain.
        let (mut shader_keys, mut texture_keys) = (Vec::new(), Vec::new());
        let mut parameters = Vec::new();
        let mut graph = Graph::default();
        let mut layout = Vec::new();
        let mut comments = Vec::new();
        for (key, value) in &table {
            match key.as_str() {
                "domain" => match value.as_str().map(str::parse::<Domain>) {
                    Some(Ok(kind)) => domain = Some(kind),
                    _ => errors.push(GraphError::file(format!(
                        "`domain` is one of {}",
                        quoted(Domain::ALL.iter().map(|k| k.name()))
                    ))),
                },
                "blend" => {
                    shader_keys.push("blend");
                    match value.clone().try_into::<BlendMode>() {
                        Ok(b) => blend = b,
                        Err(_) => errors.push(GraphError::file("`blend` is \"opaque\", \"alpha\" or \"additive\"")),
                    }
                }
                "double_sided" => {
                    shader_keys.push("double_sided");
                    match value.as_bool() {
                        Some(b) => double_sided = b,
                        None => errors.push(GraphError::file("`double_sided` is true or false")),
                    }
                }
                "size" | "srgb" | "mips" => {
                    texture_keys.push(key.as_str());
                    let mut set = TextureOverride::default();
                    match read_texture_setting(key, value, &mut set) {
                        Ok(()) => texture = texture.with(set),
                        Err(message) => errors.push(GraphError::file(message)),
                    }
                }
                "textures" => {
                    texture_keys.push("[textures]");
                    match value.as_table() {
                        Some(t) => texture_outputs = read_texture_outputs(t, &mut errors),
                        None => errors.push(GraphError::file("`[textures]` is a table: an output's settings by its name")),
                    }
                }
                "parameters" => match value.as_table() {
                    Some(t) => parameters = read_parameters(t, &mut errors),
                    None => errors.push(GraphError::file("`[parameters]` is a table")),
                },
                "nodes" => match value.as_table() {
                    Some(t) => graph.nodes = read_nodes(t, &mut errors),
                    None => errors.push(GraphError::file("`[nodes]` is a table")),
                },
                "output" => match value.as_table() {
                    Some(t) => read_output(t, &mut graph, &mut errors),
                    None => errors.push(GraphError::file("`[output]` is a table")),
                },
                "layout" => match value.as_table() {
                    Some(t) => layout = read_layout(t, &mut errors),
                    None => errors.push(GraphError::file("`[layout]` is a table")),
                },
                "comments" => match value.as_table() {
                    Some(t) => comments = read_comments(t, &mut errors),
                    None => errors.push(GraphError::file("`[comments]` is a table")),
                },
                other => errors.push(GraphError::file(format!(
                    "unknown key `{other}` (a graph has domain, [parameters], [nodes], [output], [layout], [comments]; a material blend and double_sided; a texture size, srgb, mips and [textures])"
                ))),
            }
        }
        if domain.is_none() && !errors.iter().any(|e| e.message.contains("`domain`")) {
            errors.push(GraphError::file(format!(
                "no `domain`: what it makes ({})",
                quoted(Domain::ALL.iter().map(|k| k.name()))
            )));
        }
        let misplaced = match domain {
            // (A file never says `geometry`: it isn't in `Domain::ALL`.)
            Some(Domain::Texture | Domain::Geometry | Domain::Brushes | Domain::Prefab | Domain::Particles) => shader_keys,
            Some(Domain::Shader(_)) => texture_keys,
            None => Vec::new(),
        };
        for key in misplaced {
            let what = if domain == Some(Domain::Texture) { "a material's" } else { "a texture's" };
            errors.push(GraphError::file(format!("`{key}` is {what}, not a {} graph's", domain.expect("known").name())));
        }
        if domain.is_some_and(|d| !d.is_texture()) {
            for node in graph.nodes.iter().filter(|n| n.resolution.is_some()) {
                errors.push(GraphError::at(&node.id, "resolution", RESOLUTION_ELSEWHERE));
            }
        }
        for name in texture_outputs.keys() {
            if !graph.output.iter().any(|(n, _)| n == name) {
                errors.push(GraphError::file(format!("`[textures]` names `{name}`, which isn't one of the `[output]`s")));
            }
        }
        match domain {
            Some(domain) if errors.is_empty() => Ok(MaterialGraph {
                domain,
                blend,
                double_sided,
                texture,
                texture_outputs,
                parameters,
                graph,
                layout,
                comments,
                layers: Vec::new(),
            }),
            _ => Err(errors),
        }
    }
}

impl FunctionGraph {
    /// Read a function written in WGSL: `text`, of the file at `path`
    /// (`functions/glow`, without its extension), whose function is named
    /// as the file ([`WgslFunction`](super::WgslFunction)).
    pub fn parse_wgsl(path: &str, text: &str) -> Result<FunctionGraph, Vec<GraphError>> {
        super::wgsl_function::parse(path.rsplit(['/', ':']).next().unwrap_or(path), text)
    }

    /// What its file is written in.
    pub fn kind(&self) -> super::FunctionKind {
        match &self.wgsl {
            None => super::FunctionKind::Graph,
            Some(code) if code.cpu.is_some() => super::FunctionKind::Rust,
            Some(_) => super::FunctionKind::Wgsl,
        }
    }

    /// Read a function written in Rust (docs/design/materials.md §2.7):
    /// `text`, of the file at `path` (`functions/stripes`, without its
    /// extension), whose function is named as the file.
    pub fn parse_rust(path: &str, text: &str) -> Result<FunctionGraph, Vec<GraphError>> {
        super::wgsl_function::parse_rust(path.rsplit(['/', ':']).next().unwrap_or(path), text)
    }

    /// One of the engine's, in Rust, read from the WGSL made of it.
    pub fn from_rust(function: &'static crate::functions::RustFunction) -> Result<FunctionGraph, Vec<GraphError>> {
        let mut read = Self::parse_wgsl(function.name, function.wgsl)?;
        if let Some(wgsl) = read.wgsl.as_mut().and_then(std::sync::Arc::get_mut) {
            wgsl.source = function.source.to_owned();
            wgsl.cpu = Some(super::OnCpu::Compiled(function.run));
        }
        Ok(read)
    }

    /// Read a function file. Every problem found is returned.
    pub fn parse(text: &str) -> Result<FunctionGraph, Vec<GraphError>> {
        let table = parse_table(text)?;
        let mut errors = Vec::new();
        let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
        let mut graph = Graph::default();
        let mut layout = Vec::new();
        let mut comments = Vec::new();
        for (key, value) in &table {
            match (key.as_str(), value.as_table()) {
                ("inputs", Some(t)) => inputs = read_function_inputs(t, &mut errors),
                ("layout", Some(t)) => layout = read_layout(t, &mut errors),
                ("comments", Some(t)) => comments = read_comments(t, &mut errors),
                ("outputs", Some(t)) => {
                    for (name, ty) in t {
                        match read_type(ty, name, &mut errors) {
                            Some(ty) => outputs.push((name.clone(), ty)),
                            None => continue,
                        }
                    }
                }
                ("nodes", Some(t)) => graph.nodes = read_nodes(t, &mut errors),
                ("output", Some(t)) => read_output(t, &mut graph, &mut errors),
                ("inputs" | "outputs" | "nodes" | "output" | "layout" | "comments", None) => {
                    errors.push(GraphError::file(format!("`[{key}]` is a table")))
                }
                (other, _) => errors.push(GraphError::file(format!(
                    "unknown key `{other}` (a function has [inputs], [outputs], [nodes], [output], [layout], [comments])"
                ))),
            }
        }
        if outputs.is_empty() && errors.is_empty() {
            errors.push(GraphError::file("no `[outputs]`: a function gives at least one"));
        }
        for node in graph.nodes.iter().filter(|n| n.resolution.is_some()) {
            errors.push(GraphError::at(&node.id, "resolution", RESOLUTION_ELSEWHERE));
        }
        for (name, _) in &outputs {
            if !graph.output.iter().any(|(n, _)| n == name) {
                errors.push(GraphError::at("output", name, format!("output `{name}` isn't wired in `[output]`")));
            }
        }
        for (name, _) in &graph.output {
            if !outputs.iter().any(|(n, _)| n == name) {
                errors.push(GraphError::at("output", name, format!("`{name}` isn't one of the `[outputs]`")));
            }
        }
        if errors.is_empty() { Ok(FunctionGraph { inputs, outputs, graph, layout, comments, wgsl: None }) } else { Err(errors) }
    }
}

impl MaterialGraph {
    /// A texture graph's output `name`'s settings: the graph's, with its
    /// own from `[textures]`.
    pub fn output_settings(&self, name: &str) -> TextureSettings {
        self.texture.with(self.texture_outputs.get(name).copied().unwrap_or_default())
    }
}

/// A texture setting (`size`, `srgb` or `mips`) into `set`.
pub(super) fn read_texture_setting(key: &str, value: &toml::Value, set: &mut TextureOverride) -> Result<(), String> {
    match key {
        "size" => {
            let side = |v: &toml::Value| {
                v.as_integer().filter(|&n| n >= 1 && n <= TextureSettings::MAX_SIZE as i64).map(|n| n as u32)
            };
            let size = match value {
                toml::Value::Integer(_) => side(value).map(|n| (n, n)),
                toml::Value::Array(a) if a.len() == 2 => side(&a[0]).zip(side(&a[1])),
                _ => None,
            };
            set.size = Some(size.ok_or_else(|| {
                format!(
                    "`size` is texels on a side (256), or across and down ([512, 256]), each 1 to {}",
                    TextureSettings::MAX_SIZE
                )
            })?);
        }
        "srgb" => set.srgb = Some(value.as_bool().ok_or("`srgb` is true (colour) or false (data)")?),
        "mips" => set.mips = Some(value.as_bool().ok_or("`mips` is true or false")?),
        other => return Err(format!("unknown texture setting `{other}` (size, srgb, mips)")),
    }
    Ok(())
}

/// `[textures]`: each output's own settings (`normal = { srgb = false }`).
fn read_texture_outputs(table: &toml::Table, errors: &mut Vec<GraphError>) -> BTreeMap<String, TextureOverride> {
    let mut out = BTreeMap::new();
    for (name, value) in table {
        let Some(settings) = value.as_table() else {
            errors.push(GraphError::file(format!("`[textures]`: `{name}` is a table (`{{ srgb = false }}`)")));
            continue;
        };
        let mut set = TextureOverride::default();
        for (key, value) in settings {
            if let Err(message) = read_texture_setting(key, value, &mut set) {
                errors.push(GraphError::file(format!("`[textures]` `{name}`: {message}")));
            }
        }
        out.insert(name.clone(), set);
    }
    out
}

/// `resolution` outside a texture graph's nodes.
pub(super) const RESOLUTION_ELSEWHERE: &str =
    "only a texture graph's nodes have a resolution (each makes a texture); a material's and a function's are computed per pixel";

fn parse_table(text: &str) -> Result<toml::Table, Vec<GraphError>> {
    text.parse::<toml::Table>().map_err(|err| vec![GraphError::file(err.message().to_owned())])
}

pub(super) fn quoted<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", ")
}

fn read_type(value: &toml::Value, owner: &str, errors: &mut Vec<GraphError>) -> Option<Type> {
    let ty = value.as_str().and_then(Type::parse);
    if ty.is_none() {
        errors.push(GraphError::file(format!(
            "`{owner}`: the type is one of {}",
            quoted(Type::ALL.iter().map(|t| t.name()))
        )));
    }
    ty
}

pub(super) fn read_parameters(table: &toml::Table, errors: &mut Vec<GraphError>) -> Vec<Parameter> {
    let mut out = Vec::new();
    for (name, value) in table {
        let fail =
            |message: String| GraphError { node: None, input: None, message: format!("parameter `{name}`: {message}") };
        if !is_identifier(name) {
            errors.push(fail("not a name (letters, digits, `_`)".into()));
            continue;
        }
        let Some(t) = value.as_table() else {
            errors.push(fail("a table: `{ type = \"f32\", default = 0.5 }`".into()));
            continue;
        };
        let ty = match t.get("type").and_then(|v| v.as_str()).and_then(Type::parse) {
            Some(ty @ (Type::F32 | Type::Vec2 | Type::Vec3 | Type::Vec4 | Type::Bool | Type::Texture)) => ty,
            _ => {
                errors.push(fail("`type` is \"f32\", \"vec2\", \"vec3\", \"vec4\", \"bool\" or \"texture\"".into()));
                continue;
            }
        };
        let mut parameter = Parameter { name: name.clone(), ty, default: zero(ty), range: None, per: Per::Material, smooth: ty != Type::Bool, filter: TextureFilter::Linear };
        for (key, value) in t {
            match key.as_str() {
                "type" => {}
                "default" if ty == Type::Texture => match value.as_str() {
                    Some(path) => parameter.default = ParamDefault::Texture(Some(path.to_owned())),
                    None => errors.push(fail("a texture's `default` is a path".into())),
                },
                "default" => match Constant::from_toml(value) {
                    Some(c) if c.ty() == ty => parameter.default = ParamDefault::Value(c),
                    _ => errors.push(fail(format!("`default` isn't a {ty}"))),
                },
                "range" => match Constant::from_toml(value) {
                    Some(Constant::Vec2(r)) if ty == Type::F32 => parameter.range = Some([r.x, r.y]),
                    _ => errors.push(fail("`range` is two numbers, for an f32".into())),
                },
                "per" => match value.as_str() {
                    Some("material") => parameter.per = Per::Material,
                    Some("instance") if ty != Type::Texture => parameter.per = Per::Instance,
                    _ => errors.push(fail("`per` is \"material\" or \"instance\" (not for textures)".into())),
                },
                "smooth" => match value.as_bool() {
                    Some(smooth) if !matches!(ty, Type::Bool | Type::Texture) => parameter.smooth = smooth,
                    _ => errors.push(fail("`smooth` is true or false, for numbers (a bool or a texture never is)".into())),
                },
                "filter" => match value.clone().try_into::<TextureFilter>() {
                    Ok(filter) if ty == Type::Texture => parameter.filter = filter,
                    _ => errors.push(fail("`filter` is \"linear\" (smooth) or \"nearest\" (sharp pixels), for a texture".into())),
                },
                other => errors.push(fail(format!("unknown key `{other}` (type, default, range, per, smooth, filter)"))),
            }
        }
        out.push(parameter);
    }
    out
}

/// A parameter's default when the file gives none: zero, false, white.
fn zero(ty: Type) -> ParamDefault {
    match ty {
        Type::Texture => ParamDefault::Texture(None),
        Type::Bool => ParamDefault::Value(Constant::Bool(false)),
        Type::Vec2 => ParamDefault::Value(Constant::Vec2(glam::Vec2::ZERO)),
        Type::Vec3 => ParamDefault::Value(Constant::Vec3(glam::Vec3::ZERO)),
        Type::Vec4 => ParamDefault::Value(Constant::Vec4(glam::Vec4::ZERO)),
        _ => ParamDefault::Value(Constant::F32(0.0)),
    }
}

fn read_function_inputs(table: &toml::Table, errors: &mut Vec<GraphError>) -> Vec<FunctionInput> {
    let mut out = Vec::new();
    for (name, value) in table {
        if !is_identifier(name) {
            errors.push(GraphError::file(format!("input `{name}`: not a name")));
            continue;
        }
        let (ty, default) = match value {
            toml::Value::String(_) => (read_type(value, name, errors), None),
            toml::Value::Table(t) => {
                if let Some(other) = t.keys().find(|k| *k != "type" && *k != "default") {
                    errors.push(GraphError::file(format!("input `{name}`: unknown key `{other}` (type, default)")));
                }
                let ty = t.get("type").and_then(|v| read_type(v, name, errors));
                let default = t.get("default").map(|v| match v.as_str() {
                    Some(stage) => (ops::stage_input(stage), Some(InputDefault::Stage(stage.to_owned()))),
                    None => match Constant::from_toml(v) {
                        Some(c) => (Some(c.ty()), Some(InputDefault::Value(c))),
                        None => (None, None),
                    },
                });
                match (ty, default) {
                    (Some(ty), Some((Some(of), Some(d)))) if of == ty => (Some(ty), Some(d)),
                    (Some(ty), Some(_)) => {
                        errors.push(GraphError::file(format!(
                            "input `{name}`: `default` isn't a {ty} (a value, or a stage input such as `\"world_position\"`)"
                        )));
                        (None, None)
                    }
                    (ty, None) => (ty, None),
                    (None, _) => (None, None),
                }
            }
            _ => {
                errors.push(GraphError::file(format!(
                    "input `{name}`: a type (`\"vec3\"`) or `{{ type = .., default = .. }}`"
                )));
                (None, None)
            }
        };
        if let Some(ty) = ty {
            out.push(FunctionInput { name: name.clone(), ty, default });
        }
    }
    out
}

/// A graph's `[nodes]`: each a table, with nodes written inline hoisted
/// next to the node they're in.
fn read_nodes(table: &toml::Table, errors: &mut Vec<GraphError>) -> Vec<Node> {
    read_nodes_with(table, false, errors)
}

/// As [`read_nodes`]; with `parts`, a reference may name an asset by part
/// (`#rock.albedo`, a generator's output: [`Ref::parse_part`]).
pub(super) fn read_nodes_with(table: &toml::Table, parts: bool, errors: &mut Vec<GraphError>) -> Vec<Node> {
    let mut nodes = Vec::new();
    for (id, value) in table {
        if !is_identifier(id) {
            errors.push(GraphError::node(id, "not a name (letters, digits, `_`)"));
            continue;
        }
        match value.as_table() {
            Some(t) => {
                if let Some(node) = read_node(id, t, false, parts, &mut nodes, errors) {
                    nodes.push(node);
                }
            }
            None => errors.push(GraphError::node(id, "a node is a table: `{ op = \"mul\", a = .., b = .. }`")),
        }
    }
    nodes
}

/// One node; the nodes written inline in it go to `hoisted` first.
fn read_node(
    id: &str,
    table: &toml::Table,
    inline: bool,
    parts: bool,
    hoisted: &mut Vec<Node>,
    errors: &mut Vec<GraphError>,
) -> Option<Node> {
    let Some(op) = table.get("op").and_then(|v| v.as_str()).filter(|op| !op.is_empty()) else {
        errors.push(GraphError::node(id, "no `op`: what the node does (`\"mul\"`, `\"functions/lambert\"`)"));
        return None;
    };
    let mut node = Node {
        id: id.to_owned(),
        op: op.to_owned(),
        inputs: Vec::new(),
        body: None,
        inline,
        from_function: false,
        left_to_default: false,
        resolution: None,
        settings: toml::Table::new(),
    };
    let mut body_output = None;
    let settings = ops::builtin(op).map_or(&[][..], |o| o.settings);
    for (key, value) in table {
        match key.as_str() {
            "op" => {}
            setting if settings.contains(&setting) => match super::check_setting(op, setting, value) {
                Ok(()) => {
                    node.settings.insert(key.clone(), value.clone());
                }
                Err(message) => errors.push(GraphError::at(id, key, message)),
            },
            "resolution" => match super::Resolution::parse(value) {
                Ok(resolution) => node.resolution = Some(resolution),
                Err(message) => errors.push(GraphError::at(id, "resolution", message)),
            },
            "body" => match value.as_table() {
                Some(t) => node.body = Some(Graph { nodes: read_nodes_with(t, parts, errors), output: Vec::new() }),
                None => errors.push(GraphError::at(id, "body", "a `for_each`'s body is a table of nodes")),
            },
            "output" => match value.as_table() {
                Some(t) => body_output = Some(t),
                None => errors.push(GraphError::at(id, "output", "a `for_each`'s output is a table (`acc = ..`)")),
            },
            name => {
                if !is_identifier(name) {
                    errors.push(GraphError::at(id, name, "not a name"));
                    continue;
                }
                if let Some(input) = read_input(value, &format!("{id}.{name}"), parts, hoisted, errors, id, name) {
                    node.inputs.push((name.to_owned(), input));
                }
            }
        }
    }
    match (&mut node.body, body_output) {
        (Some(body), Some(output)) => {
            for (name, value) in output {
                let owner = format!("output.{name}");
                if let Some(input) = read_input(value, &owner, parts, &mut body.nodes, errors, id, name) {
                    body.output.push((name.clone(), input));
                }
            }
        }
        (Some(_), None) => errors.push(GraphError::node(id, "a body needs an `[output]` (`acc = ..`)")),
        (None, Some(_)) => errors.push(GraphError::at(id, "output", "only a node with a `body` has an output table")),
        (None, None) => {}
    }
    Some(node)
}

/// An input's value: a constant, a reference, or a node written inline
/// (hoisted as `owner`, referred to by that id).
pub(super) fn read_input(
    value: &toml::Value,
    owner: &str,
    parts: bool,
    hoisted: &mut Vec<Node>,
    errors: &mut Vec<GraphError>,
    node: &str,
    input: &str,
) -> Option<Input> {
    match value {
        toml::Value::String(text) => match if parts && text.contains('#') { Ref::parse_part(text) } else { Ref::parse(text) } {
            Ok(r) => Some(Input::Ref(r)),
            Err(message) => {
                errors.push(GraphError::at(node, input, message));
                None
            }
        },
        toml::Value::Table(t) => {
            let inner = read_node(owner, t, true, parts, hoisted, errors)?;
            hoisted.push(inner);
            Some(Input::Ref(Ref::to(owner)))
        }
        other => match Constant::from_toml(other) {
            Some(c) => Some(Input::Constant(c)),
            None => {
                errors.push(GraphError::at(
                    node,
                    input,
                    "a number, 2 to 4 numbers, true/false, a reference (\"node\") or a node ({ op = .. })",
                ));
                None
            }
        },
    }
}

fn read_output(table: &toml::Table, graph: &mut Graph, errors: &mut Vec<GraphError>) {
    for (name, value) in table {
        let owner = format!("output.{name}");
        if let Some(input) = read_input(value, &owner, false, &mut graph.nodes, errors, "output", name) {
            graph.output.push((name.clone(), input));
        }
    }
}

pub(super) fn read_comments(table: &toml::Table, errors: &mut Vec<GraphError>) -> Vec<Comment> {
    let mut out = Vec::new();
    for (id, value) in table {
        let fail = |message: &str| GraphError::file(format!("comment `{id}`: {message}"));
        let Some(fields) = value.as_table() else {
            errors.push(fail("a table: `{ text = \"…\" }`, with `node = \"<id>\"` to put it on a node"));
            continue;
        };
        let mut comment = Comment { id: id.clone(), text: String::new(), node: None };
        let mut has_text = false;
        for (key, value) in fields {
            match (key.as_str(), value.as_str()) {
                ("text", Some(text)) => {
                    comment.text = text.to_owned();
                    has_text = true;
                }
                ("node", Some(node)) => comment.node = Some(node.to_owned()),
                ("text" | "node", None) => errors.push(fail(&format!("`{key}` is a string"))),
                (other, _) => errors.push(fail(&format!("unknown key `{other}` (a comment has text, node)"))),
            }
        }
        if has_text {
            out.push(comment);
        } else {
            errors.push(fail("no `text`"));
        }
    }
    out
}

pub(super) fn read_layout(table: &toml::Table, errors: &mut Vec<GraphError>) -> Vec<(String, [f32; 2])> {
    let mut out = Vec::new();
    for (id, value) in table {
        match Constant::from_toml(value) {
            Some(Constant::Vec2(p)) => out.push((id.clone(), [p.x, p.y])),
            _ => errors.push(GraphError::file(format!("layout `{id}`: a position, two numbers"))),
        }
    }
    out
}
