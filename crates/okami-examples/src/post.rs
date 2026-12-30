//! Post-processing (`projects/post`, docs/design/render-stack.md §5):
//! lanterns down a street, with fog, glow and a vignette drawn over the
//! picture. The effects are `prefabs/post.prefab.toml`, placed under the
//! scene's camera. No game blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: nothing; the scene is all there is.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}
