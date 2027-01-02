//! The **simulation** (design/blocks.md §8, decision 27): the `sim`
//! workstream, on a thread of its own, steps the world (an ECS) and mails
//! a [`RenderDelta`] (what changed in the scene since its previous one) to
//! the render workstream each step. Played alone ([`Timing::Variable`], drawn
//! here) each step runs just before the frame that shows it is drawn (or, with more
//! `deltas`, while the one before is).
//!
//! ```text
//!  sim thread                                             render thread
//!  Begin  SimBegin: the first n steps go at once; after
//!         that, park until a delta comes back ◀──── DRAWN ──── Begin: AwaitDeltas
//!         measure dt ── SIM_CLOCK                                  (gives back the one it
//!         the emptied delta (None: none yet) ── EMPTY_RENDER_DELTA had, waits, joins every
//!  Parallel   database load: the queries                                     delta, keeps the newest)
//!         SimParallel: SceneClock, the clock (SIM_STEP, the scene's   Parallel: database load applies them
//!         time), PrefabUploader (the scenes content loaded),
//!         DefaultScene, PropagateTransforms, the game's blocks
//!         Database store: the step's writes; what changed in                   ▲
//!         the scene (RenderSet), as a RenderDelta                         │
//!  End    Publish: take it (giving database store the emptied                  │
//!         one to fill next) and mail it ── FRAME_DELTA ───────────────────┘
//! ```
//!
//! - **The scene is the sim's ECS:** components of
//!   [`RenderSet`](okami_visual::RenderSet) on its entities. One entity holds
//!   the scene's globals (time, camera, clear colour, sky); the settings'
//!   clear colour starts there. Database store watches the set and sends only
//!   what changed (the first delta: everything); the renderer mirrors it.
//! - **n deltas circulate** (`deltas`, default 1), so the sim runs at most
//!   n − 1 steps ahead of the renderer. Nothing allocates per step once
//!   they all exist (but values that own memory): applied deltas come back
//!   emptied and are refilled.
//! - **Two timings** ([`Timing`]), changed while it runs by mail to
//!   [`TIMING`]: a step per frame drawn, or, for multiplayer, ticks by the
//!   clock (`server_tick_rate`), the renderer drawing between them. What's said
//!   here of circulating and pacing is the first's.
//! - **Pacing is the return mail:** vsync slows the renderer, which
//!   returns deltas once the display is ready for another frame, which slows the sim. The sim's rate
//!   follows the display's.
//! - **No renderer** (no `render` module): nothing comes back, so after n
//!   steps the sim parks until the engine shuts down (the build warns that
//!   nothing receives `FRAME_DELTA`).
//! - **The game's blocks** ([`register_with_game`]) join the Parallel
//!   phase and move things by writing components; [`PropagateTransforms`](okami_ecs::PropagateTransforms)
//!   turns `Transform`s into the `WorldTransform`s the renderer draws by,
//!   a step later.
//! - **The default scene** (`scene`) is instantiated once loaded; the
//!   scene's time ([`SIM_STEP`]) starts then.
//!
//! ```toml
//! [modules.sim]
//! deltas = 1                       # deltas in circulation: the sim runs up to deltas − 1 steps ahead
//! max_dt = 0.1                     # longest step, in seconds (a stall doesn't become one huge step)
//! fixed_dt = 0.02                  # optional: every step this long, whatever the clock says
//! server_tick_rate = 60.0          # ticks a second in multiplayer, unless a server says another
//! max_players = 4                  # how many can play together, whoever hosts too
//! scene = "scenes/main.scene.toml" # optional: the scene to start with (content must come first)
//! clear_color = [0.02, 0.02, 0.04] # linear RGB behind everything
//! ```

// `#[behaviour]`'s code names this crate `::okami_sim`: here too.
extern crate self as okami_sim;

mod bvh;
mod animate;
mod behaviour_blocks;
mod behaviours;
mod blocks;
pub mod clicks;
mod clips;
mod feet;
mod trees;
pub mod collision;
pub mod collisions;
pub mod csg;
pub mod kinematic;
pub mod layers;
mod messages;
mod module;
mod multiplayer;
mod navigation;
mod near;
mod players;
pub mod play;
mod remote;
mod scene2d;
mod follow;
mod laid;
mod share;
mod rust_behaviours;
mod signals;
mod sound;
pub mod visualizers;
pub mod brush;

/// [`brush`]'s old name, and its types' old names, so projects written
/// with them still build (docs/design/data-and-brushes.md, step 1).
#[deprecated(note = "renamed: use `okami_sim::brush`")]
pub mod voxel {
    pub use crate::brush::*;

    #[deprecated(note = "renamed: use `okami_sim::brush::BrushTypes`")]
    pub type VoxelTypes = crate::brush::BrushTypes;
    #[deprecated(note = "renamed: use `okami_sim::brush::BrushOutputs`")]
    pub type VoxelMade = crate::brush::BrushOutputs;
    #[deprecated(note = "renamed: use `okami_sim::brush::BrushBlocks`")]
    pub type VoxelBlocks = crate::brush::BrushBlocks;
    #[deprecated(note = "renamed: use `okami_sim::brush::BrushOutputLinks`")]
    pub type VoxelMadeLinks = crate::brush::BrushOutputLinks;
    #[deprecated(note = "renamed: use `okami_sim::brush::BrushSet`")]
    pub type Palette = crate::brush::BrushSet;
}

pub use animate::{Animate, Keyed};
pub use laid::{LAID, Laid, LaidClip, LaidOut, Moment, Rehearsal, TREE_VALUES};
pub use behaviour_blocks::{BehaviourBlocks, BlockArgs, BlockContext, BlockWrites, NewTimeline};
pub use collisions::{COLLISIONS, Collisions, FindCollisions, Touching};
pub use behaviours::{MAX_WAVES, RunBehaviours, Started, TimelineEnd};
pub use blocks::{
    BlockFactory, DefaultScene, GameBlock, Publish, SimBegin, SimParallel, SimRoot, SceneClock, SceneTime, StepClock, TickClock, workstream, workstream_with,
    workstream_with_parallel,
};
pub use clicks::{CLICKS, Click, Clicks, MOUSE_MOVE, MOUSE_RAY, SEEN_THROUGH, MouseMove};
pub use clips::{ClipPlayer, PlayClips};
pub use trees::{PlayTrees, TreePlayer, TreePoser, TreeState, TreeValues};
pub use collision::{
    ALL_LAYERS, COLLIDER_CHANGES, COLLISION_WORLD, Collider, Collider2D, ColliderChanges, ColliderShape, ColliderShape2D,
    Collision, CollisionWorldKeeper, DEPTH_2D, RayHit, SceneCollision, effective_collider, flattened,
};
pub use layers::{
    CollisionLayers, LayerSettings, MAX_COLLISION_LAYERS, declare_collision_layers, declared_collision_layers, default_mask,
};
pub use kinematic::{BODY_MOTIONS, BodyMotions, BodyInput, KinematicBody, KinematicContact, KinematicMotion, MoveKinematicBodies, move_bodies, BodyCommand, BodyCommandLinks, BodyCommands};
pub use messages::{MessageLinks, Messages};
pub use module::{Game, GameFn, SimModule, SimSettings};
pub use bvh::BvhKeeper;
pub use csg::{registered_face_types, Csg, CsgBlocks, CsgComposite, HIDE_BRUSH_MADE, Face, FaceBrush, FaceBrushType, FaceBrushTypes, FaceChange, FaceMade, FaceOutput, FaceUv, MaterialBrush, Neighbour};
pub use multiplayer::{MULTIPLAYER, MULTIPLAYER_REQUESTS, Multiplayer, MultiplayerMode, MultiplayerRequest};
pub use navigation::{NavCosts, NavEdge, NavGraph, NavIndex, NavKeeper, NavNode, NavPath, NavSearch, NavStep, StepCost};
pub use scene2d::Scene2D;
pub use okami_audio::scene::{AudioProfile, Listener2D, Listener3D, Sound};
pub use sound::{Hearing, PublishSounds, SayWhoHears};
pub use rust_behaviours::{registered_behaviours, BehaviourData, BehaviourInfo, Collided, Cx, FromSignal, Heard, Keep, Later, Playing, RustBehaviour, Sender, Then, Until};
pub use remote::{CLIENTS_INPUT, PLAYERS_INPUT, PlayersInput, StepInput};
pub use follow::{Follow, FollowHost, INPUT_SPARE, InputSpare, Prediction};
pub use share::{HOSTS_STATE, SHARED_STATE, STATE_HELD, SceneState, ShareState, SharedScene, StateHeld};
pub use players::{PLAYERS, PlayerChange, Players, ROLE};
pub use signals::{PLAYER_INPUT, PlayerInput, PlayerSignals, SIGNALS, SignalMail, To};
/// For `#[behaviour]`'s code.
#[doc(hidden)]
pub use {okami_ecs, serde};
/// `#[behaviour]`: a behaviour written in Rust (docs/design/rust-behaviours.md), instead of as a
/// graph in a scene file. It goes on a struct, and on its `impl`:
///
/// ```
/// use okami_sim::{BehaviourEnum, Cx, Sender, behaviour};
///
/// #[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum)]
/// enum Signal {
///     Open,
///     Opened,
///     Close,
/// }
///
/// /// Opens when it's told to, and closes by itself.
/// #[behaviour]
/// pub struct Door {
///     /// Seconds it stays open.
///     #[range(0.0..=10.0)]
///     pub open_for: f32,
///     #[state]
///     open: bool,
/// }
///
/// impl Default for Door {
///     fn default() -> Self {
///         Self { open_for: 2.0, open: false }
///     }
/// }
///
/// #[behaviour]
/// impl Door {
///     #[on(Signal::Open)]
///     async fn open(&mut self, cx: &mut Cx, by: Sender) {
///         if self.open {
///             return;
///         }
///         self.open = true;
///         cx.play_animation("open");
///         cx.wait(self.open_for).await;
///         cx.play_animation("close");
///         self.open = false;
///         cx.send(by.0, Signal::Opened);
///     }
/// }
/// ```
///
/// Given to the sim by [`Game::behaviour`] (`game.behaviour::<Door>("Door")?`), an entity has one by
/// `[entity.Door]`, with `open_for = 3.0` or whatever else isn't as its `Default` has it.
///
/// **The struct** is a component. Its fields are the behaviour's variables, each something it can
/// [`Keep`]; those marked `#[state]` are for itself, and editors don't show them. `#[range(0.0..=10.0)]` says what
/// a number (or each of a vector's) is normally within, and `#[color]` that a `Vec3` or `Vec4` is a colour: the
/// Timeline draws one's animation as a curve, the other's as a gradient. It gets `Clone`, `PartialEq`,
/// `Serialize`, `Deserialize` and `Component` from this; `Default` is for you to write or derive.
///
/// **Its functions** are `fn name(&mut self, cx: &mut Cx, ...)`. `#[on(...)]` says what calls one: `start` (once, first),
/// `tick` (every step), `click`, `mouse_move`, `key`, `text`, `collision` (it began to touch another), or a signal of the game's. The rest of its
/// arguments are read from what it hears ([`FromSignal`]). Any others are its own.
///
/// **An `async fn`** can wait: `.await` a time ([`Cx::wait`]), a timeline ([`Cx::play`]) or a signal
/// ([`Cx::signal`]). When it goes on, `self` and what `cx` reads are as they are by then. Several can
/// be waiting at once, also of one function. If the entity goes, what's left never runs. Calling one (`self.open(cx, by)`)
/// starts it, up to its first wait. There's no future in it: the macro cuts it at its waits into plain data, so
/// that a wait can be gone back to and sent to others playing. Hence what's asked of it:
///
/// - a wait stands by itself: `x.await;` or `let by: Entity = x.await;`;
/// - a variable needed after one has its type written, one that can be [kept](Keep) (no references);
/// - `if`, `match`, `while` and `loop` can have waits in them, `for` can't.
pub use okami_behaviour::behaviour;
/// What a game's behaviour blocks are described and given with.
pub use okami_behaviour::{self, BehaviourEnum, NavAlgorithm, SignalName, Value as BehaviourValue, catalogue as behaviour_catalogue};

use okami_block::Tag;
use okami_visual::RenderDelta;

/// The label of the workstream the `sim` module adds.
pub const WORKSTREAM: &str = "sim";

/// One step of the sim: what [`SimBegin`] provides ([`SIM_CLOCK`]), and
/// the scene's step [`SceneClock`] makes of it ([`SIM_STEP`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, okami_block::Describe)]
pub struct SimStep {
    /// 0, 1, 2, ...
    pub index: u64,
    /// Seconds since the previous step began (0 for the first step),
    /// measured after waiting for a delta and clamped to `max_dt` (or
    /// `fixed_dt`, or a tick's).
    pub dt: f32,
    /// The sum of every step's `dt`, in seconds.
    pub time: f64,
    /// Steps are all as long now (a fixed tick), so one gone back to is this
    /// `index` again. Else each is only itself.
    pub numbered: bool,
}

/// The scene's step: what game blocks request, with
/// `#[input(requests = SIM_STEP)] step: In<SimStep>`. Provided by
/// [`SceneClock`]: `time` is the scene's time ([`RenderSceneGlobals::time`](okami_visual::RenderSceneGlobals)),
/// 0 (and `dt` 0) until the scene has started ([`SCENE_STARTED`]).
pub const SIM_STEP: Tag<SimStep> = Tag::named("okami_sim::step");

/// The sim's step as [`SimBegin`] timed it, from the first step on: what
/// [`SceneClock`] makes [`SIM_STEP`] of.
pub const SIM_CLOCK: Tag<SimStep> = Tag::named("okami_sim::clock");

/// Whether the scene has started: the default scene is instantiated (or
/// there is none). Provided by [`DefaultScene`].
pub const SCENE_STARTED: Tag<bool> = Tag::named("okami_sim::scene_started");

/// Another scene instead of what's playing: a game block's mail
/// (`#[outbox(requests = CHANGE_SCENE)] change: Outbox<ChangeScene>`), to
/// [`DefaultScene`].
pub const CHANGE_SCENE: Tag<ChangeScene> = Tag::named("okami_sim::change_scene");

/// Play this scene from its start instead ([`CHANGE_SCENE`]): a content path,
/// as `[modules.sim] scene` has it (`scenes/menu.scene.toml`). The same scene
/// again starts it afresh.
///
/// What's playing goes on until the scene has loaded; then, in one step, every
/// entity goes and the scene is made. One that doesn't load changes nothing
/// (the log says why).
///
/// Which scene is played is the host's to say: on its clients
/// ([`okami_ecs::Role::Client`]) the game's own changes do nothing, only the
/// host's ([`from_host`](Self::from_host)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeScene {
    pub scene: String,
    /// The host plays it now, and it's the scene's play of that number ([`ScenePlay`]).
    pub from_host: Option<u64>,
}

/// On a scene's root: which play of a scene it is, counted from the program's start; on a
/// client, as the host counts. The same scene started again is another, so what's
/// said of the one before isn't taken for this one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScenePlay {
    pub number: u64,
    /// It follows a host's, whose number that is.
    pub from_host: bool,
    /// Its ticks are numbered as the host's: from the host's first state of it on.
    pub in_step: bool,
}

impl okami_ecs::Component for ScenePlay {}

/// A scene started being played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenePlaying {
    /// Its content path.
    pub scene: String,
    /// Which play that is ([`ScenePlay`]).
    pub play: u64,
}

/// Each scene as it starts being played: from
/// [`DefaultScene`], for whoever asks (`#[inbox(requests = SCENE_PLAYING)]`: the
/// network, to tell who joined).
pub const SCENE_PLAYING: Tag<ScenePlaying> = Tag::named("okami_sim::scene_playing");

impl ChangeScene {
    pub fn to(scene: impl Into<String>) -> Self {
        Self { scene: scene.into(), from_host: None }
    }

    /// The host's: the one its clients follow, its `play`th.
    pub fn from_host(scene: impl Into<String>, play: u64) -> Self {
        Self { scene: scene.into(), from_host: Some(play) }
    }
}

/// From [`DefaultScene`] to [`SceneClock`]: another scene starts this step
/// ([`ChangeScene`]), so the scene's time does too.
pub const SCENE_CHANGED: Tag<bool> = Tag::named("okami_sim::scene_changed");

/// A scene to start this step (`None`: none new): the game's default
/// scene on its first step, Play's when the editor starts one. Provided by
/// the workstream's Begin ([`SimBegin`], [`play::AwaitPlay`]), taken by
/// [`DefaultScene`] (and [`SceneClock`], whose time starts again).
pub const START_SCENE: Tag<Option<okami_visual::okami_asset::Resource<okami_ecs::Prefab>>> = Tag::named("okami_sim::start_scene");

/// An emptied delta, back from the renderer, from the Begin phase to the
/// End phase, which hands it to database store to fill next (`None`: one of the
/// first steps, before any came back).
pub const EMPTY_RENDER_DELTA: Tag<Option<RenderDelta>> = Tag::named("okami_sim::empty_render_delta");

/// When the sim steps ([`SimBegin`]); changed while it runs by mail to [`TIMING`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Timing {
    /// A step per frame drawn, as long as the last really took: the least
    /// lag. For a game played alone.
    #[default]
    Variable,
    /// Ticks by the clock, each exactly as long, whatever the display does;
    /// the renderer draws between the last two (docs/design/multiplayer.md
    /// §1). For a server and its clients, who must step alike.
    Fixed {
        /// Ticks a second, from 1 to 1000: a client's are its server's.
        /// `None`: the project's (`[modules.sim] server_tick_rate`).
        rate: Option<f64>,
    },
}

/// Where the sim hears how to time its steps from now on: a game that joins
/// or leaves a server mails a [`Timing`]
/// (`#[outbox(requests = TIMING)] timing: Outbox<Timing>`).
pub const TIMING: Tag<Timing> = Tag::named("okami_sim::timing");

/// What a step is, from the Begin phase to the End phase ([`STEP_KIND`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum StepKind {
    /// Nothing to do: no tick is due, or no delta came back.
    #[default]
    None,
    /// One for the next frame drawn ([`Timing::Variable`]).
    Frame,
    /// A tick ([`Timing::Fixed`]): when it was due, and how long they are.
    Tick { due: okami_core::Instant, period: std::time::Duration },
}

/// What this step is, for the End phase, which tells the renderer.
pub const STEP_KIND: Tag<StepKind> = Tag::named("okami_sim::step_kind");

/// Make the `sim` module available to `config/engine.toml`.
pub fn register(registry: &mut okami_engine::Registry) {
    register_components();
    registry.add("sim", |settings| Ok(Box::new(SimModule::new(settings.parse()?)?)));
}

/// Register the sim's own components that scene files can hold
/// (`Collider`, `KinematicBody`, `NavGraph`) in the global component registry. [`register`] and
/// [`register_with_game`] do it.
pub fn register_components() {
    let mut registry = okami_ecs::ComponentRegistry::global().write().unwrap_or_else(|p| p.into_inner());
    // Only fails if another type took the name: nothing to do about it here.
    if let Err(err) = registry.add_with_defaults::<Collider>("Collider") {
        log::warn!("Collider: {err}");
    }
    if let Err(err) = registry.add_with_defaults::<Collider2D>("Collider2D") {
        log::warn!("Collider2D: {err}");
    }
    if let Err(err) = registry.add_with_defaults::<KinematicBody>("KinematicBody") {
        log::warn!("KinematicBody: {err}");
    }
    if let Err(err) = registry.add_with_defaults::<NavGraph>("NavGraph") {
        log::warn!("NavGraph: {err}");
    }
    if let Err(err) = registry.add_with_defaults::<NavNode>("NavNode") {
        log::warn!("NavNode: {err}");
    }
    if let Err(err) = registry.add_with_defaults::<brush::VoxelGrid>("VoxelGrid") {
        log::warn!("VoxelGrid: {err}");
    }
    if let Err(err) = registry.add_with_defaults::<brush::PixelGrid>("PixelGrid") {
        log::warn!("PixelGrid: {err}");
    }
    // Its palette is the painting tools', a face's Properties'.
    let sets = registry.add_with_defaults::<brush::BrushSets>("BrushSets").and_then(|()| registry.set_tool_fields("BrushSets", &["palette"]));
    if let Err(err) = sets {
        log::warn!("BrushSets: {err}");
    }
    if let Err(err) = registry.add_with_defaults::<Scene2D>("Scene2D") {
        log::warn!("Scene2D: {err}");
    }
    if let Err(err) = registry.add_with_defaults::<Csg>("Csg") {
        log::warn!("Csg: {err}");
    }
    register_clips(&mut registry).unwrap_or_else(|err| log::warn!("clips: {err}"));
    register_sound(&mut registry).unwrap_or_else(|err| log::warn!("sounds: {err}"));
    register_mesh_data(&mut registry).unwrap_or_else(|err| log::warn!("mesh data: {err}"));
    if let Err(err) = registry.add::<brush::BrushOverride>("BrushOverride") {
        log::warn!("BrushOverride: {err}");
    }
    let icons = [
        ("Collider", "shield"),
        ("Collider2D", "primitive-square"),
        ("KinematicBody", "rocket"),
        ("NavGraph", "map"),
        ("NavNode", "location"),
        ("VoxelGrid", "symbol-method"), // a cube
        ("PixelGrid", "table"),
        ("BrushSets", "symbol-color"), // a palette
        ("Scene2D", "layout"),
        ("Csg", "combine"),
        ("Points", "circle-filled"), // a point, a line, a triangle
        ("EdgeTopology", "symbol-interface"),
        ("FaceTopology", "triangle-up"),
        ("PointBrushes", "paintcan"),
        ("EdgeBrushes", "edit"),
        ("PointBvh", "list-tree"),
        ("FaceBvh", "type-hierarchy-sub"),
        ("BrushOverride", "replace"),
        ("ClipPlayer", "play-circle"),
        ("TreePlayer", "git-merge"),
        ("TreeValues", "symbol-parameter"),
        ("Sound", "unmute"), // a loudspeaker
        ("Listener2D", "mic"),
        ("Listener3D", "mic-filled"),
        ("AudioProfile", "pulse"), // a wave
    ];
    for (name, icon) in icons {
        if let Err(err) = registry.set_icon(name, icon) {
            log::warn!("{name}: {err}");
        }
    }
    // Made while playing, and sent to others.
    let state = [registry.add_state::<KinematicMotion>("KinematicMotion"), registry.add_state::<Touching>("Touching"), registry.add_state::<SceneTime>("SceneTime"), registry.add_state::<TimelineEnd>("TimelineEnd"), registry.add_state::<NavEdge>("NavEdge")];
    state.into_iter().filter_map(Result::err).for_each(|err| log::warn!("{err}"));
    // Dumps write what the brushes made, not the grid (it would make them
    // again on load: design/brushes.md §5).
    // Painted, not typed: Properties doesn't show them (design/brushes.md §4).
    for grid in ["VoxelGrid", "PixelGrid"] {
        if let Err(err) = registry.set_generates(grid) {
            log::warn!("{grid}: {err}");
        }
        if let Err(err) = registry.set_tool_fields(grid, &["cells", "channels"]) {
            log::warn!("{grid}: {err}");
        }
    }
}

/// What plays a clip, or an animation tree, on a character.
fn register_clips(registry: &mut okami_ecs::ComponentRegistry) -> Result<(), okami_ecs::ComponentError> {
    registry.add::<TreePlayer>("TreePlayer")?;
    registry.add_with_defaults::<TreeValues>(TREE_VALUES)?;
    registry.add::<ClipPlayer>("ClipPlayer")?;
    if let Ok(defaults) = clips::DEFAULTS.parse::<toml::Table>() {
        registry.set_defaults("ClipPlayer", defaults)?;
    }
    Ok(())
}

/// What plays sounds, and who hears them.
fn register_sound(registry: &mut okami_ecs::ComponentRegistry) -> Result<(), okami_ecs::ComponentError> {
    registry.add::<Sound>("Sound")?;
    if let Ok(defaults) = okami_audio::scene::SOUND_DEFAULTS.parse::<toml::Table>() {
        registry.set_defaults("Sound", defaults)?;
    }
    registry.set_range("Sound", "volume_db", -60.0..=12.0)?; // as a bus's
    registry.add_with_defaults::<Listener2D>("Listener2D")?;
    registry.add_with_defaults::<Listener3D>("Listener3D")?;
    registry.add_with_defaults::<AudioProfile>("AudioProfile")
}

/// Points, edges and faces, in files as `Points`, `EdgeTopology` and `FaceTopology`;
/// the brush sets on points and edges; the trees over them.
fn register_mesh_data(registry: &mut okami_ecs::ComponentRegistry) -> Result<(), okami_ecs::ComponentError> {
    use okami_geometry::{EdgeTopology, FaceTopology, Points};
    registry.add_with_defaults::<Points>("Points")?;
    registry.add_with_defaults::<EdgeTopology>("EdgeTopology")?;
    registry.add_with_defaults::<FaceTopology>("FaceTopology")?;
    registry.add_with_defaults::<brush::PointBrushes>("PointBrushes")?;
    registry.add_with_defaults::<brush::EdgeBrushes>("EdgeBrushes")?;
    registry.add_with_defaults::<okami_geometry::PointBvh>("PointBvh")?;
    registry.add_with_defaults::<okami_geometry::FaceBvh>("FaceBvh")?;
    // A CSG object's are its pieces' combined.
    registry.set_worked_out_by::<Points, CsgComposite>("Points")?;
    registry.set_worked_out_by::<EdgeTopology, CsgComposite>("EdgeTopology")?;
    registry.set_worked_out_by::<FaceTopology, CsgComposite>("FaceTopology")?;
    // Edited in the viewport, not typed.
    registry.set_tool_fields("Points", &["positions", "brush", "channels"])?;
    registry.set_tool_fields("EdgeTopology", &["edges", "brush", "channels"])?;
    registry.set_tool_fields("FaceTopology", &["faces", "names", "brush", "channels"])
}

/// Make the `sim` module available, with the game's blocks: `game` adds
/// them to the sim's Parallel phase when it's configured.
///
/// ```ignore
/// okami_sim::register_with_game(&mut registry, |game| {
///     game.add("spin", Spin::default);
///     Ok(())
/// });
/// ```
pub fn register_with_game(
    registry: &mut okami_engine::Registry,
    game: impl Fn(&mut Game<'_>) -> Result<(), okami_engine::ModuleError> + 'static,
) {
    register_components();
    let game: GameFn = std::rc::Rc::new(game);
    registry.add("sim", move |settings| Ok(Box::new(SimModule::new(settings.parse()?)?.with_game(game.clone()))));
}
