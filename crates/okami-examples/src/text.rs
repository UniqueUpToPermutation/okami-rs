//! MSDF text under a violet sky (`projects/text`): a title, a subtitle
//! and a ring of note names. The scene file holds the texts (the note
//! names each with an [`Orbit`]: its place) and turns the ring and sways
//! the camera with tracks (docs/design/timeline.md); [`Ring`] lights each
//! note as a playhead passes (a per-instance material value, which tracks
//! can't key).

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, Store};
use okami_engine::ModuleError;
use okami_sim::{Game, SIM_STEP, SimStep};
use okami_visual::{InstanceValues, Param};

use crate::Orbit;

/// The game: [`Ring`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Orbit>("Orbit", "sync")?;
    game.add("ring", Ring::default);
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: it moves
/// things, by writing their components, from the scene's time
/// ([`SceneClock`](okami_sim::SceneClock)), so every run looks the same at
/// the same moment (the golden-image test relies on it).
///
/// Each step, at the scene's time: the note names' glow (`energy`, a
/// per-instance parameter of the text materials).
#[derive(Ports)]
pub struct Ring {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub notes: In<Query<(Orbit,)>>,
    #[output]
    pub set_values: Out<Store<InstanceValues>>,
    energy: Param<f32>,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            step: In::default(),
            notes: In::default(),
            set_values: Out::default(),
            energy: Param::new("energy"),
        }
    }
}

#[okami_block::block]
impl Block for Ring {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;
        let mut values = io.write(self.set_values);
        for (entity, (orbit,)) in io.read(self.notes).view().iter() {
            let k = orbit.index as f32;
            // A playhead sweeping the ring: each note glows as it passes.
            let playhead = (t * 2.0 - k * 0.5).cos().max(0.0).powi(6);
            values.set(entity, InstanceValues::new().with(self.energy, playhead));
        }
    }
}
