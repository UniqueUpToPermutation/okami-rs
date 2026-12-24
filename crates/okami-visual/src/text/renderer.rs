//! [`TextRenderer`]: the text kind as one block, a sub-block per pass
//! it takes part in (design/render-passes.md P5).

use okami_block::{Block, Child, LinkError, Linker, Ports};

use super::TextPrep;
use crate::kind_pass::{color_pass, id_pass};

color_pass!(TextColorPass, TEXT_COLOR, "text", "the text");
id_pass!(TextIdPass, TEXT_ID, "text", "the text");

/// Draws the scene's text, once a frame, into every pass it takes part in: colour and ID (it casts no shadows).
///
/// [`TextPrep`] gets them ready (output `list`); each pass's sub-block
/// draws that list: [`TextColorPass`] (the picture) and [`TextIdPass`] (which entity is where, on a click).
#[derive(Ports, Default)]
pub struct TextRenderer {
    #[child(name = "prep", init = TextPrep::default())]
    pub prep: Child<TextPrep>,
    #[child(name = "color pass", init = TextColorPass::default())]
    pub color: Child<TextColorPass>,
    #[child(name = "id pass", init = TextIdPass::default())]
    pub id: Child<TextIdPass>,
}

#[okami_block::block]
impl Block for TextRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)?;
        l.connect(l[self.prep].list, l[self.id].list)
    }
}
