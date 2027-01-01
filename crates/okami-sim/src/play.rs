//! **Play** (the scene editor's ▶): the sim's own blocks, stepped when the
//! editor asks, on **the editor's world**, lent to it for the play
//! (docs/design/editor-blocks.md §4), its changes mailed back to the editor
//! instead of to the renderer.
//!
//! ```text
//!  editor ──PLAY: start · view · step { delta } · dump · stop──▶ play (its own thread)
//!  play   Begin  AwaitPlay: sleeps until told; start: the scene's clock from
//!                0 (the editor has put the scene in the world already); stop
//!                despawns what played (all but the editor's own entities
//!                and the scene's globals); a step (or stop) is timed as the
//!                game's are ── SIM_CLOCK; the editor's view ── EDITOR_VIEW;
//!                dump: the world as a scene file, now ── PLAY_DUMP
//!         Parallel  database load, SimParallel (the game's blocks, behaviours,
//!                animations, ...; `follow editor view`), database store:
//!                this step's RenderDelta
//!         End    PlayPublish ──PLAYED: { delta, time, scene camera, dump, stopped }──▶ editor
//! ```
//!
//! The project's sim module adds it when it's `paused` with `play` (the
//! editor's helper sets both): the game's blocks are made as for a game,
//! but nothing runs until the editor says `start`. Its world
//! ([`AwaitPlay::ecs`]) is the one the editor's workstream is built on:
//! from `start` until the stop's step has been sent back, only the play
//! touches it (the editor's Parallel phase is skipped, `RUN_PARALLEL`); the
//! editor only forwards what it hears (input by the window's tags, its
//! view and the steps by mail). Like the sim, deltas circulate: the editor
//! hands each step an emptied one (or none, at first) to be filled.

use okami_block::{In, Inbox, Io, Out, Outbox, Phased, Ports, SHOULD_LOOP, Tag, Waited, Workstream};
use okami_ecs::{
    ComponentRegistry, Dump, Ecs, EcsParallel, EditorOnly, Entity, Query, Prefab, Store, World, WorldTransform,
};
use okami_visual::{Camera, PlacedCamera, RenderDelta, Transform, glam::Mat4, okami_asset::Resource};

use crate::{EMPTY_RENDER_DELTA, GameBlock, SIM_CLOCK, SIM_STEP, START_SCENE, SimParallel, SimSettings, SimStep, StepClock};

/// What the editor tells the play.
// A step's delta is moved, not copied: its size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
pub enum PlayMail {
    /// Play the scene the world holds now (the editor has just placed it):
    /// its time from 0. `exclude`: scenes (by root) the play leaves alone
    /// ([`World::exclude_scenes`]: the scene editor's other tabs, and the
    /// scene as edited, whose copy plays), kept when it stops.
    Start { exclude: Vec<Entity> },
    /// Where the editor looks from now (from the next step on).
    View(EditorView),
    /// Take one step: its delta to fill (emptied, back from the renderer;
    /// `None`: make one).
    Step(Option<RenderDelta>),
    /// Write the played world as a scene file ([`dump_scene`]), as it is
    /// before the next step: sent back with that step
    /// ([`PlayFrame::dump`]).
    Dump,
    /// Throw the played scene away: one more step says so (its delta
    /// despawns it), `stopped`.
    Stop,
}

/// The scene a world holds, as a scene file ([`okami_ecs::dump_world`],
/// with the process's [`ComponentRegistry`]): every entity but the
/// editor's own ([`EditorOnly`]), what brushes on meshes made
/// (made again from those) and those of scenes left out
/// ([`World::exclude_scenes`]); with `only`, only that scene's (by its
/// root). To keep the state a bug left the game in, and load it again.
pub fn dump_scene(world: &World, only: Option<Entity>) -> Dump {
    let registry = ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    okami_ecs::dump_world(world, &registry, |world, e| {
        world.get::<EditorOnly>(e).is_none()
            && world.get::<crate::brush::BrushMade>(e).is_none_or(|made| !made.key.is_of_mesh())
            && !world.is_excluded(e) && only.is_none_or(|root| world.scene_of(e) == root)
    })
}

/// Where the scene editor looks from during Play: its camera (an
/// [`EditorOnly`] entity), and what it shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorView {
    pub camera: Entity,
    pub look: EditorLook,
}

/// What the editor's view shows during Play.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EditorLook {
    /// The editor's camera, placed here (its orbit camera).
    At { camera: Camera, transform: Transform },
    /// Through this camera of the scene's, as the game moves it.
    Through(Entity),
}

/// What a step made, for the editor.
#[derive(Clone)]
pub struct PlayFrame {
    /// What changed in the played world (the renderer's components).
    pub delta: RenderDelta,
    /// The scene's time, in seconds, since it started.
    pub time: f64,
    /// Where the camera looked through is, as the step began (while the
    /// view is a scene camera): for the orbit camera to start from there.
    pub scene_camera: Option<PlacedCamera>,
    /// The world as a scene file, as this step began: a [`PlayMail::Dump`]
    /// came with it.
    pub dump: Option<Dump>,
    /// The play stopped: this delta despawns what it played.
    pub stopped: bool,
}

/// The label of the play workstream.
pub const WORKSTREAM: &str = "play";

/// The editor's mail to the play.
pub const PLAY: Tag<PlayMail> = Tag::named("okami_sim::play");
/// The play's steps, to the editor.
pub const PLAYED: Tag<PlayFrame> = Tag::named("okami_sim::played");
/// From [`AwaitPlay`] to [`PlayPublish`]: whether this step is to be sent
/// (it ran: not woken to shut down), and whether it's the stop's.
const PLAY_STEP: Tag<PlayStep> = Tag::named("okami_sim::play_step");
/// From [`AwaitPlay`]: where the editor looks from ([`FollowEditorView`]).
const EDITOR_VIEW: Tag<Option<EditorView>> = Tag::named("okami_sim::editor_view");
/// From [`FollowEditorView`] to [`PlayPublish`]: the scene camera looked through.
const SCENE_VIEW: Tag<Option<PlacedCamera>> = Tag::named("okami_sim::scene_view");
/// From [`AwaitPlay`] to [`PlayPublish`]: the world dumped, if asked.
const PLAY_DUMP: Tag<Option<Dump>> = Tag::named("okami_sim::play_dump");

#[derive(Debug, Clone, Copy, Default, PartialEq, okami_block::Describe)]
pub struct PlayStep {
    pub send: bool,
    pub stopped: bool,
}

/// The play workstream's root.
pub type PlayRoot = Phased<AwaitPlay, EcsParallel<SimParallel>, PlayPublish>;

/// The play workstream on `ecs` (a world of its own): see the [module
/// docs](self). `parallel` is the sim's, with the game's blocks; made as
/// the game's sim is ([`crate::blocks::build`]), with its own Begin and End,
/// and [`FollowEditorView`].
pub fn play_workstream(settings: &SimSettings, ecs: &Ecs, mut parallel: SimParallel) -> Result<Workstream, okami_block::BuildError> {
    parallel.clear_color = Some(settings.clear_color());
    let parallel = parallel.with_game([GameBlock::new("follow editor view", FollowEditorView::default())]);
    let begin = AwaitPlay::new(settings, ecs.clone())
        .with_editor_blocks(parallel.editor_blocks().to_vec())
        .with_voxel_kinds(parallel.voxels().kinds().map(|k| k.to_string()).collect())
        .with_voxel_icons(parallel.voxels().icons().map(|(k, icon)| (k.to_string(), icon.clone())).collect())
        .with_voxel_sets(parallel.voxels().sets().collect());
    crate::blocks::build(ecs, begin, "await play", parallel, PlayPublish::default())
}

/// The play's Begin: sleeps until the editor says something. `start`
/// starts the clock from 0 ([`StepClock`], the game's): the scene is in
/// the world already, the editor's; `stop` despawns what played (all but
/// the editor's own entities, [`EditorOnly`], and the scene's globals); a
/// `step` (and the stop) runs a step.
#[derive(Ports)]
pub struct AwaitPlay {
    ecs: Ecs,
    max_dt: f32,
    fixed_dt: Option<f32>,
    #[inbox(provides = PLAY)]
    pub mail: Inbox<PlayMail>,
    #[output(provides = SIM_CLOCK)]
    pub step: Out<SimStep>,
    #[output(provides = START_SCENE)]
    pub start: Out<Option<Resource<Prefab>>>,
    #[output(provides = EMPTY_RENDER_DELTA)]
    pub empty_render_delta: Out<Option<RenderDelta>>,
    #[output(provides = PLAY_STEP)]
    pub play: Out<PlayStep>,
    /// Where the editor looks from: the last it said.
    #[output(provides = EDITOR_VIEW)]
    pub view: Out<Option<EditorView>>,
    /// The world as a scene file, if the editor asked.
    #[output(provides = PLAY_DUMP)]
    pub dump: Out<Option<Dump>>,
    /// Off when it was interrupted (shutting down) with no step to take:
    /// the Parallel phase isn't run, so it never touches the world the
    /// editor is using then.
    #[output(initial = true, provides = okami_block::RUN_PARALLEL)]
    pub run_parallel: Out<bool>,
    /// Deltas to fill, the editor's.
    #[state]
    pool: Vec<RenderDelta>,
    #[state]
    clock: StepClock,
    /// The sim blocks the editor runs too, for it to make its own.
    editor_blocks: Vec<crate::BlockFactory>,
    /// The game's voxel brush types.
    voxel_kinds: Vec<String>,
    /// Their icons, for the palette (those that have one).
    voxel_icons: Vec<(String, crate::brush::BrushIcon)>,
    /// The brush sets.
    voxel_sets: Vec<crate::brush::BrushSetInfo>,
}

impl AwaitPlay {
    pub fn new(settings: &SimSettings, ecs: Ecs) -> Self {
        Self {
            ecs,
            max_dt: settings.max_dt,
            fixed_dt: settings.fixed_dt,
            mail: Inbox::default(),
            step: Out::default(),
            start: Out::default(),
            empty_render_delta: Out::default(),
            play: Out::default(),
            view: Out::default(),
            dump: Out::default(),
            run_parallel: Out::default(),
            pool: Vec::new(),
            clock: StepClock::default(),
            editor_blocks: Vec::new(),
            voxel_kinds: Vec::new(),
            voxel_icons: Vec::new(),
            voxel_sets: Vec::new(),
        }
    }

    fn with_voxel_kinds(mut self, kinds: Vec<String>) -> Self {
        self.voxel_kinds = kinds;
        self
    }

    /// The game's voxel brush types: what the scene editor paints with.
    pub fn voxel_kinds(&self) -> &[String] {
        &self.voxel_kinds
    }

    fn with_voxel_icons(mut self, icons: Vec<(String, crate::brush::BrushIcon)>) -> Self {
        self.voxel_icons = icons;
        self
    }

    /// The brush types' icons: the scene editor's palette.
    pub fn voxel_icons(&self) -> &[(String, crate::brush::BrushIcon)] {
        &self.voxel_icons
    }

    fn with_voxel_sets(mut self, sets: Vec<crate::brush::BrushSetInfo>) -> Self {
        self.voxel_sets = sets;
        self
    }

    /// The game's brush sets (for the editor's palette and paint tool).
    pub fn voxel_sets(&self) -> &[crate::brush::BrushSetInfo] {
        &self.voxel_sets
    }

    fn with_editor_blocks(mut self, blocks: Vec<crate::BlockFactory>) -> Self {
        self.editor_blocks = blocks;
        self
    }

    /// The sim blocks that run in the scene editor too ([`Block::in_editor`](okami_block::Block::in_editor):
    /// okami's voxel brushes, the game's that show the scene): the editor
    /// makes its own, so what's edited looks as it will when played.
    pub fn editor_blocks(&self) -> &[crate::BlockFactory] {
        &self.editor_blocks
    }

    /// The world it plays in: the editor's.
    pub fn ecs(&self) -> &Ecs {
        &self.ecs
    }

    /// Everything played away: every entity but the editor's own and
    /// those of the scenes left out (the edited scene among them, which the
    /// editor shows again). They stay left out for the stop's
    /// step; the editor lets them in again once it has the world back.
    fn clear(&mut self) {
        let mut world = self.ecs.world_mut();
        let kept = |world: &okami_ecs::World, e: Entity| world.get::<EditorOnly>(e).is_some() || world.is_excluded(e);
        let gone: Vec<Entity> = world.entities().filter(|&e| !kept(&world, e)).collect();
        for entity in gone {
            world.despawn(entity);
        }
    }
}

#[okami_block::block]
impl okami_block::Block for AwaitPlay {
    fn process(&mut self, io: &Io) {
        *io.write(self.play) = PlayStep::default();
        *io.write(self.run_parallel) = true;
        *io.write(self.empty_render_delta) = None;
        *io.write(self.start) = None;
        *io.write(self.dump) = None;
        let (mut steps, mut stopped) = (0usize, false);
        while steps == 0 && !stopped {
            if io.wait(self.mail, None) == Waited::Interrupted {
                // Shutting down: no step to send, nor a Parallel phase to run.
                *io.write(self.run_parallel) = false;
                return;
            }
            for mail in io.receive(self.mail) {
                match mail {
                    PlayMail::Start { exclude } => {
                        // Between steps: the world is only the play's.
                        self.ecs.world_mut().exclude_scenes(exclude);
                        self.clock.restart();
                        *io.write(self.view) = None;
                    }
                    PlayMail::View(view) => *io.write(self.view) = Some(view),
                    // Between steps: the world is still, and only the play's.
                    PlayMail::Dump => *io.write(self.dump) = Some(dump_scene(&self.ecs.world(), None)),
                    PlayMail::Step(delta) => {
                        self.pool.extend(delta);
                        steps += 1;
                    }
                    PlayMail::Stop => {
                        self.clear();
                        // The editor's camera is looked through again: no view to follow.
                        *io.write(self.view) = None;
                        stopped = true;
                    }
                }
            }
        }
        *io.write(self.empty_render_delta) = self.pool.pop();
        *io.write(self.step) = self.clock.tick(self.max_dt, self.fixed_dt);
        *io.write(self.play) = PlayStep { send: true, stopped };
    }
}

/// Every camera: its lens, and where it is.
type Cameras = Query<(Camera, Option<WorldTransform>, Option<Transform>, Option<okami_visual::View>, Option<okami_visual::Presented>)>;

/// The scene editor's view during Play, in the played world: the editor's
/// camera (the one with the [`View`](okami_visual::View), showing the
/// played scene) placed where the editor says (its orbit camera); or,
/// looking through a camera of the scene's, given that one's lens and
/// placement (where the game moved it, as the step began), and where it is
/// sent back ([`PlayFrame::scene_camera`]). Writes only what differs from
/// the world.
#[derive(Ports, Default)]
pub struct FollowEditorView {
    #[input(requests = EDITOR_VIEW)]
    pub view: In<Option<EditorView>>,
    #[input]
    pub cameras: In<Cameras>,
    #[output]
    pub lens: Out<Store<Camera>>,
    #[output]
    pub transform: Out<Store<Transform>>,
    #[output(provides = SCENE_VIEW)]
    pub scene_view: Out<Option<PlacedCamera>>,
}

#[okami_block::block]
impl okami_block::Block for FollowEditorView {
    fn process(&mut self, io: &Io) {
        *io.write(self.scene_view) = None;
        let Some(EditorView { camera: editor, look }) = *io.read(self.view) else { return };
        let cameras = io.read(self.cameras);
        let cameras = cameras.view();
        let (lens, transform) = match look {
            EditorLook::At { camera, transform } => (camera, transform),
            EditorLook::Through(scene) => {
                // The one the game itself looks through, if it chose
                // (`Presented`: a behaviour's `set_camera`; `View`: a player's own),
                // as in its window.
                let others = || cameras.iter().filter(|(e, _)| *e != editor);
                let presented = others().find(|(_, (.., presented))| presented.is_some());
                let viewed = || others().find(|(_, (_, _, _, view, _))| view.is_some_and(|v| v.target == okami_visual::MAIN_TARGET));
                let scene = presented.or_else(viewed).map_or(scene, |(e, _)| e);
                let Some((camera, world, ..)) = cameras.get(scene) else { return };
                let matrix = world.map_or(Mat4::IDENTITY, |w| w.matrix());
                *io.write(self.scene_view) = Some(PlacedCamera::new(*camera, matrix));
                let (scale, rotation, translation) = matrix.to_scale_rotation_translation();
                (*camera, Transform { translation, rotation, scale })
            }
        };
        if let Some((now, _, placed, ..)) = cameras.get(editor) {
            if *now != lens {
                io.write(self.lens).set(editor, lens);
            }
            if placed != Some(&transform) {
                io.write(self.transform).set(editor, transform);
            }
        }
    }
}

/// The play's End: mails the step's delta (what changed in the played
/// world) to the editor, with the scene's time, giving database store the
/// editor's emptied delta to fill next. Keeps the workstream looping.
#[derive(Ports, Default)]
pub struct PlayPublish {
    /// This step's changes. Unlinked: database store fills it.
    #[input(take)]
    pub render_changes: In<RenderDelta>,
    #[input(take, requests = EMPTY_RENDER_DELTA)]
    pub empty_render_delta: In<Option<RenderDelta>>,
    #[input(requests = PLAY_STEP)]
    pub play: In<PlayStep>,
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input(requests = SCENE_VIEW)]
    pub scene_view: In<Option<PlacedCamera>>,
    #[input(take, requests = PLAY_DUMP)]
    pub dump: In<Option<Dump>>,
    #[outbox(requests = PLAYED)]
    pub played: Outbox<PlayFrame>,
    #[output(initial = true, provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
}

#[okami_block::block]
impl okami_block::Block for PlayPublish {
    fn process(&mut self, io: &Io) {
        let play = *io.read(self.play);
        if !play.send {
            return; // woken to shut down
        }
        let delta = match io.take(self.empty_render_delta) {
            Some(empty) => io.replace(self.render_changes, empty),
            None => io.take(self.render_changes),
        };
        let time = io.read(self.step).time;
        let scene_camera = *io.read(self.scene_view);
        let dump = io.take(self.dump);
        io.send(self.played, PlayFrame { delta, time, scene_camera, dump, stopped: play.stopped });
    }
}
