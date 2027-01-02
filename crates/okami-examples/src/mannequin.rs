//! `projects/mannequin`: characters from a glTF file, each posed by one of its
//! clips (`ClipPlayer`). No game blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// Nothing of its own: the scene file says it all.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}
