//! Particles with tracks (docs/design/particles.md, *Tracks*): numbers keyed
//! over a particle's life in the Timeline, that its functions sample.
//!
//! * left, the engine's `over_life`: size and colour, on a column where
//!   height is age;
//! * right, a function of the example's own: the way they go, smooth, and a
//!   size that jumps.
//!
//! The effects' keys and WGSL reload when saved.
//!
//! Run with:   cargo run -p okami-visual --example particle_tracks

mod common;

use common::{Example, Setup, Sim};
use okami_visual::{
    Camera, ParticleEmitter, Passes, Transform,
    glam::{Vec3, Vec4},
};

fn main() {
    common::run::<ParticleTracks>();
}

struct ParticleTracks;

impl Example for ParticleTracks {
    const TITLE: &'static str = "particle tracks";
    const GOLDEN_TIME: f64 = 3.0;
    const GOLDEN_DRAWS_ALL: bool = true;
    const PASSES: Passes = Passes { particles: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let effects = [(-1.3, "pulse"), (1.0, "path")].map(|(x, name)| (x, setup.particles(name)));
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.02, 0.025, 0.05, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 1.5, 5.0), Vec3::new(0.0, 1.5, 0.0));
        for (x, effect) in effects {
            let entity = sim.spawn();
            sim.set(entity, ParticleEmitter::new(effect));
            sim.set(entity, Transform::from_translation(Vec3::new(x, 0.0, 0.0)));
        }
        Self
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/particle_tracks.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::ParticleTracks>();
    }
}
