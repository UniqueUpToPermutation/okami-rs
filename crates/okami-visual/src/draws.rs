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

use crate::antialiasing::BySamples;
use crate::{Fade, RenderContext, Variant, backend::Pipelines, frame::FrameInfo, instancing::ViewRanges, stack::Draws};

/// What an instance's `entity` holds (and the ID pass writes) for `entity`:
/// its index + 1, so 0 is nothing. Generations stay out of shaders. 24 bits
/// of it: the high byte is for how much of it is drawn ([`faded_id`]).
pub(crate) fn entity_id(entity: Entity) -> u32 {
    entity.index().wrapping_add(1) & 0xff_ffff
}

/// [`entity_id`], drawn only as much as `fade` says (by a material's
/// [`fading`](Pipelines::fading) pipelines).
pub(crate) fn faded_id(entity: Entity, fade: Fade) -> u32 {
    entity_id(entity) | u32::from(fade.bits()) << 24
}

/// The tags of the prep blocks' outputs, in draw order: the passes
/// request each.
pub const SKY_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::sky");
pub const MESH_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::mesh");
pub const SKINNED_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::skinned");
pub const SPRITE_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::sprite");
pub const TEXT_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::text");
pub const TERRAIN_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::terrain");
/// What grows on terrain.
pub const COVER_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::cover");
/// The debug drawing's (design/debug-draw.md): the colour pass draws it last.
pub const DEBUG_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::debug");

/// What's bound when something is drawn: enough to draw it again elsewhere,
/// in any order.
#[derive(Clone, Debug, Default)]
pub(crate) struct Bound {
    pipelines: Option<Arc<Pipelines>>,
    /// By index (0, the pass's, never).
    groups: [Option<wgpu::BindGroup>; 4],
    /// By slot.
    vertices: [Option<wgpu::Buffer>; 2],
    indices: Option<wgpu::Buffer>,
}

impl Bound {
    /// Whether a wireframe view draws it as edges ([`Pipelines::wired`]).
    pub(crate) fn wired(&self) -> bool {
        self.pipelines.as_ref().is_some_and(|p| p.wired())
    }

    /// Bind this in `pass` (into an image with `samples` samples a pixel),
    /// all but what `last` has bound already.
    pub(crate) fn bind<'a>(&'a self, pass: &mut impl RenderEncoder<'a>, last: Option<&Bound>, samples: u32) {
        let same = last.and_then(|l| l.pipelines.as_ref()).zip(self.pipelines.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b));
        if !same && let Some(pipeline) = self.pipelines.as_ref().and_then(|p| p.get(Variant::Main, samples)) {
            pass.set_pipeline(pipeline);
        }
        for (i, group) in self.groups.iter().enumerate() {
            if group.is_some() && last.is_none_or(|l| l.groups[i] != *group) {
                pass.set_bind_group(i as u32, group.as_ref(), &[]);
            }
        }
        for (i, buffer) in self.vertices.iter().enumerate() {
            if let Some(buffer) = buffer && last.is_none_or(|l| l.vertices[i].as_ref() != Some(buffer)) {
                pass.set_vertex_buffer(i as u32, Some(buffer.slice(..)));
            }
        }
        if let Some(buffer) = &self.indices && last.is_none_or(|l| l.indices.as_ref() != Some(buffer)) {
            pass.set_index_buffer(buffer.slice(..), wgpu::IndexFormat::Uint32);
        }
    }
}

/// One instance's geometry: what a draw call draws of each.
#[derive(Clone, Debug)]
pub(crate) enum Elements {
    Indices(Range<u32>),
    Vertices(Range<u32>),
}

/// A blended draw of a list, on its own: `TransparentSort` draws its
/// instances between other kinds'.
#[derive(Clone, Debug)]
pub(crate) struct BlendedBatch {
    pub bound: Bound,
    pub elements: Elements,
}

/// Instances of a [`BlendedBatch`] a camera sees one after another, equally
/// far from it. A frustum's are listed the farthest first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BlendedRun {
    pub frustum: usize,
    pub depth: f32,
    /// Index into the list's blended batches.
    pub batch: usize,
    pub instances: Range<u32>,
}

/// One kind's draws this frame, as commands to replay in a pass. Empty:
/// nothing to draw. Its GPU objects are reference-counted handles, so a
/// list is cheap to hold.
#[derive(Clone, Debug, Default)]
pub struct DrawList {
    commands: Vec<Command>,
    /// It writes every pixel (an opaque sky that never `discard`s): the
    /// target needn't be cleared.
    pub(crate) covers_target: bool,
    /// What the commands so far have bound.
    bound: Bound,
    /// Its blended draws once more, for the transparent pass.
    blended: Vec<BlendedBatch>,
    runs: Vec<BlendedRun>,
}

/// A pipeline of the renderer's own, by how many samples a pixel the image
/// drawn into has (MSAA): missing where no view has such a one.
pub(crate) type FixedPipeline = BySamples<Option<wgpu::RenderPipeline>>;

/// What a pass does, in order. Group 0 is never set: it's the pass's.
#[derive(Clone, Debug)]
enum Command {
    /// A material's pipelines from here on: the pass picks its variant.
    Pipeline(Arc<Pipelines>),
    /// A pipeline of the renderer's own (debug drawing): only the main
    /// pass draws with it.
    Fixed(FixedPipeline),
    BindGroup { index: u32, group: wgpu::BindGroup },
    VertexBuffer { slot: u32, buffer: wgpu::Buffer },
    /// 32-bit indices.
    IndexBuffer { buffer: wgpu::Buffer },
    DrawIndexed { indices: Range<u32>, instances: ViewRanges },
    Draw { vertices: Range<u32>, instances: ViewRanges },
    /// Instances the GPU has made and counted, for each frustum with any. Opaque.
    DrawCounted { frustums: Vec<(usize, Counted)> },
}

/// Instances a compute shader wrote, in the vertex buffer of slot 1, and the indexed draw's arguments.
#[derive(Clone, Debug)]
pub(crate) struct Counted {
    pub instances: wgpu::Buffer,
    pub arguments: wgpu::Buffer,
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

    /// How many triangles a pass drawing `view` draws of its indexed draws,
    /// for statistics and tests.
    pub fn triangles(&self, view: usize) -> u64 {
        self.commands
            .iter()
            .map(|c| match c {
                Command::DrawIndexed { indices, instances } => indices.len() as u64 / 3 * instances.get(view).len() as u64,
                _ => 0,
            })
            .sum()
    }

    /// Empty it for this frame's draws (keeping its memory).
    pub(crate) fn clear(&mut self) {
        self.commands.clear();
        self.covers_target = false;
        self.bound = Bound::default();
        self.blended.clear();
        self.runs.clear();
    }

    /// Draw with a material's `pipelines` from here on.
    pub(crate) fn pipeline(&mut self, pipelines: &Arc<Pipelines>) {
        self.bound.pipelines = Some(pipelines.clone());
        self.commands.push(Command::Pipeline(pipelines.clone()));
    }

    /// Draw with `pipeline` from here on, in the colour pass only (other
    /// passes skip what follows, until the next pipeline).
    pub(crate) fn fixed_pipeline(&mut self, pipeline: &FixedPipeline) {
        self.bound.pipelines = None;
        self.commands.push(Command::Fixed(pipeline.clone()));
    }

    /// Bind `group` at `index` (never 0: the pass's).
    pub(crate) fn bind_group(&mut self, index: u32, group: &wgpu::BindGroup) {
        debug_assert!(index != 0, "group 0 is the pass's globals");
        self.bound.groups[index as usize] = Some(group.clone());
        self.commands.push(Command::BindGroup { index, group: group.clone() });
    }

    pub(crate) fn vertex_buffer(&mut self, slot: u32, buffer: &wgpu::Buffer) {
        self.bound.vertices[slot as usize] = Some(buffer.clone());
        self.commands.push(Command::VertexBuffer { slot, buffer: buffer.clone() });
    }

    pub(crate) fn index_buffer(&mut self, buffer: &wgpu::Buffer) {
        self.bound.indices = Some(buffer.clone());
        self.commands.push(Command::IndexBuffer { buffer: buffer.clone() });
    }

    /// `instances`: per view ([`ViewRanges`]), or one range for every view.
    pub(crate) fn draw_indexed(&mut self, indices: Range<u32>, instances: impl Into<ViewRanges>) {
        self.keep_blended(Elements::Indices(indices.clone()));
        self.commands.push(Command::DrawIndexed { indices, instances: instances.into() });
    }

    /// `instances`: per view ([`ViewRanges`]), or one range for every view.
    pub(crate) fn draw(&mut self, vertices: Range<u32>, instances: impl Into<ViewRanges>) {
        self.keep_blended(Elements::Vertices(vertices.clone()));
        self.commands.push(Command::Draw { vertices, instances: instances.into() });
    }

    /// Draws what the GPU has counted, per frustum.
    pub(crate) fn draw_counted(&mut self, frustums: Vec<(usize, Counted)>) {
        self.commands.push(Command::DrawCounted { frustums });
    }

    /// A draw with a blended material is kept with what it needs bound.
    fn keep_blended(&mut self, elements: Elements) {
        if self.bound.pipelines.as_ref().is_some_and(|p| p.blended()) {
            self.blended.push(BlendedBatch { bound: self.bound.clone(), elements });
        }
    }

    /// The camera of `frustum` sees `instances` of the `batch`th blended draw
    /// of this list, `depth` in front of it. The farthest first, per frustum.
    pub(crate) fn blended_run(&mut self, frustum: usize, depth: f32, batch: usize, instances: Range<u32>) {
        debug_assert!(batch < self.blended.len(), "a run of a draw that isn't there");
        self.runs.push(BlendedRun { frustum, depth, batch, instances });
    }

    /// It's the background: a sky, drawn with the picture's first pass
    /// whatever its layer.
    fn is_background(&self) -> bool {
        self.commands.iter().any(|command| matches!(command, Command::Pipeline(pipelines) if pipelines.fullscreen()))
    }

    /// Its blended draws: [`blended_run`](Self::blended_run)'s indices.
    pub(crate) fn blended(&self) -> &[BlendedBatch] {
        &self.blended
    }

    pub(crate) fn runs(&self) -> &[BlendedRun] {
        &self.runs
    }

    /// Replay it into `pass` (a render pass or a bundle's encoder: both
    /// are wgpu's `RenderEncoder`), whose group 0 (the globals) is bound
    /// already, each material drawn as `variant`, each draw's instances
    /// `frustum` sees; `only` what's opaque, or what's blended. A material
    /// without the variant (the sky's, for any but the main one) draws
    /// nothing. As [`Variant::Wire`], blended meshes are drawn with the opaque
    /// ones: their edges aren't blended. `samples`: how many a pixel the
    /// image drawn into has. Whether it drew anything.
    pub(crate) fn replay<'a>(
        &'a self,
        pass: &mut impl RenderEncoder<'a>,
        variant: Variant,
        only: Option<Draws>,
        frustum: usize,
        samples: u32,
    ) -> bool {
        let mut drawing = false;
        let mut drew = false;
        for command in &self.commands {
            match command {
                Command::Pipeline(pipelines) => {
                    let wired = variant == Variant::Wire && pipelines.wired();
                    let elsewhere = !wired && only.is_some_and(|only| (only == Draws::Blended) != pipelines.blended());
                    let pipeline = pipelines.get(variant, samples).filter(|_| !elsewhere);
                    drawing = pipeline.is_some();
                    if let Some(pipeline) = pipeline {
                        pass.set_pipeline(pipeline);
                    }
                }
                Command::Fixed(pipeline) => {
                    let pipeline = pipeline.get(samples).as_ref().filter(|_| matches!(variant, Variant::Main | Variant::Wire));
                    drawing = pipeline.is_some();
                    if let Some(pipeline) = pipeline {
                        pass.set_pipeline(pipeline);
                    }
                }
                Command::DrawIndexed { .. } | Command::Draw { .. } | Command::DrawCounted { .. } if !drawing => {}
                Command::BindGroup { index, group } => pass.set_bind_group(*index, Some(group), &[]),
                Command::VertexBuffer { slot, buffer } => pass.set_vertex_buffer(*slot, Some(buffer.slice(..))),
                Command::IndexBuffer { buffer } => pass.set_index_buffer(buffer.slice(..), wgpu::IndexFormat::Uint32),
                Command::DrawIndexed { indices, instances } => {
                    let instances = instances.get(frustum);
                    if !instances.is_empty() {
                        drew = true;
                        pass.draw_indexed(indices.clone(), 0, instances);
                    }
                }
                Command::DrawCounted { frustums } => {
                    for (_, counted) in frustums.iter().filter(|(f, _)| *f == frustum) {
                        drew = true;
                        pass.set_vertex_buffer(1, Some(counted.instances.slice(..)));
                        pass.draw_indexed_indirect(&counted.arguments, 0);
                    }
                }
                Command::Draw { vertices, instances } => {
                    let instances = instances.get(frustum);
                    if !instances.is_empty() {
                        drew = true;
                        pass.draw(vertices.clone(), instances);
                    }
                }
            }
        }
        drew
    }
}

/// One kind's draws in one pass this frame, recorded by the kind's
/// sub-block for that pass (its colour or ID pass) as a render bundle per
/// camera ([`FrameInfo::frustums`]: each view's, each of its layers'): the
/// pass blocks ([`ColorPass`](crate::ColorPass), [`IdPass`](crate::IdPass))
/// play the kinds' bundles for their layer's camera, in draw order. A bundle only plays into a pass with the
/// formats it was recorded for, so each pass's sub-block records its own.
#[derive(Clone, Debug, Default)]
pub struct PassBundle {
    /// By frustum: `None`, nothing to draw in it.
    pub(crate) frustums: Vec<Option<wgpu::RenderBundle>>,
    /// It writes every pixel (the sky): the target needn't be cleared.
    pub(crate) covers_target: bool,
}

impl PassBundle {
    /// The bundle for the camera of `frustum`, if it draws anything there.
    pub(crate) fn frustum(&self, frustum: usize) -> Option<&wgpu::RenderBundle> {
        self.frustums.get(frustum).and_then(Option::as_ref)
    }
}

/// Begins a bundle for a pass drawing into a `color_format` image with the
/// context's depth buffer, both with `samples` samples a pixel.
pub(crate) fn bundle_encoder<'a>(
    context: &'a RenderContext,
    color_format: wgpu::TextureFormat,
    samples: u32,
    label: &str,
) -> wgpu::RenderBundleEncoder<'a> {
    context.gpu().device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
        label: Some(label),
        color_formats: &[Some(color_format)],
        depth_stencil: Some(wgpu::RenderBundleDepthStencil {
            format: context.depth_format,
            depth_read_only: false,
            stencil_read_only: true,
        }),
        sample_count: samples,
        multiview: None,
    })
}

/// What recorded draws are played into: how many samples a pixel it has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DrawnInto {
    /// The picture, in the layer's pass of the stack.
    Picture,
    /// The picture, as debug drawing: with its layer, or over everything.
    Debug { on_top: bool },
    /// The ID image.
    Ids,
}

/// What of a list is recorded ([`record`]).
pub(crate) struct Recorded {
    pub variant: Variant,
    /// What's opaque, or what's blended.
    pub draws: Draws,
    pub color_format: wgpu::TextureFormat,
    pub into: DrawnInto,
    /// Just this view's cameras (the ID pass's).
    pub view: Option<usize>,
}

/// `list` recorded as a bundle per camera of `frame`, for a pass drawing
/// `what` into an image with the context's depth buffer, through its globals
/// (group 0): what its frustum sees. In a wireframe view the main variant is
/// [`Variant::Wire`].
pub(crate) fn record(
    frame: &FrameInfo,
    list: &DrawList,
    what: &Recorded,
    label: &str,
) -> PassBundle {
    if list.is_empty() {
        return PassBundle::default();
    }
    let background = list.is_background();
    let frustums = frame
        .frustums
        .iter()
        .enumerate()
        .map(|(f, frustum)| {
            if frustum.cascade.is_some() || what.view.is_some_and(|only| only != frustum.view) {
                return None;
            }
            let samples = match what.into {
                DrawnInto::Picture if background => frame.views[frustum.view].samples,
                DrawnInto::Picture => frame.samples(f, what.draws),
                DrawnInto::Debug { on_top } => frame.debug_samples(f, on_top),
                DrawnInto::Ids => 1,
            };
            let wire = what.variant == Variant::Main && frame.views[frustum.view].wireframe;
            let variant = if wire { Variant::Wire } else { what.variant };
            let mut encoder = bundle_encoder(&frame.context, what.color_format, samples, label);
            encoder.set_bind_group(0, Some(&frustum.globals), &[]);
            let drew = list.replay(&mut encoder, variant, Some(what.draws), f, samples);
            drew.then(|| encoder.finish(&wgpu::RenderBundleDescriptor { label: Some(label) }))
        })
        .collect();
    PassBundle { frustums, covers_target: list.covers_target }
}
