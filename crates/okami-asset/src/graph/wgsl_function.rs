//! **Material functions written in WGSL** (docs/design/materials.md §2.4):
//! `functions/glow.wgsl`, whose function `glow` a material calls as any
//! other, `op = "functions/glow"`.
//!
//! ```wgsl
//! fn glow(
//!     color: vec3<f32>,
//!     normal: vec3<f32>,   //= world_normal
//!     strength: f32,       //= 0.5
//! ) -> vec3<f32> {         //= color
//!     return color * (1.0 + strength * normal.y);
//! }
//! ```
//!
//! - The function named as its file is the one called; the file's others
//!   help it. Its parameters are the node's inputs, in order.
//! - `//= ` after a parameter, on its line, is its default, which WGSL has
//!   no way to write: a value, or a stage input (`world_normal`). On the
//!   line of the `->` it names the output (else `out`). A function
//!   returning a struct of the file's gives an output per field.
//! - A texture is an input too (`map: texture_2d<f32>`), read with
//!   `okami_sample(map, uv)`: per pixel, or per vertex (its top mip).
//! - It may use the scene's lights ([`DECLARED`]), and nothing else from
//!   outside: no bindings, no module variables. What it needs (`time`) is
//!   an input.
//!
//! naga reads and checks the file, against [`DECLARED`] put after it, so
//! lines in its errors are the file's. Each file's own names get a suffix
//! (`glow_1f2e3d4c`, by a hash of its text) in the shader, so two files'
//! helpers never clash.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use naga::{ScalarKind, TypeInner, VectorSize, valid};
use okami_animation::{Interpolation, Key};

use super::{
    Constant, FunctionGraph, FunctionInput, Graph, GraphError, InputDefault, OUT, Type, Value, compile::fnv1a, interpret::Program, is_identifier, ops,
    wgsl::{LIGHT_HELPERS, SAMPLE_HELPERS},
};

/// A function written in WGSL, read and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgslFunction {
    /// What a shader calls it: its name with its file's suffix.
    pub name: String,
    /// The file, its own names suffixed: what goes into a shader.
    pub text: String,
    /// The file as written, or the Rust it was made from.
    pub source: String,
    /// The same function to run here: one written in Rust.
    pub cpu: Option<OnCpu>,
    /// It returns a struct: an output is a field of what it returns.
    pub returns_struct: bool,
    /// It uses derivatives (`dpdx`, `fwidth`, WGSL's own `textureSample`): only per pixel, and not in
    /// a branch.
    pub derivatives: bool,
    /// It uses `okami_sample`: not in a branch either, and per vertex by a
    /// copy of its own ([`Self::per_vertex`]).
    pub samples: bool,
    /// What it reads the picture so far with, if it does: only a post
    /// material can call it.
    pub(crate) picture: Option<&'static str>,
    /// It reads a terrain's painted layers ([`GROUND`]): only a terrain material can call it.
    pub(crate) ground: bool,
    /// It uses the helpers the compiler writes for lights.
    pub(crate) light_helpers: bool,
}

impl WgslFunction {
    /// The names its own have in a vertex shader, if it samples: there
    /// aren't derivatives there to choose a mip by.
    pub(super) fn per_vertex(&self) -> (String, String) {
        let suffix = &self.name[self.name.rfind('_').unwrap_or(self.name.len())..];
        let own = format!("{suffix}_vertex");
        (self.name.replace(suffix, &own), self.text.replace(suffix, &own).replace("okami_sample(", "okami_sample_top("))
    }
}

/// A function in Rust, to run here.
#[derive(Debug, Clone)]
pub enum OnCpu {
    /// One of the engine's: as rustc compiled it.
    Compiled(fn(&[Value]) -> Vec<Value>),
    /// A project's, from a file ([`super::interpret`]).
    Interpreted(Arc<Program>),
}

impl OnCpu {
    /// Its outputs in order, given its inputs in order.
    pub fn run(&self, inputs: &[Value]) -> Vec<Value> {
        match self {
            Self::Compiled(run) => run(inputs),
            Self::Interpreted(program) => program.run(inputs),
        }
    }
}

/// The WGSL beside it says which it is; functions' addresses don't.
impl PartialEq for OnCpu {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for OnCpu {}

/// What a function may use, as the renderer declares it (okami-visual's
/// `GLOBALS_WGSL`; its tests check real shaders), for checking a file on
/// its own. The helpers of [`LIGHT_HELPERS`] too.
const DECLARED: &str = "
struct OkamiLight {
    position: vec3<f32>,
    kind: u32,
    color: vec3<f32>,
    intensity: f32,
    direction: vec3<f32>,
    range: f32,
    shadow: u32,
};
fn okami_light_count() -> u32 { return 0u; }
fn okami_light(i: u32) -> OkamiLight { return OkamiLight(); }
fn okami_ambient() -> vec3<f32> { return vec3<f32>(); }
fn okami_env_brdf(n_dot_v: f32, roughness: f32) -> vec2<f32> { return vec2<f32>(); }
fn okami_shadow(position: vec3<f32>) -> f32 { return 1.0; }
fn okami_picture(uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(); }
fn okami_picture_distance(uv: vec2<f32>) -> f32 { return 1.0; }
fn okami_picture_position(uv: vec2<f32>) -> vec3<f32> { return vec3<f32>(); }
fn okami_picture_size() -> vec2<f32> { return vec2<f32>(1.0); }
struct OkamiGround {
    color: vec3<f32>,
    normal: vec3<f32>,
    roughness: f32,
    occlusion: f32,
};
fn okami_ground(uv: vec2<f32>, normal: vec3<f32>, contrast: f32) -> OkamiGround { return OkamiGround(); }
@group(0) @binding(0) var material_sampler: sampler;
";

/// A particle's function (`start` or `update`: [`super::particles`]), read
/// and checked: its inputs after the particle.
pub(super) struct ParticleFunction {
    /// What a shader calls it, and the file, its own names suffixed.
    pub name: String,
    pub text: String,
    pub inputs: Vec<ParticleInput>,
    /// The same, to look for its variables in.
    pub code: WgslFunction,
}

/// What a particle's function takes, after the particle.
pub(super) enum ParticleInput {
    Value(FunctionInput),
    /// A track of `ty`s (`size: TrackF32`), its keys if none are given.
    Track { name: String, ty: Type, default: Option<Vec<Key>> },
}

/// The types of tracks, as WGSL names them (`content/particles/helpers.wgsl`).
pub(super) const TRACK_TYPES: [(&str, Type); 4] =
    [("TrackF32", Type::F32), ("TrackVec2", Type::Vec2), ("TrackVec3", Type::Vec3), ("TrackVec4", Type::Vec4)];

/// Read `text`, the file of the particles' function `name`.
pub(super) fn parse_particle(name: &str, text: &str) -> Result<ParticleFunction, Vec<GraphError>> {
    let one = |message: String| vec![GraphError::file(message)];
    if !is_identifier(name) {
        return Err(one(format!("`{name}.wgsl`: a function's file is named as the function: letters, digits, `_`")));
    }
    let text = text.replace("\r\n", "\n");
    let tokens = tokens(&text);
    let outline = Outline::of(&text, &tokens, name).map_err(|(at, message)| one(format!("line {}: {message}", line(&text, at))))?;
    let module = check_with(&text, super::particles::HELPERS).map_err(one)?;
    let Some((_, function)) = module.functions.iter().find(|(_, f)| f.name.as_deref() == Some(name)) else {
        return Err(one(format!("no `fn {name}`: the function called is the one named as the file")));
    };
    let is_particle = |ty| module.types[ty].name.as_deref() == Some("Particle");
    if !function.arguments.first().is_some_and(|a| is_particle(a.ty)) {
        return Err(one(format!("`{name}` takes a `Particle` first: `fn {name}(p: Particle, ..) -> Particle`")));
    }
    if !function.result.as_ref().is_some_and(|r| is_particle(r.ty)) {
        return Err(one(format!("`{name}` gives a `Particle`: `fn {name}(p: Particle, ..) -> Particle`")));
    }
    let mut errors = Vec::new();
    let mut inputs = Vec::new();
    for (i, argument) in function.arguments.iter().enumerate().skip(1) {
        let named = module.types[argument.ty].name.as_deref();
        let Some(&(_, ty)) = TRACK_TYPES.iter().find(|(track, _)| Some(*track) == named) else {
            inputs.extend(input(&module, argument, &outline, i, &mut errors).map(ParticleInput::Value));
            continue;
        };
        let name = argument.name.clone().unwrap_or_default();
        let default = outline.defaults.get(i).and_then(Option::as_deref).and_then(|written| {
            let keys = track_default(written).and_then(|keys| super::particles::check_track(&keys, Some(ty)).map(|()| keys));
            keys.map_err(|why| errors.push(GraphError::file(format!("input `{name}`: its default `{written}`: {why}")))).ok()
        });
        inputs.push(ParticleInput::Track { name, ty, default });
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let suffix = suffix(&text);
    let (name, renamed) = (format!("{name}{suffix}"), outline.renamed(&text, &tokens, &suffix));
    let code = WgslFunction {
        name: name.clone(),
        text: renamed.clone(),
        source: text,
        cpu: None,
        returns_struct: true,
        derivatives: false,
        samples: false,
        picture: None,
        ground: false,
        light_helpers: false,
    };
    Ok(ParticleFunction { name, text: renamed, inputs, code })
}

/// Whether naga takes `text`, a particles' function's file as it goes into a shader.
pub(super) fn takes_particle(text: &str) -> bool {
    check_with(text, super::particles::HELPERS).is_ok()
}

/// What a file's own names get in a shader.
fn suffix(text: &str) -> String {
    format!("_{:08x}", fnv1a(text.as_bytes()) as u32)
}

/// `function`'s inputs from argument `first` on.
fn inputs(module: &naga::Module, function: &naga::Function, outline: &Outline, first: usize, errors: &mut Vec<GraphError>) -> Vec<FunctionInput> {
    let arguments = function.arguments.iter().enumerate().skip(first);
    arguments.filter_map(|(i, argument)| input(module, argument, outline, i, errors)).collect()
}

/// Argument `i` as an input. `None`: of a type that can't be one.
fn input(module: &naga::Module, argument: &naga::FunctionArgument, outline: &Outline, i: usize, errors: &mut Vec<GraphError>) -> Option<FunctionInput> {
    let input = argument.name.clone().unwrap_or_default();
    let Some(ty) = value_type(&module.types[argument.ty].inner) else {
        errors.push(GraphError::file(format!("input `{input}`: {VALUES}, or a texture_2d<f32>")));
        return None;
    };
    let default = match outline.defaults.get(i).and_then(Option::as_deref) {
        None => None,
        Some(written) => match default(written, ty) {
            Some(default) => Some(default),
            None => {
                errors.push(GraphError::file(format!(
                    "input `{input}`: its default `{written}` isn't a {ty} (a number, `[1.0, 0.0, 0.0]`, or a stage input: `world_normal`)"
                )));
                None
            }
        },
    };
    Some(FunctionInput { name: input, ty, default })
}

/// A track's default: its keys, or one value it always has.
fn track_default(written: &str) -> Result<Vec<Key>, String> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Default {
        Always(okami_animation::Value),
        Keys(Vec<Key>),
    }
    #[derive(serde::Deserialize)]
    struct Written {
        x: Default,
    }
    match toml::from_str::<Written>(&format!("x = {written}")) {
        Ok(Written { x: Default::Always(value) }) => Ok(vec![Key::new(0.0, value, Interpolation::default())]),
        Ok(Written { x: Default::Keys(keys) }) => Ok(keys),
        Err(_) => Err("a value (`//= 1.0`), or keys (`//= [{ time = 0.0, value = 1.0 }, { time = 1.0, value = 0.0 }]`)".into()),
    }
}

/// Read `text`, the file whose function is called `name` (the file's name
/// without `.wgsl`). Every problem found is returned, naga's one at a time.
pub(super) fn parse(name: &str, text: &str) -> Result<FunctionGraph, Vec<GraphError>> {
    read(name, text).map(|(function, ..)| function)
}

/// Read `text`, the `.rs` file whose function is called `name`
/// (docs/design/materials.md §2.7): as the WGSL made of it, which is also
/// what runs here.
pub(super) fn parse_rust(name: &str, text: &str) -> Result<FunctionGraph, Vec<GraphError>> {
    if !is_identifier(name) {
        return Err(vec![GraphError::file(format!("`{name}.rs`: a function's file is named as the function: letters, digits, `_`"))]);
    }
    let text = text.replace("\r\n", "\n");
    let file = okami_material_rust::file(name, &text)
        .map_err(|problems| problems.iter().map(|p| GraphError::file(format!("line {}: {}", p.line, p.message))).collect::<Vec<_>>())?;
    // naga's lines (`located`) are the WGSL's: the Rust's they're made from.
    let in_rust = |mut error: GraphError| {
        let line = error.message.strip_prefix("line ").and_then(|rest| rest.split_once(": "));
        if let Some((line, message)) = line.and_then(|(line, message)| Some((line.parse().ok()?, message))) {
            error.message = format!("line {}: {message}", file.line(line));
        }
        error
    };
    let (mut function, module, info) = read(name, &file.wgsl).map_err(|errors| errors.into_iter().map(in_rust).collect::<Vec<_>>())?;
    let types = (function.inputs.iter().map(|i| i.ty).collect(), function.outputs.iter().map(|(_, ty)| *ty).collect());
    let program = Program::new(&module, &info, name, types.0, types.1).map_err(|message| vec![GraphError::file(message)])?;
    if let Some(wgsl) = function.wgsl.as_mut().and_then(Arc::get_mut) {
        wgsl.source = text;
        wgsl.cpu = Some(OnCpu::Interpreted(Arc::new(program)));
    }
    Ok(function)
}

/// [`parse`], and what naga made of the file.
fn read(name: &str, text: &str) -> Result<(FunctionGraph, naga::Module, valid::ModuleInfo), Vec<GraphError>> {
    let one = |message: String| vec![GraphError::file(message)];
    if !is_identifier(name) {
        return Err(one(format!("`{name}.wgsl`: a function's file is named as the function: letters, digits, `_`")));
    }
    // One text on every platform (git may give Windows its line ends).
    let text = text.replace("\r\n", "\n");
    let tokens = tokens(&text);
    let outline = Outline::of(&text, &tokens, name).map_err(|(at, message)| one(format!("line {}: {message}", line(&text, at))))?;

    let (module, info) = check_typed(&text, &format!("{DECLARED}{LIGHT_HELPERS}{SAMPLE}")).map_err(one)?;

    let Some((_, function)) = module.functions.iter().find(|(_, f)| f.name.as_deref() == Some(name)) else {
        return Err(one(format!("no `fn {name}`: the function called is the one named as the file")));
    };
    let mut errors = Vec::new();
    let inputs = inputs(&module, function, &outline, 0, &mut errors);
    let (mut outputs, mut returns_struct) = (Vec::new(), false);
    match function.result.as_ref().map(|r| &module.types[r.ty].inner) {
        None => errors.push(GraphError::file(format!("`{name}` returns nothing: what it returns is its output"))),
        Some(TypeInner::Struct { members, .. }) => {
            returns_struct = true;
            for member in members {
                let field = member.name.clone().unwrap_or_default();
                match value_type(&module.types[member.ty].inner) {
                    Some(ty) => outputs.push((field, ty)),
                    None => errors.push(GraphError::file(format!("output `{field}`: {VALUES}"))),
                }
            }
        }
        Some(inner) => match value_type(inner) {
            Some(ty) => outputs.push((outline.output.clone().unwrap_or_else(|| OUT.to_owned()), ty)),
            None => errors.push(GraphError::file(format!("what `{name}` returns: {VALUES}, or a struct of them"))),
        },
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    // In a shader, each texture comes with its sampler.
    let shader = with_samplers(&text, &tokens, &module).map_err(|(at, message)| one(format!("line {}: {message}", line(&text, at))))?;
    let suffix = suffix(&text);
    let suffixed = if shader == text {
        outline.renamed(&text, &tokens, &suffix)
    } else {
        check(&shader).map_err(one)?;
        let tokens = self::tokens(&shader);
        let outline = Outline::of(&shader, &tokens, name).map_err(|(at, message)| one(format!("line {}: {message}", line(&shader, at))))?;
        outline.renamed(&shader, &tokens, &suffix)
    };
    let uses = |names: &[&str]| tokens.iter().any(|t| t.kind == Kind::Name && names.contains(&&text[t.start..t.end]));
    let wgsl = WgslFunction {
        name: format!("{name}{suffix}"),
        text: suffixed,
        source: text.clone(),
        cpu: None,
        returns_struct,
        derivatives: uses(DERIVATIVES),
        samples: uses(&["okami_sample"]),
        picture: PICTURE.iter().copied().find(|name| uses(&[name])),
        ground: uses(&[GROUND]),
        light_helpers: uses(&["okami_light_direction", "okami_light_attenuation"]),
    };
    let function = FunctionGraph {
        inputs,
        outputs,
        graph: Graph::default(),
        layout: Vec::new(),
        comments: Vec::new(),
        wgsl: Some(Arc::new(wgsl)),
    };
    Ok((function, module, info))
}

/// `okami_sample` as a function's file calls it: the sampler is the
/// compiler's to add ([`with_samplers`]).
const SAMPLE: &str = "
fn okami_sample(image: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> { return textureSample(image, material_sampler, uv); }
";

/// The parameter a function in a shader has after its texture `texture`.
pub(super) fn sampler_of(texture: &str) -> String {
    format!("okami_sampler_{texture}")
}

/// `text` as it goes into a shader, where each texture has a sampler (by its
/// parameter's `filter`): after every texture parameter one for its sampler,
/// given along wherever the texture is given to `okami_sample` or to another
/// of the file's functions. `material_sampler`, after a texture (WGSL's own
/// `textureSample(map, material_sampler, uv)`), is that texture's. No line
/// is added. An `Err` is where, and what's wrong.
fn with_samplers(text: &str, tokens: &[Token], module: &naga::Module) -> Result<String, (usize, String)> {
    // The file's functions' texture parameters.
    let textures: HashMap<&str, HashSet<&str>> = module
        .functions
        .iter()
        .filter_map(|(_, f)| {
            let is_texture = |a: &&naga::FunctionArgument| value_type(&module.types[a.ty].inner) == Some(Type::Texture);
            let names = f.arguments.iter().filter(is_texture).filter_map(|a| a.name.as_deref()).collect();
            Some((f.name.as_deref()?, names))
        })
        .collect();
    let code: Vec<Token> = tokens.iter().filter(|t| t.kind != Kind::Note).copied().collect();
    let word = |i: usize| code.get(i).map_or("", |t| &text[t.start..t.end]);
    let mut out = String::with_capacity(text.len() + 256);
    let mut kept = 0;
    // The function we're in: its textures, and whether it's its parameters.
    let (mut own, mut header) = (HashSet::new(), false);
    // The texture parameter whose type is being read.
    let mut declared = None;
    // What each open `(` calls.
    let mut calls: Vec<&str> = Vec::new();
    for (i, token) in code.iter().enumerate() {
        let before = if i > 0 { word(i - 1) } else { "" };
        match word(i) {
            "fn" => (own, header) = (textures.get(word(i + 1)).cloned().unwrap_or_default(), true),
            "(" => calls.push(before),
            ":" if header && calls.len() == 1 && own.contains(before) => declared = Some(before),
            mark @ ("," | ")") => {
                if calls.len() == 1
                    && let Some(texture) = declared.take()
                {
                    out += &text[kept..token.start];
                    out += &format!(", {}: sampler", sampler_of(texture));
                    kept = token.start;
                }
                if mark == ")" {
                    calls.pop();
                    header &= !calls.is_empty();
                }
            }
            "material_sampler" => {
                let texture = if before == "," && i > 1 { word(i - 2) } else { "" };
                if !own.contains(texture) {
                    return Err((token.start, "`material_sampler` goes right after a texture parameter: `textureSample(map, material_sampler, uv)`".into()));
                }
                out += &text[kept..token.start];
                out += &sampler_of(texture);
                kept = token.end;
            }
            name if !header && own.contains(name) && matches!(before, "(" | ",") && matches!(word(i + 1), "," | ")") => {
                let given_along = |called: &&str| textures.get(*called).is_some_and(|t| !t.is_empty());
                if calls.last().is_some_and(given_along) {
                    out += &text[kept..token.end];
                    out += &format!(", {}", sampler_of(name));
                    kept = token.end;
                }
            }
            _ => {}
        }
    }
    out += &text[kept..];
    Ok(out)
}

/// `text`, as it goes into a shader, read and checked by naga, with what a
/// function may use. An error has its line.
pub(super) fn check(text: &str) -> Result<naga::Module, String> {
    check_with(text, &format!("{DECLARED}{LIGHT_HELPERS}{SAMPLE_HELPERS}"))
}

/// A whole module, checked.
pub(super) fn check_whole(text: &str) -> Result<naga::Module, String> {
    check_with(text, "")
}

/// `text` read and checked by naga, `declared` put after it.
fn check_with(text: &str, declared: &str) -> Result<naga::Module, String> {
    check_typed(text, declared).map(|(module, _)| module)
}

/// The same, with what naga found out about it: every value's type.
fn check_typed(text: &str, declared: &str) -> Result<(naga::Module, valid::ModuleInfo), String> {
    let whole = format!("{text}\n{declared}");
    let module = naga::front::wgsl::parse_str(&whole)
        .map_err(|e| located(text, e.location(&whole).map(|l| l.line_number), e.message().to_owned()))?;
    let info = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::default()).validate(&module).map_err(|e| {
        // What's wrong is in the innermost error; the outer ones say where.
        let mut message = e.as_inner().to_string();
        let mut source = std::error::Error::source(e.as_inner());
        while let Some(inner) = source {
            message = format!("{message}: {inner}");
            source = inner.source();
        }
        // The smallest place it names: the others are round it (the function).
        let places = e.spans().filter_map(|(span, _)| Some((span.to_range()?, span.location(&whole).line_number)));
        located(text, places.min_by_key(|(range, _)| range.len()).map(|(_, line)| line), message)
    })?;
    Ok((module, info))
}

/// What reads the picture so far: declared in post materials' shaders only.
const PICTURE: &[&str] = &["okami_picture", "okami_picture_distance", "okami_picture_position", "okami_picture_size"];

/// What reads a terrain's painted layers: declared in terrain materials' shaders only.
pub(super) const GROUND: &str = "okami_ground";

const VALUES: &str = "an f32, a vec2<f32> to vec4<f32> or a bool";

const DERIVATIVES: &[&str] = &[
    "dpdx", "dpdy", "fwidth", "dpdxCoarse", "dpdyCoarse", "fwidthCoarse", "dpdxFine", "dpdyFine", "fwidthFine",
    "textureSample", "textureSampleBias", GROUND,
];

/// `message` with its line, if it's one of the file's (not of what's
/// declared after it).
fn located(text: &str, line: Option<u32>, message: String) -> String {
    match line {
        Some(line) if line as usize <= text.lines().count() => format!("line {line}: {message}"),
        _ => message,
    }
}

fn line(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn value_type(inner: &TypeInner) -> Option<Type> {
    Some(match inner {
        TypeInner::Scalar(s) if *s == naga::Scalar::F32 => Type::F32,
        TypeInner::Scalar(s) if s.kind == ScalarKind::Bool => Type::Bool,
        TypeInner::Vector { size, scalar } if *scalar == naga::Scalar::F32 => match size {
            VectorSize::Bi => Type::Vec2,
            VectorSize::Tri => Type::Vec3,
            VectorSize::Quad => Type::Vec4,
        },
        TypeInner::Image {
            dim: naga::ImageDimension::D2,
            arrayed: false,
            class: naga::ImageClass::Sampled { kind: ScalarKind::Float, multi: false },
        } => Type::Texture,
        _ => return None,
    })
}

/// A default as written after `//=`: a stage input's name, or a value as
/// in a graph's file. `None`: not a `ty`.
fn default(written: &str, ty: Type) -> Option<InputDefault> {
    if let Some(stage) = ops::stage_input(written) {
        return (stage == ty).then(|| InputDefault::Stage(written.to_owned()));
    }
    let table: toml::Table = format!("x = {written}").parse().ok()?;
    let value = Constant::from_toml(table.get("x")?)?;
    (value.ty() == ty).then_some(InputDefault::Value(value))
}

// ---- the file's outline ---------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Name,
    Number,
    /// One character.
    Mark,
    /// `// ...`, to the end of its line.
    Note,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

/// The file's words: enough to find its own names and its `//=` notes.
/// What's wrong with it is naga's to say.
pub(super) fn tokens(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        let start = i;
        let run = |from: usize, keep: &dyn Fn(char) -> bool| {
            text[from..].char_indices().find(|(_, c)| !keep(*c)).map_or(text.len(), |(n, _)| from + n)
        };
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let kind = if text[i..].starts_with("//") {
            i = run(i, &|c| c != '\n');
            Kind::Note
        } else if text[i..].starts_with("/*") {
            // Block comments nest in WGSL.
            let mut depth = 0;
            while i < bytes.len() {
                match &bytes[i..bytes.len().min(i + 2)] {
                    b"/*" => (depth, i) = (depth + 1, i + 2),
                    b"*/" => (depth, i) = (depth - 1, i + 2),
                    _ => i += 1,
                }
                if depth == 0 {
                    break;
                }
            }
            continue;
        } else if c.is_ascii_digit() {
            // `1.0f`, `0x1Fu`, `1e-5`: a sign only after a decimal's `e`.
            let hex = text[i..].starts_with("0x") || text[i..].starts_with("0X");
            i = run(i, &|c| word(c) || c == '.');
            if !hex && matches!(bytes[i - 1], b'e' | b'E') && matches!(bytes.get(i), Some(b'+' | b'-')) {
                i = run(i + 1, &word);
            }
            Kind::Number
        } else if word(c) {
            i = run(i, &word);
            Kind::Name
        } else {
            i += c.len_utf8();
            if c.is_whitespace() {
                continue;
            }
            Kind::Mark
        };
        out.push(Token { kind, start, end: i });
    }
    out
}

/// What a file declares, and its notes on the function called.
struct Outline {
    /// Its functions, structs, constants and aliases.
    names: Vec<String>,
    /// Tokens naming a struct's fields where they're declared.
    fields: Vec<usize>,
    /// By parameter, in order: what its `//=` says.
    defaults: Vec<Option<String>>,
    /// What the `//=` on the `->`'s line says.
    output: Option<String>,
}

impl Outline {
    /// An `Err` is where, and what's wrong.
    fn of(text: &str, tokens: &[Token], function: &str) -> Result<Outline, (usize, String)> {
        let mut out = Outline { names: Vec::new(), fields: Vec::new(), defaults: Vec::new(), output: None };
        let is = |i: usize, what: &str| tokens.get(i).is_some_and(|t| t.kind != Kind::Note && &text[t.start..t.end] == what);
        let note = |t: &Token| match t.kind {
            Kind::Note => text[t.start..t.end].strip_prefix("//=").map(|n| n.trim().to_owned()),
            _ => None,
        };
        let mut depth = 0usize;
        let mut in_struct = false;
        for (i, token) in tokens.iter().enumerate() {
            let word = &text[token.start..token.end];
            match (token.kind, word) {
                (Kind::Mark, "{" | "(") => depth += 1,
                (Kind::Mark, "}" | ")") => {
                    depth = depth.saturating_sub(1);
                    in_struct &= depth > 0;
                }
                (Kind::Name, "discard") => {
                    return Err((token.start, "a function can't `discard`: give a bool, for the material's `discard`".into()));
                }
                (Kind::Name, "fn" | "struct" | "const" | "alias") if depth == 0 => {
                    if let Some(name) = tokens.get(i + 1).filter(|t| t.kind == Kind::Name) {
                        let name = &text[name.start..name.end];
                        out.names.push(name.to_owned());
                        in_struct = word == "struct";
                        if word == "fn" && name == function {
                            out.read_notes(text, tokens, i + 2, &note);
                        }
                    }
                }
                (Kind::Name, "var" | "override" | "enable" | "requires" | "diagnostic") if depth == 0 => {
                    return Err((token.start, format!("`{word}`: a function's file has functions, structs, constants and aliases only")));
                }
                (Kind::Name, "vertex" | "fragment" | "compute") if depth == 0 && i > 0 && is(i - 1, "@") => {
                    return Err((token.start, format!("`@{word}`: a function isn't a stage; a material calls it")));
                }
                (Kind::Name, _) if in_struct && depth == 1 && is(i + 1, ":") => out.fields.push(i),
                _ => {}
            }
        }
        Ok(out)
    }

    /// The `//=` notes of the function whose `(` is token `open`: each the
    /// last parameter's begun on its line, or the output's.
    fn read_notes(&mut self, text: &str, tokens: &[Token], open: usize, note: &dyn Fn(&Token) -> Option<String>) {
        let mut depth = 0usize;
        let mut result_line = None;
        for (i, token) in tokens.iter().enumerate().skip(open) {
            let at = line(text, token.start);
            // The body's `{` may be on the result's line, its note after it.
            if result_line.is_some_and(|l| l != at) {
                break;
            }
            if let Some(note) = note(token) {
                if result_line.is_some() {
                    self.output = Some(note);
                    break;
                }
                if let Some(last) = self.defaults.last_mut() {
                    *last = Some(note);
                }
                continue;
            }
            match &text[token.start..token.end] {
                "(" => depth += 1,
                ")" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        result_line = Some(at);
                    }
                }
                ":" if depth == 1 && tokens[i - 1].kind == Kind::Name => self.defaults.push(None),
                _ => {}
            }
        }
    }

    /// `text` with the file's own names suffixed, wherever they're used
    /// (not a field of that name: `light.color`).
    fn renamed(&self, text: &str, tokens: &[Token], suffix: &str) -> String {
        let mut out = String::with_capacity(text.len() + 256);
        let mut kept = 0;
        for (i, token) in tokens.iter().enumerate() {
            let word = &text[token.start..token.end];
            let after = i.checked_sub(1).map(|p| &text[tokens[p].start..tokens[p].end]);
            if token.kind == Kind::Name
                && !matches!(after, Some("." | "@"))
                && !self.fields.contains(&i)
                && self.names.iter().any(|n| n == word)
            {
                out.push_str(&text[kept..token.end]);
                out.push_str(suffix);
                kept = token.end;
            }
        }
        out.push_str(&text[kept..]);
        out
    }
}
