//! Constructive solid geometry of boxes and wedges (docs/design/csg.md §3):
//! convex primitives combined by union, intersection and subtraction into a
//! solid whose every polygon remembers the primitive face it came from.
//!
//! - [`CsgPrimitive`]: a [`PrimitiveShape`] (box, wedge) under a transform,
//!   its [`CsgOp`] and an id (its entity, as bits).
//! - [`CsgSolid::build`]: unions first, then intersections, then
//!   subtractions (decision 7), each in the order given; corners snapped
//!   to a grid first, so the same edits make the same solid.
//! - The method is the classic BSP of polygons (Evan Wallace's csg.js): each
//!   operation clips one solid's polygons by the other's tree. Here in f64,
//!   the tree's nodes in a `Vec` walked with explicit stacks (a big level
//!   never overflows a thread's stack), and every split keeps its
//!   polygon's [`FaceId`].
//! - The result is closed: T-junctions (a vertex of one polygon in the
//!   middle of another's edge) are mended, and polygons are triangulated
//!   without zero-area triangles, so a collider gets a watertight mesh.

use std::collections::{BTreeMap, HashMap};

use glam::{DVec3, Mat4, Vec3};

use crate::csg_mesh::{MeshShape, SplitFaces};

/// How far from a plane a point still counts as on it (world units).
pub const PLANE_EPSILON: f64 = 1e-6;

/// How close two vertices are to be one, and a vertex to an edge to be on
/// it (world units).
const WELD: f64 = 1e-6;

/// The face of a primitive a polygon came from: the primitive's id and the
/// face's index in its shape ([`PrimitiveShape::face_names`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId {
    pub primitive: u64,
    pub face: u8,
}

/// A primitive's shape, centred on its origin (a mesh's: wherever its
/// vertices are).
#[derive(Clone, Debug, PartialEq)]
pub enum PrimitiveShape {
    /// `size` across. Faces `top`, `bottom`, `left`, `right` (−x, +x),
    /// `front`, `back` (+z, −z).
    Box { size: Vec3 },
    /// A box with its top front edge dropped to the bottom: a ramp rising
    /// towards −z. Faces `bottom`, `back`, `slope`, `left`, `right`.
    Wedge { size: Vec3 },
    /// A closed polygon mesh, convex or not (csg.md §9): what a box or
    /// wedge becomes when an edit can't keep it one.
    Mesh(MeshShape),
}

const BOX_FACES: [&str; 6] = ["top", "bottom", "left", "right", "front", "back"];
const WEDGE_FACES: [&str; 5] = ["bottom", "back", "slope", "left", "right"];

impl PrimitiveShape {
    /// Its faces' names, by index.
    pub fn face_names(&self) -> Vec<&str> {
        match self {
            Self::Box { .. } => BOX_FACES.to_vec(),
            Self::Wedge { .. } => WEDGE_FACES.to_vec(),
            Self::Mesh(mesh) => mesh.names.iter().map(String::as_str).collect(),
        }
    }

    /// The index of the face named `name`.
    pub fn face(&self, name: &str) -> Option<u8> {
        self.face_names().iter().position(|n| *n == name).map(|i| i as u8)
    }

    /// Its corners in its own space, by index: the vertices its faces,
    /// edges and the editor's element selection name. A box's corner `i`
    /// is at −/+ half its size in x, y, z by bits 0, 1, 2 of `i`; a
    /// wedge's are the bottom front left and right, bottom back left and
    /// right, top back left and right; a mesh's are its vertices.
    pub fn corners(&self) -> Vec<Vec3> {
        if let Self::Mesh(mesh) = self {
            return mesh.vertices.clone();
        }
        self.corners_f64().into_iter().map(|c| c.as_vec3()).collect()
    }

    fn corners_f64(&self) -> Vec<DVec3> {
        let h = self.size().as_dvec3() * 0.5;
        match self {
            Self::Mesh(mesh) => mesh.vertices.iter().map(|v| v.as_dvec3()).collect(),
            Self::Box { .. } => (0..8)
                .map(|i| {
                    let sign = |bit: usize| if i & (1 << bit) == 0 { -1.0 } else { 1.0 };
                    DVec3::new(sign(0) * h.x, sign(1) * h.y, sign(2) * h.z)
                })
                .collect(),
            Self::Wedge { .. } => vec![
                DVec3::new(-h.x, -h.y, h.z),
                DVec3::new(h.x, -h.y, h.z),
                DVec3::new(-h.x, -h.y, -h.z),
                DVec3::new(h.x, -h.y, -h.z),
                DVec3::new(-h.x, h.y, -h.z),
                DVec3::new(h.x, h.y, -h.z),
            ],
        }
    }

    /// Its faces (by index, as [`face_names`](Self::face_names)), each a
    /// cycle of [`corners`](Self::corners) (a box's and a wedge's either
    /// way round; a mesh's anticlockwise from outside).
    pub fn face_loops(&self) -> Vec<Vec<usize>> {
        let fixed: &[&[usize]] = match self {
            Self::Box { .. } => &[&[2, 3, 7, 6], &[0, 1, 5, 4], &[0, 2, 6, 4], &[1, 3, 7, 5], &[4, 5, 7, 6], &[0, 1, 3, 2]],
            Self::Wedge { .. } => &[&[0, 1, 3, 2], &[2, 3, 5, 4], &[0, 1, 5, 4], &[0, 2, 4], &[1, 3, 5]],
            Self::Mesh(mesh) => return mesh.faces.iter().map(|f| f.iter().map(|&i| i as usize).collect()).collect(),
        };
        fixed.iter().map(|f| f.to_vec()).collect()
    }

    /// Its edges, each a pair of corners (the smaller first), once each.
    pub fn edges(&self) -> Vec<[usize; 2]> {
        let mut edges: Vec<[usize; 2]> = Vec::new();
        for face in &self.face_loops() {
            for (i, &a) in face.iter().enumerate() {
                let b = face[(i + 1) % face.len()];
                let edge = [a.min(b), a.max(b)];
                if !edges.contains(&edge) {
                    edges.push(edge);
                }
            }
        }
        edges
    }

    /// Its faces in its own space, each a cycle of corners (either way
    /// round: [`CsgPrimitive::polygons`] orients them).
    fn faces(&self) -> Vec<Vec<DVec3>> {
        let corners = self.corners_f64();
        self.face_loops().iter().map(|face| face.iter().map(|&i| corners[i]).collect()).collect()
    }

    /// Its size: a box's, the box a wedge is cut from, or the box round a
    /// mesh.
    pub fn size(&self) -> Vec3 {
        match self {
            Self::Box { size } | Self::Wedge { size } => *size,
            Self::Mesh(mesh) => {
                let (low, high) = mesh.bounds();
                high - low
            }
        }
    }

    /// As a mesh: a box's or wedge's corners and faces (faces turned
    /// anticlockwise from outside, named as they were); a mesh as it is.
    pub fn to_mesh(&self) -> MeshShape {
        if let Self::Mesh(mesh) = self {
            return mesh.clone();
        }
        let vertices = self.corners();
        let faces = self
            .face_loops()
            .into_iter()
            .enumerate()
            .map(|(index, face)| {
                let mut face: Vec<u32> = face.into_iter().map(|i| i as u32).collect();
                let (_, outward) = self.face_frame(index as u8).unwrap_or_default();
                let p: Vec<Vec3> = face.iter().map(|&i| vertices[i as usize]).collect();
                if (p[1] - p[0]).cross(p[2] - p[0]).dot(outward) < 0.0 {
                    face.reverse();
                }
                face
            })
            .collect();
        let names = self.face_names().into_iter().map(String::from).collect();
        MeshShape { vertices, faces, names }
    }

    /// Face `face`'s centre and outward normal (unit) in its own space.
    pub fn face_frame(&self, face: u8) -> Option<(Vec3, Vec3)> {
        if let Self::Mesh(mesh) = self {
            return mesh.face_frame(usize::from(face));
        }
        let corners = self.corners();
        let loops = self.face_loops();
        let face = loops.get(usize::from(face))?;
        let points: Vec<Vec3> = face.iter().map(|&i| corners[i]).collect();
        let centre = points.iter().sum::<Vec3>() / points.len() as f32;
        let normal = (points[1] - points[0]).cross(points[2] - points[0]).normalize_or_zero();
        // Outwards: away from the middle (the origin for a box; a wedge's
        // middle is behind its slope).
        let middle = corners.iter().sum::<Vec3>() / corners.len() as f32;
        let normal = if normal.dot(centre - middle) < 0.0 { -normal } else { normal };
        (normal != Vec3::ZERO).then_some((centre, normal))
    }

    /// Face `face` pushed `distance` along its outward normal (pulled in if
    /// negative): the shape it makes, how far its middle moves (its own
    /// space), and the faces a mesh's split (each with the face it came
    /// from: [`MeshShape::settled`]). A box's face or a wedge's flat side
    /// moves its corners alone (a wedge's slope tilting with its bottom or
    /// back); a wedge's slope grows the wedge evenly about the edge where
    /// its bottom meets its back (the slope moving parallel to itself); a
    /// mesh's face moves its vertices. None if that would leave a side
    /// shorter than `least`, or a mesh no solid.
    pub fn push(&self, face: u8, distance: f32, least: f32) -> Option<(Self, Vec3, SplitFaces)> {
        if let Self::Mesh(mesh) = self {
            let (_, normal) = mesh.face_frame(usize::from(face))?;
            let loop_ = mesh.faces.get(usize::from(face))?;
            let moved = mesh.moved(loop_.iter().map(|&i| (i as usize, mesh.vertices[i as usize] + normal * distance)));
            let (mesh, made) = moved.settled().ok()?;
            return Some((Self::Mesh(mesh), Vec3::ZERO, made));
        }
        let size = self.size();
        let names = self.face_names();
        let name = *names.get(usize::from(face))?;
        // (axis, outward sign) of a face across an axis.
        let across = match (self, name) {
            (_, "top") => Some((1, 1.0)),
            (_, "bottom") => Some((1, -1.0)),
            (_, "left") => Some((0, -1.0)),
            (_, "right") => Some((0, 1.0)),
            (_, "front") => Some((2, 1.0)),
            (_, "back") => Some((2, -1.0)),
            _ => None,
        };
        let (size, shift) = match across {
            Some((axis, sign)) => {
                let mut grown = size;
                grown[axis] += distance;
                let mut shift = Vec3::ZERO;
                shift[axis] = sign * distance * 0.5;
                (grown, shift)
            }
            None => {
                // The slope: its distance from the bottom back edge is
                // y·z / √(y² + z²); grown by `distance`, every side by as much.
                let (y, z) = (size.y, size.z);
                let from_edge = y * z / (y * y + z * z).sqrt();
                if from_edge.is_nan() || from_edge <= 0.0 {
                    return None;
                }
                let factor = (from_edge + distance) / from_edge;
                let grown = Vec3::new(size.x, y * factor, z * factor);
                (grown, Vec3::new(0.0, (grown.y - y) * 0.5, (grown.z - z) * 0.5))
            }
        };
        if !size.is_finite() || size.min_element() < least {
            return None;
        }
        let shape = match self {
            Self::Box { .. } => Self::Box { size },
            _ => Self::Wedge { size },
        };
        Some((shape, shift, Vec::new()))
    }
}

/// How a primitive combines with the others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CsgOp {
    #[default]
    Union,
    Intersect,
    Subtract,
}

/// A primitive of a solid: its shape, placed by `transform` (into the
/// solid's space), how it combines, and its id (its entity's bits).
#[derive(Clone, Debug, PartialEq)]
pub struct CsgPrimitive {
    pub id: u64,
    pub shape: PrimitiveShape,
    pub transform: Mat4,
    pub op: CsgOp,
}

impl CsgPrimitive {
    /// Its faces as polygons in the solid's space, corners snapped to
    /// `grid` (0: not snapped), each facing out. None if it has no volume
    /// (a zero size, a flattening transform) or isn't finite.
    fn polygons(&self, grid: f64) -> Option<Vec<CsgPolygon>> {
        let size = self.shape.size();
        if !(size.is_finite() && size.min_element() > 0.0 && self.transform.is_finite()) {
            return None;
        }
        let to_solid = self.transform.as_dmat4();
        let snap = |v: DVec3| if grid > 0.0 { (v / grid).round() * grid } else { v };
        if let PrimitiveShape::Mesh(mesh) = &self.shape {
            return self.mesh_polygons(mesh, to_solid, snap);
        }
        let faces: Vec<Vec<DVec3>> =
            self.shape.faces().into_iter().map(|f| f.into_iter().map(|v| snap(to_solid.transform_point3(v))).collect()).collect();
        // Convex under any affine transform: each face points away from
        // the middle (a mirroring transform turns them all inside out).
        let corners: Vec<DVec3> = faces.iter().flatten().copied().collect();
        let middle = corners.iter().sum::<DVec3>() / corners.len() as f64;
        let mut polygons = Vec::new();
        for (index, mut vertices) in faces.into_iter().enumerate() {
            vertices.dedup_by(|a, b| a.distance(*b) < WELD);
            if vertices.len() > 2 && vertices[0].distance(vertices[vertices.len() - 1]) < WELD {
                vertices.pop();
            }
            let Some(mut plane) = Plane::through(&vertices) else { continue };
            let centre = vertices.iter().sum::<DVec3>() / vertices.len() as f64;
            if plane.normal.dot(centre - middle) < 0.0 {
                vertices.reverse();
                plane = plane.flipped();
            }
            polygons.push(CsgPolygon { vertices, plane, face: FaceId { primitive: self.id, face: index as u8 } });
        }
        // Flattened onto fewer than four planes: no volume.
        (polygons.len() >= 4 && solid_volume(&polygons) > PLANE_EPSILON).then_some(polygons)
    }
}

impl CsgPrimitive {
    /// A mesh's faces as polygons: facing as their loops turn (all turned
    /// round under a mirroring transform), a face not flat and convex as
    /// its triangles (the BSP splits convex polygons), each keeping its face.
    fn mesh_polygons(&self, mesh: &MeshShape, to_solid: glam::DMat4, snap: impl Fn(DVec3) -> DVec3) -> Option<Vec<CsgPolygon>> {
        let mirrored = to_solid.determinant() < 0.0;
        let place = |v: Vec3| snap(to_solid.transform_point3(v.as_dvec3()));
        let mut polygons = Vec::new();
        for (index, face) in mesh.faces.iter().enumerate() {
            let points: Vec<DVec3> = face.iter().filter_map(|&i| mesh.vertices.get(i as usize)).map(|&v| place(v)).collect();
            let pieces: Vec<Vec<DVec3>> = if mesh.face_is_convex(index) {
                vec![points]
            } else {
                mesh.face_triangles(index)?.into_iter().map(|t| t.iter().map(|&k| points[k]).collect()).collect()
            };
            for mut vertices in pieces {
                if mirrored {
                    vertices.reverse();
                }
                vertices.dedup_by(|a, b| a.distance(*b) < WELD);
                if vertices.len() > 2 && vertices[0].distance(vertices[vertices.len() - 1]) < WELD {
                    vertices.pop();
                }
                let Some(plane) = Plane::through(&vertices) else { continue };
                polygons.push(CsgPolygon { vertices, plane, face: FaceId { primitive: self.id, face: index as u8 } });
            }
        }
        (polygons.len() >= 4 && solid_volume(&polygons) > PLANE_EPSILON).then_some(polygons)
    }
}

/// A plane: the points `p` with `normal · p = w`, `normal` of length 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub normal: DVec3,
    pub w: f64,
}

impl Plane {
    /// The plane of a polygon's vertices (Newell's method: every vertex
    /// counts), facing the way they turn anticlockwise. None if they
    /// enclose no area.
    fn through(vertices: &[DVec3]) -> Option<Self> {
        if vertices.len() < 3 {
            return None;
        }
        let mut normal = DVec3::ZERO;
        for (i, &a) in vertices.iter().enumerate() {
            let b = vertices[(i + 1) % vertices.len()];
            normal += DVec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
        }
        let length = normal.length();
        // (NaN fails `is_finite`.)
        if !length.is_finite() || length <= WELD * WELD {
            return None;
        }
        let normal = normal / length;
        let centre = vertices.iter().sum::<DVec3>() / vertices.len() as f64;
        Some(Self { normal, w: normal.dot(centre) })
    }

    fn flipped(self) -> Self {
        Self { normal: -self.normal, w: -self.w }
    }

    fn distance(&self, p: DVec3) -> f64 {
        self.normal.dot(p) - self.w
    }
}

/// A convex polygon of a solid, its vertices anticlockwise seen from
/// outside, and the face it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct CsgPolygon {
    pub vertices: Vec<DVec3>,
    pub plane: Plane,
    pub face: FaceId,
}

impl CsgPolygon {
    fn flip(&mut self) {
        self.vertices.reverse();
        self.plane = self.plane.flipped();
    }

    /// Its area.
    pub fn area(&self) -> f64 {
        let mut twice = DVec3::ZERO;
        for i in 1..self.vertices.len().saturating_sub(1) {
            twice += (self.vertices[i] - self.vertices[0]).cross(self.vertices[i + 1] - self.vertices[0]);
        }
        twice.dot(self.plane.normal).abs() * 0.5
    }
}

/// Where a polygon is from a plane.
const COPLANAR: u8 = 0;
const FRONT: u8 = 1;
const BACK: u8 = 2;
const SPANNING: u8 = 3;

/// Which list a split puts a polygon in.
#[derive(Clone, Copy)]
enum To {
    /// The node's own polygons.
    Node,
    Front,
    Back,
}

/// Sorts `polygon` by `plane`: coplanar ones by which way they face
/// (`coplanar_front`, `coplanar_back`), the others to the front or back,
/// those across it split in two (each keeping its face).
fn split(plane: &Plane, polygon: CsgPolygon, coplanar: (To, To), mut put: impl FnMut(To, CsgPolygon)) {
    let types: Vec<u8> = polygon
        .vertices
        .iter()
        .map(|&v| {
            let t = plane.distance(v);
            if t < -PLANE_EPSILON {
                BACK
            } else if t > PLANE_EPSILON {
                FRONT
            } else {
                COPLANAR
            }
        })
        .collect();
    match types.iter().fold(COPLANAR, |all, t| all | t) {
        COPLANAR => put(if plane.normal.dot(polygon.plane.normal) > 0.0 { coplanar.0 } else { coplanar.1 }, polygon),
        FRONT => put(To::Front, polygon),
        BACK => put(To::Back, polygon),
        _ => {
            let n = polygon.vertices.len();
            let (mut front, mut back) = (Vec::with_capacity(n + 1), Vec::with_capacity(n + 1));
            for i in 0..n {
                let j = (i + 1) % n;
                let (ti, tj) = (types[i], types[j]);
                let (vi, vj) = (polygon.vertices[i], polygon.vertices[j]);
                if ti != BACK {
                    front.push(vi);
                }
                if ti != FRONT {
                    back.push(vi);
                }
                if ti | tj == SPANNING {
                    let t = (plane.w - plane.normal.dot(vi)) / plane.normal.dot(vj - vi);
                    let v = vi.lerp(vj, t);
                    front.push(v);
                    back.push(v);
                }
            }
            if front.len() >= 3 {
                put(To::Front, CsgPolygon { vertices: front, plane: polygon.plane, face: polygon.face });
            }
            if back.len() >= 3 {
                put(To::Back, CsgPolygon { vertices: back, plane: polygon.plane, face: polygon.face });
            }
        }
    }
}

/// A node of a [`Bsp`]: its plane (none: an empty tree), the polygons on
/// it, and its children by index.
#[derive(Default)]
struct Node {
    plane: Option<Plane>,
    polygons: Vec<CsgPolygon>,
    front: Option<usize>,
    back: Option<usize>,
}

/// A solid as a BSP tree of its polygons, the root at index 0.
struct Bsp {
    nodes: Vec<Node>,
}

impl Bsp {
    fn new(polygons: Vec<CsgPolygon>) -> Self {
        let mut bsp = Self { nodes: vec![Node::default()] };
        bsp.build(polygons);
        bsp
    }

    /// Inside out: every polygon flipped, and the tree with it.
    fn invert(&mut self) {
        for node in &mut self.nodes {
            node.polygons.iter_mut().for_each(CsgPolygon::flip);
            node.plane = node.plane.map(Plane::flipped);
            std::mem::swap(&mut node.front, &mut node.back);
        }
    }

    /// The parts of `polygons` outside this solid.
    fn clip_polygons(&self, polygons: Vec<CsgPolygon>) -> Vec<CsgPolygon> {
        let mut out = Vec::new();
        let mut stack = vec![(0usize, polygons)];
        while let Some((at, polygons)) = stack.pop() {
            let node = &self.nodes[at];
            let Some(plane) = node.plane else {
                out.extend(polygons);
                continue;
            };
            let (mut front, mut back) = (Vec::new(), Vec::new());
            for polygon in polygons {
                split(&plane, polygon, (To::Front, To::Back), |to, p| match to {
                    To::Back => back.push(p),
                    _ => front.push(p),
                });
            }
            // Behind a leaf's plane is inside: dropped.
            if let Some(b) = node.back {
                stack.push((b, back));
            }
            match node.front {
                Some(f) => stack.push((f, front)),
                None => out.extend(front),
            }
        }
        out
    }

    /// Every polygon of this tree's parts outside `other`.
    fn clip_to(&mut self, other: &Bsp) {
        for i in 0..self.nodes.len() {
            let polygons = std::mem::take(&mut self.nodes[i].polygons);
            self.nodes[i].polygons = other.clip_polygons(polygons);
        }
    }

    fn all_polygons(&self) -> Vec<CsgPolygon> {
        self.nodes.iter().flat_map(|n| n.polygons.iter().cloned()).collect()
    }

    /// Adds `polygons` to the tree.
    fn build(&mut self, polygons: Vec<CsgPolygon>) {
        let mut stack = vec![(0usize, polygons)];
        while let Some((at, polygons)) = stack.pop() {
            if polygons.is_empty() {
                continue;
            }
            let plane = *self.nodes[at].plane.get_or_insert(polygons[0].plane);
            let (mut on, mut front, mut back) = (Vec::new(), Vec::new(), Vec::new());
            for polygon in polygons {
                split(&plane, polygon, (To::Node, To::Node), |to, p| match to {
                    To::Node => on.push(p),
                    To::Front => front.push(p),
                    To::Back => back.push(p),
                });
            }
            self.nodes[at].polygons.extend(on);
            for (list, back_side) in [(front, false), (back, true)] {
                if list.is_empty() {
                    continue;
                }
                let child = if back_side { self.nodes[at].back } else { self.nodes[at].front };
                let child = child.unwrap_or_else(|| {
                    self.nodes.push(Node::default());
                    let made = self.nodes.len() - 1;
                    if back_side {
                        self.nodes[at].back = Some(made);
                    } else {
                        self.nodes[at].front = Some(made);
                    }
                    made
                });
                stack.push((child, list));
            }
        }
    }

    fn union(mut a: Bsp, mut b: Bsp) -> Bsp {
        a.clip_to(&b);
        b.clip_to(&a);
        b.invert();
        b.clip_to(&a);
        b.invert();
        a.build(b.all_polygons());
        a
    }

    fn subtract(mut a: Bsp, mut b: Bsp) -> Bsp {
        a.invert();
        a.clip_to(&b);
        b.clip_to(&a);
        b.invert();
        b.clip_to(&a);
        b.invert();
        a.build(b.all_polygons());
        a.invert();
        a
    }

    fn intersect(mut a: Bsp, mut b: Bsp) -> Bsp {
        a.invert();
        b.clip_to(&a);
        b.invert();
        a.clip_to(&b);
        b.clip_to(&a);
        a.build(b.all_polygons());
        a.invert();
        a
    }
}

/// A triangle of a solid, anticlockwise seen from outside, and the face it
/// came from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CsgTriangle {
    pub corners: [Vec3; 3],
    /// The face's plane's normal (length 1).
    pub normal: Vec3,
    pub face: FaceId,
}

/// The solid primitives make: its polygons, every one with the face it
/// came from, closed (no T-junctions).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CsgSolid {
    pub polygons: Vec<CsgPolygon>,
}

impl CsgSolid {
    /// The solid of `primitives`: unions, then intersections, then
    /// subtractions, each in order; corners snapped to `grid` (0: not
    /// snapped). Primitives with no volume are left out; with no union,
    /// the solid is empty.
    pub fn build(primitives: &[CsgPrimitive], grid: f32) -> Self {
        let grid = if grid.is_finite() { f64::from(grid.max(0.0)) } else { 0.0 };
        let of = |op: CsgOp| primitives.iter().filter(move |p| p.op == op).filter_map(|p| p.polygons(grid));
        let mut solid: Option<Bsp> = None;
        for polygons in of(CsgOp::Union) {
            let b = Bsp::new(polygons);
            solid = Some(match solid {
                Some(a) => Bsp::union(a, b),
                None => b,
            });
        }
        let Some(mut solid) = solid else { return Self::default() };
        for polygons in of(CsgOp::Intersect) {
            solid = Bsp::intersect(solid, Bsp::new(polygons));
        }
        for polygons in of(CsgOp::Subtract) {
            solid = Bsp::subtract(solid, Bsp::new(polygons));
        }
        let mut polygons = solid.all_polygons();
        polygons.retain(|p| p.area() > WELD * WELD);
        Self { polygons: close(polygons) }
    }

    /// Its polygons by the face they came from.
    pub fn faces(&self) -> BTreeMap<FaceId, Vec<&CsgPolygon>> {
        let mut faces: BTreeMap<FaceId, Vec<&CsgPolygon>> = BTreeMap::new();
        for polygon in &self.polygons {
            faces.entry(polygon.face).or_default().push(polygon);
        }
        faces
    }

    /// Its triangles, polygon by polygon (none of zero area).
    pub fn triangles(&self) -> Vec<CsgTriangle> {
        let mut out = Vec::new();
        for polygon in &self.polygons {
            let normal = polygon.plane.normal.as_vec3();
            for [a, b, c] in triangulate(&polygon.vertices, polygon.plane.normal) {
                out.push(CsgTriangle { corners: [a.as_vec3(), b.as_vec3(), c.as_vec3()], normal, face: polygon.face });
            }
        }
        out
    }

    /// Its volume (positive for a solid facing out).
    pub fn volume(&self) -> f64 {
        solid_volume(&self.polygons)
    }

    pub fn is_empty(&self) -> bool {
        self.polygons.is_empty()
    }

    /// The nearest face a ray from `origin` along `direction` (any length)
    /// enters, and how far along it (in `direction`s): faces seen from
    /// behind are passed through, so a ray from inside finds the way out
    /// of nothing.
    pub fn raycast(&self, origin: Vec3, direction: Vec3) -> Option<(FaceId, f32)> {
        let (origin, direction) = (origin.as_dvec3(), direction.as_dvec3());
        let mut best: Option<(FaceId, f64)> = None;
        for polygon in &self.polygons {
            let normal = polygon.plane.normal;
            let facing = normal.dot(direction);
            if facing >= 0.0 {
                continue; // from behind, or along it
            }
            let t = (polygon.plane.w - normal.dot(origin)) / facing;
            if t < 0.0 || best.is_some_and(|(_, b)| t >= b) {
                continue;
            }
            let point = origin + direction * t;
            let n = polygon.vertices.len();
            let inside = (0..n).all(|i| {
                let (a, b) = (polygon.vertices[i], polygon.vertices[(i + 1) % n]);
                (b - a).cross(point - a).dot(normal) >= -PLANE_EPSILON
            });
            if inside {
                best = Some((polygon.face, t));
            }
        }
        best.map(|(face, t)| (face, t as f32))
    }
}

/// The volume polygons facing out enclose (the divergence theorem: a
/// tetrahedron from the origin per triangle of a fan).
fn solid_volume(polygons: &[CsgPolygon]) -> f64 {
    let mut six = 0.0;
    for polygon in polygons {
        let v = &polygon.vertices;
        for i in 1..v.len().saturating_sub(1) {
            six += v[0].dot(v[i].cross(v[i + 1]));
        }
    }
    six / 6.0
}

/// Welds vertices closer than [`WELD`] and puts into every polygon's edges
/// the vertices of others lying on them, so neighbouring polygons share
/// their edges' vertices exactly (no cracks; a closed mesh).
fn close(mut polygons: Vec<CsgPolygon>) -> Vec<CsgPolygon> {
    // One position per weld cell (the first seen), and every vertex moved
    // to its cell's.
    let key = |v: DVec3| ((v.x / WELD).round() as i64, (v.y / WELD).round() as i64, (v.z / WELD).round() as i64);
    let mut welded: HashMap<(i64, i64, i64), DVec3> = HashMap::new();
    let mut unique: Vec<DVec3> = Vec::new();
    for polygon in &mut polygons {
        for v in &mut polygon.vertices {
            *v = *welded.entry(key(*v)).or_insert_with(|| {
                unique.push(*v);
                *v
            });
        }
        polygon.vertices.dedup();
        if polygon.vertices.len() > 1 && polygon.vertices.first() == polygon.vertices.last() {
            polygon.vertices.pop();
        }
    }
    polygons.retain(|p| p.vertices.len() >= 3);
    for polygon in &mut polygons {
        let n = polygon.vertices.len();
        let mut with: Vec<DVec3> = Vec::with_capacity(n);
        for i in 0..n {
            let (a, b) = (polygon.vertices[i], polygon.vertices[(i + 1) % n]);
            with.push(a);
            let (low, high) = (a.min(b) - DVec3::splat(WELD), a.max(b) + DVec3::splat(WELD));
            let along = b - a;
            let length_sq = along.length_squared();
            if length_sq <= WELD * WELD {
                continue;
            }
            let mut on: Vec<(f64, DVec3)> = unique
                .iter()
                .filter(|v| v.cmpge(low).all() && v.cmple(high).all())
                .filter_map(|&v| {
                    let t = (v - a).dot(along) / length_sq;
                    let off = (a + along * t).distance(v);
                    (t > 0.0 && t < 1.0 && off < WELD && v != a && v != b).then_some((t, v))
                })
                .collect();
            on.sort_by(|x, y| x.0.total_cmp(&y.0));
            with.extend(on.into_iter().map(|(_, v)| v));
        }
        polygon.vertices = with;
    }
    polygons
}

/// A convex polygon (possibly with vertices along its edges) as triangles
/// with area: ears clipped, never one of zero area, and never a diagonal
/// with a vertex on it (that vertex's neighbours would meet a T-junction).
/// If no such ear is left, the rest is fanned from its middle.
fn triangulate(vertices: &[DVec3], normal: DVec3) -> Vec<[DVec3; 3]> {
    let mut left: Vec<DVec3> = vertices.to_vec();
    let mut out = Vec::with_capacity(left.len().saturating_sub(2));
    let area = |a: DVec3, b: DVec3, c: DVec3| (b - a).cross(c - b).dot(normal);
    let on_segment = |v: DVec3, a: DVec3, b: DVec3| {
        let along = b - a;
        let t = (v - a).dot(along) / along.length_squared();
        t > 0.0 && t < 1.0 && (a + along * t).distance(v) < WELD
    };
    while left.len() > 3 {
        let n = left.len();
        let ear = (0..n).find(|&i| {
            let (a, b, c) = (left[(i + n - 1) % n], left[i], left[(i + 1) % n]);
            area(a, b, c) > WELD * WELD && !left.iter().any(|&v| v != a && v != c && on_segment(v, a, c))
        });
        let Some(i) = ear else {
            // Fanned from the middle: every vertex used, none of zero area.
            let middle = left.iter().sum::<DVec3>() / n as f64;
            for i in 0..n {
                let (a, b) = (left[i], left[(i + 1) % n]);
                if area(middle, a, b) > WELD * WELD {
                    out.push([middle, a, b]);
                }
            }
            return out;
        };
        out.push([left[(i + n - 1) % n], left[i], left[(i + 1) % n]]);
        left.remove(i);
    }
    if left.len() == 3 && area(left[0], left[1], left[2]) > WELD * WELD {
        out.push([left[0], left[1], left[2]]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn faces_pushed_move_their_corners() {
        // A face pushed out 0.5: its corners move half a unit along its
        // normal, no other corner moves (a wedge's slope tilting when its
        // bottom or back moves, as it shares their edges).
        for shape in [PrimitiveShape::Box { size: Vec3::new(2.0, 1.0, 3.0) }, PrimitiveShape::Wedge { size: Vec3::new(2.0, 1.0, 3.0) }] {
            for (face, name) in shape.face_names().iter().enumerate() {
                if *name == "slope" {
                    continue;
                }
                let (_, normal) = shape.face_frame(face as u8).unwrap();
                let (pushed, shift, _) = shape.push(face as u8, 0.5, 0.01).unwrap();
                let on_face = shape.face_loops()[face].clone();
                for (i, (before, after)) in shape.corners().into_iter().zip(pushed.corners()).enumerate() {
                    let moved = after + shift - before;
                    let expected = if on_face.contains(&i) { normal * 0.5 } else { Vec3::ZERO };
                    assert!(moved.abs_diff_eq(expected, 1e-5), "{name}: corner {i} moved {moved}");
                }
            }
        }
        // A wedge's slope: out half a unit, parallel; the bottom, back and
        // sides stay put.
        let wedge = PrimitiveShape::Wedge { size: Vec3::new(2.0, 1.0, 3.0) };
        let slope = wedge.face("slope").unwrap();
        let (pushed, shift, _) = wedge.push(slope, 0.5, 0.01).unwrap();
        let plane = |s: &PrimitiveShape, f: u8, moved: Vec3| {
            let (c, n) = s.face_frame(f).unwrap();
            (n, n.dot(c + moved))
        };
        let ((n0, d0), (n1, d1)) = (plane(&wedge, slope, Vec3::ZERO), plane(&pushed, slope, shift));
        assert!(n0.abs_diff_eq(n1, 1e-5) && (d1 - d0 - 0.5).abs() < 1e-5, "the slope: half a unit out, parallel");
        for name in ["bottom", "back", "left", "right"] {
            let face = wedge.face(name).unwrap();
            let ((n0, d0), (n1, d1)) = (plane(&wedge, face, Vec3::ZERO), plane(&pushed, face, shift));
            assert!(n0.abs_diff_eq(n1, 1e-5) && (d1 - d0).abs() < 1e-5, "the slope pushed: {name} stays put");
        }
        // Pulled in past nothing: refused.
        let cube = PrimitiveShape::Box { size: Vec3::ONE };
        assert!(cube.push(cube.face("top").unwrap(), -1.0, 0.01).is_none());
        assert!(cube.push(cube.face("top").unwrap(), -0.5, 0.01).is_some());
    }

    #[test]
    fn meshes_build_as_solids() {
        // A box and a wedge as meshes: solids, the same volume built.
        for shape in [PrimitiveShape::Box { size: Vec3::new(2.0, 1.0, 3.0) }, PrimitiveShape::Wedge { size: Vec3::new(2.0, 1.0, 3.0) }] {
            let mesh = shape.to_mesh();
            assert_eq!(mesh.check(), Ok(()), "{shape:?} as a mesh");
            assert_eq!(mesh.names, shape.face_names(), "names kept");
            let built = |s: PrimitiveShape| CsgSolid::build(&[prim(1, s, Vec3::ZERO, CsgOp::Union)], 0.0).volume();
            assert!(close_to(built(PrimitiveShape::Mesh(mesh.clone())), built(shape.clone())), "{shape:?}: the same volume");
            // Mirrored: still facing out.
            let mirrored = CsgPrimitive {
                id: 1,
                shape: PrimitiveShape::Mesh(mesh),
                transform: Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)),
                op: CsgOp::Union,
            };
            assert!(close_to(CsgSolid::build(&[mirrored], 0.0).volume(), built(shape)), "mirrored");
        }
        // An L-shaped prism (not convex): its volume, watertight, every
        // polygon keeping its face.
        let PrimitiveShape::Mesh(mesh) = solid_mesh_l() else { unreachable!() };
        assert_eq!(mesh.check(), Ok(()));
        let solid = CsgSolid::build(&[prim(7, PrimitiveShape::Mesh(mesh), Vec3::ZERO, CsgOp::Union)], 0.0);
        assert!(close_to(solid.volume(), 3.0), "the L's volume: {}", solid.volume());
        assert!(watertight(&solid));
        assert!(solid.polygons.iter().all(|p| p.face.primitive == 7 && p.face.face < 8));
        // Cut by a box: the L less its corner.
        let cut = CsgSolid::build(
            &[
                prim(7, solid_mesh_l(), Vec3::ZERO, CsgOp::Union),
                prim(8, PrimitiveShape::Box { size: Vec3::splat(1.0) }, Vec3::new(0.5, 0.5, 0.5), CsgOp::Subtract),
            ],
            0.0,
        );
        assert!(close_to(cut.volume(), 2.0), "less a unit: {}", cut.volume());
    }

    #[test]
    fn a_meshs_face_pushed_moves_its_vertices() {
        // A box made a mesh, its top pushed up half a unit: its vertices
        // move, nothing else (no shift: a mesh's transform stays).
        let mesh = PrimitiveShape::Mesh(PrimitiveShape::Box { size: Vec3::ONE }.to_mesh());
        let top = mesh.face("top").unwrap();
        let (pushed, shift, made) = mesh.push(top, 0.5, 0.01).unwrap();
        assert_eq!((shift, made.len()), (Vec3::ZERO, 0));
        assert!(pushed.size().abs_diff_eq(Vec3::new(1.0, 1.5, 1.0), 1e-6), "{}", pushed.size());
        // Its corner raised first (the top bent, split): pushing the top
        // moves only its triangle's corners, the solid still a solid.
        let PrimitiveShape::Mesh(cube) = &mesh else { unreachable!() };
        let (bent, made) = cube.moved([(7, Vec3::new(0.8, 1.0, 0.8))]).settled().unwrap();
        assert_eq!(made.len(), 3);
        let bent = PrimitiveShape::Mesh(bent);
        assert!(bent.push(bent.face("top").unwrap(), 0.25, 0.01).is_some());
        // Pulled down through the bottom: no solid.
        assert!(mesh.push(top, -1.5, 0.01).is_none());
    }

    /// The L-shaped prism of [`meshes_build_as_solids`].
    fn solid_mesh_l() -> PrimitiveShape {
        let l = [(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (1.0, 1.0), (1.0, 2.0), (0.0, 2.0)];
        let mut vertices: Vec<Vec3> = l.iter().map(|&(x, y)| Vec3::new(x, y, 0.0)).collect();
        vertices.extend(l.iter().map(|&(x, y)| Vec3::new(x, y, 1.0)));
        let mut faces: Vec<Vec<u32>> = vec![(0..6).rev().collect(), (6..12).collect()];
        for i in 0..6u32 {
            let j = (i + 1) % 6;
            faces.push(vec![i, j, j + 6, i + 6]);
        }
        let names = (0..faces.len()).map(|i| format!("f{i}")).collect();
        PrimitiveShape::Mesh(MeshShape { vertices, faces, names })
    }

    #[test]
    fn corners_edges_and_faces_agree() {
        let size = Vec3::new(2.0, 4.0, 6.0);
        for (shape, corners, edges) in
            [(PrimitiveShape::Box { size }, 8, 12), (PrimitiveShape::Wedge { size }, 6, 9)]
        {
            let points = shape.corners();
            assert_eq!(points.len(), corners);
            assert_eq!(shape.face_loops().len(), shape.face_names().len());
            let all = shape.edges();
            assert_eq!(all.len(), edges, "{shape:?}");
            // A closed solid: every edge on exactly two faces.
            for &[a, b] in &all {
                let on = shape
                    .face_loops()
                    .iter()
                    .filter(|f| (0..f.len()).any(|i| [f[i], f[(i + 1) % f.len()]] == [a, b] || [f[i], f[(i + 1) % f.len()]] == [b, a]))
                    .count();
                assert_eq!(on, 2, "{shape:?} edge {a}-{b}");
            }
            // Every corner within the box of its size.
            assert!(points.iter().all(|p| p.abs().cmple(size * 0.5).all()));
        }
        // A box's corner 7 is the +x +y +z one; its top is its y = +h face.
        let cube = PrimitiveShape::Box { size };
        assert_eq!(cube.corners()[7], size * 0.5);
        let top = cube.face_loops()[usize::from(cube.face("top").unwrap())].clone();
        assert!(top.iter().all(|&i| cube.corners()[i].y == 2.0));
    }

    #[test]
    fn rays_find_the_face_they_enter() {
        let cube = PrimitiveShape::Box { size: Vec3::splat(2.0) };
        let solid = CsgSolid::build(
            &[prim(1, cube.clone(), Vec3::ZERO, CsgOp::Union), prim(2, cube.clone(), Vec3::new(1.0, 1.0, 0.0), CsgOp::Subtract)],
            0.0,
        );
        // Straight down at x = -0.5: the first box's top, 1 down from y = 2.
        let (face, t) = solid.raycast(Vec3::new(-0.5, 2.0, 0.0), Vec3::NEG_Y).unwrap();
        assert_eq!((face, t), (FaceId { primitive: 1, face: cube.face("top").unwrap() }, 1.0));
        // At x = 0.5: down into the bite, onto the cutter's bottom (the hole's floor), at y = 0.
        let (face, t) = solid.raycast(Vec3::new(0.5, 2.0, 0.0), Vec3::new(0.0, -2.0, 0.0)).unwrap();
        assert_eq!((face, t), (FaceId { primitive: 2, face: cube.face("bottom").unwrap() }, 1.0));
        // Missing it, and from inside looking out: nothing.
        assert_eq!(solid.raycast(Vec3::new(5.0, 2.0, 0.0), Vec3::NEG_Y), None);
        assert_eq!(solid.raycast(Vec3::new(-0.5, -0.5, 0.0), Vec3::Y), None);
    }

    fn prim(id: u64, shape: PrimitiveShape, at: Vec3, op: CsgOp) -> CsgPrimitive {
        CsgPrimitive { id, shape, transform: Mat4::from_translation(at), op }
    }

    fn cube(id: u64, size: f32, at: Vec3, op: CsgOp) -> CsgPrimitive {
        prim(id, PrimitiveShape::Box { size: Vec3::splat(size) }, at, op)
    }

    fn close_to(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    /// Every directed edge of the triangles meets its reverse exactly once:
    /// closed, with no cracks or T-junctions.
    fn watertight(solid: &CsgSolid) -> bool {
        let key = |v: Vec3| ((v.x * 1e5).round() as i64, (v.y * 1e5).round() as i64, (v.z * 1e5).round() as i64);
        type Point = (i64, i64, i64);
        let mut edges: HashMap<(Point, Point), i32> = HashMap::new();
        for t in solid.triangles() {
            for i in 0..3 {
                let (a, b) = (key(t.corners[i]), key(t.corners[(i + 1) % 3]));
                *edges.entry((a, b)).or_default() += 1;
            }
        }
        edges.iter().all(|(&(a, b), &n)| n == 1 && edges.get(&(b, a)) == Some(&1))
    }

    #[test]
    fn a_box_is_its_six_faces() {
        let solid = CsgSolid::build(&[prim(7, PrimitiveShape::Box { size: Vec3::new(2.0, 3.0, 4.0) }, Vec3::ZERO, CsgOp::Union)], 0.0);
        assert!(close_to(solid.volume(), 24.0), "{}", solid.volume());
        let faces = solid.faces();
        assert_eq!(faces.len(), 6);
        let top = faces[&FaceId { primitive: 7, face: 0 }][0];
        assert!(top.plane.normal.abs_diff_eq(DVec3::Y, 1e-9) && close_to(top.area(), 8.0));
        assert_eq!(solid.triangles().len(), 12);
        assert!(watertight(&solid));
    }

    #[test]
    fn a_wedge_rises_towards_minus_z() {
        let shape = PrimitiveShape::Wedge { size: Vec3::new(2.0, 1.0, 4.0) };
        let solid = CsgSolid::build(&[prim(1, shape.clone(), Vec3::ZERO, CsgOp::Union)], 0.0);
        assert!(close_to(solid.volume(), 4.0), "half the box: {}", solid.volume());
        let slope = solid.faces()[&FaceId { primitive: 1, face: shape.face("slope").unwrap() }][0];
        let n = slope.plane.normal;
        assert!(n.y > 0.0 && n.z > 0.0 && n.x.abs() < 1e-9, "up and towards +z: {n}");
        assert_eq!(solid.faces().len(), 5);
        assert!(watertight(&solid));
    }

    /// A rectangle with a vertex in the middle of its top edge: every
    /// vertex is a corner of some triangle, none has zero area, and no
    /// triangle's edge runs past the middle vertex.
    #[test]
    fn triangles_use_vertices_along_edges() {
        let v = [
            DVec3::new(-2.0, -0.5, 0.0),
            DVec3::new(2.0, -0.5, 0.0),
            DVec3::new(2.0, 0.5, 0.0),
            DVec3::new(0.0, 0.5, 0.0),
            DVec3::new(-2.0, 0.5, 0.0),
        ];
        let triangles = triangulate(&v, DVec3::Z);
        let area: f64 = triangles.iter().map(|[a, b, c]| (b - a).cross(c - a).z * 0.5).sum();
        assert!(close_to(area, 4.0) && triangles.iter().all(|[a, b, c]| (b - a).cross(c - a).z > 1e-9));
        assert!(triangles.iter().any(|t| t.contains(&v[3])), "the middle one used");
        let past = |a: DVec3, b: DVec3| a.y == 0.5 && b.y == 0.5 && (a.x - b.x).abs() > 3.0;
        assert!(!triangles.iter().any(|t| (0..3).any(|i| past(t[i], t[(i + 1) % 3]))), "{triangles:?}");
    }

    #[test]
    fn faces_by_name() {
        let shape = PrimitiveShape::Box { size: Vec3::ONE };
        assert_eq!((shape.face("top"), shape.face("back"), shape.face("slope")), (Some(0), Some(5), None));
    }

    #[test]
    fn union_subtract_and_intersect_make_the_right_volumes() {
        let a = cube(1, 2.0, Vec3::ZERO, CsgOp::Union);
        let b = cube(2, 2.0, Vec3::new(1.0, 0.0, 0.0), CsgOp::Union);
        let union = CsgSolid::build(&[a.clone(), b.clone()], 0.0);
        assert!(close_to(union.volume(), 12.0), "8 + 8 − 4: {}", union.volume());
        assert!(watertight(&union));
        let subtract = CsgSolid::build(&[a.clone(), CsgPrimitive { op: CsgOp::Subtract, ..b.clone() }], 0.0);
        assert!(close_to(subtract.volume(), 4.0), "{}", subtract.volume());
        assert!(watertight(&subtract));
        let intersect = CsgSolid::build(&[a, CsgPrimitive { op: CsgOp::Intersect, ..b }], 0.0);
        assert!(close_to(intersect.volume(), 4.0), "{}", intersect.volume());
        assert!(watertight(&intersect));
    }

    /// A hole cut through a box is finished by the cutter's faces, facing
    /// into the hole.
    #[test]
    fn a_holes_faces_are_the_cutters() {
        let wall = prim(1, PrimitiveShape::Box { size: Vec3::new(4.0, 4.0, 1.0) }, Vec3::ZERO, CsgOp::Union);
        let door = prim(2, PrimitiveShape::Box { size: Vec3::new(1.0, 2.0, 3.0) }, Vec3::ZERO, CsgOp::Subtract);
        let solid = CsgSolid::build(&[wall, door], 0.0);
        assert!(close_to(solid.volume(), 16.0 - 2.0), "{}", solid.volume());
        assert!(watertight(&solid));
        let faces = solid.faces();
        // The door's left side (−x) finishes the hole's side at x = −0.5,
        // facing +x: into the hole.
        let side = &faces[&FaceId { primitive: 2, face: 2 }];
        assert!(side.iter().all(|p| p.plane.normal.abs_diff_eq(DVec3::X, 1e-9)));
        assert!(close_to(side.iter().map(|p| p.area()).sum(), 2.0), "the wall's thickness × the door's height");
        // The door's front and back (z) are outside the wall: none of theirs.
        assert!(!faces.contains_key(&FaceId { primitive: 2, face: 4 }) && !faces.contains_key(&FaceId { primitive: 2, face: 5 }));
        // The wall's front is all there but the hole.
        let front: f64 = faces[&FaceId { primitive: 1, face: 4 }].iter().map(|p| p.area()).sum();
        assert!(close_to(front, 16.0 - 2.0), "{front}");
    }

    #[test]
    fn subtractions_come_after_unions_whatever_the_order() {
        let a = cube(1, 2.0, Vec3::ZERO, CsgOp::Union);
        let cut = cube(2, 1.0, Vec3::new(1.0, 0.0, 0.0), CsgOp::Subtract);
        let b = cube(3, 2.0, Vec3::new(1.5, 0.0, 0.0), CsgOp::Union);
        let in_order = CsgSolid::build(&[a.clone(), b.clone(), cut.clone()], 0.0);
        let cut_first = CsgSolid::build(&[cut, a, b], 0.0);
        assert!(close_to(in_order.volume(), cut_first.volume()));
        assert!(close_to(in_order.volume(), 14.0 - 1.0), "{}", in_order.volume());
    }

    /// Two boxes stacked off-centre: the lower's top is split around the
    /// upper's foot, whose edges meet the lower's in the middle of theirs.
    #[test]
    fn t_junctions_are_mended() {
        let low = prim(1, PrimitiveShape::Box { size: Vec3::new(4.0, 1.0, 4.0) }, Vec3::ZERO, CsgOp::Union);
        let high = prim(2, PrimitiveShape::Box { size: Vec3::new(2.0, 1.0, 2.0) }, Vec3::new(1.0, 1.0, 1.0), CsgOp::Union);
        let solid = CsgSolid::build(&[low.clone(), high.clone()], 0.0);
        assert!(close_to(solid.volume(), 16.0 + 4.0), "{}", solid.volume());
        assert!(watertight(&solid), "closed");
        let ramp = prim(3, PrimitiveShape::Wedge { size: Vec3::new(2.0, 1.0, 2.0) }, Vec3::new(-1.0, 1.0, 1.0), CsgOp::Union);
        let solid = CsgSolid::build(&[low, high, ramp], 0.0);
        assert!(close_to(solid.volume(), 16.0 + 4.0 + 2.0), "{}", solid.volume());
        assert!(watertight(&solid));
    }

    #[test]
    fn turned_mirrored_and_snapped() {
        let turned = CsgPrimitive {
            id: 1,
            shape: PrimitiveShape::Box { size: Vec3::splat(2.0) },
            transform: Mat4::from_rotation_translation(Quat::from_rotation_y(0.7), Vec3::ZERO),
            op: CsgOp::Union,
        };
        assert!(close_to(CsgSolid::build(std::slice::from_ref(&turned), 0.0).volume(), 8.0));
        let mirrored = CsgPrimitive { transform: Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)), ..turned };
        let solid = CsgSolid::build(&[mirrored], 0.0);
        assert!(close_to(solid.volume(), 8.0), "faces turned back out: {}", solid.volume());
        assert!(watertight(&solid));
        // Snapped: a box a hair off the grid comes out on it.
        let off = cube(1, 2.0, Vec3::new(0.0001, 0.0, 0.0), CsgOp::Union);
        let snapped = CsgSolid::build(&[off], 1.0 / 64.0);
        assert!(snapped.polygons.iter().flat_map(|p| &p.vertices).all(|v| (v.x.abs() - 1.0).abs() < 1e-12));
    }

    #[test]
    fn nothing_to_build() {
        assert!(CsgSolid::build(&[], 0.0).is_empty());
        assert!(CsgSolid::build(&[cube(1, 1.0, Vec3::ZERO, CsgOp::Subtract)], 0.0).is_empty(), "no union");
        assert!(CsgSolid::build(&[cube(1, 0.0, Vec3::ZERO, CsgOp::Union)], 0.0).is_empty(), "no volume");
        let flat = CsgPrimitive { transform: Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0)), ..cube(1, 1.0, Vec3::ZERO, CsgOp::Union) };
        assert!(CsgSolid::build(&[flat], 0.0).is_empty(), "flattened");
        let nan = cube(1, f32::NAN, Vec3::ZERO, CsgOp::Union);
        assert!(CsgSolid::build(&[nan], 0.0).is_empty());
        // Cut away entirely.
        let all = CsgSolid::build(&[cube(1, 1.0, Vec3::ZERO, CsgOp::Union), cube(2, 2.0, Vec3::ZERO, CsgOp::Subtract)], 0.0);
        assert!(all.is_empty() && close_to(all.volume(), 0.0));
    }

    #[test]
    fn the_same_primitives_make_the_same_solid() {
        let prims = [
            cube(1, 4.0, Vec3::ZERO, CsgOp::Union),
            prim(2, PrimitiveShape::Wedge { size: Vec3::new(2.0, 2.0, 3.0) }, Vec3::new(2.5, 0.0, 0.0), CsgOp::Union),
            cube(3, 1.0, Vec3::new(0.0, 1.5, 0.0), CsgOp::Subtract),
        ];
        assert_eq!(CsgSolid::build(&prims, 1.0 / 64.0), CsgSolid::build(&prims, 1.0 / 64.0));
    }

    /// Many boxes in a row, each overlapping the last: the trees stay
    /// walkable (no recursion) and the result closed.
    #[test]
    fn a_long_row_of_boxes() {
        let prims: Vec<CsgPrimitive> = (0..60).map(|i| cube(i, 1.0, Vec3::new(i as f32 * 0.75, (i % 3) as f32 * 0.25, 0.0), CsgOp::Union)).collect();
        let solid = CsgSolid::build(&prims, 1.0 / 64.0);
        assert!(solid.volume() > 40.0 && watertight(&solid));
    }
}
