//! [`TerrainRenderer`]: the terrain kind as one block, a sub-block per pass
//! it takes part in.

use okami_block::{Block, Child, LinkError, Linker, Ports};

use super::{CoverColorPass, CoverPrep, TerrainBrush, TerrainPrep};
use crate::kind_pass::{color_pass, id_pass, occlusion_depth, shadow_pass};

color_pass!(TerrainColorPass, TERRAIN_COLOR, "terrain", "the ground");
id_pass!(TerrainIdPass, TERRAIN_ID, "terrain", "the ground");
shadow_pass!(TerrainShadow, TERRAIN_SHADOW, "terrain", "the ground");
occlusion_depth!(TerrainOcclusion, TERRAIN_OCCLUSION, "terrain", "the ground's hills");

/// Draws the scene's ground (terrain), once a frame, into every pass it takes part in.
///
/// [`TerrainBrush`] keeps its textures as the scene's are; [`TerrainPrep`] gets it ready (output `list`); each pass's sub-block
/// draws that list: [`TerrainColorPass`] (the picture), [`TerrainIdPass`]
/// (which entity is where, on a click) and [`TerrainShadow`] (into the
/// shadow map). What grows on it ([`GroundCover`](super::GroundCover)) is got ready by [`CoverPrep`] and drawn by
/// [`CoverColorPass`].
#[derive(Ports, Default)]
pub struct TerrainRenderer {
    #[child(name = "terrain brush", init = TerrainBrush::default())]
    pub brush: Child<TerrainBrush>,
    #[child(name = "terrain prep", init = TerrainPrep::default())]
    pub prep: Child<TerrainPrep>,
    #[child(name = "terrain color pass", init = TerrainColorPass::default())]
    pub color: Child<TerrainColorPass>,
    #[child(name = "ground cover prep", init = CoverPrep::default())]
    pub cover: Child<CoverPrep>,
    #[child(name = "ground cover color pass", init = CoverColorPass::default())]
    pub cover_color: Child<CoverColorPass>,
    #[child(name = "terrain id pass", init = TerrainIdPass::default())]
    pub id: Child<TerrainIdPass>,
    #[child(name = "terrain shadow pass", init = TerrainShadow::default())]
    pub shadow: Child<TerrainShadow>,
    #[child(name = "terrain occlusion depth", init = TerrainOcclusion::default())]
    pub occlusion: Child<TerrainOcclusion>,
}

#[okami_block::block]
impl Block for TerrainRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.brush].grounds, l[self.prep].grounds)?;
        l.connect(l[self.brush].grounds, l[self.cover].grounds)?;
        l.connect(l[self.cover].list, l[self.cover_color].list)?;
        l.connect(l[self.prep].list, l[self.color].list)?;
        l.connect(l[self.prep].list, l[self.id].list)?;
        l.connect(l[self.prep].list, l[self.shadow].list)?;
        l.connect(l[self.prep].list, l[self.occlusion].list)
    }
}
