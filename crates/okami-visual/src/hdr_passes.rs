//! [`HdrPasses`]: the stack's passes before post-processing, into the HDR image.

use okami_block::{Block, In, Io, Out, Ports, Registrar, Tag};

use crate::{
    DEBUG_COLOR,
    color_pass::PassDraws,
    draws::PassBundle,
    frame::{FRAME, FrameInfo},
    stack::{Clears, runs},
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
/// bundles: plays them in the stack's order, then debug drawing over them,
/// into an HDR image of its own (the target's size) and a depth buffer, and
/// submits. As few render passes of the GPU's as can be: another begins only
/// where a pass clears something, so the default stack is one. Output `hdr`
/// (tag [`HDR`]): [`TonemapPass`](crate::TonemapPass) brings it to the target.
///
/// When the sky covers the target, its pixels replace whatever was there,
/// so the image isn't cleared first (the fastest load op on every GPU).
#[derive(Ports, Default)]
pub struct HdrPasses {
    /// The passes' names, in order: an input each.
    names: Vec<String>,
    /// What each pass draws, linked by [`RenderParallel`](crate::RenderParallel).
    pub passes: Vec<In<PassDraws>>,
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    /// Debug drawing: last, over everything.
    #[input(requests = DEBUG_COLOR)]
    pub debug: In<PassBundle>,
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
    /// Playing the passes called `names`, in that order.
    pub fn new(names: Vec<String>) -> Self {
        Self { names, ..Self::default() }
    }
}

struct Images {
    size: (u32, u32),
    depth: wgpu::TextureView,
    image: HdrImage,
}

#[okami_block::block]
impl Block for HdrPasses {
    fn register(&mut self, r: &mut Registrar) {
        self.passes = self.names.iter().map(|name| r.input(name.as_str(), PassDraws::default())).collect();
    }

    fn process(&mut self, io: &Io) {
        let (frame, targets) = (io.read(self.frame), io.read(self.target));
        let mut out = io.write(self.hdr);
        out.clear();
        let Some(frame) = &*frame else { return };
        let gpu = frame.context.gpu();
        let passes: Vec<_> = self.passes.iter().map(|&pass| io.read(pass)).collect();
        let debug = io.read(self.debug);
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
            // Debug drawing is one more pass, after the stack's.
            let drawn = passes.iter().map(|pass| (pass.clears, pass.views.get(i).is_some_and(|v| !v.bundles.is_empty())));
            for run in runs(drawn.chain([(Clears::default(), debug.view(i).is_some())])) {
                let covers =
                    run.passes.first().and_then(|&p| passes.get(p)?.views.get(i)).is_some_and(|first| first.covers);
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
                for &p in &run.passes {
                    match passes.get(p) {
                        Some(draws) => pass.execute_bundles(draws.views.get(i).into_iter().flat_map(|v| &v.bundles)),
                        None => pass.execute_bundles(debug.view(i)),
                    }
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
