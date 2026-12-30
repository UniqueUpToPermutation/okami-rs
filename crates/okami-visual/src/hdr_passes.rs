//! [`HdrPasses`]: the stack's passes before post-processing, into the HDR image.

use okami_block::{Block, In, Io, Out, Ports, Registrar, Tag};

use crate::{
    DEBUG_COLOR,
    color_pass::PassDraws,
    debug::DebugBundles,
    frame::{FRAME, FrameInfo},
    stack::{Clears, DrawnPass, runs},
    target::{FrameTargets, TARGET},
};

/// The tag of [`HdrPasses`]'s output: the frame drawn in HDR.
pub const HDR: Tag<Vec<Option<HdrImage>>> = Tag::named("okami_visual::render::hdr");

/// The frame as the passes before post-processing drew it: linear light in
/// [`HDR_FORMAT`](crate::HDR_FORMAT), the target's size. `None` when
/// nothing was drawn.
#[derive(Clone, Debug)]
pub struct HdrImage {
    pub(crate) view: wgpu::TextureView,
    /// Changes whenever the image is made again (a new size), so a reader
    /// knows to bind it again.
    pub(crate) generation: u64,
}

/// Draws the picture in HDR: plays the passes of the project's stack
/// ([`RenderStack`](crate::RenderStack)) that come before post-processing.
///
/// In Parallel, once each pass's block ([`ColorPass`](crate::ColorPass),
/// [`TransparentPass`](crate::TransparentPass)) has gathered its render
/// bundles: plays them in the stack's order, each layer's depth-tested debug
/// drawing after its last pass (its depth is there), what's drawn on top
/// after everything, into an HDR image of its own (the target's size) and a depth buffer, and
/// submits. As few render passes of the GPU's as can be: another begins only
/// where a pass clears something, so the default stack is one. Output `hdr`
/// (tag [`HDR`]): [`TonemapPass`](crate::TonemapPass) brings it to the target.
///
/// When the sky covers the target, its pixels replace whatever was there,
/// so the image isn't cleared first (the fastest load op on every GPU).
#[derive(Ports, Default)]
pub struct HdrPasses {
    /// The passes, in order: an input each.
    stack: Vec<DrawnPass>,
    /// What each pass draws, linked by [`RenderParallel`](crate::RenderParallel).
    pub passes: Vec<In<PassDraws>>,
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    /// Debug drawing: each layer's after it, and what's over everything.
    #[input(requests = DEBUG_COLOR)]
    pub debug: In<DebugBundles>,
    /// Each kind's shadows, drawn into the shadow map: shaders read it,
    /// so it's drawn first.
    #[input(requests = crate::static_mesh::MESH_SHADOW)]
    pub mesh_shadow: In<bool>,
    #[input(requests = crate::skinned_mesh::SKINNED_SHADOW)]
    pub skinned_shadow: In<bool>,
    /// Each view's picture, by view ([`FrameInfo::views`]).
    #[output(provides = HDR)]
    pub hdr: Out<Vec<Option<HdrImage>>>,
    /// Each target's depth buffer and HDR image, by name, remade when its
    /// size changes.
    #[state]
    images: std::collections::HashMap<String, Images>,
}

impl HdrPasses {
    /// Playing `stack`, in that order.
    pub fn new(stack: Vec<DrawnPass>) -> Self {
        Self { stack, ..Self::default() }
    }
}

/// What's played, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// A pass of the stack, by index.
    Pass(usize),
    /// A layer's debug drawing: behind what it's behind of, or on top.
    Debug { layer: usize, on_top: bool },
}

/// The steps of `stack` over `layers` layers: a layer's depth-tested debug
/// drawing right after its last pass (at the end if none draws it).
fn steps(stack: &[DrawnPass], layers: usize) -> Vec<Step> {
    let last = |layer: usize| stack.iter().rposition(|pass| pass.layer == layer);
    let mut steps = Vec::new();
    for (i, pass) in stack.iter().enumerate() {
        steps.push(Step::Pass(i));
        if last(pass.layer) == Some(i) {
            steps.push(Step::Debug { layer: pass.layer, on_top: false });
        }
    }
    steps.extend((0..layers).filter(|&l| last(l).is_none()).map(|layer| Step::Debug { layer, on_top: false }));
    steps.extend((0..layers).map(|layer| Step::Debug { layer, on_top: true }));
    steps
}

struct Images {
    size: (u32, u32),
    depth: wgpu::TextureView,
    image: HdrImage,
}

#[okami_block::block]
impl Block for HdrPasses {
    fn register(&mut self, r: &mut Registrar) {
        self.passes = self.stack.iter().map(|pass| r.input(pass.name.as_str(), PassDraws::default())).collect();
    }

    fn process(&mut self, io: &Io) {
        let (frame, targets) = (io.read(self.frame), io.read(self.target));
        let mut out = io.write(self.hdr);
        out.clear();
        let Some(frame) = &*frame else { return };
        let gpu = frame.context.gpu();
        let passes: Vec<_> = self.passes.iter().map(|&pass| io.read(pass)).collect();
        let debug = io.read(self.debug);
        let steps = steps(&self.stack, frame.layers.len());
        let mut encoder =
            gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami frame") });
        for (i, view) in frame.views.iter().enumerate() {
            let Some(target) = targets.get(&view.target) else {
                out.push(None);
                continue;
            };
            let size = (target.width.max(1), target.height.max(1));
            let images = self.images.entry(view.target.clone()).or_insert_with(|| Images::new(frame, size, 0));
            if images.size != size {
                *images = Images::new(frame, size, images.image.generation + 1);
            }
            // What each step clears and plays.
            let played = |step: &Step| match *step {
                Step::Pass(p) => passes[p].views.get(i).map_or(&[][..], |draws| &draws.bundles),
                Step::Debug { layer, on_top } => {
                    let frustum = view.layers.get(layer).copied().flatten();
                    frustum.and_then(|f| debug.of(on_top).frustum(f)).map_or(&[][..], std::slice::from_ref)
                }
            };
            let clears = |step: &Step| match *step {
                Step::Pass(p) => passes[p].clears,
                Step::Debug { .. } => Clears::default(),
            };
            for run in runs(steps.iter().map(|step| (clears(step), !played(step).is_empty()))) {
                let covers = match run.passes.first().map(|&s| steps[s]) {
                    Some(Step::Pass(p)) => passes[p].views.get(i).is_some_and(|first| first.covers),
                    _ => false,
                };
                let color_load = match run.clears.color {
                    // SAFETY: the sky draws first, as a fullscreen triangle with
                    // REPLACE blending, from a shader without `discard`, so every
                    // pixel is written before anything reads, blends with or stores it.
                    true if covers => wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() }),
                    true => {
                        let c = view.clear_color.as_dvec4();
                        wgpu::LoadOp::Clear(wgpu::Color { r: c.x, g: c.y, b: c.z, a: c.w })
                    }
                    false => wgpu::LoadOp::Load,
                };
                let depth_load = if run.clears.depth { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("okami hdr passes"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &images.image.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: color_load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &images.depth,
                        depth_ops: Some(wgpu::Operations { load: depth_load, store: wgpu::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                for &step in &run.passes {
                    pass.execute_bundles(played(&steps[step]));
                }
            }
            out.push(Some(images.image.clone()));
        }
        gpu.queue.submit([encoder.finish()]);
        // Targets gone: their images with them.
        self.images.retain(|name, _| targets.get(name).is_some());
    }
}

impl Images {
    fn new(frame: &FrameInfo, size: (u32, u32), generation: u64) -> Self {
        let gpu = frame.context.gpu();
        let texture = |label, format, usage| {
            gpu.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let depth = texture("okami depth", frame.context.depth_format, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let image = HdrImage { view: texture("okami hdr", frame.context.color_format, usage), generation };
        Self { size, depth, image }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layers_debug_drawing_comes_while_its_depth_is_there() {
        let pass = |layer| DrawnPass { name: String::new(), layer, draws: crate::Draws::Opaque, clears: Clears::default() };
        let debug = |layer| Step::Debug { layer, on_top: false };
        let top = |layer| Step::Debug { layer, on_top: true };
        assert_eq!(steps(&[pass(0), pass(0)], 1), [Step::Pass(0), Step::Pass(1), debug(0), top(0)]);
        assert_eq!(
            steps(&[pass(0), pass(1), pass(1)], 3),
            [Step::Pass(0), debug(0), Step::Pass(1), Step::Pass(2), debug(1), debug(2), top(0), top(1), top(2)]
        );
    }
}
