//! Particle systems (docs/design/particles.md): a generator's `particles`
//! output, compiled ([`graph::compile_particles`]) into
//! `@particles/<key>.toml`, which this loads as a [`ParticleSystem`]. They
//! have no source files of their own: a generator file makes them.
//!
//! ```toml
//! material = "#embers.material"   # a `#` name: of the generator file that made it
//! rate = 90.0
//! burst = 0
//! lifetime = [1.5, 3.0]
//! source = "..."                  # WGSL: the renderer adds its entry point
//!
//! [[value]]                       # a setting: by name, its field of `struct OkamiValues`
//! name = "lift"
//! field = "f0"
//! default = 0.8
//! ```
//!
//! and `tracks = [[...], ...]`: its functions' tracks, as the shader reads them.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{
    CompileContext, ContentError, Importer, LoadContext,
    material::{ContextFunctions, param, toml_value},
};
use crate::{
    Material, ParticleSystem, ParticleSystemData, Resource,
    graph::{self, Parameter, ParticlesOutput, Type},
};

/// The registry's folder of built particle systems: `@particles/<key>.toml`.
pub const PARTICLES: &str = "@particles";

/// The compiled file: see the [module docs](self).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParticlesFile {
    material: String,
    rate: f32,
    burst: u32,
    lifetime: [f32; 2],
    source: String,
    #[serde(default)]
    tracks: Vec<[f32; 4]>,
    #[serde(default, rename = "value")]
    values: Vec<ValueEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ValueEntry {
    name: String,
    field: String,
    default: toml::Value,
}

/// Particle systems: see the [module docs](self).
pub struct ParticlesImporter;

/// Nothing to set: the generator says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParticlesParams {}

impl Importer for ParticlesImporter {
    type Params = ParticlesParams;
    type Asset = ParticleSystem;

    const KIND: &'static str = "particles";
    const CONFIG: &'static str = "particles.toml";
    /// None: they're generators' outputs.
    const EXTENSIONS: &'static [&'static str] = &[];
    const OUTPUT: &'static str = "particles";
    const VERSION: u32 = 2; // 2: tracks
    const READS: &'static [&'static str] = &["wgsl"];

    fn compile(_source: &[u8], _params: &ParticlesParams) -> Result<Vec<u8>, ContentError> {
        Err(ContentError::Invalid(
            "particles are a generator's output (`op = \"particles\"`, in a `.particles.toml`)".into(),
        ))
    }

    fn load(compiled: &[u8], cx: &LoadContext) -> Result<(ParticleSystem, ParticleSystemData), ContentError> {
        let file = ParticlesFile::read(compiled)?;
        let material = cx.load::<Material>(&file.material)?;
        file.system(material)
    }
}

impl ParticlesImporter {
    /// What `compiled` is, drawn with `material` in place of the one it
    /// names (a preview's, compiled again as it's edited).
    pub fn load_drawn_with(compiled: &[u8], material: Resource<Material>) -> Result<(ParticleSystem, ParticleSystemData), ContentError> {
        ParticlesFile::read(compiled)?.system(material)
    }

    /// `compiled` with its particles coloured by a variable of its functions
    /// ([`graph::see_particles`]), read from `functions`: a preview's.
    pub fn seeing(
        compiled: &[u8],
        particles: &ParticlesOutput,
        parameters: &[Parameter],
        functions: &dyn graph::FunctionSource,
        seen: &str,
    ) -> Result<Vec<u8>, ContentError> {
        let made = graph::see_particles(particles, parameters, functions, seen).map_err(ContentError::Invalid)?;
        let file = ParticlesFile { source: made.wgsl, tracks: made.tracks, values: entries(made.values), ..ParticlesFile::read(compiled)? };
        toml::to_string(&file).map(String::into_bytes).map_err(|err| ContentError::Invalid(err.to_string()))
    }
}

impl ParticlesFile {
    fn read(compiled: &[u8]) -> Result<Self, ContentError> {
        let text = std::str::from_utf8(compiled).map_err(|_| ContentError::Invalid("not UTF-8".into()))?;
        toml::from_str(text).map_err(|err| ContentError::Invalid(format!("not a particle system (rebuild the content): {err}")))
    }

    fn system(self, material: Resource<Material>) -> Result<(ParticleSystem, ParticleSystemData), ContentError> {
        let file = self;
        let mut values = Vec::new();
        for value in file.values {
            let default = param(&value.name, &value.default)?;
            values.push((value.name, value.field, default));
        }
        let system = ParticleSystem { material, rate: file.rate, burst: file.burst, lifetime: file.lifetime, values, tracks: file.tracks };
        let data = system.data(file.source);
        Ok((system, data))
    }
}

fn entries(values: Vec<graph::ParticleValue>) -> Vec<ValueEntry> {
    values.into_iter().map(|v| ValueEntry { default: toml_value(&v.default), name: v.name, field: v.field }).collect()
}

/// A `particles` output compiled and shared: its path. `parameters`: its
/// generator's; `elsewhere`: the names its generator's other outputs read
/// (a parameter nothing reads is most likely misspelt).
pub(crate) fn share_particles(
    particles: &ParticlesOutput,
    parameters: &[Parameter],
    elsewhere: &BTreeSet<String>,
    cx: &CompileContext,
) -> Result<String, ContentError> {
    let bad = |message: String| ContentError::Invalid(message);
    let compiled = graph::compile_particles(particles, parameters, &ContextFunctions(cx))
        .map_err(|errors| bad(errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")))?;
    let taken = |p: &&Parameter| compiled.values.iter().any(|v| v.name == p.name) || elsewhere.contains(&p.name);
    if let Some(unread) = parameters.iter().find(|p| p.ty != Type::Texture && !taken(p)) {
        let names: Vec<String> = compiled.values.iter().map(|v| format!("`{}`", v.name)).collect();
        return Err(bad(format!("parameter `{}`: nothing reads it (`start` and `update` take {})", unread.name, names.join(", "))));
    }
    let file = ParticlesFile {
        material: particles.material.clone().ok_or_else(|| bad("no `material`".into()))?,
        rate: particles.rate,
        burst: particles.burst,
        lifetime: particles.lifetime,
        source: compiled.wgsl,
        tracks: compiled.tracks,
        values: entries(compiled.values),
    };
    let text = toml::to_string(&file).map_err(|err| bad(err.to_string()))?;
    let path = format!("{PARTICLES}/{:016x}.toml", graph::fnv1a(text.as_bytes()));
    cx.share(&path, text.into_bytes())?;
    Ok(path)
}
