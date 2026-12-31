//! [`SkyRenderer`]: the sky kind as one block, a sub-block per pass
//! it takes part in (design/render-passes.md P5).

use okami_block::{Block, Child, LinkError, Linker, Ports};

use super::SkyPrep;
use crate::kind_pass::color_pass;

color_pass!(SkyColorPass, SKY_COLOR, "sky", "the sky");

/// Draws the sky behind everything, once a frame, into every pass it takes part in: the colour pass only (it's no entity to pick, and casts no shadow).
///
/// [`SkyPrep`] gets them ready (output `list`); each pass's sub-block
/// draws that list: [`SkyColorPass`] (the picture).
#[derive(Ports, Default)]
pub struct SkyRenderer {
    #[child(name = "sky prep", init = SkyPrep::default())]
    pub prep: Child<SkyPrep>,
    #[child(name = "sky color pass", init = SkyColorPass::default())]
    pub color: Child<SkyColorPass>,
}

#[okami_block::block]
impl Block for SkyRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)
    }
}
