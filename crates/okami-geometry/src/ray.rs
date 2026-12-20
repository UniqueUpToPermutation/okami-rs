//! [`Ray`]: a half-line, and where it meets boxes and the convex primitives.

use glam::{Mat4, Vec3};

use crate::{Aabb, Convex};

/// A half-line: the points `origin + t * dir` for `t >= 0`.
///
/// `dir` needn't be of length 1: `t` counts in lengths of `dir`. That's
/// what lets a ray go through a transform ([`Ray::transformed`]) and keep
/// its `t`s: a hit at `t` in a box's own space is at the same `t` in the
/// world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

/// Where a ray enters a shape ([`Aabb::ray_hit`], [`Convex::raycast`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceHit {
    /// How far along the ray, in lengths of its `dir`.
    pub t: f32,
    /// The outward normal of the surface where it entered (unit length; for
    /// a box, one axis, ±1). Zero when the ray starts inside the shape (`t`
    /// is 0 then).
    pub normal: Vec3,
}

impl Ray {
    pub const fn new(origin: Vec3, dir: Vec3) -> Self {
        Self { origin, dir }
    }

    /// The point `t` lengths of `dir` along.
    pub fn at(self, t: f32) -> Vec3 {
        self.origin + self.dir * t
    }

    /// The ray through `m` (an affine transform): the origin as a point,
    /// the direction as a vector, so `t`s carry over unchanged.
    pub fn transformed(self, m: Mat4) -> Self {
        Self { origin: m.transform_point3(self.origin), dir: m.transform_vector3(self.dir) }
    }

    /// The ray from a camera through a point of the picture: `ndc` in
    /// normalized device coordinates (x right and y up, each −1..1), back
    /// through `inverse_view_proj`. wgpu's clip space (depth 0..1): from
    /// the near plane (`t` = 0) to the far one (`t` = 1).
    pub fn from_ndc(inverse_view_proj: Mat4, ndc: glam::Vec2) -> Self {
        let near = inverse_view_proj.project_point3(ndc.extend(0.0));
        let far = inverse_view_proj.project_point3(ndc.extend(1.0));
        Self { origin: near, dir: far - near }
    }
}

impl Aabb {
    /// Where `ray` is inside the box, as `(t_enter, t_exit)`, cut to
    /// `0..=max_t`; `None` if it misses within that. The slab test, with
    /// a direction of 0 on an axis meaning "inside that slab or never".
    pub fn ray_interval(self, ray: Ray, max_t: f32) -> Option<(f32, f32)> {
        let (mut enter, mut exit) = (0.0f32, max_t);
        for axis in 0..3 {
            let (o, d) = (ray.origin[axis], ray.dir[axis]);
            let (lo, hi) = (self.min[axis], self.max[axis]);
            if d == 0.0 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let inv = 1.0 / d;
            let (a, b) = ((lo - o) * inv, (hi - o) * inv);
            let (near, far) = if a <= b { (a, b) } else { (b, a) };
            enter = enter.max(near);
            exit = exit.min(far);
            if enter > exit {
                return None;
            }
        }
        Some((enter, exit))
    }

    /// Where `ray` first meets the box within `0..=max_t`, and through
    /// which face ([`SurfaceHit`]).
    pub fn ray_hit(self, ray: Ray, max_t: f32) -> Option<SurfaceHit> {
        let (enter, _) = self.ray_interval(ray, max_t)?;
        if self.contains_point(ray.origin) {
            return Some(SurfaceHit { t: 0.0, normal: Vec3::ZERO });
        }
        // The face entered: the axis whose slab was entered last (at `enter`).
        let mut best = (f32::NEG_INFINITY, Vec3::ZERO);
        for axis in 0..3 {
            let (o, d) = (ray.origin[axis], ray.dir[axis]);
            if d == 0.0 {
                continue;
            }
            let (plane, sign) = if d > 0.0 { (self.min[axis], -1.0) } else { (self.max[axis], 1.0) };
            let t = (plane - o) / d;
            if t > best.0 {
                let mut normal = Vec3::ZERO;
                normal[axis] = sign;
                best = (t, normal);
            }
        }
        Some(SurfaceHit { t: enter, normal: best.1 })
    }
}

impl Convex {
    /// Where `ray` (in the shape's own space) first meets it within
    /// `0..=max_t`. Closed forms per shape: the slab test, ray–sphere,
    /// ray–capsule (its side, then its ends), Möller–Trumbore.
    pub fn raycast(&self, ray: Ray, max_t: f32) -> Option<SurfaceHit> {
        if !ray.origin.is_finite() || !ray.dir.is_finite() || max_t.is_nan() || max_t < 0.0 || !self.is_valid() {
            return None;
        }
        match *self {
            Convex::Sphere { radius } => ray_sphere(ray, Vec3::ZERO, radius, max_t),
            Convex::Capsule { half_height, radius } => ray_capsule(ray, half_height, radius, max_t),
            Convex::Cuboid { half_extents } => Aabb::from_center_half(Vec3::ZERO, half_extents).ray_hit(ray, max_t),
            Convex::Triangle { points } => ray_triangle(ray, points, max_t),
        }
    }

    /// [`Convex::raycast`] for the shape carried by `transform` (any affine
    /// transform), `ray` in the space it's carried into. `t` is the same in
    /// both spaces ([`Ray::transformed`]); the normal comes back by the
    /// inverse transpose.
    pub fn raycast_transformed(&self, transform: Mat4, ray: Ray, max_t: f32) -> Option<SurfaceHit> {
        let inverse = transform.inverse();
        if !inverse.is_finite() {
            return None;
        }
        let hit = self.raycast(ray.transformed(inverse), max_t)?;
        let normal = inverse.transpose().transform_vector3(hit.normal).normalize_or_zero();
        Some(SurfaceHit { t: hit.t, normal })
    }
}

fn ray_sphere(ray: Ray, center: Vec3, radius: f32, max_t: f32) -> Option<SurfaceHit> {
    let o = ray.origin - center;
    let c = o.length_squared() - radius * radius;
    if c <= 0.0 {
        return Some(SurfaceHit { t: 0.0, normal: Vec3::ZERO });
    }
    let (a, b) = (ray.dir.length_squared(), o.dot(ray.dir));
    if a <= 0.0 || b >= 0.0 {
        return None; // still, or heading away from it
    }
    let disc = b * b - a * c;
    if disc < 0.0 {
        return None;
    }
    let t = (-b - disc.sqrt()) / a;
    (t <= max_t).then(|| SurfaceHit { t, normal: (o + ray.dir * t).normalize_or_zero() })
}

fn ray_capsule(ray: Ray, half_height: f32, radius: f32, max_t: f32) -> Option<SurfaceHit> {
    let (o, d) = (ray.origin, ray.dir);
    let core_y = o.y.clamp(-half_height, half_height);
    if (o - Vec3::new(0.0, core_y, 0.0)).length_squared() <= radius * radius {
        return Some(SurfaceHit { t: 0.0, normal: Vec3::ZERO });
    }
    let mut best: Option<SurfaceHit> = None;
    let mut keep = |hit: SurfaceHit| {
        if best.is_none_or(|b| hit.t < b.t) {
            best = Some(hit);
        }
    };
    // The side: the infinite cylinder around Y, where it's between the ends.
    let a = d.x * d.x + d.z * d.z;
    if a > 0.0 {
        let b = o.x * d.x + o.z * d.z;
        let c = o.x * o.x + o.z * o.z - radius * radius;
        let disc = b * b - a * c;
        if c > 0.0 && disc >= 0.0 {
            let t = (-b - disc.sqrt()) / a;
            let p = ray.at(t);
            if t >= 0.0 && t <= max_t && p.y.abs() <= half_height {
                keep(SurfaceHit { t, normal: Vec3::new(p.x, 0.0, p.z).normalize_or_zero() });
            }
        }
    }
    // The ends: half-spheres, only past the side.
    for end in [half_height, -half_height] {
        if let Some(hit) = ray_sphere(ray, Vec3::new(0.0, end, 0.0), radius, max_t)
            && (ray.at(hit.t).y - end) * end.signum() >= 0.0
        {
            keep(hit);
        }
    }
    best
}

fn ray_triangle(ray: Ray, [a, b, c]: [Vec3; 3], max_t: f32) -> Option<SurfaceHit> {
    let (e1, e2) = (b - a, c - a);
    let p = ray.dir.cross(e2);
    let det = e1.dot(p);
    let scale = e1.length_squared().max(e2.length_squared()) * ray.dir.length();
    if det.abs() <= 1e-9 * scale || det.abs() == 0.0 {
        return None; // along its plane, or a flat triangle
    }
    let inv = 1.0 / det;
    let s = ray.origin - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = ray.dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    if !(0.0..=max_t).contains(&t) {
        return None;
    }
    // The face the ray comes from.
    let n = e1.cross(e2).normalize_or_zero();
    Some(SurfaceHit { t, normal: if n.dot(ray.dir) > 0.0 { -n } else { n } })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit() -> Aabb {
        Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5))
    }

    #[test]
    fn a_ray_enters_through_the_face_it_meets_first() {
        let hit = unit().ray_hit(Ray::new(Vec3::new(-3.0, 0.1, 0.2), Vec3::X), 10.0).unwrap();
        assert_eq!(hit, SurfaceHit { t: 2.5, normal: Vec3::NEG_X });
        let hit = unit().ray_hit(Ray::new(Vec3::new(0.0, 4.0, 0.0), Vec3::new(0.0, -2.0, 0.0)), 10.0).unwrap();
        assert_eq!(hit, SurfaceHit { t: 1.75, normal: Vec3::Y });
    }

    #[test]
    fn misses_and_short_rays_hit_nothing() {
        assert_eq!(unit().ray_hit(Ray::new(Vec3::new(-3.0, 2.0, 0.0), Vec3::X), 10.0), None);
        assert_eq!(unit().ray_hit(Ray::new(Vec3::new(-3.0, 0.0, 0.0), Vec3::X), 2.0), None);
        assert_eq!(unit().ray_hit(Ray::new(Vec3::new(-3.0, 0.0, 0.0), Vec3::NEG_X), 10.0), None);
    }

    #[test]
    fn a_ray_from_inside_hits_at_once() {
        assert_eq!(unit().ray_hit(Ray::new(Vec3::ZERO, Vec3::Y), 1.0), Some(SurfaceHit { t: 0.0, normal: Vec3::ZERO }));
    }

    #[test]
    fn a_diagonal_ray_takes_the_face_entered_last() {
        // From below-left, climbing: it crosses x = -0.5 at t = 2.5 (y = -0.25), inside.
        let ray = Ray::new(Vec3::new(-3.0, -1.5, 0.0), Vec3::new(1.0, 0.5, 0.0));
        assert_eq!(unit().ray_hit(ray, 10.0).unwrap().normal, Vec3::NEG_X);
        // Steeper: it crosses y = -0.5 first (t = 2, x = -1: outside), then
        // x = -0.5 (t = 2.5, y = 0: inside), so it came in through -X.
        let ray = Ray::new(Vec3::new(-3.0, -2.5, 0.0), Vec3::new(1.0, 1.0, 0.0));
        assert_eq!(unit().ray_hit(ray, 10.0).unwrap(), SurfaceHit { t: 2.5, normal: Vec3::NEG_X });
        // From below: y = -0.5 last.
        let ray = Ray::new(Vec3::new(-0.6, -3.0, 0.0), Vec3::new(0.2, 1.0, 0.0));
        assert_eq!(unit().ray_hit(ray, 10.0).unwrap().normal, Vec3::NEG_Y);
    }

    #[test]
    fn transformed_rays_keep_their_t() {
        let m = Mat4::from_scale_rotation_translation(Vec3::splat(2.0), glam::Quat::from_rotation_y(0.7), Vec3::ONE);
        let ray = Ray::new(Vec3::new(1.0, 2.0, 3.0), Vec3::new(0.3, -1.0, 0.5));
        let moved = ray.transformed(m);
        assert!((moved.at(1.7) - m.transform_point3(ray.at(1.7))).length() < 1e-5);
    }

    #[test]
    fn a_ray_through_the_middle_of_the_picture_looks_where_the_camera_does() {
        let view = glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.5, 0.1, 100.0);
        let ray = Ray::from_ndc((proj * view).inverse(), glam::Vec2::ZERO);
        let dir = ray.dir.normalize();
        assert!((dir - Vec3::NEG_Z).length() < 1e-4, "{dir}");
        assert!((ray.origin.z - 4.9).abs() < 1e-3, "{}", ray.origin);
    }

    #[test]
    fn rays_meet_spheres_and_capsules() {
        let ball = Convex::Sphere { radius: 1.0 };
        let hit = ball.raycast(Ray::new(Vec3::new(-5.0, 0.0, 0.0), Vec3::X * 2.0), 10.0).unwrap();
        assert!((hit.t - 2.0).abs() < 1e-6 && hit.normal == Vec3::NEG_X, "{hit:?}");
        assert_eq!(ball.raycast(Ray::new(Vec3::new(-5.0, 1.5, 0.0), Vec3::X), 10.0), None);
        assert_eq!(ball.raycast(Ray::new(Vec3::new(-5.0, 0.0, 0.0), Vec3::NEG_X), 10.0), None);
        assert_eq!(ball.raycast(Ray::new(Vec3::ZERO, Vec3::X), 10.0).unwrap().t, 0.0);

        let capsule = Convex::Capsule { half_height: 1.0, radius: 0.5 };
        // Its side, then its top end from above, then past its end's edge.
        let hit = capsule.raycast(Ray::new(Vec3::new(-5.0, 0.8, 0.0), Vec3::X), 10.0).unwrap();
        assert!((hit.t - 4.5).abs() < 1e-5 && (hit.normal - Vec3::NEG_X).length() < 1e-6, "{hit:?}");
        let hit = capsule.raycast(Ray::new(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y), 10.0).unwrap();
        assert!((hit.t - 3.5).abs() < 1e-5 && (hit.normal - Vec3::Y).length() < 1e-6, "{hit:?}");
        let hit = capsule.raycast(Ray::new(Vec3::new(-5.0, 1.3, 0.0), Vec3::X), 10.0).unwrap();
        let expected = 5.0 - (0.25f32 - 0.09).sqrt();
        assert!((hit.t - expected).abs() < 1e-5, "{hit:?}");
        assert_eq!(capsule.raycast(Ray::new(Vec3::new(-5.0, 1.6, 0.0), Vec3::X), 10.0), None);
    }

    #[test]
    fn rays_meet_triangles_from_either_side() {
        let tri = Convex::Triangle { points: [Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0)] };
        let down = tri.raycast(Ray::new(Vec3::new(0.0, 2.0, 0.0), Vec3::NEG_Y), 10.0).unwrap();
        assert_eq!((down.t, down.normal), (2.0, Vec3::Y));
        let up = tri.raycast(Ray::new(Vec3::new(0.0, -2.0, 0.0), Vec3::Y), 10.0).unwrap();
        assert_eq!(up.normal, Vec3::NEG_Y);
        assert_eq!(tri.raycast(Ray::new(Vec3::new(0.9, 2.0, 0.9), Vec3::NEG_Y), 10.0), None);
        assert_eq!(tri.raycast(Ray::new(Vec3::new(-5.0, 0.0, 0.0), Vec3::X), 10.0), None, "along its plane");
    }

    #[test]
    fn rays_meet_transformed_shapes() {
        // A unit sphere stretched to x radius 2, at x = 10.
        let m = Mat4::from_scale_rotation_translation(Vec3::new(2.0, 1.0, 1.0), glam::Quat::IDENTITY, Vec3::X * 10.0);
        let ball = Convex::Sphere { radius: 1.0 };
        let hit = ball.raycast_transformed(m, Ray::new(Vec3::ZERO, Vec3::X), 100.0).unwrap();
        assert!((hit.t - 8.0).abs() < 1e-5 && (hit.normal - Vec3::NEG_X).length() < 1e-5, "{hit:?}");
        let hit = ball.raycast_transformed(m, Ray::new(Vec3::new(10.0, 5.0, 0.0), Vec3::NEG_Y), 100.0).unwrap();
        assert!((hit.t - 4.0).abs() < 1e-5 && (hit.normal - Vec3::Y).length() < 1e-5, "{hit:?}");
        assert_eq!(ball.raycast_transformed(Mat4::from_scale(Vec3::ZERO), Ray::new(Vec3::ZERO, Vec3::X), 1.0), None);
        assert_eq!(ball.raycast(Ray::new(Vec3::new(f32::NAN, 0.0, 0.0), Vec3::X), 10.0), None);
    }
}
