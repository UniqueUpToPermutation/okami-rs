//! Moving and looking: what the player says becomes the body's velocity and
//! height ([`FirstPersonWalk`]), and once the bodies have moved, where its eyes
//! and its model are ([`FirstPersonLook`]).

use std::{collections::HashMap, f32::consts::TAU};

use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Entity, Parent, Query, Store, WorldTransform};
use okami_geometry::{Convex, QueryContext, QueryFilter};
use okami_sim::{
    BODY_MOTIONS, BehaviourValue, BodyCommands, BodyMotions, COLLISION_WORLD, Collider, ColliderShape, Collision, KinematicBody, KinematicMotion,
    PLAYER_INPUT, PlayerSignals, SIM_STEP, SceneCollision, SimStep,
};
use okami_visual::{
    Transform,
    glam::{Mat4, Quat, Vec2, Vec3},
};

use crate::{FirstPerson, FirstPersonBody, FirstPersonEyes, FirstPersonSignal, FirstPersonState, StairStep};

/// How the characters are after this step's input, for the blocks after it
/// (in the world only at the end of the step).
#[derive(Debug, Clone, Default)]
pub struct Looks(HashMap<Entity, (FirstPerson, FirstPersonState)>);

const LOOKS: Tag<Looks> = Tag::named("okami_character::looks");

type Characters =
    Query<(FirstPerson, KinematicBody, Collider, Option<WorldTransform>, Option<KinematicMotion>, Option<FirstPersonState>)>;

type Eyes = Query<(FirstPersonEyes, Parent, Transform, Option<StairStep>)>;

/// What a character's player did in a step.
fn hear(settings: &FirstPerson, state: &mut FirstPersonState, signal: FirstPersonSignal, value: &BehaviourValue<Entity>) {
    match (signal, value) {
        // (What's held is still heard: a key let go meanwhile is let go after.)
        (FirstPersonSignal::Look | FirstPersonSignal::Jump, _) if settings.frozen => {}
        (FirstPersonSignal::Move, BehaviourValue::Vec3(to)) => state.wish = Vec2::new(to.x, to.z).clamp_length_max(1.0),
        (FirstPersonSignal::Look, BehaviourValue::Vec3(by)) if by.is_finite() => {
            let by = by.truncate() * settings.sensitivity.to_radians();
            let limit = settings.max_pitch.to_radians().abs();
            state.yaw = (state.yaw - by.x).rem_euclid(TAU);
            state.pitch = (state.pitch - by.y).clamp(-limit, limit);
        }
        (FirstPersonSignal::Jump, _) => state.wants_jump = settings.jump_grace.max(f32::MIN_POSITIVE),
        (FirstPersonSignal::Crouch, BehaviourValue::Bool(on)) => state.crouch = *on,
        _ => {}
    }
}

/// How fast it goes now, if it goes: slower crouched, and until it's up again; not at all frozen.
fn speed(settings: &FirstPerson, state: &FirstPersonState) -> f32 {
    if settings.frozen {
        0.0
    } else if state.crouch || state.height < settings.standing_height - 1e-3 {
        settings.crouch_speed
    } else {
        settings.speed
    }
}

/// Its next velocity from its last motion: across towards `wish` (in the
/// world, x and z, its speed in it), quickly on the ground and a little in the
/// air; up by a jump, else down by gravity. Uses up what `state` has of a jump.
fn walk(settings: &FirstPerson, state: &mut FirstPersonState, last: &KinematicMotion, wish: Vec2, dt: f32) -> Vec3 {
    let now = Vec2::new(last.velocity.x, last.velocity.z);
    let across = if last.grounded {
        // Slowing down has its own rate: to a stop, or to a crouch.
        let rate = if wish.length() < now.length() - 1e-3 { settings.deceleration } else { settings.acceleration };
        now.move_towards(wish, rate * dt)
    } else if wish == Vec2::ZERO {
        now // nothing to push against, and nothing asked
    } else {
        now.move_towards(wish, settings.air_acceleration * dt)
    };
    // On the ground a moment longer than it is; going up it isn't.
    if last.grounded {
        state.can_jump = settings.jump_grace.max(f32::MIN_POSITIVE);
    }
    let up = if state.wants_jump > 0.0 && state.can_jump > 0.0 {
        (state.wants_jump, state.can_jump) = (0.0, 0.0);
        (2.0 * settings.gravity * settings.jump_height).max(0.0).sqrt()
    } else if last.grounded {
        0.0
    } else {
        last.velocity.y - settings.gravity * dt
    };
    state.wants_jump = (state.wants_jump - dt).max(0.0);
    if !last.grounded {
        state.can_jump = (state.can_jump - dt).max(0.0);
    }
    Vec3::new(across.x, up, across.y)
}

/// Its height a step on: towards crouching or standing, up only where there's
/// `room` to stand.
fn next_height(settings: &FirstPerson, state: &FirstPersonState, room: impl FnOnce() -> bool, dt: f32) -> f32 {
    let (low, high) = (settings.crouching_height, settings.standing_height);
    let to = if state.crouch { low } else { high };
    if to > state.height && !room() {
        return state.height;
    }
    let most = if settings.crouch_time > 0.0 { (high - low).abs() * dt / settings.crouch_time } else { f32::INFINITY };
    state.height + (to - state.height).clamp(-most, most)
}

/// The capsule of one `height` tall, its feet at its entity's origin; `None`:
/// not a capsule, which stays as it is.
fn sized(collider: &Collider, height: f32) -> Option<Collider> {
    let ColliderShape::Capsule { radius, .. } = collider.shape else { return None };
    let shape = ColliderShape::Capsule { radius, half_height: (height / 2.0 - radius).max(0.0) };
    Some(Collider { shape, offset: Vec3::new(collider.offset.x, height / 2.0, collider.offset.z), ..collider.clone() })
}

/// Whether nothing solid is where it would be if it stood up from `height`: a
/// slimmer capsule, from inside what it takes up now to just over its head then.
fn has_room(scene: &SceneCollision<'_>, entity: Entity, at: Mat4, collider: &Collider, height: f32, standing: f32) -> bool {
    let ColliderShape::Capsule { radius, .. } = collider.shape else { return true };
    let slim = (radius - 0.02).max(0.01);
    let (bottom, top) = ((height - 2.0 * radius).max(0.1), standing + 0.02);
    let shape = Convex::Capsule { radius: slim, half_height: ((top - bottom) / 2.0 - slim).max(0.0) };
    let middle = Vec3::new(collider.offset.x, (top + bottom) / 2.0, collider.offset.z);
    let Some(placed) = shape.placed(at * Mat4::from_translation(middle)) else { return true };
    let filter = QueryFilter { layers: collider.layers.bits(), mask: collider.hits().bits(), exclude: Some(entity.to_bits()) };
    !scene.within().any_overlap(&placed, &mut QueryContext::new(filter))
}

/// Every [`FirstPerson`] moved by its player's signals: running,
/// crouching, jumping, falling, looking around. The kinematic body solver does
/// the rest: walls, stairs, slopes, elevators.
#[derive(Ports, Default)]
pub struct FirstPersonWalk {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    /// What the players said ([`FirstPersonSignal`]).
    #[input(requests = PLAYER_INPUT)]
    pub input: In<PlayerSignals>,
    #[input(requests = COLLISION_WORLD)]
    pub collision: In<Collision>,
    #[input]
    pub characters: In<Characters>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    /// Velocity changes, to the solver (this step's move).
    #[output]
    pub commands: Out<BodyCommands>,
    #[output]
    pub colliders: Out<Store<Collider>>,
    #[output]
    pub states: Out<Store<FirstPersonState>>,
    #[output(provides = LOOKS)]
    pub looks: Out<Looks>,
}

#[okami_block::block]
impl Block for FirstPersonWalk {
    fn process(&mut self, io: &Io) {
        let dt = io.read(self.step).dt;
        let (input, collision) = (io.read(self.input), io.read(self.collision));
        let (characters, parents) = (io.read(self.characters), io.read(self.parents));
        let parents = parents.view();
        let (mut commands, mut colliders, mut states) = (io.write(self.commands), io.write(self.colliders), io.write(self.states));
        let mut looks = io.write(self.looks);
        looks.0.clear();
        let still = KinematicMotion::default();
        for (entity, (settings, body, collider, world, last, before)) in characters.view().iter() {
            let mut state = before.copied().unwrap_or_else(|| FirstPersonState::new(settings));
            for (signal, value) in input.heard_by::<FirstPersonSignal>(entity) {
                hear(settings, &mut state, signal, value);
            }
            // (Not placed until the end of its first step.)
            let at = world.map_or(Mat4::IDENTITY, |w| w.matrix());
            let scene = collision.in_scene(parents.scene_of(entity));
            let room = || has_room(&scene, entity, at, collider, state.height, settings.standing_height);
            state.height = next_height(settings, &state, room, dt);
            if let Some(sized) = sized(collider, state.height).filter(|sized| sized != collider) {
                colliders.set(entity, sized);
            }

            // Which way it's asked to go, in the world: from the way it looks,
            // and the way its entity was placed.
            let (_, placed, _) = at.to_scale_rotation_translation();
            let ahead = placed * Quat::from_rotation_y(state.yaw) * Vec3::new(state.wish.x, 0.0, state.wish.y);
            let wish = Vec2::new(ahead.x, ahead.z) * speed(settings, &state);
            let velocity = walk(settings, &mut state, last.unwrap_or(&still), wish, dt);
            commands.add_velocity(entity, velocity - body.velocity);
            if before != Some(&state) {
                states.set(entity, state);
            }
            looks.0.insert(entity, (*settings, state));
        }
    }
}

/// Moved up or down this much more than it was going to, in a step: a stair.
const STAIR: f32 = 0.03;
/// The eyes never lag a stair by more than this.
const MOST_LAG: f32 = 0.5;
/// How fast they catch up: this much of the way a second, e-fold.
const CATCH_UP: f32 = 14.0;

/// How far the eyes lag after a step of `motion`, from `lag`.
fn stair_lag(lag: f32, last: Option<&KinematicMotion>, motion: Option<&KinematicMotion>, dt: f32) -> f32 {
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

/// Each [`FirstPerson`]'s eyes and body where this step's input and move put
/// them, with no step's delay: the eyes at its height, turned as it looks, and
/// smoothly up stairs; the body turned with them.
#[derive(Ports, Default)]
pub struct FirstPersonLook {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input(requests = LOOKS)]
    pub looks: In<Looks>,
    /// (So it runs after the bodies have moved.)
    #[input(requests = BODY_MOTIONS)]
    pub moved: In<BodyMotions>,
    #[input]
    pub last: In<Query<(FirstPerson, KinematicMotion)>>,
    #[input]
    pub eyes: In<Eyes>,
    #[input]
    pub bodies: In<Query<(FirstPersonBody, Parent, Transform)>>,
    #[output]
    pub transforms: Out<Store<Transform>>,
    #[output]
    pub stairs: Out<Store<StairStep>>,
}

#[okami_block::block]
impl Block for FirstPersonLook {
    fn process(&mut self, io: &Io) {
        let dt = io.read(self.step).dt;
        let (looks, moved, last) = (io.read(self.looks), io.read(self.moved), io.read(self.last));
        let last = last.view();
        let mut transforms = io.write(self.transforms);
        let mut stairs = io.write(self.stairs);
        for (entity, (_, parent, transform, stair)) in io.read(self.eyes).view().iter() {
            let parent = parent.get();
            let Some((settings, state)) = looks.0.get(&parent) else { continue };
            let before = stair.copied().unwrap_or_default();
            let lag = StairStep(stair_lag(before.0, last.get(parent).map(|(_, m)| m), moved.0.get(&parent), dt));
            if lag != before {
                stairs.set(entity, lag);
            }
            let y = state.height - settings.eyes_below_top + lag.0;
            let translation = Vec3::new(transform.translation.x, y, transform.translation.z);
            let rotation = Quat::from_rotation_y(state.yaw) * Quat::from_rotation_x(state.pitch);
            let to = Transform { translation, rotation, ..*transform };
            if to != *transform {
                transforms.set(entity, to);
            }
        }
        for (entity, (_, parent, transform)) in io.read(self.bodies).view().iter() {
            let Some((settings, state)) = looks.0.get(&parent.get()) else { continue };
            let squash = state.height / settings.standing_height.max(0.01);
            let scale = Vec3::new(transform.scale.x, transform.scale.x * squash, transform.scale.z);
            let to = Transform { rotation: Quat::from_rotation_y(state.yaw), scale, ..*transform };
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

    fn ground(velocity: Vec3) -> KinematicMotion {
        KinematicMotion { velocity, grounded: true, ..KinematicMotion::default() }
    }

    fn air(velocity: Vec3) -> KinematicMotion {
        KinematicMotion { velocity, ..KinematicMotion::default() }
    }

    fn new() -> (FirstPerson, FirstPersonState) {
        let settings = FirstPerson::default();
        (settings, FirstPersonState::new(&settings))
    }

    #[test]
    fn it_starts_and_stops_quickly_and_steers_a_little_in_the_air() {
        let (settings, mut state) = new();
        let wish = Vec2::new(5.0, 0.0);
        let v = walk(&settings, &mut state, &ground(Vec3::ZERO), wish, 0.05);
        assert!((v.x - 3.5).abs() < 1e-4 && v.y == 0.0, "{v}");
        let v = walk(&settings, &mut state, &ground(Vec3::X * 4.9), wish, 0.05);
        assert_eq!(v.x, 5.0, "no faster than asked");
        let v = walk(&settings, &mut state, &ground(Vec3::X * 5.0), Vec2::ZERO, 0.05);
        assert!((v.x - 2.0).abs() < 1e-4, "{v}");
        let v = walk(&settings, &mut state, &air(Vec3::X * 5.0), Vec2::ZERO, 0.05);
        assert_eq!(v.x, 5.0, "it keeps going");
        let v = walk(&settings, &mut state, &air(Vec3::X * 5.0), -wish, 0.05);
        assert!((v.x - 4.3).abs() < 1e-4, "{v}");
    }

    #[test]
    fn a_jump_counts_just_after_an_edge_and_just_before_landing_and_once() {
        let (settings, mut state) = new();
        let up = (2.0 * 22.0 * 1.1f32).sqrt();
        let jump = |state: &mut FirstPersonState| hear(&settings, state, FirstPersonSignal::Jump, &BehaviourValue::None);
        walk(&settings, &mut state, &ground(Vec3::ZERO), Vec2::ZERO, DT);
        walk(&settings, &mut state, &air(Vec3::ZERO), Vec2::ZERO, DT);
        jump(&mut state);
        assert_eq!(walk(&settings, &mut state, &air(Vec3::ZERO), Vec2::ZERO, DT).y, up, "just off the edge");
        jump(&mut state);
        assert!(walk(&settings, &mut state, &air(Vec3::Y * 3.0), Vec2::ZERO, DT).y < 3.0, "not twice");
        assert_eq!(walk(&settings, &mut state, &ground(Vec3::ZERO), Vec2::ZERO, DT).y, up, "asked just before landing");
        jump(&mut state);
        for _ in 0..12 {
            walk(&settings, &mut state, &air(-Vec3::Y), Vec2::ZERO, DT);
        }
        assert_eq!(walk(&settings, &mut state, &ground(Vec3::ZERO), Vec2::ZERO, DT).y, 0.0, "asked too long ago");
    }

    #[test]
    fn its_slower_until_its_up_from_a_crouch() {
        let (settings, mut state) = new();
        assert_eq!(speed(&settings, &state), 8.0);
        state.height = 1.2;
        assert_eq!(speed(&settings, &state), 2.5, "not up again yet");
    }

    #[test]
    fn it_stands_up_only_where_theres_room() {
        let (settings, mut state) = new();
        state.crouch = true;
        for _ in 0..20 {
            state.height = next_height(&settings, &state, || panic!("going down needs no room"), DT);
        }
        assert_eq!(state.height, settings.crouching_height);
        state.crouch = false;
        assert_eq!(next_height(&settings, &state, || false, DT), settings.crouching_height);
        assert!(next_height(&settings, &state, || true, DT) > settings.crouching_height);
    }

    #[test]
    fn looking_turns_right_and_down_and_not_over() {
        let (settings, mut state) = new();
        let look = |state: &mut FirstPersonState, x, y| {
            hear(&settings, state, FirstPersonSignal::Look, &BehaviourValue::Vec3(Vec3::new(x, y, 0.0)));
        };
        look(&mut state, 450.0, 0.0);
        let ahead = Quat::from_rotation_y(state.yaw) * Vec3::NEG_Z;
        assert!(ahead.abs_diff_eq(Vec3::X, 1e-5), "450 · 0.2° to the right: {ahead}");
        look(&mut state, 0.0, 1e6);
        assert!((state.pitch + 89f32.to_radians()).abs() < 1e-6);
    }

    #[test]
    fn the_eyes_lag_a_stair_but_not_a_slope() {
        let motion = |up: f32, speed: f32| KinematicMotion { moved: Vec3::Y * up, ..ground(Vec3::Y * speed) };
        let last = ground(Vec3::ZERO);
        let lag = stair_lag(0.0, Some(&last), Some(&motion(0.3, 0.0)), DT);
        assert_eq!(lag, -0.3, "still where they were");
        let later = (0..60).fold(lag, |lag, _| stair_lag(lag, Some(&last), Some(&motion(0.0, 0.0)), DT));
        assert_eq!(later, 0.0);
        assert_eq!(stair_lag(0.0, Some(&last), Some(&motion(3.0 * DT, 3.0)), DT), 0.0, "a slope");
    }
}
