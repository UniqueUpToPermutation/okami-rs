//! [`Elements`]: geometry edit on a CSG object: a click picks a vertex, an
//! edge or a face of a primitive, a box those it touches (docs/design/csg.md §9).

use std::collections::HashMap;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Children, Entity, Parent, PrefabIndex, Query, Store, WorldTransform};
use okami_geometry::{CsgSolid, PrimitiveShape};
use okami_protocol::scene::{CsgElement, ElementKind, ElementPart, Pointer, PointerKind};
use okami_sim::{Csg, CsgShape, object_solid};
use okami_visual::{
    DebugDraw, PlacedCamera, Transform,
    debug::DebugLayer,
    glam::{Mat4, Vec2, Vec3, Vec4},
};

use super::{
    EDITED, ELEMENT_ASK, ELEMENT_PICKED, EditorTab, Edited, ElementAsk, ElementHow, ElementPick, PLAY_PHASE, POINTER_LEFT, PerTab, Play, SIZE,
    Selected, SelectionState, ViewState,
};

/// How near the pointer a corner must be to be picked: so far in world
/// units at its depth (nearer the eye, more pixels), but never fewer
/// pixels than the least nor more than the most.
const VERTEX_WORLD: f32 = 0.25;
const VERTEX_PX: (f32, f32) = (14.0, 36.0);
/// How near an edge, if no corner is (at its point nearest the pointer).
const EDGE_WORLD: f32 = 0.15;
const EDGE_PX: (f32, f32) = (10.0, 24.0);
/// A box selecting faces casts rays over it this many pixels apart at
/// least, and about this many at most (a bigger box, further apart).
const BOX_STEP: f32 = 3.0;
const BOX_RAYS: f32 = 4096.0;
/// How many points along an edge's part inside a box are tested for
/// being in sight (and one more).
const EDGE_SAMPLES: usize = 8;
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
/// A corner's square, an edge's and a face's lines (pixels).
const VERTEX_SIZE: f32 = 11.0;
const EDGE_WIDTH: f32 = 4.0;
const FACE_EDGE_WIDTH: f32 = 2.5;

/// Each tab's elements as this block knows them, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default, PartialEq)]
pub struct ElementsState {
    /// Where the pointer is over the viewport (none: it's elsewhere).
    pointer: Option<Vec2>,
    /// A box being dragged, from corner to corner (pixels): drawn.
    rect: Option<(Vec2, Vec2)>,
}

impl okami_ecs::Component for ElementsState {}

/// The tabs: their views (brush mode, the camera), their selections (the
/// elements selected), and this block's state.
type ElementTabs = Query<(EditorTab, Option<ViewState>, Option<SelectionState>, Option<ElementsState>)>;
/// CSG objects: their primitives (in order), where they are.
type CsgObjects = Query<(Csg, Option<Children>, Option<WorldTransform>)>;
/// A primitive's shape and where its object places it.
type CsgShapes = Query<(CsgShape, Option<Transform>)>;
/// What a solid was built from: the object's grid, each primitive as it was.
type SolidKey = (u32, Vec<(Entity, CsgShape, Option<Transform>)>);

/// Geometry edit: brush mode on a CSG object ([`super::hide_made::brush_csg`])
/// with `csg_edit { geometry }`, selecting the kind of element its
/// `select` names (vertices, edges or faces). A click ([`ElementAsk`],
/// from the view) picks the element of that kind under the pointer, a
/// box (a left drag) those it touches, sent to the selection
/// ([`ElementPick`]); what a click would pick is drawn (a corner's square,
/// an edge, a face tinted), the box while it's dragged, and the elements
/// selected in yellow.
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
/// corners inside it seen, the edges crossing it with a point seen inside
/// it, and the faces seen anywhere inside it (see [`box_pick`]). The solid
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
    /// Each object's solid, as last built, and what from.
    solids: HashMap<Entity, (SolidKey, CsgSolid)>,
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
        for (tab, (EditorTab { id }, view, selection, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            if !on_now(view, &play, id) {
                state.rect = None;
            }
            for pointer in pointers.get(&tab).into_iter().flatten() {
                state.pointer = match pointer.kind {
                    PointerKind::Leave => None,
                    _ => Some(Vec2::new(pointer.x, pointer.y)),
                };
            }
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            let on = on_now(view, &play, id);
            let object = super::hide_made::brush_csg(edited.root, &selected, &parents, &csgs).filter(|_| on);
            let (Some(object), Some(view), Some(root)) = (object, view, edited.root) else {
                io.write(self.states).set(tab, state);
                continue;
            };
            used.push(object);
            let (width, height) = sizes.get(id).copied().unwrap_or(crate::module::SIZE);
            let size = Vec2::new(width as f32, height as f32);
            let camera = view.view();
            let kind = view.select();
            let Some(sight) = sight(&mut self.solids, object, &objects, &shapes, &camera, size) else {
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
                Some(ElementAsk::Click { x, y, toggle }) => {
                    let elements = in_file(pick(&sight, Vec2::new(x, y), kind).into_iter().collect());
                    picks.insert(tab, ElementPick { elements, how: if toggle { ElementHow::Toggle } else { ElementHow::Replace } });
                }
                Some(ElementAsk::Box { from, to, how, done: true }) => {
                    state.rect = None;
                    picks.insert(tab, ElementPick { elements: in_file(box_pick(&sight, from, to, kind)), how });
                }
                Some(ElementAsk::Box { from, to, done: false, .. }) => state.rect = Some((from, to)),
                Some(ElementAsk::Cancel) => state.rect = None,
                None => {}
            }
            // While a box is dragged it's drawn, and nothing hovered.
            let hover = state.pointer.filter(|_| state.rect.is_none()).and_then(|at| pick(&sight, at, kind));

            let (shapes, objects) = (shapes.view(), objects.view());
            let world = objects.get(object).and_then(|(_, _, w)| w.copied()).map_or(Mat4::IDENTITY, |w| w.matrix());
            let mut draw = io.write(self.draw);
            let layer = &mut draw.scene(root).on_top;
            let to_world = |primitive: Entity| {
                let (shape, transform) = shapes.get(primitive)?;
                Some((shape, world * transform.map_or(Mat4::IDENTITY, Transform::to_matrix)))
            };
            for element in selection.map(SelectionState::elements).unwrap_or_default() {
                let Some(primitive) = edited.entity(&entities, element.entity) else { continue };
                if let Some((shape, to_world)) = to_world(primitive) {
                    draw_element(layer, shape, to_world, &element.part, SELECTED, SELECTED_FILL);
                }
            }
            if let Some((primitive, part)) = hover
                && let Some((shape, to_world)) = to_world(primitive)
            {
                draw_element(layer, shape, to_world, &part, HOVER, HOVER_FILL);
            }
            if let Some((from, to)) = state.rect {
                draw_box(layer, &camera, size, from, to);
            }
            io.write(self.states).set(tab, state);
        }
        // Objects no tab works on: their solids go.
        self.solids.retain(|object, _| used.contains(object));
        *io.write(self.picked) = picks;
    }
}

/// Whether geometry edit is on in a tab with view `view`: brush mode and
/// `csg_edit { geometry }`, not playing.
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
    to_local: Mat4,
}

/// `object` as seen through `camera` in a view of `size`; its solid kept in
/// `solids`, built again only if a primitive changed.
fn sight<'a>(
    solids: &'a mut HashMap<Entity, (SolidKey, CsgSolid)>,
    object: Entity,
    objects: &CsgObjects,
    shapes: &CsgShapes,
    camera: &'a PlacedCamera,
    size: Vec2,
) -> Option<Sight<'a>> {
    let (objects, shapes) = (objects.view(), shapes.view());
    let (csg, children, world) = objects.get(object)?;
    let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
    let children = children.map(|c| c.as_slice()).unwrap_or_default();
    let key: SolidKey = (
        csg.grid.to_bits(),
        children.iter().filter_map(|&c| shapes.get(c).map(|(s, t)| (c, s.clone(), t.copied()))).collect(),
    );
    if solids.get(&object).is_none_or(|(k, _)| *k != key) {
        let solid = object_solid(csg, children, |e| shapes.get(e));
        solids.insert(object, (key.clone(), solid));
    }
    let primitives = key.1.into_iter().map(|(e, shape, t)| (e, shape, world * t.map_or(Mat4::IDENTITY, |t| t.to_matrix()))).collect();
    Some(Sight {
        primitives,
        solid: &solids.get(&object)?.1,
        camera,
        size,
        view_proj: camera.view_proj(size.x / size.y.max(1.0)),
        to_local: world.inverse(),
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

    /// Whether `p` (world) is in sight: nothing of the solid in front of it
    /// along the ray through its own pixel.
    fn seen(&self, p: Vec3) -> bool {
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

/// The element of kind `kind` of `sight`'s object under pixel `pointer`
/// (see [`Elements`]): a face, the one seen there; a vertex or an edge,
/// the nearest within reach of the pointer, in sight.
fn pick(sight: &Sight, pointer: Vec2, kind: ElementKind) -> Option<(Entity, ElementPart)> {
    let hit = sight.face_at(pointer);
    if kind == ElementKind::Face {
        let (primitive, face) = hit?;
        return sight.face(primitive, face);
    }
    let right = sight.camera.rotation * Vec3::X;
    let reach = |p: Vec3, world: f32, bounds: (f32, f32)| reach(sight.view_proj, sight.size, right, p, world, bounds);
    // (pixels from the pointer, less a little for the primitive under
    // it: of corners two primitives share, its), the element
    let mut best: Option<Candidate> = None;
    let better = |found: &Option<Candidate>, d: f32| found.as_ref().is_none_or(|(best, ..)| d < *best);
    for (child, shape, corners, on_screen) in sight.corners() {
        let bias = if hit.is_some_and(|(p, _)| p == child) { 0.5 } else { 0.0 };
        if kind == ElementKind::Vertex {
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

/// The elements of kind `kind` of `sight`'s object a box from pixel `from`
/// to `to` touches, in sight: a vertex inside it; an edge crossing it, a
/// point of it inside it seen; a face seen somewhere inside it (rays cast
/// over the box, [`BOX_STEP`] apart at most).
fn box_pick(sight: &Sight, from: Vec2, to: Vec2, kind: ElementKind) -> Vec<(Entity, ElementPart)> {
    let (low, high) = (from.min(to), from.max(to));
    let inside = |p: Vec2| p.cmpge(low).all() && p.cmple(high).all();
    let mut found = Vec::new();
    match kind {
        ElementKind::Vertex => {
            for (child, _, corners, on_screen) in sight.corners() {
                for (i, at) in on_screen.iter().enumerate() {
                    if at.is_some_and(inside) && sight.seen(corners[i]) {
                        found.push((child, ElementPart::Vertex(i as u32)));
                    }
                }
            }
        }
        ElementKind::Edge => {
            for (child, shape, corners, on_screen) in sight.corners() {
                for [a, b] in shape.edges() {
                    let (Some(sa), Some(sb)) = (on_screen[a], on_screen[b]) else { continue };
                    let Some((s0, s1)) = clip_segment(sa, sb, low, high) else { continue };
                    // Points along the part inside, from the screen's
                    // fraction to the edge's (perspective: by clip w).
                    let w = |p: Vec3| (sight.view_proj * p.extend(1.0)).w;
                    let (wa, wb) = (w(corners[a]), w(corners[b]));
                    let seen = (0..=EDGE_SAMPLES).any(|k| {
                        let s = s0 + (s1 - s0) * k as f32 / EDGE_SAMPLES as f32;
                        let t = s * wa / ((1.0 - s) * wb + s * wa);
                        sight.seen(corners[a].lerp(corners[b], t))
                    });
                    if seen {
                        found.push((child, ElementPart::Edge([a as u32, b as u32])));
                    }
                }
            }
        }
        ElementKind::Face => {
            let span = high - low;
            let step = (span.x * span.y / BOX_RAYS).sqrt().max(BOX_STEP);
            let (columns, rows) = ((span.x / step).ceil() as usize, (span.y / step).ceil() as usize);
            let mut faces: Vec<(Entity, usize)> = Vec::new();
            for row in 0..=rows {
                for column in 0..=columns {
                    let at = (low + Vec2::new(column as f32, row as f32) * step).min(high);
                    if let Some(face) = sight.face_at(at)
                        && !faces.contains(&face)
                    {
                        faces.push(face);
                    }
                }
            }
            faces.sort_by_key(|&(primitive, face)| (sight.primitives.iter().position(|(e, ..)| *e == primitive), face));
            found.extend(faces.into_iter().filter_map(|(primitive, face)| sight.face(primitive, face)));
        }
    }
    found
}

/// The part of the segment from `a` to `b` inside the box from `low` to
/// `high`, as fractions along it (Liang and Barsky); none if it misses.
fn clip_segment(a: Vec2, b: Vec2, low: Vec2, high: Vec2) -> Option<(f32, f32)> {
    let d = b - a;
    let (mut enter, mut exit) = (0.0f32, 1.0f32);
    for (p, q) in [(-d.x, a.x - low.x), (d.x, high.x - a.x), (-d.y, a.y - low.y), (d.y, high.y - a.y)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                enter = enter.max(t);
            } else {
                exit = exit.min(t);
            }
        }
    }
    (enter <= exit).then_some((enter, exit))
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

/// Draws `part` of a primitive of shape `shape` placed by `to_world`: a
/// corner's square, an edge, or a face filled with `fill` and its edges.
fn draw_element(layer: &mut DebugLayer, shape: &CsgShape, to_world: Mat4, part: &ElementPart, color: Vec4, fill: Vec4) {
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
            let Some(face_loop) = kind.face_loops().get(usize::from(face)) else { return };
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
    fn segments_are_clipped_to_a_box() {
        let (low, high) = (Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0));
        // Across it, from the left to the right: its middle half.
        assert_eq!(clip_segment(Vec2::new(-10.0, 5.0), Vec2::new(30.0, 5.0), low, high), Some((0.25, 0.5)));
        // Wholly inside, and beside it.
        assert_eq!(clip_segment(Vec2::new(2.0, 2.0), Vec2::new(8.0, 3.0), low, high), Some((0.0, 1.0)));
        assert_eq!(clip_segment(Vec2::new(12.0, 0.0), Vec2::new(12.0, 10.0), low, high), None);
        // Past a corner, diagonally: misses.
        assert_eq!(clip_segment(Vec2::new(8.0, -5.0), Vec2::new(16.0, 3.0), low, high), None);
    }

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
