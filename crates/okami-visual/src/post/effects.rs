//! [`PostEffects`]: a view's effects, drawn over its picture.

use okami_asset::ShaderKind;
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::Assets;

use crate::{
    MaterialBackend, Variant,
    frame::{FRAME, FrameInfo},
    hdr_passes::{HdrImage, Images},
    target::{FrameTargets, TARGET},
};

/// Draws post-processing: each view's effects ([`PostProcess`](crate::PostProcess)),
/// one after another, over its whole picture.
///
/// In Parallel, twice in the render workstream: before tone mapping the
/// effects over light, after it those over the screen's colours
/// (`after_tonemap`). Each reads the picture the one before made (input
/// `image`) and what's how far away (its depth), and draws into another
/// image, the two taking turns. Output `result`: the last one's picture, or
/// `image` untouched where the view has no effect whose material is loaded.
#[derive(Ports, Default)]
pub struct PostEffects {
    /// Those over the screen's colours, not over light.
    after_tonemap: bool,
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    /// Each view's picture, linked by [`RenderParallel`](crate::RenderParallel).
    #[input]
    pub image: In<Vec<Option<HdrImage>>>,
    #[output]
    pub result: Out<Vec<Option<HdrImage>>>,
    /// Each target's other image.
    #[state]
    images: Images,
    /// The effects' own values, a stretch each.
    #[state]
    values: Option<wgpu::Buffer>,
}

impl PostEffects {
    /// Those before tone mapping.
    pub fn over_light() -> Self {
        Self::default()
    }

    /// Those after it.
    pub fn over_screen() -> Self {
        Self { after_tonemap: true, ..Self::default() }
    }
}

#[okami_block::block]
impl Block for PostEffects {
    fn process(&mut self, io: &Io) {
        let (frame, targets, images) = (io.read(self.frame), io.read(self.target), io.read(self.image));
        let mut out = io.write(self.result);
        out.clone_from(&images);
        self.images.retain(|name| targets.get(name).is_some());
        let Some(frame) = &*frame else { return };
        let materials = io.read(self.materials);
        let materials = materials.view();
        let (gpu, context) = (frame.context.gpu(), &frame.context);

        // What's drawn, and its own values, aligned to be bound apart.
        let alignment = gpu.device.limits().min_storage_buffer_offset_alignment as usize;
        let mut bytes = Vec::new();
        let mut drawn = Vec::new();
        for (v, view) in frame.views.iter().enumerate().filter(|&(v, _)| images.get(v).is_some_and(Option::is_some)) {
            for effect in view.effects.iter().filter(|e| e.after_tonemap == self.after_tonemap) {
                let Some(material) = materials.get(effect.material).filter(|m| m.kind == ShaderKind::Post) else { continue };
                bytes.resize(bytes.len().next_multiple_of(alignment), 0);
                let start = bytes.len();
                material.pack_instance(&effect.values, &mut bytes);
                drawn.push((v, material, start..bytes.len()));
            }
        }
        if drawn.is_empty() {
            return;
        }
        let buffer = match &self.values {
            Some(buffer) if buffer.size() >= bytes.len() as u64 => buffer,
            _ => self.values.insert(gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("okami post values"),
                size: bytes.len().next_power_of_two() as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })),
        };
        gpu.queue.write_buffer(buffer, 0, &bytes);

        let mut encoder =
            gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami post") });
        let mut at = drawn.into_iter().peekable();
        while let Some(&(v, ..)) = at.peek() {
            let (view, Some(mut from)) = (&frame.views[v], out[v].clone()) else { break };
            let mut into = self.images.of(frame, &view.target, (view.width, view.height), Some(&from.depth));
            while let Some((_, material, values)) = at.next_if(|next| next.0 == v) {
                let picture = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("okami picture"),
                    layout: &context.picture_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&from.view) },
                        // (Linear, clamped.)
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&context.font_sampler) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&from.depth) },
                    ],
                });
                let values = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("okami post values"),
                    layout: &context.instance_params_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer,
                            offset: values.start as u64,
                            size: wgpu::BufferSize::new(values.len() as u64),
                        }),
                    }],
                });
                let load = if material.discards {
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                } else {
                    // SAFETY: the triangle covers every pixel, with no
                    // blending and no `discard`, before anything reads it.
                    wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("okami post"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &into.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(material.pipelines.get(Variant::Main, 1).expect("always made"));
                pass.set_bind_group(0, &frame.frustums[view.frustum].globals, &[]);
                pass.set_bind_group(1, &material.bind_group, &[]);
                pass.set_bind_group(2, &picture, &[]);
                pass.set_bind_group(3, &values, &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                // The next reads what this one drew; what this one read is
                // free (the block before is done with it).
                std::mem::swap(&mut from, &mut into);
            }
            out[v] = Some(from);
        }
        gpu.queue.submit([encoder.finish()]);
    }
}
