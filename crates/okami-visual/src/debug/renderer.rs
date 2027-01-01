//! [`DebugRenderer`]: the debug kind as one block, a sub-block per pass
//! it takes part in (design/render-passes.md P5).

use okami_block::{Block, Child, In, Io, LinkError, Linker, Out, Ports, Tag};

use super::DebugPrep;
use crate::{
    draws::{DrawList, DrawnInto, PassBundle, Recorded, record},
    frame::{FRAME, FrameInfo},
};

/// The tag of [`DebugColorPass`]'s bundles: [`HdrPasses`](crate::HdrPasses) plays them.
pub const DEBUG_COLOR: Tag<DebugBundles> = Tag::named("okami_visual::render::color::debug");

/// The debug drawing recorded, per camera.
#[derive(Clone, Debug, Default)]
pub struct DebugBundles {
    depth_tested: PassBundle,
    on_top: PassBundle,
}

impl DebugBundles {
    pub(crate) fn of(&self, on_top: bool) -> &PassBundle {
        if on_top { &self.on_top } else { &self.depth_tested }
    }
}

/// Draws the debug drawing in the picture: records its lists (inputs
/// `list`, depth-tested, and `on_top`, linked by its renderer) as render
/// bundles for [`HdrPasses`](crate::HdrPasses), which plays them at different
/// times. Output `bundles`.
#[derive(Ports, Default)]
pub struct DebugColorPass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub list: In<DrawList>,
    #[input]
    pub on_top: In<DrawList>,
    #[output(provides = DEBUG_COLOR)]
    pub bundles: Out<DebugBundles>,
}

#[okami_block::block]
impl Block for DebugColorPass {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let bundles = frame.as_ref().map(|frame| {
            let recorded = |list, on_top| {
                let what = Recorded {
                    variant: crate::Variant::Main,
                    draws: crate::Draws::Opaque,
                    color_format: frame.context.color_format,
                    into: DrawnInto::Debug { on_top },
                    view: None,
                };
                record(frame, &io.read(list), &what, "okami debug colour")
            };
            DebugBundles { depth_tested: recorded(self.list, false), on_top: recorded(self.on_top, true) }
        });
        *io.write(self.bundles) = bundles.unwrap_or_default();
    }
}

/// Draws the debug drawing (design/debug-draw.md), once a frame, into every pass it takes part in: the colour pass only, last (it's never picked, and casts no shadows).
///
/// [`DebugPrep`] gets them ready (outputs `list`, `on_top`); its pass's sub-block
/// draws those lists: [`DebugColorPass`] (the picture).
#[derive(Ports, Default)]
pub struct DebugRenderer {
    #[child(name = "debug drawing prep", init = DebugPrep::default())]
    pub prep: Child<DebugPrep>,
    #[child(name = "debug drawing color pass", init = DebugColorPass::default())]
    pub color: Child<DebugColorPass>,
}

#[okami_block::block]
impl Block for DebugRenderer {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.prep].list, l[self.color].list)?;
        l.connect(l[self.prep].on_top, l[self.color].on_top)
    }
}
