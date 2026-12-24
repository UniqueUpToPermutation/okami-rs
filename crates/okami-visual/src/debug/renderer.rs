//! [`DebugRenderer`]: the debug kind as one block, a sub-block per pass
//! it takes part in (design/render-passes.md P5).

use okami_block::{Block, Child, LinkError, Linker, Ports};

use super::DebugPrep;
use crate::kind_pass::color_pass;

color_pass!(DebugColorPass, DEBUG_COLOR, "debug", "the debug drawing");

/// Draws the debug drawing (design/debug-draw.md), once a frame, into every pass it takes part in: the colour pass only, last (it's never picked, and casts no shadows).
///
/// [`DebugPrep`] gets them ready (output `list`); each pass's sub-block
/// draws that list: [`DebugColorPass`] (the picture).
#[derive(Ports, Default)]
pub struct DebugRenderer {
    #[child(name = "prep", init = DebugPrep::default())]
    pub prep: Child<DebugPrep>,
    #[child(name = "color pass", init = DebugColorPass::default())]
    pub color: Child<DebugColorPass>,
}

#[okami_block::block]
impl Block for DebugRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)
    }
}
