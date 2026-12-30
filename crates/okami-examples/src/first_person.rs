//! okami's first person character (okami-character, docs/design/first-person.md)
//! in a small course (`projects/first_person`): stairs, a ramp, crates to jump on,
//! a passage to crouch through. The scene places the engine's prefab; no code
//! of its own.

use okami_engine::{ModuleError, Registry};
use okami_sim::Game;

/// The game: the character's blocks.
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    okami_character::game(game)
}

/// Its keys and mouse.
pub fn controllers(registry: &mut Registry) {
    okami_character::controllers(registry);
}
