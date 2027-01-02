//! Skeletons: a glTF file's skins ([`gltf`](super::gltf)), or a source of its own
//! describing one, a primitive or joint by joint (as the glTF importer writes them):
//!
//! ```toml
//! # chain.skeleton.toml
//! primitive = "chain"   # a straight chain along +Y, pairs with the `tube` mesh
//! joints = 10
//! length = 3.0
//! ```
//!
//! ```toml
//! [[joints]]                       # parents before their children
//! name = "hips"                    # what clips move it by
//! translation = [0.0, 0.9, 0.0]    # its rest pose, as a Transform
//!
//! [[joints]]
//! name = "spine"
//! parent = 0                       # the joint's number, from 0
//! # inverse_bind = [..]            # 16 numbers, by columns, if it was modelled in another pose
//! ```
//!
//! Compiling checks the file and keeps it; loading builds the skeleton
//! (a few joints: nothing worth storing built).

use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext};
use crate::{Skeleton, SkeletonData, Transform};

/// Skeletons: see the [module docs](self).
pub struct SkeletonImporter;

/// Nothing to set yet: the source file says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkeletonParams {}

/// A skeleton, joint by joint.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JointsFile {
    joints: Vec<JointFile>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JointFile {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<usize>,
    #[serde(default)]
    translation: Vec3,
    #[serde(default)]
    rotation: Quat,
    #[serde(default = "one")]
    scale: Vec3,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inverse_bind: Option<[f32; 16]>,
}

fn one() -> Vec3 {
    Vec3::ONE
}

/// `skeleton` (its joints named) as a file, joint by joint.
pub fn write_skeleton(skeleton: &Skeleton) -> Result<String, ContentError> {
    skeleton.check().map_err(ContentError::Invalid)?;
    let joints = skeleton.parents.iter().zip(&skeleton.rest_pose).enumerate().map(|(i, (&parent, rest))| JointFile {
        name: skeleton.names.get(i).cloned().unwrap_or_else(|| format!("joint {i}")),
        parent,
        translation: rest.translation,
        rotation: rest.rotation,
        scale: rest.scale,
        inverse_bind: skeleton.inverse_bind.get(i).map(Mat4::to_cols_array),
    });
    toml::to_string(&JointsFile { joints: joints.collect() }).map_err(|err| ContentError::Invalid(err.to_string()))
}

fn from_joints(file: JointsFile) -> Result<Skeleton, String> {
    let bound = file.joints.iter().filter(|j| j.inverse_bind.is_some()).count();
    if bound != 0 && bound != file.joints.len() {
        return Err("`inverse_bind` is for every joint, or none".into());
    }
    let mut skeleton = Skeleton::default();
    for joint in file.joints {
        skeleton.names.push(joint.name);
        skeleton.parents.push(joint.parent);
        skeleton.rest_pose.push(Transform { translation: joint.translation, rotation: Transform::rotation_from_file(joint.rotation), scale: joint.scale });
        skeleton.inverse_bind.extend(joint.inverse_bind.map(|m| Mat4::from_cols_array(&m)));
    }
    skeleton.check()?;
    Ok(skeleton)
}

/// A `.skeleton.toml` file of a primitive.
#[derive(Debug, Deserialize)]
#[serde(tag = "primitive", rename_all = "lowercase", deny_unknown_fields)]
enum SkeletonSource {
    Chain { joints: usize, length: f32 },
}

fn read(bytes: &[u8]) -> Result<Skeleton, ContentError> {
    let invalid = |why: String| ContentError::Invalid(why);
    let text = std::str::from_utf8(bytes).map_err(|err| invalid(format!("not UTF-8: {err}")))?;
    let table: toml::Table = toml::from_str(text).map_err(|err| invalid(err.message().to_owned()))?;
    if table.get("joints").is_some_and(toml::Value::is_array) {
        let file: JointsFile = toml::from_str(text).map_err(|err| invalid(err.message().to_owned()))?;
        return from_joints(file).map_err(invalid);
    }
    let source: SkeletonSource = toml::from_str(text).map_err(|err| invalid(err.message().to_owned()))?;
    match source {
        SkeletonSource::Chain { joints, length } => {
            if joints == 0 {
                return Err(invalid("joints must be > 0".into()));
            }
            if !(length > 0.0 && length.is_finite()) {
                return Err(invalid("length must be > 0".into()));
            }
            Ok(Skeleton::chain(joints, length))
        }
    }
}

impl Importer for SkeletonImporter {
    type Params = SkeletonParams;
    type Asset = Skeleton;

    const KIND: &'static str = "skeleton";
    const CONFIG: &'static str = "skeletons.toml";
    const EXTENSIONS: &'static [&'static str] = &["skeleton.toml"];
    const OUTPUT: &'static str = "skeleton";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], _params: &SkeletonParams) -> Result<Vec<u8>, ContentError> {
        read(source)?;
        Ok(source.to_vec())
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(Skeleton, SkeletonData), ContentError> {
        let skeleton = read(compiled)?;
        let data = skeleton.data().map_err(ContentError::Invalid)?;
        Ok((skeleton, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::import;

    fn skeleton(text: &str) -> Result<(Skeleton, SkeletonData), ContentError> {
        import::<SkeletonImporter>(text.as_bytes(), &SkeletonParams::default(), &LoadContext::default())
    }

    #[test]
    fn a_chain_loads_as_made_in_code() {
        let (front, data) = skeleton("primitive = \"chain\"\njoints = 4\nlength = 2.0").unwrap();
        let made = Skeleton::chain(4, 2.0);
        assert_eq!(data, made.data().unwrap());
        assert_eq!(front, made);
        assert!(skeleton("primitive = \"chain\"\njoints = 0\nlength = 2.0").is_err());
        assert!(skeleton("primitive = \"star\"").is_err());
    }

    #[test]
    fn joints_are_read_as_written() {
        let hips = Transform::from_translation(Vec3::new(0.1, 0.9, -0.3)).with_rotation(Quat::from_rotation_y(0.7));
        let made = Skeleton {
            parents: vec![None, Some(0)],
            rest_pose: vec![hips, Transform::IDENTITY.with_uniform_scale(1.1)],
            names: vec!["hips".into(), "spine".into()],
            inverse_bind: vec![Mat4::from_rotation_x(0.3), Mat4::from_translation(Vec3::X)],
        };
        let (front, data) = skeleton(&write_skeleton(&made).unwrap()).unwrap();
        assert_eq!((&front.names, &front.parents), (&made.names, &made.parents));
        assert!(front.rest_pose.iter().zip(&made.rest_pose).all(|(a, b)| a.to_matrix().abs_diff_eq(b.to_matrix(), 1e-6)));
        assert_eq!(data.inverse_bind, made.inverse_bind);

        let (plain, data) = skeleton("[[joints]]\nname = \"a\"\ntranslation = [0.0, 2.0, 0.0]").unwrap();
        assert_eq!(plain.rest_pose[0].scale, Vec3::ONE);
        assert!(data.inverse_bind[0].abs_diff_eq(Mat4::from_translation(Vec3::new(0.0, -2.0, 0.0)), 1e-6));
        assert!(skeleton("[[joints]]\nname = \"a\"\nparent = 0").is_err(), "its own parent");
        assert!(skeleton("joints = []").is_err());
    }
}
