//! A cutscene with a character (`projects/doorway`, docs/design/third-person.md
//! §4): keys move it, its animation tree walks to match, and a clip laid over it
//! opens the door. All of it is the scene's; the code is only the third person
//! character's, which the player has once it's over.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: the character's blocks.
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    okami_character::game(game)
}
