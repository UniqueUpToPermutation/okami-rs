//! The scene editor's helper (docs/design/scene-editor.md): the project's
//! own program in editor mode, drawing the scene being edited, offscreen,
//! for the VS Code scene editor. JSON lines: [`SceneCommand`]s on its
//! stdin, [`SceneEvent`]s on its stdout (the extension passes them between
//! the helper and the scene editor's webview).
//!
//! Entities are named by **their number in the scene** ([`SceneEntity::id`]):
//! when it's opened, the index of their `[[entity]]`, from 0; never
//! another's after. (Of a scene given as text, [`SceneCommand::Scene`],
//! always their place in it.)

use std::collections::BTreeMap;

use okami_animation::edit::{AnimationEdit, ClipEdit, KeyEdit, MachineEdit, SoundEdit, TrackEdit};
use serde::{Deserialize, Serialize};

use crate::preview::PreviewCommand;

/// An animation shown blended ([`SceneCommand::Layers`]): seconds since it
/// started, and how much of it (0 to 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShownLayer {
    pub animation: String,
    pub time: f32,
    pub weight: f32,
}

/// One thing an edit does ([`SceneCommand::Edit`]). Entities by their
/// numbers ([`SceneEntity::id`]), values as TOML.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum EditChange {
    /// `component` is `value`, all of it (its keys, a line each); added if there's none.
    Set { entity: u32, component: String, value: String },
    /// One value of it, `path` down to it; none: the default again.
    SetField {
        entity: u32,
        component: String,
        path: Vec<String>,
        #[serde(default)]
        value: Option<String>,
    },
    Remove { entity: u32, component: String },
    /// What's placed on a terrain (a tree): the point of its `Points` whose
    /// lasting number is `point`, and the overrides of what it made.
    RemovePoint { entity: u32, point: u32 },
    /// A new entity, before the scene's `before` (none: last). `id`: its
    /// number, for the edit's other changes to name it: one no entity ever
    /// had (none: the next).
    Spawn {
        #[serde(default)]
        id: Option<u32>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        parent: Option<u32>,
        #[serde(default)]
        components: Vec<ComponentText>,
        #[serde(default)]
        before: Option<u32>,
    },
    /// It and everything under it, with their tracks.
    Despawn { entity: u32 },
    /// Tracks and behaviours naming it follow.
    Rename {
        entity: u32,
        #[serde(default)]
        name: Option<String>,
    },
    Reparent {
        entity: u32,
        #[serde(default)]
        parent: Option<u32>,
    },
    /// One of the scene's own tables (`track`, `behaviours`...), all of it:
    /// `value`, a text with it (`[[track]]`...); none: it's gone.
    SetPart {
        part: String,
        #[serde(default)]
        value: Option<String>,
    },
    /// A value keyed on a track.
    Key { edit: KeyEdit },
    Track { edit: TrackEdit },
    Animation { edit: AnimationEdit },
    /// A sound in an animation (`[[sound]]`).
    Sound { edit: SoundEdit },
    /// A clip a character plays in an animation (`[[clip]]`).
    Clip { edit: ClipEdit },
    /// The scene's frame rate (`[timeline] fps`).
    Fps { fps: f32 },
    Machine { edit: MachineEdit },
}

/// An entity of the edited scene, as its file would have it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneEntity {
    /// Its number, its own as long as the scene is open.
    pub id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    pub components: Vec<ComponentText>,
}

/// The scene's own tables, by name: each a text with it; none: it's gone.
pub type SceneParts = BTreeMap<String, Option<String>>;

/// The scene editor → the helper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SceneCommand {
    /// A scene given as text, instead of the one there is (a text that
    /// doesn't load isn't: an [`SceneEvent::Error`]): by the scene
    /// thumbnails' driver, one after another, and tests; VS Code has the
    /// helper [open](Self::LoadFile) the file. `path`: whose it is (in the
    /// content folder; its `#gen.out` names are of it), if not the one the
    /// helper was started on.
    Scene {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// Open the scene in `file` (on disk; `path`: in the content folder),
    /// kept and edited by the helper from now on (docs/design/scene-session.md):
    /// answered by [`SceneEvent::SceneOpened`]. `backup`: a file with edits
    /// that weren't saved ([`Backup`](Self::Backup)), done to it again.
    LoadFile {
        file: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        backup: Option<String>,
    },
    /// The scene's file changed on disk: what differs is done as one edit.
    Reload,
    /// Write the scene into its file (`file`: another, its own from now on).
    Save {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// Write the scene into `file`, still unsaved in its own. `save_as`: a
    /// scene of its own, not a backup: the heightmaps changed are written
    /// into their files, as by a save (else kept beside `file`).
    Backup {
        file: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        save_as: bool,
    },
    /// Do `changes` to the scene, all or none ([`SceneEvent::Refused`]).
    /// Edits after one another with the same `step` (a value dragged) are
    /// undone as one.
    Edit { step: u64, changes: Vec<EditChange> },
    Undo,
    Redo,
    /// `entities` and all under them as text ([`SceneEvent::Copied`]).
    Copy { entities: Vec<u32> },
    /// The entities of `text` added, those at its top under `parent`.
    Paste {
        step: u64,
        text: String,
        #[serde(default)]
        parent: Option<u32>,
    },
    /// What's selected: `entities` (none: nothing), the gizmo on `entity`,
    /// the active one (last picked; one of them). Without `entities`, just
    /// `entity`.
    Select {
        #[serde(default)]
        entity: Option<usize>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        entities: Vec<usize>,
        /// Instead, an entity a brush made (not in the file): selected alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        made: Option<MadeRef>,
        /// The active entity a CSG primitive: its face of this name
        /// selected too (outlined; its brush shown in Properties).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        face: Option<String>,
        /// In brush mode on a CSG object: the vertices, edges and faces of
        /// its primitives selected (Shift-click), as `picked` said them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        elements: Vec<CsgElement>,
    },
    /// What the pointer is over in the Scene panel, outlined in the viewport:
    /// an `entity` of the file's, or one a brush `made`; none of them,
    /// nothing. The selection stays as it is.
    Hover {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        made: Option<MadeRef>,
        /// Everything the brush of `made`'s cell (or its chunk's generator)
        /// made, whatever its name: the panel's row for a cell or chunk.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group: bool,
    },
    /// What the gizmo does: move, rotate or scale (`translate` to start),
    /// or no gizmo but the painting tool (`paint`).
    Gizmo { mode: GizmoMode },
    /// Brush mode on or off (B), apart from the gizmo's mode. It works on
    /// the selected brush base only ([`SceneEvent::PaintSets`]'s `base`):
    /// a grid selected (or what one of its brushes made), the painting
    /// tool replaces the gizmo: a click paints its cells with
    /// [`SceneCommand::Paint`]'s kind (against the face under the pointer,
    /// or the cell under it with `replace`), Ctrl/Cmd-click erases,
    /// answered by [`SceneEvent::VoxelsPainted`]. Nothing selected, or
    /// something else: nothing changes, clicks select.
    Brush { on: bool },
    /// Brush mode on a mesh of its own ([`BrushBase::Mesh`]): points, edges
    /// or faces, each a mode picking (a click, a box) only its own, of those
    /// it has ([`SceneEvent::PaintSets`]'s `modes`), or the entity whole
    /// (object mode); dragged and moved as a CSG object's are.
    ///
    /// Brush mode on a CSG object (csg.md §9): its [`CsgMode`] (Tab cycles
    /// them in the page): object mode (clicks select whole primitives, the
    /// gizmo moves them), face mode (a press picks the face seen under the
    /// pointer, one at a time, and a drag from it pushes it along its
    /// normal; the gizmo on it moves its corners) or vertex mode (a click
    /// picks a vertex under the pointer, else an edge; Ctrl/Cmd adds or
    /// takes away; a left drag a box selecting the vertices inside it,
    /// Ctrl/Cmd adding, Ctrl/Cmd+Alt taking away). Said in `picked {
    /// elements }`; what a click would pick drawn. `xray`, in vertex mode
    /// and a mesh's points and edges (on unless said otherwise): every vertex drawn and picked, seen or
    /// not (else only those in sight).
    CsgEdit {
        #[serde(default)]
        mode: CsgMode,
        #[serde(default = "yes")]
        xray: bool,
    },
    /// A tool used on the vertices, edges or faces selected in brush mode
    /// ([`CsgEdit`](Self::CsgEdit)), a CSG object's and a mesh's alike: said
    /// as a drag of them is ([`SceneEvent::Reshaped`]), and what it made
    /// selected (`picked { elements }`). If it can't,
    /// [`SceneEvent::ToolRefused`] says why.
    MeshTool { tool: MeshTool },
    /// What the painting tool paints: `kind`, one of [`SceneEvent::Ready`]'s
    /// `voxel_kinds`; `replace`: the cell under the pointer is repainted
    /// instead of one added against its face; `shape`: what a drag paints.
    Paint {
        kind: String,
        #[serde(default)]
        replace: bool,
        #[serde(default)]
        shape: PaintShape,
    },
    /// The tip brush mode sculpts a terrain with (docs/design/terrain-brushes.md).
    Sculpt(SculptTip),
    /// The pointer over the viewport, in the frame's pixels.
    Pointer(Pointer),
    /// A key over the viewport while the scene plays: the game's. `key` is
    /// the page's `KeyboardEvent.code` (`KeyA`, `ArrowLeft`), okami's names too.
    Key {
        key: String,
        pressed: bool,
        #[serde(default)]
        repeat: bool,
    },
    /// The mouse moved this far (in the page's pixels, y down) while the
    /// played game has the cursor ([`SceneEvent::Capture`]), or while the
    /// view flies ([`Flight`]): it looks around.
    Motion { dx: f32, dy: f32 },
    /// What moving the free view by hand does: turning around a point, or
    /// flying. The view stays where it is. Orbit to start.
    Controller { controller: CameraController },
    /// The view flies, or stops ([`CameraController::Fly`]: with the
    /// other one it's ignored, as in a flat view and while playing).
    Fly(Flight),
    /// Draw frames this size (pixels).
    Resize { width: u32, height: u32 },
    /// The last frame was shown: send the next.
    Frame,
    /// The camera back where it started (the scene's camera, else the
    /// whole scene in view).
    Home,
    /// The timeline's playhead, in seconds: the scene is drawn with
    /// `animation`'s tracks at that time (wrapped if it loops), the other
    /// animations' fields as the file has them (`None`: every animation at
    /// that time). 0 to start. `playing`: it moves by itself, so its sounds
    /// are heard as they're played; else, dragged, a little of them at a time.
    Time {
        seconds: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        animation: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        playing: bool,
    },
    /// Show the scene with these animations blended (a state machine's
    /// preview, docs/design/state-machines.md §5): each at its time, by its
    /// weight; every other animated field as the file has it. The next
    /// `time` shows the playhead again.
    Layers { layers: Vec<ShownLayer> },
    /// How gizmo drags snap (on to start; Ctrl/Cmd held while dragging:
    /// the other way).
    Snap(Snap),
    /// What's selected moved, turned or scaled by keys, as in Blender (G, R,
    /// S), with no button held: see [`KeyTransform`].
    Transform(KeyTransform),
    /// Look through the scene's camera (`on`; its first, as the playhead
    /// has it), or through the editor's orbit camera, from there. Turning,
    /// panning or zooming the view turns it off. Off to start.
    ///
    /// With an `entity` (its place in the file, one with a `Camera`): through
    /// that camera instead, as the playhead has it, until told otherwise
    /// (`on: false`). Turning, panning or zooming then moves the camera, and
    /// says `moved` with a `look`: a key at the playhead. Not while playing.
    Through {
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity: Option<usize>,
    },
    /// How the viewport shows the scene: seen from `side`; or `split` into
    /// four panes, free, top, front and side, `side` the one shown once it
    /// isn't any more; its meshes as wireframes. Nothing said: free, one
    /// view, solid, as it starts. A play is seen in one free view.
    View {
        #[serde(default)]
        side: ViewSide,
        #[serde(default)]
        split: bool,
        #[serde(default)]
        wireframe: bool,
    },
    /// Whether the editor's tab is visible: a hidden tab's scene is
    /// switched off (`Disabled` on its root: not drawn;
    /// docs/design/scene-forest.md). Visible to start.
    Visible { on: bool },
    /// Play the scene as the game would (`on`: from the text as it is
    /// now, in a world of its own: behaviours, animations, the game's
    /// blocks), or stop and show the text's scene again. Answered by
    /// [`SceneEvent::Playing`].
    Play { on: bool },
    /// Something is dropped at viewport pixel (`x`, `y`): where does it go?
    /// Answered by [`SceneEvent::Placed`] once the renderer has picked
    /// there (a frame or so).
    Place { x: f32, y: f32 },
    /// One of the project's `config/` files as it is now (saved or not):
    /// `file` is `config/engine.toml`, `config/render.toml`, a profile's
    /// (`config/profiles/render/low.toml`), ...; no `text`: there's none (any more). Its live
    /// settings ([`SceneEvent::Ready`]'s `settings`) take effect at once.
    /// Sent when the helper is ready and whenever the text changes.
    Config {
        file: String,
        #[serde(default)]
        text: Option<String>,
    },
    /// The debug visualizers turned on ([`HostMessage::Visualizers`](crate::HostMessage::Visualizers),
    /// which comes on the same pipe).
    Visualizers { shown: Vec<String> },
    /// The world as it is now, written as a scene file: what's drawn (the
    /// played world during Play), to load again when a bug left it in a
    /// bad state. Answered by [`SceneEvent::Dumped`].
    Dump,
    /// Stop (said when stdin closes).
    Quit,
    /// A tab opens on the scene file at `path` (in the content folder):
    /// the commands naming it are its from now on, its frames and events
    /// name it. Its text comes with `scene`.
    Open {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// The tab closes: its scene leaves the world, its frames stop.
    Close,
    /// For the inspector's live preview `tab` is, not a scene: the helper's
    /// previews' ([`crate::preview`]), nothing of the editor's.
    Preview { command: PreviewCommand },
    /// Anything this version doesn't know (ignored).
    #[serde(other)]
    Unknown,
}

/// A command and the tab it's for ([`TabCommand::tab`]: `""`, the tab the
/// helper was started on; docs/design/scene-forest.md step 3). On the
/// wire, the command with a `tab` beside its `type`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabCommand {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tab: String,
    #[serde(flatten)]
    pub command: SceneCommand,
}

impl TabCommand {
    /// `command`, for the tab the helper was started on.
    pub fn default_tab(command: SceneCommand) -> Self {
        Self { tab: String::new(), command }
    }

    /// Whether it's for every tab (the project's settings, quitting).
    pub fn is_global(&self) -> bool {
        matches!(self.command, SceneCommand::Config { .. } | SceneCommand::Visualizers { .. } | SceneCommand::Quit)
    }
}

/// An event and the tab it's of (`""`: the tab the helper was started on,
/// or every tab: `ready`, the project's settings). On the wire, the event
/// with a `tab` beside its `type` (left out when empty).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabEvent {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tab: String,
    #[serde(flatten)]
    pub event: SceneEvent,
}

impl TabEvent {
    pub fn new(tab: impl Into<String>, event: SceneEvent) -> Self {
        Self { tab: tab.into(), event }
    }

    /// `event`, of every tab.
    pub fn global(event: SceneEvent) -> Self {
        Self { tab: String::new(), event }
    }
}

/// A transform by keys, as it is now, said whole at each key: begun by the
/// first `hold`, which takes the gizmo's place, and worked out again from
/// where it all was when another says something else. The pointer's moves
/// drive it, unless there's an `amount`. Ended by `done` (said as a gizmo
/// drag's end is: `moved`, `reshaped`) or `cancel` (all back where it was).
/// [`SceneEvent::Transforming`] says when there's none.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyTransform {
    pub phase: TransformPhase,
    pub mode: GizmoMode,
    /// Along (around) this axis only. None: moved facing the view, turned
    /// around the way it looks, scaled evenly.
    pub axis: Option<TransformAxis>,
    /// Not `axis`, but the other two (Shift with its key).
    pub plane: bool,
    /// The axes the active entity's own (its key pressed twice), not the
    /// world's. An entity is always scaled along its own.
    pub local: bool,
    /// Typed: world units, degrees or how many times as big. With no `axis`,
    /// moved along X; of two axes, along the first.
    pub amount: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformPhase {
    #[default]
    Hold,
    Done,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformAxis {
    X,
    Y,
    Z,
}

/// Gizmo drags in steps: a move in whole `translate`s along each axis, a
/// turn in whole `rotate_degrees`, a scale in whole `scale`s (on its
/// largest axis when scaling evenly). A step of 0 doesn't snap.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snap {
    pub on: bool,
    pub translate: f32,
    pub rotate_degrees: f32,
    pub scale: f32,
}

impl Default for Snap {
    fn default() -> Self {
        Self { on: true, translate: 0.25, rotate_degrees: 15.0, scale: 0.1 }
    }
}

/// How the free view is moved by hand ([`SceneCommand::Controller`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CameraController {
    /// A drag turns the view around a point ahead of it, which stays.
    #[default]
    Orbit,
    /// A drag looks around from the eye, which stays; [`Flight`] moves it.
    Fly,
}

/// The view flying: which way it goes until the next one says otherwise,
/// each from -1 to 1, and how fast. All 0: it looks around from where it is.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Flight {
    /// `false`: it has stopped.
    pub on: bool,
    pub right: f32,
    /// Along the world's Y, however the view is pitched.
    pub up: f32,
    /// Where the view looks.
    pub forward: f32,
    /// World units per second.
    pub speed: f32,
}

impl Flight {
    /// Whether it goes anywhere (or only looks around).
    pub fn moves(&self) -> bool {
        self.on && self.speed > 0.0 && (self.right, self.up, self.forward) != (0.0, 0.0, 0.0)
    }
}

/// Where the viewport sees the scene from ([`SceneCommand::View`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewSide {
    /// The camera turned and moved by hand (or the scene's: `through`).
    #[default]
    Free,
    /// Straight down, orthographic: X to the right, Z towards the bottom.
    Top,
    /// From +Z, looking along −Z: X to the right, Y up.
    Front,
    /// From +X, looking along −X: Z to the left, Y up.
    Side,
}

impl ViewSide {
    /// Its place among the four.
    pub fn index(self) -> usize {
        self as usize
    }
}

/// The gizmo's three widgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GizmoMode {
    /// Arrows along the world's axes: drag one to move along it.
    #[default]
    Translate,
    /// Rings around the world's axes: drag one to turn around its axis.
    Rotate,
    /// Handles along the entity's own axes (drag one to stretch along it),
    /// and a box in the middle (drag it to scale evenly).
    Scale,
}

/// What brush mode ([`SceneCommand::Brush`]) works on: the selected brush
/// base (docs/design/csg.md §9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushBase {
    /// A voxel grid: painted.
    Voxels,
    /// A pixel grid: painted.
    Pixels,
    /// A CSG object (selected, or one of its primitives): its geometry
    /// edited, what its face brushes made hidden.
    Csg,
    /// An entity with mesh data of its own, of no CSG object: its points,
    /// edges and faces selected (and its mesh edited, if the file has it).
    Mesh,
    /// A terrain: its heights sculpted, its ground painted ([`SceneCommand::Sculpt`]).
    Terrain,
}

/// What a terrain's sculpting tool does where its tip goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SculptKind {
    /// Up (Ctrl/Cmd held at the press: down).
    #[default]
    Raise,
    /// Towards the height where the stroke began.
    Flatten,
    Smooth,
    /// Uneven.
    Noise,
    /// Worn by rain: gullies where it's steep, what they lose left at their feet.
    Erode,
    /// Not its heights: the ground is the tip's `layer` (Ctrl/Cmd held at the press: the
    /// material's first layer again).
    Paint,
    /// What grows on it: more of the tip's `plant` (Ctrl/Cmd held at the press: less).
    Plant,
    /// Things on it: trees, boulders, each a prefab at a point of its
    /// `Points`, made by the brush `brush` of its `PointBrushes` (Ctrl/Cmd
    /// held at the press: that brush's are taken away).
    Place,
}

/// The sculpting tool and its tip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SculptTip {
    pub kind: SculptKind,
    /// In the terrain's units (metres).
    pub radius: f32,
    /// 0 to 1.
    pub strength: f32,
    /// How much of the radius it fades out over: 0 none, 1 all.
    pub softness: f32,
    /// What `paint` paints: one of the terrain's material's layers, by name.
    pub layer: String,
    /// What `plant` plants: one of the kinds of the terrain's `GroundCover`, by name.
    pub plant: String,
    /// What `place` places: the number of one of the brushes of its `PointBrushes`.
    pub brush: u32,
}

impl Default for SculptTip {
    fn default() -> Self {
        Self { kind: SculptKind::Raise, radius: 8.0, strength: 0.5, softness: 0.7, layer: String::new(), plant: String::new(), brush: 0 }
    }
}

impl SculptTip {
    /// Within what a tip can be (what isn't a number: the usual).
    pub fn sane(self) -> Self {
        let usual = Self::default();
        let within = |x: f32, usual: f32, least: f32, most: f32| if x.is_finite() { x.clamp(least, most) } else { usual };
        Self {
            kind: self.kind,
            radius: within(self.radius, usual.radius, 0.01, 10_000.0),
            strength: within(self.strength, usual.strength, 0.0, 1.0),
            softness: within(self.softness, usual.softness, 0.0, 1.0),
            layer: self.layer,
            plant: self.plant,
            brush: self.brush,
        }
    }
}

/// What a drag of the painting tool paints, on the plane it began on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaintShape {
    /// Every cell the pointer crosses.
    #[default]
    Free,
    /// The rectangle from the cell it began on to the one under the pointer.
    Rect,
}

/// What the pointer did over the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pointer {
    pub kind: PointerKind,
    /// From the frame's left, in its pixels.
    pub x: f32,
    /// From the frame's top, in its pixels.
    pub y: f32,
    /// The button pressed or released (`down`, `up`).
    #[serde(default)]
    pub button: PointerButton,
    /// Shift held: dragging pans instead of turning.
    #[serde(default)]
    pub shift: bool,
    /// Ctrl (Cmd) held: a gizmo drag snaps the other way.
    #[serde(default)]
    pub ctrl: bool,
    /// Space held: dragging pans (a 2D scene's view: with the left button).
    #[serde(default)]
    pub space: bool,
    /// Alt (Option) held: with Ctrl/Cmd, a box takes elements away.
    #[serde(default)]
    pub alt: bool,
    /// `wheel`: how far, in lines (positive: towards the user, zooming out).
    #[serde(default)]
    pub delta: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerKind {
    Down,
    Move,
    Up,
    Wheel,
    /// It left the viewport (a drag ends).
    Leave,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerButton {
    #[default]
    Left,
    Middle,
    Right,
}

/// The project's collision layers, by bit, and each one's row of the
/// matrix (which layers it hits, both ways counted).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollisionLayersInfo {
    pub names: Vec<String>,
    /// For each of `names`, those it hits.
    pub hits: BTreeMap<String, Vec<String>>,
}

impl CollisionLayersInfo {
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// By component, then field, then word: the word's icon, a Codicon's name.
pub type ChoiceIcons = BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>;

/// The helper → the scene editor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// (`Ready` is big, but said once by a helper.)
#[allow(clippy::large_enum_variant)]
pub enum SceneEvent {
    /// Up: every component name scene files can use in this program, and
    /// for each its fields that take one of a list of words (an enum, like
    /// a sprite's `billboard`): the words, as files write them.
    Ready {
        components: Vec<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        choices: BTreeMap<String, BTreeMap<String, Vec<String>>>,
        /// The icons of those words that have one (the project's buses, by
        /// component and field): Codicon names.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        choice_icons: ChoiceIcons,
        /// For each component that has them, its fields' values when a
        /// file leaves them out, in its fields' order, as TOML text: what
        /// Properties shows for a field the file doesn't write. An empty
        /// list: it has nothing a person sets.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        defaults: BTreeMap<String, Vec<FieldDefault>>,
        /// For each component that has them, its fields a tool writes, not
        /// a person (a voxel grid's cells): Properties doesn't
        /// show them.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        tool_fields: BTreeMap<String, Vec<String>>,
        /// For each component that has them, what its fields' numbers mean
        /// (a colour, a range): the Timeline draws them by it.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        field_marks: FieldMarks,
        /// The components' icons, those that have one: VS Code's
        /// (Codicons), by name. Shown beside them in Properties.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        component_icons: BTreeMap<String, String>,
        /// The game's voxel brush types: what the painting tool offers.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        voxel_kinds: Vec<String>,
        /// Their icons, those that have one: the palette, in its order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        voxel_icons: Vec<VoxelIcon>,
        /// The brush sets: each its brush types (a grid naming sets is
        /// painted only with theirs).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        voxel_sets: Vec<VoxelSet>,
        /// The project's settings that change while it runs (its "globals",
        /// edited in Properties): where each is in the project's `config/`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        settings: Vec<SettingsSection>,
        /// The modules with a settings file of their own.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        configs: Vec<ConfigPage>,
        /// The game's own blocks for behaviours: what the Behaviours view
        /// offers beside the engine's.
        #[serde(default)]
        behaviour_blocks: Vec<BehaviourBlock>,
        /// The project's tags.
        #[serde(default)]
        tags: Vec<String>,
        /// The game's signals (a Rust enum's variants): all that behaviours
        /// can name.
        #[serde(default)]
        signals: Vec<BehaviourChoice>,
        /// The game's behaviours in Rust, each a component: what Properties
        /// offers beside the scene's graphs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rust_behaviours: Vec<RustBehaviour>,
        /// The words of the enums the game defines for the engine's nodes, by what they're for (`find_path`'s `costs`).
        #[serde(default)]
        game_enums: BTreeMap<String, Vec<BehaviourChoice>>,
        /// The project's collision layers (`[modules.sim.collision_layers]`),
        /// by bit, and its matrix's rows: what Properties offers fields of
        /// `layer_fields`.
        #[serde(default, skip_serializing_if = "CollisionLayersInfo::is_empty")]
        collision_layers: CollisionLayersInfo,
        /// For each component that has them, its fields of collision
        /// layers (`CollisionLayers`): edited as a set of the project's.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        layer_fields: BTreeMap<String, Vec<String>>,
    },
    /// The project's collision layers changed (`config { text }`): those
    /// Properties offers now.
    CollisionLayers { collision_layers: CollisionLayersInfo },
    /// `ready`'s `choices` changed with the project's config (its render
    /// profiles, its audio buses): all of them, as they are now.
    Choices {
        choices: BTreeMap<String, BTreeMap<String, Vec<String>>>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        choice_icons: ChoiceIcons,
    },
    /// A scene text was taken: it's what's drawn now.
    Loaded { entities: usize },
    /// The scene opened ([`SceneCommand::LoadFile`]), all of it, its
    /// entities in its order. `step`: the edit it's at (a backup's).
    SceneOpened {
        entities: Vec<SceneEntity>,
        parts: SceneParts,
        #[serde(default)]
        step: Option<u64>,
    },
    /// What changed of it, whoever did: `entities` (each whole; `spawned`,
    /// those new), those `gone`, the `order` if it's another, the `parts`.
    /// `step`: the edit it's at now (none: as it was opened).
    SceneChanged {
        entities: Vec<SceneEntity>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        spawned: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        gone: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        order: Option<Vec<u32>>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        parts: SceneParts,
        #[serde(default)]
        step: Option<u64>,
    },
    /// An edit that couldn't be done, and why: nothing changed.
    Refused { message: String },
    /// The scene was written (`backup`: not into its own file).
    Saved { file: String, backup: bool },
    SaveFailed { message: String },
    /// What [`SceneCommand::Copy`] asked for.
    Copied { text: String },
    /// A frame: `jpeg`, base64.
    Frame { width: u32, height: u32, jpeg: String },
    /// Something went wrong (a scene text that doesn't load: the last good
    /// one stays drawn).
    Error { message: String },
    /// The gizmo is moving `entity` (drawn moved; the file isn't yet).
    Moving { entity: usize },
    /// The gizmo let go of `entity`: what of its `Transform` the drag
    /// changed (relative to its parent; the others are absent), for the
    /// editor to write. Rotation as the file writes it: Euler degrees, X
    /// then Y then Z (`rotation_degrees`).
    /// With several selected, one per entity the drag moved, all but the
    /// last `more`: the editor writes them as one edit.
    Moved {
        entity: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        translation: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotation_degrees: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        more: bool,
        /// What moved is an entity a brush made, under `entity` (its grid):
        /// which. Its transform's written into an override of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        made: Option<MadeRef>,
        /// `entity` is the camera looked through (`through { entity }`), moved
        /// by moving the view: keyed in the animation shown even if nothing
        /// of it is animated there yet. Those of the same number (a wheel's
        /// turns) are one step to undo.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look: Option<u64>,
    },
    /// Geometry edit changed an entity's mesh (csg.md §9: its vertices or
    /// edges moved, a face of it pushed): its mesh data's components now
    /// (those it has: a point set's, its points alone), whole, for the editor to write. One per entity, all but the last
    /// `more`: one edit.
    Reshaped {
        entity: usize,
        components: Vec<ComponentText>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        more: bool,
    },
    /// A [`SceneCommand::MeshTool`] did nothing: why, for the user.
    ToolRefused { message: String },
    /// Whether a transform by keys goes on ([`SceneCommand::Transform`]):
    /// said when it ends unasked, or can't begin (nothing selected it can
    /// move).
    Transforming { on: bool },
    /// What the view looks through, said when it changes: the scene's
    /// camera (`through`) or the orbit camera, whether the scene has
    /// a camera at all (`available`), and the camera the view was put
    /// through (`through { entity }`), which then wins.
    Camera {
        through: bool,
        available: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity: Option<usize>,
        /// The free view is flat (a 2D scene's): it can't fly.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flat: bool,
    },
    /// How fast the view had better fly from where it is (world units per
    /// second: what it looks at about a second away), said once it's
    /// flown by hand ([`CameraController::Fly`]) and the scene is loaded.
    FlySpeed { speed: f32 },
    /// Whether the scene is playing, said when it changes (or why it
    /// couldn't: `error` then too).
    Playing { on: bool },
    /// Whether the played game wants the cursor captured (a first person
    /// camera), said when it changes: a click in the viewport then does,
    /// until Escape. Never while the view is the editor's; off when the play stops.
    Capture { on: bool },
    /// A click in the viewport picked the file's `entity` (the one drawn
    /// there, or the file's entity it's part of: an instance of a nested
    /// scene), or nothing (`None`): the helper selected it already; the
    /// editor selects it too. `entities`: everything selected now (a
    /// Ctrl/Cmd-click adds `entity` to what was, or takes it away), the
    /// active one `entity` (after taking one away: the last left).
    /// Or an entity a brush made (`made`, not in the file: `entity`
    /// none), selected alone, with its components as a file would write
    /// them (`components`), for Properties; an edit writes an override.
    Picked {
        entity: Option<usize>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        entities: Vec<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        made: Option<MadeRef>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        components: Vec<ComponentText>,
        /// The active entity a CSG primitive, clicked on a face of it: the
        /// face's name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        face: Option<String>,
        /// The CSG elements selected (geometry edit: a click alone
        /// selects the one under the pointer, Ctrl/Cmd adds or takes
        /// away); the entities stay as they were.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        elements: Vec<CsgElement>,
    },
    /// The selected (active) `entity` is an override of what a brush made:
    /// its components as the world has them, the brush's as well as the
    /// file's, as a file writes them; Properties shows those the file
    /// doesn't write. Said when it's selected and whenever they change.
    MadeComponents { entity: usize, components: Vec<ComponentText> },
    /// The settings of the scene's particle effects, by the effect's path:
    /// what Properties shows under an emitter of one, at the effect's own
    /// values where the emitter sets none. Said once they've loaded, and
    /// all again when one changes.
    Effects { effects: BTreeMap<String, EffectInfo> },
    /// How the sounds in the scene's animations look, by the sound file's
    /// path: drawn in the Timeline. Said once they've loaded, and all again
    /// when one changes.
    Waveforms { clips: BTreeMap<String, Waveform> },
    /// Where a drop asked about ([`SceneCommand::Place`]) lands: `point`,
    /// where the pixel's ray meets the ground (y = 0), else in front of
    /// the camera at its target's distance; `entity`, the file's entity
    /// drawn there (as `picked` says it), if any; on a CSG object, the
    /// primitive whose face it is, and `face`, that face's name (a
    /// material dropped there is its face brush). Nothing is selected.
    Placed {
        point: [f32; 3],
        entity: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        face: Option<String>,
    },
    /// The world dumped ([`SceneCommand::Dump`]): a `.scene.toml`'s
    /// `text`, flat (every entity as it is, no prefabs); `warnings`, what
    /// it couldn't write (also comments at its top).
    Dumped {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
    },
    /// What brush mode works on now, said when it changes: the selected
    /// brush base (`base`; none: nothing to paint, the palette says so)
    /// and its brush sets (`sets`, its `BrushSets`'; none: every brush). The palette shows
    /// theirs, and other brushes aren't painted.
    PaintSets {
        sets: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<BrushBase>,
        /// A terrain's: its material's layers, in order, which it's painted with.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        layers: Vec<GroundLayer>,
        /// And what grows on it (its `GroundCover`'s kinds), each with its mesh's content path.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        plants: Vec<GroundLayer>,
        /// And what can be placed on it: its `PointBrushes`' prefabs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        placed: Vec<PlacedBrush>,
        /// A mesh of its own (`base` [`BrushBase::Mesh`]): the modes it can
        /// be edited in: object and point, edge and face if it has any.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        modes: Vec<CsgMode>,
    },
    /// Content brush sets the painted grid names (a generator's `brushes`
    /// output, docs/design/content-brushes.md), loaded: each its brushes'
    /// names (painted as kinds), and their tiles as icons. Said once each
    /// has loaded, and again when one changes (the content built again).
    BrushSets {
        sets: Vec<VoxelSet>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        icons: Vec<VoxelIcon>,
    },
    /// The painting tool changed the file's entity `grid`'s grid (its
    /// `component`: `VoxelGrid` or `PixelGrid`): its `BrushSets`' `palette` (an
    /// inline table's TOML text, `{ 1 = "wall" }`) and its `cells` (the string) as
    /// they are now, to write into the file; and the file's entities to
    /// delete with it (`gone`): overrides of what a cell the stroke erased
    /// or repainted made, which nothing makes now.
    VoxelsPainted {
        grid: usize,
        #[serde(default = "voxel_grid")]
        component: String,
        palette: String,
        cells: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        gone: Vec<usize>,
    },
    /// What brushes made in the edited file's grids, for the Scene panel:
    /// every entity but overrides (the file's own, shown as they are),
    /// said again whenever it changes. Selected by `select { made }`.
    Made { entities: Vec<MadeItem> },
}

/// A brush type's icon ([`SceneEvent::Ready`]): `image`, a texture asset's
/// content path (a picture, or a generator's output shown as its
/// thumbnail), and the `part` of it shown, as fractions (left, top,
/// width, height; none: all).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoxelIcon {
    pub kind: String,
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<[f32; 4]>,
}

/// One of a terrain's material's layers ([`SceneEvent::PaintSets`]): its name, and its
/// colours' content path (a picture, or a generator's output).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundLayer {
    pub name: String,
    pub image: String,
}

/// A brush that places a prefab on a terrain ([`SceneEvent::PaintSets`]):
/// its number, and its prefab's name and content path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlacedBrush {
    pub number: u32,
    pub name: String,
    pub image: String,
}

/// A brush set ([`SceneEvent::Ready`]): its name and brush types, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoxelSet {
    pub name: String,
    pub kinds: Vec<String>,
    /// The grids its brush types paint (`voxels`, `pixels`): the game's sets
    /// say; one made in content doesn't.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grids: Vec<String>,
}

/// An entity a brush made ([`SceneEvent::Made`]): which, and the made
/// entity of the same brush it's under (by the brush's name for it; none:
/// under the grid).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeItem {
    pub made: MadeRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

/// A game's block for behaviours ([`SceneEvent::Ready`]): okami-behaviour's
/// `OpInfo`, as data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviourBlock {
    pub op: String,
    /// Does something, in an exec wire (otherwise it computes `outputs`).
    #[serde(default)]
    pub action: bool,
    /// An action that takes time: its `then` runs when it's over.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
    #[serde(default)]
    pub inputs: Vec<BehaviourPin>,
    #[serde(default)]
    pub outputs: Vec<String>,
    #[serde(default)]
    pub doc: String,
}

/// An input of a [`BehaviourBlock`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviourPin {
    pub name: String,
    /// A name written in the file, not a value wired.
    #[serde(default)]
    pub text: bool,
    #[serde(default)]
    pub optional: bool,
    /// A `text` one that's one of the game's signals.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signal: bool,
    /// A `text` one that's a word of the game's enum for this; empty: it isn't one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub game_enum: String,
    /// A `text` one that's one of these words; empty: any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<BehaviourChoice>,
}

/// One of the game's behaviours in Rust: a component's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RustBehaviour {
    pub name: String,
    /// Its struct's doc comment.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
    /// Its struct's full path (`menu::cards::Card`), to open its code by.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub type_name: String,
}

/// A word a name pin can have: a Rust enum's variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BehaviourChoice {
    pub name: String,
    /// The variant's doc comment.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
}

/// An entity a brush made, which the file doesn't have (design/brushes.md
/// A vertex, edge or face of a CSG primitive (csg.md §9) or another mesh: the file's
/// entity of the primitive (`entity`) and which of its parts, a corner by
/// index (`vertex`), an edge by its two corners (`edge`, the smaller
/// first), or a face by name (`face`; its number, where faces have no names). JSON: `{"entity":3,"face":"top"}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CsgElement {
    pub entity: usize,
    #[serde(flatten)]
    pub part: ElementPart,
}

/// Which part of a primitive a [`CsgElement`] is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ElementPart {
    Vertex(u32),
    Edge([u32; 2]),
    Face(String),
}

/// `true`, for serde defaults.
fn yes() -> bool {
    true
}

/// What a [`SceneCommand::MeshTool`] does to what's selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshTool {
    /// Edges cut in their middles, and the faces between two or more of
    /// them; a face, into four (or as many as it has sides).
    Subdivide,
    /// An edge, and all those across four-sided faces from it, cut.
    LoopCut,
    /// A new point past each selected one, joined to it: a line drawn on.
    Extend,
    /// Faces cut from one selected point to another; points of no face, joined.
    Connect,
    /// A smaller face inside each.
    Inset,
    /// Points made one, in their middle.
    Merge,
    /// Edges between faces in one plane taken away, and points on a straight way.
    Dissolve,
}

impl MeshTool {
    /// Its name, for the user.
    pub fn title(self) -> &'static str {
        match self {
            MeshTool::Subdivide => "Subdivide",
            MeshTool::LoopCut => "Loop cut",
            MeshTool::Extend => "Extend",
            MeshTool::Connect => "Connect",
            MeshTool::Inset => "Inset",
            MeshTool::Merge => "Merge",
            MeshTool::Dissolve => "Dissolve",
        }
    }
}

/// Geometry editing's modes ([`SceneCommand::CsgEdit`]): a CSG object's
/// are object, face and vertex; a mesh of its own's object, point, edge and face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CsgMode {
    /// Whole primitives selected and moved.
    #[default]
    Object,
    /// Faces, one at a time: pressed, pushed.
    Face,
    /// Vertices and edges.
    Vertex,
    /// Points alone.
    Point,
    /// Edges alone.
    Edge,
}

impl CsgMode {
    /// Elements selected (face or vertex mode), not primitives.
    pub fn geometry(self) -> bool {
        self != CsgMode::Object
    }

    /// Whether this mode selects `part`.
    pub fn selects(self, part: &ElementPart) -> bool {
        match self {
            CsgMode::Object => false,
            CsgMode::Face => matches!(part, ElementPart::Face(_)),
            CsgMode::Vertex => !matches!(part, ElementPart::Face(_)),
            CsgMode::Point => matches!(part, ElementPart::Vertex(_)),
            CsgMode::Edge => matches!(part, ElementPart::Edge(_)),
        }
    }

    /// Whether a left drag is a box selecting what's inside it, and X-ray
    /// reaches what's out of sight: modes of vertices or edges.
    pub fn boxes(self) -> bool {
        matches!(self, CsgMode::Vertex | CsgMode::Point | CsgMode::Edge)
    }
}

/// What a brush made (brushes.md §7): the file's entity of its grid (`grid`), and what an override of it
/// names: its cell (a brush's) or its chunk and generator (a chunk
/// generator's), or its point's lasting number, and the name its maker gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeRef {
    pub grid: usize,
    /// The brush's cell: three numbers for a voxel grid's, two for a pixel grid's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<Vec<i32>>,
    /// The chunk generator's chunk (as `cell`, three numbers or two).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk: Option<Vec<i32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generator: Option<String>,
    /// The lasting number of the point it was made at (`grid`'s `Points`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<u32>,
    pub name: String,
}

/// A component as a file writes it: its name and its table's lines
/// (`key = value`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentText {
    pub name: String,
    pub text: String,
}

/// A particle effect's settings ([`SceneEvent::Effects`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EffectInfo {
    /// How many are born a second (TOML).
    pub rate: String,
    /// What an emitter's `values` can set, each at the effect's own value.
    pub values: Vec<FieldDefault>,
}

/// How a sound looks ([`SceneEvent::Waveforms`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Waveform {
    /// How long it is.
    pub seconds: f32,
    /// The lowest and the highest it gets in each of as many equal parts as
    /// there are pairs, both sides together: an `i8` each (127: full
    /// scale), as base64.
    pub peaks: String,
}

/// Components' marked fields, by component and field ([`SceneEvent::Ready`]).
pub type FieldMarks = BTreeMap<String, BTreeMap<String, FieldMark>>;

/// What a field's numbers mean (okami-ecs's `FieldMark`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FieldMark {
    /// A colour: linear RGB or RGBA.
    Color,
    /// Normally from `min` to `max`.
    Range { min: f32, max: f32 },
}

/// A component field's default ([`SceneEvent::Ready`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldDefault {
    pub field: String,
    /// As a file writes it (TOML: `[0.0, 2.0, 6.0]`, `"left"`).
    pub value: String,
}

/// A table of a module's settings that can change while the program runs
/// (a project "global", edited in VS Code's Properties): in
/// `file` at `[<path...>]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsSection {
    /// The project's file it's in: `config/render.toml`.
    pub file: String,
    /// The table there (`["shadows"]`); empty: the file's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<String>,
    /// A heading: `Shadows`.
    pub title: String,
    /// Its settings, with their defaults (what a key the file leaves out is).
    pub properties: Vec<crate::content::PropertySchema>,
}

/// A module's settings file, as VS Code shows it: an item in the Projects
/// view, with the module's profiles under it. What the module said of it where it
/// was registered (`okami_engine::ConfigInfo`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigPage {
    /// The kind of module: a project without one hasn't the page.
    pub kind: String,
    /// `config/<kind>.toml`.
    pub file: String,
    /// `Renderer Settings`.
    pub title: String,
    /// A codicon's name.
    pub icon: String,
    /// What's in it, in a few words.
    pub about: String,
}

/// [`SceneEvent::VoxelsPainted`]'s component when it says none.
fn voxel_grid() -> String {
    "VoxelGrid".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csg_elements_read_flat() {
        let face = CsgElement { entity: 3, part: ElementPart::Face("top".into()) };
        assert_eq!(serde_json::to_string(&face).unwrap(), r#"{"entity":3,"face":"top"}"#);
        let select: SceneCommand =
            serde_json::from_str(r#"{"type":"select","entity":3,"elements":[{"entity":3,"vertex":7},{"entity":4,"edge":[0,1]}]}"#).unwrap();
        let SceneCommand::Select { elements, .. } = select else { panic!() };
        assert_eq!(
            elements,
            [CsgElement { entity: 3, part: ElementPart::Vertex(7) }, CsgElement { entity: 4, part: ElementPart::Edge([0, 1]) }]
        );
        let edit: SceneCommand = serde_json::from_str(r#"{"type":"csg_edit","mode":"vertex","xray":true}"#).unwrap();
        assert_eq!(edit, SceneCommand::CsgEdit { mode: CsgMode::Vertex, xray: true });
        let sculpt: SceneCommand = serde_json::from_str(r#"{"type":"sculpt","kind":"smooth","radius":3}"#).unwrap();
        assert_eq!(sculpt, SceneCommand::Sculpt(SculptTip { kind: SculptKind::Smooth, radius: 3.0, ..SculptTip::default() }));
        let tool: SceneCommand = serde_json::from_str(r#"{"type":"mesh_tool","tool":"loop_cut"}"#).unwrap();
        assert_eq!(tool, SceneCommand::MeshTool { tool: MeshTool::LoopCut });
        let edit: SceneCommand = serde_json::from_str(r#"{"type":"csg_edit","mode":"face"}"#).unwrap();
        assert_eq!(edit, SceneCommand::CsgEdit { mode: CsgMode::Face, xray: true }, "X-ray on unless said");
    }

    #[test]
    fn commands_and_events_name_their_tab() {
        let tabbed: TabCommand = serde_json::from_str(r#"{"tab":"2","type":"home"}"#).unwrap();
        assert_eq!(tabbed, TabCommand { tab: "2".into(), command: SceneCommand::Home });
        let plain: TabCommand = serde_json::from_str(r#"{"type":"pointer","kind":"wheel","x":1,"y":2,"delta":3}"#).unwrap();
        assert_eq!(plain.tab, "", "no tab: the one the helper was started on");
        assert!(matches!(plain.command, SceneCommand::Pointer(Pointer { kind: PointerKind::Wheel, .. })));
        let open: TabCommand = serde_json::from_str(r#"{"tab":"a","type":"open","path":"scenes/b.scene.toml"}"#).unwrap();
        assert_eq!(open.command, SceneCommand::Open { path: Some("scenes/b.scene.toml".into()) });
        let unknown: TabCommand = serde_json::from_str(r#"{"tab":"a","type":"later","x":1}"#).unwrap();
        assert_eq!(unknown.command, SceneCommand::Unknown);
        let event = TabEvent::new("a", SceneEvent::Loaded { entities: 3 });
        assert_eq!(serde_json::to_string(&event).unwrap(), r#"{"tab":"a","type":"loaded","entities":3}"#);
        let global = TabEvent::global(SceneEvent::Loaded { entities: 3 });
        assert_eq!(serde_json::to_string(&global).unwrap(), r#"{"type":"loaded","entities":3}"#, "no tab: left out");
        let back: TabEvent = serde_json::from_str(r#"{"tab":"a","type":"loaded","entities":3}"#).unwrap();
        assert_eq!(back, event);
    }

    #[test]
    fn commands_and_events_read_as_json_lines() {
        let pointer: SceneCommand =
            serde_json::from_str(r#"{"type":"pointer","kind":"down","x":3,"y":4,"button":"right"}"#).unwrap();
        assert_eq!(
            pointer,
            SceneCommand::Pointer(Pointer {
                kind: PointerKind::Down,
                x: 3.0,
                y: 4.0,
                button: PointerButton::Right,
                shift: false,
                ctrl: false,
                space: false,
                alt: false,
                delta: 0.0
            })
        );
        let turn: SceneCommand = serde_json::from_str(r#"{"type":"transform","mode":"rotate","axis":"z","amount":90}"#).unwrap();
        let keys = KeyTransform { mode: GizmoMode::Rotate, axis: Some(TransformAxis::Z), amount: Some(90.0), ..KeyTransform::default() };
        assert_eq!(turn, SceneCommand::Transform(keys));
        let space: SceneCommand = serde_json::from_str(r#"{"type":"pointer","kind":"down","x":3,"y":4,"space":true}"#).unwrap();
        assert!(matches!(space, SceneCommand::Pointer(Pointer { space: true, .. })), "Space held, as the webview says it");
        let select: SceneCommand = serde_json::from_str(r#"{"type":"select"}"#).unwrap();
        assert_eq!(select, SceneCommand::Select { entity: None, entities: vec![], made: None, face: None, elements: vec![] });
        let left: SceneCommand = serde_json::from_str(r#"{"type":"hover"}"#).unwrap();
        assert_eq!(left, SceneCommand::Hover { entity: None, made: None, group: false });
        let over: SceneCommand = serde_json::from_str(r#"{"type":"hover","entity":2}"#).unwrap();
        assert_eq!(over, SceneCommand::Hover { entity: Some(2), made: None, group: false });
        let several: SceneCommand = serde_json::from_str(r#"{"type":"select","entity":2,"entities":[0,2]}"#).unwrap();
        assert_eq!(several, SceneCommand::Select { entity: Some(2), entities: vec![0, 2], made: None, face: None, elements: vec![] });
        let unknown: SceneCommand = serde_json::from_str(r#"{"type":"later"}"#).unwrap();
        assert_eq!(unknown, SceneCommand::Unknown);
        let moved =
            SceneEvent::Moved { entity: 2, translation: Some([1.0, 0.0, 0.5]), rotation_degrees: None, scale: None, more: false, made: None, look: None };
        assert_eq!(serde_json::to_string(&moved).unwrap(), r#"{"type":"moved","entity":2,"translation":[1.0,0.0,0.5]}"#);
        let points = ComponentText { name: "Points".into(), text: "positions = [[0.0, 1.0, 0.0]]".into() };
        let reshaped = SceneEvent::Reshaped { entity: 1, components: vec![points], more: false };
        assert_eq!(
            serde_json::to_string(&reshaped).unwrap(),
            r#"{"type":"reshaped","entity":1,"components":[{"name":"Points","text":"positions = [[0.0, 1.0, 0.0]]"}]}"#
        );
        let first = SceneEvent::Moved { entity: 0, translation: None, rotation_degrees: None, scale: Some([2.0; 3]), more: true, made: None, look: None };
        assert_eq!(serde_json::to_string(&first).unwrap(), r#"{"type":"moved","entity":0,"scale":[2.0,2.0,2.0],"more":true}"#);
        let picked = SceneEvent::Picked { entity: Some(1), entities: vec![3, 1], made: None, components: vec![], face: None, elements: vec![] };
        assert_eq!(serde_json::to_string(&picked).unwrap(), r#"{"type":"picked","entity":1,"entities":[3,1]}"#);
        let time: SceneCommand = serde_json::from_str(r#"{"type":"time","seconds":1.5}"#).unwrap();
        assert_eq!(time, SceneCommand::Time { seconds: 1.5, animation: None, playing: false });
        let shown: SceneCommand = serde_json::from_str(r#"{"type":"time","seconds":2,"animation":"intro","playing":true}"#).unwrap();
        assert_eq!(shown, SceneCommand::Time { seconds: 2.0, animation: Some("intro".into()), playing: true });
        let layers: SceneCommand =
            serde_json::from_str(r#"{"type":"layers","layers":[{"animation":"ajar","time":0.5,"weight":0.25}]}"#).unwrap();
        assert_eq!(layers, SceneCommand::Layers { layers: vec![ShownLayer { animation: "ajar".into(), time: 0.5, weight: 0.25 }] });
        let mode: SceneCommand = serde_json::from_str(r#"{"type":"gizmo","mode":"rotate"}"#).unwrap();
        assert_eq!(mode, SceneCommand::Gizmo { mode: GizmoMode::Rotate });
        let snap: SceneCommand = serde_json::from_str(r#"{"type":"snap","on":false,"rotate_degrees":5}"#).unwrap();
        assert_eq!(snap, SceneCommand::Snap(Snap { on: false, rotate_degrees: 5.0, ..Snap::default() }));
        let through: SceneCommand = serde_json::from_str(r#"{"type":"through","on":true}"#).unwrap();
        assert_eq!(through, SceneCommand::Through { on: true, entity: None });
        let through: SceneCommand = serde_json::from_str(r#"{"type":"through","on":true,"entity":3}"#).unwrap();
        assert_eq!(through, SceneCommand::Through { on: true, entity: Some(3) });
        let view: SceneCommand = serde_json::from_str(r#"{"type":"view","side":"top","wireframe":true}"#).unwrap();
        assert_eq!(view, SceneCommand::View { side: ViewSide::Top, split: false, wireframe: true });
        let controller: SceneCommand = serde_json::from_str(r#"{"type":"controller","controller":"fly"}"#).unwrap();
        assert_eq!(controller, SceneCommand::Controller { controller: CameraController::Fly });
        let fly: SceneCommand = serde_json::from_str(r#"{"type":"fly","on":true,"forward":1,"speed":8}"#).unwrap();
        assert_eq!(fly, SceneCommand::Fly(Flight { on: true, forward: 1.0, speed: 8.0, ..Flight::default() }));
        let visible: SceneCommand = serde_json::from_str(r#"{"type":"visible","on":false}"#).unwrap();
        assert_eq!(visible, SceneCommand::Visible { on: false });
        let play: SceneCommand = serde_json::from_str(r#"{"type":"play","on":true}"#).unwrap();
        assert_eq!(play, SceneCommand::Play { on: true });
        assert_eq!(serde_json::to_string(&SceneEvent::Playing { on: false }).unwrap(), r#"{"type":"playing","on":false}"#);
        let camera = SceneEvent::Camera { through: false, available: true, entity: None, flat: false };
        assert_eq!(serde_json::to_string(&camera).unwrap(), r#"{"type":"camera","through":false,"available":true}"#);
    }
}
