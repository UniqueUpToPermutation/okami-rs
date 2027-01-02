//! **Points and lines** in a graph (docs/design/scene-generators.md §2.2):
//! what's drawn in a scene (its `Points` and `EdgeTopology`), read by a
//! generator to make another scene, or a mesh, from. [`Lines::of`] takes
//! them out of entities; the ops change them (`numbered`, `curve`,
//! `resample`), place prefabs on them (`on_points`, `on_lines`: where, here;
//! the copies, [`Entities`]'), or build meshes along them (`pipe`, `ribbon`).
//!
//! ```toml
//! [generators.fence.nodes]
//! drawn = { op = "lines", scene = { op = "scene", path = "scenes/paths.scene.toml", entity = "fence" } }
//! posts = { op = "on_points", prefab = "post", lines = { op = "resample", lines = "drawn", spacing = 1.5 } }
//! [generators.fence.outputs]
//! fence = "posts"
//! ```

use std::f32::consts::TAU;

use glam::{Affine3A, EulerRot, Mat3, Quat, Vec2, Vec3};
use okami_geometry::{BRUSH, EdgeTopology, Points};
use toml::Value as Toml;

use super::{Entities, prefab::MAX_COPIES};
use crate::{
    Transform,
    mesh::{MeshData, Vertex},
};

/// The most points `curve` and `resample` make.
const MAX_POINTS: usize = 100_000;

/// Points, and lines between some of them, in the space of the scene they're
/// from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lines {
    pub points: Vec<LinePoint>,
    pub edges: Vec<LineEdge>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinePoint {
    pub at: Vec3,
    /// Its channel `rotation` (degrees, as a `Transform`'s).
    pub rotation: Vec3,
    /// Its channel `scale`.
    pub scale: Vec3,
    /// Its brush number.
    pub number: u32,
    /// Which way the lines went there, when edges there were left out
    /// (`numbered`).
    pub way: Option<Vec3>,
}

/// An edge between two of the points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineEdge {
    pub ends: [u32; 2],
    /// Its brush number.
    pub number: u32,
}

/// Edges one after another, as far as they go without a fork.
#[derive(Debug, Clone, PartialEq)]
struct Chain {
    /// The points along it; of a closed one, each once.
    points: Vec<u32>,
    /// The edges, each from its point to the next (a closed one's last back to the first).
    edges: Vec<u32>,
    closed: bool,
}

impl Chain {
    /// Its point `i`, counting on round a closed one (`None`: past an end).
    fn point(&self, i: isize) -> Option<u32> {
        let len = self.points.len() as isize;
        let i = if self.closed { i.rem_euclid(len) } else { i };
        usize::try_from(i).ok().and_then(|i| self.points.get(i)).copied()
    }
}

impl LinePoint {
    fn between(a: &Self, b: &Self, t: f32, at: Vec3) -> Self {
        Self { at, rotation: a.rotation.lerp(b.rotation, t), scale: a.scale.lerp(b.scale, t), number: 0, way: None }
    }
}

impl Lines {
    /// The points and lines drawn in `entities`: every `Points` (with its
    /// `EdgeTopology`), where its entity is. A CSG object's pieces aren't
    /// drawn lines: left out.
    pub(super) fn of(entities: &Entities) -> Result<Self, String> {
        let mut out = Self::default();
        for (entity, to_scene) in entities.0.iter().zip(entities.placements()?) {
            let Some(points) = entity.get("Points").filter(|_| !entity.contains_key("Csg")) else { continue };
            let who = entity.get("name").and_then(Toml::as_str).unwrap_or("an entity without a name");
            let wrong = |what: &str, err: toml::de::Error| format!("`{who}`'s `{what}`: {}", err.message());
            let points: Points = points.clone().try_into().map_err(|err| wrong("Points", err))?;
            let edges: EdgeTopology = match entity.get("EdgeTopology") {
                Some(edges) => edges.clone().try_into().map_err(|err| wrong("EdgeTopology", err))?,
                None => EdgeTopology::default(),
            };
            let first = out.points.len() as u32;
            let numbers = points.channels.get::<u32>(BRUSH);
            let (rotations, scales) = (points.channels.get::<Vec3>("rotation"), points.channels.get::<Vec3>("scale"));
            out.points.extend(points.positions.iter().enumerate().map(|(i, &at)| LinePoint {
                at: to_scene.transform_point3(at),
                rotation: rotations.map_or(Vec3::ZERO, |r| r[i]),
                // (A point never given one has 0.)
                scale: scales.map(|s| s[i]).filter(|&s| s != Vec3::ZERO).unwrap_or(Vec3::ONE),
                number: numbers.map_or(0, |n| n[i]),
                way: None,
            }));
            let numbers = edges.channels.get::<u32>(BRUSH);
            for edge in 0..edges.len() as u32 {
                let ends = edges.ends(edge).unwrap_or_default();
                if let Some(past) = ends.into_iter().find(|&p| p as usize >= points.positions.len()) {
                    return Err(format!("`{who}`'s edge {edge} is to point {past}, which there isn't"));
                }
                out.edges.push(LineEdge { ends: ends.map(|p| first + p), number: numbers.map_or(0, |n| n[edge as usize]) });
            }
        }
        Ok(out)
    }

    /// Only the points and the edges numbered `number`, with the points those
    /// edges are between. A point still faces the way all the lines went.
    pub(super) fn numbered(&self, number: u32) -> Self {
        let edges: Vec<LineEdge> = self.edges.iter().filter(|e| e.number == number).copied().collect();
        let mut to = vec![None; self.points.len()];
        let mut points = Vec::new();
        for (i, (point, way)) in self.points.iter().zip(self.directions()).enumerate() {
            if point.number == number || edges.iter().any(|e| e.ends.contains(&(i as u32))) {
                to[i] = Some(points.len() as u32);
                points.push(LinePoint { way, ..*point });
            }
        }
        let edges = edges.into_iter().map(|e| LineEdge { ends: e.ends.map(|p| to[p as usize].expect("kept above")), ..e }).collect();
        Self { points, edges }
    }

    /// Its edges as chains: each from a point where it doesn't just go on
    /// (an end, a fork) to another, then those going round.
    fn chains(&self) -> Vec<Chain> {
        let mut at: Vec<Vec<u32>> = vec![Vec::new(); self.points.len()];
        // (An edge from a point to itself goes nowhere.)
        for (e, edge) in self.edges.iter().enumerate().filter(|(_, e)| e.ends[0] != e.ends[1]) {
            edge.ends.iter().for_each(|&p| at[p as usize].push(e as u32));
        }
        let mut done = vec![false; self.edges.len()];
        let mut follow = |from: u32, first: u32| -> Option<Chain> {
            let mut chain = Chain { points: vec![from], edges: Vec::new(), closed: false };
            let (mut point, mut edge) = (from, first);
            while !std::mem::replace(&mut done[edge as usize], true) {
                let [a, b] = self.edges[edge as usize].ends;
                point = if a == point { b } else { a };
                chain.edges.push(edge);
                if point == from && at[from as usize].len() == 2 {
                    chain.closed = true;
                    break;
                }
                chain.points.push(point);
                let [a, b] = at[point as usize][..] else { break };
                edge = if a == edge { b } else { a };
            }
            (!chain.edges.is_empty()).then_some(chain)
        };
        let mut out = Vec::new();
        for (p, edges) in at.iter().enumerate().filter(|(_, edges)| edges.len() != 2) {
            out.extend(edges.iter().filter_map(|&e| follow(p as u32, e)));
        }
        // What's left goes round: the way it was drawn.
        for (e, edge) in self.edges.iter().enumerate().filter(|(_, e)| e.ends[0] != e.ends[1]) {
            out.extend(follow(edge.ends[0], e as u32));
        }
        // An open one runs as most of it was drawn.
        for chain in out.iter_mut().filter(|c| !c.closed) {
            let along = chain.edges.iter().zip(&chain.points).filter(|&(&e, &p)| self.edges[e as usize].ends[0] == p).count();
            if along * 2 < chain.edges.len() {
                chain.points.reverse();
                chain.edges.reverse();
            }
        }
        out
    }

    /// These with each chain's points between its ends replaced: `inner`
    /// gives a chain's new points, and the number of each new edge.
    fn rechained(&self, inner: impl Fn(&Chain) -> (Vec<LinePoint>, Vec<u32>)) -> Result<Self, String> {
        let chains = self.chains();
        // Kept: points on their own, and where chains end and meet.
        let mut keep: Vec<bool> = vec![true; self.points.len()];
        chains.iter().flat_map(|c| &c.points).for_each(|&p| keep[p as usize] = false);
        for chain in chains.iter().filter(|c| !c.closed) {
            for end in [chain.points.first(), chain.points.last()].into_iter().flatten() {
                keep[*end as usize] = true;
            }
        }
        let mut out = Self::default();
        let mut to = vec![0; self.points.len()];
        for (i, point) in self.points.iter().enumerate().filter(|(i, _)| keep[*i]) {
            to[i] = out.points.len() as u32;
            out.points.push(*point);
        }
        for chain in &chains {
            let (points, numbers) = inner(chain);
            if out.points.len() + points.len() > MAX_POINTS {
                return Err(format!("more than {MAX_POINTS} points"));
            }
            let first = out.points.len() as u32;
            let mut along: Vec<u32> = (first..first + points.len() as u32).collect();
            out.points.extend(points);
            if chain.closed {
                along.extend(along.first().copied());
            } else {
                along.insert(0, to[chain.points[0] as usize]);
                along.extend(chain.points.last().map(|&p| to[p as usize]));
            }
            out.edges.extend(along.windows(2).zip(numbers).map(|(pair, number)| LineEdge { ends: [pair[0], pair[1]], number }));
        }
        Ok(out)
    }

    /// Curves through the same points: each edge as `steps` shorter ones.
    pub(super) fn curved(&self, steps: u32) -> Result<Self, String> {
        let edges = self.edges.len().saturating_mul(steps as usize);
        if edges > MAX_POINTS {
            return Err(format!("{edges} points: at most {MAX_POINTS}"));
        }
        self.rechained(|chain| {
            let get = |i: isize| chain.point(i).map(|p| &self.points[p as usize]);
            let (mut points, mut numbers) = (Vec::new(), Vec::new());
            for (i, &edge) in chain.edges.iter().enumerate() {
                let i = i as isize;
                let (Some(a), Some(b)) = (get(i), get(i + 1)) else { continue };
                // (An end is taken to go straight on.)
                let before = get(i - 1).map_or(a.at * 2.0 - b.at, |p| p.at);
                let after = get(i + 2).map_or(b.at * 2.0 - a.at, |p| p.at);
                if i > 0 || chain.closed {
                    points.push(*a);
                }
                points.extend((1..steps).map(|step| {
                    let t = step as f32 / steps as f32;
                    LinePoint::between(a, b, t, catmull_rom([before, a.at, b.at, after], t))
                }));
                numbers.extend(std::iter::repeat_n(self.edges[edge as usize].number, steps as usize));
            }
            (points, numbers)
        })
    }

    /// The same way in steps of about `spacing`: a whole number of them fits
    /// between one corner and the next (a turn of `corner` degrees or more),
    /// which stay, as ends and forks do; gentler bends are cut.
    pub(super) fn resampled(&self, spacing: f32, corner: f32) -> Result<Self, String> {
        if !(spacing > 0.0 && spacing.is_finite()) {
            return Err("spacing must be > 0".into());
        }
        let length = |edge: &LineEdge| { let [a, b] = edge.ends.map(|p| self.points[p as usize].at); a.distance(b) };
        let count = self.edges.iter().map(length).sum::<f32>() / spacing;
        if count > MAX_POINTS as f32 {
            return Err(format!("{count:.0} points: at most {MAX_POINTS}"));
        }
        self.rechained(|chain| {
            let point = |i: usize| &self.points[chain.point(i as isize).unwrap_or_default() as usize];
            let edge = |i: usize| &self.edges[chain.edges[i % chain.edges.len()] as usize];
            let count = chain.edges.len();
            let way = |i: usize| (point(i + 1).at - point(i).at).normalize_or_zero();
            let turns = |i: usize| way((i + count - 1) % count).angle_between(way(i)).to_degrees() >= corner;
            let mut stops: Vec<usize> = (if chain.closed { 0 } else { 1 }..count).filter(|&i| turns(i)).collect();
            // Round once from the first corner (or anywhere), or end to end.
            let start = if chain.closed { stops.first().copied().unwrap_or(0) } else { 0 };
            if stops.first() != Some(&start) {
                stops.insert(0, start);
            }
            stops.push(start + count);
            let (mut points, mut numbers) = (Vec::new(), Vec::new());
            for run in stops.windows(2) {
                let lengths: Vec<f32> = (run[0]..run[1]).map(|i| length(edge(i))).collect();
                let total: f32 = lengths.iter().sum();
                // (Round without a corner, it's still to go round.)
                let fewest = if chain.closed && stops.len() == 2 { 3 } else { 1 };
                let steps = ((total / spacing).round() as usize).max(fewest);
                let sample = |step: f32| {
                    let (mut i, mut left) = (0, total * step / steps as f32);
                    while i + 1 < lengths.len() && left > lengths[i] {
                        left -= lengths[i];
                        i += 1;
                    }
                    let t = if lengths[i] > 0.0 { (left / lengths[i]).clamp(0.0, 1.0) } else { 0.0 };
                    let (a, b) = (point(run[0] + i), point(run[0] + i + 1));
                    (LinePoint::between(a, b, t, a.at.lerp(b.at, t)), edge(run[0] + i).number)
                };
                if chain.closed || run[0] > 0 {
                    points.push(*point(run[0]));
                }
                points.extend((1..steps).map(|step| sample(step as f32).0));
                numbers.extend((0..steps).map(|step| sample(step as f32 + 0.5).1));
            }
            (points, numbers)
        })
    }

    /// Which way the lines go at each point (`None`: none do).
    fn directions(&self) -> Vec<Option<Vec3>> {
        let mut out: Vec<Option<Vec3>> = vec![None; self.points.len()];
        for chain in self.chains() {
            for (i, &point) in chain.points.iter().enumerate() {
                let here = self.points[point as usize].at;
                let to = |other: isize| chain.point(other).map_or(Vec3::ZERO, |p| (self.points[p as usize].at - here).normalize_or_zero());
                let (before, after) = (-to(i as isize - 1), to(i as isize + 1));
                let along = (before + after).try_normalize().or(after.try_normalize()).or(before.try_normalize());
                // (At a fork, the first's.)
                let slot = &mut out[point as usize];
                *slot = slot.or(along);
            }
        }
        out.iter_mut().zip(&self.points).for_each(|(way, point)| *way = point.way.or(*way));
        out
    }

    /// Where a copy at each point goes: upright, its +x the way the lines go
    /// there and turned `turn` degrees from it, by the point's own rotation
    /// and scale.
    pub(super) fn point_places(&self, turn: f32, scale: f32) -> Result<Vec<Transform>, String> {
        few_enough(self.points.len())?;
        let places = self.points.iter().zip(self.directions()).map(|(point, along)| {
            let heading = along.filter(|d| Vec2::new(d.x, d.z).length() > 1e-6).map_or(0.0, |d| (-d.z).atan2(d.x));
            let rotation = Quat::from_rotation_y(heading + turn.to_radians()) * Transform::rotation_from_degrees(point.rotation);
            Transform { translation: point.at, rotation, scale: point.scale * scale }
        });
        Ok(places.collect())
    }

    /// Where a copy on each edge goes: at its middle, its +x along it, made
    /// as long as the edge from `length` long.
    pub(super) fn edge_places(&self, length: f32) -> Result<Vec<Transform>, String> {
        few_enough(self.edges.len())?;
        if !(length > 0.0 && length.is_finite()) {
            return Err("length must be > 0".into());
        }
        let place = |edge: &LineEdge| {
            let [a, b] = edge.ends.map(|p| self.points[p as usize].at);
            let along = (b - a).try_normalize()?;
            // Level, unless it's straight up.
            let side = along.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::Z);
            let rotation = Quat::from_mat3(&Mat3::from_cols(along, side.cross(along), side));
            Some(Transform { translation: (a + b) * 0.5, rotation, scale: Vec3::new(a.distance(b) / length, 1.0, 1.0) })
        };
        Ok(self.edges.iter().filter_map(place).collect())
    }

    /// A chain's points without those on the one before (nowhere to go).
    fn path(&self, chain: &Chain) -> (Vec<Vec3>, bool) {
        let mut path: Vec<Vec3> = Vec::new();
        for at in chain.points.iter().map(|&p| self.points[p as usize].at) {
            if path.last().is_none_or(|last| last.distance(at) > 1e-5) {
                path.push(at);
            }
        }
        if chain.closed && path.len() > 1 && path[0].distance(path[path.len() - 1]) <= 1e-5 {
            path.pop();
        }
        let closed = chain.closed && path.len() > 2;
        (path, closed)
    }

    /// A round pipe along the lines, its open ends closed flat. `uv.x` goes
    /// round it, `uv.y` along, as far for its length as `x` for its girth.
    pub(super) fn pipe(&self, radius: f32, around: f32) -> Result<MeshData, String> {
        if !(radius > 0.0 && radius.is_finite()) || !(3.0..=256.0).contains(&around) {
            return Err("radius must be > 0, around 3 to 256".into());
        }
        let around = around as u32;
        let mut mesh = MeshData::default();
        for (path, closed) in self.chains().iter().map(|c| self.path(c)).filter(|(path, _)| path.len() > 1) {
            let rings = rings(&path, closed);
            // Carried along without twisting; a loop's twist, spread over it.
            let start = rings[0].along.any_orthonormal_vector();
            let mut sides = vec![start];
            for pair in rings.windows(2) {
                let side = sides[sides.len() - 1];
                sides.push((Quat::from_rotation_arc(pair[0].along, pair[1].along) * side).normalize());
            }
            let (first, last) = (&rings[0], &rings[rings.len() - 1]);
            let end = sides[sides.len() - 1];
            let twist = if closed { first.along.cross(start).dot(end).atan2(start.dot(end)) } else { 0.0 };
            let base = mesh.vertices.len() as u32;
            for (ring, side) in rings.iter().zip(&sides) {
                let side = Quat::from_axis_angle(ring.along, -twist * ring.distance / last.distance) * *side;
                let up = ring.along.cross(side);
                for k in 0..=around {
                    let u = k as f32 / around as f32;
                    let normal = side * (u * TAU).cos() + up * (u * TAU).sin();
                    // Mitred: pushed out where the way turns, so it stays as thick.
                    let out = normal + ring.out * normal.dot(ring.out) * (ring.miter - 1.0);
                    mesh.vertices.push(Vertex::new(ring.at + out * radius, normal, Vec2::new(u, ring.distance / (radius * TAU))));
                }
            }
            let stride = around + 1;
            for r in 0..rings.len() as u32 - 1 {
                for k in 0..around {
                    let a = base + r * stride + k;
                    mesh.indices.extend([a, a + 1, a + stride, a + 1, a + stride + 1, a + stride]);
                }
            }
            if !closed {
                for (ring, normal, r) in [(first, -first.along, 0), (last, last.along, rings.len() as u32 - 1)] {
                    let middle = mesh.vertices.len() as u32;
                    mesh.vertices.push(Vertex::new(ring.at, normal, Vec2::splat(0.5)));
                    for k in 0..=around {
                        let angle = k as f32 / around as f32 * TAU;
                        let at = Vec3::from(mesh.vertices[(base + r * stride + k) as usize].position);
                        mesh.vertices.push(Vertex::new(at, normal, Vec2::new(0.5 + 0.5 * angle.cos(), 0.5 + 0.5 * angle.sin())));
                    }
                    for k in 0..around {
                        let (a, b) = (middle + 1 + k, middle + 2 + k);
                        mesh.indices.extend(if r == 0 { [middle, b, a] } else { [middle, a, b] });
                    }
                }
            }
        }
        Ok(finished(mesh))
    }

    /// A flat strip `width` wide along the lines, facing up (a path, a
    /// road). `uv.x` goes across it, `uv.y` along: 1 every `width`.
    pub(super) fn ribbon(&self, width: f32) -> Result<MeshData, String> {
        if !(width > 0.0 && width.is_finite()) {
            return Err("width must be > 0".into());
        }
        let mut mesh = MeshData::default();
        for (path, closed) in self.chains().iter().map(|c| self.path(c)).filter(|(path, _)| path.len() > 1) {
            let rings = rings(&path, closed);
            let base = mesh.vertices.len() as u32;
            let mut right = Vec3::X;
            for ring in &rings {
                // (Straight up, it stays turned as it was.)
                right = ring.along.cross(Vec3::Y).try_normalize().unwrap_or(right);
                let normal = right.cross(ring.along).normalize_or(Vec3::Y);
                let out = right + ring.out * right.dot(ring.out) * (ring.miter - 1.0);
                for (side, u) in [(-0.5, 0.0), (0.5, 1.0)] {
                    mesh.vertices.push(Vertex::new(ring.at + out * width * side, normal, Vec2::new(u, ring.distance / width)));
                }
            }
            for r in 0..rings.len() as u32 - 1 {
                let a = base + r * 2;
                mesh.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
            }
        }
        Ok(finished(mesh))
    }
}

/// One place along a path swept.
struct Ring {
    at: Vec3,
    /// Halfway between the way here and the way on.
    along: Vec3,
    /// Towards the outside of the turn (zero where it goes straight).
    out: Vec3,
    /// How much further out the corner is.
    miter: f32,
    /// How far along the path.
    distance: f32,
}

/// `path`'s places (two at least, none twice in a row); a closed one's
/// first again at the end.
fn rings(path: &[Vec3], closed: bool) -> Vec<Ring> {
    let n = path.len();
    let count = if closed { n + 1 } else { n };
    let mut distance = 0.0;
    let ring = |i: usize| {
        let at = path[i % n];
        let before = (closed || i > 0).then(|| (at - path[(i + n - 1) % n]).normalize());
        let after = (closed || i + 1 < n).then(|| (path[(i + 1) % n] - at).normalize());
        let (before, after) = (before.or(after).unwrap_or(Vec3::X), after.or(before).unwrap_or(Vec3::X));
        if i > 0 {
            distance += at.distance(path[i - 1]);
        }
        // (A hairpin goes on as it came; a sharp corner's point is cut off.)
        let along = (before + after).try_normalize().unwrap_or(before);
        Ring { at, along, out: (before - after).normalize_or_zero(), miter: (1.0 / before.dot(along).max(1e-3)).min(4.0), distance }
    };
    (0..count).map(ring).collect()
}

/// `mesh` with its tangents; of nothing drawn, a triangle without area (a
/// mesh with nothing in it can't be drawn).
fn finished(mut mesh: MeshData) -> MeshData {
    if mesh.indices.is_empty() {
        mesh.vertices = vec![Vertex::new(Vec3::ZERO, Vec3::Y, Vec2::ZERO); 3];
        mesh.indices = vec![0, 1, 2];
    }
    mesh.compute_tangents();
    mesh
}

fn few_enough(copies: usize) -> Result<(), String> {
    match copies as f32 > MAX_COPIES {
        true => Err(format!("{copies} copies: at most {MAX_COPIES}")),
        false => Ok(()),
    }
}

/// The curve through the middle two of four points, `t` of the way.
fn catmull_rom([a, b, c, d]: [Vec3; 4], t: f32) -> Vec3 {
    0.5 * (b * 2.0 + (c - a) * t + (a * 2.0 - b * 5.0 + c * 4.0 - d) * t * t + (b * 3.0 - a - c * 3.0 + d) * t * t * t)
}

/// Where an entity's own `Transform` puts it, under its parent.
pub(super) fn placement(table: &toml::Table) -> Result<Affine3A, String> {
    let Some(transform) = table.get("Transform") else { return Ok(Affine3A::IDENTITY) };
    let transform: Transform = transform.clone().try_into().map_err(|err: toml::de::Error| format!("a `Transform`: {}", err.message()))?;
    Ok(Affine3A::from_scale_rotation_translation(transform.scale, transform.rotation, transform.translation))
}

/// `rotation` as a file's `rotation_degrees`.
pub(super) fn degrees(rotation: Quat) -> Vec3 {
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    Vec3::new(x, y, z).map(|v| (v.to_degrees() * 1e4).round() / 1e4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(points: &[[f32; 3]], edges: &[[u32; 2]]) -> Lines {
        Lines {
            points: points.iter().map(|&at| LinePoint { at: at.into(), rotation: Vec3::ZERO, scale: Vec3::ONE, number: 0, way: None }).collect(),
            edges: edges.iter().map(|&ends| LineEdge { ends, number: 0 }).collect(),
        }
    }

    fn square() -> Lines {
        lines(&[[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 0.0, 4.0], [0.0, 0.0, 4.0]], &[[0, 1], [1, 2], [2, 3], [3, 0]])
    }

    #[test]
    fn edges_are_chains_between_ends_and_forks() {
        // A T, whose stem was drawn towards it, and a square apart.
        let mut all = lines(&[[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [1.0, 0.0, 2.0], [1.0, 0.0, 1.0], [9.0; 3]], &[[0, 1], [1, 2], [3, 4], [4, 1]]);
        let chains = all.chains();
        let points: Vec<&[u32]> = chains.iter().map(|c| &c.points[..]).collect();
        assert_eq!(points, [&[0, 1][..], &[1, 2], &[3, 4, 1]]);
        // On its own, a point stays; the fork is one point still.
        let even = all.resampled(0.5, 30.0).unwrap();
        assert_eq!((even.points.len(), even.edges.len()), (5 + 1 + 1 + 3, 2 + 2 + 4));
        all.edges = vec![LineEdge { ends: [0, 0], number: 0 }];
        assert!(all.chains().is_empty(), "to itself: nowhere");
        let round = square().chains();
        assert_eq!((round.len(), &round[0].points[..], round[0].closed), (1, &[0, 1, 2, 3][..], true));
    }

    #[test]
    fn a_line_is_resampled_evenly_and_curved_through_its_points() {
        let bent = lines(&[[0.0; 3], [3.0, 0.0, 0.0], [3.0, 0.0, 2.0]], &[[0, 1], [1, 2]]);
        let even = bent.resampled(1.1, 30.0).unwrap();
        let at: Vec<Vec3> = even.points.iter().map(|p| p.at).collect();
        // (The ends first, as kept; five steps of 1.)
        assert_eq!(at, [[0.0; 3], [3.0, 0.0, 2.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [3.0, 0.0, 1.0]].map(Vec3::from));
        // A corner cut: three steps of 5/3.
        let cut = bent.resampled(2.0, 120.0).unwrap();
        assert!(cut.points.len() == 4 && cut.points[3].at.abs_diff_eq(Vec3::new(3.0, 0.0, 1.0 / 3.0), 1e-5), "{cut:?}");
        assert!(!cut.points.iter().any(|p| p.at == bent.points[1].at));
        // Round, without corners and from its second.
        assert_eq!(square().resampled(1.0, 120.0).unwrap().points.len(), 16);
        let mut square = square();
        square.points[0].at = Vec3::new(2.0, 0.0, -0.1); // (next to no turn there, more at the next)
        square.points[3].at = Vec3::new(-2.0, 0.0, 0.5);
        let round = square.resampled(1.0, 30.0).unwrap();
        assert!(round.edges.iter().all(|e| { let [a, b] = e.ends.map(|p| round.points[p as usize].at); a.distance(b) < 1.5 }), "{round:?}");
        assert_eq!(round.edges.len(), round.points.len());
        assert_eq!(self::square().resampled(1.0, 30.0).unwrap().points.len(), 16);
        let curve = bent.curved(4).unwrap();
        assert_eq!((curve.points.len(), curve.edges.len()), (9, 8));
        assert!(bent.points.iter().all(|p| curve.points.iter().any(|c| c.at.abs_diff_eq(p.at, 1e-5))), "{curve:?}");
        assert!(bent.resampled(0.0, 30.0).is_err() && bent.resampled(1e-9, 30.0).is_err());
    }

    #[test]
    fn copies_face_along_their_lines() {
        let places = square().point_places(0.0, 1.0).unwrap();
        // At a corner, halfway between both ways.
        let ahead = places[1].rotation * Vec3::X;
        assert!(ahead.abs_diff_eq(Vec3::new(1.0, 0.0, 1.0).normalize(), 1e-5), "{ahead}");
        let up = lines(&[[0.0; 3], [0.0, 2.0, 0.0], [0.0, 2.0, 3.0]], &[[0, 1], [1, 2]]);
        let rails = up.edge_places(0.5).unwrap();
        assert!((rails[0].rotation * Vec3::X).abs_diff_eq(Vec3::Y, 1e-5));
        assert!((rails[1].rotation * Vec3::Y).abs_diff_eq(Vec3::Y, 1e-5), "level");
        assert_eq!((rails[1].translation, rails[1].scale.x), (Vec3::new(0.0, 2.0, 1.5), 6.0));
    }

    /// Every triangle faces as its corners' normals do.
    fn faces_out(mesh: &MeshData) {
        for tri in mesh.indices.chunks(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices[i as usize]);
            let [pa, pb, pc] = [a, b, c].map(|v| Vec3::from(v.position));
            let normal: Vec3 = [a, b, c].iter().map(|v| Vec3::from(v.normal)).sum();
            assert!((pb - pa).cross(pc - pa).dot(normal) > 0.0, "{tri:?}");
        }
    }

    #[test]
    fn meshes_follow_lines() {
        for drawn in [square(), lines(&[[0.0; 3], [3.0, 0.0, 0.0], [3.0, 2.0, 2.0]], &[[0, 1], [1, 2]])] {
            let pipe = drawn.pipe(0.2, 8.0).unwrap();
            faces_out(&pipe);
            faces_out(&drawn.ribbon(0.5).unwrap());
            // As thick everywhere: no corner of it nearer a line than that.
            let near = |p: Vec3, e: &LineEdge| {
                let [a, b] = e.ends.map(|p| drawn.points[p as usize].at);
                p.distance(a + (b - a) * ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0))
            };
            for v in pipe.vertices.iter().filter(|v| v.uv != [0.5, 0.5]) {
                let to = drawn.edges.iter().map(|e| near(v.position.into(), e)).fold(f32::MAX, f32::min);
                assert!((0.199..0.3).contains(&to), "{to}");
            }
        }
        // A square's outside corner is out where the two sides meet.
        let strip = square().ribbon(1.0).unwrap();
        let corner = Vec3::new(4.5, 0.0, -0.5);
        assert!(strip.vertices.iter().any(|v| Vec3::from(v.position).abs_diff_eq(corner, 1e-5)), "{:?}", strip.vertices);
        // Nothing drawn: a mesh still, with nothing to see.
        assert_eq!(Lines::default().ribbon(1.0).unwrap().indices, [0, 1, 2]);
    }
}
