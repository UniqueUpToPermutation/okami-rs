//! A wood of trees and cabins, each a flat card far away (`projects/wood`,
//! docs/design/lod.md §7): the content build draws the cards from the
//! prefabs. No game blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: nothing; the scene is all there is.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}
