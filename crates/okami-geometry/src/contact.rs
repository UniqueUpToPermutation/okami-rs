//! The tests between two placed convex shapes ([`Placed`]): how far apart
//! ([`closest`]), whether they overlap ([`intersects`]), how to push one out
//! of the other ([`contact`]), and when one moving meets the other
//! ([`shape_cast`]). GJK on the cores, then the radii (see [`crate::convex`]).

use glam::Vec3;

use crate::convex::Placed;
use crate::gjk::{Flat, epa, gjk};

/// Two shapes apart ([`closest`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Closest {
    /// The gap between their surfaces (above 0).
    pub distance: f32,
    /// The nearest point of A's surface to B, and of B's to A.
    pub point_a: Vec3,
    pub point_b: Vec3,
    /// From B towards A (unit length): `point_a − point_b`, normalized.
    pub normal: Vec3,
}

/// How two touching or overlapping shapes meet ([`contact`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    /// From B towards A (unit length): moving A by `normal · depth`
    /// separates them, the shortest way.
    pub normal: Vec3,
    /// How far they overlap along `normal` (0: touching).
    pub depth: f32,
    /// A's deepest point inside B, and B's deepest inside A.
    pub point_a: Vec3,
    pub point_b: Vec3,
}

/// Where a moving shape first touches another ([`shape_cast`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CastHit {
    /// How far along the motion, in lengths of it: A at `motion · t` touches.
    pub t: f32,
    /// B's surface normal there, towards A (unit length).
    pub normal: Vec3,
    /// Where they touch, on B's surface.
    pub point: Vec3,
}

/// How close a cast stops, in world units: it ends this near the surface it
/// meets, never inside it.
pub const CAST_TOLERANCE: f32 = 1e-4;

/// The nearest points of two shapes; `None` if they touch or overlap.
pub fn closest(a: &Placed, b: &Placed) -> Option<Closest> {
    let g = gjk(&a.core, &b.core);
    let gap = g.distance - a.radius - b.radius;
    if g.overlap || gap <= 0.0 {
        return None;
    }
    let normal = g.normal;
    Some(Closest {
        distance: gap,
        point_a: g.point_a - normal * a.radius,
        point_b: g.point_b + normal * b.radius,
        normal,
    })
}

/// Whether two shapes share a point (touching counts).
pub fn intersects(a: &Placed, b: &Placed) -> bool {
    let g = gjk(&a.core, &b.core);
    g.overlap || g.distance <= a.radius + b.radius
}

/// How two touching or overlapping shapes meet; `None` if they're apart.
///
/// Exact (to rounding) while the cores are apart, which a character's
/// capsule with a skin width always is. When the cores overlap, EPA: exact
/// for polyhedra (boxes, triangles), and for curved shapes placed whole (a
/// sphere or capsule under uneven scale) a little short when they're deep in
/// each other (a fraction of a percent), so a caller pushing out should
/// check again, as a character controller does anyway.
pub fn contact(a: &Placed, b: &Placed) -> Option<Contact> {
    let g = gjk(&a.core, &b.core);
    let radii = a.radius + b.radius;
    if !g.overlap && g.distance > radii {
        return None;
    }
    // Cores apart, radii overlapping: GJK's closest points say it all.
    if !g.overlap && g.distance > 1e-6 * radii.max(1.0) {
        let normal = g.normal;
        return Some(Contact {
            normal,
            depth: radii - g.distance,
            point_a: g.point_a - normal * a.radius,
            point_b: g.point_b + normal * b.radius,
        });
    }
    // Cores overlapping (or touching): EPA for the shortest way out.
    let between = a.core.any_point() - b.core.any_point();
    let (normal, core_depth, point_a, point_b) = match epa(&a.core, &b.core, &g) {
        Ok(p) => (-p.normal, p.depth, p.point_a, p.point_b),
        Err(flat) => {
            // The cores meet only in a plane, line or point: no depth, and
            // out across it, towards A's side.
            let across = match flat {
                Flat::Plane(n) => n,
                Flat::Line(d) => (between - d * between.dot(d)).try_normalize().unwrap_or(d.any_orthonormal_vector()),
                Flat::Point => between.try_normalize().unwrap_or(Vec3::Y),
            };
            let normal = if across.dot(between) < 0.0 { -across } else { across };
            // Where they meet: A's middle (exact for a sphere centred in a
            // triangle's plane, near enough for crossing segments).
            let point = if g.overlap { a.core.any_point() } else { g.point_a };
            (normal, 0.0, point, point)
        }
    };
    Some(Contact {
        normal,
        depth: core_depth + radii,
        point_a: point_a - normal * a.radius,
        point_b: point_b + normal * b.radius,
    })
}


const MAX_CAST_STEPS: usize = 32;
/// Touching, a motion closes on B only if it goes into B's normal by more
/// than this much of its length: a motion clipped onto the plane it
/// touches (a slide along it) is along it, whatever rounding left.
const CLOSING: f32 = 1e-4;

/// When A, moved by `motion · t` for `t` in `0..=max_t`, first touches B.
/// `Some` with `t` 0 if they already touch and A moves into B; `None` if A
/// misses B, or moves away from it or along it (touching, a motion that
/// doesn't close on B's normal: a foot resting on a ledge's rim walking
/// off it isn't stopped by the rim).
///
/// Conservative advancement: move A by its gap ÷ how fast it closes, and
/// again, until within [`CAST_TOLERANCE`]. Under translation the gap is a
/// convex function of `t`, so each step lands short of the surface, never
/// through it, and the steps close in quickly; and a gap that isn't
/// closing where they touch never closes later.
pub fn shape_cast(a: &Placed, motion: Vec3, b: &Placed, max_t: f32) -> Option<CastHit> {
    if !motion.is_finite() || !max_t.is_finite() || max_t < 0.0 {
        return None;
    }
    let mut t = 0.0;
    for _ in 0..MAX_CAST_STEPS {
        let moved = a.translated(motion * t);
        let Some(c) = closest(&moved, b) else {
            // Touching: at the start, or (rounding) a step reached it.
            let touch = contact(&moved, b);
            let normal = touch.map_or(-motion.normalize_or_zero(), |c| c.normal);
            let point = touch.map_or(moved.core.any_point(), |c| c.point_b);
            return (-motion.dot(normal) > CLOSING * motion.length()).then_some(CastHit { t, normal, point });
        };
        let closing = -motion.dot(c.normal);
        if c.distance <= CAST_TOLERANCE {
            return (closing > CLOSING * motion.length()).then_some(CastHit { t, normal: c.normal, point: c.point_b });
        }
        if closing <= 0.0 {
            return None;
        }
        t += (c.distance - CAST_TOLERANCE * 0.5) / closing;
        if t > max_t {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Convex;
    use glam::{Mat4, Quat};

    fn at(shape: Convex, p: Vec3) -> Placed {
        shape.placed(Mat4::from_translation(p)).unwrap()
    }
    fn sphere(r: f32, p: Vec3) -> Placed {
        at(Convex::Sphere { radius: r }, p)
    }
    fn cube(half: f32, p: Vec3) -> Placed {
        at(Convex::Cuboid { half_extents: Vec3::splat(half) }, p)
    }
    fn capsule(h: f32, r: f32, p: Vec3) -> Placed {
        at(Convex::Capsule { half_height: h, radius: r }, p)
    }
    fn near(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }
    fn near3(a: Vec3, b: Vec3, tol: f32) -> bool {
        (a - b).abs().max_element() <= tol
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn range(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (self.next() >> 40) as f32 / (1u64 << 24) as f32 * (hi - lo)
        }
        fn vec3(&mut self, lo: f32, hi: f32) -> Vec3 {
            Vec3::new(self.range(lo, hi), self.range(lo, hi), self.range(lo, hi))
        }
        fn unit(&mut self) -> Vec3 {
            loop {
                if let Some(v) = self.vec3(-1.0, 1.0).try_normalize() {
                    return v;
                }
            }
        }
        /// Any shape under any transform: turned, unevenly scaled, sheared.
        fn placed(&mut self, spread: f32) -> Placed {
            let shape = match self.next() % 4 {
                0 => Convex::Sphere { radius: self.range(0.2, 1.5) },
                1 => Convex::Capsule { half_height: self.range(0.0, 1.5), radius: self.range(0.1, 1.0) },
                2 => Convex::Cuboid { half_extents: self.vec3(0.1, 1.5) },
                _ => Convex::Triangle { points: [self.vec3(-1.5, 1.5), self.vec3(-1.5, 1.5), self.vec3(-1.5, 1.5)] },
            };
            let rotation = Quat::from_axis_angle(self.unit(), self.range(0.0, std::f32::consts::TAU));
            let scale = if self.next().is_multiple_of(2) { Vec3::splat(self.range(0.5, 2.0)) } else { self.vec3(0.5, 2.0) };
            let mut m = Mat4::from_scale_rotation_translation(scale, rotation, self.vec3(-spread, spread));
            if self.next().is_multiple_of(4) {
                m.y_axis += m.x_axis * self.range(-0.5, 0.5); // shear
            }
            shape.placed(m).unwrap()
        }
    }

    #[test]
    fn spheres_are_apart_by_their_gap() {
        let c = closest(&sphere(1.0, Vec3::ZERO), &sphere(0.5, Vec3::new(4.0, 0.0, 0.0))).unwrap();
        assert!(near(c.distance, 2.5, 1e-5), "{c:?}");
        assert!(near3(c.point_a, Vec3::X, 1e-5) && near3(c.point_b, Vec3::new(3.5, 0.0, 0.0), 1e-5));
        assert!(near3(c.normal, Vec3::NEG_X, 1e-6));
        assert!(!intersects(&sphere(1.0, Vec3::ZERO), &sphere(0.5, Vec3::new(4.0, 0.0, 0.0))));
        assert!(intersects(&sphere(1.0, Vec3::ZERO), &sphere(1.0, Vec3::new(2.0, 0.0, 0.0))), "touching");
    }

    #[test]
    fn boxes_apart_on_an_axis_and_at_a_corner() {
        let c = closest(&cube(0.5, Vec3::ZERO), &cube(0.5, Vec3::new(3.0, 0.2, 0.0))).unwrap();
        assert!(near(c.distance, 2.0, 1e-5), "{c:?}");
        // Diagonally off a corner: the corner's distance.
        let c = closest(&cube(0.5, Vec3::ZERO), &sphere(0.25, Vec3::splat(2.5))).unwrap();
        assert!(near(c.distance, (Vec3::splat(2.0)).length() - 0.25, 1e-4), "{c:?}");
        assert!(near3(c.point_a, Vec3::splat(0.5), 1e-4));
    }

    #[test]
    fn capsules_apart_as_their_segments_are() {
        // Parallel, side by side.
        let c = closest(&capsule(1.0, 0.25, Vec3::ZERO), &capsule(1.0, 0.25, Vec3::new(2.0, 0.5, 0.0))).unwrap();
        assert!(near(c.distance, 1.5, 1e-5), "{c:?}");
        // Crossed: one along Y, one along X a little in front.
        let lying = Convex::Capsule { half_height: 2.0, radius: 0.25 }
            .placed(Mat4::from_rotation_translation(Quat::from_rotation_z(1.5707964), Vec3::new(0.0, 0.0, 1.0)))
            .unwrap();
        let c = closest(&capsule(2.0, 0.25, Vec3::ZERO), &lying).unwrap();
        assert!(near(c.distance, 0.5, 1e-5), "{c:?}");
        assert!(near3(c.normal, Vec3::NEG_Z, 1e-5));
    }

    #[test]
    fn an_unevenly_scaled_sphere_is_an_ellipsoid() {
        let ellipsoid = Convex::Sphere { radius: 1.0 }.placed(Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0))).unwrap();
        let c = closest(&ellipsoid, &sphere(0.5, Vec3::new(5.0, 0.0, 0.0))).unwrap();
        assert!(near(c.distance, 2.5, 1e-3), "{c:?}");
        let c = closest(&ellipsoid, &sphere(0.5, Vec3::new(0.0, 4.0, 0.0))).unwrap();
        assert!(near(c.distance, 2.5, 1e-3), "{c:?}");
    }

    #[test]
    fn a_sheared_box_is_tested_where_it_really_is() {
        // The unit cube sheared: x += y. Its top face spans x 0..2 at y = 1.
        let mut m = Mat4::IDENTITY;
        m.y_axis = glam::Vec4::new(1.0, 1.0, 0.0, 0.0);
        let sheared = Convex::Cuboid { half_extents: Vec3::splat(0.5) }.placed(m).unwrap();
        // Above the top's right end: 1 above it. A plain box would be farther.
        let c = closest(&sheared, &sphere(0.1, Vec3::new(1.0, 1.5, 0.0))).unwrap();
        assert!(near(c.distance, 0.9, 1e-4), "{c:?}");
    }

    /// For random pairs apart: the closest points are on each shape, as far
    /// apart as said, and the plane between them separates the shapes (so
    /// nothing is nearer: GJK found the true distance).
    #[test]
    fn random_pairs_closest_points_are_optimal() {
        let mut rng = Rng(0x9e3779b97f4a7c15);
        let mut checked = 0;
        for _ in 0..2000 {
            let (a, b) = (rng.placed(4.0), rng.placed(4.0));
            let Some(c) = closest(&a, &b) else { continue };
            checked += 1;
            let tol = 2e-3;
            assert!(near((c.point_a - c.point_b).length(), c.distance, tol), "{c:?}");
            // Along the normal (from B to A), A's nearest extent minus B's
            // farthest: the gap between them, if the plane separates them.
            let a_low = c.normal.dot(a.support(-c.normal));
            let b_high = c.normal.dot(b.support(c.normal));
            assert!(near(a_low - b_high, c.distance, tol), "{a:?} {b:?} {c:?}");
        }
        assert!(checked > 500, "{checked}");
    }

    #[test]
    fn contacts_push_out_the_shortest_way() {
        // Spheres overlapping by 0.5.
        let c = contact(&sphere(1.0, Vec3::new(1.5, 0.0, 0.0)), &sphere(1.0, Vec3::ZERO)).unwrap();
        assert!(near(c.depth, 0.5, 1e-5) && near3(c.normal, Vec3::X, 1e-5), "{c:?}");
        // A box sunk 0.1 into a floor.
        let floor = at(Convex::Cuboid { half_extents: Vec3::new(10.0, 0.5, 10.0) }, Vec3::new(0.0, -0.5, 0.0));
        let c = contact(&cube(0.5, Vec3::new(0.3, 0.4, 0.0)), &floor).unwrap();
        assert!(near(c.depth, 0.1, 1e-4) && near3(c.normal, Vec3::Y, 1e-4), "{c:?}");
        // A capsule standing 0.05 into the floor (its core clear of it).
        let c = contact(&capsule(0.6, 0.3, Vec3::new(0.0, 0.85, 0.0)), &floor).unwrap();
        assert!(near(c.depth, 0.05, 1e-5) && near3(c.normal, Vec3::Y, 1e-5), "{c:?}");
        // Deep: a small box well inside a big one, nearest its +X face.
        let c = contact(&cube(0.25, Vec3::new(0.6, 0.0, 0.1)), &cube(1.0, Vec3::ZERO)).unwrap();
        assert!(near(c.depth, 0.65, 1e-3) && near3(c.normal, Vec3::X, 1e-3), "{c:?}");
        // Apart: nothing.
        assert_eq!(contact(&sphere(1.0, Vec3::new(3.0, 0.0, 0.0)), &sphere(1.0, Vec3::ZERO)), None);
    }

    #[test]
    fn crossing_capsule_cores_still_give_a_way_out() {
        let lying = Convex::Capsule { half_height: 2.0, radius: 0.25 }
            .placed(Mat4::from_rotation_translation(Quat::from_rotation_z(1.5707964), Vec3::new(0.0, 0.0, 0.1)))
            .unwrap();
        let c = contact(&capsule(2.0, 0.25, Vec3::ZERO), &lying).unwrap();
        assert!(c.depth >= 0.4 && c.normal.is_normalized(), "{c:?}");
    }

    /// For random overlapping pairs (cores overlapping too, so EPA runs):
    /// moving A out by the contact separates them.
    #[test]
    fn random_contacts_separate_the_shapes() {
        let mut rng = Rng(0x2545f4914f6cdd1d);
        let mut checked = 0;
        for _ in 0..2000 {
            let (a, b) = (rng.placed(1.0), rng.placed(1.0));
            let Some(c) = contact(&a, &b) else { continue };
            checked += 1;
            assert!(c.normal.is_normalized() && c.depth >= 0.0 && c.depth.is_finite(), "{c:?}");
            let out = a.translated(c.normal * (c.depth * 1.01 + 1e-3));
            assert!(!intersects(&out, &b), "{a:?} {b:?} {c:?}");
        }
        assert!(checked > 500, "{checked}");
    }

    #[test]
    fn a_capsule_falls_onto_a_floor() {
        let floor = at(Convex::Cuboid { half_extents: Vec3::new(10.0, 0.5, 10.0) }, Vec3::new(0.0, -0.5, 0.0));
        let player = capsule(0.6, 0.3, Vec3::new(0.0, 3.0, 0.0));
        let hit = shape_cast(&player, Vec3::new(0.0, -10.0, 0.0), &floor, 1.0).unwrap();
        // Its bottom (3 − 0.9) reaches 0 after 2.1 of the 10.
        assert!(near(hit.t, 0.21, 1e-4), "{hit:?}");
        assert!(near3(hit.normal, Vec3::Y, 1e-4) && near(hit.point.y, 0.0, 1e-3), "{hit:?}");
        // Not that far: nothing.
        assert_eq!(shape_cast(&player, Vec3::new(0.0, -1.0, 0.0), &floor, 1.0), None);
        // Away, and sideways past: nothing.
        assert_eq!(shape_cast(&player, Vec3::Y * 10.0, &floor, 1.0), None);
        let ball = sphere(0.5, Vec3::new(-5.0, 2.0, 0.0));
        assert_eq!(shape_cast(&ball, Vec3::X * 10.0, &cube(0.5, Vec3::ZERO), 1.0), None);
    }

    #[test]
    fn a_sphere_cast_meets_a_box_at_an_angle() {
        // Down a diagonal onto the cube's top: the ball's bottom meets y 0.5.
        let ball = sphere(0.5, Vec3::new(-2.0, 3.0, 0.0));
        let hit = shape_cast(&ball, Vec3::new(2.0, -2.0, 0.0), &cube(0.5, Vec3::ZERO), 1.0).unwrap();
        assert!(near(hit.t, 1.0, 1e-3) && near3(hit.normal, Vec3::Y, 1e-3), "{hit:?}");
    }

    #[test]
    fn a_cast_already_touching_hits_at_once() {
        let hit = shape_cast(&sphere(1.0, Vec3::ZERO), Vec3::X, &sphere(1.0, Vec3::new(1.5, 0.0, 0.0)), 1.0).unwrap();
        assert_eq!(hit.t, 0.0);
        assert!(near3(hit.normal, Vec3::NEG_X, 1e-5), "{hit:?}");
    }

    #[test]
    fn a_cast_already_touching_moving_away_or_along_misses() {
        let (a, b) = (sphere(1.0, Vec3::ZERO), sphere(1.0, Vec3::new(1.5, 0.0, 0.0)));
        assert_eq!(shape_cast(&a, Vec3::NEG_X, &b, 1.0), None, "away");
        // Touching, within the tolerance: away and along miss, into hits.
        let (ball, block) = (sphere(0.5, Vec3::new(0.0, 1.0 + CAST_TOLERANCE * 0.5, 0.0)), cube(0.5, Vec3::ZERO));
        assert_eq!(shape_cast(&ball, Vec3::Y, &block, 1.0), None, "up, away");
        assert_eq!(shape_cast(&ball, Vec3::X * 0.2, &block, 1.0), None, "along its top");
        assert_eq!(shape_cast(&ball, Vec3::NEG_Y, &block, 1.0).map(|h| h.t), Some(0.0), "into it");
    }

    /// A capsule's foot resting on a box's rim (a curb's edge, from
    /// beside it), a hair inside the tolerance: walking off, away from
    /// the box or along the rim, isn't stopped by it; walking onto it is.
    #[test]
    fn a_foot_on_a_rim_walks_off_it() {
        let curb = Convex::Cuboid { half_extents: Vec3::splat(0.5) }
            .placed(Mat4::from_scale_rotation_translation(Vec3::new(4.0, 0.25, 1.0), Quat::IDENTITY, Vec3::new(0.0, 0.125, 0.5)))
            .unwrap();
        // The rim: z 0, y 0.25. The foot's sphere (radius 0.3) a little
        // before it, touching it from above.
        let dz = 0.042;
        let y = 0.25 + (0.3f32 * 0.3 - dz * dz).sqrt() + CAST_TOLERANCE * 0.5;
        let foot = capsule(0.5, 0.3, Vec3::new(0.0, y + 0.5, -dz));
        assert!(closest(&foot, &curb).is_some_and(|c| c.distance <= CAST_TOLERANCE), "touching");
        assert_eq!(shape_cast(&foot, Vec3::new(0.0, 0.0, -0.2), &curb, 1.0), None, "back off it");
        assert_eq!(shape_cast(&foot, Vec3::new(0.2, 0.0, 0.0), &curb, 1.0), None, "along the rim");
        assert_eq!(shape_cast(&foot, Vec3::new(0.0, 0.0, 0.2), &curb, 1.0).map(|h| h.t), Some(0.0), "onto it");
    }

    /// For random casts: where one hits, A there is within the tolerance of
    /// B and not inside it, and the normal is B's surface's there.
    #[test]
    fn random_casts_stop_at_the_surface() {
        let mut rng = Rng(0xd1b54a32d192ed03);
        let mut hits = 0;
        for _ in 0..2000 {
            let (a, b) = (rng.placed(5.0), rng.placed(1.0));
            if intersects(&a, &b) {
                continue;
            }
            let motion = (b.core.any_point() - a.core.any_point() + rng.vec3(-1.0, 1.0)) * 2.0;
            let Some(hit) = shape_cast(&a, motion, &b, 1.0) else { continue };
            hits += 1;
            let there = a.translated(motion * hit.t);
            let gap = closest(&there, &b).map_or(0.0, |c| c.distance);
            assert!(gap <= CAST_TOLERANCE * 1.01, "{gap} {hit:?}");
            assert!(contact(&there, &b).is_none_or(|c| c.depth <= 1e-3), "{hit:?}");
            // The normal is the surface's: the plane across it separates them.
            let a_low = hit.normal.dot(there.support(-hit.normal));
            let b_high = hit.normal.dot(b.support(hit.normal));
            assert!(near(a_low - b_high, gap, 2e-3), "{a_low} {b_high} {gap} {hit:?}");
        }
        assert!(hits > 500, "{hits}");
    }

    #[test]
    fn bad_input_casts_nothing() {
        let (a, b) = (sphere(1.0, Vec3::ZERO), sphere(1.0, Vec3::new(5.0, 0.0, 0.0)));
        assert_eq!(shape_cast(&a, Vec3::new(f32::NAN, 0.0, 0.0), &b, 1.0), None);
        assert_eq!(shape_cast(&a, Vec3::X * 10.0, &b, f32::NAN), None);
        assert_eq!(shape_cast(&a, Vec3::ZERO, &b, 1.0), None);
    }
}
