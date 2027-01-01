//! Mesh primitives (docs/design/csg.md §9, "Primitives that aren't boxes"):
//! a closed polygon mesh, convex or not, that a box or wedge becomes when an
//! edit can't keep it one (a vertex or an edge moved, a face tilted).
//!
//! - [`MeshShape`]: vertices, faces as loops of vertex indices
//!   (anticlockwise seen from outside) and each face's name. Plain data,
//!   as the scene file holds it; the edges and the faces round them are
//!   worked out from the loops when needed.
//! - [`MeshShape::settled`]: what an edit leaves, made right: faces bent out
//!   of their plane split into triangles (the first keeping the face's
//!   name, the others new `f<n>` faces), then [`check`](MeshShape::check)ed:
//!   closed, every edge shared by two faces running opposite ways, some
//!   volume, no face crossing another.

use std::collections::{BTreeSet, HashMap};

use glam::{DVec2, DVec3, Vec3};

use crate::{MeshData, MeshDataProblem};

/// A closed polygon mesh, in the primitive's own space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshShape {
    pub vertices: Vec<Vec3>,
    /// Each face a loop of vertex indices, anticlockwise seen from outside.
    pub faces: Vec<Vec<u32>>,
    /// Each face's name, by index (a box's and wedge's keep theirs; new
    /// ones are `f<n>`).
    pub names: Vec<String>,
}

/// Why a mesh isn't a solid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshProblem {
    /// Fewer than four faces, or names not one per face.
    TooFewFaces,
    /// A face with fewer than three vertices, one named twice, an index
    /// past the vertices, no area, or one that crosses itself.
    BadFace(usize),
    /// An edge not shared by exactly two faces running opposite ways.
    Open,
    /// No volume, or inside out.
    Flat,
    /// Two faces cross each other.
    Crossing(usize, usize),
}

/// Faces a split made, each `(new, from)`: its name and the name of the
/// face it came from (whose brush it takes).
pub type SplitFaces = Vec<(String, String)>;

/// A triangle of a face: its face and its three vertices.
type FaceTriangle = (usize, [usize; 3]);

impl MeshShape {
    /// Face `face`'s vertices.
    pub fn face_points(&self, face: usize) -> Vec<Vec3> {
        self.faces.get(face).map(|f| f.iter().filter_map(|&i| self.vertices.get(i as usize).copied()).collect()).unwrap_or_default()
    }

    /// Face `face`'s centre (the mean of its vertices) and outward normal
    /// (unit; Newell's, so a bent face's is its average).
    pub fn face_frame(&self, face: usize) -> Option<(Vec3, Vec3)> {
        let points: Vec<DVec3> = self.face_points(face).into_iter().map(Vec3::as_dvec3).collect();
        if points.len() < 3 {
            return None;
        }
        let centre = points.iter().sum::<DVec3>() / points.len() as f64;
        let normal = newell(&points).normalize_or_zero();
        (normal != DVec3::ZERO).then(|| (centre.as_vec3(), normal.as_vec3()))
    }

    /// Its edges, each a pair of vertices (the smaller first), once each.
    pub fn edges(&self) -> Vec<[usize; 2]> {
        let mut edges: Vec<[usize; 2]> = Vec::new();
        for face in &self.faces {
            for (i, &a) in face.iter().enumerate() {
                let b = face[(i + 1) % face.len()];
                let edge = [a.min(b) as usize, a.max(b) as usize];
                if !edges.contains(&edge) {
                    edges.push(edge);
                }
            }
        }
        edges
    }

    /// Its points, edges and faces: point `i` is vertex `i`, face `i` face `i`.
    pub fn data(&self) -> Result<MeshData, MeshDataProblem> {
        let faces: Vec<Vec<Vec<u32>>> = self.faces.iter().map(|face| vec![face.clone()]).collect();
        let mut mesh = MeshData::from_loops(self.vertices.clone(), &faces)?;
        mesh.faces.set_names(self.names.clone());
        Ok(mesh)
    }

    /// Face `face` pushed `distance` along its normal (pulled in if
    /// negative), and the faces that split ([`settled`](Self::settled)).
    /// Its corners go straight out (a box's; a wedge's bottom, its slope
    /// tilting). But if no edge leaves it straight, as a wedge's slope, each
    /// slides along the one edge that leaves the face there, if there is
    /// one: the faces beside it stay in their planes. None if what's left is
    /// no solid.
    pub fn push(&self, face: usize, distance: f32) -> Option<(Self, SplitFaces)> {
        self.moved(self.pushed(face, distance)?).settled().ok()
    }

    /// Where [`push`](Self::push) takes `face`'s corners, each by its
    /// number. None: no such face, or one with no area.
    pub fn pushed(&self, face: usize, distance: f32) -> Option<Vec<(usize, Vec3)>> {
        let (_, normal) = self.face_frame(face)?;
        let outline = self.faces.get(face)?;
        let edges = self.edges();
        // The edges that leave each corner, off the face: which way, per unit out.
        let leaving = |&corner: &u32| -> Vec<Vec3> {
            let other = |&[a, b]: &[usize; 2]| match corner as usize {
                c if c == a => Some(b),
                c if c == b => Some(a),
                _ => None,
            };
            let ends = edges.iter().filter_map(other).filter(|&end| !outline.contains(&(end as u32)));
            let ways = ends.map(|end| (self.vertices[corner as usize] - self.vertices[end]).normalize_or_zero());
            // (One nearly along the face would take the corner far.)
            ways.map(|way| way / way.dot(normal)).filter(|way| way.is_finite() && way.length_squared() < 100.0).collect()
        };
        let leaving: Vec<Vec<Vec3>> = outline.iter().map(leaving).collect();
        let straight = leaving.iter().flatten().any(|way| way.abs_diff_eq(normal, 1e-3));
        let at = |i: usize| self.vertices[outline[i % outline.len()] as usize];
        let way = |i: usize| match (&leaving[i % outline.len()][..], straight) {
            ([way], false) => *way,
            _ => normal,
        };
        let moves = (0..outline.len()).map(|i| {
            let n = outline.len();
            let mut way_here = way(i);
            // A point on a side, not a corner: with the corners it's between.
            let on_side = |k: usize| {
                let (into, out) = (at(k) - at(k + n - 1), at(k + 1) - at(k));
                leaving[k % n].is_empty() && into.normalize_or_zero().dot(out.normalize_or_zero()) > 1.0 - 1e-6
            };
            if !straight && on_side(i) {
                let (before, after) = ((1..n).find(|k| !on_side(i + n - k)), (1..n).find(|k| !on_side(i + k)));
                if let (Some(before), Some(after)) = (before.map(|k| i + n - k), after.map(|k| i + k)) {
                    let (from, to) = (at(i).distance(at(before)), at(i).distance(at(after)));
                    way_here = way(before).lerp(way(after), from / (from + to));
                }
            }
            (outline[i] as usize, at(i) + way_here * distance)
        });
        Some(moves.collect())
    }

    /// The smallest and largest corner of the box round it.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let low = self.vertices.iter().copied().reduce(Vec3::min).unwrap_or(Vec3::ZERO);
        let high = self.vertices.iter().copied().reduce(Vec3::max).unwrap_or(Vec3::ZERO);
        (low, high)
    }

    /// With the vertices `moves` names moved to where it says.
    pub fn moved(&self, moves: impl IntoIterator<Item = (usize, Vec3)>) -> Self {
        let mut mesh = self.clone();
        for (vertex, to) in moves {
            if let Some(v) = mesh.vertices.get_mut(vertex) {
                *v = to;
            }
        }
        mesh
    }

    /// What an edit left, made right: bent faces split into triangles
    /// ([`split_bent`](Self::split_bent)), then checked. The faces the
    /// splits made, each with the face it came from (to give it the same
    /// brush).
    pub fn settled(&self) -> Result<(Self, SplitFaces), MeshProblem> {
        let (mesh, made) = self.split_bent();
        mesh.check()?;
        Ok((mesh, made))
    }

    /// How far off its plane a face's vertex may be before it's bent:
    /// a little of the mesh's size.
    fn tolerance(&self) -> f64 {
        let (low, high) = self.bounds();
        1e-5 * f64::from(low.distance(high)).max(1.0)
    }

    /// Faces bent out of their plane split into triangles (owner,
    /// 2026-12-24): a quad along its shorter diagonal, a bigger face by
    /// clipping ears. The first triangle keeps the face's name; the others
    /// are new faces `f<n>` (the smallest numbers not taken), each listed
    /// with the face it came from.
    pub fn split_bent(&self) -> (Self, SplitFaces) {
        let tolerance = self.tolerance();
        let mut taken: BTreeSet<String> = self.names.iter().cloned().collect();
        let mut next = 0usize;
        let mut fresh = || loop {
            let name = format!("f{next}");
            next += 1;
            if taken.insert(name.clone()) {
                return name;
            }
        };
        let mut out = Self { vertices: self.vertices.clone(), faces: Vec::new(), names: Vec::new() };
        let mut made = Vec::new();
        for (index, face) in self.faces.iter().enumerate() {
            let name = self.names.get(index).cloned().unwrap_or_default();
            let points: Vec<DVec3> = face.iter().map(|&i| self.vertices.get(i as usize).copied().unwrap_or(Vec3::ZERO).as_dvec3()).collect();
            if face.len() <= 3 || !bent(&points, tolerance) {
                out.faces.push(face.clone());
                out.names.push(name);
                continue;
            }
            let triangles: Vec<[u32; 3]> = if face.len() == 4 {
                // Along the shorter diagonal.
                let [a, b, c, d] = [face[0], face[1], face[2], face[3]];
                if points[0].distance(points[2]) <= points[1].distance(points[3]) {
                    vec![[a, b, c], [a, c, d]]
                } else {
                    vec![[a, b, d], [b, c, d]]
                }
            } else {
                match ear_clip(&points) {
                    Some(t) => t.into_iter().map(|[x, y, z]| [face[x], face[y], face[z]]).collect(),
                    None => {
                        out.faces.push(face.clone());
                        out.names.push(name);
                        continue;
                    }
                }
            };
            for (k, triangle) in triangles.into_iter().enumerate() {
                out.faces.push(triangle.to_vec());
                if k == 0 {
                    out.names.push(name.clone());
                } else {
                    let new = fresh();
                    made.push((new.clone(), name.clone()));
                    out.names.push(new);
                }
            }
        }
        (out, made)
    }

    /// Whether it's a solid: at least four faces, each named; every face
    /// at least three distinct vertices with some area (and not crossing
    /// itself); every edge shared by exactly two faces running opposite
    /// ways (closed, facing one way); some volume, facing out; no face
    /// crossing another.
    pub fn check(&self) -> Result<(), MeshProblem> {
        if self.faces.len() < 4 || self.names.len() != self.faces.len() {
            return Err(MeshProblem::TooFewFaces);
        }
        let scale = self.tolerance() / 1e-5;
        for (index, face) in self.faces.iter().enumerate() {
            let distinct: BTreeSet<u32> = face.iter().copied().collect();
            if face.len() < 3 || distinct.len() != face.len() || face.iter().any(|&i| i as usize >= self.vertices.len()) {
                return Err(MeshProblem::BadFace(index));
            }
            let points: Vec<DVec3> = face.iter().map(|&i| self.vertices[i as usize].as_dvec3()).collect();
            if newell(&points).length() * 0.5 <= 1e-10 * scale * scale {
                return Err(MeshProblem::BadFace(index));
            }
        }
        // Every directed edge once, and its reverse once.
        let mut directed: HashMap<(u32, u32), u32> = HashMap::new();
        for face in &self.faces {
            for (i, &a) in face.iter().enumerate() {
                *directed.entry((a, face[(i + 1) % face.len()])).or_default() += 1;
            }
        }
        if directed.iter().any(|(&(a, b), &count)| count != 1 || directed.get(&(b, a)) != Some(&1)) {
            return Err(MeshProblem::Open);
        }
        if self.volume() <= 1e-9 * scale * scale * scale {
            return Err(MeshProblem::Flat);
        }
        let triangles = self.triangles().map_err(MeshProblem::BadFace)?;
        if let Some((a, b)) = crossing(&self.vertices, &triangles, 1e-6 * scale) {
            return Err(MeshProblem::Crossing(a, b));
        }
        Ok(())
    }

    /// Its volume (positive facing out).
    pub fn volume(&self) -> f64 {
        let mut six = 0.0;
        for face in &self.faces {
            let v: Vec<DVec3> = face.iter().filter_map(|&i| self.vertices.get(i as usize)).map(|v| v.as_dvec3()).collect();
            for i in 1..v.len().saturating_sub(1) {
                six += v[0].dot(v[i].cross(v[i + 1]));
            }
        }
        six / 6.0
    }

    /// Every face as triangles (ears clipped in its plane), each with its
    /// face; the first face that can't be (it crosses itself) as the error.
    fn triangles(&self) -> Result<Vec<FaceTriangle>, usize> {
        let mut out = Vec::new();
        for (index, face) in self.faces.iter().enumerate() {
            let points: Vec<DVec3> = face.iter().map(|&i| self.vertices[i as usize].as_dvec3()).collect();
            for [a, b, c] in ear_clip(&points).ok_or(index)? {
                out.push((index, [face[a] as usize, face[b] as usize, face[c] as usize]));
            }
        }
        Ok(out)
    }

    /// Whether face `face` is flat and convex: one polygon for the CSG.
    pub(crate) fn face_is_convex(&self, face: usize) -> bool {
        let points: Vec<DVec3> = self.face_points(face).into_iter().map(Vec3::as_dvec3).collect();
        let normal = newell(&points);
        if points.len() < 3 || bent(&points, self.tolerance()) || normal == DVec3::ZERO {
            return false;
        }
        let n = points.len();
        (0..n).all(|i| (points[(i + 1) % n] - points[i]).cross(points[(i + 2) % n] - points[(i + 1) % n]).dot(normal) >= -1e-12)
    }

    /// Face `face` as triangles of its loop's positions (`None`: it
    /// crosses itself).
    pub(crate) fn face_triangles(&self, face: usize) -> Option<Vec<[usize; 3]>> {
        let points: Vec<DVec3> = self.face_points(face).into_iter().map(Vec3::as_dvec3).collect();
        ear_clip(&points)
    }
}

/// A polygon's area vector (Newell's method): its normal times twice its
/// area, anticlockwise.
fn newell(points: &[DVec3]) -> DVec3 {
    let mut normal = DVec3::ZERO;
    for (i, &a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        normal += DVec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
    }
    normal
}

/// Whether a polygon's vertices are further than `tolerance` off its plane.
fn bent(points: &[DVec3], tolerance: f64) -> bool {
    let normal = newell(points).normalize_or_zero();
    if normal == DVec3::ZERO {
        return false;
    }
    let centre = points.iter().sum::<DVec3>() / points.len() as f64;
    points.iter().any(|p| (p - centre).dot(normal).abs() > tolerance)
}

/// A polygon (convex or not, a little bent at most) as triangles of its
/// vertex indices, anticlockwise as it is: ears clipped in the plane it
/// faces most. `None` if it crosses itself (no ear left).
fn ear_clip(points: &[DVec3]) -> Option<Vec<[usize; 3]>> {
    let n = points.len();
    if n < 3 {
        return None;
    }
    let normal = newell(points);
    // Dropped: the axis it faces most; the other two kept turning as it does.
    let axis = normal.abs().max_position();
    let flat: Vec<DVec2> = points
        .iter()
        .map(|p| {
            let q = match axis {
                0 => DVec2::new(p.y, p.z),
                1 => DVec2::new(p.z, p.x),
                _ => DVec2::new(p.x, p.y),
            };
            if normal[axis] < 0.0 { DVec2::new(q.y, q.x) } else { q }
        })
        .collect();
    let cross = |a: DVec2, b: DVec2, c: DVec2| (b - a).perp_dot(c - a);
    let mut left: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    while left.len() > 3 {
        let m = left.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (left[(i + m - 1) % m], left[i], left[(i + 1) % m]);
            let (pa, pb, pc) = (flat[a], flat[b], flat[c]);
            if cross(pa, pb, pc) <= 0.0 {
                return false; // a reflex corner, or none
            }
            // No other vertex inside it (or on its edges).
            !left.iter().any(|&v| {
                v != a && v != b && v != c && {
                    let p = flat[v];
                    cross(pa, pb, p) >= 0.0 && cross(pb, pc, p) >= 0.0 && cross(pc, pa, p) >= 0.0
                }
            })
        })?;
        out.push([left[(ear + m - 1) % m], left[ear], left[(ear + 1) % m]]);
        left.remove(ear);
    }
    out.push([left[0], left[1], left[2]]);
    Some(out)
}

/// The first two faces whose triangles cross (an edge of one through the
/// other's inside), sharing fewer than two vertices; touching at a shared
/// vertex isn't crossing.
fn crossing(vertices: &[Vec3], triangles: &[FaceTriangle], epsilon: f64) -> Option<(usize, usize)> {
    let corners = |t: &[usize; 3]| t.map(|i| vertices[i].as_dvec3());
    let boxes: Vec<(DVec3, DVec3)> = triangles
        .iter()
        .map(|(_, t)| {
            let [a, b, c] = corners(t);
            (a.min(b).min(c) - DVec3::splat(epsilon), a.max(b).max(c) + DVec3::splat(epsilon))
        })
        .collect();
    for (i, (face_a, a)) in triangles.iter().enumerate() {
        for (j, (face_b, b)) in triangles.iter().enumerate().skip(i + 1) {
            if face_a == face_b {
                continue;
            }
            let shared = a.iter().filter(|v| b.contains(v)).count();
            if shared >= 2 {
                continue;
            }
            let ((la, ha), (lb, hb)) = (boxes[i], boxes[j]);
            if la.cmpgt(hb).any() || lb.cmpgt(ha).any() {
                continue;
            }
            let (pa, pb) = (corners(a), corners(b));
            let pierces = |edges: &[DVec3; 3], through: &[DVec3; 3]| {
                (0..3).any(|k| segment_through_triangle(edges[k], edges[(k + 1) % 3], through, epsilon))
            };
            if pierces(&pa, &pb) || pierces(&pb, &pa) {
                return Some((*face_a, *face_b));
            }
        }
    }
    None
}

/// Whether the segment from `p` to `q` passes through the inside of a
/// triangle (not its edges or corners, nor the segment's own ends), the
/// two not in one plane.
fn segment_through_triangle(p: DVec3, q: DVec3, [a, b, c]: &[DVec3; 3], epsilon: f64) -> bool {
    let direction = q - p;
    let (e1, e2) = (*b - *a, *c - *a);
    let h = direction.cross(e2);
    let det = e1.dot(h);
    let scale = e1.length() * e2.length() * direction.length();
    if det.abs() <= 1e-9 * scale {
        return false; // along its plane
    }
    let s = p - *a;
    let u = s.dot(h) / det;
    let k = s.cross(e1);
    let v = direction.dot(k) / det;
    let t = e2.dot(k) / det;
    let (te, be) = (epsilon / direction.length().max(1e-30), epsilon / e1.length().min(e2.length()).max(1e-30));
    t > te && t < 1.0 - te && u > be && v > be && u + v < 1.0 - be
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit cube's mesh, faces anticlockwise from outside.
    fn cube() -> MeshShape {
        let vertices = (0..8)
            .map(|i| Vec3::new(if i & 1 == 0 { -0.5 } else { 0.5 }, if i & 2 == 0 { -0.5 } else { 0.5 }, if i & 4 == 0 { -0.5 } else { 0.5 }))
            .collect();
        let faces = vec![vec![2, 6, 7, 3], vec![0, 1, 5, 4], vec![0, 4, 6, 2], vec![1, 3, 7, 5], vec![4, 5, 7, 6], vec![0, 2, 3, 1]];
        let names = ["top", "bottom", "left", "right", "front", "back"].map(String::from).to_vec();
        MeshShape { vertices, faces, names }
    }

    #[test]
    fn a_cube_is_a_solid() {
        let cube = cube();
        assert_eq!(cube.check(), Ok(()));
        assert!((cube.volume() - 1.0).abs() < 1e-9);
        assert_eq!(cube.edges().len(), 12);
        let (centre, normal) = cube.face_frame(0).unwrap();
        assert!(centre.abs_diff_eq(Vec3::new(0.0, 0.5, 0.0), 1e-6) && normal.abs_diff_eq(Vec3::Y, 1e-6));
    }

    #[test]
    fn a_corner_moved_up_bends_its_faces_into_triangles() {
        // The top front right corner (7) moved out and up: the top, the
        // right and the front are bent, each split in two; the others stay.
        let (mesh, made) = cube().moved([(7, Vec3::new(0.8, 1.0, 0.8))]).settled().unwrap();
        assert_eq!(mesh.faces.len(), 9);
        assert_eq!(made.len(), 3);
        for (new, from) in &made {
            assert!(new.starts_with('f') && ["top", "right", "front"].contains(&from.as_str()), "{new} from {from}");
        }
        for name in ["top", "right", "front", "bottom", "left", "back"] {
            assert!(mesh.names.iter().any(|n| n == name), "{name} kept");
        }
        assert!(mesh.volume() > 1.0);
        // Raised straight up, it stays in the right's and front's planes:
        // only the top bends.
        let (mesh, made) = cube().moved([(7, Vec3::new(0.5, 1.0, 0.5))]).settled().unwrap();
        assert_eq!((mesh.faces.len(), made.len()), (7, 1));
        assert_eq!(made[0].1, "top");
    }

    #[test]
    fn a_face_moved_flat_stays_one_face() {
        // The whole top raised: no face bent, nothing split.
        let top = [2, 3, 6, 7].map(|i| (i, cube().vertices[i] + Vec3::Y));
        let (mesh, made) = cube().moved(top).settled().unwrap();
        assert!(made.is_empty() && mesh.faces.len() == 6);
        assert!((mesh.volume() - 2.0).abs() < 1e-6);
    }

    #[test]
    fn broken_solids_are_refused() {
        // A corner pushed through the opposite face: the faces cross.
        let through = cube().moved([(7, Vec3::new(-1.0, -1.0, -1.0))]);
        assert!(matches!(through.settled(), Err(MeshProblem::Crossing(..) | MeshProblem::Flat)), "{:?}", through.settled());
        // The top pushed down past the bottom: inside out.
        let top = [2, 3, 6, 7].map(|i| (i, cube().vertices[i] - Vec3::Y * 1.5));
        assert!(cube().moved(top).settled().is_err());
        // A face taken away: open.
        let mut open = cube();
        open.faces.pop();
        open.names.pop();
        open.faces.push(vec![0, 1, 2]);
        open.names.push("x".into());
        assert_eq!(open.check(), Err(MeshProblem::Open));
        // A corner dragged onto its neighbour: a face with no area... or
        // one vertex twice.
        let mut flat = cube();
        flat.vertices[7] = flat.vertices[6];
        assert!(flat.check().is_err());
    }

    #[test]
    fn non_convex_faces_clip_into_ears() {
        // An L, anticlockwise.
        let l = [(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (1.0, 1.0), (1.0, 2.0), (0.0, 2.0)].map(|(x, y)| DVec3::new(x, y, 0.0));
        let triangles = ear_clip(&l).unwrap();
        assert_eq!(triangles.len(), 4);
        let area: f64 = triangles.iter().map(|&[a, b, c]| (l[b] - l[a]).cross(l[c] - l[a]).z * 0.5).sum();
        assert!((area - 3.0).abs() < 1e-9, "every triangle anticlockwise, the L's area: {area}");
    }
}
