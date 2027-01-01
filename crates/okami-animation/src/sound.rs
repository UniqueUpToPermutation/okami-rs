//! Sounds in animations ([`SoundCue`]): a scene file's `[[sound]]` tables.

use serde::{Deserialize, Serialize};

use crate::{Key, Track, is_main, main_name};

/// The bus a sound without `bus` is sent to.
pub const BUS: &str = "master";

/// How slowly and how fast a sound can be played.
pub const SLOWEST: f32 = 0.01;
pub const FASTEST: f32 = 16.0;

/// A sound an animation starts when it gets to `time`: a one-off, which then
/// plays to its end whatever becomes of the animation.
///
/// ```toml
/// [[sound]]
/// animation = "open"          # default: main
/// time = 1.5                  # seconds from the animation's start
/// clip = "sounds/creak.ogg"
/// bus = "effects"             # one of config/audio.toml's [buses]; default: master
/// volume_db = -6.0            # default: 0, as recorded
/// pan = 0.5                   # -1: only the left, 1: only the right; default: 0, as recorded
/// speed = 1.0                 # 2: twice as fast, an octave higher
/// lane = 1                    # its row in the Timeline (only for editing)
/// ```
///
/// Its volume and pan can have keys, which then count instead of `volume_db`
/// and `pan`. Their times are seconds from the sound's own start, so they
/// move with it:
///
/// ```toml
/// volume_keys = [{ time = 0, value = -60 }, { time = 0.5, value = 0 }]   # fades in
/// pan_keys = [{ time = 0, value = -1 }, { time = 2, value = 1 }]         # from left to right
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundCue {
    /// The animation it's part of (default [`MAIN`](crate::MAIN)).
    #[serde(default = "main_name", skip_serializing_if = "is_main")]
    pub animation: String,
    /// Seconds from the animation's start.
    pub time: f32,
    /// The sound file, by its path in the content folder.
    pub clip: String,
    #[serde(default = "bus", skip_serializing_if = "is_bus")]
    pub bus: String,
    /// 0: as recorded; -6: about half as loud; -60 or less: silent.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub volume_db: f32,
    /// -1: only the left side; 0: as recorded; 1: only the right.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pan: f32,
    /// Its volume as it goes on, in decibels. None: `volume_db` throughout.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volume_keys: Vec<Key>,
    /// Its pan as it goes on. None: `pan` throughout.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pan_keys: Vec<Key>,
    /// 1: as recorded; 2: twice as fast, an octave higher.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub speed: f32,
    /// The Timeline's row it's drawn in, so sounds at once don't cover each
    /// other (only for editing).
    #[serde(default, skip_serializing_if = "is_first")]
    pub lane: u32,
}

/// What of a sound can have keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SoundPart {
    /// In decibels.
    Volume,
    /// From -1 to 1.
    Pan,
}

impl SoundPart {
    pub const ALL: [SoundPart; 2] = [SoundPart::Volume, SoundPart::Pan];

    /// What its keys are called in a file.
    pub fn word(self) -> &'static str {
        match self {
            SoundPart::Volume => "volume_keys",
            SoundPart::Pan => "pan_keys",
        }
    }
}

/// A sound's volume and pan as it goes on: those of the two that have keys.
/// Sampling never allocates, so the audio thread can.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundCurves {
    volume: Option<Track>,
    pan: Option<Track>,
}

impl SoundCurves {
    /// Its volume in decibels, `t` seconds after it started (`None`: no keys).
    pub fn volume_db(&self, t: f32) -> Option<f32> {
        number(self.volume.as_ref()?, t)
    }

    /// Its pan then.
    pub fn pan(&self, t: f32) -> Option<f32> {
        number(self.pan.as_ref()?, t)
    }
}

/// What `track` of numbers is at `t`.
fn number(track: &Track, t: f32) -> Option<f32> {
    track.sample(t, None)?.value()?.as_slice().first().copied()
}

fn bus() -> String {
    BUS.to_owned()
}
fn is_bus(name: &String) -> bool {
    name == BUS
}
fn one() -> f32 {
    1.0
}
fn is_zero(x: &f32) -> bool {
    *x == 0.0
}
fn is_one(x: &f32) -> bool {
    *x == 1.0
}
fn is_first(lane: &u32) -> bool {
    *lane == 0
}

impl SoundCue {
    /// `clip` at `time` of `animation`, as it's recorded.
    pub fn new(animation: impl Into<String>, time: f32, clip: impl Into<String>) -> Self {
        Self { animation: animation.into(), time, clip: clip.into(), bus: bus(), volume_db: 0.0, pan: 0.0, volume_keys: Vec::new(), pan_keys: Vec::new(), speed: 1.0, lane: 0 }
    }

    pub fn keys(&self, part: SoundPart) -> &[Key] {
        match part {
            SoundPart::Volume => &self.volume_keys,
            SoundPart::Pan => &self.pan_keys,
        }
    }

    pub fn keys_mut(&mut self, part: SoundPart) -> &mut Vec<Key> {
        match part {
            SoundPart::Volume => &mut self.volume_keys,
            SoundPart::Pan => &mut self.pan_keys,
        }
    }

    /// `part`'s keys as a track, from the sound's start (`None`: it has none).
    pub fn track(&self, part: SoundPart) -> Option<Track> {
        let keys = self.keys(part);
        let track = || Track { animation: self.animation.clone(), entity: self.clip.clone(), field: format!("Sound.{}", part.word()), keys: keys.to_vec() };
        (!keys.is_empty()).then(track)
    }

    /// Its volume and pan as it goes on (`None`: neither has keys).
    pub fn curves(&self) -> Option<SoundCurves> {
        let curves = SoundCurves { volume: self.track(SoundPart::Volume), pan: self.track(SoundPart::Pan) };
        (curves.volume.is_some() || curves.pan.is_some()).then_some(curves)
    }

    /// `part` of it, `t` seconds after it started: by its keys, or the same throughout.
    pub fn at(&self, part: SoundPart, t: f32) -> f32 {
        let keyed = self.track(part).and_then(|track| number(&track, t));
        keyed.unwrap_or(match part {
            SoundPart::Volume => self.volume_db,
            SoundPart::Pan => self.pan,
        })
    }

    /// What a message calls it: `sounds/creak.ogg at 1.5 s`.
    pub fn label(&self) -> String {
        format!("{} at {} s", self.clip, crate::trim(self.time))
    }

    /// Whether it makes sense: a time not before the start, a clip, a bus,
    /// and numbers in their ranges.
    pub fn check(&self) -> Result<(), String> {
        if !(self.time.is_finite() && self.time >= 0.0) {
            return Err(format!("`time` is {}: seconds from the animation's start, not negative", self.time));
        }
        if self.clip.trim().is_empty() {
            return Err("`clip` is empty: a sound file's path".into());
        }
        if self.bus.trim().is_empty() {
            return Err("`bus` is empty: a bus's name".into());
        }
        if !self.volume_db.is_finite() {
            return Err(format!("`volume_db` is {}: a number of decibels", self.volume_db));
        }
        if !(-1.0..=1.0).contains(&self.pan) {
            return Err(format!("`pan` is {}: from -1 (left) to 1 (right)", self.pan));
        }
        for part in SoundPart::ALL {
            let Some(track) = self.track(part) else { continue };
            track.check().map_err(|err| format!("`{}`: {err}", part.word()))?;
            for key in &track.keys {
                let value = key.value.filter(crate::Value::is_number).map(|v| v.as_slice()[0]);
                let Some(value) = value else { return Err(format!("`{}`: the key at {}s isn't a number", part.word(), key.time)) };
                if part == SoundPart::Pan && !(-1.0..=1.0).contains(&value) {
                    return Err(format!("`{}`: the key at {}s is {value}: from -1 (left) to 1 (right)", part.word(), key.time));
                }
            }
        }
        if !(SLOWEST..=FASTEST).contains(&self.speed) {
            return Err(format!("`speed` is {}: from {SLOWEST} to {FASTEST}", self.speed));
        }
        Ok(())
    }
}

/// How much of a sound's left and right channels is heard at `pan`: all of
/// both in the middle; to a side, the other fades out.
pub fn pan_gains(pan: f32) -> [f32; 2] {
    let pan = if pan.is_finite() { pan.clamp(-1.0, 1.0) } else { 0.0 };
    [(1.0 - pan).min(1.0), (1.0 + pan).min(1.0)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Animation, Clip, MAIN, Tracks};

    const FILE: &str = r#"
[[animation]]
name = "open"

[[sound]]
animation = "open"
time = 1.5
clip = "sounds/creak.ogg"
bus = "effects"
volume_db = -6
pan = -0.5
speed = 2
lane = 1

[[sound]]
time = 0.25
clip = "sounds/click.wav"
"#;

    #[test]
    fn reads_the_file() {
        let file: Tracks = toml::from_str(FILE).unwrap();
        let [creak, click] = &file.sounds[..] else { panic!() };
        assert!(creak.check().is_ok() && click.check().is_ok());
        assert_eq!((creak.bus.as_str(), creak.volume_db, creak.pan, creak.speed, creak.lane), ("effects", -6.0, -0.5, 2.0, 1));
        assert_eq!(*click, SoundCue::new(MAIN, 0.25, "sounds/click.wav"), "the defaults");
        // An animation only a sound names is there, and as long as its sounds need.
        let clips = file.clips();
        let all: Vec<(&str, &[usize], f32)> = clips.iter().map(|c| (c.animation.name.as_str(), &c.sounds[..], c.length)).collect();
        assert_eq!(all, [("open", &[0][..], 1.5), ("main", &[1][..], 0.25)]);
        let written = toml::to_string(&file).unwrap();
        assert_eq!(toml::from_str::<Tracks>(&written).unwrap(), file);
        assert!(!written.contains("master") && !written.contains("speed = 1.0"), "defaults left out: {written}");
    }

    #[test]
    fn checks() {
        let bad = |change: &dyn Fn(&mut SoundCue), word: &str| {
            let mut sound = SoundCue::new(MAIN, 0.0, "a.wav");
            change(&mut sound);
            let err = sound.check().unwrap_err();
            assert!(err.contains(word), "{err}");
        };
        bad(&|s| s.time = -0.1, "time");
        bad(&|s| s.time = f32::NAN, "time");
        bad(&|s| s.clip = " ".into(), "clip");
        bad(&|s| s.bus = String::new(), "bus");
        bad(&|s| s.volume_db = f32::INFINITY, "volume_db");
        bad(&|s| s.pan = 1.1, "pan");
        bad(&|s| s.speed = 0.0, "speed");
    }

    #[test]
    fn volume_and_pan_have_keys() {
        let read = |keys: &str| toml::from_str::<SoundCue>(&format!("time = 1\nclip = \"a.wav\"\nvolume_db = -3\n{keys}")).unwrap();
        let plain = read("");
        assert!(plain.curves().is_none() && plain.at(SoundPart::Volume, 1.0) == -3.0);
        let keyed = read("volume_keys = [{ time = 0, value = -60, interpolation = \"linear\" }, { time = 2, value = 0 }]");
        keyed.check().unwrap();
        assert_eq!([0.0, 1.0, 9.0].map(|t| keyed.at(SoundPart::Volume, t)), [-60.0, -30.0, 0.0]);
        let curves = keyed.curves().unwrap();
        assert_eq!((curves.volume_db(1.0), curves.pan(1.0)), (Some(-30.0), None));
        assert_eq!(toml::from_str::<SoundCue>(&toml::to_string(&keyed).unwrap()).unwrap(), keyed);
        for (keys, word) in [
            ("pan_keys = [{ time = 0, value = 1.5 }]", "pan_keys"),
            ("pan_keys = [{ time = 0, value = [0, 1] }]", "number"),
            ("volume_keys = [{ time = 1, value = 0 }, { time = 0, value = 0 }]", "order"),
            ("volume_keys = [{ time = -1, value = 0 }]", "volume_keys"),
        ] {
            let err = read(keys).check().unwrap_err();
            assert!(err.contains(word), "{err}");
        }
    }

    fn clip(length: f32, looping: bool) -> Clip {
        Clip { length, ..Clip::new(Animation { looping, ..Animation::new(MAIN) }) }
    }

    /// How often steps of `dt` from 0 to `until` get to `time`.
    fn times(clip: &Clip, time: f32, dt: f32, until: f32) -> usize {
        let (mut at, mut count) = (0.0f32, 0);
        while at < until {
            count += usize::from(clip.gets_to(time, at, at + dt));
            at += dt;
        }
        count
    }

    #[test]
    fn a_sound_is_gotten_to_once_a_pass() {
        let once = clip(2.0, false);
        for time in [0.0, 0.5, 1.999, 2.0] {
            assert_eq!(times(&once, time, 1.0 / 60.0, 10.0), 1, "{time}");
        }
        assert_eq!(times(&once, 2.5, 1.0 / 60.0, 10.0), 0, "past its length");
        // Exactly where a step ends: the next one's.
        assert!(!once.gets_to(1.0, 0.5, 1.0) && once.gets_to(1.0, 1.0, 1.5));
        assert!(!once.gets_to(1.0, 1.5, 0.5), "backwards");
        let round = clip(2.0, true);
        for time in [0.0, 0.5, 1.9] {
            assert_eq!(times(&round, time, 1.0 / 60.0, 9.95), 5, "{time}");
        }
        assert!(round.gets_to(0.5, 0.0, 100.0), "a long step: once");
        // Hours on.
        assert!(round.gets_to(0.5, 20_000.25, 20_000.75) && !round.gets_to(0.5, 20_000.75, 20_001.25));
    }

    #[test]
    fn to_a_side_the_other_fades() {
        assert_eq!([-1.0, -0.5, 0.0, 0.5, 1.0].map(pan_gains), [[1.0, 0.0], [1.0, 0.5], [1.0, 1.0], [0.5, 1.0], [0.0, 1.0]]);
        assert_eq!(pan_gains(f32::NAN), [1.0, 1.0]);
    }
}
