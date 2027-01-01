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

/// How many samples a pixel can be asked to have with [`Antialiasing::Msaa`].
pub const MSAA_SAMPLES: [u32; 3] = [2, 4, 8];

/// The one number every GPU has (WebGPU promises 1 and 4, nothing else).
const ALWAYS: u32 = 4;

/// How edges are smoothed: `[antialiasing]` in the project's
/// `config/render.toml`, or a profile's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct AntialiasingSettings {
    pub mode: Antialiasing,
    /// With [`Antialiasing::Msaa`], how many samples a pixel is drawn with:
    /// one of [`MSAA_SAMPLES`]. Where the GPU hasn't got it, the next lower
    /// it has; 4 in place of 2, and always in the browser.
    #[serde(deserialize_with = "samples")]
    pub samples: u32,
}

impl Default for AntialiasingSettings {
    fn default() -> Self {
        Self::new(Antialiasing::None)
    }
}

impl AntialiasingSettings {
    pub const fn new(mode: Antialiasing) -> Self {
        Self { mode, samples: ALWAYS }
    }

    /// MSAA with `samples` samples a pixel (one of [`MSAA_SAMPLES`]).
    pub const fn msaa(samples: u32) -> Self {
        Self { mode: Antialiasing::Msaa, samples }
    }
}

/// A number of samples there is: a settings file with another is refused, as
/// one with an unknown mode is.
fn samples<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let samples = <u32 as serde::Deserialize>::deserialize(deserializer)?;
    if MSAA_SAMPLES.contains(&samples) {
        Ok(samples)
    } else {
        Err(serde::de::Error::custom(format!("samples = {samples}: MSAA has 2, 4 or 8 samples a pixel")))
    }
}

/// The numbers of samples a GPU can draw the picture with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SampleCounts([bool; MSAA_SAMPLES.len()]);

impl SampleCounts {
    /// `gpu`'s, for images of each of `formats` drawn into together.
    pub(crate) fn of(gpu: &crate::Gpu, formats: [wgpu::TextureFormat; 2]) -> Self {
        // (Without the feature the device refuses all but what WebGPU
        // promises, whatever the GPU itself could do.)
        let more = gpu.device.features().contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
        let flags = formats.map(|format| gpu.adapter.get_texture_format_features(format).flags);
        Self(MSAA_SAMPLES.map(|n| n == ALWAYS || more && flags.iter().all(|flags| flags.sample_count_supported(n))))
    }

    /// As many as were `wanted`, or the next lower number there is; or else
    /// [`ALWAYS`]: smoother than asked for, not jagged.
    pub(crate) fn nearest(self, wanted: u32) -> u32 {
        let there = MSAA_SAMPLES.into_iter().zip(self.0).filter(|&(n, has)| has && n <= wanted);
        there.map(|(n, _)| n).max().unwrap_or(ALWAYS)
    }
}

/// Something made once per number of samples a pixel the image drawn into can
/// have: 1, or one of [`MSAA_SAMPLES`].
#[derive(Debug, Clone, Default)]
pub(crate) struct BySamples<T>([T; 1 + MSAA_SAMPLES.len()]);

impl<T> BySamples<T> {
    /// (1, 2, 4, 8 are 2 to the power of their places.)
    fn index(samples: u32) -> usize {
        (samples.max(1).ilog2() as usize).min(MSAA_SAMPLES.len())
    }

    pub(crate) fn get(&self, samples: u32) -> &T {
        &self.0[Self::index(samples)]
    }

    pub(crate) fn get_mut(&mut self, samples: u32) -> &mut T {
        &mut self.0[Self::index(samples)]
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
    /// Each pixel drawn with several samples
    /// ([`samples`](AntialiasingSettings::samples)), which are then averaged: the outlines of geometry are right, and nothing gets
    /// softer. Not for edges a shader makes (a cut-out's, a highlight's);
    /// costs memory (12 bytes a pixel for each
    /// sample) and bandwidth.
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
            assert_eq!(toml::to_string(&settings).unwrap(), format!("{text}samples = 4\n"));
        }
        assert!(toml::from_str::<AntialiasingSettings>("mode = \"ssaa\"").is_err());
    }

    #[test]
    fn samples_are_2_4_or_8() {
        for n in MSAA_SAMPLES {
            let settings = toml::from_str::<AntialiasingSettings>(&format!("mode = \"msaa\"\nsamples = {n}\n")).unwrap();
            assert_eq!(settings, AntialiasingSettings::msaa(n));
        }
        for wrong in ["0", "1", "3", "16", "-4", "\"4\""] {
            assert!(toml::from_str::<AntialiasingSettings>(&format!("samples = {wrong}")).is_err(), "{wrong}");
        }
    }

    /// What a GPU hasn't got is the next lower number, never none at all.
    #[test]
    fn the_nearest_number_of_samples_is_found() {
        let nearest = |has| MSAA_SAMPLES.map(|n| SampleCounts(has).nearest(n));
        assert_eq!(nearest([true, true, true]), [2, 4, 8]);
        assert_eq!(nearest([true, true, false]), [2, 4, 4]);
        assert_eq!(nearest([false, true, true]), [4, 4, 8]);
        assert_eq!(nearest([false, true, false]), [4, 4, 4]);
    }

    #[test]
    fn each_number_of_samples_has_its_own() {
        let mut by = BySamples::<u32>::default();
        for n in [1, 2, 4, 8] {
            *by.get_mut(n) = n;
        }
        assert_eq!([1, 2, 4, 8].map(|n| *by.get(n)), [1, 2, 4, 8]);
    }
}
