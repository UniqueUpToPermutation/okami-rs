//! Constructive solid geometry of boxes and wedges (docs/design/csg.md §3):
//! convex primitives combined by union, intersection and subtraction into a
//! solid whose every polygon remembers the primitive face it came from.
//!
//! - [`CsgPrimitive`]: a [`PrimitiveShape`] (box, wedge) under a transform,
//!   its [`CsgOp`] and an id (its entity, as bits).
//! - [`CsgSolid::build`]: unions first, then intersections, then
//!   subtractions (decision 7), each in the order given; corners snapped
//!   to a grid first, so the same edits make the same solid. That bends a
//!   turned box's faces: each is then two triangles, both that face's.
//! - The method: each primitive is a BSP tree of its own faces, and each
//!   face is cut by the others' trees into pieces, kept where there's solid
//!   on one side of them alone (`boundary`). In f64, the trees' nodes in a
//!   `Vec` walked with explicit stacks (a big mesh never overflows a
//!   thread's stack), every piece keeping its polygon's [`FaceId`].
//! - That leaves a face in many pieces, cut along the planes of
//!   everything near it; once built, each face's pieces are merged back
//!   into one polygon per region, holes and all (`csg_faces`), so a face
//!   is its own outline, triangulated once.
//! - The result is closed: every side of a polygon has another running
//!   back along it (no T-junctions), and polygons are triangulated without
//!   zero-area triangles, so a collider gets a watertight mesh. (Not if a
//!   primitive isn't a solid itself: one a step or two of the grid across
//!   may be folded flat by snapping.)

use std::collections::{BTreeMap, HashMap};

use glam::{DVec3, Mat4, Vec3};

use crate::csg_faces;
use crate::csg_mesh::{MeshShape, SplitFaces};
use crate::{MeshData, MeshDataProblem, MeshRef};

/// How far from a plane a point still counts as on it (world units), when
/// corners aren't snapped to a grid: transforms are f32s, so faces meant to
/// coincide are this much apart.
pub const PLANE_EPSILON: f64 = 1e-6;
/// The same when they are snapped: faces that coincide do so to an f64's
/// rounding, and ones a hair apart or a hair from parallel (a thousandth of
/// a grid step, over a big face) are told apart, not taken for one here and
/// for two there.
const SNAPPED_EPSILON: f64 = 1e-9;

/// The epsilon for corners snapped to `grid` (0: not snapped).
fn epsilon_for(grid: f64) -> f64 {
    if grid > 0.0 { SNAPPED_EPSILON } else { PLANE_EPSILON }
}

/// How close two vertices are to be one, and a vertex to an edge to be on
/// it (world units).
pub(crate) const WELD: f64 = 1e-6;
/// How far apart two boxes must be for what's in one to be wholly outside
/// the other's solid (a polygon touching a solid goes through its tree).
const BOX_MARGIN: f64 = 1e-4;

/// The face of a primitive a polygon came from: the primitive's id and the
/// face's index in its shape ([`PrimitiveShape::face_names`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId {
    pub primitive: u64,
    pub face: u32,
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
    pub fn face(&self, name: &str) -> Option<u32> {
        self.face_names().iter().position(|n| *n == name).map(|i| i as u32)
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
                let (_, outward) = self.face_frame(index as u32).unwrap_or_default();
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
    pub fn face_frame(&self, face: u32) -> Option<(Vec3, Vec3)> {
        if let Self::Mesh(mesh) = self {
            return mesh.face_frame(face as usize);
        }
        let corners = self.corners();
        let loops = self.face_loops();
        let face = loops.get(face as usize)?;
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
    pub fn push(&self, face: u32, distance: f32, least: f32) -> Option<(Self, Vec3, SplitFaces)> {
        if let Self::Mesh(mesh) = self {
            let (_, normal) = mesh.face_frame(face as usize)?;
            let loop_ = mesh.faces.get(face as usize)?;
            let moved = mesh.moved(loop_.iter().map(|&i| (i as usize, mesh.vertices[i as usize] + normal * distance)));
            let (mesh, made) = moved.settled().ok()?;
            return Some((Self::Mesh(mesh), Vec3::ZERO, made));
        }
        let size = self.size();
        let names = self.face_names();
        let name = *names.get(face as usize)?;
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
    /// (a zero size, a flattening transform) or isn't finite. With them, how
    /// near their planes a point is on them.
    ///
    /// Not snapped if that would bend a face, as it does a tilted box's: the
    /// grid is for what's lined up with it, to meet exactly.
    fn polygons(&self, grid: f64) -> Option<(Vec<CsgPolygon>, f64)> {
        let snapped = |grid: f64| Some((self.polygons_at(grid)?, epsilon_for(grid)));
        if grid > 0.0 && !self.stays_flat(grid) { snapped(0.0) } else { snapped(grid) }
    }

    /// Whether every face is still flat, its corners snapped to `grid`.
    fn stays_flat(&self, grid: f64) -> bool {
        let to_solid = self.transform.as_dmat4();
        let snap = |v: DVec3| (to_solid.transform_point3(v) / grid).round() * grid;
        let flat = |corners: Vec<DVec3>| Plane::through(&corners).is_none() || is_flat(&corners, SNAPPED_EPSILON);
        match &self.shape {
            PrimitiveShape::Mesh(mesh) => mesh.faces.iter().all(|face| {
                flat(face.iter().filter_map(|&i| mesh.vertices.get(i as usize)).map(|v| snap(v.as_dvec3())).collect())
            }),
            shape => shape.faces().into_iter().all(|face| flat(face.into_iter().map(snap).collect())),
        }
    }

    /// [`polygons`](Self::polygons), snapped whatever comes of it.
    fn polygons_at(&self, grid: f64) -> Option<Vec<CsgPolygon>> {
        let size = self.shape.size();
        if !(size.is_finite() && size.min_element() > 0.0 && self.transform.is_finite()) {
            return None;
        }
        let to_solid = self.transform.as_dmat4();
        let snap = |v: DVec3| if grid > 0.0 { (v / grid).round() * grid } else { v };
        if let PrimitiveShape::Mesh(mesh) = &self.shape {
            return self.mesh_polygons(mesh, to_solid, snap, epsilon_for(grid));
        }
        let faces = self.shape.faces();
        // Convex under any affine transform: each face points away from
        // the middle (a mirroring transform turns them all inside out).
        // Asked before snapping, which may turn a sliver of a face over: all
        // its corners turned the same way round is what keeps the solid closed.
        let middle = to_solid.transform_point3(faces.iter().flatten().sum::<DVec3>() / faces.iter().map(Vec::len).sum::<usize>() as f64);
        let mut polygons = Vec::new();
        for (index, mut vertices) in faces.into_iter().enumerate() {
            vertices.iter_mut().for_each(|v| *v = to_solid.transform_point3(*v));
            let Some(plane) = Plane::through(&vertices) else { continue };
            if plane.distance(middle) > 0.0 {
                vertices.reverse();
            }
            vertices.iter_mut().for_each(|v| *v = snap(*v));
            let face = FaceId { primitive: self.id, face: index as u32 };
            if is_flat(&vertices, epsilon_for(grid)) {
                polygons.extend(CsgPolygon::face(vertices, face));
            } else {
                // A box's or wedge's: three or four corners, so this is four.
                let [a, b, c, d] = vertices[..] else { continue };
                polygons.extend(split_quad([a, b, c, d]).into_iter().filter_map(|t| CsgPolygon::face(t.to_vec(), face)));
            }
        }
        // Flattened onto fewer than four planes: no volume.
        (polygons.len() >= 4 && solid_volume(&polygons) > PLANE_EPSILON).then_some(polygons)
    }
}

/// Whether a face's corners are all within `epsilon` of its plane, as the
/// BSP asks. Snapping a turned face's corners to a grid bends it. (No plane,
/// as the halves of a face folded over cancel out: not flat.)
fn is_flat(vertices: &[DVec3], epsilon: f64) -> bool {
    Plane::through(vertices).is_some_and(|plane| vertices.iter().all(|&v| plane.distance(v).abs() <= epsilon))
}

/// A bent quad's two triangles (anticlockwise from outside, as it is),
/// folded along the diagonal that bulges out: a box's faces so split leave
/// it convex, where a dent could reach through a thin one's other side.
fn split_quad([a, b, c, d]: [DVec3; 4]) -> [[DVec3; 3]; 2] {
    if (b - a).cross(c - a).dot(d - a) <= 0.0 { [[a, b, c], [a, c, d]] } else { [[a, b, d], [b, c, d]] }
}

impl CsgPrimitive {
    /// A mesh's faces as polygons: facing as their loops turn (all turned
    /// round under a mirroring transform), a face not convex, or not flat
    /// once snapped, as its triangles (the BSP splits flat, convex
    /// polygons), each keeping its face.
    fn mesh_polygons(
        &self,
        mesh: &MeshShape,
        to_solid: glam::DMat4,
        snap: impl Fn(DVec3) -> DVec3,
        epsilon: f64,
    ) -> Option<Vec<CsgPolygon>> {
        let mirrored = to_solid.determinant() < 0.0;
        let place = |v: Vec3| snap(to_solid.transform_point3(v.as_dvec3()));
        let mut polygons = Vec::new();
        for (index, face) in mesh.faces.iter().enumerate() {
            let points: Vec<DVec3> = face.iter().filter_map(|&i| mesh.vertices.get(i as usize)).map(|&v| place(v)).collect();
            let pieces: Vec<Vec<DVec3>> = if mesh.face_is_convex(index) && is_flat(&points, epsilon) {
                vec![points]
            } else {
                mesh.face_triangles(index)?.into_iter().map(|t| t.iter().map(|&k| points[k]).collect()).collect()
            };
            for mut vertices in pieces {
                if mirrored {
                    vertices.reverse();
                }
                polygons.extend(CsgPolygon::face(vertices, FaceId { primitive: self.id, face: index as u32 }));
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

/// A polygon of a solid and the face it came from. While the BSP works,
/// convex and without holes; in a built [`CsgSolid`], one region of a face
/// (its pieces merged, `csg_faces`): its outline anticlockwise seen from
/// outside, convex or not, and its holes clockwise. Either ring may have
/// vertices along a straight edge (where a neighbour has a corner).
#[derive(Clone, Debug, PartialEq)]
pub struct CsgPolygon {
    pub vertices: Vec<DVec3>,
    /// Holes in it (where something stands on it, or was cut through it).
    pub holes: Vec<Vec<DVec3>>,
    pub plane: Plane,
    pub face: FaceId,
}

impl CsgPolygon {
    /// A primitive's face, corners in one place made one. None if it has
    /// no area.
    fn face(mut vertices: Vec<DVec3>, face: FaceId) -> Option<Self> {
        vertices.dedup_by(|a, b| a.distance(*b) < WELD);
        if vertices.len() > 2 && vertices[0].distance(vertices[vertices.len() - 1]) < WELD {
            vertices.pop();
        }
        let plane = Plane::through(&vertices)?;
        Some(Self { vertices, holes: Vec::new(), plane, face })
    }

    fn flip(&mut self) {
        self.vertices.reverse();
        self.holes.iter_mut().for_each(|h| h.reverse());
        self.plane = self.plane.flipped();
    }

    /// Its outline, then its holes.
    pub fn rings(&self) -> impl Iterator<Item = &Vec<DVec3>> {
        std::iter::once(&self.vertices).chain(&self.holes)
    }

    /// Its area (the holes' taken away).
    pub fn area(&self) -> f64 {
        (self.rings().map(|r| csg_faces::loop_area(r, self.plane.normal)).sum::<f64>() * 0.5).abs()
    }

    /// Whether `point` (on its plane) is inside it, and not in a hole.
    pub fn contains(&self, point: DVec3) -> bool {
        self.rings().filter(|r| csg_faces::ring_contains(r, self.plane.normal, point)).count() % 2 == 1
    }

    /// Its triangles, anticlockwise seen from outside, none of zero area,
    /// every vertex of its rings used (so neighbours meet without cracks).
    pub fn triangles(&self) -> Vec<[DVec3; 3]> {
        csg_faces::face_triangles(self)
    }
}

/// Where a polygon is from a plane.
const COPLANAR: u8 = 0;
const FRONT: u8 = 1;
const BACK: u8 = 2;
const SPANNING: u8 = 3;

/// Where a split puts a polygon.
#[derive(Clone, Copy)]
enum To {
    /// On the plane.
    On,
    Front,
    Back,
}

/// Sorts `polygon` by `plane`: on it, in front or behind, one across it
/// split in two (each keeping its face). Within `epsilon` is on it.
fn split(plane: &Plane, polygon: CsgPolygon, epsilon: f64, mut put: impl FnMut(To, CsgPolygon)) {
    let types: Vec<u8> = polygon
        .vertices
        .iter()
        .map(|&v| {
            let t = plane.distance(v);
            if t < -epsilon {
                BACK
            } else if t > epsilon {
                FRONT
            } else {
                COPLANAR
            }
        })
        .collect();
    match types.iter().fold(COPLANAR, |all, t| all | t) {
        COPLANAR => put(To::On, polygon),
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
                    // On the plane to the last bit: a wall at x = 0 has its corners there.
                    let v = v - plane.normal * plane.distance(v);
                    front.push(v);
                    back.push(v);
                }
            }
            if front.len() >= 3 {
                put(To::Front, CsgPolygon { vertices: front, holes: Vec::new(), plane: polygon.plane, face: polygon.face });
            }
            if back.len() >= 3 {
                put(To::Back, CsgPolygon { vertices: back, holes: Vec::new(), plane: polygon.plane, face: polygon.face });
            }
        }
    }
}

/// A node of a [`Bsp`]: its plane, and its children by index (none in
/// front: outside the solid there; none behind: inside).
struct Node {
    plane: Plane,
    front: Option<usize>,
    back: Option<usize>,
}

/// An axis-aligned box, lowest and highest corner (empty: low above high).
type Bounds = (DVec3, DVec3);

const EMPTY: Bounds = (DVec3::INFINITY, DVec3::NEG_INFINITY);

/// The box round `points`.
fn bounds_of<'a>(points: impl IntoIterator<Item = &'a DVec3>) -> Bounds {
    points.into_iter().fold(EMPTY, |(low, high), &p| (low.min(p), high.max(p)))
}

/// Whether `a` and `b` overlap, or come within [`BOX_MARGIN`].
fn near(a: Bounds, b: Bounds) -> bool {
    (a.0 - BOX_MARGIN).cmple(b.1).all() && (b.0 - BOX_MARGIN).cmple(a.1).all()
}

/// One primitive as a BSP tree of its faces' planes, telling inside from
/// outside (the root at index 0), and the box round it.
///
/// Only primitives have one, never what some of them made together
/// ([`boundary`]): a tree is right for exactly the closed polygons it was
/// built from. (csg.js adds each operation's polygons to the tree of the
/// solid so far. Where one solid wholly holds a leaf of the other's tree, it
/// has no polygons there to say so, the leaf says what it did before, and
/// the next operation leaves the solid open.)
struct Bsp {
    nodes: Vec<Node>,
    bounds: Bounds,
    /// How far from a plane is on it.
    epsilon: f64,
}

/// A piece of a polygon, and whether what's just in front of it and just
/// behind it is inside a primitive (different: it's on the primitive's
/// surface).
struct Sided {
    polygon: CsgPolygon,
    front: bool,
    back: bool,
}

impl Bsp {
    /// The tree of `polygons`: each node the plane of the first polygon
    /// there, the rest cut by it and passed on. That first one always stays
    /// at its node, whatever the split would say of it, so every node has
    /// one fewer to pass on and this ends for any polygons (one bent off
    /// its own plane would otherwise be cut by it, and its pieces by the
    /// same plane, for ever).
    fn new(polygons: &[CsgPolygon], epsilon: f64) -> Self {
        let bounds = bounds_of(polygons.iter().flat_map(|p| &p.vertices));
        let mut nodes: Vec<Node> = Vec::new();
        // What's to go in a node of its own, and the node it's a child of
        // (behind it: true).
        let mut stack = vec![(None::<(usize, bool)>, polygons.to_vec())];
        while let Some((parent, polygons)) = stack.pop() {
            let mut polygons = polygons.into_iter();
            let Some(first) = polygons.next() else { continue };
            let at = nodes.len();
            nodes.push(Node { plane: first.plane, front: None, back: None });
            match parent {
                Some((parent, false)) => nodes[parent].front = Some(at),
                Some((parent, true)) => nodes[parent].back = Some(at),
                None => {}
            }
            let (mut front, mut back) = (Vec::new(), Vec::new());
            for polygon in polygons {
                split(&first.plane, polygon, epsilon, |to, p| match to {
                    To::On => {}
                    To::Front => front.push(p),
                    To::Back => back.push(p),
                });
            }
            stack.push((Some((at, false)), front));
            stack.push((Some((at, true)), back));
        }
        Self { nodes, bounds, epsilon }
    }

    /// `polygon` in pieces, each with whether what's just in front of it
    /// (`front`), or just behind it, is inside, and whether it lies on one
    /// of the tree's planes (if not, both sides are the same).
    fn side(&self, polygon: CsgPolygon, front: bool) -> Vec<(CsgPolygon, bool, bool)> {
        let mut out = Vec::new();
        let whole = polygon.clone();
        let mut stack = vec![(0usize, polygon, false)];
        while let Some((at, polygon, on)) = stack.pop() {
            let node = &self.nodes[at];
            split(&node.plane, polygon, self.epsilon, |to, p| {
                let (behind, on) = match to {
                    To::Front => (false, on),
                    To::Back => (true, on),
                    // Its front is the plane's if they face the same way.
                    To::On => ((node.plane.normal.dot(p.plane.normal) > 0.0) != front, true),
                };
                match if behind { node.back } else { node.front } {
                    Some(child) => stack.push((child, p, on)),
                    None => out.push((p, behind, on)),
                }
            });
        }
        // Cut for nothing: whole again.
        match out[..] {
            [(_, inside, on), ..] if out.iter().all(|o| (o.1, o.2) == (inside, on)) => vec![(whole, inside, on)],
            _ => out,
        }
    }

    /// `polygon` in pieces, each wholly inside, outside or on the surface.
    ///
    /// One clear of the box is outside without going through the tree, so
    /// a primitive's planes split only polygons near it, not every polygon
    /// of a big solid one of its planes happens to cross (csg.md §3).
    fn sides(&self, polygon: CsgPolygon) -> Vec<Sided> {
        if self.nodes.is_empty() || !near(bounds_of(&polygon.vertices), self.bounds) {
            return vec![Sided { polygon, front: false, back: false }];
        }
        let mut out = Vec::new();
        for (polygon, front, on) in self.side(polygon, true) {
            if on {
                out.extend(self.side(polygon, false).into_iter().map(|(polygon, back, _)| Sided { polygon, front, back }));
            } else {
                out.push(Sided { polygon, front, back: front });
            }
        }
        out
    }
}

/// Whether a place is in the solid, primitive by primitive.
#[derive(Clone, Copy, Default)]
struct Place {
    /// In a union.
    filled: bool,
    /// In a subtraction, or outside an intersection.
    cut: bool,
}

impl Place {
    /// With whether it's `inside` one more primitive.
    fn and(self, op: CsgOp, inside: bool) -> Self {
        Self {
            filled: self.filled || op == CsgOp::Union && inside,
            cut: self.cut || op == CsgOp::Subtract && inside || op == CsgOp::Intersect && !inside,
        }
    }

    fn solid(self) -> bool {
        self.filled && !self.cut
    }
}

/// The surface of what `primitives` make: in any union, every
/// intersection and no subtraction.
///
/// Each face is cut by the other primitives into pieces wholly inside,
/// outside or on the surface of each. A piece is surface where there's solid
/// on one side of it alone. Where several primitives have a face there, it's
/// that of the last to make it surface, unions going before intersections
/// before subtractions, each in order: a face another box covers, uncovered
/// by a cutter ending right there, is the cutter's.
///
/// Every piece is judged by the primitives as they are, never by what
/// some made so far: that is only right to a rounding, and one sliver on
/// the wrong side of a plane there could turn a whole region of a tree
/// inside out.
fn boundary(mut primitives: Vec<(CsgOp, Vec<CsgPolygon>)>, epsilon: f64) -> Vec<CsgPolygon> {
    primitives.sort_by_key(|(op, _)| match op {
        CsgOp::Union => 0,
        CsgOp::Intersect => 1,
        CsgOp::Subtract => 2,
    });
    let trees: Vec<(CsgOp, Bsp)> = primitives.iter().map(|(op, polygons)| (*op, Bsp::new(polygons, epsilon))).collect();
    let mut out = Vec::new();
    for (own, (op, polygons)) in primitives.into_iter().enumerate() {
        // A subtraction's face has the solid in front of it.
        let turned = op == CsgOp::Subtract;
        let is_surface = |front: Place, back: Place| front.solid() == turned && back.solid() != turned;
        for polygon in polygons {
            // Pieces, with what's in front and behind as far as the
            // primitives gone through make it.
            let mut pieces = vec![(polygon, Place::default(), Place::default())];
            for (at, (op, tree)) in trees.iter().enumerate() {
                if at == own {
                    // Surface already: an earlier one's.
                    pieces.retain(|&(_, front, back)| !is_surface(front, back));
                    pieces.iter_mut().for_each(|(_, front, back)| (*front, *back) = (front.and(*op, false), back.and(*op, true)));
                } else {
                    pieces = pieces
                        .into_iter()
                        .flat_map(|(polygon, front, back)| {
                            let sides = tree.sides(polygon).into_iter();
                            sides.map(move |piece| (piece.polygon, front.and(*op, piece.front), back.and(*op, piece.back)))
                        })
                        .collect();
                }
                // From its own on, surface, or never again its own.
                pieces.retain(|&(_, front, back)| if at < own { !(front.cut && back.cut) } else { is_surface(front, back) });
            }
            out.extend(pieces.into_iter().map(|(mut polygon, ..)| {
                if turned {
                    polygon.flip();
                }
                polygon
            }));
        }
    }
    out
}

/// The solids of a CSG object's islands, kept between builds
/// ([`CsgSolid::build_cached`]): each island's primitives, the grid (its
/// bits) and its polygons.
#[derive(Clone, Debug, Default)]
pub struct CsgCache {
    islands: Vec<(Vec<CsgPrimitive>, u64, Vec<CsgPolygon>)>,
    built: usize,
}

impl CsgCache {
    /// How many islands the last build made (the rest came from the cache).
    pub fn built(&self) -> usize {
        self.built
    }

    /// How many islands the last build had.
    pub fn islands(&self) -> usize {
        self.islands.len()
    }
}

/// `made`'s primitives in islands (indices, in order; islands by their
/// first): primitives whose boxes touch are in one; all in one if any
/// intersects.
fn islands(made: &[(&CsgPrimitive, Vec<CsgPolygon>, Bounds, f64)]) -> Vec<Vec<usize>> {
    if made.is_empty() {
        return Vec::new();
    }
    if made.iter().any(|(p, ..)| p.op == CsgOp::Intersect) {
        return vec![(0..made.len()).collect()];
    }
    // Union-find over the pairs whose boxes touch.
    let mut parent: Vec<usize> = (0..made.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..made.len() {
        for j in i + 1..made.len() {
            if near(made[i].2, made[j].2) {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    let mut islands: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..made.len() {
        let at = root(&mut parent, i);
        islands.entry(at).or_default().push(i);
    }
    islands.into_values().collect()
}

/// One island's solid: its primitives' [`boundary`], closed, each face's
/// pieces made one again and the corners the cuts left along straight
/// edges dropped (neither opens it).
fn island_solid(primitives: Vec<(CsgOp, Vec<CsgPolygon>)>, epsilon: f64) -> Vec<CsgPolygon> {
    let mut polygons = boundary(primitives, epsilon);
    polygons.retain(|p| p.area() > WELD * WELD);
    csg_faces::drop_straight(csg_faces::merge_faces(csg_faces::close(polygons)))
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
        Self::build_cached(primitives, grid, &mut CsgCache::default())
    }

    /// As [`build`](Self::build), the solid made island by island and each
    /// island kept in `cache`: primitives whose boxes touch (directly or
    /// through others) make an island, and islands never meet, so each is
    /// built alone; one the cache has as it is now (the same primitives in
    /// the same order, the same grid) isn't built again. An object with an
    /// intersecting primitive is one island (an intersection takes away
    /// everything outside it).
    pub fn build_cached(primitives: &[CsgPrimitive], grid: f32, cache: &mut CsgCache) -> Self {
        let grid = if grid.is_finite() { f64::from(grid.max(0.0)) } else { 0.0 };
        let made: Vec<(&CsgPrimitive, Vec<CsgPolygon>, Bounds, f64)> = primitives
            .iter()
            .filter_map(|p| {
                let (polygons, epsilon) = p.polygons(grid)?;
                let bounds = bounds_of(polygons.iter().flat_map(|p| &p.vertices));
                Some((p, polygons, bounds, epsilon))
            })
            .collect();
        let islands = islands(&made);
        let mut kept = Vec::with_capacity(islands.len());
        let mut polygons = Vec::new();
        cache.built = 0;
        for island in islands {
            let key: Vec<CsgPrimitive> = island.iter().map(|&i| made[i].0.clone()).collect();
            let found = cache.islands.iter().position(|(k, g, _)| *g == grid.to_bits() && *k == key);
            let solid = match found {
                Some(at) => cache.islands.swap_remove(at).2,
                None => {
                    cache.built += 1;
                    let epsilon = island.iter().map(|&i| made[i].3).fold(0.0, f64::max);
                    island_solid(island.iter().map(|&i| (made[i].0.op, made[i].1.clone())).collect(), epsilon)
                }
            };
            polygons.extend(solid.iter().cloned());
            kept.push((key, grid.to_bits(), solid));
        }
        // Islands not made now go.
        cache.islands = kept;
        Self { polygons }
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
            for [a, b, c] in polygon.triangles() {
                out.push(CsgTriangle { corners: [a.as_vec3(), b.as_vec3(), c.as_vec3()], normal, face: polygon.face });
            }
        }
        out
    }

    /// Its points, edges and faces: face `i` is polygon `i` (its
    /// [`FaceId`] says where it came from), points shared by the polygons
    /// that meet there.
    pub fn mesh(&self) -> Result<MeshData, MeshDataProblem> {
        let mut points: Vec<Vec3> = Vec::new();
        // By their bits: a built solid's corners are welded, copies of one another
        // (`+ 0.0`: -0 is 0).
        let mut numbered: HashMap<[u64; 3], u32> = HashMap::new();
        let mut number = |v: &DVec3| {
            *numbered.entry((*v + 0.0).to_array().map(f64::to_bits)).or_insert_with(|| {
                points.push(v.as_vec3());
                points.len() as u32 - 1
            })
        };
        let faces: Vec<Vec<Vec<u32>>> =
            self.polygons.iter().map(|p| p.rings().map(|ring| ring.iter().map(&mut number).collect()).collect()).collect();
        MeshData::from_loops(points, &faces)
    }

    /// `mesh`'s faces as polygons, to cast rays at and cut into triangles:
    /// face `i` is `FaceId { primitive, face: i }`. One with no area is left
    /// out. Nothing says it's closed.
    pub fn of_mesh(mesh: MeshRef, primitive: u64) -> Self {
        let ring = |half: u32| -> Vec<DVec3> {
            mesh.round(half).filter_map(|h| mesh.points().positions.get(mesh.from(h)? as usize)).map(|p| p.as_dvec3()).collect()
        };
        let polygons = (0..mesh.faces().len() as u32).filter_map(|face| {
            let mut rings = mesh.faces().loops(face).iter().map(|&half| ring(half));
            let vertices = rings.next()?;
            let plane = Plane::through(&vertices)?;
            Some(CsgPolygon { vertices, holes: rings.collect(), plane, face: FaceId { primitive, face } })
        });
        Self { polygons: polygons.collect() }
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
            if polygon.contains(origin + direction * t) {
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
    for v in polygons.iter().flat_map(CsgPolygon::rings) {
        for i in 1..v.len().saturating_sub(1) {
            six += v[0].dot(v[i].cross(v[i + 1]));
        }
    }
    six / 6.0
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
                let (_, normal) = shape.face_frame(face as u32).unwrap();
                let (pushed, shift, _) = shape.push(face as u32, 0.5, 0.01).unwrap();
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
        let plane = |s: &PrimitiveShape, f: u32, moved: Vec3| {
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
        let top = cube.face_loops()[cube.face("top").unwrap() as usize].clone();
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

    #[test]
    fn a_primitive_splits_only_polygons_near_it() {
        // A post on a corner of a wide floor: its planes cross the floor's
        // bottom and sides, which are clear of its box, so stay whole.
        let floor = prim(1, PrimitiveShape::Box { size: Vec3::new(20.0, 1.0, 20.0) }, Vec3::new(0.0, -0.5, 0.0), CsgOp::Union);
        let post = prim(2, PrimitiveShape::Box { size: Vec3::new(1.0, 2.0, 1.0) }, Vec3::new(8.0, 1.0, 8.0), CsgOp::Union);
        let solid = boundary([&floor, &post].map(|p| (p.op, p.polygons_at(0.0).unwrap())).to_vec(), PLANE_EPSILON);
        let pieces = |normal: DVec3| {
            solid.iter().filter(|p| p.face.primitive == 1 && p.plane.normal.dot(normal) > 0.99).count()
        };
        assert_eq!(pieces(DVec3::NEG_Y), 1, "the bottom, far below the post, whole");
        assert_eq!(pieces(DVec3::X), 1, "the side the post is beside, clear of its box, whole");
        // Subtracting and intersecting decide what's clear of a box too.
        let hole = CsgPrimitive { op: CsgOp::Subtract, ..cube(3, 1.0, Vec3::new(-8.0, 0.0, -8.0), CsgOp::Subtract) };
        let all = CsgSolid::build(&[floor.clone(), post.clone(), hole], 0.0);
        assert!(close_to(all.volume(), 400.0 + 2.0 - 0.5), "{}", all.volume());
        assert!(watertight(&all));
        let middle = cube(4, 4.0, Vec3::ZERO, CsgOp::Intersect);
        let cut = CsgSolid::build(&[floor, post, middle], 0.0);
        assert!(close_to(cut.volume(), 16.0), "only the floor under the middle: {}", cut.volume());
    }

    #[test]
    fn islands_are_built_alone_and_kept() {
        let a = cube(1, 1.0, Vec3::ZERO, CsgOp::Union);
        let b = cube(2, 1.0, Vec3::new(0.5, 0.5, 0.0), CsgOp::Union);
        let far = cube(3, 1.0, Vec3::new(10.0, 0.0, 0.0), CsgOp::Union);
        let hole = cube(4, 0.5, Vec3::new(10.0, 0.5, 0.0), CsgOp::Subtract);
        let lone_cut = cube(5, 1.0, Vec3::new(-10.0, 0.0, 0.0), CsgOp::Subtract);
        let all = vec![a.clone(), b.clone(), far.clone(), hole.clone(), lone_cut.clone()];
        let mut cache = CsgCache::default();
        let solid = CsgSolid::build_cached(&all, 0.0, &mut cache);
        assert_eq!((cache.islands(), cache.built()), (3, 3), "a and b; far and its hole; a cut alone");
        assert_eq!(solid, CsgSolid::build(&all, 0.0), "the same as built whole");
        assert!(close_to(solid.volume(), 1.75 + 1.0 - 0.0625), "{}", solid.volume());
        assert!(watertight(&solid));
        // Nothing changed: nothing built. The far one moved: only its island.
        CsgSolid::build_cached(&all, 0.0, &mut cache);
        assert_eq!(cache.built(), 0);
        let moved = CsgPrimitive { transform: Mat4::from_translation(Vec3::new(10.0, 0.25, 0.0)), ..far };
        let all = vec![a.clone(), b.clone(), moved, hole, lone_cut];
        let solid = CsgSolid::build_cached(&all, 0.0, &mut cache);
        assert_eq!(cache.built(), 1);
        assert_eq!(solid, CsgSolid::build(&all, 0.0));
        // Another grid builds them all again; an intersection makes one island.
        CsgSolid::build_cached(&all, 0.5, &mut cache);
        assert_eq!(cache.built(), 3);
        let within = cube(6, 3.0, Vec3::ZERO, CsgOp::Intersect);
        let solid = CsgSolid::build_cached(&[a, b, within, cube(3, 1.0, Vec3::new(10.0, 0.0, 0.0), CsgOp::Union)], 0.0, &mut cache);
        assert_eq!(cache.islands(), 1);
        assert!(close_to(solid.volume(), 1.75), "the far cube outside the intersection goes: {}", solid.volume());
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
        let polygon = CsgPolygon { vertices: v.to_vec(), holes: Vec::new(), plane: Plane::through(&v).unwrap(), face: FaceId { primitive: 1, face: 0 } };
        let triangles = polygon.triangles();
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

    /// Two unit boxes, one turned so that the grid would bend its faces off
    /// their planes: building them once never ended.
    #[test]
    fn a_turned_box_snapped_is_built() {
        let turned = |yaw: f32, pitch: f32| {
            let turn = Quat::from_euler(glam::EulerRot::YXZ, yaw.to_radians(), pitch.to_radians(), 0.0);
            CsgPrimitive { transform: Mat4::from_rotation_translation(turn, Vec3::new(0.4, 0.3, 0.2)), ..cube(2, 1.0, Vec3::ZERO, CsgOp::Union) }
        };
        for yaw in (0..90).step_by(10) {
            for pitch in (0..90).step_by(5) {
                let box_ = turned(yaw as f32, pitch as f32);
                let as_mesh = CsgPrimitive { shape: PrimitiveShape::Mesh(box_.shape.to_mesh()), ..box_.clone() };
                for other in [box_, as_mesh] {
                    let alone = CsgSolid::build(std::slice::from_ref(&other), 1.0 / 64.0);
                    assert!((alone.volume() - 1.0).abs() < 0.05 && watertight(&alone), "{yaw} {pitch}: {}", alone.volume());
                    assert!(alone.faces().len() == 6, "a bent face's triangles are still that face's");
                    let both = CsgSolid::build(&[cube(1, 1.0, Vec3::ZERO, CsgOp::Union), other], 1.0 / 64.0);
                    assert!(both.volume() > 1.2 && both.volume() < 2.0 && watertight(&both), "{yaw} {pitch}: {}", both.volume());
                }
            }
        }
    }

    /// A tree is made of any polygons, even bent far off their planes.
    #[test]
    fn a_tree_of_bent_polygons_ends() {
        let bent = |k: f64| {
            let vertices = vec![DVec3::ZERO, DVec3::new(1.0, k, 0.0), DVec3::new(1.0, 1.0, 0.5), DVec3::new(0.0, 1.0, -k)];
            CsgPolygon::face(vertices, FaceId { primitive: 1, face: 0 }).unwrap()
        };
        let polygons: Vec<CsgPolygon> = (0..6).map(|i| bent(f64::from(i) * 0.1)).collect();
        assert!(!is_flat(&polygons[0].vertices, 0.1));
        assert!(Bsp::new(&polygons, SNAPPED_EPSILON).nodes.len() >= polygons.len());
    }

    /// All of a box cut away, or left outside an intersection, then cut
    /// again: still nothing. (A tree kept from before the first cut said the
    /// box was still there, and the second left faces of its own.)
    #[test]
    fn nothing_left_stays_nothing() {
        let cuboid = |id, size: [f32; 3], at: [f32; 3], op| prim(id, PrimitiveShape::Box { size: size.into() }, at.into(), op);
        use CsgOp::{Intersect, Subtract, Union};
        let cut_twice = [
            cuboid(1, [1.0, 2.0, 2.0], [2.0, 1.0, 2.0], Union),
            cuboid(2, [3.0, 2.0, 2.0], [2.0, 1.0, 2.0], Subtract),
            cuboid(3, [1.0, 1.0, 1.0], [2.0, 2.0, 2.0], Subtract),
        ];
        let outside_then_cut = [
            cuboid(1, [3.0, 2.0, 1.0], [1.0, 2.0, 3.0], Union),
            cuboid(2, [2.0, 3.0, 1.0], [3.0, 3.0, 2.0], Intersect),
            cuboid(3, [1.0, 1.0, 3.0], [2.0, 1.0, 4.0], Subtract),
        ];
        for primitives in [cut_twice, outside_then_cut] {
            let solid = CsgSolid::build(&primitives, 1.0 / 64.0);
            assert!(solid.is_empty(), "{:?}", solid.polygons);
        }
    }

    /// A box's top buried in one on it, and a cutter ending in that plane:
    /// the hole's ceiling is the cutter's face, not the box's come back.
    #[test]
    fn a_ceiling_at_a_buried_face_is_the_cutters() {
        let below = cube(1, 2.0, Vec3::new(0.0, -1.0, 0.0), CsgOp::Union);
        let above = cube(2, 2.0, Vec3::new(0.0, 1.0, 0.0), CsgOp::Union);
        let cut = cube(3, 1.0, Vec3::new(0.0, -0.5, 0.0), CsgOp::Subtract);
        let solid = CsgSolid::build(&[below, above, cut], 1.0 / 64.0);
        assert!(close_to(solid.volume(), 15.0) && watertight(&solid));
        let faces = solid.faces();
        assert!(!faces.contains_key(&FaceId { primitive: 1, face: 0 }));
        let ceiling = &faces[&FaceId { primitive: 3, face: 0 }];
        assert!(close_to(ceiling.iter().map(|p| p.area()).sum(), 1.0) && ceiling[0].plane.normal == DVec3::NEG_Y);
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

    /// Boxes tilted every way across each other (logs in a fire): built, at
    /// a grid that would bend their faces, and as big as not snapped.
    #[test]
    fn tilted_boxes_build() {
        let logs: Vec<CsgPrimitive> = (1..13u8)
            .map(|i| {
                let turn = Quat::from_euler(glam::EulerRot::XYZ, 0.1 * f32::from(i), 0.9 * f32::from(i), 0.15);
                CsgPrimitive {
                    id: u64::from(i),
                    shape: PrimitiveShape::Box { size: Vec3::new(1.3, 0.16, 0.16) },
                    transform: Mat4::from_rotation_translation(turn, Vec3::new(0.0, 0.03 * f32::from(i), 0.0)),
                    op: if i % 4 == 3 { CsgOp::Subtract } else { CsgOp::Union },
                }
            })
            .collect();
        let volume = |grid| CsgSolid::build(&logs, grid).volume();
        assert!(volume(0.0) > 0.05, "{}", volume(0.0));
        assert!((volume(1.0 / 64.0) - volume(0.0)).abs() < 1e-3, "{} and {}", volume(1.0 / 64.0), volume(0.0));
    }
}
