//! [`GizmoBlock`]: the move, rotate and scale gizmo.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Parent, Query, PrefabIndex, Store, WorldTransform};
use okami_protocol::scene::MadeRef;
use okami_sim::brush::BrushMade;
use okami_geometry::{EdgeTopology, FaceTopology, MeshData, MeshShape, Points};
use okami_protocol::scene::{
    CsgElement, ElementPart, GizmoMode, KeyTransform, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, Snap, TabCommand, TabEvent, TransformPhase,
};
use okami_visual::{
    CameraQuery, DebugDraw, LayerCameraQuery, Layers, PlacedCamera, Transform,
    glam::{EulerRot, Mat4, Quat, Vec2, Vec3},
};

use super::{COMMANDS, EDITED, EditorTab, PANES, Panes, SIDES, ViewState, pane_target, Edited, EditedSceneState, PLAY_PHASE, POINTER_LEFT, PerTab, Play, SIZE, Scenes2D, Selected, SelectionState, commands_for};
use crate::gizmo::{AXES, Gizmo, Handle};

/// A selected entity a gizmo drag moves, as it was when the drag began.
#[derive(Debug, Clone)]
struct Held {
    entity: Entity,
    /// Its place in the file (one a brush made: its grid's, and which).
    index: usize,
    made: Option<MadeRef>,
    /// Its transform then (relative to its parent), and where it was in
    /// the world.
    start: Transform,
    start_world: Vec3,
    /// World → its parent's space, and the parent's rotation.
    to_parent: Mat4,
    parent_rotation: Quat,
    /// Its transform as the drag has made it.
    now: Transform,
}

/// A CSG primitive whose vertices a geometry-edit drag moves (csg.md §9),
/// as it was when the drag began.
#[derive(Debug, Clone)]
struct HeldPoints {
    entity: Entity,
    /// Its place in the file.
    index: usize,
    start: MeshData,
    /// A CSG primitive: that as corners and faces, which a drag must leave
    /// a solid. None: a mesh of its own, which needn't be one.
    solid: Option<MeshShape>,
    /// Its own space → the world and back.
    to_world: Mat4,
    to_local: Mat4,
    /// The vertices moved (the selected ones, an edge's two ends).
    vertices: Vec<usize>,
    /// The face they're all the corners of, if that's what is selected.
    face: Option<u32>,
    /// As the drag has made it.
    now: MeshData,
}

impl HeldPoints {
    /// Its mesh as the drag began, the points `moves` names moved (none: that leaves no mesh).
    fn moved(&self, moves: impl Iterator<Item = (usize, Vec3)>) -> Option<MeshData> {
        match &self.solid {
            Some(solid) => {
                let (mesh, split) = solid.moved(moves).settled().ok()?;
                self.start.reshaped(&mesh, &split).ok()
            }
            None => self.start.moved(moves),
        }
    }

    /// The selected face moved by `offset` (world) as an extrusion, if that's
    /// what it is ([`MeshData::extrudes`]); within: none, if it leaves no mesh.
    fn extruded(&self, offset: Vec3) -> Option<Option<MeshData>> {
        let (face, offset) = (self.face?, self.to_local.transform_vector3(offset));
        self.start.extrudes(face, offset).then(|| self.start.extruded(face, offset, self.solid.is_some()))
    }
}

/// Meshes: where they are in their object, their object.
type Meshes = Query<(Points, Option<EdgeTopology>, Option<FaceTopology>, Option<Transform>, Option<Parent>)>;

/// A gizmo handle being dragged.
#[derive(Debug, Clone)]
struct Drag {
    /// The active entity (the gizmo's) and its place in the file.
    entity: Entity,
    index: usize,
    handle: Handle,
    /// The gizmo when the drag began (the camera doesn't move meanwhile).
    gizmo: Gizmo,
    /// Where the gizmo is now (it moves with what it moves).
    origin: Vec3,
    /// The active entity's transform then (relative to its parent).
    start: Transform,
    /// Every selected entity it moves (the active one first), but those
    /// under another selected one: they go with it.
    held: Vec<Held>,
    /// Geometry edit: the selected vertices it moves instead (`held`
    /// empty), turned and scaled about their centre.
    points: Option<Vec<HeldPoints>>,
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
    /// By keys, with no button held ([`KeyTransform`]), not by a handle.
    keys: Option<Keyed>,
}

/// What a [`Drag`] by keys has besides.
#[derive(Debug, Clone, Copy)]
struct Keyed {
    now: KeyTransform,
    /// The active entity's own axes, in the world.
    rotation: Quat,
    /// The pointer hasn't been over the view yet: its first move is where
    /// it begins.
    waiting: bool,
}

/// What a drag does to each thing it holds.
enum Change {
    Move(Vec3),
    Turn(Quat),
    /// Along the gizmo's axes.
    Scale(Vec3),
}

/// Scaling by keys: how near the gizmo's middle the pointer may begin, in
/// pixels (nearer, a hair's move would be a huge scale).
const LEAST_RADIUS: f32 = 10.0;

impl Drag {
    /// Of `handle` of `gizmo`, from the pointer at `at`: nothing held yet.
    fn new((entity, index): (Entity, usize), gizmo: Gizmo, handle: Handle, at: Vec2) -> Self {
        Self {
            entity,
            index,
            handle,
            gizmo,
            origin: gizmo.origin,
            start: Transform::IDENTITY,
            held: Vec::new(),
            points: None,
            pointer: at,
            along: 0.0,
            grab: Vec3::ZERO,
            last: at - gizmo.screen(gizmo.origin).unwrap_or(at),
            turned: 0.0,
            moved: false,
            ctrl: false,
            keys: None,
        }
    }

    /// What it changed, as it's let go: one event per entity moved or mesh
    /// reshaped, all but the last with `more`.
    fn said(&self) -> Vec<SceneEvent> {
        if !self.moved {
            return Vec::new();
        }
        if let Some(points) = &self.points {
            return points.iter().enumerate().map(|(i, held)| super::mesh_said(held.index, &held.now, i + 1 < points.len())).collect();
        }
        let said = |(i, held): (usize, &Held)| {
            let mut said = moved(held.index, self.gizmo.mode, &held.start, &held.now, i + 1 < self.held.len());
            if let SceneEvent::Moved { made, .. } = &mut said {
                made.clone_from(&held.made);
            }
            said
        };
        self.held.iter().enumerate().map(said).collect()
    }

    /// The axes it keeps to, if it's by keys (none: all).
    fn guides(&self) -> Vec<usize> {
        match (self.keys, self.handle) {
            (Some(_), Handle::Axis(axis)) => vec![axis],
            (Some(_), Handle::Plane(axis)) => (0..3).filter(|&other| other != axis).collect(),
            _ => Vec::new(),
        }
    }

    /// What it does by `keys` with the pointer at `at`, snapped to `snap`'s
    /// steps: always something (nothing moved, if the pointer's place says
    /// nothing), as what the keys said before no longer holds.
    fn keyed(&mut self, keys: &KeyTransform, at: Vec2, snap: Snap) -> Change {
        let gizmo = self.gizmo;
        let snapping = snap.on != self.ctrl;
        let step = |x: f32, size: f32| if snapping && size.is_finite() && size > 0.0 { (x / size).round() * size } else { x };
        let amount = keys.amount.filter(|amount| amount.is_finite());
        match gizmo.mode {
            GizmoMode::Translate => {
                let first = match self.handle {
                    Handle::Axis(axis) => axis,
                    Handle::Plane(0) => 1,
                    Handle::Plane(_) | Handle::Centre => 0,
                };
                let moved = match (amount, self.handle) {
                    (Some(amount), _) => Some(gizmo.axes[first] * amount),
                    (None, Handle::Axis(axis)) => {
                        let along = |at| gizmo.along(gizmo.axes[axis], at);
                        along(at).zip(along(self.pointer)).map(|(now, then)| gizmo.axes[axis] * step(now - then, snap.translate))
                    }
                    (None, handle) => plane_normal(&gizmo, handle).and_then(|normal| {
                        let moved = gizmo.on_plane(normal, at)? - gizmo.on_plane(normal, self.pointer)?;
                        Some(gizmo.axes.iter().map(|&axis| axis * step(moved.dot(axis), snap.translate)).sum())
                    }),
                };
                Change::Move(moved.unwrap_or(Vec3::ZERO))
            }
            GizmoMode::Rotate => {
                let now = gizmo.screen(gizmo.origin).map_or(Vec2::ZERO, |centre| at - centre);
                // (Too near the centre, it doesn't say which way.)
                if now.length() >= 2.0 {
                    if self.last.length() >= 2.0 {
                        self.turned += self.last.perp_dot(now).atan2(self.last.dot(now));
                    }
                    self.last = now;
                }
                // Around the way the view looks: towards the eye, so a
                // positive amount is anticlockwise, as around Z from above.
                let axis = match self.handle {
                    Handle::Axis(axis) | Handle::Plane(axis) => gizmo.axes[axis],
                    Handle::Centre => -gizmo.forward,
                };
                let toward = self.handle == Handle::Centre || axis.dot(gizmo.eye - gizmo.origin) > 0.0;
                let by_pointer = step(if toward { -self.turned } else { self.turned }.to_degrees(), snap.rotate_degrees);
                Change::Turn(Quat::from_axis_angle(axis, amount.unwrap_or(by_pointer).to_radians()))
            }
            GizmoMode::Scale => {
                let scales = |axis: usize| match self.handle {
                    Handle::Axis(only) => axis == only,
                    Handle::Plane(not) => axis != not,
                    Handle::Centre => !(gizmo.flat && axis == 2),
                };
                let by = amount.unwrap_or_else(|| {
                    // As much bigger as the pointer is further from the middle.
                    let centre = gizmo.screen(gizmo.origin).unwrap_or(at);
                    let factor = (at.distance(centre) / self.pointer.distance(centre).max(LEAST_RADIUS)).max(0.01);
                    // Snapped as the gizmo's: on the largest axis it scales.
                    let scale = self.start.scale.abs().to_array();
                    let largest = (0..3).filter(|&axis| scales(axis)).map(|axis| scale[axis]).fold(0.0, f32::max);
                    let snapped = largest + step(largest * factor - largest, snap.scale);
                    if largest > 0.0 && snapped > 0.0 { snapped / largest } else { factor }
                });
                // An entity scaled to nothing couldn't be scaled back (points can be flattened).
                let by = if by == 0.0 && self.points.is_none() { 1.0 } else { by };
                Change::Scale(Vec3::from_array(std::array::from_fn(|axis| if scales(axis) { by } else { 1.0 })))
            }
        }
    }
}

/// The selected entities, their place in the file (none: a brush made
/// it) and where they are.
type SelectedQuery = Query<(Selected, Option<PrefabIndex>, Option<WorldTransform>)>;

/// What the world says, for the gizmo: read at the start of the step.
struct Scene<'a> {
    selected: &'a SelectedQuery,
    /// The tab's scene: only what's selected in it is its.
    root: Option<Entity>,
    edited: Edited,
    indices: &'a Query<(PrefabIndex,)>,
    mades: &'a Query<(BrushMade,)>,
    transforms: &'a Query<(Transform,)>,
    parents: &'a Query<(Parent,)>,
    worlds: &'a Query<(WorldTransform,)>,
    /// What the gizmo is seen through: the camera of the layer the active
    /// entity is in (geometry edit: the view's, as its picking is).
    view: PlacedCamera,
    size: Vec2,
    /// A 2D scene: the gizmo's flat.
    flat: bool,
}

/// Each tab's gizmo, on the tab ([`EditorTab`]'s entity).
#[derive(Clone)]
pub struct GizmoState {
    mode: GizmoMode,
    /// Brush mode is on (B): no gizmo while it paints a selected grid.
    brush: bool,
    /// Brush mode on a CSG object edits its geometry (`csg_edit`): no gizmo.
    geometry: bool,
    snap: Snap,
    hover: Option<Handle>,
    drag: Option<Drag>,
    /// A press that isn't the gizmo's is held: no hovering meanwhile.
    pressed: bool,
    /// Where the pointer is over the view (none: elsewhere): where a
    /// transform by keys begins.
    pointer: Option<Vec2>,
    generation: u64,
    /// The gizmo as the step began.
    current: Option<Gizmo>,
}

impl Default for GizmoState {
    fn default() -> Self {
        Self { mode: GizmoMode::Translate, brush: false, geometry: false, snap: Snap::default(), hover: None, drag: None, pressed: false, pointer: None, generation: 0, current: None }
    }
}

impl okami_ecs::Component for GizmoState {}

/// Each tab: what's selected in it, and its scene.
type Selections = Query<(EditorTab, Option<SelectionState>, Option<EditedSceneState>)>;

/// The gizmo on each tab's selected entity (the active one): what it does
/// (`gizmo`: move, rotate or scale; W/E/T), or what keys do instead of its
/// handles (`transform`: G/R/S, as in Blender; [`KeyTransform`]), how its drags snap (`snap`;
/// Ctrl/Cmd inverts), the handle under the pointer, a drag moving every
/// selected entity (by `Transform`s, the active one's place said:
/// `moving` once, then `moved` per entity when it's let go). Drawn on top,
/// in its tab only, its handle under the pointer or dragged highlighted.
/// Pointer events it doesn't take go on to the view. None on what the
/// view is at (there's no seeing it from inside), and none while playing.
/// On an entity in a layer with a camera of its own
/// ([`LayerCamera`](okami_visual::LayerCamera)), it's seen and dragged through that one.
/// Its state a [`GizmoState`] on the tab.
#[derive(Ports, Default)]
pub struct GizmoBlock {
    /// The project's.
    layers: Layers,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = PANES)]
    pub panes: In<std::collections::HashMap<String, Panes>>,
    /// Where the other panes are seen from.
    #[input]
    pub views: In<Query<(EditorTab, ViewState)>>,
    #[input(requests = SIZE)]
    pub size: In<std::collections::HashMap<String, (u32, u32)>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<GizmoState>)>>,
    #[input]
    pub selected: In<SelectedQuery>,
    #[input]
    pub indices: In<Query<(PrefabIndex,)>>,
    #[input]
    pub mades: In<Query<(BrushMade,)>>,
    #[input]
    pub transforms: In<Query<(Transform,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub scenes_2d: In<Scenes2D>,
    /// What brush mode paints ([`super::paint::brush_grid`]): no gizmo
    /// while it paints.
    #[input]
    pub grids: In<super::paint::Grids>,
    #[input]
    pub pixel_grids: In<super::paint::PixelGrids>,
    /// What brush mode sculpts ([`super::sculpt`]), likewise.
    #[input]
    pub terrains: In<super::sculpt::Terrains>,
    #[input]
    pub marks: In<Query<(Selected,)>>,
    /// CSG objects: in geometry edit on one the gizmo is on the selected
    /// vertices and edges (`elements` drags its faces).
    #[input]
    pub csgs: In<Query<(okami_sim::Csg,)>>,
    /// What has mesh data of its own: geometry edit's too.
    #[input]
    pub pointed: In<super::hide_made::Pointed>,
    #[input]
    pub shapes: In<Meshes>,
    #[input]
    pub selections: In<Selections>,
    #[input]
    pub worlds: In<Query<(WorldTransform,)>>,
    #[input]
    pub cameras: In<CameraQuery>,
    #[input]
    pub layer_cameras: In<LayerCameraQuery>,
    #[output]
    pub states: Out<Store<GizmoState>>,
    #[output]
    pub moves: Out<Store<Transform>>,
    /// Meshes whose vertices it moved.
    #[output]
    pub points: Out<Store<Points>>,
    #[output]
    pub edges: Out<Store<EdgeTopology>>,
    #[output]
    pub faces: Out<Store<FaceTopology>>,
    #[output(provides = POINTER_LEFT)]
    pub left: Out<PerTab<Vec<Pointer>>>,
    #[output]
    pub draw: Out<DebugDraw>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

impl GizmoBlock {
    pub fn new(layers: Layers) -> Self {
        Self { layers, ..Self::default() }
    }

    /// The meshes whose points `state`'s drag moves, as it has made them
    /// (`back`: as they were).
    fn write_points(&self, io: &Io, state: &GizmoState, back: bool) {
        for held in state.drag.iter().filter(|drag| drag.moved).flat_map(|drag| drag.points.iter().flatten()) {
            let mesh = if back { &held.start } else { &held.now };
            io.write(self.points).set(held.entity, mesh.points.clone());
            if !mesh.edges.is_empty() {
                io.write(self.edges).set(held.entity, mesh.edges.clone());
            }
            if !mesh.faces.is_empty() {
                io.write(self.faces).set(held.entity, mesh.faces.clone());
            }
        }
    }

    /// Where the active entity of the scene whose root is `root` is seen from
    /// in a view from `view`, and what the scene calls its layer.
    fn seen(&self, io: &Io, selected: &SelectedQuery, parents: &Query<(Parent,)>, root: Option<Entity>, view: PlacedCamera) -> (PlacedCamera, String) {
        let parents = parents.view();
        let active = selected.view().iter().find(|&(e, (s, ..))| s.active && Some(parents.scene_of(e)) == root).map(|(e, _)| e);
        let (Some(root), Some(active), Some(world)) = (root, active, parents.world()) else { return (view, String::new()) };
        let camera = okami_visual::seen_from(&self.layers, world, &io.read(self.layer_cameras), root, active, view);
        (camera, self.layers.name_of(world, active).to_owned())
    }
}

impl GizmoState {
    pub fn mode(&self) -> GizmoMode {
        self.mode
    }

    pub fn snap(&self) -> Snap {
        self.snap
    }

    /// The gizmo as the last step began (`None`: nothing selected, or the
    /// view is where it is).
    pub fn gizmo(&self) -> Option<Gizmo> {
        self.current
    }

    /// The gizmo handle under the pointer, or being dragged.
    pub fn active_handle(&self) -> Option<Handle> {
        self.drag.as_ref().map(|d| d.handle).or(self.hover)
    }

    /// The gizmo on the active entity, if it's placed.
    fn find(&self, scene: &Scene) -> Option<(Entity, usize, Gizmo)> {
        let selected = scene.selected.view();
        let parents = scene.parents.view();
        let (entity, (_, _, world)) =
            selected.iter().find(|&(e, (s, _, _))| s.active && scene.root.is_some_and(|root| parents.scene_of(e) == root))?;
        let (index, _) = Self::named(scene, entity)?;
        let (_, rotation, origin) = world?.matrix().to_scale_rotation_translation();
        let view = scene.view;
        if origin.distance(view.eye) < view.camera.near {
            return None;
        }
        // Scaling is along the entity's own axes; moving and turning, the world's.
        let axes = match self.mode {
            GizmoMode::Scale => AXES.map(|axis| (rotation * axis).normalize_or(axis)),
            GizmoMode::Translate | GizmoMode::Rotate => AXES,
        };
        Some((entity, index, Gizmo::new(self.mode, origin, axes, &view, scene.size).flat(scene.flat)))
    }

    /// Geometry edit's gizmo: on the selected vertices (an edge's two ends,
    /// a face's corners) at their centre in the world, along the world's
    /// axes; and the primitives they're of. A face's gizmo moves its
    /// corners as if they were selected (one of the two a cut made, moved off
    /// its plane: extruded); a press on the face itself, off
    /// the gizmo, is still `elements`' push along its normal. Only a mesh the
    /// file gives: others' are only selected.
    fn points(&self, scene: &Scene, elements: &[CsgElement], file: &EditedSceneState, shapes: &Meshes, csgs: &Query<(okami_sim::Csg,)>) -> Option<(Gizmo, Vec<HeldPoints>)> {
        let (shapes, worlds) = (shapes.view(), scene.worlds.view());
        let mut held: Vec<HeldPoints> = Vec::new();
        for element in elements {
            let Some(entity) = scene.edited.entity(scene.indices, element.entity) else { continue };
            let Some((points, edges, faces, transform, parent)) = shapes.get(entity) else { continue };
            let at = match held.iter().position(|h| h.entity == entity) {
                Some(at) => at,
                None => {
                    let edges = edges.cloned().unwrap_or_default();
                    let faces = faces.cloned().unwrap_or_else(|| FaceTopology::none(&edges));
                    let start = MeshData { points: points.clone(), edges, faces };
                    if !super::mesh_in_file(file, element.entity, &start) {
                        continue;
                    }
                    let Ok(mesh) = start.view() else { continue };
                    let solid = match super::hide_made::csg_object(entity, scene.parents, csgs) {
                        Some(_) => match mesh.shape() {
                            Some(shape) => Some(shape),
                            None => continue,
                        },
                        None => None,
                    };
                    let object = parent.and_then(|p| worlds.get(p.get())).map_or(Mat4::IDENTITY, |(w,)| w.matrix());
                    let to_world = object * transform.map_or(Mat4::IDENTITY, Transform::to_matrix);
                    let to_local = to_world.inverse();
                    if !to_local.is_finite() {
                        continue;
                    }
                    held.push(HeldPoints { entity, index: element.entity, now: start.clone(), start, solid, to_world, to_local, vertices: Vec::new(), face: None });
                    held.len() - 1
                }
            };
            let held = &mut held[at];
            let vertices: Vec<usize> = match &element.part {
                ElementPart::Vertex(v) => vec![*v as usize],
                ElementPart::Edge([a, b]) => vec![*a as usize, *b as usize],
                // Its corners, numbered as the mesh has them.
                ElementPart::Face(name) => {
                    let (Some(face), Ok(mesh)) = (held.start.faces.find(name), held.start.view()) else { continue };
                    held.face = (elements.len() == 1).then_some(face);
                    mesh.half_edges(face).filter_map(|half| mesh.from(half)).map(|point| point as usize).collect()
                }
            };
            for v in vertices {
                if v < held.start.points.positions.len() && !held.vertices.contains(&v) {
                    held.vertices.push(v);
                }
            }
        }
        let points: Vec<Vec3> =
            held.iter().flat_map(|h| h.vertices.iter().map(|&v| h.to_world.transform_point3(h.start.points.positions[v]))).collect();
        if points.is_empty() {
            return None;
        }
        let centre = points.iter().sum::<Vec3>() / points.len() as f32;
        if centre.distance(scene.view.eye) < scene.view.camera.near {
            return None;
        }
        held.sort_by_key(|h| h.index);
        Some((Gizmo::new(self.mode, centre, AXES, &scene.view, scene.size).flat(scene.flat), held))
    }

    /// Where a drag of `handle` takes hold at `at`: along its axis (move,
    /// scale), and on its plane (move in a plane); `None` if it can't (seen
    /// along it, or edge on).
    fn grip(gizmo: &Gizmo, handle: Handle, at: Vec2) -> Option<(f32, Vec3)> {
        let along = match (gizmo.mode, handle) {
            (GizmoMode::Translate | GizmoMode::Scale, Handle::Axis(axis)) => gizmo.along(gizmo.axes[axis], at)?,
            _ => 0.0,
        };
        let grab = match plane_normal(gizmo, handle) {
            Some(normal) => gizmo.on_plane(normal, at)?,
            None => Vec3::ZERO,
        };
        Some((along, grab))
    }

    /// A drag of the gizmo on selected vertices begins.
    fn start_points(&mut self, gizmo: Gizmo, held: Vec<HeldPoints>, handle: Handle, at: Vec2) -> bool {
        let (Some((along, grab)), Some(first)) = (Self::grip(&gizmo, handle, at), held.first()) else { return false };
        let drag = Drag::new((first.entity, first.index), gizmo, handle, at);
        self.drag = Some(Drag { along, grab, points: Some(held), ..drag });
        true
    }

    /// How `entity` is named to the editor: its place in the file, or (one
    /// a brush made) its grid's and which.
    fn named(scene: &Scene, entity: Entity) -> Option<(usize, Option<MadeRef>)> {
        // (Of a prefab a brush placed: its own instance's, not the file's.)
        if let Some((_, Some(index), _)) = scene.selected.view().get(entity)
            && Some(index.instance) == scene.edited.root
        {
            return Some((index.index as usize, None));
        }
        let made = super::made_ref(&scene.edited, scene.indices, scene.mades.view().get(entity)?.0)?;
        Some((made.grid, Some(made)))
    }

    /// `entity` (the file's `index`) as a drag begins, if it can move (its
    /// parent isn't scaled to nothing).
    fn held(scene: &Scene, entity: Entity) -> Option<Held> {
        let (index, made) = Self::named(scene, entity)?;
        let parent = scene.parents.view().get(entity).map(|(p,)| p.get());
        let worlds = scene.worlds.view();
        let parent_world = parent.and_then(|p| worlds.get(p)).map_or(Mat4::IDENTITY, |(w,)| w.matrix());
        let to_parent = parent_world.inverse();
        if !to_parent.is_finite() {
            return None;
        }
        let (_, parent_rotation, _) = parent_world.to_scale_rotation_translation();
        let start = scene.transforms.view().get(entity).map(|(t,)| *t).unwrap_or_default();
        let start_world = parent_world.transform_point3(start.translation);
        Some(Held { entity, index, made, start, start_world, to_parent, parent_rotation, now: start })
    }

    fn start_drag(&mut self, scene: &Scene, (entity, index, gizmo): (Entity, usize, Gizmo), handle: Handle, at: Vec2) -> bool {
        let Some((along, grab)) = Self::grip(&gizmo, handle, at) else {
            return false; // seen along it, or edge on: nowhere on it to hold
        };
        let Some(held) = Self::hold(scene, entity) else {
            return false; // a parent scaled to nothing: nowhere to move to
        };
        self.drag = Some(Drag { along, grab, start: held[0].start, held, ..Drag::new((entity, index), gizmo, handle, at) });
        true
    }

    /// Everything selected as a drag begins, `entity`, the active one,
    /// first. None: it can't move.
    fn hold(scene: &Scene, entity: Entity) -> Option<Vec<Held>> {
        let active = Self::held(scene, entity)?;
        // The others selected, but those under another selected entity
        // (they go with it); one that can't move stays.
        let parents = scene.parents.view();
        let selected = scene.selected.view();
        let ours = |e: Entity| scene.root.is_some_and(|root| parents.scene_of(e) == root);
        let picked: Vec<Entity> = selected.iter().map(|(e, _)| e).filter(|&e| ours(e)).collect();
        let others = selected.iter().filter(|&(e, _)| e != entity && ours(e)).filter_map(|(e, _)| {
            let mut up = parents.get(e).map(|(p,)| p.get());
            while let Some(parent) = up {
                if picked.contains(&parent) {
                    return None;
                }
                up = parents.get(parent).map(|(p,)| p.get());
            }
            Self::held(scene, e)
        });
        let mut held: Vec<Held> = std::iter::once(active).chain(others).collect();
        // The rest in the file's order (as they're said).
        held[1..].sort_by_key(|h| h.index);
        Some(held)
    }

    /// A transform by keys as `keys` say: begun, if none goes on, on the
    /// selected `points` or the active entity, `found`, and all that's
    /// selected with it; what it does now. Nothing if there's nothing to move.
    fn hold_keys(
        &mut self,
        scene: &Scene,
        found: Option<(Entity, usize, Gizmo)>,
        points: Option<&(Gizmo, Vec<HeldPoints>)>,
        keys: KeyTransform,
        moves: &mut Store<Transform>,
    ) -> Option<SceneEvent> {
        let mut drag = match self.drag.take() {
            Some(drag) if drag.keys.is_some() => drag,
            // A handle's held: that goes on.
            Some(drag) => {
                self.drag = Some(drag);
                return None;
            }
            None => {
                let (gizmo, first) = found.map(|(e, i, g)| (g, (e, i))).or_else(|| points.and_then(|(g, held)| Some((*g, held.first().map(|h| (h.entity, h.index))?))))?;
                let at = self.pointer.unwrap_or_else(|| gizmo.screen(gizmo.origin).unwrap_or_default() + Vec2::X * 100.0);
                let drag = Drag::new(first, gizmo, Handle::Centre, at);
                let (drag, world) = match (found, points) {
                    (Some(_), _) => {
                        let held = Self::hold(scene, first.0)?;
                        let world = scene.worlds.view().get(first.0).map(|(w,)| w.matrix());
                        (Drag { start: held[0].start, held, ..drag }, world)
                    }
                    (None, Some((_, held))) => (Drag { points: Some(held.clone()), ..drag }, held.first().map(|h| h.to_world)),
                    (None, None) => return None,
                };
                let rotation = world.map_or(Quat::IDENTITY, |world| world.to_scale_rotation_translation().1);
                Drag { keys: Some(Keyed { now: keys, rotation, waiting: self.pointer.is_none() }), ..drag }
            }
        };
        let now = self.pointer.unwrap_or(drag.pointer);
        let keyed = drag.keys.as_mut()?;
        // Another thing done (G, then R): from where the pointer is.
        if keyed.now.mode != keys.mode {
            drag.pointer = now;
            drag.turned = 0.0;
            drag.last = drag.gizmo.screen(drag.gizmo.origin).map_or(Vec2::ZERO, |centre| now - centre);
        }
        keyed.now = keys;
        let own = keys.local || (keys.mode == GizmoMode::Scale && drag.points.is_none());
        drag.gizmo.mode = keys.mode;
        drag.gizmo.axes = if own { AXES.map(|axis| (keyed.rotation * axis).normalize_or(axis)) } else { AXES };
        drag.origin = drag.gizmo.origin;
        drag.handle = match keys.axis.map(|axis| axis as usize) {
            // (A 2D scene: only what it has a handle for.)
            Some(2) if drag.gizmo.flat && keys.plane && keys.mode != GizmoMode::Rotate => Handle::Plane(2),
            Some(axis) if !drag.gizmo.shows(axis) || (drag.gizmo.flat && keys.plane) => Handle::Centre,
            Some(axis) if keys.plane && keys.mode != GizmoMode::Rotate => Handle::Plane(axis),
            Some(axis) => Handle::Axis(axis),
            None => Handle::Centre,
        };
        self.hover = None;
        self.drag_to(drag, now, moves)
    }

    /// The dragged entities as the pointer at `at` makes them: moved along
    /// the arrow (all by as much), turned around the ring's axis (all
    /// around the gizmo), or scaled (each in place, by as much).
    fn drag_to(&mut self, mut drag: Drag, at: Vec2, moves: &mut Store<Transform>) -> Option<SceneEvent> {
        let gizmo = drag.gizmo;
        // In whole steps when snapping (Ctrl/Cmd: the other way).
        let snapping = self.snap.on != drag.ctrl;
        let step = |x: f32, size: f32| if snapping && size.is_finite() && size > 0.0 { (x / size).round() * size } else { x };
        let snap = self.snap;
        let keyed = drag.keys.map(|keys| drag.keyed(&keys.now, at, snap));
        let change = match (gizmo.mode, drag.handle) {
            _ if let Some(change) = keyed => change,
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
                // Flat: Z's scale left alone.
                Change::Scale(if gizmo.flat { Vec3::new(factor, factor, 1.0) } else { Vec3::splat(factor) })
            }
            _ => return None,
        };
        // Vertices: each moved in the world (turned and scaled about the
        // gizmo, their centre), then as its primitive's mesh made right; if
        // any isn't a solid, all stay where they last were.
        if let Some(points) = &mut drag.points {
            let pivot = gizmo.origin;
            let apply = |w: Vec3| match change {
                Change::Move(offset) => w + offset,
                Change::Turn(turn) => pivot + turn * (w - pivot),
                Change::Scale(factor) => {
                    let from = w - pivot;
                    pivot + (0..3).map(|axis| gizmo.axes[axis] * (from.dot(gizmo.axes[axis]) * factor[axis])).sum::<Vec3>()
                }
            };
            let mut made = Vec::with_capacity(points.len());
            for held in points.iter() {
                let moves = held.vertices.iter().map(|&v| {
                    let world = held.to_world.transform_point3(held.start.points.positions[v]);
                    (v, held.to_local.transform_point3(apply(world)))
                });
                let extruded = if let Change::Move(offset) = change { held.extruded(offset) } else { None };
                let Some(mesh) = extruded.unwrap_or_else(|| held.moved(moves)) else {
                    self.drag = Some(drag);
                    return None;
                };
                made.push(mesh);
            }
            for (held, mesh) in points.iter_mut().zip(made) {
                held.now = mesh;
            }
            if let Change::Move(offset) = change {
                drag.origin = gizmo.origin + offset;
            }
            let first = !drag.moved;
            drag.moved = true;
            let entity = drag.index;
            self.drag = Some(drag);
            return first.then_some(SceneEvent::Moving { entity });
        }
        // Turning: around the active entity (held first), where it was.
        let pivot = drag.held.first().map_or(gizmo.origin, |h| h.start_world);
        if let Change::Move(offset) = change {
            drag.origin = gizmo.origin + offset;
        }
        let active = drag.entity;
        for held in &mut drag.held {
            let mut transform = held.start;
            match change {
                Change::Move(offset) => transform.translation = held.to_parent.transform_point3(held.start_world + offset),
                // The one turned around stays put (no rounding off).
                Change::Turn(turn) if held.entity == active => {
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
            held.now = transform;
            moves.set(held.entity, transform);
        }
        let first = !drag.moved;
        drag.moved = true;
        let entity = drag.index;
        self.drag = Some(drag);
        first.then_some(SceneEvent::Moving { entity })
    }
}

#[okami_block::block]
impl Block for GizmoBlock {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let (commands, tabs, sizes, edited_all) = (io.read(self.commands), io.read(self.tabs), io.read(self.size), io.read(self.edited));
        let (indices, mades) = (io.read(self.indices), io.read(self.mades));
        let (selected, transforms, parents, worlds, cameras) = (
            io.read(self.selected),
            io.read(self.transforms),
            io.read(self.parents),
            io.read(self.worlds),
            io.read(self.cameras),
        );
        let scenes_2d = io.read(self.scenes_2d);
        let (shapes, selections) = (io.read(self.shapes), io.read(self.selections));
        let mut lefts = PerTab::new();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let phase = play.of(id);
            let by_keys = |state: &GizmoState| state.drag.as_ref().is_some_and(|drag| drag.keys.is_some());
            // (Said if it ends here, unasked.)
            let mut transforming = by_keys(&state);
            for command in commands_for(&commands, id) {
                match *command {
                    SceneCommand::Gizmo { mode } if mode != state.mode => {
                        state.mode = mode;
                        state.drag = None;
                        state.hover = None;
                    }
                    SceneCommand::Brush { on } if on != state.brush => {
                        state.brush = on;
                        state.drag = None;
                        state.hover = None;
                    }
                    SceneCommand::CsgEdit { mode, .. } if mode.geometry() != state.geometry => {
                        state.geometry = mode.geometry();
                        state.drag = None;
                        state.hover = None;
                    }
                    SceneCommand::Snap(snap) => state.snap = snap,
                    _ => {}
                }
            }
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            if std::mem::replace(&mut state.generation, edited.generation) != edited.generation || phase.playing() {
                state.drag = None;
                state.hover = None;
            }
            let (width, height) = sizes.get(id).copied().unwrap_or(crate::module::SIZE);
            // Painting a grid (brush mode on, a grid selected): no gizmo,
            // every pointer event the view's and the painting tool's.
            // Geometry edit on a CSG object: on the selected vertices and
            // edges (its clicks pick elements, its faces are dragged).
            let geometry = state.brush
                && state.geometry
                && super::hide_made::edited_mesh(edited.root, &io.read(self.marks), &parents, &io.read(self.csgs), &io.read(self.pointed)).is_some();
            let view = super::tab_view(&cameras, tab);
            let (view, layer) = if geometry { (view, String::new()) } else { self.seen(io, &selected, &parents, edited.root, view) };
            let scene = Scene {
                selected: &selected,
                root: edited.root,
                edited,
                indices: &indices,
                mades: &mades,
                transforms: &transforms,
                parents: &parents,
                worlds: &worlds,
                view,
                size: Vec2::new(width as f32, height as f32),
                flat: edited.is_2d(&scenes_2d),
            };
            let selections = selections.view();
            let painting = geometry
                || state.brush
                    && (super::paint::brush_grid(&edited, &io.read(self.grids), &io.read(self.pixel_grids), &io.read(self.marks), &parents, selections.get(tab).and_then(|(_, s, _)| s)).is_some()
                        || super::sculpt::sculpted_terrain(edited.root, &io.read(self.marks), &parents, &io.read(self.terrains)).is_some());
            let found = if phase.playing() || painting { None } else { state.find(&scene) };
            let (elements, file) = selections.get(tab).map_or((None, None), |(_, s, file)| (s.map(SelectionState::elements), file));
            let (elements, file) = (elements.unwrap_or_default(), file.filter(|_| geometry && !phase.playing()));
            let points = file.and_then(|file| state.points(&scene, elements, file, &shapes, &io.read(self.csgs)));
            // A drag of vertices goes on only while they're what's selected.
            if state.drag.as_ref().is_some_and(|d| d.points.is_some()) && points.is_none() {
                state.drag = None;
            }
            // Another entity active now (selected anew): the drag is over.
            if state.drag.as_ref().is_some_and(|d| d.points.is_none() && found.is_none_or(|(e, _, _)| e != d.entity)) {
                state.drag = None;
            }
            state.current = found.map(|(_, _, g)| g).or(points.as_ref().map(|(g, _)| *g));

            let mut left = Vec::new();
            let mut moves = io.write(self.moves);
            let mut events = Vec::new();
            for command in commands_for(&commands, id) {
                if let SceneCommand::Transform(keys) = command {
                    // (Ended as asked: nothing to say. The page may have begun another by then.)
                    transforming = keys.phase == TransformPhase::Hold;
                    match keys.phase {
                        TransformPhase::Hold => {
                            events.extend(state.hold_keys(&scene, found, points.as_ref(), *keys, &mut moves));
                            self.write_points(io, &state, false);
                        }
                        TransformPhase::Done if by_keys(&state) => events.extend(state.drag.take().map(|drag| drag.said()).unwrap_or_default()),
                        TransformPhase::Cancel if by_keys(&state) => {
                            self.write_points(io, &state, true);
                            for held in state.drag.take().iter().filter(|drag| drag.moved).flat_map(|drag| &drag.held) {
                                moves.set(held.entity, held.start);
                            }
                        }
                        TransformPhase::Done | TransformPhase::Cancel => {}
                    }
                    continue;
                }
                let SceneCommand::Pointer(pointer) = command else { continue };
                let pointer = *pointer;
                let at = Vec2::new(pointer.x, pointer.y);
                state.pointer = (pointer.kind != PointerKind::Leave).then_some(at);
                // By keys: only moves matter (the page says when it's over).
                if by_keys(&state) && pointer.kind != PointerKind::Move {
                    continue;
                }
                let mut taken = false;
                match pointer.kind {
                    PointerKind::Down => {
                        let hit = found.filter(|_| pointer.button == PointerButton::Left).and_then(|f| Some((f, f.2.hit(at)?)));
                        taken = hit.is_some_and(|(found, handle)| state.start_drag(&scene, found, handle, at));
                        // Geometry edit: the gizmo on the selected vertices.
                        if let Some((gizmo, held)) = points.clone().filter(|_| !taken && pointer.button == PointerButton::Left)
                            && let Some(handle) = gizmo.hit(at)
                        {
                            taken = state.start_points(gizmo, held, handle, at);
                        }
                        state.pressed = !taken;
                    }
                    PointerKind::Move => {
                        if let Some(mut drag) = state.drag.clone() {
                            drag.ctrl = pointer.ctrl;
                            if let Some(keys) = drag.keys.as_mut().filter(|keys| keys.waiting) {
                                keys.waiting = false;
                                drag.pointer = at;
                                drag.last = drag.gizmo.screen(drag.gizmo.origin).map_or(Vec2::ZERO, |centre| at - centre);
                            }
                            events.extend(state.drag_to(drag, at, &mut moves));
                            self.write_points(io, &state, false);
                            taken = true;
                        } else if !state.pressed {
                            state.hover = state.current.and_then(|g| g.hit(at));
                        }
                    }
                    PointerKind::Up | PointerKind::Leave => {
                        if let Some(drag) = state.drag.take() {
                            taken = pointer.kind == PointerKind::Up;
                            events.extend(drag.said());
                        }
                        state.pressed = false;
                        if pointer.kind == PointerKind::Leave {
                            state.hover = None;
                        }
                    }
                    PointerKind::Wheel => {}
                }
                if !taken {
                    left.push(pointer);
                }
            }
            drop(moves);
            if transforming && !by_keys(&state) {
                events.push(SceneEvent::Transforming { on: false });
            }
            io.write(self.events).extend(events.into_iter().map(|event| TabEvent::new(id.clone(), event)));
            lefts.insert(tab, left);

            // Drawn where it is now (with what it's moving), in the tab's view.
            let shown = match &state.drag {
                Some(drag) => Some(Gizmo::new(drag.gizmo.mode, drag.origin, drag.gizmo.axes, &scene.view, scene.size).flat(drag.gizmo.flat)),
                None => state.current,
            };
            if let (Some(gizmo), Some(root)) = (shown, edited.root) {
                let panes = io.read(self.panes).get(id).copied().unwrap_or_default();
                let target = panes.split.then(|| panes.target(id));
                let guides = state.drag.as_ref().map(Drag::guides).unwrap_or_default();
                {
                    let mut draw = io.write(self.draw);
                    let on_top = &mut draw.layer_in(root, &layer, target.as_deref()).on_top;
                    gizmo.guides(on_top, guides.iter().copied());
                    gizmo.debug(on_top, state.active_handle());
                }
                // In the other panes: as each of them sees it, as big on screen.
                let views = io.read(self.views);
                let others = views.view().get(tab).filter(|_| panes.split).map(|(_, view)| view.clone());
                for side in SIDES.into_iter().filter(|&side| side != panes.side) {
                    let Some(others) = &others else { break };
                    let mut view = others.view_from(side);
                    if !geometry {
                        view = self.seen(io, &selected, &parents, edited.root, view).0;
                    }
                    let there = Gizmo::new(gizmo.mode, gizmo.origin, gizmo.axes, &view, scene.size).flat(gizmo.flat);
                    let target = pane_target(id, side);
                    let mut draw = io.write(self.draw);
                    let on_top = &mut draw.layer_in(root, &layer, Some(&target)).on_top;
                    there.guides(on_top, guides.iter().copied());
                    there.debug(on_top, state.active_handle());
                }
            }
            io.write(self.states).set(tab, state);
        }
        *io.write(self.left) = lefts;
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
    SceneEvent::Moved { entity, translation, rotation_degrees, scale, more, made: None, look: None }
}
