//! [`TonemapPass`]: the HDR picture to the screen's colours; [`Present`]:
//! those to the target, and the target shown.

use std::collections::HashMap;

use okami_block::{Block, In, Inbox, Io, Out, Ports};
use okami_engine::visualizers::{self, VISUALIZERS, Visualizers};

use crate::{
    frame::{FRAME, FrameInfo},
    hdr_passes::{HdrImage, Images},
    target::{FrameTargets, TARGET},
};

/// The tone mapping shader: a fullscreen triangle reading the HDR image a
/// texel per pixel (the same size: no sampler).
const SHADER: &str = include_str!("tonemap.wgsl");

/// CPU mirror of `Settings` in `tonemap.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Settings {
    /// 2^exposure, worked out once here.
    scale: f32,
    /// [`Tonemap::index`](crate::Tonemap), or [`OPENNESS`].
    curve: u32,
    /// 1 / the camera's gamma (worked out here: never 0).
    inv_gamma: f32,
    /// 1 when the target isn't sRGB, so the shader encodes itself
    /// ([`Fullscreen::draw`] sees to that: here, whether it may).
    encode: u32,
}

/// In [`Settings::curve`]'s place: the image is a view's ambient occlusion,
/// shown in grey (`scale` of its texels a pixel).
const OPENNESS: u32 = 5;

/// Draws an image over a target through the tone mapping shader: the
/// pipeline, made for the target's format, and what it binds.
struct Fullscreen {
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// Each target's settings and binding, by name.
    targets: HashMap<String, TargetGpu>,
}

/// One target's: its settings, and the image it's drawn from bound.
struct TargetGpu {
    settings: wgpu::Buffer,
    uploaded: Option<Settings>,
    /// Bound to the image of this generation.
    bind_group: Option<(u64, wgpu::BindGroup)>,
}

/// That for targets of `format`, made on first use.
fn made<'a>(gpu: &'a mut Option<Fullscreen>, device: &wgpu::Device, format: wgpu::TextureFormat) -> &'a mut Fullscreen {
    if gpu.as_ref().is_none_or(|g| g.format != format) {
        *gpu = Some(Fullscreen::new(device, format));
    }
    gpu.as_mut().expect("made above")
}

/// Turns the HDR picture (light) into the screen's colours, as the camera says.
///
/// In Parallel, after [`HdrPasses`](crate::HdrPasses) and the
/// effects over light ([`PostEffects`](crate::PostEffects)): one fullscreen
/// triangle reading the HDR image, scaled by the camera's
/// exposure, tone mapped as its [`Tonemap`](crate::Tonemap) says and
/// raised to 1 / its gamma, into the target (sRGB-encoded by the target if
/// it's an sRGB format, else by the shader); then submits. If something is
/// drawn after it in the view (an effect, a HUD)
/// ([`FrameView::display`](crate::FrameView::display)), into an image of its
/// own instead, for them to draw over: output `image`, with the depth of the
/// passes before, linked to the effects
/// after tone mapping.
///
/// While VS Code's Debugging tab has *Ambient occlusion* on, how open each pixel is
/// in its place, white to black, in the views that have it (docs/design/ssao.md).
#[derive(Ports, Default)]
pub struct TonemapPass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    /// The HDR picture, its effects drawn: linked by [`RenderParallel`](crate::RenderParallel).
    #[input]
    pub hdr: In<Vec<Option<HdrImage>>>,
    /// By view: `None`, its picture is in the target.
    #[output]
    pub image: Out<Vec<Option<HdrImage>>>,
    #[inbox(requests = VISUALIZERS)]
    pub chosen: Inbox<Visualizers>,
    #[state]
    shown: Visualizers,
    #[state]
    direct: Option<Fullscreen>,
    #[state]
    display: Option<Fullscreen>,
    #[state]
    images: Images,
}

/// Brings what [`DisplayPasses`](crate::DisplayPasses) drew over to its
/// target (sRGB-encoded as tone mapping would), and shows a window's: the
/// last block of every frame.
#[derive(Ports, Default)]
pub struct Present {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    /// By view: `None`, its picture is in the target already.
    #[input]
    pub image: In<Vec<Option<HdrImage>>>,
    #[state]
    gpu: Option<Fullscreen>,
}

impl Fullscreen {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("okami tonemap"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<Settings>() as u64),
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("okami tonemap"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("okami tonemap"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("okami tonemap"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { format, pipeline, layout, targets: HashMap::new() }
    }

    /// `image` drawn over all of `into`, which is `name`'s, as `settings` say.
    fn draw(&mut self, gpu: &crate::Gpu, encoder: &mut wgpu::CommandEncoder, name: &str, image: &HdrImage, settings: Settings, into: &wgpu::TextureView) {
        let settings = Settings { encode: settings.encode & u32::from(!self.format.is_srgb()), ..settings };
        let target = self.targets.entry(name.to_owned()).or_insert_with(|| TargetGpu::new(&gpu.device));
        if target.uploaded != Some(settings) {
            gpu.queue.write_buffer(&target.settings, 0, bytemuck::bytes_of(&settings));
            target.uploaded = Some(settings);
        }
        if target.bind_group.as_ref().is_none_or(|(generation, _)| *generation != image.generation) {
            let bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("okami tonemap"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&image.view) },
                    wgpu::BindGroupEntry { binding: 1, resource: target.settings.as_entire_binding() },
                ],
            });
            target.bind_group = Some((image.generation, bind_group));
        }
        let bind_group = &target.bind_group.as_ref().expect("made above").1;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("okami tonemap"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: into,
                depth_slice: None,
                resolve_target: None,
                // SAFETY: the fullscreen triangle writes every pixel, with
                // no blending and no `discard`, before anything reads it.
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn retain(&mut self, targets: &FrameTargets) {
        self.targets.retain(|name, _| targets.get(name).is_some());
    }
}

impl TargetGpu {
    fn new(device: &wgpu::Device) -> Self {
        let settings = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("okami tonemap settings"),
            size: size_of::<Settings>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { settings, uploaded: None, bind_group: None }
    }
}

#[okami_block::block]
impl Block for TonemapPass {
    fn process(&mut self, io: &Io) {
        if let Some(newest) = io.receive(self.chosen).last() {
            self.shown = newest;
        }
        let openness = self.shown.has(visualizers::OCCLUSION);
        let (frame, targets, hdr) = (io.read(self.frame), io.read(self.target), io.read(self.hdr));
        let mut out = io.write(self.image);
        out.clear();
        let Some(frame) = &*frame else { return };
        let gpu = frame.context.gpu();
        let mut encoder =
            gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami tonemap") });
        for (view, image) in frame.views.iter().zip(hdr.iter()) {
            let (Some(target), Some(image)) = (targets.get(&view.target), image) else {
                out.push(None);
                continue;
            };
            // A gamma of 0 or less (or not a number) would blow up: treated as 1.
            let gamma = if view.gamma > 0.0 { view.gamma } else { 1.0 };
            let settings = Settings {
                scale: view.exposure.exp2(),
                curve: view.tonemap.index(),
                inv_gamma: 1.0 / gamma,
                encode: u32::from(!view.display),
            };
            let (image, settings) = match view.occlusion.as_ref().filter(|_| openness) {
                Some(occlusion) => {
                    let scale = occlusion.size().0 as f32 / target.width.max(1) as f32;
                    let grey = HdrImage { view: occlusion.result().clone(), depth: image.depth.clone(), generation: occlusion.generation() };
                    (grey, Settings { scale, curve: OPENNESS, ..settings })
                }
                None => (image.clone(), settings),
            };
            let image = &image;
            if view.display {
                let over = self.images.of(frame, &view.target, (target.width, target.height), Some(&image.depth));
                let screen = made(&mut self.display, &gpu.device, frame.context.color_format);
                screen.draw(gpu, &mut encoder, &view.target, image, settings, &over.view);
                out.push(Some(over));
            } else {
                let direct = made(&mut self.direct, &gpu.device, frame.context.output_format);
                direct.draw(gpu, &mut encoder, &view.target, image, settings, &target.view);
                out.push(None);
            }
        }
        gpu.queue.submit([encoder.finish()]);
        self.direct.iter_mut().chain(&mut self.display).for_each(|gpu| gpu.retain(&targets));
        self.images.retain(|name| targets.get(name).is_some());
    }
}

#[okami_block::block]
impl Block for Present {
    fn process(&mut self, io: &Io) {
        let (frame, targets, images) = (io.read(self.frame), io.read(self.target), io.read(self.image));
        let Some(frame) = &*frame else { return };
        let gpu = frame.context.gpu();
        if images.iter().any(Option::is_some) {
            // The colours as they are: only encoded, if the target doesn't.
            let settings = Settings { scale: 1.0, curve: crate::Tonemap::None.index(), inv_gamma: 1.0, encode: 1 };
            let copy = made(&mut self.gpu, &gpu.device, frame.context.output_format);
            let mut encoder =
                gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami present") });
            for (view, image) in frame.views.iter().zip(images.iter()) {
                let (Some(target), Some(image)) = (targets.get(&view.target), image) else { continue };
                copy.draw(gpu, &mut encoder, &view.target, image, settings, &target.view);
            }
            gpu.queue.submit([encoder.finish()]);
            copy.retain(&targets);
        }

        // The window's texture, presented once every view is drawn.
        for (_, target) in targets.iter() {
            if let Some(texture) = target.present.lock().unwrap_or_else(|p| p.into_inner()).take() {
                gpu.queue.present(texture);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::naga;

    /// The shader parses and validates, its entry points are there, and
    /// `Settings` is the size the shader expects.
    #[test]
    fn shader_validates() {
        let module = naga::front::wgsl::parse_str(SHADER).map_err(|e| e.emit_to_string(SHADER)).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .map_err(|e| e.emit_to_string(SHADER))
            .unwrap();
        for entry in ["vs_main", "fs_main"] {
            assert!(module.entry_points.iter().any(|e| e.name == entry), "{entry}");
        }
        let settings = module.types.iter().find(|(_, t)| t.name.as_deref() == Some("Settings")).expect("Settings");
        assert_eq!(settings.1.inner.size(module.to_ctx()), size_of::<Settings>() as u32);
    }
}
