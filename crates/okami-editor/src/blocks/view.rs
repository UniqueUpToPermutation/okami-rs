//! [`View`]: where the scene is seen from.

use std::time::Duration;

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_core::Instant;
use okami_ecs::{EditorOnly, Entity, Parent, Query, PrefabIndex, Store, Without, WorldTransform};
use okami_protocol::scene::{CsgMode, PointerButton, PointerKind, SceneCommand, SceneEvent, TabCommand, TabEvent, ViewSide};
use okami_visual::{
    Camera, LayerCamera, PlacedCamera, Transform,
    glam::{EulerRot, Mat4, Vec2, Vec3},
    skinned_mesh::SkinnedDraw,
    static_mesh::MeshDraw,
    text::TextDraw,
};

use super::{
    COMMANDS, EDITED, ELEMENT_ASK, ElementAsk, ElementHow, EditorTab, Edited, PANES, PANE_VIEWS, PICK_ASK, Panes, PLAY_PHASE, PLAYED_VIEW, POINTER_LEFT, PerTab, PickAsk, Play, PlayPhase, PlayedView,
    SIZE, Scenes2D, VIEW_HANDOVER, ViewHandover, commands_for,
};
use crate::camera::{CLICK_SLOP, Looked, Looking, OrbitCamera, move_camera};

/// Every camera: its lens, where it is, whether it's the file's (and
/// which), and whether it's the editor's own. Not a layer's: the scene isn't
/// seen through it.
type SceneCameras = Query<(Camera, Option<WorldTransform>, Option<PrefabIndex>, Option<EditorOnly>, Without<LayerCamera>)>;

/// What's placed in the world, for the view: everything with a world
/// transform, what it draws, and whether it's a camera or the editor's own.
type Placed = Query<(WorldTransform, Option<MeshDraw>, Option<SkinnedDraw>, Option<TextDraw>, Option<Camera>, Option<EditorOnly>)>;

/// Each tab's view, on the tab ([`EditorTab`]'s entity, its camera).
#[derive(Clone)]
pub struct ViewState {
    /// The free view's camera, then each side's ([`ViewSide::index`]).
    orbits: [OrbitCamera; 4],
    /// The one the tab's view is.
    side: ViewSide,
    /// The free view is through the scene's camera.
    through: bool,
    /// Through again once the scene's camera is found (the scene was made
    /// again: on ▶, and after a play).
    through_pending: bool,
    /// Through before ▶: again after ■.
    through_before: bool,
    /// Home once the scene is placed (it was loaded, or Home asked).
    home_pending: bool,
    looking: Looking,
    /// Brush mode is on: left presses are the painting tool's while a grid
    /// is selected.
    painting: bool,
    /// Brush mode on a CSG object's mode (`csg_edit`), and vertex mode's
    /// X-ray.
    csg_mode: CsgMode,
    xray: bool,
    /// A left press of face or vertex mode's is held: vertex mode's a
    /// click, or past [`CLICK_SLOP`] a box; face mode's the face picked as
    /// it's pressed, its drag `elements`' push.
    element_press: Option<ElementPress>,
    /// A left press of the painting tool's is held: its moves aren't the view's.
    paint_press: bool,
    /// The scene's camera, and where it is (as the step began).
    scene_camera: Option<(Entity, PlacedCamera)>,
    /// The camera the free view was put through (`through { entity }`),
    /// which moving the view moves.
    piloted: Option<Piloted>,
    /// How many times it's been moved: a drag, or a wheel's turns.
    looks: u64,
    generation: u64,
    /// What the tab's camera was last given.
    written: Option<(Camera, Transform)>,
    said: Option<(bool, bool, Option<usize>)>,
    /// The view now.
    view: PlacedCamera,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            orbits: super::SIDES.map(|side| OrbitCamera::default().from_side(side)),
            side: ViewSide::Free,
            through: false,
            through_pending: false,
            through_before: false,
            home_pending: true,
            looking: Looking::default(),
            painting: false,
            csg_mode: CsgMode::Object,
            xray: true,
            element_press: None,
            paint_press: false,
            scene_camera: None,
            piloted: None,
            looks: 0,
            generation: 0,
            written: None,
            said: None,
            view: OrbitCamera::default().camera(),
        }
    }
}

impl okami_ecs::Component for ViewState {}

/// The camera looked through and moved by moving the view.
#[derive(Debug, Clone, Copy)]
struct Piloted {
    /// Its place in the file.
    index: usize,
    /// It, and where it is now.
    entity: Entity,
    placed: PlacedCamera,
    /// How far ahead of it is what it turns around, while a gesture lasts.
    ahead: Option<f32>,
    /// A drag has moved it: said once it's let go.
    dragged: bool,
    /// When the wheel last moved it.
    wheel: Option<Instant>,
}

/// The wheel's turns this close together are one step to undo.
const WHEEL_PAUSE: Duration = Duration::from_millis(600);

/// Face or vertex mode's left press, held: where it began, Ctrl/Cmd and
/// Alt then, and whether it's become a box; or face mode's, which never
/// does (`face`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct ElementPress {
    start: Vec2,
    ctrl: bool,
    alt: bool,
    boxing: bool,
    face: bool,
}

impl ElementPress {
    /// How its box changes the selection: Ctrl/Cmd adds, with Alt takes away.
    fn how(&self) -> ElementHow {
        match (self.ctrl, self.alt) {
            (true, true) => ElementHow::Remove,
            (true, false) => ElementHow::Add,
            _ => ElementHow::Replace,
        }
    }
}

/// The tab's scene, for what the view looks at: an entity in it, or not.
struct Scope<'a> {
    parents: okami_ecs::QueryView<'a, (Parent,)>,
    root: Option<Entity>,
}

impl Scope<'_> {
    fn has(&self, entity: Entity) -> bool {
        self.root.is_some_and(|root| self.parents.scene_of(entity) == root)
    }
}

/// Where each tab's scene is seen from: the tab's camera (its `Camera` and
/// `Transform`, written here; its state a [`ViewState`] on it), as the orbit camera has it (a drag turns it, Shift or the
/// middle button pans, the wheel zooms; Home: the scene's camera, else the
/// scene in view), the camera it was put through (`through { entity }`: the
/// Timeline's camera icon; the same gestures then move that camera, keyed at
/// the playhead once let go: [`SceneEvent::Moved`]'s `look`), or the scene's camera (`through`: its first, as the
/// playhead has it, else one in a scene nested in it), followed step by
/// step. The orbit camera takes the scene camera's exposure, tone mapping
/// and gamma (the picture looks as the game's does from anywhere). Says
/// `camera` (through, available) when that changes.
///
/// A left click (a press that barely moves) asks to pick what's there (while
/// painting, a left press and its drag are `paint`'s: the right button
/// still turns the view, Shift or the middle one pans); a
/// drop asks what's under it, and where it lands (the ground under the
/// pointer, else in front of the camera). While playing the view is the
/// scene's camera to start ([`PlayPhase::Handing`]: it hands its view to
/// Begin's [`PlayView`](super::PlayView), which has it during the play),
/// and after it where the play's view was.
///
/// In a 2D scene (the file has a `Scene2D`, [`Edited::is_2d`]) the orbit
/// camera is flat ([`OrbitCamera::flat`]): it pans and zooms about the
/// pointer, never turns; Home frames the scene, or the scene's camera, from
/// in front; a drop lands on the plane z = 0.
///
/// From a side ([`Panes::side`]: from the top, the front or the side, or the
/// pane the pointer is in), the view is as a flat one is, along that side's
/// axis. Each side keeps its place; Home frames the scene in all of them.
/// Where they all are goes to `pane cameras` ([`PANE_VIEWS`]).
#[derive(Ports, Default)]
pub struct View {
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = POINTER_LEFT)]
    pub pointer_left: In<PerTab<Vec<okami_protocol::scene::Pointer>>>,
    #[input(requests = SIZE)]
    pub size: In<std::collections::HashMap<String, (u32, u32)>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = PANES)]
    pub panes: In<std::collections::HashMap<String, Panes>>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    /// Where the play's view was (read once it has stopped).
    #[input(requests = PLAYED_VIEW)]
    pub played: In<Option<PlayedView>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<ViewState>)>>,
    #[input]
    pub selections: In<Query<(EditorTab, Option<super::SelectionState>)>>,
    #[input]
    pub cameras: In<SceneCameras>,
    #[input]
    pub placed: In<Placed>,
    #[input]
    pub transforms: In<Query<(Transform,)>>,
    #[input]
    pub entities: In<Query<(PrefabIndex,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub scenes_2d: In<Scenes2D>,
    /// What brush mode paints ([`super::paint::brush_grid`]): left presses
    /// are the painting tool's only with a grid selected.
    #[input]
    pub grids: In<super::paint::Grids>,
    #[input]
    pub pixel_grids: In<super::paint::PixelGrids>,
    #[input]
    pub selected: In<Query<(super::Selected,)>>,
    /// CSG objects: geometry edit on one ([`super::hide_made::brush_csg`]),
    /// a click picks a vertex, edge or face of it.
    #[input]
    pub csgs: In<Query<(okami_sim::Csg,)>>,
    /// What has mesh data of its own: geometry edit's too.
    #[input]
    pub pointed: In<super::hide_made::Pointed>,
    #[output]
    pub states: Out<Store<ViewState>>,
    #[output]
    pub lens: Out<Store<Camera>>,
    #[output]
    pub transform: Out<Store<Transform>>,
    /// Where each side is seen from.
    #[output(provides = PANE_VIEWS)]
    pub pane_views: Out<PerTab<[PlacedCamera; 4]>>,
    #[output(provides = PICK_ASK)]
    pub ask: Out<PerTab<PickAsk>>,
    #[output(provides = ELEMENT_ASK)]
    pub element_ask: Out<PerTab<ElementAsk>>,
    /// The played tab's view, to Play's view in Begin (as the play starts).
    #[outbox(requests = VIEW_HANDOVER)]
    pub handover: Outbox<ViewHandover>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

impl ViewState {
    /// Brush mode is on (`brush { on }`).
    pub fn painting(&self) -> bool {
        self.painting
    }

    /// Brush mode on a CSG object edits its geometry (`csg_edit { geometry }`).
    pub fn geometry(&self) -> bool {
        self.csg_mode.geometry()
    }

    /// Brush mode on a CSG object's mode (`csg_edit { mode }`).
    pub fn csg_mode(&self) -> CsgMode {
        self.csg_mode
    }

    /// Vertex mode reaches every vertex, seen or not (`csg_edit { xray }`).
    pub fn xray(&self) -> bool {
        self.xray
    }

    /// The camera moved by hand: the free view's, or the side's it's on.
    pub fn orbit(&self) -> OrbitCamera {
        self.orbits[self.side.index()]
    }

    /// Whether the view is the scene's camera now.
    pub fn through(&self) -> bool {
        self.through && self.side == ViewSide::Free
    }

    /// The camera the view was put through (`through { entity }`), by its
    /// place in the file, while it's what's seen.
    pub fn looked_through(&self) -> Option<usize> {
        self.pilot().map(|p| p.index)
    }

    fn pilot(&self) -> Option<&Piloted> {
        self.piloted.as_ref().filter(|_| self.side == ViewSide::Free)
    }

    /// Whether the scene has a camera to look through.
    pub fn has_camera(&self) -> bool {
        self.scene_camera.is_some()
    }

    /// The camera drawn through now.
    pub fn view(&self) -> PlacedCamera {
        self.view
    }

    /// Look through the scene's camera (`on`), or through the orbit
    /// camera, from where it was. Without a scene camera, stays off.
    fn set_through(&mut self, on: bool, placed: &Placed, scene: &Scope) {
        if !on && let Some((_, camera)) = self.scene_camera.filter(|_| self.through) {
            self.orbits[0] = self.orbit_from(&camera, placed, scene);
        }
        self.through = on && self.scene_camera.is_some();
        self.through_pending = false;
    }

    /// The orbit camera where `camera` is (flat, if the view is).
    fn orbit_from(&self, camera: &PlacedCamera, placed: &Placed, scene: &Scope) -> OrbitCamera {
        let ahead = self.distance_ahead(camera, placed, scene);
        if self.orbits[0].flat { OrbitCamera::looking_flat(camera, ahead) } else { OrbitCamera::looking(camera, ahead) }
    }

    /// The camera `side` is drawn through: the one it was put through, the scene's, or the orbit camera,
    /// which takes the scene camera's exposure, tone mapping and gamma.
    pub fn view_from(&self, side: ViewSide) -> PlacedCamera {
        let orbit = self.orbits[side.index()].camera();
        if let Some(piloted) = self.piloted.filter(|_| side == ViewSide::Free) {
            return piloted.placed;
        }
        match self.scene_camera {
            Some((_, scene)) if self.through && side == ViewSide::Free => scene,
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
    fn distance_ahead(&self, camera: &PlacedCamera, placed: &Placed, scene: &Scope) -> f32 {
        let placed = placed.view();
        let at = |w: &WorldTransform| w.matrix().w_axis.truncate();
        let mut points: Vec<Vec3> = placed
            .iter()
            .filter(|&(e, _)| scene.has(e))
            .filter(|(_, (_, mesh, skinned, text, _, own))| own.is_none() && (mesh.is_some() || skinned.is_some() || text.is_some()))
            .map(|(_, (w, ..))| at(w))
            .collect();
        if points.is_empty() {
            points = placed
                .iter()
                .filter(|&(e, (_, _, _, _, cam, own))| scene.has(e) && cam.is_none() && own.is_none())
                .map(|(_, (w, ..))| at(w))
                .collect();
        }
        let middle = points.iter().sum::<Vec3>() / points.len().max(1) as f32;
        let ahead = (middle - camera.eye).dot(camera.forward());
        if points.is_empty() || ahead.is_nan() || ahead < 0.1 { self.orbits[0].distance } else { ahead }
    }

    /// The pointer did `looked` to the camera the view was put through: it's
    /// moved there and then, and once it's let go (a wheel's turn: at once)
    /// that's said, for `apply edits` to key.
    #[allow(clippy::too_many_arguments)]
    fn fly(
        &mut self,
        kind: PointerKind,
        looked: Looked,
        size: Vec2,
        placed: &Placed,
        scene: &Scope,
        transforms: &Query<(Transform,)>,
        mut moves: impl std::ops::DerefMut<Target = Store<Transform>>,
    ) -> Option<SceneEvent> {
        let mut piloted = self.piloted?;
        let wheel = kind == PointerKind::Wheel;
        let resting = |p: &Piloted| !p.wheel.is_some_and(|at| at.elapsed() < WHEEL_PAUSE);
        if kind == PointerKind::Down || (wheel && !piloted.dragged && resting(&piloted)) {
            // Another gesture: around what's ahead of it now, and a step of its own.
            (piloted.ahead, piloted.wheel) = (None, None);
            self.looks += 1;
        }
        let mut ahead = piloted.ahead.unwrap_or_else(|| self.distance_ahead(&piloted.placed, placed, scene));
        let moved = move_camera(&mut piloted.placed, &mut ahead, looked, size);
        piloted.ahead = Some(ahead);

        // Where that is under its parent, its scale as it was.
        let worlds = placed.view();
        let parent = scene.parents.get(piloted.entity).and_then(|(p,)| worlds.get(p.get())).map_or(Mat4::IDENTITY, |(w, ..)| w.matrix());
        let to_parent = parent.inverse();
        let was = transforms.view().get(piloted.entity).map(|(t,)| *t).unwrap_or_default();
        let (_, parent_rotation, _) = parent.to_scale_rotation_translation();
        let now = Transform {
            translation: to_parent.transform_point3(piloted.placed.eye),
            rotation: (parent_rotation.inverse() * piloted.placed.rotation).normalize(),
            scale: was.scale,
        };
        let mut said = None;
        if now.translation.is_finite() && now.rotation.is_finite() {
            if moved {
                moves.set(piloted.entity, now);
                piloted.dragged |= !wheel;
            }
            let let_go = matches!(kind, PointerKind::Up | PointerKind::Leave) && std::mem::take(&mut piloted.dragged);
            if let_go || (wheel && moved) {
                let (x, y, z) = now.rotation.to_euler(EulerRot::XYZ);
                said = Some(SceneEvent::Moved {
                    entity: piloted.index,
                    translation: Some(now.translation.to_array()),
                    rotation_degrees: Some([x.to_degrees(), y.to_degrees(), z.to_degrees()]),
                    scale: None,
                    more: false,
                    made: None,
                    look: Some(self.looks),
                });
            }
        }
        if wheel {
            piloted.wheel = Some(Instant::now());
        }
        self.piloted = Some(piloted);
        said
    }

    /// The camera with every entity of the file in view.
    fn framing(edited: &Edited, entities: &Query<(PrefabIndex,)>, placed: &Placed, flat: bool) -> OrbitCamera {
        let placed = placed.view();
        let points: Vec<Vec3> = (0..edited.entities)
            .filter_map(|i| edited.entity(entities, i))
            .filter_map(|e| placed.get(e).map(|(w, ..)| w.matrix().w_axis.truncate()))
            .collect();
        if points.is_empty() {
            let mut orbit = OrbitCamera::default();
            orbit.set_flat(flat);
            return orbit;
        }
        let centre = points.iter().sum::<Vec3>() / points.len() as f32;
        let radius = points.iter().map(|p| p.distance(centre)).fold(0.0, f32::max) + 1.0;
        OrbitCamera::framing(centre, radius, flat)
    }

    /// The scene's camera: the first in the file, else one in a scene
    /// nested in it; the same entity once found, while it has a camera.
    fn find_camera(
        &self,
        edited: &Edited,
        cameras: &SceneCameras,
        scene: &Scope,
    ) -> Option<(Entity, PlacedCamera)> {
        let cameras = cameras.view();
        let placed = |e: Entity| {
            let (camera, world, ..) = cameras.get(e)?;
            Some((e, PlacedCamera::new(*camera, world.map_or(Mat4::IDENTITY, |w| w.matrix()))))
        };
        if let Some((entity, _)) = self.scene_camera
            && let Some(found) = placed(entity)
        {
            return Some(found);
        }
        let root = edited.root?;
        let own = cameras
            .iter()
            .filter_map(|(e, (_, _, index, ..))| index.filter(|i| i.instance == root && (i.index as usize) < edited.entities).map(|i| (i.index, e)))
            .min()
            .map(|(_, e)| e);
        let nested = || cameras.iter().filter(|&(e, (_, _, _, editor, _))| editor.is_none() && scene.has(e)).map(|(e, _)| e).min();
        own.or_else(nested).and_then(placed)
    }

    /// Something dropped at pixel (`x`, `y`): where its ray meets the
    /// ground (y = 0; flat: the plane z = 0), else in front of the camera
    /// (as far as what it turns around). From the front or the side: level with
    /// the middle of the view, where the pointer is.
    fn drop_point(&self, x: f32, y: f32, size: Vec2, placed: &Placed, scene: &Scope) -> Vec3 {
        let camera = self.view;
        let inverse = camera.view_proj(size.x / size.y.max(1.0)).inverse();
        let ndc = Vec2::new(x / size.x.max(1.0) * 2.0 - 1.0, 1.0 - y / size.y.max(1.0) * 2.0);
        let near = inverse.project_point3(ndc.extend(0.0));
        let ray = (inverse.project_point3(ndc.extend(1.0)) - near).normalize_or_zero();
        let orbit = self.orbit();
        let onto = |on: f32, near: f32, ray: f32| (ray.abs() > 1e-3).then_some((on - near) / ray);
        let across = match self.side {
            ViewSide::Free => None,
            ViewSide::Top => onto(0.0, near.y, ray.y),
            // (A 2D scene's things are on z = 0.)
            ViewSide::Front => onto(if orbit.flat { 0.0 } else { orbit.target.z }, near.z, ray.z),
            ViewSide::Side => onto(orbit.target.x, near.x, ray.x),
        };
        if let Some(point) = across.map(|t| near + ray * t).filter(|p| p.is_finite()) {
            return point;
        }
        let distance = if self.through() || self.pilot().is_some() { self.distance_ahead(&camera, placed, scene) } else { orbit.distance };
        let ahead = camera.eye + ray * distance;
        if orbit.flat && ray.z.abs() > 1e-3 {
            let on_plane = near + ray * (-near.z / ray.z);
            if on_plane.is_finite() {
                return on_plane;
            }
        }
        let ground =
            (ray.y < -1e-3).then(|| near + ray * (-near.y / ray.y)).filter(|p| p.is_finite() && p.distance(camera.eye) < 1e4);
        ground.unwrap_or(ahead)
    }
}

#[okami_block::block]
impl Block for View {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let (commands, tabs, sizes, edited_all) = (io.read(self.commands), io.read(self.tabs), io.read(self.size), io.read(self.edited));
        let (cameras, placed, entities, parents) = (io.read(self.cameras), io.read(self.placed), io.read(self.entities), io.read(self.parents));
        let (pointers, scenes_2d) = (io.read(self.pointer_left), io.read(self.scenes_2d));
        let mut asks = PerTab::new();
        let mut element_asks = PerTab::new();
        let mut pane_views = PerTab::new();
        let panes = io.read(self.panes);
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let phase = play.of(id);
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            let (width, height) = sizes.get(id).copied().unwrap_or(crate::module::SIZE);
            let size = Vec2::new(width as f32, height as f32);
            let scene = Scope { parents: parents.view(), root: edited.root };
            let mut ask = None;
            state.side = panes.get(id).copied().unwrap_or_default().side;

            // The scene's camera: found again for a new text (but while the
            // play has the world: the one it started with).
            let shown = std::mem::replace(&mut state.generation, edited.generation);
            if shown != edited.generation {
                state.home_pending |= shown == 0; // the first scene
                state.scene_camera = None;
            }
            state.scene_camera = state.find_camera(&edited, &cameras, &scene);
            // The file's entities in the world (a new text's are made a step or
            // so after it comes: until then nothing can be told from them).
            let placed_yet = edited.root.is_some() && (edited.entities == 0 || edited.entity(&entities, 0).is_some());
            // A 2D scene: flat (a scene that became one, or stopped being one:
            // Home again). Only asked once its entities are there: mid-reload
            // (a paint stroke's text, say) the `Scene2D` is missing for a step,
            // and asking then flipped the view to 3D and back, homing it.
            let camera_at = |index: usize| {
                let entity = edited.entity(&entities, index)?;
                let (camera, world, ..) = cameras.view().get(entity).map(|(c, w, ..)| (*c, w.copied(), ()))?;
                Some((entity, PlacedCamera::new(camera, world.map_or(Mat4::IDENTITY, |w| w.matrix()))))
            };
            let flat = edited.is_2d(&scenes_2d);
            if placed_yet && flat != state.orbits[0].flat && !phase.playing() {
                state.orbits[0].set_flat(flat);
                state.home_pending = true;
            }
            state.looking.flat = state.orbit().is_flat();
            match phase {
                PlayPhase::Starting => {
                    state.through_before = state.through;
                    state.through_pending = true;
                    state.looking.reset();
                }
                // The orbit camera where the play's view left it; through the
                // scene's camera if it was before ▶ (once the scene made
                // again has one).
                PlayPhase::Stopped => {
                    state.through = false;
                    state.through_pending = state.through_before;
                    state.said = None; // the play said its own
                    if let Some(played) = *io.read(self.played) {
                        state.orbits[0] = played.orbit;
                    }
                }
                _ => {}
            }
            if state.through_pending && state.scene_camera.is_some() && !matches!(phase, PlayPhase::Starting | PlayPhase::Stopped) {
                state.through = true;
                state.through_pending = false;
            }
            state.through &= state.scene_camera.is_some();
            // The camera the view was put through, as it is now (kept as it was
            // while the scene's made again; gone with its camera).
            if let Some(mut piloted) = state.piloted {
                match camera_at(piloted.index) {
                    Some((entity, now)) => {
                        (piloted.entity, piloted.placed) = (entity, now);
                        state.piloted = Some(piloted);
                    }
                    None if placed_yet && !phase.playing() => state.piloted = None,
                    None => {}
                }
            }

            for command in commands_for(&commands, id) {
                match *command {
                    SceneCommand::Home => state.home_pending = true,
                    SceneCommand::Brush { on } => state.painting = on,
                    SceneCommand::CsgEdit { mode, xray } => (state.csg_mode, state.xray) = (mode, xray),
                    SceneCommand::Through { on: true, entity: Some(index) } => {
                        let found = camera_at(index).filter(|_| !phase.playing());
                        let piloted = |(entity, placed)| Piloted { index, entity, placed, ahead: None, dragged: false, wheel: None };
                        state.piloted = found.map(piloted).or(state.piloted);
                    }
                    SceneCommand::Through { on, entity } => {
                        state.piloted = None;
                        if entity.is_none() {
                            state.set_through(on, &placed, &scene);
                        }
                    }
                    SceneCommand::Place { x, y } if !phase.playing() => {
                        let point = state.drop_point(x, y, size, &placed, &scene);
                        let ray = world_ray(&state.view, size, Vec2::new(x, y));
                        ask = Some(PickAsk::Place { x: x.max(0.0) as u32, y: y.max(0.0) as u32, point, ray });
                    }
                    _ => {}
                }
            }

            // Painting: brush mode on and a grid selected.
            let selections = io.read(self.selections);
            let selections = selections.view();
            let selection = selections.get(tab).and_then(|(_, selection)| selection);
            let painting = state.painting
                && !phase.playing()
                && super::paint::brush_grid(&edited, &io.read(self.grids), &io.read(self.pixel_grids), &io.read(self.selected), &io.read(self.parents), selection)
                    .is_some();
            // Face or vertex mode (brush mode on a CSG object or a mesh): clicks pick its elements.
            let elements = state.painting
                && state.csg_mode.geometry()
                && !phase.playing()
                && super::hide_made::edited_mesh(edited.root, &io.read(self.selected), &io.read(self.parents), &io.read(self.csgs), &io.read(self.pointed)).is_some();
            if !elements && let Some(press) = state.element_press.take()
                && press.boxing
            {
                element_asks.insert(tab, ElementAsk::Cancel);
            }
            let mut piloting = Vec::new();
            for pointer in pointers.get(&tab).into_iter().flatten() {
                // Vertex mode: a left press is a click, or dragged a box.
                // Face mode: the face is picked as it's pressed (one at a
                // time), and its drag is `elements`' push, not a box.
                let at = Vec2::new(pointer.x, pointer.y);
                if elements && pointer.kind == PointerKind::Down && pointer.button == PointerButton::Left && !pointer.shift && !pointer.space {
                    let face = state.csg_mode == CsgMode::Face;
                    state.element_press = Some(ElementPress { start: at, ctrl: pointer.ctrl, alt: pointer.alt, boxing: false, face });
                    if face {
                        element_asks.insert(tab, ElementAsk::Click { x: at.x, y: at.y, toggle: false });
                    }
                    continue;
                }
                if state.element_press.is_some_and(|p| p.face) {
                    if matches!(pointer.kind, PointerKind::Up | PointerKind::Leave) {
                        state.element_press = None;
                    }
                    if pointer.kind != PointerKind::Wheel {
                        continue;
                    }
                }
                if let Some(press) = &mut state.element_press {
                    match pointer.kind {
                        PointerKind::Move => {
                            if press.boxing || at.distance(press.start) >= CLICK_SLOP {
                                press.boxing = true;
                                element_asks.insert(tab, ElementAsk::Box { from: press.start, to: at, how: press.how(), done: false });
                            }
                            continue;
                        }
                        PointerKind::Up => {
                            let ask = if press.boxing {
                                ElementAsk::Box { from: press.start, to: at, how: press.how(), done: true }
                            } else {
                                ElementAsk::Click { x: press.start.x, y: press.start.y, toggle: press.ctrl }
                            };
                            element_asks.insert(tab, ask);
                            state.element_press = None;
                            continue;
                        }
                        PointerKind::Leave => {
                            if press.boxing {
                                element_asks.insert(tab, ElementAsk::Cancel);
                            }
                            state.element_press = None;
                            continue;
                        }
                        PointerKind::Down | PointerKind::Wheel => {}
                    }
                }
                // Painting: a left press, its drag and its release are `paint`'s.
                if pointer.kind == PointerKind::Down && pointer.button == PointerButton::Left && !pointer.shift && painting {
                    state.paint_press = true;
                }
                if state.paint_press {
                    if matches!(pointer.kind, PointerKind::Up | PointerKind::Leave) {
                        state.paint_press = false;
                    }
                    if pointer.kind != PointerKind::Wheel {
                        continue;
                    }
                }
                let looked = state.looking.pointer(pointer);
                // Put through a camera: moving the view moves it.
                if state.pilot().is_some() && !phase.playing() && !matches!(looked, Looked::Click { .. }) {
                    let moves = io.write(self.transform);
                    piloting.extend(state.fly(pointer.kind, looked, size, &placed, &scene, &io.read(self.transforms), moves));
                    continue;
                }
                match looked {
                    Looked::Click { x, y, toggle } if !phase.playing() => {
                        let ray = world_ray(&state.view, size, Vec2::new(x as f32, y as f32));
                        ask = Some(PickAsk::Click { x, y, toggle, ray });
                    }
                    Looked::Nothing | Looked::Click { .. } => {}
                    looked => {
                        if state.side == ViewSide::Free {
                            state.set_through(false, &placed, &scene);
                        }
                        let side = state.side.index();
                        state.orbits[side].apply(looked, size);
                    }
                }
            }

            io.write(self.events).extend(piloting.into_iter().map(|event| TabEvent::new(id.clone(), event)));

            // Home, once there's something to go home to.
            if state.home_pending && (placed_yet || edited.generation == 0) && !phase.playing() {
                state.home_pending = false;
                let whole = ViewState::framing(&edited, &entities, &placed, false);
                for side in &super::SIDES[1..] {
                    state.orbits[side.index()] = whole.from_side(*side);
                }
                state.orbits[0] = match &state.scene_camera {
                    Some((_, camera)) => state.orbit_from(camera, &placed, &scene),
                    None => ViewState::framing(&edited, &entities, &placed, state.orbits[0].flat),
                };
            }

            // The tab's camera, as the view is.
            state.view = state.view_from(state.side);
            pane_views.insert(tab, super::SIDES.map(|side| state.view_from(side)));
            let now = (state.view.camera, state.view.transform());
            if state.written != Some(now) {
                state.written = Some(now);
                io.write(self.lens).set(tab, now.0);
                io.write(self.transform).set(tab, now.1);
            }
            if phase == PlayPhase::Handing {
                io.send(
                    self.handover,
                    ViewHandover { camera: tab, orbit: state.orbits[0], through: state.through, scene_camera: state.scene_camera },
                );
            }
            let said = (state.through, state.scene_camera.is_some(), state.piloted.filter(|_| !phase.playing()).map(|p| p.index));
            if state.said.replace(said) != Some(said) {
                io.write(self.events).push(TabEvent::new(id.clone(), SceneEvent::Camera { through: said.0, available: said.1, entity: said.2 }));
            }
            if let Some(ask) = ask {
                asks.insert(tab, ask);
            }
            io.write(self.states).set(tab, state);
        }
        *io.write(self.ask) = asks;
        *io.write(self.pane_views) = pane_views;
        *io.write(self.element_ask) = element_asks;
    }
}

/// The world ray through pixel `pointer` of a viewport of `size` seen
/// through `view`: its origin (on the near plane) and direction.
pub(super) fn world_ray(view: &PlacedCamera, size: Vec2, pointer: Vec2) -> Option<(Vec3, Vec3)> {
    let inverse = view.view_proj(size.x / size.y.max(1.0)).inverse();
    let ndc = Vec2::new(pointer.x / size.x.max(1.0) * 2.0 - 1.0, 1.0 - pointer.y / size.y.max(1.0) * 2.0);
    let near = inverse.project_point3(ndc.extend(0.0));
    let direction = inverse.project_point3(ndc.extend(1.0)) - near;
    (near.is_finite() && direction.is_finite() && direction != Vec3::ZERO).then_some((near, direction))
}
