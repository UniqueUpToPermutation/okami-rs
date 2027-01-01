//! Where frames are drawn: the [`Target`] block (a window's surface, or
//! an [`OffscreenTarget`] whose pixels can be read back, for golden-image
//! tests, recording or thumbnails).

use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use okami_block::{Block, In, Inbox, Io, Out, Ports, Tag, Waited};
use okami_engine::window::NativeWindow;

use crate::{Gpu, RenderContext, RenderError};

/// The tag of [`Target`]'s `context` output: every render block that
/// touches the GPU requests it.
pub const CONTEXT: Tag<Option<RenderContext>> = Tag::named("okami_visual::render::context");

/// The tag of [`Target`]'s `target` output (this frame's), requested by
/// [`Frame`](crate::Frame) and [`HdrPasses`](crate::HdrPasses).
pub const TARGET: Tag<FrameTargets> = Tag::named("okami_visual::render::target");

/// The tag of [`Target`]'s inbox for named targets added and taken away
/// while it runs ([`TargetMail`]).
pub const TARGETS: Tag<TargetMail> = Tag::named("okami_visual::render::targets");

/// A named target added to the renderer, or taken away, while it runs:
/// an editor tab's picture as the tab opens and closes.
#[derive(Clone)]
pub enum TargetMail {
    /// Draw the views whose target is `name` into `texture` (the main
    /// target's format) from the next frame on; replaces one of that name.
    /// `on_demand`: only in a step it's asked for ([`Draw`](Self::Draw)),
    /// so pictures drawn at rates of their own share a renderer without
    /// each paying for the others' frames.
    Add { name: String, texture: Arc<OffscreenTarget>, on_demand: bool },
    /// Draw these on-demand targets in the next step (mailed before the
    /// delta that wakes it).
    Draw { names: Vec<String> },
    /// No longer: views naming it are skipped.
    Remove { name: String },
}

/// The tag of the render workstream's inbox for [`WindowSurface`]s.
pub const SURFACE: Tag<WindowSurface> = Tag::named("okami_visual::render::surface");

/// A window's surface and the GPU that presents to it, made at startup
/// and mailed to the render thread. `Clone` (a mailbox message must be):
/// everything in it is shared.
#[derive(Clone)]
pub struct WindowSurface {
    pub gpu: Gpu,
    pub surface: Arc<wgpu::Surface<'static>>,
    /// Already applied to the surface.
    pub config: wgpu::SurfaceConfiguration,
    pub window: Arc<dyn NativeWindow>,
}

impl WindowSurface {
    /// Make `window`'s surface, open a GPU that can present to it and
    /// configure the surface: sRGB if it can be, waiting for the display if
    /// `vsync`, with at most `queued_frames` pictures on their way to it
    /// ([`RenderSettings`](crate::runtime::RenderSettings)). Awaits the GPU: natively `pollster::block_on` it.
    pub async fn open(window: Arc<dyn NativeWindow>, vsync: bool, queued_frames: u32) -> Result<Self, String> {
        #[cfg(target_arch = "wasm32")]
        if !wgpu::util::is_browser_webgpu_supported().await {
            return Err("this browser can't draw okami's scenes: it has no WebGPU (or it's turned off)".into());
        }
        let instance = Gpu::create_instance();
        let surface = instance.create_surface(window.clone()).map_err(|e| format!("can't make a surface for the window: {e}"))?;
        let gpu = Gpu::new(instance, Some(&surface)).await.map_err(|e| e.to_string())?;
        gpu.device.on_uncaptured_error(Arc::new(|err| log::error!("render: GPU error: {err}")));

        let (width, height) = window.size();
        let mut config = surface
            .get_default_config(&gpu.adapter, width.max(1), height.max(1))
            .ok_or("the GPU can't present to this window")?;
        // Prefer an sRGB format so colours are gamma-correct.
        let caps = surface.get_capabilities(&gpu.adapter);
        if let Some(srgb) = caps.formats.iter().copied().find(|f| f.is_srgb()) {
            config.format = srgb;
        }
        config.present_mode = if vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
        if vsync {
            // (Without, few images would hold it to the display's rate again.)
            config.desired_maximum_frame_latency = queued_frames;
        }
        surface.configure(&gpu.device, &config);
        log::info!("render: drawing into the window ({width}x{height} px, {:?})", config.format);
        Ok(WindowSurface { gpu, surface: Arc::new(surface), config, window })
    }
}

/// This frame's target: a view to draw into and its size. A window's
/// surface texture rides along, for [`Present`](crate::Present).
pub struct FrameTarget {
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
    /// Taken (and presented) by `Present`.
    pub(crate) present: Mutex<Option<wgpu::SurfaceTexture>>,
    /// An offscreen target's texture, to read the frame back from.
    pub offscreen: Option<Arc<OffscreenTarget>>,
    /// Whether it's drawn this step.
    pub wanted: Wanted,
}

/// Whether a [`FrameTarget`] is drawn this step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    /// Every step.
    Always,
    /// On demand, and asked for ([`TargetMail::Draw`]).
    Asked,
    /// On demand, not asked for: its views are skipped (what the passes
    /// keep for it stays).
    No,
}

/// This frame's targets by name: [`MAIN_TARGET`](crate::MAIN_TARGET) (the
/// window or the workstream's image) and the named ones
/// ([`Target::with_named`]). Empty while there's nothing to draw into.
#[derive(Default)]
pub struct FrameTargets {
    targets: Vec<(String, FrameTarget)>,
}

impl FrameTargets {
    /// The target called `name`.
    pub fn get(&self, name: &str) -> Option<&FrameTarget> {
        self.targets.iter().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    /// Every target, the main one first.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &FrameTarget)> {
        self.targets.iter().map(|(n, t)| (n.as_str(), t))
    }
}

/// What [`AwaitDisplay`] has of the window: its GPU and format once it's there, and this
/// frame's image (`None`: minimised, hidden, a surface lost).
#[derive(Default)]
pub struct WindowImage {
    opened: Option<(Gpu, wgpu::TextureFormat)>,
    image: Option<FrameTarget>,
}

/// The tag of [`AwaitDisplay`]'s output, for [`Target`].
pub const WINDOW_IMAGE: Tag<WindowImage> = Tag::named("okami_visual::render::window_image");

/// How long a frame takes while the window can't be seen: about a display's.
const UNSEEN_FRAME: Duration = Duration::from_millis(16);

/// Waits until the display is ready for the window's next image.
///
/// First in the render workstream's Begin phase, **before anything is chosen to show**:
/// with `vsync` this waits up to a whole refresh of the display, and what was
/// chosen before it would be that much older once it's seen. Without a window
/// (an offscreen target) it does nothing.
///
/// A window that can't be seen (covered, minimised) has no image, and the display
/// doesn't hold anything back: then this waits [`UNSEEN_FRAME`], so the game goes on at
/// about its usual pace instead of as fast as it can.
#[derive(Ports, Default)]
pub struct AwaitDisplay {
    /// A window to draw into, from the startup workstream.
    #[inbox(capacity = 2, provides = SURFACE)]
    pub surface: Inbox<WindowSurface>,
    #[output(provides = WINDOW_IMAGE)]
    pub image: Out<WindowImage>,
    /// Kept across rebuilds.
    #[state]
    window: Option<Window>,
}

/// Fields drop in order: the surface before the window it was made from.
struct Window {
    surface: Arc<wgpu::Surface<'static>>,
    config: wgpu::SurfaceConfiguration,
    window: Arc<dyn NativeWindow>,
    gpu: Gpu,
}

#[okami_block::block]
impl Block for AwaitDisplay {
    fn process(&mut self, io: &Io) {
        let mut out = io.write(self.image);
        out.opened = None;
        // One never drawn into goes back before the next is asked for.
        out.image = None;
        for WindowSurface { gpu, surface, config, window } in io.receive(self.surface) {
            out.opened = Some((gpu.clone(), config.format));
            self.window = Some(Window { surface, config, window, gpu });
        }
        if let Some(Window { surface, config, window, gpu }) = &mut self.window {
            out.image = next_surface_texture(surface, config, &**window, gpu);
            if out.image.is_none() {
                let _ = io.sleep(UNSEEN_FRAME);
            }
        }
    }
}

/// Picks what this frame is drawn into: the window, or an offscreen image
/// (tests, the material preview).
///
/// Where the render workstream draws, in its Begin phase: makes the
/// [`RenderContext`] once the GPU is there (output `context`, tag
/// [`CONTEXT`]) and, each step, this frame's target (`target`, tag
/// [`TARGET`]): a window's next surface texture (resized as the window is),
/// or an offscreen texture. `None` while there's nothing to draw into
/// (no window yet, minimised, a surface lost): the frame is skipped.
#[derive(Ports, Default)]
pub struct Target {
    /// The window's, if it draws into one.
    #[input(take, requests = WINDOW_IMAGE)]
    pub window: In<WindowImage>,
    /// Named targets added and taken away ([`TARGETS`]).
    #[inbox(provides = TARGETS)]
    pub targets: Inbox<TargetMail>,
    #[output(provides = CONTEXT)]
    pub context: Out<Option<RenderContext>>,
    #[output(provides = TARGET)]
    pub target: Out<FrameTargets>,
    /// The image it draws into, instead of a window. Kept across rebuilds.
    #[state]
    offscreen: Option<Arc<OffscreenTarget>>,
    /// A context made before the first step, to output on it.
    #[state]
    pending: Option<RenderContext>,
    /// Images drawn into by views naming them.
    #[state]
    named: Vec<Named>,
}

/// An image drawn into by the views naming it.
struct Named {
    name: String,
    texture: Arc<OffscreenTarget>,
    wanted: Wanted,
}

impl Target {
    /// Draws into the window mailed to it ([`SURFACE`]).
    pub fn window() -> Self {
        Self::default()
    }

    /// Draws into `texture`, on `gpu`.
    pub fn offscreen(gpu: Gpu, texture: Arc<OffscreenTarget>) -> Self {
        let mut target = Self::default();
        let context = RenderContext::new(gpu, texture.format());
        target.pending = Some(context);
        target.offscreen = Some(texture);
        target
    }

    /// Also draws into `texture`, for the views whose target is `name`
    /// ([`View::target`](crate::View::target)): another editor tab's
    /// picture, say. It must have the main target's format.
    pub fn with_named(mut self, name: impl Into<String>, texture: Arc<OffscreenTarget>) -> Self {
        self.add(name.into(), texture, false);
        self
    }

    fn add(&mut self, name: String, texture: Arc<OffscreenTarget>, on_demand: bool) {
        let named = Named { name, texture, wanted: if on_demand { Wanted::No } else { Wanted::Always } };
        match self.named.iter_mut().find(|old| old.name == named.name) {
            Some(old) => *old = named,
            None => self.named.push(named),
        }
    }
}

#[okami_block::block]
impl Block for Target {
    fn process(&mut self, io: &Io) {
        let window = io.take(self.window);
        if let Some((gpu, format)) = window.opened {
            *io.write(self.context) = Some(RenderContext::new(gpu, format));
        }
        if let Some(context) = self.pending.take() {
            *io.write(self.context) = Some(context);
        }
        // What to draw is mailed just before the delta that woke this step,
        // so usually after the step began: all that's here by now is taken.
        // (Left for the next step, a target asked for might be drawn by
        // none, and whoever asked wait for its picture in vain.) Not
        // waiting: a zero timeout only lets mail that came since be taken.
        loop {
            for mail in io.receive(self.targets) {
                match mail {
                    TargetMail::Add { name, texture, on_demand } => self.add(name, texture, on_demand),
                    TargetMail::Remove { name } => self.named.retain(|named| named.name != name),
                    TargetMail::Draw { names } => {
                        for named in self.named.iter_mut().filter(|named| named.wanted == Wanted::No && names.contains(&named.name)) {
                            named.wanted = Wanted::Asked;
                        }
                    }
                }
            }
            if io.wait(self.targets, Some(Duration::ZERO)) != Waited::Ready {
                break;
            }
        }
        let offscreen = |texture: &Arc<OffscreenTarget>, wanted: Wanted| {
            let (view, width, height) = texture.current();
            FrameTarget { view, width, height, present: Mutex::new(None), offscreen: Some(texture.clone()), wanted }
        };
        let main = self.offscreen.as_ref().map(|texture| offscreen(texture, Wanted::Always)).or(window.image);
        let mut targets = io.write(self.target);
        targets.targets.clear();
        // Without the main target (no window yet, minimised) nothing is drawn.
        if let Some(main) = main {
            targets.targets.push((crate::MAIN_TARGET.to_owned(), main));
            targets.targets.extend(self.named.iter_mut().map(|named| {
                let target = offscreen(&named.texture, named.wanted);
                // Asked for this step only.
                if named.wanted == Wanted::Asked {
                    named.wanted = Wanted::No;
                }
                (named.name.clone(), target)
            }));
        }
    }
}

/// The window's next texture to draw into, the surface reconfigured first
/// if the window was resized. `None`: skip this frame.
fn next_surface_texture(
    surface: &wgpu::Surface<'static>,
    config: &mut wgpu::SurfaceConfiguration,
    window: &dyn NativeWindow,
    gpu: &Gpu,
) -> Option<FrameTarget> {
    let (width, height) = window.size();
    if width == 0 || height == 0 {
        return None; // minimised
    }
    if (width, height) != (config.width, config.height) {
        config.width = width;
        config.height = height;
        surface.configure(&gpu.device, config);
    }
    let texture = match surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(t) => t,
        wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
            // Draw this one, reconfigure for the next.
            surface.configure(&gpu.device, config);
            t
        }
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            surface.configure(&gpu.device, config);
            return None;
        }
        // Occluded, timed out, ...: skip this frame.
        _ => return None,
    };
    let view = texture.texture.create_view(&Default::default());
    Some(FrameTarget { view, width, height, present: Mutex::new(Some(texture)), offscreen: None, wanted: Wanted::Always })
}

/// A texture to render into instead of a window surface: give it to
/// [`Target::offscreen`], step the workstream, read the frame back.
///
/// ```ignore
/// let offscreen = Arc::new(OffscreenTarget::new(&gpu, 640, 360, wgpu::TextureFormat::Rgba8UnormSrgb));
/// let begin = RenderBegin::new(Target::offscreen(gpu.clone(), offscreen.clone()));
/// // ... step the render workstream ...
/// let rgba = offscreen.read_pixels(&gpu)?;
/// ```
///
/// [`resize`](Self::resize) swaps in a texture of another size: the next
/// frame is drawn into it (the scene editor's viewport, resized with its
/// tab). Shared with the render thread, so the texture is behind a lock,
/// held only to look at it.
#[derive(Debug)]
pub struct OffscreenTarget {
    format: wgpu::TextureFormat,
    texture: Mutex<(wgpu::Texture, wgpu::TextureView)>,
}

impl OffscreenTarget {
    /// `format` must have a fixed pixel size (e.g. `Rgba8UnormSrgb`).
    pub fn new(gpu: &Gpu, width: u32, height: u32, format: wgpu::TextureFormat) -> Self {
        Self { format, texture: Mutex::new(Self::texture(gpu, width, height, format)) }
    }

    /// Draw the frames from now on `width` × `height` (from the next one).
    pub fn resize(&self, gpu: &Gpu, width: u32, height: u32) {
        if self.size() != (width, height) {
            *self.lock() = Self::texture(gpu, width.max(1), height.max(1), self.format);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (wgpu::Texture, wgpu::TextureView)> {
        self.texture.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The texture's view now, and its size.
    fn current(&self) -> (wgpu::TextureView, u32, u32) {
        let texture = self.lock();
        (texture.1.clone(), texture.0.width(), texture.0.height())
    }

    fn texture(gpu: &Gpu, width: u32, height: u32, format: wgpu::TextureFormat) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("okami offscreen target"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            // COPY_SRC so read_pixels can copy it into a buffer.
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        (texture, view)
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    pub fn size(&self) -> (u32, u32) {
        let texture = self.lock();
        (texture.0.width(), texture.0.height())
    }

    /// Copy the pixels back to the CPU as tightly packed rows. Blocks until
    /// the GPU has finished all submitted work.
    pub fn read_pixels(&self, gpu: &Gpu) -> Result<Vec<u8>, RenderError> {
        // A clone (wgpu handles are shared): the lock isn't held while waiting.
        let texture = self.lock().0.clone();
        let (width, height) = (texture.width(), texture.height());
        let bytes_per_pixel = self
            .format()
            .block_copy_size(None)
            .expect("offscreen format has no fixed pixel size");
        // GPU copies need each row to start on a 256-byte boundary, so rows
        // in the buffer are padded; the padding is stripped below.
        let unpadded_row = width * bytes_per_pixel;
        let padded_row = unpadded_row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("okami offscreen readback"),
            size: u64::from(padded_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami readback") });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        gpu.queue.submit([encoder.finish()]);

        // Mapping is asynchronous: the callback fires during `poll`.
        let (tx, rx) = mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = tx.send(result);
        });
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        rx.recv()
            .map_err(|e| RenderError::Readback(e.to_string()))?
            .map_err(|e| RenderError::Readback(e.to_string()))?;

        let mapped = buffer
            .get_mapped_range(..)
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        let mut pixels = Vec::with_capacity((unpadded_row * height) as usize);
        for row in mapped.chunks(padded_row as usize) {
            pixels.extend_from_slice(&row[..unpadded_row as usize]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(pixels)
    }
}
