//! Sounds in animations ([`SoundCue`]): a scene file's `[[sound]]` tables.

use serde::{Deserialize, Serialize};

use crate::{is_main, main_name};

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
    /// 1: as recorded; 2: twice as fast, an octave higher.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub speed: f32,
    /// The Timeline's row it's drawn in, so sounds at once don't cover each
    /// other (only for editing).
    #[serde(default, skip_serializing_if = "is_first")]
    pub lane: u32,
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
        Self { animation: animation.into(), time, clip: clip.into(), bus: bus(), volume_db: 0.0, pan: 0.0, speed: 1.0, lane: 0 }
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
