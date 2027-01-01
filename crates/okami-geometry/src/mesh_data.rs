//! Mesh data (docs/design/data-and-brushes.md §2): points, edges and faces,
//! each plain data of its own with its [`Channels`], and [`MeshRef`], the
//! three read together.
//!
//! Edges are **half-edges**: an edge is two, one each way, and a face is
//! walked by them, on its left. Edge `e`'s are `2e` and `2e + 1`, so a
//! half-edge's twin is `h ^ 1` and its edge `h / 2`: nothing to store, and
//! nothing that could disagree.
//!
//! Every array is an `Arc`: a clone is cheap. The topologies are made whole
//! ([`MeshData::from_loops`], [`EdgeTopology::from_pairs`]), never edited in
//! place.
//!
//! In files (`serde`) an [`EdgeTopology`] is its edges, each its two points,
//! and a [`FaceTopology`] its faces, each the half-edges round it:
//!
//! ```toml
//! [entity.Points]
//! positions = [[0, 0, 0], [1, 0, 0], [0, 1, 0]]
//! [entity.EdgeTopology]
//! edges = [[0, 1], [1, 2], [2, 0]]
//! [entity.FaceTopology]
//! faces = [[0, 2, 4]]          # half-edges: edge 1 is 2 (as written) and 3 (back)
//! names = ["front"]
//! brush = [1]
//! channels.heat = { type = "f32", values = [0.5] }
//! ```

use std::{
    collections::{BTreeMap, HashMap},
    f64::consts::TAU,
    sync::Arc,
};

use glam::{DVec3, Vec3};

use serde::{Deserialize, Serialize};

use crate::{BRUSH, Channel, Channels, MeshShape, SplitFaces};

/// No half-edge, or no face, in the arrays.
const NONE: u32 = u32::MAX;

fn some(index: u32) -> Option<u32> {
    (index != NONE).then_some(index)
}

/// Points: where they are, and their channels.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "PointsFile", into = "PointsFile")]
pub struct Points {
    pub positions: Arc<[Vec3]>,
    /// A value per point.
    pub channels: Channels,
}

impl Points {
    pub fn new(positions: impl Into<Arc<[Vec3]>>) -> Self {
        let positions = positions.into();
        Self { channels: Channels::new(positions.len()), positions }
    }
}

/// Edges between points, as pairs of half-edges.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "EdgesFile", into = "EdgesFile")]
pub struct EdgeTopology {
    /// Per half-edge, the point it goes to.
    to: Arc<[u32]>,
    /// A value per edge (not per half-edge).
    pub channels: Channels,
}

impl EdgeTopology {
    /// Edges alone, of no face: each from its first point to its second.
    pub fn from_pairs(edges: &[[u32; 2]]) -> Self {
        Self::new(edges.iter().flat_map(|&[a, b]| [b, a]).collect())
    }

    fn new(to: Arc<[u32]>) -> Self {
        Self { channels: Channels::new(to.len() / 2), to }
    }

    /// How many edges there are.
    pub fn len(&self) -> usize {
        self.to.len() / 2
    }

    pub fn is_empty(&self) -> bool {
        self.to.is_empty()
    }

    /// The other half of a half-edge's edge, the other way.
    pub fn twin(half: u32) -> u32 {
        half ^ 1
    }

    /// The edge a half-edge is of.
    pub fn edge_of(half: u32) -> u32 {
        half / 2
    }

    /// The points edge `edge` goes from and to (none: no such edge).
    pub fn ends(&self, edge: u32) -> Option<[u32; 2]> {
        let at = edge as usize * 2;
        Some([*self.to.get(at + 1)?, *self.to.get(at)?])
    }
}

/// Faces over some edges: which half-edges go round each.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "FacesFile", into = "FacesFile")]
pub struct FaceTopology {
    /// Per half-edge, the next round its face.
    next: Arc<[u32]>,
    /// Per half-edge, the face on its left.
    face: Arc<[u32]>,
    /// Per loop, its first half-edge; a face's loops together, its outline first.
    loops: Arc<[u32]>,
    /// Per face, where its loops begin in `loops`; then where the last's end.
    face_loops: Arc<[u32]>,
    /// Each face's name; none at all if they have none.
    names: Arc<[String]>,
    /// A value per face.
    pub channels: Channels,
}

impl FaceTopology {
    /// No faces, over `edges`: to read edges alone as a mesh.
    pub fn none(edges: &EdgeTopology) -> Self {
        let halves: Arc<[u32]> = vec![NONE; edges.to.len()].into();
        Self { next: halves.clone(), face: halves, ..Self::default() }
    }

    /// Faces, each its loops of half-edges, its outline first; an error if
    /// a loop is of fewer than three, or a half-edge is in two.
    pub fn from_half_edges(faces: &[Vec<Vec<u32>>]) -> Result<Self, MeshDataProblem> {
        // (A half-edge past any count there'd be memory for is no edge's.)
        let last = faces.iter().flatten().flatten().copied().max();
        let sides: usize = faces.iter().flatten().map(Vec::len).sum();
        let halves = last.map_or(0, |h| (h as usize | 1) + 1);
        if halves > sides.saturating_mul(2) {
            return Err(MeshDataProblem::OtherEdges);
        }
        let (mut next, mut on) = (vec![NONE; halves], vec![NONE; halves]);
        let (mut loops, mut face_loops) = (Vec::new(), vec![0]);
        for (index, face) in faces.iter().enumerate() {
            if face.is_empty() || face.iter().any(|ring| ring.len() < 3) {
                return Err(MeshDataProblem::BadFace(index));
            }
            for ring in face {
                loops.push(ring[0]);
                for (i, &half) in ring.iter().enumerate() {
                    if on[half as usize] != NONE {
                        return Err(MeshDataProblem::BadFace(index));
                    }
                    on[half as usize] = index as u32;
                    next[half as usize] = ring[(i + 1) % ring.len()];
                }
            }
            face_loops.push(loops.len() as u32);
        }
        let channels = Channels::new(faces.len());
        Ok(Self { next: next.into(), face: on.into(), loops: loops.into(), face_loops: face_loops.into(), names: Arc::default(), channels })
    }

    /// Named so, in order; false, and unnamed, unless there's one for each face.
    pub fn set_names(&mut self, names: impl Into<Arc<[String]>>) -> bool {
        let names = names.into();
        let fits = names.len() == self.len();
        self.names = if fits { names } else { Arc::default() };
        fits
    }

    /// Whether its faces have names (else they go by number).
    pub fn has_names(&self) -> bool {
        !self.names.is_empty()
    }

    /// What face `face` is called: its name, or its number if it has none.
    pub fn name(&self, face: u32) -> String {
        self.names.get(face as usize).filter(|name| !name.is_empty()).cloned().unwrap_or_else(|| face.to_string())
    }

    /// The face called `name` ([`name`](Self::name)).
    pub fn find(&self, name: &str) -> Option<u32> {
        let named = self.names.iter().position(|n| n == name).map(|face| face as u32);
        named.or_else(|| name.parse().ok().filter(|&face| (face as usize) < self.len() && self.name(face) == name))
    }

    /// Each loop's half-edges, by face.
    fn half_edges(&self) -> Vec<Vec<Vec<u32>>> {
        let round = |&first: &u32| {
            let next = |&half: &u32| self.next.get(half as usize).copied().filter(|&next| next != first && next != NONE);
            std::iter::successors(Some(first), next).collect()
        };
        (0..self.len() as u32).map(|face| self.loops(face).iter().map(round).collect()).collect()
    }

    /// How many faces there are.
    pub fn len(&self) -> usize {
        self.face_loops.len().saturating_sub(1)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Face `face`'s loops, each by its first half-edge (none: no such face).
    pub fn loops(&self, face: u32) -> &[u32] {
        let at = face as usize;
        let range = self.face_loops.get(at).zip(self.face_loops.get(at + 1));
        range.and_then(|(&from, &to)| self.loops.get(from as usize..to as usize)).unwrap_or(&[])
    }
}

/// Why some points, edges and faces aren't a mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshDataProblem {
    /// A face with no loop, or a loop of fewer than three points or with an
    /// edge from a point to itself.
    BadFace(usize),
    /// An edge or a loop names a point there isn't.
    NoPoint(u32),
    /// The faces are of other edges.
    OtherEdges,
    /// A channel set isn't of as many items as there are points, edges or faces.
    Channels,
}

impl std::fmt::Display for MeshDataProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadFace(face) => write!(f, "face {face} isn't loops of three edges or more, each side of an edge in one loop"),
            Self::NoPoint(point) => write!(f, "there's no point {point}"),
            Self::OtherEdges => write!(f, "the faces don't follow the edges"),
            Self::Channels => write!(f, "a channel hasn't a value for each point, edge or face"),
        }
    }
}

impl std::error::Error for MeshDataProblem {}

/// A mesh's three parts, made together.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshData {
    pub points: Points,
    pub edges: EdgeTopology,
    pub faces: FaceTopology,
}

/// One side of a face: a half-edge before it's numbered.
struct Side {
    from: u32,
    to: u32,
    face: u32,
}

impl MeshData {
    /// Faces, each its loops of points: the outline anticlockwise seen from
    /// the front, then any holes clockwise. Point, face and loop `i` are the
    /// `i`th given, and each loop starts where it did.
    ///
    /// Two faces along the same two points, opposite ways, share the edge. A
    /// side with no other has an edge of its own, its twin of no face. Where
    /// more meet (two boxes touching along an edge), there's an edge per
    /// piece of solid, each with the two faces round it.
    pub fn from_loops(positions: impl Into<Arc<[Vec3]>>, faces: &[Vec<Vec<u32>>]) -> Result<Self, MeshDataProblem> {
        let points = Points::new(positions);
        let mut sides: Vec<Side> = Vec::new();
        let (mut loops, mut face_loops) = (Vec::new(), vec![0]);
        for (index, face) in faces.iter().enumerate() {
            if face.is_empty() {
                return Err(MeshDataProblem::BadFace(index));
            }
            for ring in face {
                if ring.len() < 3 {
                    return Err(MeshDataProblem::BadFace(index));
                }
                loops.push(sides.len()..sides.len() + ring.len());
                for (i, &from) in ring.iter().enumerate() {
                    let to = ring[(i + 1) % ring.len()];
                    if from as usize >= points.positions.len() {
                        return Err(MeshDataProblem::NoPoint(from));
                    }
                    if from == to {
                        return Err(MeshDataProblem::BadFace(index));
                    }
                    sides.push(Side { from, to, face: index as u32 });
                }
            }
            face_loops.push(loops.len() as u32);
        }

        // Edges numbered as their first side is met, so the same faces
        // always make the same mesh.
        let mates = mates(&points.positions, faces, &sides);
        let mut halves = vec![NONE; sides.len()];
        let mut to = Vec::with_capacity(sides.len());
        for (s, side) in sides.iter().enumerate() {
            if halves[s] == NONE {
                let half = to.len() as u32;
                halves[s] = half;
                if let Some(mate) = mates[s] {
                    halves[mate] = half + 1;
                }
                to.extend([side.to, side.from]);
            }
        }

        let (mut next, mut face) = (vec![NONE; to.len()], vec![NONE; to.len()]);
        for ring in &loops {
            for s in ring.clone() {
                let after = if s + 1 == ring.end { ring.start } else { s + 1 };
                next[halves[s] as usize] = halves[after];
                face[halves[s] as usize] = sides[s].face;
            }
        }
        let faces = FaceTopology {
            next: next.into(),
            face: face.into(),
            loops: loops.iter().map(|ring| halves[ring.start]).collect(),
            face_loops: face_loops.into(),
            names: Arc::default(),
            channels: Channels::new(faces.len()),
        };
        Ok(Self { points, edges: EdgeTopology::new(to.into()), faces })
    }

    /// This mesh edited into `shape` (`made`: the faces that split, each
    /// with the one it came from), each point, edge and face with the
    /// channels it had: a point by its number, an edge by its points, a
    /// face by its name or the one it came from.
    pub fn reshaped(&self, shape: &MeshShape, made: &SplitFaces) -> Result<Self, MeshDataProblem> {
        let mut mesh = shape.data()?;
        let none = u32::MAX;
        let gathered = |from: &Channels, picks: Vec<u32>| Channels::gathered(&[from], &picks.into_iter().map(|at| (0, at)).collect::<Vec<_>>());
        mesh.points.channels = gathered(&self.points.channels, (0..mesh.points.positions.len() as u32).collect());
        let ends = |edges: &EdgeTopology, edge: u32| edges.ends(edge).map(|[a, b]| [a.min(b), a.max(b)]);
        let was: HashMap<[u32; 2], u32> = (0..self.edges.len() as u32).filter_map(|e| Some((ends(&self.edges, e)?, e))).collect();
        let edge = |e| ends(&mesh.edges, e).and_then(|ends| was.get(&ends)).copied().unwrap_or(none);
        let edges: Vec<u32> = (0..mesh.edges.len() as u32).map(edge).collect();
        mesh.edges.channels = gathered(&self.edges.channels, edges);
        let came_from: HashMap<&str, &str> = made.iter().map(|(new, from)| (new.as_str(), from.as_str())).collect();
        let face = |name: &String| self.faces.find(came_from.get(name.as_str()).copied().unwrap_or(name)).unwrap_or(none);
        mesh.faces.channels = gathered(&self.faces.channels, shape.names.iter().map(face).collect());
        Ok(mesh)
    }

    /// With the points `moves` names moved to where it says: a mesh of its
    /// own, which needn't be a solid (points alone, lines, an open surface).
    /// Faces bent by it are split into triangles
    /// ([`MeshShape::split_bent`]), unless the mesh has a hole or edges of no
    /// face, which that can't keep: they stay bent. None: a place isn't
    /// finite, a face would be left without area, or it isn't a mesh.
    pub fn moved(&self, moves: impl IntoIterator<Item = (usize, Vec3)>) -> Option<Self> {
        let mut positions = self.points.positions.to_vec();
        for (point, to) in moves {
            if !to.is_finite() {
                return None;
            }
            if let Some(at) = positions.get_mut(point) {
                *at = to;
            }
        }
        let points = Points { positions: positions.into(), channels: self.points.channels.clone() };
        let mesh = Self { points, edges: self.edges.clone(), faces: self.faces.clone() };
        let (was, now) = (self.view().ok()?, mesh.view().ok()?);
        let has_area = |mesh: MeshRef, face: u32| {
            let outline = mesh.faces().loops(face).first().into_iter().flat_map(|&half| mesh.round(half));
            let corners: Vec<DVec3> = outline.filter_map(|half| mesh.points().positions.get(mesh.from(half)? as usize)).map(|p| p.as_dvec3()).collect();
            area_vector(corners.iter().copied()).length() > 1e-10
        };
        // (One that had none already doesn't stop the others.)
        if (0..self.faces.len() as u32).any(|face| has_area(was, face) && !has_area(now, face)) {
            return None;
        }
        let loose = (0..self.edges.len() as u32).any(|edge| now.face(edge * 2).is_none() && now.face(edge * 2 + 1).is_none());
        if !loose && let Some((shape, made)) = now.shape().map(|shape| shape.split_bent()) && !made.is_empty() {
            return self.reshaped(&shape, &made).ok();
        }
        Some(mesh)
    }

    /// The three read together ([`MeshRef::new`]).
    pub fn view(&self) -> Result<MeshRef<'_>, MeshDataProblem> {
        MeshRef::new(&self.points, &self.edges, &self.faces)
    }
}

/// For each side, the one it shares an edge with.
fn mates(positions: &[Vec3], faces: &[Vec<Vec<u32>>], sides: &[Side]) -> Vec<Option<usize>> {
    // The sides along each two points: from the smaller to the larger, and back.
    let mut along: HashMap<(u32, u32), [Vec<usize>; 2]> = HashMap::new();
    for (s, side) in sides.iter().enumerate() {
        let key = (side.from.min(side.to), side.from.max(side.to));
        along.entry(key).or_default()[usize::from(side.from > side.to)].push(s);
    }
    let mut mates = vec![None; sides.len()];
    let mut pair = |a: usize, b: usize| {
        mates[a] = Some(b);
        mates[b] = Some(a);
    };
    for ((low, high), [there, back]) in along {
        if let ([a], [b]) = (&there[..], &back[..]) {
            pair(*a, *b);
            continue;
        }
        // Several faces round one line. Looking along it, a face lies at
        // `normal × its side's direction`; turning anticlockwise from one
        // whose side runs back goes into the solid behind it, and out through
        // the next whose side runs there: those two are round one piece.
        let at = |p: u32| positions[p as usize].as_dvec3();
        let line = (at(high) - at(low)).normalize_or_zero();
        let x = if line == DVec3::ZERO { DVec3::X } else { line.any_orthonormal_vector() };
        let y = line.cross(x);
        let angle = |s: usize, along: DVec3| {
            let outline = &faces[sides[s].face as usize][0];
            let lies = area_vector(outline.iter().map(|&p| at(p))).cross(along);
            lies.dot(y).atan2(lies.dot(x))
        };
        let mut left: Vec<(usize, f64)> = there.iter().map(|&s| (s, angle(s, line))).collect();
        for &b in &back {
            let from = angle(b, -line);
            let turn = |to: f64| (to - from).rem_euclid(TAU);
            let nearest = (0..left.len()).min_by(|&i, &j| turn(left[i].1).total_cmp(&turn(left[j].1)));
            if let Some(i) = nearest {
                pair(left.remove(i).0, b);
            }
        }
    }
    mates
}

/// A loop's normal, twice its area long (Newell's method).
fn area_vector(ring: impl Iterator<Item = DVec3> + Clone) -> DVec3 {
    let after = ring.clone().cycle().skip(1);
    // About its first point: exact far from the origin too.
    let first = ring.clone().next().unwrap_or_default();
    ring.zip(after).map(|(a, b)| (a - first).cross(b - first)).sum()
}

/// Points, edges and faces read as one mesh, known to agree: what walks a
/// mesh goes through this.
#[derive(Debug, Clone, Copy)]
pub struct MeshRef<'a> {
    points: &'a Points,
    edges: &'a EdgeTopology,
    faces: &'a FaceTopology,
}

impl<'a> MeshRef<'a> {
    /// Checked whole (a pass over the arrays): the three may come from
    /// different components, set at different times.
    pub fn new(points: &'a Points, edges: &'a EdgeTopology, faces: &'a FaceTopology) -> Result<Self, MeshDataProblem> {
        if let Some(&p) = edges.to.iter().find(|&&p| p as usize >= points.positions.len()) {
            return Err(MeshDataProblem::NoPoint(p));
        }
        // (Faces need not reach the last edges: read from a file, they don't know of them.)
        if faces.next.len() > edges.to.len() || faces.face.len() != faces.next.len() {
            return Err(MeshDataProblem::OtherEdges);
        }
        // Each loop follows its points round (that it closes, and is all of
        // one face, is how a `FaceTopology` is made).
        let follows = |(half, &next): (usize, &u32)| next == NONE || edges.to.get(next as usize ^ 1) == Some(&edges.to[half]);
        if !faces.next.iter().enumerate().all(follows) {
            return Err(MeshDataProblem::OtherEdges);
        }
        let counts = [
            (points.channels.items(), points.positions.len()),
            (edges.channels.items(), edges.len()),
            (faces.channels.items(), faces.len()),
        ];
        if counts.iter().any(|(items, of)| items != of) {
            return Err(MeshDataProblem::Channels);
        }
        Ok(Self { points, edges, faces })
    }

    pub fn points(&self) -> &'a Points {
        self.points
    }

    pub fn edges(&self) -> &'a EdgeTopology {
        self.edges
    }

    pub fn faces(&self) -> &'a FaceTopology {
        self.faces
    }

    /// The point `half` goes from (none: no such half-edge).
    pub fn from(&self, half: u32) -> Option<u32> {
        self.to(EdgeTopology::twin(half))
    }

    /// The point `half` goes to (none: no such half-edge).
    pub fn to(&self, half: u32) -> Option<u32> {
        self.edges.to.get(half as usize).copied()
    }

    /// The half-edge after `half` round its face (none: it's of no face).
    pub fn next(&self, half: u32) -> Option<u32> {
        self.faces.next.get(half as usize).copied().and_then(some)
    }

    /// The face on `half`'s left, if there is one.
    pub fn face(&self, half: u32) -> Option<u32> {
        self.faces.face.get(half as usize).copied().and_then(some)
    }

    /// The half-edges round a loop, from `half` on.
    pub fn round(self, half: u32) -> impl Iterator<Item = u32> + 'a {
        let first = self.next(half).map(|_| half);
        std::iter::successors(first, move |&h| self.next(h).filter(|&next| next != half))
    }

    /// Every half-edge of `face`, loop by loop, its outline's first.
    pub fn half_edges(self, face: u32) -> impl Iterator<Item = u32> + 'a {
        self.faces.loops(face).iter().flat_map(move |&half| self.round(half))
    }

    /// The faces across an edge from `face`, each once, in order.
    pub fn neighbours(&self, face: u32) -> Vec<u32> {
        let mut out: Vec<u32> = self.half_edges(face).filter_map(|h| self.face(EdgeTopology::twin(h))).filter(|&f| f != face).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether every edge has a face on both sides.
    pub fn is_closed(&self) -> bool {
        self.faces.face.len() == self.edges.to.len() && self.faces.face.iter().all(|&face| face != NONE)
    }

    /// As faces of one loop each, to edit or combine (none: one has a hole).
    pub fn shape(&self) -> Option<MeshShape> {
        let outline = |face: u32| match self.faces.loops(face) {
            [outline] => self.round(*outline).map(|half| self.from(half)).collect(),
            _ => None,
        };
        Some(MeshShape {
            vertices: self.points.positions.to_vec(),
            faces: (0..self.faces.len() as u32).map(outline).collect::<Option<_>>()?,
            names: (0..self.faces.len() as u32).map(|face| self.faces.name(face)).collect(),
        })
    }
}

/// Channels as files write them: the brush numbers by themselves.
type ChannelsFile = BTreeMap<String, Channel>;

/// `channels` of `items` items, with their brushes' numbers.
fn read_channels(items: usize, brush: Vec<u32>, channels: ChannelsFile) -> Result<Channels, String> {
    if channels.contains_key(BRUSH) {
        return Err(format!("channels: `{BRUSH}` is written by itself (`{BRUSH} = [1, 0]`)"));
    }
    let brush = (!brush.is_empty()).then(|| (BRUSH.to_owned(), Channel::U32(brush.into())));
    let mut out = Channels::new(items);
    for (name, channel) in channels.into_iter().chain(brush) {
        let len = channel.len();
        if !out.set_channel(&name, channel) {
            return Err(format!("`{name}` has {len} values, one is needed for each of {items}"));
        }
    }
    Ok(out)
}

fn written(channels: &Channels) -> (Vec<u32>, ChannelsFile) {
    let brush = channels.get::<u32>(BRUSH).map(<[u32]>::to_vec).unwrap_or_default();
    (brush, channels.iter().filter(|(name, _)| &***name != BRUSH).map(|(name, channel)| (name.to_string(), channel.clone())).collect())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PointsFile {
    #[serde(default)]
    positions: Vec<Vec3>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    brush: Vec<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    channels: ChannelsFile,
}

impl TryFrom<PointsFile> for Points {
    type Error = String;

    fn try_from(file: PointsFile) -> Result<Self, String> {
        Ok(Self { channels: read_channels(file.positions.len(), file.brush, file.channels)?, positions: file.positions.into() })
    }
}

impl From<Points> for PointsFile {
    fn from(points: Points) -> Self {
        let (brush, channels) = written(&points.channels);
        Self { positions: points.positions.to_vec(), brush, channels }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EdgesFile {
    #[serde(default)]
    edges: Vec<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    brush: Vec<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    channels: ChannelsFile,
}

impl TryFrom<EdgesFile> for EdgeTopology {
    type Error = String;

    fn try_from(file: EdgesFile) -> Result<Self, String> {
        let channels = read_channels(file.edges.len(), file.brush, file.channels)?;
        Ok(Self { channels, ..Self::from_pairs(&file.edges) })
    }
}

impl From<EdgeTopology> for EdgesFile {
    fn from(edges: EdgeTopology) -> Self {
        let (brush, channels) = written(&edges.channels);
        Self { edges: (0..edges.len() as u32).filter_map(|edge| edges.ends(edge)).collect(), brush, channels }
    }
}

/// A face: its outline, or its outline and holes.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum FaceFile {
    Outline(Vec<u32>),
    Loops(Vec<Vec<u32>>),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FacesFile {
    #[serde(default)]
    faces: Vec<FaceFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    names: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    brush: Vec<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    channels: ChannelsFile,
}

impl TryFrom<FacesFile> for FaceTopology {
    type Error = String;

    fn try_from(file: FacesFile) -> Result<Self, String> {
        let faces: Vec<Vec<Vec<u32>>> = file
            .faces
            .into_iter()
            .map(|face| match face {
                FaceFile::Outline(outline) => vec![outline],
                FaceFile::Loops(loops) => loops,
            })
            .collect();
        let mut out = Self::from_half_edges(&faces).map_err(|err| err.to_string())?;
        let named = file.names.len();
        if named > 0 && !out.set_names(file.names) {
            return Err(format!("{named} names for {} faces", faces.len()));
        }
        out.channels = read_channels(faces.len(), file.brush, file.channels)?;
        Ok(out)
    }
}

impl From<FaceTopology> for FacesFile {
    fn from(faces: FaceTopology) -> Self {
        let (brush, channels) = written(&faces.channels);
        let file = |mut loops: Vec<Vec<u32>>| match loops.len() {
            1 => FaceFile::Outline(loops.remove(0)),
            _ => FaceFile::Loops(loops),
        };
        Self { faces: faces.half_edges().into_iter().map(file).collect(), names: faces.names.to_vec(), brush, channels }
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat4, Quat};

    use super::*;
    use crate::{CsgOp, CsgPrimitive, CsgSolid, MeshShape, PrimitiveShape};

    fn cuboid(id: u64, size: [f32; 3], at: [f32; 3], op: CsgOp) -> CsgPrimitive {
        CsgPrimitive { id, shape: PrimitiveShape::Box { size: size.into() }, transform: Mat4::from_translation(at.into()), op }
    }

    /// `mesh`'s faces as loops of points again.
    fn loops(mesh: MeshRef) -> Vec<Vec<Vec<u32>>> {
        let ring = |&half: &u32| mesh.round(half).map(|h| mesh.from(h).unwrap()).collect();
        (0..mesh.faces().len() as u32).map(|f| mesh.faces().loops(f).iter().map(ring).collect()).collect()
    }

    /// How many of the solid's sides have no other running back along them (0: closed).
    fn gaps(solid: &CsgSolid) -> usize {
        let mut sides: HashMap<[[u64; 3]; 2], i32> = HashMap::new();
        for ring in solid.polygons.iter().flat_map(|p| p.rings()) {
            for (i, &a) in ring.iter().enumerate() {
                let [a, b] = [a, ring[(i + 1) % ring.len()]].map(|v| (v + 0.0).to_array().map(f64::to_bits));
                *sides.entry([a, b]).or_default() += 1;
            }
        }
        sides.iter().map(|(&[a, b], n)| (n - sides.get(&[b, a]).unwrap_or(&0)).max(0) as usize).sum()
    }

    /// The solid's mesh, checked: open only where the solid is, every
    /// half-edge with a face in one loop, and each face its polygon again.
    fn checked(name: &str, solid: &CsgSolid) -> MeshData {
        let data = solid.mesh().unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let mesh = data.view().unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let open = (0..data.edges.len() as u32 * 2).filter(|&half| mesh.face(half).is_none()).count();
        assert_eq!((open, mesh.is_closed()), (gaps(solid), open == 0), "{name}: open");
        let mut seen: Vec<u32> = (0..data.edges.len() as u32 * 2).map(|half| u32::from(mesh.face(half).is_none())).collect();
        for face in 0..data.faces.len() as u32 {
            for half in mesh.half_edges(face) {
                assert_eq!(mesh.face(half), Some(face), "{name}");
                seen[half as usize] += 1;
            }
        }
        assert!(seen.iter().all(|&n| n == 1), "{name}: {seen:?}");
        assert_eq!(data.faces.len(), solid.polygons.len(), "{name}");
        for (face, polygon) in loops(mesh).iter().zip(&solid.polygons) {
            let back: Vec<Vec<Vec3>> = face.iter().map(|ring| ring.iter().map(|&p| data.points.positions[p as usize]).collect()).collect();
            let was: Vec<Vec<Vec3>> = polygon.rings().map(|ring| ring.iter().map(|v| v.as_vec3()).collect()).collect();
            assert_eq!(back, was, "{name}");
        }
        data
    }

    /// The primitives of the two faces along each vertical edge at `x`, `z`.
    fn round_the_line(solid: &CsgSolid, data: &MeshData, x: f32, z: f32) -> Vec<[u64; 2]> {
        let mesh = data.view().unwrap();
        let on = |p: u32| {
            let at = data.points.positions[p as usize];
            (at.x, at.z) == (x, z)
        };
        let of = |half: u32| solid.polygons[mesh.face(half).unwrap() as usize].face.primitive;
        let edges = (0..data.edges.len() as u32).filter(|&e| data.edges.ends(e).unwrap().into_iter().all(on));
        let mut out: Vec<[u64; 2]> = edges
            .map(|e| {
                let mut pair = [of(e * 2), of(e * 2 + 1)];
                pair.sort();
                pair
            })
            .collect();
        out.sort();
        out
    }

    use CsgOp::{Intersect, Subtract, Union};

    #[test]
    fn a_box_is_its_points_edges_and_faces() {
        let shape = PrimitiveShape::Box { size: Vec3::ONE }.to_mesh();
        let data = shape.data().unwrap();
        let mesh = data.view().unwrap();
        assert_eq!((data.points.positions.len(), data.edges.len(), data.faces.len()), (8, 12, 6));
        assert!(mesh.is_closed());
        assert_eq!(loops(mesh), shape.faces.iter().map(|f| vec![f.clone()]).collect::<Vec<_>>());
        for face in 0..6 {
            let near = mesh.neighbours(face);
            assert_eq!(near.len(), 4, "all but itself and the one opposite");
            assert!(!near.contains(&face));
        }
        assert_eq!((data.points.channels.items(), data.edges.channels.items(), data.faces.channels.items()), (8, 12, 6));
    }

    #[test]
    fn solids_are_meshes_and_back() {
        let checked = |name: &str, solid: &CsgSolid| {
            let data = super::tests::checked(name, solid);
            assert!(data.view().unwrap().is_closed(), "{name}");
            data
        };
        checked("nothing", &CsgSolid::default());
        let floor = cuboid(1, [6.0, 1.0, 6.0], [0.0; 3], Union);
        let halved = CsgSolid::build(&[floor.clone(), cuboid(2, [6.0, 3.0, 0.5], [0.0, 1.0, 0.0], Union)], 1.0 / 64.0);
        checked("a floor cut in two by a wall", &halved);
        // Posts through a floor: a face with many holes, across which its neighbours are.
        let mut posts = vec![cuboid(1, [40.0, 1.0, 40.0], [0.0; 3], Union)];
        posts.extend((0..100).map(|i| cuboid(i + 2, [1.0, 2.0, 1.0], [(i % 10) as f32 * 3.5 - 16.0, 1.0, (i / 10) as f32 * 3.5 - 16.0], Union)));
        let solid = CsgSolid::build(&posts, 1.0 / 64.0);
        let data = checked("a floor with posts", &solid);
        let holed = solid.polygons.iter().position(|p| p.holes.len() == 100).expect("the top") as u32;
        assert_eq!(data.faces.loops(holed).len(), 101);
        assert_eq!(data.view().unwrap().neighbours(holed).len(), 4 + 400);
    }

    /// Four faces round one line: two edges, each with the faces of one piece of solid.
    #[test]
    fn an_edge_two_pieces_touch_along_is_two() {
        let touching = CsgSolid::build(&[cuboid(1, [1.0; 3], [0.0; 3], Union), cuboid(2, [1.0; 3], [1.0, 0.0, 1.0], Union)], 1.0 / 64.0);
        let data = checked("two boxes sharing an edge", &touching);
        assert_eq!(data.points.positions.len(), 14, "its points are one");
        assert_eq!(round_the_line(&touching, &data, 0.5, 0.5), [[1, 1], [2, 2]]);
        // What's left between the cuts has a wall of each.
        let cuts = [
            cuboid(1, [4.0, 1.0, 4.0], [0.0; 3], Union),
            cuboid(2, [1.0, 2.0, 1.0], [-0.5, 0.0, -0.5], Subtract),
            cuboid(3, [1.0, 2.0, 1.0], [0.5, 0.0, 0.5], Subtract),
        ];
        let cut = CsgSolid::build(&cuts, 1.0 / 64.0);
        let data = checked("two cuts meeting at an edge", &cut);
        assert_eq!(round_the_line(&cut, &data, 0.0, 0.0), [[2, 3], [2, 3]]);
        checked("two boxes sharing a corner", &CsgSolid::build(&[cuboid(1, [1.0; 3], [0.0; 3], Union), cuboid(2, [1.0; 3], [1.0; 3], Union)], 1.0 / 64.0));
    }

    /// How a random solid's primitives are placed.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Placing {
        /// Whole sizes and places, so that faces and edges coincide.
        Coarse,
        /// Turned anyhow, corners where that puts them.
        Turned,
        /// Turned, corners then snapped to the grid, which bends their faces.
        Snapped,
        /// Turned a hair and snapped: faces almost coincide.
        AlmostStraight,
    }

    /// Boxes and wedges anywhere, combined anyhow.
    fn random_primitives(seed: u32, placing: Placing) -> Vec<CsgPrimitive> {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(12_345 + placing as u32 * 77);
        let mut random = move |most: f32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1 << 24) as f32 * most
        };
        (0..2 + u64::from(seed % 7))
            .map(|id| {
                let mut three = |most: f32| Vec3::new(random(most), random(most), random(most));
                let whole = matches!(placing, Placing::Coarse | Placing::AlmostStraight);
                let place = |v: Vec3| if whole { v.round() } else { v };
                let (size, at) = (place(three(3.0)).max(Vec3::ONE), place(three(4.0)));
                let turn = match placing {
                    Placing::Coarse => Quat::IDENTITY,
                    Placing::Turned | Placing::Snapped => Quat::from_scaled_axis(three(3.0)),
                    Placing::AlmostStraight => Quat::from_scaled_axis(three(0.02)),
                };
                let shape = if random(1.0) < 0.7 { PrimitiveShape::Box { size } } else { PrimitiveShape::Wedge { size } };
                let op = match random(1.0) {
                    _ if id == 0 => Union,
                    r if r < 0.6 => Union,
                    r if r < 0.9 => Subtract,
                    _ => Intersect,
                };
                CsgPrimitive { id, shape, transform: Mat4::from_rotation_translation(turn, at), op }
            })
            .collect()
    }

    /// Whether `p` is in the solid `primitives` make, by their shapes alone;
    /// none within 0.03 of a surface (snapping may have moved it).
    fn inside(primitives: &[CsgPrimitive], p: Vec3) -> Option<bool> {
        let (mut filled, mut cut) = (false, false);
        for primitive in primitives {
            let p = primitive.transform.inverse().transform_point3(p);
            let size = primitive.shape.size();
            let mut depth = (size * 0.5 - p.abs()).min_element();
            if let PrimitiveShape::Wedge { .. } = primitive.shape {
                depth = depth.min(-Vec3::new(0.0, size.z, size.y).normalize().dot(p));
            }
            if depth.abs() < 0.03 {
                return None;
            }
            match primitive.op {
                Union => filled |= depth > 0.0,
                Subtract => cut |= depth > 0.0,
                Intersect => cut |= depth < 0.0,
            }
        }
        Some(filled && !cut)
    }

    /// How many times more a ray from `p` leaves the solid than enters it.
    fn windings(solid: &CsgSolid, p: Vec3) -> i32 {
        let (from, along) = (p.as_dvec3(), glam::DVec3::new(0.5377, 0.7133, 0.4491));
        let crossings = solid.polygons.iter().map(|polygon| {
            let facing = polygon.plane.normal.dot(along);
            let t = (polygon.plane.w - polygon.plane.normal.dot(from)) / facing;
            if t.is_finite() && t > 0.0 && polygon.contains(from + along * t) { facing.signum() as i32 } else { 0 }
        });
        crossings.sum()
    }

    /// Any solid is closed, a mesh, and in the right places. (The one kind
    /// found that isn't: a turned primitive only a grid step or two across,
    /// which snapping folds flat, so that it's no solid itself.)
    #[test]
    fn any_solid_is_a_closed_mesh() {
        for placing in [Placing::Coarse, Placing::Turned, Placing::Snapped, Placing::AlmostStraight] {
            for seed in 0..500 {
                let name = format!("{placing:?} {seed}");
                let primitives = random_primitives(seed, placing);
                let solid = CsgSolid::build(&primitives, if placing == Placing::Turned { 0.0 } else { 1.0 / 64.0 });
                assert_eq!(gaps(&solid), 0, "{name}: closed");
                checked(&name, &solid);
                for i in 0..64u8 {
                    let p = Vec3::new((i % 4) as f32, (i / 4 % 4) as f32, (i / 16) as f32) * 1.13 + 0.31;
                    if let Some(inside) = inside(&primitives, p) {
                        assert_eq!(windings(&solid, p), i32::from(inside), "{name}: at {p}");
                    }
                }
            }
        }
    }

    #[test]
    fn mesh_data_is_written_as_it_was() {
        // A floor with a post through it: a face with a hole.
        let solid = CsgSolid::build(&[cuboid(1, [6.0, 1.0, 6.0], [0.0; 3], Union), cuboid(2, [1.0, 3.0, 1.0], [0.0; 3], Union)], 0.0);
        let mut data = solid.mesh().unwrap();
        let faces = data.faces.len();
        data.faces.channels.set(BRUSH, vec![3u32; faces]);
        data.edges.channels.set("crease", vec![0.5f32; data.edges.len()]);
        data.points.channels.set("normal", vec![Vec3::Y; data.points.positions.len()]);
        assert!(data.faces.set_names((0..faces).map(|i| format!("side {i}")).collect::<Vec<_>>()));
        fn again<T: Serialize + serde::de::DeserializeOwned>(value: &T) -> T {
            serde_json::from_str(&serde_json::to_string(value).unwrap()).unwrap()
        }
        let read = MeshData { points: again(&data.points), edges: again(&data.edges), faces: again(&data.faces) };
        assert_eq!(read, data);
        assert_eq!((read.faces.name(2).as_str(), read.faces.find("side 2"), read.faces.find("2")), ("side 2", Some(2), None));

        let faces = |text: &str| serde_json::from_str::<FaceTopology>(text).map_err(|err| err.to_string());
        let triangle = faces(r#"{"faces": [[0, 2, 4]], "brush": [1]}"#).unwrap();
        assert_eq!((triangle.name(0).as_str(), triangle.find("0"), triangle.find("1")), ("0", Some(0), None), "no name: its number");
        for wrong in [
            r#"{"faces": [[0, 2]]}"#,
            r#"{"faces": [[0, 2, 4], [0, 3, 5]]}"#,
            r#"{"faces": [[0, 2, 4000000000]]}"#,
            r#"{"faces": [[0, 2, 4]], "names": ["a", "b"]}"#,
            r#"{"faces": [[0, 2, 4]], "brush": [1, 2]}"#,
            r#"{"faces": [[0, 2, 4]], "channels": {"brush": {"type": "u32", "values": [1]}}}"#,
        ] {
            assert!(faces(wrong).is_err(), "{wrong}");
        }
        // More edges than the faces go round; and faces of others.
        let points = Points::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z]);
        let edges = EdgeTopology::from_pairs(&[[0, 1], [1, 2], [2, 0], [0, 3]]);
        let mesh = MeshRef::new(&points, &edges, &triangle).unwrap();
        assert_eq!((mesh.next(6), mesh.face(4), mesh.is_closed()), (None, Some(0), false));
        assert_eq!(MeshRef::new(&points, &EdgeTopology::from_pairs(&[[0, 1], [2, 1], [2, 0]]), &triangle).unwrap_err(), MeshDataProblem::OtherEdges);
    }

    #[test]
    fn an_edited_mesh_keeps_its_channels() {
        let mut data = PrimitiveShape::Box { size: Vec3::ONE }.to_mesh().data().unwrap();
        data.faces.channels.set(BRUSH, vec![1u32, 2, 3, 4, 5, 6]);
        data.edges.channels.set("id", (1..13u32).collect::<Vec<_>>());
        data.points.channels.set("id", (1..9u32).collect::<Vec<_>>());
        let shape = data.view().unwrap().shape().unwrap();
        // A corner pulled out: its three faces split.
        let (bent, made) = shape.moved([(7, Vec3::splat(0.8))]).settled().unwrap();
        let now = data.reshaped(&bent, &made).unwrap();
        assert_eq!((now.faces.len(), made.len()), (9, 3));
        let brush = |mesh: &MeshData, name: &str| mesh.faces.channels.get::<u32>(BRUSH).unwrap()[mesh.faces.find(name).unwrap() as usize];
        for name in ["top", "bottom", "left", "right", "front", "back"] {
            assert_eq!(brush(&now, name), brush(&data, name), "{name}");
        }
        assert!(made.iter().all(|(new, from)| brush(&now, new) == brush(&data, from)));
        assert_eq!(now.points.channels, data.points.channels);
        // The twelve edges keep theirs; the three across split faces have none.
        let mut ids = now.edges.channels.get::<u32>("id").unwrap().to_vec();
        ids.sort();
        assert_eq!(ids, (0..13).flat_map(|id| vec![id; if id == 0 { 3 } else { 1 }]).collect::<Vec<u32>>());
    }

    #[test]
    fn an_open_mesh_has_edges_of_one_face() {
        let positions = vec![Vec3::ZERO, Vec3::X, Vec3::ONE, Vec3::Y];
        let data = MeshData::from_loops(positions, &[vec![vec![0, 1, 2]], vec![vec![0, 2, 3]]]).unwrap();
        let mesh = data.view().unwrap();
        assert_eq!((data.edges.len(), mesh.is_closed()), (5, false));
        assert_eq!((mesh.neighbours(0), mesh.neighbours(1)), (vec![1], vec![0]));
        let outside = (0..10).filter(|&h| mesh.face(h).is_none()).collect::<Vec<_>>();
        assert_eq!(outside.len(), 4);
        assert!(outside.iter().all(|&h| mesh.next(h).is_none() && mesh.round(h).count() == 0));
    }

    #[test]
    fn what_isnt_a_mesh_is_refused() {
        let triangle = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
        let from = |faces: &[Vec<Vec<u32>>]| MeshData::from_loops(triangle.clone(), faces).map(|_| ());
        assert_eq!(from(&[vec![vec![0, 1, 2]]]), Ok(()));
        assert_eq!(from(&[vec![]]), Err(MeshDataProblem::BadFace(0)));
        assert_eq!(from(&[vec![vec![0, 1]]]), Err(MeshDataProblem::BadFace(0)));
        assert_eq!(from(&[vec![vec![0, 1, 1]]]), Err(MeshDataProblem::BadFace(0)));
        assert_eq!(from(&[vec![vec![0, 1, 9]]]), Err(MeshDataProblem::NoPoint(9)));
        let broken = MeshShape { vertices: triangle.clone(), faces: vec![vec![0, 1, 7]], names: vec![] };
        assert_eq!(broken.data(), Err(MeshDataProblem::NoPoint(7)));
        // Parts of different meshes.
        let (one, cube) = (MeshData::from_loops(triangle, &[vec![vec![0, 1, 2]]]).unwrap(), PrimitiveShape::Box { size: Vec3::ONE }.to_mesh().data().unwrap());
        let read = |p, e, f| MeshRef::new(p, e, f).map(|_| ()).unwrap_err();
        assert!(matches!(read(&one.points, &cube.edges, &cube.faces), MeshDataProblem::NoPoint(3..8)));
        assert_eq!(read(&cube.points, &one.edges, &cube.faces), MeshDataProblem::OtherEdges);
        // As many edges, but others.
        let turned = EdgeTopology::from_pairs(&[[0, 1], [0, 1], [2, 0]]);
        assert_eq!(read(&one.points, &turned, &one.faces), MeshDataProblem::OtherEdges);
        let points = Points { channels: Channels::new(2), ..one.points.clone() };
        assert_eq!(read(&points, &one.edges, &one.faces), MeshDataProblem::Channels);
    }

    #[test]
    fn edges_alone_need_no_faces() {
        let edges = EdgeTopology::from_pairs(&[[0, 1], [1, 2]]);
        assert_eq!((edges.len(), edges.ends(1), edges.ends(2)), (2, Some([1, 2]), None));
        assert_eq!((EdgeTopology::twin(3), EdgeTopology::edge_of(3)), (2, 1));
        // Read as a mesh all the same.
        let (points, faces) = (Points::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y]), FaceTopology::none(&edges));
        let mesh = MeshRef::new(&points, &edges, &faces).unwrap();
        assert!(mesh.faces().is_empty() && mesh.next(0).is_none());
        assert!(CsgSolid::of_mesh(mesh, 0).is_empty());
    }

    #[test]
    fn a_mesh_is_a_solid_again() {
        let made = CsgSolid::build(&[cuboid(1, [4.0, 1.0, 4.0], [0.0; 3], Union), cuboid(2, [1.0, 2.0, 1.0], [0.0; 3], Subtract)], 0.0);
        let data = made.mesh().unwrap();
        let again = CsgSolid::of_mesh(data.view().unwrap(), 7);
        assert_eq!(again.polygons.len(), made.polygons.len());
        assert!((again.volume() - 15.0).abs() < 1e-6, "its hole too: {}", again.volume());
        // The top, beside the hole and over it (through: nothing).
        let (face, t) = again.raycast(Vec3::new(1.5, 5.0, 0.0), Vec3::NEG_Y).unwrap();
        assert_eq!((face.primitive, made.polygons[face.face as usize].plane.normal.y, t), (7, 1.0, 4.5));
        assert_eq!(again.raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y), None);
    }

    #[test]
    fn meshes_that_are_no_solid_are_moved() {
        let square = [Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y];
        let sheet = MeshData::from_loops(square.to_vec(), &[vec![vec![0, 1, 2, 3]]]).unwrap();
        let along = sheet.moved([(2, Vec3::new(2.0, 2.0, 0.0))]).unwrap();
        assert_eq!((along.points.positions[2], &along.faces), (Vec3::new(2.0, 2.0, 0.0), &sheet.faces), "still flat: still one face");
        let bent = sheet.moved([(2, Vec3::ONE)]).unwrap();
        assert_eq!((bent.faces.len(), bent.edges.len()), (2, 5), "bent: two triangles");
        assert!(bent.view().is_ok());
        assert!(sheet.moved([(2, Vec3::ZERO), (1, Vec3::ZERO), (3, Vec3::ZERO)]).is_none(), "no area left");
        assert!(sheet.moved([(2, Vec3::NAN)]).is_none());
        // Points alone, and lines.
        let edges = EdgeTopology::from_pairs(&[[0, 1], [1, 2]]);
        for edges in [EdgeTopology::default(), edges] {
            let lines = MeshData { points: Points::new(square.to_vec()), faces: FaceTopology::none(&edges), edges };
            let moved = lines.moved([(1, Vec3::Z), (9, Vec3::Z)]).unwrap();
            assert_eq!((moved.points.positions[1], &moved.edges), (Vec3::Z, &lines.edges));
        }
    }
}
