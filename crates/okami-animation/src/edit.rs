//! Edits of a scene's animations and state machines, as data: what the
//! Timeline, State Machines and Properties views ask, and the scene
//! editor's helper does (okami-editor `scene::animations`, `scene::machines`).

use serde::{Deserialize, Serialize};

use crate::{ClipCue, Interpolation, Part, SoundCue, Value};

/// `value` keyed at `time` (seconds) on `entity`'s `field`
/// (`Component.field`, `Transform.translation`) in `animation`: on its track
/// there, else a new one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyEdit {
    pub animation: String,
    /// By name, as tracks have it.
    pub entity: String,
    pub field: String,
    pub time: f32,
    pub value: Value,
}

/// An edit of one track. `entity` and `field` say which track `track` (its
/// index in the scene) was, so an edit made against an older scene is
/// refused rather than misplaced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackEdit {
    #[serde(flatten)]
    pub kind: TrackEditKind,
    pub track: usize,
    pub entity: String,
    pub field: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrackEditKind {
    /// Key `key` moved or changed (what's `None` stays).
    SetKey {
        key: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        /// Of a `Transform`'s track: which part `value` is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<Part>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interpolation: Option<Interpolation>,
    },
    /// These keys, each to its time (one on another's takes its place).
    MoveKeys { keys: Vec<(usize, f32)> },
    /// The last ones: the track goes.
    DeleteKeys { keys: Vec<usize> },
    DeleteTrack,
}

/// An edit of an animation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnimationEdit {
    Add { name: String },
    /// Its settings (what's `None` stays; `length: Some(None)`: its last key).
    Set {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
        length: Option<Option<f32>>,
        #[serde(default, rename = "loop", skip_serializing_if = "Option::is_none")]
        looping: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        autoplay: Option<bool>,
    },
    /// With its tracks, sounds and clips, and in the states and transitions playing it.
    Rename { name: String, to: String },
    /// Likewise.
    Delete { name: String },
}

/// An edit of an animation's sounds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SoundEdit {
    Add { sound: SoundCue },
    /// Sound `index` (among the scene's) is `sound` now. `clip`: what it
    /// plays, so an edit made against an older scene is refused rather than
    /// misplaced.
    Set { index: usize, clip: String, sound: SoundCue },
    Delete { index: usize, clip: String },
}

/// An edit of an animation's clips on characters: as [`SoundEdit`]s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClipEdit {
    Add { cue: ClipCue },
    /// Clip `index` (among the scene's) is `cue` now. `clip`: what it plays.
    Set { index: usize, clip: String, cue: ClipCue },
    Delete { index: usize, clip: String },
}

/// A change to the scene's state machines. A transition is its index among
/// its machine's, in the scene's order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MachineEdit {
    AddMachine { name: String },
    /// With its states' and transitions' `machine`.
    RenameMachine { name: String, to: String },
    /// With its states and transitions.
    DeleteMachine { name: String },
    SetInitial { machine: String, state: String },
    AddState { machine: String, name: String, place: [f32; 2] },
    /// With the transitions' and the machine's names for it.
    RenameState { machine: String, name: String, to: String },
    /// With its transitions.
    DeleteState { machine: String, name: String },
    SetAnimations { machine: String, name: String, animations: Vec<String> },
    /// States moved: each name's place.
    Places { machine: String, places: Vec<(String, [f32; 2])> },
    AddTransition { machine: String, from: String, to: String, trigger: String },
    /// What's given changes (a trigger takes `on_finish` away, and the
    /// other way; `animation: Some(None)`: none).
    SetTransition {
        machine: String,
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_finish: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
        animation: Option<Option<String>>,
    },
    DeleteTransition { machine: String, index: usize },
}

/// `Option<Option<T>>` as absent / `null` / a value.
mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, T: Serialize>(value: &Option<Option<T>>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(inner) => inner.serialize(s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}
