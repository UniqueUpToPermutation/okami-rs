//! [`ColorPass`]: the picture, into the HDR image.

use okami_block::{Block, In, Io, Out, Ports, Tag};

use crate::{
    DEBUG_COLOR, MESH_COLOR, PARTICLE_COLOR, SKINNED_COLOR, SKY_COLOR, SPRITE_COLOR, TEXT_COLOR,
    TRANSPARENT,
    draws::PassBundle,
    frame::{FRAME, FrameInfo},
    target::{FrameTargets, TARGET},
};

/// The tag of [`ColorPass`]'s output: the frame drawn in HDR.
pub const HDR: Tag<Vec<Option<HdrImage>>> = Tag::named("okami_visual::render::hdr");

/// The frame as the colour pass drew it: linear light in
/// [`HDR_FORMAT`](crate::HDR_FORMAT), the target's size. `None` when
/// nothing was drawn.
#[derive(Clone, Debug)]
pub struct HdrImage {
    pub(crate) view: wgpu::TextureView,
    /// Changes whenever the image is made again (a new size), so a reader
    /// knows to bind it again.
    pub(crate) generation: u64,
}

/// Draws the picture: every kind's colour, in HDR.
///
/// In Parallel, once each kind's colour pass sub-block
/// ([`MeshColorPass`](crate::MeshColorPass), ...) has recorded its draws as
/// a render bundle (design/render-passes.md P5): one render pass into an
/// HDR image of its own (the target's size) and the depth buffer, playing
/// the bundles in draw order (sky; what's opaque of the meshes, skinned
/// meshes, sprites, particles and text; everything blended, back to front
/// ([`TransparentSort`](crate::TransparentSort)); then debug drawing), and submits. The
/// bundles are recorded side by side; only their order is this block's. Output `hdr` (tag
/// [`HDR`]): [`TonemapPass`](crate::TonemapPass) brings it to the target.
/// Kinds not linked (an example testing one) draw nothing.
///
/// When the sky covers the target, its pixels replace whatever was there,
/// so the target isn't cleared first (the fastest load op on every GPU).
#[derive(Ports, Default)]
pub struct ColorPass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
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
    /// Everything blended, of every kind.
    #[input(requests = TRANSPARENT)]
    pub transparent: In<PassBundle>,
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

struct Images {
    size: (u32, u32),
    depth: wgpu::TextureView,
    image: HdrImage,
}

#[okami_block::block]
impl Block for ColorPass {
    fn process(&mut self, io: &Io) {
        let (frame, targets) = (io.read(self.frame), io.read(self.target));
        let mut out = io.write(self.hdr);
        out.clear();
        let Some(frame) = &*frame else { return };
        let gpu = frame.context.gpu();
        let bundles =
            [self.sky, self.meshes, self.skinned, self.sprites, self.particles, self.texts, self.transparent, self.debug]
                .map(|b| io.read(b));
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
            let color_load = if view.sky.is_some() && bundles[0].view(i).is_some() && bundles[0].covers_target {
                // SAFETY: the sky draws first, as a fullscreen triangle with
                // REPLACE blending, from a shader without `discard`, so every
                // pixel is written before anything reads, blends with or stores it.
                wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
            } else {
                let c = view.clear_color.as_dvec4();
                wgpu::LoadOp::Clear(wgpu::Color { r: c.x, g: c.y, b: c.z, a: c.w })
            };
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("okami colour pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &images.image.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: color_load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &images.depth,
                        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.execute_bundles(bundles.iter().filter_map(|b| b.view(i)));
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
