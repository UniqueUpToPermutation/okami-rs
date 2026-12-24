//! A room made of boxes and a wedge (`projects/csg`, docs/design/csg.md):
//! one CSG object whose primitives are its children, walls with a doorway
//! and a window cut out, a ramp up to a landing; each face drawn in its
//! face brush's material, the object's (stone) where it names none. The
//! sim's `csg keeper` makes the meshes when the scene starts. No game
//! blocks.

use okami_engine::ModuleError;
use okami_sim::Game;

/// The game: nothing; the scene is the room.
pub fn game(_game: &mut Game<'_>) -> Result<(), ModuleError> {
    Ok(())
}
