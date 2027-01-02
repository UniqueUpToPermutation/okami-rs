//! Animations (docs/design/timeline.md): a scene file's `[[animation]]`s
//! (each a length, looping or not, playing from the start or waiting for
//! the game), their `[[track]]`s (each animating one field of one entity's
//! component, or its whole `Transform`, through keyframes), the
//! `[timeline]`'s frame rate, and how a track's value at a time is found:
//! numbers each on a curve, rotations as quaternions (slerp; smooth ones a
//! Bézier curve on the sphere of rotations).
//!
//! ```toml
//! [timeline]
//! fps = 24
//!
//! [[animation]]
//! name = "spin"
//! length = 4.0
//! loop = true
//!
//! [[track]]
//! animation = "spin"
//! entity = "cube 0"
//! field = "Transform"                # one track for the Transform: the parts it animates
//! keys = [
//!   { time = 0.0, rotation_degrees = [0, 0, 0], interpolation = "linear" },
//!   { time = 2.0, rotation_degrees = [0, 180, 0], interpolation = "linear" },
//!   { time = 4.0, rotation_degrees = [0, 360, 0] },
//! ]
//!
//! [[track]]
//! animation = "spin"
//! entity = "lamp"
//! field = "Light.intensity"           # a field: a value a key
//! keys = [{ time = 0, value = 1.0 }, { time = 2, value = 3.0 }]
//! ```
//!
//! An animation has sounds too, each started when it gets to it:
//!
//! ```toml
//! [[sound]]
//! animation = "spin"
//! time = 1.5
//! clip = "sounds/whoosh.ogg"
//! bus = "effects"
//! volume_keys = [{ time = 0, value = -60 }, { time = 1, value = -6 }]   # fades in (or volume_db = -6)
//! pan = -0.5                          # a little to the left
//! ```
//!
//! Plain serde types and arithmetic (and glam's, for rotations), so the
//! runtime (okami-ecs, okami-sim), the editor helper and the WebAssembly
//! timeline share them. Sampling never allocates: a [`Value`] is up to four
//! numbers, inline.

use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

mod clip;
pub mod edit;
pub mod machine;
mod sound;
pub mod tree;
pub mod tree_edit;
pub use clip::{ClipCue, lay_over};
pub use sound::{BUS, FASTEST, SLOWEST, SoundCue, SoundCurves, SoundPart, pan_gains};
pub use machine::{Layer, Machine, MachinePlayer, Machines, Running, blend_rotations, blend_values};

/// The animation a track without `animation` belongs to.
pub const MAIN: &str = "main";

/// The frame rate keys snap to while editing, when the file has none.
pub const DEFAULT_FPS: f32 = 24.0;

/// An animation: a named set of tracks played together, from its start to
/// its length, then again (looping) or holding. The game plays, stops and
/// seeks animations by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Animation {
    pub name: String,
    /// Seconds (default: its tracks' last key, or its last sound's start if that's later).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f32>,
    /// Start again after its length; otherwise every track holds its last
    /// key's value.
    #[serde(default, rename = "loop", skip_serializing_if = "is_false")]
    pub looping: bool,
    /// Plays from when the scene starts; `false`: waits for the game.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub autoplay: bool,
}

impl Animation {
    /// An animation of that name with the defaults (what a track naming one
    /// the file doesn't declare plays as).
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), length: None, looping: false, autoplay: true }
    }
}

/// One animated thing of one entity, by name, in an animation: a field
/// (`field = "Component.field"`, keys with a `value`), or its whole
/// `Transform` (`field = "Transform"`, keys with the parts it animates:
/// `translation`, `rotation_degrees`, `scale`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    /// The animation it's part of (default [`MAIN`]).
    #[serde(default = "main_name", skip_serializing_if = "is_main")]
    pub animation: String,
    /// The entity's name in the scene file.
    pub entity: String,
    /// `Component.field` (`Light.intensity`), or [`TRANSFORM`].
    pub field: String,
    /// In time order.
    pub keys: Vec<Key>,
}

/// The component a track animates whole, a part or more of it a key.
pub const TRANSFORM: &str = "Transform";

fn main_name() -> String {
    MAIN.to_owned()
}
fn is_main(name: &String) -> bool {
    name == MAIN
}
fn yes() -> bool {
    true
}
fn is_true(b: &bool) -> bool {
    *b
}
fn is_false(b: &bool) -> bool {
    !*b
}

/// A keyframe: the field's value at a time, or a `Transform`'s parts.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    /// Seconds from the animation's start.
    pub time: f32,
    /// A field's value (a field's track).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// A `Transform` track's parts: those it animates, in every key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<[f32; 3]>,
    /// Euler angles, X then Y then Z, as a `Transform` writes them; played
    /// as quaternions (slerp), so neighbouring keys turn at most 180° about
    /// an axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_degrees: Option<[f32; 3]>,
    /// A number, or one a axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<Value>,
    /// How the value goes from this key to the next.
    #[serde(default, skip_serializing_if = "Interpolation::is_default")]
    pub interpolation: Interpolation,
}

/// What a key holds: a field's value, or one of a `Transform`'s parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Value,
    Translation,
    #[serde(rename = "rotation_degrees")]
    Rotation,
    Scale,
}

impl Part {
    pub const ALL: [Part; 4] = [Part::Value, Part::Translation, Part::Rotation, Part::Scale];
    /// A `Transform`'s.
    pub const POSE: [Part; 3] = [Part::Translation, Part::Rotation, Part::Scale];

    /// As the file writes it.
    pub fn word(self) -> &'static str {
        match self {
            Part::Value => "value",
            Part::Translation => "translation",
            Part::Rotation => "rotation_degrees",
            Part::Scale => "scale",
        }
    }
}

impl Key {
    /// A field's key.
    pub fn new(time: f32, value: Value, interpolation: Interpolation) -> Self {
        Self { time, value: Some(value), interpolation, ..Self::default() }
    }

    /// Part `part`, as numbers (rotation: its degrees).
    pub fn part(&self, part: Part) -> Option<Value> {
        match part {
            Part::Value => self.value,
            Part::Translation => self.translation.and_then(|v| Value::vector(&v)),
            Part::Rotation => self.rotation_degrees.and_then(|v| Value::vector(&v)),
            Part::Scale => self.scale,
        }
    }

    /// Set (or with `None` take away) part `part`. A translation or
    /// rotation of other than 3 numbers is refused (false).
    pub fn set_part(&mut self, part: Part, value: Option<Value>) -> bool {
        let three = |v: Option<Value>| match v {
            None => Some(None),
            Some(v) => <[f32; 3]>::try_from(v.as_slice()).ok().map(Some),
        };
        match part {
            Part::Value => self.value = value,
            Part::Scale => self.scale = value,
            Part::Translation => match three(value) {
                Some(v) => self.translation = v,
                None => return false,
            },
            Part::Rotation => match three(value) {
                Some(v) => self.rotation_degrees = v,
                None => return false,
            },
        }
        true
    }

    /// The parts it has, in [`Part::ALL`]'s order.
    pub fn parts(&self) -> impl Iterator<Item = Part> + '_ {
        Part::ALL.into_iter().filter(|&p| self.part(p).is_some())
    }

    /// What it holds, as a sample: the track's value at its time.
    pub fn sample(&self) -> Sample {
        match self.value {
            Some(value) => Sample::Value(value),
            None => Sample::Pose(Pose {
                translation: self.translation.map(Vec3::from),
                rotation: self.rotation_degrees.map(quat),
                scale: self.scale,
            }),
        }
    }
}

/// How a track's value goes from a key to the next (Blender's names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    /// Smoothly, with automatic clamped handles (Blender's *Auto Clamped*):
    /// flat at a local extreme and at the first and last key, never
    /// overshooting. A rotation: the same on the sphere of rotations.
    #[default]
    Bezier,
    /// In a straight line; a rotation at a steady speed the short way
    /// (slerp).
    Linear,
    /// The key's value until the next key.
    Constant,
}

impl Interpolation {
    pub const ALL: [Interpolation; 3] = [Interpolation::Bezier, Interpolation::Linear, Interpolation::Constant];

    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// As the file writes it.
    pub fn word(self) -> &'static str {
        match self {
            Interpolation::Bezier => "bezier",
            Interpolation::Linear => "linear",
            Interpolation::Constant => "constant",
        }
    }
}

/// A field's value: a number, a vector of 2–4, or true or false (a file
/// writes `1.5`, `[1, 2, 3]` or `true`). There's nothing between true and
/// false: a track of them holds each key's until the next, whatever the
/// key's interpolation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Value {
    len: u8,
    values: [f32; 4],
    /// True or false: its number 1 or 0.
    switch: bool,
}

impl Value {
    pub fn number(x: f32) -> Self {
        Self { len: 1, values: [x, 0.0, 0.0, 0.0], switch: false }
    }

    pub fn bool(on: bool) -> Self {
        Self { switch: true, ..Self::number(if on { 1.0 } else { 0.0 }) }
    }

    /// `None`: numbers.
    pub fn as_bool(&self) -> Option<bool> {
        self.switch.then_some(self.values[0] > 0.5)
    }

    /// Whether `other` can be on one track with it: both true or false, or
    /// as many numbers.
    pub fn same_shape(&self, other: &Value) -> bool {
        (self.len, self.switch) == (other.len, other.switch)
    }

    /// A vector of 2–4 numbers (`None`: another length).
    pub fn vector(values: &[f32]) -> Option<Self> {
        if !(2..=4).contains(&values.len()) {
            return None;
        }
        let mut out = [0.0; 4];
        out[..values.len()].copy_from_slice(values);
        Some(Self { len: values.len() as u8, values: out, switch: false })
    }

    /// One number or 2–4 (`None`: none, or more).
    pub fn from_slice(values: &[f32]) -> Option<Self> {
        match values {
            [x] => Some(Self::number(*x)),
            _ => Self::vector(values),
        }
    }

    /// Its numbers (one for a number; 1 or 0 for true or false).
    pub fn as_slice(&self) -> &[f32] {
        &self.values[..self.len as usize]
    }

    /// 1 for a number, else the vector's length.
    pub fn len(&self) -> usize {
        self.len as usize
    }

    /// Never: a value has at least one number.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// A number (not a vector of one, nor true or false).
    pub fn is_number(&self) -> bool {
        self.len == 1 && !self.switch
    }

    /// Each number through `f`, with the other's same one.
    fn zip(self, other: Value, f: impl Fn(f32, f32) -> f32) -> Value {
        let mut out = self;
        for i in 0..self.len as usize {
            out.values[i] = f(self.values[i], other.values[i]);
        }
        out
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if let Some(on) = self.as_bool() {
            return on.serialize(s);
        }
        if self.is_number() { self.values[0].serialize(s) } else { self.as_slice().serialize(s) }
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum File {
            Bool(bool),
            Number(f32),
            Vector(Vec<f32>),
        }
        match File::deserialize(d) {
            Ok(File::Bool(on)) => Ok(Value::bool(on)),
            Ok(File::Number(x)) => Ok(Value::number(x)),
            Ok(File::Vector(v)) => Value::vector(&v)
                .ok_or_else(|| serde::de::Error::custom(format!("a vector has 2 to 4 numbers, not {}", v.len()))),
            Err(_) => Err(serde::de::Error::custom("a key's value is a number, a list of 2 to 4 numbers, or true or false")),
        }
    }
}

/// A track's value at a time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sample {
    /// A field's.
    Value(Value),
    /// A `Transform`'s parts (those its track animates).
    Pose(Pose),
}

impl Sample {
    /// A field's value (`None`: a `Transform`'s parts).
    pub fn value(&self) -> Option<Value> {
        match self {
            Sample::Value(v) => Some(*v),
            Sample::Pose(_) => None,
        }
    }

    /// A `Transform`'s parts (`None`: a field's value).
    pub fn pose(&self) -> Option<Pose> {
        match self {
            Sample::Pose(p) => Some(*p),
            Sample::Value(_) => None,
        }
    }
}

/// The parts of a `Transform` a track animates, at a time.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pose {
    pub translation: Option<Vec3>,
    pub rotation: Option<Quat>,
    /// A number, or one an axis.
    pub scale: Option<Value>,
}

/// Euler degrees (X, then Y, then Z: as a `Transform` reads
/// `rotation_degrees`) as a quaternion.
pub fn quat(degrees: [f32; 3]) -> Quat {
    let [x, y, z] = degrees.map(f32::to_radians);
    Quat::from_euler(EulerRot::XYZ, x, y, z)
}

/// A quaternion as Euler degrees (X, then Y, then Z).
pub fn degrees(rotation: Quat) -> [f32; 3] {
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    [x, y, z].map(f32::to_degrees)
}

/// `rotation` as Euler degrees, written [`near_degrees`] `reference`.
pub fn degrees_near(rotation: Quat, reference: [f32; 3]) -> [f32; 3] {
    near_degrees(degrees(rotation), reference)
}

/// Euler degrees (X, then Y, then Z) written as near `reference` as they
/// can be: of the two ways to write the rotation, the nearer, each angle a
/// whole number of turns from the reference's. So a key added between keys
/// turns from them the way they turn (at most 180° an axis).
pub fn near_degrees([x, y, z]: [f32; 3], reference: [f32; 3]) -> [f32; 3] {
    let near = |a: f32, r: f32| a + ((r - a) / 360.0).round() * 360.0;
    let fit = |d: [f32; 3]| [near(d[0], reference[0]), near(d[1], reference[1]), near(d[2], reference[2])];
    let (one, other) = (fit([x, y, z]), fit([x + 180.0, 180.0 - y, z + 180.0]));
    let off = |d: [f32; 3]| (0..3).map(|i| (d[i] - reference[i]).abs()).sum::<f32>();
    if off(other) < off(one) { other } else { one }
}

/// `q` or `-q` (the same rotation), whichever is nearer `to`: so going
/// from `to` to it is the short way. Half a turn (as near as
/// [`Track::check`] takes for one) is as short either way: `q` as it is,
/// so it goes the way its degrees are written, not by how they round.
fn align(q: Quat, to: Quat) -> Quat {
    if q.dot(to) < -1e-5 { -q } else { q }
}

/// From `a` to `b` at a steady speed, the way [`align`] says (glam's own
/// `slerp` turns half a turn by its rounding).
fn slerp(a: Quat, b: Quat, s: f32) -> Quat {
    a.slerp_long(align(b, a), s)
}

/// A unit quaternion's logarithm: half its angle times its axis.
fn log(q: Quat) -> Vec3 {
    let v = Vec3::new(q.x, q.y, q.z);
    let s = v.length();
    if s < 1e-7 { v } else { v * (s.atan2(q.w) / s) }
}

/// [`log`]'s inverse.
fn exp(v: Vec3) -> Quat {
    let a = v.length();
    if a < 1e-7 {
        Quat::from_xyzw(v.x, v.y, v.z, 1.0).normalize()
    } else {
        let s = a.sin() / a;
        Quat::from_xyzw(v.x * s, v.y * s, v.z * s, a.cos())
    }
}

/// A track from one key to the next ([`Track::pieces`]): `d` seconds after
/// `start`, its value is `terms[0] + terms[1]·d + terms[2]·d² + terms[3]·d³`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    pub start: f32,
    /// Of a value of fewer than 4 numbers, the rest are 0.
    pub terms: [[f32; 4]; 4],
}

impl Track {
    /// `entity.Component.field` (`entity.Transform`), naming it in messages.
    pub fn label(&self) -> String {
        format!("{}.{}", self.entity, self.field)
    }

    /// Whether it animates a whole `Transform` (its keys' parts).
    pub fn is_pose(&self) -> bool {
        self.field == TRANSFORM
    }

    /// The component and the field it animates (`None` for a `Transform`
    /// track: the parts its keys have). `None` altogether: `field` is
    /// neither.
    pub fn target(&self) -> Option<(&str, Option<&str>)> {
        if self.is_pose() {
            return Some((TRANSFORM, None));
        }
        let (component, field) = self.field.split_once('.')?;
        (!component.is_empty() && !field.is_empty()).then_some((component, Some(field)))
    }

    /// The parts its keys hold, any of them (in [`Part::ALL`]'s order).
    pub fn parts(&self) -> impl Iterator<Item = Part> + '_ {
        Part::ALL.into_iter().filter(|&p| self.keys.iter().any(|k| k.part(p).is_some()))
    }

    /// Whether it's usable: a `Component.field` with a `value` in each key,
    /// or a `Transform` with one or more of its parts in each (each part on
    /// its own: played over the keys that have it); keys in time order
    /// (none negative, no two at one time), each part of one shape, finite,
    /// rotations turning at most 180° about an axis from one rotation key to
    /// the next. The message says what's wrong.
    pub fn check(&self) -> Result<(), String> {
        if self.field.strip_prefix(TRANSFORM).is_some_and(|rest| rest.starts_with('.')) {
            return Err(format!(
                "a Transform is animated by one track: `field = \"Transform\"`, its keys' `translation`, `rotation_degrees` and `scale` (not `{}`)",
                self.field
            ));
        }
        if self.target().is_none() {
            return Err(format!("`field` is `Component.field` or `Transform`, not `{}`", self.field));
        }
        if self.keys.is_empty() {
            return Err("it has no keys".into());
        }
        let mut last: Option<&Key> = None;
        for key in &self.keys {
            if !key.time.is_finite() || key.time < 0.0 {
                return Err(format!("a key's time is {}: times are seconds, from 0", key.time));
            }
            if last.is_some_and(|l| key.time <= l.time) {
                return Err(format!("the key at {}s: keys are in time order, no two at one time", key.time));
            }
            let here: Vec<Part> = key.parts().collect();
            if self.is_pose() {
                if here.is_empty() || here.contains(&Part::Value) {
                    return Err(format!(
                        "the key at {}s: a Transform's keys have `translation`, `rotation_degrees` or `scale` (no `value`)",
                        key.time
                    ));
                }
            } else if here != [Part::Value] {
                return Err(format!("the key at {}s: a field's keys have a `value` (and no Transform parts)", key.time));
            }
            last = Some(key);
        }
        for part in self.parts() {
            let mut first: Option<(f32, Value)> = None;
            let mut turned: Option<(f32, [f32; 3])> = None;
            for key in &self.keys {
                let Some(v) = key.part(part) else { continue };
                if v.as_slice().iter().any(|x| !x.is_finite()) {
                    return Err(format!("the key at {}s: its {} isn't finite numbers", key.time, part.word()));
                }
                if part == Part::Scale && (v.as_bool().is_some() || (v.len() != 1 && v.len() != 3)) {
                    return Err(format!("the key at {}s: a scale is a number or 3", key.time));
                }
                match first {
                    Some((at, f)) if f.as_bool().is_some() != v.as_bool().is_some() => {
                        return Err(format!("the keys at {at}s and {}s: one is true or false, the other numbers", key.time));
                    }
                    Some((at, f)) if f.len() != v.len() => {
                        return Err(format!(
                            "the key at {}s: its {} has {} numbers, the one at {}s {}",
                            key.time,
                            part.word(),
                            v.len(),
                            at,
                            f.len()
                        ));
                    }
                    None => first = Some((key.time, v)),
                    _ => {}
                }
                if let Some(b) = key.rotation_degrees.filter(|_| part == Part::Rotation) {
                    if let Some((at, a)) = turned
                        && let Some(axis) = (0..3).find(|&i| (b[i] - a[i]).abs() > 180.0 + 1e-3)
                    {
                        return Err(format!(
                            "from {}s to {}s it turns {}° about {}: a rotation goes the short way (slerp), so key it in steps of at most 180°",
                            at,
                            key.time,
                            trim(b[axis] - a[axis]),
                            ["X", "Y", "Z"][axis]
                        ));
                    }
                    turned = Some((key.time, b));
                }
            }
        }
        Ok(())
    }

    /// The last key's time (0 with no keys).
    pub fn end(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// The value at `t` seconds into its animation (`cycle`: the
    /// animation's length when it loops, so a [`seamless`](Self::seamless)
    /// track runs smoothly through it): before the first key, its value;
    /// after the last, the last's (a `Transform`'s parts each over the keys
    /// that have it). `None`: no keys.
    pub fn sample(&self, t: f32, cycle: Option<f32>) -> Option<Sample> {
        self.keys.first()?;
        if !self.is_pose() {
            return Some(Sample::Value(self.curve(Part::Value, t, cycle)?));
        }
        Some(Sample::Pose(Pose {
            translation: self.curve(Part::Translation, t, cycle).map(|v| Vec3::new(v.values[0], v.values[1], v.values[2])),
            rotation: self.rotation(t, cycle),
            scale: self.curve(Part::Scale, t, cycle),
        }))
    }

    /// Whether it closes on itself in an animation looping every `cycle`
    /// seconds: each part keyed at 0 and at `cycle` with the same value (the
    /// same rotation). Then the curve runs on through the end into the
    /// start: the first and last keys' slopes see the keys on the loop's
    /// other side, so a cycle (a circle, a bob, a spin) has no hitch.
    pub fn seamless(&self, cycle: Option<f32>) -> bool {
        let mut parts = self.parts().peekable();
        parts.peek().is_some() && parts.all(|part| self.seamless_part(part, cycle))
    }

    /// [`seamless`](Self::seamless), for part `part`'s keys.
    fn seamless_part(&self, part: Part, cycle: Option<f32>) -> bool {
        let (Some(first), Some(last), Some(cycle)) = (self.first_with(part), self.last_with(part), cycle) else {
            return false;
        };
        let (a, b) = (&self.keys[first], &self.keys[last]);
        let same = match (a.rotation_degrees, b.rotation_degrees) {
            (Some(x), Some(y)) if part == Part::Rotation => quat(x).dot(quat(y)).abs() > 1.0 - 1e-6,
            _ => a.part(part) == b.part(part),
        };
        self.with(part).count() >= 3 && a.time == 0.0 && (b.time - cycle).abs() < 1e-4 && same
    }

    /// The keys with part `part` (indices).
    fn with(&self, part: Part) -> impl DoubleEndedIterator<Item = usize> + '_ {
        (0..self.keys.len()).filter(move |&k| self.keys[k].part(part).is_some())
    }

    fn first_with(&self, part: Part) -> Option<usize> {
        self.with(part).next()
    }

    fn last_with(&self, part: Part) -> Option<usize> {
        self.with(part).next_back()
    }

    /// The key before `k` with part `part`, and the one after.
    fn before(&self, k: usize, part: Part) -> Option<usize> {
        (0..k).rev().find(|&i| self.keys[i].part(part).is_some())
    }

    fn after(&self, k: usize, part: Part) -> Option<usize> {
        (k + 1..self.keys.len()).find(|&i| self.keys[i].part(part).is_some())
    }

    /// Key `k`'s part `part` (zeros if it has none).
    fn at(&self, k: usize, part: Part) -> Value {
        self.keys[k].part(part).unwrap_or(Value { len: 3, values: [0.0; 4], switch: false })
    }

    /// Key `k`'s rotation.
    fn turn(&self, k: usize) -> Quat {
        quat(self.keys[k].rotation_degrees.unwrap_or_default())
    }

    /// Among the keys with part `part`, the segment `t` is in: `Ok((i, j,
    /// s))` from key `i` to key `j`, `s` from 0 to 1; `Err(k)`: before the
    /// first or after the last, key `k`. `None`: no key has it.
    fn segment(&self, part: Part, t: f32) -> Option<Result<(usize, usize, f32), usize>> {
        let first = self.first_with(part)?;
        let Some(i) = self.with(part).take_while(|&k| self.keys[k].time <= t).last() else { return Some(Err(first)) };
        let Some(j) = self.after(i, part) else { return Some(Err(i)) };
        let (a, b) = (&self.keys[i], &self.keys[j]);
        Some(Ok((i, j, ((t - a.time) / (b.time - a.time)).clamp(0.0, 1.0))))
    }

    /// Key `k`'s neighbours with part `part` (their times and indices), the
    /// loop's other side at the ends when that part is seamless; `None`: an
    /// end of one that isn't.
    fn neighbours(&self, k: usize, part: Part, cycle: Option<f32>) -> Option<((f32, usize), (f32, usize))> {
        let keys = &self.keys;
        match (self.before(k, part), self.after(k, part)) {
            (Some(p), Some(n)) => Some(((keys[p].time, p), (keys[n].time, n))),
            (before, after) if self.seamless_part(part, cycle) => {
                let (first, last) = (self.first_with(part)?, self.last_with(part)?);
                let length = keys[last].time;
                match (before, after) {
                    // The first: the one before the last, a loop earlier.
                    (None, Some(n)) => {
                        let p = self.before(last, part)?;
                        Some(((keys[p].time - length, p), (keys[n].time, n)))
                    }
                    // The last: the one after the first, a loop later.
                    (Some(p), None) => {
                        let n = self.after(first, part)?;
                        Some(((keys[p].time, p), (keys[n].time + length, n)))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Part `part` (numbers, each on its own curve) at `t`; `None`: no key
    /// has it.
    fn curve(&self, part: Part, t: f32, cycle: Option<f32>) -> Option<Value> {
        let (i, j, s) = match self.segment(part, t)? {
            Ok(at) => at,
            Err(k) => return Some(self.at(k, part)),
        };
        let (a, b) = (self.at(i, part), self.at(j, part));
        let h = self.keys[j].time - self.keys[i].time;
        Some(match self.keys[i].interpolation {
            // Nothing is between true and false.
            _ if a.switch => a,
            Interpolation::Constant => a,
            Interpolation::Linear => a.zip(b, |x, y| x + (y - x) * s),
            Interpolation::Bezier => {
                // Cubic Hermite with each key's automatic slope.
                let (ma, mb) = (self.slope(i, part, cycle), self.slope(j, part, cycle));
                let (s2, s3) = (s * s, s * s * s);
                let (h00, h10, h01, h11) = (2.0 * s3 - 3.0 * s2 + 1.0, s3 - 2.0 * s2 + s, -2.0 * s3 + 3.0 * s2, s3 - s2);
                let mut out = a;
                for c in 0..a.len() {
                    out.values[c] = h00 * a.values[c] + h10 * h * ma.values[c] + h01 * b.values[c] + h11 * h * mb.values[c];
                }
                out
            }
        })
    }

    /// Key `k`'s automatic, clamped slope (value per second) of part
    /// `part`, per number: its neighbours' slope, flat at the first and
    /// last key (unless the loop is [`seamless`](Track::seamless)) and at a
    /// local extreme, and at most 3× either side's own slope, so the curve
    /// never overshoots its keys (monotone, as Fritsch–Carlson).
    fn slope(&self, k: usize, part: Part, cycle: Option<f32>) -> Value {
        let c = self.at(k, part);
        let mut out = c.zip(c, |_, _| 0.0);
        let Some(((tp, p), (tn, n))) = self.neighbours(k, part, cycle) else { return out };
        let (p, n, tc) = (self.at(p, part), self.at(n, part), self.keys[k].time);
        for i in 0..c.len() {
            let left = (c.values[i] - p.values[i]) / (tc - tp);
            let right = (n.values[i] - c.values[i]) / (tn - tc);
            if left * right <= 0.0 {
                continue; // an extreme, or flat on a side
            }
            let m = (n.values[i] - p.values[i]) / (tn - tp);
            let limit = 3.0 * left.abs().min(right.abs());
            out.values[i] = m.clamp(-limit, limit);
        }
        out
    }

    /// A field's track in pieces, from its first key on, that anything able
    /// to add and multiply can play (a shader): the same values as
    /// [`sample`](Self::sample) of an animation that doesn't loop. Empty: no
    /// keys, or a `Transform`'s.
    pub fn pieces(&self) -> Vec<Piece> {
        let keys: Vec<usize> = self.with(Part::Value).collect();
        let piece = |n: usize| {
            let i = keys[n];
            let a = self.at(i, Part::Value);
            let mut piece = Piece { start: self.keys[i].time, terms: [a.values, [0.0; 4], [0.0; 4], [0.0; 4]] };
            let Some(&j) = keys.get(n + 1) else { return piece };
            let (b, h) = (self.at(j, Part::Value), self.keys[j].time - self.keys[i].time);
            match self.keys[i].interpolation {
                _ if a.switch => {}
                Interpolation::Constant => {}
                Interpolation::Linear => piece.terms[1] = a.zip(b, |x, y| (y - x) / h).values,
                Interpolation::Bezier => {
                    // `curve`'s cubic, by its powers.
                    let (ma, mb) = (self.slope(i, Part::Value, None), self.slope(j, Part::Value, None));
                    for c in 0..a.len() {
                        let (rise, ma, mb) = ((b.values[c] - a.values[c]) / h, ma.values[c], mb.values[c]);
                        piece.terms[1][c] = ma;
                        piece.terms[2][c] = (3.0 * rise - 2.0 * ma - mb) / h;
                        piece.terms[3][c] = (ma + mb - 2.0 * rise) / (h * h);
                    }
                }
            }
            piece
        };
        (0..keys.len()).map(piece).collect()
    }

    /// The rotation at `t`: held (constant), slerped (linear), or a cubic
    /// Bézier on the sphere (De Casteljau with slerps) whose handles are
    /// each key's angular velocity, found as [`slope`](Self::slope) finds
    /// a number's: so it eases in and out of its ends and through a turn
    /// back, as a number does. `None`: no key has one.
    fn rotation(&self, t: f32, cycle: Option<f32>) -> Option<Quat> {
        let (i, j, s) = match self.segment(Part::Rotation, t)? {
            Ok(at) => at,
            Err(k) => return Some(self.turn(k)),
        };
        let a = self.turn(i);
        let b = align(self.turn(j), a);
        Some(match self.keys[i].interpolation {
            Interpolation::Constant => a,
            Interpolation::Linear => slerp(a, b, s),
            Interpolation::Bezier => {
                let h = self.keys[j].time - self.keys[i].time;
                // The handles: a third of the way along each key's velocity.
                let c1 = a * exp(self.spin(i, cycle) * (h / 3.0));
                let c2 = b * exp(self.spin(j, cycle) * (-h / 3.0));
                let (p01, p12, p23) = (slerp(a, c1, s), slerp(c1, c2, s), slerp(c2, b, s));
                let (p012, p123) = (slerp(p01, p12, s), slerp(p12, p23, s));
                slerp(p012, p123, s).normalize()
            }
        })
    }

    /// Key `k`'s automatic angular velocity (half-angle per second, in its
    /// own frame, as [`log`] measures): its neighbours' average; none at an
    /// end of one that isn't seamless, or where it turns back; at most 3×
    /// either side's own.
    fn spin(&self, k: usize, cycle: Option<f32>) -> Vec3 {
        let Some(((tp, p), (tn, n))) = self.neighbours(k, Part::Rotation, cycle) else { return Vec3::ZERO };
        let (q, tc) = (self.turn(k), self.keys[k].time);
        let (qp, qn) = (align(self.turn(p), q), align(self.turn(n), q));
        // Both in `q`'s frame: a rotation looks the same from either end.
        let (left, right) = (log(qp.inverse() * q), log(q.inverse() * qn));
        if left.dot(right) <= 0.0 {
            return Vec3::ZERO;
        }
        let m = (left + right) / (tn - tp);
        let limit = 3.0 * (left.length() / (tc - tp)).min(right.length() / (tn - tc));
        if m.length() > limit { m * (limit / m.length()) } else { m }
    }
}

/// `90`, `-180.5`.
fn trim(x: f32) -> String {
    let s = format!("{:.3}", x);
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The `[timeline]` table: how the scene is edited.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineSettings {
    /// Frames a second: what keys snap to in the Timeline (times stay
    /// seconds).
    #[serde(default = "default_fps")]
    pub fps: f32,
}

fn default_fps() -> f32 {
    DEFAULT_FPS
}

impl Default for TimelineSettings {
    fn default() -> Self {
        Self { fps: DEFAULT_FPS }
    }
}

/// A scene file's animations: its `[timeline]`, `[[animation]]`,
/// `[[track]]`, `[[sound]]` and `[[clip]]` tables (none: empty).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tracks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<TimelineSettings>,
    #[serde(default, rename = "animation", skip_serializing_if = "Vec::is_empty")]
    pub animations: Vec<Animation>,
    #[serde(default, rename = "track")]
    pub tracks: Vec<Track>,
    #[serde(default, rename = "sound", skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<SoundCue>,
    /// Clips laid on characters: the file's `[[clip]]`s.
    #[serde(default, rename = "clip", skip_serializing_if = "Vec::is_empty")]
    pub poses: Vec<ClipCue>,
}

/// An animation as it plays: its settings, its tracks (indices into
/// [`Tracks::tracks`]), its sounds (into [`Tracks::sounds`]),
/// its characters' clips (into [`Tracks::poses`]) and its length.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub animation: Animation,
    pub tracks: Vec<usize>,
    pub sounds: Vec<usize>,
    pub poses: Vec<usize>,
    /// `length`, else its tracks' last key, its last sound's start or its last
    /// clip's end, whichever is later (0 with none).
    pub length: f32,
}

impl Clip {
    /// `animation`, with no tracks nor sounds yet, and no length.
    pub fn new(animation: Animation) -> Self {
        Self { animation, tracks: Vec::new(), sounds: Vec::new(), poses: Vec::new(), length: 0.0 }
    }

    /// Whether it gets to `time` in it while playing from `from` to `to`
    /// (seconds since it started): at `from` it does, at `to` not yet, so
    /// steps that follow each other get to it once. One that loops gets to it
    /// in every pass (told once, however many passes that is); going
    /// backwards, or past its length, never.
    pub fn gets_to(&self, time: f32, from: f32, to: f32) -> bool {
        if time > self.length {
            return false;
        }
        // How often it has been there before `at`: in f64, as it may have looped for hours.
        let (time, cycle) = (f64::from(time), self.cycle().map(f64::from));
        let passed = |at: f32| match cycle {
            Some(cycle) => ((f64::from(at) - time) / cycle).ceil().max(0.0),
            None => f64::from(u8::from(f64::from(at) > time)),
        };
        passed(to) > passed(from)
    }

    /// Where in it `time` (seconds since it started playing) is: wrapped
    /// when looping, else as is (before 0: 0).
    pub fn local_time(&self, time: f32) -> f32 {
        if self.animation.looping && self.length > 0.0 { time.rem_euclid(self.length) } else { time.max(0.0) }
    }

    /// The loop's length when it loops (for [`Track::sample`]).
    pub fn cycle(&self) -> Option<f32> {
        (self.animation.looping && self.length > 0.0).then_some(self.length)
    }

    /// Track `track`'s value `time` seconds after the animation started.
    pub fn value_at(&self, track: &Track, time: f32) -> Option<Sample> {
        track.sample(self.local_time(time), self.cycle())
    }
}

impl Tracks {
    /// The frame rate keys snap to.
    pub fn fps(&self) -> f32 {
        self.timeline.map_or(DEFAULT_FPS, |t| t.fps)
    }

    /// Every animation: those declared, in file order, then those only
    /// tracks, sounds or clips name (with the defaults), each with its own.
    pub fn clips(&self) -> Vec<Clip> {
        let mut clips: Vec<Clip> = self.animations.iter().map(|a| Clip::new(a.clone())).collect();
        for (i, track) in self.tracks.iter().enumerate() {
            clip_named(&mut clips, &track.animation).tracks.push(i);
        }
        for (i, sound) in self.sounds.iter().enumerate() {
            clip_named(&mut clips, &sound.animation).sounds.push(i);
        }
        for (i, pose) in self.poses.iter().enumerate() {
            clip_named(&mut clips, &pose.animation).poses.push(i);
        }
        for clip in &mut clips {
            let keyed = clip.tracks.iter().map(|&i| self.tracks[i].end());
            let end = keyed.chain(clip.sounds.iter().map(|&i| self.sounds[i].time)).chain(clip.poses.iter().map(|&i| self.poses[i].end())).fold(0.0, f32::max);
            clip.length = clip.animation.length.unwrap_or(end);
        }
        clips
    }

    /// Whether the animations are usable: names unique and not empty,
    /// lengths positive, a frame rate positive (each track is checked by
    /// [`Track::check`], each sound by [`SoundCue::check`], each clip by [`ClipCue::check`]).
    pub fn check(&self) -> Result<(), String> {
        for (i, a) in self.animations.iter().enumerate() {
            if a.name.trim().is_empty() {
                return Err("an [[animation]] has no name".into());
            }
            if self.animations[..i].iter().any(|b| b.name == a.name) {
                return Err(format!("two animations are named `{}`", a.name));
            }
            if let Some(length) = a.length
                && !(length.is_finite() && length > 0.0)
            {
                return Err(format!("animation `{}`: `length` is {length}: a positive number of seconds", a.name));
            }
        }
        let fps = self.fps();
        if !(fps.is_finite() && fps > 0.0) {
            return Err(format!("[timeline] `fps` is {fps}: a positive number of frames a second"));
        }
        Ok(())
    }
}

/// The one of `clips` called `name`: a new one with the defaults, if there's none.
pub fn clip_named<'a>(clips: &'a mut Vec<Clip>, name: &str) -> &'a mut Clip {
    let at = clips.iter().position(|c| c.animation.name == name).unwrap_or_else(|| {
        clips.push(Clip::new(Animation::new(name)));
        clips.len() - 1
    });
    &mut clips[at]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(keys: &[(f32, &[f32], Interpolation)]) -> Track {
        Track {
            animation: MAIN.into(),
            entity: "e".into(),
            field: "Mover.position".into(),
            keys: keys
                .iter()
                .map(|&(time, v, interpolation)| Key::new(time, Value::from_slice(v).unwrap(), interpolation))
                .collect(),
        }
    }

    /// One animation of `tracks`, looping or not.
    fn clip(tracks: Vec<Track>, looping: bool, length: Option<f32>) -> (Tracks, Clip) {
        let animation = Animation { name: MAIN.into(), length, looping, autoplay: true };
        let tracks = Tracks { timeline: None, animations: vec![animation], tracks, ..Tracks::default() };
        let clip = tracks.clips().remove(0);
        (tracks, clip)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn reads_the_file() {
        let text = r#"
[timeline]
fps = 30

[[animation]]
name = "spin"
loop = true

[[animation]]
name = "flash"
autoplay = false
length = 2

[[track]]
animation = "spin"
entity = "cube"
field = "Transform"
keys = [
  { time = 0.0, rotation_degrees = [0, 0, 0], scale = 1 },
  { time = 2.0, rotation_degrees = [0, 180, 0], scale = 2, interpolation = "linear" },
  { time = 4, rotation_degrees = [0, 360, 0], scale = 1 },
]

[[track]]
animation = "flash"
entity = "lamp"
field = "Light.intensity"
keys = [{ time = 0.5, value = 2 }]

[[track]]
entity = "lamp"
field = "Light.range"
keys = [{ time = 1, value = 3 }]
"#;
        let file: Tracks = toml::from_str(text).unwrap();
        assert!(file.check().is_ok());
        assert_eq!(file.fps(), 30.0);
        let [spin, flash, range] = &file.tracks[..] else { panic!() };
        assert!(spin.check().is_ok());
        assert_eq!(spin.keys[1].interpolation, Interpolation::Linear);
        assert_eq!(spin.keys[2].rotation_degrees, Some([0.0, 360.0, 0.0]));
        assert_eq!(spin.target(), Some(("Transform", None)));
        assert_eq!(spin.parts().collect::<Vec<_>>(), [Part::Rotation, Part::Scale]);
        assert_eq!(spin.label(), "cube.Transform");
        assert!(flash.keys[0].value.unwrap().is_number());
        assert_eq!(flash.target(), Some(("Light", Some("intensity"))));
        assert_eq!(range.animation, MAIN, "no animation: the main one");
        // The declared ones, then those only tracks name; lengths.
        let clips = file.clips();
        let names: Vec<&str> = clips.iter().map(|c| c.animation.name.as_str()).collect();
        assert_eq!(names, ["spin", "flash", "main"]);
        assert_eq!(clips.iter().map(|c| c.length).collect::<Vec<_>>(), [4.0, 2.0, 1.0]);
        assert!(clips[0].animation.looping && !clips[1].animation.autoplay && clips[2].animation.autoplay);
        assert_eq!(clips[2].tracks, [2]);
        // Written back as it was read (defaults left out).
        let written = toml::to_string(&file).unwrap();
        assert_eq!(toml::from_str::<Tracks>(&written).unwrap(), file);
        assert!(!written.contains("autoplay = true") && !written.contains("animation = \"main\""), "{written}");
        assert_eq!(Tracks::default().fps(), DEFAULT_FPS);

        let bad = |s: &str| toml::from_str::<Tracks>(s).err().map(|e| e.message().to_owned());
        assert!(bad("[[track]]\nentity='a'\nfield='T.x'\nkeys=[{time=0, value=[1,2,3,4,5]}]").unwrap().contains("2 to 4"));
        assert!(bad("[[track]]\nentity='a'\nfield='T.x'\nkeys=[{time=0, value='x'}]").is_some());
        assert!(bad("[[track]]\nentity='a'\nfield='T.x'\nkeys=[]\nloop=true").is_some(), "only animations loop");
        let check = |s: &str| toml::from_str::<Tracks>(s).unwrap().check().unwrap_err();
        assert!(check("[[animation]]\nname='a'\n[[animation]]\nname='a'").contains("two animations"));
        assert!(check("[[animation]]\nname='a'\nlength=0").contains("length"));
        assert!(check("[timeline]\nfps=0").contains("fps"));
    }

    #[test]
    fn checks() {
        use Interpolation::Linear as L;
        assert!(track(&[(0.0, &[0.0], L), (1.0, &[1.0], L)]).check().is_ok());
        assert!(track(&[]).check().unwrap_err().contains("no keys"));
        assert!(track(&[(1.0, &[0.0], L), (1.0, &[1.0], L)]).check().unwrap_err().contains("time order"));
        assert!(track(&[(-1.0, &[0.0], L)]).check().unwrap_err().contains("from 0"));
        assert!(track(&[(0.0, &[0.0], L), (1.0, &[1.0, 2.0], L)]).check().unwrap_err().contains("numbers"));
        let mut t = track(&[(0.0, &[0.0], L)]);
        t.field = "translation".into();
        assert!(t.check().unwrap_err().contains("Component.field"));
        t.field = "Transform.translation".into();
        assert!(t.check().unwrap_err().contains("one track"), "a Transform's parts aren't tracks of their own");
        // A Transform's keys: parts, the same in each; turns under 180°.
        let pose = |keys: &str| {
            let text = format!("entity = 'e'\nfield = 'Transform'\nkeys = [{keys}]");
            toml::from_str::<Track>(&text).unwrap().check()
        };
        assert!(pose("{ time = 0, translation = [0, 0, 0] }, { time = 1, translation = [1, 0, 0] }").is_ok());
        assert!(pose("{ time = 0, value = 1 }").unwrap_err().contains("no `value`"));
        assert!(pose("{ time = 0, translation = [0, 0, 0] }, { time = 1, scale = 2 }").is_ok(), "each key its own parts");
        assert!(pose("{ time = 0, scale = 1 }, { time = 1, scale = [1, 2, 1] }").unwrap_err().contains("3 numbers"));
        assert!(pose("{ time = 0, scale = [1, 2] }").unwrap_err().contains("a number or 3"));
        assert!(pose("{ time = 0, rotation_degrees = [0, 0, 0] }, { time = 1, rotation_degrees = [0, 180, 0] }").is_ok());
        let far = pose("{ time = 0, rotation_degrees = [0, 0, 0] }, { time = 1, rotation_degrees = [0, 360, 0] }").unwrap_err();
        assert!(far.contains("360° about Y") && far.contains("at most 180"), "{far}");
        let text = "entity = 'e'\nfield = 'Light.intensity'\nkeys = [{ time = 0, translation = [0, 0, 0] }]";
        assert!(toml::from_str::<Track>(text).unwrap().check().unwrap_err().contains("have a `value`"));
    }

    fn pose_track(keys: &[(f32, [f32; 3], Interpolation)]) -> Track {
        let keys = keys
            .iter()
            .map(|&(time, degrees, interpolation)| Key { time, rotation_degrees: Some(degrees), interpolation, ..Key::default() })
            .collect();
        Track { animation: MAIN.into(), entity: "e".into(), field: TRANSFORM.into(), keys }
    }

    fn rotation(t: &Track, at: f32, cycle: Option<f32>) -> Quat {
        t.sample(at, cycle).unwrap().pose().unwrap().rotation.unwrap()
    }

    fn near(a: Quat, b: Quat) -> bool {
        a.dot(b).abs() > 1.0 - 1e-5
    }

    /// Rotations are quaternions: slerped the short way at a steady speed,
    /// whatever the Euler angles do on the way.
    #[test]
    fn rotations_slerp() {
        use Interpolation::*;
        let spin = pose_track(&[(0.0, [0.0, 0.0, 0.0], Linear), (1.0, [0.0, 90.0, 0.0], Linear)]);
        assert!(near(rotation(&spin, 0.5, None), Quat::from_rotation_y(45f32.to_radians())));
        assert!(near(rotation(&spin, 0.25, None), Quat::from_rotation_y(22.5f32.to_radians())), "steady");
        // Two ways of writing one rotation (X 180 then Z 180 = Y 180): the
        // same key, so nothing turns.
        let same = pose_track(&[(0.0, [180.0, 0.0, 180.0], Linear), (1.0, [0.0, 180.0, 0.0], Linear)]);
        assert!(near(rotation(&same, 0.5, None), Quat::from_rotation_y(std::f32::consts::PI)));
        // Across two axes: on the great circle between them, not Euler's path.
        let tilt = pose_track(&[(0.0, [0.0, 0.0, 0.0], Linear), (1.0, [90.0, 90.0, 0.0], Linear)]);
        let (a, b) = (Quat::IDENTITY, quat([90.0, 90.0, 0.0]));
        assert!(near(rotation(&tilt, 0.5, None), a.slerp(b, 0.5)));
        let held = pose_track(&[(0.0, [0.0, 0.0, 0.0], Constant), (1.0, [0.0, 90.0, 0.0], Linear)]);
        assert!(near(rotation(&held, 0.9, None), Quat::IDENTITY));
        // Before the first key and after the last: held.
        assert!(near(rotation(&spin, 5.0, None), Quat::from_rotation_y(90f32.to_radians())));
    }

    /// Smooth rotations ease in and out of their ends, pass through every
    /// key, and run steadily through a middle key on one axis.
    #[test]
    fn smooth_rotations_ease() {
        use Interpolation::Bezier as B;
        let angle = |q: Quat| q.to_axis_angle().1.to_degrees();
        let two = pose_track(&[(0.0, [0.0, 0.0, 0.0], B), (1.0, [0.0, 90.0, 0.0], B)]);
        assert!((angle(rotation(&two, 0.5, None)) - 45.0).abs() < 1e-2, "halfway: the middle");
        assert!(angle(rotation(&two, 0.1, None)) < 9.0 * 0.5, "eased out of the start");
        let three = pose_track(&[(0.0, [0.0, 0.0, 0.0], B), (1.0, [0.0, 90.0, 0.0], B), (2.0, [0.0, 180.0, 0.0], B)]);
        assert!(near(rotation(&three, 1.0, None), Quat::from_rotation_y(90f32.to_radians())));
        let mut last = 0.0;
        for i in 0..=200 {
            let (axis, a) = rotation(&three, i as f32 / 100.0, None).to_axis_angle();
            let a = if axis.y < 0.0 { -a } else { a }.to_degrees();
            assert!(a >= last - 1e-3 && a <= 180.0 + 1e-3, "at {i}: {a}");
            last = a;
        }
        // Through the middle key at the speed of a steady turn (90°/s).
        let before = angle(rotation(&three, 0.99, None));
        let after = angle(rotation(&three, 1.01, None));
        assert!(((after - before) / 0.02 - 90.0).abs() < 2.0, "{before} {after}");
    }

    /// A spin keyed in quarter turns, looping: one steady turn, smooth
    /// through where it starts again (0° and 360° are the same rotation).
    #[test]
    fn a_closed_spin_loops_smoothly() {
        use Interpolation::Bezier as B;
        let keys: Vec<(f32, [f32; 3], Interpolation)> = (0..=4).map(|k| (k as f32, [0.0, 90.0 * k as f32, 0.0], B)).collect();
        let (file, spin) = clip(vec![pose_track(&keys)], true, None);
        let t = &file.tracks[0];
        assert!(t.check().is_ok() && t.seamless(spin.cycle()));
        let at = |time: f32| spin.value_at(t, time).unwrap().pose().unwrap().rotation.unwrap();
        for i in 0..80 {
            let time = i as f32 / 10.0;
            let expected = Quat::from_rotation_y((90.0 * time).to_radians());
            assert!(near(at(time), expected), "at {time}: {:?}", degrees(at(time)));
        }
    }

    /// A Transform track's other parts are numbers, each on its curve; only
    /// the parts it has come out.
    #[test]
    fn poses_sample_their_parts() {
        let text = "entity = 'e'\nfield = 'Transform'\nkeys = [{ time = 0, translation = [0, 0, 0], scale = 1, interpolation = 'linear' }, { time = 2, translation = [2, 4, 0], scale = 3 }]";
        let t: Track = toml::from_str(text).unwrap();
        let pose = t.sample(1.0, None).unwrap().pose().unwrap();
        assert_eq!(pose.translation, Some(Vec3::new(1.0, 2.0, 0.0)));
        assert_eq!(pose.scale, Some(Value::number(2.0)));
        assert_eq!(pose.rotation, None);
        // As written, written back.
        let back: Track = toml::from_str(&toml::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t);
        assert_eq!(t.keys[0].sample().pose().unwrap().translation, Some(Vec3::ZERO));

        // Each part over the keys that have it: a rotation keyed at 0 and
        // 4, a translation at 1 and 3, in one track.
        let text = "entity = 'e'\nfield = 'Transform'\nkeys = [\
            { time = 0, rotation_degrees = [0, 0, 0], interpolation = 'linear' },\
            { time = 1, translation = [0, 0, 0], interpolation = 'linear' },\
            { time = 3, translation = [4, 0, 0] },\
            { time = 4, rotation_degrees = [0, 90, 0] }]";
        let t: Track = toml::from_str(text).unwrap();
        assert!(t.check().is_ok());
        assert_eq!(t.parts().collect::<Vec<_>>(), [Part::Translation, Part::Rotation]);
        let at = |time| t.sample(time, None).unwrap().pose().unwrap();
        assert_eq!(at(2.0).translation, Some(Vec3::new(2.0, 0.0, 0.0)));
        assert!(near(at(2.0).rotation.unwrap(), Quat::from_rotation_y(45f32.to_radians())), "across the translation's keys");
        assert_eq!(at(0.5).translation, Some(Vec3::ZERO), "before its first key: held");
    }

    /// Euler angles for a rotation, written near its neighbours: so a key
    /// added between keys passes the 180° check.
    #[test]
    fn degrees_are_written_near_their_neighbours() {
        let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-3);
        // A Y turn past 90° reads back as X 180, Y 45, Z 180: written as Y 135.
        let q = Quat::from_rotation_y(135f32.to_radians());
        assert!(close(degrees_near(q, [0.0, 90.0, 0.0]), [0.0, 135.0, 0.0]), "{:?}", degrees_near(q, [0.0, 90.0, 0.0]));
        // Whole turns from the neighbour: -225 near -180.
        assert!(close(degrees_near(q, [0.0, -180.0, 0.0]), [0.0, -225.0, 0.0]), "{:?}", degrees_near(q, [0.0, -180.0, 0.0]));
        assert!(near(quat(degrees_near(q, [400.0, 7.0, -30.0])), q));
    }

    #[test]
    fn samples_each_interpolation() {
        use Interpolation::*;
        let t = track(&[(1.0, &[0.0, 10.0], Linear), (3.0, &[2.0, 20.0], Constant), (4.0, &[5.0, 0.0], Bezier)]);
        // Before the first key and after the last: held.
        assert_eq!(t.sample(0.0, None).unwrap().value().unwrap().as_slice(), [0.0, 10.0]);
        assert_eq!(t.sample(9.0, None).unwrap().value().unwrap().as_slice(), [5.0, 0.0]);
        // Linear, then constant up to the next key.
        assert_eq!(t.sample(2.0, None).unwrap().value().unwrap().as_slice(), [1.0, 15.0]);
        assert_eq!(t.sample(3.9, None).unwrap().value().unwrap().as_slice(), [2.0, 20.0]);
        assert_eq!(t.sample(4.0, None).unwrap().value().unwrap().as_slice(), [5.0, 0.0]);
    }

    #[test]
    fn true_and_false_hold_until_the_next_key() {
        let t: Track = toml::from_str("entity = 'e'\nfield = 'C.show'\nkeys = [{ time = 0, value = true }, { time = 1, value = false }]").unwrap();
        assert_eq!(t.check(), Ok(()));
        let at = |s: f32| t.sample(s, None).unwrap().value().unwrap().as_bool();
        assert_eq!([at(0.0), at(0.99), at(1.0), at(5.0)], [Some(true), Some(true), Some(false), Some(false)]);
        assert!(toml::to_string(&t).unwrap().contains("value = true"), "written back as such");
        let mixed: Track = toml::from_str("entity = 'e'\nfield = 'C.show'\nkeys = [{ time = 0, value = true }, { time = 1, value = 0 }]").unwrap();
        assert!(mixed.check().unwrap_err().contains("true or false"));
        let scale: Track = toml::from_str("entity = 'e'\nfield = 'Transform'\nkeys = [{ time = 0, scale = true }]").unwrap();
        assert!(scale.check().is_err());
    }

    #[test]
    fn bezier_is_smooth_and_never_overshoots() {
        use Interpolation::Bezier as B;
        // Ends are flat: halfway between two keys, the middle.
        let two = track(&[(0.0, &[0.0], B), (2.0, &[10.0], B)]);
        assert!(close(two.sample(1.0, None).unwrap().value().unwrap().as_slice()[0], 5.0));
        // Eased: slower near the keys than linear.
        assert!(two.sample(0.2, None).unwrap().value().unwrap().as_slice()[0] < 1.0);
        // Rising through a middle key: the curve keeps rising (never dips
        // back), and stays within the keys' range.
        let rise = track(&[(0.0, &[0.0], B), (1.0, &[1.0], B), (1.1, &[10.0], B)]);
        let mut last = -1.0;
        for i in 0..=110 {
            let v = rise.sample(i as f32 / 100.0, None).unwrap().value().unwrap().as_slice()[0];
            assert!(v >= last - 1e-5 && (-1e-5..=10.0 + 1e-5).contains(&v), "at {i}: {v}");
            last = v;
        }
        // A peak is flat: no overshoot above it.
        let peak = track(&[(0.0, &[0.0], B), (1.0, &[1.0], B), (2.0, &[0.0], B)]);
        for i in 0..=200 {
            assert!(peak.sample(i as f32 / 100.0, None).unwrap().value().unwrap().as_slice()[0] <= 1.0 + 1e-5);
        }
    }

    /// An animation loops at its length; a track ending sooner holds its
    /// last key meanwhile.
    #[test]
    fn animations_loop() {
        use Interpolation::Linear as L;
        let spin = track(&[(0.0, &[0.0], L), (2.0, &[360.0], L)]);
        let (file, once) = clip(vec![spin.clone()], false, None);
        let at = |c: &Clip, t: f32| c.value_at(&file.tracks[0], t).unwrap().value().unwrap().as_slice()[0];
        assert!(close(at(&once, 3.0), 360.0), "not looping: held");
        let (_, looping) = clip(vec![spin.clone()], true, None);
        assert!(close(at(&looping, 3.0), 180.0));
        assert!(close(at(&looping, -0.5), 270.0), "before 0 wraps too");
        let (_, longer) = clip(vec![spin], true, Some(4.0));
        assert!(close(at(&longer, 3.0), 360.0), "held until it starts again");
        assert!(close(at(&longer, 5.0), 180.0));
    }

    /// A closed loop (a key at 0 and at the animation's length, the same
    /// value) runs smoothly through its end: a circle keyed every 30°
    /// stays round, with no hitch where it starts again.
    #[test]
    fn a_closed_loop_has_no_hitch() {
        use Interpolation::Bezier as B;
        let keys: Vec<(f32, [f32; 2])> = (0..=12)
            .map(|k| {
                let a = (k % 12) as f32 * std::f32::consts::TAU / 12.0;
                (k as f32, [a.cos(), a.sin()])
            })
            .collect();
        let keys: Vec<(f32, &[f32], Interpolation)> = keys.iter().map(|(t, v)| (*t, &v[..], B)).collect();
        let (file, circle) = clip(vec![track(&keys)], true, None);
        let t = &file.tracks[0];
        assert!(t.seamless(circle.cycle()));
        for i in 0..=240 {
            let v = circle.value_at(t, i as f32 / 20.0).unwrap().value().unwrap();
            let [x, y] = [v.as_slice()[0], v.as_slice()[1]];
            assert!(((x * x + y * y).sqrt() - 1.0).abs() < 0.01, "at {}: radius {}", i as f32 / 20.0, (x * x + y * y).sqrt());
        }
        // Moving at the start as at the end (not held flat there).
        let speed = |c: &Clip, at: f32| (c.value_at(t, at + 0.01).unwrap().value().unwrap().as_slice()[1] - c.value_at(t, at).unwrap().value().unwrap().as_slice()[1]) / 0.01;
        let (start, end) = (speed(&circle, 0.0), speed(&circle, 11.99));
        assert!(start > 0.4 && (start - end).abs() < 0.05, "{start} {end}");
        // Not looping: the ends stay flat.
        let (_, once) = clip(vec![t.clone()], false, None);
        assert!(!t.seamless(once.cycle()) && speed(&once, 0.0) < 0.05);
    }

    /// `Transform` tracks beside what they play as.
    #[test]
    fn poses_are_played_as_written() {
        let file: Tracks = toml::from_str(include_str!("poses.scene.toml")).unwrap();
        for clip in file.clips() {
            let [track, want] = clip.tracks[..] else { panic!("a track and what's wanted of it") };
            let (track, want) = (&file.tracks[track], &file.tracks[want]);
            assert!(track.check().is_ok() && want.entity == "want" && !want.keys.is_empty());
            for key in &want.keys {
                let (got, want) = (clip.value_at(track, key.time).unwrap().pose().unwrap(), key.sample().pose().unwrap());
                let at = format!("{} at {}s: {got:?}, not {want:?}", clip.animation.name, key.time);
                assert!(got.translation.unwrap().abs_diff_eq(want.translation.unwrap(), 1e-3), "{at}");
                assert!(got.rotation.unwrap().dot(want.rotation.unwrap()).abs() > 1.0 - 1e-6, "{at}");
                let (a, b) = (got.scale.unwrap(), want.scale.unwrap());
                assert!(a.same_shape(&b) && a.as_slice().iter().zip(b.as_slice()).all(|(a, b)| (a - b).abs() < 1e-3), "{at}");
            }
        }
    }

    /// Half a turn is as short either way: it goes the way its degrees are
    /// written, about any axis, linear or smooth.
    #[test]
    fn half_a_turn_goes_the_way_its_written() {
        for axis in 0..3 {
            for from in [0.0f32, 90.0, -90.0, 180.0] {
                // 180.001: the most `check` lets through.
                for turn in [180.0f32, -180.0, 180.001, -180.001] {
                    for (how, part) in [(Interpolation::Linear, 0.25), (Interpolation::Bezier, 0.15625)] {
                        let about = |angle: f32| {
                            let mut d = [0.0; 3];
                            d[axis] = angle;
                            d
                        };
                        let track = pose_track(&[(0.0, about(from), how), (2.0, about(from + turn), how)]);
                        assert!(track.check().is_ok());
                        let (got, want) = (rotation(&track, 0.5, None), quat(about(from + turn * part)));
                        assert!(got.dot(want).abs() > 1.0 - 1e-5, "{how:?}, axis {axis}, {from} by {turn}: {:?}", degrees(got));
                    }
                }
            }
        }
    }

    /// The pieces play what `sample` does, whatever the interpolation.
    #[test]
    fn pieces_are_the_track() {
        let v = |x: [f32; 3]| Value::vector(&x).unwrap();
        let keys = [
            Key::new(0.1, v([0.0, 1.0, 5.0]), Interpolation::Bezier),
            Key::new(0.3, v([1.0, 3.0, 4.0]), Interpolation::Bezier),
            Key::new(0.5, v([4.0, 2.0, 1.0]), Interpolation::Linear),
            Key::new(0.6, v([0.5, 0.5, 0.5]), Interpolation::Constant),
            Key::new(0.9, v([2.0, 0.0, 1.0]), Interpolation::Bezier),
        ];
        let track = Track { animation: MAIN.into(), entity: String::new(), field: "a.b".into(), keys: keys.to_vec() };
        let pieces = track.pieces();
        assert_eq!(pieces.len(), 5);
        for n in 0..=200 {
            let t = n as f32 / 200.0;
            let piece = pieces.iter().rev().find(|p| p.start <= t).unwrap_or(&pieces[0]);
            let d = (t - piece.start).max(0.0);
            let value = track.sample(t, None).unwrap().value().unwrap();
            for (c, x) in value.as_slice().iter().enumerate() {
                let [a, b, q, r] = piece.terms.map(|term| term[c]);
                let played = a + d * (b + d * (q + d * r));
                assert!((played - x).abs() < 1e-4, "at {t}: {played}, not {x}");
            }
        }
    }
}
