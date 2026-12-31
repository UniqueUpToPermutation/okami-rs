//! A music box circling the camera, heard where it is, over a chord that's
//! the same everywhere (`projects/sounds`, docs/design/audio.md). The buses
//! and their filters are in `config/engine.toml`; the scene's track moves the
//! box. No game blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: nothing; the scene plays its own sounds.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}
