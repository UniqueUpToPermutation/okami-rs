use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// Position, rotation and scale of an object.
///
/// Kept as separate parts (rather than a matrix) so that two transforms can
/// be blended correctly ([`lerp`](Self::lerp): translation and scale lerp,
/// rotation slerps), e.g. for animation.
///
/// In a file (a scene), every field is optional:
///
/// ```toml
/// translation = [0.0, 1.0, 0.0]
/// rotation_degrees = [0.0, 90.0, 0.0]   # Euler, X then Y then Z; or
/// # rotation = [0.0, 0.707, 0.0, 0.707] # a quaternion, x y z w
/// scale = 2.0                           # or [1.0, 2.0, 1.0]
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "TransformFile")]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };

    pub fn from_translation(translation: Vec3) -> Self {
        Self { translation, ..Self::IDENTITY }
    }

    pub fn from_rotation(rotation: Quat) -> Self {
        Self { rotation, ..Self::IDENTITY }
    }

    /// At `eye`, its -Z axis (the way a camera looks, and a directional light
    /// shines) towards `target`, its +Y axis as close to the world's as that
    /// allows. Looking straight up or down, where that says nothing, +X stays
    /// the world's; at itself, it isn't turned.
    pub fn looking_at(eye: Vec3, target: Vec3) -> Self {
        let rotation = match (eye - target).try_normalize() {
            Some(back) => {
                let right = Vec3::Y.cross(back).try_normalize().unwrap_or(Vec3::X);
                Quat::from_mat3(&Mat3::from_cols(right, back.cross(right), back))
            }
            None => Quat::IDENTITY,
        };
        Self { translation: eye, rotation, scale: Vec3::ONE }
    }

    pub fn with_translation(mut self, translation: Vec3) -> Self {
        self.translation = translation;
        self
    }

    pub fn with_rotation(mut self, rotation: Quat) -> Self {
        self.rotation = rotation;
        self
    }

    pub fn with_scale(mut self, scale: Vec3) -> Self {
        self.scale = scale;
        self
    }

    pub fn with_uniform_scale(self, scale: f32) -> Self {
        self.with_scale(Vec3::splat(scale))
    }

    /// The rotation a file's quaternion means: turned into a unit one, but one written by a program is one already, and
    /// stays so to the last digit (others playing compare them).
    pub fn rotation_from_file(q: Quat) -> Quat {
        if (q.length_squared() - 1.0).abs() < 1e-6 { q } else { q.normalize() }
    }

    /// The rotation a file's `rotation_degrees` means: Euler angles, X then Y then Z.
    pub fn rotation_from_degrees(d: Vec3) -> Quat {
        Quat::from_euler(EulerRot::XYZ, d.x.to_radians(), d.y.to_radians(), d.z.to_radians())
    }

    pub fn to_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// `t = 0` gives `self`, `t = 1` gives `other`.
    pub fn lerp(&self, other: &Self, t: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, t),
            rotation: self.rotation.slerp(other.rotation, t),
            scale: self.scale.lerp(other.scale, t),
        }
    }
}

impl From<Vec3> for Transform {
    fn from(translation: Vec3) -> Self {
        Self::from_translation(translation)
    }
}

/// How a [`Transform`] is written in a file.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TransformFile {
    translation: Vec3,
    rotation: Option<Quat>,
    rotation_degrees: Option<Vec3>,
    scale: Option<Scale>,
}

impl Default for TransformFile {
    fn default() -> Self {
        Self { translation: Vec3::ZERO, rotation: None, rotation_degrees: None, scale: None }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Scale {
    Uniform(f32),
    Axes(Vec3),
}

impl TryFrom<TransformFile> for Transform {
    type Error = String;

    fn try_from(file: TransformFile) -> Result<Self, String> {
        let rotation = match (file.rotation, file.rotation_degrees) {
            (Some(_), Some(_)) => return Err("give `rotation` or `rotation_degrees`, not both".into()),
            (Some(q), None) => Self::rotation_from_file(q),
            (None, Some(d)) => Self::rotation_from_degrees(d),
            (None, None) => Quat::IDENTITY,
        };
        let scale = match file.scale {
            Some(Scale::Uniform(s)) => Vec3::splat(s),
            Some(Scale::Axes(v)) => v,
            None => Vec3::ONE,
        };
        Ok(Self { translation: file.translation, rotation, scale })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looking_at_points_minus_z() {
        let eye = Vec3::new(3.0, 2.0, 5.0);
        for target in [Vec3::ZERO, Vec3::new(-4.0, 9.0, 8.0), eye + Vec3::Y, eye - Vec3::Y * 3.0] {
            let t = Transform::looking_at(eye, target);
            let ahead = (target - eye).normalize();
            assert!((t.rotation * Vec3::NEG_Z).abs_diff_eq(ahead, 1e-6), "towards {target}");
            assert!((t.rotation * Vec3::X).y.abs() < 1e-6, "level");
            assert!((t.rotation * Vec3::Y).y > -1e-6, "not upside down");
            assert_eq!(t.translation, eye);
        }
        assert_eq!(Transform::looking_at(eye, eye), Transform::from_translation(eye));
    }

    #[test]
    fn lerp_endpoints_and_midpoint() {
        let a = Transform::from_translation(Vec3::ZERO);
        let b = Transform::from_translation(Vec3::new(2.0, 0.0, 0.0))
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
            .with_uniform_scale(3.0);

        assert_eq!(a.lerp(&b, 0.0), a);
        let end = a.lerp(&b, 1.0);
        assert!(end.translation.abs_diff_eq(b.translation, 1e-6));
        assert!(end.rotation.abs_diff_eq(b.rotation, 1e-6));

        let mid = a.lerp(&b, 0.5);
        assert!(mid.translation.abs_diff_eq(Vec3::new(1.0, 0.0, 0.0), 1e-6));
        assert!(mid.scale.abs_diff_eq(Vec3::splat(2.0), 1e-6));
        let expected = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);
        assert!(mid.rotation.abs_diff_eq(expected, 1e-5));
    }

    #[test]
    fn read_from_toml() {
        let t: Transform = toml::from_str("translation = [1.0, 2.0, 3.0]\nrotation_degrees = [0.0, 90.0, 0.0]\nscale = 2.0").unwrap();
        assert_eq!(t.translation, Vec3::new(1.0, 2.0, 3.0));
        assert!(t.rotation.abs_diff_eq(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), 1e-6));
        assert_eq!(t.scale, Vec3::splat(2.0));

        let empty: Transform = toml::from_str("").unwrap();
        assert_eq!(empty, Transform::IDENTITY);

        // What it writes, it reads back.
        let back: Transform = toml::from_str(&toml::to_string(&t).unwrap()).unwrap();
        assert!(back.rotation.abs_diff_eq(t.rotation, 1e-6) && back.translation == t.translation);

        let both = toml::from_str::<Transform>("rotation = [0.0, 0.0, 0.0, 1.0]\nrotation_degrees = [0.0, 0.0, 0.0]");
        assert!(both.is_err());
        assert!(toml::from_str::<Transform>("translaton = [0.0, 0.0, 0.0]").is_err(), "a typo is an error");
    }
}
