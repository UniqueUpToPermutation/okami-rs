//! An offscreen view: a target the real renderer draws into, and the
//! `render` workstream that draws there, ending in [`Readback`], which
//! copies each frame back from the GPU and mails it on. The material
//! preview's and the scene editor's helper's.

use std::sync::Arc;

use okami_block::{Block, Engine, Io, Out, Outbox, Ports, SHOULD_LOOP, Workstream, WorkstreamId};
use okami_visual::{
    Gpu, OffscreenTarget, Passes, Target,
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

/// Sends each frame the renderer drew back to whoever asked for it, as
/// pixels.
///
/// The `render` workstream's End phase (it runs on the render thread once
/// the frame is submitted): reads the offscreen target back from the GPU
/// and mails the image (to the preview's `AwaitPreview`, or the scene
/// editor's `AwaitEditor`). Keeps the workstream looping, as `Repeat`
/// would. A frame that can't be read is logged (said as an error) and
/// not sent.
#[derive(Ports)]
pub struct Readback {
    viewport: Viewport,
    #[outbox]
    pub frames: Outbox<Image>,
    #[output(provides = SHOULD_LOOP)]
    pub again: Out<bool>,
}

impl Readback {
    pub fn new(viewport: Viewport) -> Self {
        Self { viewport, frames: Outbox::default(), again: Out::default() }
    }
}

#[okami_block::block]
impl Block for Readback {
    fn process(&mut self, io: &Io) {
        *io.write(self.again) = true;
        let (width, height) = self.viewport.size();
        match self.viewport.offscreen.read_pixels(&self.viewport.gpu) {
            Ok(pixels) => io.send(self.frames, Image { width, height, pixels }),
            Err(err) => log::error!("reading the frame back: {err}"),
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
/// say (a project's `[modules.render]`); its id and the outbox its frames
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
