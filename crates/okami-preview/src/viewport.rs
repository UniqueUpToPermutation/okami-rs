//! An offscreen view: a target the real renderer draws into, and the
//! `render` workstream that draws there, ending in [`Readback`], which
//! copies each frame back from the GPU and mails it on. The material
//! preview's and the scene editor's helper's.

use std::sync::Arc;

use okami_block::{Block, Engine, In, Io, Out, Outbox, Ports, SHOULD_LOOP, Workstream, WorkstreamId};
use okami_visual::{
    ANIMATED, FRAME, FrameInfo, FrameTargets, Gpu, OffscreenTarget, Passes, TARGET, Target, Wanted,
    runtime::{RenderSettings, root_with_end},
    wgpu,
};

use crate::Image;

/// The largest frame drawn, a side (a bigger viewport is scaled).
pub const MAX_SIZE: u32 = 4096;

/// The GPU and the texture frames are drawn into. Cheap to clone: its
/// owner resizes it (the scene editor), the renderer draws into it,
/// [`Readback`] reads it.
#[derive(Clone)]
pub struct Viewport {
    pub gpu: Gpu,
    pub offscreen: Arc<OffscreenTarget>,
}

impl Viewport {
    /// A GPU, and a target `width` × `height` (at most [`MAX_SIZE`]).
    pub fn new((width, height): (u32, u32)) -> Result<Self, String> {
        let gpu = Gpu::new_blocking(Gpu::create_instance(), None).map_err(|err| format!("no GPU adapter: {err}"))?;
        let (width, height) = (width.clamp(1, MAX_SIZE), height.clamp(1, MAX_SIZE));
        let offscreen = Arc::new(OffscreenTarget::new(&gpu, width, height, wgpu::TextureFormat::Rgba8UnormSrgb));
        Ok(Self { gpu, offscreen })
    }

    pub fn size(&self) -> (u32, u32) {
        self.offscreen.size()
    }

    /// Draw `width` × `height` from now on (not while a frame is drawn:
    /// ask between frames).
    pub fn resize(&self, width: u32, height: u32) {
        self.offscreen.resize(&self.gpu, width.clamp(1, MAX_SIZE), height.clamp(1, MAX_SIZE));
    }
}

/// What the inspector's previews' targets' names start with (`preview:<tab>`).
pub const PREVIEW: &str = "preview:";

/// Sends each frame the renderer drew back to whoever asked for it, as
/// pixels.
///
/// The `render` workstream's End phase (it runs on the render thread once
/// the frame is submitted): reads the offscreen target back from the GPU
/// and mails the image (to the preview's `AwaitPreview`, or the scene
/// editor's `AwaitEditor`). Keeps the workstream looping, as `Repeat`
/// would. A frame that can't be read is logged (said as an error) and
/// not sent.
///
/// Every step it also mails `views`: the picture of every target a view
/// was drawn into this step, named (the scene editor's tabs, each a named
/// target: `TargetMail`); empty when none was drawn. The inspector's
/// previews' (targets named [`PREVIEW`]…) go out of `previews` instead, and
/// a step that was only asked for the one's mails the other nothing, so
/// neither is woken by the other's frames.
#[derive(Ports)]
pub struct Readback {
    viewport: Viewport,
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub targets: In<FrameTargets>,
    /// Whose pictures go on changing by themselves: said with them.
    #[input(requests = ANIMATED)]
    pub animated: In<Vec<String>>,
    /// The main target's picture, every step.
    #[outbox]
    pub frames: Outbox<Image>,
    /// Every drawn target's picture, once a step.
    #[outbox]
    pub views: Outbox<Vec<Image>>,
    /// The previews' pictures, when any was asked for.
    #[outbox]
    pub previews: Outbox<Vec<Image>>,
    #[output(provides = SHOULD_LOOP)]
    pub again: Out<bool>,
}

impl Readback {
    pub fn new(viewport: Viewport) -> Self {
        Self {
            viewport,
            frame: In::default(),
            targets: In::default(),
            animated: In::default(),
            frames: Outbox::default(),
            views: Outbox::default(),
            previews: Outbox::default(),
            again: Out::default(),
        }
    }
}

#[okami_block::block]
impl Block for Readback {
    fn process(&mut self, io: &Io) {
        *io.write(self.again) = true;
        let (width, height) = self.viewport.size();
        let animated = io.read(self.animated);
        let animated = |name: &str| animated.iter().any(|target| target == name);
        let main = match self.viewport.offscreen.read_pixels(&self.viewport.gpu) {
            Ok(pixels) => Some(Image { width, height, pixels, target: None, animated: animated(okami_visual::MAIN_TARGET) }),
            Err(err) => {
                log::error!("reading the frame back: {err}");
                None
            }
        };
        let (frame, targets) = (io.read(self.frame), io.read(self.targets));
        let mut views = Vec::new();
        for view in frame.iter().flat_map(|frame| &frame.views) {
            if views.iter().any(|image: &Image| image.target.as_deref() == Some(view.target.as_str())) {
                continue;
            }
            if view.target == okami_visual::MAIN_TARGET {
                views.extend(main.clone().map(|image| Image { target: Some(view.target.clone()), ..image }));
                continue;
            }
            let Some(texture) = targets.get(&view.target).and_then(|target| target.offscreen.clone()) else { continue };
            let (width, height) = texture.size();
            match texture.read_pixels(&self.viewport.gpu) {
                Ok(pixels) => views.push(Image { width, height, pixels, target: Some(view.target.clone()), animated: animated(&view.target) }),
                Err(err) => log::error!("reading the frame of {} back: {err}", view.target),
            }
        }
        if let Some(main) = main {
            io.send(self.frames, main);
        }
        let preview = |name: &str| name.starts_with(PREVIEW);
        let (previews, views): (Vec<_>, Vec<_>) = views.into_iter().partition(|image| image.target.as_deref().is_some_and(preview));
        let (mut asked, mut asked_previews, mut on_demand) = (false, false, false);
        for (name, target) in targets.iter() {
            on_demand |= target.wanted != Wanted::Always;
            if target.wanted == Wanted::Asked {
                *(if preview(name) { &mut asked_previews } else { &mut asked }) = true;
            }
        }
        if asked_previews || !previews.is_empty() {
            io.send(self.previews, previews);
        }
        // Without targets drawn on demand every step is an answer.
        if asked || !on_demand || !views.is_empty() {
            io.send(self.views, views);
        }
    }
}

/// The render workstream's root here: the renderer's, ending in [`Readback`].
pub type RenderRoot = okami_block::Phased<
    okami_visual::runtime::RenderBegin,
    okami_ecs::EcsParallel<okami_visual::runtime::RenderParallel>,
    Readback,
>;

/// Add the `render` workstream drawing into `viewport` to `engine` (its
/// scene its own ECS, fed by deltas tagged `FRAME_DELTA`), as `settings`
/// say (a project's `config/render.toml`); its id and the outbox its frames
/// come out of.
pub fn add_render(
    engine: &mut Engine,
    viewport: &Viewport,
    settings: &RenderSettings,
) -> Result<(WorkstreamId, Outbox<Image>), String> {
    let scene = okami_ecs::Ecs::new();
    let target = Target::offscreen(viewport.gpu.clone(), viewport.offscreen.clone());
    let root = root_with_end(&scene, target, Passes::ALL, settings, Readback::new(viewport.clone()));
    let id = engine.add(okami_visual::runtime::WORKSTREAM, Workstream::build(root).map_err(|err| err.to_string())?);
    engine.set_icon(id, "device-camera").map_err(|err| err.to_string())?;
    let frames = engine.get(engine.root::<RenderRoot>(id).map_err(|err| err.to_string())?.end).map_err(|err| err.to_string())?.frames;
    Ok((id, frames))
}

/// What else of a `render` workstream [`add_render`] made is connected
/// from outside: every drawn target's picture ([`Readback::views`]), and
/// the inbox named targets are added to and taken from ([`TargetMail`](okami_visual::TargetMail)).
pub struct RenderPorts {
    pub views: Outbox<Vec<Image>>,
    /// The previews' pictures ([`Readback::previews`]).
    pub previews: Outbox<Vec<Image>>,
    pub targets: okami_block::Inbox<okami_visual::TargetMail>,
}

/// The [`RenderPorts`] of the render workstream `id` (made by [`add_render`]).
pub fn render_ports(engine: &Engine, id: WorkstreamId) -> Result<RenderPorts, String> {
    let root = engine.root::<RenderRoot>(id).map_err(|err| err.to_string())?;
    let end = engine.get(root.end).map_err(|err| err.to_string())?;
    let (views, previews) = (end.views, end.previews);
    let begin = engine.get(root.begin).map_err(|err| err.to_string())?;
    let targets = engine.get(begin.target).map_err(|err| err.to_string())?.targets;
    Ok(RenderPorts { views, previews, targets })
}
