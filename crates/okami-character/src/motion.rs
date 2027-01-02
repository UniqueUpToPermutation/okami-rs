//! How a character speeds up, jumps, falls and climbs stairs: the same for
//! every kind of character.

use okami_sim::KinematicMotion;
use okami_visual::glam::Vec2;

/// How quickly a character gets to the velocity it wants, m/s².
pub(crate) struct Push {
    pub acceleration: f32,
    pub deceleration: f32,
    pub air_acceleration: f32,
}

impl Push {
    /// The next velocity across, from `now` towards `wish`: quickly on the
    /// ground and a little in the air.
    pub fn across(&self, now: Vec2, wish: Vec2, grounded: bool, dt: f32) -> Vec2 {
        if grounded {
            // Slowing down has its own rate: to a stop, or to a crouch.
            let rate = if wish.length() < now.length() - 1e-3 { self.deceleration } else { self.acceleration };
            now.move_towards(wish, rate * dt)
        } else if wish == Vec2::ZERO {
            now // nothing to push against, and nothing asked
        } else {
            now.move_towards(wish, self.air_acceleration * dt)
        }
    }
}

/// How a character jumps and falls.
pub(crate) struct Leap {
    pub height: f32,
    /// Seconds a jump still counts, off an edge or before landing.
    pub grace: f32,
    pub gravity: f32,
}

impl Leap {
    /// The next velocity upwards: by a jump, else down by gravity. `can`:
    /// seconds in which it can still jump; `wants`: in which one asked for
    /// still counts.
    pub fn up(&self, can: &mut f32, wants: &mut f32, last: &KinematicMotion, dt: f32) -> f32 {
        // On the ground a moment longer than it is; going up it isn't.
        if last.grounded {
            *can = self.grace.max(f32::MIN_POSITIVE);
        }
        let up = if *wants > 0.0 && *can > 0.0 {
            (*wants, *can) = (0.0, 0.0);
            (2.0 * self.gravity * self.height).max(0.0).sqrt()
        } else if last.grounded {
            0.0
        } else {
            last.velocity.y - self.gravity * dt
        };
        *wants = (*wants - dt).max(0.0);
        if !last.grounded {
            *can = (*can - dt).max(0.0);
        }
        up
    }
}

/// Moved up or down this much more than it was going to, in a step: a stair.
const STAIR: f32 = 0.03;
/// The eyes never lag a stair by more than this.
const MOST_LAG: f32 = 0.5;
/// How fast they catch up: this much of the way a second, e-fold.
const CATCH_UP: f32 = 14.0;

/// How far the eyes (or the camera) lag after a step of `motion`, from `lag`.
pub(crate) fn stair_lag(lag: f32, last: Option<&KinematicMotion>, motion: Option<&KinematicMotion>, dt: f32) -> f32 {
    let mut lag = lag * (-CATCH_UP * dt).exp();
    if let (Some(last), Some(motion)) = (last, motion)
        && last.grounded
        && motion.grounded
        && motion.ground.is_none() // (an elevator carries the eyes too)
    {
        let extra = motion.moved.y - motion.velocity.y * dt;
        if extra.abs() > STAIR {
            lag = (lag - extra).clamp(-MOST_LAG, MOST_LAG);
        }
    }
    if lag.abs() < 1e-3 { 0.0 } else { lag }
}
