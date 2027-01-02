//! okami's third person character (okami-character, docs/design/third-person.md §3)
//! in a small course (`projects/third_person`): stairs, a ramp, crates to jump on,
//! walls for its camera. The scene places the engine's prefab with a mannequin
//! under it, posed by `person.animation.toml`; no code of its own.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: the characters' blocks.
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    okami_character::game(game)
}
