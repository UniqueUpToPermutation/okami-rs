//! [`DrawList`]: a kind's draws this frame, prepared once by its prep block
//! ([`MeshPrep`](crate::MeshPrep), ...) for every pass that draws it
//! (design/render-passes.md §2).
//!
//! A list is what a render bundle would record, kept as commands instead:
//! the pipelines, bind groups, buffers and draw calls, in order. Each pass
//! a kind takes part in is a sub-block of the kind's renderer
//! (design/render-passes.md P5): it binds that pass's globals (its camera)
//! at group 0 and replays the list as one [`Variant`] of every material's
//! shader, into the shadow map (`draw_shadow`) or into a [`PassBundle`]
//! ([`record`]) that the pass block plays in its render pass. Nothing in a
//! list depends on a camera: instances carry object → world matrices. What
//! a camera sees does: each draw has its instances per view (`Visible`,
//! docs/design/visibility.md), and a pass replays its view's.

use std::{ops::Range, sync::Arc};

use okami_block::Tag;
use okami_ecs::Entity;

use wgpu::util::RenderEncoder;

use crate::{Variant, backend::Pipelines, frame::FrameInfo, instancing::ViewRanges};

/// What an instance's `entity` holds (and the ID pass writes) for `entity`:
/// its index + 1, so 0 is nothing. Generations stay out of shaders.
pub(crate) fn entity_id(entity: Entity) -> u32 {
    entity.index().wrapping_add(1)
}

/// The tags of the prep blocks' outputs, in draw order: the passes
/// request each.
pub const SKY_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::sky");
pub const MESH_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::mesh");
pub const SKINNED_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::skinned");
pub const SPRITE_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::sprite");
pub const TEXT_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::text");
/// The debug drawing's (design/debug-draw.md): the colour pass draws it last.
pub const DEBUG_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::debug");

/// One kind's draws this frame, as commands to replay in a pass. Empty:
/// nothing to draw. Its GPU objects are reference-counted handles, so a
/// list is cheap to hold.
#[derive(Clone, Debug, Default)]
pub struct DrawList {
    commands: Vec<Command>,
    /// It writes every pixel (an opaque sky that never `discard`s): the
    /// target needn't be cleared.
    pub(crate) covers_target: bool,
}

/// What a pass does, in order. Group 0 is never set: it's the pass's.
#[derive(Clone, Debug)]
enum Command {
    /// A material's pipelines from here on: the pass picks its variant.
    Pipeline(Arc<Pipelines>),
    /// A pipeline of the renderer's own (debug drawing): only the main
    /// pass draws with it.
    Fixed(wgpu::RenderPipeline),
    BindGroup { index: u32, group: wgpu::BindGroup },
    VertexBuffer { slot: u32, buffer: wgpu::Buffer },
    /// 32-bit indices.
    IndexBuffer { buffer: wgpu::Buffer },
    DrawIndexed { indices: Range<u32>, instances: ViewRanges },
    Draw { vertices: Range<u32>, instances: ViewRanges },
}

impl DrawList {
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// How many instances a pass drawing `view` draws (all its draws'),
    /// for statistics and tests.
    pub fn instances(&self, view: usize) -> u32 {
        self.commands
            .iter()
            .map(|c| match c {
                Command::DrawIndexed { instances, .. } | Command::Draw { instances, .. } => instances.get(view).len() as u32,
                _ => 0,
            })
            .sum()
    }

    /// Empty it for this frame's draws (keeping its memory).
    pub(crate) fn clear(&mut self) {
        self.commands.clear();
        self.covers_target = false;
    }

    /// Draw with a material's `pipelines` from here on.
    pub(crate) fn pipeline(&mut self, pipelines: &Arc<Pipelines>) {
        self.commands.push(Command::Pipeline(pipelines.clone()));
    }

    /// Draw with `pipeline` from here on, in the colour pass only (other
    /// passes skip what follows, until the next pipeline).
    pub(crate) fn fixed_pipeline(&mut self, pipeline: &wgpu::RenderPipeline) {
        self.commands.push(Command::Fixed(pipeline.clone()));
    }

    /// Bind `group` at `index` (never 0: the pass's).
    pub(crate) fn bind_group(&mut self, index: u32, group: &wgpu::BindGroup) {
        debug_assert!(index != 0, "group 0 is the pass's globals");
        self.commands.push(Command::BindGroup { index, group: group.clone() });
    }

    pub(crate) fn vertex_buffer(&mut self, slot: u32, buffer: &wgpu::Buffer) {
        self.commands.push(Command::VertexBuffer { slot, buffer: buffer.clone() });
    }

    pub(crate) fn index_buffer(&mut self, buffer: &wgpu::Buffer) {
        self.commands.push(Command::IndexBuffer { buffer: buffer.clone() });
    }

    /// `instances`: per view ([`ViewRanges`]), or one range for every view.
    pub(crate) fn draw_indexed(&mut self, indices: Range<u32>, instances: impl Into<ViewRanges>) {
        self.commands.push(Command::DrawIndexed { indices, instances: instances.into() });
    }

    /// `instances`: per view ([`ViewRanges`]), or one range for every view.
    pub(crate) fn draw(&mut self, vertices: Range<u32>, instances: impl Into<ViewRanges>) {
        self.commands.push(Command::Draw { vertices, instances: instances.into() });
    }

    /// Replay it into `pass` (a render pass or a bundle's encoder: both
    /// are wgpu's `RenderEncoder`), whose group 0 (the globals) is bound
    /// already, each material drawn as `variant`, each draw's instances
    /// `view` sees. A material without the variant (the sky's, for any but
    /// the main one) draws nothing.
    pub(crate) fn replay<'a>(&'a self, pass: &mut impl RenderEncoder<'a>, variant: Variant, view: usize) {
        let mut drawing = false;
        for command in &self.commands {
            match command {
                Command::Pipeline(pipelines) => {
                    let pipeline = pipelines.get(variant);
                    drawing = pipeline.is_some();
                    if let Some(pipeline) = pipeline {
                        pass.set_pipeline(pipeline);
                    }
                }
                Command::Fixed(pipeline) => {
                    drawing = variant == Variant::Main;
                    if drawing {
                        pass.set_pipeline(pipeline);
                    }
                }
                Command::DrawIndexed { .. } | Command::Draw { .. } if !drawing => {}
                Command::BindGroup { index, group } => pass.set_bind_group(*index, Some(group), &[]),
                Command::VertexBuffer { slot, buffer } => pass.set_vertex_buffer(*slot, Some(buffer.slice(..))),
                Command::IndexBuffer { buffer } => pass.set_index_buffer(buffer.slice(..), wgpu::IndexFormat::Uint32),
                Command::DrawIndexed { indices, instances } => {
                    let instances = instances.get(view);
                    if !instances.is_empty() {
                        pass.draw_indexed(indices.clone(), 0, instances);
                    }
                }
                Command::Draw { vertices, instances } => {
                    let instances = instances.get(view);
                    if !instances.is_empty() {
                        pass.draw(vertices.clone(), instances);
                    }
                }
            }
        }
    }
}

/// One kind's draws in one pass this frame, recorded by the kind's
/// sub-block for that pass (its colour or ID pass) as a render bundle per
/// view ([`FrameInfo::views`]): the pass block ([`ColorPass`](crate::ColorPass),
/// [`IdPass`](crate::IdPass)) plays the kinds' bundles for a view in its
/// render pass, in draw order. A bundle only plays into a pass with the
/// formats it was recorded for, so each pass's sub-block records its own.
#[derive(Clone, Debug, Default)]
pub struct PassBundle {
    /// By view: `None`, nothing to draw in it.
    pub(crate) views: Vec<Option<wgpu::RenderBundle>>,
    /// It writes every pixel (the sky): the target needn't be cleared.
    pub(crate) covers_target: bool,
}

impl PassBundle {
    /// The bundle for view `view`, if it draws anything there.
    pub(crate) fn view(&self, view: usize) -> Option<&wgpu::RenderBundle> {
        self.views.get(view).and_then(Option::as_ref)
    }
}

/// `list` recorded as a bundle per view, for a pass drawing `variant` into
/// a `color_format` image with the context's depth buffer, through each
/// view's globals (its camera at group 0): what its camera's frustum sees.
/// `only`: record just that view (the ID pass's).
pub(crate) fn record(
    frame: &FrameInfo,
    list: &DrawList,
    variant: Variant,
    color_format: wgpu::TextureFormat,
    label: &str,
    only: Option<usize>,
) -> PassBundle {
    if list.is_empty() {
        return PassBundle::default();
    }
    let device = &frame.context.gpu().device;
    let views = frame
        .views
        .iter()
        .enumerate()
        .map(|(i, view)| {
            if only.is_some_and(|only| only != i) {
                return None;
            }
            let mut encoder = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                label: Some(label),
                color_formats: &[Some(color_format)],
                depth_stencil: Some(wgpu::RenderBundleDepthStencil {
                    format: frame.context.depth_format,
                    depth_read_only: false,
                    stencil_read_only: true,
                }),
                sample_count: 1,
                multiview: None,
            });
            encoder.set_bind_group(0, Some(&view.globals), &[]);
            list.replay(&mut encoder, variant, view.frustum);
            Some(encoder.finish(&wgpu::RenderBundleDescriptor { label: Some(label) }))
        })
        .collect();
    PassBundle { views, covers_target: list.covers_target }
}
