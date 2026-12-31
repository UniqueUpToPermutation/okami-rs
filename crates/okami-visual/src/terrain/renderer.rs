//! [`TerrainRenderer`]: the terrain kind as one block, a sub-block per pass
//! it takes part in.

use okami_block::{Block, Child, LinkError, Linker, Ports};

use super::TerrainPrep;
use crate::kind_pass::color_pass;

color_pass!(TerrainColorPass, TERRAIN_COLOR, "terrain", "the ground");

/// Draws the scene's ground (terrain), once a frame, into every pass it takes part in: the colour pass (casting shadows and picking come later: docs/design/terrain.md).
///
/// [`TerrainPrep`] gets it ready (output `list`); [`TerrainColorPass`]
/// draws that list into the picture.
#[derive(Ports, Default)]
pub struct TerrainRenderer {
    #[child(name = "prep", init = TerrainPrep::default())]
    pub prep: Child<TerrainPrep>,
    #[child(name = "color pass", init = TerrainColorPass::default())]
    pub color: Child<TerrainColorPass>,
}

#[okami_block::block]
impl Block for TerrainRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)
    }
}
