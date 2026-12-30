//! [`SkinnedRenderer`]: the skinned kind as one block, a sub-block per pass
//! it takes part in.

use okami_block::{Block, Child, In, Io, LinkError, Linker, Out, Ports, Tag};

use super::SkinnedPrep;
use crate::{
    draws::DrawList,
    frame::{FRAME, FrameInfo},
    kind_pass::{color_pass, id_pass, transparent_pass},
    shadow::draw_shadow,
};

color_pass!(SkinnedColorPass, SKINNED_COLOR, "skinned", "the skinned meshes");
transparent_pass!(SkinnedTransparent, SKINNED_TRANSPARENT, "skinned", "the skinned meshes");
id_pass!(SkinnedIdPass, SKINNED_ID, "skinned", "the skinned meshes");

/// The tag of [`SkinnedShadow`]'s output: the colour pass waits for it.
pub const SKINNED_SHADOW: Tag<bool> = Tag::named("okami_visual::render::shadow::skinned");

/// Draws the scene's bending 3D objects (meshes on a skeleton, in their current pose), once a frame, into every pass they take part in.
///
/// [`SkinnedPrep`] gets them ready (output `list`); each pass's sub-block
/// draws that list: [`SkinnedColorPass`] (the picture), [`SkinnedTransparent`] (its blended ones), [`SkinnedIdPass`] (which
/// entity is where, on a click) and [`SkinnedShadow`] (into the shadow map).
#[derive(Ports, Default)]
pub struct SkinnedRenderer {
    #[child(name = "prep", init = SkinnedPrep::default())]
    pub prep: Child<SkinnedPrep>,
    #[child(name = "color pass", init = SkinnedColorPass::default())]
    pub color: Child<SkinnedColorPass>,
    #[child(name = "transparent pass", init = SkinnedTransparent::default())]
    pub transparent: Child<SkinnedTransparent>,
    #[child(name = "id pass", init = SkinnedIdPass::default())]
    pub id: Child<SkinnedIdPass>,
    #[child(name = "shadow pass", init = SkinnedShadow::default())]
    pub shadow: Child<SkinnedShadow>,
}

#[okami_block::block]
impl Block for SkinnedRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)?;
        l.connect(l[self.prep].list, l[self.transparent].list)?;
        l.connect(l[self.prep].list, l[self.id].list)?;
        l.connect(l[self.prep].list, l[self.shadow].list)
    }
}

/// Draws the skinned kind's shadows: its draws, depth only, through the
/// casting light, into the shadow map.
///
/// In Parallel, after [`SkinnedPrep`] (input `list`, linked by
/// [`SkinnedRenderer`]): when a light casts shadows, one render pass into the
/// map (cleared by `Frame`), the list replayed as the materials' shadow
/// variant (cut-outs and blended materials' clear parts let light
/// through), submitted. Output `drawn` (tag [`SKINNED_SHADOW`]).
#[derive(Ports, Default)]
pub struct SkinnedShadow {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub list: In<DrawList>,
    #[output(provides = SKINNED_SHADOW)]
    pub drawn: Out<bool>,
}

#[okami_block::block]
impl Block for SkinnedShadow {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let drawn = frame.as_ref().is_some_and(|frame| draw_shadow(frame, &io.read(self.list), "okami skinned shadow"));
        *io.write(self.drawn) = drawn;
    }
}
