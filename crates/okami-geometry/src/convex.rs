//! [`Convex`]: the convex primitives (sphere, capsule, box, triangle), and
//! [`Placed`]: one carried into a space by any affine transform, as the
//! tests between them ([`crate::gjk`]) see it.
//!
//! Each placed shape is a **core** grown by a **radius**: a sphere is a
//! point grown by its radius, a capsule a segment grown by its radius, a box
//! or a triangle itself grown by nothing. The tests run on the cores and
//! account for the radii afterwards, which is exact, and faster and steadier
//! for round shapes than treating them as curved surfaces.
//!
//! That only holds while the transform keeps a sphere a sphere: a rotation,
//! a translation and one scale for every axis (a similarity). Under uneven
//! scale or shear, a sphere becomes an ellipsoid; it's then placed whole (its
//! support function through the transform, no radius), which is just as
//! exact, only slower to converge.

use glam::{Mat3, Mat4, Vec3};

use crate::Aabb;

/// A convex primitive, in its own space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Convex {
    /// Around the origin.
    Sphere { radius: f32 },
    /// The segment from `(0, −half_height, 0)` to `(0, half_height, 0)` grown
    /// by `radius`: `2 · (half_height + radius)` tall. Y up, so a standing
    /// character is an unturned capsule.
    Capsule { half_height: f32, radius: f32 },
    /// Around the origin, `half_extents` from it on each axis.
    Cuboid { half_extents: Vec3 },
    /// Its three corners. Both faces count.
    Triangle { points: [Vec3; 3] },
}

impl Convex {
    /// The box around it, in its own space.
    pub fn bounds(&self) -> Aabb {
        match *self {
            Convex::Sphere { radius } => Aabb::from_center_half(Vec3::ZERO, Vec3::splat(radius)),
            Convex::Capsule { half_height, radius } => {
                Aabb::from_center_half(Vec3::ZERO, Vec3::new(radius, half_height + radius, radius))
            }
            Convex::Cuboid { half_extents } => Aabb::from_center_half(Vec3::ZERO, half_extents),
            Convex::Triangle { points } => Aabb::from_points(points),
        }
    }

    /// Every number finite, no size below 0.
    pub fn is_valid(&self) -> bool {
        let ok = |x: f32| x.is_finite() && x >= 0.0;
        match *self {
            Convex::Sphere { radius } => ok(radius),
            Convex::Capsule { half_height, radius } => ok(half_height) && ok(radius),
            Convex::Cuboid { half_extents } => half_extents.is_finite() && half_extents.cmpge(Vec3::ZERO).all(),
            Convex::Triangle { points } => points.iter().all(|p| p.is_finite()),
        }
    }

    /// The shape carried by `transform` (any affine transform: a world
    /// transform with its scale, even shear). `None` if the shape or the
    /// transform is unusable: a NaN, a size below 0, a transform that
    /// flattens space (a scale of 0).
    pub fn placed(&self, transform: Mat4) -> Option<Placed> {
        if !self.is_valid() || !transform.is_finite() {
            return None;
        }
        let linear = Mat3::from_mat4(transform);
        let center = transform.w_axis.truncate();
        let det = linear.determinant().abs();
        if det.is_nan() || det <= 1e-12 {
            return None;
        }
        let uniform = uniform_scale(linear);
        let rounded = |half_height: f32, radius: f32| match uniform {
            Some(scale) if half_height == 0.0 => Placed { core: Core::Point(center), radius: radius * scale },
            Some(scale) => Placed {
                core: Core::Segment(
                    center + linear * Vec3::new(0.0, -half_height, 0.0),
                    center + linear * Vec3::new(0.0, half_height, 0.0),
                ),
                radius: radius * scale,
            },
            None => Placed { core: Core::Mapped { linear, center, local: Local::Rounded { half_height, radius } }, radius: 0.0 },
        };
        Some(match *self {
            Convex::Sphere { radius } => rounded(0.0, radius),
            Convex::Capsule { half_height, radius } => rounded(half_height, radius),
            Convex::Cuboid { half_extents } => {
                Placed { core: Core::Mapped { linear, center, local: Local::Cuboid(half_extents) }, radius: 0.0 }
            }
            Convex::Triangle { points } => {
                Placed { core: Core::Triangle(points.map(|p| transform.transform_point3(p))), radius: 0.0 }
            }
        })
    }
}

/// The scale of `linear` if it's a rotation (or a mirror) times one scale for
/// every axis: its columns of one length and at right angles.
fn uniform_scale(linear: Mat3) -> Option<f32> {
    let (x, y, z) = (linear.x_axis, linear.y_axis, linear.z_axis);
    let (lx, ly, lz) = (x.length(), y.length(), z.length());
    let tol = 1e-5 * lx;
    let square = 1e-5 * lx * lx;
    ((ly - lx).abs() <= tol
        && (lz - lx).abs() <= tol
        && x.dot(y).abs() <= square
        && y.dot(z).abs() <= square
        && z.dot(x).abs() <= square)
        .then_some(lx)
}

/// A [`Convex`] carried into some space ([`Convex::placed`]): a core and a
/// radius around it. What the tests between shapes take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub(crate) core: Core,
    pub(crate) radius: f32,
}

/// What a placed shape grows its radius around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Core {
    Point(Vec3),
    Segment(Vec3, Vec3),
    Triangle([Vec3; 3]),
    /// A shape in its own space through an affine map: `center + linear · p`.
    Mapped { linear: Mat3, center: Vec3, local: Local },
}

/// A [`Core::Mapped`] shape in its own space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Local {
    Cuboid(Vec3),
    /// A capsule along Y (a sphere: `half_height` 0), whole.
    Rounded { half_height: f32, radius: f32 },
}

impl Core {
    /// The farthest point in direction `d` (any length; zero gives some
    /// point of the core).
    pub(crate) fn support(&self, d: Vec3) -> Vec3 {
        match *self {
            Core::Point(p) => p,
            Core::Segment(a, b) => {
                if d.dot(a) >= d.dot(b) {
                    a
                } else {
                    b
                }
            }
            Core::Triangle([a, b, c]) => {
                let (da, db, dc) = (d.dot(a), d.dot(b), d.dot(c));
                if da >= db && da >= dc {
                    a
                } else if db >= dc {
                    b
                } else {
                    c
                }
            }
            Core::Mapped { linear, center, local } => {
                // The farthest point of `M·S` along `d` is `M` of the
                // farthest point of `S` along `Mᵀ·d`.
                let dl = linear.transpose() * d;
                let p = match local {
                    Local::Cuboid(half) => Vec3::select(dl.cmpge(Vec3::ZERO), half, -half),
                    Local::Rounded { half_height, radius } => {
                        let y = if dl.y >= 0.0 { half_height } else { -half_height };
                        Vec3::new(0.0, y, 0.0) + dl.normalize_or_zero() * radius
                    }
                };
                center + linear * p
            }
        }
    }

    /// Some point of the core: where a search can start.
    pub(crate) fn any_point(&self) -> Vec3 {
        match *self {
            Core::Point(p) => p,
            Core::Segment(a, b) => (a + b) * 0.5,
            Core::Triangle([a, b, c]) => (a + b + c) / 3.0,
            Core::Mapped { center, .. } => center,
        }
    }

    fn translated(self, by: Vec3) -> Self {
        match self {
            Core::Point(p) => Core::Point(p + by),
            Core::Segment(a, b) => Core::Segment(a + by, b + by),
            Core::Triangle(points) => Core::Triangle(points.map(|p| p + by)),
            Core::Mapped { linear, center, local } => Core::Mapped { linear, center: center + by, local },
        }
    }
}

impl Placed {
    /// The farthest point of the shape in direction `d` (a unit vector for
    /// the radius to count right).
    pub fn support(&self, d: Vec3) -> Vec3 {
        self.core.support(d) + d.normalize_or_zero() * self.radius
    }

    /// The same shape moved by `by`.
    pub fn translated(&self, by: Vec3) -> Self {
        Self { core: self.core.translated(by), radius: self.radius }
    }

    /// The box around it, from its farthest points along each axis.
    pub fn bounds(&self) -> Aabb {
        let (mut min, mut max) = (Vec3::ZERO, Vec3::ZERO);
        for axis in 0..3 {
            let mut e = Vec3::ZERO;
            e[axis] = 1.0;
            max[axis] = self.support(e)[axis];
            min[axis] = self.support(-e)[axis];
        }
        Aabb::new(min, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn similarities_keep_cores_and_radii() {
        let m = Mat4::from_scale_rotation_translation(Vec3::splat(2.0), Quat::from_rotation_z(0.5), Vec3::X);
        let capsule = Convex::Capsule { half_height: 1.0, radius: 0.5 }.placed(m).unwrap();
        assert_eq!(capsule.radius, 1.0);
        assert!(matches!(capsule.core, Core::Segment(..)));
        let sphere = Convex::Sphere { radius: 0.5 }.placed(Mat4::from_translation(Vec3::Y)).unwrap();
        assert_eq!(sphere, Placed { core: Core::Point(Vec3::Y), radius: 0.5 });
    }

    #[test]
    fn uneven_scale_places_a_sphere_whole() {
        let m = Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0));
        let ellipsoid = Convex::Sphere { radius: 1.0 }.placed(m).unwrap();
        assert_eq!(ellipsoid.radius, 0.0);
        assert!((ellipsoid.support(Vec3::X) - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-6);
        assert!((ellipsoid.support(Vec3::Y) - Vec3::Y).length() < 1e-6);
        let b = ellipsoid.bounds();
        assert!((b.max - Vec3::new(2.0, 1.0, 1.0)).abs().max_element() < 1e-6, "{b:?}");
    }

    #[test]
    fn a_box_support_is_its_corner_and_bounds_match_arvo() {
        let m = Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 2.0, 0.5),
            Quat::from_euler(glam::EulerRot::YXZ, 0.3, 0.7, -0.2),
            Vec3::new(3.0, 0.0, -1.0),
        );
        let shape = Convex::Cuboid { half_extents: Vec3::new(1.0, 0.5, 2.0) };
        let placed = shape.placed(m).unwrap();
        let expected = shape.bounds().transformed(m);
        let b = placed.bounds();
        assert!((b.min - expected.min).abs().max_element() < 1e-5);
        assert!((b.max - expected.max).abs().max_element() < 1e-5);
    }

    #[test]
    fn unusable_shapes_and_transforms_place_nothing() {
        let unit = Convex::Sphere { radius: 1.0 };
        assert_eq!(unit.placed(Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0))), None);
        assert_eq!(unit.placed(Mat4::from_translation(Vec3::new(f32::NAN, 0.0, 0.0))), None);
        assert_eq!(Convex::Sphere { radius: -1.0 }.placed(Mat4::IDENTITY), None);
        assert_eq!(Convex::Cuboid { half_extents: Vec3::new(1.0, f32::INFINITY, 1.0) }.placed(Mat4::IDENTITY), None);
    }
}
