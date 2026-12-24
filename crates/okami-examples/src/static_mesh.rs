//! A ring of textured cubes around a breathing sphere
//! (`projects/static_mesh`). The scene file places the cubes and the
//! sphere, and animates them with tracks (the ring turning, each cube
//! bobbing and tumbling, the camera circling: docs/design/timeline.md);
//! [`Glow`] sets the sphere's material parameters, which tracks can't key.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, Store};
use okami_engine::ModuleError;
use okami_sim::{Game, SIM_STEP, SimStep};
use okami_visual::{
    MaterialValues, Param,
    okami_asset::{Material, Resource},
    glam::Vec3,
};

/// The game: [`Glow`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    let blob = crate::load::<Material>(game, "scenes/main.scene.toml#blob.material")?;
    game.add("glow", move || Glow::new(blob.clone()));
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: from the
/// scene's time ([`SceneClock`](okami_sim::SceneClock)), so every run looks
/// the same at the same moment (the golden-image test relies on it), the
/// sphere material's glow colour and wobble: named material parameters
/// (where MIDI CCs will plug in later).
#[derive(Ports)]
pub struct Glow {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub values: In<Query<(MaterialValues,)>>,
    #[output]
    pub set_values: Out<Store<MaterialValues>>,
    blob: Resource<Material>,
    /// Parameters of blob.material (scenes/main.scene.toml).
    glow_color: Param<Vec3>,
    wobble: Param<f32>,
}

impl Glow {
    pub fn new(blob: Resource<Material>) -> Self {
        Self {
            step: In::default(),
            values: In::default(),
            set_values: Out::default(),
            blob,
            glow_color: Param::new("glow_color"),
            wobble: Param::new("wobble"),
        }
    }
}

#[okami_block::block]
impl Block for Glow {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;
        let mut set = io.write(self.set_values);
        for (entity, (values,)) in io.read(self.values).view().iter() {
            let mut values = values.clone();
            values.set(&self.blob, self.glow_color, crate::hue(t * 0.05).truncate());
            values.set(&self.blob, self.wobble, 0.08 + 0.06 * (t * 0.5).sin());
            set.set(entity, values);
        }
    }
}
