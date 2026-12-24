//! [`Outline`]: boxes round what's selected.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Children, Entity, Parent, Query, WorldTransform};
use okami_sim::{Csg, CsgShape, csg::{Operation, ShapeKind}, object_solid};
use okami_visual::{
    CameraQuery, DebugDraw, Transform,
    glam::{Mat4, Vec3, Vec4},
    skinned_mesh::SkinnedDraw,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    okami_asset::Mesh,
};

use super::{EDITED, Edited, PerTab, Selected};

/// The boxes round what's selected: the active entity's, the others'.
const SELECTED_ACTIVE: Vec4 = Vec4::new(1.0, 0.8, 0.25, 1.0);
const SELECTED: Vec4 = Vec4::new(1.0, 0.5, 0.1, 0.8);
/// The box round a selected entity that draws nothing (world units).
const MARKER: f32 = 0.3;
/// Their lines' width (pixels): wider than debug drawing's, to be seen.
const OUTLINE_WIDTH: f32 = 3.0;
/// A selected CSG object's cutters, which have no faces of their own to
/// see: a subtract's, an intersect's.
const SUBTRACT: Vec4 = Vec4::new(1.0, 0.3, 0.25, 0.8);
const INTERSECT: Vec4 = Vec4::new(0.3, 0.6, 1.0, 0.8);
const CUTTER_WIDTH: f32 = 1.5;
/// A selected face of a CSG primitive: filled, its edges drawn.
const FACE_FILL: Vec4 = Vec4::new(1.0, 0.8, 0.25, 0.3);
const FACE_EDGE: Vec4 = Vec4::new(1.0, 0.95, 0.6, 1.0);

/// What's selected: where, and its sprite (an icon's box is its sprite's).
type SelectedQuery = Query<(Selected, Option<WorldTransform>, Option<SpriteDraw>)>;
/// CSG primitives: their shapes, where they are, their objects.
type CsgShapes = Query<(CsgShape, Option<WorldTransform>, Option<Parent>)>;
/// CSG objects: their primitives (in order), where they are.
type CsgObjects = Query<(Csg, Option<Children>, Option<WorldTransform>)>;
/// What draws a mesh, and where.
type Drawn = Query<(WorldTransform, Option<MeshDraw>, Option<SkinnedDraw>)>;

/// A box round each selected entity, on top (the active one brighter):
/// one mesh's own (turned with it), the box holding all it draws (a group,
/// a nested scene), or a small one where it is (nothing drawn), as big as
/// its icon if it has one (a light, a camera, an `EditorIcon`). Drawn
/// where things were as the step began (a step behind a drag), in the
/// view of the tab whose scene it's in.
#[derive(Ports, Default)]
pub struct Outline {
    #[input]
    pub selected: In<SelectedQuery>,
    #[input]
    pub drawn: In<Drawn>,
    #[input]
    pub children: In<Query<(Children,)>>,
    #[input]
    pub view: In<CameraQuery>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    /// CSG primitives (drawn as their shapes) and objects (their cutters
    /// drawn when they or one of their primitives is selected).
    #[input]
    pub csg_shapes: In<CsgShapes>,
    #[input]
    pub csg_objects: In<CsgObjects>,
    /// Primitives where their objects place them: a selected face's
    /// polygons, from the object's solid built again.
    #[input]
    pub csg_placed: In<Query<(CsgShape, Option<Transform>)>>,
    /// The tabs' views: in geometry edit, a selected CSG object gets no box
    /// (its elements are what's edited), only its cutters.
    #[input]
    pub tabs: In<Query<(super::EditorTab, Option<super::ViewState>)>>,
    #[output]
    pub draw: Out<DebugDraw>,
}

impl Outline {
    /// Face number `face` of `primitive` as the solid of `object` has it
    /// (what's left of it once cut): filled and its edges drawn, on top.
    /// The solid is built again for it (only while a face is selected).
    fn draw_face(&self, io: &Io, object: Entity, primitive: Entity, face: u8, layer: &mut okami_visual::debug::DebugLayer) {
        let (objects, placed) = (io.read(self.csg_objects), io.read(self.csg_placed));
        let (objects, placed) = (objects.view(), placed.view());
        let Some((csg, children, world)) = objects.get(object) else { return };
        let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
        let children = children.map(|c| c.as_slice()).unwrap_or_default();
        let solid = object_solid(csg, children, |e| placed.get(e));
        for polygon in solid.polygons.iter().filter(|p| p.face.primitive == primitive.to_bits() && p.face.face == face) {
            let points: Vec<Vec3> = polygon.vertices.iter().map(|v| world.transform_point3(v.as_vec3())).collect();
            for i in 1..points.len().saturating_sub(1) {
                layer.triangle(points[0], points[i], points[i + 1], FACE_FILL);
            }
            for (i, &a) in points.iter().enumerate() {
                layer.line_width(a, points[(i + 1) % points.len()], OUTLINE_WIDTH, FACE_EDGE);
            }
        }
    }

    /// The boxes of the meshes `root` and everything under it draw, each
    /// as the world matrix of a unit cube (−0.5..0.5) round its mesh.
    fn drawn_boxes(&self, io: &Io, root: Entity) -> Vec<Mat4> {
        let (drawn, children) = (io.read(self.drawn), io.read(self.children));
        let (drawn, children) = (drawn.view(), children.view());
        let mut boxes = Vec::new();
        let mut stack = vec![root];
        while let Some(entity) = stack.pop() {
            // Its mesh's bounds, once loaded.
            let bounds = |mesh: &Mesh| (mesh.vertices > 0).then_some((mesh.min, mesh.max));
            if let Some((world, mesh, skinned)) = drawn.get(entity) {
                let mesh = match (mesh, skinned) {
                    (Some(draw), _) => draw.mesh.get().and_then(bounds),
                    (None, Some(draw)) => draw.mesh.get().and_then(bounds),
                    (None, None) => None,
                };
                if let Some((min, max)) = mesh {
                    // A flat mesh (a floor) still gets a box to see.
                    let size = (max - min).max(Vec3::splat(1e-3));
                    boxes.push(world.matrix() * Mat4::from_translation((min + max) * 0.5) * Mat4::from_scale(size));
                }
            }
            if let Some((kids,)) = children.get(entity) {
                stack.extend(kids.iter());
            }
        }
        boxes
    }
}

#[okami_block::block]
impl Block for Outline {
    fn process(&mut self, io: &Io) {
        let view = io.read(self.view);
        // Each tab's scene and eye.
        let views = io.read(self.tabs);
        let views = views.view();
        let geometry = |tab: Entity| views.get(tab).and_then(|(_, v)| v).is_some_and(|v| v.painting() && v.geometry());
        // (its scene, its eye, geometry edit)
        let tabs: Vec<(Entity, Vec3, bool)> = io
            .read(self.edited)
            .iter()
            .filter_map(|(&tab, edited)| Some((edited.root?, super::tab_view(&view, tab).eye, geometry(tab))))
            .collect();
        let parents = io.read(self.parents);
        let parents = parents.view();
        let selected = io.read(self.selected);
        let (shapes, objects) = (io.read(self.csg_shapes), io.read(self.csg_objects));
        let (shapes, objects) = (shapes.view(), objects.view());
        let mut draw = io.write(self.draw);
        // CSG objects with something of theirs selected: (object, its scene).
        let mut csg = Vec::new();
        for (entity, (selected, world, sprite)) in selected.view().iter() {
            let root = parents.scene_of(entity);
            let Some(&(_, eye, geometry)) = tabs.iter().find(|(r, ..)| *r == root) else { continue };
            let layer = &mut draw.scene(root).on_top;
            let color = if selected.active { SELECTED_ACTIVE } else { SELECTED };
            // A CSG primitive: its shape.
            if let Some((shape, world, parent)) = shapes.get(entity) {
                let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
                for (a, b) in shape_edges(shape, world) {
                    layer.line_width(a, b, OUTLINE_WIDTH, color);
                }
                if let (Some(face), Some(parent)) = (selected.face, parent) {
                    self.draw_face(io, parent.get(), entity, face, layer);
                }
                csg.extend(parent.map(|p| (p.get(), root)));
                continue;
            }
            if objects.get(entity).is_some() {
                csg.push((entity, root));
                if geometry {
                    continue;
                }
            }
            let boxes = self.drawn_boxes(io, entity);
            match boxes[..] {
                [one] => {
                    layer.box_lines_width(one, OUTLINE_WIDTH, color);
                }
                [] => {
                    let at = world.map_or(Vec3::ZERO, |w| w.matrix().w_axis.truncate());
                    // Not one round the eye (the scene's camera, looked
                    // through or from Home): it would cross the whole view.
                    let size = sprite.map_or(MARKER, |icon| icon.size.max_element());
                    if (at - eye).abs().max_element() <= size {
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
        csg.sort();
        csg.dedup();
        for (object, root) in csg {
            let Some((_, Some(children), _)) = objects.get(object) else { continue };
            for child in children.iter() {
                let Some((shape, world, _)) = shapes.get(child) else { continue };
                let color = match shape.op {
                    Operation::Union => continue,
                    Operation::Subtract => SUBTRACT,
                    Operation::Intersect => INTERSECT,
                };
                let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
                for (a, b) in shape_edges(shape, world) {
                    draw.scene(root).on_top.line_width(a, b, CUTTER_WIDTH, color);
                }
            }
        }
    }
}

/// A CSG primitive's edges, placed by `world`: a box's twelve; a wedge's
/// nine (its bottom, its back's sides and top, its slope's sides).
fn shape_edges(shape: &CsgShape, world: Mat4) -> Vec<(Vec3, Vec3)> {
    let (size, wedge) = match shape.shape {
        ShapeKind::Box { size } => (size, false),
        ShapeKind::Wedge { size } => (size, true),
    };
    let h = size * 0.5;
    let p = |x: f32, y: f32, z: f32| world.transform_point3(Vec3::new(x * h.x, y * h.y, z * h.z));
    let mut edges = Vec::new();
    // The bottom.
    for (a, b) in [((-1., -1.), (1., -1.)), ((1., -1.), (1., 1.)), ((1., 1.), (-1., 1.)), ((-1., 1.), (-1., -1.))] {
        edges.push((p(a.0, -1.0, a.1), p(b.0, -1.0, b.1)));
    }
    if wedge {
        for x in [-1.0, 1.0] {
            edges.push((p(x, -1.0, -1.0), p(x, 1.0, -1.0))); // the back's side
            edges.push((p(x, 1.0, -1.0), p(x, -1.0, 1.0))); // the slope's side
        }
        edges.push((p(-1.0, 1.0, -1.0), p(1.0, 1.0, -1.0)));
    } else {
        for (a, b) in [((-1., -1.), (1., -1.)), ((1., -1.), (1., 1.)), ((1., 1.), (-1., 1.)), ((-1., 1.), (-1., -1.))] {
            edges.push((p(a.0, 1.0, a.1), p(b.0, 1.0, b.1)));
        }
        for (x, z) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            edges.push((p(x, -1.0, z), p(x, 1.0, z)));
        }
    }
    edges
}
