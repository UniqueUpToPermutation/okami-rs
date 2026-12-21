//! [`Editor`]: the scene being edited, in a world of the editor's own,
//! drawn offscreen by the real renderer through the editor's camera, the
//! gizmo (move, rotate, scale) drawn over it.
//!
//! The world is kept here (not in a sim workstream): the game is paused
//! (scene-editor.md E6), and everything the editor does (load a text, move
//! an entity, read where things are) is a direct change to it. The
//! editor workstream's `EditScene` block owns it (crate::blocks); tests
//! drive it by hand. Each frame, what changed goes to the render
//! workstream as a `RenderDelta` ([`Editor::frame`]), as the sim's does.

use okami_block::Engine;
use okami_sim::play::PlayScene;
use std::sync::Arc;

use okami_ecs::{
    Animator, Children, DynamicDelta, Entity, Parent, Scene, SceneBackend, SceneImporter, World, WorldTransform,
    propagate_transforms,
};
use okami_animation::Layer;
use okami_engine::visualizers::{self, Visualizers};
use okami_sim::{
    Collider, NavGraph,
    visualizers::{draw_collider, draw_nav_graph},
};
use okami_protocol::scene::{GizmoMode, Pointer, PointerButton, PointerKind, SceneEvent, ShownLayer, Snap};
use okami_visual::{
    Camera, DebugDraw, DebugLayer, EditorIcon, Icon, PickRequest, PlacedCamera, RenderDelta, RenderSceneGlobals, Transform,
    skinned_mesh::SkinnedDraw,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    text::TextDraw,
    okami_asset::{
        Asset, ContentPort, Font, Loaded, Material, Mesh, Release, Shader, Skeleton, Texture,
        import::{Importer, LoadContext},
    },
    glam::{EulerRot, Mat4, Quat, Vec2, Vec3, Vec4},
};

use crate::{
    camera::OrbitCamera,
    gizmo::{AXES, Gizmo, Handle},
};
use okami_preview::{
    icons::EditorIcons,
    viewport::{MAX_SIZE, Viewport},
};

/// Rendered pixels: RGBA8, sRGB, rows top-down.
pub type Image = okami_preview::Image;

/// A left press that moves less than this (pixels) before it's let go is
/// a click (it picks); further, a drag (it turns the view).
const CLICK_SLOP: f32 = 4.0;
/// How far around a click (pixels) a pick looks: thin things are hard to
/// hit exactly.
const PICK_RADIUS: u32 = 3;

/// A selected entity a gizmo drag moves, as it was when the drag began.
#[derive(Debug, Clone, Copy)]
struct Held {
    /// Its place in the file.
    index: usize,
    /// Its transform then (relative to its parent), and where it was in
    /// the world.
    start: Transform,
    start_world: Vec3,
    /// World → its parent's space, and the parent's rotation.
    to_parent: Mat4,
    parent_rotation: Quat,
}

/// The boxes round what's selected: the active entity's, the others'.
const SELECTED_ACTIVE: Vec4 = Vec4::new(1.0, 0.8, 0.25, 1.0);
const SELECTED: Vec4 = Vec4::new(1.0, 0.5, 0.1, 0.8);
/// The box round a selected entity that draws nothing (world units).
const MARKER: f32 = 0.3;
/// Their lines' width (pixels): wider than debug drawing's, to be seen.
const OUTLINE_WIDTH: f32 = 3.0;

/// How near the view's eye (world units) a camera's icon isn't drawn: from
/// Home the view is the camera's, its icon all over it.
const CAMERA_ICON_NEAR: f32 = 1.5;

/// A camera of the scene and its icon, shown or not by where the view is.
struct CameraIcon {
    camera: Entity,
    /// Its own `EditorIcon` (taken off it: the world's are always shown),
    /// else a camera.
    look: EditorIcon,
    shown: bool,
}

/// A gizmo handle being dragged.
#[derive(Debug, Clone)]
struct Drag {
    /// The active entity's place in the file (the gizmo's).
    entity: usize,
    handle: Handle,
    /// The gizmo when the drag began (the camera doesn't move meanwhile).
    gizmo: Gizmo,
    /// The active entity's transform then (relative to its parent).
    start: Transform,
    /// Every selected entity it moves (the active one first), but those
    /// under another selected one: they go with it.
    held: Vec<Held>,
    /// Where the pointer was then.
    pointer: Vec2,
    /// Where along the handle's axis the pointer was then (move, scale).
    along: f32,
    /// Moving in a plane: where the pointer's ray met it then.
    grab: Vec3,
    /// Rotating: the pointer from the gizmo's centre at the last move, and
    /// how far it has turned around it since the drag began (radians,
    /// clockwise on screen; past a whole turn too).
    last: Vec2,
    turned: f32,
    /// Whether it has moved yet (`moving` said).
    moved: bool,
    /// Ctrl (Cmd) held at the last move: snapping the other way.
    ctrl: bool,
}

/// What a drag on the viewport (not on the gizmo) does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Look {
    Turn,
    Pan,
}

/// The scene editor's scene: see the [module docs](self).
pub struct Editor {
    /// Loads what the scene text names, through content.
    load: LoadContext,
    /// What entities' `EditorIcon`s are drawn with (`None`: no content).
    icons: Option<EditorIcons>,
    camera_icons: Vec<CameraIcon>,
    viewport: Viewport,
    /// Asked for (`resize`): the size from the next frame on.
    resize: Option<(u32, u32)>,
    world: World,
    /// The editor's camera.
    camera: Entity,
    /// The text drawn now, and its entities: `entities[i]` is the file's
    /// `[[entity]]` `i`, all children of `root`.
    text: Option<String>,
    /// The scene's path in the content folder: its `#gen.out` names its
    /// own generators' outputs.
    path: Option<String>,
    root: Option<Entity>,
    entities: Vec<Entity>,
    /// The scene's own camera (the first in the file, else in a scene nested
    /// in it) and its entity, as
    /// the playhead has it: where Home goes, what `through` looks through.
    scene_camera: Option<(Entity, PlacedCamera)>,
    orbit: OrbitCamera,
    /// Looking through the scene's camera (only while it has one): the
    /// orbit camera takes over, from there, once the view is turned.
    through: bool,
    /// Home once the scene is placed (it was loaded, or Home asked).
    home_pending: bool,
    /// What's selected (places in the file), the active one (the gizmo's)
    /// last.
    selected: Vec<usize>,
    /// What the gizmo does, and how its drags snap.
    mode: GizmoMode,
    snap: Snap,
    /// The gizmo handle under the pointer.
    hover: Option<Handle>,
    drag: Option<Drag>,
    look: Option<Look>,
    /// Where a left press began that may still be a click (it hasn't
    /// moved [`CLICK_SLOP`] yet): the view doesn't turn until it has.
    click: Option<Vec2>,
    /// Ctrl/Cmd held at that press: what it picks is added to the
    /// selection, or taken out of it.
    click_toggle: bool,
    /// A click to pick at, mailed with the next frame's delta; whether it
    /// toggles.
    pick: Option<PickRequest>,
    pick_toggle: bool,
    /// A drop asked about ([`place`](Self::place)): its point, waiting for
    /// the renderer's pick to say what's under it.
    placing: Option<Vec3>,
    pointer: Vec2,
    /// The timeline's playhead, in seconds: `animation`'s tracks are drawn
    /// at it (wrapped if it loops; `None`: every animation's).
    time: f32,
    animation: Option<String>,
    /// A state machine's preview: these animations blended, instead of the
    /// playhead (until it's set again).
    shown: Option<Vec<ShownLayer>>,
    /// The tracks are to be applied again (a new text, playhead or loaded
    /// scene): not every frame, so a drag on an animated entity holds.
    animate_due: bool,
    /// The scene's globals (time, clear colour).
    globals: Entity,
    /// Playing ([`play`](Self::play)): the text's scene is out of the
    /// world (the play's is drawn instead); texts are only kept.
    playing: bool,
    /// Whether the view was the scene's camera before playing: again so
    /// once it stops.
    through_before: bool,
    /// The text is to be put into the world again, though it's the same
    /// (it was out while playing).
    respawn: bool,
    /// The debug visualizers turned on.
    visualizers: Visualizers,
}

impl Editor {
    /// A scene editor drawing into `viewport`, loading what scene texts
    /// name through `engine`'s content (added already), its scenes'
    /// background `clear_color` (linear RGB).
    pub fn new(engine: &Engine, viewport: Viewport, clear_color: [f32; 3]) -> Self {
        let load = LoadContext::new(okami_visual::okami_asset::registry().clone());
        port::<Texture>(engine, &load);
        port::<Font>(engine, &load);
        port::<Shader>(engine, &load);
        port::<Mesh>(engine, &load);
        port::<Skeleton>(engine, &load);
        port::<Material>(engine, &load);
        port::<Scene>(engine, &load);

        let mut world = World::new();
        let globals = world.spawn();
        let [r, g, b] = clear_color;
        world.insert(globals, RenderSceneGlobals { time: 0.0, clear_color: Vec4::new(r, g, b, 1.0) });
        let camera = world.spawn();
        let orbit = OrbitCamera::default();
        Self {
            icons: EditorIcons::new(&load),
            camera_icons: Vec::new(),
            load,
            viewport,
            visualizers: Visualizers::default(),
            resize: None,
            world,
            camera,
            text: None,
            path: None,
            root: None,
            entities: Vec::new(),
            scene_camera: None,
            orbit,
            through: false,
            home_pending: true,
            mode: GizmoMode::Translate,
            snap: Snap::default(),
            selected: Vec::new(),
            click_toggle: false,
            pick_toggle: false,
            hover: None,
            drag: None,
            look: None,
            click: None,
            pick: None,
            placing: None,
            pointer: Vec2::ZERO,
            time: 0.0,
            animation: None,
            shown: None,
            animate_due: false,
            globals,
            playing: false,
            through_before: false,
            respawn: false,
        }
    }

    /// Play: the text's scene, as its importer reads it, made a scene asset
    /// of its own (for the play to place as the game places its scene, in a
    /// world of its own), taken out of this world until
    /// [`stop`](Self::stop). Nothing selected is shown meanwhile. The view
    /// is the scene's camera (if it has one), as the game's is.
    pub fn play(&mut self) -> Result<PlayScene, String> {
        // A registry hands out a path's first asset: each play its own path.
        static PLAYS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let text = self.text.clone().ok_or("there's no scene to play yet")?;
        let (front, data) = self.load_text(&text)?;
        let n = PLAYS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = format!("editor:play/{n}");
        let scene = okami_visual::okami_asset::registry().insert(&ContentPort::made_in_code(|_| {}), &path, front, data.clone());
        if let Some(root) = self.root.take() {
            self.world.despawn(root);
        }
        self.entities.clear();
        self.drag = None;
        self.hover = None;
        self.look = None;
        self.click = None;
        self.playing = true;
        self.through_before = self.through;
        self.set_through(true);
        Ok(PlayScene { scene, data: Arc::new(data) })
    }

    /// Stop playing: the text's scene (as it is now) back in the world,
    /// seen as it was before.
    pub fn stop(&mut self) {
        if !std::mem::take(&mut self.playing) {
            return;
        }
        self.set_play_time(0.0);
        self.through = self.through_before;
        self.respawn = true;
        if let Some(text) = self.text.clone() {
            let _ = self.scene(&text);
        }
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Whether the mouse is the played game's: while the view is the
    /// camera the game knows. Else it's the editor's (turning the view).
    pub fn game_has_mouse(&self) -> bool {
        self.playing && self.through
    }

    /// The played scene's camera (its `entity` in the play's world) as the
    /// play left it: what Home and `through` use while playing.
    pub fn play_camera(&mut self, entity: Entity, camera: Camera) {
        if self.playing {
            // Its place comes with it or after (`play_camera_at`).
            let placed = match self.scene_camera {
                Some((was, placed)) if was == entity => PlacedCamera { camera, ..placed },
                _ => PlacedCamera::new(camera, Mat4::IDENTITY),
            };
            // The first it has, if the file had none to look through from the start.
            if self.scene_camera.replace((entity, placed)).is_none() {
                self.set_through(true);
            }
        }
    }

    /// The played scene's camera moved: its world transform now.
    pub fn play_camera_at(&mut self, world: Mat4) {
        if self.playing
            && let Some((_, placed)) = &mut self.scene_camera
        {
            *placed = PlacedCamera::new(placed.camera, world);
        }
    }

    /// The scene's camera's entity (in the play's world while playing).
    pub fn scene_camera(&self) -> Option<Entity> {
        self.scene_camera.map(|(entity, _)| entity)
    }

    /// The scene's time (what materials read), as the play has it.
    pub fn set_play_time(&mut self, seconds: f64) {
        if let Some(globals) = self.world.get::<RenderSceneGlobals>(self.globals)
            && globals.time != seconds
        {
            let globals = RenderSceneGlobals { time: seconds, ..globals.clone() };
            self.world.insert(self.globals, globals);
        }
    }

    /// `text` read as the content importer reads a scene file: its front
    /// end and its entities' data.
    fn load_text(&self, text: &str) -> Result<(Scene, DynamicDelta), String> {
        let load = || SceneImporter::load(text.as_bytes(), &self.load);
        let loaded = match &self.path {
            Some(path) => self.load.within(path, load),
            None => load(),
        };
        loaded.map_err(|err| err.to_string())
    }

    /// The frames' size now (a resize asked for counts from the next).
    pub fn size(&self) -> (u32, u32) {
        self.viewport.size()
    }

    fn size_vec(&self) -> Vec2 {
        let (width, height) = self.size();
        Vec2::new(width as f32, height as f32)
    }

    /// Draw frames `width` × `height` from the next one on (a frame being
    /// drawn keeps its size).
    pub fn resize(&mut self, width: u32, height: u32) {
        self.resize = Some((width.clamp(1, MAX_SIZE), height.clamp(1, MAX_SIZE)));
    }

    /// The camera back home: the scene's camera, else the scene in view.
    pub fn home(&mut self) {
        self.home_pending = true;
    }

    pub fn orbit(&self) -> OrbitCamera {
        self.orbit
    }

    /// Look through the scene's camera (`on`), as the playhead has it,
    /// or through the orbit camera, from where it was. Without a scene
    /// camera, stays off.
    pub fn set_through(&mut self, on: bool) {
        if !on && let Some((_, camera)) = self.scene_camera.filter(|_| self.through) {
            self.orbit = OrbitCamera::looking(&camera, self.distance_ahead(&camera));
        }
        self.through = on && self.scene_camera.is_some();
    }

    /// Whether the view is the scene's camera now.
    pub fn through(&self) -> bool {
        self.through
    }

    /// Whether the scene has a camera to look through.
    pub fn has_camera(&self) -> bool {
        self.scene_camera.is_some()
    }

    /// The camera drawn through: the scene's, or the orbit camera, which
    /// takes the scene camera's exposure, tone mapping and gamma (the picture
    /// looks as the game's does from anywhere).
    pub fn view(&self) -> PlacedCamera {
        let orbit = self.orbit.camera();
        match self.scene_camera {
            Some((_, scene)) if self.through => scene,
            Some((_, scene)) => {
                let Camera { exposure, tonemap, gamma, .. } = scene.camera;
                PlacedCamera { camera: Camera { exposure, tonemap, gamma, ..orbit.camera }, ..orbit }
            }
            None => orbit,
        }
    }

    /// How far ahead of `camera` the scene is (the middle of what it draws,
    /// else of everything but cameras): what the view turns around from
    /// there. A camera doesn't say what it looks at. Nothing ahead: as far
    /// as the view's was.
    fn distance_ahead(&self, camera: &PlacedCamera) -> f32 {
        let world = &self.world;
        let drawn = |e: Entity| {
            world.get::<MeshDraw>(e).is_some() || world.get::<SkinnedDraw>(e).is_some() || world.get::<TextDraw>(e).is_some()
        };
        let places = |pick: &dyn Fn(Entity) -> bool| -> Vec<Vec3> {
            let all = world.storage::<WorldTransform>().into_iter().flat_map(|s| s.iter());
            all.filter(|&(e, _)| pick(e)).map(|(_, w)| w.matrix().w_axis.truncate()).collect()
        };
        let mut points = places(&drawn);
        if points.is_empty() {
            points = places(&|e| e != self.camera && self.camera_icons.iter().all(|c| c.camera != e));
        }
        let middle = points.iter().sum::<Vec3>() / points.len().max(1) as f32;
        let ahead = (middle - camera.eye).dot(camera.forward());
        if points.is_empty() || ahead.is_nan() || ahead < 0.1 { self.orbit.distance } else { ahead }
    }

    /// How many entities the file has (as last loaded).
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// The world entity of the file's entity `index`.
    pub fn entity(&self, index: usize) -> Option<Entity> {
        self.entities.get(index).copied()
    }

    /// The world the scene is in (as drawn).
    pub fn world(&self) -> &World {
        &self.world
    }

    /// The scene's path in the content folder (`scenes/main.scene.toml`):
    /// what its `#gen.out` parts are of (its own generators).
    pub fn set_path(&mut self, path: &str) {
        self.path = Some(path.to_owned());
    }

    /// Draw `text` (a scene file) instead of the scene drawn now; the
    /// number of its entities. A text that doesn't load isn't drawn (the
    /// last good one stays): why, as an error. The same text again changes
    /// nothing.
    pub fn scene(&mut self, text: &str) -> Result<usize, String> {
        if self.text.as_deref() == Some(text) && !self.respawn {
            return Ok(self.entities.len());
        }
        let (front, data) = self.load_text(text)?;
        if self.playing {
            // Kept for when the play stops: the play's scene is drawn.
            self.text = Some(text.to_owned());
            return Ok(front.entities.len());
        }
        self.respawn = false;
        // The new one first, then the old one away: what both use stays
        // loaded (no release and load again).
        let root = self.world.spawn();
        let mut entities = data.spawn_into(&mut self.world);
        for &entity in &entities {
            if self.world.get::<Parent>(entity).is_none() {
                self.world.insert(entity, Parent::new(root));
            }
        }
        // The file's entities: not its tracks' (the last, if it has some).
        entities.retain(|&e| self.world.get::<Animator>(e).is_none());
        if let Some(old) = self.root.replace(root) {
            self.world.despawn(old);
        }
        let first = self.text.is_none();
        self.scene_camera = None; // the new text's, found by settle
        self.entities = entities;
        self.text = Some(text.to_owned());
        self.drag = None;
        self.animate_due = true;
        if first {
            self.home_pending = true;
        }
        self.settle();
        Ok(self.entities.len())
    }

    /// Move the timeline's playhead to `seconds` in `animation`: the scene
    /// is drawn with its tracks at that time, the other animations' fields
    /// as the file has them (`None`: every animation at that time).
    pub fn set_time(&mut self, seconds: f32, animation: Option<String>) {
        let seconds = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        if self.time != seconds || self.animation != animation || self.shown.is_some() {
            self.time = seconds;
            self.animation = animation;
            self.shown = None;
            self.animate_due = true;
        }
    }

    /// Show these animations blended (a state machine's preview) until the
    /// playhead is set again. Layers naming no animation are left out.
    pub fn show_layers(&mut self, layers: Vec<ShownLayer>) {
        if self.shown.as_ref() != Some(&layers) {
            self.shown = Some(layers);
            self.animate_due = true;
        }
    }

    /// The playhead, in seconds.
    pub fn time(&self) -> f32 {
        self.time
    }

    /// Select the file's entity `index` alone, the gizmo on it (`None`:
    /// nothing).
    pub fn select(&mut self, index: Option<usize>) {
        self.select_many(index, index.as_slice());
    }

    /// Select the file's `entities`, the gizmo on `active` (one of them:
    /// else the last).
    pub fn select_many(&mut self, active: Option<usize>, entities: &[usize]) {
        let mut selected: Vec<usize> = Vec::with_capacity(entities.len() + 1);
        for &index in entities {
            if !selected.contains(&index) {
                selected.push(index);
            }
        }
        if let Some(active) = active {
            selected.retain(|&i| i != active);
            selected.push(active);
        }
        if self.selected != selected {
            self.selected = selected;
            self.drag = None;
            self.hover = None;
        }
    }

    /// The active entity: the gizmo's.
    pub fn selected(&self) -> Option<usize> {
        self.selected.last().copied()
    }

    /// Everything selected, the active one last.
    pub fn selection(&self) -> &[usize] {
        &self.selected
    }

    /// What the gizmo does from now on (a drag in progress ends).
    pub fn set_mode(&mut self, mode: GizmoMode) {
        if self.mode != mode {
            self.mode = mode;
            self.drag = None;
            self.hover = None;
        }
    }

    pub fn mode(&self) -> GizmoMode {
        self.mode
    }

    /// How gizmo drags snap from now on (Ctrl/Cmd held: the other way).
    pub fn set_snap(&mut self, snap: Snap) {
        self.snap = snap;
    }

    pub fn snap(&self) -> Snap {
        self.snap
    }

    /// The gizmo handle under the pointer, or being dragged.
    pub fn active_handle(&self) -> Option<Handle> {
        self.drag.as_ref().map(|d| d.handle).or(self.hover)
    }

    /// The pointer did something over the viewport: what the editor
    /// should hear of it (a gizmo drag).
    pub fn pointer(&mut self, pointer: Pointer) -> Vec<SceneEvent> {
        let at = Vec2::new(pointer.x, pointer.y);
        let delta = at - self.pointer;
        self.pointer = at;
        let mut events = Vec::new();
        match pointer.kind {
            PointerKind::Down => {
                let gizmo = (pointer.button == PointerButton::Left).then(|| self.gizmo()).flatten();
                if let Some((gizmo, handle)) = gizmo.and_then(|g| g.hit(at).map(|handle| (g, handle))) {
                    self.start_drag(gizmo, handle, at);
                } else {
                    self.look = Some(match (pointer.button, pointer.shift) {
                        (PointerButton::Middle, _) | (_, true) => Look::Pan,
                        _ => Look::Turn,
                    });
                    self.click = (pointer.button == PointerButton::Left && !pointer.shift).then_some(at);
                    self.click_toggle = pointer.ctrl;
                }
            }
            PointerKind::Move => {
                if let Some(mut drag) = self.drag.clone() {
                    drag.ctrl = pointer.ctrl;
                    if let Some(event) = self.drag_to(drag, at) {
                        events.push(event);
                    }
                } else if let Some(look) = self.look {
                    // Still a click: the view holds. Past it, the view
                    // turns by all the pointer moved.
                    let delta = match self.click {
                        Some(start) if at.distance(start) < CLICK_SLOP => return events,
                        Some(start) => {
                            self.click = None;
                            at - start
                        }
                        None => delta,
                    };
                    self.set_through(false);
                    match look {
                        Look::Turn => self.orbit.turn(delta),
                        Look::Pan => self.orbit.pan(delta, self.size_vec().y),
                    }
                } else {
                    self.hover = self.gizmo().and_then(|g| g.hit(at));
                }
            }
            PointerKind::Up | PointerKind::Leave => {
                if let Some(drag) = self.drag.take()
                    && drag.moved
                {
                    // One per entity moved, the last without `more`.
                    let mut moves: Vec<SceneEvent> = drag
                        .held
                        .iter()
                        .filter_map(|held| {
                            let entity = *self.entities.get(held.index)?;
                            let now = self.world.get::<Transform>(entity).copied().unwrap_or_default();
                            Some(moved(held.index, drag.gizmo.mode, &held.start, &now, true))
                        })
                        .collect();
                    if let Some(SceneEvent::Moved { more, .. }) = moves.last_mut() {
                        *more = false;
                    }
                    events.extend(moves);
                }
                self.look = None;
                if let Some(start) = self.click.take()
                    && pointer.kind == PointerKind::Up
                {
                    let (x, y) = (start.x.max(0.0).round() as u32, start.y.max(0.0).round() as u32);
                    self.pick = Some(PickRequest { x, y, radius: PICK_RADIUS });
                    self.pick_toggle = self.click_toggle;
                }
                if pointer.kind == PointerKind::Leave {
                    self.hover = None;
                }
            }
            PointerKind::Wheel => {
                self.set_through(false);
                self.orbit.zoom(pointer.delta);
            }
        }
        events
    }

    /// The click to pick at, if there's one to ask the renderer about (with
    /// the next frame's delta: the renderer draws only when one comes).
    pub fn take_pick(&mut self) -> Option<PickRequest> {
        self.pick.take()
    }

    /// The renderer picked `entity` (or nothing): select the file's entity
    /// it is or is part of (an entity of a nested scene: the file's entity
    /// holding it), and say which: the active one and everything selected.
    /// A Ctrl/Cmd-click adds it to the selection, or takes it out (nothing
    /// picked: the selection stays).
    pub fn picked(&mut self, entity: Option<Entity>) -> (Option<usize>, Vec<usize>) {
        let index = self.file_entity(entity);
        if std::mem::take(&mut self.pick_toggle) {
            if let Some(index) = index {
                let mut selected = self.selected.clone();
                if selected.contains(&index) {
                    selected.retain(|&i| i != index);
                    let active = selected.last().copied();
                    self.select_many(active, &selected);
                } else {
                    selected.push(index);
                    self.select_many(Some(index), &selected);
                }
            }
        } else {
            self.select(index);
        }
        (self.selected(), self.selected.clone())
    }

    /// The file's entity `entity` is or is part of.
    fn file_entity(&self, entity: Option<Entity>) -> Option<usize> {
        let mut at = entity;
        loop {
            let entity = at?;
            if let Some(index) = self.entities.iter().position(|&e| e == entity) {
                return Some(index);
            }
            at = self.world.get::<Parent>(entity).map(|p| p.get());
        }
    }

    /// Something dropped at pixel (`x`, `y`): where its ray meets the
    /// ground (y = 0), else in front of the camera (as far as what
    /// it turns around); and a pick there, to say what's under it
    /// ([`placed`](Self::placed)).
    pub fn place(&mut self, x: f32, y: f32) {
        let size = self.size_vec();
        let camera = self.view();
        let inverse = camera.view_proj(size.x / size.y.max(1.0)).inverse();
        let ndc = Vec2::new(x / size.x.max(1.0) * 2.0 - 1.0, 1.0 - y / size.y.max(1.0) * 2.0);
        let near = inverse.project_point3(ndc.extend(0.0));
        let ray = (inverse.project_point3(ndc.extend(1.0)) - near).normalize_or_zero();
        let distance = if self.through { self.distance_ahead(&camera) } else { self.orbit.distance };
        let ahead = camera.eye + ray * distance;
        let ground = (ray.y < -1e-3).then(|| near + ray * (-near.y / ray.y)).filter(|p| p.is_finite() && p.distance(camera.eye) < 1e4);
        self.placing = Some(ground.unwrap_or(ahead));
        self.pick = Some(PickRequest { x: x.max(0.0) as u32, y: y.max(0.0) as u32, radius: 0 });
        self.pick_toggle = false;
    }

    /// The renderer picked `entity` for a drop asked about: its point and
    /// the file's entity under it (nothing selected). `None`: no drop was
    /// waiting (a click's pick).
    pub fn placed(&mut self, entity: Option<Entity>) -> Option<(Vec3, Option<usize>)> {
        let point = self.placing.take()?;
        Some((point, self.file_entity(entity)))
    }

    /// The gizmo on the selected entity, if it's in the world. None on what
    /// the view is at (the scene's camera, looked through or from Home):
    /// there's no seeing it from inside.
    pub fn gizmo(&self) -> Option<Gizmo> {
        let entity = *self.entities.get(self.selected()?)?;
        let (_, rotation, origin) = self.world.get::<WorldTransform>(entity)?.matrix().to_scale_rotation_translation();
        let view = self.view();
        if origin.distance(view.eye) < view.camera.near {
            return None;
        }
        // Scaling is along the entity's own axes; moving and turning, the world's.
        let axes = match self.mode {
            GizmoMode::Scale => AXES.map(|axis| (rotation * axis).normalize_or(axis)),
            GizmoMode::Translate | GizmoMode::Rotate => AXES,
        };
        Some(Gizmo::new(self.mode, origin, axes, &view, self.size_vec()))
    }

    fn start_drag(&mut self, gizmo: Gizmo, handle: Handle, at: Vec2) {
        let Some(index) = self.selected() else { return };
        if self.entities.get(index).is_none() {
            return;
        }
        let along = match (gizmo.mode, handle) {
            (GizmoMode::Translate | GizmoMode::Scale, Handle::Axis(axis)) => match gizmo.along(gizmo.axes[axis], at) {
                Some(along) => along,
                None => return,
            },
            _ => 0.0,
        };
        let grab = match plane_normal(&gizmo, handle) {
            Some(normal) => match gizmo.on_plane(normal, at) {
                Some(grab) => grab,
                None => return, // seen edge on: nowhere on it to hold
            },
            None => Vec3::ZERO,
        };
        let Some(active) = self.held(index) else {
            return; // a parent scaled to nothing: nowhere to move to
        };
        // The others selected, but those under another selected entity
        // (they go with it); one that can't move stays.
        let picked: Vec<Entity> = self.selected.iter().filter_map(|&i| self.entities.get(i).copied()).collect();
        let others = self.selected.iter().filter(|&&i| i != index).filter_map(|&i| {
            let entity = *self.entities.get(i)?;
            let mut up = self.world.get::<Parent>(entity).map(|p| p.get());
            while let Some(parent) = up {
                if picked.contains(&parent) {
                    return None;
                }
                up = self.world.get::<Parent>(parent).map(|p| p.get());
            }
            self.held(i)
        });
        let held: Vec<Held> = std::iter::once(active).chain(others).collect();
        let centre = gizmo.screen(gizmo.origin).unwrap_or(at);
        self.drag = Some(Drag {
            entity: index,
            handle,
            gizmo,
            start: active.start,
            held,
            pointer: at,
            along,
            grab,
            last: at - centre,
            turned: 0.0,
            moved: false,
            ctrl: false,
        });
    }

    /// The file's entity `index` as a drag begins, if it can move (its
    /// parent isn't scaled to nothing).
    fn held(&self, index: usize) -> Option<Held> {
        let entity = *self.entities.get(index)?;
        let parent = self.world.get::<Parent>(entity).map(|p| p.get());
        let parent_world =
            parent.and_then(|p| self.world.get::<WorldTransform>(p)).map_or(Mat4::IDENTITY, |w| w.matrix());
        let to_parent = parent_world.inverse();
        if !to_parent.is_finite() {
            return None;
        }
        let (_, parent_rotation, _) = parent_world.to_scale_rotation_translation();
        let start = self.world.get::<Transform>(entity).copied().unwrap_or_default();
        // From its own transform, not its `WorldTransform`: that lags a
        // drag just made until the next frame.
        let start_world = parent_world.transform_point3(start.translation);
        Some(Held { index, start, start_world, to_parent, parent_rotation })
    }

    /// The dragged entities as the pointer at `at` makes them: moved along
    /// the arrow (all by as much), turned around the ring's axis (all
    /// around the gizmo), or scaled (each in place, by as much).
    fn drag_to(&mut self, mut drag: Drag, at: Vec2) -> Option<SceneEvent> {
        let gizmo = drag.gizmo;
        /// What the drag does to each held entity.
        enum Change {
            Move(Vec3),
            Turn(Quat),
            Scale(Vec3),
        }
        // In whole steps when snapping (Ctrl/Cmd: the other way).
        let snapping = self.snap.on != drag.ctrl;
        let step = |x: f32, size: f32| if snapping && size.is_finite() && size > 0.0 { (x / size).round() * size } else { x };
        let snap = self.snap;
        let change = match (gizmo.mode, drag.handle) {
            (GizmoMode::Translate, Handle::Axis(axis)) => {
                let along = gizmo.along(gizmo.axes[axis], at)?;
                Change::Move(gizmo.axes[axis] * step(along - drag.along, snap.translate))
            }
            (GizmoMode::Translate, Handle::Plane(_) | Handle::Centre) => {
                let now = gizmo.on_plane(plane_normal(&gizmo, drag.handle)?, at)?;
                Change::Move(Vec3::from((now - drag.grab).to_array().map(|x| step(x, snap.translate))))
            }
            (GizmoMode::Rotate, Handle::Axis(axis)) => {
                let now = at - gizmo.screen(gizmo.origin)?;
                if now.length() < 2.0 || drag.last.length() < 2.0 {
                    drag.last = now;
                    self.drag = Some(drag);
                    return None; // too near the centre to say which way
                }
                drag.turned += drag.last.perp_dot(now).atan2(drag.last.dot(now));
                drag.last = now;
                // On screen (y down) a positive turn is clockwise; turning
                // around an axis pointing at the viewer, positive is
                // anticlockwise.
                let toward = gizmo.axes[axis].dot(gizmo.eye - gizmo.origin) > 0.0;
                let angle = if toward { -drag.turned } else { drag.turned };
                let angle = step(angle.to_degrees(), snap.rotate_degrees).to_radians();
                Change::Turn(Quat::from_axis_angle(gizmo.axes[axis], angle))
            }
            (GizmoMode::Scale, Handle::Axis(axis)) => {
                let along = gizmo.along(gizmo.axes[axis], at)?;
                if drag.along.abs() < 1e-6 {
                    return None;
                }
                let start = drag.start.scale[axis];
                let scaled = start * (along / drag.along).max(0.01);
                // A step bigger, or smaller, never to nothing (the active
                // entity's; the others by as much).
                let snapped = start + step(scaled - start, snap.scale);
                let now = if snapped > 0.0 { snapped } else { scaled };
                let mut factor = Vec3::ONE;
                factor[axis] = if start.abs() > 1e-6 { now / start } else { (along / drag.along).max(0.01) };
                Change::Scale(factor)
            }
            (GizmoMode::Scale, Handle::Centre) => {
                let moved = at - drag.pointer;
                // Right or up: bigger; doubled every 100 pixels.
                let mut factor = ((moved.x - moved.y) / 100.0).exp2();
                // Snapped on its largest axis, the others in proportion.
                let largest = drag.start.scale.abs().max_element();
                if largest > 0.0 {
                    let snapped = largest + step(largest * factor - largest, snap.scale);
                    if snapped > 0.0 {
                        factor = snapped / largest;
                    }
                }
                Change::Scale(Vec3::splat(factor))
            }
            _ => return None,
        };
        // Turning: around the active entity (held first), where it was.
        let pivot = drag.held.first().map_or(gizmo.origin, |h| h.start_world);
        for held in &drag.held {
            let Some(&entity) = self.entities.get(held.index) else { continue };
            let mut transform = held.start;
            match change {
                Change::Move(offset) => transform.translation = held.to_parent.transform_point3(held.start_world + offset),
                // The one turned around stays put (no rounding off).
                Change::Turn(turn) if held.index == drag.entity => {
                    transform.rotation =
                        (held.parent_rotation.inverse() * turn * held.parent_rotation * held.start.rotation).normalize();
                }
                Change::Turn(turn) => {
                    let world = pivot + turn * (held.start_world - pivot);
                    transform.translation = held.to_parent.transform_point3(world);
                    transform.rotation =
                        (held.parent_rotation.inverse() * turn * held.parent_rotation * held.start.rotation).normalize();
                }
                Change::Scale(factor) => transform.scale = held.start.scale * factor,
            }
            self.world.insert(entity, transform);
        }
        let first = !drag.moved;
        drag.moved = true;
        let entity = drag.entity;
        self.drag = Some(drag);
        first.then_some(SceneEvent::Moving { entity })
    }

    /// A scene content loaded (one the edited scene nests: a prefab).
    pub fn scene_loaded(&mut self, loaded: Loaded<Scene>) {
        let backend = match loaded.result {
            Ok(contents) => SceneBackend::Loaded(contents.data),
            Err(err) => SceneBackend::Failed(err),
        };
        self.world.set_asset(loaded.key, backend);
        // A nested scene may bring tracks.
        self.animate_due = true;
    }

    /// A scene content let go of.
    pub fn scene_released(&mut self, release: Release<Scene>) {
        self.world.remove_asset::<SceneBackend>(release.key);
    }

    /// The next frame: what changed since the last one into `delta`, and
    /// the gizmo (its handle under the pointer or dragged highlighted) into
    /// `draw`'s on-top layer, both for the render workstream (the drawing
    /// mailed before the delta, so the same frame draws both). Call it only
    /// while no frame is being drawn (the size may change here).
    pub fn frame(&mut self, delta: &mut RenderDelta, draw: &mut DebugDraw) {
        if let Some((width, height)) = self.resize.take() {
            self.viewport.resize(width, height);
        }
        self.settle();
        if std::mem::take(&mut self.home_pending) {
            self.orbit = match &self.scene_camera {
                Some((_, camera)) => OrbitCamera::looking(camera, self.distance_ahead(camera)),
                None => self.framing(),
            };
        }
        let view = self.view();
        if self.world.get::<Camera>(self.camera) != Some(&view.camera) {
            self.world.insert(self.camera, view.camera);
        }
        if self.world.get::<Transform>(self.camera) != Some(&view.transform()) {
            self.world.insert(self.camera, view.transform());
            // (`settle`'s is done.)
            self.world.insert(self.camera, WorldTransform(view.transform().to_matrix()));
        }
        self.show_camera_icons(view.eye);
        self.world.collect(delta);
        if self.playing {
            return; // the play draws (its own debug drawing)
        }
        self.visualize(draw);
        self.outline(&mut draw.on_top);
        if let Some(gizmo) = self.gizmo() {
            gizmo.debug(&mut draw.on_top, self.active_handle());
        }
    }

    /// The debug visualizers to draw (VS Code's Debugging tab).
    pub fn set_visualizers(&mut self, shown: Visualizers) {
        self.visualizers = shown;
    }

    /// The visualizers that are on, of the scene as the file has it, as the
    /// sim draws them when it runs (`DrawVisualizers`; the renderer draws
    /// its own). What only the game makes isn't here.
    fn visualize(&self, draw: &mut DebugDraw) {
        let placed = |entity| self.world.get::<WorldTransform>(entity).map_or(Mat4::IDENTITY, |w| w.matrix());
        if self.visualizers.has(visualizers::NAVIGATION) {
            for (entity, graph) in self.world.storage::<NavGraph>().into_iter().flat_map(|s| s.iter()) {
                draw_nav_graph(draw, graph, placed(entity));
            }
        }
        if self.visualizers.has(visualizers::COLLIDERS) {
            for (entity, collider) in self.world.storage::<Collider>().into_iter().flat_map(|s| s.iter()) {
                draw_collider(draw, collider, placed(entity));
            }
        }
    }

    /// A box round each selected entity (the active one brighter): one
    /// mesh's own (turned with it), the box holding all it draws (a group,
    /// a nested scene), or a small one where it is (nothing drawn), as
    /// big as its icon if it has one (a light, a camera, an `EditorIcon`).
    fn outline(&self, layer: &mut DebugLayer) {
        let active = self.selected();
        for &index in &self.selected {
            let Some(&entity) = self.entities.get(index) else { continue };
            let color = if Some(index) == active { SELECTED_ACTIVE } else { SELECTED };
            let boxes = self.drawn_boxes(entity);
            match boxes[..] {
                [one] => {
                    layer.box_lines_width(one, OUTLINE_WIDTH, color);
                }
                [] => {
                    let at = self.world.get::<WorldTransform>(entity).map_or(Vec3::ZERO, |w| w.matrix().w_axis.truncate());
                    // Not one round the eye (the scene's camera, looked
                    // through or from Home): it would cross the whole view.
                    let size = self.world.get::<SpriteDraw>(entity).map_or(MARKER, |icon| icon.size.max_element());
                    if (at - self.view().eye).abs().max_element() <= size {
                        continue;
                    }
                    layer.box_lines_width(Mat4::from_translation(at) * Mat4::from_scale(Vec3::splat(size)), OUTLINE_WIDTH, color);
                }
                _ => {
                    let corners = boxes.iter().flat_map(|&b| {
                        (0..8).map(move |i| {
                            let unit = Vec3::new((i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32) - Vec3::splat(0.5);
                            b.transform_point3(unit)
                        })
                    });
                    let (min, max) = corners.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), p| (lo.min(p), hi.max(p)));
                    let around = Mat4::from_translation((min + max) * 0.5) * Mat4::from_scale(max - min);
                    layer.box_lines_width(around, OUTLINE_WIDTH, color);
                }
            }
        }
    }

    /// The boxes of the meshes `root` and everything under it draw, each
    /// as the world matrix of a unit cube (−0.5..0.5) round its mesh.
    fn drawn_boxes(&self, root: Entity) -> Vec<Mat4> {
        let mut boxes = Vec::new();
        let mut stack = vec![root];
        while let Some(entity) = stack.pop() {
            // Its mesh's bounds, once loaded.
            let bounds = |mesh: &Mesh| (mesh.vertices > 0).then_some((mesh.min, mesh.max));
            let mesh = match (self.world.get::<MeshDraw>(entity), self.world.get::<SkinnedDraw>(entity)) {
                (Some(draw), _) => draw.mesh.get().and_then(bounds),
                (None, Some(draw)) => draw.mesh.get().and_then(bounds),
                (None, None) => None,
            };
            if let (Some((min, max)), Some(world)) = (mesh, self.world.get::<WorldTransform>(entity)) {
                // A flat mesh (a floor) still gets a box to see.
                let size = (max - min).max(Vec3::splat(1e-3));
                boxes.push(world.matrix() * Mat4::from_translation((min + max) * 0.5) * Mat4::from_scale(size));
            }
            if let Some(children) = self.world.get::<Children>(entity) {
                stack.extend(children.iter());
            }
        }
        boxes
    }

    /// The world as it should be drawn: nested scenes in, only the
    /// editor's camera, every world transform from the hierarchy.
    fn settle(&mut self) {
        self.world.expand_prefabs();
        if std::mem::take(&mut self.animate_due) {
            self.animate();
        }
        // The scene's camera as the tracks left it, before it's taken out:
        // the first in the file the first time (else one in a scene nested in
        // it, once that's loaded), the same entity after that (it has one
        // only once the tracks have put it back).
        let entity = match self.scene_camera {
            Some((entity, _)) => Some(entity),
            None => {
                let has_one = |&e: &Entity| self.world.get::<Camera>(e).is_some();
                let nested = || self.world.storage::<Camera>()?.iter().map(|(e, _)| e).filter(|&e| e != self.camera).min();
                self.entities.iter().copied().find(has_one).or_else(nested)
            }
        };
        if let Some(entity) = entity
            && let Some(&camera) = self.world.get::<Camera>(entity)
        {
            self.scene_camera = Some((entity, PlacedCamera::new(camera, Mat4::IDENTITY))); // (placed below)
        }
        self.through &= self.scene_camera.is_some();
        let cameras: Vec<Entity> = self
            .world
            .storage::<Camera>()
            .map(|s| s.iter().map(|(e, _)| e).filter(|&e| e != self.camera).collect())
            .unwrap_or_default();
        for entity in cameras {
            self.world.remove::<Camera>(entity);
            if self.camera_icons.iter().all(|c| c.camera != entity) {
                let own = self.world.remove::<EditorIcon>(entity);
                let look = own.unwrap_or(EditorIcon { icon: Icon::DeviceCameraVideo, ..EditorIcon::default() });
                self.camera_icons.push(CameraIcon { camera: entity, look, shown: false });
            }
        }
        // Those of a scene gone from the world (another text, a play).
        self.camera_icons.retain(|c| self.world.contains(c.camera));
        if let Some(icons) = &mut self.icons {
            icons.show(&mut self.world);
            icons.show_lights(&mut self.world);
        }
        propagate_transforms(&mut self.world);
        // A play's camera is in its own world (`play_camera_at`).
        if !self.playing
            && let Some((entity, placed)) = &mut self.scene_camera
        {
            let world = self.world.get::<WorldTransform>(*entity).map_or(Mat4::IDENTITY, |w| w.matrix());
            *placed = PlacedCamera::new(placed.camera, world);
        }
    }

    /// The cameras' icons shown, but those the view's `eye` is at. One that
    /// draws a sprite of its own keeps that.
    fn show_camera_icons(&mut self, eye: Vec3) {
        let Some(icons) = &mut self.icons else { return };
        for c in &mut self.camera_icons {
            let at = self.world.get::<WorldTransform>(c.camera).map_or(Vec3::ZERO, |w| w.matrix().w_axis.truncate());
            let near = at.distance(eye) < CAMERA_ICON_NEAR;
            if near && c.shown {
                self.world.remove::<SpriteDraw>(c.camera);
                c.shown = false;
            } else if !near && !c.shown && self.world.get::<SpriteDraw>(c.camera).is_none() {
                icons.show_one(&mut self.world, c.camera, &c.look);
                c.shown = true;
            }
        }
    }

    /// Every animated component as its tracks make it at the playhead, or
    /// as a machine's preview shows them (nested scenes' too: their
    /// animations by the same names). A value a component refuses is
    /// skipped.
    fn animate(&mut self) {
        let animators: Vec<Animator> =
            self.world.storage::<Animator>().map(|s| s.iter().map(|(_, a)| a.clone()).collect()).unwrap_or_default();
        for animator in &animators {
            let values: Vec<_> = match &self.shown {
                Some(shown) => {
                    let layers = shown
                        .iter()
                        .filter(|l| l.time.is_finite() && l.weight.is_finite())
                        .filter_map(|l| Some(Layer { clip: animator.animation_index(&l.animation)?, time: l.time, weight: l.weight.clamp(0.0, 1.0) }))
                        .collect();
                    // Kept near what's shown: a spin fading out doesn't jump.
                    let world = &self.world;
                    animator.values_of_near(layers, |e| world.get::<Transform>(e).map(|t| t.rotation)).collect()
                }
                None => animator.values_at(self.time, self.animation.as_deref()).collect(),
            };
            for (target, value) in values {
                if let Ok(value) = value {
                    value.insert_into(&mut self.world, target);
                }
            }
        }
    }

    /// The camera with every entity of the scene in view.
    fn framing(&self) -> OrbitCamera {
        let points: Vec<Vec3> = self
            .entities
            .iter()
            .filter_map(|&e| self.world.get::<WorldTransform>(e))
            .map(|w| w.matrix().w_axis.truncate())
            .collect();
        if points.is_empty() {
            return OrbitCamera::default();
        }
        let centre = points.iter().sum::<Vec3>() / points.len() as f32;
        let radius = points.iter().map(|p| p.distance(centre)).fold(0.0, f32::max) + 1.0;
        OrbitCamera::framing(centre, radius)
    }
}

/// The plane a move handle moves in, across this (`None`: not one that
/// moves in a plane): a square's axis, or for the middle box the camera's
/// looking direction (the plane facing it).
fn plane_normal(gizmo: &Gizmo, handle: Handle) -> Option<Vec3> {
    match (gizmo.mode, handle) {
        (GizmoMode::Translate, Handle::Plane(axis)) => Some(gizmo.axes[axis]),
        (GizmoMode::Translate, Handle::Centre) => Some(gizmo.forward),
        _ => None,
    }
}

/// What a drag in `mode` changed of `entity`'s transform (`start` →
/// `now`), as the editor writes it: a moved entity's translation, a turned
/// one's rotation (Euler degrees, X then Y then Z), a scaled one's scale;
/// and its translation whenever that changed (one of several turned around
/// the gizmo moves round it).
fn moved(entity: usize, mode: GizmoMode, start: &Transform, now: &Transform, more: bool) -> SceneEvent {
    let (mut translation, mut rotation_degrees, mut scale) = (None, None, None);
    match mode {
        GizmoMode::Translate => translation = Some(now.translation.to_array()),
        GizmoMode::Rotate => {
            let (x, y, z) = now.rotation.to_euler(EulerRot::XYZ);
            rotation_degrees = Some([x.to_degrees(), y.to_degrees(), z.to_degrees()]);
        }
        GizmoMode::Scale => scale = Some(now.scale.to_array()),
    }
    if translation.is_none() && now.translation.distance(start.translation) > 1e-5 {
        translation = Some(now.translation.to_array());
    }
    SceneEvent::Moved { entity, translation, rotation_degrees, scale, more }
}

/// Load assets of kind `T` through content's loader, if it has one.
fn port<T: Asset>(engine: &Engine, load: &LoadContext) {
    if let Ok(port) = ContentPort::<T>::from_engine(engine) {
        load.set_port(port);
    }
}

#[cfg(test)]
mod tests {
    use okami_visual::glam::Quat;

    use super::*;

    #[test]
    fn world_transforms_follow_the_hierarchy() {
        let mut world = World::new();
        let group = world.spawn();
        let parent = world.spawn();
        let child = world.spawn();
        world.insert(parent, Parent::new(group));
        world.insert(child, Parent::new(parent));
        world.insert(parent, Transform { translation: Vec3::new(1.0, 0.0, 0.0), ..Transform::default() });
        world.insert(
            child,
            Transform { translation: Vec3::new(0.0, 2.0, 0.0), rotation: Quat::IDENTITY, scale: Vec3::ONE },
        );
        propagate_transforms(&mut world);
        let at = |world: &World, e| world.get::<WorldTransform>(e).map(|w| w.matrix().w_axis.truncate());
        assert_eq!(at(&world, child), Some(Vec3::new(1.0, 2.0, 0.0)));
        assert_eq!(at(&world, group), None, "a group without a transform has none");
        world.get_mut::<Transform>(parent).unwrap().translation.x = 5.0;
        propagate_transforms(&mut world);
        assert_eq!(at(&world, child), Some(Vec3::new(5.0, 2.0, 0.0)));
        world.remove::<Parent>(child);
        world.remove::<Transform>(child);
        propagate_transforms(&mut world);
        assert_eq!(at(&world, child), None, "stale: removed");
    }
}
