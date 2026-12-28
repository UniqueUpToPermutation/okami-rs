//! Particles: sparks, embers, smoke, dust (docs/design/particles.md).
//!
//! The scene has only the emitter ([`ParticleEmitter`], a component). Its
//! particles live on the GPU: [`ParticlePrep`] says how many are born each
//! frame, a compute shader (`step.wgsl`) moves them all and writes each as
//! a sprite's instance, so any `sprite` material draws them. They're only
//! a picture: nothing in the game knows them, they meet nothing, and they
//! aren't sent to other players (the emitter is).

mod prep;
mod renderer;

use glam::{Vec3, Vec4};
use okami_asset::{Material, Resource};
use okami_ecs::Component;

pub use prep::{MAX_PARTICLES, PARTICLE_DRAWS, ParticlePrep};
pub use renderer::{PARTICLE_COLOR, PARTICLE_ID, ParticleColorPass, ParticleIdPass, ParticleRenderer};

/// Gives off particles from its entity's place: a stream (`rate`), a
/// `burst` when it appears, or both. They're drawn facing the camera, and
/// once born go their own way in the world, wherever the emitter goes;
/// they go with it when it's removed.
///
/// In a scene file: `[entity.ParticleEmitter]` with `material` (of domain
/// `sprite`); the rest as [`new`](Self::new) sets them unless given.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, from = "EmitterFile")]
pub struct ParticleEmitter {
    /// Its shader must be of kind `sprite`. Additive and cut-out ones look
    /// right in any order; blended ones are drawn oldest first.
    pub material: Resource<Material>,
    /// How many are born a second.
    pub rate: f32,
    /// How many are born at once when the emitter appears.
    pub burst: u32,
    /// How long one lives, in seconds: between the two.
    pub lifetime: [f32; 2],
    /// How fast one leaves, in units a second: between the two.
    pub speed: [f32; 2],
    /// How far from the entity's up (+Y) one may leave, in degrees: 0
    /// straight up, 180 every way.
    pub spread: f32,
    /// They're born anywhere in a ball this big round the entity.
    pub radius: f32,
    /// What pulls them, in the world, in units a second squared.
    pub gravity: Vec3,
    /// How fast they lose their speed: 0 never, 1 about two thirds of it a second.
    pub drag: f32,
    /// How hard swirling air pushes them (neighbours together: embers, magic).
    pub turbulence: f32,
    /// How small the swirls are: 1, a few units across; 2, half that.
    pub turbulence_scale: f32,
    /// How big one is at birth and at death (times the entity's scale).
    pub size: [f32; 2],
    /// Its colour at birth, fading to `end_color` at death.
    pub color: Vec4,
    pub end_color: Vec4,
}

impl Component for ParticleEmitter {}

impl ParticleEmitter {
    pub fn new(material: Resource<Material>) -> Self {
        Self {
            material,
            rate: 20.0,
            burst: 0,
            lifetime: [1.0, 2.0],
            speed: [1.0, 2.0],
            spread: 20.0,
            radius: 0.0,
            gravity: Vec3::ZERO,
            drag: 0.0,
            turbulence: 0.0,
            turbulence_scale: 1.0,
            size: [0.2, 0.0],
            color: Vec4::ONE,
            end_color: Vec4::new(1.0, 1.0, 1.0, 0.0),
        }
    }
}

/// The defaults, as a scene file has them (for editors).
pub(crate) const DEFAULTS: &str = "rate = 20.0\nburst = 0\nlifetime = [1.0, 2.0]\nspeed = [1.0, 2.0]\nspread = 20.0\nradius = 0.0\n\
    gravity = [0.0, 0.0, 0.0]\ndrag = 0.0\nturbulence = 0.0\nturbulence_scale = 1.0\nsize = [0.2, 0.0]\n\
    color = [1.0, 1.0, 1.0, 1.0]\nend_color = [1.0, 1.0, 1.0, 0.0]";

/// [`ParticleEmitter`] as a scene file has it: unset fields as `new` sets them.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct EmitterFile {
    material: Resource<Material>,
    rate: Option<f32>,
    burst: Option<u32>,
    lifetime: Option<[f32; 2]>,
    speed: Option<[f32; 2]>,
    spread: Option<f32>,
    radius: Option<f32>,
    gravity: Option<Vec3>,
    drag: Option<f32>,
    turbulence: Option<f32>,
    turbulence_scale: Option<f32>,
    size: Option<[f32; 2]>,
    color: Option<Vec4>,
    end_color: Option<Vec4>,
}

impl From<EmitterFile> for ParticleEmitter {
    fn from(file: EmitterFile) -> Self {
        let new = Self::new(file.material);
        Self {
            rate: file.rate.unwrap_or(new.rate),
            burst: file.burst.unwrap_or(new.burst),
            lifetime: file.lifetime.unwrap_or(new.lifetime),
            speed: file.speed.unwrap_or(new.speed),
            spread: file.spread.unwrap_or(new.spread),
            radius: file.radius.unwrap_or(new.radius),
            gravity: file.gravity.unwrap_or(new.gravity),
            drag: file.drag.unwrap_or(new.drag),
            turbulence: file.turbulence.unwrap_or(new.turbulence),
            turbulence_scale: file.turbulence_scale.unwrap_or(new.turbulence_scale),
            size: file.size.unwrap_or(new.size),
            color: file.color.unwrap_or(new.color),
            end_color: file.end_color.unwrap_or(new.end_color),
            material: new.material,
        }
    }
}
