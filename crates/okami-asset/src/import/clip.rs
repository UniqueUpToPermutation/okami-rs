//! Clips ([`PoseClip`]): a glTF file's animations. They have no source
//! files of their own: [`gltf`](super::gltf) makes them, into
//! `@clips/<key>.clip`, and this loads them.
//!
//! The compiled file, all numbers little-endian: `okamclip`, the length
//! (`f32`), how many joints (`u32`); then each joint: its name (`u32` bytes,
//! then UTF-8), its translation's, rotation's and scale's keys, each how many
//! (`u32`), the times, the values (3 or 4 `f32` each).

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext};
use crate::{JointKeys, Keys, PoseClip, pose_clip::Between};

/// The shared folder of clips.
pub const CLIPS: &str = "@clips";

/// Clips: see the [module docs](self).
pub struct ClipImporter;

/// Nothing to set: the glTF file says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClipParams {}

const MAGIC: &[u8; 8] = b"okamclip";

/// `clip` as a `.clip` file.
pub fn write_clip(clip: &PoseClip) -> Vec<u8> {
    fn keys<T: Between, const N: usize>(out: &mut Vec<u8>, keys: &Keys<T>, parts: impl Fn(T) -> [f32; N]) {
        out.extend((keys.times().len() as u32).to_le_bytes());
        let values = keys.values().iter().flat_map(|&v| parts(v));
        out.extend(keys.times().iter().copied().chain(values).flat_map(f32::to_le_bytes));
    }
    let mut out = MAGIC.to_vec();
    out.extend(clip.length.to_le_bytes());
    out.extend((clip.joints.len() as u32).to_le_bytes());
    for joint in &clip.joints {
        out.extend((joint.joint.len() as u32).to_le_bytes());
        out.extend(joint.joint.as_bytes());
        keys(&mut out, &joint.translation, |v| v.to_array());
        keys(&mut out, &joint.rotation, |q| q.to_array());
        keys(&mut out, &joint.scale, |v| v.to_array());
    }
    out
}

/// What's left to read of a file.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, count: usize) -> Result<&'a [u8], String> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or("it ends too early")?;
        self.0 = rest;
        Ok(taken)
    }

    fn count(&mut self) -> Result<usize, String> {
        let bytes = self.bytes(4)?;
        Ok(u32::from_le_bytes(bytes.try_into().map_err(|_| "a number")?) as usize)
    }

    fn floats<const N: usize>(&mut self, count: usize) -> Result<Vec<[f32; N]>, String> {
        let bytes = self.bytes(count.checked_mul(4 * N).ok_or("too many keys")?)?;
        let floats: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        if !floats.iter().all(|f| f.is_finite()) {
            return Err("a key that isn't a number".into());
        }
        Ok(floats.as_chunks::<N>().0.to_vec())
    }

    fn keys<T: Between, const N: usize>(&mut self, value: impl Fn([f32; N]) -> T) -> Result<Keys<T>, String> {
        let count = self.count()?;
        let times = self.floats::<1>(count)?.into_iter().map(|[t]| t).collect();
        Keys::new(times, self.floats::<N>(count)?.into_iter().map(value).collect())
    }
}

/// A `.clip` file's clip.
pub fn read_clip(bytes: &[u8]) -> Result<PoseClip, ContentError> {
    let read = || {
        let mut file = Reader(bytes.strip_prefix(MAGIC).ok_or("its first bytes")?);
        let [[length]] = file.floats::<1>(1)?[..] else { return Err("its length".into()) };
        let mut clip = PoseClip { length, joints: Vec::new() };
        for _ in 0..file.count()? {
            let length = file.count()?;
            let joint = std::str::from_utf8(file.bytes(length)?).map_err(|_| "a name")?.to_owned();
            clip.joints.push(JointKeys {
                joint,
                translation: file.keys(Vec3::from_array)?,
                rotation: file.keys(Quat::from_array)?,
                scale: file.keys(Vec3::from_array)?,
            });
        }
        clip.check()?;
        Ok(clip)
    };
    read().map_err(|why: String| ContentError::Invalid(format!("not a compiled clip: {why}")))
}

impl Importer for ClipImporter {
    type Params = ClipParams;
    type Asset = PoseClip;

    const KIND: &'static str = "clip";
    const CONFIG: &'static str = "clips.toml";
    /// None: clips are glTF files' animations.
    const EXTENSIONS: &'static [&'static str] = &[];
    const OUTPUT: &'static str = "clip";
    const VERSION: u32 = 1;

    fn compile(_source: &[u8], _params: &ClipParams) -> Result<Vec<u8>, ContentError> {
        Err(ContentError::Invalid("a clip is a glTF file's animation (`person.glb#anim.Walk`)".into()))
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(PoseClip, ()), ContentError> {
        Ok((read_clip(compiled)?, ()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_read_as_written_and_a_broken_one_refused() {
        let joint = JointKeys {
            joint: "højre hånd".into(),
            translation: Keys::new(vec![0.0, 0.5], vec![Vec3::X, Vec3::Y]).unwrap(),
            rotation: Keys::new(vec![0.25], vec![Quat::from_rotation_z(0.4)]).unwrap(),
            scale: Keys::default(),
        };
        let clip = PoseClip { length: 0.5, joints: vec![joint, JointKeys::default()] };
        let bytes = write_clip(&clip);
        assert_eq!(read_clip(&bytes).unwrap(), clip);
        for end in 0..bytes.len() {
            assert!(read_clip(&bytes[..end]).is_err(), "{end}");
        }
    }
}
