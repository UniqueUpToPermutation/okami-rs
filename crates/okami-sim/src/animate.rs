//! [`Animate`]: plays scenes' animation tracks (docs/design/timeline.md §3).

use bumpalo::collections::{CollectIn, Vec};
use std::collections::HashMap;

use okami_audio::scene::OneOff;
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Animated, Animator, Component, Despawn, DynamicStore, Entity, Parent, Query, Store, TrackControl};
use okami_visual::Transform;

use crate::{KinematicBody, LAID, LaidOut, SIM_STEP, SimStep, TREE_VALUES, behaviours::TimelineEnd};

/// An animator, the instance it plays, and where it ends if a behaviour
/// made it.
type Playing = (Animator, Option<Parent>, Option<TimelineEnd>);

/// A body the solver moves otherwise ([`KinematicBody`]) while an animation's tracks have its
/// `Transform`: where it stood when they began. Put on and taken off by [`Animate`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keyed {
    pub from: Transform,
}

impl Component for Keyed {}

/// The sounds the step's animations started, for [`PublishSounds`](crate::PublishSounds).
pub(crate) const STARTED_SOUNDS: Tag<std::vec::Vec<OneOff>> = Tag::named("okami_sim::started_sounds");

/// A client is told of a host's animation again and again, never quite where it
/// went on to by itself: it starts a sound of it at most once in this many seconds.
const AGAIN: f64 = 0.2;

/// Plays every instance's animation tracks ([`Animator`]s): moves each
/// playing track on by the step's `dt` (times its speed), then applies the
/// game's [`TrackControl`] (play, stop, seek, speed, by name: a track
/// started this step starts from where it is) and every state machine,
/// then fires the game's triggers (docs/design/state-machines.md), then
/// writes each animated component as its tracks make it: `Transform`s
/// through a typed store (so [`PropagateTransforms`](okami_ecs::PropagateTransforms)
/// places them this step), the rest through a [`DynamicStore`].
///
/// The only writer of `Animator`s (but for the timelines behaviours make:
/// [`RunBehaviours`](crate::RunBehaviours)). An animated component belongs to its
/// tracks: a game block writing the same one is overwritten.
///
/// **Characters** ([`LAID`]): the clips of the animations going on, for the blocks that
/// pose them; their trees' values ([`TREE_VALUES`]), never written beside what the game sets; and
/// where a [`KinematicBody`] is, which the solver then puts there. Once the animation is over, all
/// three are the game's again.
///
/// A sound an animation gets to (`[[sound]]`) is started and let go
/// ([`OneOff`]); in a step stepped again, it was heard already. Writes only
/// while something moves (a track playing, a command, a new animator).
#[derive(Ports, Default)]
pub struct Animate {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    /// Every game block's commands this step: their `Out<TrackControl>`s,
    /// linked by [`TrackControlLinks`](okami_ecs::TrackControlLinks).
    #[input(merge = Drain)]
    pub control: In<TrackControl>,
    #[input]
    pub animators: In<Query<Playing>>,
    /// The transforms as last shown: a rotation fading out while it turns
    /// stays near it ([`Animator::values_near`]).
    #[input(name = "transforms")]
    pub shown: In<Query<(Transform,)>>,
    #[input]
    pub keyed: In<Query<(Keyed,)>>,
    /// The animators, their tracks moved on. Named like the input it
    /// updates (a field can't be: Rust names must differ).
    #[output(name = "animators")]
    pub set_animators: Out<Store<Animator>>,
    #[output]
    pub transforms: Out<Store<Transform>>,
    /// Every other animated component.
    #[output]
    pub components: Out<DynamicStore>,
    /// The timelines called off ([`TrackControl::cancel`]).
    #[output]
    pub despawn: Out<Despawn>,
    #[output(name = "keyed")]
    pub set_keyed: Out<Store<Keyed>>,
    #[output(provides = LAID)]
    pub laid: Out<LaidOut>,
    #[output(provides = STARTED_SOUNDS)]
    pub started: Out<std::vec::Vec<OneOff>>,
    /// On a client: when each sound of what follows the host was last started.
    #[state]
    heard: HashMap<(Entity, usize), f64>,
}

#[okami_block::block]
impl Block for Animate {
    fn process(&mut self, io: &Io) {
        let (dt, time) = (io.read(self.step).dt, io.read(self.step).time);
        let control = io.read(self.control);
        let commands = control.commands();
        let animators = io.read(self.animators);
        let view = animators.view();
        let shown = io.read(self.shown);
        let shown = shown.view();
        let (mut set_animators, mut transforms, mut components) =
            (io.write(self.set_animators), io.write(self.transforms), io.write(self.components));
        let mut started = io.write(self.started);
        started.clear();
        let mut laid = io.write(self.laid);
        laid.clear();
        let keyed = io.read(self.keyed);
        let keyed = keyed.view();
        let world = view.world();
        let solved = |e: Entity| world.is_some_and(|world| world.get::<KinematicBody>(e).is_some());
        let again = world.is_some_and(|world| world.is_again());
        for (entity, (animator, parent, end)) in view.iter() {
            if end.is_some_and(|end| control.cancelled().contains(&end.target)) {
                io.write(self.despawn).despawn(entity);
                continue;
            }
            let instance = parent.map(|p| p.get());
            let mine: Vec<_> = commands.iter().filter(|c| c.instance.is_none() || c.instance == instance).collect_in(io.scratch());
            let fired: Vec<_> =
                control.triggers().iter().filter(|c| c.instance.is_none() || c.instance == instance).collect_in(io.scratch());
            if !animator.moving() && mine.is_empty() && fired.is_empty() && animator.shown() {
                continue; // nothing moves
            }
            let mut animator = animator.clone();
            animator.set_shown();
            let before = animator.playback(0).map_or(0.0, |p| p.time);
            // Moved on first: an animation started this step starts from
            // where it is; one sought shows the time asked for.
            let followed = world.is_some_and(|world| world.is_followed(entity));
            animator.advance_through(dt, |i, sound| {
                if again || (followed && !self.first_heard((entity, i), time)) {
                    return;
                }
                let cue = &sound.cue;
                started.push(OneOff {
                    source: entity,
                    clip: sound.clip.clone(),
                    bus: cue.bus.clone(),
                    volume_db: cue.volume_db,
                    pan: cue.pan,
                    curves: sound.curves.clone(),
                    speed: cue.speed,
                });
            });
            for command in mine {
                animator.control(&command.animation, command.action);
            }
            // After moving on: a transition fired now starts now.
            for command in fired {
                animator.fire(&command.machine, &command.trigger);
            }
            // A behaviour's timeline: what it gives on the way.
            if let Some(end) = end {
                let now = animator.playback(0).map_or(0.0, |p| p.time);
                for set in end.passed(before, now, animator.finished()) {
                    if let Some(value) = (set.make)() {
                        components.set(end.target, value);
                    }
                }
            }
            // A behaviour's timeline, over: exactly where it ends (its keys
            // are rounded).
            if let Some(end) = end.filter(|_| animator.finished()) {
                transforms.set(end.target, end.pose);
                if solved(end.target) {
                    laid.each.entry(end.target).or_default().place = Some(end.pose);
                }
                set_animators.set(entity, animator);
                continue;
            }
            let acting = animator.acting();
            laid.lay(&animator, &acting);
            for body in animator.moved(&acting).filter(|&e| solved(e)) {
                let from = keyed.get(body).map(|(k,)| k.from).or_else(|| shown.get(body).map(|(t,)| *t));
                let Some(from) = from else { continue };
                let Some(place) = animator.keyed(body, &acting, &from) else { continue };
                laid.each.entry(body).or_default().place = Some(place);
                if keyed.get(body).is_none() {
                    io.write(self.set_keyed).set(body, Keyed { from });
                }
            }
            let leave = |e: Entity, component: &str| component == TREE_VALUES || (component == "Transform" && solved(e));
            for (target, value) in animator.values_near(io.scratch(), |e| shown.get(e).map(|(t,)| t.rotation), leave) {
                match value {
                    Animated::Transform(transform) => transforms.set(target, transform),
                    Animated::Other(value) => components.set(target, value),
                }
            }
            set_animators.set(entity, animator);
        }
        for (entity, _) in keyed.iter().filter(|(e, _)| laid.place(*e).is_none()) {
            io.write(self.set_keyed).remove(entity);
        }
    }
}

impl Animate {
    /// Whether `sound` wasn't started just now ([`AGAIN`]); it is now.
    fn first_heard(&mut self, sound: (Entity, usize), time: f64) -> bool {
        self.heard.retain(|_, at| (time - *at).abs() < AGAIN);
        let first = !self.heard.contains_key(&sound);
        if first {
            self.heard.insert(sound, time);
        }
        first
    }
}
