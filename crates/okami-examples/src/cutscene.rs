//! A trigger that starts a cutscene (`projects/cutscene`): walking up to a gate
//! shows the game through another camera, flown by an animation, as the gate
//! opens. All of it is the scene's behaviours (`on_collision`, `set_camera`);
//! the code is only the first person character's.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: the character's blocks.
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    okami_character::game(game)
}
