//! [`Elements`]: brush mode's CSG elements: Shift picks a vertex, an edge or
//! a face of a primitive (docs/design/csg.md §9).

use std::collections::HashMap;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Children, Entity, Parent, PrefabIndex, Query, Store, WorldTransform};
use okami_geometry::{CsgSolid, PrimitiveShape};
use okami_protocol::scene::{CsgElement, ElementPart, Pointer, PointerKind};
use okami_sim::{Csg, CsgShape, csg::Operation, object_solid};
use okami_visual::{
    DebugDraw, PlacedCamera, Transform,
    debug::DebugLayer,
    glam::{Mat4, Vec2, Vec3, Vec4},
};

use super::{
    EDITED, ELEMENT_ASK, ELEMENT_PICKED, EditorTab, Edited, ElementAsk, ElementPick, PLAY_PHASE, POINTER_LEFT, PerTab, Play, SIZE,
    Selected, SelectionState, ViewState,
};

/// How near the pointer (pixels) a corner must be to be picked.
const VERTEX_PX: f32 = 8.0;
/// How near an edge, if no corner is.
const EDGE_PX: f32 = 6.0;
/// What the pointer is over while Shift is held.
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
    /// Where the pointer is while Shift is held (none: it isn't).
    shift_at: Option<Vec2>,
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

/// Brush mode on a CSG object ([`super::hide_made::brush_csg`]): a
/// Shift-click ([`ElementAsk`], from the view) picks the vertex, edge or
/// face of a primitive under the pointer, sent to the selection
/// ([`ElementPick`]); while Shift is held what's under the pointer is
/// drawn (a corner's square, an edge, a face tinted), and the elements
/// selected are drawn in yellow.
///
/// Picked on the CPU, not by the renderer's ID pass (only the object
/// matters, and hovering needs an answer every step): the ray is cast at
/// the object's solid and at its cutters' own shapes (they have no
/// surface where they don't cut), the nearest wins; on its primitive, the
/// face hit's nearest corner within [`VERTEX_PX`] of the pointer, else its
/// nearest edge within [`EDGE_PX`], else the face. The solid is kept, built
/// again when a primitive changes.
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
            for pointer in pointers.get(&tab).into_iter().flatten() {
                state.shift_at = match pointer.kind {
                    PointerKind::Leave => None,
                    PointerKind::Wheel => state.shift_at,
                    _ => pointer.shift.then_some(Vec2::new(pointer.x, pointer.y)),
                };
            }
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            let on = view.is_some_and(ViewState::painting) && !play.of(id).playing();
            let object = super::hide_made::brush_csg(edited.root, &selected, &parents, &csgs).filter(|_| on);
            let (Some(object), Some(view), Some(root)) = (object, view, edited.root) else {
                io.write(self.states).set(tab, state);
                continue;
            };
            used.push(object);
            let (width, height) = sizes.get(id).copied().unwrap_or(crate::module::SIZE);
            let size = Vec2::new(width as f32, height as f32);
            let camera = view.view();
            let mut pick = |at: Vec2| self.pick(object, &objects, &shapes, &camera, size, at);

            if let Some(&ElementAsk { x, y, toggle }) = asks.get(&tab) {
                let element = pick(Vec2::new(x, y)).and_then(|(primitive, part)| {
                    let entity = edited.file_index(&entities, &parents, Some(primitive))?;
                    Some(CsgElement { entity, part })
                });
                picks.insert(tab, ElementPick { element, toggle });
            }
            let hover = state.shift_at.and_then(&mut pick);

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
            io.write(self.states).set(tab, state);
        }
        // Objects no tab works on: their solids go.
        self.solids.retain(|object, _| used.contains(object));
        *io.write(self.picked) = picks;
    }
}

impl Elements {
    /// The vertex, edge or face of a primitive of `object` under pixel
    /// `pointer` of a view of `size` through `camera` (see [`Elements`]).
    fn pick(
        &mut self,
        object: Entity,
        objects: &CsgObjects,
        shapes: &CsgShapes,
        camera: &PlacedCamera,
        size: Vec2,
        pointer: Vec2,
    ) -> Option<(Entity, ElementPart)> {
        let (objects, shapes) = (objects.view(), shapes.view());
        let (csg, children, world) = objects.get(object)?;
        let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
        let children = children.map(|c| c.as_slice()).unwrap_or_default();
        let (origin, direction) = super::view::world_ray(camera, size, pointer)?;
        let to_local = world.inverse();
        let (origin, direction) = (to_local.transform_point3(origin), to_local.transform_vector3(direction));

        // The solid, built again only if a primitive changed.
        let key: SolidKey = (
            csg.grid.to_bits(),
            children.iter().filter_map(|&c| shapes.get(c).map(|(s, t)| (c, s.clone(), t.copied()))).collect(),
        );
        if self.solids.get(&object).is_none_or(|(k, _)| *k != key) {
            let solid = object_solid(csg, children, |e| shapes.get(e));
            self.solids.insert(object, (key, solid));
        }
        let solid = &self.solids.get(&object)?.1;
        // (how far along the ray, the primitive, its face)
        let mut best: Option<(f32, Entity, usize)> =
            solid.raycast(origin, direction).map(|(face, t)| (t, Entity::from_bits(face.primitive), usize::from(face.face)));
        for &child in children {
            let Some((shape, transform)) = shapes.get(child) else { continue };
            if shape.op == Operation::Union {
                continue;
            }
            let placed = transform.map_or(Mat4::IDENTITY, Transform::to_matrix);
            let primitive = shape.primitive();
            let corners: Vec<Vec3> = primitive.corners().into_iter().map(|c| placed.transform_point3(c)).collect();
            if let Some((t, face)) = ray_into_convex(&corners, primitive.face_loops(), origin, direction)
                && best.is_none_or(|(nearest, ..)| t < nearest)
            {
                best = Some((t, child, face));
            }
        }
        let (_, primitive, face) = best?;
        let (shape, transform) = shapes.get(primitive)?;
        let to_world = world * transform.map_or(Mat4::IDENTITY, Transform::to_matrix);
        let kind = shape.primitive();
        let view_proj = camera.view_proj(size.x / size.y.max(1.0));
        let on_screen: Vec<Option<Vec2>> = kind.corners().into_iter().map(|c| screen(view_proj, size, to_world.transform_point3(c))).collect();
        let face_loop = *kind.face_loops().get(face)?;
        let corner = face_loop
            .iter()
            .filter_map(|&i| Some((on_screen[i]?.distance(pointer), i)))
            .filter(|&(d, _)| d <= VERTEX_PX)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, i)) = corner {
            return Some((primitive, ElementPart::Vertex(i as u32)));
        }
        let edge = (0..face_loop.len())
            .filter_map(|k| {
                let (a, b) = (face_loop[k], face_loop[(k + 1) % face_loop.len()]);
                let d = segment_distance(pointer, on_screen[a]?, on_screen[b]?);
                (d <= EDGE_PX).then_some((d, [a.min(b) as u32, a.max(b) as u32]))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, edge)) = edge {
            return Some((primitive, ElementPart::Edge(edge)));
        }
        let name = shape.face_name(u8::try_from(face).ok()?);
        (!name.is_empty()).then(|| (primitive, ElementPart::Face(name.to_owned())))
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

/// How far `p` is from the segment `a`–`b`.
fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

/// Where the ray from `origin` along `direction` enters the convex solid
/// with `corners` and faces `loops` (cycles of corners, either way round):
/// how far along `direction`, and the face entered. None if it misses, or
/// starts inside.
fn ray_into_convex(corners: &[Vec3], loops: &[&[usize]], origin: Vec3, direction: Vec3) -> Option<(f32, usize)> {
    if corners.is_empty() {
        return None;
    }
    let centre = corners.iter().sum::<Vec3>() / corners.len() as f32;
    let (mut enter, mut exit, mut entered) = (f32::NEG_INFINITY, f32::INFINITY, None);
    for (index, face) in loops.iter().enumerate() {
        let [a, b, c] = [face[0], face[1], face[2]].map(|i| corners[i]);
        let mut normal = (b - a).cross(c - a);
        if normal.length_squared() < 1e-12 {
            continue;
        }
        if normal.dot(a - centre) < 0.0 {
            normal = -normal; // outwards
        }
        // Along the ray, the distance outside this face's plane is
        // `-ahead + t * towards`.
        let (ahead, towards) = (normal.dot(a - origin), normal.dot(direction));
        if towards.abs() < 1e-12 {
            if ahead < 0.0 {
                return None; // outside and parallel: never in
            }
            continue;
        }
        let t = ahead / towards;
        if towards < 0.0 {
            if t > enter {
                (enter, entered) = (t, Some(index));
            }
        } else {
            exit = exit.min(t);
        }
    }
    let entered = entered?;
    (enter >= 0.0 && enter <= exit).then_some((enter, entered))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_enter_convex_shapes_by_the_face_they_cross() {
        let cube = PrimitiveShape::Box { size: Vec3::splat(2.0) };
        let corners = cube.corners();
        let top = usize::from(cube.face("top").unwrap());
        // From above, straight down: the top, 1 along.
        assert_eq!(ray_into_convex(&corners, cube.face_loops(), Vec3::new(0.2, 2.0, 0.0), Vec3::NEG_Y), Some((1.0, top)));
        // Beside it, and from inside: nothing.
        assert_eq!(ray_into_convex(&corners, cube.face_loops(), Vec3::new(3.0, 2.0, 0.0), Vec3::NEG_Y), None);
        assert_eq!(ray_into_convex(&corners, cube.face_loops(), Vec3::ZERO, Vec3::NEG_Y), None);
        // A wedge's slope, from the front and above.
        let wedge = PrimitiveShape::Wedge { size: Vec3::splat(2.0) };
        let slope = usize::from(wedge.face("slope").unwrap());
        let hit = ray_into_convex(&wedge.corners(), wedge.face_loops(), Vec3::new(0.0, 0.5, 3.0), Vec3::NEG_Z);
        assert_eq!(hit.map(|(_, f)| f), Some(slope));
    }

    #[test]
    fn segments_are_measured_to_their_nearest_point() {
        let (a, b) = (Vec2::ZERO, Vec2::new(10.0, 0.0));
        assert_eq!(segment_distance(Vec2::new(5.0, 3.0), a, b), 3.0);
        assert_eq!(segment_distance(Vec2::new(-4.0, 3.0), a, b), 5.0);
        assert_eq!(segment_distance(Vec2::new(1.0, 1.0), a, a), 2f32.sqrt());
    }
}
