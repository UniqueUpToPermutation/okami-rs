//! [`SkinnedRenderer`]: the skinned kind as one block, a sub-block per pass
//! it takes part in.

use okami_block::{Block, Child, LinkError, Linker, Ports};

use super::SkinnedPrep;
use crate::kind_pass::{color_pass, id_pass, occlusion_depth, shadow_pass, transparent_pass};

color_pass!(SkinnedColorPass, SKINNED_COLOR, "skinned", "the skinned meshes");
transparent_pass!(SkinnedTransparent, SKINNED_TRANSPARENT, "skinned", "the skinned meshes");
id_pass!(SkinnedIdPass, SKINNED_ID, "skinned", "the skinned meshes");
shadow_pass!(SkinnedShadow, SKINNED_SHADOW, "skinned", "the skinned meshes");
occlusion_depth!(SkinnedOcclusion, SKINNED_OCCLUSION, "skinned", "the skinned meshes");

/// Draws the scene's bending 3D objects (meshes on a skeleton, in their current pose), once a frame, into every pass they take part in.
///
/// [`SkinnedPrep`] gets them ready (output `list`); each pass's sub-block
/// draws that list: [`SkinnedColorPass`] (the picture), [`SkinnedTransparent`] (its blended ones), [`SkinnedIdPass`] (which
/// entity is where, on a click) and [`SkinnedShadow`] (into the shadow map).
#[derive(Ports, Default)]
pub struct SkinnedRenderer {
    #[child(name = "skinned mesh prep", init = SkinnedPrep::default())]
    pub prep: Child<SkinnedPrep>,
    #[child(name = "skinned mesh color pass", init = SkinnedColorPass::default())]
    pub color: Child<SkinnedColorPass>,
    #[child(name = "skinned mesh transparent pass", init = SkinnedTransparent::default())]
    pub transparent: Child<SkinnedTransparent>,
    #[child(name = "skinned mesh id pass", init = SkinnedIdPass::default())]
    pub id: Child<SkinnedIdPass>,
    #[child(name = "skinned mesh shadow pass", init = SkinnedShadow::default())]
    pub shadow: Child<SkinnedShadow>,
    #[child(name = "skinned mesh occlusion depth", init = SkinnedOcclusion::default())]
    pub occlusion: Child<SkinnedOcclusion>,
}

#[okami_block::block]
impl Block for SkinnedRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)?;
        l.connect(l[self.prep].list, l[self.transparent].list)?;
        l.connect(l[self.prep].list, l[self.id].list)?;
        l.connect(l[self.prep].list, l[self.shadow].list)?;
        l.connect(l[self.prep].list, l[self.occlusion].list)
    }
}
