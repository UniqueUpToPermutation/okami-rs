//! Rendering in a running engine: the **`render` workstream** (a thread of
//! its own) and the `render` engine module that adds it. Register it with
//! [`register`](crate::register).
//!
//! ```toml
//! # config/render.toml
//! vsync = true                 # wait for the display (no tearing; may add up to a frame of latency)
//! queued_frames = 1            # with vsync, pictures on their way to the display (1 to 3): more lag, but slow
//!                              # frames are hidden by those waiting
//!
//! layers = ["scene"]           # the picture's stack of passes (docs/design/render-stack.md); left
//! passes = [                   # out, it's this one
//!   { type = "color" },        # what's opaque; `color` and `depth`: "keep" what's below, or "clear" it
//!   { type = "transparent" },  # what's blended, back to front
//!   { type = "post" },         # post-processing
//! ]
//!
//! [shadows]                    # how the scene's shadow-casting light draws them
//! distance = 30.0              # how far from the camera shadows reach
//! cascades = 4                 # shadow maps sharing that distance (1 to 4): near ones sharp
//! map_size = 1024              # each map's size, in texels each way: 512, 1024, 1536 or 2048
//! blend = 0.2                  # how much of each map's part of the view turns gradually into the next one's
//!
//! [terrain]
//! detail = 1.0                 # times each terrain's own
//!
//! [meshes]
//! detail = 1.0                 # how fine far meshes are (docs/design/lod.md)
//! smallest = 1.0               # pixels: what's smaller isn't drawn
//!
//! [antialiasing]               # docs/design/antialiasing.md
//! mode = "none"                # smooth edges: "fxaa" (in the finished picture), "msaa" (several samples a pixel)
//! samples = 4                  # how many: 2, 4 or 8 (the next lower there is, where the GPU lacks it)
//!
//! [corrections]                # playing together: what the host puts right is drawn there bit by bit
//! half_life = 0.1              # seconds until half of it is made up for; 0: at once
//! furthest = 4.0               # further off than this, it's there at once
//! ```
//!
//! A profile (docs/design/profiles.md) is a file of its own,
//! `config/profiles/render/outdoors.toml`, with only what it changes of that. A scene
//! with a `RenderProfile` naming it is drawn with its `shadows`, `terrain`, `meshes`, `antialiasing` and `occlusion`.
//!
//! ```text
//!  startup workstream (entry thread, once)          render thread
//!  ───────────────────────────────────────          ─────────────
//!  winit: OpenWindow ── WINDOW ──▶ render: OpenGpu
//!                                  surface, GPU ── mail, tag SURFACE ──▶ Begin: AwaitDisplay
//!
//!  the sim (okami-sim) ── RenderDelta, FRAME_DELTA ──▶ Begin (RenderBegin), in order:
//!                                                       AwaitDeltas: parks until a delta comes (not on
//!                         ◀── the previous delta, emptied, DRAWN ──  its first step); joins every one
//!                                                                    that came, for database load
//!  content ── Loaded<T>, Release<T> ─────────────────▶  Target: the RenderContext; this frame's target
//!                                                       GpuUploader: backends made and dropped (a delta)
//!                                                     Parallel (RenderParallel): database load applies
//!                                                       both deltas and refreshes the pins; then
//!                                                       Frame, Picks ─▶ a renderer per kind
//!                                                       (side by side: its prep lists its draws, its
//!                                                       colour/ID sub-blocks record them as bundles,
//!                                                       its shadow sub-block draws into the map)
//!                                                       ─▶ TransparentSort: the kinds' blended draws, back to front
//!                                                       ─▶ the stack: a block per pass (ColorPass, TransparentPass)
//!                                                       ─▶ HdrPasses: their bundles, one render pass (HDR)
//!                                                       ─▶ PostEffects: the camera's effects over light
//!                                                       ─▶ TonemapPass: to the target
//!                                                       ─▶ Fxaa: its edges smoothed, if asked for
//!                                                       ─▶ PostEffects: its effects over the screen's colours
//!                                                       ─▶ DisplayPasses: the stack's passes after `post`
//!                                                       ─▶ Present
//!                                                       ─▶ IdPass (on a click): the ID bundles, read back
//!                                                     End: Repeat
//! ```
//!
//! - **The window comes from another module** (okami-ui's `winit`): this
//!   module's startup block ([`OpenGpu`]) requests the
//!   [`okami_engine::window::WINDOW`] tag. No window (no window module, or
//!   it couldn't open one): the block fails, and the engine doesn't run.
//! - **The surface and the GPU are made in the startup workstream**, on
//!   the program's entry thread, which runs the window's event loop (on
//!   macOS, surfaces must be made on the main thread). No usable GPU is a
//!   startup failure too. They reach the render thread by mail, tagged
//!   [`SURFACE`]; the render thread starts only after startup.
//! - **It draws only when a delta arrives** (blocks.md decision 27; owner:
//!   no redrawing unchanged frames): a sim mails a [`RenderDelta`] (what
//!   changed in its scene since its previous one, made by its database store)
//!   through an outbox requesting [`FRAME_DELTA`], and runs its next step
//!   while this one draws. The Begin phase ([`AwaitDeltas`], no timeout)
//!   **parks the render thread** until one comes, then joins **every**
//!   delta that came, in order, into the one it hands to database load: none may
//!   be skipped, or its changes would be lost. **Its first step doesn't
//!   wait**, so the window gets one (black) frame even without a sim. The
//!   clear colour is the sim's to set, like everything in the
//!   scene (`[modules.sim] clear_color`).
//! - **With a fixed tick** (`okami_sim::Timing::Fixed`; docs/design/multiplayer.md
//!   §1) the two are decoupled: the sim steps by the clock, and this draws as
//!   often as the display takes a frame, between the last two ticks: a little
//!   in the past, never a guess. The scene's world keeps the tick before, and
//!   what moves is read as it's [`Shown`](okami_ecs::Shown).
//! - **The scene lives in the workstream's ECS**, a mirror of the sim's
//!   (with entities of its own), **and so do the GPU backends** (its asset
//!   section, by asset key). **Database load applies the deltas, in
//!   Parallel** (on the pool, not on the render thread's Begin), before it
//!   refreshes the pins, so the frame drawn includes them; the passes read
//!   the scene and the backends through query and asset pins. Other
//!   Parallel blocks may read them too.
//! - **Assets arrive by mail** ([`GpuUploader`](crate::GpuUploader)): content
//!   (or a game making them in code) announces each `Loaded<T>` and
//!   `Release<T>`; the uploader turns them into backends. A draw whose
//!   assets have no backend yet isn't drawn.
//! - **Deltas circulate** (the sim's are reused, nothing allocates per
//!   frame once warm, but for components owning memory): Begin keeps the
//!   newest delta it received (emptied) and mails the one it held before
//!   back to whoever provides [`DRAWN`]. Holding one keeps the sim's
//!   pacing: with n deltas, it runs at most n − 1 frames ahead. The inbox
//!   never drops one (mailboxes are lossless), however many are on their way.
//! - **Not redrawn on its own:** a resize (or an uncovered window) shows
//!   the last frame until the next delta comes.
//! - GPU errors are logged, never a panic (wgpu's default is to panic).

use std::{collections::VecDeque, time::Duration};

use okami_block::{Block, Child, In, Inbox, Io, LinkError, Linker, Out, Outbox, Phase, Phased, Ports, Registrar, Repeat, Tag, Waited, Workstream};
use okami_asset::{AssetKey, Mesh, Resource};
use okami_core::Instant;
use okami_ecs::{Easing, Ecs, EcsParallel, Jump, WorldTime, WorldTransform};
use okami_engine::{
    ConfigInfo, Configure, Module, ModuleError, PropertiesExt, PropertyEditor, PropertyValue, RENDER_CONFIG, Registry, Schedule, Settings, Stage, infer_properties,
    window::{WINDOW, WindowPort},
};
use serde::Deserialize;

use crate::{
    Animated, AntialiasingSettings, BoundsTree, ColorPass, DisplayPasses, Draws, Frame, GpuUploader, Fxaa, HdrPasses, IdPass, MeshSettings, OcclusionPass, OcclusionQuality, OcclusionSettings, ParticleRenderer, Picks, PostEffects, Present, Profiles, RenderOptions, RenderStack, ShadowSettings, ShowBounds, TerrainSettings, StackPass, TonemapPass, TransparentPass, TransparentSort, Visibility,
    VisibilitySettings,
    debug::{AwaitDebugDraw, DebugRenderer}, RenderDelta, SkyRenderer, SpriteRenderer, Target, TerrainRenderer, TextRenderer,
    skinned_mesh::{SkinnedDraw, SkinnedRenderer}, static_mesh::{MeshDraw, MeshRenderer},
    target::{AwaitDisplay, SURFACE, WindowSurface},
    ticks::{Playback, TICKS, Tick}, Camera, InstanceValues, MaterialValues, Pose, RenderSceneGlobals, sprite::SpriteDraw,
    text::TextDraw,
};

/// The label of the workstream the `render` module adds.
pub const WORKSTREAM: &str = "render";

/// The tag of the render workstream's inbox for frame deltas: a sim's
/// outbox requests it.
pub const FRAME_DELTA: Tag<RenderDelta> = Tag::named("okami_visual::render::frame_delta");

/// The tag a sim's inbox provides to get applied deltas back (emptied), to
/// refill.
pub const DRAWN: Tag<RenderDelta> = Tag::named("okami_visual::render::drawn");

/// The meshes this step's deltas name that are loaded (made in code, or
/// read): [`AwaitDeltas`] says them, [`GpuUploader`](crate::GpuUploader)
/// waits for those it hasn't had yet.
pub const NAMED_MESHES: Tag<Vec<AssetKey>> = Tag::named("okami_visual::render::named_meshes");

/// The render inbox's capacity. It never drops a delta (a dropped delta
/// would lose its changes): the render workstream isn't real-time, so its
/// mailboxes grow as needed and this is only their size if one were fixed.
pub const DELTA_CAPACITY: usize = 64;

/// With fixed ticks, frames are at least this far apart when nothing else
/// holds them back.
const SHORTEST_FRAME: Duration = Duration::from_millis(2);

/// Make the `render` module available to `config/engine.toml`.
pub fn register(registry: &mut Registry) {
    registry.add("render", |settings| Ok(Box::new(RenderModule::new(RenderSettings::read(settings)?))));
    registry.configure("render", config_info());
}

/// The **Renderer Settings** in VS Code: what can change while it runs
/// ([`RenderOptions`]' tables), and how corrections are eased, which a scene's profile can't change. Its layers the page reads from the file.
fn config_info() -> ConfigInfo {
    let shadows = infer_properties(&ShadowSettings::default())
        .doc("distance", "How far from the camera shadows reach, in world units. Beyond it things are lit (shadows fade out over the last tenth). Smaller is sharper.")
        .doc("cascades", "How many shadow maps share that distance: each covers a slice of the view, near ones small and sharp, far ones large and coarse.")
        .doc("map_size", "Each shadow map's size, in texels each way. Bigger is sharper and uses more memory (4 bytes a texel, per cascade).")
        .doc("blend", "How much of each slice, at its far end, blends into the next one's map, so no line shows where shadows get coarser. What's there reads two maps instead of one. 0: no blending.")
        .editor("distance", PropertyEditor::Float { min: Some(1.0), max: Some(2000.0) })
        .editor("cascades", PropertyEditor::Int { min: Some(1), max: Some(crate::MAX_CASCADES as i64) })
        .editor("map_size", PropertyEditor::Choice { options: crate::SHADOW_MAP_SIZES.map(|size| PropertyValue::Int(size.into())).into() })
        .editor("blend", PropertyEditor::Float { min: Some(0.0), max: Some(1.0) });
    let terrain = infer_properties(&TerrainSettings::default())
        .doc("detail", "Times each terrain's own detail: at 2, fine ground reaches twice as far, for about four times the patches. The two together are never less than 1.")
        .editor("detail", PropertyEditor::Float { min: Some(0.25), max: Some(4.0) });
    let meshes = infer_properties(&MeshSettings::default())
        .doc("detail", "How fine far meshes are. At 1, a simpler version is drawn once it's about a pixel off, which can't be seen; at 2, half a pixel; at 0.5, two pixels, for a slow machine. 0: always every triangle.")
        .doc("smallest", "What's smaller than this on the screen, in pixels, isn't drawn, nor its shadow. 0: everything is.")
        .editor("detail", PropertyEditor::Float { min: Some(0.0), max: Some(4.0) })
        .editor("smallest", PropertyEditor::Float { min: Some(0.0), max: Some(20.0) });
    let antialiasing = infer_properties(&AntialiasingSettings::default())
        .doc("mode", "How the staircases along edges are smoothed. fxaa: found in the finished picture, cheap; small detail gets a little softer. msaa: several samples a pixel, exact along geometry's outlines, nothing softer; not for edges a shader makes (cut-outs, highlights), and it takes more memory.")
        .editor("mode", PropertyEditor::Choice { options: crate::Antialiasing::ALL.map(|mode| PropertyValue::Text(mode.name().into())).into() })
        .doc("samples", "With msaa: how many samples a pixel. More is smoother, and takes more memory (12 bytes a pixel each). Every GPU has 4; where one hasn't got 2 or 8 (the browser never has), 4 is used.")
        .editor("samples", PropertyEditor::Choice { options: crate::MSAA_SAMPLES.map(|samples| PropertyValue::Int(samples.into())).into() });
    let occlusion = infer_properties(&OcclusionSettings::default())
        .doc("quality", "How finely it's worked out how dark corners and creases are made. In every scene with an Ambient, whose occlusion_radius and occlusion_strength say how far and how dark; a radius of 0: not in that scene. low: at half the size, for slow machines; off: not at all.")
        .editor("quality", PropertyEditor::Choice { options: OcclusionQuality::ALL.map(|quality| PropertyValue::Text(quality.name().into())).into() });
    let corrections = infer_properties(&Easing::default())
        .doc("half_life", "Playing together: what the host puts right is drawn there bit by bit. Seconds until half of it is made up for; 0: at once.")
        .doc("furthest", "Further off than this, in world units, it's there at once.")
        .editor("half_life", PropertyEditor::Float { min: Some(0.0), max: Some(1.0) })
        .editor("furthest", PropertyEditor::Float { min: Some(0.0), max: Some(100.0) });
    ConfigInfo::new("Renderer Settings")
        .icon("device-camera")
        .about("Shadows, antialiasing and render layers")
        .section("shadows", "Shadows", shadows)
        .section("terrain", "Terrain", terrain)
        .section("meshes", "Meshes", meshes)
        .section("antialiasing", "Antialiasing", antialiasing)
        .section("occlusion", "Ambient Occlusion", occlusion)
        .section("corrections", "Corrections", corrections)
}

/// What [`RenderSettings::queued_frames`] can be.
pub const QUEUED_FRAMES: std::ops::RangeInclusive<u32> = 1..=3;

/// `config/render.toml`, checked as it's read ([`RenderStack::new`]).
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "SettingsFile")]
pub struct RenderSettings {
    /// Wait for the display's refresh: no tearing, but up to a frame more
    /// latency. Off: present at once.
    pub vsync: bool,
    /// With `vsync`, how many finished pictures may be on their way to the display
    /// ([`QUEUED_FRAMES`]). Each is a refresh between what's pressed and what's seen; with
    /// one, the CPU's and GPU's work for a frame must fit in a refresh together, or
    /// it's shown a refresh late.
    pub queued_frames: u32,
    /// How shadows are drawn (`[shadows]` in `config/render.toml`).
    pub shadows: ShadowSettings,
    /// How terrain is (`[terrain]` in `config/render.toml`).
    pub terrain: TerrainSettings,
    /// How fine far meshes are (`[meshes]` in `config/render.toml`).
    pub meshes: MeshSettings,
    /// How edges are smoothed (`[antialiasing]` in `config/render.toml`).
    pub antialiasing: AntialiasingSettings,
    /// How ambient occlusion is worked out (`[occlusion]` in `config/render.toml`).
    pub occlusion: OcclusionSettings,
    /// How what a game's host puts right is eased (`[corrections]` in `config/render.toml`).
    pub corrections: Easing,
    /// Other settings scenes can ask for (`config/profiles/render/`).
    pub profiles: Profiles,
    /// The passes that draw the picture (`layers`, `passes`).
    pub stack: RenderStack,
    /// Culling, and drawing the bounds: for tests and examples, not in the
    /// config (culling is always on in a project).
    pub visibility: VisibilitySettings,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            vsync: true,
            queued_frames: 1,
            shadows: ShadowSettings::default(),
            terrain: TerrainSettings::default(),
            meshes: MeshSettings::default(),
            antialiasing: AntialiasingSettings::default(),
            occlusion: OcclusionSettings::default(),
            corrections: Easing::default(),
            profiles: Profiles::default(),
            stack: RenderStack::default(),
            visibility: VisibilitySettings::default(),
        }
    }
}

/// [`RenderSettings`] as the file has them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
struct SettingsFile {
    vsync: bool,
    queued_frames: u32,
    shadows: ShadowSettings,
    terrain: TerrainSettings,
    meshes: MeshSettings,
    antialiasing: AntialiasingSettings,
    occlusion: OcclusionSettings,
    corrections: Easing,
    /// (Here once: files of their own now.)
    profiles: Option<toml::Value>,
    layers: Vec<String>,
    passes: Vec<StackPass>,
}

impl Default for SettingsFile {
    fn default() -> Self {
        let RenderSettings { vsync, queued_frames, shadows, terrain, meshes, antialiasing, occlusion, corrections, stack, .. } = RenderSettings::default();
        Self { vsync, queued_frames, shadows, terrain, meshes, antialiasing, occlusion, corrections, profiles: None, layers: stack.layers().to_vec(), passes: stack.passes().to_vec() }
    }
}

impl TryFrom<SettingsFile> for RenderSettings {
    type Error = String;

    fn try_from(file: SettingsFile) -> Result<Self, String> {
        let stack = RenderStack::new(file.layers, file.passes)?;
        let options = RenderOptions { shadows: file.shadows, terrain: file.terrain, meshes: file.meshes, antialiasing: file.antialiasing, occlusion: file.occlusion };
        if file.profiles.is_some() {
            return Err("profiles are files of their own now: `[profiles.<name>.shadows]` is `[shadows]` in config/profiles/render/<name>.toml".into());
        }
        if let Some(name) = options.shadows.layers.iter().flatten().find(|name| !stack.layers().contains(name)) {
            return Err(format!("`shadows.layers`: no layer \"{name}\" in `layers` ({})", stack.layers().join(", ")));
        }
        if !QUEUED_FRAMES.contains(&file.queued_frames) {
            return Err(format!("`queued_frames` must be from {} to {}, not {}", QUEUED_FRAMES.start(), QUEUED_FRAMES.end(), file.queued_frames));
        }
        let Easing { half_life, furthest } = file.corrections;
        // (`inf` is fine: nothing's too far to ease.)
        if !(0.0..=10.0).contains(&half_life) || furthest.is_nan() || furthest < 0.0 {
            return Err(format!("`corrections`: `half_life` must be from 0 to 10 seconds and `furthest` not below 0, not {half_life} and {furthest}"));
        }
        let RenderOptions { shadows, terrain, meshes, antialiasing, occlusion } = options;
        Ok(Self { vsync: file.vsync, queued_frames: file.queued_frames, shadows, terrain, meshes, antialiasing, occlusion, corrections: file.corrections, stack, ..Self::default() })
    }
}

impl RenderSettings {
    /// The project's, with its profiles. An error names the file.
    pub fn read(settings: &Settings) -> Result<Self, String> {
        let mut read: Self = settings.parse().map_err(|err| format!("{RENDER_CONFIG}: {}", err.message()))?;
        let profiles = settings.parse_profiles::<Self>("render")?;
        read.profiles = Profiles::new(profiles.into_iter().map(|(name, its)| {
            let more = (its.vsync, its.queued_frames, its.corrections, &its.stack) != (read.vsync, read.queued_frames, read.corrections, &read.stack);
            (name, its.live().options, more)
        }));
        Ok(read)
    }

    /// The settings that can change while it runs.
    pub fn live(&self) -> LiveRenderSettings {
        LiveRenderSettings {
            options: RenderOptions { shadows: self.shadows.clone(), terrain: self.terrain, meshes: self.meshes, antialiasing: self.antialiasing, occlusion: self.occlusion },
            profiles: self.profiles.clone(),
        }
    }
}

/// The tag of [`Frame`]'s inbox for [`LiveRenderSettings`]: a block (the
/// scene editor's, as the project's settings are edited) sends new ones.
pub const RENDER_SETTINGS: Tag<LiveRenderSettings> = Tag::named("okami_visual::render::settings");

/// The part of `config/render.toml` that can change while the renderer runs
/// (the project's "globals": the scene editor's Properties edits them):
/// mailed to [`Frame`] (tag [`RENDER_SETTINGS`]), applied at its next step.
/// The rest (`vsync`, `queued_frames`, the stack of passes: a block each) is read once, at start.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LiveRenderSettings {
    /// A scene's that asks for no profile.
    pub options: RenderOptions,
    /// Those a scene can ask for ([`RenderProfile`](crate::RenderProfile)).
    pub profiles: Profiles,
}

/// Gets the graphics card ready, once, at startup: the `render` module's
/// block in the `startup` workstream.
///
/// Takes the window the `winit` module opened (tag [`WINDOW`]), makes a
/// surface to draw into it, opens a GPU that can show that surface and
/// configures it (size, format, vsync), then mails it all to the render
/// workstream (tag [`SURFACE`]). Without a window or a usable GPU it fails,
/// and the engine says why instead of running.
///
/// In the browser the GPU opens while the engine already runs (nothing may
/// wait for it there): the mail goes out once it's open, and until then
/// nothing is drawn. If it doesn't open, the log says why.
#[derive(Ports)]
pub struct OpenGpu {
    vsync: bool,
    queued_frames: u32,
    #[input(requests = WINDOW)]
    pub window: In<WindowPort>,
    #[outbox(requests = SURFACE)]
    pub surface: Outbox<WindowSurface>,
}

impl OpenGpu {
    pub fn new(settings: &RenderSettings) -> Self {
        Self { vsync: settings.vsync, queued_frames: settings.queued_frames, window: In::default(), surface: Outbox::default() }
    }
}

#[okami_block::block]
impl Block for OpenGpu {
    fn process(&mut self, io: &Io) {
        let Some(window) = io.read(self.window).clone() else {
            io.fail("no window to draw into: add a window module (winit) to engine.modules");
            return;
        };
        let opening = WindowSurface::open(window, self.vsync, self.queued_frames);
        #[cfg(not(target_arch = "wasm32"))]
        match pollster::block_on(opening) {
            Ok(surface) => io.send(self.surface, surface),
            Err(err) => io.fail(err),
        }
        #[cfg(target_arch = "wasm32")]
        {
            let surface = io.forward(self.surface);
            wasm_bindgen_futures::spawn_local(async move {
                match opening.await {
                    Ok(open) => surface.send(open),
                    Err(err) => log::error!("render: {err}"),
                }
            });
        }
    }
}

/// Waits for the sim: the render workstream draws a frame each time the
/// sim sends what changed in the scene, and sleeps in between.
///
/// First in the `render` workstream's Begin phase: parks until a delta
/// comes (but not on its first step, so the window gets a frame even
/// without a sim), then joins every delta that came, in order, into its
/// `delta` output, which database load applies to the scene (the
/// workstream's ECS) in Parallel. None is ever skipped: each carries only
/// what changed. Keeps the newest delta (emptied) until the next frame begins, then mails
/// it back to the sim ([`DRAWN`]) to be refilled, **before waiting**: that's what a sim with
/// one delta steps by, so the frame shows what was pressed until the display was ready. Says the loaded
/// meshes they name ([`NAMED_MESHES`]): `GpuUploader` waits for any that
/// haven't come, so they're drawn with the delta that brings them.
///
/// Without threads (docs/design/web.md) the sim has always had its turn just
/// before, so a delta is there; if none is, the scene is drawn as it was.
///
/// **With a fixed tick** ([`TICKS`]; docs/design/multiplayer.md) it doesn't
/// wait for the sim: a frame is drawn as often as the display takes one, and
/// each tick's delta is kept until the picture has got to the tick before
/// it. Between the two, `time` says how far. It sleeps only once the last
/// tick is reached and no other has come. A delta that is of no tick again
/// (the sim went back to a step per frame): what was kept is let in, and it's
/// as it was without ticks.
#[derive(Ports, Default)]
pub struct AwaitDeltas {
    /// Deltas mailed by the sim. Shown as `delta`, like the output it
    /// joins them into.
    #[inbox(name = "delta", capacity = DELTA_CAPACITY, provides = FRAME_DELTA)]
    pub deltas: Inbox<RenderDelta>,
    /// When each tick was, if the sim's are fixed.
    #[inbox(capacity = DELTA_CAPACITY, provides = TICKS)]
    pub ticks: Inbox<Tick>,
    #[outbox(requests = DRAWN)]
    pub drawn: Outbox<RenderDelta>,
    /// This step's changes. Unlinked: database load applies (and empties) it.
    #[output]
    pub delta: Out<RenderDelta>,
    /// How far between the last two ticks the scene is shown. Unlinked:
    /// database load tells the world.
    #[output]
    pub time: Out<WorldTime>,
    /// The loaded meshes the changes name.
    #[output(provides = NAMED_MESHES)]
    pub named_meshes: Out<Vec<AssetKey>>,
    /// The newest delta received, emptied, until the next frame begins. Kept
    /// across rebuilds: a delta lost would never come back to the sim.
    #[state]
    held: Option<RenderDelta>,
    /// Ticks said, whose deltas haven't come.
    #[state]
    said: VecDeque<Tick>,
    /// Ticks that came, not in the scene yet.
    #[state]
    waiting: VecDeque<(Tick, RenderDelta)>,
    /// Where the picture is among the ticks (`None`: they aren't fixed).
    #[state]
    playback: Option<Playback>,
    /// When the last frame began, with fixed ticks.
    #[state]
    last_frame: Option<Instant>,
    /// Has stepped once (a rebuild doesn't draw an extra frame).
    #[state]
    started: bool,
    /// How what the host puts right is eased.
    easing: Easing,
}

#[okami_block::block]
impl Block for AwaitDeltas {
    fn process(&mut self, io: &Io) {
        // The display is ready for another frame: so may the sim be.
        if let Some(held) = self.held.take() {
            io.send(self.drawn, held);
        }
        // The first step draws whatever there is (nothing: the clear colour).
        if std::mem::replace(&mut self.started, true) {
            let arrived = self.playback.as_ref().is_none_or(|p| p.between() >= 1.0) && self.waiting.is_empty();
            let waited = if arrived { io.wait(self.deltas, None) } else { self.pace(io) };
            if waited == Waited::Interrupted && (io.is_interrupted() || self.playback.is_none()) {
                return; // shutting down (or no thread to wait on: drawn again as it was)
            }
        }
        io.write(self.named_meshes).clear();
        for received in io.receive(self.deltas) {
            match received.frame().and_then(|frame| self.tick(io, frame)) {
                Some(tick) => {
                    self.playback.get_or_insert_with(|| Playback::new(&tick)).arrived(&tick);
                    self.waiting.push_back((tick, received));
                }
                None => {
                    if self.playback.take().is_some() {
                        for (_, delta) in std::mem::take(&mut self.waiting) {
                            self.let_in(io, delta);
                        }
                        // Drawn as it is from now on, not on its way there.
                        let eased = Some((self.easing, 0.0)); // none any more
                        *io.write(self.time) = WorldTime { between: Some(1.0), unnumbered: true, eased, ..WorldTime::default() };
                    }
                    self.let_in(io, received);
                }
            }
        }
        let now = Instant::now();
        let Some(mut playback) = self.playback.take() else { return };
        playback.go_on(now);
        while let Some((tick, delta)) = self.waiting.pop_front_if(|(tick, _)| playback.is_due(tick)) {
            playback.let_in(&tick);
            self.let_in(io, delta);
        }
        let passed = self.last_frame.map_or(0.0, |last| now.saturating_duration_since(last).as_secs_f32());
        *io.write(self.time) = WorldTime { between: Some(playback.between()), eased: Some((self.easing, passed)), ..WorldTime::default() };
        self.last_frame = Some(now);
        self.playback = Some(playback);
    }
}

impl AwaitDeltas {
    /// Easing what the host puts right so.
    pub fn with_easing(mut self, easing: Easing) -> Self {
        self.easing = easing;
        self
    }

    /// With fixed ticks the display sets the pace: the next picture to draw
    /// into comes when it's ready for one ([`AwaitDisplay`]). Without a display that
    /// does (`vsync` off, a window minimised), [`SHORTEST_FRAME`].
    fn pace(&self, io: &Io) -> Waited {
        let since = self.last_frame.map_or(SHORTEST_FRAME, |last| last.elapsed());
        let waited = io.sleep(SHORTEST_FRAME.saturating_sub(since));
        // Take what came meanwhile in this step.
        let _ = io.wait(self.deltas, Some(Duration::ZERO));
        waited
    }

    /// When the tick `frame` was. It's mailed before its delta, so it's here.
    fn tick(&mut self, io: &Io, frame: u64) -> Option<Tick> {
        if self.said.back().is_none_or(|tick| tick.frame < frame) {
            let _ = io.wait(self.ticks, Some(Duration::ZERO));
            self.said.extend(io.receive(self.ticks));
        }
        while let Some(tick) = self.said.pop_front_if(|tick| tick.frame <= frame) {
            if tick.frame == frame {
                return Some(tick);
            }
        }
        None
    }

    /// `received` into the scene, this step; the one held before goes back
    /// to the sim, emptied.
    fn let_in(&mut self, io: &Io, mut received: RenderDelta) {
        let mut named = io.write(self.named_meshes);
        let loaded = |mesh: &Resource<Mesh>| mesh.is_loaded().then(|| mesh.key());
        if let Some(changes) = received.changes::<MeshDraw>() {
            named.extend(changes.iter().filter_map(|(_, draw)| loaded(&draw?.mesh)));
        }
        if let Some(changes) = received.changes::<SkinnedDraw>() {
            named.extend(changes.iter().filter_map(|(_, draw)| loaded(&draw?.mesh)));
        }
        // Moves the changes (no copy); the delta keeps its memory.
        io.write(self.delta).append(&mut received);
        if let Some(previous) = self.held.replace(received) {
            io.send(self.drawn, previous);
        }
    }
}

/// The render workstream's Begin phase: gets everything a frame needs, on
/// the workstream's own thread, in this order:
///
/// 1. [`AwaitDisplay`]: waits until the window's next image can be drawn into;
/// 2. [`AwaitDeltas`]: waits for the sim's changes, as new as they are by then, and
///    [`AwaitDebugDraw`] takes the debug drawing of the same step;
/// 3. [`Target`]: what to draw into, that image or an offscreen one;
/// 4. [`GpuUploader`]: puts newly loaded assets (meshes, textures,
///    materials) on the GPU, and frees released ones.
#[derive(okami_block::BlockDoc)]
pub struct RenderBegin {
    parts: Option<Target>,
    easing: Easing,
    pub display: Child<AwaitDisplay>,
    pub deltas: Child<AwaitDeltas>,
    /// The newest debug drawing (design/debug-draw.md).
    pub debug: Child<AwaitDebugDraw>,
    pub target: Child<Target>,
    pub uploader: Child<GpuUploader>,
}

impl RenderBegin {
    pub fn new(target: Target) -> Self {
        Self {
            parts: Some(target),
            easing: Easing::default(),
            display: Child::default(),
            deltas: Child::default(),
            debug: Child::default(),
            target: Child::default(),
            uploader: Child::default(),
        }
    }

    /// Easing what the host puts right so (`[corrections]` in `config/render.toml`).
    pub fn with_easing(mut self, easing: Easing) -> Self {
        self.easing = easing;
        self
    }
}

impl Ports for RenderBegin {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for RenderBegin {
    fn register(&mut self, r: &mut Registrar) {
        // Registered once per build; a rebuild brings a fresh one.
        let Some(target) = self.parts.take() else { return };
        self.display = r.child("await display", AwaitDisplay::default());
        self.deltas = r.child("await deltas", AwaitDeltas::default().with_easing(self.easing));
        self.debug = r.child("await debug drawing", AwaitDebugDraw::default());
        self.target = r.child("acquire target", target);
        self.uploader = r.child("gpu uploader", GpuUploader::default());
        // Waiting for the display takes up to a refresh: what's shown is chosen after it.
        r.order(self.display, self.deltas);
        r.order(self.deltas, self.target);
        // After the delta wakes the renderer: the sim mails its drawing first.
        r.order(self.deltas, self.debug);
    }
}

/// Which kinds a [`RenderParallel`] prepares (and so draws). A kind left
/// out draws nothing (the passes' requests for its draws stay unresolved:
/// a warning, not an error).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Passes {
    pub sky: bool,
    pub meshes: bool,
    pub skinned: bool,
    pub sprites: bool,
    pub texts: bool,
    /// Particles (design/particles.md).
    pub particles: bool,
    /// Ground on a heightmap (design/terrain.md).
    pub terrain: bool,
    /// Debug drawing (design/debug-draw.md).
    pub debug: bool,
}

impl Passes {
    /// Every pass.
    pub const ALL: Self = Self { sky: true, meshes: true, skinned: true, sprites: true, texts: true, particles: true, terrain: true, debug: true };
    /// None (add the ones wanted: `Passes { sky: true, ..Passes::NONE }`).
    pub const NONE: Self = Self { sky: false, meshes: false, skinned: false, sprites: false, texts: false, particles: false, terrain: false, debug: false };
}

impl Default for Passes {
    fn default() -> Self {
        Self::ALL
    }
}

/// The block of one pass of the stack.
#[derive(Debug, Clone, Copy)]
pub enum StackBlock {
    Color(Child<ColorPass>),
    Transparent(Child<TransparentPass>),
}

/// The render workstream's Parallel phase: draws the frame, on the shared
/// thread pool.
///
/// [`Frame`] works out what this frame needs (camera, lights, the shadow
/// map), [`BoundsTree`] keeps the meshes' boxes in a tree and
/// [`Visibility`] works out what each view sees, then one block per kind of thing (sky, meshes, skinned meshes,
/// sprites, text, particles, terrain, debug drawing), side by side, gets its draws ready and
/// draws them in each pass it takes part in (a sub-block per pass);
/// [`TransparentSort`] puts the blended draws of them all in order, back to front;
/// each pass of the project's stack ([`RenderStack`]) has a block that gathers what it
/// draws ([`ColorPass`], [`TransparentPass`]), [`HdrPasses`] plays them in HDR,
/// [`PostEffects`] draws its camera's effects over it,
/// [`TonemapPass`] brings that to the target, [`Fxaa`] smooths its edges, [`PostEffects`] draws the effects after that, [`DisplayPasses`] plays the passes after it
/// (a HUD's), [`Present`] shows it, and on a click ([`Picks`])
/// [`IdPass`] plays their IDs. They're linked by tag, so each runs as soon
/// as what it reads is ready.
#[derive(okami_block::BlockDoc)]
pub struct RenderParallel {
    passes: Option<Passes>,
    live: LiveRenderSettings,
    stack: RenderStack,
    culling: VisibilitySettings,
    pub frame: Child<Frame>,
    /// Keeps the meshes' world boxes in a bounding volume tree.
    pub bounds: Child<BoundsTree>,
    /// What each view (the camera, each shadow cascade) sees.
    pub visibility: Child<Visibility>,
    /// Draws the tree, when the project's settings ask.
    pub show_bounds: Child<ShowBounds>,
    pub sky: Option<Child<SkyRenderer>>,
    pub meshes: Option<Child<MeshRenderer>>,
    pub skinned: Option<Child<SkinnedRenderer>>,
    pub sprites: Option<Child<SpriteRenderer>>,
    pub texts: Option<Child<TextRenderer>>,
    pub particles: Option<Child<ParticleRenderer>>,
    pub terrain: Option<Child<TerrainRenderer>>,
    pub debug: Option<Child<DebugRenderer>>,
    /// How dark it is in corners and creases.
    pub occlusion: Child<OcclusionPass>,
    /// Puts the blended draws of every kind in order, back to front.
    pub transparent: Child<TransparentSort>,
    /// The stack's passes that draw, in order.
    pub stack_passes: Vec<StackBlock>,
    /// Plays those before `post`, into the HDR picture.
    pub hdr: Child<HdrPasses>,
    /// Says which views play by themselves (tag `ANIMATED`).
    pub animated: Child<Animated>,
    /// Draws each camera's effects over light, before tone mapping.
    pub post: Child<PostEffects>,
    /// Brings the HDR picture to the target.
    pub tonemap: Child<TonemapPass>,
    /// Smooths the edges in it, where the settings ask for FXAA.
    pub fxaa: Child<Fxaa>,
    /// Draws the effects over the screen's colours, after it.
    pub screen: Child<PostEffects>,
    /// Plays the stack's passes after `post`, and what's over everything.
    pub display: Child<DisplayPasses>,
    /// Shows the target.
    pub present: Child<Present>,
    /// Takes the `PickRequest`s (tag `PICK`) and `DepthRequest`s (tag `DEPTH`) mailed.
    pub picks: Child<Picks>,
    /// Draws entity IDs when a `PickRequest` or a `DepthRequest` arrives.
    pub ids: Child<IdPass>,
}

impl RenderParallel {
    pub fn new(passes: Passes) -> Self {
        Self::with_settings(passes, &RenderSettings::default())
    }

    /// Drawing the kinds in `passes`, as the project's `settings` say.
    pub fn with_settings(passes: Passes, settings: &RenderSettings) -> Self {
        Self {
            passes: Some(passes),
            live: settings.live(),
            stack: settings.stack.clone(),
            culling: settings.visibility,
            frame: Child::default(),
            bounds: Child::default(),
            visibility: Child::default(),
            show_bounds: Child::default(),
            sky: None,
            meshes: None,
            skinned: None,
            sprites: None,
            texts: None,
            particles: None,
            terrain: None,
            debug: None,
            occlusion: Child::default(),
            transparent: Child::default(),
            stack_passes: Vec::new(),
            hdr: Child::default(),
            animated: Child::default(),
            post: Child::default(),
            tonemap: Child::default(),
            fxaa: Child::default(),
            screen: Child::default(),
            display: Child::default(),
            present: Child::default(),
            picks: Child::default(),
            ids: Child::default(),
        }
    }
}

impl Default for RenderParallel {
    fn default() -> Self {
        Self::new(Passes::ALL)
    }
}

impl Ports for RenderParallel {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for RenderParallel {
    fn register(&mut self, r: &mut Registrar) {
        let Some(passes) = self.passes.take() else { return };
        self.frame = r.child("frame setup", Frame::with_settings(self.live.clone(), self.culling, &self.stack));
        self.bounds = r.child("bounds tree", BoundsTree::default());
        self.visibility = r.child("visibility culling", Visibility::default());
        self.show_bounds = r.child("show bounds", ShowBounds::default());
        self.sky = passes.sky.then(|| r.child("sky", SkyRenderer::default()));
        self.meshes = passes.meshes.then(|| r.child("meshes", MeshRenderer::default()));
        self.skinned = passes.skinned.then(|| r.child("skinned meshes", SkinnedRenderer::default()));
        self.sprites = passes.sprites.then(|| r.child("sprites", SpriteRenderer::default()));
        self.texts = passes.texts.then(|| r.child("text", TextRenderer::default()));
        self.particles = passes.particles.then(|| r.child("particles", ParticleRenderer::default()));
        self.terrain = passes.terrain.then(|| r.child("terrain", TerrainRenderer::default()));
        self.debug = passes.debug.then(|| r.child("debug drawing", DebugRenderer::default()));
        self.occlusion = r.child("ambient occlusion", OcclusionPass::default());
        self.transparent = r.child("transparent sort", TransparentSort::default());
        let drawn = self.stack.drawn();
        if drawn.is_empty() {
            log::warn!("config/render.toml: no pass in `passes` draws anything");
        }
        for layer in self.stack.undrawn() {
            log::warn!("config/render.toml: no pass in `passes` draws the layer {layer:?}: what's in it isn't seen");
        }
        self.stack_passes = drawn
            .iter()
            .map(|pass| match pass.draws {
                Draws::Opaque => StackBlock::Color(r.child(pass.name.as_str(), ColorPass::new(pass.layer, pass.clears))),
                Draws::Blended => StackBlock::Transparent(r.child(pass.name.as_str(), TransparentPass::new(pass.layer, pass.clears))),
            })
            .collect();
        self.hdr = r.child("draw hdr passes", HdrPasses::new(drawn.clone()));
        self.animated = r.child("animated views", Animated::default());
        self.post = r.child("post effects (hdr)", PostEffects::over_light());
        self.tonemap = r.child("tone mapping", TonemapPass::default());
        self.fxaa = r.child("fxaa", Fxaa::default());
        self.screen = r.child("post effects (after tone mapping)", PostEffects::over_screen());
        self.display = r.child("draw display passes", DisplayPasses::new(drawn.clone()));
        self.present = r.child("present", Present::default());
        self.picks = r.child("pick requests", Picks::default());
        self.ids = r.child("entity id pass", IdPass::new(drawn));
    }

    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        // By handle, not by tag: there are several of a type, in order.
        let mut inputs = l[self.hdr].passes.clone();
        inputs.extend(l[self.display].passes.clone());
        for (&pass, input) in self.stack_passes.iter().zip(inputs) {
            match pass {
                StackBlock::Color(pass) => l.connect(l[pass].draws, input)?,
                StackBlock::Transparent(pass) => l.connect(l[pass].draws, input)?,
            }
        }
        // The picture, from one to the next.
        l.connect(l[self.hdr].hdr, l[self.post].image)?;
        l.connect(l[self.post].result, l[self.tonemap].hdr)?;
        l.connect(l[self.tonemap].image, l[self.fxaa].image)?;
        l.connect(l[self.fxaa].result, l[self.screen].image)?;
        l.connect(l[self.screen].result, l[self.display].image)?;
        l.connect(l[self.display].drawn, l[self.present].image)
    }
}

/// The render workstream, with a scene (an ECS) of its own, drawing into
/// the window mailed to it: Begin parks until a delta arrives, Parallel
/// applies it and draws, End keeps it looping (until the engine shuts
/// down, which wakes it).
pub fn workstream(settings: &RenderSettings) -> Result<Workstream, ModuleError> {
    workstream_with(&Ecs::new(), settings)
}

/// The render workstream on `scene`, which becomes the workstream's ECS.
/// Rebuilding with the same ECS keeps what the deltas so far described.
pub fn workstream_with(scene: &Ecs, settings: &RenderSettings) -> Result<Workstream, ModuleError> {
    Ok(Workstream::build(root(scene, Target::window(), Passes::ALL, settings))?)
}

/// A render workstream's root: its blocks are reached from it by handle
/// (`root.begin` → [`RenderBegin::uploader`], ...).
pub type RenderRoot = Phased<RenderBegin, EcsParallel<RenderParallel>, Repeat>;

/// A render workstream's root, on `scene`, drawing into `target` with
/// `passes`, as `settings` say (a project's `config/render.toml`): for
/// examples and tests (an offscreen target, one pass).
pub fn root(scene: &Ecs, target: Target, passes: Passes, settings: &RenderSettings) -> RenderRoot {
    root_with_end(scene, target, passes, settings, Repeat::default())
}

/// [`root`] with an End phase of the caller's: a block that runs on the
/// render thread once each frame has been submitted (the scene editor's
/// helper reads the frame back there). It must keep the workstream
/// looping, as [`Repeat`] does (`SHOULD_LOOP`).
pub fn root_with_end<E: Block>(
    scene: &Ecs,
    target: Target,
    passes: Passes,
    settings: &RenderSettings,
    end: E,
) -> Phased<RenderBegin, EcsParallel<RenderParallel>, E> {
    {
        // What's drawn between two ticks, if the sim's are fixed: the one before.
        let mut world = scene.world_mut();
        world.keep_history::<WorldTransform>(1);
        world.keep_history::<Camera>(1);
        world.keep_history::<Pose>(1);
        world.keep_history::<RenderSceneGlobals>(1);
        world.keep_history::<MeshDraw>(1);
        world.keep_history::<SkinnedDraw>(1);
        world.keep_history::<SpriteDraw>(1);
        world.keep_history::<TextDraw>(1);
        world.keep_history::<InstanceValues>(1);
        world.keep_history::<MaterialValues>(1);
        world.keep_history::<Jump>(1);
    }
    okami_ecs::phased(scene, RenderBegin::new(target).with_easing(settings.corrections), RenderParallel::with_settings(passes, settings), end)
        .named(Phase::Begin, "prepare frame")
        .named(Phase::Parallel, "draw frame")
}

/// The `render` module: see the [module docs](self).
pub struct RenderModule {
    settings: RenderSettings,
}

impl RenderModule {
    pub fn new(settings: RenderSettings) -> Self {
        Self { settings }
    }
}

impl Module for RenderModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let id = cx.add_workstream(WORKSTREAM, workstream(&self.settings)?, Schedule::Turn(Stage::Draw))?;
        cx.engine().set_icon(id, "device-camera-video")?;
        cx.add_startup(OpenGpu::new(&self.settings));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `config/render.toml` with its `shadows` table, as a project writes it;
    /// what's left out keeps its default.
    #[test]
    fn render_settings_read_their_shadows() {
        let settings: RenderSettings = toml::from_str("vsync = false\n[shadows]\ndistance = 50.0\ncascades = 2\n").unwrap();
        assert!(!settings.vsync);
        assert_eq!(settings.shadows, ShadowSettings { distance: 50.0, cascades: 2, ..ShadowSettings::DEFAULT });
        let empty: RenderSettings = toml::from_str("").unwrap();
        assert_eq!((settings.queued_frames, empty.queued_frames), (1, 1));
        assert_eq!(toml::from_str::<RenderSettings>("queued_frames = 2").unwrap().queued_frames, 2);
        assert!(toml::from_str::<RenderSettings>("queued_frames = 0").is_err());
        assert_eq!(empty.shadows, ShadowSettings::DEFAULT);
        assert!(toml::from_str::<RenderSettings>("[shadows]\nradius = 3.0\n").is_err(), "a misspelt setting is an error");
        assert!(toml::from_str::<RenderSettings>("vsnyc = false\n").is_err());
        let corrections = |text: &str| toml::from_str::<RenderSettings>(&format!("[corrections]\n{text}")).map(|s| s.corrections);
        assert_eq!(corrections("half_life = 0.2").unwrap(), Easing { half_life: 0.2, ..Easing::default() });
        assert_eq!(corrections("half_life = 0").unwrap().left(1.0), 0.0);
        assert!(corrections("furthest = inf").is_ok());
        assert!(corrections("half_life = -1.0").is_err() && corrections("furthest = nan").is_err());
    }

    /// The stack is the project's, checked as it's read; left out, it's the default.
    #[test]
    fn render_settings_read_their_stack() {
        assert_eq!(toml::from_str::<RenderSettings>("").unwrap().stack, RenderStack::default());
        let text = "layers = [\"world\"]\npasses = [{ type = \"color\" }, { type = \"transparent\", layer = \"world\", depth = \"clear\" }]\n";
        let drawn = toml::from_str::<RenderSettings>(text).unwrap().stack.drawn();
        assert_eq!(drawn.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["world color pass", "world transparent pass"]);
        let err = toml::from_str::<RenderSettings>("passes = [{ type = \"color\", layer = \"hud\" }]\n").unwrap_err().to_string();
        assert!(err.contains("no layer \"hud\""), "{err}");

        // As VS Code's Project Settings writes them (okami-webview's render_layers.rs).
        let written = r#"layers = ["scene", "weapon"]
passes = [
  { type = "color" },
  { type = "transparent" },
  { type = "color", layer = "weapon", depth = "clear" },
  { type = "transparent", layer = "weapon" },
  { type = "post" },
]
shadows = { layers = [] }
"#;
        let settings: RenderSettings = toml::from_str(written).unwrap();
        assert_eq!((settings.stack.drawn().len(), settings.stack.undrawn().count()), (4, 0));
        assert_eq!(settings.shadows.layers, Some(Vec::new()), "nothing casts");

        let cast = |names: &str| toml::from_str::<RenderSettings>(&format!("layers = [\"a\", \"b\"]\n[shadows]\nlayers = {names}\n"));
        assert_eq!(cast("[\"a\", \"b\"]").unwrap().shadows.layers, Some(vec!["a".into(), "b".into()]));
        assert!(cast("[\"c\"]").unwrap_err().to_string().contains("no layer \"c\""));
    }
}
