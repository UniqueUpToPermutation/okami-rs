//! A CSG face made whole again (docs/design/csg.md §3, "One polygon per
//! face"): the BSP leaves a face in many convex pieces, cut along the planes
//! of everything near it. Once the solid is built, each face's pieces are
//! merged into its outline and holes ([`merge_faces`]), triangulated once
//! ([`face_triangles`]), and T-junctions mended again against what's left.
//!
//! The pieces of one face share their edges exactly (welded, T-junctions
//! mended, `close`), so an edge two pieces share appears once each way:
//! those cancel, and what's left is the face's boundary, traced into loops.
//! Vertices along a straight stretch of a loop are dropped (put back by the
//! mending wherever a neighbour has a corner there). A face whose merge
//! doesn't hold up (loops not closing, an area that changed) keeps its
//! pieces.

use std::collections::{BTreeMap, HashMap};

use glam::{DVec2, DVec3};

use crate::csg::{CsgPolygon, Plane};

/// How close two vertices are to be one, and a vertex to a line to be on
/// it (world units; the CSG's own weld).
const WELD: f64 = 1e-6;

/// The vertices of a polygon, as bits (exact: welded vertices are copies).
fn key(v: DVec3) -> [u64; 3] {
    [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()]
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
        // Nothing to merge; still drop the vertices along its edges.
        let simple = simplify(pieces[0].vertices.clone());
        return (simple.len() >= 3).then(|| vec![CsgPolygon { vertices: simple, holes: Vec::new(), plane, face }]);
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
        let ring = simplify(ring);
        if ring.len() < 3 {
            continue;
        }
        let area = loop_area(&ring, normal);
        if area > WELD * WELD {
            outlines.push((ring, area, Vec::new()));
        } else if area < -WELD * WELD {
            holes.push(ring);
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

/// `ring` without repeated vertices or vertices along a straight stretch
/// (nor spikes running out and back).
fn simplify(mut ring: Vec<DVec3>) -> Vec<DVec3> {
    let mut changed = true;
    while changed && ring.len() >= 3 {
        changed = false;
        let mut i = 0;
        while i < ring.len() && ring.len() >= 3 {
            let n = ring.len();
            let (a, v, b) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
            if v == a || on_line(v, a, b) {
                ring.remove(i);
                changed = true;
            } else {
                i += 1;
            }
        }
    }
    ring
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

/// Whether `v` lies strictly inside the segment from `a` to `b`.
fn on_segment(v: DVec3, a: DVec3, b: DVec3) -> bool {
    let along = b - a;
    let length_sq = along.length_squared();
    if length_sq <= WELD * WELD || v == a || v == b {
        return false;
    }
    let t = (v - a).dot(along) / length_sq;
    t > 0.0 && t < 1.0 && (a + along * t).distance(v) < WELD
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
            if let Some(&m) = points.iter().find(|&&m| on_segment(m, p, q)) {
                split_at(points, [p, m, r], normal, out, depth + 1);
                split_at(points, [m, q, r], normal, out, depth + 1);
                return;
            }
        }
    }
    out.push([a, b, c]);
}

/// Puts into every ring the vertices of the others lying along its edges,
/// so neighbouring polygons share their edges' vertices exactly.
pub(crate) fn mend(polygons: &mut [CsgPolygon]) {
    let mut seen: HashMap<[u64; 3], ()> = HashMap::new();
    let mut unique: Vec<DVec3> = Vec::new();
    for polygon in polygons.iter() {
        for &v in std::iter::once(&polygon.vertices).chain(&polygon.holes).flatten() {
            if seen.insert(key(v), ()).is_none() {
                unique.push(v);
            }
        }
    }
    // A coarse grid over the vertices, so each edge looks only near itself.
    let cell = {
        let (low, high) = unique.iter().fold((DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)), |(l, h), &v| (l.min(v), h.max(v)));
        let extent = (high - low).max_element().max(1e-3);
        (extent / (unique.len() as f64).cbrt().max(1.0)).max(1e-3)
    };
    let to_cell = |v: DVec3| ((v.x / cell).floor() as i64, (v.y / cell).floor() as i64, (v.z / cell).floor() as i64);
    let mut grid: HashMap<(i64, i64, i64), Vec<DVec3>> = HashMap::new();
    for &v in &unique {
        grid.entry(to_cell(v)).or_default().push(v);
    }
    let along_edge = |a: DVec3, b: DVec3| -> Vec<DVec3> {
        let (low, high) = (to_cell(a.min(b) - DVec3::splat(WELD)), to_cell(a.max(b) + DVec3::splat(WELD)));
        let cells = ((high.0 - low.0 + 1) * (high.1 - low.1 + 1) * (high.2 - low.2 + 1)) as usize;
        let mut on: Vec<(f64, DVec3)> = Vec::new();
        let mut look = |v: DVec3| {
            if on_segment(v, a, b) {
                on.push(((v - a).dot(b - a), v));
            }
        };
        if cells > unique.len() {
            unique.iter().for_each(|&v| look(v));
        } else {
            for x in low.0..=high.0 {
                for y in low.1..=high.1 {
                    for z in low.2..=high.2 {
                        grid.get(&(x, y, z)).into_iter().flatten().for_each(|&v| look(v));
                    }
                }
            }
        }
        on.sort_by(|x, y| x.0.total_cmp(&y.0));
        on.into_iter().map(|(_, v)| v).collect()
    };
    for polygon in polygons.iter_mut() {
        for ring in std::iter::once(&mut polygon.vertices).chain(polygon.holes.iter_mut()) {
            let n = ring.len();
            let mut with = Vec::with_capacity(n);
            for i in 0..n {
                let (a, b) = (ring[i], ring[(i + 1) % n]);
                with.push(a);
                with.extend(along_edge(a, b));
            }
            *ring = with;
        }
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
        let merged = merge_faces(pieces);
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
        let merged = merge_faces(pieces);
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
        let merged = merge_faces(vec![square(0.0, 0.0, 1.0), square(1.0, -1.0, 1.0)]);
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
