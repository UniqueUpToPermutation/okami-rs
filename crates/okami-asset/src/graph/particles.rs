//! **Particles** (docs/design/particles.md): a generator's `particles`
//! output, and the compute shader its functions make.
//!
//! ```toml
//! [generators.embers.outputs.particles]
//! op     = "particles"
//! rate     = 90.0                     # born a second
//! lifetime = [1.5, 3.0]               # seconds, between the two
//! update   = "effects/embers_update"  # WGSL; left out: the engine's (so too `start`)
//! material = "material"               # an output beside it, or any sprite material by its path
//! ```
//!
//! `start` makes a particle, `update` moves it by a frame: a `.wgsl` file
//! each, `fn embers_update(p: Particle, dt: f32, lift: f32) -> Particle`,
//! that may call what's in `content/particles/helpers.wgsl`. `dt` and `time` are
//! the engine's to give; **every other input is a setting**, whose default
//! is the generator's parameter of that name, else what its `//=` says. An
//! emitter sets any of them (`values = { lift = 2.0 }`).
//!
//! **Tracks** are inputs too: numbers keyed over a particle's life, from 0
//! when it's born to 1 when it goes, edited in the Timeline. A function
//! takes one by its type and looks at it when it likes:
//!
//! ```toml
//! [generators.embers.outputs.particles.tracks]
//! size = [{ time = 0.0, value = 0.0 }, { time = 0.2, value = 0.1 }, { time = 1.0, value = 0.0 }]
//! ```
//! ```wgsl
//! fn embers_update(p: Particle, dt: f32, size: TrackF32) -> Particle {
//!     var q = p;
//!     q.size = okami_track_f32(size, okami_life(p));
//!     return q;
//! }
//! ```
//!
//! The shader's bindings and entry point are the renderer's (okami-visual,
//! `particles/step.wgsl`), which calls `okami_start` and `okami_update`,
//! made here.

use std::collections::BTreeMap;

use okami_animation::{Interpolation, Key, MAIN, Track, Value};

use super::{
    NOT_REACHED, Variable,
    Constant, ENGINE, FunctionSource, FunctionKind, GraphError, InputDefault, ParamDefault, Parameter, Type, compile::fnv1a,
    wgsl_function::{self, ParticleInput},
};

/// What a particle is, and what its functions may call.
pub const HELPERS: &str = include_str!("../../content/particles/helpers.wgsl");

/// The engine's functions for particles, by path (without `engine:`).
pub static ENGINE_PARTICLE_FUNCTIONS: &[(&str, &str)] = &[
    ("particles/start", include_str!("../../content/particles/start.wgsl")),
    ("particles/update", include_str!("../../content/particles/update.wgsl")),
    ("particles/over_life", include_str!("../../content/particles/over_life.wgsl")),
];

/// The settings of a `particles` output, as its file has them.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticlesOutput {
    /// How many are born a second.
    pub rate: f32,
    /// How many at once, when an emitter appears.
    pub burst: u32,
    /// How long one lives, in seconds: between the two.
    pub lifetime: [f32; 2],
    /// The functions, by path.
    pub start: String,
    pub update: String,
    /// What draws them: a sprite material, as a file names one
    /// (`#embers.material`, `materials/glow.material.toml`).
    pub material: Option<String>,
    /// The tracks its functions take, by name: their keys, over a
    /// particle's life (0 to 1).
    pub tracks: BTreeMap<String, Vec<Key>>,
}

impl Default for ParticlesOutput {
    fn default() -> Self {
        Self {
            rate: 20.0,
            burst: 0,
            lifetime: [1.0, 2.0],
            start: "engine:particles/start".into(),
            update: "engine:particles/update".into(),
            material: None,
            tracks: BTreeMap::new(),
        }
    }
}

impl ParticlesOutput {
    /// Set `key` to what a file says.
    pub(super) fn read(&mut self, key: &str, value: &toml::Value) -> Result<(), String> {
        let number = |v: &toml::Value| {
            let n = v.as_float().or_else(|| v.as_integer().map(|i| i as f64))? as f32;
            (n.is_finite() && n >= 0.0).then_some(n)
        };
        let path = || value.as_str().map(str::to_owned).ok_or_else(|| format!("`{key}` is a function's path (`\"effects/embers_update\"`)"));
        match key {
            "rate" => self.rate = number(value).ok_or("`rate` is how many are born a second, from 0")?,
            "burst" => {
                self.burst = value.as_integer().and_then(|n| u32::try_from(n).ok()).ok_or("`burst` is how many are born at once, a whole number")?;
            }
            "lifetime" => {
                self.lifetime = match value.as_array().map(Vec::as_slice) {
                    Some([a, b]) => number(a).zip(number(b)).map(|(a, b)| [a, b]),
                    _ => number(value).map(|n| [n, n]),
                }
                .ok_or("`lifetime` is how long one lives, in seconds: `[1.0, 2.0]`, between the two")?;
            }
            "start" => self.start = path()?,
            "update" => self.update = path()?,
            "tracks" => {
                let tracks = value.as_table().ok_or("`tracks` is a table: a name, and its keys (`size = [{ time = 0.0, value = 1.0 }]`)")?;
                for (name, keys) in tracks {
                    let read = keys.clone().try_into::<Vec<Key>>().map_err(|e| e.message().to_owned());
                    let keys = read.and_then(|keys| check_track(&keys, None).map(|()| keys)).map_err(|why| format!("track `{name}`: {why}"))?;
                    self.tracks.insert(name.clone(), keys);
                }
            }
            other => return Err(format!("unknown key `{other}` (particles have op, rate, burst, lifetime, start, update, material, tracks)")),
        }
        Ok(())
    }
}

/// `keys` as a track, to check and play.
fn track(keys: &[Key]) -> Track {
    Track { animation: MAIN.into(), entity: String::new(), field: "life.value".into(), keys: keys.to_vec() }
}

/// Whether `keys` make a track over a particle's life (of `ty`s, if it's
/// said).
pub(super) fn check_track(keys: &[Key], ty: Option<Type>) -> Result<(), String> {
    track(keys).check()?;
    if let Some(key) = keys.iter().find(|k| k.time > 1.0) {
        return Err(format!("the key at {}: a particle's life is from 0 to 1", key.time));
    }
    let Some(value) = keys.first().and_then(|k| k.value).filter(|v| v.as_bool().is_none()) else {
        return Err("its keys are numbers, or lists of 2 to 4".into());
    };
    match ty {
        Some(ty) if ty.width() != Some(value.len()) => Err(format!("its keys have {} numbers, a {ty} has {}", value.len(), ty.width().unwrap_or(0))),
        _ => Ok(()),
    }
}

/// A track an effect's functions take ([`particle_tracks`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleTrack {
    pub name: String,
    pub ty: Type,
    /// What it plays while the effect gives it no keys (none said: a 1
    /// throughout, to start from).
    pub default: Vec<Key>,
}

/// The tracks the functions of `particles` take, in their order; of a
/// function that doesn't read, none.
pub fn particle_tracks(particles: &ParticlesOutput, source: &dyn FunctionSource) -> Vec<ParticleTrack> {
    let mut tracks: Vec<ParticleTrack> = Vec::new();
    for path in [&particles.start, &particles.update] {
        let Ok(function) = function(path, source) else { continue };
        for input in function.inputs {
            let ParticleInput::Track { name, ty, default } = input else { continue };
            if tracks.iter().any(|t| t.name == name) {
                continue;
            }
            let ones = || {
                let one = Value::from_slice(&vec![1.0; ty.width().unwrap_or(1)]).unwrap_or(Value::number(1.0));
                [0.0, 1.0].map(|t| Key::new(t, one, Interpolation::default())).to_vec()
            };
            tracks.push(ParticleTrack { name, ty, default: default.unwrap_or_else(ones) });
        }
    }
    tracks
}

/// One setting of a compiled effect.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleValue {
    /// As a function calls its input.
    pub name: String,
    /// Its field in the shader's `struct OkamiValues` (a bool's an f32: 0 or 1).
    pub field: String,
    pub default: Constant,
}

/// A compiled effect: see [`compile_particles`].
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledParticles {
    /// The functions, [`HELPERS`], `struct OkamiValues`, `okami_start`,
    /// `okami_update` and `okami_shown`.
    pub wgsl: String,
    pub values: Vec<ParticleValue>,
    /// What `okami_tracks` holds: per piece of each track, its start, then
    /// its four terms.
    pub tracks: Vec<[f32; 4]>,
}

/// What the values of a variable being seen go from (black) and to (white):
/// an emitter's settings, while one is ([`see_particles`]).
pub const SEEN_RANGE: [&str; 2] = ["okami_low", "okami_high"];
/// A side of a particle while a variable is seen: all alike.
const SEEN_SIZE: f32 = 0.07;

/// A particles' function, to be read ([`particle_function`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParticleCode {
    /// The file's text.
    pub code: Option<String>,
    /// What it takes after the particle, by name, and their types as WGSL names them.
    pub inputs: Vec<(String, String)>,
    /// The places in it whose values can be seen ([`see_particles`]).
    pub variables: Vec<Variable>,
    pub error: Option<String>,
}

/// The function at `path`, as far as it reads.
pub fn particle_function(path: &str, source: &dyn FunctionSource) -> ParticleCode {
    let code = read(path, source).map(|text| text.replace("\r\n", "\n")).ok();
    let function = match function(path, source) {
        Ok(function) => function,
        Err(error) => return ParticleCode { code, error: Some(error), ..Default::default() },
    };
    let inputs = function.inputs.iter().map(|input| match input {
        ParticleInput::Value(input) => (input.name.clone(), input.ty.to_string()),
        ParticleInput::Track { name, ty, .. } => {
            (name.clone(), wgsl_function::TRACK_TYPES.iter().find(|(_, t)| t == ty).map_or("TrackF32", |(name, _)| name).to_owned())
        }
    });
    // A whole particle or a track isn't a value: asked of naga once for
    // each name.
    let mut seen: BTreeMap<String, bool> = BTreeMap::new();
    let mut variables = function.code.variables();
    variables.retain(|v| {
        let name = v.id.split('#').next().unwrap_or(&v.id).to_owned();
        *seen.entry(name).or_insert_with(|| function.code.recording(&v.id, "", &wgsl_function::takes_particle).is_ok())
    });
    ParticleCode { code: Some(function.code.source.clone()), inputs: inputs.collect(), variables, error: None }
}

/// As [`compile_particles`], but every particle a dot of one size, coloured
/// by what a variable is for it: `seen` is `start/` or `update/`, the
/// variable's [`id`](Variable::id), then perhaps which time it's reached in
/// a frame, from 0 (`update/embers_update:push#0@1`). A number is grey, a
/// vector red, green and blue, black to white over [`SEEN_RANGE`]
/// (0 to 1); [`NOT_REACHED`] where the code doesn't get there. They go the
/// way they went.
pub fn see_particles(
    particles: &ParticlesOutput,
    parameters: &[Parameter],
    source: &dyn FunctionSource,
    seen: &str,
) -> Result<CompiledParticles, String> {
    let (role, variable) = seen.split_once('/').ok_or_else(|| format!("`{seen}` names no function"))?;
    let (id, time) = match variable.split_once('@') {
        Some((id, time)) => (id, time.parse().map_err(|_| format!("`{time}` isn't a count"))?),
        None => (variable, 0),
    };
    let path = match role {
        "start" => &particles.start,
        "update" => &particles.update,
        _ => return Err(format!("`{role}` isn't one of an effect's functions")),
    };
    compile(particles, parameters, source, Some(&Seen { start: role == "start", path, id, time })).map_err(|e| list(&e))
}

/// The variable seen.
struct Seen<'a> {
    /// In `start` (else `update`), the function at `path`.
    start: bool,
    path: &'a str,
    id: &'a str,
    time: u32,
}

/// Inputs the engine gives, all f32.
const GIVEN: [&str; 2] = ["dt", "time"];

/// The compute shader of `particles`, its functions read from `source`;
/// `parameters`: its generator's. Every problem found is returned.
pub fn compile_particles(
    particles: &ParticlesOutput,
    parameters: &[Parameter],
    source: &dyn FunctionSource,
) -> Result<CompiledParticles, Vec<GraphError>> {
    compile(particles, parameters, source, None)
}

fn compile(
    particles: &ParticlesOutput,
    parameters: &[Parameter],
    source: &dyn FunctionSource,
    seen: Option<&Seen>,
) -> Result<CompiledParticles, Vec<GraphError>> {
    let mut errors = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    // By name: its type and default, and who takes it.
    let mut inputs: BTreeMap<String, (Type, Constant, String)> = BTreeMap::new();
    // By name: its type, and its keys.
    let mut tracks: BTreeMap<String, (Type, Vec<Key>, String)> = BTreeMap::new();
    let mut calls = Vec::new();
    for (role, path) in [("start", &particles.start), ("update", &particles.update)] {
        let function = match function(path, source) {
            Ok(function) => function,
            Err(message) => {
                errors.push(GraphError::file(format!("`{role}`: `{path}`: {message}")));
                continue;
            }
        };
        let recorded = seen.filter(|seen| seen.path == path.as_str());
        let text = match recorded {
            None => function.text.clone(),
            Some(seen) => match function.code.recording(seen.id, "", &wgsl_function::takes_particle) {
                Ok(text) => text,
                Err(message) => return Err(vec![GraphError::file(message)]),
            },
        };
        if !texts.contains(&text) {
            texts.push(text);
        }
        let mut arguments = vec!["p".to_owned()];
        for input in function.inputs {
            let input = match input {
                ParticleInput::Value(input) => input,
                ParticleInput::Track { name, ty, default } => {
                    let mut fail = |message: String| errors.push(GraphError::file(format!("`{role}`: `{path}`: track `{name}`: {message}")));
                    let given = particles.tracks.get(&name);
                    arguments.push(name.clone());
                    let Some(keys) = given.or(default.as_ref()) else {
                        fail("nothing gives it: keys in the effect's `[tracks]` (the Timeline makes them), or a default on its line (`//= 1.0`)".into());
                        continue;
                    };
                    if let Err(why) = check_track(keys, Some(ty)) {
                        fail(why);
                        continue;
                    }
                    match tracks.get(&name) {
                        Some((other_ty, other_keys, other)) if *other_ty != ty || other_keys != keys => {
                            fail(format!("it isn't the one of `{other}`: the same type, and its keys given in the effect's `[tracks]`"));
                        }
                        Some(_) => {}
                        None => _ = tracks.insert(name, (ty, keys.clone(), path.clone())),
                    }
                    continue;
                }
            };
            let name = input.name;
            let mut fail = |message: String| errors.push(GraphError::file(format!("`{role}`: `{path}`: input `{name}`: {message}")));
            if GIVEN.contains(&name.as_str()) {
                if input.ty != Type::F32 {
                    fail(format!("an f32, not a {}: the engine gives it", input.ty));
                }
                arguments.push(name);
                continue;
            }
            if input.ty == Type::Texture {
                fail("a texture: particles' functions have none".into());
                continue;
            }
            let default = match parameters.iter().find(|p| p.name == name) {
                Some(p) if p.ty != input.ty => {
                    fail(format!("a {}, and the generator's parameter is a {}", input.ty, p.ty));
                    continue;
                }
                Some(Parameter { default: ParamDefault::Value(value), .. }) => *value,
                _ => match input.default {
                    Some(InputDefault::Value(value)) => value,
                    Some(InputDefault::Stage(stage)) => {
                        fail(format!("its default `{stage}` is a material's: a particle has `p`, `dt` and `time`"));
                        continue;
                    }
                    None => {
                        fail(format!("nothing gives it: a parameter `{name}` in the generator's `[parameters]`, or a default on its line (`//= 1.0`)"));
                        continue;
                    }
                },
            };
            arguments.push(name.clone());
            match inputs.get(&name) {
                Some((ty, value, other)) if *ty != input.ty || *value != default => {
                    let what = if *ty == input.ty { "its default" } else { "its type" };
                    fail(format!("{what} isn't the one it has in `{other}`: say it once, in the generator's `[parameters]`"));
                }
                Some(_) => {}
                None => {
                    inputs.insert(name, (input.ty, default, path.clone()));
                }
            }
        }
        calls.push((role, function.name, arguments, recorded.map(|seen| seen.time)));
    }
    for parameter in parameters.iter().filter(|p| GIVEN.contains(&p.name.as_str())) {
        errors.push(GraphError::file(format!("parameter `{}`: the engine gives particles that: another name", parameter.name)));
    }
    for name in tracks.keys().filter(|name| inputs.contains_key(*name)) {
        errors.push(GraphError::file(format!("`{name}` is a track in one function and a value in the other: another name")));
    }
    if errors.is_empty()
        && let Some(unread) = particles.tracks.keys().find(|name| !tracks.contains_key(*name))
    {
        let why = match inputs.get(unread) {
            Some((ty, ..)) => {
                let track = wgsl_function::TRACK_TYPES.iter().find(|(_, t)| t == ty).map_or("TrackF32", |(name, _)| name);
                format!("the function takes a {ty}, not a track: `{unread}: {track}`")
            }
            None => "nothing reads it: a function takes it as an input (`TrackF32` to `TrackVec4`)".into(),
        };
        errors.push(GraphError::file(format!("track `{unread}`: {why}")));
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    if seen.is_some() {
        for (name, value) in SEEN_RANGE.iter().zip([0.0, 1.0]) {
            inputs.insert((*name).to_owned(), (Type::F32, Constant::F32(value), String::new()));
        }
    }

    // Each track's pieces, one after the other: where, and how many.
    let mut pieces: Vec<[f32; 4]> = Vec::new();
    let places: BTreeMap<String, String> = tracks
        .into_iter()
        .map(|(name, (ty, keys, _))| {
            let first = pieces.len() / 5;
            pieces.extend(track(&keys).pieces().into_iter().flat_map(|p| {
                let [a, b, c, d] = p.terms;
                [[p.start, 0.0, 0.0, 0.0], a, b, c, d]
            }));
            let of = wgsl_function::TRACK_TYPES.iter().find(|(_, t)| *t == ty).map_or("TrackF32", |(name, _)| name);
            (name, format!("{of}({first}u, {}u)", keys.len()))
        })
        .collect();

    let values: Vec<ParticleValue> = inputs
        .into_iter()
        .enumerate()
        .map(|(i, (name, (_, default, _)))| ParticleValue { name, field: format!("f{i}"), default })
        .collect();
    let mut wgsl = texts.join("\n");
    wgsl.push('\n');
    wgsl.push_str(HELPERS);
    wgsl.push_str("\nstruct OkamiValues {\n");
    for value in &values {
        let ty = match value.default.ty().width() {
            Some(n @ 2..) => format!("vec{n}<f32>"),
            _ => "f32".into(),
        };
        wgsl.push_str(&format!("    {}: {ty},  // {}\n", value.field, value.name));
    }
    if values.is_empty() {
        wgsl.push_str("    _none: vec4<f32>,\n"); // a struct isn't empty
    }
    wgsl.push_str("};\n");
    for (role, function, arguments, recorded) in calls {
        let arguments: Vec<String> = arguments
            .into_iter()
            .map(|name| match values.iter().find(|v| v.name == name) {
                Some(v) if v.default.ty() == Type::Bool => format!("v.{} != 0.0", v.field),
                Some(v) => format!("v.{}", v.field),
                None => places.get(&name).cloned().unwrap_or(name),
            })
            .collect();
        let begins = recorded.map_or(String::new(), |time| {
            format!("    okami_view_value = vec3<f32>(0.0);\n    okami_view_left = {time};\n")
        });
        wgsl.push_str(&format!(
            "fn okami_{role}(p: Particle, dt: f32, time: f32, v: OkamiValues) -> Particle {{\n{begins}    return {function}({});\n}}\n",
            arguments.join(", ")
        ));
    }
    wgsl.push_str(&shown(seen, &values));
    // As the renderer will compile it: in a compute stage.
    wgsl_function::check_whole(&format!("{wgsl}{STAGE}")).map_err(|message| vec![GraphError::file(message)])?;
    Ok(CompiledParticles { wgsl, values, tracks: pieces })
}

/// `okami_shown`: a particle just moved, as it's drawn. `born`: as it was
/// given to `start`.
fn shown(seen: Option<&Seen>, values: &[ParticleValue]) -> String {
    const HEAD: &str = "fn okami_shown(p: Particle, born: Particle, time: f32, v: OkamiValues) -> Particle {\n";
    let Some(seen) = seen else { return format!("{HEAD}    return p;\n}}\n") };
    // `start` was long ago: once more, as it was then.
    let again = if seen.start { "    _ = okami_start(born, 0.0, time - p.age, v);\n" } else { "" };
    let field = |name: &str| values.iter().find(|v| v.name == name).map_or("", |v| v.field.as_str());
    let ([low, high], [r, g, b]) = (SEEN_RANGE.map(field), NOT_REACHED);
    format!(
        "{HEAD}{again}    let span = v.{high} - v.{low};
    let value = (okami_view_value - v.{low}) / select(span, 1e-6, abs(span) < 1e-6);
    var q = p;
    q.color = vec4<f32>(select(vec3<f32>({r:?}, {g:?}, {b:?}), clamp(value, vec3<f32>(0.0), vec3<f32>(1.0)), okami_view_left < 0), 1.0);
    q.size = {SEEN_SIZE:?};
    return q;
}}
"
    )
}

/// Stands for the renderer's entry point, for checking.
const STAGE: &str = "
@group(0) @binding(0) var<storage, read_write> okami_checked: Particle;
@group(0) @binding(1) var<uniform> okami_values: OkamiValues;
@compute @workgroup_size(1)
fn okami_check() {
    let moved = okami_update(okami_start(okami_checked, 0.0, 0.0, okami_values), 0.0, 0.0, okami_values);
    okami_checked = okami_shown(moved, okami_checked, 0.0, okami_values);
}
";

impl CompiledParticles {
    /// The same for the same shader.
    pub fn key(&self) -> String {
        format!("{:016x}", fnv1a(self.wgsl.as_bytes()))
    }
}

/// The function at `path`, read and checked.
fn function(path: &str, source: &dyn FunctionSource) -> Result<wgsl_function::ParticleFunction, String> {
    let text = read(path, source)?;
    let name = path.rsplit(['/', ':']).next().unwrap_or(path);
    wgsl_function::parse_particle(name, &text).map_err(|e| list(&e))
}

/// The text of the WGSL function at `path`.
fn read(path: &str, source: &dyn FunctionSource) -> Result<String, String> {
    if let Some(engine) = path.strip_prefix(ENGINE) {
        let found = ENGINE_PARTICLE_FUNCTIONS.iter().find(|(p, _)| *p == engine);
        return found.map(|(_, text)| (*text).to_owned()).ok_or_else(|| {
            let all: Vec<String> = ENGINE_PARTICLE_FUNCTIONS.iter().map(|(p, _)| format!("`{ENGINE}{p}`")).collect();
            format!("the engine has no such function for particles (it has {})", all.join(", "))
        });
    }
    if path.contains(':') || path.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err("not a path in the content folder".into());
    }
    let text = source.read(path)?;
    let what = match text.kind {
        FunctionKind::Wgsl => return Ok(text.text),
        FunctionKind::Graph => "a graph",
        FunctionKind::Rust => "in Rust",
    };
    Err(format!("{what}: particles are moved by functions in WGSL (a `.wgsl` file)"))
}

fn list(errors: &[GraphError]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn functions(files: &[(&str, &str)]) -> BTreeMap<String, String> {
        files.iter().map(|(path, text)| (format!("{path}.wgsl"), (*text).to_owned())).collect()
    }

    fn parameter(name: &str, value: Constant) -> Parameter {
        Parameter { name: name.into(), ty: value.ty(), default: ParamDefault::Value(value), range: None, per: Default::default(), smooth: true, filter: Default::default() }
    }

    #[test]
    fn the_engines_functions_need_nothing_said() {
        let made = compile_particles(&ParticlesOutput::default(), &[], &functions(&[])).unwrap();
        let names: Vec<&str> = made.values.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["color", "drag", "end_color", "gravity", "radius", "size", "speed", "spread", "turbulence", "turbulence_scale"]);
        // A parameter of the generator's is the default instead.
        let made = compile_particles(&ParticlesOutput::default(), &[parameter("drag", Constant::F32(0.5))], &functions(&[])).unwrap();
        assert_eq!(made.values[1].default, Constant::F32(0.5));
    }

    #[test]
    fn a_projects_function_takes_what_it_names() {
        let files = functions(&[(
            "fx/rise",
            "const FAST: f32 = 2.0;\nfn rise(p: Particle, dt: f32, lift: f32, on: bool, //= true\n) -> Particle {\n    var q = p;\n    if on { q.velocity.y += (lift + okami_random(p.seed, 8u)) * FAST * dt; }\n    return q;\n}\n",
        )]);
        let output = ParticlesOutput { update: "fx/rise".into(), ..Default::default() };
        let made = compile_particles(&output, &[parameter("lift", Constant::F32(3.0))], &files).unwrap();
        let of = |name: &str| made.values.iter().find(|v| v.name == name).map(|v| v.default);
        assert_eq!((of("lift"), of("on"), of("gravity")), (Some(Constant::F32(3.0)), Some(Constant::Bool(true)), None));
        assert!(made.wgsl.contains("!= 0.0") && !made.wgsl.contains("const FAST:"), "{}", made.wgsl);
    }

    #[test]
    fn functions_take_tracks() {
        let files = functions(&[(
            "fx/f",
            "fn f(p: Particle, size: TrackF32, tint: TrackVec3, //= [1.0, 0.5, 0.0]\n) -> Particle {\n    var q = p;\n    q.size = okami_track_f32(size, okami_life(p));\n    q.color = vec4<f32>(okami_track_vec3(tint, 0.5), 1.0);\n    return q;\n}\n",
        )]);
        let read = |tracks: &str| {
            let mut output = ParticlesOutput { update: "fx/f".into(), ..Default::default() };
            output.read("tracks", &toml::Value::Table(tracks.parse().unwrap())).map(|()| output)
        };
        let output = read("size = [{ time = 0, value = 0 }, { time = 0.5, value = 2, interpolation = \"linear\" }, { time = 1, value = 1 }]").unwrap();
        let made = compile_particles(&output, &[], &files).unwrap();
        // `size`, then `tint`, always the same.
        assert!(made.wgsl.contains("TrackF32(0u, 3u), TrackVec3(3u, 1u)"), "{}", made.wgsl);
        assert_eq!(made.tracks.len(), 4 * 5);
        assert_eq!((made.tracks[5][0], made.tracks[6][0], made.tracks[7][0]), (0.5, 2.0, -2.0));
        assert_eq!(made.tracks[16], [1.0, 0.5, 0.0, 0.0]);
        // Moving a key is only other numbers: the same shader.
        let moved = read("size = [{ time = 0, value = 0 }, { time = 0.6, value = 2 }, { time = 1, value = 1 }]").unwrap();
        assert_eq!(compile_particles(&moved, &[], &files).unwrap().wgsl, made.wgsl);
        // What the Timeline offers.
        let offered = particle_tracks(&output, &files);
        assert_eq!(offered.iter().map(|t| (t.name.as_str(), t.ty, t.default.len())).collect::<Vec<_>>(), [("size", Type::F32, 2), ("tint", Type::Vec3, 1)]);

        let says = |tracks: &str, what: &str| {
            let error = read(tracks).and_then(|output| compile_particles(&output, &[], &files).map(|_| String::new()).map_err(|e| list(&e))).unwrap_err();
            assert!(error.contains(what), "{error}\n(not: {what})");
        };
        says("", "nothing gives it");
        says("size = [{ time = 0, value = [1, 2] }]", "a f32 has 1");
        says("size = [{ time = 0, value = 1 }, { time = 1.5, value = 1 }]", "from 0 to 1");
        says("size = [{ time = 0, value = true }]", "numbers");
        says("size = []", "no keys");
        says("size = [{ time = 0, value = 1 }]\nspin = [{ time = 0, value = 1 }]", "nothing reads it");
        says("size = [{ time = 0, value = 1 }]\nradius = [{ time = 0, value = 1 }]", "`radius: TrackF32`");
    }

    /// Every place offered can be seen, in both functions, and nothing else changes: the same settings and tracks.
    #[test]
    fn a_variable_is_seen() {
        let output = ParticlesOutput { update: "engine:particles/over_life".into(), ..Default::default() };
        let source = functions(&[]);
        let made = compile_particles(&output, &[], &source).unwrap();
        assert!(made.wgsl.contains("return p;") && !made.wgsl.contains("okami_view"));
        for (role, path) in [("start", &output.start), ("update", &output.update)] {
            let read = particle_function(path, &source);
            let code = read.code.unwrap();
            assert!(!read.variables.is_empty() && read.error.is_none());
            for v in &read.variables {
                let seen = see_particles(&output, &[], &source, &format!("{role}/{}", v.id)).unwrap_or_else(|e| panic!("{}: {e}", v.id));
                assert_eq!((seen.values.len(), &seen.tracks), (made.values.len() + 2, &made.tracks));
            }
            let named: Vec<&str> = read.variables.iter().map(|v| &code[v.start..v.end]).collect();
            // Not the particle itself, nor a track: its fields are.
            assert!(named.contains(&"position") && named.contains(&"seed") == (role == "start"), "{named:?}");
            assert!(!named.contains(&"q") && !named.contains(&"size") || role == "update", "{named:?}");
        }
        let read = particle_function(&output.update, &source);
        assert!(!read.variables.iter().any(|v| v.id.starts_with("over_life:size#") || v.id.starts_with("over_life:q#")));
        assert!(read.inputs.contains(&("size".into(), "TrackF32".into())));
        for (seen, what) in [("update/over_life:gone#0", "any more"), ("dot", "no function"), ("draw/x:y#0", "isn't one of")] {
            assert!(see_particles(&output, &[], &source, seen).unwrap_err().contains(what));
        }
        assert!(particle_function("fx/no", &source).error.is_some());
    }

    /// The engine's, with nothing said.
    #[test]
    fn over_life_has_tracks_of_its_own() {
        let output = ParticlesOutput { update: "engine:particles/over_life".into(), ..Default::default() };
        let made = compile_particles(&output, &[], &functions(&[])).unwrap();
        assert_eq!(made.tracks.len(), 4 * 5);
    }

    #[test]
    fn what_is_wrong_is_said() {
        let error = |text: &str, parameters: &[Parameter]| {
            let output = ParticlesOutput { update: "fx/f".into(), ..Default::default() };
            list(&compile_particles(&output, parameters, &functions(&[("fx/f", text)])).unwrap_err())
        };
        let says = |text: &str, parameters: &[Parameter], what: &str| {
            let error = error(text, parameters);
            assert!(error.contains(what), "{error}\n(not: {what})");
        };
        says("fn f(p: Particle, lift: f32) -> Particle { return p; }", &[], "nothing gives it");
        says("fn f(p: Particle, lift: f32) -> Particle { return p; }", &[parameter("lift", Constant::Bool(true))], "parameter is a bool");
        says("fn f(p: Particle, speed: f32, //= 1.0\n) -> Particle { return p; }", &[], "its type isn't");
        says("fn f(p: Particle, dt: bool) -> Particle { return p; }", &[], "an f32");
        says("fn f(p: Particle) -> f32 { return 1.0; }", &[], "gives a `Particle`");
        says("fn f(dt: f32) -> Particle { return Particle(); }", &[], "takes a `Particle`");
        says("fn f(p: Particle) -> Particle {\n    return q;\n}", &[], "line 2");
        says("fn g(p: Particle) -> Particle { return p; }", &[], "no `fn f`");
        says("fn f(p: Particle) -> Particle { var q = p; q.size = dpdx(p.size); return q; }", &[], "");
        says("fn f(p: Particle, time: f32) -> Particle { return p; }", &[parameter("time", Constant::F32(0.0))], "another name");
        let missing = compile_particles(&ParticlesOutput { start: "engine:particles/no".into(), ..Default::default() }, &[], &functions(&[]));
        assert!(list(&missing.unwrap_err()).contains("engine:particles/start"));
    }
}
