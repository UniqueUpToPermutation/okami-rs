//! The stack's passes that draw a layer ([`ColorPass`], [`TransparentPass`]):
//! a block for each entry of the project's `passes` ([`RenderStack`](crate::RenderStack)).
//! They only gather what they play; [`HdrPasses`](crate::HdrPasses) plays it.

use okami_block::{Block, In, Io, Out, Ports};

use crate::{
    MESH_COLOR, PARTICLE_COLOR, SKINNED_COLOR, SKY_COLOR, SPRITE_COLOR, TEXT_COLOR, TRANSPARENT,
    draws::PassBundle,
    frame::{FRAME, FrameInfo},
    stack::Clears,
};

/// What a pass of the stack draws this frame, in order.
#[derive(Clone, Debug, Default)]
pub struct PassDraws {
    pub(crate) clears: Clears,
    /// By view ([`FrameInfo::views`]).
    pub(crate) views: Vec<ViewDraws>,
}

/// What it draws in one view.
#[derive(Clone, Debug, Default)]
pub(crate) struct ViewDraws {
    pub bundles: Vec<wgpu::RenderBundle>,
    /// The first bundle writes every pixel (the sky): the picture needn't
    /// be cleared before it.
    pub covers: bool,
}

impl PassDraws {
    /// This frame's: `kinds`' bundles in order, the sky before them if the
    /// pass clears the picture (it's the background, as the clear colour is).
    fn gather(&mut self, clears: Clears, frame: Option<&FrameInfo>, sky: Option<&PassBundle>, kinds: &[&PassBundle]) {
        self.clears = clears;
        self.views.clear();
        let Some(frame) = frame else { return };
        self.views.extend(frame.views.iter().enumerate().map(|(i, view)| {
            let sky = sky.filter(|_| clears.color && view.sky.is_some());
            let covers = sky.is_some_and(|sky| sky.covers_target && sky.view(i).is_some());
            let bundles = sky.into_iter().chain(kinds.iter().copied()).filter_map(|bundle| bundle.view(i).cloned()).collect();
            ViewDraws { bundles, covers }
        }));
    }
}

/// Draws a layer's opaque things: a `color` pass of the project's stack.
///
/// In Parallel, once each kind's colour pass sub-block
/// ([`MeshColorPass`](crate::MeshColorPass), ...) has recorded its draws as
/// a render bundle (design/render-passes.md P5): puts them in draw order
/// (sky, if this pass clears the picture; meshes, skinned meshes, sprites,
/// particles, text). Output `draws`, linked to
/// [`HdrPasses`](crate::HdrPasses), which plays it. Kinds not linked (an
/// example testing one) draw nothing.
#[derive(Ports, Default)]
pub struct ColorPass {
    clears: Clears,
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = SKY_COLOR)]
    pub sky: In<PassBundle>,
    #[input(requests = MESH_COLOR)]
    pub meshes: In<PassBundle>,
    #[input(requests = SKINNED_COLOR)]
    pub skinned: In<PassBundle>,
    #[input(requests = SPRITE_COLOR)]
    pub sprites: In<PassBundle>,
    #[input(requests = TEXT_COLOR)]
    pub texts: In<PassBundle>,
    #[input(requests = PARTICLE_COLOR)]
    pub particles: In<PassBundle>,
    #[output]
    pub draws: Out<PassDraws>,
}

impl ColorPass {
    pub fn new(clears: Clears) -> Self {
        Self { clears, ..Self::default() }
    }
}

#[okami_block::block]
impl Block for ColorPass {
    fn process(&mut self, io: &Io) {
        let kinds = [self.meshes, self.skinned, self.sprites, self.particles, self.texts].map(|b| io.read(b));
        let kinds = kinds.each_ref().map(|b| &**b);
        io.write(self.draws).gather(self.clears, io.read(self.frame).as_ref(), Some(&io.read(self.sky)), &kinds);
    }
}

/// Draws a layer's blended things, back to front: a `transparent` pass of
/// the project's stack.
///
/// In Parallel, after [`TransparentSort`](crate::TransparentSort), whose
/// bundle it hands on (the sky before it if this pass clears the picture).
/// Output `draws`, linked to [`HdrPasses`](crate::HdrPasses), which plays it.
#[derive(Ports, Default)]
pub struct TransparentPass {
    clears: Clears,
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = SKY_COLOR)]
    pub sky: In<PassBundle>,
    /// Everything blended, of every kind.
    #[input(requests = TRANSPARENT)]
    pub transparent: In<PassBundle>,
    #[output]
    pub draws: Out<PassDraws>,
}

impl TransparentPass {
    pub fn new(clears: Clears) -> Self {
        Self { clears, ..Self::default() }
    }
}

#[okami_block::block]
impl Block for TransparentPass {
    fn process(&mut self, io: &Io) {
        let (sky, transparent) = (io.read(self.sky), io.read(self.transparent));
        io.write(self.draws).gather(self.clears, io.read(self.frame).as_ref(), Some(&sky), &[&transparent]);
    }
}
