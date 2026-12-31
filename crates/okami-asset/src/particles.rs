//! [`ParticleSystem`]: how particles are born, move and look: a
//! generator's `particles` output, loaded by
//! [`ParticlesImporter`](crate::import::ParticlesImporter).

use okami_block::Tag;

use crate::{Asset, AssetKey, LoadRequest, Loaded, Material, ParamValue, Release, Resource};

/// An effect (sparks, smoke): what an emitter in a scene gives off. Its
/// compute shader goes to the renderer ([`ParticleSystemData`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleSystem {
    /// Of kind `sprite`.
    pub material: Resource<Material>,
    /// How many are born a second, unless the emitter says.
    pub rate: f32,
    /// How many are born at once when the emitter appears.
    pub burst: u32,
    /// How long one lives, in seconds: between the two.
    pub lifetime: [f32; 2],
    /// What an emitter may set: a name, its field in the shader's
    /// `struct OkamiValues`, its default.
    pub values: Vec<(String, String, ParamValue)>,
    /// Its functions' tracks, as the shader reads them (`okami_tracks`).
    pub tracks: Vec<[f32; 4]>,
}

impl ParticleSystem {
    /// What the backends need: the same, by key, and the shader.
    pub fn data(&self, source: String) -> ParticleSystemData {
        ParticleSystemData {
            source,
            material: self.material.key(),
            rate: self.rate,
            burst: self.burst,
            lifetime: self.lifetime,
            values: self.values.clone(),
            tracks: self.tracks.clone(),
        }
    }
}

/// A [`ParticleSystem`] as backends see it, mailed once in [`Loaded`].
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleSystemData {
    /// WGSL: `struct Particle`, `struct OkamiValues`, `okami_start` and
    /// `okami_update`; the renderer adds its bindings and entry point.
    pub source: String,
    pub material: AssetKey,
    pub rate: f32,
    pub burst: u32,
    pub lifetime: [f32; 2],
    pub values: Vec<(String, String, ParamValue)>,
    /// Its functions' tracks, as the shader reads them (`okami_tracks`).
    pub tracks: Vec<[f32; 4]>,
}

impl Asset for ParticleSystem {
    type Data = ParticleSystemData;
    const KIND: &'static str = "particles";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::particles::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::particles::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::particles::release");
}
