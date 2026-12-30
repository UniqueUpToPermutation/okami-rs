//! [`Animate`]: plays scenes' animation tracks (docs/design/timeline.md §3).

use bumpalo::collections::{CollectIn, Vec};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Animated, Animator, Despawn, DynamicStore, Parent, Query, Store, TrackControl};
use okami_visual::Transform;

use crate::{SIM_STEP, SimStep, behaviours::TimelineEnd};

/// An animator, the instance it plays, and where it ends if a behaviour
/// made it.
type Playing = (Animator, Option<Parent>, Option<TimelineEnd>);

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
/// tracks: a game block writing the same one is overwritten. Writes only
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
}

#[okami_block::block]
impl Block for Animate {
    fn process(&mut self, io: &Io) {
        let dt = io.read(self.step).dt;
        let control = io.read(self.control);
        let commands = control.commands();
        let animators = io.read(self.animators);
        let view = animators.view();
        let shown = io.read(self.shown);
        let shown = shown.view();
        let (mut set_animators, mut transforms, mut components) =
            (io.write(self.set_animators), io.write(self.transforms), io.write(self.components));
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
            animator.advance(dt);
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
                set_animators.set(entity, animator);
                continue;
            }
            for (target, value) in animator.values_near(io.scratch(), |e| shown.get(e).map(|(t,)| t.rotation)) {
                // A value the component refuses (checked when loaded) is skipped.
                let Ok(value) = value else { continue };
                match value {
                    Animated::Transform(transform) => transforms.set(target, transform),
                    Animated::Other(value) => components.set(target, value),
                }
            }
            set_animators.set(entity, animator);
        }
    }
}
