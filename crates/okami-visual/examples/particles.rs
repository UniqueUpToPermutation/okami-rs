//! Particles (docs/design/particles.md): each effect a generator file in
//! `examples/particles/`, given off by an entity with a `ParticleEmitter`,
//! moved by the GPU and drawn with a `sprite` material.
//!
//! * a **fountain**: thrown up, pulled down by gravity;
//! * **embers** over a fire: slow, carried about by swirling air;
//! * **smoke**: big, blended, growing as it fades;
//! * a **comet**: a moving emitter, its trail left behind;
//! * a **burst** now and then: an emitter whose effect has a `burst` and no
//!   `rate`, each given a colour of its own (`values`), removed once its
//!   particles are gone.
//!
//! The effects' settings and WGSL reload when saved.
//!
//! Run with:   cargo run -p okami-visual --example particles

mod common;

use common::{Example, Setup, Sim, hue};
use okami_ecs::Entity;
use okami_visual::{
    Camera, InstanceValues, Param, ParticleEmitter, Passes, Transform,
    glam::{Vec3, Vec4},
    okami_asset::{ParticleSystem, Resource},
};

fn main() {
    common::run::<ParticlesExample>();
}

/// Seconds between bursts, and how long one's emitter stays.
const BURST_EVERY: f64 = 1.5;
const BURST_LIFE: f64 = 1.4;

struct ParticlesExample {
    burst_effect: Resource<ParticleSystem>,
    #[cfg(test)]
    fountain: Entity,
    comet: Entity,
    burst: Option<Entity>,
    bursts: u32,
}

fn comet_at(t: f32) -> Transform {
    Transform::from_translation(Vec3::new((t * 2.0).cos() * 2.6, 3.0 + (t * 4.0).sin() * 0.3, (t * 2.0).sin() * 1.5))
}

impl Example for ParticlesExample {
    const TITLE: &'static str = "particles";
    const GOLDEN_TIME: f64 = 2.0;
    const GOLDEN_DRAWS_ALL: bool = true;
    const PASSES: Passes = Passes { particles: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let [fountain, embers, smoke, comet, burst_effect] = ["fountain", "embers", "smoke", "comet", "burst"].map(|n| setup.particles(n));
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.02, 0.025, 0.05, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 2.0, 5.6), Vec3::new(0.0, 1.75, 0.0));

        let mut emit = |x: f32, effect: Resource<ParticleSystem>| {
            let entity = sim.spawn();
            sim.set(entity, ParticleEmitter::new(effect));
            sim.set(entity, Transform::from_translation(Vec3::new(x, 0.0, 0.0)));
            entity
        };
        let _fountain = emit(-2.8, fountain);
        emit(0.0, embers);
        emit(2.8, smoke);
        let comet = emit(0.0, comet);
        sim.set(comet, comet_at(0.0));
        Self {
            #[cfg(test)]
            fountain: _fountain,
            burst_effect,
            comet,
            burst: None,
            bursts: 0,
        }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        sim.set(self.comet, comet_at(time as f32));
        let since = time - BURST_EVERY * f64::from(self.bursts);
        if since > BURST_LIFE && let Some(over) = self.burst.take() {
            sim.despawn(over);
        }
        if since >= BURST_EVERY {
            self.bursts += 1;
            let color = hue(self.bursts as f32 * 0.3 + 0.55);
            let entity = sim.spawn();
            let values = InstanceValues::new()
                .with(Param::new("color"), color)
                .with(Param::new("end_color"), color.truncate().extend(0.0));
            sim.set(entity, ParticleEmitter { values, ..ParticleEmitter::new(self.burst_effect.clone()) });
            sim.set(entity, Transform::from_translation(Vec3::new(1.2, 3.2, -0.5)));
            self.burst = Some(entity);
        }
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/particles.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use crate::{ParticlesExample, common::Headless};

    /// A click on a particle is a click on its emitter.
    #[test]
    fn a_particle_picks_its_emitter() {
        let mut headless = Headless::<ParticlesExample>::new();
        let ids = headless.ids_image();
        // Where the fountain rises, left of the middle, low.
        let (x, y) = (100..220).flat_map(|x| (200..320).map(move |y| (x, y))).find(|&(x, y)| ids.get_pixel(x, y).0 != [0, 0, 0, 255]).unwrap();
        assert_eq!(headless.pick(x, y, 0).entity, Some(headless.example().fountain));
    }

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::ParticlesExample>();
    }
}
