//! [`PoseClip`]: how a skeleton's joints move for a few seconds (a walk, a
//! jump), from a glTF file's animation.

use std::ops::RangeInclusive;

use glam::{Quat, Vec3};
use okami_block::Tag;

use crate::{Asset, ContentPort, LoadRequest, Loaded, Registry, Release, Resource, Skeleton, Transform};

/// A recording of a skeleton's joints moving (an "animation" in Blender and
/// in glTF files): keys of each joint's transform, relative to its parent,
/// over time.
///
/// Joints go by **name**, so a clip plays on any skeleton whose joints are
/// named alike, another file's too. A joint it says nothing of stays in the
/// skeleton's rest pose.
///
/// The front end is all there is (its data is `()`): no backend keeps a
/// copy, the sim poses from these keys.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PoseClip {
    /// In seconds.
    pub length: f32,
    pub joints: Vec<JointKeys>,
}

/// One joint's keys in a [`PoseClip`]. A part without keys rests.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JointKeys {
    pub joint: String,
    pub translation: Keys<Vec3>,
    pub rotation: Keys<Quat>,
    pub scale: Keys<Vec3>,
}

/// Values at times, a straight line (an even turn) between each two. Two
/// keys at one time are a jump there.
#[derive(Debug, Clone, PartialEq)]
pub struct Keys<T> {
    times: Vec<f32>,
    values: Vec<T>,
}

// (Derived, it would ask for `T: Default`, which no keys don't need.)
impl<T> Default for Keys<T> {
    fn default() -> Self {
        Self { times: Vec::new(), values: Vec::new() }
    }
}

/// What [`Keys`] are of: what's between two of them.
pub trait Between: Copy + PartialEq {
    fn between(self, other: Self, t: f32) -> Self;
}

impl Between for Vec3 {
    fn between(self, other: Self, t: f32) -> Self {
        self.lerp(other, t)
    }
}

impl Between for Quat {
    fn between(self, other: Self, t: f32) -> Self {
        self.slerp(other, t) // the short way round
    }
}

impl<T: Between> Keys<T> {
    /// `times` in order, a value each; an `Err` if they aren't.
    pub fn new(times: Vec<f32>, values: Vec<T>) -> Result<Self, String> {
        if times.len() != values.len() {
            return Err(format!("{} times for {} values", times.len(), values.len()));
        }
        if !times.iter().all(|t| t.is_finite()) || !times.is_sorted() {
            return Err("times out of order".into());
        }
        Ok(Self { times, values })
    }

    pub fn times(&self) -> &[f32] {
        &self.times
    }

    pub fn values(&self) -> &[T] {
        &self.values
    }

    /// One key, if every key is the same.
    pub fn simplified(mut self) -> Self {
        if self.values.windows(2).all(|v| v[0] == v[1]) {
            self.times.truncate(1);
            self.values.truncate(1);
        }
        self
    }

    /// The value at `time`: the first key's before it, the last's after it.
    /// `None` without keys.
    pub fn at(&self, time: f32) -> Option<T> {
        let after = self.times.partition_point(|&t| t <= time);
        let Some(before) = after.checked_sub(1) else { return self.values.first().copied() };
        let (from, to) = (*self.values.get(before)?, self.values.get(after));
        let Some(&to) = to else { return Some(from) };
        let (start, end) = (self.times[before], self.times[after]);
        Some(from.between(to, (time - start) / (end - start)))
    }
}

/// Which of a skeleton's joints each of a clip's is
/// ([`PoseClip::bind`]): looked up by name once, not every step.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClipBinding(Vec<Option<u16>>);

impl PoseClip {
    /// How long a clip may be, in seconds (a wrong file shouldn't make a huge one).
    pub const LENGTHS: RangeInclusive<f32> = 0.0..=36_000.0;

    /// Why it isn't a clip, if it isn't.
    pub fn check(&self) -> Result<(), String> {
        if !Self::LENGTHS.contains(&self.length) {
            return Err(format!("{} seconds long", self.length));
        }
        Ok(())
    }

    /// Which of `skeleton`'s joints each of its own is, by name.
    pub fn bind(&self, skeleton: &Skeleton) -> ClipBinding {
        let of = |keys: &JointKeys| skeleton.names.iter().position(|name| *name == keys.joint).and_then(|i| u16::try_from(i).ok());
        ClipBinding(self.joints.iter().map(of).collect())
    }

    /// `skeleton`'s pose `time` seconds in, into `pose` (a local transform
    /// per joint); `binding` from [`bind`](Self::bind) for that skeleton.
    pub fn pose(&self, time: f32, skeleton: &Skeleton, binding: &ClipBinding, pose: &mut Vec<Transform>) {
        pose.clear();
        pose.extend_from_slice(&skeleton.rest_pose);
        for (keys, joint) in self.joints.iter().zip(&binding.0) {
            let Some(joint) = joint.and_then(|j| pose.get_mut(usize::from(j))) else { continue };
            if let Some(translation) = keys.translation.at(time) {
                joint.translation = translation;
            }
            if let Some(rotation) = keys.rotation.at(time) {
                joint.rotation = rotation;
            }
            if let Some(scale) = keys.scale.at(time) {
                joint.scale = scale;
            }
        }
    }

    /// Where in the clip something played for `time` seconds is: round and
    /// round if `looping`, else it stays at its end.
    pub fn wrap(&self, time: f64, looping: bool) -> f32 {
        let length = f64::from(self.length);
        if length <= 0.0 || !time.is_finite() {
            return 0.0;
        }
        (if looping { time.rem_euclid(length) } else { time.clamp(0.0, length) }) as f32
    }

    /// `self`, made in code, as the clip at `path`; announced through
    /// `port`. If `path` is live, that clip is returned.
    pub fn insert(self, registry: &Registry, port: &ContentPort<PoseClip>, path: &str) -> Result<Resource<PoseClip>, String> {
        self.check()?;
        Ok(registry.get(path).unwrap_or_else(|| registry.insert(port, path, self, ())))
    }
}

impl Asset for PoseClip {
    type Data = ();
    const KIND: &'static str = "clip";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::clip::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::clip::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::clip::release");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn between_keys_it_goes_evenly_and_outside_them_it_stays() {
        let keys = Keys::new(vec![1.0, 2.0, 2.0, 3.0], vec![0.0, 1.0, 5.0, 6.0].into_iter().map(Vec3::splat).collect()).unwrap();
        let at = |t| keys.at(t).unwrap().x;
        assert_eq!([at(0.0), at(1.0), at(1.5), at(2.5), at(9.0)], [0.0, 0.0, 0.5, 5.5, 6.0]);
        assert_eq!(at(2.0), 5.0, "a jump");
        assert_eq!(Keys::<Vec3>::default().at(1.0), None);
        assert!(Keys::new(vec![1.0, 0.0], vec![Vec3::ZERO; 2]).is_err());
        assert!(Keys::new(vec![1.0], vec![Vec3::ZERO; 2]).is_err());
        assert_eq!(Keys::new(vec![0.0, 1.0], vec![Vec3::ONE; 2]).unwrap().simplified().times(), [0.0]);
    }

    #[test]
    fn a_clip_moves_joints_by_name_and_the_rest_stay() {
        let skeleton = Skeleton { names: vec!["hips".into(), "spine".into(), "head".into()], ..Skeleton::chain(3, 2.0) };
        let turned = Quat::from_rotation_x(1.0);
        let head = JointKeys { joint: "head".into(), rotation: Keys::new(vec![0.0, 1.0], vec![Quat::IDENTITY, turned]).unwrap(), ..Default::default() };
        let tail = JointKeys { joint: "tail".into(), ..head.clone() };
        let clip = PoseClip { length: 1.0, joints: vec![tail, head] };
        let mut pose = Vec::new();
        clip.pose(0.5, &skeleton, &clip.bind(&skeleton), &mut pose);
        assert_eq!(pose[..2], skeleton.rest_pose[..2]);
        assert!(pose[2].rotation.abs_diff_eq(Quat::from_rotation_x(0.5), 1e-5));
        assert_eq!(pose[2].translation, skeleton.rest_pose[2].translation);
    }

    #[test]
    fn a_looping_clip_starts_over_and_another_ends() {
        let clip = PoseClip { length: 2.0, joints: Vec::new() };
        assert_eq!([clip.wrap(5.0, true), clip.wrap(-0.5, true), clip.wrap(5.0, false), clip.wrap(-1.0, false)], [1.0, 1.5, 2.0, 0.0]);
        assert_eq!(PoseClip::default().wrap(5.0, true), 0.0);
    }
}
