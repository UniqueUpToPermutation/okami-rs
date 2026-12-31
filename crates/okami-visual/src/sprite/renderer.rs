//! [`SpriteRenderer`]: the sprite kind as one block, a sub-block per pass
//! it takes part in (design/render-passes.md P5).

use okami_block::{Block, Child, LinkError, Linker, Ports};

use super::SpritePrep;
use crate::kind_pass::{color_pass, id_pass, transparent_pass};

color_pass!(SpriteColorPass, SPRITE_COLOR, "sprite", "the sprites");
transparent_pass!(SpriteTransparent, SPRITE_TRANSPARENT, "sprite", "the sprites");
id_pass!(SpriteIdPass, SPRITE_ID, "sprite", "the sprites");

/// Draws the scene's sprites and billboards, once a frame, into every pass they take part in: colour, transparent and ID (they cast no shadows yet).
///
/// [`SpritePrep`] gets them ready (output `list`); each pass's sub-block
/// draws that list: [`SpriteColorPass`] (the picture), [`SpriteTransparent`] (its blended ones) and [`SpriteIdPass`] (which entity is where, on a click).
#[derive(Ports, Default)]
pub struct SpriteRenderer {
    #[child(name = "sprite prep", init = SpritePrep::default())]
    pub prep: Child<SpritePrep>,
    #[child(name = "sprite color pass", init = SpriteColorPass::default())]
    pub color: Child<SpriteColorPass>,
    #[child(name = "sprite transparent pass", init = SpriteTransparent::default())]
    pub transparent: Child<SpriteTransparent>,
    #[child(name = "sprite id pass", init = SpriteIdPass::default())]
    pub id: Child<SpriteIdPass>,
}

#[okami_block::block]
impl Block for SpriteRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)?;
        l.connect(l[self.prep].list, l[self.transparent].list)?;
        l.connect(l[self.prep].list, l[self.id].list)
    }
}
