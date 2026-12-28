//! Particles (docs/design/particles.md): each a `ParticleEmitter`, its
//! particles moved by the GPU and drawn with a `sprite` material.
//!
//! * a **fountain**: thrown up, pulled down by gravity;
//! * **embers** over a fire: slow, carried about by swirling air
//!   (`turbulence`);
//! * **smoke**: big, blended, growing as it fades, slowed by `drag`;
//! * a **comet**: a moving emitter, its trail left behind;
//! * a **burst** now and then: an emitter with a `burst` and no `rate`,
//!   removed once its particles are gone.
//!
//! Run with:   cargo run -p okami-visual --example particles

mod common;

use common::{Example, Setup, Sim, hue, soft_dot_pixels};
use okami_ecs::Entity;
use okami_visual::{
    BlendMode, Camera, ParticleEmitter, Passes, Transform,
    glam::{Vec3, Vec4},
    okami_asset::{Material, Resource},
};

fn main() {
    common::run::<ParticlesExample>();
}

/// Seconds between bursts, and how long one's emitter stays.
const BURST_EVERY: f64 = 1.5;
const BURST_LIFE: f64 = 1.4;

struct ParticlesExample {
    glow: Resource<Material>,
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
        let (w, h, pixels) = soft_dot_pixels(64);
        let dot = setup.texture("soft dot", w, h, pixels);
        let [glow, puff] = [("glow", BlendMode::Additive), ("puff", BlendMode::Alpha)].map(|(name, blend)| {
            let dot = dot.clone();
            setup.graph_material(name, "sprite", move |m| m.with_blend(blend).with_texture_named("image", dot.clone()))
        });
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.02, 0.025, 0.05, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 2.0, 5.6), Vec3::new(0.0, 1.75, 0.0));

        let mut emit = |x: f32, emitter: ParticleEmitter| {
            let entity = sim.spawn();
            sim.set(entity, emitter);
            sim.set(entity, Transform::from_translation(Vec3::new(x, 0.0, 0.0)));
            entity
        };
        // The fountain.
        let _fountain = emit(-2.8, ParticleEmitter {
            rate: 400.0,
            lifetime: [1.2, 1.5],
            speed: [5.0, 6.0],
            spread: 9.0,
            gravity: Vec3::Y * -8.0,
            size: [0.14, 0.05],
            color: Vec4::new(0.25, 0.5, 1.0, 0.9),
            end_color: Vec4::new(0.1, 0.2, 0.8, 0.3),
            ..ParticleEmitter::new(glow.clone())
        });
        // The embers.
        emit(0.0, ParticleEmitter {
            rate: 90.0,
            lifetime: [1.5, 3.0],
            speed: [0.3, 0.9],
            spread: 40.0,
            radius: 0.35,
            gravity: Vec3::Y * 0.8,
            drag: 0.8,
            turbulence: 2.5,
            turbulence_scale: 4.0,
            size: [0.09, 0.02],
            color: Vec4::new(1.0, 0.7, 0.25, 1.0),
            end_color: Vec4::new(1.0, 0.1, 0.0, 0.0),
            ..ParticleEmitter::new(glow.clone())
        });
        // The smoke.
        emit(2.8, ParticleEmitter {
            rate: 25.0,
            lifetime: [2.0, 3.0],
            speed: [1.2, 1.8],
            spread: 12.0,
            radius: 0.1,
            drag: 0.4,
            turbulence: 0.3,
            size: [0.3, 1.6],
            color: Vec4::new(0.6, 0.6, 0.65, 0.5),
            end_color: Vec4::new(0.3, 0.3, 0.35, 0.0),
            ..ParticleEmitter::new(puff)
        });
        let comet = emit(0.0, ParticleEmitter {
            rate: 250.0,
            lifetime: [0.4, 0.9],
            speed: [0.0, 0.25],
            spread: 180.0,
            size: [0.16, 0.0],
            color: Vec4::new(0.6, 1.0, 0.7, 1.0),
            end_color: Vec4::new(0.1, 0.5, 0.9, 0.0),
            ..ParticleEmitter::new(glow.clone())
        });
        sim.set(comet, comet_at(0.0));
        Self {
            #[cfg(test)]
            fountain: _fountain,
            glow, comet, burst: None, bursts: 0 }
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
            sim.set(entity, ParticleEmitter {
                rate: 0.0,
                burst: 200,
                lifetime: [0.8, 1.3],
                speed: [1.5, 3.0],
                spread: 180.0,
                gravity: Vec3::Y * -1.5,
                drag: 1.0,
                size: [0.12, 0.03],
                color,
                end_color: color.truncate().extend(0.0),
                ..ParticleEmitter::new(self.glow.clone())
            });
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
