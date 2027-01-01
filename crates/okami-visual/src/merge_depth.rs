//! A layer that starts with fresh depth (`depth = "clear"`: a weapon) gets a
//! depth buffer of its own where the scene's is still wanted afterwards, by
//! effects: fog needs how far away what's *seen* at each pixel is. Once the
//! layer is drawn, its depth is stamped into the scene's where it drew
//! something ([`MergeDepth::merge`]; with MSAA the scene's own too, from its
//! samples; docs/design/render-stack.md §5).

use std::collections::HashMap;

use glam::{DMat2, DVec2, Mat4};

use crate::{context::RenderContext, target::FrameTargets};

/// A depth buffer to stamp.
pub(crate) struct Stamp<'a> {
    pub depth: &'a wgpu::TextureView,
    /// It was drawn through.
    pub lens: &'a Mat4,
    /// It has several samples a pixel: the first is taken (an average would
    /// be a distance at which there's nothing).
    pub multisampled: bool,
    /// Instead of what's there, not over it.
    pub afresh: bool,
}

/// CPU mirror of `to_scene` in `merge_depth.wgsl`: two rows.
type ToScene = [f32; 4];

/// What turns a depth through the lens `layer` into the depth, through the
/// lens `scene`, of something as far in front of the camera (both view space
/// -> clip space): `(z, w)` of `(depth, 1)`. Only distance matters, so a lens is the 2 × 2 of
/// its matrix that takes `(view z, 1)` to `(z, w)`.
fn to_scene(layer: &Mat4, scene: &Mat4) -> ToScene {
    let lens = |m: &Mat4| {
        let m = m.as_dmat4();
        DMat2::from_cols(DVec2::new(m.z_axis.z, m.z_axis.w), DVec2::new(m.w_axis.z, m.w_axis.w))
    };
    let both = lens(scene) * lens(layer).inverse();
    // (Only their ratio counts: kept near 1 for f32.)
    let both = both * both.to_cols_array().iter().fold(0.0f64, |most, v| most.max(v.abs())).max(f64::MIN_POSITIVE).recip();
    let rows = both.transpose().to_cols_array();
    rows.map(|v| v as f32)
}

/// The layers' own depth buffers, and what stamps them into the scene's.
#[derive(Default)]
pub(crate) struct MergeDepth {
    gpu: Option<MergeGpu>,
    /// A target's, by name, made again when its size (or how many samples a
    /// pixel has) changes.
    depths: HashMap<String, ((u32, u32, u32), wgpu::TextureView)>,
    /// This frame's lenses, a stretch each.
    lenses: Vec<u8>,
}

struct MergeGpu {
    /// From one sample a pixel, from several.
    pipelines: [Option<MergePipeline>; 2],
    lenses: wgpu::Buffer,
    /// How far apart they are in it.
    stride: usize,
}

struct MergePipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl MergeDepth {
    /// A new frame, of at most `merges`.
    pub(crate) fn begin(&mut self, context: &RenderContext, merges: usize) {
        self.lenses.clear();
        if merges == 0 {
            return;
        }
        let device = &context.gpu().device;
        let stride = size_of::<ToScene>().next_multiple_of(device.limits().min_uniform_buffer_offset_alignment as usize);
        let size = (merges * stride) as u64;
        let buffer = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("okami layer lenses"),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        match &mut self.gpu {
            None => self.gpu = Some(MergeGpu { pipelines: [None, None], lenses: buffer(), stride }),
            Some(gpu) if gpu.lenses.size() < size => gpu.lenses = buffer(),
            Some(_) => {}
        }
    }

    /// `target`'s own depth buffer for layers, `size` big, with `samples` a pixel.
    pub(crate) fn depth(&mut self, context: &RenderContext, target: &str, size: (u32, u32), samples: u32) -> wgpu::TextureView {
        let size = (size.0.max(1), size.1.max(1), samples);
        if let Some((had, depth)) = self.depths.get(target)
            && *had == size
        {
            return depth.clone();
        }
        let texture = context.gpu().device.create_texture(&wgpu::TextureDescriptor {
            label: Some("okami layer depth"),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: context.depth_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth = texture.create_view(&Default::default());
        self.depths.insert(target.to_owned(), (size, depth.clone()));
        depth
    }

    /// Stamp `from` into `into`, the scene's, through the lens `scene`.
    pub(crate) fn merge(
        &mut self,
        context: &RenderContext,
        encoder: &mut wgpu::CommandEncoder,
        from: Stamp<'_>,
        (into, scene): (&wgpu::TextureView, &Mat4),
    ) {
        let Some(gpu) = &mut self.gpu else { return };
        let offset = self.lenses.len();
        if (offset + gpu.stride) as u64 > gpu.lenses.size() {
            return; // (never: `begin` was told how many)
        }
        self.lenses.extend_from_slice(bytemuck::bytes_of(&to_scene(from.lens, scene)));
        self.lenses.resize(offset + gpu.stride, 0);
        let merge = gpu.pipelines[usize::from(from.multisampled)].get_or_insert_with(|| MergePipeline::new(context, from.multisampled));
        let bind_group = context.gpu().device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("okami merge depth"),
            layout: &merge.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(from.depth) },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &gpu.lenses,
                        offset: offset as u64,
                        size: wgpu::BufferSize::new(size_of::<ToScene>() as u64),
                    }),
                },
            ],
        });
        let load = if from.afresh { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("okami merge depth"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: into,
                depth_ops: Some(wgpu::Operations { load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&merge.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The frame is recorded: upload its lenses, before it's submitted.
    pub(crate) fn upload(&self, context: &RenderContext) {
        if let Some(gpu) = self.gpu.as_ref().filter(|_| !self.lenses.is_empty()) {
            context.gpu().queue.write_buffer(&gpu.lenses, 0, &self.lenses);
        }
    }

    /// Targets gone: their depth with them.
    pub(crate) fn retain(&mut self, targets: &FrameTargets) {
        self.depths.retain(|name, _| targets.get(name).is_some());
    }
}

impl MergePipeline {
    fn new(context: &RenderContext, multisampled: bool) -> Self {
        let device = &context.gpu().device;
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("okami merge depth"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<ToScene>() as u64),
                    },
                ),
            ],
        });
        let source = include_str!("merge_depth.wgsl");
        // (`textureLoad`'s last argument is then the sample, not the level.)
        let source = if multisampled { source.replace("texture_depth_2d", "texture_depth_multisampled_2d") } else { source.to_owned() };
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("okami merge depth"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("okami merge depth"),
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("okami merge depth"),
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
            // Over whatever is there: the layer is drawn over the scene.
            depth_stencil: Some(wgpu::DepthStencilState {
                format: context.depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, layout }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, Projection};
    use glam::Vec3;

    /// Something as far away through one lens as through another: its depth
    /// is turned into what the other would have given it.
    #[test]
    fn a_distance_stays_the_same_through_another_lens() {
        let scene = Camera { fov_y: 1.1, near: 0.1, far: 80.0, ..Camera::default() };
        let weapon = Camera { fov_y: 0.7, near: 0.01, far: 20.0, ..Camera::default() };
        let flat = Camera { projection: Projection::Orthographic, height: 5.0, near: 0.0, far: 30.0, ..Camera::default() };
        let depth = |lens: &Mat4, distance: f32| lens.project_point3(Vec3::new(0.0, 0.0, -distance)).z;
        for (layer, over) in [(&weapon, &scene), (&flat, &scene), (&weapon, &flat), (&scene, &scene)] {
            let (layer, over) = (layer.projection(1.5), over.projection(1.5));
            let [a, b, c, d] = to_scene(&layer, &over);
            for distance in [0.15, 0.5, 2.0, 15.0] {
                let from = depth(&layer, distance);
                let (got, want) = ((a * from + b) / (c * from + d), depth(&over, distance));
                assert!((got - want).abs() < 2e-5, "{distance}: {got}, not {want}");
            }
        }
    }
}
