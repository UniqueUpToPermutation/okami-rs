//! [`ParticleRenderer`]: the particles as one block, a sub-block per pass
//! they take part in (design/render-passes.md P5).

use okami_block::{Block, Child, LinkError, Linker, Ports};

use super::ParticlePrep;
use crate::kind_pass::{color_pass, id_pass, transparent_pass};

color_pass!(ParticleColorPass, PARTICLE_COLOR, "particle", "the particles");
transparent_pass!(ParticleTransparent, PARTICLE_TRANSPARENT, "particle", "the particles");
id_pass!(ParticleIdPass, PARTICLE_ID, "particle", "the particles");

/// Draws the scene's particles, once a frame, into every pass they take part in: colour, transparent and ID (they cast no shadows).
///
/// [`ParticlePrep`] moves them on the GPU and lists their draws (output
/// `list`); each pass's sub-block draws that list: [`ParticleColorPass`]
/// (the picture), [`ParticleTransparent`] (blended ones) and [`ParticleIdPass`] (a click on a particle is a click
/// on its emitter).
#[derive(Ports, Default)]
pub struct ParticleRenderer {
    #[child(name = "particle prep", init = ParticlePrep::default())]
    pub prep: Child<ParticlePrep>,
    #[child(name = "particle color pass", init = ParticleColorPass::default())]
    pub color: Child<ParticleColorPass>,
    #[child(name = "particle transparent pass", init = ParticleTransparent::default())]
    pub transparent: Child<ParticleTransparent>,
    #[child(name = "particle id pass", init = ParticleIdPass::default())]
    pub id: Child<ParticleIdPass>,
}

#[okami_block::block]
impl Block for ParticleRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)?;
        l.connect(l[self.prep].list, l[self.transparent].list)?;
        l.connect(l[self.prep].list, l[self.id].list)
    }
}
