//! Smoothing the staircases along edges (docs/design/antialiasing.md):
//! [`AntialiasingSettings`], the project's choice of how, and [`Fxaa`], the
//! one that works on the finished picture. MSAA has no block of its own: the
//! passes before `post` draw into an image with several samples a pixel
//! ([`HdrPasses`](crate::HdrPasses)).

use std::collections::HashMap;

use okami_block::{Block, In, Io, Out, Ports};

use crate::{
    RenderContext,
    frame::{FRAME, FrameInfo},
    hdr_passes::{HdrImage, Images},
    target::{FrameTargets, TARGET},
};

/// How many samples a pixel has with [`Antialiasing::Msaa`]: the one number
/// every GPU has (WebGPU promises 1 and 4, nothing else).
pub const MSAA_SAMPLES: u32 = 4;

/// How edges are smoothed: `[antialiasing]` in the project's
/// `config/render.toml`, or a profile's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct AntialiasingSettings {
    pub mode: Antialiasing,
}

impl AntialiasingSettings {
    pub const fn new(mode: Antialiasing) -> Self {
        Self { mode }
    }
}

/// The ways there are. In `config/render.toml`: `mode = "fxaa"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Antialiasing {
    /// Edges as drawn: a pixel is one thing or the other.
    #[default]
    None,
    /// Edges found in the finished picture and blended along
    /// ([`Fxaa`]): cheap, whatever is drawn, and smooths edges inside
    /// textures too, so small detail gets a little softer.
    Fxaa,
    /// Each pixel drawn with [`MSAA_SAMPLES`] samples, which are then
    /// averaged: the outlines of geometry are right, and nothing gets
    /// softer. Not for edges a shader makes (a cut-out's, a highlight's);
    /// costs memory (48 bytes a pixel) and bandwidth.
    Msaa,
}

impl Antialiasing {
    /// Each, in the order an editor offers them.
    pub const ALL: [Self; 3] = [Self::None, Self::Fxaa, Self::Msaa];

    /// Its name in a settings file.
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Fxaa => "fxaa",
            Self::Msaa => "msaa",
        }
    }

    /// How many samples a pixel of the HDR picture is drawn with.
    pub(crate) fn samples(self) -> u32 {
        if self == Self::Msaa { MSAA_SAMPLES } else { 1 }
    }
}

const SHADER: &str = include_str!("fxaa.wgsl");

/// Smooths jagged edges in the finished picture (FXAA).
///
/// In Parallel, right after tone mapping, in the views whose settings ask
/// for it ([`Antialiasing::Fxaa`]): one fullscreen triangle that looks for
/// edges in how bright the screen's colours are, and blends each pixel on
/// one with its neighbour across it, by how near the end of its stair it is.
/// Before the effects over the screen's colours (film grain isn't edges) and
/// the passes after `post` (a HUD and the editor's gizmo stay sharp). Input
/// `image`, output `result`: the smoothed picture, or `image` untouched.
#[derive(Ports, Default)]
pub struct Fxaa {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    /// Each view's tone mapped picture, linked by [`RenderParallel`](crate::RenderParallel).
    #[input]
    pub image: In<Vec<Option<HdrImage>>>,
    #[output]
    pub result: Out<Vec<Option<HdrImage>>>,
    #[state]
    images: Images,
    #[state]
    gpu: Option<FxaaGpu>,
}

struct FxaaGpu {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// By target: what's read bound, and which image (its generation) that is.
    bound: HashMap<String, (u64, wgpu::BindGroup)>,
}

#[okami_block::block]
impl Block for Fxaa {
    fn process(&mut self, io: &Io) {
        let (frame, targets, images) = (io.read(self.frame), io.read(self.target), io.read(self.image));
        let mut out = io.write(self.result);
        out.clone_from(&images);
        let Some(frame) = &*frame else { return };
        // (A view that stopped asking gives its image back.)
        let asks = |name: &str| frame.views.iter().find(|v| v.target == name).is_none_or(|v| v.antialiasing == Antialiasing::Fxaa);
        self.images.retain(|name| targets.get(name).is_some() && asks(name));
        if let Some(gpu) = &mut self.gpu {
            gpu.bound.retain(|name, _| targets.get(name).is_some() && asks(name));
        }
        if !frame.views.iter().any(|view| view.antialiasing == Antialiasing::Fxaa) {
            return;
        }
        let context = &frame.context;
        let (device, queue) = (&context.gpu().device, &context.gpu().queue);
        let gpu = self.gpu.get_or_insert_with(|| FxaaGpu::new(context));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami fxaa") });
        for (view, image) in frame.views.iter().zip(out.iter_mut()) {
            let (Antialiasing::Fxaa, Some(from)) = (view.antialiasing, image.clone()) else { continue };
            let into = self.images.of(frame, &view.target, (view.width, view.height), Some(&from.depth));
            gpu.draw(device, &mut encoder, &view.target, (&from, context), &into);
            *image = Some(into);
        }
        queue.submit([encoder.finish()]);
    }
}

impl FxaaGpu {
    fn new(context: &RenderContext) -> Self {
        let device = &context.gpu().device;
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("okami fxaa"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("okami fxaa"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("okami fxaa"),
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("okami fxaa"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            })),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(context.color_format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, layout, bound: HashMap::new() }
    }

    /// `from`, `name`'s picture, smoothed into `into`.
    fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        name: &str,
        (from, context): (&HdrImage, &RenderContext),
        into: &HdrImage,
    ) {
        if self.bound.get(name).is_none_or(|(generation, _)| *generation != from.generation) {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("okami fxaa"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&from.view) },
                    // (Linear, clamped.)
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&context.font_sampler) },
                ],
            });
            self.bound.insert(name.to_owned(), (from.generation, group));
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("okami fxaa"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &into.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // SAFETY: the triangle covers every pixel, with no
                    // blending and no `discard`, before anything reads it.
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
        pass.set_bind_group(0, &self.bound[name].1, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::naga;

    #[test]
    fn shader_validates() {
        let module = naga::front::wgsl::parse_str(SHADER).map_err(|e| e.emit_to_string(SHADER)).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .map_err(|e| e.emit_to_string(SHADER))
            .unwrap();
    }

    #[test]
    fn a_mode_is_written_by_its_name() {
        for mode in Antialiasing::ALL {
            let text = format!("mode = \"{}\"\n", mode.name());
            let settings = AntialiasingSettings::new(mode);
            assert_eq!(toml::from_str::<AntialiasingSettings>(&text).unwrap(), settings);
            assert_eq!(toml::to_string(&settings).unwrap(), text);
        }
        assert!(toml::from_str::<AntialiasingSettings>("mode = \"ssaa\"").is_err());
    }
}
