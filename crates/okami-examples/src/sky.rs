//! A procedural sky, its sun circling, over a ring of cubes
//! (`projects/sky`). The scene file holds the sky, the camera and the
//! cubes, and animates them with tracks (the camera circling, the cubes
//! turning: docs/design/timeline.md); [`Sun`] moves the sun, a sky material
//! parameter, which tracks can't key.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, Store};
use okami_engine::ModuleError;
use okami_sim::{Game, SIM_STEP, SimStep};
use okami_visual::{
    MaterialValues, Param,
    okami_asset::{Material, Resource},
    glam::Vec3,
};

/// The game: [`Sun`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    let sky = crate::load::<Material>(game, "scenes/main.scene.toml#sky.material")?;
    game.add("sun", move || Sun::new(sky.clone()));
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: from the
/// scene's time ([`SceneClock`](okami_sim::SceneClock)), so every run looks
/// the same at the same moment (the golden-image test relies on it), the
/// sun's direction (a sky material parameter), circling low over the
/// horizon.
#[derive(Ports)]
pub struct Sun {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub values: In<Query<(MaterialValues,)>>,
    #[output]
    pub set_values: Out<Store<MaterialValues>>,
    sky: Resource<Material>,
    sun_dir: Param<Vec3>,
}

impl Sun {
    pub fn new(sky: Resource<Material>) -> Self {
        Self { step: In::default(), values: In::default(), set_values: Out::default(), sky, sun_dir: Param::new("sun_dir") }
    }
}

#[okami_block::block]
impl Block for Sun {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;
        let azimuth = -1.4 + t * 0.15;
        let sun = Vec3::new(azimuth.cos(), 0.25, azimuth.sin()).normalize();
        let mut set = io.write(self.set_values);
        for (entity, (values,)) in io.read(self.values).view().iter() {
            let mut values = values.clone();
            values.set(&self.sky, self.sun_dir, sun);
            set.set(entity, values);
        }
    }
}
