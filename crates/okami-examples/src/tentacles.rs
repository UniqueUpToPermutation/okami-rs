//! Skinned tentacles swaying under a dusk sky (`projects/tentacles`). The
//! scene file places them (each with an [`Orbit`]: its phase); the mesh
//! and skeleton are files too (`tube`, `chain`); a track circles the
//! camera (docs/design/timeline.md). [`Sway`] poses their joints (a
//! skeleton's pose isn't a field tracks can key).

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, Store};
use okami_engine::ModuleError;
use okami_sim::{Game, SIM_STEP, SimStep};
use okami_visual::{Pose, glam::Quat, skinned_mesh::SkinnedDraw};

use crate::Orbit;

/// The game: [`Sway`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Orbit>("Orbit", "sync")?;
    game.add("sway", Sway::default);
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: it moves
/// things, by writing their components, from the scene's time
/// ([`SceneClock`](okami_sim::SceneClock)), so every run looks the same at
/// the same moment (the golden-image test relies on it).
///
/// Each step, at the scene's time: every tentacle's pose (its rest pose,
/// each joint bent by a travelling wave).
#[derive(Ports, Default)]
pub struct Sway {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub tentacles: In<Query<(Orbit, SkinnedDraw)>>,
    #[output]
    pub set_poses: Out<Store<Pose>>,
}

#[okami_block::block]
impl Block for Sway {
    fn process(&mut self, io: &Io) {
        let t = io.read(self.step).time as f32;

        let mut set = io.write(self.set_poses);
        for (entity, (orbit, draw)) in io.read(self.tentacles).view().iter() {
            // Its skeleton's rest pose, once loaded.
            let Some(skeleton) = draw.skeleton.get() else { continue };
            let phase = orbit.index as f32 * 1.3;
            let joints = skeleton.rest_pose.iter().enumerate().map(|(j, rest)| {
                let j = j as f32;
                let sway = 0.15 * (t * 1.6 - j * 0.55 + phase).sin();
                let nod = 0.09 * (t * 1.1 - j * 0.4 + phase * 0.7).sin();
                // Tapering: each joint a little smaller than its parent.
                let scale = if j == 0.0 { 1.0 } else { 0.94 };
                rest.with_rotation(Quat::from_rotation_z(sway) * Quat::from_rotation_x(nod)).with_uniform_scale(scale)
            });
            set.set(entity, Pose::new(joints.collect()));
        }
    }
}
