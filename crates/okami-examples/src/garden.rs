//! A garden made from points and lines (`projects/garden`,
//! docs/design/scene-generators.md §2.2): a generator reads what's drawn in
//! its scene and makes another scene of it. No game blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: nothing; the scene is all there is.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}
