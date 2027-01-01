//! [`Elements`]: geometry edit on a CSG object, or any entity with mesh
//! data: a click picks a vertex, an edge or a face of a primitive (or of the mesh), a box the vertices or edges wholly inside
//! it, and a face dragged is pushed (docs/design/csg.md §9).

use std::{borrow::Cow, collections::HashMap};

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Parent, PrefabIndex, Query, QueryView, Store, WorldTransform};
use okami_geometry::{CsgPolygon, CsgSolid, EdgeTopology, FaceId, FaceTopology, MeshData, MeshEdit, MeshEditProblem, MeshSelection, MeshShape, Points};
use okami_protocol::scene::{CsgElement, CsgMode, ElementPart, MeshTool, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, TabCommand, TabEvent};
use okami_sim::{Csg, CsgComposite};
use okami_visual::{
    DebugDraw, PlacedCamera,
    debug::DebugLayer,
    glam::{Mat4, Vec2, Vec3, Vec4},
};

use super::{
    COMMANDS, EDITED, PANES, Panes, ELEMENT_ASK, ELEMENT_PICKED, EditorTab, Edited, EditedSceneState, ElementAsk, ElementHow, ElementPick, GizmoState, PLAY_PHASE, POINTER_LEFT, PerTab, Play,
    SIZE, Selected, SelectionState, ViewState, commands_for,
};
use crate::camera::CLICK_SLOP;

/// How near the pointer a corner must be to be picked: so far in world
/// units at its depth (nearer the eye, more pixels), but never fewer
/// pixels than the least nor more than the most.
const VERTEX_WORLD: f32 = 0.25;
const VERTEX_PX: (f32, f32) = (14.0, 36.0);
/// How near an edge, if no corner is (at its point nearest the pointer).
const EDGE_WORLD: f32 = 0.15;
const EDGE_PX: (f32, f32) = (10.0, 24.0);
/// The box's outline.
const BOX_COLOR: Vec4 = Vec4::new(1.0, 1.0, 1.0, 0.9);
const BOX_WIDTH: f32 = 1.5;
/// An element near the pointer: its pixels from it, its primitive, itself.
type Candidate = (f32, Entity, ElementPart);
/// What a click would pick.
const HOVER: Vec4 = Vec4::new(0.45, 0.85, 1.0, 1.0);
const HOVER_FILL: Vec4 = Vec4::new(0.45, 0.85, 1.0, 0.25);
/// What's selected (yellow, as a selected face is).
const SELECTED: Vec4 = Vec4::new(1.0, 0.85, 0.2, 1.0);
const SELECTED_FILL: Vec4 = Vec4::new(1.0, 0.85, 0.2, 0.35);
/// X-ray: every vertex and edge, faint.
const XRAY: Vec4 = Vec4::new(1.0, 1.0, 1.0, 0.55);
const XRAY_EDGE: f32 = 1.0;
/// A corner's square, an edge's and a face's lines (pixels).
const VERTEX_SIZE: f32 = 11.0;
const EDGE_WIDTH: f32 = 4.0;
const FACE_EDGE_WIDTH: f32 = 2.5;

/// A face looked at nearly head-on (its normal this near the view's
/// direction, by the cosine) is pushed by dragging up and down instead:
/// along its normal the pointer would hardly move.
const HEAD_ON: f32 = 0.97;

/// A face pressed in face mode, as it was then: dragged past
/// [`CLICK_SLOP`], it's pushed along its normal.
#[derive(Debug, Clone, PartialEq)]
struct FaceDrag {
    primitive: Entity,
    /// The primitive's place in the file.
    index: usize,
    face: u32,
    start: MeshData,
    start_shape: MeshShape,
    /// A CSG primitive: a push must leave it a solid.
    solid: bool,
    /// How many world units along its normal one of the primitive's own
    /// units is (a scaled primitive's differ).
    per_unit: f32,
    /// Where the press hit the face, and its normal (world).
    origin: Vec3,
    normal: Vec3,
    press: Vec2,
    /// Where along the normal the press's ray passed nearest; `None`:
    /// head-on, pushed by dragging up ([`HEAD_ON`]), so many pixels a unit.
    along: Option<f32>,
    pixels_per_unit: f32,
    /// Past [`CLICK_SLOP`]: pushing (`moving` said).
    moved: bool,
    /// As the drag has made it.
    now: MeshData,
}

impl FaceDrag {
    /// A press at `at` on face `face` of `part`, hit at `point`; none if
    /// a face of it has a hole.
    fn start(sight: &Sight, part: &Part, index: usize, face: u32, point: Vec3, at: Vec2) -> Option<Self> {
        let (primitive, shape, to_world) = (part.entity, part.mesh.view().ok()?.shape()?, part.to_world);
        let (_, normal) = shape.face_frame(face as usize)?;
        // The normal in the world (normals go by the inverse transpose),
        // and how far a unit along the face's own normal goes along it.
        let world_normal = to_world.inverse().transpose().transform_vector3(normal).normalize_or_zero();
        let per_unit = to_world.transform_vector3(normal).dot(world_normal);
        if world_normal == Vec3::ZERO || per_unit.is_nan() || per_unit <= 1e-6 {
            return None;
        }
        let (_, ray) = super::view::world_ray(sight.camera, sight.size, at)?;
        let head_on = ray.normalize_or_zero().dot(world_normal).abs() > HEAD_ON;
        let along = if head_on { None } else { Some(line_along(sight.camera, sight.size, point, world_normal, at)?) };
        let across = world_normal.any_orthonormal_vector();
        let pixels_per_unit = match (sight.screen(point), sight.screen(point + across)) {
            (Some(a), Some(b)) => a.distance(b).max(1e-3),
            _ => return None,
        };
        Some(Self {
            primitive,
            index,
            face,
            start: part.mesh.clone(),
            start_shape: shape,
            solid: sight.composed,
            per_unit,
            origin: point,
            normal: world_normal,
            press: at,
            along,
            pixels_per_unit,
            moved: false,
            now: part.mesh.clone(),
        })
    }

    /// The face pushed as the pointer at `at` makes it, snapped to `step`
    /// if `snapping`; false if it stays (not past [`CLICK_SLOP`] yet, or
    /// its primitive would be pulled in to nothing: it stays where it last was).
    fn push_to(&mut self, camera: &PlacedCamera, size: Vec2, at: Vec2, snapping: bool, step: f32) -> bool {
        if !self.moved && at.distance(self.press) < CLICK_SLOP {
            return false;
        }
        let distance = match self.along {
            Some(start) => line_along(camera, size, self.origin, self.normal, at).map(|along| along - start),
            None => Some((self.press.y - at.y) / self.pixels_per_unit),
        };
        let Some(mut distance) = distance else { return false };
        if snapping && step.is_finite() && step > 0.0 {
            distance = (distance / step).round() * step;
        }
        let (face, distance) = (self.face as usize, distance / self.per_unit);
        // One of the two a cut made: walls between it and the other.
        let offset = self.start_shape.face_frame(face).map_or(Vec3::ZERO, |(_, normal)| normal * distance);
        let now = if self.start.extrudes(self.face, offset) {
            self.start.extruded(self.face, offset, self.solid)
        } else if self.solid {
            self.start_shape.push(face, distance).and_then(|(shape, made)| self.start.reshaped(&shape, &made).ok())
        } else {
            self.start_shape.pushed(face, distance).and_then(|corners| self.start.moved(corners))
        };
        let Some(now) = now else { return false };
        self.now = now;
        self.moved = true;
        true
    }
}

/// Where along the line through `origin` in `direction` (world units, as
/// `direction` is long) the ray through pixel `at` passes nearest (`None`:
/// the ray runs along it).
fn line_along(camera: &PlacedCamera, size: Vec2, origin: Vec3, direction: Vec3, at: Vec2) -> Option<f32> {
    let (from, ray) = super::view::world_ray(camera, size, at)?;
    // The nearest points of two lines: origin + direction·s, from + ray·t.
    let w = origin - from;
    let (a, b, c) = (direction.dot(direction), direction.dot(ray), ray.dot(ray));
    let (d, e) = (direction.dot(w), ray.dot(w));
    let denominator = a * c - b * b;
    (denominator.abs() > 1e-6 * a * c).then_some((b * e - c * d) / denominator)
}

/// Each tab's elements as this block knows them, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default, PartialEq)]
pub struct ElementsState {
    /// Where the pointer is over the viewport (none: it's elsewhere).
    pointer: Option<Vec2>,
    /// A box being dragged, from corner to corner (pixels): drawn.
    rect: Option<(Vec2, Vec2)>,
    /// A face pressed in face mode: dragged, it's pushed.
    drag: Option<FaceDrag>,
    /// Tools asked for (`mesh_tool`), one a step: the next works on what the
    /// last left.
    tools: Vec<MeshTool>,
}

impl okami_ecs::Component for ElementsState {}

/// The tabs: their views (brush mode, the camera), their selections (the
/// elements selected), and this block's state.
type ElementTabs =
    Query<(EditorTab, Option<ViewState>, Option<SelectionState>, Option<GizmoState>, Option<ElementsState>, Option<EditedSceneState>)>;
/// What has mesh data: a CSG object, whose children's are edited, or a mesh
/// of its own; where it is.
type Meshes = Query<MeshItem>;
type MeshItem = (Points, Option<EdgeTopology>, Option<FaceTopology>, Option<CsgComposite>, Option<WorldTransform>);

/// Geometry editing: brush mode on a CSG object
/// ([`super::hide_made::brush_csg`]), or on a mesh of its own, with
/// `csg_edit { mode }`: an object's face and vertex mode, a mesh's point,
/// edge and face mode. A click
/// ([`ElementAsk`], from the view) picks the element under the pointer:
/// in vertex mode a vertex, else an edge, and a box (a left drag) the
/// vertices inside it; in point and edge mode only points and only edges,
/// by clicks and boxes alike; in face mode the face, as it's pressed. Sent to
/// the selection ([`ElementPick`]), which keeps the mode's (face mode's
/// one face); what a click would pick is drawn (a corner's square, an
/// edge, a face tinted), the box while it's dragged, and the elements
/// selected in yellow. In face mode a left drag from a face pushes it
/// along its normal, the opposite side staying put, snapped to the
/// move step (`snap`, Ctrl/Cmd inverts), `moving` said once and `reshaped`
/// when it's let go. A face seen head-on is pushed by dragging up. One with
/// another beside it in its plane (a cut's two) is extruded
/// ([`MeshData::extruded`]). A `mesh_tool` ([`MeshTool`]) cuts or joins
/// what's selected, and what it made is selected.
///
/// Picked on the CPU, not by the renderer's ID pass (only the object
/// matters, and hovering needs an answer every step), only what's in
/// sight: a face is the one seen under the pointer (the ray cast at the
/// object's solid; a cutter's only where it cuts: elsewhere it has no
/// surface); a vertex the nearest corner of any primitive within reach of
/// the pointer (on the object or past its outline; nothing of the solid
/// in front of it, a cutter's too), an edge likewise. Reach is a distance
/// in world units at the corner's (the edge's nearest point's) depth, so
/// nearer ones are easier to hit, but at least [`VERTEX_PX`]'s (and
/// [`EDGE_PX`]'s) fewest pixels and at most their most. A box takes the
/// vertices inside it and seen (see [`box_pick`]). With X-ray
/// (`csg_edit { xray }`, every mode but faces) every vertex and edge is drawn
/// faintly and picked, seen or not.
///
/// All of it is read from mesh data (docs/design/data-and-brushes.md §2):
/// a CSG object's as composed ([`CsgComposite`]), a step behind a drag, or
/// an entity's own points, edges and faces, whichever it has. Edits are
/// written there too, if the file gives the entity a mesh: any other's
/// elements are only selected. A CSG primitive must stay a solid; a mesh of
/// its own needn't be one ([`MeshData::moved`]).
#[derive(Ports, Default)]
pub struct Elements {
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = ELEMENT_ASK)]
    pub ask: In<PerTab<ElementAsk>>,
    #[input(requests = POINTER_LEFT)]
    pub pointers: In<PerTab<Vec<Pointer>>>,
    #[input(requests = PANES)]
    pub panes: In<HashMap<String, Panes>>,
    #[input(requests = SIZE)]
    pub size: In<HashMap<String, (u32, u32)>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub tabs: In<ElementTabs>,
    #[input]
    pub selected: In<Query<(Selected,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub csgs: In<Query<(Csg,)>>,
    /// What has mesh data of its own: geometry edit's too.
    #[input]
    pub pointed: In<super::hide_made::Pointed>,
    #[input]
    pub meshes: In<Meshes>,
    #[input]
    pub entities: In<Query<(PrefabIndex,)>>,
    #[output]
    pub states: Out<Store<ElementsState>>,
    #[output(provides = ELEMENT_PICKED)]
    pub picked: Out<PerTab<ElementPick>>,
    #[output]
    pub draw: Out<DebugDraw>,
    /// A pushed face's mesh.
    #[output]
    pub points: Out<Store<Points>>,
    #[output]
    pub edges: Out<Store<EdgeTopology>>,
    #[output]
    pub faces: Out<Store<FaceTopology>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

#[okami_block::block]
impl Block for Elements {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let (asks, pointers, sizes, edited_all) = (io.read(self.ask), io.read(self.pointers), io.read(self.size), io.read(self.edited));
        let (tabs, selected, parents, csgs) = (io.read(self.tabs), io.read(self.selected), io.read(self.parents), io.read(self.csgs));
        let (meshes, entities) = (io.read(self.meshes), io.read(self.entities));
        let (meshes, pointed, commands) = (meshes.view(), io.read(self.pointed), io.read(self.commands));
        let mut picks = PerTab::new();
        let mut events = Vec::new();
        for (tab, (EditorTab { id }, view, selection, gizmo, state, scene)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            if !on_now(view, &play, id) {
                state.rect = None;
            }
            let tab_pointers = pointers.get(&tab).map(Vec::as_slice).unwrap_or_default();
            for pointer in tab_pointers {
                state.pointer = match pointer.kind {
                    PointerKind::Leave => None,
                    _ => Some(Vec2::new(pointer.x, pointer.y)),
                };
            }
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            let on = on_now(view, &play, id);
            state.tools.extend(commands_for(&commands, id).filter_map(|command| match command {
                SceneCommand::MeshTool { tool } => Some(*tool),
                _ => None,
            }));
            let object = super::hide_made::edited_mesh(edited.root, &selected, &parents, &csgs, &pointed).filter(|_| on);
            let (Some(object), Some(view), Some(root)) = (object, view, edited.root) else {
                state.drag = None;
                state.tools.clear();
                io.write(self.states).set(tab, state);
                continue;
            };
            let (width, height) = sizes.get(id).copied().unwrap_or(crate::module::SIZE);
            let size = Vec2::new(width as f32, height as f32);
            let camera = view.view();
            let mode = view.csg_mode();
            if mode != CsgMode::Face {
                state.drag = None;
            }
            let xray = mode.boxes() && view.xray();
            let Some(sight) = sight(object, &meshes, &camera, size, xray) else {
                state.drag = None;
                io.write(self.states).set(tab, state);
                continue;
            };
            // (Not what's only under one of the file's: a block's, a brush's.)
            let in_file = |entity: Entity| {
                edited.file_index(&entities, &parents, Some(entity)).filter(|&index| edited.entity(&entities, index) == Some(entity))
            };
            let elements_of = |found: Vec<(Entity, ElementPart)>| -> Vec<CsgElement> {
                found.into_iter().filter_map(|(entity, part)| Some(CsgElement { entity: in_file(entity)?, part })).collect()
            };
            match asks.get(&tab).copied() {
                Some(ElementAsk::Box { .. }) if !mode.boxes() => state.rect = None,
                Some(ElementAsk::Click { x, y, toggle }) => {
                    let elements = elements_of(pick(&sight, Vec2::new(x, y), mode).into_iter().collect());
                    picks.insert(tab, ElementPick { elements, how: if toggle { ElementHow::Toggle } else { ElementHow::Replace } });
                }
                Some(ElementAsk::Box { from, to, how, done: true }) => {
                    state.rect = None;
                    picks.insert(tab, ElementPick { elements: elements_of(box_pick(&sight, from, to, mode)), how });
                }
                Some(ElementAsk::Box { from, to, done: false, .. }) => state.rect = Some((from, to)),
                Some(ElementAsk::Cancel) => state.rect = None,
                None => {}
            }
            // Face mode: a left press on a face, dragged, pushes it.
            let snap = gizmo.map(GizmoState::snap).unwrap_or_default();
            for pointer in tab_pointers {
                let at = Vec2::new(pointer.x, pointer.y);
                match pointer.kind {
                    PointerKind::Down
                        if mode == CsgMode::Face && pointer.button == PointerButton::Left && !pointer.shift && !pointer.space =>
                    {
                        state.drag = sight.face_hit(at).and_then(|(part, face, point)| {
                            let index = in_file(part.entity).filter(|&index| scene.is_some_and(|scene| super::mesh_in_file(scene, index, &part.mesh)))?;
                            FaceDrag::start(&sight, part, index, face, point, at)
                        });
                    }
                    PointerKind::Move => {
                        if let Some(drag) = &mut state.drag {
                            let first = !drag.moved;
                            if drag.push_to(&camera, size, at, snap.on != pointer.ctrl, snap.translate) {
                                io.write(self.points).set(drag.primitive, drag.now.points.clone());
                                // (It has faces, so edges.)
                                io.write(self.edges).set(drag.primitive, drag.now.edges.clone());
                                io.write(self.faces).set(drag.primitive, drag.now.faces.clone());
                                if first {
                                    events.push(TabEvent::new(id.clone(), SceneEvent::Moving { entity: drag.index }));
                                }
                            }
                        }
                    }
                    PointerKind::Up | PointerKind::Leave => {
                        if let Some(drag) = state.drag.take().filter(|d| d.moved) {
                            events.push(TabEvent::new(id.clone(), super::mesh_said(drag.index, &drag.now, false)));
                        }
                    }
                    PointerKind::Down | PointerKind::Wheel => {}
                }
            }
            if state.drag.is_none() && !state.tools.is_empty() {
                let tool = state.tools.remove(0);
                let chosen = selection.map(SelectionState::elements).unwrap_or_default();
                let find = |index| edited.entity(&entities, index);
                let in_object = |entity| super::hide_made::csg_object(entity, &parents, &csgs).is_some();
                match scene.ok_or_else(String::new).and_then(|scene| use_tool(tool, mode, chosen, scene, &meshes, find, in_object)) {
                    Ok(made) => {
                        let count = made.len();
                        let mut elements = Vec::new();
                        for (i, (index, entity, edit)) in made.into_iter().enumerate() {
                            events.push(TabEvent::new(id.clone(), super::mesh_said(index, &edit.mesh, i + 1 < count)));
                            elements.extend(made_parts(&edit, mode).into_iter().map(|part| CsgElement { entity: index, part }));
                            io.write(self.points).set(entity, edit.mesh.points);
                            if !edit.mesh.edges.is_empty() {
                                io.write(self.edges).set(entity, edit.mesh.edges);
                            }
                            if !edit.mesh.faces.is_empty() {
                                io.write(self.faces).set(entity, edit.mesh.faces);
                            }
                        }
                        picks.insert(tab, ElementPick { elements, how: ElementHow::Replace });
                    }
                    Err(why) => {
                        let message = format!("{}: {why}", tool.title());
                        events.push(TabEvent::new(id.clone(), SceneEvent::ToolRefused { message }));
                    }
                }
            }
            // While a box or a face is dragged nothing is hovered.
            let hover = state.pointer.filter(|_| state.rect.is_none() && state.drag.is_none()).and_then(|at| pick(&sight, at, mode));

            let mut draw = io.write(self.draw);
            let layer = &mut draw.scene(root).on_top;
            // (Points and lines with no faces: nothing else draws them.)
            let bare = !sight.composed && sight.solid.is_empty();
            if xray || bare {
                for part in &sight.parts {
                    for (a, b) in part.edges().filter_map(|[a, b]| part.point(a).zip(part.point(b))) {
                        layer.line_width(a, b, XRAY_EDGE, XRAY);
                    }
                    for &at in part.points.iter().filter(|_| mode != CsgMode::Edge) {
                        layer.square(at, VERTEX_SIZE * 0.75, XRAY);
                    }
                }
            }
            for element in selection.map(SelectionState::elements).unwrap_or_default() {
                if let Some(entity) = edited.entity(&entities, element.entity) {
                    draw_element(layer, &sight, entity, &element.part, SELECTED, SELECTED_FILL);
                }
            }
            if let Some((entity, part)) = hover {
                draw_element(layer, &sight, entity, &part, HOVER, HOVER_FILL);
            }
            if let Some((from, to)) = state.rect {
                // (Just in front of this camera: another pane's would see it there.)
                let target = io.read(self.panes).get(id).filter(|p| p.split).map(|p| p.target(id));
                draw_box(&mut draw.layer_in(root, "", target.as_deref()).on_top, &camera, size, from, to);
            }
            io.write(self.states).set(tab, state);
        }
        *io.write(self.picked) = picks;
        io.write(self.events).extend(events);
    }
}

/// Whether geometry edit is on in a tab with view `view`: brush mode and
/// `csg_edit` in face or vertex mode, not playing.
fn on_now(view: Option<&ViewState>, play: &Play, id: &str) -> bool {
    view.is_some_and(|v| v.painting() && v.geometry()) && !play.of(id).playing()
}

/// `tool` used on the elements selected: each mesh it changed, its place in
/// the file, itself, and how it is now. All or none of them: why not, else.
fn use_tool(
    tool: MeshTool,
    mode: CsgMode,
    elements: &[CsgElement],
    file: &EditedSceneState,
    meshes: &QueryView<'_, MeshItem>,
    find: impl Fn(usize) -> Option<Entity>,
    in_object: impl Fn(Entity) -> bool,
) -> Result<Vec<(usize, Entity, MeshEdit)>, String> {
    // Each mesh's (as it is, not as its object is composed: a step behind).
    let mut chosen: Vec<(usize, Entity, MeshData, MeshSelection)> = Vec::new();
    for element in elements {
        let at = match chosen.iter().position(|(index, ..)| *index == element.entity) {
            Some(at) => at,
            None => {
                let Some(entity) = find(element.entity) else { continue };
                let Some((points, edges, faces, ..)) = meshes.get(entity) else { continue };
                let edges = edges.cloned().unwrap_or_default();
                let faces = faces.cloned().unwrap_or_else(|| FaceTopology::none(&edges));
                let mesh = MeshData { points: points.clone(), edges, faces };
                if !super::mesh_in_file(file, element.entity, &mesh) {
                    return Err("the game makes this mesh, not the scene".into());
                }
                chosen.push((element.entity, entity, mesh, MeshSelection::default()));
                chosen.len() - 1
            }
        };
        let (_, _, mesh, selection) = &mut chosen[at];
        match &element.part {
            ElementPart::Vertex(point) => selection.points.push(*point),
            ElementPart::Edge(ends) => selection.edges.push(*ends),
            ElementPart::Face(name) => selection.faces.extend(mesh.faces.find(name)),
        }
    }
    chosen.sort_by_key(|(index, ..)| *index);
    // (Points made one in a mesh, and one alone in another: that one stays.)
    if tool == MeshTool::Merge && chosen.len() > 1 {
        chosen.retain(|(_, _, _, selection)| selection.points.len() + selection.edges.len() * 2 > 1);
    }
    if chosen.is_empty() {
        let needs = match tool {
            MeshTool::Inset => MeshEditProblem::NoFace,
            MeshTool::Subdivide if mode == CsgMode::Face => MeshEditProblem::NoFace,
            MeshTool::Extend => MeshEditProblem::NoPoint,
            MeshTool::Connect | MeshTool::Merge => MeshEditProblem::NoPoints,
            MeshTool::Subdivide | MeshTool::LoopCut | MeshTool::Dissolve => MeshEditProblem::NoEdge,
        };
        return Err(needs.to_string());
    }
    let used = chosen.into_iter().map(|(index, entity, mesh, selection)| {
        let solid = in_object(entity);
        let edit = match tool {
            MeshTool::Subdivide => mesh.subdivided(&selection, solid),
            MeshTool::LoopCut => mesh.loop_cut(&selection, solid),
            MeshTool::Extend => mesh.extended(&selection, solid),
            MeshTool::Connect => mesh.connected(&selection, solid),
            MeshTool::Inset => mesh.inset(&selection, solid),
            MeshTool::Merge => mesh.merged(&selection, solid),
            MeshTool::Dissolve => mesh.dissolved(&selection, solid),
        };
        Ok((index, entity, edit.map_err(|problem| problem.to_string())?))
    });
    used.collect()
}

/// What a tool made that `mode` selects: in vertex mode its edges, or its
/// points if it made none.
fn made_parts(edit: &MeshEdit, mode: CsgMode) -> Vec<ElementPart> {
    let points = || edit.points.iter().copied().map(ElementPart::Vertex).collect();
    let edges = || edit.edges.iter().copied().map(ElementPart::Edge).collect();
    match mode {
        CsgMode::Object => Vec::new(),
        CsgMode::Face => edit.faces.iter().cloned().map(ElementPart::Face).collect(),
        CsgMode::Edge => edges(),
        CsgMode::Vertex if !edit.edges.is_empty() => edges(),
        CsgMode::Vertex | CsgMode::Point => points(),
    }
}

/// Mesh data geometry edit works on: a CSG object's child's, or an entity's own.
struct Part {
    entity: Entity,
    mesh: MeshData,
    /// From its own space to the world.
    to_world: Mat4,
    /// Its points in the world.
    points: Vec<Vec3>,
}

impl Part {
    /// Its edges, each the points it's between, the smaller first.
    fn edges(&self) -> impl Iterator<Item = [u32; 2]> + '_ {
        let edges = &self.mesh.edges;
        (0..edges.len() as u32).filter_map(|edge| edges.ends(edge)).map(|[a, b]| [a.min(b), a.max(b)])
    }

    fn point(&self, point: u32) -> Option<Vec3> {
        self.points.get(point as usize).copied()
    }
}

/// What's edited as a view sees it: its parts, its surface, the camera.
struct Sight<'a> {
    parts: Vec<Part>,
    /// The surface, each face by its part's place in `parts` and its number there.
    solid: Cow<'a, CsgSolid>,
    camera: &'a PlacedCamera,
    size: Vec2,
    view_proj: Mat4,
    world: Mat4,
    to_local: Mat4,
    /// Every vertex and edge in sight (X-ray).
    xray: bool,
    /// A CSG object's, composed of primitives; else a mesh of its own.
    composed: bool,
}

/// `object` as seen through `camera` in a view of `size` (none: it isn't
/// composed yet, or what it has isn't a mesh).
fn sight<'a>(
    object: Entity,
    meshes: &'a QueryView<'_, MeshItem>,
    camera: &'a PlacedCamera,
    size: Vec2,
    xray: bool,
) -> Option<Sight<'a>> {
    let (points, edges, faces, composite, world) = meshes.get(object)?;
    let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
    let part = |entity: Entity, mesh: MeshData, to_world: Mat4| Part {
        entity,
        points: mesh.points.positions.iter().map(|&p| to_world.transform_point3(p)).collect(),
        mesh,
        to_world,
    };
    let (parts, solid) = if let Some(composite) = &composite {
        let parts = composite.parts().map(|(child, mesh, transform)| part(child, mesh.clone(), world * transform)).collect();
        (parts, Cow::Borrowed(&composite.solid))
    } else {
        let edges = edges.cloned().unwrap_or_default();
        let faces = faces.cloned().unwrap_or_else(|| FaceTopology::none(&edges));
        let mesh = MeshData { points: points.clone(), edges, faces };
        let solid = CsgSolid::of_mesh(mesh.view().ok()?, 0);
        (vec![part(object, mesh, world)], Cow::Owned(solid))
    };
    Some(Sight {
        parts,
        solid,
        camera,
        size,
        view_proj: camera.view_proj(size.x / size.y.max(1.0)),
        world,
        to_local: world.inverse(),
        xray,
        composed: composite.is_some(),
    })
}

impl Sight<'_> {
    fn screen(&self, p: Vec3) -> Option<Vec2> {
        screen(self.view_proj, self.size, p)
    }

    /// The part of `entity`.
    fn part(&self, entity: Entity) -> Option<&Part> {
        self.parts.iter().find(|part| part.entity == entity)
    }

    /// The face seen at pixel `at`: its part, its number, and where it's hit
    /// (world). Only the surface's (a cutter's where it cuts; elsewhere it
    /// has none).
    fn face_hit(&self, at: Vec2) -> Option<(&Part, u32, Vec3)> {
        let (origin, direction) = super::view::world_ray(self.camera, self.size, at)?;
        let (local, along) = (self.to_local.transform_point3(origin), self.to_local.transform_vector3(direction));
        let (face, t) = self.solid.raycast(local, along)?;
        let part = self.parts.get(face.primitive as usize)?;
        Some((part, face.face, self.world.transform_point3(local + along * t)))
    }

    /// Whether `p` (world) is in sight: nothing of the solid in front of it
    /// along the ray through its own pixel. With X-ray anything on screen is.
    fn seen(&self, p: Vec3) -> bool {
        if self.xray {
            return self.screen(p).is_some();
        }
        let Some(at) = self.screen(p) else { return false };
        let Some((origin, direction)) = super::view::world_ray(self.camera, self.size, at) else { return false };
        let along = (p - origin).dot(direction) / direction.length_squared();
        let (origin, direction) = (self.to_local.transform_point3(origin), self.to_local.transform_vector3(direction));
        self.solid.raycast(origin, direction).is_none_or(|(_, t)| t >= along * (1.0 - 1e-3) - 1e-4)
    }

    /// `part`'s points on screen (none: behind the eye).
    fn on_screen(&self, part: &Part) -> Vec<Option<Vec2>> {
        part.points.iter().map(|&p| self.screen(p)).collect()
    }
}

/// The element of `sight`'s object under pixel `pointer` that `mode`
/// picks (see [`Elements`]): in vertex mode the nearest vertex within
/// reach of the pointer, in sight, else the nearest such edge; in point
/// and edge mode only the one; in face mode the face seen there.
fn pick(sight: &Sight, pointer: Vec2, mode: CsgMode) -> Option<(Entity, ElementPart)> {
    let hit = sight.face_hit(pointer).map(|(part, face, _)| (part, face));
    let near = |vertices: bool| nearest(sight, pointer, hit.map(|(part, _)| part.entity), vertices);
    match mode {
        CsgMode::Object => None,
        CsgMode::Vertex => near(true).or_else(|| near(false)),
        CsgMode::Point => near(true),
        CsgMode::Edge => near(false),
        CsgMode::Face => {
            let (part, face) = hit?;
            let name = part.mesh.faces.name(face);
            (!name.is_empty()).then_some((part.entity, ElementPart::Face(name)))
        }
    }
}

/// The nearest vertex (`vertices`) or edge within reach of `pointer`, in
/// sight; a primitive's whose face is under it (`hit`) a little preferred.
fn nearest(sight: &Sight, pointer: Vec2, hit: Option<Entity>, vertices: bool) -> Option<(Entity, ElementPart)> {
    let right = sight.camera.rotation * Vec3::X;
    let reach = |p: Vec3, world: f32, bounds: (f32, f32)| reach(sight.view_proj, sight.size, right, p, world, bounds);
    // (pixels from the pointer, less a little for the primitive under
    // it: of corners two primitives share, its), the element
    let mut best: Option<Candidate> = None;
    let better = |found: &Option<Candidate>, d: f32| found.as_ref().is_none_or(|(best, ..)| d < *best);
    for part in &sight.parts {
        let (child, corners, on_screen) = (part.entity, &part.points, sight.on_screen(part));
        let bias = if hit == Some(child) { 0.5 } else { 0.0 };
        if vertices {
            for (i, &at) in on_screen.iter().enumerate() {
                let Some(at) = at else { continue };
                let d = at.distance(pointer);
                if d > reach(corners[i], VERTEX_WORLD, VERTEX_PX) || !sight.seen(corners[i]) {
                    continue;
                }
                if better(&best, d - bias) {
                    best = Some((d - bias, child, ElementPart::Vertex(i as u32)));
                }
            }
        } else {
            for [a, b] in part.edges() {
                let at = |p: u32| Some((part.point(p)?, (*on_screen.get(p as usize)?)?));
                let (Some((wa, sa)), Some((wb, sb))) = (at(a), at(b)) else { continue };
                let (d, t) = segment_closest(pointer, sa, sb);
                let near = wa.lerp(wb, t);
                if d > reach(near, EDGE_WORLD, EDGE_PX) || !sight.seen(near) {
                    continue;
                }
                if better(&best, d - bias) {
                    best = Some((d - bias, child, ElementPart::Edge([a, b])));
                }
            }
        }
    }
    best.map(|(_, primitive, part)| (primitive, part))
}

/// The vertices of `sight`'s object inside a box from pixel `from` to
/// `to`, in sight; in edge mode the edges, both ends inside it and their
/// middle in sight.
fn box_pick(sight: &Sight, from: Vec2, to: Vec2, mode: CsgMode) -> Vec<(Entity, ElementPart)> {
    let (low, high) = (from.min(to), from.max(to));
    let inside = |p: Vec2| p.cmpge(low).all() && p.cmple(high).all();
    let mut found = Vec::new();
    for part in &sight.parts {
        let on_screen = sight.on_screen(part);
        if mode == CsgMode::Edge {
            let within = |p: u32| on_screen.get(p as usize).copied().flatten().is_some_and(inside);
            let middle_seen = |[a, b]: [u32; 2]| part.point(a).zip(part.point(b)).is_some_and(|(a, b)| sight.seen(a.midpoint(b)));
            let edges = part.edges().filter(|&[a, b]| within(a) && within(b) && middle_seen([a, b]));
            found.extend(edges.map(|ends| (part.entity, ElementPart::Edge(ends))));
            continue;
        }
        for (i, at) in on_screen.into_iter().enumerate() {
            if at.is_some_and(inside) && sight.seen(part.points[i]) {
                found.push((part.entity, ElementPart::Vertex(i as u32)));
            }
        }
    }
    found
}

/// Draws the box dragged from pixel `from` to `to`: its outline just past
/// the near plane, on top.
fn draw_box(layer: &mut DebugLayer, camera: &PlacedCamera, size: Vec2, from: Vec2, to: Vec2) {
    let (low, high) = (from.min(to), from.max(to));
    let corners = [low, Vec2::new(high.x, low.y), high, Vec2::new(low.x, high.y)];
    let points: Option<Vec<Vec3>> = corners
        .iter()
        .map(|&c| super::view::world_ray(camera, size, c).map(|(near, direction)| near + direction * 1e-4))
        .collect();
    let Some(points) = points else { return };
    for k in 0..4 {
        layer.line_width(points[k], points[(k + 1) % 4], BOX_WIDTH, BOX_COLOR);
    }
}

/// Draws `part` of `entity`: a point's square, an edge, or a face: what's
/// left of it in the surface, filled with `fill`, its outline and holes; the
/// whole face as its own mesh has it only if none of it is left.
fn draw_element(layer: &mut DebugLayer, sight: &Sight, entity: Entity, part: &ElementPart, color: Vec4, fill: Vec4) {
    let Some(of) = sight.part(entity) else { return };
    match part {
        ElementPart::Vertex(i) => {
            if let Some(at) = of.point(*i) {
                layer.square(at, VERTEX_SIZE, color);
            }
        }
        ElementPart::Edge([a, b]) => {
            if let (Some(a), Some(b)) = (of.point(*a), of.point(*b)) {
                layer.line_width(a, b, EDGE_WIDTH, color);
            }
        }
        ElementPart::Face(name) => {
            let Some(face) = of.mesh.faces.find(name) else { return };
            let mut draw = |polygon: &CsgPolygon, to_world: Mat4| {
                let place = |v: okami_visual::glam::DVec3| to_world.transform_point3(v.as_vec3());
                for [a, b, c] in polygon.triangles() {
                    layer.triangle(place(a), place(b), place(c), fill);
                }
                for ring in polygon.rings() {
                    for (i, &a) in ring.iter().enumerate() {
                        layer.line_width(place(a), place(ring[(i + 1) % ring.len()]), FACE_EDGE_WIDTH, color);
                    }
                }
            };
            let ours = |id: FaceId| id.face == face && sight.parts.get(id.primitive as usize).is_some_and(|p| p.entity == entity);
            let mut left = sight.solid.polygons.iter().filter(|p| ours(p.face)).peekable();
            if left.peek().is_some() {
                left.for_each(|polygon| draw(polygon, sight.world));
            } else if let Ok(mesh) = of.mesh.view() {
                let whole = CsgSolid::of_mesh(mesh, 0);
                whole.polygons.iter().filter(|p| p.face.face == face).for_each(|polygon| draw(polygon, of.to_world));
            }
        }
    }
}

/// Where world point `p` is drawn in a view of `size` pixels by
/// `view_proj` (none: behind the eye).
fn screen(view_proj: Mat4, size: Vec2, p: Vec3) -> Option<Vec2> {
    let clip = view_proj * p.extend(1.0);
    if clip.w <= 1e-6 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    Some(Vec2::new((ndc.x + 1.0) * 0.5 * size.x, (1.0 - ndc.y) * 0.5 * size.y))
}

/// How many pixels `world` units span at point `p`'s depth in a view of
/// `size` by `view_proj` whose right is `right` (more nearer the eye),
/// within `(least, most)`.
fn reach(view_proj: Mat4, size: Vec2, right: Vec3, p: Vec3, world: f32, (least, most): (f32, f32)) -> f32 {
    let span = screen(view_proj, size, p).zip(screen(view_proj, size, p + right)).map_or(0.0, |(a, b)| a.distance(b));
    (span * world).clamp(least, most)
}

/// How far `p` is from the segment `a`–`b`, and where along it (0 at `a`,
/// 1 at `b`) its nearest point is.
fn segment_closest(p: Vec2, a: Vec2, b: Vec2) -> (f32, f32) {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    (p.distance(a + ab * t), t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearer_points_reach_further() {
        let camera = PlacedCamera::looking_at(okami_visual::Camera::default(), Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO);
        let size = Vec2::new(800.0, 600.0);
        let view_proj = camera.view_proj(size.x / size.y);
        let right = camera.rotation * Vec3::X;
        let at = |z: f32| reach(view_proj, size, right, Vec3::new(0.0, 0.0, z), VERTEX_WORLD, (0.0, f32::INFINITY));
        assert!(at(8.0) > at(0.0) && at(0.0) > at(-20.0), "nearer, more pixels: {} {} {}", at(8.0), at(0.0), at(-20.0));
        // Within the bounds: far ones keep the fewest, near ones the most.
        let bounded = |z: f32| reach(view_proj, size, right, Vec3::new(0.0, 0.0, z), VERTEX_WORLD, VERTEX_PX);
        assert_eq!(bounded(-500.0), VERTEX_PX.0);
        assert_eq!(bounded(9.9), VERTEX_PX.1);
    }

    #[test]
    fn segments_are_measured_to_their_nearest_point() {
        let (a, b) = (Vec2::ZERO, Vec2::new(10.0, 0.0));
        assert_eq!(segment_closest(Vec2::new(5.0, 3.0), a, b), (3.0, 0.5));
        assert_eq!(segment_closest(Vec2::new(-4.0, 3.0), a, b), (5.0, 0.0));
        assert_eq!(segment_closest(Vec2::new(1.0, 1.0), a, a), (2f32.sqrt(), 0.0));
    }
}
