//! Particles: sparks, embers, smoke, dust (docs/design/particles.md).
//!
//! How they're born, move and look is an asset, a
//! [`ParticleSystem`](okami_asset::ParticleSystem) (a generator's
//! `particles` output: `effects/embers.particles.toml`): two functions in
//! WGSL and a `sprite` material. The scene has only emitters
//! ([`ParticleEmitter`], a component) giving them off. The particles live on
//! the GPU: [`ParticlePrep`] says how many are born each frame, and the
//! effect's compute shader (its functions and `step.wgsl`:
//! [`ParticleBackend`]) moves them all and writes each as a sprite's
//! instance. They're only a picture: nothing in the game knows them, they
//! meet nothing, and they aren't sent to other players (the emitter is).

mod backend;
mod prep;
mod renderer;

use okami_asset::{ParticleSystem, Resource};
use okami_ecs::Component;

use crate::InstanceValues;

pub use backend::ParticleBackend;
pub(crate) use backend::particle_backend;
pub use prep::{MAX_PARTICLES, PARTICLE_DRAWS, ParticlePrep};
pub use renderer::{PARTICLE_COLOR, PARTICLE_ID, ParticleColorPass, ParticleIdPass, ParticleRenderer, PARTICLE_TRANSPARENT, ParticleTransparent};

/// Gives off particles from its entity's place, drawn facing the camera.
/// Once born they go their own way in the world, wherever the emitter goes;
/// they go with it when it's removed.
///
/// ```toml
/// [entity.ParticleEmitter]
/// particles = "effects/embers.particles.toml"
/// rate = 40.0             # instead of the effect's
/// values = { lift = 1.5 } # instead of its settings' own
/// ```
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ParticleEmitter {
    /// What it gives off.
    pub particles: Resource<ParticleSystem>,
    /// How many are born a second, if not as many as the effect says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<f32>,
    /// The effect's settings that are this emitter's own, by name: its
    /// functions' inputs, and its material's parameters. (Ones it doesn't
    /// have, or of another type, change nothing.)
    #[serde(default, skip_serializing_if = "InstanceValues::is_empty")]
    pub values: InstanceValues,
}

impl Component for ParticleEmitter {}

impl ParticleEmitter {
    pub fn new(particles: Resource<ParticleSystem>) -> Self {
        Self { particles, rate: None, values: InstanceValues::new() }
    }
}
