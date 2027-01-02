//! Joint hierarchies and the maths that turns a pose into skinning matrices.

use glam::Mat4;

use crate::Transform;

use okami_asset::Skeleton as SkeletonDesc;

/// A validated skeleton with its inverse bind matrices (the asset's front
/// end and data, together).
#[derive(Debug, Clone)]
pub(crate) struct Skeleton {
    desc: SkeletonDesc,
    /// Inverse of each joint's model-space rest transform: takes a vertex
    /// from model space into that joint's local space.
    inverse_bind: Vec<Mat4>,
}

impl Skeleton {
    pub(crate) fn new(desc: &SkeletonDesc) -> Result<Self, String> {
        let data = desc.data()?;
        Ok(Self { desc: desc.clone(), inverse_bind: data.inverse_bind })
    }

    /// Append one skinning matrix per joint to `out`:
    /// `model_space(pose)[j] * inverse_bind[j]`, which moves a vertex from
    /// where it sits in the rest pose to where joint `j` now carries it.
    /// `scratch` is reused between calls to avoid allocating.
    pub(crate) fn skinning_matrices(&self, pose: &[Transform], scratch: &mut Vec<Mat4>, out: &mut Vec<Mat4>) {
        self.desc.model_space(pose, scratch);
        out.extend(scratch.iter().zip(&self.inverse_bind).map(|(global, inverse)| *global * *inverse));
    }
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};

    use super::*;

    #[test]
    fn rest_pose_gives_identity_matrices() {
        let skeleton = Skeleton::new(&SkeletonDesc::chain(5, 4.0)).unwrap();
        let mut out = Vec::new();
        skeleton.skinning_matrices(&[], &mut Vec::new(), &mut out);
        assert_eq!(out.len(), 5);
        for m in out {
            assert!(m.abs_diff_eq(Mat4::IDENTITY, 1e-5), "{m:?}");
        }
    }

    #[test]
    fn rotating_the_root_carries_descendants() {
        // Two joints: root at the origin, child 1 unit up.
        let desc = SkeletonDesc::chain(2, 1.0);
        let skeleton = Skeleton::new(&desc).unwrap();

        // Rotate the root 90° about Z: +Y swings to -X.
        let mut pose = desc.rest_pose.clone();
        pose[0].rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);

        let mut out = Vec::new();
        skeleton.skinning_matrices(&pose, &mut Vec::new(), &mut out);

        // A vertex at the child joint's rest position follows the child.
        let moved = out[1].transform_point3(Vec3::new(0.0, 1.0, 0.0));
        assert!(moved.abs_diff_eq(Vec3::new(-1.0, 0.0, 0.0), 1e-5), "{moved:?}");
    }

    #[test]
    fn rejects_children_before_parents() {
        let desc = SkeletonDesc {
            parents: vec![Some(1), None],
            rest_pose: vec![Transform::IDENTITY; 2],
            ..Default::default()
        };
        assert!(Skeleton::new(&desc).is_err());
    }
}
