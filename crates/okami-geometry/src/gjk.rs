//! GJK and EPA: the distance between two convex cores, and how deep they
//! go into each other when they overlap. Crate-private; the queries built on
//! them are in [`crate::contact`].
//!
//! Both work on the **Minkowski difference** `A − B` (every `a − b`), which
//! is never built: its farthest point along `d` is `support_A(d) −
//! support_B(−d)`. A and B overlap exactly when it holds the origin, and
//! their distance is the origin's distance from it.
//!
//! - **GJK** (Gilbert, Johnson and Keerthi, 1988) keeps a simplex (a point,
//!   segment, triangle or tetrahedron) of such points. Each round it keeps
//!   the part of the simplex nearest the origin and adds the farthest point
//!   towards the origin, until no point comes nearer (the distance, and the
//!   closest points by the same weights on A's and B's points) or the
//!   simplex holds the origin (overlap). The closest point on a simplex is
//!   found as in Ericson's *Real-Time Collision Detection* (§5.1).
//! - **EPA** (the expanding polytope algorithm, van den Bergen) goes on
//!   from GJK's last simplex when they overlap: it grows a polytope inside
//!   `A − B` towards the face nearest the origin, which gives the shortest
//!   way out (the penetration's direction and depth).
//!
//! Nothing allocates: simplices and polytopes are fixed-size arrays.

use glam::{DVec3, Vec3};

use crate::convex::Core;

/// A point of the Minkowski difference and the two points it came from.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Vertex {
    pub w: Vec3,
    pub a: Vec3,
    pub b: Vec3,
}

fn vertex(a: &Core, b: &Core, d: Vec3) -> Vertex {
    let (pa, pb) = (a.support(d), b.support(-d));
    Vertex { w: pa - pb, a: pa, b: pb }
}

/// What GJK found.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Gjk {
    /// The cores' distance; 0 when they overlap or touch.
    pub distance: f32,
    /// The closest points of A's and B's cores (when apart).
    pub point_a: Vec3,
    pub point_b: Vec3,
    /// From B's core towards A's (unit length, when apart). Not `point_a −
    /// point_b` normalized: with the cores a hair apart, rounding in those
    /// points would turn it by degrees. Ending on a triangle (the usual
    /// case near contact), it's the triangle's normal, exact at any gap.
    pub normal: Vec3,
    pub overlap: bool,
    /// The last simplex: where EPA starts.
    pub simplex: [Vertex; 4],
    pub count: usize,
}

const MAX_ITERATIONS: usize = 64;

/// The distance between two cores, and their closest points.
pub(crate) fn gjk(a: &Core, b: &Core) -> Gjk {
    let start = a.any_point() - b.any_point();
    let d = if start.length_squared() > 0.0 { -start } else { Vec3::X };
    let mut simplex = [vertex(a, b, d), Vertex::default(), Vertex::default(), Vertex::default()];
    let mut count = 1;
    let mut lambda = [1.0, 0.0, 0.0, 0.0];
    // The nearest simplex so far: each round must beat it, or it stands.
    // (Near contact, a nearly flat simplex can lose precision and come back
    // farther; without this GJK would circle there.)
    let mut best = (simplex, lambda, count, f32::INFINITY);
    // How big `A − B` is around here, for tolerances in its units.
    let mut size = simplex[0].w.length().max(1e-6);
    for _ in 0..MAX_ITERATIONS {
        count = closest_on_simplex(&mut simplex, count, &mut lambda);
        let p = weighted(&simplex, &lambda, count, |v| v.w);
        let pp = p.length_squared();
        if count == 4 || pp <= (1e-6 * size) * (1e-6 * size) {
            return Gjk {
                distance: 0.0,
                point_a: Vec3::ZERO,
                point_b: Vec3::ZERO,
                normal: Vec3::ZERO,
                overlap: true,
                simplex,
                count,
            };
        }
        if pp >= best.3 {
            break;
        }
        best = (simplex, lambda, count, pp);
        let next = vertex(a, b, -p);
        size = size.max(next.w.length());
        // Stop when the next point brings A − B no nearer the origin than
        // a hair of its size (`progress / |p|` is how much nearer), or is a
        // point already held: `p` is as near as it comes. Going on would add
        // points almost in the simplex's plane, a flat tetrahedron whose
        // inside test can't be trusted.
        let progress = pp - p.dot(next.w);
        let tolerance = 1e-5 * size;
        let repeated = simplex[..count].iter().any(|v| (v.w - next.w).length_squared() <= tolerance * tolerance);
        if progress <= tolerance * pp.sqrt() || repeated {
            break;
        }
        simplex[count] = next;
        lambda[count] = 0.0;
        count += 1;
    }
    let (simplex, lambda, count, pp) = best;
    let p = weighted(&simplex, &lambda, count, |v| v.w);
    let normal = match count {
        3 => {
            let w = |i: usize| simplex[i].w.as_dvec3();
            let n = (w(1) - w(0)).cross(w(2) - w(0)).normalize_or_zero().as_vec3();
            if n.dot(p) < 0.0 { -n } else { n }
        }
        _ => p.normalize_or_zero(),
    };
    Gjk {
        distance: pp.sqrt(),
        point_a: weighted(&simplex, &lambda, count, |v| v.a),
        point_b: weighted(&simplex, &lambda, count, |v| v.b),
        normal,
        overlap: false,
        simplex,
        count,
    }
}

/// The points' sum by the weights, in f64, so a sliver's tiny distance
/// isn't lost to rounding.
fn weighted(simplex: &[Vertex; 4], lambda: &[f64; 4], count: usize, f: impl Fn(&Vertex) -> Vec3) -> Vec3 {
    (0..count).fold(DVec3::ZERO, |sum, i| sum + f(&simplex[i]).as_dvec3() * lambda[i]).as_vec3()
}

/// Reduces the simplex to the vertices of its feature nearest the origin
/// (in place, in order), writes their weights, and returns how many are
/// left. 4 left: the origin is inside the tetrahedron.
///
/// In f64: GJK's simplices near contact are often slivers (two points close
/// together, far from the other two), where f32 loses the distance.
fn closest_on_simplex(s: &mut [Vertex; 4], count: usize, lambda: &mut [f64; 4]) -> usize {
    let w = |i: usize| s[i].w.as_dvec3();
    let (keep, weights, n) = match count {
        1 => ([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], 1),
        2 => segment(w(0), w(1)),
        3 => triangle(w(0), w(1), w(2)),
        _ => tetrahedron([w(0), w(1), w(2), w(3)]),
    };
    let old = *s;
    for i in 0..n {
        s[i] = old[keep[i]];
        lambda[i] = weights[i];
    }
    n
}

type Feature = ([usize; 4], [f64; 4], usize);

/// The point of segment `ab` nearest the origin.
fn segment(a: DVec3, b: DVec3) -> Feature {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 <= 0.0 {
        return ([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], 1);
    }
    let t = -a.dot(ab) / len2;
    if t <= 0.0 {
        ([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], 1)
    } else if t >= 1.0 {
        ([1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], 1)
    } else {
        ([0, 1, 0, 0], [1.0 - t, t, 0.0, 0.0], 2)
    }
}

fn point_of(f: &Feature, points: &[DVec3]) -> DVec3 {
    (0..f.2).fold(DVec3::ZERO, |sum, i| sum + points[f.0[i]] * f.1[i])
}

/// The point of triangle `abc` nearest the origin (Ericson §5.1.5, with the
/// query point at the origin). A flat triangle (its corners in a line) takes
/// the nearest of its edges.
fn triangle(a: DVec3, b: DVec3, c: DVec3) -> Feature {
    let (ab, ac) = (b - a, c - a);
    let normal = ab.cross(ac);
    let scale = ab.length_squared().max(ac.length_squared());
    if normal.length_squared() <= 1e-12 * scale * scale {
        let points = [a, b, c];
        let edges = [(0, 1), (0, 2), (1, 2)];
        let mut best: Option<(f64, Feature)> = None;
        for (i, j) in edges {
            let (keep, w, n) = segment(points[i], points[j]);
            let map = [i, j];
            let f = ([map[keep[0]], map[keep[1]], 0, 0], w, n);
            let d = point_of(&f, &points).length_squared();
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, f));
            }
        }
        return best.map(|(_, f)| f).unwrap_or(([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], 1));
    }
    let (ap, bp, cp) = (-a, -b, -c);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return ([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], 1);
    }
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return ([1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], 1);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return ([0, 1, 0, 0], [1.0 - v, v, 0.0, 0.0], 2);
    }
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return ([2, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], 1);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return ([0, 2, 0, 0], [1.0 - w, w, 0.0, 0.0], 2);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return ([1, 2, 0, 0], [1.0 - w, w, 0.0, 0.0], 2);
    }
    let denom = 1.0 / (va + vb + vc);
    let (v, w) = (vb * denom, vc * denom);
    ([0, 1, 2, 0], [1.0 - v - w, v, w, 0.0], 3)
}

/// The point of the tetrahedron nearest the origin: the origin itself (all
/// four kept) if it's inside, else the nearest point of the faces it's
/// outside of. A flat tetrahedron takes the nearest of all its faces.
fn tetrahedron(p: [DVec3; 4]) -> Feature {
    const FACES: [([usize; 3], usize); 4] = [([0, 1, 2], 3), ([0, 1, 3], 2), ([0, 2, 3], 1), ([1, 2, 3], 0)];
    // Flat when its volume is tiny beside its largest face times its
    // longest edge (a unitless ratio): then a face's normal can point
    // anywhere, and the inside test with it.
    let volume = (p[1] - p[0]).cross(p[2] - p[0]).dot(p[3] - p[0]).abs();
    let edge = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)]
        .iter()
        .map(|&(i, j)| (p[i] - p[j]).length())
        .fold(0.0f64, f64::max);
    let area = FACES
        .iter()
        .map(|(f, _)| (p[f[1]] - p[f[0]]).cross(p[f[2]] - p[f[0]]).length())
        .fold(0.0f64, f64::max);
    let flat = volume.is_nan() || volume <= 1e-9 * area * edge;
    let mut best: Option<(f64, Feature)> = None;
    for (face, opposite) in FACES {
        let (a, b, c) = (p[face[0]], p[face[1]], p[face[2]]);
        if !flat {
            // The origin is outside this face when it's on the other side
            // of its plane from the fourth corner.
            let n = (b - a).cross(c - a);
            let origin_side = n.dot(-a);
            let corner_side = n.dot(p[opposite] - a);
            if origin_side * corner_side > 0.0 {
                continue;
            }
        }
        let (keep, w, n) = triangle(a, b, c);
        let f = ([face[keep[0]], face[keep[1]], face[keep[2]], 0], w, n);
        let d = point_of(&f, &p).length_squared();
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, f));
        }
    }
    best.map(|(_, f)| f).unwrap_or(([0, 1, 2, 3], [0.25; 4], 4))
}

/// What EPA found: the shortest way to move A out of B.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Penetration {
    /// From A into B: moving A by `−normal · depth` separates them.
    pub normal: Vec3,
    pub depth: f32,
    /// The deepest points of A's and B's cores, by the same weights.
    pub point_a: Vec3,
    pub point_b: Vec3,
}

// A curved shape (an ellipsoid) needs many points before the polytope's
// nearest face is within the tolerance of its surface; flat ones far fewer.
const EPA_ITERATIONS: usize = 128;
const MAX_VERTICES: usize = EPA_ITERATIONS + 4;
const MAX_FACES: usize = 2 * MAX_VERTICES;
const MAX_EDGES: usize = MAX_VERTICES;

#[derive(Clone, Copy, Default)]
struct Face {
    v: [usize; 3],
    normal: Vec3,
    distance: f32,
}

/// How `A − B` is flat when EPA can't expand in it ([`epa`]'s error): the
/// cores overlap only in a plane, a line or a point (a point in a
/// triangle's plane, two crossing segments, …). They then go no depth into
/// each other, and the shortest way out is across that flat set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Flat {
    Point,
    /// Along this direction (unit length).
    Line(Vec3),
    /// In the plane with this normal (unit length, either way round).
    Plane(Vec3),
}

/// The penetration of two overlapping cores, from GJK's last simplex, or
/// how `A − B` is flat if it has no volume to expand in.
pub(crate) fn epa(a: &Core, b: &Core, gjk: &Gjk) -> Result<Penetration, Flat> {
    let mut verts = [Vertex::default(); MAX_VERTICES];
    let mut nv = gjk.count;
    verts[..nv].copy_from_slice(&gjk.simplex[..nv]);
    blow_up(a, b, &mut verts, &mut nv)?;
    let mut faces = [Face::default(); MAX_FACES];
    let mut nf = 0;
    const START: [([usize; 3], usize); 4] = [([0, 1, 2], 3), ([0, 3, 1], 2), ([0, 2, 3], 1), ([1, 3, 2], 0)];
    for (mut v, opposite) in START {
        let w = |i: usize| verts[i].w;
        // Outward: away from the fourth corner.
        if (w(v[1]) - w(v[0])).cross(w(v[2]) - w(v[0])).dot(w(opposite) - w(v[0])) > 0.0 {
            v.swap(1, 2);
        }
        faces[nf] = make_face(&verts, v).ok_or(Flat::Point)?;
        nf += 1;
    }
    let scale = verts[..nv].iter().map(|v| v.w.length()).fold(1e-6, f32::max);
    let tolerance = 1e-5 * scale;
    let nearest = |faces: &[Face]| (0..faces.len()).min_by(|&i, &j| faces[i].distance.total_cmp(&faces[j].distance));
    for _ in 0..EPA_ITERATIONS {
        let Some(best) = nearest(&faces[..nf]) else { break };
        // A copy: the polytope changes below, and if a step can't be
        // finished cleanly this face is the answer.
        let face = faces[best];
        let next = vertex(a, b, face.normal);
        if next.w.dot(face.normal) - face.distance <= tolerance || nv == MAX_VERTICES {
            return Ok(finish(&verts, &face));
        }
        verts[nv] = next;
        let added = nv;
        nv += 1;
        // Take away every face the new point sees; the edges they leave
        // open (each seen once) are the horizon, joined to the new point.
        let mut edges = [(0usize, 0usize); MAX_EDGES];
        let mut ne = 0;
        let mut i = 0;
        while i < nf {
            let f = faces[i];
            if f.normal.dot(next.w - verts[f.v[0]].w) > 1e-7 * scale {
                for k in 0..3 {
                    let edge = (f.v[k], f.v[(k + 1) % 3]);
                    if let Some(j) = edges[..ne].iter().position(|&e| e == (edge.1, edge.0)) {
                        edges[j] = edges[ne - 1];
                        ne -= 1;
                    } else if ne < MAX_EDGES {
                        edges[ne] = edge;
                        ne += 1;
                    } else {
                        return Ok(finish(&verts, &face));
                    }
                }
                faces[i] = faces[nf - 1];
                nf -= 1;
            } else {
                i += 1;
            }
        }
        // Every horizon edge gets its face, or the polytope would have a
        // hole and every later step would be wrong: if one can't be made
        // (no area, no room), stop with the face we had.
        for &(p, q) in &edges[..ne] {
            // Keeping the edge's order keeps the face turned outward.
            match make_face(&verts, [p, q, added]) {
                Some(f) if nf < MAX_FACES => {
                    faces[nf] = f;
                    nf += 1;
                }
                _ => return Ok(finish(&verts, &face)),
            }
        }
    }
    let best = nearest(&faces[..nf]).ok_or(Flat::Point)?;
    Ok(finish(&verts, &faces[best]))
}

fn make_face(verts: &[Vertex], v: [usize; 3]) -> Option<Face> {
    let (a, b, c) = (verts[v[0]].w, verts[v[1]].w, verts[v[2]].w);
    let normal = (b - a).cross(c - a).try_normalize()?;
    Some(Face { v, normal, distance: normal.dot(a) })
}

fn finish(verts: &[Vertex], face: &Face) -> Penetration {
    // The origin's projection on the face, as weights of its corners.
    let [i, j, k] = face.v;
    let (a, b, c) = (verts[i].w, verts[j].w, verts[k].w);
    let p = face.normal * face.distance;
    let (v0, v1, v2) = (b - a, c - a, p - a);
    let (d00, d01, d11, d20, d21) = (v0.dot(v0), v0.dot(v1), v1.dot(v1), v2.dot(v0), v2.dot(v1));
    let denom = d00 * d11 - d01 * d01;
    let (u, v) = if denom.abs() > 0.0 {
        ((d11 * d20 - d01 * d21) / denom, (d00 * d21 - d01 * d20) / denom)
    } else {
        (0.0, 0.0)
    };
    let weights = [1.0 - u - v, u, v];
    let mix = |f: fn(&Vertex) -> Vec3| f(&verts[i]) * weights[0] + f(&verts[j]) * weights[1] + f(&verts[k]) * weights[2];
    Penetration { normal: face.normal, depth: face.distance.max(0.0), point_a: mix(|v| v.a), point_b: mix(|v| v.b) }
}

/// Grows GJK's simplex (fewer than four points when the shapes only just
/// touch) into a tetrahedron with volume, by searching `A − B` in
/// directions away from what it has; or says how `A − B` is flat.
fn blow_up(a: &Core, b: &Core, verts: &mut [Vertex; MAX_VERTICES], nv: &mut usize) -> Result<(), Flat> {
    let scale = |verts: &[Vertex]| verts.iter().map(|v| v.w.length_squared()).fold(1e-12, f32::max);
    if *nv == 1 {
        let found = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z]
            .into_iter()
            .map(|d| vertex(a, b, d))
            .find(|v| (v.w - verts[0].w).length_squared() > 1e-10 * scale(&verts[..1]));
        verts[1] = found.ok_or(Flat::Point)?;
        *nv = 2;
    }
    if *nv == 2 {
        let line = (verts[1].w - verts[0].w).normalize();
        let first = line.any_orthonormal_vector();
        let found = (0..6).find_map(|k| {
            let d = glam::Quat::from_axis_angle(line, k as f32 * std::f32::consts::FRAC_PI_3) * first;
            let v = vertex(a, b, d);
            let off = line.cross(v.w - verts[0].w).length_squared();
            (off > 1e-10 * scale(&verts[..2])).then_some(v)
        });
        verts[2] = found.ok_or(Flat::Line(line))?;
        *nv = 3;
    }
    if *nv == 3 {
        let n = (verts[1].w - verts[0].w).cross(verts[2].w - verts[0].w).normalize_or_zero();
        // How far off the triangle's plane, against the size of `A − B`
        // here: rounding leaves points of a flat one ~1e-7 of it off.
        let height = |w: Vec3| n.dot(w - verts[0].w).abs();
        let size = scale(&verts[..3]).sqrt();
        let up = vertex(a, b, n);
        let down = vertex(a, b, -n);
        // The side with the more room, so the origin ends up inside.
        let v = if height(up.w) >= height(down.w) { up } else { down };
        if height(v.w) <= 1e-5 * size {
            return Err(Flat::Plane(n));
        }
        verts[3] = v;
        *nv = 4;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_feature_of_each_simplex() {
        // A segment passing the origin: its middle.
        let (keep, w, n) = segment(DVec3::new(-1.0, 1.0, 0.0), DVec3::new(1.0, 1.0, 0.0));
        assert_eq!((keep[..n].to_vec(), w[0]), (vec![0, 1], 0.5));
        // A triangle above the origin: its inside.
        let f = triangle(DVec3::new(-1.0, -1.0, 1.0), DVec3::new(1.0, -1.0, 1.0), DVec3::new(0.0, 1.0, 1.0));
        assert_eq!(f.2, 3);
        // A flat triangle: the nearest edge.
        let f = triangle(DVec3::new(1.0, 0.0, 0.0), DVec3::new(2.0, 0.0, 0.0), DVec3::new(3.0, 0.0, 0.0));
        assert_eq!((f.2, f.0[0]), (1, 0));
        // A tetrahedron around the origin keeps all four.
        let t = [DVec3::new(1.0, 0.0, -1.0), DVec3::new(-1.0, 0.0, -1.0), DVec3::new(0.0, 1.0, 1.0), DVec3::new(0.0, -1.0, 1.0)];
        assert_eq!(tetrahedron(t).2, 4);
    }
}
