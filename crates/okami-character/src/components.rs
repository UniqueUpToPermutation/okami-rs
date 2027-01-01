//! What a first person character is made of.

use okami_ecs::Component;
use okami_visual::glam::Vec2;
use serde::{Deserialize, Serialize};

/// A first person character, on an entity with a `KinematicBody` and a capsule
/// `Collider`, its feet at its origin: how it moves. Lengths are metres.
///
/// ```toml
/// [entity.FirstPerson]
/// speed = 8.0                # every way alike: there's no sprint
/// crouch_speed = 2.5
/// acceleration = 70.0        # towards the speed wanted, on the ground
/// deceleration = 60.0        # stopping, or slowing to a crouch
/// air_acceleration = 14.0    # in the air: some steering
/// jump_height = 1.1
/// jump_grace = 0.1           # seconds a jump still counts, off an edge or before landing
/// gravity = 22.0
/// standing_height = 1.8
/// crouching_height = 1.1
/// crouch_time = 0.15         # seconds, all the way down
/// eyes_below_top = 0.15
/// sensitivity = 0.2          # degrees turned per unit the mouse moves (its own, unaccelerated)
/// max_pitch = 89.0           # degrees up or down
/// frozen = false             # its player can't move or turn it (a cutscene: set by a behaviour)
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Component)]
#[serde(deny_unknown_fields, default)]
pub struct FirstPerson {
    pub speed: f32,
    pub crouch_speed: f32,
    pub acceleration: f32,
    pub deceleration: f32,
    pub air_acceleration: f32,
    pub jump_height: f32,
    pub jump_grace: f32,
    pub gravity: f32,
    pub standing_height: f32,
    pub crouching_height: f32,
    pub crouch_time: f32,
    pub eyes_below_top: f32,
    pub sensitivity: f32,
    pub max_pitch: f32,
    pub frozen: bool,
}

impl Default for FirstPerson {
    fn default() -> Self {
        Self {
            speed: 8.0,
            crouch_speed: 2.5,
            acceleration: 70.0,
            deceleration: 60.0,
            air_acceleration: 14.0,
            jump_height: 1.1,
            jump_grace: 0.1,
            gravity: 22.0,
            standing_height: 1.8,
            crouching_height: 1.1,
            crouch_time: 0.15,
            eyes_below_top: 0.15,
            sensitivity: 0.2,
            max_pitch: 89.0,
            frozen: false,
        }
    }
}

/// Where a [`FirstPerson`] looks from: on its child with the `Camera`, raised
/// and turned as the player looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirstPersonEyes {}

impl Component for FirstPersonEyes {}

/// What others see of a [`FirstPerson`]: on its child with the model, turned
/// about the vertical as the player looks (it faces −z unturned), squashed when
/// it crouches (so scale it evenly, by its x). Its own player doesn't see it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirstPersonBody {}

impl Component for FirstPersonBody {}

/// How a [`FirstPerson`] is going: made when it's first stepped.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FirstPersonState {
    /// Which way its player wants to go, from the way it looks (x: right, y:
    /// backwards), at most 1 long.
    pub wish: Vec2,
    /// Radians: about the vertical (anticlockwise from above; 0 looks along
    /// its entity's −z), and up.
    pub yaw: f32,
    pub pitch: f32,
    /// Asked for (held), whether or not it can now.
    pub crouch: bool,
    /// How tall it is now, between crouching and standing.
    pub height: f32,
    /// Seconds in which it can still jump, off the ground; none once it has.
    pub can_jump: f32,
    /// Seconds in which a jump asked for still counts.
    pub wants_jump: f32,
}

impl FirstPersonState {
    pub fn new(settings: &FirstPerson) -> Self {
        Self {
            wish: Vec2::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            crouch: false,
            height: settings.standing_height,
            can_jump: 0.0,
            wants_jump: 0.0,
        }
    }
}

impl Component for FirstPersonState {}

/// How far below (or above) its place a [`FirstPersonEyes`] still is after a
/// stair: the body steps up at once, the eyes over a moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StairStep(pub f32);

impl Component for StairStep {}
