//! A CSG face made whole again (docs/design/csg.md §3, "One polygon per
//! face"): the BSP leaves a face in many convex pieces, cut along the planes
//! of everything near it. Once the solid is built, each face's pieces are
//! made to meet exactly ([`close`]), merged into its outline and holes
//! ([`merge_faces`]), rid of the corners the cuts left ([`drop_straight`])
//! and triangulated once ([`face_triangles`]).
//!
//! Closed is a matter of counting: every side of a polygon has another
//! running back along it, between the same two vertices to the bit.
//! [`close`] makes it so, and what follows keeps it so:
//!
//! - An edge two pieces of a face share appears once each way: those
//!   cancel, and what's left is the face's boundary, traced into loops. A
//!   face whose merge doesn't hold up (loops not closing, an area that
//!   changed) keeps its pieces.
//! - A vertex along a straight stretch is dropped from every polygon that
//!   has it or, if it's a corner of one, from none.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::{DVec2, DVec3};

use crate::csg::{CsgPolygon, Plane, WELD};

/// The furthest [`close`] moves a vertex to meet a neighbour's (world
/// units). A vertex up to `PLANE_EPSILON` off a plane counts as on it, so
/// where two faces meet at a shallow angle, each may have their shared
/// corner that much over the angle's sine from the other's. A gap wider
/// than this is no such thing, and is left.
const STITCH: f64 = 1e-3;

/// The vertices of a polygon, as bits (exact: welded vertices are copies;
/// `+ 0.0`: -0 is 0).
fn key(v: DVec3) -> [u64; 3] {
    (v + 0.0).to_array().map(f64::to_bits)
}

/// Vertices made one where they're within `reach` of each other: each
/// moves to the first seen there.
struct Welder {
    reach: f64,
    cells: HashMap<[i64; 3], Vec<DVec3>>,
}

impl Welder {
    fn new(reach: f64) -> Self {
        Self { reach, cells: HashMap::new() }
    }

    /// Where `v` goes.
    fn weld(&mut self, v: DVec3) -> DVec3 {
        // Cells wider than the reach, so few vertices look in more than one.
        let cell = |p: DVec3| (p / (self.reach * 8.0)).floor().to_array().map(|c| c as i64);
        let (low, high) = (cell(v - self.reach), cell(v + self.reach));
        for x in low[0]..=high[0] {
            for y in low[1]..=high[1] {
                for z in low[2]..=high[2] {
                    let near = self.cells.get(&[x, y, z]).and_then(|c| c.iter().find(|w| w.distance(v) < self.reach));
                    if let Some(&w) = near {
                        return w;
                    }
                }
            }
        }
        self.cells.entry(cell(v)).or_default().push(v);
        v
    }
}

/// The polygon's rings, to change.
fn rings_mut(polygon: &mut CsgPolygon) -> impl Iterator<Item = &mut Vec<DVec3>> {
    std::iter::once(&mut polygon.vertices).chain(&mut polygon.holes)
}

/// Every vertex moved to where `to` says; polygons left without three go
/// (their sides run back along each other).
fn move_vertices(polygons: &mut Vec<CsgPolygon>, mut to: impl FnMut(DVec3) -> DVec3) {
    for ring in polygons.iter_mut().flat_map(rings_mut) {
        ring.iter_mut().for_each(|v| *v = to(*v));
        ring.dedup();
        while ring.len() > 1 && ring.first() == ring.last() {
            ring.pop();
        }
    }
    polygons.retain(|p| p.vertices.len() >= 3);
}

/// `polygons` (a solid's pieces, no holes yet) made to meet exactly:
/// vertices within [`WELD`] made one, the vertices of others along each
/// side put into it, then what's still open stitched.
pub(crate) fn close(mut polygons: Vec<CsgPolygon>) -> Vec<CsgPolygon> {
    let mut welder = Welder::new(WELD);
    move_vertices(&mut polygons, |v| welder.weld(v));
    let all = Vertices::new(polygons.iter().flat_map(CsgPolygon::rings).flatten().copied());
    mend(&mut polygons, &all, WELD, |_| true);
    stitch(&mut polygons);
    polygons
}

/// The sides no other runs back along, once each.
fn open_sides(polygons: &[CsgPolygon]) -> Vec<[DVec3; 2]> {
    let mut sides: HashMap<[[u64; 3]; 2], i32> = HashMap::new();
    let all = || polygons.iter().flat_map(CsgPolygon::rings).flat_map(|r| (0..r.len()).map(move |i| [r[i], r[(i + 1) % r.len()]]));
    for side in all() {
        *sides.entry(side.map(key)).or_default() += 1;
    }
    all()
        .filter(|&[a, b]| {
            let back = sides.get(&[b, a].map(key)).copied().unwrap_or(0);
            sides.get_mut(&[a, b].map(key)).is_some_and(|n| {
                let open = *n > back;
                *n -= i32::from(open);
                open
            })
        })
        .collect()
}

/// Closes the slits left where neighbours have a shared corner a little
/// apart ([`STITCH`]): only the open sides and their vertices are touched,
/// first those hardly apart, then further, so nothing moves more than it
/// has to. A vertex moves in every polygon that has it, so nothing opens.
fn stitch(polygons: &mut Vec<CsgPolygon>) {
    let mut reach = WELD;
    while reach < STITCH {
        reach = (reach * 4.0).min(STITCH);
        let open = open_sides(polygons);
        if open.is_empty() {
            return;
        }
        let mut welder = Welder::new(reach);
        let moved: HashMap<[u64; 3], DVec3> = open.iter().flatten().map(|&v| (key(v), welder.weld(v))).collect();
        move_vertices(polygons, |v| moved.get(&key(v)).copied().unwrap_or(v));
        let open = open_sides(polygons);
        let ends = Vertices::new(open.iter().flatten().copied());
        let sides: HashSet<[[u64; 3]; 2]> = open.iter().map(|side| side.map(key)).collect();
        mend(polygons, &ends, reach, |side| sides.contains(&side.map(key)));
    }
}

/// Twice the signed area of `points` seen along `normal` (positive:
/// anticlockwise from the front).
pub(crate) fn loop_area(points: &[DVec3], normal: DVec3) -> f64 {
    let mut twice = DVec3::ZERO;
    for i in 0..points.len() {
        twice += points[i].cross(points[(i + 1) % points.len()]);
    }
    twice.dot(normal)
}

/// Each face's pieces (welded, closed) merged into one polygon per region:
/// its outline anticlockwise from the front, its holes clockwise.
pub(crate) fn merge_faces(polygons: Vec<CsgPolygon>) -> Vec<CsgPolygon> {
    // By face, and by plane within a face (a face is flat, but cut pieces
    // could in principle face both ways).
    let mut groups: Vec<Vec<CsgPolygon>> = Vec::new();
    let mut of: HashMap<crate::csg::FaceId, Vec<usize>> = HashMap::new();
    for polygon in polygons {
        let candidates = of.entry(polygon.face).or_default();
        let same = candidates.iter().copied().find(|&g| same_plane(&groups[g][0].plane, &polygon.plane));
        match same {
            Some(g) => groups[g].push(polygon),
            None => {
                candidates.push(groups.len());
                groups.push(vec![polygon]);
            }
        }
    }
    let mut out = Vec::new();
    for pieces in groups {
        match merge(&pieces) {
            Some(merged) => out.extend(merged),
            None => out.extend(pieces),
        }
    }
    out
}

fn same_plane(a: &Plane, b: &Plane) -> bool {
    a.normal.dot(b.normal) > 1.0 - 1e-9 && (a.w - b.w).abs() < WELD
}

/// One face's pieces as polygons with holes; None if the merge doesn't hold
/// up (the pieces are kept instead).
fn merge(pieces: &[CsgPolygon]) -> Option<Vec<CsgPolygon>> {
    let first = pieces.first()?;
    let (plane, face, normal) = (first.plane, first.face, first.plane.normal);
    if pieces.len() == 1 && pieces[0].holes.is_empty() {
        return None; // nothing to merge
    }

    // The vertices, numbered, and the edges no other piece runs back along.
    let mut index: HashMap<[u64; 3], u32> = HashMap::new();
    let mut points: Vec<DVec3> = Vec::new();
    let mut number = |v: DVec3| {
        *index.entry(key(v)).or_insert_with(|| {
            points.push(v);
            (points.len() - 1) as u32
        })
    };
    // Ordered (vertices numbered as the pieces come), so the same pieces
    // always trace the same loops: the same solid from the same edits.
    let mut count: BTreeMap<(u32, u32), i32> = BTreeMap::new();
    for piece in pieces {
        for ring in std::iter::once(&piece.vertices).chain(&piece.holes) {
            let ids: Vec<u32> = ring.iter().map(|&v| number(v)).collect();
            for i in 0..ids.len() {
                let (a, b) = (ids[i], ids[(i + 1) % ids.len()]);
                if a == b {
                    continue;
                }
                match count.get_mut(&(b, a)) {
                    Some(n) if *n > 0 => *n -= 1,
                    _ => *count.entry((a, b)).or_default() += 1,
                }
            }
        }
    }
    let mut outgoing: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut left = 0usize;
    for (&(a, b), &n) in &count {
        for _ in 0..n.max(0) {
            outgoing.entry(a).or_default().push(b);
            left += 1;
        }
    }

    // The boundary traced into loops, the face always on the left: where
    // several edges leave a vertex (regions or holes meeting at a point),
    // the one turning furthest left, so each loop stays simple.
    let mut loops: Vec<Vec<DVec3>> = Vec::new();
    while left > 0 {
        let (&start, _) = outgoing.iter().find(|(_, to)| !to.is_empty())?;
        let mut ring = vec![start];
        let mut at = start;
        let mut from: Option<u32> = None;
        loop {
            let to = outgoing.get_mut(&at)?;
            let pick = match from {
                Some(from) if to.len() > 1 => {
                    let incoming = points[at as usize] - points[from as usize];
                    let turn = |&w: &u32| {
                        let out = points[w as usize] - points[at as usize];
                        incoming.cross(out).dot(normal).atan2(incoming.dot(out))
                    };
                    (0..to.len()).max_by(|&x, &y| turn(&to[x]).total_cmp(&turn(&to[y])))?
                }
                _ => 0,
            };
            let next = to.swap_remove(pick);
            left -= 1;
            if next == start {
                break;
            }
            if ring.len() > points.len() {
                return None; // going round and round: something's broken
            }
            ring.push(next);
            from = Some(at);
            at = next;
        }
        loops.push(ring.into_iter().map(|i| points[i as usize]).collect());
    }

    // Outlines and holes, each hole in the smallest outline around it.
    let mut outlines: Vec<(Vec<DVec3>, f64, Vec<Vec<DVec3>>)> = Vec::new();
    let mut holes: Vec<Vec<DVec3>> = Vec::new();
    for ring in loops {
        let area = loop_area(&ring, normal);
        if area > WELD * WELD {
            outlines.push((ring, area, Vec::new()));
        } else if area < -WELD * WELD {
            holes.push(ring);
        } else if ring.len() > 2 {
            return None; // a slit: without it the solid would be open
        }
    }
    for hole in holes {
        // A point just beside the hole's first edge, on the face's side.
        let (a, b) = (hole[0], hole[1]);
        let beside = (a + b) * 0.5 + normal.cross(b - a).normalize_or_zero() * (a.distance(b) * 1e-3).min(1e-3);
        let around = outlines
            .iter_mut()
            .filter(|(outline, ..)| ring_contains(outline, normal, beside))
            .min_by(|x, y| x.1.total_cmp(&y.1))?;
        around.2.push(hole);
    }
    let merged: Vec<CsgPolygon> =
        outlines.into_iter().map(|(vertices, _, holes)| CsgPolygon { vertices, holes, plane, face }).collect();

    // It holds up if its triangles cover what the pieces did.
    let before: f64 = pieces.iter().map(CsgPolygon::area).sum();
    let after: f64 = merged.iter().map(|p| face_triangles(p).iter().map(|&[a, b, c]| triangle_area(a, b, c, normal)).sum::<f64>()).sum();
    ((after - before).abs() <= before * 1e-6 + 1e-9).then_some(merged)
}

/// `polygons` (closed) without the vertices along straight stretches: a
/// vertex goes from every ring that has it, or, a corner of any, stays in
/// them all. The sides either side of it become one in each, still running
/// back along each other, so what's closed stays closed. (Each ring
/// deciding alone, one could keep what its neighbour dropped, as each
/// vertex dropped shifts the line the next is judged by.)
pub(crate) fn drop_straight(mut polygons: Vec<CsgPolygon>) -> Vec<CsgPolygon> {
    /// A vertex in a ring, and its neighbours there.
    struct Stop {
        vertex: usize,
        before: usize,
        after: usize,
        dropped: bool,
    }
    let mut index: HashMap<[u64; 3], usize> = HashMap::new();
    let mut vertices: Vec<DVec3> = Vec::new();
    let mut stops: Vec<Stop> = Vec::new();
    let mut at: Vec<Vec<usize>> = Vec::new();
    for ring in polygons.iter().flat_map(CsgPolygon::rings) {
        let (first, n) = (stops.len(), ring.len());
        for (i, &v) in ring.iter().enumerate() {
            let vertex = *index.entry(key(v)).or_insert_with(|| {
                vertices.push(v);
                at.push(Vec::new());
                vertices.len() - 1
            });
            at[vertex].push(stops.len());
            stops.push(Stop { vertex, before: first + (i + n - 1) % n, after: first + (i + 1) % n, dropped: false });
        }
    }
    // Until nothing goes: dropping one makes its neighbours' stretches longer.
    let mut left: Vec<usize> = (0..vertices.len()).collect();
    loop {
        let count = left.len();
        left.retain(|&vertex| {
            // Between the same two everywhere, and straight.
            let mut ends = at[vertex].iter().map(|&s| {
                let (a, b) = (stops[stops[s].before].vertex, stops[stops[s].after].vertex);
                (a.min(b), a.max(b))
            });
            let Some((a, b)) = ends.next() else { return false };
            if ends.any(|e| e != (a, b)) || !on_line(vertices[vertex], vertices[a], vertices[b]) {
                return true;
            }
            for &s in &at[vertex] {
                let (before, after) = (stops[s].before, stops[s].after);
                stops[before].after = after;
                stops[after].before = before;
                stops[s].dropped = true;
            }
            false
        });
        if left.len() == count {
            break;
        }
    }
    let mut stops = stops.into_iter();
    for ring in polygons.iter_mut().flat_map(rings_mut) {
        ring.retain(|_| stops.next().is_some_and(|s| !s.dropped));
    }
    polygons.iter_mut().for_each(|p| p.holes.retain(|h| h.len() >= 3));
    polygons.retain(|p| p.vertices.len() >= 3);
    polygons
}

/// Whether `v` lies on the line through `a` and `b` (within [`WELD`]).
fn on_line(v: DVec3, a: DVec3, b: DVec3) -> bool {
    let along = b - a;
    let length_sq = along.length_squared();
    if length_sq <= WELD * WELD {
        return v.distance(a) < WELD;
    }
    let t = (v - a).dot(along) / length_sq;
    (a + along * t).distance(v) < WELD
}

/// Whether `v` lies strictly inside the segment from `a` to `b`, within
/// `reach` of it.
fn on_segment(v: DVec3, a: DVec3, b: DVec3, reach: f64) -> bool {
    let along = b - a;
    let length_sq = along.length_squared();
    if length_sq <= reach * reach || v == a || v == b {
        return false;
    }
    let t = (v - a).dot(along) / length_sq;
    t > 0.0 && t < 1.0 && (a + along * t).distance(v) < reach
}

/// Two directions across the plane of `normal`, for flat coordinates.
fn basis(normal: DVec3) -> (DVec3, DVec3) {
    let u = normal.any_orthonormal_vector();
    (u, normal.cross(u))
}

/// Whether `p` (on the ring's plane) is inside `ring` (even–odd).
pub(crate) fn ring_contains(ring: &[DVec3], normal: DVec3, p: DVec3) -> bool {
    let (u, v) = basis(normal);
    let flat = |q: DVec3| DVec2::new((q - p).dot(u), (q - p).dot(v));
    let mut inside = false;
    for i in 0..ring.len() {
        let (a, b) = (flat(ring[i]), flat(ring[(i + 1) % ring.len()]));
        if (a.y > 0.0) != (b.y > 0.0) && a.x + (b.x - a.x) * (-a.y) / (b.y - a.y) > 0.0 {
            inside = !inside;
        }
    }
    inside
}

fn triangle_area(a: DVec3, b: DVec3, c: DVec3, normal: DVec3) -> f64 {
    (b - a).cross(c - a).dot(normal) * 0.5
}

/// A polygon with holes as triangles anticlockwise from the front, none of
/// zero area, every vertex of its rings used: a triangle with a ring's
/// vertex along an edge (a T-junction a neighbour needs) is split there.
pub(crate) fn face_triangles(polygon: &CsgPolygon) -> Vec<[DVec3; 3]> {
    let normal = polygon.plane.normal;
    let rings: Vec<&Vec<DVec3>> = std::iter::once(&polygon.vertices).chain(&polygon.holes).collect();
    let all: Vec<DVec3> = rings.iter().flat_map(|r| r.iter().copied()).collect();
    if all.len() < 3 {
        return Vec::new();
    }
    let (u, v) = basis(normal);
    let origin = all[0];
    let flat: Vec<[f64; 2]> = all.iter().map(|&q| [(q - origin).dot(u), (q - origin).dot(v)]).collect();
    let mut starts: Vec<u32> = Vec::new();
    let mut at = 0usize;
    for ring in &rings[..rings.len() - 1] {
        at += ring.len();
        starts.push(at as u32);
    }
    let mut indices: Vec<u32> = Vec::new();
    earcut::Earcut::new().earcut(flat.iter().copied(), &starts, &mut indices);

    let mut out = Vec::with_capacity(indices.len() / 3 + 8);
    for t in indices.as_chunks::<3>().0 {
        let (a, b, c) = (all[t[0] as usize], all[t[1] as usize], all[t[2] as usize]);
        let (b, c) = if triangle_area(a, b, c, normal) < 0.0 { (c, b) } else { (b, c) };
        split_at(&all, [a, b, c], normal, &mut out, 0);
    }
    out
}

/// `triangle` into `out`, split wherever one of `points` lies along an edge.
fn split_at(points: &[DVec3], [a, b, c]: [DVec3; 3], normal: DVec3, out: &mut Vec<[DVec3; 3]>, depth: usize) {
    if triangle_area(a, b, c, normal) <= WELD * WELD {
        return;
    }
    if depth < 64 {
        for [p, q, r] in [[a, b, c], [b, c, a], [c, a, b]] {
            if let Some(&m) = points.iter().find(|&&m| on_segment(m, p, q, WELD)) {
                split_at(points, [p, m, r], normal, out, depth + 1);
                split_at(points, [m, q, r], normal, out, depth + 1);
                return;
            }
        }
    }
    out.push([a, b, c]);
}

/// Vertices (each once) in a coarse grid, so a side looks only near itself.
struct Vertices {
    all: Vec<DVec3>,
    cell: f64,
    cells: HashMap<[i64; 3], Vec<DVec3>>,
}

impl Vertices {
    fn new(vertices: impl Iterator<Item = DVec3>) -> Self {
        let mut seen: HashSet<[u64; 3]> = HashSet::new();
        let all: Vec<DVec3> = vertices.filter(|&v| seen.insert(key(v))).collect();
        let (low, high) = all.iter().fold((DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)), |(l, h), &v| (l.min(v), h.max(v)));
        let extent = (high - low).max_element().max(1e-3);
        let cell = (extent / (all.len() as f64).cbrt().max(1.0)).max(1e-3);
        let mut made = Self { all, cell, cells: HashMap::new() };
        for &v in &made.all {
            made.cells.entry(made.to_cell(v)).or_default().push(v);
        }
        made
    }

    fn to_cell(&self, v: DVec3) -> [i64; 3] {
        (v / self.cell).floor().to_array().map(|c| c as i64)
    }

    /// Those along the side from `a` to `b`, within `reach` of it, in order.
    fn along(&self, a: DVec3, b: DVec3, reach: f64) -> Vec<DVec3> {
        let (low, high) = (self.to_cell(a.min(b) - reach), self.to_cell(a.max(b) + reach));
        let cells: i64 = (0..3).map(|i| high[i] - low[i] + 1).product();
        let mut on: Vec<(f64, DVec3)> = Vec::new();
        let mut look = |v: DVec3| {
            if on_segment(v, a, b, reach) {
                on.push(((v - a).dot(b - a), v));
            }
        };
        if cells as usize > self.all.len() {
            self.all.iter().for_each(|&v| look(v));
        } else {
            for x in low[0]..=high[0] {
                for y in low[1]..=high[1] {
                    for z in low[2]..=high[2] {
                        self.cells.get(&[x, y, z]).into_iter().flatten().for_each(|&v| look(v));
                    }
                }
            }
        }
        on.sort_by(|x, y| x.0.total_cmp(&y.0));
        on.into_iter().map(|(_, v)| v).collect()
    }
}

/// Puts into every side `which` picks the `vertices` lying along it (within
/// `reach`), so neighbouring polygons share their sides' vertices exactly.
fn mend(polygons: &mut [CsgPolygon], vertices: &Vertices, reach: f64, which: impl Fn([DVec3; 2]) -> bool) {
    for ring in polygons.iter_mut().flat_map(rings_mut) {
        let n = ring.len();
        let mut with = Vec::with_capacity(n);
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            with.push(a);
            if which([a, b]) {
                with.extend(vertices.along(a, b, reach));
            }
        }
        *ring = with;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::csg::FaceId;

    fn square(x: f64, z: f64, size: f64) -> CsgPolygon {
        // On y = 0 facing up: anticlockwise from above is +x then -z.
        let vertices = vec![
            DVec3::new(x, 0.0, z),
            DVec3::new(x + size, 0.0, z),
            DVec3::new(x + size, 0.0, z - size),
            DVec3::new(x, 0.0, z - size),
        ];
        CsgPolygon { vertices, holes: Vec::new(), plane: Plane { normal: DVec3::Y, w: 0.0 }, face: FaceId { primitive: 1, face: 0 } }
    }

    #[test]
    fn a_grid_of_pieces_is_one_square() {
        let pieces: Vec<CsgPolygon> = (0..3).flat_map(|i| (0..3).map(move |j| square(i as f64, -(j as f64), 1.0))).collect();
        let merged = drop_straight(merge_faces(pieces));
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].vertices.len(), 4, "{:?}", merged[0].vertices);
        assert!(merged[0].holes.is_empty());
        assert!((merged[0].area() - 9.0).abs() < 1e-9);
        assert_eq!(face_triangles(&merged[0]).len(), 2);
    }

    #[test]
    fn a_ring_of_pieces_has_a_hole() {
        // 3 × 3 without its middle.
        let pieces: Vec<CsgPolygon> = (0..3)
            .flat_map(|i| (0..3).map(move |j| (i, j)))
            .filter(|&(i, j)| (i, j) != (1, 1))
            .map(|(i, j)| square(i as f64, -(j as f64), 1.0))
            .collect();
        let merged = drop_straight(merge_faces(pieces));
        assert_eq!(merged.len(), 1);
        assert_eq!((merged[0].vertices.len(), merged[0].holes.len()), (4, 1));
        assert_eq!(merged[0].holes[0].len(), 4);
        assert!((merged[0].area() - 8.0).abs() < 1e-9);
        let triangles = face_triangles(&merged[0]);
        let area: f64 = triangles.iter().map(|&[a, b, c]| triangle_area(a, b, c, DVec3::Y)).sum();
        assert!((area - 8.0).abs() < 1e-9);
        assert!(triangles.iter().all(|&[a, b, c]| triangle_area(a, b, c, DVec3::Y) > 0.0));
        assert!(!ring_contains(&merged[0].vertices, DVec3::Y, DVec3::new(5.0, 0.0, 0.0)));
        assert!(ring_contains(&merged[0].vertices, DVec3::Y, DVec3::new(1.5, 0.0, -1.5)));
    }

    #[test]
    fn regions_meeting_at_a_corner_stay_two() {
        let merged = drop_straight(merge_faces(vec![square(0.0, 0.0, 1.0), square(1.0, -1.0, 1.0)]));
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().all(|p| p.vertices.len() == 4 && p.holes.is_empty()));
    }

    #[test]
    fn vertices_along_an_edge_split_its_triangles() {
        // A square whose bottom edge has a neighbour's corner in its middle.
        let mut polygon = square(0.0, 0.0, 2.0);
        polygon.vertices.insert(1, DVec3::new(1.0, 0.0, 0.0));
        let triangles = face_triangles(&polygon);
        let uses = triangles.iter().flatten().any(|&v| v == DVec3::new(1.0, 0.0, 0.0));
        assert!(uses, "{triangles:?}");
        let area: f64 = triangles.iter().map(|&[a, b, c]| triangle_area(a, b, c, DVec3::Y)).sum();
        assert!((area - 4.0).abs() < 1e-9);
    }
}
