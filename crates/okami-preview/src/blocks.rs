//! The **preview** workstream: every open inspector's preview, in the
//! project's helper beside the scene editor's tabs (one process, one GPU,
//! one renderer, one asset registry a project). The inspectors' commands
//! applied to their scenes, frames asked of the renderer when due and
//! passed on to be encoded, the previewed files watched.
//!
//! ```text
//!  vscode-link ──TabPreview──▶ preview (Phased)
//!                       ├─ begin     AwaitPreviews: sleeps until a command, frames drawn, a
//!                       │            frame due or the files' check; frames ──▶ encode
//!                       ├─ parallel  Previews: a Preview per tab (scene, values, camera, reload);
//!                       │            events ──▶ vscode-link; assets ──▶ render's uploader;
//!                       │            targets, RenderDelta ──▶ render
//!                       └─ end       Repeat
//!  render (the editor's too) … Readback ──previews──▶ AwaitPreviews;  encode ──unsent──▶ AwaitPreviews
//! ```
//!
//! A workstream of its own, not the editor's: baking a texture or compiling
//! a material takes as long as it takes, and no scene tab waits for it; and
//! the previews go on while a scene plays.
//!
//! **Each preview draws into a target of its own** (`preview:<tab>`), drawn
//! only when asked for ([`TargetMail::Draw`]), so its 60 frames a second
//! don't draw the scene tabs again, nor theirs it. **One render step asked
//! for at a time**, for every preview whose frame is due; at most 60 a
//! second each, and **at most two drawn and not yet shown** (the inspector
//! says `frame` for each it showed; a hidden one doesn't, so its preview
//! stops drawing).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use okami_block::{Block, Engine, In, Inbox, Io, Out, Outbox, Phase, Phased, Ports, Repeat, Tag, Waited, Workstream, WorkstreamId};
use okami_protocol::preview::TabPreview;
use okami_visual::{
    OffscreenTarget, RenderDelta, TARGETS, TargetMail,
    okami_asset::{Font, Heightmap, Loaded, Material, Mesh, ParticleSystem, Shader, Skeleton, Texture},
    runtime::FRAME_DELTA,
};

use crate::{
    AssetMail, Command, Event, Image, Preview,
    assets::nowhere,
    mail,
    tree::{TreePreview, is_tree},
    viewport::{PREVIEW, RenderRoot, Viewport, render_ports},
    vscode_link::VsCodeMail,
    watch,
};

/// Pixels on a side until the inspector says its window's (`size`).
pub const SIZE: u32 = 512;
/// What it can ask for (a larger window's frames are scaled up).
const SIZES: std::ops::RangeInclusive<u32> = 16..=2048;
/// At most this many frames a second (and only while fewer than
/// [`IN_FLIGHT`] wait to be shown).
const FPS: f64 = 60.0;
/// Frames drawn and not yet shown, at most: two, so the next is drawn
/// while the last is on its way (one would wait out the round trip).
const IN_FLIGHT: u32 = 2;
/// How often to look for changed files.
const WATCH: Duration = Duration::from_millis(250);
/// A frame that hasn't come back by then won't (it couldn't be read): ask
/// for the next.
const RENDER_TIMEOUT: Duration = Duration::from_secs(2);

/// [`AwaitPreviews`] → [`Previews`].
const COMMANDS: Tag<Vec<TabPreview>> = Tag::named("okami_preview::commands");
const FRAMES_DUE: Tag<Vec<String>> = Tag::named("okami_preview::frames_due");
const WATCH_DUE: Tag<bool> = Tag::named("okami_preview::watch_due");
/// [`Previews`] → [`AwaitPreviews`]: a preview built, or that isn't (its tab).
const BUILT: Tag<(String, bool)> = Tag::named("okami_preview::built");

/// The renderer's target the preview of `tab` draws into.
fn target_name(tab: &str) -> String {
    format!("{PREVIEW}{tab}")
}

/// A preview's pacing.
struct Pace {
    next_frame: Instant,
    /// Frames sent to be shown, not yet shown.
    in_flight: u32,
    /// There's something to draw (its file built).
    built: bool,
}

impl Pace {
    /// When it wants its next frame, if it can have one.
    fn wants(&self) -> Option<Instant> {
        (self.built && self.in_flight < IN_FLIGHT).then_some(self.next_frame)
    }
}

/// Keeps the previews asleep until there's something to do: a command from
/// an inspector, frames back from the renderer, the next frame due, or
/// the time to look at the files. Decides which previews' frames are due
/// (see the [module docs](self)), and passes each frame drawn on to the
/// encoder, naming its tab.
///
/// The preview workstream's Begin: waits on its inboxes
/// ([`Io::wait_any`]); with no preview open, only for one to be.
#[derive(Ports, Default)]
pub struct AwaitPreviews {
    /// From the link (its `ParseCommands`' `previews`).
    #[inbox]
    pub commands: Inbox<TabPreview>,
    /// From the render workstream (its `Readback`'s `previews`).
    #[inbox]
    pub drawn: Inbox<Vec<Image>>,
    /// From the encoder: frames it couldn't encode (as good as shown), by
    /// their tab.
    #[inbox]
    pub unsent: Inbox<Option<String>>,
    #[inbox(provides = BUILT)]
    pub built: Inbox<(String, bool)>,
    /// This step's commands, for [`Previews`] (not `frame`).
    #[output(provides = COMMANDS)]
    pub received: Out<Vec<TabPreview>>,
    /// The tabs to ask the renderer for a frame of this step.
    #[output(provides = FRAMES_DUE)]
    pub frames_due: Out<Vec<String>>,
    /// Look whether the previewed files changed this step.
    #[output(provides = WATCH_DUE)]
    pub watch_due: Out<bool>,
    /// To the encoder: each frame drawn.
    #[outbox]
    pub frames: Outbox<Image>,
    tabs: HashMap<String, Pace>,
    next_watch: Option<Instant>,
    /// When the frames being drawn were asked for, if any are, and whose.
    rendering: Option<Instant>,
    asked: HashSet<String>,
}

impl AwaitPreviews {
    fn wait(&self, io: &Io) -> Waited {
        let now = Instant::now();
        let frame = match self.rendering {
            Some(asked) => Some(asked + RENDER_TIMEOUT),
            None => self.tabs.values().filter_map(Pace::wants).min(),
        };
        let until = [frame, self.next_watch].into_iter().flatten().min();
        let timeout = until.map(|until| until.saturating_duration_since(now));
        io.wait_any(&[self.commands.into(), self.drawn.into(), self.unsent.into(), self.built.into()], timeout)
    }

    /// One of `tab`'s frames is done with.
    fn shown(&mut self, tab: &str) {
        if let Some(pace) = self.tabs.get_mut(tab) {
            pace.in_flight = pace.in_flight.saturating_sub(1);
        }
    }
}

#[okami_block::block]
impl Block for AwaitPreviews {
    fn process(&mut self, io: &Io) {
        io.write(self.frames_due).clear();
        *io.write(self.watch_due) = false;
        if self.wait(io) == Waited::Interrupted {
            return; // shutting down
        }
        let now = Instant::now();
        for TabPreview { tab, command } in io.receive(self.commands) {
            match command {
                Command::Frame => {
                    self.shown(&tab);
                    continue;
                }
                Command::Unknown => continue,
                Command::Open { .. } => {
                    self.tabs.insert(tab.clone(), Pace { next_frame: now, in_flight: 0, built: false });
                }
                Command::Close => {
                    self.tabs.remove(&tab);
                }
                _ => {}
            }
            io.write(self.received).push(TabPreview { tab, command });
        }
        for (tab, built) in io.receive(self.built) {
            if let Some(pace) = self.tabs.get_mut(&tab) {
                pace.built = built;
            }
        }
        for tab in io.receive(self.unsent).flatten() {
            self.shown(&tab);
        }
        for images in io.receive(self.drawn) {
            // Only the answer to the frames asked for.
            let answer = self.rendering.take().is_some();
            for mut image in images {
                let Some(tab) = image.target.as_deref().and_then(|name| name.strip_prefix(PREVIEW)).map(str::to_owned) else { continue };
                if let Some(pace) = self.tabs.get_mut(&tab).filter(|_| answer && self.asked.contains(&tab)) {
                    pace.in_flight += 1;
                    image.target = Some(tab);
                    io.send(self.frames, image);
                }
            }
        }
        if self.rendering.is_some_and(|asked| now >= asked + RENDER_TIMEOUT) {
            self.rendering = None;
        }
        self.next_watch = match self.next_watch {
            _ if self.tabs.is_empty() => None,
            Some(at) if now >= at => {
                *io.write(self.watch_due) = true;
                Some(now + WATCH)
            }
            at => at.or(Some(now + WATCH)),
        };
        if self.rendering.is_none() {
            self.asked.clear();
            for (tab, pace) in &mut self.tabs {
                if pace.wants().is_some_and(|at| now >= at) {
                    // A frame behind: from now, not a burst.
                    pace.next_frame = (pace.next_frame + Duration::from_secs_f64(1.0 / FPS)).max(now);
                    self.asked.insert(tab.clone());
                }
            }
            if !self.asked.is_empty() {
                self.rendering = Some(now);
                io.write(self.frames_due).extend(self.asked.iter().cloned());
            }
        }
    }
}

/// What draws a tab's preview: a generator's ([`Preview`]) or an animation
/// tree's ([`TreePreview`]).
pub(crate) trait Drawing: Send {
    /// What its editor asked.
    fn command(&mut self, command: Command);
    /// Everything it put in the scene taken away, into `delta`.
    fn clear(&mut self, delta: &mut RenderDelta);
    /// What was built, for its editor.
    fn loaded(&self) -> Event;
    /// Whether [`bake_if_asked`](Self::bake_if_asked) has work worth saying.
    fn asked(&self) -> bool;
    fn bake_if_asked(&mut self) -> Option<Result<(), String>>;
    fn files_changed(&self) -> bool;
    fn reload_if_changed(&mut self) -> Option<Result<(), String>>;
    /// What changed in it by `time` (seconds), into `delta`.
    fn frame(&mut self, time: f64, delta: &mut RenderDelta);
}

impl Drawing for Preview {
    fn command(&mut self, command: Command) {
        self.command(command);
    }
    fn clear(&mut self, delta: &mut RenderDelta) {
        self.clear(delta);
    }
    fn loaded(&self) -> Event {
        self.loaded()
    }
    fn asked(&self) -> bool {
        self.asked()
    }
    fn bake_if_asked(&mut self) -> Option<Result<(), String>> {
        self.bake_if_asked()
    }
    fn files_changed(&self) -> bool {
        self.files_changed()
    }
    fn reload_if_changed(&mut self) -> Option<Result<(), String>> {
        self.reload_if_changed()
    }
    fn frame(&mut self, time: f64, delta: &mut RenderDelta) {
        self.frame(time, delta);
    }
}

/// An open inspector's preview.
struct Tab {
    /// The generator file, `#<generator>.<output>` after it for that
    /// output first; or an animation tree's.
    path: String,
    start: Instant,
    /// Its target, and the side its next frame is to have.
    texture: Arc<OffscreenTarget>,
    side: u32,
    /// `None`: not built yet, or it doesn't build.
    preview: Option<Box<dyn Drawing>>,
    /// The files as they were when it last failed to.
    failed: Option<Vec<(PathBuf, Option<SystemTime>)>>,
    /// Commands that came before it was built, for once it is.
    held: Vec<Command>,
    /// The unsaved files it was told of before it was built.
    unsaved: BTreeMap<String, String>,
}

/// Every open inspector's [`Preview`]: its stand-in scene, the values and
/// camera the inspector sets, reloaded when its files change; says what
/// came of it (`loaded`, errors), and when frames are due, mails the
/// renderer what changed (one `RenderDelta`, tagged `FRAME_DELTA`) and
/// which targets to draw.
///
/// What's previewed and the previews' own assets (meshes, a font, the
/// shaders and textures a material names) go to the renderer's uploader
/// through its outboxes ([`add_previews`] connects them: content provides
/// their tags in the helper). One that doesn't build is said, and tried
/// again when its files change or another output is shown.
#[derive(Ports)]
pub struct Previews {
    content: PathBuf,
    /// Where it's compiled to.
    out: PathBuf,
    viewport: Viewport,
    tabs: BTreeMap<String, Tab>,
    /// Where their assets go (its outboxes), once made.
    mail: Option<AssetMail>,
    #[input(take, requests = COMMANDS)]
    pub commands: In<Vec<TabPreview>>,
    #[input(requests = FRAMES_DUE)]
    pub frames_due: In<Vec<String>>,
    #[input(requests = WATCH_DUE)]
    pub watch_due: In<bool>,
    #[outbox(requests = BUILT)]
    pub built: Outbox<(String, bool)>,
    /// To the link: events for the inspectors, each naming its tab.
    #[outbox]
    pub events: Outbox<VsCodeMail>,
    /// To the renderer's `Target`: the previews' pictures.
    #[outbox(requests = TARGETS)]
    pub targets: Outbox<TargetMail>,
    #[outbox(requests = FRAME_DELTA)]
    pub delta: Outbox<RenderDelta>,
    #[outbox]
    pub textures: Outbox<Loaded<Texture>>,
    #[outbox]
    pub fonts: Outbox<Loaded<Font>>,
    #[outbox]
    pub shaders: Outbox<Loaded<Shader>>,
    #[outbox]
    pub meshes: Outbox<Loaded<Mesh>>,
    #[outbox]
    pub skeletons: Outbox<Loaded<Skeleton>>,
    #[outbox]
    pub materials: Outbox<Loaded<Material>>,
    #[outbox]
    pub particles: Outbox<Loaded<ParticleSystem>>,
    #[outbox]
    pub heightmaps: Outbox<Loaded<Heightmap>>,
}

/// `{"type":"loaded","tab":"t3",...}`.
#[derive(serde::Serialize)]
struct Said<'a> {
    tab: &'a str,
    #[serde(flatten)]
    event: Event,
}

impl Previews {
    /// Previews of the generator files and animation trees of the content
    /// folder `content` (compiled to `out`),
    /// their pictures made with `viewport`'s device.
    pub fn new(content: impl Into<PathBuf>, out: impl Into<PathBuf>, viewport: Viewport) -> Self {
        Self {
            content: content.into(),
            out: out.into(),
            viewport,
            tabs: BTreeMap::new(),
            mail: None,
            commands: In::default(),
            frames_due: In::default(),
            watch_due: In::default(),
            built: Outbox::default(),
            events: Outbox::default(),
            targets: Outbox::default(),
            delta: Outbox::default(),
            textures: Outbox::default(),
            fonts: Outbox::default(),
            shaders: Outbox::default(),
            meshes: Outbox::default(),
            skeletons: Outbox::default(),
            materials: Outbox::default(),
            particles: Outbox::default(),
            heightmaps: Outbox::default(),
        }
    }

    /// Its asset outboxes, as mail the importers can send from inside a
    /// compile (a forwarder keeps up with relinking). What's dropped is
    /// content's to say.
    fn asset_mail(&self, io: &Io) -> AssetMail {
        AssetMail {
            textures: mail(io.forward(self.textures)),
            fonts: mail(io.forward(self.fonts)),
            shaders: mail(io.forward(self.shaders)),
            meshes: mail(io.forward(self.meshes)),
            skeletons: mail(io.forward(self.skeletons)),
            materials: mail(io.forward(self.materials)),
            particles: mail(io.forward(self.particles)),
            heightmaps: mail(io.forward(self.heightmaps)),
            texture_releases: nowhere(),
            font_releases: nowhere(),
            shader_releases: nowhere(),
            mesh_releases: nowhere(),
            skeleton_releases: nowhere(),
            material_releases: nowhere(),
            particle_releases: nowhere(),
            heightmap_releases: nowhere(),
        }
    }

    fn say(&self, io: &Io, tab: &str, event: Event) {
        io.send(self.events, VsCodeMail::event(&Said { tab, event }));
    }

    /// What `tab` was told to do; what it took out of the scene into `gone`.
    fn command(&mut self, io: &Io, tab: String, command: Command, gone: &mut RenderDelta) {
        match command {
            Command::Open { path } => {
                self.close(io, &tab, gone);
                let format = self.viewport.offscreen.format();
                let texture = Arc::new(OffscreenTarget::new(&self.viewport.gpu, SIZE, SIZE, format));
                io.send(self.targets, TargetMail::Add { name: target_name(&tab), texture: texture.clone(), on_demand: true });
                let start = Instant::now();
                self.tabs.insert(tab, Tab { path, start, texture, side: SIZE, preview: None, failed: None, held: Vec::new(), unsaved: BTreeMap::new() });
            }
            Command::Close => self.close(io, &tab, gone),
            command => {
                let Some(open) = self.tabs.get_mut(&tab) else { return };
                if let Command::Size { side } = command {
                    open.side = side.clamp(*SIZES.start(), *SIZES.end());
                    return;
                }
                match &mut open.preview {
                    Some(preview) => preview.command(command),
                    None => {
                        // Another output may build where this one doesn't.
                        if let Command::Show { output: Some(output), .. } = &command {
                            let file = open.path.split('#').next().unwrap_or_default();
                            open.path = format!("{file}#{output}");
                            open.failed = None;
                        }
                        // (Perhaps what mends it.)
                        if let Command::Unsaved { files } = command {
                            open.failed = None;
                            open.unsaved = files;
                            return;
                        }
                        // (Where a tree is: only where it is now.)
                        if matches!(command, Command::Pose { .. }) {
                            open.held.retain(|held| !matches!(held, Command::Pose { .. }));
                        }
                        open.held.push(command);
                    }
                }
            }
        }
    }

    fn close(&mut self, io: &Io, tab: &str, gone: &mut RenderDelta) {
        let Some(open) = self.tabs.remove(tab) else { return };
        if let Some(mut preview) = open.preview {
            let mut delta = RenderDelta::default();
            preview.clear(&mut delta);
            gone.append(&mut delta);
        }
        io.send(self.targets, TargetMail::Remove { name: target_name(tab) });
    }

    /// Build the preview of `name` (first, or again once its files
    /// changed).
    fn build(&self, io: &Io, mail: AssetMail, name: &str, tab: &mut Tab) {
        // Its files before it loads them: a change while it loads is seen.
        let files = watch(&self.content, &tab.path);
        self.say(io, name, Event::Working);
        let (target, unsaved) = (target_name(name), tab.unsaved.clone());
        let built: Result<Box<dyn Drawing>, String> = if is_tree(&tab.path) {
            TreePreview::new(mail, &self.content, &self.out, &tab.path, target, unsaved).map(|p| Box::new(p) as _)
        } else {
            Preview::new_beside(mail, &self.content, &tab.path, target, unsaved).map(|p| Box::new(p) as _)
        };
        match built {
            Ok(mut preview) => {
                self.say(io, name, preview.loaded());
                for command in tab.held.drain(..) {
                    preview.command(command);
                }
                tab.preview = Some(preview);
                tab.failed = None;
            }
            Err(message) => {
                self.say(io, name, Event::Error { message });
                tab.failed = Some(files);
            }
        }
        io.send(self.built, (name.to_owned(), tab.preview.is_some()));
    }

    /// Build what changed again: asked for, or (`watch_due`) in its files.
    fn rebuild(&self, io: &Io, name: &str, preview: &mut dyn Drawing, watch_due: bool) {
        // A texture's values changed, another output or node is shown:
        // built again now (not at the next watch), so dragging a value
        // shows at once.
        // (`working` first, sent at once: the inspector's spinner turns
        // while it bakes.)
        if preview.asked() {
            self.say(io, name, Event::Working);
        }
        let before = preview.loaded();
        match preview.bake_if_asked() {
            // Another output: what it is said again.
            Some(Ok(())) if preview.loaded() != before => self.say(io, name, preview.loaded()),
            Some(Ok(())) => self.say(io, name, Event::Done),
            Some(Err(message)) => self.say(io, name, Event::Error { message }),
            None => {}
        }
        if watch_due && preview.files_changed() {
            self.say(io, name, Event::Working);
            match preview.reload_if_changed() {
                Some(Ok(())) => self.say(io, name, preview.loaded()),
                Some(Err(message)) => self.say(io, name, Event::Error { message }),
                None => {}
            }
        }
    }
}

#[okami_block::block]
impl Block for Previews {
    fn process(&mut self, io: &Io) {
        let mail = match &self.mail {
            Some(mail) => mail.clone(),
            None => self.mail.insert(self.asset_mail(io)).clone(),
        };
        let mut delta = RenderDelta::default();
        for TabPreview { tab, command } in io.take(self.commands) {
            self.command(io, tab, command, &mut delta);
        }
        let watch_due = *io.read(self.watch_due);
        let due = io.read(self.frames_due);
        let mut names = Vec::new();
        let mut tabs = std::mem::take(&mut self.tabs);
        for (name, tab) in &mut tabs {
            match &tab.failed {
                None if tab.preview.is_none() => self.build(io, mail.clone(), name, tab),
                Some(files) if watch_due && *files != watch(&self.content, &tab.path) => self.build(io, mail.clone(), name, tab),
                _ => {}
            }
            let Some(preview) = &mut tab.preview else { continue };
            self.rebuild(io, name, preview.as_mut(), watch_due);
            if due.contains(name) {
                // Now, not when it's told: no frame of it is being drawn or
                // read back (one's asked for at a time).
                tab.texture.resize(&self.viewport.gpu, tab.side, tab.side);
                let mut changed = RenderDelta::default();
                preview.frame(tab.start.elapsed().as_secs_f64(), &mut changed);
                delta.append(&mut changed);
                names.push(target_name(name));
            }
        }
        self.tabs = tabs;
        if names.is_empty() && delta.is_empty() {
            return;
        }
        // Before the delta: the step it wakes draws them.
        if !names.is_empty() {
            io.send(self.targets, TargetMail::Draw { names });
        }
        io.send(self.delta, delta);
    }
}

/// The preview workstream's root.
pub type PreviewRoot = Phased<AwaitPreviews, Previews, Repeat>;

/// The preview workstream as [`add_previews`] made it: its id, and what's
/// left to connect.
pub struct PreviewHandles {
    pub id: WorkstreamId,
    /// The inspectors' commands (the link's `previews`).
    pub commands: Inbox<TabPreview>,
    /// The encoder's.
    pub unsent: Inbox<Option<String>>,
    /// The frames drawn, for the encoder.
    pub frames: Outbox<Image>,
    /// What the previews say, for the link.
    pub events: Outbox<VsCodeMail>,
}

/// Add the preview workstream to `engine`, previewing the generator files
/// and animation trees of the content folder `content` (compiled to `out`) with the renderer `render` (made by
/// [`add_render`](crate::viewport::add_render) with `viewport`): connected
/// to it, not to the link and the encoder.
pub fn add_previews(
    engine: &mut Engine,
    render: WorkstreamId,
    viewport: Viewport,
    content: impl Into<PathBuf>,
    out: impl Into<PathBuf>,
) -> Result<PreviewHandles, String> {
    let err = |err: okami_block::EngineError| err.to_string();
    let root = Phased::new(AwaitPreviews::default(), Previews::new(content, out, viewport), Repeat::default())
        .named(Phase::Begin, "await work")
        .named(Phase::Parallel, "previews");
    let id = engine.add("preview", Workstream::build(root).map_err(|err| err.to_string())?);
    engine.set_icon(id, "symbol-color").map_err(err)?;
    let root = engine.root::<PreviewRoot>(id).map_err(err)?;
    let begin = engine.get(root.begin).map_err(err)?;
    let (commands, drawn, unsent, frames) = (begin.commands, begin.drawn, begin.unsent, begin.frames);
    let previews = engine.get(root.parallel).map_err(err)?;
    let events = previews.events;
    let (particles, heightmaps) = (previews.particles, previews.heightmaps);
    let (textures, fonts, shaders) = (previews.textures, previews.fonts, previews.shaders);
    let (meshes, skeletons, materials) = (previews.meshes, previews.skeletons, previews.materials);
    let uploader = engine.get(engine.root::<RenderRoot>(render).map_err(err)?.begin).map_err(err)?.uploader;
    let uploader = engine.get(uploader).map_err(err)?;
    let (to_particles, to_heightmaps) = (uploader.particles, uploader.heightmaps);
    let to = (uploader.textures, uploader.fonts, uploader.shaders, uploader.meshes, uploader.skeletons, uploader.materials);
    engine.connect_mail(textures, to.0).map_err(err)?;
    engine.connect_mail(fonts, to.1).map_err(err)?;
    engine.connect_mail(shaders, to.2).map_err(err)?;
    engine.connect_mail(meshes, to.3).map_err(err)?;
    engine.connect_mail(skeletons, to.4).map_err(err)?;
    engine.connect_mail(materials, to.5).map_err(err)?;
    engine.connect_mail(particles, to_particles).map_err(err)?;
    engine.connect_mail(heightmaps, to_heightmaps).map_err(err)?;
    engine.connect_mail(render_ports(engine, render)?.previews, drawn).map_err(err)?;
    Ok(PreviewHandles { id, commands, unsent, frames, events })
}
