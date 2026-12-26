//! Drawing between a sim's fixed ticks (docs/design/multiplayer.md §1).
//!
//! The sim steps by the clock and mails each tick when it's made; the renderer
//! draws as often as the display wants. So it draws a little in the past:
//! always between two ticks it has, never guessing the next.
//! [`AwaitDeltas`](crate::runtime::AwaitDeltas) lets each tick into the scene
//! when it's due there ([`Playback`]); the scene's world keeps the tick before
//! ([`World::keep_history`](okami_ecs::World::keep_history)), and what's drawn
//! reads between the two ([`Shown`](okami_ecs::Shown)).

use std::time::Duration;

use glam::FloatExt;
use okami_block::Tag;
use okami_core::Instant;
use okami_ecs::Blend;

use crate::{Camera, Pose, RenderSceneGlobals, Transform};

/// When a tick was, mailed just before its delta ([`FRAME_DELTA`](crate::runtime::FRAME_DELTA)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tick {
    /// Which: its delta's [`frame`](okami_ecs::DatabaseDelta::frame).
    pub frame: u64,
    /// When it should have begun: ticks are exactly a `period` apart.
    pub due: Instant,
    /// When it was made, and sent.
    pub ready: Instant,
    pub period: Duration,
}

/// The tag of the renderer's inbox for [`Tick`]s: a sim with a fixed tick sends
/// one before each delta. Without them, a delta is drawn as it comes.
pub const TICKS: Tag<Tick> = Tag::named("okami_visual::render::ticks");

/// The most ticks are drawn late, on top of the period: a slower sim stutters.
const MOST_LATE: f64 = 0.1;

/// How fast it stops being late once ticks come sooner: the share a tick.
const CATCH_UP: f64 = 0.01;

/// Which ticks are in the scene, and how far it's shown on the way to the
/// newest of them.
///
/// A tick is let in as the one before is reached, so it needs to be here by
/// then: a `period` after it was due, less how long it took to make. `late`
/// allows for that: the longest seen lately. Times are in seconds from the
/// first tick.
#[derive(Debug, Clone)]
pub(crate) struct Playback {
    epoch: Instant,
    period: f64,
    late: f64,
    /// Where it has got to (never back).
    at: f64,
    /// When the newest tick in the scene was due.
    newest: Option<f64>,
}

impl Playback {
    pub fn new(first: &Tick) -> Self {
        Self { epoch: first.due, period: first.period.as_secs_f64(), late: 0.0, at: 0.0, newest: None }
    }

    fn seconds(&self, at: Instant) -> f64 {
        at.saturating_duration_since(self.epoch).as_secs_f64()
    }

    /// A tick came.
    pub fn arrived(&mut self, tick: &Tick) {
        self.period = tick.period.as_secs_f64().max(1e-6);
        let late = tick.ready.saturating_duration_since(tick.due).as_secs_f64().min(MOST_LATE);
        self.late = if late > self.late { late } else { self.late.lerp(late, CATCH_UP) };
    }

    /// It's `now`.
    pub fn go_on(&mut self, now: Instant) {
        self.at = self.at.max(self.seconds(now) - self.late);
    }

    /// Whether `tick`, the next, belongs in the scene by now.
    pub fn is_due(&self, tick: &Tick) -> bool {
        self.newest.is_none() || self.seconds(tick.due) <= self.at
    }

    /// `tick` is in the scene.
    pub fn let_in(&mut self, tick: &Tick) {
        self.newest = Some(self.seconds(tick.due));
    }

    /// How far from the tick before the newest (0) to the newest (1).
    pub fn between(&self) -> f32 {
        self.newest.map_or(1.0, |newest| ((self.at - newest) / self.period).clamp(0.0, 1.0) as f32)
    }
}

/// The time goes on evenly (shaders move by it); the background is the newest's.
impl Blend for RenderSceneGlobals {
    fn blend(from: &Self, to: &Self, by: f32) -> Self {
        Self { time: from.time.lerp(to.time, f64::from(by)), clear_color: to.clear_color }
    }
}

/// The lens: a zoom is smooth. Another projection is at once.
impl Blend for Camera {
    fn blend(from: &Self, to: &Self, by: f32) -> Self {
        if from.projection != to.projection {
            return *to;
        }
        Self {
            fov_y: from.fov_y.lerp(to.fov_y, by),
            exposure: from.exposure.lerp(to.exposure, by),
            height: from.height.lerp(to.height, by),
            width: from.width.lerp(to.width, by),
            ..*to
        }
    }
}

/// Joint by joint (of another number of joints: at once).
impl Blend for Pose {
    fn blend(from: &Self, to: &Self, by: f32) -> Self {
        if from.joints().len() != to.joints().len() {
            return to.clone();
        }
        let joint = |(a, b): (&Transform, &Transform)| Transform {
            translation: a.translation.lerp(b.translation, by),
            rotation: a.rotation.slerp(b.rotation, by),
            scale: a.scale.lerp(b.scale, by),
        };
        Self::new(from.joints().iter().zip(to.joints()).map(joint).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// 50 ticks a second, each taking `work(i)` ms to make, drawn every
    /// `frame` ms: where the picture is, in ticks, at each frame.
    fn play(frame: u32, frames: u32, work: impl Fn(u32) -> u32) -> Vec<f64> {
        let start = Instant::now();
        let tick = |i: u32| {
            let due = start + i * 20 * MS;
            Tick { frame: i.into(), due, ready: due + work(i) * MS, period: 20 * MS }
        };
        let mut playback = Playback::new(&tick(0));
        let (mut sent, mut waiting) = (0, std::collections::VecDeque::new());
        let mut shown = Vec::new();
        let mut newest = 0.0;
        for i in 1..=frames {
            let now = start + i * frame * MS;
            while tick(sent).ready <= now {
                playback.arrived(&tick(sent));
                waiting.push_back(tick(sent));
                sent += 1;
            }
            playback.go_on(now);
            while waiting.front().is_some_and(|t| playback.is_due(t)) {
                let next = waiting.pop_front().unwrap();
                playback.let_in(&next);
                newest = next.frame as f64;
            }
            shown.push(newest - 1.0 + f64::from(playback.between()));
        }
        shown
    }

    /// Once it has seen how long ticks take, every frame is as far on as the
    /// last: at any refresh rate, slower than the ticks too.
    #[test]
    fn it_goes_on_evenly_at_any_frame_rate() {
        for frame in [5, 7, 16, 33] {
            let shown = play(frame, 300, |i| 2 + i % 3);
            let step = f64::from(frame) / 20.0;
            for pair in shown[50..].windows(2) {
                let moved = pair[1] - pair[0];
                assert!((moved - step).abs() < 0.1 * step.max(1.0), "every {frame} ms: {moved} ticks, not {step}");
            }
            // Behind by a tick and what they take, no more.
            let now = f64::from(300 * frame) / 20.0;
            assert!(now - shown[299] < 1.25, "{} ticks behind", now - shown[299]);
        }
    }

    #[test]
    fn a_late_tick_stops_it_and_it_never_goes_back() {
        let shown = play(5, 400, |i| if i == 40 { 30 } else { 1 });
        assert!(shown.windows(2).all(|w| w[1] >= w[0] - 1e-6), "{shown:?}");
        let now = f64::from(400 * 5) / 20.0;
        assert!(now - shown[399] < 2.0, "{} ticks behind", now - shown[399]);
    }
}
