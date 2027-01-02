//! [`MeshRenderer`]: the mesh kind as one block, a sub-block per pass
//! it takes part in.

use okami_block::{Block, Child, LinkError, Linker, Ports};

use super::MeshPrep;
use crate::kind_pass::{color_pass, id_pass, occlusion_depth, shadow_pass, transparent_pass};

color_pass!(MeshColorPass, MESH_COLOR, "mesh", "the meshes");
transparent_pass!(MeshTransparent, MESH_TRANSPARENT, "mesh", "the meshes");
id_pass!(MeshIdPass, MESH_ID, "mesh", "the meshes");
shadow_pass!(MeshShadow, MESH_SHADOW, "mesh", "the meshes");
occlusion_depth!(MeshOcclusion, MESH_OCCLUSION, "mesh", "the meshes");

/// Draws the scene's solid 3D objects (meshes that don't bend), once a frame, into every pass they take part in.
///
/// [`MeshPrep`] gets them ready (output `list`); each pass's sub-block
/// draws that list: [`MeshColorPass`] (the picture), [`MeshTransparent`] (its blended ones), [`MeshIdPass`] (which
/// entity is where, on a click) and [`MeshShadow`] (into the shadow map).
#[derive(Ports, Default)]
pub struct MeshRenderer {
    #[child(name = "mesh prep", init = MeshPrep::default())]
    pub prep: Child<MeshPrep>,
    #[child(name = "mesh color pass", init = MeshColorPass::default())]
    pub color: Child<MeshColorPass>,
    #[child(name = "mesh transparent pass", init = MeshTransparent::default())]
    pub transparent: Child<MeshTransparent>,
    #[child(name = "mesh id pass", init = MeshIdPass::default())]
    pub id: Child<MeshIdPass>,
    #[child(name = "mesh shadow pass", init = MeshShadow::default())]
    pub shadow: Child<MeshShadow>,
    #[child(name = "mesh occlusion depth", init = MeshOcclusion::default())]
    pub occlusion: Child<MeshOcclusion>,
}

#[okami_block::block]
impl Block for MeshRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)?;
        l.connect(l[self.prep].list, l[self.transparent].list)?;
        l.connect(l[self.prep].list, l[self.id].list)?;
        l.connect(l[self.prep].list, l[self.shadow].list)?;
        l.connect(l[self.prep].list, l[self.occlusion].list)
    }
}
