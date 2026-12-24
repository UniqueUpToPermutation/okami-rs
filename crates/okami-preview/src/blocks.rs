//! The **preview** workstream: the inspector's commands applied to the
//! previewed material's scene, frames asked of the renderer when due and
//! passed on to be encoded, the material's files watched.
//!
//! ```text
//!  network ──Command──▶ preview (Phased)
//!                       ├─ begin     AwaitPreview: sleeps until a command, a frame drawn, a
//!                       │            frame due or the files' check; frames ──▶ encode
//!                       ├─ parallel  PreviewMaterial: the Preview (scene, values, camera, reload);
//!                       │            events ──▶ network; assets ──▶ render's uploader (by tag);
//!                       │            RenderDelta ──FRAME_DELTA──▶ render
//!                       └─ end       Repeat
//!  render (its own thread) … Readback ──Image──▶ AwaitPreview;  AwaitDeltas ──DRAWN──▶ PreviewMaterial
//!  encode ──unsent──▶ AwaitPreview
//! ```
//!
//! **One frame in the renderer at a time** (a delta goes only once the
//! last frame came back), at most 60 a second, and **at most two drawn
//! and not yet shown** (the inspector says `frame` for each it showed; a
//! hidden one doesn't, so the preview stops drawing). The renderer's first
//! step draws a frame nobody asked for: dropped.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use okami_block::{Block, In, Inbox, Io, Out, Outbox, Phased, Ports, Repeat, Tag, Waited};
use okami_visual::{
    RenderDelta,
    okami_asset::{Asset, Font, Loaded, Material, Mesh, Release, Shader, Skeleton, Texture},
    runtime::{DRAWN, FRAME_DELTA},
};

use crate::{AssetMail, Command, Event, Image, Preview, mail, network::NetworkMail, watch};

/// At most this many frames a second (and only while fewer than
/// [`IN_FLIGHT`] wait to be shown).
const FPS: f64 = 60.0;
/// Frames drawn and not yet shown, at most: two, so the next is drawn
/// while the last is on its way (one would wait out the round trip).
const IN_FLIGHT: u32 = 2;
/// How often to look for changed files.
const WATCH: Duration = Duration::from_millis(250);
/// A frame that hasn't come back by then won't (nothing was drawn: the
/// material never loaded, or it couldn't be read): ask for the next.
const RENDER_TIMEOUT: Duration = Duration::from_secs(2);

/// [`AwaitPreview`] → [`PreviewMaterial`].
const COMMANDS: Tag<Vec<Command>> = Tag::named("okami_preview::commands");
const FRAME_DUE: Tag<bool> = Tag::named("okami_preview::frame_due");
const WATCH_DUE: Tag<bool> = Tag::named("okami_preview::watch_due");

/// Keeps the preview asleep until there's something to do: a command from
/// the inspector, a frame back from the renderer, the next frame due, or
/// the time to look at the material's files. Decides when a frame is due
/// (see the [module docs](self)), and passes each frame drawn on to the
/// encoder.
///
/// The preview workstream's Begin: waits on its inboxes
/// ([`Io::wait_any`]). `quit` (or stdin closing) sets the flag the
/// program's main thread watches, and stops the frames.
#[derive(Ports)]
pub struct AwaitPreview {
    quit: Arc<AtomicBool>,
    /// From the network (its `ParseCommands`).
    #[inbox]
    pub commands: Inbox<Command>,
    /// From the render workstream (its `Readback`).
    #[inbox]
    pub drawn: Inbox<Image>,
    /// From the encoder: frames it couldn't encode (as good as shown).
    #[inbox]
    pub unsent: Inbox<Option<String>>,
    /// This step's commands, for [`PreviewMaterial`] (not `frame` or `quit`).
    #[output(provides = COMMANDS)]
    pub received: Out<Vec<Command>>,
    /// Ask the renderer for a frame this step.
    #[output(provides = FRAME_DUE)]
    pub frame_due: Out<bool>,
    /// Look whether the material's files changed this step.
    #[output(provides = WATCH_DUE)]
    pub watch_due: Out<bool>,
    /// To the encoder: each frame drawn.
    #[outbox]
    pub frames: Outbox<Image>,
    next_frame: Instant,
    next_watch: Instant,
    /// Frames sent to be shown, not yet shown.
    in_flight: u32,
    /// When the frame being drawn was asked for, if one is.
    rendering: Option<Instant>,
    quitting: bool,
}

impl AwaitPreview {
    /// `quit`: set when the inspector says `quit` (or stdin closes).
    pub fn new(quit: Arc<AtomicBool>) -> Self {
        let now = Instant::now();
        Self {
            quit,
            commands: Inbox::default(),
            drawn: Inbox::default(),
            unsent: Inbox::default(),
            received: Out::default(),
            frame_due: Out::default(),
            watch_due: Out::default(),
            frames: Outbox::default(),
            next_frame: now,
            next_watch: now + WATCH,
            in_flight: 0,
            rendering: None,
            quitting: false,
        }
    }
}

#[okami_block::block]
impl Block for AwaitPreview {
    fn process(&mut self, io: &Io) {
        *io.write(self.frame_due) = false;
        *io.write(self.watch_due) = false;
        let now = Instant::now();
        let frame = match self.rendering {
            Some(asked) => Some(asked + RENDER_TIMEOUT),
            None if self.in_flight < IN_FLIGHT && !self.quitting => Some(self.next_frame),
            None => None, // no frame until something comes
        };
        let until = frame.map_or(self.next_watch, |frame| frame.min(self.next_watch));
        let timeout = Some(until.saturating_duration_since(now));
        if io.wait_any(&[self.commands.into(), self.drawn.into(), self.unsent.into()], timeout) == Waited::Interrupted {
            return; // shutting down
        }
        let now = Instant::now();
        {
            let mut received = io.write(self.received);
            for command in io.receive(self.commands) {
                match command {
                    Command::Frame => self.in_flight = self.in_flight.saturating_sub(1),
                    Command::Quit => {
                        self.quitting = true;
                        self.quit.store(true, Ordering::SeqCst);
                    }
                    Command::Unknown => {}
                    command => received.push(command),
                }
            }
        }
        for _ in io.receive(self.unsent) {
            self.in_flight = self.in_flight.saturating_sub(1);
        }
        for frame in io.receive(self.drawn) {
            // Only the answer to the frame asked for.
            if self.rendering.take().is_some() {
                self.in_flight += 1;
                io.send(self.frames, frame);
            }
        }
        if self.rendering.is_some_and(|asked| now >= asked + RENDER_TIMEOUT) {
            self.rendering = None;
        }
        if now >= self.next_watch {
            self.next_watch = now + WATCH;
            *io.write(self.watch_due) = true;
        }
        let due = self.rendering.is_none() && self.in_flight < IN_FLIGHT && !self.quitting && now >= self.next_frame;
        if due {
            self.rendering = Some(now);
            // A frame behind: from now, not a burst.
            self.next_frame = (self.next_frame + Duration::from_secs_f64(1.0 / FPS)).max(now);
        }
        *io.write(self.frame_due) = due;
    }
}

/// The previewed material ([`Preview`]): its stand-in scene, the values
/// and camera the inspector sets, reloaded when its files change; says
/// what came of it (`loaded`, errors), and when a frame is due, mails the
/// renderer what changed (a `RenderDelta`, tagged `FRAME_DELTA`).
///
/// The material and the preview's own assets (meshes, its font, the
/// shaders and textures the material names) go to the renderer's uploader
/// through its outboxes, linked by tag. Made on its first step (its
/// outboxes mail them); one that doesn't load is said, and tried again
/// when its files change.
#[derive(Ports)]
pub struct PreviewMaterial {
    content: PathBuf,
    path: String,
    start: Instant,
    preview: Option<Preview>,
    /// The files as they were when it last failed to load.
    failed: Option<Vec<(PathBuf, Option<SystemTime>)>>,
    /// Where its assets go (its outboxes), once made.
    mail: Option<AssetMail>,
    /// Deltas back from the renderer, emptied.
    pool: Vec<RenderDelta>,
    #[input(take, requests = COMMANDS)]
    pub commands: In<Vec<Command>>,
    #[input(requests = FRAME_DUE)]
    pub frame_due: In<bool>,
    #[input(requests = WATCH_DUE)]
    pub watch_due: In<bool>,
    #[inbox(provides = DRAWN)]
    pub returned: Inbox<RenderDelta>,
    /// To the network: events for the inspector.
    #[outbox]
    pub events: Outbox<NetworkMail>,
    #[outbox(requests = FRAME_DELTA)]
    pub delta: Outbox<RenderDelta>,
    #[outbox(provides = Texture::LOADED)]
    pub textures: Outbox<Loaded<Texture>>,
    #[outbox(provides = Font::LOADED)]
    pub fonts: Outbox<Loaded<Font>>,
    #[outbox(provides = Shader::LOADED)]
    pub shaders: Outbox<Loaded<Shader>>,
    #[outbox(provides = Mesh::LOADED)]
    pub meshes: Outbox<Loaded<Mesh>>,
    #[outbox(provides = Skeleton::LOADED)]
    pub skeletons: Outbox<Loaded<Skeleton>>,
    #[outbox(provides = Material::LOADED)]
    pub materials: Outbox<Loaded<Material>>,
    #[outbox(provides = Texture::RELEASE)]
    pub texture_releases: Outbox<Release<Texture>>,
    #[outbox(provides = Font::RELEASE)]
    pub font_releases: Outbox<Release<Font>>,
    #[outbox(provides = Shader::RELEASE)]
    pub shader_releases: Outbox<Release<Shader>>,
    #[outbox(provides = Mesh::RELEASE)]
    pub mesh_releases: Outbox<Release<Mesh>>,
    #[outbox(provides = Skeleton::RELEASE)]
    pub skeleton_releases: Outbox<Release<Skeleton>>,
    #[outbox(provides = Material::RELEASE)]
    pub material_releases: Outbox<Release<Material>>,
}

impl PreviewMaterial {
    /// Preview the material `path` of the content folder `content`.
    pub fn new(content: impl Into<PathBuf>, path: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            path: path.into(),
            start: Instant::now(),
            preview: None,
            failed: None,
            mail: None,
            pool: Vec::new(),
            commands: In::default(),
            frame_due: In::default(),
            watch_due: In::default(),
            returned: Inbox::default(),
            events: Outbox::default(),
            delta: Outbox::default(),
            textures: Outbox::default(),
            fonts: Outbox::default(),
            shaders: Outbox::default(),
            meshes: Outbox::default(),
            skeletons: Outbox::default(),
            materials: Outbox::default(),
            texture_releases: Outbox::default(),
            font_releases: Outbox::default(),
            shader_releases: Outbox::default(),
            mesh_releases: Outbox::default(),
            skeleton_releases: Outbox::default(),
            material_releases: Outbox::default(),
        }
    }

    /// Its asset outboxes, as mail the importers can send from inside a
    /// compile (made once: a forwarder keeps up with relinking).
    fn asset_mail(&self, io: &Io) -> AssetMail {
        AssetMail {
            textures: mail(io.forward(self.textures)),
            fonts: mail(io.forward(self.fonts)),
            shaders: mail(io.forward(self.shaders)),
            meshes: mail(io.forward(self.meshes)),
            skeletons: mail(io.forward(self.skeletons)),
            materials: mail(io.forward(self.materials)),
            texture_releases: mail(io.forward(self.texture_releases)),
            font_releases: mail(io.forward(self.font_releases)),
            shader_releases: mail(io.forward(self.shader_releases)),
            mesh_releases: mail(io.forward(self.mesh_releases)),
            skeleton_releases: mail(io.forward(self.skeleton_releases)),
            material_releases: mail(io.forward(self.material_releases)),
        }
    }

    /// Make the preview (first step, or again once its files changed).
    fn start_preview(&mut self, io: &Io) {
        let mail = match &self.mail {
            Some(mail) => mail.clone(),
            None => self.mail.insert(self.asset_mail(io)).clone(),
        };
        // Its files before it loads them: a change while it loads is seen.
        let files = watch(&self.content, &self.path);
        self.say(io, Event::Working);
        match Preview::new(mail, &self.content, &self.path) {
            Ok(preview) => {
                self.say(io, preview.loaded());
                self.preview = Some(preview);
                self.failed = None;
            }
            Err(message) => {
                self.say(io, Event::Error { message });
                self.failed = Some(files);
            }
        }
    }

    fn say(&self, io: &Io, event: Event) {
        io.send(self.events, NetworkMail::event(&event));
    }
}

#[okami_block::block]
impl Block for PreviewMaterial {
    fn process(&mut self, io: &Io) {
        self.pool.extend(io.receive(self.returned));
        let watch_due = *io.read(self.watch_due);
        match &self.failed {
            None if self.preview.is_none() => self.start_preview(io),
            Some(files) if watch_due && *files != watch(&self.content, &self.path) => self.start_preview(io),
            _ => {}
        }
        let Some(preview) = &mut self.preview else {
            io.take(self.commands); // nothing to apply them to
            return;
        };
        for command in io.take(self.commands) {
            preview.command(command);
        }
        // A texture's values changed, another output or node is shown:
        // built again now (not at the next watch), so dragging a value
        // shows at once.
        // (`working` first, sent at once: the inspector's spinner turns
        // while it bakes.)
        if preview.asked() {
            io.send(self.events, NetworkMail::event(&Event::Working));
        }
        let before = preview.loaded();
        match preview.bake_if_asked() {
            // Another output: what it is said again.
            Some(Ok(())) if preview.loaded() != before => io.send(self.events, NetworkMail::event(&preview.loaded())),
            Some(Ok(())) => io.send(self.events, NetworkMail::event(&Event::Done)),
            Some(Err(message)) => io.send(self.events, NetworkMail::event(&Event::Error { message })),
            None => {}
        }
        if watch_due && preview.files_changed() {
            io.send(self.events, NetworkMail::event(&Event::Working));
        }
        if watch_due {
            match preview.reload_if_changed() {
                Some(Ok(())) => io.send(self.events, NetworkMail::event(&preview.loaded())),
                Some(Err(message)) => io.send(self.events, NetworkMail::event(&Event::Error { message })),
                None => {}
            }
        }
        if *io.read(self.frame_due) {
            let mut delta = self.pool.pop().unwrap_or_default();
            preview.frame(self.start.elapsed().as_secs_f64(), &mut delta);
            io.send(self.delta, delta);
        }
    }
}

/// The preview workstream's root.
pub type PreviewRoot = Phased<AwaitPreview, PreviewMaterial, Repeat>;
