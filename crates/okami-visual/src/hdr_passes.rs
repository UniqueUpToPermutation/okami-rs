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
    DEBUG_COLOR,
    color_pass::PassDraws,
    debug::DebugBundles,
    frame::{FRAME, FrameInfo, FrameView},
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

/// Plays `steps` of view number `index` into `image`, over what's there but
/// for what's `due` to be cleared, in as few render passes as can be.
fn play(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    (index, view): (usize, &FrameView),
    steps: &[Step],
    (passes, debug): (&[impl Deref<Target = PassDraws>], &DebugBundles),
    image: &HdrImage,
    due: Clears,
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
    for run in runs_over(due, steps.iter().map(|step| (clears(step), !played(step).is_empty()))) {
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
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &image.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: color_load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &image.depth,
                depth_ops: Some(wgpu::Operations { load: depth_load, store: wgpu::StoreOp::Store }),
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
    /// Each view's picture, by view ([`FrameInfo::views`]).
    #[output(provides = HDR)]
    pub hdr: Out<Vec<Option<HdrImage>>>,
    /// Each target's HDR image and depth buffer, by name, remade when its
    /// size changes.
    #[state]
    images: Images,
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
        for (i, view) in frame.views.iter().enumerate() {
            let Some(target) = targets.get(&view.target) else {
                out.push(None);
                continue;
            };
            let image = self.images.of(frame, &view.target, (target.width, target.height), None);
            let [steps, _] = steps(&self.stack, frame.layers.len(), view.display);
            let nothing_there = Clears { color: true, depth: true };
            play(&mut encoder, "okami hdr passes", (i, view), &steps, (&passes, &debug), &image, nothing_there);
            out.push(Some(image));
        }
        gpu.queue.submit([encoder.finish()]);
        self.images.retain(&targets);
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
            play(&mut encoder, "okami display passes", (i, view), &steps, (&passes, &debug), image, Clears::default());
        }
        gpu.queue.submit([encoder.finish()]);
    }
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
        static MADE: AtomicU64 = AtomicU64::new(0);
        let generation = MADE.fetch_add(1, Ordering::Relaxed);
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

    /// Targets gone: their images with them.
    pub(crate) fn retain(&mut self, targets: &FrameTargets) {
        self.0.retain(|name, _| targets.get(name).is_some());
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
