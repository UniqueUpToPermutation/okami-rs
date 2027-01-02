//! The blocks that play the stack's passes: [`HdrPasses`], those before
//! post-processing, into the HDR image; [`DisplayPasses`], those after it,
//! over the picture as the screen shows it.

use std::{
    collections::HashMap,
    ops::Deref,
    sync::atomic::{AtomicU64, Ordering},
};

use okami_block::{Block, In, Io, Out, Ports, Registrar, Tag};

use crate::{
    RenderContext,
    DEBUG_COLOR,
    color_pass::PassDraws,
    debug::DebugBundles,
    frame::{FRAME, FrameInfo, FrameView},
    merge_depth::{MergeDepth, Stamp},
    stack::{Clears, DrawnPass, runs_over},
    target::{FrameTargets, TARGET},
};

/// The tag of [`HdrPasses`]'s output: the frame drawn in HDR.
pub const HDR: Tag<Vec<Option<HdrImage>>> = Tag::named("okami_visual::render::hdr");

/// A view's picture on its way to the target, in
/// [`HDR_FORMAT`](crate::HDR_FORMAT), the target's size: linear light, as the
/// passes before post-processing drew it, or, tone mapped, the screen's
/// linear colours. Every material's pipelines draw into either.
#[derive(Clone, Debug)]
pub struct HdrImage {
    pub(crate) view: wgpu::TextureView,
    /// The depth of what's drawn in it.
    pub(crate) depth: wgpu::TextureView,
    /// No other image's: a reader binds the image again when it changes (a
    /// new size, another image in turn).
    pub(crate) generation: u64,
}

/// What's played, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// A pass of the stack, by index among those on its side of `post`.
    Pass(usize),
    /// A layer's debug drawing: behind what it's behind of, or on top.
    Debug { layer: usize, on_top: bool },
}

/// The steps of `stack` over `layers` layers, before `post` and after it: a
/// layer's depth-tested debug drawing right after its last pass (at the end
/// if none draws it); what's on top after everything. `display`: whether
/// anything is drawn after `post` ([`FrameView::display`]); if not, all of it
/// comes before.
fn steps(stack: &[DrawnPass], layers: usize, display: bool) -> [Vec<Step>; 2] {
    let last = |layer: usize| stack.iter().rposition(|pass| pass.layer == layer);
    let mut steps = [Vec::new(), Vec::new()];
    let mut passes = [0, 0];
    for (i, pass) in stack.iter().enumerate().filter(|(_, pass)| display || !pass.display) {
        let side = usize::from(pass.display);
        steps[side].push(Step::Pass(passes[side]));
        passes[side] += 1;
        if last(pass.layer) == Some(i) {
            steps[side].push(Step::Debug { layer: pass.layer, on_top: false });
        }
    }
    let end = &mut steps[usize::from(display)];
    end.extend((0..layers).filter(|&l| last(l).is_none()).map(|layer| Step::Debug { layer, on_top: false }));
    end.extend((0..layers).map(|layer| Step::Debug { layer, on_top: true }));
    steps
}

/// What a view with MSAA is drawn into, several samples a pixel: brought
/// together (resolved) into its [`HdrImage`] at the end.
struct Multisampled {
    size: (u32, u32),
    samples: u32,
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
}

impl Multisampled {
    fn new(context: &RenderContext, size: (u32, u32), samples: u32) -> Self {
        let texture = |label, format, usage| {
            context
                .gpu()
                .device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let drawn = wgpu::TextureUsages::RENDER_ATTACHMENT;
        Self {
            size,
            samples,
            color: texture("okami hdr (multisampled)", context.color_format, drawn),
            // (Read to bring it into the picture's own depth.)
            depth: texture("okami depth (multisampled)", context.depth_format, drawn | wgpu::TextureUsages::TEXTURE_BINDING),
        }
    }
}

/// Plays `steps` of view number `index` into `image`, over what's there but
/// for what's `due` to be cleared, in as few render passes as can be.
///
/// With `multisampled`, draws into that, and brings its samples together into
/// `image` at the end.
///
/// With `read_depth`, `image`'s depth is read later: it ends up saying how far
/// away what's seen is (one sample's, of several). Passes that start with fresh depth over what's drawn (a
/// weapon's) don't clear the image's: they draw with that other buffer, then
/// it's stamped into the image's, which so says how far away what's seen is.
fn play(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    (index, view): (usize, &FrameView),
    steps: &[Step],
    (passes, debug): (&[impl Deref<Target = PassDraws>], &DebugBundles),
    (image, multisampled, due): (&HdrImage, Option<&Multisampled>, Clears),
    mut read_depth: Option<(&FrameInfo, &mut MergeDepth)>,
) {
    // What each step clears and plays.
    let played = |step: &Step| match *step {
        Step::Pass(p) => passes[p].views.get(index).map_or(&[][..], |draws| &draws.bundles),
        Step::Debug { layer, on_top } => {
            let frustum = view.layers.get(layer).copied().flatten();
            frustum.and_then(|f| debug.of(on_top).frustum(f)).map_or(&[][..], std::slice::from_ref)
        }
    };
    let clears = |step: &Step| match *step {
        Step::Pass(p) => passes[p].clears,
        Step::Debug { .. } => Clears::default(),
    };
    let (color, scene_depth) = multisampled.map_or((&image.view, &image.depth), |many| (&many.color, &many.depth));
    let samples = if multisampled.is_some() { view.samples } else { 1 };
    let over = |step: &Step| clears(step).depth && !clears(step).color;
    let other = read_depth
        .as_mut()
        .filter(|_| steps.iter().any(over))
        .map(|(frame, merge)| merge.depth(&frame.context, &view.target, (view.width, view.height), samples));
    let keeps_depth = read_depth.is_some();
    // The layer whose depth is in `other`, not in the image's yet.
    let mut apart: Option<usize> = None;
    // What was drawn last into the image's depth: `layer`'s, over what's
    // there; the scene's own (`None`), which is in it already but for MSAA.
    let mut merge = |encoder: &mut wgpu::CommandEncoder, layer: Option<usize>| {
        let Some((frame, merge)) = &mut read_depth else { return };
        let lens = |frustum: usize| &frame.frustums[frustum].projection;
        let scene = (&image.depth, lens(view.frustum));
        match (layer, &other) {
            (Some(layer), Some(other)) => {
                let layers = view.layers.get(layer).copied().flatten().unwrap_or(view.frustum);
                let from = Stamp { depth: other, lens: lens(layers), multisampled: multisampled.is_some(), afresh: false };
                merge.merge(&frame.context, encoder, from, scene);
            }
            (None, _) if multisampled.is_some() => {
                let from = Stamp { depth: scene_depth, lens: lens(view.frustum), multisampled: true, afresh: true };
                merge.merge(&frame.context, encoder, from, scene);
            }
            _ => {}
        }
    };
    let runs = runs_over(due, steps.iter().map(|step| (clears(step), !played(step).is_empty())));
    let count = runs.len();
    for (r, run) in runs.into_iter().enumerate() {
        let last = r + 1 == count;
        let covers = match run.passes.first().map(|&s| steps[s]) {
            Some(Step::Pass(p)) => passes[p].views.get(index).is_some_and(|first| first.covers),
            _ => false,
        };
        let color_load = match run.clears.color {
            // SAFETY: the sky draws first, as a fullscreen triangle with
            // REPLACE blending, from a shader without `discard`, so every
            // pixel is written before anything reads, blends with or stores it.
            true if covers => wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() }),
            true => {
                let c = view.clear_color.as_dvec4();
                wgpu::LoadOp::Clear(wgpu::Color { r: c.x, g: c.y, b: c.z, a: c.w })
            }
            false => wgpu::LoadOp::Load,
        };
        let depth_load = if run.clears.depth { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load };
        if run.clears.depth {
            let under = apart.take();
            // (With the picture cleared too, nothing below is seen.)
            if !run.clears.color {
                merge(encoder, under);
                apart = other.as_ref().and(run.passes.first()).map(|&first| match steps[first] {
                    Step::Pass(p) => passes[p].layer,
                    Step::Debug { layer, .. } => layer,
                });
            }
        }
        let depth = other.as_ref().filter(|_| apart.is_some()).unwrap_or(scene_depth);
        // (The samples are nobody's once they're brought together: a phone's
        // GPU needn't write them out.)
        let store = |kept: bool| if kept { wgpu::StoreOp::Store } else { wgpu::StoreOp::Discard };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: multisampled.filter(|_| last).map(|_| &image.view),
                ops: wgpu::Operations { load: color_load, store: store(multisampled.is_none() || !last) },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations { load: depth_load, store: store(multisampled.is_none() || !last || keeps_depth) }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        for &step in &run.passes {
            pass.execute_bundles(played(&steps[step]));
        }
    }
    merge(encoder, apart);
}

/// Draws the picture in HDR: plays the passes of the project's stack
/// ([`RenderStack`](crate::RenderStack)) that come before post-processing.
///
/// In Parallel, once each pass's block ([`ColorPass`](crate::ColorPass),
/// [`TransparentPass`](crate::TransparentPass)) has gathered its render
/// bundles: plays them in the stack's order, each layer's depth-tested debug
/// drawing after its last pass (its depth is there), what's drawn on top
/// after everything (after [`DisplayPasses`]' if they draw), into an HDR
/// image of its own (the target's size) and a depth buffer, and
/// submits. As few render passes of the GPU's as can be: another begins only
/// where a pass clears something, so the default stack is one. Output `hdr`
/// (tag [`HDR`]): effects are drawn over it ([`PostEffects`](crate::PostEffects)),
/// then [`TonemapPass`](crate::TonemapPass) brings it to the target.
///
/// A pass that clears only the depth (a weapon's) keeps what the passes below
/// left where something reads it later (effects, a pass after `post` that
/// keeps it): it's drawn with a depth buffer of its own, stamped into the
/// scene's at the end, so what's read is how far away what's seen is.
///
/// With MSAA ([`Antialiasing::Msaa`](crate::Antialiasing)) it's all drawn with
/// several samples a pixel, brought together at the end; what comes later
/// sees an image like any other. Its depth, where it's read, is one sample's.
///
/// When the sky covers the target, its pixels replace whatever was there,
/// so the image isn't cleared first (the fastest load op on every GPU).
#[derive(Ports, Default)]
pub struct HdrPasses {
    /// The project's passes, in order, those after `post` too.
    stack: Vec<DrawnPass>,
    /// What each of those before `post` draws, linked by [`RenderParallel`](crate::RenderParallel).
    pub passes: Vec<In<PassDraws>>,
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    /// Debug drawing: each layer's after it, and what's over everything.
    #[input(requests = DEBUG_COLOR)]
    pub debug: In<DebugBundles>,
    /// Each kind's shadows, drawn into the shadow map: shaders read it,
    /// so it's drawn first.
    #[input(requests = crate::static_mesh::MESH_SHADOW)]
    pub mesh_shadow: In<bool>,
    #[input(requests = crate::skinned_mesh::SKINNED_SHADOW)]
    pub skinned_shadow: In<bool>,
    #[input(requests = crate::terrain::TERRAIN_SHADOW)]
    pub terrain_shadow: In<bool>,
    /// How much of the light round it reaches each pixel: shaders read it.
    #[input(requests = crate::occlusion::OCCLUSION)]
    pub occlusion: In<bool>,
    /// Each view's picture, by view ([`FrameInfo::views`]).
    #[output(provides = HDR)]
    pub hdr: Out<Vec<Option<HdrImage>>>,
    /// Each target's HDR image and depth buffer, by name, remade when its
    /// size changes.
    #[state]
    images: Images,
    /// By target, those with MSAA: what's drawn into first.
    #[state]
    multisampled: HashMap<String, Multisampled>,
    /// Layers' own depth.
    #[state]
    merge: MergeDepth,
}

impl HdrPasses {
    /// Playing those of `stack` that come before `post`.
    pub fn new(stack: Vec<DrawnPass>) -> Self {
        Self { stack, ..Self::default() }
    }
}

/// An input for each of `stack`'s passes after `post` (`display`) or before it.
fn inputs(r: &mut Registrar, stack: &[DrawnPass], display: bool) -> Vec<In<PassDraws>> {
    stack.iter().filter(|pass| pass.display == display).map(|pass| r.input(pass.name.as_str(), PassDraws::default())).collect()
}

#[okami_block::block]
impl Block for HdrPasses {
    fn register(&mut self, r: &mut Registrar) {
        self.passes = inputs(r, &self.stack, false);
    }

    fn process(&mut self, io: &Io) {
        let (frame, targets) = (io.read(self.frame), io.read(self.target));
        let mut out = io.write(self.hdr);
        out.clear();
        let Some(frame) = &*frame else { return };
        let gpu = frame.context.gpu();
        let passes: Vec<_> = self.passes.iter().map(|&pass| io.read(pass)).collect();
        let debug = io.read(self.debug);
        let mut encoder =
            gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami frame") });
        // Who reads the depth after the passes: effects, and what's drawn
        // after `post` unless it starts by clearing it.
        let over = |pass: &DrawnPass| !pass.display && pass.clears.depth && !pass.clears.color;
        let layers_over = self.stack.iter().filter(|pass| over(pass)).count();
        let kept = self.stack.iter().find(|pass| pass.display).is_some_and(|pass| !pass.clears.depth);
        let read = |view: &FrameView| !view.effects.is_empty() || view.display && kept;
        // (The scene's own too, with MSAA.)
        let merges = |view: &&FrameView| layers_over + usize::from(view.samples > 1);
        self.merge.begin(&frame.context, frame.views.iter().filter(|view| read(view)).map(|view| merges(&view)).sum());
        for (i, view) in frame.views.iter().enumerate() {
            let Some(target) = targets.get(&view.target) else {
                out.push(None);
                continue;
            };
            let image = self.images.of(frame, &view.target, (target.width, target.height), None);
            let [steps, _] = steps(&self.stack, frame.layers.len(), view.display);
            let samples = view.samples;
            let multisampled = (samples > 1).then(|| {
                let size = (target.width.max(1), target.height.max(1));
                let many = self.multisampled.entry(view.target.clone()).or_insert_with(|| Multisampled::new(&frame.context, size, samples));
                if (many.size, many.samples) != (size, samples) {
                    *many = Multisampled::new(&frame.context, size, samples);
                }
                &*many
            });
            let read_depth = read(view).then_some((frame, &mut self.merge));
            let nothing_there = Clears { color: true, depth: true };
            play(&mut encoder, "okami hdr passes", (i, view), &steps, (&passes, &debug), (&image, multisampled, nothing_there), read_depth);
            out.push(Some(image));
        }
        self.merge.upload(&frame.context);
        gpu.queue.submit([encoder.finish()]);
        self.images.retain(|name| targets.get(name).is_some());
        // (A view that stopped asking for it gives its memory back.)
        let asks = |name: &str| frame.views.iter().find(|v| v.target == name).is_none_or(|v| v.samples > 1);
        self.multisampled.retain(|name, _| targets.get(name).is_some() && asks(name));
        self.merge.retain(&targets);
    }
}

/// Draws what comes after post-processing (a HUD): plays the passes of the
/// project's stack that come after `post`, over the tone mapped picture.
///
/// In Parallel, after [`TonemapPass`](crate::TonemapPass) and the effects
/// over what it made: as [`HdrPasses`] does (one render pass unless
/// a pass clears the depth, which is still the one before `post`), into the
/// image they made (input `image`): the screen's colours, linear, in
/// the format every pipeline draws into, so exposure and the curve don't
/// touch what's drawn here. What's over everything (the editor's gizmo) is
/// drawn here too. A view with nothing to draw once it's tone mapped
/// ([`FrameView::display`]) went straight to its target. Output `drawn`:
/// [`Present`](crate::Present) brings it to the target.
#[derive(Ports, Default)]
pub struct DisplayPasses {
    /// The project's passes, in order, those before `post` too.
    stack: Vec<DrawnPass>,
    /// What each of those after `post` draws, linked by [`RenderParallel`](crate::RenderParallel).
    pub passes: Vec<In<PassDraws>>,
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = DEBUG_COLOR)]
    pub debug: In<DebugBundles>,
    /// Each view's tone mapped picture, linked by [`RenderParallel`](crate::RenderParallel).
    #[input]
    pub image: In<Vec<Option<HdrImage>>>,
    #[output]
    pub drawn: Out<Vec<Option<HdrImage>>>,
}

impl DisplayPasses {
    /// Playing those of `stack` that come after `post`.
    pub fn new(stack: Vec<DrawnPass>) -> Self {
        Self { stack, ..Self::default() }
    }
}

#[okami_block::block]
impl Block for DisplayPasses {
    fn register(&mut self, r: &mut Registrar) {
        self.passes = inputs(r, &self.stack, true);
    }

    fn process(&mut self, io: &Io) {
        let (frame, images) = (io.read(self.frame), io.read(self.image));
        io.write(self.drawn).clone_from(&images);
        let Some(frame) = &*frame else { return };
        if images.iter().all(Option::is_none) {
            return;
        }
        let gpu = frame.context.gpu();
        let passes: Vec<_> = self.passes.iter().map(|&pass| io.read(pass)).collect();
        let debug = io.read(self.debug);
        let mut encoder =
            gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami display passes") });
        for (i, (view, image)) in frame.views.iter().zip(images.iter()).enumerate() {
            let Some(image) = image else { continue };
            let [_, steps] = steps(&self.stack, frame.layers.len(), true);
            play(&mut encoder, "okami display passes", (i, view), &steps, (&passes, &debug), (image, None, Clears::default()), None);
        }
        gpu.queue.submit([encoder.finish()]);
    }
}

/// A number for an image, no other's ([`HdrImage::generation`]).
pub(crate) fn next_generation() -> u64 {
    static MADE: AtomicU64 = AtomicU64::new(0);
    MADE.fetch_add(1, Ordering::Relaxed)
}

/// An image per target, by name, made again when its size changes.
#[derive(Default)]
pub(crate) struct Images(HashMap<String, ((u32, u32), HdrImage)>);

impl Images {
    /// `target`'s, `size` big; with `depth` for its depth buffer, or one of its own.
    pub(crate) fn of(&mut self, frame: &FrameInfo, target: &str, size: (u32, u32), depth: Option<&wgpu::TextureView>) -> HdrImage {
        let size = (size.0.max(1), size.1.max(1));
        if let Some((had, image)) = self.0.get(target)
            && *had == size
        {
            return HdrImage { depth: depth.unwrap_or(&image.depth).clone(), ..image.clone() };
        }
        let generation = next_generation();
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
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        // (Effects read it: fog.)
        let own_depth = || texture("okami depth", frame.context.depth_format, usage);
        let image = HdrImage {
            view: texture("okami hdr", frame.context.color_format, usage),
            depth: depth.cloned().unwrap_or_else(own_depth),
            generation,
        };
        self.0.insert(target.to_owned(), (size, image.clone()));
        image
    }

    /// Keep only the images of the targets `kept`: those still there.
    pub(crate) fn retain(&mut self, kept: impl Fn(&str) -> bool) {
        self.0.retain(|name, _| kept(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(layer: usize, display: bool) -> DrawnPass {
        DrawnPass { name: String::new(), layer, draws: crate::Draws::Opaque, clears: Clears::default(), display }
    }

    fn debug(layer: usize) -> Step {
        Step::Debug { layer, on_top: false }
    }

    fn top(layer: usize) -> Step {
        Step::Debug { layer, on_top: true }
    }

    #[test]
    fn a_layers_debug_drawing_comes_while_its_depth_is_there() {
        let before = |stack: &[usize], layers| {
            let stack: Vec<_> = stack.iter().map(|&layer| pass(layer, false)).collect();
            let [before, after] = steps(&stack, layers, false);
            assert_eq!(after, []);
            before
        };
        assert_eq!(before(&[0, 0], 1), [Step::Pass(0), Step::Pass(1), debug(0), top(0)]);
        assert_eq!(
            before(&[0, 1, 1], 3),
            [Step::Pass(0), debug(0), Step::Pass(1), Step::Pass(2), debug(1), debug(2), top(0), top(1), top(2)]
        );
    }

    #[test]
    fn whats_on_top_comes_after_what_post_doesnt_touch() {
        let stack = [pass(0, false), pass(1, true), pass(1, true)];
        assert_eq!(
            steps(&stack, 2, true),
            [vec![Step::Pass(0), debug(0)], vec![Step::Pass(0), Step::Pass(1), debug(1), top(0), top(1)]]
        );
        // Nothing of layer 1 in the scene: as if those passes weren't there.
        assert_eq!(steps(&stack, 2, false), [vec![Step::Pass(0), debug(0), top(0), top(1)], vec![]]);
    }
}
