//! Clips in animations ([`ClipCue`]): a scene file's `[[clip]]` tables.

use serde::{Deserialize, Serialize};

use crate::{FASTEST, SLOWEST, is_main, main_name};

/// How long a clip takes to come and to go if it doesn't say, in seconds.
pub const FADE: f32 = 0.2;

/// A recorded movement (a glTF file's animation) an animation plays on a
/// character: laid over the pose its animation tree gives it, coming and
/// going by a fade.
///
/// ```toml
/// [[clip]]
/// animation = "opening"       # default: main
/// entity = "player"           # the character, or what it's under
/// clip = "models/person.glb#anim.Interact"
/// time = 3.0                  # seconds from the animation's start
/// length = 1.5                # for how long
/// start = 0.25                # how far into the clip it begins (default: 0)
/// speed = 1.0                 # 2: twice as fast
/// looping = true              # over and over, when it's shorter than `length`; else it stays as it ends
/// fade_in = 0.3               # seconds; default: 0.2
/// fade_out = 0.3
/// joints = ["spine_01"]       # only these and what hangs from them (default: all)
/// lane = 1                    # its row in the Timeline (only for editing)
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipCue {
    /// The animation it's part of (default [`MAIN`](crate::MAIN)).
    #[serde(default = "main_name", skip_serializing_if = "is_main")]
    pub animation: String,
    /// One of the scene's entities, by name.
    pub entity: String,
    /// By its path in the content folder.
    pub clip: String,
    /// Seconds from the animation's start.
    pub time: f32,
    /// How long it shows, its fades too, in seconds.
    pub length: f32,
    /// Seconds into the clip it begins at.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start: f32,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub speed: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub looping: bool,
    #[serde(default = "fade", skip_serializing_if = "is_fade")]
    pub fade_in: f32,
    #[serde(default = "fade", skip_serializing_if = "is_fade")]
    pub fade_out: f32,
    /// Empty: the whole body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<String>,
    /// The Timeline's row it's drawn in, among its character's (only for editing).
    #[serde(default, skip_serializing_if = "is_first")]
    pub lane: u32,
}

fn one() -> f32 {
    1.0
}
fn is_one(x: &f32) -> bool {
    *x == 1.0
}
fn is_zero(x: &f32) -> bool {
    *x == 0.0
}
fn fade() -> f32 {
    FADE
}
fn is_fade(x: &f32) -> bool {
    *x == FADE
}
fn is_first(lane: &u32) -> bool {
    *lane == 0
}

impl ClipCue {
    /// All of `clip`, `length` seconds long, on `entity` from `time` of `animation`.
    pub fn new(animation: impl Into<String>, entity: impl Into<String>, clip: impl Into<String>, time: f32, length: f32) -> Self {
        Self {
            animation: animation.into(),
            entity: entity.into(),
            clip: clip.into(),
            time,
            length,
            start: 0.0,
            speed: 1.0,
            looping: false,
            fade_in: FADE,
            fade_out: FADE,
            joints: Vec::new(),
            lane: 0,
        }
    }

    /// When it's over.
    pub fn end(&self) -> f32 {
        self.time + self.length
    }

    /// How much of the pose is its own, `time` seconds into the animation: 0
    /// before and after it, smoothly to 1 and back. (Two that fade into each
    /// other together make 1.)
    pub fn weight_at(&self, time: f32) -> f32 {
        let (since, left) = (time - self.time, self.end() - time);
        if since < 0.0 || left <= 0.0 {
            return 0.0;
        }
        let ramp = |t: f32, fade: f32| {
            let t = if fade > 0.0 { (t / fade).min(1.0) } else { 1.0 };
            t * t * (3.0 - 2.0 * t)
        };
        ramp(since, self.fade_in).min(ramp(left, self.fade_out))
    }

    /// Where in the clip it is then, in seconds: past the clip's end, to be
    /// wrapped or held there (`looping`).
    pub fn into_clip(&self, time: f32) -> f32 {
        self.start + (time - self.time) * self.speed
    }

    /// What a message calls it: `person.glb#anim.Wave on player at 1.5 s`.
    pub fn label(&self) -> String {
        format!("{} on {} at {} s", self.clip, self.entity, crate::trim(self.time))
    }

    /// Whether it makes sense: a clip and an entity, times not negative, some length.
    pub fn check(&self) -> Result<(), String> {
        for (name, text, what) in [("clip", &self.clip, "a clip's path"), ("entity", &self.entity, "an entity's name")] {
            if text.trim().is_empty() {
                return Err(format!("`{name}` is empty: {what}"));
            }
        }
        let times = [("time", self.time), ("start", self.start), ("fade_in", self.fade_in), ("fade_out", self.fade_out)];
        if let Some((name, x)) = times.into_iter().find(|(_, x)| !(x.is_finite() && *x >= 0.0)) {
            return Err(format!("`{name}` is {x}: seconds, not negative"));
        }
        if !(self.length.is_finite() && self.length > 0.0) {
            return Err(format!("`length` is {}: a positive number of seconds", self.length));
        }
        if !(SLOWEST..=FASTEST).contains(&self.speed) {
            return Err(format!("`speed` is {}: from {SLOWEST} to {FASTEST}", self.speed));
        }
        Ok(())
    }
}

/// How clips shown at once on the same joints share them, the latest over the
/// others: `weights` (from the first to the latest) become how much each is
/// laid over what's under it. One that goes while the next comes leaves no gap
/// between them for what's under both.
pub fn lay_over(weights: &mut [f32]) {
    let mut left = 1.0;
    for weight in weights.iter_mut().rev() {
        let (own, before) = (weight.clamp(0.0, left), left);
        left -= own;
        *weight = if before > 0.0 { own / before } else { 0.0 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MAIN, Tracks};

    #[test]
    fn a_clip_comes_and_goes() {
        let cue = ClipCue { start: 0.5, speed: 2.0, fade_in: 0.4, fade_out: 1.0, ..ClipCue::new(MAIN, "player", "a.glb#anim.Wave", 1.0, 3.0) };
        let at = |t: f32| (cue.weight_at(t) * 1000.0).round() / 1000.0;
        assert_eq!([0.9, 1.0, 1.2, 1.4, 3.0, 3.5, 4.0, 5.0].map(at), [0.0, 0.0, 0.5, 1.0, 1.0, 0.5, 0.0, 0.0]);
        assert_eq!((cue.into_clip(1.0), cue.into_clip(2.0)), (0.5, 2.5));
        let short = ClipCue { fade_in: 2.0, fade_out: 2.0, length: 2.0, ..cue };
        assert_eq!(short.weight_at(2.0), 0.5, "no time to come whole");
        let cut = ClipCue { fade_in: 0.0, fade_out: 0.0, ..short };
        assert_eq!([0.99, 1.0, 2.99, 3.0].map(|t| cut.weight_at(t)), [0.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn clips_that_fade_into_each_other_leave_no_gap() {
        // What each shows of the whole, and what's under them.
        let shown = |mut weights: Vec<f32>| {
            lay_over(&mut weights);
            let mut under = 1.0;
            let mut shown: Vec<f32> = Vec::new();
            for w in weights {
                shown.iter_mut().for_each(|s| *s *= 1.0 - w);
                under *= 1.0 - w;
                shown.push(w);
            }
            shown.push(under);
            // (A third is rounded.)
            shown.into_iter().map(|s| (s * 1e5).round() / 1e5).collect::<Vec<f32>>()
        };
        assert_eq!(shown(vec![0.5, 0.5]), [0.5, 0.5, 0.0]);
        assert_eq!(shown(vec![0.25, 0.25]), [0.25, 0.25, 0.5]);
        assert_eq!(shown(vec![1.0, 0.25]), [0.75, 0.25, 0.0]);
        assert_eq!(shown(vec![1.0, 1.0]), [0.0, 1.0, 0.0], "the latest covers it");
        assert_eq!(shown(vec![0.5]), [0.5, 0.5]);
    }

    #[test]
    fn a_files_clips() {
        let text = r#"
            [[clip]]
            entity = "player"
            clip = "a.glb#anim.Wave"
            time = 1
            length = 2.5
            joints = ["chest"]
        "#;
        let file: Tracks = toml::from_str(text).unwrap();
        let cue = ClipCue { joints: vec!["chest".into()], ..ClipCue::new(MAIN, "player", "a.glb#anim.Wave", 1.0, 2.5) };
        assert_eq!(file.poses, std::slice::from_ref(&cue));
        assert_eq!(toml::from_str::<ClipCue>(&toml::to_string(&cue).unwrap()).unwrap(), cue);
        // An animation only a clip names is there, as long as the clip needs.
        let clips = file.clips();
        assert_eq!((clips[0].animation.name.as_str(), &clips[0].poses[..], clips[0].length), (MAIN, &[0][..], 3.5));

        let bad = |change: &dyn Fn(&mut ClipCue), word: &str| {
            let mut cue = cue.clone();
            change(&mut cue);
            assert!(cue.check().unwrap_err().contains(word));
        };
        bad(&|c| c.length = 0.0, "length");
        bad(&|c| c.fade_in = -1.0, "fade_in");
        bad(&|c| c.speed = 0.0, "speed");
        bad(&|c| c.entity.clear(), "entity");
        bad(&|c| c.time = f32::NAN, "time");
    }
}
