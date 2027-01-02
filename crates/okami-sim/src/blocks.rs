//! The sim workstream's phases: [`SimBegin`], [`SceneClock`], [`Publish`].

use std::{sync::Arc, time::Duration};

use okami_block::{
    Phase, Block, Child, In, Inbox, Io, LateScope, Out, Outbox, Phased, Ports, RUN_PARALLEL, Registrar, SHOULD_LOOP, STEP_AGAIN, Waited, Workstream,
};
use okami_core::Instant;
use okami_ecs::{
    Assets, Component, Despawn, Ecs, EcsParallel, Instantiate, Parent, PrefabInstance, PropagateTransforms, Query, Prefab,
    PrefabBackend, PrefabUploader, Role, Store, Without, WorldTime,
};
use okami_visual::{
    MaterialValues, RenderDelta, RenderSceneGlobals, TICKS, Tick,
    okami_asset::{ContentPort, Resource, registry},
    runtime::{DRAWN, FRAME_DELTA},
};
use glam::Vec4;

use crate::{CHANGE_SCENE, ChangeScene, EMPTY_RENDER_DELTA, Follow, FollowHost, HOSTS_STATE, INPUT_SPARE, InputSpare, ROLE, STATE_HELD, SceneState, StateHeld, ScenePlay, ScenePlaying, SCENE_CHANGED, SCENE_PLAYING, SCENE_STARTED, SIM_CLOCK, SIM_STEP, START_SCENE, STEP_KIND, SimSettings, SimStep, StepKind, TIMING, Timing, module::TICK_RATES};

/// The sim workstream, with an ECS of its own (see
/// [`workstream_with`]).
pub fn workstream(settings: &SimSettings) -> Result<Workstream, okami_block::BuildError> {
    workstream_with(settings, &Ecs::new())
}

/// The sim workstream on `ecs`, with no game blocks and no default scene:
/// see [`workstream_with_parallel`].
pub fn workstream_with(settings: &SimSettings, ecs: &Ecs) -> Result<Workstream, okami_block::BuildError> {
    workstream_with_parallel(settings, ecs, SimParallel::default())
}

/// The sim workstream on `ecs` (the sim's world, holding the scene):
/// [`SimBegin`] waits for a delta and times the step; in Parallel, database load,
/// `parallel` (the clock, the loaded scenes, the default scene, the
/// world transforms and the game's blocks: [`SimParallel`]) and database
/// store, which makes this step's
/// [`RenderDelta`]; [`Publish`] mails it to the renderer and keeps the
/// workstream looping.
///
/// Each scene's root gets [`RenderSceneGlobals`] with the settings' clear
/// colour ([`SceneClock`]). Rebuilding with the same ECS keeps the world,
/// and what the renderer was sent.
pub fn workstream_with_parallel(
    settings: &SimSettings,
    ecs: &Ecs,
    mut parallel: SimParallel,
) -> Result<Workstream, okami_block::BuildError> {
    parallel.clear_color = Some(settings.clear_color());
    let begin = SimBegin::new(settings, ecs).with_scene(parallel.scene.take());
    build(ecs, begin, "pace step", parallel, Publish::default())
}

/// A sim workstream: `begin` (when a step runs, its time, the scene to
/// start), the sim's Parallel phase on `ecs` (database load, `parallel`,
/// database store) and `end` (where the step's delta goes). The game's
/// sim ([`workstream_with_parallel`]) and Play ([`crate::play`]) are both
/// made here: they differ only in their Begin and End.
pub(crate) fn build<B: Block, E: Block>(
    ecs: &Ecs,
    begin: B,
    begin_label: &'static str,
    parallel: SimParallel,
    end: E,
) -> Result<Workstream, okami_block::BuildError> {
    let root = okami_ecs::phased(ecs, begin, parallel, end)
        .named(Phase::Begin, begin_label)
        .named(Phase::Parallel, "simulate");
    Workstream::build(root)
}

/// How a sim's steps are timed, the game's and Play's alike: the first
/// step is 0 long; each after it as long as it really took (from when the
/// last began, at most `max_dt`), or `fixed_dt`; `time` their sum. While
/// they're all as long, a step's time follows from its number alone
/// ([`go_on_after`](Self::go_on_after)).
#[derive(Debug, Clone, Default)]
pub struct StepClock {
    last: Option<Instant>,
    next: SimStep,
    /// Since when steps have been as long as this: a step's number and time.
    even: Option<(u64, f64, f32)>,
}

impl StepClock {
    /// The step beginning now.
    pub fn tick(&mut self, max_dt: f32, fixed_dt: Option<f32>) -> SimStep {
        let now = Instant::now();
        let dt = match (self.last, fixed_dt) {
            (None, _) => 0.0,
            (Some(_), Some(fixed)) => fixed,
            (Some(last), None) => now.duration_since(last).as_secs_f32().min(max_dt),
        };
        let index = self.next.index;
        self.next.time = match fixed_dt.filter(|_| self.last.is_some()) {
            // Counted from where they began, not added up: the same however
            // often it's gone back.
            Some(fixed) => {
                let (from, time, _) = match self.even {
                    Some(even) if even.2 == fixed => even,
                    _ => *self.even.insert((index - 1, self.next.time, fixed)),
                };
                time + (index - from) as f64 * f64::from(fixed)
            }
            None => {
                self.even = None;
                self.next.time + f64::from(dt)
            }
        };
        self.last = Some(now);
        self.next.dt = dt;
        self.next.numbered = fixed_dt.is_some();
        let step = self.next;
        self.next.index += 1;
        step
    }

    /// The next step is the one after `step`: the world was gone back to it
    /// ([`okami_ecs::World::load_snapshot`]). Only while steps are all as
    /// long, and to one since they are; else it goes on as it was.
    pub fn go_on_after(&mut self, step: u64) {
        if self.even.is_some_and(|(from, ..)| step >= from) {
            self.next.index = step + 1;
        }
    }

    /// The next step is the one after `step`, whatever it would have been: another's numbers.
    /// The time goes on.
    pub fn jump_after(&mut self, step: u64) {
        self.next.index = step + 1;
        self.even = None;
    }

    /// From 0 again: the next step is the first.
    pub fn restart(&mut self) {
        *self = Self::default();
    }
}

/// When a fixed tick is due: exactly a period after the last one, however long
/// that took. The clock of a sim with [`Timing::Fixed`].
#[derive(Debug, Clone, Default)]
pub struct TickClock {
    /// When the next is due (`None`: the first, at once).
    next: Option<Instant>,
}

impl TickClock {
    /// How long until the next tick (zero: it's due).
    pub fn wait(&self, now: Instant) -> Duration {
        self.next.map_or(Duration::ZERO, |next| next.saturating_duration_since(now))
    }

    /// Take the next tick: when it was due. Behind by more than `most`, those
    /// missed are given up (the game slows down instead of racing after them,
    /// ever further behind): it's due now.
    pub fn take(&mut self, now: Instant, period: Duration, most: Duration) -> Instant {
        let due = self.next.filter(|&next| now.saturating_duration_since(next) <= most).unwrap_or(now);
        self.next = Some(due + period);
        due
    }
}

/// The sim workstream's root.
pub type SimRoot = Phased<SimBegin, EcsParallel<SimParallel>, Publish>;

/// The sim's work each step, on the shared thread pool: everything that
/// moves the scene. Between database load (the world as it was) and
/// database store (this step's changes applied, and the delta for the
/// renderer made). Its blocks:
///
/// - [`SceneClock`]: the clock (the scene's time, and [`SIM_STEP`]);
/// - [`PrefabUploader`]: keeps the scenes content loads, so instances can be
///   made of them;
/// - [`DefaultScene`]: instantiates the default scene once it's here, and
///   starts the scene's time;
/// - [`Animate`](crate::Animate): plays scenes' animation tracks (the game
///   controls them through [`TrackControl`](okami_ecs::TrackControl));
/// - [`PropagateTransforms`]: the entities' [`WorldTransform`](okami_ecs::WorldTransform)s
///   (what the renderer draws by), from this step's `Transform`s: a late
///   child, so it runs after every block that writes them;
/// - the game's blocks ([`with_game`](Self::with_game)), labelled as
///   added. They link to the rest, and to each other, by tag; queries and
///   stores left unlinked reach the world.
#[derive(Default, okami_block::BlockDoc)]
pub struct SimParallel {
    pub scene_clock: Child<SceneClock>,
    pub scene_uploader: Child<PrefabUploader>,
    pub default_scene: Child<DefaultScene>,
    pub animate: Child<crate::Animate>,
    pub propagate_transforms: Child<PropagateTransforms>,
    /// The sim's delta to the collision world: what changed in the colliders.
    pub collider_changes: Child<crate::ColliderChanges>,
    /// The collision world (tag `COLLISION_WORLD`), for the game's blocks to query.
    pub collision: Child<crate::CollisionWorldKeeper>,
    /// Moves kinematic bodies by their desired velocity, against the collision world.
    pub kinematic: Child<crate::MoveKinematicBodies>,
    /// Every block's debug drawing, mailed to the renderer each step.
    pub debug_draw: Child<okami_visual::debug::CollectDebugDraw>,
    /// The default scene, until the workstream's Begin gets it (it hands
    /// it to [`DefaultScene`]).
    pub(crate) scene: Option<Resource<Prefab>>,
    /// What loads the scenes the game changes to, until `register` gives it
    /// to [`DefaultScene`].
    scenes: Option<ContentPort<Prefab>>,
    /// The game's blocks, until `register` adds them.
    game: Vec<GameBlock>,
    /// What behaviours' blocks do, until `register` gives them to `run behaviours`.
    behaviour_blocks: crate::BehaviourBlocks,
    /// The game's voxel brush types and chunk generators.
    voxels: crate::brush::BrushTypes,
    /// The sim blocks the scene editor runs too ([`editor_blocks`]).
    editor: Vec<BlockFactory>,
    /// Whether there's an audio to tell of the scene.
    sounds: bool,
    /// The background new scenes get ([`SceneClock`]; `None`: the default's).
    pub(crate) clear_color: Option<Vec4>,
}

/// A block of the game's, for [`SimParallel`]: made by
/// [`Game::add`](crate::Game::add).
pub struct GameBlock {
    pub(crate) label: String,
    pub(crate) block: Box<dyn Block>,
    pub(crate) type_name: &'static str,
}

impl GameBlock {
    pub fn new<B: Block>(label: impl Into<String>, block: B) -> Self {
        Self { label: label.into(), block: Box::new(block), type_name: std::any::type_name::<B>() }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// Its label, the block and its type's name: to add it elsewhere
    /// (`Registrar::child_boxed`), as the scene editor does.
    pub fn into_parts(self) -> (String, Box<dyn Block>, &'static str) {
        (self.label, self.block, self.type_name)
    }

    /// Whether the block runs in the scene editor too ([`Block::in_editor`]).
    pub fn in_editor(&self) -> bool {
        self.block.in_editor()
    }
}

/// Makes a sim block, labelled: what [`Game::add`](crate::Game::add) keeps,
/// so the sim, Play and the scene editor each build their own. Cheap to
/// clone.
#[derive(Clone)]
pub struct BlockFactory {
    label: Arc<str>,
    make: Arc<dyn Fn() -> GameBlock + Send + Sync>,
}

impl BlockFactory {
    pub fn new<B: Block>(label: &str, make: impl Fn() -> B + Send + Sync + 'static) -> Self {
        let label: Arc<str> = label.into();
        let named = label.clone();
        Self { label, make: Arc::new(move || GameBlock::new(&*named, make())) }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// A new one.
    pub fn make(&self) -> GameBlock {
        (self.make)()
    }
}

impl std::fmt::Debug for BlockFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BlockFactory({})", self.label)
    }
}

/// The sim blocks that run in the scene editor too, okami's and the
/// game's: every one of `game` and of okami's own that can be made apart
/// (now: the voxel brushes, `voxels`, CSG objects, `csg`, point and edge brushes, `mesh brushes`, trees over meshes, `mesh trees`, navigation graphs, `nav keeper`, and characters' clips and animation trees, `play clips` and `play trees`) whose block says so
/// ([`Block::in_editor`]), asked of one made to see.
pub fn editor_blocks(game: &[BlockFactory], voxels: &crate::brush::BrushTypes) -> Vec<BlockFactory> {
    let types = voxels.clone();
    let faces = voxels.faces.clone();
    let (points, edges) = (voxels.points.clone(), voxels.edges.clone());
    let okami = [
        BlockFactory::new("voxels", move || crate::brush::BrushBlocks::new(types.clone())),
        BlockFactory::new("csg", move || crate::CsgBlocks::new(faces.clone())),
        BlockFactory::new("mesh brushes", move || crate::brush::MeshBrushBlocks::new(points.clone(), edges.clone())),
        BlockFactory::new("mesh trees", crate::BvhKeeper::default),
        BlockFactory::new("nav keeper", crate::NavKeeper::default),
        BlockFactory::new("play clips", crate::PlayClips::default),
        BlockFactory::new("play trees", crate::PlayTrees::default),
    ];
    okami.into_iter().chain(game.iter().cloned()).filter(|f| f.make().in_editor()).collect()
}

impl SimParallel {
    /// Instantiate `scene` once it's loaded; the scene's time starts then.
    pub fn with_scene(mut self, scene: Option<Resource<Prefab>>) -> Self {
        self.scene = scene;
        self
    }

    /// Load the scenes the game changes to ([`ChangeScene`]) with `scenes`.
    pub fn with_scenes(mut self, scenes: Option<ContentPort<Prefab>>) -> Self {
        self.scenes = scenes;
        self
    }

    /// Tell the audio each step what changed in what's heard ([`PublishSounds`](crate::PublishSounds)).
    /// Off: nothing is copied for it.
    pub fn with_sounds(mut self, sounds: bool) -> Self {
        self.sounds = sounds;
        self
    }

    /// Add the game's blocks.
    pub fn with_game(mut self, blocks: impl IntoIterator<Item = GameBlock>) -> Self {
        self.game.extend(blocks);
        self
    }

    /// The game's voxel brush types and chunk generators.
    pub fn with_voxels(mut self, voxels: crate::brush::BrushTypes) -> Self {
        self.voxels = voxels;
        self
    }

    /// The game's voxel brush types and chunk generators.
    pub fn voxels(&self) -> &crate::brush::BrushTypes {
        &self.voxels
    }

    /// The sim blocks the scene editor runs too (Play hands them over).
    pub fn with_editor_blocks(mut self, blocks: Vec<BlockFactory>) -> Self {
        self.editor = blocks;
        self
    }

    pub fn editor_blocks(&self) -> &[BlockFactory] {
        &self.editor
    }

    /// What the blocks in behaviours do (the engine's, and the game's own).
    pub fn with_behaviour_blocks(mut self, blocks: crate::BehaviourBlocks) -> Self {
        self.behaviour_blocks = blocks;
        self
    }
}

impl Ports for SimParallel {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for SimParallel {
    fn register(&mut self, r: &mut Registrar) {
        self.scene_clock = r.child("scene clock", SceneClock::new(self.clear_color.unwrap_or(RenderSceneGlobals::default().clear_color)));
        self.scene_uploader = r.child("scene uploader", PrefabUploader::default());
        self.default_scene = r.child("default scene", DefaultScene::new(self.scenes.take()));
        // Behaviours run before `animate` (their track control is its input).
        // The mouse's clicks, as rays, for their `on_click`.
        r.child("clicks", crate::Clicks::default());
        let blocks = std::mem::take(&mut self.behaviour_blocks);
        // Who's playing, by number.
        r.child("players", crate::Players::default());
        // What the host sends of the scene.
        r.child("share state", crate::ShareState::default());
        // The players' signals, before what answers them.
        r.child("player input", crate::PlayerInput::default());
        r.child("run behaviours", crate::RunBehaviours::with_blocks(blocks));
        r.child("paint grids", crate::brush::PaintGrids::default());
        self.animate = r.child("animate", crate::Animate::default());
        // The collision world (tag COLLISION_WORLD): game blocks request it.
        self.collider_changes = r.child("collider changes", crate::ColliderChanges::default());
        self.collision = r.child("collision world", crate::CollisionWorldKeeper::default());
        // Who began to touch whom, for behaviours' `on_collision`.
        r.child("collisions", crate::FindCollisions::default());
        // After the collision world (it requests COLLISION_WORLD); before
        // `propagate transforms` (late), which takes its Transform writes.
        self.kinematic = r.child("move kinematic bodies", crate::MoveKinematicBodies::default());
        // Late: links every block's body commands to it (this step's velocities).
        r.late_child("body command links", crate::BodyCommandLinks, LateScope::Parallel);
        // Late: links every block's signals to `run behaviours`.
        r.late_child("signal links", crate::MessageLinks::<crate::SignalMail>::default(), LateScope::Parallel);
        // Voxel brushes: the grids, the game's brush types and chunk generators.
        r.child("voxels", crate::brush::BrushBlocks::new(self.voxels.clone()));
        // CSG objects: their meshes, made again when they change.
        r.child("csg", crate::CsgBlocks::new(self.voxels.faces.clone()));
        // The brushes on meshes' points and edges; the trees over meshes.
        r.child("mesh brushes", crate::brush::MeshBrushBlocks::new(self.voxels.points.clone(), self.voxels.edges.clone()));
        r.child("mesh trees", crate::BvhKeeper::default());
        // Navigation graphs: what `find_path` searches, from their nodes and edges.
        r.child("nav keeper", crate::NavKeeper::default());
        // Characters' poses, from the clips or the animation trees they play.
        r.child("play clips", crate::PlayClips::default());
        r.child("play trees", crate::PlayTrees::default());
        // Late: links the game's track control to `animate` (see `TrackControlLinks`).
        r.late_child("track control links", okami_ecs::TrackControlLinks, LateScope::Parallel);
        // What's heard of the scene, to the audio.
        if self.sounds {
            r.child("say who hears", crate::SayWhoHears::default());
            r.child("publish sounds", crate::PublishSounds::default());
        }
        // What's turned on in VS Code's Debugging tab.
        r.child("draw visualizers", crate::visualizers::DrawVisualizers::default());
        // The aggregator of debug drawing, and the late block linking every
        // block's `Out<DebugDraw>` to it (design/debug-draw.md).
        self.debug_draw = r.child("collect debug drawing", okami_visual::debug::CollectDebugDraw::default());
        r.late_child("debug drawing links", okami_visual::debug::DebugDrawLinks, LateScope::Parallel);
        // Late: it takes every block's transform writes (see `PropagateTransforms`).
        self.propagate_transforms =
            r.late_child("propagate transforms", PropagateTransforms::default(), LateScope::Parallel);
        for game in self.game.drain(..) {
            r.child_boxed(game.label, game.block, game.type_name);
        }
    }
}

/// Starts the show: puts a scene into the world.
///
/// Instantiates the scene the workstream's Begin says to start
/// ([`START_SCENE`]: the game's default scene, `[modules.sim] scene = ...`,
/// on its first step; Play's, when the editor starts it) once its data is
/// in the world ([`PrefabBackend`]; a scene that failed to load gives an
/// empty instance), and says so ([`SCENE_STARTED`]): the scene's time
/// starts that step, the step its entities are made. With no scene, it has
/// started from the first step.
///
/// Content sends a scene only once the assets it names have settled, and
/// their mail went first: its meshes and materials reach the renderer
/// before its entities.
///
/// The game changes scenes while it runs by mail ([`CHANGE_SCENE`]): see
/// [`ChangeScene`]. Not in the scene editor's Play, which plays the scene
/// edited: there it's only logged. On a client only the host's changes count.
#[derive(Ports, Default)]
pub struct DefaultScene {
    /// A scene to start (from Begin; `None`: no new one).
    #[input(requests = START_SCENE)]
    pub start: In<Option<Resource<Prefab>>>,
    /// Another scene to play (the last asked for wins).
    #[inbox(capacity = 16, provides = CHANGE_SCENE)]
    pub change: Inbox<ChangeScene>,
    #[input]
    pub roots: In<SceneRoots>,
    #[input]
    pub backends: In<Assets<PrefabBackend>>,
    #[output]
    pub instantiate: Out<Instantiate>,
    #[output]
    pub despawn: Out<Despawn>,
    #[output(provides = SCENE_STARTED)]
    pub started: Out<bool>,
    #[output(provides = SCENE_CHANGED)]
    pub changed: Out<bool>,
    /// Which play of a scene this is, on its root.
    #[output]
    pub plays: Out<Store<ScenePlay>>,
    /// Each scene as it starts.
    #[outbox(provides = SCENE_PLAYING)]
    pub playing: Outbox<ScenePlaying>,
    /// What loads the scenes changed to (`None`: nothing does, or Play's).
    scenes: Option<ContentPort<Prefab>>,
    /// The scene changed to, until it has loaded.
    #[state]
    next: Option<Resource<Prefab>>,
    /// Which play of it that is, if the host said.
    #[state]
    next_play: Option<u64>,
    /// How many scenes have started here.
    #[state]
    played: u64,
    /// The scene, held (so it stays loaded) until it's instantiated: the
    /// instance holds it then.
    #[state]
    scene: Option<Resource<Prefab>>,
    #[state]
    done: bool,
}

impl DefaultScene {
    /// Loading the scenes the game changes to with `scenes`.
    pub fn new(scenes: Option<ContentPort<Prefab>>) -> Self {
        Self { scenes, ..Self::default() }
    }

    /// Make `scene`: the host's `play`th, or this program's next.
    fn start(&mut self, io: &Io, scene: &Resource<Prefab>, play: Option<u64>) {
        self.played = play.unwrap_or(self.played + 1);
        let root = io.write(self.instantiate).instantiate(scene, None);
        io.write(self.plays).set(root, ScenePlay { number: self.played, from_host: play.is_some(), in_step: false });
        io.send(self.playing, ScenePlaying { scene: scene.path().to_string(), play: self.played });
    }

    /// The scene changed to, if it's here now.
    fn arrived(&mut self, io: &Io) -> Option<Resource<Prefab>> {
        let follows = io.read(self.roots).view().world().is_some_and(|w| matches!(w.role(), Role::Client { .. }));
        if let Some(ChangeScene { scene, from_host }) =
            io.receive(self.change).filter(|change| change.from_host.is_some() || !follows).last()
        {
            match &self.scenes {
                Some(port) => (self.next, self.next_play) = (Some(registry().load(port, &scene)), from_host),
                None => log::info!("sim: the game would go to {scene} now; nothing loads scenes here (the editor's Play stays in its own)"),
            }
        }
        let next = self.next.as_ref()?;
        if next.is_failed() {
            log::error!("sim: staying in this scene: {} didn't load: {}", next.path(), next.error().unwrap_or_default());
            self.next = None;
            return None;
        }
        io.read(self.backends).view().get(next.key())?;
        // A step stepped again changes nothing that's local, and a scene's root is: it would
        // be gone, and never asked for again. The next new step starts it.
        if io.read(self.roots).view().world().is_some_and(|w| w.is_again()) {
            return None;
        }
        self.next.take()
    }
}

#[okami_block::block]
impl Block for DefaultScene {
    fn process(&mut self, io: &Io) {
        let arrived = self.arrived(io);
        *io.write(self.changed) = arrived.is_some();
        if let Some(scene) = arrived {
            let mut despawn = io.write(self.despawn);
            for (root, _) in io.read(self.roots).view().iter() {
                despawn.despawn(root); // with all under it
            }
            let play = self.next_play.take();
            self.start(io, &scene, play);
            // One still loading to start with isn't wanted any more.
            (self.scene, self.done) = (None, true);
            *io.write(self.started) = true;
            return;
        }
        if let Some(scene) = io.read(self.start).clone() {
            self.scene = Some(scene);
            self.done = false;
        }
        if !self.done {
            match &self.scene {
                None => self.done = true,
                Some(scene) => {
                    if io.read(self.backends).view().get(scene.key()).is_some() {
                        let scene = scene.clone();
                        self.start(io, &scene, None);
                        self.scene = None;
                        self.done = true;
                    }
                }
            }
        }
        *io.write(self.started) = self.done;
    }
}

/// The sim's Begin phase: decides when a step starts, how long it is, and
/// provides what it needs. There are two ways, [`Timing`]; mail to [`TIMING`]
/// changes it while the game runs, from the next step on.
///
/// **Variable** ([`Timing::Variable`]: how every sim starts, for a game played
/// alone): a step per frame drawn, in step with the renderer, so there's
/// little lag.
///
/// - A step starts once the renderer has fewer than `deltas` of the sim's
///   deltas. The first few start at once; after that, this parks the sim's
///   thread until an applied one comes back ([`DRAWN`]).
/// - The renderer keeps the newest until the display is ready for another frame, so
///   the sim is at most `deltas − 1` steps ahead of what's drawn: with 1, each step begins just
///   before it's drawn, with the newest input.
/// - A step is as long as the last one really took (at most `max_dt`),
///   measured after the wait; or `fixed_dt`, if it's set (for tests).
///
/// **Fixed** ([`Timing::Fixed`]: for a server and its clients, who must step
/// alike): ticks by the clock, whatever the display does
/// (docs/design/multiplayer.md).
///
/// - A tick starts when it's due ([`TickClock`]), without waiting for the
///   renderer, which draws between the last two. Each is exactly as long:
///   `server_tick_rate` a second, or the rate mailed.
/// - On a client, a tick begins by going back to the host's next state ([`HOSTS_STATE`]) and
///   stepping again from there ([`FollowHost`]): several steps, of which only the last is sent
///   to the renderer. Ticks come a little faster or slower, to be ahead of the host by what
///   the network takes ([`INPUT_SPARE`]).
/// - Until one is due, a step only sleeps: its Parallel phase is skipped
///   ([`RUN_PARALLEL`]). If another is due already, it asks for one more step
///   at once ([`STEP_AGAIN`]). Behind by more than `max_dt`, what was missed
///   is given up.
///
/// **Either way** it hands on, by tag:
///
/// - the step's number, length and time ([`SIM_CLOCK`]), of which
///   [`SceneClock`] makes the scene's ([`SIM_STEP`]);
/// - an emptied delta to fill, if one has come back
///   ([`EMPTY_RENDER_DELTA`]; else database store makes one);
/// - what the step is ([`STEP_KIND`]), for [`Publish`].
///
/// **While steps are all as long** (fixed, or `fixed_dt`) the world's frames
/// are numbered by the step, and the world says which is next: one gone back
/// to ([`okami_ecs::World::load_snapshot`]) goes on from there.
///
/// **Without threads** (docs/design/web.md) nothing may wait. The renderer has
/// always had its turn by the next step, so a delta is back; if none is (it
/// failed), or no tick is due, the Parallel phase is skipped.
#[derive(Ports)]
pub struct SimBegin {
    ecs: Ecs,
    deltas: usize,
    max_dt: f32,
    fixed_dt: Option<f32>,
    server_tick_rate: f64,
    /// How steps are timed from now on: the last one mailed.
    #[inbox(capacity = 16, provides = TIMING)]
    pub timing: Inbox<Timing>,
    /// What this program is to the others playing: the last one mailed.
    #[inbox(capacity = 16, provides = ROLE)]
    pub role: Inbox<Role>,
    /// The host's states, to follow (a client's).
    #[inbox(capacity = 16, provides = HOSTS_STATE)]
    pub states: Inbox<SceneState>,
    /// How early this client's input comes to the host.
    #[inbox(capacity = 16, provides = INPUT_SPARE)]
    pub spare: Inbox<InputSpare>,
    /// Which of them it has, to the host.
    #[outbox(provides = STATE_HELD)]
    pub held: Outbox<Option<StateHeld>>,
    /// What was said of that last.
    said_held: Option<StateHeld>,
    follow: FollowHost,
    /// Applied deltas, back from the renderer.
    #[inbox(capacity = self.deltas, provides = DRAWN)]
    pub drawn: Inbox<RenderDelta>,
    /// An emptied render delta for End to hand database store (`None`: none yet).
    #[output(provides = EMPTY_RENDER_DELTA)]
    pub empty_render_delta: Out<Option<RenderDelta>>,
    #[output(provides = SIM_CLOCK)]
    pub step: Out<SimStep>,
    /// The scene to start, on the first step (the default scene).
    #[output(provides = START_SCENE)]
    pub start: Out<Option<Resource<Prefab>>>,
    /// Whether there's a step to take: false if no delta came to put its
    /// changes in.
    #[output(initial = true, provides = RUN_PARALLEL)]
    pub run: Out<bool>,
    /// The step's number is its frame, if steps are all as long. Unlinked: database
    /// load tells the world.
    #[output]
    pub time: Out<WorldTime>,
    /// What this step is, for `Publish`.
    #[output(provides = STEP_KIND)]
    pub kind: Out<StepKind>,
    /// Whether another tick is due already.
    #[output(provides = STEP_AGAIN)]
    pub again: Out<bool>,
    /// Said that no delta came (once is enough).
    stuck: bool,
    /// Deltas back from the renderer, waiting to be filled. Kept across
    /// rebuilds, like the timing: a delta lost would never come back.
    #[state]
    pool: Vec<RenderDelta>,
    /// How many deltas the renderer has: sent, not come back.
    #[state]
    out: usize,
    /// A tick's length, while they're fixed.
    #[state]
    period: Option<Duration>,
    /// It was just told to stop ticking: the renderer may still have more
    /// deltas than usual, and gives them back.
    #[state]
    settling: bool,
    #[state]
    clock: StepClock,
    #[state]
    ticks: TickClock,
    /// The default scene, until it's handed on (kept across rebuilds: it's
    /// started once).
    #[state]
    scene: Option<Resource<Prefab>>,
}

impl SimBegin {
    /// Of the sim whose world is `ecs`.
    pub fn new(settings: &SimSettings, ecs: &Ecs) -> Self {
        Self {
            ecs: ecs.clone(),
            deltas: settings.deltas,
            max_dt: settings.max_dt,
            fixed_dt: settings.fixed_dt,
            server_tick_rate: settings.server_tick_rate,
            timing: Inbox::default(),
            role: Inbox::default(),
            states: Inbox::default(),
            spare: Inbox::default(),
            held: Outbox::default(),
            said_held: None,
            follow: FollowHost::default(),
            drawn: Inbox::default(),
            empty_render_delta: Out::default(),
            step: Out::default(),
            start: Out::default(),
            run: Out::default(),
            time: Out::default(),
            kind: Out::default(),
            again: Out::default(),
            stuck: false,
            pool: Vec::with_capacity(settings.deltas),
            out: 0,
            period: period(settings.timing, settings.server_tick_rate),
            settling: false,
            clock: StepClock::default(),
            ticks: TickClock::default(),
            scene: None,
        }
    }

    /// Time the steps as last told, from this one on.
    fn retime(&mut self, io: &Io) {
        let Some(timing) = io.receive(self.timing).last() else { return };
        let period = period(timing, self.server_tick_rate);
        if period.is_none() && timing != Timing::Variable {
            log::warn!("sim: {timing:?}: from 1 to 1000 ticks a second; the timing stays as it was");
        } else if period != self.period {
            self.settling = period.is_none();
            self.period = period;
            // The first tick is due at once, not since it last ticked.
            self.ticks = TickClock::default();
        }
    }

    /// Start `scene` on the first step.
    pub fn with_scene(mut self, scene: Option<Resource<Prefab>>) -> Self {
        self.scene = scene;
        self
    }

    fn collect(&mut self, io: &Io) {
        let before = self.pool.len();
        self.pool.extend(io.receive(self.drawn));
        self.out = self.out.saturating_sub(self.pool.len() - before);
    }

    /// The step beginning now, `fixed` seconds long if they all are.
    fn step(&mut self, io: &Io, fixed: Option<f32>) -> SimStep {
        if fixed.is_some()
            && let Some(frame) = self.ecs.world().frame()
        {
            self.clock.go_on_after(frame);
        }
        let step = self.clock.tick(self.max_dt, fixed);
        *io.write(self.time) = WorldTime { frame: fixed.map(|_| step.index), unnumbered: fixed.is_none(), ..WorldTime::default() };
        *io.write(self.step) = step;
        step
    }

    /// Begin the tick that's due, or sleep until one is: a step of its own,
    /// so that what's pressed meanwhile is in the tick (a step's mail is what
    /// had come when it began).
    fn tick(&mut self, io: &Io, period: Duration) {
        // (A client's steps on the way to a tick are all part of that one.)
        let wait = if self.follow.is_on_its_way() { Duration::ZERO } else { self.ticks.wait(Instant::now()) };
        let begins = wait.is_zero();
        if !begins {
            let _ = io.sleep(wait);
        }
        *io.write(self.run) = begins;
        *io.write(self.again) = false;
        *io.write(self.kind) = StepKind::None;
        *io.write(self.empty_render_delta) = None;
        if !begins {
            return;
        }
        self.collect(io);
        // More than usual came back after a stall.
        self.pool.truncate(MOST_SPARE);
        let (follow, renumbered) = self.follow.begin(&mut self.ecs.world_mut(), period);
        let held = self.follow.held();
        if held != self.said_held {
            self.said_held = held;
            io.send(self.held, held);
        }
        self.ecs.world_mut().hold_deltas(follow == Follow::Again);
        if renumbered && let Some(frame) = self.ecs.world().frame() {
            self.clock.jump_after(frame);
        }
        let most = Duration::from_secs_f32(self.max_dt).max(period);
        match follow {
            Follow::Tick => {}
            Follow::Again => {
                self.step(io, Some(period.as_secs_f32()));
                *io.write(self.again) = true;
                *io.write(self.start) = None;
                return;
            }
            Follow::Stand => {
                self.follow.stood();
                self.ticks.take(Instant::now(), period, most);
                *io.write(self.run) = false;
                return;
            }
        }
        let step = self.step(io, Some(period.as_secs_f32()));
        // End sends the renderer this step's changes.
        self.out += 1;
        let now = Instant::now();
        let due = self.ticks.take(now, self.follow.next_in(step.index, period), most);
        *io.write(self.kind) = StepKind::Tick { due, period };
        *io.write(self.again) = self.ticks.wait(now).is_zero();
        *io.write(self.empty_render_delta) = self.pool.pop();
        *io.write(self.start) = self.scene.take();
    }
}

/// With a fixed tick, the most emptied deltas kept to use again.
const MOST_SPARE: usize = 8;

/// A tick's length (`None`: they aren't fixed, or there's no such rate).
fn period(timing: Timing, server_tick_rate: f64) -> Option<Duration> {
    let Timing::Fixed { rate } = timing else { return None };
    let rate = rate.unwrap_or(server_tick_rate);
    TICK_RATES.contains(&rate).then(|| Duration::from_secs_f64(1.0 / rate))
}

#[okami_block::block]
impl Block for SimBegin {
    fn process(&mut self, io: &Io) {
        self.retime(io);
        if let Some(role) = io.receive(self.role).last() {
            self.ecs.world_mut().set_role(role);
        }
        io.receive(self.states).for_each(|state| self.follow.hear(state));
        io.receive(self.spare).for_each(|spare| self.follow.hear_spare(spare));
        if let Some(period) = self.period {
            return self.tick(io, period);
        }
        *io.write(self.again) = false;
        self.collect(io);
        while self.out >= self.deltas {
            if io.wait(self.drawn, None) == Waited::Interrupted {
                // Shutting down, or no thread to wait on: no step to
                // take (Publish sends nothing).
                if !io.is_interrupted() && !self.settling && !std::mem::replace(&mut self.stuck, true) {
                    log::warn!("sim: no delta back from the renderer: the scene stands still until one comes");
                }
                *io.write(self.run) = false;
                *io.write(self.kind) = StepKind::None;
                *io.write(self.empty_render_delta) = None;
                return;
            }
            self.collect(io);
        }
        self.settling = false;
        *io.write(self.run) = true;
        *io.write(self.kind) = StepKind::Frame;
        *io.write(self.empty_render_delta) = self.pool.pop();
        *io.write(self.start) = self.scene.take();
        self.step(io, self.fixed_dt);
        // End sends the renderer this step's changes.
        self.out += 1;
        self.ecs.world_mut().hold_deltas(false);
    }
}

/// Every scene's root (an entity without a parent): placed from a scene
/// file or not, its globals and its material values.
pub type SceneRoots =
    Query<(Option<PrefabInstance>, Option<RenderSceneGlobals>, Option<MaterialValues>, Option<SceneTime>, Without<Parent>)>;

/// How long a scene has been running, in seconds, on its root
/// ([`SceneClock`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SceneTime(pub f64);

impl Component for SceneTime {
    /// It's how far the steps have come, whoever's the root.
    const GOES_BACK: bool = true;
}

/// The scenes' clocks: how much time this step covers, and how long each
/// scene has been running.
///
/// In the Parallel phase ([`SimParallel`]): makes the default scene's
/// step ([`SIM_STEP`], what game blocks request) of the sim's
/// ([`SIM_CLOCK`]). Until the scene has started ([`SCENE_STARTED`]) its
/// time stays 0; from then on it counts from that step (whose `dt` is 0).
///
/// Each scene's time is on its root (docs/design/scene-forest.md): every
/// root (an entity without a [`Parent`]) with [`RenderSceneGlobals`] has its
/// `time` counted from the step it was first seen with them (the step
/// that made it). A root made from a scene file (with a
/// [`PrefabInstance`]) gets them (the sim's clear colour), and empty
/// [`MaterialValues`] (the scene's, for every material) if it has none.
#[derive(Ports, Default)]
pub struct SceneClock {
    /// The background new scenes get, and every scene once it changes.
    clear_color: Vec4,
    #[input(requests = SIM_CLOCK)]
    pub clock: In<SimStep>,
    #[input(requests = SCENE_STARTED)]
    pub started: In<bool>,
    /// A new scene to start: its time starts again.
    #[input(requests = START_SCENE)]
    pub new_scene: In<Option<Resource<Prefab>>>,
    /// The game changed scenes: likewise.
    #[input(requests = SCENE_CHANGED)]
    pub changed: In<bool>,
    #[output(provides = SIM_STEP)]
    pub step: Out<SimStep>,
    /// The scenes: their roots, and their globals.
    #[input]
    pub scenes: In<SceneRoots>,
    /// Each scene's globals, with this step's time.
    #[output]
    pub globals: Out<Store<RenderSceneGlobals>>,
    /// A new scene's values.
    #[output]
    pub values: Out<Store<MaterialValues>>,
    /// The sim's time when the default scene started.
    #[state]
    start: Option<f64>,
    #[output]
    pub times: Out<Store<SceneTime>>,
    /// The clear colour last given every scene: a new one (the settings
    /// changed) is given again; otherwise a scene keeps the game's.
    #[state]
    given: Option<Vec4>,
}

impl SceneClock {
    /// A clock giving new scenes `clear_color` as their background.
    pub fn new(clear_color: Vec4) -> Self {
        Self { clear_color, ..Self::default() }
    }
}

#[okami_block::block]
impl Block for SceneClock {
    fn process(&mut self, io: &Io) {
        let clock = *io.read(self.clock);
        if io.read(self.new_scene).is_some() || *io.read(self.changed) {
            self.start = None;
        }
        let step = match (self.start, *io.read(self.started)) {
            (_, false) => SimStep { dt: 0.0, time: 0.0, ..clock },
            (None, true) => {
                self.start = Some(clock.time);
                SimStep { dt: 0.0, time: 0.0, ..clock }
            }
            (Some(start), true) => SimStep { time: clock.time - start, ..clock },
        };
        let scenes = io.read(self.scenes);
        let scenes = scenes.view();
        // Played together, the scene's own time: every program's is the same in a tick, and goes
        // back with it.
        let shared = scenes.world().filter(|w| w.role() != Role::Alone && clock.numbered && step.time > 0.0);
        let shared = shared.and_then(|w| w.get::<SceneTime>(w.storage::<ScenePlay>()?.entities().first().copied()?));
        let step = shared.map_or(step, |time| SimStep { time: time.0, ..step });
        *io.write(self.step) = step;
        let recolour = self.given != Some(self.clear_color);
        self.given = Some(self.clear_color);
        let mut set = io.write(self.globals);
        let mut values = io.write(self.values);
        let mut times = io.write(self.times);
        for (root, (prefab, globals, material_values, before, _)) in scenes.iter() {
            if prefab.is_none() && globals.is_none() {
                continue;
            }
            if material_values.is_none() && globals.is_none() {
                values.set(root, MaterialValues::default());
            }
            // Made at the end of the step before: its time 0 then.
            // (One given globals again after losing them starts again.)
            let before = before.filter(|_| globals.is_some()).map_or(0.0, |t| t.0);
            let time = before + f64::from(clock.dt);
            times.set(root, SceneTime(time));
            let clear_color = match globals {
                Some(globals) if !recolour => globals.clear_color,
                _ => self.clear_color,
            };
            // (Its time is the scene's: one the editor showed on the renderer's clock is played.)
            let want = RenderSceneGlobals { time, clear_color, ..Default::default() };
            if globals != Some(&want) {
                set.set(root, want);
            }
        }
    }
}

/// Sends the step to the screen: the sim's End phase.
///
/// Takes this step's delta (what changed in the scene, made by database
/// store) and mails it to the renderer ([`FRAME_DELTA`]), which applies it
/// to its own copy of the scene and draws. Hands database store an emptied
/// delta from Begin to fill next (or, if none has come back, lets it make
/// one), so the same few deltas circulate and nothing is allocated per
/// frame. Before a fixed tick's delta it mails when the tick was
/// ([`TICKS`]), so the renderer can draw between two. Sends nothing for a step that did nothing
/// ([`STEP_KIND`]). Asks for another step ([`SHOULD_LOOP`]).
#[derive(Ports, Default)]
pub struct Publish {
    /// This step's changes to the scene (`RenderSet`). Unlinked: database store
    /// fills it.
    #[input(take)]
    pub render_changes: In<RenderDelta>,
    /// An emptied render delta back from the renderer, to give database store.
    #[input(take, requests = EMPTY_RENDER_DELTA)]
    pub empty_render_delta: In<Option<RenderDelta>>,
    #[input(requests = STEP_KIND)]
    pub kind: In<StepKind>,
    #[input(requests = SIM_CLOCK)]
    pub step: In<SimStep>,
    /// When the tick was, mailed to the renderer before its delta.
    #[outbox(requests = TICKS)]
    pub ticks: Outbox<Tick>,
    /// The render delta, mailed to the renderer.
    #[outbox(requests = FRAME_DELTA)]
    pub render_delta: Outbox<RenderDelta>,
    #[output(initial = true, provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
}

#[okami_block::block]
impl Block for Publish {
    fn process(&mut self, io: &Io) {
        let kind = *io.read(self.kind);
        if kind == StepKind::None {
            return; // nothing happened
        }
        let full = match io.take(self.empty_render_delta) {
            // Database store fills the returned one next step: no allocation.
            Some(empty) => io.replace(self.render_changes, empty),
            // None is back: database store makes one more to circulate.
            None => io.take(self.render_changes),
        };
        if let StepKind::Tick { due, period } = kind {
            let frame = io.read(self.step).index;
            io.send(self.ticks, Tick { frame, due, ready: Instant::now(), period });
        }
        io.send(self.render_delta, full);
    }
}
