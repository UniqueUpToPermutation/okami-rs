//! Tools that edit mesh data (docs/design/csg.md §9, "Mesh tools"): new
//! points, edges and faces, where [`MeshData::moved`] only moves what there
//! is. One implementation for every mesh, a CSG object's piece or a mesh of
//! its own: `solid` says which, and what's made of a piece must be a solid
//! again ([`MeshShape::settled`](crate::MeshShape::settled)).
//!
//! - [`subdivided`](MeshData::subdivided): edges cut in their middles, and
//!   the faces between those middles.
//! - [`loop_cut`](MeshData::loop_cut): an edge, and every edge across a
//!   four-sided face from one cut, all the way round.
//! - [`connected`](MeshData::connected): a face cut from one point to another.
//! - [`inset`](MeshData::inset): a smaller face inside a face.
//! - [`merged`](MeshData::merged): points made one.
//! - [`dissolved`](MeshData::dissolved): edges between faces in one plane
//!   taken away, the faces one.
//! - [`extruded`](MeshData::extruded): a face moved away from those beside it
//!   in its plane, walls made between them.
//!
//! What an edit makes has the channels (the brush) of what it's made from, a
//! point made new its channels' defaults. New faces are named `f<n>`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use glam::{DVec2, DVec3, Vec3};

use crate::{Channels, EdgeTopology, MeshData, MeshDataProblem, MeshProblem};

const NONE: u32 = u32::MAX;

/// How much of the way from its nearest side to its middle a face is inset.
const INSET: f64 = 0.3;

/// What of a mesh a tool works on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshSelection {
    pub points: Vec<u32>,
    /// Each its two points, either first.
    pub edges: Vec<[u32; 2]>,
    /// By number.
    pub faces: Vec<u32>,
}

/// A mesh edited, and what to select of it: what the tool made.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshEdit {
    pub mesh: MeshData,
    pub points: Vec<u32>,
    /// Each its two points, the smaller first.
    pub edges: Vec<[u32; 2]>,
    /// By name ([`FaceTopology::name`](crate::FaceTopology::name)).
    pub faces: Vec<String>,
}

/// Why a tool did nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshEditProblem {
    /// It needs an edge (or a face).
    NoEdge,
    /// It needs a face.
    NoFace,
    /// It needs a point.
    NoPoint,
    /// It needs two points.
    NoPoints,
    /// No face has two of the points with a straight way between them inside it.
    NoCut,
    /// The edge is of no four-sided face.
    NoRing,
    /// The face's middle doesn't see all its corners, or it has a hole.
    NoInset,
    /// No edge is between two faces in one plane.
    NotFlat,
    /// A face would have a hole, or touch itself.
    Pinched,
    /// Nothing would be left.
    Nothing,
    /// A CSG object's piece would be no solid.
    NotSolid(MeshProblem),
    /// It isn't a mesh.
    Mesh(MeshDataProblem),
}

impl std::fmt::Display for MeshEditProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoEdge => "select an edge first",
            Self::NoFace => "select a face first",
            Self::NoPoint => "select a point first",
            Self::NoPoints => "select two points or more first",
            Self::NoCut => "no face can be cut straight between the selected points (two of them alone can be joined by a line)",
            Self::NoRing => "the edge is beside no four-sided face",
            Self::NoInset => "this face's shape can't be inset",
            Self::NotFlat => "select an edge between two faces in one plane",
            Self::Pinched => "a face would have a hole or touch itself",
            Self::Nothing => "nothing would be left of the mesh",
            Self::NotSolid(_) => "the shape would no longer be a closed solid",
            Self::Mesh(problem) => return problem.fmt(f),
        })
    }
}

impl std::error::Error for MeshEditProblem {}

impl From<MeshDataProblem> for MeshEditProblem {
    fn from(problem: MeshDataProblem) -> Self {
        Self::Mesh(problem)
    }
}

type Edited = Result<MeshEdit, MeshEditProblem>;

/// Two points, the smaller first.
fn pair(a: u32, b: u32) -> [u32; 2] {
    [a.min(b), a.max(b)]
}

/// A face being edited.
#[derive(Debug, Clone)]
struct Face {
    /// Its loops of points, its outline first.
    loops: Vec<Vec<u32>>,
    /// The face it was, or was cut from.
    from: u32,
    /// Made by the edit: it needs a name.
    new: bool,
}

/// A mesh as loops of points: easy to cut up, unlike its half-edges.
struct Editing<'a> {
    was: &'a MeshData,
    positions: Vec<Vec3>,
    /// The points there are still.
    alive: Vec<bool>,
    faces: Vec<Face>,
    /// Edges of no face.
    wires: Vec<[u32; 2]>,
    /// The edge each two points' was (an edge cut: both halves).
    edges: HashMap<[u32; 2], u32>,
    /// How far off a plane is on it still.
    tolerance: f64,
}

impl<'a> Editing<'a> {
    fn new(was: &'a MeshData) -> Result<Self, MeshDataProblem> {
        let mesh = was.view()?;
        let ring = |&half: &u32| mesh.round(half).filter_map(|h| mesh.from(h)).collect();
        let face = |face: u32| Face { loops: was.faces.loops(face).iter().map(ring).collect(), from: face, new: false };
        let all = 0..was.edges.len() as u32;
        let ends = |edge: u32| was.edges.ends(edge).map(|[a, b]| pair(a, b));
        let loose = |&edge: &u32| mesh.face(edge * 2).is_none() && mesh.face(edge * 2 + 1).is_none();
        let positions = was.points.positions.to_vec();
        let low = positions.iter().copied().reduce(Vec3::min).unwrap_or_default();
        let high = positions.iter().copied().reduce(Vec3::max).unwrap_or_default();
        Ok(Self {
            was,
            alive: vec![true; positions.len()],
            positions,
            faces: (0..was.faces.len() as u32).map(face).collect(),
            wires: all.clone().filter(loose).filter_map(|edge| was.edges.ends(edge)).collect(),
            edges: all.filter_map(|edge| Some((ends(edge)?, edge))).collect(),
            tolerance: 2e-5 * f64::from(low.distance(high)).max(1.0),
        })
    }

    fn at(&self, point: u32) -> DVec3 {
        self.positions.get(point as usize).copied().unwrap_or_default().as_dvec3()
    }

    fn add(&mut self, position: DVec3) -> u32 {
        self.positions.push(position.as_vec3());
        self.alive.push(true);
        self.positions.len() as u32 - 1
    }

    fn points(&self, ring: &[u32]) -> Vec<DVec3> {
        ring.iter().map(|&p| self.at(p)).collect()
    }

    /// A face's normal (zero: it has no area).
    fn normal(&self, face: usize) -> DVec3 {
        self.faces[face].loops.first().map_or(DVec3::ZERO, |outline| area(&self.points(outline)).normalize_or_zero())
    }

    /// Whether two faces are in one plane, facing one way.
    fn coplanar(&self, a: usize, b: usize) -> bool {
        let (na, nb) = (self.normal(a), self.normal(b));
        let on = |of: usize, normal: DVec3, from: usize| {
            let through = self.at(self.faces[from].loops[0][0]);
            self.faces[of].loops.iter().flatten().all(|&p| (self.at(p) - through).dot(normal).abs() <= self.tolerance)
        };
        na.dot(nb) > 0.999 && on(b, na, a) && on(a, nb, b)
    }

    /// The face each side is of, by the points it goes from and to.
    fn sides(&self) -> HashMap<(u32, u32), usize> {
        let mut sides = HashMap::new();
        for (index, face) in self.faces.iter().enumerate() {
            for ring in &face.loops {
                sides.extend(ring.iter().enumerate().map(|(i, &a)| ((a, ring[(i + 1) % ring.len()]), index)));
            }
        }
        sides
    }

    /// The selected edges there are: those selected, and those with both
    /// ends among the selected points.
    fn selected_edges(&self, selection: &MeshSelection) -> BTreeSet<[u32; 2]> {
        let points: HashSet<u32> = selection.points.iter().copied().collect();
        let between = self.edges.keys().filter(|[a, b]| points.contains(a) && points.contains(b)).copied();
        selection.edges.iter().map(|&[a, b]| pair(a, b)).filter(|edge| self.edges.contains_key(edge)).chain(between).collect()
    }

    /// The selected points there are, an edge's ends too.
    fn selected_points(&self, selection: &MeshSelection) -> BTreeSet<u32> {
        let ends = selection.edges.iter().filter(|&&[a, b]| self.edges.contains_key(&pair(a, b))).flatten();
        selection.points.iter().chain(ends).copied().filter(|&p| (p as usize) < self.positions.len()).collect()
    }

    /// The edge cut in its middle, in every face along it: the point there.
    fn split_edge(&mut self, edge: [u32; 2]) -> u32 {
        let [a, b] = edge;
        let middle = self.add(self.at(a).midpoint(self.at(b)));
        for ring in self.faces.iter_mut().flat_map(|face| &mut face.loops) {
            let mut i = 0;
            while i < ring.len() {
                if pair(ring[i], ring[(i + 1) % ring.len()]) == edge {
                    ring.insert(i + 1, middle);
                    i += 1;
                }
                i += 1;
            }
        }
        for at in 0..self.wires.len() {
            let [from, to] = self.wires[at];
            if pair(from, to) == edge {
                self.wires[at] = [from, middle];
                self.wires.push([middle, to]);
            }
        }
        if let Some(was) = self.edges.remove(&edge) {
            self.edges.extend([(pair(a, middle), was), (pair(middle, b), was)]);
        }
        middle
    }

    /// A face cut between the points `marks` of its outline, and from its
    /// middle to each if `middle` (and it sees them all): the edges made.
    /// What's left after cutting between each two next to each other keeps
    /// the face's name.
    fn cut(&mut self, face: usize, marks: &HashSet<u32>, middle: bool) -> Vec<[u32; 2]> {
        let Face { loops, from, .. } = &self.faces[face];
        let (from, [outline]) = (*from, &loops[..]) else { return Vec::new() };
        let mut rest = outline.clone();
        // From a mark on, so that no way between two goes past the end.
        let Some(first) = rest.iter().position(|p| marks.contains(p)) else { return Vec::new() };
        rest.rotate_left(first);
        let marks: Vec<u32> = rest.iter().copied().filter(|p| marks.contains(p)).collect();
        // From one mark to the next: both, and what's between.
        let way = |ring: &[u32], a: u32, b: u32| -> Option<Vec<u32>> {
            let from = ring.iter().position(|&p| p == a)?;
            let length = (1..ring.len()).find(|&n| ring[(from + n) % ring.len()] == b)?;
            Some((0..=length).map(|n| ring[(from + n) % ring.len()]).collect())
        };
        let mut made = Vec::new();
        let mut pieces = Vec::new();
        if middle && marks.len() > 2 {
            let centre = self.points(&marks).iter().sum::<DVec3>() / marks.len() as f64;
            if sees_all(centre, &self.points(&rest)) {
                let centre = self.add(centre);
                for (i, &mark) in marks.iter().enumerate() {
                    let Some(mut piece) = way(&rest, mark, marks[(i + 1) % marks.len()]) else { continue };
                    piece.push(centre);
                    pieces.push(piece);
                    made.push(pair(mark, centre));
                }
                rest = pieces.remove(0);
            }
        }
        if made.is_empty() {
            for (i, &a) in marks.iter().enumerate() {
                let b = marks[(i + 1) % marks.len()];
                let Some(piece) = way(&rest, a, b) else { continue };
                // (Side by side already, or nothing left on the other side.)
                if piece.len() < 3 || rest.len() - (piece.len() - 2) < 3 || !can_cut(&self.points(&rest), place_in(&rest, a), place_in(&rest, b)) {
                    continue;
                }
                rest.retain(|p| !piece[1..piece.len() - 1].contains(p));
                pieces.push(piece);
                made.push(pair(a, b));
            }
        }
        self.faces[face].loops = vec![rest];
        self.faces.extend(pieces.into_iter().map(|piece| Face { loops: vec![piece], from, new: true }));
        made
    }

    /// `edges` cut in their middles; then the faces `cuts` allows cut between
    /// the middles on them, from their own middle if every side was cut.
    fn subdivide(&mut self, edges: &BTreeSet<[u32; 2]>, cuts: impl Fn(usize) -> bool) -> Vec<[u32; 2]> {
        let middles: HashSet<u32> = edges.iter().map(|&edge| self.split_edge(edge)).collect();
        let mut made = Vec::new();
        for face in (0..self.faces.len()).filter(|&face| cuts(face)) {
            let [outline] = &self.faces[face].loops[..] else { continue };
            let on = outline.iter().filter(|p| middles.contains(p)).count();
            if on > 1 {
                let whole = on * 2 == outline.len() && on > 3;
                made.extend(self.cut(face, &middles, whole));
            }
        }
        made
    }

    /// The mesh as edited, and where each point went. Left bent, a face is
    /// split into triangles.
    fn finish(self, solid: bool) -> Result<(MeshData, Vec<u32>), MeshEditProblem> {
        let Self { was, positions, alive, faces, wires, edges, .. } = self;
        let mut to = vec![NONE; positions.len()];
        let kept: Vec<u32> = (0..positions.len() as u32).filter(|&p| alive[p as usize]).collect();
        for (new, &old) in kept.iter().enumerate() {
            to[old as usize] = new as u32;
        }
        if kept.is_empty() || (!was.edges.is_empty() && faces.is_empty() && wires.is_empty()) || (!was.faces.is_empty() && faces.is_empty()) {
            return Err(MeshEditProblem::Nothing);
        }
        let loops: Vec<Vec<Vec<u32>>> =
            faces.iter().map(|face| face.loops.iter().map(|ring| ring.iter().map(|&p| to[p as usize]).collect()).collect()).collect();
        let placed: Vec<Vec3> = kept.iter().map(|&p| positions[p as usize]).collect();
        let mut mesh = MeshData::from_loops(placed, &loops)?;
        if !wires.is_empty() {
            let own = (0..mesh.edges.len() as u32).filter_map(|edge| mesh.edges.ends(edge));
            let all: Vec<[u32; 2]> = own.chain(wires.iter().map(|wire| wire.map(|p| to[p as usize]))).collect();
            mesh.edges = EdgeTopology::from_pairs(&all);
        }

        let gathered = |from: &Channels, picks: Vec<u32>| Channels::gathered(&[from], &picks.into_iter().map(|at| (0, at)).collect::<Vec<_>>());
        // (A new point's number is past the old ones': it has the defaults.)
        mesh.points.channels = gathered(&was.points.channels, kept.clone());
        let edge_was = |edge: u32| {
            let [a, b] = mesh.edges.ends(edge)?.map(|p| kept[p as usize]);
            edges.get(&pair(a, b)).copied()
        };
        let edges_were = (0..mesh.edges.len() as u32).map(|edge| edge_was(edge).unwrap_or(NONE)).collect();
        mesh.edges.channels = gathered(&was.edges.channels, edges_were);
        mesh.faces.channels = gathered(&was.faces.channels, faces.iter().map(|face| face.from).collect());
        if was.faces.has_names() {
            let mut taken: BTreeSet<String> = (0..was.faces.len() as u32).map(|face| was.faces.name(face)).collect();
            let mut fresh = (0..).map(|n| format!("f{n}"));
            let mut name = |face: &Face| {
                let fresh = face.new.then(|| fresh.by_ref().find(|name| taken.insert(name.clone()))).flatten();
                fresh.unwrap_or_else(|| was.faces.name(face.from))
            };
            mesh.faces.set_names(faces.iter().map(&mut name).collect::<Vec<_>>());
        }

        let mesh = if solid {
            let shape = mesh.view()?.shape().ok_or(MeshEditProblem::Pinched)?;
            let (shape, split) = shape.settled().map_err(MeshEditProblem::NotSolid)?;
            mesh.reshaped(&shape, &split)?
        } else {
            mesh.moved([]).ok_or(MeshEditProblem::Nothing)?
        };
        Ok((mesh, to))
    }

    /// Finished, with these edges, points (the edges' ends too) and faces to select.
    fn done(self, solid: bool, edges: Vec<[u32; 2]>, points: Vec<u32>, faces: Vec<u32>) -> Edited {
        let was = self.was;
        let (mesh, to) = self.finish(solid)?;
        let edges: Vec<[u32; 2]> = edges.into_iter().map(|[a, b]| pair(to[a as usize], to[b as usize])).collect();
        let points: BTreeSet<u32> = points.into_iter().map(|p| to[p as usize]).chain(edges.iter().flatten().copied()).collect();
        let points = points.into_iter().collect();
        Ok(MeshEdit { mesh, points, edges, faces: faces.into_iter().map(|face| was.faces.name(face)).collect() })
    }

    /// A face's outline without its holes (none: it has some, or no such face).
    fn outline(&self, face: u32) -> Option<&Vec<u32>> {
        match &self.faces.get(face as usize)?.loops[..] {
            [outline] => Some(outline),
            _ => None,
        }
    }

    /// A point left out of every loop it's straight on the way in, if it's
    /// nowhere else.
    fn straighten(&mut self, point: u32) {
        if self.wires.iter().flatten().any(|&p| p == point) {
            return;
        }
        let mut beside = BTreeSet::new();
        for ring in self.faces.iter().flat_map(|face| &face.loops) {
            for (i, _) in ring.iter().enumerate().filter(|(_, p)| **p == point) {
                let (before, after) = (ring[(i + ring.len() - 1) % ring.len()], ring[(i + 1) % ring.len()]);
                beside.extend([before, after]);
                if ring.len() < 4 || !self.straight(before, point, after) {
                    return;
                }
            }
        }
        if beside.len() != 2 {
            return;
        }
        for ring in self.faces.iter_mut().flat_map(|face| &mut face.loops) {
            ring.retain(|&p| p != point);
        }
        let [a, b] = [*beside.first().unwrap_or(&point), *beside.last().unwrap_or(&point)];
        if let Some(was) = self.edges.get(&pair(a, point)).copied() {
            self.edges.entry([a, b]).or_insert(was);
        }
        self.alive[point as usize] = false;
    }

    /// Whether `b` is on the straight way from `a` to `c`.
    fn straight(&self, a: u32, b: u32, c: u32) -> bool {
        let (a, b, c) = (self.at(a), self.at(b), self.at(c));
        let along = (c - a).normalize_or_zero();
        let t = (b - a).dot(along);
        t > 0.0 && t < a.distance(c) && (b - a).distance(along * t) <= self.tolerance
    }
}

/// Where `point` is in `ring`.
fn place_in(ring: &[u32], point: u32) -> usize {
    ring.iter().position(|&p| p == point).unwrap_or(0)
}

/// A polygon's area vector: its normal, twice its area long.
fn area(points: &[DVec3]) -> DVec3 {
    let first = points.first().copied().unwrap_or_default();
    points.iter().enumerate().map(|(i, &a)| (a - first).cross(points[(i + 1) % points.len()] - first)).sum()
}

/// Whether `centre` sees every side of a polygon from inside.
fn sees_all(centre: DVec3, points: &[DVec3]) -> bool {
    let normal = area(points);
    let least = normal.length() * 1e-6;
    let normal = normal.normalize_or_zero();
    points.iter().enumerate().all(|(i, &a)| (a - centre).cross(points[(i + 1) % points.len()] - centre).dot(normal) > least)
}

/// Whether the straight way from corner `a` to corner `b` cuts a polygon in
/// two: inside it all along, past no other corner, some area on each side.
fn can_cut(points: &[DVec3], a: usize, b: usize) -> bool {
    let normal = area(points);
    let whole = normal.length();
    let normal = normal.normalize_or_zero();
    if normal == DVec3::ZERO || a == b {
        return false;
    }
    let (x, y) = normal.any_orthonormal_pair();
    let flat: Vec<DVec2> = points.iter().map(|p| DVec2::new((p - points[0]).dot(x), (p - points[0]).dot(y))).collect();
    // (x, y, normal: right-handed or not, only whether signs differ matters.)
    let turn = |a: DVec2, b: DVec2, c: DVec2| (b - a).perp_dot(c - a);
    let (from, to) = (flat[a], flat[b]);
    let least = whole * 1e-7;
    let n = flat.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let (p, q) = (flat[i], flat[j]);
        // A corner on the way.
        if i != a && i != b && turn(from, to, p).abs() <= least && (p - from).dot(to - from) > 0.0 && (p - to).dot(from - to) > 0.0 {
            return false;
        }
        if [i, j].iter().any(|k| *k == a || *k == b) {
            continue;
        }
        if turn(from, to, p) * turn(from, to, q) < 0.0 && turn(p, q, from) * turn(p, q, to) < 0.0 {
            return false;
        }
    }
    // Its middle inside (crossings of a ray from it).
    let middle = from.midpoint(to);
    let crossings = (0..n).filter(|&i| {
        let (p, q) = (flat[i], flat[(i + 1) % n]);
        (p.y > middle.y) != (q.y > middle.y) && middle.x < (q.x - p.x) * (middle.y - p.y) / (q.y - p.y) + p.x
    });
    if crossings.count() % 2 == 0 {
        return false;
    }
    let side = |from: usize, to: usize| -> f64 {
        let length = (to + n - from) % n;
        let piece: Vec<DVec3> = (0..=length).map(|k| points[(from + k) % n]).collect();
        area(&piece).dot(normal)
    };
    side(a, b) > least && side(b, a) > least
}

impl MeshData {
    /// The selected edges cut in their middles, and each face with two or
    /// more of them cut between those: two sides, from one to the other; all
    /// of four or more, from its middle to each. A selected face is cut from
    /// its middle to each side's (a triangle into four); a side already in
    /// pieces is cut where they meet nearest its middle.
    pub fn subdivided(&self, selection: &MeshSelection, solid: bool) -> Edited {
        let mut editing = Editing::new(self)?;
        let mut made = Vec::new();
        for &face in &selection.faces {
            let Some(outline) = editing.outline(face).cloned() else { continue };
            let n = outline.len();
            let corners: Vec<usize> = (0..n).filter(|&i| !editing.straight(outline[(i + n - 1) % n], outline[i], outline[(i + 1) % n])).collect();
            let mut marks = HashSet::new();
            for (k, &from) in corners.iter().enumerate() {
                let to = corners[(k + 1) % corners.len()];
                let length = (to + n - from) % n;
                if length == 1 {
                    marks.insert(editing.split_edge(pair(outline[from], outline[to])));
                    continue;
                }
                let middle = editing.at(outline[from]).midpoint(editing.at(outline[to]));
                let far = |p: &u32| editing.at(*p).distance(middle);
                let between = (1..length).map(|step| outline[(from + step) % n]);
                marks.extend(between.min_by(|a, b| far(a).total_cmp(&far(b))));
            }
            made.extend(editing.cut(face as usize, &marks, marks.len() > 3));
        }
        let edges = editing.selected_edges(selection);
        if edges.is_empty() && made.is_empty() {
            return Err(MeshEditProblem::NoEdge);
        }
        made.extend(editing.subdivide(&edges, |_| true));
        let faces = selection.faces.clone();
        editing.done(solid, made, Vec::new(), faces)
    }

    /// Every selected edge cut in its middle, and so the edge across each
    /// four-sided face from it, and across the next, until they're back
    /// where they began or a face isn't four-sided: a ring of faces, each
    /// cut in two.
    pub fn loop_cut(&self, selection: &MeshSelection, solid: bool) -> Edited {
        let mut editing = Editing::new(self)?;
        let chosen = editing.selected_edges(selection);
        if chosen.is_empty() {
            return Err(MeshEditProblem::NoEdge);
        }
        let sides = editing.sides();
        let (mut edges, mut crossed) = (BTreeSet::new(), HashSet::new());
        for &[a, b] in &chosen {
            for mut side in [(a, b), (b, a)] {
                while let Some(&face) = sides.get(&side) {
                    let Some([p, q, r, s]) = editing.outline(face as u32).and_then(|ring| <[u32; 4]>::try_from(&ring[..]).ok()) else { break };
                    // The side across, as the next face has it.
                    let across = match side.0 {
                        from if from == p => (s, r),
                        from if from == q => (p, s),
                        from if from == r => (q, p),
                        _ => (r, q),
                    };
                    crossed.insert(face);
                    edges.insert(pair(side.0, side.1));
                    if !edges.insert(pair(across.0, across.1)) {
                        break;
                    }
                    side = across;
                }
            }
        }
        if crossed.is_empty() {
            return Err(MeshEditProblem::NoRing);
        }
        let made = editing.subdivide(&edges, |face| crossed.contains(&face));
        editing.done(solid, made, Vec::new(), Vec::new())
    }

    /// A new point past each selected one, joined to it by an edge of no face:
    /// as far again the way its edges came (nothing came: 1 along x). How
    /// lines are drawn, point by point.
    pub fn extended(&self, selection: &MeshSelection, solid: bool) -> Edited {
        if solid {
            return Err(MeshEditProblem::NotSolid(MeshProblem::Open));
        }
        let mut editing = Editing::new(self)?;
        let points = editing.selected_points(selection);
        if points.is_empty() {
            return Err(MeshEditProblem::NoPoint);
        }
        let mut made = Vec::new();
        for point in points {
            let at = editing.at(point);
            // (By number, not in the map's order: sums are rounded.)
            let beside: BTreeSet<u32> = editing.edges.keys().filter(|ends| ends.contains(&point)).flatten().copied().filter(|&p| p != point).collect();
            let ways: Vec<DVec3> = beside.iter().map(|&p| at - editing.at(p)).collect();
            let far = ways.iter().map(|way| way.length()).reduce(f64::max).filter(|&far| far > 0.0).unwrap_or(1.0);
            let way = ways.iter().sum::<DVec3>().try_normalize().unwrap_or(DVec3::X);
            let new = editing.add(at + way * far);
            editing.wires.push([point, new]);
            made.push(new);
        }
        editing.done(solid, Vec::new(), made, Vec::new())
    }

    /// Each face with two or more of the selected points (an edge's ends
    /// too), not already joined, cut from one to the next. Two points that no
    /// face has are joined by an edge of none, if it needn't be a solid.
    pub fn connected(&self, selection: &MeshSelection, solid: bool) -> Edited {
        let mut editing = Editing::new(self)?;
        let points: HashSet<u32> = editing.selected_points(selection).into_iter().collect();
        if points.len() < 2 {
            return Err(MeshEditProblem::NoPoints);
        }
        let mut made = Vec::new();
        for face in 0..editing.faces.len() {
            made.extend(editing.cut(face, &points, false));
        }
        if let (true, false, &[a, b]) = (made.is_empty(), solid, &points.iter().copied().collect::<Vec<_>>()[..])
            && !editing.edges.contains_key(&pair(a, b))
            && !editing.faces.iter().any(|face| [a, b].iter().all(|p| face.loops.iter().flatten().any(|q| p == q)))
        {
            editing.wires.push(pair(a, b));
            made.push(pair(a, b));
        }
        if made.is_empty() {
            return Err(MeshEditProblem::NoCut);
        }
        editing.done(solid, made, points.into_iter().collect(), Vec::new())
    }

    /// Each selected face made smaller within itself, its sides as far in
    /// all round, and a face from each side of it to where that was. The one
    /// inside keeps its name; moved off its plane it's an extrusion
    /// ([`extruded`](Self::extruded)).
    pub fn inset(&self, selection: &MeshSelection, solid: bool) -> Edited {
        let mut editing = Editing::new(self)?;
        let faces: Vec<u32> = selection.faces.iter().copied().filter(|&face| (face as usize) < editing.faces.len()).collect();
        if faces.is_empty() {
            return Err(MeshEditProblem::NoFace);
        }
        for &face in &faces {
            let outline = editing.outline(face).cloned().ok_or(MeshEditProblem::NoInset)?;
            let (points, n) = (editing.points(&outline), outline.len());
            let (normal, centre) = (editing.normal(face as usize), points.iter().sum::<DVec3>() / n as f64);
            if !sees_all(centre, &points) {
                return Err(MeshEditProblem::NoInset);
            }
            // Each side's way in, and how far in the middle is from the nearest.
            let inward: Vec<DVec3> = (0..n).map(|i| normal.cross(points[(i + 1) % n] - points[i]).normalize_or_zero()).collect();
            let near = (0..n).map(|i| (centre - points[i]).dot(inward[i])).fold(f64::INFINITY, f64::min);
            let corner = |i: usize| {
                let (before, after) = (inward[(i + n - 1) % n], inward[i]);
                points[i] + (before + after) * (near * INSET / (1.0 + before.dot(after)))
            };
            let inside: Vec<DVec3> = (0..n).map(corner).collect();
            let turned = (0..n).any(|i| (inside[(i + 1) % n] - inside[i]).dot(points[(i + 1) % n] - points[i]) <= 0.0);
            if turned || inside.iter().any(|p| !p.is_finite()) || !sees_all(centre, &inside) {
                return Err(MeshEditProblem::NoInset);
            }
            let inside: Vec<u32> = inside.into_iter().map(|p| editing.add(p)).collect();
            let from = editing.faces[face as usize].from;
            for i in 0..n {
                let j = (i + 1) % n;
                editing.faces.push(Face { loops: vec![vec![outline[i], outline[j], inside[j], inside[i]]], from, new: true });
            }
            editing.faces[face as usize].loops = vec![inside];
        }
        editing.done(solid, Vec::new(), Vec::new(), faces)
    }

    /// The selected points (an edge's ends too) made one, in their middle:
    /// the edges between them and the faces left without area go.
    pub fn merged(&self, selection: &MeshSelection, solid: bool) -> Edited {
        let mut editing = Editing::new(self)?;
        let points = editing.selected_points(selection);
        let Some(&one) = points.first().filter(|_| points.len() > 1) else { return Err(MeshEditProblem::NoPoints) };
        let middle = points.iter().map(|&p| editing.at(p)).sum::<DVec3>() / points.len() as f64;
        editing.positions[one as usize] = middle.as_vec3();
        for &point in points.iter().skip(1) {
            editing.alive[point as usize] = false;
        }
        let to = |p: u32| if points.contains(&p) { one } else { p };
        let mut pinched = false;
        for face in &mut editing.faces {
            let outline_gone = |ring: &Vec<u32>| ring.len() < 3;
            for ring in &mut face.loops {
                ring.iter_mut().for_each(|p| *p = to(*p));
                ring.dedup();
                while ring.len() > 1 && ring.first() == ring.last() {
                    ring.pop();
                }
                pinched |= ring.len() > 2 && ring.iter().collect::<HashSet<_>>().len() != ring.len();
            }
            if face.loops.first().is_some_and(outline_gone) {
                face.loops.clear();
            }
            face.loops.retain(|ring| !outline_gone(ring));
        }
        if pinched {
            return Err(MeshEditProblem::Pinched);
        }
        editing.faces.retain(|face| !face.loops.is_empty());
        let (mut seen, sides) = (HashSet::new(), editing.sides());
        editing.wires.iter_mut().for_each(|wire| *wire = wire.map(to));
        // (One along a face's side now is that side.)
        editing.wires.retain(|&[a, b]| a != b && seen.insert(pair(a, b)) && !sides.contains_key(&(a, b)) && !sides.contains_key(&(b, a)));
        let mut were: Vec<([u32; 2], u32)> = editing.edges.drain().map(|([a, b], was)| (pair(to(a), to(b)), was)).collect();
        // (Two made one: the lower number's channels, whatever the map's order.)
        were.sort_unstable_by_key(|&(_, was)| std::cmp::Reverse(was));
        editing.edges = were.into_iter().collect();
        editing.done(solid, Vec::new(), vec![one], Vec::new())
    }

    /// The selected edges between two faces in one plane taken away, the
    /// faces one (the lower number's name and channels), and the points
    /// left straight on the way between two others. A selected point goes
    /// too, if it's on such a way, or all round it is one plane.
    pub fn dissolved(&self, selection: &MeshSelection, solid: bool) -> Edited {
        let mut editing = Editing::new(self)?;
        let sides = editing.sides();
        let flat = |&[a, b]: &[u32; 2]| match (sides.get(&(a, b)), sides.get(&(b, a))) {
            (Some(&left), Some(&right)) if left != right && editing.coplanar(left, right) => Some((left, right)),
            _ => None,
        };
        let mut edges = editing.selected_edges(selection);
        for &point in &selection.points {
            let round: Vec<[u32; 2]> = editing.edges.keys().filter(|edge| edge.contains(&point)).copied().collect();
            if round.iter().all(|edge| flat(edge).is_some()) {
                edges.extend(round);
            }
        }
        // The faces that are one, by the lowest.
        let mut group: Vec<usize> = (0..editing.faces.len()).collect();
        for (left, right) in edges.iter().filter_map(flat) {
            let (low, high) = (group[left].min(group[right]), group[left].max(group[right]));
            group.iter_mut().filter(|g| **g == high).for_each(|g| *g = low);
        }
        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (face, &of) in group.iter().enumerate() {
            groups.entry(of).or_default().push(face);
        }
        groups.retain(|_, faces| faces.len() > 1);
        let mut loose: BTreeSet<u32> = editing.selected_points(selection);
        let kept: Vec<u32> = groups.keys().map(|&face| face as u32).collect();
        for (&one, faces) in &groups {
            let normal = editing.normal(one);
            let all: Vec<(u32, u32)> = sides.iter().filter(|(_, face)| faces.contains(face)).map(|(&side, _)| side).collect();
            let inside: HashSet<(u32, u32)> = all.iter().copied().filter(|&(a, b)| sides.get(&(b, a)).is_some_and(|face| faces.contains(face))).collect();
            loose.extend(inside.iter().map(|&(a, _)| a));
            let mut next: BTreeMap<u32, u32> = BTreeMap::new();
            for &(a, b) in all.iter().filter(|side| !inside.contains(side)) {
                if next.insert(a, b).is_some() {
                    return Err(MeshEditProblem::Pinched);
                }
            }
            let (mut outlines, mut holes) = (Vec::new(), Vec::new());
            while let Some((first, mut to)) = next.pop_first() {
                let mut ring = vec![first];
                while to != first {
                    ring.push(to);
                    to = next.remove(&to).ok_or(MeshEditProblem::Pinched)?;
                }
                let out = area(&editing.points(&ring)).dot(normal) > 0.0;
                if out { outlines.push(ring) } else { holes.push(ring) }
            }
            if outlines.len() != 1 || (solid && !holes.is_empty()) {
                return Err(MeshEditProblem::Pinched);
            }
            outlines.append(&mut holes);
            editing.faces[one].loops = outlines;
            faces.iter().filter(|&&face| face != one).for_each(|&face| editing.faces[face].loops.clear());
        }
        let used: HashSet<u32> = editing.faces.iter().flat_map(|face| &face.loops).chain(editing.wires.iter().map(|w| w.to_vec()).collect::<Vec<_>>().iter()).flatten().copied().collect();
        for point in loose {
            if used.contains(&point) {
                editing.straighten(point);
            } else if sides.keys().any(|&(a, _)| a == point) {
                editing.alive[point as usize] = false;
            }
        }
        if groups.is_empty() && editing.alive.iter().all(|&alive| alive) {
            return Err(MeshEditProblem::NotFlat);
        }
        editing.faces.retain(|face| !face.loops.is_empty());
        // Named as they are once the others are gone.
        let names = kept.iter().filter_map(|&kept| editing.faces.iter().position(|face| face.from == kept));
        let names: Vec<u32> = names.map(|face| face as u32).collect();
        let was = self.faces.has_names();
        let mut edit = editing.done(solid, Vec::new(), Vec::new(), if was { kept } else { Vec::new() })?;
        if !was {
            edit.faces = names.into_iter().map(|face| edit.mesh.faces.name(face)).collect();
        }
        Ok(edit)
    }

    /// Whether moving `face` by `offset` is an extrusion: it goes off its
    /// plane, where another face touches it (one of the two a cut made).
    pub fn extrudes(&self, face: u32, offset: Vec3) -> bool {
        let Ok(editing) = Editing::new(self) else { return false };
        let face = face as usize;
        if face >= editing.faces.len() || editing.normal(face).dot(offset.as_dvec3()).abs() <= editing.tolerance.max(offset.length().into()) * 1e-3 {
            return false;
        }
        let of: HashSet<u32> = editing.faces[face].loops.iter().flatten().copied().collect();
        let touches = |other: usize| editing.faces[other].loops.iter().flatten().any(|p| of.contains(p));
        (0..editing.faces.len()).any(|other| other != face && touches(other) && editing.coplanar(face, other))
    }

    /// `face` moved by `offset` away from the faces beside it in its plane,
    /// which stay: walls are made between them, with its channels. Where
    /// it's beside a face in another plane, that one grows or shrinks with
    /// it, in its own plane. None: no such face, or what's left is no mesh
    /// (no solid, if it must be one).
    ///
    /// Every corner other faces in its plane have too is made twice: one
    /// stays, one goes. Two walls, or a wall and a face in another plane,
    /// then meet along the way from one to the other. If an edge went that
    /// way already (beside a face extruded before), every face along it has
    /// all the points on it, in order.
    pub fn extruded(&self, face: u32, offset: Vec3, solid: bool) -> Option<Self> {
        let mut editing = Editing::new(self).ok()?;
        let (face, offset) = (face as usize, offset.as_dvec3());
        let loops = editing.faces.get(face)?.loops.clone();
        let normal = editing.normal(face);
        let distance = offset.dot(normal);
        let along = offset - normal * distance;
        let sides = editing.sides();
        let flat: HashSet<usize> = (0..editing.faces.len()).filter(|&other| other != face && editing.coplanar(face, other)).collect();
        let shared: HashSet<u32> = flat.iter().flat_map(|&other| &editing.faces[other].loops).flatten().copied().collect();
        let own: HashSet<u32> = loops.iter().flatten().copied().collect();

        /// A corner of the face: where it goes (a point made for it, or itself).
        struct Corner {
            to: u32,
            /// The points that were on the way it goes, and those now: it, and where it was.
            on_way: Vec<u32>,
        }
        let mut corners: HashMap<u32, Corner> = HashMap::new();
        let mut places: Vec<(u32, DVec3)> = Vec::new();
        let mut doubled: Vec<(u32, u32)> = Vec::new();
        for ring in &loops {
            let n = ring.len();
            for (i, &c) in ring.iter().enumerate() {
                let (before, after) = (ring[(i + n - 1) % n], ring[(i + 1) % n]);
                let here = editing.at(c);
                // The faces across its two sides, unless they're in its plane.
                let across = [(c, before), (after, c)].map(|side| sides.get(&side).copied());
                let is_flat = across.map(|other| other.is_some_and(|other| flat.contains(&other)));
                let reaches = |way: &DVec3| way.is_finite() && way.length_squared() < 100.0;
                // Along the one edge that leaves the face here, if there is one.
                let leaving = || {
                    let ends = editing.edges.keys().filter(|edge| edge.contains(&c)).map(|&[a, b]| if a == c { b } else { a });
                    let ways = ends.filter(|end| !own.contains(end)).map(|end| {
                        let way = (editing.at(end) - here).normalize_or_zero();
                        way / way.dot(normal)
                    });
                    let ways: Vec<DVec3> = ways.filter(reaches).collect();
                    ways.first().copied().filter(|first| ways.iter().all(|way| way.abs_diff_eq(*first, 1e-3)))
                };
                let way = match (is_flat, across) {
                    ([true, true], _) => normal,
                    // In the plane of the face across, and of the wall.
                    ([true, false], [_, Some(other)]) | ([false, true], [Some(other), _]) => {
                        let t = (editing.at(if is_flat[0] { before } else { after }) - here).normalize_or_zero();
                        let out = editing.normal(other);
                        Some(normal - t * (normal.dot(out) / t.dot(out))).filter(reaches).unwrap_or(normal)
                    }
                    // Where a side is only cut in two: in the plane across it.
                    ([false, false], [Some(one), Some(other)]) if one == other => {
                        let m = (editing.at(after) - editing.at(before)).cross(normal).normalize_or_zero();
                        let out = editing.normal(one);
                        Some(normal - m * (normal.dot(out) / m.dot(out))).filter(reaches).unwrap_or(normal)
                    }
                    _ => leaving().unwrap_or(normal),
                };
                let there = here + way * distance + along;
                if !shared.contains(&c) {
                    places.push((c, there));
                    corners.insert(c, Corner { to: c, on_way: Vec::new() });
                    continue;
                }
                let to = editing.add(there);
                doubled.push((c, to));
                corners.insert(c, Corner { to, on_way: vec![c, to] });
            }
        }

        // The faces across its sides follow the corners made twice.
        for ring in &loops {
            let n = ring.len();
            for (i, &a) in ring.iter().enumerate() {
                let b = ring[(i + 1) % n];
                let Some(&other) = sides.get(&(b, a)).filter(|other| !flat.contains(other) && **other != face) else { continue };
                for (c, next) in [(a, b), (b, a)] {
                    let Some(corner) = corners.get_mut(&c).filter(|corner| corner.to != c) else { continue };
                    let way = (editing.positions[corner.to as usize] - editing.positions[c as usize]).as_dvec3().normalize_or_zero();
                    for ring in &mut editing.faces[other].loops {
                        let m = ring.len();
                        // (`next` may have been doubled already: what's now there.)
                        let Some(at) = (0..m).find(|&k| {
                            let there = |p: u32| p == next || doubled.contains(&(next, p));
                            ring[k] == c && if c == a { there(ring[(k + m - 1) % m]) } else { there(ring[(k + 1) % m]) }
                        }) else {
                            continue;
                        };
                        let far = if c == a { ring[(at + 1) % m] } else { ring[(at + m - 1) % m] };
                        let to_far = (editing.positions[far as usize] - editing.positions[c as usize]).as_dvec3();
                        if to_far.normalize_or_zero().dot(way) > 1.0 - 1e-6 {
                            // Its other side goes that way: it's from there now.
                            ring[at] = corner.to;
                            corner.on_way.push(far);
                        } else {
                            ring.insert(if c == a { at } else { at + 1 }, corner.to);
                        }
                    }
                }
            }
        }

        // A wall from each side in common with a face in its plane.
        let from = editing.faces[face].from;
        let to = |p: u32| corners.get(&p).map_or(p, |corner| corner.to);
        let mut walls = Vec::new();
        for ring in &loops {
            for (i, &a) in ring.iter().enumerate() {
                let b = ring[(i + 1) % ring.len()];
                if sides.get(&(b, a)).is_some_and(|other| flat.contains(other)) {
                    walls.push(Face { loops: vec![vec![a, b, to(b), to(a)]], from, new: true });
                }
            }
        }
        editing.faces[face].loops = loops.iter().map(|ring| ring.iter().map(|&p| to(p)).collect()).collect();
        editing.faces.extend(walls);
        for (point, there) in places {
            editing.positions[point as usize] = there.as_vec3();
        }

        // Every face along a corner's way has all the points on it.
        for (c, corner) in corners.iter().filter(|(_, corner)| corner.on_way.len() > 2) {
            let start = editing.at(*c);
            let way = (editing.at(corner.to) - start).normalize_or_zero();
            let mut on: Vec<(f64, u32)> = corner.on_way.iter().map(|&p| ((editing.at(p) - start).dot(way), p)).collect();
            on.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            on.dedup_by_key(|(_, p)| *p);
            // (Two in one place: a side would have no length.)
            if on.windows(2).any(|two| two[1].0 - two[0].0 <= editing.tolerance) {
                return None;
            }
            let order = |p: u32| on.iter().position(|&(_, q)| q == p);
            for ring in editing.faces.iter_mut().flat_map(|face| &mut face.loops) {
                let mut out = Vec::with_capacity(ring.len());
                for (i, &a) in ring.iter().enumerate() {
                    out.push(a);
                    if let (Some(a), Some(b)) = (order(a), order(ring[(i + 1) % ring.len()])) {
                        let between = on.get(a.min(b) + 1..a.max(b)).unwrap_or_default().iter().map(|&(_, p)| p);
                        if a < b { out.extend(between) } else { out.extend(between.rev()) }
                    }
                }
                *ring = out;
            }
        }
        let finite = editing.positions.iter().all(|p| p.is_finite());
        let (mesh, _) = finite.then(|| editing.finish(solid))?.ok()?;
        // (Nothing of it left without area, though it needn't be a solid.)
        let view = mesh.view().ok()?;
        let has_area = |face: u32| {
            let outline = mesh.faces.loops(face).first().into_iter().flat_map(|&half| view.round(half)).filter_map(|half| view.from(half));
            let points: Vec<DVec3> = outline.map(|p| mesh.points.positions[p as usize].as_dvec3()).collect();
            area(&points).length() > 1e-10
        };
        (0..mesh.faces.len() as u32).all(has_area).then_some(mesh)
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat4, Vec3};

    use super::*;
    use crate::{BRUSH, CsgOp, CsgPrimitive, CsgSolid, MeshShape, PrimitiveShape};

    fn cube(size: f32) -> MeshData {
        PrimitiveShape::Box { size: Vec3::splat(size) }.to_mesh().data().unwrap()
    }

    fn shape(mesh: &MeshData) -> MeshShape {
        mesh.view().unwrap().shape().unwrap()
    }

    fn face(mesh: &MeshData, name: &str) -> u32 {
        mesh.faces.find(name).unwrap_or_else(|| panic!("no face {name}"))
    }

    fn point(mesh: &MeshData, at: [f32; 3]) -> u32 {
        let near = |p: &Vec3| p.abs_diff_eq(at.into(), 1e-4);
        mesh.points.positions.iter().position(near).unwrap_or_else(|| panic!("no point at {at:?}: {:?}", mesh.points.positions)) as u32
    }

    fn edge(mesh: &MeshData, a: [f32; 3], b: [f32; 3]) -> [u32; 2] {
        pair(point(mesh, a), point(mesh, b))
    }

    fn edges(edges: &[[u32; 2]]) -> MeshSelection {
        MeshSelection { edges: edges.to_vec(), ..Default::default() }
    }

    fn points(points: &[u32]) -> MeshSelection {
        MeshSelection { points: points.to_vec(), ..Default::default() }
    }

    fn faces(faces: &[u32]) -> MeshSelection {
        MeshSelection { faces: faces.to_vec(), ..Default::default() }
    }

    /// A solid, closed through the CSG too, its faces' number and its volume.
    fn solid(mesh: &MeshData) -> (usize, f32) {
        let shape = shape(mesh);
        assert_eq!(shape.check(), Ok(()), "{shape:?}");
        assert!(mesh.view().unwrap().is_closed());
        let volume = shape.volume() as f32;
        let piece = CsgPrimitive { id: 1, shape: PrimitiveShape::Mesh(shape), transform: Mat4::IDENTITY, op: CsgOp::Union };
        let built = CsgSolid::build(&[piece], 0.0).mesh().unwrap();
        assert!(built.view().unwrap().is_closed(), "open once composed");
        (mesh.faces.len(), volume)
    }

    /// A box of 2, its top cut in two across its left and right (x) sides.
    fn cut_top() -> MeshData {
        let mesh = cube(2.0);
        let sides = [edge(&mesh, [-1.0, 1.0, 1.0], [1.0, 1.0, 1.0]), edge(&mesh, [-1.0, 1.0, -1.0], [1.0, 1.0, -1.0])];
        let edit = mesh.subdivided(&edges(&sides), true).unwrap();
        assert_eq!(edit.edges, [edge(&edit.mesh, [0.0, 1.0, 1.0], [0.0, 1.0, -1.0])], "the cut, selected");
        edit.mesh
    }

    #[test]
    fn two_edges_cut_the_face_between_them() {
        let mut mesh = cube(2.0);
        let top = face(&mesh, "top");
        mesh.faces.channels.set(BRUSH, (0..6).map(|f| if f == top { 7u32 } else { 0 }).collect::<Vec<_>>());
        let sides = [edge(&mesh, [-1.0, 1.0, 1.0], [1.0, 1.0, 1.0]), edge(&mesh, [-1.0, 1.0, -1.0], [1.0, 1.0, -1.0])];
        let cut = mesh.subdivided(&edges(&sides), true).unwrap().mesh;
        assert_eq!(solid(&cut), (7, 8.0));
        let brushes = cut.faces.channels.get::<u32>(BRUSH).unwrap();
        assert_eq!(brushes.iter().filter(|b| **b == 7).count(), 2, "both halves have the top's brush");
        assert_eq!((brushes[face(&cut, "top") as usize], brushes[face(&cut, "f0") as usize]), (7, 7));
        // Two sides beside each other: a corner cut off.
        let beside = [sides[0], edge(&mesh, [1.0, 1.0, 1.0], [1.0, 1.0, -1.0])];
        let corner = mesh.subdivided(&edges(&beside), true).unwrap().mesh;
        assert_eq!(solid(&corner), (7, 8.0));
        // One: a point in its middle, no face cut. All four: four faces; a face selected, the same.
        assert_eq!(solid(&mesh.subdivided(&edges(&sides[..1]), true).unwrap().mesh), (6, 8.0));
        let round = mesh.view().unwrap().half_edges(top).map(|h| mesh.edges.ends(h / 2).unwrap()).collect::<Vec<_>>();
        let quarters = mesh.subdivided(&edges(&round), true).unwrap().mesh;
        assert_eq!(solid(&quarters), (9, 8.0));
        assert_eq!(solid(&mesh.subdivided(&faces(&[top]), true).unwrap().mesh), (9, 8.0));
        // A half again: its side in two already is cut where it was.
        let again = cut.subdivided(&faces(&[face(&cut, "front")]), true).unwrap().mesh;
        assert_eq!((solid(&again).0, again.points.positions.len()), (10, 8 + 2 + 3 + 1));
        assert_eq!(mesh.subdivided(&MeshSelection::default(), true), Err(MeshEditProblem::NoEdge));
    }

    #[test]
    fn half_a_face_moved_is_extruded() {
        let mesh = cut_top();
        let top = face(&mesh, "top");
        let up = Vec3::Y * 0.5;
        assert!(mesh.extrudes(top, up) && !mesh.extrudes(top, Vec3::X) && !mesh.extrudes(top, Vec3::ZERO));
        assert!(!mesh.extrudes(face(&mesh, "left"), Vec3::NEG_X), "nothing in its plane");
        let raised = mesh.extruded(top, up, true).unwrap();
        let (count, volume) = solid(&raised);
        assert_eq!(count, 8, "a wall");
        assert!((volume - 9.0).abs() < 1e-5, "{volume}");
        let lowered = mesh.extruded(top, -up, true).unwrap();
        assert_eq!(solid(&lowered), (8, 7.0));
        // The other half beside it: to less than it, to more; not to just as high.
        for (by, volume) in [(0.25, 9.5), (1.0, 11.0), (-0.5, 8.0)] {
            assert!(!raised.extrudes(face(&raised, "f0"), Vec3::Y * by), "nothing in its plane now");
            let pushed = shape(&raised).push(face(&raised, "f0") as usize, by).unwrap().0;
            assert!((pushed.volume() - volume).abs() < 1e-4, "{by}: {}", pushed.volume());
        }
        // Right down through the bottom: no solid.
        assert!(mesh.extruded(top, Vec3::NEG_Y * 2.5, true).is_none());
        // Moved sideways too, off its walls' planes: a solid still.
        assert!(solid(&mesh.extruded(top, Vec3::new(0.1, 0.5, 0.2), true).unwrap()).1 > 8.5);
    }

    #[test]
    fn quarters_are_extruded_one_after_another() {
        let mesh = cube(2.0);
        let quarters = mesh.subdivided(&faces(&[face(&mesh, "top")]), true).unwrap().mesh;
        let tops = ["top", "f0", "f1", "f2"];
        // Every order of heights, each corner shared by walls going as far or further.
        for heights in [[0.5, 0.25, 1.0, 0.75], [0.5, 1.0, 0.25, -0.5], [1.0, 0.5, 0.75, 0.25], [-0.5, -0.25, -1.0, 0.5], [0.25, 0.5, -0.25, 1.0]] {
            let mut now = quarters.clone();
            let mut volume = 8.0;
            for (name, height) in tops.iter().zip(heights) {
                let (quarter, offset) = (face(&now, name), Vec3::Y * height);
                now = if now.extrudes(quarter, offset) {
                    now.extruded(quarter, offset, true).unwrap_or_else(|| panic!("{heights:?}: {name}"))
                } else {
                    let (shape, made) = shape(&now).push(quarter as usize, height).unwrap_or_else(|| panic!("{heights:?}: {name} pushed"));
                    now.reshaped(&shape, &made).unwrap()
                };
                volume += height;
                let is = solid(&now).1;
                assert!((is - volume).abs() < 1e-4, "{heights:?}: {name}: {is}, not {volume}");
            }
        }
        // Two that only touch at the middle, then one between them as high: refused, not broken.
        let one = quarters.extruded(face(&quarters, "top"), Vec3::Y * 0.5, true).unwrap();
        let level = one.extruded(face(&one, "f0"), Vec3::Y * 0.5, true);
        assert!(level.is_none());
    }

    #[test]
    fn beside_a_slope_a_half_stays_in_its_plane() {
        // A wedge's slope cut from side to side, and its bottom.
        let wedge = PrimitiveShape::Wedge { size: Vec3::splat(2.0) }.to_mesh().data().unwrap();
        for name in ["slope", "bottom", "back"] {
            let of = face(&wedge, name);
            let view = wedge.view().unwrap();
            let round: Vec<u32> = view.half_edges(of).collect();
            for start in [0, 1] {
                let sides = [round[start], round[start + 2]].map(|half| wedge.edges.ends(half / 2).unwrap());
                let cut = wedge.subdivided(&edges(&sides), true).unwrap().mesh;
                let (count, volume) = solid(&cut);
                let normal = shape(&cut).face_frame(face(&cut, name) as usize).unwrap().1;
                for by in [0.3, -0.3] {
                    let made = cut.extruded(face(&cut, name), normal * by, true).unwrap_or_else(|| panic!("{name} {start} {by}"));
                    let (now, is) = solid(&made);
                    assert_eq!(now, count + 1, "{name} {start} {by}: one wall, nothing bent");
                    assert!((is > volume) == (by > 0.0), "{name} {start} {by}");
                }
            }
        }
    }

    #[test]
    fn a_slope_with_points_on_its_sides_is_pushed_flat() {
        let wedge = PrimitiveShape::Wedge { size: Vec3::splat(2.0) }.to_mesh().data().unwrap();
        let round: Vec<[u32; 2]> = wedge.view().unwrap().half_edges(face(&wedge, "slope")).map(|h| wedge.edges.ends(h / 2).unwrap()).collect();
        let mut mesh = wedge.clone();
        for side in round {
            mesh = mesh.subdivided(&edges(&[side]), true).unwrap().mesh;
        }
        assert_eq!(mesh.faces.len(), 5, "points alone");
        let (pushed, split) = shape(&mesh).push(face(&mesh, "slope") as usize, 0.3).unwrap();
        assert!(split.is_empty() && pushed.faces.len() == 5, "{split:?}");
    }

    #[test]
    fn an_edge_is_cut_all_the_way_round() {
        let mesh = cube(2.0);
        let along = edge(&mesh, [-1.0, 1.0, 1.0], [1.0, 1.0, 1.0]);
        let edit = mesh.loop_cut(&edges(&[along]), true).unwrap();
        assert_eq!((solid(&edit.mesh), edit.edges.len()), ((10, 8.0), 4));
        assert!(edit.points.iter().all(|&p| edit.mesh.points.positions[p as usize].x == 0.0));
        // Across it: through both halves of each side, and the two ends.
        let again = edit.mesh.loop_cut(&edges(&edit.edges[..1]), true).unwrap();
        assert_eq!(solid(&again.mesh), (16, 8.0));
        // A wedge's: up to its three-sided ends.
        let wedge = PrimitiveShape::Wedge { size: Vec3::splat(2.0) }.to_mesh().data().unwrap();
        let all: Vec<[u32; 2]> = (0..wedge.edges.len() as u32).map(|e| wedge.edges.ends(e).unwrap()).collect();
        for one in all {
            let _ = solid(&wedge.loop_cut(&edges(&[one]), true).unwrap().mesh);
        }
    }

    #[test]
    fn points_are_connected_merged_and_dissolved() {
        let mesh = cube(2.0);
        let across = points(&[point(&mesh, [-1.0, 1.0, 1.0]), point(&mesh, [1.0, 1.0, -1.0])]);
        let cut = mesh.connected(&across, true).unwrap();
        assert_eq!((solid(&cut.mesh), cut.edges.len()), ((7, 8.0), 1));
        let side = points(&[point(&mesh, [-1.0, 1.0, 1.0]), point(&mesh, [1.0, 1.0, 1.0])]);
        assert_eq!(mesh.connected(&side, true), Err(MeshEditProblem::NoCut), "joined already");
        // Dissolved, the cut, and the cut of a subdivision with its points, are gone.
        assert_eq!(cut.mesh.dissolved(&edges(&cut.edges), true).unwrap().mesh.points, mesh.points);
        let top = cut_top();
        let back = top.dissolved(&edges(&[edge(&top, [0.0, 1.0, 1.0], [0.0, 1.0, -1.0])]), true).unwrap();
        assert_eq!((solid(&back.mesh), &back.faces[..]), ((6, 8.0), &["top".to_owned()][..]));
        assert_eq!(back.mesh.points, mesh.points);
        // The middle of a face in quarters: whole again, the sides' points still there.
        let quarters = mesh.subdivided(&faces(&[face(&mesh, "top")]), true).unwrap().mesh;
        let whole = quarters.dissolved(&points(&[point(&quarters, [0.0, 1.0, 0.0])]), true).unwrap().mesh;
        assert_eq!(solid(&whole), (6, 8.0));
        assert_eq!(mesh.dissolved(&edges(&[edge(&mesh, [-1.0, 1.0, 1.0], [1.0, 1.0, 1.0])]), true), Err(MeshEditProblem::NotFlat));
        // An inset's outside: a hole, no CSG piece's.
        let inset = mesh.inset(&faces(&[face(&mesh, "top")]), true).unwrap().mesh;
        let ring: Vec<u32> = ["f0", "f1", "f2", "f3"].iter().flat_map(|f| {
            let view = inset.view().unwrap();
            view.half_edges(face(&inset, f)).filter(|&h| ["f0", "f1", "f2", "f3"].contains(&&*inset.faces.name(view.face(h ^ 1).unwrap()))).collect::<Vec<_>>()
        }).collect();
        let ring: Vec<[u32; 2]> = ring.into_iter().map(|h| inset.edges.ends(h / 2).unwrap()).collect();
        assert_eq!(inset.dissolved(&edges(&ring), true), Err(MeshEditProblem::Pinched));
        let holed = inset.dissolved(&edges(&ring), false).unwrap().mesh;
        assert_eq!((holed.faces.len(), holed.faces.loops(face(&holed, "f0")).len()), (7, 2));
        // Two corners made one: two quads become triangles, the other two slant.
        let merged = mesh.merged(&side, true).unwrap();
        assert!(solid(&merged.mesh).1 < 8.0 && merged.mesh.points.positions.len() == 7);
        assert_eq!(merged.points, [point(&merged.mesh, [0.0, 1.0, 1.0])]);
        let all: Vec<u32> = (0..8).collect();
        assert!(mesh.merged(&points(&all), true).is_err() && mesh.merged(&points(&all), false).is_err());
        assert_eq!(mesh.merged(&points(&all[..1]), true), Err(MeshEditProblem::NoPoints));
    }

    #[test]
    fn a_face_inset_is_raised_out_of_its_rim() {
        let mesh = PrimitiveShape::Box { size: Vec3::new(4.0, 1.0, 2.0) }.to_mesh().data().unwrap();
        let edit = mesh.inset(&faces(&[face(&mesh, "top")]), true).unwrap();
        assert_eq!((solid(&edit.mesh), &edit.faces[..]), ((10, 8.0), &["top".to_owned()][..]));
        // As far in on every side.
        let _ = point(&edit.mesh, [1.7, 0.5, 0.7]);
        let raised = edit.mesh.extruded(face(&edit.mesh, "top"), Vec3::Y, true).unwrap();
        let (count, volume) = solid(&raised);
        assert!(count == 14 && (volume - (8.0 + 3.4 * 1.4)).abs() < 1e-4, "{count} {volume}");
    }

    #[test]
    fn meshes_that_are_no_solid_are_edited_too() {
        // A sheet, its faces unnamed, and a line of no face from a corner of it.
        let at = [[-1.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 0.0, -1.0], [-1.0, 0.0, -1.0], [3.0, 0.0, 1.0]].map(Vec3::from);
        let mut sheet = MeshData::from_loops(at.to_vec(), &[vec![vec![0, 1, 2, 3]]]).unwrap();
        let line = EdgeTopology::from_pairs(&(0..4).map(|e| sheet.edges.ends(e).unwrap()).chain([[1, 4]]).collect::<Vec<_>>());
        sheet.edges = line;
        sheet.edges.channels.set(BRUSH, vec![1u32, 2, 3, 4, 5]);
        sheet.points.channels.set(BRUSH, vec![1u32, 2, 3, 4, 5]);
        let cut = sheet.subdivided(&edges(&[[0, 1], [3, 2], [4, 1]]), false).unwrap();
        assert_eq!((cut.mesh.faces.len(), cut.mesh.edges.len(), cut.mesh.faces.has_names()), (2, 9, false));
        let of = |a, b| {
            let (mesh, ends) = (&cut.mesh, edge(&cut.mesh, a, b));
            let at = (0..mesh.edges.len() as u32).find(|&e| mesh.edges.ends(e).is_some_and(|[a, b]| pair(a, b) == ends)).unwrap();
            mesh.edges.channels.get::<u32>(BRUSH).unwrap()[at as usize]
        };
        assert_eq!(of([1.0, 0.0, 1.0], [2.0, 0.0, 1.0]), 5, "half the line, its brush");
        assert_eq!((of([-1.0, 0.0, 1.0], [0.0, 0.0, 1.0]), of([0.0, 0.0, 1.0], [0.0, 0.0, -1.0])), (1, 0));
        assert_eq!(cut.mesh.points.channels.get::<u32>(BRUSH).unwrap()[..6], [1, 2, 3, 4, 5, 0], "a new point has none");
        // Half of it raised: a step, open all round.
        assert!(cut.mesh.extrudes(0, Vec3::Y));
        let step = cut.mesh.extruded(0, Vec3::Y, false).unwrap();
        assert_eq!((step.faces.len(), step.points.positions.len()), (3, 10));
        assert!(!step.view().unwrap().is_closed());
        // Points alone made one; lines with no mesh left aren't.
        let loose = MeshData { points: crate::Points::new(at.to_vec()), ..MeshData::default() };
        assert_eq!(loose.merged(&points(&[0, 1]), false).unwrap().mesh.points.positions.len(), 4);
        assert_eq!(sheet.merged(&points(&[0, 1, 2, 3]), false), Err(MeshEditProblem::Nothing));
    }

    #[test]
    fn edits_one_after_another_leave_a_solid() {
        // Anything, in any order: each edit is refused or leaves a solid.
        let mut seed = 7u64;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % below.max(1)
        };
        let (mut made, mut refused) = ([0; 7], [0; 7]);
        for _ in 0..40 {
            let mut mesh = cube(2.0);
            for _ in 0..8 {
                let mut some_edges = || (0..2).map(|_| mesh.edges.ends(random(mesh.edges.len()) as u32).unwrap()).collect::<Vec<_>>();
                let (two, one) = (edges(&some_edges()), edges(&some_edges()[..1]));
                let any = faces(&[random(mesh.faces.len()) as u32]);
                let tool = random(7);
                let done = match tool {
                    0 => mesh.subdivided(&two, true).ok(),
                    1 => mesh.loop_cut(&one, true).ok(),
                    2 => mesh.inset(&any, true).ok(),
                    3 => mesh.dissolved(&two, true).ok(),
                    4 => mesh.merged(&one, true).ok().filter(|_| random(3) == 0),
                    5 => mesh.subdivided(&any, true).ok(),
                    _ => {
                        let normal = shape(&mesh).face_frame(any.faces[0] as usize).unwrap().1;
                        let by = normal * [0.25, 0.5, -0.25, -0.5][random(4)];
                        let out = mesh.extrudes(any.faces[0], by).then(|| mesh.extruded(any.faces[0], by, true)).flatten();
                        out.map(|mesh| MeshEdit { mesh, points: Vec::new(), edges: Vec::new(), faces: Vec::new() })
                    }
                };
                let Some(edit) = done else {
                    refused[tool] += 1;
                    continue;
                };
                made[tool] += 1;
                mesh = edit.mesh;
                assert_eq!(shape(&mesh).check(), Ok(()));
                assert!(mesh.view().unwrap().is_closed());
                let ends = |e: u32| mesh.edges.ends(e).map(|[a, b]| pair(a, b));
                assert!(edit.edges.iter().all(|edge| (0..mesh.edges.len() as u32).any(|e| ends(e) == Some(*edge))), "the edges said are there");
            }
        }
        println!("made {made:?}, refused {refused:?}");
        assert!(made.iter().all(|&n| n > 5), "{made:?} made, {refused:?} refused");
    }

    #[test]
    fn lines_are_drawn_point_by_point_and_closed() {
        let line = MeshData { edges: EdgeTopology::from_pairs(&[[0, 1]]), points: crate::Points::new(vec![Vec3::ZERO, Vec3::X]), ..Default::default() };
        let more = line.extended(&points(&[1]), false).unwrap();
        assert_eq!((&more.points[..], more.mesh.points.positions[2]), (&[2][..], Vec3::X * 2.0), "as far again");
        let bent = more.mesh.moved([(2, Vec3::new(1.0, 0.0, 1.0))]).unwrap();
        let closed = bent.connected(&points(&[0, 2]), false).unwrap().mesh;
        assert_eq!((closed.edges.len(), closed.faces.len()), (3, 0));
        assert_eq!(closed.connected(&points(&[0, 2]), false), Err(MeshEditProblem::NoCut), "joined already");
        let alone = MeshData { points: crate::Points::new(vec![Vec3::Y]), ..Default::default() };
        let line = alone.extended(&points(&[0]), false).unwrap().mesh;
        assert_eq!((line.points.positions[1], line.edges.len()), (Vec3::new(1.0, 1.0, 0.0), 1));
        assert_eq!(alone.extended(&points(&[]), false), Err(MeshEditProblem::NoPoint));
        assert!(cube(1.0).extended(&points(&[0]), true).is_err(), "no solid");
    }
}
