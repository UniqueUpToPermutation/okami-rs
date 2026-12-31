//! Terrain (`projects/terrain`, docs/design/terrain.md): hills from a
//! heightmap picture, the camera turning above them. No game blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: nothing; the scene is all there is.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}
