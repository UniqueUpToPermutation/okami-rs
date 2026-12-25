//! [`Elements`]: geometry edit on a CSG object: a click picks a vertex, an
//! edge or a face of a primitive, a box the vertices or edges wholly inside
//! it, and a face dragged is pushed (docs/design/csg.md §9).

use std::collections::HashMap;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Children, Entity, Parent, PrefabIndex, Query, Store, WorldTransform};
use okami_geometry::{CsgCache, CsgSolid, PrimitiveShape};
use okami_protocol::scene::{CsgElement, CsgMode, ElementPart, Pointer, PointerButton, PointerKind, SceneEvent, TabEvent};
use okami_sim::{Csg, CsgShape, csg::ShapeKind, object_solid_cached};
use okami_visual::{
    DebugDraw, PlacedCamera, Transform,
    debug::DebugLayer,
    glam::{Mat4, Vec2, Vec3, Vec4},
};

use super::{
    EDITED, ELEMENT_ASK, ELEMENT_PICKED, EditorTab, Edited, ElementAsk, ElementHow, ElementPick, GizmoState, PLAY_PHASE, POINTER_LEFT, PerTab, Play,
    SIZE, Selected, SelectionState, ViewState,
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

/// The least a primitive's side may be pulled in to.
const LEAST_SIDE: f32 = 0.01;
/// A face looked at nearly head-on (its normal this near the view's
/// direction, by the cosine) is pushed by dragging up and down instead:
/// along its normal the pointer would hardly move.
const HEAD_ON: f32 = 0.97;

/// A face pressed in face mode, as it was then: dragged past
/// [`CLICK_SLOP`], it's pushed along its normal, its primitive resized.
#[derive(Debug, Clone, PartialEq)]
struct FaceDrag {
    primitive: Entity,
    /// The primitive's place in the file.
    index: usize,
    face: u8,
    start_shape: CsgShape,
    start: Transform,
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
    /// As the drag has made it, and the faces its splits made (a mesh's:
    /// `[new, from]`).
    now_shape: CsgShape,
    now: Transform,
    made: Vec<(String, String)>,
}

impl FaceDrag {
    /// A press at `at` on face `face` of `primitive`, hit at `point`.
    fn start(sight: &Sight, shapes: &CsgShapes, primitive: Entity, index: usize, face: u8, point: Vec3, at: Vec2) -> Option<Self> {
        let shapes = shapes.view();
        let (shape, transform) = shapes.get(primitive)?;
        let start = transform.copied().unwrap_or_default();
        let to_world = sight.world * start.to_matrix();
        let (_, normal) = shape.primitive().face_frame(face)?;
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
            start_shape: shape.clone(),
            start,
            per_unit,
            origin: point,
            normal: world_normal,
            press: at,
            along,
            pixels_per_unit,
            moved: false,
            now_shape: shape.clone(),
            now: start,
            made: Vec::new(),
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
        let Some((shape, shift, made)) = self.start_shape.primitive().push(self.face, distance / self.per_unit, LEAST_SIDE) else {
            return false;
        };
        self.now_shape = CsgShape { shape: ShapeKind::from(shape), ..self.start_shape.clone() };
        self.made = made;
        self.now = self.start;
        self.now.translation = self.start.translation + self.start.rotation * (self.start.scale * shift);
        self.moved = true;
        true
    }

    /// What it made, as the file is told it.
    fn resized(&self) -> SceneEvent {
        super::shape_said(self.index, &self.now_shape, self.now.translation, &self.made, false)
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
}

impl okami_ecs::Component for ElementsState {}

/// The tabs: their views (brush mode, the camera), their selections (the
/// elements selected), and this block's state.
type ElementTabs = Query<(EditorTab, Option<ViewState>, Option<SelectionState>, Option<GizmoState>, Option<ElementsState>)>;
/// CSG objects: their primitives (in order), where they are.
type CsgObjects = Query<(Csg, Option<Children>, Option<WorldTransform>)>;
/// A primitive's shape and where its object places it.
type CsgShapes = Query<(CsgShape, Option<Transform>)>;
/// What a solid was built from: the object's grid, each primitive as it was.
type SolidKey = (u32, Vec<(Entity, CsgShape, Option<Transform>)>);

/// Face and vertex mode: brush mode on a CSG object
/// ([`super::hide_made::brush_csg`]) with `csg_edit { mode }`. A click
/// ([`ElementAsk`], from the view) picks the element under the pointer:
/// in vertex mode a vertex, else an edge, and a box (a left drag) the
/// vertices inside it; in face mode the face, as it's pressed. Sent to
/// the selection ([`ElementPick`]), which keeps the mode's (face mode's
/// one face); what a click would pick is drawn (a corner's square, an
/// edge, a face tinted), the box while it's dragged, and the elements
/// selected in yellow. In face mode a left drag from a face pushes it
/// along its normal: its
/// primitive resized and moved so the opposite side stays, snapped to the
/// move step (`snap`, Ctrl/Cmd inverts), `moving` said once and `resized`
/// when it's let go. A face seen head-on is pushed by dragging up.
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
/// (`csg_edit { xray }`, vertex mode) every vertex and edge is drawn
/// faintly and picked, seen or not. The solid
/// is kept, built again when a primitive changes.
#[derive(Ports, Default)]
pub struct Elements {
    #[input(requests = ELEMENT_ASK)]
    pub ask: In<PerTab<ElementAsk>>,
    #[input(requests = POINTER_LEFT)]
    pub pointers: In<PerTab<Vec<Pointer>>>,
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
    #[input]
    pub objects: In<CsgObjects>,
    #[input]
    pub shapes: In<CsgShapes>,
    #[input]
    pub entities: In<Query<(PrefabIndex,)>>,
    #[output]
    pub states: Out<Store<ElementsState>>,
    #[output(provides = ELEMENT_PICKED)]
    pub picked: Out<PerTab<ElementPick>>,
    #[output]
    pub draw: Out<DebugDraw>,
    /// A pushed face's primitive: resized, and moved.
    #[output]
    pub resized: Out<Store<CsgShape>>,
    #[output]
    pub moves: Out<Store<Transform>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
    /// Each object's solid, as last built, and what from; its islands
    /// (only those changed built again, as a primitive is dragged).
    solids: HashMap<Entity, (SolidKey, CsgSolid, CsgCache)>,
}

#[okami_block::block]
impl Block for Elements {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let (asks, pointers, sizes, edited_all) = (io.read(self.ask), io.read(self.pointers), io.read(self.size), io.read(self.edited));
        let (tabs, selected, parents, csgs) = (io.read(self.tabs), io.read(self.selected), io.read(self.parents), io.read(self.csgs));
        let (objects, shapes, entities) = (io.read(self.objects), io.read(self.shapes), io.read(self.entities));
        let mut picks = PerTab::new();
        let mut used = Vec::new();
        let mut events = Vec::new();
        for (tab, (EditorTab { id }, view, selection, gizmo, state)) in tabs.view().iter() {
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
            let object = super::hide_made::brush_csg(edited.root, &selected, &parents, &csgs).filter(|_| on);
            let (Some(object), Some(view), Some(root)) = (object, view, edited.root) else {
                state.drag = None;
                io.write(self.states).set(tab, state);
                continue;
            };
            used.push(object);
            let (width, height) = sizes.get(id).copied().unwrap_or(crate::module::SIZE);
            let size = Vec2::new(width as f32, height as f32);
            let camera = view.view();
            let mode = view.csg_mode();
            if mode != CsgMode::Face {
                state.drag = None;
            }
            let xray = mode == CsgMode::Vertex && view.xray();
            let Some(sight) = sight(&mut self.solids, object, &objects, &shapes, &camera, size, xray) else {
                state.drag = None;
                io.write(self.states).set(tab, state);
                continue;
            };
            let in_file = |found: Vec<(Entity, ElementPart)>| -> Vec<CsgElement> {
                found
                    .into_iter()
                    .filter_map(|(primitive, part)| Some(CsgElement { entity: edited.file_index(&entities, &parents, Some(primitive))?, part }))
                    .collect()
            };
            match asks.get(&tab).copied() {
                Some(ElementAsk::Box { .. }) if mode != CsgMode::Vertex => state.rect = None,
                Some(ElementAsk::Click { x, y, toggle }) => {
                    let elements = in_file(pick(&sight, Vec2::new(x, y), mode).into_iter().collect());
                    picks.insert(tab, ElementPick { elements, how: if toggle { ElementHow::Toggle } else { ElementHow::Replace } });
                }
                Some(ElementAsk::Box { from, to, how, done: true }) => {
                    state.rect = None;
                    picks.insert(tab, ElementPick { elements: in_file(box_pick(&sight, from, to)), how });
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
                        state.drag = sight.face_hit(at).and_then(|(primitive, face, point)| {
                            let index = edited.file_index(&entities, &parents, Some(primitive))?;
                            FaceDrag::start(&sight, &shapes, primitive, index, u8::try_from(face).ok()?, point, at)
                        });
                    }
                    PointerKind::Move => {
                        if let Some(drag) = &mut state.drag {
                            let first = !drag.moved;
                            if drag.push_to(&camera, size, at, snap.on != pointer.ctrl, snap.translate) {
                                io.write(self.resized).set(drag.primitive, drag.now_shape.clone());
                                io.write(self.moves).set(drag.primitive, drag.now);
                                if first {
                                    events.push(TabEvent::new(id.clone(), SceneEvent::Moving { entity: drag.index }));
                                }
                            }
                        }
                    }
                    PointerKind::Up | PointerKind::Leave => {
                        if let Some(drag) = state.drag.take().filter(|d| d.moved) {
                            events.push(TabEvent::new(id.clone(), drag.resized()));
                        }
                    }
                    PointerKind::Down | PointerKind::Wheel => {}
                }
            }
            // While a box or a face is dragged nothing is hovered.
            let hover = state.pointer.filter(|_| state.rect.is_none() && state.drag.is_none()).and_then(|at| pick(&sight, at, mode));

            let (shapes, objects) = (shapes.view(), objects.view());
            let world = objects.get(object).and_then(|(_, _, w)| w.copied()).map_or(Mat4::IDENTITY, |w| w.matrix());
            let mut draw = io.write(self.draw);
            let layer = &mut draw.scene(root).on_top;
            let to_world = |primitive: Entity| {
                let (shape, transform) = shapes.get(primitive)?;
                Some((shape, world * transform.map_or(Mat4::IDENTITY, Transform::to_matrix)))
            };
            if xray {
                for (_, shape, corners, _) in sight.corners() {
                    for [a, b] in shape.edges() {
                        layer.line_width(corners[a], corners[b], XRAY_EDGE, XRAY);
                    }
                    for &at in &corners {
                        layer.square(at, VERTEX_SIZE * 0.75, XRAY);
                    }
                }
            }
            for element in selection.map(SelectionState::elements).unwrap_or_default() {
                let Some(primitive) = edited.entity(&entities, element.entity) else { continue };
                if let Some((shape, to_world)) = to_world(primitive) {
                    let made = Made { solid: sight.solid, world, primitive };
                    draw_element(layer, shape, to_world, made, &element.part, SELECTED, SELECTED_FILL);
                }
            }
            if let Some((primitive, part)) = hover
                && let Some((shape, to_world)) = to_world(primitive)
            {
                let made = Made { solid: sight.solid, world, primitive };
                draw_element(layer, shape, to_world, made, &part, HOVER, HOVER_FILL);
            }
            if let Some((from, to)) = state.rect {
                draw_box(layer, &camera, size, from, to);
            }
            io.write(self.states).set(tab, state);
        }
        // Objects no tab works on: their solids go.
        self.solids.retain(|object, _| used.contains(object));
        *io.write(self.picked) = picks;
        io.write(self.events).extend(events);
    }
}

/// Whether geometry edit is on in a tab with view `view`: brush mode and
/// `csg_edit` in face or vertex mode, not playing.
fn on_now(view: Option<&ViewState>, play: &Play, id: &str) -> bool {
    view.is_some_and(|v| v.painting() && v.geometry()) && !play.of(id).playing()
}

/// One CSG object as a view sees it: its primitives (each its shape and
/// where it is in the world), its solid, the camera.
struct Sight<'a> {
    primitives: Vec<(Entity, CsgShape, Mat4)>,
    solid: &'a CsgSolid,
    camera: &'a PlacedCamera,
    size: Vec2,
    view_proj: Mat4,
    world: Mat4,
    to_local: Mat4,
    /// Every vertex and edge in sight (vertex mode's X-ray).
    xray: bool,
}

/// `object` as seen through `camera` in a view of `size`; its solid kept in
/// `solids`, built again only if a primitive changed.
fn sight<'a>(
    solids: &'a mut HashMap<Entity, (SolidKey, CsgSolid, CsgCache)>,
    object: Entity,
    objects: &CsgObjects,
    shapes: &CsgShapes,
    camera: &'a PlacedCamera,
    size: Vec2,
    xray: bool,
) -> Option<Sight<'a>> {
    let (objects, shapes) = (objects.view(), shapes.view());
    let (csg, children, world) = objects.get(object)?;
    let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
    let children = children.map(|c| c.as_slice()).unwrap_or_default();
    let key: SolidKey = (
        csg.grid.to_bits(),
        children.iter().filter_map(|&c| shapes.get(c).map(|(s, t)| (c, s.clone(), t.copied()))).collect(),
    );
    let held = solids.entry(object).or_insert_with(|| ((u32::MAX, Vec::new()), CsgSolid::default(), CsgCache::default()));
    if held.0 != key {
        held.1 = object_solid_cached(csg, children, |e| shapes.get(e), &mut held.2);
        held.0 = key.clone();
    }
    let primitives = key.1.into_iter().map(|(e, shape, t)| (e, shape, world * t.map_or(Mat4::IDENTITY, |t| t.to_matrix()))).collect();
    Some(Sight {
        primitives,
        solid: &solids.get(&object)?.1,
        camera,
        size,
        view_proj: camera.view_proj(size.x / size.y.max(1.0)),
        world,
        to_local: world.inverse(),
        xray,
    })
}

impl Sight<'_> {
    fn screen(&self, p: Vec3) -> Option<Vec2> {
        screen(self.view_proj, self.size, p)
    }

    /// The face seen at pixel `at`: its primitive and index. Only the
    /// solid's (a cutter's where it cuts; elsewhere it has no surface).
    fn face_at(&self, at: Vec2) -> Option<(Entity, usize)> {
        let (origin, direction) = super::view::world_ray(self.camera, self.size, at)?;
        let (origin, direction) = (self.to_local.transform_point3(origin), self.to_local.transform_vector3(direction));
        self.solid.raycast(origin, direction).map(|(face, _)| (Entity::from_bits(face.primitive), usize::from(face.face)))
    }

    /// The face seen at pixel `at`, as [`face_at`](Self::face_at), and
    /// where it's hit (world).
    fn face_hit(&self, at: Vec2) -> Option<(Entity, usize, Vec3)> {
        let (origin, direction) = super::view::world_ray(self.camera, self.size, at)?;
        let (local, along) = (self.to_local.transform_point3(origin), self.to_local.transform_vector3(direction));
        let (face, t) = self.solid.raycast(local, along)?;
        Some((Entity::from_bits(face.primitive), usize::from(face.face), self.world.transform_point3(local + along * t)))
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

    /// Face `face` of `primitive` as an element (by its name).
    fn face(&self, primitive: Entity, face: usize) -> Option<(Entity, ElementPart)> {
        let (_, shape, _) = self.primitives.iter().find(|(e, ..)| *e == primitive)?;
        let name = shape.face_name(u8::try_from(face).ok()?);
        (!name.is_empty()).then(|| (primitive, ElementPart::Face(name.to_owned())))
    }

    /// Each primitive: its entity, its shape's kind, its corners in the
    /// world and on screen.
    fn corners(&self) -> impl Iterator<Item = (Entity, PrimitiveShape, Vec<Vec3>, Vec<Option<Vec2>>)> + '_ {
        self.primitives.iter().map(|(entity, shape, to_world)| {
            let kind = shape.primitive();
            let corners: Vec<Vec3> = kind.corners().into_iter().map(|c| to_world.transform_point3(c)).collect();
            let on_screen = corners.iter().map(|&c| self.screen(c)).collect();
            (*entity, kind, corners, on_screen)
        })
    }
}

/// The element of `sight`'s object under pixel `pointer` that `mode`
/// picks (see [`Elements`]): in vertex mode the nearest vertex within
/// reach of the pointer, in sight, else the nearest such edge; in face
/// mode the face seen there.
fn pick(sight: &Sight, pointer: Vec2, mode: CsgMode) -> Option<(Entity, ElementPart)> {
    let hit = sight.face_at(pointer);
    match mode {
        CsgMode::Object => None,
        CsgMode::Vertex => [true, false].into_iter().find_map(|vertices| nearest(sight, pointer, hit, vertices)),
        CsgMode::Face => {
            let (primitive, face) = hit?;
            sight.face(primitive, face)
        }
    }
}

/// The nearest vertex (`vertices`) or edge within reach of `pointer`, in
/// sight; a primitive's whose face is under it (`hit`) a little preferred.
fn nearest(sight: &Sight, pointer: Vec2, hit: Option<(Entity, usize)>, vertices: bool) -> Option<(Entity, ElementPart)> {
    let right = sight.camera.rotation * Vec3::X;
    let reach = |p: Vec3, world: f32, bounds: (f32, f32)| reach(sight.view_proj, sight.size, right, p, world, bounds);
    // (pixels from the pointer, less a little for the primitive under
    // it: of corners two primitives share, its), the element
    let mut best: Option<Candidate> = None;
    let better = |found: &Option<Candidate>, d: f32| found.as_ref().is_none_or(|(best, ..)| d < *best);
    for (child, shape, corners, on_screen) in sight.corners() {
        let bias = if hit.is_some_and(|(p, _)| p == child) { 0.5 } else { 0.0 };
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
            for [a, b] in shape.edges() {
                let (Some(sa), Some(sb)) = (on_screen[a], on_screen[b]) else { continue };
                let (d, t) = segment_closest(pointer, sa, sb);
                let near = corners[a].lerp(corners[b], t);
                if d > reach(near, EDGE_WORLD, EDGE_PX) || !sight.seen(near) {
                    continue;
                }
                if better(&best, d - bias) {
                    best = Some((d - bias, child, ElementPart::Edge([a as u32, b as u32])));
                }
            }
        }
    }
    best.map(|(_, primitive, part)| (primitive, part))
}

/// The vertices of `sight`'s object inside a box from pixel `from` to
/// `to`, in sight (a box selects only vertices; the gizmo moves them).
fn box_pick(sight: &Sight, from: Vec2, to: Vec2) -> Vec<(Entity, ElementPart)> {
    let (low, high) = (from.min(to), from.max(to));
    let inside = |p: Vec2| p.cmpge(low).all() && p.cmple(high).all();
    let mut found = Vec::new();
    for (child, _, corners, on_screen) in sight.corners() {
        for (i, at) in on_screen.iter().enumerate() {
            if at.is_some_and(inside) && sight.seen(corners[i]) {
                found.push((child, ElementPart::Vertex(i as u32)));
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

/// The object's solid a face is drawn from: placed by `world`, the face
/// `primitive`'s.
#[derive(Clone, Copy)]
struct Made<'a> {
    solid: &'a CsgSolid,
    world: Mat4,
    primitive: Entity,
}

/// Draws `part` of a primitive of shape `shape` placed by `to_world`: a
/// corner's square, an edge, or a face: what's left of it in the solid
/// (`made`), filled with `fill`, its outline and holes; the primitive's
/// whole face only if none of it is left.
fn draw_element(layer: &mut DebugLayer, shape: &CsgShape, to_world: Mat4, made: Made, part: &ElementPart, color: Vec4, fill: Vec4) {
    let kind: PrimitiveShape = shape.primitive();
    let corners: Vec<Vec3> = kind.corners().into_iter().map(|c| to_world.transform_point3(c)).collect();
    match part {
        ElementPart::Vertex(i) => {
            if let Some(&at) = corners.get(*i as usize) {
                layer.square(at, VERTEX_SIZE, color);
            }
        }
        ElementPart::Edge([a, b]) => {
            if let (Some(&a), Some(&b)) = (corners.get(*a as usize), corners.get(*b as usize)) {
                layer.line_width(a, b, EDGE_WIDTH, color);
            }
        }
        ElementPart::Face(name) => {
            let Some(face) = shape.face_index(name) else { return };
            let id = okami_geometry::FaceId { primitive: made.primitive.to_bits(), face };
            let mut drawn = false;
            for polygon in made.solid.polygons.iter().filter(|p| p.face == id) {
                let place = |v: okami_visual::glam::DVec3| made.world.transform_point3(v.as_vec3());
                for [a, b, c] in polygon.triangles() {
                    layer.triangle(place(a), place(b), place(c), fill);
                }
                for ring in polygon.rings() {
                    for (i, &a) in ring.iter().enumerate() {
                        layer.line_width(place(a), place(ring[(i + 1) % ring.len()]), FACE_EDGE_WIDTH, color);
                    }
                }
                drawn = true;
            }
            if drawn {
                return;
            }
            let loops = kind.face_loops();
            let Some(face_loop) = loops.get(usize::from(face)) else { return };
            let points: Vec<Vec3> = face_loop.iter().map(|&i| corners[i]).collect();
            for i in 1..points.len().saturating_sub(1) {
                layer.triangle(points[0], points[i], points[i + 1], fill);
            }
            for (i, &a) in points.iter().enumerate() {
                layer.line_width(a, points[(i + 1) % points.len()], FACE_EDGE_WIDTH, color);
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
