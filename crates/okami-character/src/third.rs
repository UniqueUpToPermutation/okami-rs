//! The **third person character** (docs/design/third-person.md §3): it turns to
//! where it goes and leans into it, or, while it strafes, keeps facing the way
//! the camera looks; the camera circles it, kept out of walls.
//!
//! ```text
//!  ui:   window ─ keys, mouse ─▶ ThirdPersonController ── signals ──┐
//!                                                                   ▼
//!  sim:  ThirdPersonWalk ─ BodyCommands ─▶ MoveKinematicBodies
//!          │ this step's facing, look          │ how far it went
//!          │                                   ▼
//!          └──────────────────────────▶ ThirdPersonLook ─▶ the body's and camera's Transform
//!                                              │           TreeValues: grounded, aim, aiming, turn
//!                                              ▼
//!                                       PlayTrees: the pose, by how the body really went
//! ```

use std::{
    collections::{BTreeMap, HashMap},
    f32::consts::{PI, TAU},
};

use okami_block::{Block, In, Io, Out, Outbox, Ports, Tag};
use okami_core::{InputEvent, Key, KeysHeld, MouseButton, PointerEvent, PointerEventKind, WindowEvent, WindowEventKind};
use okami_ecs::{Component, Entity, Parent, Query, Store, Value, WorldTransform};
use okami_engine::input::WINDOW_EVENTS;
use okami_geometry::{Convex, QueryContext, QueryFilter};
use okami_sim::{
    BODY_MOTIONS, BehaviourEnum, BehaviourValue, BodyCommands, BodyMotions, COLLISION_WORLD, Collider, Collision, KinematicBody, KinematicMotion,
    LAID, LaidOut, PLAYER_INPUT, PlayerSignals, SIGNALS, SIM_STEP, SceneCollision, SignalMail, SimStep, TreeValues,
};
use okami_visual::{
    Transform,
    glam::{Mat4, Quat, Vec2, Vec3},
};
use serde::{Deserialize, Serialize};

use crate::motion::{Leap, Push, stair_lag};

/// A third person character, on an entity with a `KinematicBody` and a capsule
/// `Collider`, its feet at its origin: how it moves. Lengths are metres.
///
/// ```toml
/// [entity.ThirdPerson]
/// run_speed = 5.0
/// walk_speed = 1.5           # Shift switches to walking, and back
/// strafe_speed = 3.0         # sideways and backwards, while it strafes
/// back_speed = 3.0
/// acceleration = 20.0        # a quarter of a second to a full run
/// deceleration = 25.0
/// air_acceleration = 6.0     # in the air: a little steering
/// turn_speed = 480.0         # degrees a second, at most
/// step_from = 60.0           # standing, strafing: looking further round than this, its feet step after
/// step_time = 0.8            # seconds they take
/// jump_height = 1.1
/// jump_grace = 0.1           # seconds a jump still counts, off an edge or before landing
/// gravity = 18.0
/// sensitivity = 0.2          # degrees the camera turns per unit the mouse moves
/// max_pitch = 70.0           # degrees up or down
/// frozen = false             # its player can't move or turn it (a cutscene: set by a behaviour)
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Component)]
#[serde(deny_unknown_fields, default)]
pub struct ThirdPerson {
    pub run_speed: f32,
    pub walk_speed: f32,
    pub strafe_speed: f32,
    pub back_speed: f32,
    pub acceleration: f32,
    pub deceleration: f32,
    pub air_acceleration: f32,
    pub turn_speed: f32,
    pub step_from: f32,
    pub step_time: f32,
    pub jump_height: f32,
    pub jump_grace: f32,
    pub gravity: f32,
    pub sensitivity: f32,
    pub max_pitch: f32,
    pub frozen: bool,
}

impl Default for ThirdPerson {
    fn default() -> Self {
        Self {
            run_speed: 5.0,
            walk_speed: 1.5,
            strafe_speed: 3.0,
            back_speed: 3.0,
            acceleration: 20.0,
            deceleration: 25.0,
            air_acceleration: 6.0,
            turn_speed: 480.0,
            step_from: 60.0,
            step_time: 0.8,
            jump_height: 1.1,
            jump_grace: 0.1,
            gravity: 18.0,
            sensitivity: 0.2,
            max_pitch: 70.0,
            frozen: false,
        }
    }
}

/// Follows the [`ThirdPerson`] it's a child of: on an entity with a `Camera`.
/// It looks past the character's shoulder, from further back or, while it
/// strafes, nearer; something solid in between brings it closer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Component)]
#[serde(deny_unknown_fields, default)]
pub struct ThirdPersonCamera {
    /// How high above its character's feet it circles, metres.
    pub height: f32,
    pub distance: f32,
    /// To the right of its character.
    pub shoulder: f32,
    /// The same two while it strafes.
    pub strafe_distance: f32,
    pub strafe_shoulder: f32,
    /// How near it goes to walls.
    pub radius: f32,
}

impl Default for ThirdPersonCamera {
    fn default() -> Self {
        Self { height: 1.55, distance: 3.4, shoulder: 0.25, strafe_distance: 2.1, strafe_shoulder: 0.5, radius: 0.2 }
    }
}

/// What's seen of a [`ThirdPerson`]: on its child with the model, which looks
/// along its +Z as glTF files' do. Turned as the character faces; with a
/// `TreePlayer`, its `TreeValues` are set: `grounded`; `rising`, m/s upwards in
/// the air; `aim`, how many degrees
/// to its right the camera looks, and `aiming`, 1 while it strafes; `turn`, 1
/// while its feet step round to the right, −1 to the left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThirdPersonBody {}

impl Component for ThirdPersonBody {}

/// How a [`ThirdPerson`] is going: made when it's first stepped. Angles are
/// radians about the vertical, anticlockwise from above; 0 is its entity's −z.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThirdPersonState {
    /// Which way its player wants to go, as the camera looks (x: right, y:
    /// backwards), at most 1 long.
    pub wish: Vec2,
    /// Where the camera looks, and how far up.
    pub yaw: f32,
    pub pitch: f32,
    /// Where the body faces.
    pub facing: f32,
    /// It walks rather than runs.
    pub walking: bool,
    /// It keeps facing where the camera looks.
    pub strafing: bool,
    /// Its feet are stepping round.
    pub stepping: Option<Stepping>,
    pub can_jump: f32,
    pub wants_jump: f32,
}

impl Component for ThirdPersonState {}

/// A turn on the spot.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stepping {
    /// Where it faced.
    pub from: f32,
    /// Since it began, 0 to 1.
    pub done: f32,
    pub right: bool,
}

/// How a [`ThirdPersonCamera`] is: what it does over more than one step.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraRig {
    /// How far below (or above) its place it still is after a stair.
    pub lag: f32,
    /// 0: as its character goes freely; 1: as it strafes.
    pub strafing: f32,
    /// How far from its character it is.
    pub reach: f32,
}

impl Component for CameraRig {}

/// What a [`ThirdPerson`]'s player tells it. Whatever says these moves it: a
/// gamepad's controller, a behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum)]
pub enum ThirdPersonSignal {
    /// Go this way from now on, as the camera looks: x right, z backwards; or
    /// nowhere (zero).
    Move,
    /// Turn the camera by this much: x right, y down, in the mouse's units
    /// ([`ThirdPerson::sensitivity`]).
    Look,
    /// Jump.
    Jump,
    /// Walk from now on (true), or run (false); nothing said: the other of the two.
    Walk,
    /// Face where the camera looks from now on (true), or where it goes.
    Strafe,
}

/// WASD or the arrows go, the mouse turns the camera, Space jumps, Shift switches
/// between running and walking, the right mouse button held strafes.
#[derive(Ports, Default)]
pub struct ThirdPersonController {
    #[input(requests = WINDOW_EVENTS)]
    pub events: In<Vec<InputEvent>>,
    #[outbox(requests = SIGNALS)]
    pub signals: Outbox<SignalMail>,
    held: KeysHeld,
    go: Vec2,
    strafes: bool,
}

impl okami_engine::Controller for ThirdPersonController {
    type Controls = ThirdPerson;
}

#[okami_block::block]
impl Block for ThirdPersonController {
    fn process(&mut self, io: &Io) {
        let send = |signal: ThirdPersonSignal, value| io.send(self.signals, SignalMail::from_controller::<Self>(signal, value));
        let mut look = Vec2::ZERO;
        for event in io.read(self.events).iter() {
            self.held.hear(event);
            let x = self.held.axis(&[Key::KeyA, Key::ArrowLeft], &[Key::KeyD, Key::ArrowRight]);
            let z = self.held.axis(&[Key::KeyW, Key::ArrowUp], &[Key::KeyS, Key::ArrowDown]);
            let go = Vec2::new(x, z).normalize_or_zero();
            if std::mem::replace(&mut self.go, go) != go {
                send(ThirdPersonSignal::Move, BehaviourValue::Vec3(Vec3::new(go.x, 0.0, go.y)));
            }
            let strafes = match event {
                InputEvent::Pointer(PointerEvent { kind: PointerEventKind::Motion { dx, dy }, .. }) => {
                    look += Vec2::new(*dx, *dy);
                    continue;
                }
                InputEvent::Pointer(PointerEvent { kind: PointerEventKind::Button { button: MouseButton::Right, pressed }, .. }) => *pressed,
                // (Let go elsewhere, it isn't heard.)
                InputEvent::Window(WindowEvent { kind: WindowEventKind::Focused(false), .. }) => false,
                InputEvent::Key(key) if key.pressed && !key.repeat => {
                    match key.key {
                        Key::Space => send(ThirdPersonSignal::Jump, BehaviourValue::None),
                        Key::ShiftLeft | Key::ShiftRight => send(ThirdPersonSignal::Walk, BehaviourValue::None),
                        _ => {}
                    }
                    continue;
                }
                _ => continue,
            };
            if std::mem::replace(&mut self.strafes, strafes) != strafes {
                send(ThirdPersonSignal::Strafe, BehaviourValue::Bool(strafes));
            }
        }
        // All the mouse moved in this step, once.
        if look != Vec2::ZERO {
            send(ThirdPersonSignal::Look, BehaviourValue::Vec3(look.extend(0.0)));
        }
    }
}

/// How the characters are after this step's input, for the blocks after it
/// (in the world only at the end of the step).
#[derive(Debug, Clone, Default)]
pub struct Faced(HashMap<Entity, ThirdPersonState>);

const FACED: Tag<Faced> = Tag::named("okami_character::faced");

type Characters = Query<(ThirdPerson, KinematicBody, Option<WorldTransform>, Option<KinematicMotion>, Option<ThirdPersonState>)>;

/// `angle` as it's nearest to none at all.
fn wrapped(angle: f32) -> f32 {
    (angle + PI).rem_euclid(TAU) - PI
}

/// The way `yaw` looks, over the ground (x, z).
fn ahead(yaw: f32) -> Vec2 {
    Vec2::new(-yaw.sin(), -yaw.cos())
}

/// What a character's player did in a step.
fn hear(settings: &ThirdPerson, state: &mut ThirdPersonState, signal: ThirdPersonSignal, value: &BehaviourValue<Entity>) {
    match (signal, value) {
        // (What's held is still heard: a key let go meanwhile is let go after.)
        (ThirdPersonSignal::Look | ThirdPersonSignal::Jump, _) if settings.frozen => {}
        (ThirdPersonSignal::Move, BehaviourValue::Vec3(to)) => state.wish = Vec2::new(to.x, to.z).clamp_length_max(1.0),
        (ThirdPersonSignal::Look, BehaviourValue::Vec3(by)) if by.is_finite() => {
            let by = by.truncate() * settings.sensitivity.to_radians();
            let limit = settings.max_pitch.to_radians().abs();
            state.yaw = (state.yaw - by.x).rem_euclid(TAU);
            state.pitch = (state.pitch - by.y).clamp(-limit, limit);
        }
        (ThirdPersonSignal::Jump, _) => state.wants_jump = settings.jump_grace.max(f32::MIN_POSITIVE),
        (ThirdPersonSignal::Walk, BehaviourValue::Bool(on)) => state.walking = *on,
        (ThirdPersonSignal::Walk, _) => state.walking = !state.walking,
        (ThirdPersonSignal::Strafe, BehaviourValue::Bool(on)) => state.strafing = *on,
        _ => {}
    }
}

/// How fast it goes `way` (from the way it faces: x right, y backwards),
/// strafing: between its speeds ahead, sideways and back.
fn strafe_speed(settings: &ThirdPerson, way: Vec2) -> f32 {
    let along = if way.y > 0.0 { settings.back_speed } else { settings.run_speed };
    let (x, y) = (way.x / settings.strafe_speed.max(1e-3), way.y / along.max(1e-3));
    (x * x + y * y).sqrt().recip()
}

/// `facing`, turned towards `to` for a step: nearly there, slower, so that it
/// doesn't stop short.
fn turned(settings: &ThirdPerson, facing: f32, to: f32, dt: f32) -> f32 {
    let (left, most) = (wrapped(to - facing), settings.turn_speed.to_radians().abs() * dt);
    (facing + (left * (1.0 - (-14.0 * dt).exp())).clamp(-most, most)).rem_euclid(TAU)
}

/// It goes where an animation's keys put it: it faces the way they turn it.
fn led(settings: &ThirdPerson, state: &mut ThirdPersonState, dt: f32) {
    state.facing = turned(settings, state.facing, 0.0, dt);
    (state.stepping, state.wants_jump) = (None, 0.0);
}

/// Turns it by its `state` and says the velocity it wants over the ground, both
/// from the way its entity was placed.
fn steer(settings: &ThirdPerson, state: &mut ThirdPersonState, grounded: bool, dt: f32) -> Vec2 {
    let wish = if settings.frozen { Vec2::ZERO } else { state.wish };
    let slowest = if state.walking { settings.walk_speed } else { f32::INFINITY };
    let way = wish.normalize_or_zero();
    let to = Vec2::from_angle(-state.yaw).rotate(way);
    let moves = way != Vec2::ZERO;
    let turn = |facing: f32, to: f32| turned(settings, facing, to, dt);
    if moves || !state.strafing || !grounded {
        state.stepping = None;
    }
    if state.strafing {
        if moves {
            state.facing = turn(state.facing, state.yaw);
        } else if grounded && !settings.frozen {
            step_round(settings, state, dt);
        }
        return if moves { to * strafe_speed(settings, way).min(slowest) * wish.length() } else { Vec2::ZERO };
    }
    let speed = settings.run_speed.min(slowest) * wish.length();
    if !grounded || !moves {
        return to * speed;
    }
    // It goes where it faces, so it runs round a corner, and turns before it runs back.
    let towards = (-to.x).atan2(-to.y);
    state.facing = turn(state.facing, towards);
    let off = wrapped(towards - state.facing);
    ahead(state.facing) * speed * off.cos().max(0.0)
}

/// Standing and strafing: the feet stay until it looks too far round, then step after it.
fn step_round(settings: &ThirdPerson, state: &mut ThirdPersonState, dt: f32) {
    let off = wrapped(state.yaw - state.facing);
    match &mut state.stepping {
        None if off.abs() > settings.step_from.to_radians() => {
            state.stepping = Some(Stepping { from: state.facing, done: 0.0, right: off < 0.0 });
        }
        None => {}
        Some(step) => {
            step.done += dt / settings.step_time.max(1e-3);
            // (Where it looks now, going on the way it began.)
            let round = if step.right { -(step.from - state.yaw).rem_euclid(TAU) } else { (state.yaw - step.from).rem_euclid(TAU) };
            if round.abs() > 1.5 * PI {
                // Looked back past where it began: no way to go on.
                state.stepping = None;
                return;
            }
            state.facing = (step.from + round * step.done.min(1.0)).rem_euclid(TAU);
            if step.done >= 1.0 {
                state.stepping = None;
            }
        }
    }
}

/// Every [`ThirdPerson`] moved by its player's signals: running, walking,
/// strafing, turning, jumping, falling. The kinematic body solver does the
/// rest: walls, stairs, slopes, elevators.
#[derive(Ports, Default)]
pub struct ThirdPersonWalk {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    /// What the players said ([`ThirdPersonSignal`]).
    #[input(requests = PLAYER_INPUT)]
    pub input: In<PlayerSignals>,
    #[input]
    pub characters: In<Characters>,
    /// Velocity changes, to the solver (this step's move).
    /// Those an animation moves now.
    #[input(requests = LAID)]
    pub laid: In<LaidOut>,
    #[output]
    pub commands: Out<BodyCommands>,
    #[output]
    pub states: Out<Store<ThirdPersonState>>,
    #[output(provides = FACED)]
    pub faced: Out<Faced>,
}

#[okami_block::block]
impl Block for ThirdPersonWalk {
    fn process(&mut self, io: &Io) {
        let dt = io.read(self.step).dt;
        let (input, characters, laid) = (io.read(self.input), io.read(self.characters), io.read(self.laid));
        let (mut commands, mut states, mut faced) = (io.write(self.commands), io.write(self.states), io.write(self.faced));
        faced.0.clear();
        let still = KinematicMotion::default();
        for (entity, (settings, body, world, last, before)) in characters.view().iter() {
            let mut state = before.copied().unwrap_or_default();
            for (signal, value) in input.heard_by::<ThirdPersonSignal>(entity) {
                hear(settings, &mut state, signal, value);
            }
            if laid.place(entity).is_some() {
                led(settings, &mut state, dt);
                if before != Some(&state) {
                    states.set(entity, state);
                }
                // (Not aiming, whatever's held.)
                faced.0.insert(entity, ThirdPersonState { strafing: false, ..state });
                continue;
            }
            let last = last.unwrap_or(&still);
            let wish = steer(settings, &mut state, last.grounded, dt);
            // From the way its entity was placed to the world's (not placed until the end of its first step).
            let placed = world.map_or(Quat::IDENTITY, |w| w.matrix().to_scale_rotation_translation().1);
            let wish = placed * Vec3::new(wish.x, 0.0, wish.y);
            let push = Push {
                acceleration: settings.acceleration,
                deceleration: settings.deceleration,
                air_acceleration: settings.air_acceleration,
            };
            let across = push.across(Vec2::new(last.velocity.x, last.velocity.z), Vec2::new(wish.x, wish.z), last.grounded, dt);
            let leap = Leap { height: settings.jump_height, grace: settings.jump_grace, gravity: settings.gravity };
            let up = leap.up(&mut state.can_jump, &mut state.wants_jump, last, dt);
            commands.add_velocity(entity, Vec3::new(across.x, up, across.y) - body.velocity);
            if before != Some(&state) {
                states.set(entity, state);
            }
            faced.0.insert(entity, state);
        }
    }
}

/// How fast a camera that had come closer goes back, m/s.
const BACK_OFF: f32 = 5.0;
/// Seconds it takes to go over the shoulder, and back.
const OVER_SHOULDER: f32 = 0.2;
/// As far round as it turns its head and chest, degrees.
const MOST_AIM: f32 = 85.0;

/// How far a ball of `radius` goes from `from` by `motion` before it meets
/// something, 0 to 1 of it.
fn clear_way(scene: &SceneCollision<'_>, from: Vec3, motion: Vec3, radius: f32, cx: &mut QueryContext) -> f32 {
    let Some(ball) = (Convex::Sphere { radius }).placed(Mat4::from_translation(from)) else { return 1.0 };
    scene.within().shape_cast(&ball, motion, 1.0, cx).map_or(1.0, |hit| hit.t.clamp(0.0, 1.0))
}

type Cameras = Query<(ThirdPersonCamera, Parent, Transform, Option<CameraRig>)>;
type Bodies = Query<(ThirdPersonBody, Parent, Transform, Option<TreeValues>)>;
type Followed = Query<(ThirdPerson, Collider, WorldTransform, Option<KinematicMotion>)>;

/// Each [`ThirdPerson`]'s body and camera where this step's input and move put
/// them, with no step's delay, and its tree told how it goes.
#[derive(Ports, Default)]
pub struct ThirdPersonLook {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input(requests = FACED)]
    pub faced: In<Faced>,
    /// (So it runs after the bodies have moved.)
    #[input(requests = BODY_MOTIONS)]
    pub moved: In<BodyMotions>,
    #[input(requests = COLLISION_WORLD)]
    pub collision: In<Collision>,
    #[input]
    pub characters: In<Followed>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub cameras: In<Cameras>,
    #[input]
    pub bodies: In<Bodies>,
    #[output]
    pub transforms: Out<Store<Transform>>,
    #[output]
    pub rigs: Out<Store<CameraRig>>,
    #[output]
    pub values: Out<Store<TreeValues>>,
    /// The stacks of the cameras' casts, kept: nothing allocates once they've grown.
    #[state]
    asking: QueryContext,
}

/// What a tree is told: see [`ThirdPersonBody`].
fn tree_values(state: &ThirdPersonState, motion: &KinematicMotion) -> [(&'static str, Value); 5] {
    let aim = if state.strafing { -wrapped(state.yaw - state.facing).to_degrees() } else { 0.0 };
    let turn = state.stepping.map_or(0.0, |step| if step.right { 1.0 } else { -1.0 });
    [
        ("grounded", Value::bool(motion.grounded)),
        ("rising", Value::number(if motion.grounded { 0.0 } else { motion.velocity.y })),
        ("aim", Value::number(aim.clamp(-MOST_AIM, MOST_AIM))),
        ("aiming", Value::number(f32::from(state.strafing))),
        ("turn", Value::number(turn)),
    ]
}

#[okami_block::block]
impl Block for ThirdPersonLook {
    fn process(&mut self, io: &Io) {
        let dt = io.read(self.step).dt;
        let (faced, moved, collision) = (io.read(self.faced), io.read(self.moved), io.read(self.collision));
        let (characters, parents) = (io.read(self.characters), io.read(self.parents));
        let (characters, parents) = (characters.view(), parents.view());
        let (mut transforms, mut rigs, mut values) = (io.write(self.transforms), io.write(self.rigs), io.write(self.values));

        let standing = KinematicMotion { grounded: true, ..Default::default() };
        for (entity, (_, parent, transform, set)) in io.read(self.bodies).view().iter() {
            let Some(state) = faced.0.get(&parent.get()) else { continue };
            // (The model looks along its +Z.)
            let to = transform.with_rotation(Quat::from_rotation_y(state.facing + PI));
            if to != *transform {
                transforms.set(entity, to);
            }
            let told = tree_values(state, moved.0.get(&parent.get()).unwrap_or(&standing));
            let as_told = |set: &TreeValues| told.iter().all(|(name, value)| set.0.get(*name) == Some(value));
            if !set.is_some_and(as_told) {
                let mut all: BTreeMap<String, Value> = set.map(|s| s.0.clone()).unwrap_or_default();
                all.extend(told.map(|(name, value)| (name.to_owned(), value)));
                values.set(entity, TreeValues(all));
            }
        }

        for (entity, (camera, parent, transform, rig)) in io.read(self.cameras).view().iter() {
            let parent = parent.get();
            let (Some(state), Some((_, collider, world, last))) = (faced.0.get(&parent), characters.get(parent)) else { continue };
            let motion = moved.0.get(&parent);
            let mut now = rig.copied().unwrap_or(CameraRig { lag: 0.0, strafing: 0.0, reach: camera.distance });
            now.lag = stair_lag(now.lag, last, motion, dt);
            now.strafing = (now.strafing + if state.strafing { dt } else { -dt } / OVER_SHOULDER).clamp(0.0, 1.0);
            let over = now.strafing * now.strafing * (3.0 - 2.0 * now.strafing);
            let distance = camera.distance + (camera.strafe_distance - camera.distance) * over;
            let shoulder = camera.shoulder + (camera.strafe_shoulder - camera.shoulder) * over;

            // Out to the shoulder, then back: as far as a ball gets.
            let (_, placed, at) = world.matrix().to_scale_rotation_translation();
            let at = at + motion.map_or(Vec3::ZERO, |m| m.moved);
            let scene = collision.in_scene(parents.scene_of(parent));
            self.asking.filter = QueryFilter { layers: collider.layers.bits(), mask: collider.hits().bits(), exclude: Some(parent.to_bits()) };
            let mut way = |from: Vec3, by: Vec3| clear_way(&scene, at + placed * from, placed * by, camera.radius, &mut self.asking);
            let middle = Vec3::Y * (camera.height + now.lag);
            let side = Quat::from_rotation_y(state.yaw) * Vec3::X * shoulder;
            let pivot = middle + side * way(middle, side);
            let rotation = Quat::from_rotation_y(state.yaw) * Quat::from_rotation_x(state.pitch);
            let back = rotation * Vec3::Z * distance;
            // Closer at once, and back again smoothly.
            now.reach = (way(pivot, back) * distance).min(now.reach.max(0.0) + BACK_OFF * dt);
            if rig != Some(&now) {
                rigs.set(entity, now);
            }
            let to = Transform { translation: pivot + rotation * Vec3::Z * now.reach, rotation, ..*transform };
            if to != *transform {
                transforms.set(entity, to);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;
    const LEFT: Vec2 = Vec2::new(-1.0, 0.0);
    const BACK: Vec2 = Vec2::new(0.0, 1.0);

    fn degrees(state: &ThirdPersonState) -> f32 {
        wrapped(state.facing).to_degrees()
    }

    #[test]
    fn it_runs_where_it_faces_and_turns_before_it_runs_back() {
        let settings = ThirdPerson::default();
        let mut state = ThirdPersonState { wish: LEFT, yaw: PI / 2.0, ..Default::default() };
        // The camera looks along −x: its left is +z, behind.
        let first = steer(&settings, &mut state, true, DT);
        assert_eq!(first, Vec2::ZERO, "it turns first");
        assert!((degrees(&state).abs() - 8.0).abs() < 1e-3, "480° a second: {}", degrees(&state));
        let after = (0..60).map(|_| steer(&settings, &mut state, true, DT)).last().unwrap();
        assert!(after.distance(Vec2::new(0.0, 5.0)) < 1e-2, "{after}");
        assert!((degrees(&state).abs() - 180.0).abs() < 0.1);
        state.walking = true;
        assert!((steer(&settings, &mut state, true, DT).length() - 1.5).abs() < 1e-3);
    }

    #[test]
    fn strafing_it_faces_where_the_camera_looks_at_the_speed_for_that_way() {
        let settings = ThirdPerson::default();
        let mut state = ThirdPersonState { wish: LEFT, strafing: true, ..Default::default() };
        assert!(steer(&settings, &mut state, true, DT).distance(LEFT * 3.0) < 1e-4);
        assert_eq!(degrees(&state), 0.0);
        state.wish = -BACK;
        assert!(steer(&settings, &mut state, true, DT).distance(-BACK * 5.0) < 1e-4);
        state.wish = BACK;
        assert!(steer(&settings, &mut state, true, DT).distance(BACK * 3.0) < 1e-4);
    }

    #[test]
    fn standing_its_feet_stay_until_it_looks_too_far_round() {
        let settings = ThirdPerson::default();
        let mut state = ThirdPersonState { strafing: true, yaw: 50f32.to_radians(), ..Default::default() };
        (0..30).for_each(|_| _ = steer(&settings, &mut state, true, DT));
        assert_eq!((degrees(&state), state.stepping), (0.0, None));
        let standing = KinematicMotion { grounded: true, ..Default::default() };
        let [_, _, (_, aim), _, (_, turn)] = tree_values(&state, &standing);
        assert!((aim.as_slice()[0] + 50.0).abs() < 1e-3 && turn == Value::number(0.0), "to its left: {aim:?}");

        state.yaw = 80f32.to_radians();
        steer(&settings, &mut state, true, DT);
        assert_eq!(tree_values(&state, &standing)[4].1, Value::number(-1.0));
        (0..24).for_each(|_| _ = steer(&settings, &mut state, true, DT));
        assert!((degrees(&state) - 40.0).abs() < 1.0, "half way round: {}", degrees(&state));
        (0..26).for_each(|_| _ = steer(&settings, &mut state, true, DT));
        assert!((degrees(&state) - 80.0).abs() < 1e-3);
        assert_eq!(state.stepping, None);
        // To the right, over the back.
        state.yaw = -170f32.to_radians();
        (0..60).for_each(|_| _ = steer(&settings, &mut state, true, DT));
        assert!((degrees(&state) + 170.0).abs() < 1e-2, "{}", degrees(&state));
    }

    #[test]
    fn led_by_an_animation_it_faces_the_way_its_keys_turn_it() {
        let settings = ThirdPerson::default();
        let mut state = ThirdPersonState { facing: 2.0, wants_jump: 0.1, wish: LEFT, ..Default::default() };
        (0..60).for_each(|_| led(&settings, &mut state, DT));
        assert!(degrees(&state).abs() < 0.1, "{}", degrees(&state));
        assert_eq!((state.wants_jump, state.wish), (0.0, LEFT), "what's held is still held after");
    }

    #[test]
    fn shift_switches_and_a_frozen_one_stays() {
        let mut settings = ThirdPerson::default();
        let mut state = ThirdPersonState::default();
        hear(&settings, &mut state, ThirdPersonSignal::Walk, &BehaviourValue::None);
        assert!(state.walking);
        hear(&settings, &mut state, ThirdPersonSignal::Walk, &BehaviourValue::None);
        assert!(!state.walking);
        settings.frozen = true;
        hear(&settings, &mut state, ThirdPersonSignal::Move, &BehaviourValue::Vec3(Vec3::X));
        hear(&settings, &mut state, ThirdPersonSignal::Look, &BehaviourValue::Vec3(Vec3::X * 90.0));
        assert_eq!(steer(&settings, &mut state, true, DT), Vec2::ZERO);
        assert_eq!((state.yaw, state.facing), (0.0, 0.0));
    }
}
