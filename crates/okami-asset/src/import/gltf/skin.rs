//! A glTF file's skins as [`Skeleton`]s, its skinned meshes, and its
//! animations as [`PoseClip`]s.
//!
//! Every skin of a file gets the **same joints**: all its skins' and every
//! node above them (an armature, which may be turned or animated). So one
//! pose fits whatever is worn by one character, and clips go by the nodes'
//! names.

use std::collections::{HashMap, HashSet};

use glam::{Mat3, Mat4, Quat, Vec3};
use gltf::{Gltf, animation::{Interpolation, util::ReadOutputs}};

use crate::{
    JointKeys, Keys, PoseClip, Skeleton, Transform,
    mesh::{MeshData, SkinnedMeshData, SkinnedVertex},
    pose_clip::Between,
};

/// Keys a second a curved (`CUBICSPLINE`) animation is made into.
const CURVE_RATE: f32 = 60.0;

/// The file's skins.
pub(super) struct Skins {
    /// By skin.
    pub skeletons: Vec<Skeleton>,
    /// Which joint each node is, if it is one.
    joints: HashMap<usize, u16>,
    /// Takes a vertex as the file has it to where it is in the rest pose
    /// (near enough): vertices may be stored in other units or turned, which
    /// how big a mesh looks is told by. What it changes, the inverse binds
    /// change back.
    base: Mat4,
}

/// Every node's name, each its own.
pub(super) fn node_names(file: &Gltf) -> Vec<String> {
    let mut taken = HashSet::new();
    let unique = |node: gltf::Node<'_>| {
        let base = node.name().map_or_else(|| format!("node {}", node.index()), str::to_owned);
        let mut name = base.clone();
        let mut n = 1;
        while !taken.insert(name.clone()) {
            n += 1;
            name = format!("{base} {n}");
        }
        name
    };
    file.nodes().map(unique).collect()
}

fn local(node: &gltf::Node<'_>) -> Transform {
    let (translation, rotation, scale) = node.transform().decomposed();
    Transform { translation: translation.into(), rotation: Quat::from_array(rotation).normalize(), scale: scale.into() }
}

impl Skins {
    pub fn read(file: &Gltf, buffers: &[Vec<u8>], names: &[String]) -> Result<Self, String> {
        let none = Self { skeletons: Vec::new(), joints: HashMap::new(), base: Mat4::IDENTITY };
        if file.skins().len() == 0 {
            return Ok(none);
        }
        let parents: HashMap<usize, usize> = file.nodes().flat_map(|n| n.children().map(move |c| (c.index(), n.index())).collect::<Vec<_>>()).collect();
        // The joints, and every node above them.
        let mut wanted = HashSet::new();
        for joint in file.skins().flat_map(|skin| skin.joints().map(|j| j.index()).collect::<Vec<_>>()) {
            let mut node = Some(joint);
            while let Some(n) = node.filter(|&n| wanted.insert(n)) {
                node = parents.get(&n).copied();
            }
        }
        // Parents before their children.
        let mut joints = HashMap::new();
        let mut shape = Skeleton::default();
        let mut stack: Vec<_> = file.nodes().filter(|n| !parents.contains_key(&n.index())).collect();
        stack.reverse();
        while let Some(node) = stack.pop() {
            if !wanted.contains(&node.index()) {
                continue;
            }
            let joint = u16::try_from(shape.parents.len()).map_err(|_| "more joints than a mesh can name (65536)")?;
            joints.insert(node.index(), joint);
            shape.parents.push(parents.get(&node.index()).and_then(|p| joints.get(p)).map(|&j| usize::from(j)));
            shape.rest_pose.push(local(&node));
            shape.names.push(names[node.index()].clone());
            let children: Vec<_> = node.children().collect();
            stack.extend(children.into_iter().rev());
        }

        let mut rest = Vec::new();
        shape.model_space(&[], &mut rest);
        let rest_binds: Vec<Mat4> = rest.iter().map(Mat4::inverse).collect();
        let mut base = None;
        let mut skeletons = Vec::new();
        for skin in file.skins() {
            let reader = skin.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
            let given: Option<Vec<Mat4>> = reader.read_inverse_bind_matrices().map(|m| m.map(|m| Mat4::from_cols_array_2d(&m)).collect());
            let given = given.unwrap_or_else(|| vec![Mat4::IDENTITY; skin.joints().len()]);
            if given.len() < skin.joints().len() || !given.iter().all(Mat4::is_finite) {
                return Err(format!("skin {}: its inverse bind matrices aren't one for each joint", skin.index()));
            }
            let its: Vec<(usize, Mat4)> = skin.joints().filter_map(|j| joints.get(&j.index()).map(|&j| usize::from(j))).zip(given).collect();
            let base = *base.get_or_insert_with(|| {
                let first = its.first().map_or(Mat4::IDENTITY, |&(joint, bind)| rest[joint] * bind);
                // (Mirrored or flat, it's left as it is.)
                let usable = first.is_finite() && first.determinant() > 1e-12 && !first.abs_diff_eq(Mat4::IDENTITY, 1e-4);
                if usable { first } else { Mat4::IDENTITY }
            });
            let back = base.inverse();
            let mut binds = rest_binds.clone();
            for (joint, bind) in its {
                binds[joint] = bind * back;
            }
            // As its rest pose says, but for rounding: nothing to keep.
            let same = binds.iter().zip(&rest_binds).all(|(a, b)| a.abs_diff_eq(*b, 1e-5));
            skeletons.push(Skeleton { inverse_bind: if same { Vec::new() } else { binds }, ..shape.clone() });
        }
        for skeleton in &skeletons {
            skeleton.check()?;
        }
        Ok(Self { skeletons, joints, base: base.unwrap_or(Mat4::IDENTITY) })
    }

    /// Whether `node` is one of their joints, or above one.
    pub fn moves(&self, node: usize) -> bool {
        self.joints.contains_key(&node)
    }

    /// `mesh`, as the primitive's skin moves it.
    pub fn skin(&self, mesh: MeshData, primitive: &gltf::Primitive<'_>, skin: &gltf::Skin<'_>, buffers: &[Vec<u8>]) -> Result<SkinnedMeshData, String> {
        let joints: Vec<u16> = skin.joints().filter_map(|j| self.joints.get(&j.index()).copied()).collect();
        let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
        // Four to a set; a file may have several sets.
        let mut held: Vec<Vec<(u16, f32)>> = vec![Vec::new(); mesh.vertices.len()];
        for set in 0.. {
            let (Some(which), Some(weights)) = (reader.read_joints(set), reader.read_weights(set)) else { break };
            for ((held, which), weights) in held.iter_mut().zip(which.into_u16()).zip(weights.into_f32()) {
                for (joint, weight) in which.into_iter().zip(weights).filter(|&(_, w)| w > 0.0) {
                    let joint = *joints.get(usize::from(joint)).ok_or("a vertex held by a joint its skin doesn't have")?;
                    held.push((joint, weight));
                }
            }
        }
        let normals = Mat3::from_mat4(self.base).inverse().transpose();
        let vertices = mesh.vertices.iter().zip(held).map(|(v, mut held)| {
            held.sort_by(|a, b| b.1.total_cmp(&a.1)); // the strongest four
            held.truncate(4);
            let sum: f32 = held.iter().map(|h| h.1).sum();
            // (Held by nothing: by the skin's first joint.)
            let (mut which, mut weights) = ([joints.first().copied().unwrap_or(0); 4], [1.0, 0.0, 0.0, 0.0]);
            if sum > 0.0 && sum.is_finite() {
                weights = [0.0; 4];
                for (slot, (joint, weight)) in held.into_iter().enumerate() {
                    (which[slot], weights[slot]) = (joint, weight / sum);
                }
            }
            let [x, y, z, w] = v.tangent;
            let tangent = self.base.transform_vector3(Vec3::new(x, y, z)).normalize_or_zero();
            SkinnedVertex {
                position: self.base.transform_point3(v.position.into()).into(),
                normal: (normals * Vec3::from(v.normal)).normalize_or(Vec3::Y).into(),
                uv: v.uv,
                tangent: [tangent.x, tangent.y, tangent.z, w],
                joints: which,
                weights,
            }
        });
        Ok(SkinnedMeshData { vertices: vertices.collect(), indices: mesh.indices, coarser: Vec::new() })
    }
}

/// The file's animations, by name (each its own; `n` for one without).
pub(super) fn clips(file: &Gltf, buffers: &[Vec<u8>], names: &[String]) -> Result<Vec<(String, PoseClip)>, String> {
    let mut made: Vec<(String, PoseClip)> = Vec::new();
    for animation in file.animations() {
        // (A part's name is the rest of a line: docs of `redirect_parts`.)
        let base = animation.name().map_or_else(|| animation.index().to_string(), |n| n.replace(['\n', '\r', '#'], " ").trim().to_owned());
        let mut name = base.clone();
        let mut n = 1;
        while made.iter().any(|(taken, _)| *taken == name) {
            n += 1;
            name = format!("{base} {n}");
        }
        let clip = clip(&animation, buffers, names).map_err(|err| format!("animation `{name}`: {err}"))?;
        made.push((name, clip));
    }
    Ok(made)
}

fn clip(animation: &gltf::Animation<'_>, buffers: &[Vec<u8>], names: &[String]) -> Result<PoseClip, String> {
    let mut clip = PoseClip::default();
    let mut of_node: HashMap<usize, usize> = HashMap::new();
    for channel in animation.channels() {
        let node = channel.target().node().index();
        let reader = channel.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
        let (Some(times), Some(values)) = (reader.read_inputs(), reader.read_outputs()) else {
            return Err("keys that aren't in the file".into());
        };
        let times: Vec<f32> = times.collect();
        clip.length = clip.length.max(times.last().copied().unwrap_or(0.0));
        let slot = *of_node.entry(node).or_insert_with(|| {
            clip.joints.push(JointKeys { joint: names[node].clone(), ..Default::default() });
            clip.joints.len() - 1
        });
        let joint = &mut clip.joints[slot];
        let how = channel.sampler().interpolation();
        match values {
            ReadOutputs::Translations(values) => joint.translation = keys(times, values.map(Vec3::from).collect(), how, |v| v)?,
            ReadOutputs::Scales(values) => joint.scale = keys(times, values.map(Vec3::from).collect(), how, |v| v)?,
            ReadOutputs::Rotations(values) => {
                let unit = |q: Quat| if q.length_squared() > 1e-12 { q.normalize() } else { Quat::IDENTITY };
                let values: Vec<Quat> = values.into_f32().map(Quat::from_array).collect();
                // (A curve's slopes aren't rotations: only what it comes to is made one.)
                joint.rotation = keys(times, values, how, unit)?;
            }
            // A mesh's shapes: not drawn.
            ReadOutputs::MorphTargetWeights(_) => {}
        }
    }
    clip.check()?;
    Ok(clip)
}

/// What a curve is added up from.
trait Curve: Between + std::ops::Add<Output = Self> + std::ops::Mul<f32, Output = Self> {}
impl<T: Between + std::ops::Add<Output = T> + std::ops::Mul<f32, Output = T>> Curve for T {}

/// A channel's keys as straight lines; `finish` what's made of each value.
fn keys<T: Curve>(times: Vec<f32>, values: Vec<T>, how: Interpolation, finish: impl Fn(T) -> T) -> Result<Keys<T>, String> {
    let made = match how {
        Interpolation::Linear => Keys::new(times, values.into_iter().map(finish).collect())?,
        // Each value until the next key, then a jump.
        Interpolation::Step => {
            let values: Vec<T> = values.into_iter().map(finish).collect();
            if times.len() != values.len() {
                return Err("not a value for each time".into());
            }
            let (mut at, mut stepped) = (Vec::new(), Vec::new());
            for (i, (&time, &value)) in times.iter().zip(&values).enumerate() {
                if let Some(before) = i.checked_sub(1) {
                    at.push(time);
                    stepped.push(values[before]);
                }
                at.push(time);
                stepped.push(value);
            }
            Keys::new(at, stepped)?
        }
        // For each key the slope it's come to by, its value, the slope it's left by.
        Interpolation::CubicSpline => {
            let (groups, rest) = values.as_chunks::<3>();
            if groups.len() != times.len() || !rest.is_empty() {
                return Err("not two slopes and a value for each time".into());
            }
            let (mut at, mut curve) = (Vec::new(), Vec::new());
            for (time, group) in times.windows(2).zip(groups.windows(2)) {
                let (length, [_, from, leave], [arrive, to, _]) = (time[1] - time[0], group[0], group[1]);
                let steps = (length * CURVE_RATE).ceil().clamp(1.0, 1e6) as u32;
                for step in 0..steps {
                    let t = step as f32 / steps as f32;
                    let (t2, t3) = (t * t, t * t * t);
                    at.push(time[0] + t * length);
                    curve.push(finish(
                        from * (2.0 * t3 - 3.0 * t2 + 1.0)
                            + leave * ((t3 - 2.0 * t2 + t) * length)
                            + to * (3.0 * t2 - 2.0 * t3)
                            + arrive * ((t3 - t2) * length),
                    ));
                }
            }
            if let (Some(&time), Some(group)) = (times.last(), groups.last()) {
                at.push(time);
                curve.push(finish(group[1]));
            }
            Keys::new(at, curve)?
        }
    };
    Ok(made.simplified())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_jump_and_curves_pass_through_their_keys() {
        let x = |v: f32| Vec3::new(v, 0.0, 0.0);
        let step = keys(vec![0.0, 1.0], vec![x(1.0), x(3.0)], Interpolation::Step, |v| v).unwrap();
        assert_eq!([step.at(0.9), step.at(1.0)], [Some(x(1.0)), Some(x(3.0))]);
        // Level at both ends: an S through the middle.
        let flat = [x(0.0), x(0.0), x(0.0), x(0.0), x(2.0), x(0.0)];
        let curve = keys(vec![0.0, 1.0], flat.to_vec(), Interpolation::CubicSpline, |v| v).unwrap();
        let at = |t| curve.at(t).unwrap().x;
        assert!((at(0.5) - 1.0).abs() < 1e-3 && at(0.1) < 0.06 && at(1.0) == 2.0);
        assert!(keys(vec![0.0, 1.0], vec![x(0.0); 2], Interpolation::CubicSpline, |v| v).is_err());
        assert!(keys(vec![1.0, 0.0], vec![x(0.0); 2], Interpolation::Linear, |v| v).is_err());
    }
}
