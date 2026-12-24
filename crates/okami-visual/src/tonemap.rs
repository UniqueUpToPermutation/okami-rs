//! [`TonemapPass`]: the HDR picture, into the target.

use okami_block::{Block, In, Io, Ports};

use crate::{
    frame::{FRAME, FrameInfo},
    color_pass::{HDR, HdrImage},
    target::{FrameTarget, TARGET},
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
    /// [`Tonemap::index`](crate::Tonemap).
    curve: u32,
    /// 1 / the camera's gamma (worked out here: never 0).
    inv_gamma: f32,
    /// 1 when the target isn't sRGB, so the shader encodes itself.
    encode: u32,
}

/// Brings the HDR picture to the target, and shows it: the last block of
/// every frame.
///
/// Last in Parallel, after [`ColorPass`](crate::ColorPass): one fullscreen
/// triangle reading the HDR image (tag [`HDR`]), scaled by the camera's
/// exposure, tone mapped as its [`Tonemap`](crate::Tonemap) says and
/// raised to 1 / its gamma, into the target (sRGB-encoded by the target if
/// it's an sRGB format, else by the shader); then submits
/// and, for a window, presents.
#[derive(Ports, Default)]
pub struct TonemapPass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<Option<FrameTarget>>,
    #[input(requests = HDR)]
    pub hdr: In<Option<HdrImage>>,
    #[state]
    gpu: Option<TonemapGpu>,
}

/// The pipeline, made for the target's format, and what it binds.
struct TonemapGpu {
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    settings: wgpu::Buffer,
    uploaded: Option<Settings>,
    /// Bound to the HDR image of this generation.
    bind_group: Option<(u64, wgpu::BindGroup)>,
}

impl TonemapGpu {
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
        let settings = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("okami tonemap settings"),
            size: size_of::<Settings>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { format, pipeline, layout, settings, uploaded: None, bind_group: None }
    }
}

#[okami_block::block]
impl Block for TonemapPass {
    fn process(&mut self, io: &Io) {
        let (frame, target, hdr) = (io.read(self.frame), io.read(self.target), io.read(self.hdr));
        let (Some(frame), Some(target), Some(hdr)) = (&*frame, &*target, &*hdr) else { return };
        let gpu = frame.context.gpu();
        let format = frame.context.output_format;
        if self.gpu.as_ref().is_none_or(|g| g.format != format) {
            self.gpu = Some(TonemapGpu::new(&gpu.device, format));
        }
        let state = self.gpu.as_mut().expect("made above");

        // A gamma of 0 or less (or not a number) would blow up: treated as 1.
        let gamma = if frame.gamma > 0.0 { frame.gamma } else { 1.0 };
        let settings = Settings {
            scale: frame.exposure.exp2(),
            curve: frame.tonemap.index(),
            inv_gamma: 1.0 / gamma,
            encode: u32::from(!format.is_srgb()),
        };
        if state.uploaded != Some(settings) {
            gpu.queue.write_buffer(&state.settings, 0, bytemuck::bytes_of(&settings));
            state.uploaded = Some(settings);
        }
        if state.bind_group.as_ref().is_none_or(|(generation, _)| *generation != hdr.generation) {
            let bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("okami tonemap"),
                layout: &state.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&hdr.view) },
                    wgpu::BindGroupEntry { binding: 1, resource: state.settings.as_entire_binding() },
                ],
            });
            state.bind_group = Some((hdr.generation, bind_group));
        }
        let bind_group = &state.bind_group.as_ref().expect("made above").1;

        let mut encoder =
            gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami tonemap") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("okami tonemap"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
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
            pass.set_pipeline(&state.pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit([encoder.finish()]);

        if let Some(texture) = target.present.lock().unwrap_or_else(|p| p.into_inner()).take() {
            gpu.queue.present(texture);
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
