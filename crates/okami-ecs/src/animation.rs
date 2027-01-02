//! A scene's animations in a world (docs/design/timeline.md §3):
//! [`Animator`], the component an instance's animations live in, and
//! [`TrackControl`], how game blocks play them (and fire the scene's state
//! machines' triggers: docs/design/state-machines.md). The sim's `Animate`
//! block advances and applies them; the editor samples them at its
//! playhead, or as a machine's preview says.

use std::{any::TypeId, sync::Arc};

use bumpalo::{Bump, collections::Vec as BumpVec};
use okami_animation::{Clip, ClipCue, Interpolation, Key, Layer, Machine, MachinePlayer, Running, Sample, SoundCue, SoundCurves, Track, Value, blend_rotations, blend_values};
use okami_block::{Block, InterfaceKind, Mark, Marked, Merge, MergeMode, Phase, PortType, Ports, Registrar, Unlinked};

use okami_asset::{PoseClip, Resource, SoundClip, Transform};

use crate::{Component, DynamicValue, Entity, registry::MakeFn};

/// The animations of one instance of a scene, on an entity of their own (a
/// child of the instance's entity): their tracks, what those animate (the
/// instance's entities), each animated component's base (as the file has
/// it), and each animation's playback. Made by loading a scene that has
/// tracks or state machines.
#[derive(Clone)]
pub struct Animator {
    data: Arc<AnimatorData>,
    /// The entities the tracks animate (mapped to each instance's own).
    targets: Vec<Entity>,
    playback: Vec<Playback>,
    /// Where each state machine is.
    players: Vec<MachinePlayer>,
    /// The scene's top entity, if it's the one placing the scene.
    placed: Option<Placed>,
    /// Its values were written at least once.
    shown: bool,
}

/// A scene's top entity placed somewhere ([`PrefabInstance`](crate::PrefabInstance)): its
/// `Transform` is the placement's, and the scene's tracks of it move it from
/// there as they would from where the file has it.
#[derive(Clone, Copy)]
struct Placed {
    entity: Entity,
    /// What turns the file's `Transform` into the placement's.
    turn: glam::Quat,
    scale: glam::Vec3,
    /// Where the file has it, and where it's placed.
    from: glam::Vec3,
    to: glam::Vec3,
}

impl Placed {
    fn new(entity: Entity, file: &Transform, at: &Transform) -> Self {
        // A scale of 0 can't be undone: left alone.
        let undo = |s: f32| if s == 0.0 { 1.0 } else { 1.0 / s };
        Self {
            entity,
            turn: (at.rotation * file.rotation.inverse()).normalize(),
            scale: at.scale * glam::Vec3::new(undo(file.scale.x), undo(file.scale.y), undo(file.scale.z)),
            from: file.translation,
            to: at.translation,
        }
    }

    fn place(&self, t: &Transform) -> Transform {
        Transform {
            translation: self.to + self.turn * (self.scale * (t.translation - self.from)),
            rotation: (self.turn * t.rotation).normalize(),
            scale: self.scale * t.scale,
        }
    }
}

/// A sound one of a scene's animations starts when it gets to it, and its
/// clip: loaded with the scene, so it's there when it's needed.
#[derive(Debug, Clone)]
pub struct TimedSound {
    pub cue: SoundCue,
    pub clip: Resource<SoundClip>,
    /// The cue's volume and pan as it goes on, made once for all it starts.
    pub curves: Option<Arc<SoundCurves>>,
}

impl TimedSound {
    pub fn new(cue: SoundCue, clip: Resource<SoundClip>) -> Self {
        Self { curves: cue.curves().map(Arc::new), cue, clip }
    }
}

/// A recorded movement one of a scene's animations lays on a character: loaded with the scene.
#[derive(Debug, Clone)]
pub struct TimedClip {
    pub cue: ClipCue,
    pub clip: Resource<PoseClip>,
    /// Index into the [`Animator::targets`].
    pub target: usize,
}

/// What every instance of a scene shares.
#[derive(Clone)]
pub(crate) struct AnimatorData {
    pub tracks: Vec<Track>,
    pub sounds: Vec<TimedSound>,
    pub poses: Vec<Arc<TimedClip>>,
    /// The animations, each with its tracks (indices into `tracks`), sounds (into `sounds`) and
    /// characters' clips (into `poses`).
    pub clips: Vec<Clip>,
    /// Each track's animation (an index into `clips`).
    pub clip_of: Vec<usize>,
    /// The scene's state machines, and whether each animation is one's
    /// (then only machines play it).
    pub machines: Vec<Machine>,
    pub owned: Vec<bool>,
    pub groups: Vec<Group>,
    /// Whether it's a scene file's: else one made while the game runs ([`Animator::through`]).
    pub of_file: bool,
}

/// One animated component of one entity: its tracks, applied together.
#[derive(Clone)]
pub(crate) struct Group {
    /// Index into `targets`.
    pub target: usize,
    /// Its registered name (`Transform`).
    pub component: String,
    /// The component as the file has it: what its tracks set fields of.
    base: Base,
    fields: Vec<TrackedField>,
}

/// Read from the file once, when the scene loads: a step sets fields of a
/// copy, and reads no TOML.
#[derive(Clone)]
enum Base {
    Transform(Transform),
    Other(Arc<dyn DynamicValue>),
}

/// What one track of a [`Group`] sets.
#[derive(Clone)]
struct TrackedField {
    /// Index into `tracks`.
    track: usize,
    /// Empty: a `Transform` track, the parts its keys have.
    name: String,
    /// The file's value, blended with while the layers weigh less than 1
    /// (`None`: the file leaves it out).
    written: Option<Value>,
}

/// A component as its tracks make it: a `Transform` as it is (no allocation),
/// any other boxed.
pub enum Animated {
    Transform(Transform),
    Other(Box<dyn DynamicValue>),
}

impl Animated {
    pub fn boxed(self) -> Box<dyn DynamicValue> {
        match self {
            Self::Transform(transform) => Box::new(transform),
            Self::Other(value) => value,
        }
    }
}

/// Where an animation is and whether it moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playback {
    /// Seconds since it started (its tracks' values are theirs at this
    /// time, wrapped when it loops).
    pub time: f32,
    pub playing: bool,
    /// Seconds of animation per second (1: as keyed; negative: backwards).
    pub speed: f32,
}

/// Where an [`Animator`] is ([`Animator::place_in_time`]): each animation's time, whether it plays
/// and its speed; each machine's state, its time in it, and the transition under way (none or one:
/// TOML has no null).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PlaceInTime(Vec<(f32, bool, f32)>, Vec<MachinePlace>);

/// An [`Animator`] as others are told of it: where it is and, if it was made while playing
/// ([`Animator::through`]; none or one), all it is, since the others haven't got it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SentAnimator(pub PlaceInTime, pub Vec<MadeThrough>);

/// What [`Animator::through`] made: what it moves, its scale, and its poses (seconds, where, degrees; together, as numbers alone are sent shortest).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MadeThrough(pub Entity, pub [f32; 3], pub Vec<[f32; 7]>);

/// A machine's state, its time in it, the transition under way and its time.
type MachinePlace = (u32, f32, Vec<(u32, f32)>);

impl Component for Animator {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        for target in &mut self.targets {
            *target = map(*target);
        }
    }
}

impl std::fmt::Debug for Animator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.data.clips.iter().map(|c| c.animation.name.as_str()).collect();
        f.debug_struct("Animator")
            .field("animations", &names)
            .field("tracks", &self.data.tracks.len())
            .field("targets", &self.targets)
            .finish()
    }
}

impl Animator {
    pub(crate) fn new(data: AnimatorData, targets: Vec<Entity>) -> Self {
        let playback = (data.clips.iter().zip(&data.owned))
            .map(|(c, &owned)| Playback { time: 0.0, playing: c.animation.autoplay && !owned, speed: 1.0 })
            .collect();
        let players = data.machines.iter().map(MachinePlayer::new).collect();
        Self { data: Arc::new(data), targets, playback, players, placed: None, shown: false }
    }

    /// An animator made while the game runs, of one entity's `Transform`:
    /// through `poses` (seconds from now, where it is, how it's turned: in
    /// its parent's space, as its `Transform` is), straight from each to
    /// the next, its `scale` kept. It plays once, at once. `None` if there
    /// are no poses, their times don't increase from 0, or one isn't finite.
    pub fn through(target: Entity, poses: &[(f32, glam::Vec3, glam::Quat)], scale: glam::Vec3) -> Option<Self> {
        let pose = |&(time, at, turned): &(f32, glam::Vec3, glam::Quat)| {
            let [x, y, z] = okami_animation::degrees(turned);
            [time, at.x, at.y, at.z, x, y, z]
        };
        let poses = poses.iter().map(pose).collect();
        Self::made(&MadeThrough(target, scale.to_array(), poses))
    }

    /// [`through`](Self::through), its poses as they're kept.
    fn made(MadeThrough(target, scale, poses): &MadeThrough) -> Option<Self> {
        let target = *target;
        let finite = |v: &[f32]| v.iter().all(|x| x.is_finite());
        let good = finite(scale) && poses.iter().all(|pose| finite(pose));
        if poses.is_empty() || !good || poses[0][0] < 0.0 || poses.windows(2).any(|w| w[0][0] >= w[1][0]) {
            return None;
        }
        let keys: Vec<Key> = poses
            .iter()
            .enumerate()
            .map(|(i, &[time, x, y, z, a, b, c])| Key {
                time,
                value: None,
                translation: Some([x, y, z]),
                rotation_degrees: Some([a, b, c]),
                scale: if i == 0 { Value::vector(scale) } else { None },
                interpolation: Interpolation::Linear,
            })
            .collect();
        // A name no scene's animation has: a `play` or `stop` never finds it.
        let animation = okami_animation::Animation::new("");
        let track = Track { animation: String::new(), entity: String::new(), field: "Transform".into(), keys };
        let clips = vec![Clip { tracks: vec![0], length: track.end(), ..Clip::new(animation) }];
        let group = Group::placed(0, Transform::default(), 0);
        let data = AnimatorData {
            tracks: vec![track],
            sounds: Vec::new(),
            poses: Vec::new(),
            clips,
            clip_of: vec![0],
            machines: Vec::new(),
            owned: vec![false],
            groups: vec![group],
            of_file: false,
        };
        let mut animator = Self::new(data, vec![target]);
        animator.playback[0].playing = true;
        Some(animator)
    }

    /// What another program playing the same scene needs to show the same ([`received`](Self::received)).
    /// `None`: it's of no scene file, nor made [`through`](Self::through) poses.
    pub(crate) fn sent(&self) -> Option<SentAnimator> {
        let made = match self.data.of_file {
            true => Vec::new(),
            false => {
                let ([track], [target]) = (&self.data.tracks[..], &self.targets[..]) else { return None };
                let scale = track.keys.first()?.scale.as_ref()?.as_slice();
                let pose = |k: &Key| {
                    let ([x, y, z], [a, b, c]) = (k.translation?, k.rotation_degrees?);
                    Some([k.time, x, y, z, a, b, c])
                };
                let poses = track.keys.iter().map(pose).collect::<Option<_>>()?;
                vec![MadeThrough(*target, scale.try_into().ok()?, poses)]
            }
        };
        Some(SentAnimator(self.place_in_time(), made))
    }

    /// The animator another program [sent](Self::sent), `here` being this program's own from
    /// the scene file (`None`: it hasn't one). `None`: there's no such one.
    pub(crate) fn received(SentAnimator(place, made): SentAnimator, here: Option<&Self>) -> Option<Self> {
        let mut animator = match made.first() {
            Some(made) => Self::made(made)?,
            None => here?.clone(),
        };
        animator.go_to(place).then_some(animator)
    }

    /// Each component its tracks make of an entity `of` lets through, and its registered name: as
    /// anybody would work it out from the animator alone (a rotation fading out isn't
    /// [kept near](Self::values_near) what's shown).
    pub(crate) fn makes<'a>(
        &'a self,
        of: impl Fn(Entity) -> bool + 'a,
    ) -> impl Iterator<Item = (Entity, &'a str, Box<dyn DynamicValue>)> + 'a {
        let layers = self.layers();
        let groups = self.data.groups.iter().filter_map(move |group| Some((group, *self.targets.get(group.target)?)));
        groups.filter(move |(_, target)| of(*target)).map(move |(group, target)| {
            let value = self.value_of(group, target, &layers, None, &Bump::new());
            (target, group.component.as_str(), value.boxed())
        })
    }

    /// Where it is: each animation's playback, each machine's state.
    fn place_in_time(&self) -> PlaceInTime {
        let machine = |p: &MachinePlayer| (p.state as u32, p.time, p.running.map(|r| (r.transition as u32, r.time)).into_iter().collect());
        PlaceInTime(
            self.playback.iter().map(|p| (p.time, p.playing, p.speed)).collect(),
            self.players.iter().map(machine).collect(),
        )
    }

    /// Be where another program's is (what comes may be anything). Whether there is such a place
    /// here: else nothing changes.
    fn go_to(&mut self, PlaceInTime(playback, players): PlaceInTime) -> bool {
        let mut times = playback.iter().flat_map(|&(time, _, speed)| [time, speed]);
        let mut in_states = players.iter().flat_map(|(_, time, running)| running.iter().map(|&(_, time)| time).chain([*time]));
        let there = times.all(f32::is_finite)
            && in_states.all(f32::is_finite)
            && playback.len() == self.playback.len()
            && players.len() == self.players.len()
            && self.data.machines.iter().zip(&players).all(|(machine, (state, _, running))| {
                let state_is = (*state as usize) < machine.states.len() || (*state == 0 && machine.states.is_empty());
                state_is && running.iter().all(|(transition, _)| (*transition as usize) < machine.transitions.len())
            });
        if there {
            self.playback = playback.into_iter().map(|(time, playing, speed)| Playback { time, playing, speed }).collect();
            let running = |r: Vec<(u32, f32)>| r.first().map(|&(transition, time)| Running { transition: transition as usize, time });
            let player = |(state, time, r)| MachinePlayer { state: state as usize, time, running: running(r) };
            self.players = players.into_iter().map(player).collect();
        }
        there
    }

    /// Whether every animation has played to its end (one that loops never
    /// does; state machines never do).
    pub fn finished(&self) -> bool {
        self.players.is_empty()
            && self.data.clips.iter().zip(&self.playback).all(|(c, p)| !c.animation.looping && p.time >= c.length)
    }

    /// `entity` is the scene's top one, standing at `at` where the file has
    /// it at `file`: its tracks move it from there.
    pub(crate) fn place(&mut self, entity: Entity, file: &Transform, at: &Transform) {
        self.placed = (file != at).then(|| Placed::new(entity, file, at));
    }

    /// The scene's state machines.
    pub fn machines(&self) -> &[Machine] {
        &self.data.machines
    }

    /// Where machine `i` is.
    pub fn player(&self, i: usize) -> Option<MachinePlayer> {
        self.players.get(i).copied()
    }

    /// Whether the machine called `machine` is in `state`, or on its way to
    /// it. `None`: there's no such machine.
    pub fn in_state(&self, machine: &str, state: &str) -> Option<bool> {
        let at = self.data.machines.iter().position(|m| m.name == machine)?;
        let machine = &self.data.machines[at];
        let heading = self.players.get(at)?.heading(machine);
        Some(machine.states.get(heading).is_some_and(|s| s.name == state))
    }

    /// Fire `trigger` in the machine called `machine`: whether a
    /// transition started.
    pub fn fire(&mut self, machine: &str, trigger: &str) -> bool {
        let Some(at) = self.data.machines.iter().position(|m| m.name == machine) else { return false };
        self.players[at].fire(&self.data.machines[at], trigger)
    }

    /// Whether anything moves: an animation playing, or a machine (each
    /// plays its state's animations).
    pub fn moving(&self) -> bool {
        !self.players.is_empty() || self.playback.iter().any(|p| p.playing)
    }

    /// Whether its values were written at least once ([`set_shown`](Self::set_shown)):
    /// a new one's are, even when nothing plays.
    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn set_shown(&mut self) {
        self.shown = true;
    }

    /// Animation `name`'s index (for a [`Layer`]).
    pub fn animation_index(&self, name: &str) -> Option<usize> {
        self.data.clips.iter().position(|c| c.animation.name == name)
    }

    /// What's shown now: every animation no machine has at its playback's
    /// time, and each machine's layers.
    pub fn layers(&self) -> Vec<Layer> {
        let mut layers = Vec::new();
        self.each_layer(|layer| layers.push(layer));
        layers
    }

    fn each_layer(&self, mut each: impl FnMut(Layer)) {
        let free = (0..self.data.clips.len()).filter(|&c| !self.data.owned[c]);
        free.for_each(|clip| each(Layer { clip, time: self.playback[clip].time, weight: 1.0 }));
        for (machine, player) in self.data.machines.iter().zip(&self.players) {
            player.each_layer(machine, &mut each);
        }
    }

    /// What's [shown](Self::layers) of the animations that are going on: those playing that aren't
    /// over, and the machines'. Only these say where a [body the solver moves](Self::keyed) is, show
    /// [clips](Self::laid) and set [fields that are shared](Self::fields): after them, whatever had
    /// those before has them again.
    pub fn acting(&self) -> Vec<Layer> {
        let mut layers = Vec::new();
        self.each_layer(|layer| {
            let (clip, playback) = (&self.data.clips[layer.clip], &self.playback[layer.clip]);
            let over = !clip.animation.looping && !(0.0..clip.length).contains(&playback.time);
            if self.data.owned[layer.clip] || (playback.playing && !over) {
                layers.push(layer);
            }
        });
        layers
    }

    /// `animation` alone at `time` seconds (`None`: every one), as the editor's playhead shows it.
    pub fn layers_at(&self, time: f32, animation: Option<&str>) -> Vec<Layer> {
        (0..self.data.clips.len())
            .filter(|&c| animation.is_none_or(|name| self.data.clips[c].animation.name == name))
            .map(|clip| Layer { clip, time, weight: 1.0 })
            .collect()
    }

    /// The characters' clips, in the file's order.
    pub fn poses(&self) -> &[Arc<TimedClip>] {
        &self.data.poses
    }

    /// The characters' clips that show in `layers`: whose, which, where in it (seconds, past its end
    /// too) and how much.
    pub fn laid<'a>(&'a self, layers: &'a [Layer]) -> impl Iterator<Item = (Entity, &'a Arc<TimedClip>, f32, f32)> + 'a {
        layers.iter().flat_map(move |layer| {
            let clip = &self.data.clips[layer.clip];
            let time = if clip.animation.looping && clip.length > 0.0 { layer.time.rem_euclid(clip.length) } else { layer.time };
            clip.poses.iter().filter_map(move |&i| {
                let pose = &self.data.poses[i];
                let weight = pose.cue.weight_at(time) * layer.weight;
                (weight > 0.0).then_some((*self.targets.get(pose.target)?, pose, pose.cue.into_clip(time), weight))
            })
        })
    }

    /// Each field of a component registered as `component` that a track of `layers` sets: whose, its name
    /// and its value (of two that set one, the last).
    pub fn fields<'a>(&'a self, component: &'a str, layers: &'a [Layer]) -> impl Iterator<Item = (Entity, &'a str, Value)> + 'a {
        self.data.groups.iter().filter(move |g| g.component == component).flat_map(move |group| {
            group.fields.iter().filter_map(move |field| {
                let mut value = None;
                self.each_sample(field.track, layers, |_, sample| value = sample.value().or(value));
                Some((*self.targets.get(group.target)?, field.name.as_str(), value?))
            })
        })
    }

    /// The entities whose `Transform` a track of `layers` moves.
    pub fn moved<'a>(&'a self, layers: &'a [Layer]) -> impl Iterator<Item = Entity> + 'a {
        let acts = |track: usize| layers.iter().any(|l| l.clip == self.data.clip_of[track] && l.weight > 0.0);
        let groups = self.data.groups.iter().filter(move |g| matches!(g.base, Base::Transform(_)) && g.fields.iter().any(|f| acts(f.track)));
        groups.filter_map(|g| self.targets.get(g.target).copied())
    }

    /// Where the tracks of `layers` have `entity`, which stood at `from` when they began: until its first
    /// key it goes from there to it, and what they don't key stays as it was. `None`: none moves it.
    pub fn keyed(&self, entity: Entity, layers: &[Layer], from: &Transform) -> Option<Transform> {
        let group = self.data.groups.iter().find(|g| matches!(g.base, Base::Transform(_)) && self.targets.get(g.target) == Some(&entity))?;
        let (mut first, mut time) = (f32::INFINITY, None);
        for field in &group.fields {
            let clip = self.data.clip_of[field.track];
            if let Some(layer) = layers.iter().find(|l| l.clip == clip && l.weight > 0.0) {
                first = first.min(self.data.tracks[field.track].keys.first().map_or(f32::INFINITY, |k| k.time));
                time = Some(layer.time);
            }
        }
        let time = time?;
        let made = self.pose(group, *from, layers, None, &Bump::new());
        if time >= first {
            return Some(made);
        }
        let t = (time / first).clamp(0.0, 1.0);
        let t = t * t * (3.0 - 2.0 * t);
        Some(Transform {
            translation: from.translation.lerp(made.translation, t),
            rotation: from.rotation.slerp(made.rotation, t),
            scale: from.scale.lerp(made.scale, t),
        })
    }

    /// `entity`'s `Transform` as `layers` make it, if a track of the scene moves it: as the file has it
    /// with none.
    pub fn transform(&self, entity: Entity, layers: &[Layer]) -> Option<Transform> {
        let group = self.data.groups.iter().find(|g| matches!(g.base, Base::Transform(_)) && self.targets.get(g.target) == Some(&entity))?;
        match self.value_of(group, entity, layers, None, &Bump::new()) {
            Animated::Transform(transform) => Some(transform),
            Animated::Other(_) => None,
        }
    }

    pub fn tracks(&self) -> &[Track] {
        &self.data.tracks
    }

    /// The animations, in the file's order (those only tracks name last).
    pub fn animations(&self) -> &[Clip] {
        &self.data.clips
    }

    /// Animation `i`'s playback.
    pub fn playback(&self, i: usize) -> Option<Playback> {
        self.playback.get(i).copied()
    }

    /// The entities the tracks animate.
    pub fn targets(&self) -> &[Entity] {
        &self.targets
    }

    /// The animations' sounds, in the file's order.
    pub fn sounds(&self) -> &[TimedSound] {
        &self.data.sounds
    }

    /// Move every playing animation on by `dt` seconds (times its speed),
    /// and every machine.
    pub fn advance(&mut self, dt: f32) {
        self.advance_through(dt, |_, _| {});
    }

    /// [`advance`](Self::advance), giving `start` each sound the animations
    /// got to on the way (an index into [`sounds`](Self::sounds)). A seek gets
    /// to none of those it skips.
    pub fn advance_through(&mut self, dt: f32, mut start: impl FnMut(usize, &TimedSound)) {
        let Self { data, playback, players, .. } = self;
        let mut played = |clip: usize, from: f32, to: f32| {
            let clip = &data.clips[clip];
            for &i in &clip.sounds {
                let sound = &data.sounds[i];
                if clip.gets_to(sound.cue.time, from, to) {
                    start(i, sound);
                }
            }
        };
        for (i, p) in playback.iter_mut().enumerate().filter(|(_, p)| p.playing) {
            let from = p.time;
            p.time += dt * p.speed;
            // (Only machines play theirs.)
            if !data.owned[i] {
                played(i, from, p.time);
            }
        }
        for (machine, player) in data.machines.iter().zip(players) {
            player.advance_through(machine, dt, &mut played);
        }
    }

    /// Do `action` to the animation called `animation`. Whether there is one.
    pub fn control(&mut self, animation: &str, action: TrackAction) -> bool {
        let Some(at) = self.data.clips.iter().position(|c| c.animation.name == animation) else { return false };
        let p = &mut self.playback[at];
        match action {
            TrackAction::Play => p.playing = true,
            TrackAction::Stop => p.playing = false,
            TrackAction::Seek(time) => p.time = time,
            TrackAction::Speed(speed) => p.speed = speed,
        }
        true
    }

    /// Each animated component as its tracks make it now: the target, and
    /// the value.
    pub fn values(&self) -> impl Iterator<Item = (Entity, Box<dyn DynamicValue>)> + '_ {
        self.values_of(self.layers())
    }

    /// [`values`](Self::values), each target's rotation kept near what
    /// `shown` says it is now (its `Transform`'s, last frame's): a
    /// rotation fading out while it turns doesn't jump
    /// ([`blend_rotations`]). Worked out in `scratch` ([`Io::scratch`](okami_block::Io::scratch)):
    /// this is what the sim does for every animator that moves, every step.
    /// Components `leave` says (whose, its registered name) are left out.
    pub fn values_near<'a>(
        &'a self,
        scratch: &'a Bump,
        shown: impl Fn(Entity) -> Option<glam::Quat> + 'a,
        leave: impl Fn(Entity, &str) -> bool + 'a,
    ) -> impl Iterator<Item = (Entity, Animated)> + 'a {
        let mut layers = BumpVec::new_in(scratch);
        self.each_layer(|layer| layers.push(layer));
        self.data.groups.iter().filter_map(move |group| {
            let entity = *self.targets.get(group.target)?;
            (!leave(entity, &group.component)).then(|| (entity, self.value_of(group, entity, &layers, shown(entity), scratch)))
        })
    }

    /// Whether a track sets a field of `entity`'s `component` (its
    /// registered name).
    pub fn animates(&self, entity: Entity, component: &str) -> bool {
        self.data.groups.iter().any(|g| g.component == component && self.targets.get(g.target) == Some(&entity))
    }

    /// The components its tracks set fields of: whose, and their registered names.
    pub fn animated(&self) -> impl Iterator<Item = (Entity, &str)> {
        self.data.groups.iter().filter_map(|g| Some((*self.targets.get(g.target)?, g.component.as_str())))
    }

    /// The same, as the editor's playhead shows it: animation `animation`
    /// (`None`: every one) at `time` seconds, whatever its playback; the
    /// other animations' fields at the file's values.
    pub fn values_at<'a>(
        &'a self,
        time: f32,
        animation: Option<&'a str>,
    ) -> impl Iterator<Item = (Entity, Box<dyn DynamicValue>)> + 'a {
        self.values_of(self.layers_at(time, animation))
    }

    /// Each animated component as `layers` make it: each field the
    /// layers' values blended by their weights (with the file's value,
    /// while they weigh less than 1: `blend_values`); a field no layer
    /// animates now as the file has it.
    pub fn values_of(&self, layers: Vec<Layer>) -> impl Iterator<Item = (Entity, Box<dyn DynamicValue>)> + '_ {
        self.values_of_near(layers, |_| None)
    }

    /// [`values_of`](Self::values_of), rotations kept near `shown`'s (see
    /// [`values_near`](Self::values_near)).
    pub fn values_of_near<'a>(
        &'a self,
        layers: Vec<Layer>,
        shown: impl Fn(Entity) -> Option<glam::Quat> + 'a,
    ) -> impl Iterator<Item = (Entity, Box<dyn DynamicValue>)> + 'a {
        self.data.groups.iter().filter_map(move |group| {
            let entity = *self.targets.get(group.target)?;
            let value = self.value_of(group, entity, &layers, shown(entity), &Bump::new());
            Some((entity, value.boxed()))
        })
    }

    /// `group`'s component, of `entity`, as `layers` make it (its rotation kept near `shown`), worked out in `scratch`.
    fn value_of(
        &self,
        group: &Group,
        entity: Entity,
        layers: &[Layer],
        shown: Option<glam::Quat>,
        scratch: &Bump,
    ) -> Animated {
        match &group.base {
            Base::Transform(base) => {
                let placed = self.placed.filter(|p| p.entity == entity);
                let near = shown.map(|now| placed.map_or(now, |p| p.turn.inverse() * now));
                let made = self.pose(group, *base, layers, near, scratch);
                Animated::Transform(placed.map_or(made, |p| p.place(&made)))
            }
            Base::Other(base) => {
                let mut value = base.boxed_clone();
                for (i, field) in group.fields.iter().enumerate() {
                    if group.fields[..i].iter().any(|f| f.name == field.name) {
                        continue; // blended with the first track of it
                    }
                    let mut samples = BumpVec::new_in(scratch);
                    for same in group.fields[i..].iter().filter(|f| f.name == field.name) {
                        self.each_sample(same.track, layers, |weight, sample| samples.extend(sample.value().map(|v| (weight, v))));
                    }
                    if let Some(blended) = blend_values(field.written, &samples) {
                        // Each track's values fit its field: checked when the scene loaded.
                        let _ = value.set_field_value(&field.name, blended);
                    }
                }
                Animated::Other(value)
            }
        }
    }

    /// Track `track` in each of `layers` that plays it, and the layer's weight.
    fn each_sample(&self, track: usize, layers: &[Layer], mut each: impl FnMut(f32, Sample)) {
        let clip = self.data.clip_of[track];
        for layer in layers.iter().filter(|l| l.clip == clip && l.weight > 0.0) {
            if let Some(sample) = self.data.clips[clip].value_at(&self.data.tracks[track], layer.time) {
                each(layer.weight, sample);
            }
        }
    }

    /// `base` with the parts `group`'s tracks animate as `layers` make them (its rotation kept near `near`).
    fn pose(&self, group: &Group, base: Transform, layers: &[Layer], near: Option<glam::Quat>, scratch: &Bump) -> Transform {
        let (mut moved, mut turned, mut scaled) = (BumpVec::new_in(scratch), BumpVec::new_in(scratch), BumpVec::new_in(scratch));
        for field in &group.fields {
            self.each_sample(field.track, layers, |weight, sample| {
                let Some(pose) = sample.pose() else { return };
                moved.extend(pose.translation.map(|t| (weight, vec3_value(t))));
                turned.extend(pose.rotation.map(|r| (weight, r)));
                scaled.extend(pose.scale.as_ref().and_then(scale).map(|s| (weight, vec3_value(s))));
            });
        }
        let blend = |base, samples: &[_]| blend_values(Some(vec3_value(base)), samples).map_or(base, |v| glam::Vec3::from_slice(v.as_slice()));
        Transform {
            translation: blend(base.translation, &moved),
            rotation: blend_rotations(Some(base.rotation), &turned, near).map_or(base.rotation, Transform::rotation_from_file),
            scale: blend(base.scale, &scaled),
        }
    }
}

fn vec3_value(v: glam::Vec3) -> Value {
    Value::vector(&v.to_array()).expect("3 numbers")
}

/// A scale as a key has it: one number, or one an axis.
fn scale(value: &Value) -> Option<glam::Vec3> {
    match value.as_slice() {
        _ if value.as_bool().is_some() => None,
        [s] => Some(glam::Vec3::splat(*s)),
        [x, y, z] => Some(glam::vec3(*x, *y, *z)),
        _ => None,
    }
}

impl Group {
    /// A `Transform` that's `base` but for what track `track` animates.
    fn placed(target: usize, base: Transform, track: usize) -> Self {
        let field = TrackedField { track, name: String::new(), written: None };
        Self { target, component: "Transform".into(), base: Base::Transform(base), fields: vec![field] }
    }

    /// `target`'s `component`, `table` in the file (empty: it isn't there), which `make` reads: here,
    /// once, so call it where the scene is loaded (a table may name assets). `tracks`: which of `all`
    /// animate it, and the field each sets. An error if the component or a field refuses its values.
    pub(crate) fn read(
        target: usize,
        component: String,
        mut table: toml::Table,
        make: MakeFn,
        tracks: Vec<(usize, Option<String>)>,
        all: &[Track],
    ) -> Result<Self, String> {
        let first = |track: usize| all[track].keys[0].sample();
        let written: Vec<bool> = tracks.iter().map(|(_, field)| field.as_ref().is_some_and(|f| table.contains_key(f))).collect();
        let base = make(toml::Value::Table(table.clone())).or_else(|_| {
            // It may need a field only its tracks give.
            for ((track, field), _) in tracks.iter().zip(&written).filter(|(_, written)| !**written) {
                if let (Some(field), Some(value)) = (field, first(*track).value()) {
                    table.insert(field.clone(), as_written(value));
                }
            }
            make(toml::Value::Table(table))
        })?;
        if let Some(&base) = base.as_any().downcast_ref::<Transform>() {
            let scales = tracks.iter().flat_map(|(track, _)| &all[*track].keys).filter_map(|key| key.scale.as_ref());
            if let Some(bad) = scales.into_iter().find(|s| scale(s).is_none()) {
                return Err(format!("a scale is a number or 3, not {:?}", bad.as_slice()));
            }
            let fields = tracks.into_iter().map(|(track, _)| TrackedField { track, name: String::new(), written: None }).collect();
            return Ok(Self { target, component, base: Base::Transform(base), fields });
        }
        let (mut tried, mut fields) = (base.boxed_clone(), Vec::new());
        for ((track, name), written) in tracks.into_iter().zip(written) {
            let name = name.ok_or("a track names one of its fields")?;
            let value = first(track).value().ok_or("a field's keys have a `value`")?;
            tried.set_field_value(&name, value).map_err(|err| format!("`{name}`: {err}"))?;
            let written = written.then(|| base.field_value(&name)).flatten();
            fields.push(TrackedField { track, name, written });
        }
        Ok(Self { target, component, base: Base::Other(base.into()), fields })
    }
}

/// A value as a file writes it: numbers one alone or as a list, or true or false.
fn as_written(value: Value) -> toml::Value {
    match (value.as_bool(), value.as_slice()) {
        (Some(on), _) => toml::Value::Boolean(on),
        (_, [x]) => toml::Value::Float(*x as f64),
        (_, list) => toml::Value::Array(list.iter().map(|&x| toml::Value::Float(x as f64)).collect()),
    }
}

// ---- the game's control ------------------------------------------------------------------

/// Game blocks play a scene's animations through this output: any number
/// of blocks, each with an unlinked `Out<TrackControl>`, which
/// [`TrackControlLinks`] links to the sim's `Animate` block (as database
/// store gathers stores). Animations by name (an `[[animation]]`'s
/// `name`), in every instance, or in one ([`on`](Self::on)). Applied the
/// step they're written.
///
/// ```ignore
/// #[output]
/// pub tracks: Out<TrackControl>,
/// // in process:
/// io.write(&self.tracks).play("intro");
/// ```
#[derive(Debug, Clone, Default)]
pub struct TrackControl {
    commands: Vec<TrackCommand>,
    triggers: Vec<TriggerCommand>,
    cancelled: Vec<Entity>,
}

/// A trigger fired in a scene's state machine (docs/design/state-machines.md).
#[derive(Debug, Clone, PartialEq)]
pub struct TriggerCommand {
    /// The instance's entity; `None`: every instance.
    pub instance: Option<Entity>,
    /// The machine's name, and the trigger's.
    pub machine: String,
    pub trigger: String,
}

/// One thing done to an animation.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackCommand {
    /// The instance's entity (the one with the `PrefabInstance`); `None`: every
    /// instance.
    pub instance: Option<Entity>,
    /// The animation's name.
    pub animation: String,
    pub action: TrackAction,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackAction {
    /// Move from where it is.
    Play,
    /// Stay where it is (its value holds).
    Stop,
    /// Go to this many seconds.
    Seek(f32),
    /// Seconds of animation per second.
    Speed(f32),
}

impl TrackControl {
    fn push(&mut self, instance: Option<Entity>, animation: &str, action: TrackAction) -> &mut Self {
        self.commands.push(TrackCommand { instance, animation: animation.to_owned(), action });
        self
    }

    pub fn play(&mut self, animation: &str) -> &mut Self {
        self.push(None, animation, TrackAction::Play)
    }

    pub fn stop(&mut self, animation: &str) -> &mut Self {
        self.push(None, animation, TrackAction::Stop)
    }

    pub fn seek(&mut self, animation: &str, seconds: f32) -> &mut Self {
        self.push(None, animation, TrackAction::Seek(seconds))
    }

    pub fn set_speed(&mut self, animation: &str, speed: f32) -> &mut Self {
        self.push(None, animation, TrackAction::Speed(speed))
    }

    /// Fire `trigger` in every instance's state machine `machine`: the
    /// transition from its state waiting for it starts.
    pub fn fire(&mut self, machine: &str, trigger: &str) -> &mut Self {
        self.triggers.push(TriggerCommand { instance: None, machine: machine.to_owned(), trigger: trigger.to_owned() });
        self
    }

    /// The triggers fired, in order.
    pub fn triggers(&self) -> &[TriggerCommand] {
        &self.triggers
    }

    /// The timelines a behaviour made that move `entity` are gone, from this step on: it stays as it is, and what
    /// waited for their end never runs.
    pub fn cancel(&mut self, entity: Entity) -> &mut Self {
        self.cancelled.push(entity);
        self
    }

    /// What's [`cancel`](Self::cancel)led.
    pub fn cancelled(&self) -> &[Entity] {
        &self.cancelled
    }

    /// The same, for one instance's animations only.
    pub fn on(&mut self, instance: Entity) -> InstanceTracks<'_> {
        InstanceTracks { control: self, instance }
    }

    /// The commands, in order.
    pub fn commands(&self) -> &[TrackCommand] {
        &self.commands
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty() && self.triggers.is_empty() && self.cancelled.is_empty()
    }

    /// Take the commands out, leaving it empty.
    pub fn take(&mut self) -> Vec<TrackCommand> {
        std::mem::take(&mut self.commands)
    }
}

/// [`TrackControl::on`]: one instance's animations.
pub struct InstanceTracks<'a> {
    control: &'a mut TrackControl,
    instance: Entity,
}

impl InstanceTracks<'_> {
    pub fn play(&mut self, animation: &str) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Play);
        self
    }

    pub fn stop(&mut self, animation: &str) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Stop);
        self
    }

    pub fn seek(&mut self, animation: &str, seconds: f32) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Seek(seconds));
        self
    }

    pub fn set_speed(&mut self, animation: &str, speed: f32) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Speed(speed));
        self
    }

    pub fn fire(&mut self, machine: &str, trigger: &str) -> &mut Self {
        let instance = Some(self.instance);
        self.control.triggers.push(TriggerCommand { instance, machine: machine.to_owned(), trigger: trigger.to_owned() });
        self
    }
}

/// Marked, so [`TrackControlLinks`] finds every block's.
impl Marked for TrackControl {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<TrackControl>(), info: Arc::new(PortType::merging::<TrackControl>()) }
    }
}

/// Links every block's unlinked `Out<TrackControl>` in a workstream's
/// Parallel phase to every unlinked `In<TrackControl>` there (the sim's
/// `Animate`, which drains them): game blocks write [`TrackControl`]
/// without a tag, as many as like. A late block; it does nothing when it
/// runs.
#[derive(Default)]
pub struct TrackControlLinks;

impl Ports for TrackControlLinks {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "Links every game block's track control (play, stop, seek, speed) to the block that plays the tracks."
    }
}

#[okami_block::block]
impl Block for TrackControlLinks {
    fn register_late(&mut self, r: &mut Registrar<'_>, unlinked: &[Unlinked]) {
        let of = |kind: InterfaceKind| {
            unlinked
                .iter()
                .filter(move |u| u.kind == kind && u.phase == Some(Phase::Parallel))
                .filter(|u| u.type_id == TypeId::of::<TrackControl>())
        };
        for to in of(InterfaceKind::In) {
            for from in of(InterfaceKind::Out) {
                // Same type, so this can't fail but for a bug: never panic in a build.
                let _ = r.connect_late(from.port, to.port);
            }
        }
    }
}

/// Several game blocks may write it: `Animate` drains them all.
impl Merge for TrackControl {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        self.commands.clear();
        self.triggers.clear();
        self.cancelled.clear();
    }
    /// Never called: copying isn't supported (see `supports`).
    fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
    fn drain(&mut self, other: &mut Self) {
        self.commands.append(&mut other.commands);
        self.triggers.append(&mut other.triggers);
        self.cancelled.append(&mut other.cancelled);
    }
}
