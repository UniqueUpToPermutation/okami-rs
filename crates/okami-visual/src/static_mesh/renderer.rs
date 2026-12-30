//! [`MeshRenderer`]: the mesh kind as one block, a sub-block per pass
//! it takes part in.

use okami_block::{Block, Child, In, Io, LinkError, Linker, Out, Ports, Tag};

use super::MeshPrep;
use crate::{
    draws::DrawList,
    frame::{FRAME, FrameInfo},
    kind_pass::{color_pass, id_pass, transparent_pass},
    shadow::draw_shadow,
};

color_pass!(MeshColorPass, MESH_COLOR, "mesh", "the meshes");
transparent_pass!(MeshTransparent, MESH_TRANSPARENT, "mesh", "the meshes");
id_pass!(MeshIdPass, MESH_ID, "mesh", "the meshes");

/// The tag of [`MeshShadow`]'s output: the colour pass waits for it.
pub const MESH_SHADOW: Tag<bool> = Tag::named("okami_visual::render::shadow::mesh");

/// Draws the scene's solid 3D objects (meshes that don't bend), once a frame, into every pass they take part in.
///
/// [`MeshPrep`] gets them ready (output `list`); each pass's sub-block
/// draws that list: [`MeshColorPass`] (the picture), [`MeshTransparent`] (its blended ones), [`MeshIdPass`] (which
/// entity is where, on a click) and [`MeshShadow`] (into the shadow map).
#[derive(Ports, Default)]
pub struct MeshRenderer {
    #[child(name = "prep", init = MeshPrep::default())]
    pub prep: Child<MeshPrep>,
    #[child(name = "color pass", init = MeshColorPass::default())]
    pub color: Child<MeshColorPass>,
    #[child(name = "transparent pass", init = MeshTransparent::default())]
    pub transparent: Child<MeshTransparent>,
    #[child(name = "id pass", init = MeshIdPass::default())]
    pub id: Child<MeshIdPass>,
    #[child(name = "shadow pass", init = MeshShadow::default())]
    pub shadow: Child<MeshShadow>,
}

#[okami_block::block]
impl Block for MeshRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)?;
        l.connect(l[self.prep].list, l[self.transparent].list)?;
        l.connect(l[self.prep].list, l[self.id].list)?;
        l.connect(l[self.prep].list, l[self.shadow].list)
    }
}

/// Draws the mesh kind's shadows: its draws, depth only, through the
/// casting light, into the shadow map.
///
/// In Parallel, after [`MeshPrep`] (input `list`, linked by
/// [`MeshRenderer`]): when a light casts shadows, one render pass into the
/// map (cleared by `Frame`), the list replayed as the materials' shadow
/// variant (cut-outs and blended materials' clear parts let light
/// through), submitted. Output `drawn` (tag [`MESH_SHADOW`]).
#[derive(Ports, Default)]
pub struct MeshShadow {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub list: In<DrawList>,
    #[output(provides = MESH_SHADOW)]
    pub drawn: Out<bool>,
}

#[okami_block::block]
impl Block for MeshShadow {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let drawn = frame.as_ref().is_some_and(|frame| draw_shadow(frame, &io.read(self.list), "okami mesh shadow"));
        *io.write(self.drawn) = drawn;
    }
}
