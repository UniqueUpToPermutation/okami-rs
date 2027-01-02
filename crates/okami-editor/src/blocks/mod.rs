//! The **editor** workstream: an ECS workstream like the sim's, with the
//! scene editor's blocks instead of the game's (docs/design/editor-blocks.md).
//!
//! ```text
//!  vscode-link ──SceneCommand──▶ editor (Phased)
//!   begin     await editor: sleeps until a command, a frame drawn, a play's
//!                           step or a frame due; paces frames; Play's phases
//!                           (▶, ■); skips Parallel while the play has the world
//!             hello         `ready` first; `config` → the renderer's live settings;
//!                           `visualizers` → the renderer, the play and `visualize`
//!             viewport size `resize`: the frames' size from the next frame on
//!             play view     the view during Play (orbit, through) → mailed to the play
//!             to game       the viewport's input during Play, the game's (window tags)
//!   parallel  database load
//!             scene uploader  nested scenes content loaded (the sim's)
//!             scene files     `load_file`, `reload`: a scene's file read
//!             apply edits     the only one that changes what the scene is: edits, undo,
//!                             redo → what differs, on the entities there are
//!             ask generators  the scenes as they are ──▶ generate, if changed
//!             save scene      `save`, `backup`: into the file, its comments kept
//!             describe scene  tells VS Code what the scene is, then what changed
//!             gizmo           W/E/T, G/R/S, snapping, the pointer on the gizmo → Transforms;
//!                             `moving`/`moved`; drawn on top
//!             view            the orbit camera (turn, pan, zoom, Home, through) →
//!                             the editor's camera; clicks and drops → a pick
//!                             (painting: left presses and drags are `paint`'s)
//!             pane cameras    the renderer's views of each tab: one, or four
//!                             (split), a camera and a target each; wireframes
//!             paint           the painting tool (B): a voxel grid's cells painted
//!                             where clicked or dragged → the grid; `voxels_painted`
//!             sculpt          brush mode on a terrain: strokes → the renderer, their heights
//!                             back → an edit; each terrain's heights as its scene has them
//!             pick            a pick asked of the renderer with a frame; what it picked
//!             selection       `select` and picks → `Selected` on the file's entities
//!             hover           `hover` (the Scene panel's row under the pointer) → `Hovered`
//!             playhead        tracks at the playhead, or a state machine's preview
//!             hear timeline   the sounds at the playhead, played or dragged ──▶ audio scene
//!             waveforms       how the scene's sounds look, for the Timeline
//!             icons           sprites for EditorIcons, lights and cameras
//!             outline         boxes round what's selected and hovered
//!             visualize       nav graphs and colliders (VS Code's Debugging tab)
//!             frame drawing   the step's debug drawing, for the frame
//!             collect events  the blocks' events, for `say`
//!             propagate transforms (late: the sim's)
//!             database store  prefabs expanded; the step's RenderDelta
//!   end       publish frame: when a frame is due, the drawing, a pick and the
//!                            delta (the play's steps' too) ──▶ render; Play's
//!                            start, view, steps, stop ──▶ play
//!             say            the step's events ──▶ vscode-link
//!             send frame     the frame drawn (its panes put together) ──▶ encode
//!  render (its own thread) … Readback ──Image──▶ await editor;  AwaitDeltas ──DRAWN──▶ publish frame;
//!             IdPass ──PICKED──▶ pick
//!  generate (its own thread): outputs of generators that read an open scene, made
//!             again from it ──MadeAgain──▶ await editor
//!  play (the sim's) ──PLAYED──▶ await editor, on the editor's own world
//! ```
//!
//! **During Play the world is the play's, and the editor forwards** (§4):
//! on ▶ the scene is placed as the game places it, beside the edited one
//! (which stands aside: not drawn, left out of the play), and once it's in
//! the world the play starts on it. From then until the stop's step has come back,
//! the editor's Parallel phase is skipped (`RUN_PARALLEL`): nothing of the
//! editor's touches the world. Begin and End still run: the viewport's
//! input goes to the game, the view (orbiting, or through the scene's
//! camera) and the steps to the play by mail, the play's deltas and the
//! frames on. On ■ the play clears what it played and the editor shows
//! the edited scene again, as it was.
//!
//! **One frame is drawn at a time:** a delta goes to the renderer only once
//! the last frame came back. **Paced by change:** 60 frames a second for 2
//! s after any command (what a text names may still be loading), then 2 a
//! second; never more than two waiting to be shown.

use std::collections::HashMap;

mod await_editor;
mod elements;
mod focus;
mod generate;
mod gizmo;
mod hear_timeline;
mod hello;
mod hide_made;
mod hover;
mod icons;
mod outline;
mod panes;
mod effects;
mod made_list;
mod paint;
mod pick;
mod play_view;
mod playhead;
mod publish;
mod say;
mod apply_edits;
mod describe_scene;
mod scene_files;
mod tool_edits;
mod sculpt;
mod selection;
mod tabs;
mod to_game;
mod view;
mod waveforms;
mod visualize;

use okami_block::{Block, Child, LateScope, Linker, Ports, Registrar, Tag};
use okami_sim::play::EditorView;
use okami_visual::PlacedCamera;
use okami_engine::Controllers;
use okami_ecs::{Component, Entity, PropagateTransforms, Query, PrefabIndex, PrefabUploader};
use okami_preview::viewport::Viewport;
use okami_protocol::scene::{ComponentText, MadeRef, Pointer, TabCommand, TabEvent};
use okami_sim::brush::{BrushMade, MadeKey};
use okami_sim::play::PlayFrame;
use okami_visual::{DebugDraw, PickRequest, glam::{Vec2, Vec3}, okami_asset::import::LoadContext};

pub use await_editor::{AwaitEditor, Pace, TabPace};
pub use elements::{Elements, ElementsState};
pub use generate::{AskGenerators, GenerateHandles, MadeAgain, OpenScenes, add_generators};
pub use gizmo::{GizmoBlock, GizmoState};
pub use hear_timeline::HearTimeline;
pub use hello::Hello;
pub use hide_made::{HideMade, HideMadeState};
pub use icons::Icons;
pub use hover::{HoverBlock, HoverState};
pub use outline::Outline;
pub use effects::{EffectSettings, EffectSettingsState};
pub use made_list::{MadeList, MadeListState};
pub use paint::{Paint, PaintState};
pub use panes::{PaneCamera, PaneCameras, PaneRouter, Panes, SIDES, compose, layout, pane_target, tab_of_target};
pub use pick::{Pick, PickState};
pub use play_view::PlayView;
pub use playhead::{Playhead, PlayheadState};
pub use publish::PublishFrame;
pub use sculpt::{Sculpt, SculptState, StrokeDone};
pub use say::{CollectEvents, FrameDrawing, Say, SendFrame, ViewportSize};
pub use apply_edits::{ApplyEdits, EditedRoot, EditedSceneState};
pub use describe_scene::{DescribeScene, ToldState};
pub use tool_edits::{ToolEdits, ToolEditsState};
pub use scene_files::{SaveScene, SceneFileState, SceneFiles};
pub use selection::{SelectionBlock, SelectionState};
pub use tabs::{EditorTab, PerTab, Play, Tabs, TabsBlock, commands_for, in_scene, other_tabs, tab_scene, tab_view};
pub use to_game::ToGame;
pub use view::{View, ViewState};
pub use visualize::Visualize;
pub use waveforms::{Waveforms, WaveformsState};

use crate::{Image, camera::OrbitCamera, scene::SceneModel};

/// [`AwaitEditor`] → the Parallel blocks: this step's commands, each
/// with its tab (not `frame` or `quit`).
pub const COMMANDS: Tag<Vec<TabCommand>> = Tag::named("okami_editor::commands");
/// A frame is asked of the renderer this step.
pub const FRAME_DUE: Tag<bool> = Tag::named("okami_editor::frame_due");
/// The tabs whose frame it is, when one is asked.
pub const FRAME_TABS: Tag<Vec<String>> = Tag::named("okami_editor::frame_tabs");
/// The tabs' frames that came back, to be sent (each naming its target).
pub const DRAWN_FRAME: Tag<Vec<Image>> = Tag::named("okami_editor::drawn_frame");
/// What generators made again from the scenes being edited ([`MadeAgain`]),
/// from [`AwaitEditor`] to `apply edits`.
pub const MADE_AGAIN: Tag<Vec<MadeAgain>> = Tag::named("okami_editor::made_again");
/// Where Play is, and which tab plays ([`Play`]).
pub const PLAY_PHASE: Tag<Play> = Tag::named("okami_editor::play_phase");
/// The play's steps that came back since the last step, for the next frame.
pub const PLAYED_FRAMES: Tag<Vec<PlayFrame>> = Tag::named("okami_editor::played_frames");
/// Where the scene's camera looked through was in the play's last step
/// that said (for `play view`).
pub const PLAYED_CAMERA: Tag<Option<PlacedCamera>> = Tag::named("okami_editor::played_camera");
/// [`AwaitEditor`]'s own events (Play's).
pub const BEGIN_EVENTS: Tag<Vec<TabEvent>> = Tag::named("okami_editor::begin_events");
/// Each tab's view's size now, by its id (split, the pane the pointer is in;
/// `resize` counts from the next frame).
pub const SIZE: Tag<HashMap<String, (u32, u32)>> = Tag::named("okami_editor::size");
/// Each tab's view ([`Panes`]), by its id: from one side, or split into panes.
pub const PANES: Tag<HashMap<String, Panes>> = Tag::named("okami_editor::panes");
/// Where each tab's scene is seen from, from each of the [`SIDES`], from `view`.
pub const PANE_VIEWS: Tag<PerTab<[PlacedCamera; 4]>> = Tag::named("okami_editor::pane_views");
/// The roots tabs show from this step on, from `apply edits` to `pane cameras`.
pub const SHOWN: Tag<PerTab<Entity>> = Tag::named("okami_editor::shown");
/// Each tab's edited scene ([`Edited`]).
pub const EDITED: Tag<PerTab<Edited>> = Tag::named("okami_editor::edited");
/// The scenes read from their files this step ([`SceneRead`]), each tab's,
/// from `scene files` to `apply edits`.
pub const SCENE_READ: Tag<PerTab<SceneRead>> = Tag::named("okami_editor::scene_read");
/// Each tab's scene as it is now ([`SceneSaid`]), for `save scene` and `describe scene`.
pub const SCENE_SAID: Tag<PerTab<SceneSaid>> = Tag::named("okami_editor::scene_said");
/// The entities whose sprite is an editor's icon ([`Icons`]).
pub const ICONS: Tag<std::collections::HashSet<okami_ecs::Entity>> = Tag::named("okami_editor::icons");
/// The pointer events the gizmo didn't take, for the view, each tab's.
pub const POINTER_LEFT: Tag<PerTab<Vec<Pointer>>> = Tag::named("okami_editor::pointer_left");
/// A pick to ask of the renderer ([`PickAsk`]), from the view, each tab's.
pub const PICK_ASK: Tag<PerTab<PickAsk>> = Tag::named("okami_editor::pick_ask");

/// Geometry edit's left press, a click or a box ([`ElementAsk`]), from the
/// view, for `elements`, each tab's.
pub const ELEMENT_ASK: Tag<PerTab<ElementAsk>> = Tag::named("okami_editor::element_ask");
/// The CSG elements a click or a box picked ([`ElementPick`]), for the
/// selection, each tab's.
pub const ELEMENT_PICKED: Tag<PerTab<ElementPick>> = Tag::named("okami_editor::element_picked");

/// What a click picked (the file's entity, whether it toggles), for the
/// selection, each tab's.
pub const PICKED_FILE: Tag<PerTab<PickedFile>> = Tag::named("okami_editor::picked_file");
/// How far away what's drawn is, asked with this frame's delta (the view's).
pub const DEPTH_REQUEST: Tag<Vec<okami_visual::DepthRequest>> = Tag::named("okami_editor::depth_request");
/// The pick requests to mail with this frame's delta (each naming its tab's target).
pub const PICK_REQUEST: Tag<Vec<PickRequest>> = Tag::named("okami_editor::pick_request");
/// The heightmaps and paint written into the content folder, as written, by path:
/// content has them as they were ([`SaveScene`]).
pub const SAVED_PICTURES: Tag<HashMap<String, crate::pictures::Picture>> = Tag::named("okami_editor::saved_pictures");
/// The terrains whose textures `apply edits` set this step, as the scene has them: `sculpt`
/// leaves those alone till the next.
pub const TEXTURES_SET: Tag<Vec<Entity>> = Tag::named("okami_editor::textures_set");
/// The view, from `view` to `play view` as the play starts (mail).
pub const VIEW_HANDOVER: Tag<ViewHandover> = Tag::named("okami_editor::view_handover");
/// Where the view was during Play, for `view` once it has stopped.
pub const PLAYED_VIEW: Tag<Option<PlayedView>> = Tag::named("okami_editor::played_view");
/// What the view shows during Play, if it changed: mailed to the play.
pub const PLAY_VIEW: Tag<Option<EditorView>> = Tag::named("okami_editor::play_view");
/// During Play: the pointer's events that are the game's, in order, and
/// where it lost the pointer (the view left the scene's camera).
pub const GAME_POINTER: Tag<Vec<GamePointer>> = Tag::named("okami_editor::game_pointer");
/// `play view`'s events.
pub const PLAY_EVENTS: Tag<Vec<TabEvent>> = Tag::named("okami_editor::play_events");
/// `hello`'s events (in Begin).
pub const HELLO_EVENTS: Tag<Vec<TabEvent>> = Tag::named("okami_editor::hello_events");
/// The debug visualizers turned on now (VS Code's Debugging tab), from `hello`.
pub const SHOWN_VISUALIZERS: Tag<okami_engine::visualizers::Visualizers> = Tag::named("okami_editor::shown_visualizers");
/// The Parallel blocks' events, collected.
pub const EDIT_EVENTS: Tag<Vec<TabEvent>> = Tag::named("okami_editor::edit_events");
/// Those of them that say what a tool did to the scene.
pub const TOOLS_DID: Tag<Vec<TabEvent>> = Tag::named("okami_editor::tools_did");
/// Ask the play for a step this step (mailed by End).
pub const STEP_PLAY: Tag<bool> = Tag::named("okami_editor::step_play");
/// From `await editor` to `publish frame`: mail the play a dump this step.
pub const DUMP_PLAY: Tag<bool> = Tag::named("okami_editor::dump_play");
/// The step's debug drawing, collected, for the frame.
pub const FRAME_DRAW: Tag<DebugDraw> = Tag::named("okami_editor::frame_draw");

/// Where Play is, step by step (said by [`AwaitEditor`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlayPhase {
    /// Editing.
    #[default]
    Off,
    /// ▶ this step: the scene is placed for the play, the edited one aside.
    Starting,
    /// The play's scene is in the world: the view finds its camera;
    /// after this step's database store, the play is told to start.
    Handing,
    /// Playing: the world is the play's (the editor's Parallel phase is skipped).
    On,
    /// ■ this step: the play is told to stop (after this step).
    StopAsked,
    /// Waiting for the play's last step (the world is the play's until it's back).
    Stopping,
    /// The play has stopped: the world is the editor's again; the edited
    /// scene is shown again.
    Stopped,
}

impl PlayPhase {
    /// Whether the world is the play's this step: the editor's Parallel
    /// phase is skipped.
    pub fn away(self) -> bool {
        matches!(self, PlayPhase::On | PlayPhase::StopAsked | PlayPhase::Stopping)
    }

    /// Whether the scene is playing, or about to (edits wait).
    pub fn playing(self) -> bool {
        !matches!(self, PlayPhase::Off)
    }
}

/// A scene read from its file ([`SceneFiles`]).
#[derive(Debug, Clone)]
pub struct SceneRead {
    /// Its path in the content folder.
    pub path: Option<String>,
    pub scene: SceneModel,
    /// Edits VS Code kept that weren't saved (a backup): the scene as it was.
    pub unsaved: Option<SceneModel>,
    /// The file open already, changed on disk.
    pub reload: bool,
}

/// A scene as `apply edits` left it.
#[derive(Debug, Clone)]
pub struct SceneSaid {
    pub scene: std::sync::Arc<SceneModel>,
    /// The edit it's at ([`EditHistory::at`](crate::scene::EditHistory::at)).
    pub step: Option<u64>,
    /// Opened this step.
    pub opened: bool,
}

/// The edited scene: its root (the entity its top ones are under, once
/// it's in the world), what its entities' numbers are below, and which of
/// the tab's roots it is (another when a scene is opened, and for Play).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Edited {
    pub root: Option<Entity>,
    pub entities: usize,
    pub generation: u64,
}

/// The file's entities that are [`Scene2D`](okami_sim::Scene2D)s.
pub type Scenes2D = Query<(okami_sim::Scene2D, PrefabIndex)>;

impl Edited {
    /// Whether the file is a 2D scene: one of its own entities has a
    /// [`Scene2D`](okami_sim::Scene2D) (its top one, as written; a scene
    /// nested in it doesn't make it 2D). The view is flat, the gizmo too.
    pub fn is_2d(&self, scenes: &Scenes2D) -> bool {
        let Some(root) = self.root else { return false };
        scenes.view().iter().any(|(_, (_, at))| at.instance == root && (at.index as usize) < self.entities)
    }

    /// The scene's entity `index` (its `SceneId`) in the world, among `entities` (a query of
    /// every entity's [`PrefabIndex`]).
    pub fn entity(&self, entities: &Query<(PrefabIndex,)>, index: usize) -> Option<Entity> {
        let root = self.root?;
        let view = entities.view();
        let found = view.iter().find(|(_, (at,))| at.instance == root && at.index as usize == index).map(|(e, _)| e);
        found.filter(|_| index < self.entities)
    }

    /// The file's entity `entity` is or is part of (an entity of a scene
    /// nested in it: the file's entity holding it).
    pub fn file_index(
        &self,
        entities: &Query<(PrefabIndex,)>,
        parents: &Query<(okami_ecs::Parent,)>,
        entity: Option<Entity>,
    ) -> Option<usize> {
        let root = self.root?;
        let (entities, parents) = (entities.view(), parents.view());
        let mut at = entity;
        loop {
            let entity = at?;
            if let Some((index,)) = entities.get(entity)
                && index.instance == root
                && (index.index as usize) < self.entities
            {
                return Some(index.index as usize);
            }
            at = parents.get(entity).map(|(p,)| p.get());
        }
    }
}

/// What the view asks the renderer to pick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PickAsk {
    /// A click at this pixel: select what's there (`toggle`: Ctrl/Cmd held,
    /// added to the selection or taken out). `ray`: the world ray through
    /// it (origin, direction), to find the face of a CSG object hit.
    Click { x: u32, y: u32, toggle: bool, ray: Option<(Vec3, Vec3)> },
    /// Something dropped at this pixel, landing at `point`: say what's under it.
    Place { x: u32, y: u32, point: Vec3, ray: Option<(Vec3, Vec3)> },
}

/// What geometry edit's left press did (brush mode on a CSG object), from
/// the view to `elements`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ElementAsk {
    /// A click at this pixel (`toggle`: Ctrl/Cmd held, added to the
    /// elements selected or taken out).
    Click { x: f32, y: f32, toggle: bool },
    /// A box dragged from pixel `from` to `to`, selecting `how`; `done`:
    /// released (select what it touches), else still dragged (drawn).
    Box { from: Vec2, to: Vec2, how: ElementHow, done: bool },
    /// The drag left the viewport: no box.
    Cancel,
}

/// How an [`ElementPick`]'s elements change the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementHow {
    /// They are the selection (a click, a box).
    Replace,
    /// Each added, or taken out if it's in (a Ctrl/Cmd click).
    Toggle,
    /// Added (a Ctrl/Cmd box).
    Add,
    /// Taken out (a Ctrl/Cmd+Alt box).
    Remove,
}

/// What an [`ElementAsk`] picked: the vertices, edges or faces there (a
/// click's one, or none: nothing of the object), and how they change the
/// selection.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementPick {
    pub elements: Vec<okami_protocol::scene::CsgElement>,
    pub how: ElementHow,
}

/// The view as `view` hands it to `play view` when the play starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewHandover {
    /// The editor's camera.
    pub camera: Entity,
    pub orbit: OrbitCamera,
    pub through: bool,
    /// The scene's camera, and where it was.
    pub scene_camera: Option<(Entity, PlacedCamera)>,
}

/// The pointer, for the played game: an event of its own, or the pointer
/// went back to the editor (what's held is let go).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GamePointer {
    Event(Pointer),
    /// The mouse moved this far, the game having the cursor.
    Motion { dx: f32, dy: f32 },
    Lost,
}

/// Where the view was during Play.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayedView {
    pub orbit: OrbitCamera,
    pub through: bool,
}

/// What a click picked: the file's entity, or an entity a brush made
/// (`made`; `entity` its grid's); on a CSG object, the primitive and the
/// face of it (`face`) the click hit.
#[derive(Debug, Clone, PartialEq)]
pub struct PickedFile {
    pub entity: Option<usize>,
    pub toggle: bool,
    pub made: Option<MadeRef>,
    pub face: Option<String>,
}

/// How the protocol names `made` (an entity a brush made): its grid's
/// place in the edited file, and what an override of it names. None if
/// its grid isn't the file's, or it's a mesh (what brushes on those make isn't
/// overridden).
pub fn made_ref(edited: &Edited, indices: &Query<(PrefabIndex,)>, made: &BrushMade) -> Option<MadeRef> {
    let root = edited.root?;
    let at = *indices.view().get(made.grid)?.0;
    let grid = at.index as usize;
    if at.instance != root || grid >= edited.entities {
        return None;
    }
    let mut point = None;
    let (cell, chunk, generator) = match &made.key {
        MadeKey::PointId { id } => {
            point = Some(*id);
            (None, None, None)
        }
        MadeKey::Cell(cell) => (Some(cell.to_array().to_vec()), None, None),
        MadeKey::Pixel(cell) => (Some(cell.to_array().to_vec()), None, None),
        MadeKey::Chunk { generator, chunk } => (None, Some(chunk.to_array().to_vec()), Some(generator.to_string())),
        MadeKey::PixelChunk { generator, chunk } => (None, Some(chunk.to_array().to_vec()), Some(generator.to_string())),
        MadeKey::Face { .. } | MadeKey::AllFaces { .. } | MadeKey::Point { .. } | MadeKey::Edge { .. } => return None,
    };
    Some(MadeRef { grid, cell, chunk, generator, point, name: made.name.clone() })
}

/// The entity a brush made that `made` names, in the world now (made
/// again since: another entity, found by its grid, key and name).
pub fn made_entity(edited: &Edited, indices: &Query<(PrefabIndex,)>, mades: &Query<(BrushMade,)>, made: &MadeRef) -> Option<Entity> {
    let grid = edited.entity(indices, made.grid)?;
    let view = mades.view();
    let found = view.iter().find(|(_, (m,))| m.grid == grid && made_ref(edited, indices, m).as_ref() == Some(made));
    found.map(|(e, _)| e)
}

/// `entity`'s components a file can hold, as a file writes them (the
/// registry's writers: what a dump writes).
pub fn component_texts(world: &okami_ecs::World, entity: Entity) -> Vec<ComponentText> {
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
    let mut texts = Vec::new();
    for (name, write) in registry.writers() {
        let Some(Ok(toml::Value::Table(table))) = write(world, entity) else { continue };
        texts.push(ComponentText { name: name.to_owned(), text: component_lines(&table) });
    }
    texts
}

/// A component's values, a line each.
fn component_lines(table: &toml::Table) -> String {
    let lines: Vec<String> = table.iter().map(|(key, value)| format!("{key} = {}", crate::toml_text(value))).collect();
    lines.join("\n")
}

/// On the file's entities that are selected: the active one's (the
/// gizmo's) is `active`; on the active one, a CSG primitive, the number
/// of its face that's selected too (`face`, outlined). Written by
/// [`SelectionBlock`]; the editor's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selected {
    pub active: bool,
    pub face: Option<u32>,
}

impl Component for Selected {}

/// On what the pointer is over in the Scene panel (outlined). Written by
/// [`HoverBlock`]; the editor's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Hovered;

impl Component for Hovered {}

/// What the editor's Parallel phase is made with.
pub struct EditorParts {
    pub load: LoadContext,
    /// The sim blocks that run in the editor too (`Block::in_editor`:
    /// okami's voxel brushes, the game's that show the scene), each made
    /// here as the sim makes its own.
    pub sim_blocks: Vec<okami_sim::BlockFactory>,
    /// The game's brush sets, for the paint tool.
    pub voxel_sets: Vec<okami_protocol::scene::VoxelSet>,
    /// Whether the program plays sounds (it has the `audio` module): the
    /// Timeline's are heard.
    pub sounds: bool,
    /// Whether lights, cameras, grids and `EditorIcon`s get their icons
    /// (not in scene thumbnails).
    pub icons: bool,
    /// The project's layers: the gizmo and outlines are drawn in what they're
    /// on's ([`okami_visual::Layer`]).
    pub layers: okami_visual::Layers,
    /// The edited scene's background: its root's [`RenderSceneGlobals`](okami_visual::RenderSceneGlobals).
    pub clear_color: glam::Vec4,
    /// The project's content folder: heightmaps are written there.
    pub content: std::path::PathBuf,
}

/// The editor workstream's Parallel phase: see the [module docs](self).
#[derive(okami_block::BlockDoc)]
pub struct EditorParallel {
    parts: Option<EditorParts>,
    pub tabs: Child<TabsBlock>,
    pub scene_uploader: Child<PrefabUploader>,
    pub scene_files: Child<SceneFiles>,
    pub apply_edits: Child<ApplyEdits>,
    pub ask_generators: Child<AskGenerators>,
    pub save_scene: Child<SaveScene>,
    pub describe_scene: Child<DescribeScene>,
    pub gizmo: Child<GizmoBlock>,
    pub view: Child<View>,
    pub pane_cameras: Child<PaneCameras>,
    pub paint: Child<Paint>,
    pub sculpt: Child<Sculpt>,
    pub hide_made: Child<HideMade>,
    pub made_list: Child<MadeList>,
    pub effects: Child<EffectSettings>,
    pub pick: Child<Pick>,
    pub selection: Child<SelectionBlock>,
    pub hover: Child<HoverBlock>,
    pub elements: Child<Elements>,
    pub playhead: Child<Playhead>,
    pub waveforms: Child<Waveforms>,
    pub icons: Child<Icons>,
    pub outline: Child<Outline>,
    pub visualize: Child<Visualize>,
    pub frame_drawing: Child<FrameDrawing>,
    pub collect_events: Child<CollectEvents>,
    pub tool_edits: Child<ToolEdits>,
    pub propagate_transforms: Child<PropagateTransforms>,
}

impl EditorParallel {
    pub fn new(parts: EditorParts) -> Self {
        Self {
            parts: Some(parts),
            tabs: Child::default(),
            scene_uploader: Child::default(),
            scene_files: Child::default(),
            apply_edits: Child::default(),
            ask_generators: Child::default(),
            save_scene: Child::default(),
            describe_scene: Child::default(),
            gizmo: Child::default(),
            view: Child::default(),
            pane_cameras: Child::default(),
            paint: Child::default(),
            sculpt: Child::default(),
            hide_made: Child::default(),
            made_list: Child::default(),
            effects: Child::default(),
            pick: Child::default(),
            selection: Child::default(),
            hover: Child::default(),
            elements: Child::default(),
            playhead: Child::default(),
            waveforms: Child::default(),
            icons: Child::default(),
            outline: Child::default(),
            visualize: Child::default(),
            frame_drawing: Child::default(),
            collect_events: Child::default(),
            tool_edits: Child::default(),
            propagate_transforms: Child::default(),
        }
    }
}

impl Ports for EditorParallel {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for EditorParallel {
    fn register(&mut self, r: &mut Registrar) {
        // Registered once per build (the parts move into the blocks).
        let Some(parts) = self.parts.take() else { return };
        let icons = if parts.icons { okami_preview::icons::EditorIcons::new(&parts.load) } else { None };
        self.tabs = r.child("tabs", TabsBlock::default());
        self.scene_uploader = r.child("scene uploader", PrefabUploader::default());
        self.scene_files = r.child("scene files", SceneFiles::new(parts.content.clone()));
        self.apply_edits = r.child("apply edits", ApplyEdits::new(parts.load.clone(), parts.clear_color));
        self.ask_generators = r.child("ask generators", AskGenerators::default());
        self.save_scene = r.child("save scene", SaveScene::new(parts.content.clone()));
        self.describe_scene = r.child("describe scene", DescribeScene::default());
        self.gizmo = r.child("gizmo", GizmoBlock::new(parts.layers.clone()));
        self.view = r.child("view", View::default());
        self.pane_cameras = r.child("pane cameras", PaneCameras::default());
        self.paint = r.child("paint", Paint::new(parts.voxel_sets.clone(), Some(parts.load.clone())));
        self.sculpt = r.child("sculpt", Sculpt::new(parts.content.clone()));
        self.hide_made = r.child("hide made", HideMade::default());
        self.made_list = r.child("made list", MadeList::default());
        self.effects = r.child("effects", EffectSettings::default());
        self.pick = r.child("pick", Pick::default());
        self.elements = r.child("elements", Elements::default());
        self.selection = r.child("selection", SelectionBlock::default());
        self.hover = r.child("hover", HoverBlock::default());
        self.playhead = r.child("playhead", Playhead::default());
        self.waveforms = r.child("waveforms", Waveforms::default());
        if parts.sounds {
            r.child("hear timeline", HearTimeline::default());
        }
        self.icons = r.child("icons", Icons::new(icons));
        self.outline = r.child("outline", Outline::new(parts.layers.clone()));
        self.visualize = r.child("visualize", Visualize::default());
        self.frame_drawing = r.child("frame drawing", FrameDrawing::default());
        self.collect_events = r.child("collect events", CollectEvents::default());
        self.tool_edits = r.child("tool edits", ToolEdits::default());
        // The sim blocks that run in the editor too (voxel brushes, the
        // game's that show the scene), made as the sim makes its own; their
        // debug drawing to `frame drawing` (late: their unlinked drawing).
        for make in &parts.sim_blocks {
            let (label, block, type_name) = make.make().into_parts();
            r.child_boxed(label, block, type_name);
        }
        r.late_child("sim drawing links", okami_visual::debug::DebugDrawLinks, LateScope::Parallel);
        // Late: it takes every block's transform writes (the gizmo's, the playhead's).
        self.propagate_transforms =
            r.late_child("propagate transforms", PropagateTransforms::default(), LateScope::Parallel);
    }

    fn link(&mut self, l: &mut Linker<'_>) -> Result<(), okami_block::LinkError> {
        // Every block's events to `collect events`, every block's drawing to `frame drawing`.
        let say = l[self.collect_events].events;
        for events in [
            l[self.scene_files].events,
            l[self.apply_edits].events,
            l[self.save_scene].events,
            l[self.describe_scene].events,
            l[self.gizmo].events,
            l[self.view].events,
            l[self.paint].events,
            l[self.sculpt].events,
            l[self.made_list].events,
            l[self.effects].events,
            l[self.waveforms].events,
            l[self.pick].events,
            l[self.selection].events,
            l[self.elements].events,
        ] {
            l.connect(events, say)?;
        }
        let draws = l[self.frame_drawing].draws;
        for draw in [l[self.gizmo].draw, l[self.paint].draw, l[self.sculpt].draw, l[self.outline].draw, l[self.visualize].draw] {
            l.connect(draw, draws)?;
        }
        Ok(())
    }
}

/// The mesh data `mesh` geometry edit made of an entity (its place in the
/// file `index`), as `reshaped` says it: what it has of points, edges and faces.
pub(crate) fn mesh_said(index: usize, mesh: &okami_geometry::MeshData, more: bool) -> okami_protocol::scene::SceneEvent {
    let text = |name: &str, value: Result<toml::Value, toml::ser::Error>| {
        let table = value.ok().and_then(|value| value.as_table().cloned()).unwrap_or_default();
        ComponentText { name: name.into(), text: component_lines(&table) }
    };
    let mut components = vec![text("Points", toml::Value::try_from(&mesh.points))];
    if !mesh.edges.is_empty() {
        components.push(text("EdgeTopology", toml::Value::try_from(&mesh.edges)));
    }
    if !mesh.faces.is_empty() {
        components.push(text("FaceTopology", toml::Value::try_from(&mesh.faces)));
    }
    okami_protocol::scene::SceneEvent::Reshaped { entity: index, components, more }
}

/// Whether the file gives its entity `index` all of `mesh` it has (points,
/// edges, faces): geometry edit's to change.
pub(crate) fn mesh_in_file(scene: &EditedSceneState, index: usize, mesh: &okami_geometry::MeshData) -> bool {
    let entity = scene.scene().get(crate::scene::SceneId(index as u32));
    entity.is_ok_and(|entity| {
        let has = |name: &str| entity.component(name).is_some();
        has("Points") && (mesh.edges.is_empty() || has("EdgeTopology")) && (mesh.faces.is_empty() || has("FaceTopology"))
    })
}

/// The editor workstream's Begin: see the [module docs](self). None of it
/// touches the world (it runs during Play).
#[derive(okami_block::BlockDoc)]
pub struct EditorBegin {
    parts: Option<(AwaitEditor, Viewport, okami_visual::runtime::RenderSettings, crate::EditorConfigs, VoxelKinds)>,
    controllers: Controllers,
    pub await_editor: Child<AwaitEditor>,
    pub hello: Child<Hello>,
    pub size: Child<ViewportSize>,
    pub play_view: Child<PlayView>,
    pub to_game: Child<ToGame>,
}

/// The game's voxel brush types, the icons of those that have one, and
/// the brush sets.
#[derive(Debug, Clone, Default)]
pub struct VoxelKinds {
    pub kinds: Vec<String>,
    pub icons: Vec<okami_protocol::scene::VoxelIcon>,
    pub sets: Vec<okami_protocol::scene::VoxelSet>,
}

impl EditorBegin {
    /// `render`: the project's render module; `configs`: its settings files;
    /// `voxel_kinds`: the game's voxel brush types, their icons and sets;
    /// `controllers`: the game's, which hear what's played.
    pub fn new(await_editor: AwaitEditor, viewport: Viewport, render: okami_visual::runtime::RenderSettings, configs: crate::EditorConfigs, voxel_kinds: VoxelKinds, controllers: Controllers) -> Self {
        Self {
            parts: Some((await_editor, viewport, render, configs, voxel_kinds)),
            controllers,
            await_editor: Child::default(),
            hello: Child::default(),
            size: Child::default(),
            play_view: Child::default(),
            to_game: Child::default(),
        }
    }
}

impl Ports for EditorBegin {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for EditorBegin {
    fn register(&mut self, r: &mut Registrar) {
        let Some((await_editor, viewport, render, configs, voxel_kinds)) = self.parts.take() else { return };
        self.await_editor = r.child("await editor", await_editor);
        self.hello = r.child("hello", Hello::new(render, configs, voxel_kinds));
        self.size = r.child("viewport size", ViewportSize::new(viewport));
        self.play_view = r.child("play view", PlayView::default());
        self.to_game = r.child("to game", ToGame::default());
        self.controllers.register(r);
    }
}

/// The editor workstream's End: see the [module docs](self). Runs during
/// Play too (frames and events go on).
#[derive(okami_block::BlockDoc)]
pub struct EditorEnd {
    publish: Option<PublishFrame>,
    pub publish_frame: Child<PublishFrame>,
    pub say: Child<Say>,
    pub send: Child<SendFrame>,
}

impl EditorEnd {
    pub fn new(publish: PublishFrame) -> Self {
        Self { publish: Some(publish), publish_frame: Child::default(), say: Child::default(), send: Child::default() }
    }
}

impl Ports for EditorEnd {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for EditorEnd {
    fn register(&mut self, r: &mut Registrar) {
        let Some(publish) = self.publish.take() else { return };
        self.publish_frame = r.child("publish frame", publish);
        self.say = r.child("say", Say::default());
        self.send = r.child("send frame", SendFrame::default());
    }
}

/// The editor workstream's root.
pub type EditorRoot = okami_block::Phased<EditorBegin, okami_ecs::EcsParallel<EditorParallel>, EditorEnd>;
