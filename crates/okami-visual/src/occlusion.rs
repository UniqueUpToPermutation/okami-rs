//! Ambient occlusion (docs/design/ssao.md): a scene's lit surfaces
//! darkened where what's near is in the light's way, in corners, creases and
//! under things, when its [`Ambient`](crate::Ambient) asks for it.
//!
//! Before the picture is drawn, each kind that fills space draws its depth
//! alone into a view's [`OcclusionTarget`] ([`draw_depth`]), and
//! [`OcclusionPass`] works out from that depth how open each pixel is. Lit
//! shaders read it in `okami_occluded()`. A depth of its own, not the
//! picture's: the passes that draw the picture stay as they were, with as many
//! samples a pixel as they like, and it may be smaller.

use glam::{DMat2, DVec2, Mat4, Vec2};
use okami_block::{Block, In, Io, Out, Ports, Tag};

use crate::{
    Draws, RenderContext, Variant,
    draws::DrawList,
    frame::{FRAME, FrameInfo},
};

/// The tag of [`OcclusionPass`]'s output: the passes that draw the picture
/// wait for it.
pub const OCCLUSION: Tag<bool> = Tag::named("okami_visual::render::occlusion");

/// (how open, how far): filtered by nobody, drawn into everywhere WebGPU is.
pub(crate) const OCCLUSION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

/// How ambient occlusion is worked out: `[occlusion]` in the project's
/// `config/render.toml`, or a profile's. Whether a scene has any is its own to say
/// ([`Ambient::occlusion_radius`](crate::Ambient)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct OcclusionSettings {
    pub quality: OcclusionQuality,
}

/// The qualities there are. In `config/render.toml`: `quality = "high"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OcclusionQuality {
    /// None, whatever a scene asks for: for slow machines.
    Off,
    /// Worked out at half the picture's size each way: thin creases are lost.
    Low,
    /// Two slices of six samples a pixel.
    #[default]
    Medium,
    /// Three slices of eight.
    High,
}

impl OcclusionQuality {
    /// Each, in the order an editor offers them.
    pub const ALL: [Self; 4] = [Self::Off, Self::Low, Self::Medium, Self::High];

    /// Its name in a settings file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// Slices, and steps to either side in each.
    fn samples(self) -> (u32, u32) {
        match self {
            Self::High => (3, 4),
            _ => (2, 3),
        }
    }

    /// The size it's worked out at, for a picture of `size`.
    fn size(self, (width, height): (u32, u32)) -> (u32, u32) {
        let part = if self == Self::Low { 2 } else { 1 };
        (width.div_ceil(part).max(1), height.div_ceil(part).max(1))
    }
}

/// What a scene asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Wanted {
    pub radius: f32,
    pub strength: f32,
    pub quality: OcclusionQuality,
}

/// CPU mirror of `Occlusion` in `occlusion.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    spread: Vec2,
    shift: Vec2,
    lens: [f32; 4],
    radius: f32,
    strength: f32,
    slices: u32,
    steps: u32,
    perspective: u32,
    _pad: [u32; 3],
}

impl Uniform {
    /// Through the lens `projection` (view space -> clip space).
    fn new(projection: &Mat4, wanted: Wanted) -> Self {
        let m = projection.as_dmat4();
        // x_ndc = m.x.x * x / w, and w = -m.z.w * distance + m.w.w: the
        // distance itself in perspective, 1 without.
        let scale = DVec2::new(m.x_axis.x, m.y_axis.y).recip();
        // (z, w) = lens * (view z, 1), turned round: (view z, 1), but for a
        // scale, from (depth, 1).
        let lens = DMat2::from_cols(DVec2::new(m.z_axis.z, m.z_axis.w), DVec2::new(m.w_axis.z, m.w_axis.w)).inverse();
        let lens = lens * lens.to_cols_array().iter().fold(0.0f64, |most, v| most.max(v.abs())).max(f64::MIN_POSITIVE).recip();
        let (slices, steps) = wanted.quality.samples();
        Self {
            spread: (scale * -m.z_axis.w).as_vec2(),
            shift: (scale * m.w_axis.w).as_vec2(),
            lens: lens.transpose().to_cols_array().map(|v| v as f32),
            radius: wanted.radius,
            strength: wanted.strength,
            slices,
            steps,
            perspective: u32::from(m.z_axis.w != 0.0),
            _pad: [0; 3],
        }
    }
}

/// A view's ambient occlusion this frame: the depth the kinds draw into
/// (cleared by [`Frame`](crate::Frame)), and the images it's worked out in.
/// Only where its scene asks for it.
#[derive(Clone, Debug)]
pub struct OcclusionTarget {
    depth: wgpu::TextureView,
    /// Measured, then smoothed down; what shaders read is in the first.
    images: [wgpu::TextureView; 2],
    uniform: wgpu::Buffer,
    size: (u32, u32),
    generation: u64,
}

impl OcclusionTarget {
    /// What shaders read: (how open, how far in front of the camera).
    pub(crate) fn result(&self) -> &wgpu::TextureView {
        &self.images[0]
    }

    /// How big it is: the picture's size, or half.
    pub(crate) fn size(&self) -> (u32, u32) {
        self.size
    }

    /// [`HdrImage`](crate::HdrImage)'s, for showing it.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
}

/// What a view keeps between frames for it.
pub(crate) struct OcclusionGpu {
    uploaded: Option<Uniform>,
    target: OcclusionTarget,
}

impl OcclusionGpu {
    /// That of a view `size` big, kept in `had`: made again when the size
    /// changes (then the answer is `true`: what binds it must be too), and
    /// ready for this frame.
    pub(crate) fn ready(had: &mut Option<Self>, context: &RenderContext, size: (u32, u32), projection: &Mat4, wanted: Wanted) -> bool {
        let size = wanted.quality.size(size);
        let made = had.as_ref().is_none_or(|gpu| gpu.target.size != size);
        if made {
            *had = Some(Self::new(context, size));
        }
        if let Some(gpu) = had {
            let uniform = Uniform::new(projection, wanted);
            if gpu.uploaded.replace(uniform) != Some(uniform) {
                context.gpu().queue.write_buffer(&gpu.target.uniform, 0, bytemuck::bytes_of(&uniform));
            }
            // Submitted before any kind's depth (they wait for this frame).
            crate::shadow::clear_shadow(context.gpu(), std::slice::from_ref(&gpu.target.depth));
        }
        made
    }

    pub(crate) fn target(&self) -> &OcclusionTarget {
        &self.target
    }

    fn new(context: &RenderContext, size: (u32, u32)) -> Self {
        let device = &context.gpu().device;
        let texture = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let target = OcclusionTarget {
            depth: texture("okami occlusion depth", context.depth_format),
            images: [texture("okami occlusion", OCCLUSION_FORMAT), texture("okami occlusion (smoothed across)", OCCLUSION_FORMAT)],
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("okami occlusion settings"),
                size: size_of::<Uniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            size,
            generation: crate::hdr_passes::next_generation(),
        };
        Self { uploaded: None, target }
    }
}

/// Draw what's opaque of `list` into each view's occlusion depth, where it has
/// one: depth only, through its camera, what the first layer sees. `Frame`
/// cleared it, so every kind adds to it, in any order. Whether it drew.
pub(crate) fn draw_depth(frame: &FrameInfo, list: &DrawList, label: &str) -> bool {
    let mut views = frame.views.iter().filter_map(|view| Some((view.occlusion.as_ref()?, view.frustum))).peekable();
    if views.peek().is_none() || list.is_empty() {
        return false;
    }
    let gpu = frame.context.gpu();
    let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
    for (target, frustum) in views {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &frame.frustums[frustum].globals, &[]);
        list.replay(&mut pass, Variant::Coverage, Some(Draws::Opaque), frustum, 1);
    }
    gpu.queue.submit([encoder.finish()]);
    true
}

/// Works out how much of the light round it reaches each pixel, for corners and creases to be darker.
///
/// In Parallel, in the views whose scene asks for it
/// ([`Ambient::occlusion_radius`](crate::Ambient)): once every kind that takes
/// part has drawn its depth, three fullscreen triangles: one that measures it
/// (GTAO: how high what's round each pixel rises), two that smooth out its
/// noise, across and down, within each surface. Lit shaders read the result
/// (`okami_occluded()`), so the passes that draw the picture wait for output `drawn`.
#[derive(Ports, Default)]
pub struct OcclusionPass {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    /// Each kind's depth is drawn.
    #[input(requests = crate::static_mesh::MESH_OCCLUSION)]
    pub meshes: In<bool>,
    #[input(requests = crate::skinned_mesh::SKINNED_OCCLUSION)]
    pub skinned: In<bool>,
    #[input(requests = crate::terrain::TERRAIN_OCCLUSION)]
    pub terrain: In<bool>,
    #[output(provides = OCCLUSION)]
    pub drawn: Out<bool>,
    #[state]
    gpu: Option<PassGpu>,
}

struct PassGpu {
    scene_layout: wgpu::BindGroupLayout,
    image_layout: wgpu::BindGroupLayout,
    /// Measure, across, down.
    pipelines: [wgpu::RenderPipeline; 3],
}

#[okami_block::block]
impl Block for OcclusionPass {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let Some(frame) = frame.as_ref().filter(|frame| frame.views.iter().any(|v| v.occlusion.is_some())) else {
            *io.write(self.drawn) = false;
            return;
        };
        let device = &frame.context.gpu().device;
        let gpu = self.gpu.get_or_insert_with(|| PassGpu::new(device));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami occlusion") });
        for target in frame.views.iter().filter_map(|view| view.occlusion.as_ref()) {
            gpu.draw(device, &mut encoder, target);
        }
        frame.context.gpu().queue.submit([encoder.finish()]);
        *io.write(self.drawn) = true;
    }
}

impl PassGpu {
    fn new(device: &wgpu::Device) -> Self {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None };
        let texture = |sample_type| wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries })
        };
        let scene_layout = layout(
            "okami occlusion depth",
            &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<Uniform>() as u64),
                    },
                ),
                entry(1, texture(wgpu::TextureSampleType::Depth)),
            ],
        );
        let image_layout = layout("okami occlusion image", &[entry(0, texture(wgpu::TextureSampleType::Float { filterable: false }))]);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("okami occlusion"),
            source: wgpu::ShaderSource::Wgsl(include_str!("occlusion.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("okami occlusion"),
            bind_group_layouts: &[Some(&scene_layout), Some(&image_layout)],
            immediate_size: 0,
        });
        // (Measuring reads no image.)
        let measure_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("okami occlusion"),
            bind_group_layouts: &[Some(&scene_layout)],
            immediate_size: 0,
        });
        let pipelines = [("fs_occlusion", &measure_layout), ("fs_across", &pipeline_layout), ("fs_down", &pipeline_layout)].map(|(entry, layout)| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(OCCLUSION_FORMAT.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        Self { scene_layout, image_layout, pipelines }
    }

    fn draw(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, target: &OcclusionTarget) {
        let scene = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("okami occlusion depth"),
            layout: &self.scene_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: target.uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&target.depth) },
            ],
        });
        let [result, across] = &target.images;
        // From nothing, from the first, from the second: back in the first.
        let steps = [(None, result), (Some(result), across), (Some(across), result)];
        for (pipeline, (from, into)) in self.pipelines.iter().zip(steps) {
            let from = from.map(|from| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("okami occlusion image"),
                    layout: &self.image_layout,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(from) }],
                })
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("okami occlusion"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: into,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &scene, &[]);
            if let Some(from) = &from {
                pass.set_bind_group(1, from, &[]);
            }
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, Projection};
    use glam::Vec3;

    /// A point seen through a lens is found again from its place on the
    /// picture and its depth, as the shader does.
    #[test]
    fn a_point_is_found_again_from_its_depth() {
        let wanted = Wanted { radius: 1.0, strength: 1.0, quality: OcclusionQuality::Medium };
        let wide = Camera { fov_y: 1.1, near: 0.1, far: 80.0, ..Camera::default() };
        let flat = Camera { projection: Projection::Orthographic, height: 5.0, near: 0.0, far: 30.0, ..Camera::default() };
        for (lens, perspective) in [(wide, 1), (flat, 0)] {
            let lens = lens.projection(1.5);
            let uniform = Uniform::new(&lens, wanted);
            assert_eq!(uniform.perspective, perspective);
            for point in [Vec3::new(0.3, -0.2, -0.7), Vec3::new(-1.0, 2.0, -12.0)] {
                let ndc = lens.project_point3(point);
                let [a, b, c, d] = uniform.lens;
                let distance = -(a * ndc.z + b) / (c * ndc.z + d);
                let at = ndc.truncate() * (uniform.spread * distance + uniform.shift);
                assert!((at.extend(-distance) - point).length() < 1e-3, "{at} {distance}, not {point}");
            }
        }
    }

    #[test]
    fn low_is_half_the_size() {
        assert_eq!(OcclusionQuality::Low.size((1281, 720)), (641, 360));
        assert_eq!(OcclusionQuality::High.size((0, 720)), (1, 720));
    }
}
