//! State machines (docs/design/state-machines.md): a scene file's
//! `[[machine]]`, `[[state]]` and `[[transition]]` tables, and how one
//! plays: which state it's in, which transition is under way, and the
//! animations to show now, each with a weight ([`MachinePlayer::layers`]),
//! blended by [`blend_values`] and [`blend_rotations`].
//!
//! ```toml
//! [[machine]]
//! name = "door"
//! initial = "closed"
//!
//! [[state]]
//! machine = "door"
//! name = "closed"
//! animations = ["shut"]
//!
//! [[state]]
//! machine = "door"
//! name = "open"
//! animations = ["ajar"]
//!
//! [[transition]]
//! machine = "door"
//! from = "closed"
//! to = "open"
//! trigger = "open"
//! duration = 0.4
//! ```

use glam::Quat;
use serde::{Deserialize, Serialize};

use crate::{Clip, Value};

/// A transition's `from` for every state of its machine.
pub const ANY: &str = "*";

/// At most this many transitions are taken in one [`MachinePlayer::advance`]
/// (states with nothing to play, each finishing at once, could chain for ever).
const MOST_IN_A_STEP: usize = 16;

/// A scene file's state machines: its `[[machine]]`, `[[state]]` and
/// `[[transition]]` tables (none: empty).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Machines {
    #[serde(default, rename = "machine", skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<MachineTable>,
    #[serde(default, rename = "state", skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<StateTable>,
    #[serde(default, rename = "transition", skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<TransitionTable>,
}

/// A `[[machine]]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineTable {
    pub name: String,
    /// The state it starts in (default: its first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial: Option<String>,
}

/// A `[[state]]`: the animations it plays from when it's entered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateTable {
    pub machine: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub animations: Vec<String>,
    /// Where the editor draws it (only for editing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<[f32; 2]>,
}

/// A `[[transition]]`: from a state (or any, [`ANY`]) to another, on a
/// trigger or when the state's animations end, blending over `duration`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransitionTable {
    pub machine: String,
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_finish: bool,
    /// Seconds of blending (0: a cut).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub duration: f32,
    /// Played on the way: it fades in over `duration`, plays to its end,
    /// then the target state starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<String>,
}

fn is_zero(x: &f32) -> bool {
    *x == 0.0
}

/// A machine ready to play: its states and transitions by index, its
/// animations by index into the scene's [`Clip`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    pub name: String,
    pub initial: usize,
    pub states: Vec<State>,
    pub transitions: Vec<Transition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub name: String,
    /// Indices into the clips.
    pub animations: Vec<usize>,
    /// Seconds until every animation has ended (`None`: one loops, so
    /// never; 0 when it plays none).
    pub finish: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    /// `None`: from any state.
    pub from: Option<usize>,
    pub to: usize,
    pub when: When,
    pub duration: f32,
    /// An index into the clips, and its length.
    pub animation: Option<(usize, f32)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum When {
    Trigger(String),
    /// When every animation of its state has ended.
    Finished,
}

impl Machines {
    /// Whether the tables make sense: see [`build`](Self::build).
    pub fn check(&self, clips: &[Clip]) -> Result<(), String> {
        self.build(clips).map(|_| ())
    }

    /// The triggers machine `machine`'s transitions wait for, each once, in
    /// file order.
    pub fn triggers(&self, machine: &str) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for t in self.transitions.iter().filter(|t| t.machine == machine) {
            if let Some(trigger) = t.trigger.as_deref()
                && !out.contains(&trigger)
            {
                out.push(trigger);
            }
        }
        out
    }

    /// Every machine, checked, ready to play against `clips` (the scene's
    /// animations): names unique and not empty, states and transitions
    /// naming a machine, `initial`, `from` and `to` naming its states, the
    /// animations named existing, a trigger or `on_finish` (not both),
    /// durations not negative.
    pub fn build(&self, clips: &[Clip]) -> Result<Vec<Machine>, String> {
        let clip = |name: &str, whose: &str| {
            clips
                .iter()
                .position(|c| c.animation.name == name)
                .ok_or_else(|| format!("{whose}: no animation is named `{name}`"))
        };
        let mut machines: Vec<Machine> = Vec::new();
        for (i, m) in self.machines.iter().enumerate() {
            if m.name.trim().is_empty() {
                return Err(format!("machine {}: it has no name", i + 1));
            }
            if machines.iter().any(|n| n.name == m.name) {
                return Err(format!("two machines are named `{}`", m.name));
            }
            machines.push(Machine { name: m.name.clone(), initial: 0, states: Vec::new(), transitions: Vec::new() });
        }
        let find = |machines: &[Machine], name: &str, whose: &str| {
            machines.iter().position(|m| m.name == name).ok_or_else(|| format!("{whose}: no machine is named `{name}`"))
        };
        for s in &self.states {
            let whose = format!("state `{}`", s.name);
            let at = find(&machines, &s.machine, &whose)?;
            if s.name.trim().is_empty() || s.name == ANY {
                return Err(format!("machine `{}`: a state's name is `{}`", s.machine, s.name));
            }
            if machines[at].states.iter().any(|o| o.name == s.name) {
                return Err(format!("machine `{}`: two states are named `{}`", s.machine, s.name));
            }
            let animations = s.animations.iter().map(|a| clip(a, &whose)).collect::<Result<Vec<_>, _>>()?;
            // Ends when its last non-looping animation does; a looping one never ends.
            let finish = match animations.iter().any(|&c| clips[c].cycle().is_some()) {
                true => None,
                false => Some(animations.iter().map(|&c| clips[c].length).fold(0.0, f32::max)),
            };
            machines[at].states.push(State { name: s.name.clone(), animations, finish });
        }
        for (m, table) in machines.iter_mut().zip(&self.machines) {
            if let Some(initial) = &table.initial {
                m.initial = m
                    .states
                    .iter()
                    .position(|s| &s.name == initial)
                    .ok_or_else(|| format!("machine `{}`: `initial` names no state (`{initial}`)", m.name))?;
            }
        }
        for t in &self.transitions {
            let whose = format!("transition `{}` → `{}`", t.from, t.to);
            let at = find(&machines, &t.machine, &whose)?;
            let state = |name: &str| {
                machines[at].states.iter().position(|s| s.name == name).ok_or_else(|| {
                    format!("{whose}: machine `{}` has no state `{name}`", t.machine)
                })
            };
            let from = if t.from == ANY { None } else { Some(state(&t.from)?) };
            let to = state(&t.to)?;
            let when = match (&t.trigger, t.on_finish) {
                (Some(_), true) => return Err(format!("{whose}: a `trigger` or `on_finish`, not both")),
                (Some(trigger), false) if !trigger.trim().is_empty() => When::Trigger(trigger.clone()),
                (None, true) if from.is_some() => When::Finished,
                (None, true) => return Err(format!("{whose}: from any state, it needs a `trigger`")),
                _ => return Err(format!("{whose}: it needs a `trigger` (a name) or `on_finish = true`")),
            };
            if !(t.duration.is_finite() && t.duration >= 0.0) {
                return Err(format!("{whose}: `duration` is {}: seconds, not negative", t.duration));
            }
            let animation = match &t.animation {
                Some(name) => {
                    let c = clip(name, &whose)?;
                    Some((c, clips[c].length))
                }
                None => None,
            };
            machines[at].transitions.push(Transition { from, to, when, duration: t.duration, animation });
        }
        Ok(machines)
    }
}

/// An animation to show: an index into the clips, seconds since it started
/// (for [`Clip::value_at`]), and how much of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layer {
    pub clip: usize,
    pub time: f32,
    pub weight: f32,
}

/// Where a machine is: its state, seconds since it was entered, and the
/// transition under way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MachinePlayer {
    pub state: usize,
    pub time: f32,
    pub running: Option<Running>,
}

/// A transition under way: its index, seconds since it began.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Running {
    pub transition: usize,
    pub time: f32,
}

impl MachinePlayer {
    /// In `machine`'s initial state, just entered.
    pub fn new(machine: &Machine) -> Self {
        Self { state: machine.initial, time: 0.0, running: None }
    }

    /// In state `state` (if it has one), just entered.
    pub fn enter(&mut self, machine: &Machine, state: usize) {
        if state < machine.states.len() {
            *self = Self { state, time: 0.0, running: None };
        }
    }

    /// The state it's in: during a transition, the one it's going to, as
    /// [`fire`](Self::fire) sees it.
    pub fn heading(&self, machine: &Machine) -> usize {
        self.running.and_then(|r| machine.transitions.get(r.transition)).map_or(self.state, |t| t.to)
    }

    /// The trigger `trigger`: the first transition from the state (its own,
    /// then those from any state) waiting for it starts. During a
    /// transition, it's looked for from the target, the transition ending
    /// at once. Whether one started.
    pub fn fire(&mut self, machine: &Machine, trigger: &str) -> bool {
        if machine.states.is_empty() {
            return false;
        }
        if let Some(running) = self.running {
            self.enter(machine, machine.transitions[running.transition].to);
        }
        let taken = Self::leaving(machine, self.state).find(|&i| machine.transitions[i].when == When::Trigger(trigger.to_owned()));
        match taken {
            Some(i) => {
                self.start(machine, i, 0.0);
                true
            }
            None => false,
        }
    }

    /// Transition `i` taken now, whatever it waits for (the editor's
    /// preview: a transition's row clicked): if it leaves the state (its
    /// own, or one from any state). During a transition, it's looked for
    /// from the target, the transition ending at once, as [`fire`](Self::fire)
    /// does. Whether it started.
    pub fn take(&mut self, machine: &Machine, i: usize) -> bool {
        if machine.states.is_empty() || i >= machine.transitions.len() {
            return false;
        }
        let state = self.running.map_or(self.state, |r| machine.transitions[r.transition].to);
        if machine.transitions[i].from.is_some_and(|from| from != state) {
            return false;
        }
        if self.running.is_some() {
            self.enter(machine, state);
        }
        self.start(machine, i, 0.0);
        true
    }

    /// The transitions from `state`: its own, then those from any state.
    fn leaving(machine: &Machine, state: usize) -> impl Iterator<Item = usize> + '_ {
        let own = (0..machine.transitions.len()).filter(move |&i| machine.transitions[i].from == Some(state));
        let any = (0..machine.transitions.len()).filter(|&i| machine.transitions[i].from.is_none());
        own.chain(any)
    }

    /// Transition `i` begins, `time` seconds ago (a cut enters its target).
    fn start(&mut self, machine: &Machine, i: usize, time: f32) {
        let t = &machine.transitions[i];
        if t.duration == 0.0 && t.animation.is_none() {
            self.enter(machine, t.to);
            self.time = time;
        } else {
            self.running = Some(Running { transition: i, time });
        }
    }

    /// Seconds until transition `t` ends: its animation's end (at least its
    /// duration), else its duration.
    fn end(t: &Transition) -> f32 {
        match t.animation {
            Some((_, length)) => length.max(t.duration),
            None => t.duration,
        }
    }

    /// `dt` seconds on: a transition that ends enters its target (with an
    /// animation of its own, the target starts then; else its animations,
    /// started with the transition, run on); a state whose animations all
    /// ended takes its `on_finish` transition.
    pub fn advance(&mut self, machine: &Machine, dt: f32) {
        self.advance_through(machine, dt, |_, _, _| {});
    }

    /// [`advance`](Self::advance), telling `played` what it played on the
    /// way: an animation (an index into the clips), from and to which time
    /// (seconds since it started). Not those faded out.
    pub fn advance_through(&mut self, machine: &Machine, dt: f32, mut played: impl FnMut(usize, f32, f32)) {
        if machine.states.is_empty() || !(dt.is_finite() && dt >= 0.0) {
            return;
        }
        let mut play = |clips: &[usize], from: f32, to: f32| clips.iter().for_each(|&clip| played(clip, from, to));
        let animations = |state: usize| &machine.states[state].animations[..];
        let was = *self;
        self.time += dt;
        match &mut self.running {
            None => play(animations(was.state), was.time, self.time),
            Some(running) => {
                let t = &machine.transitions[running.transition];
                let from = running.time;
                running.time += dt;
                // The state's, until they've faded out.
                let fades = (t.duration - from).clamp(0.0, dt);
                play(animations(was.state), was.time, was.time + fades);
                match t.animation {
                    Some((clip, _)) => play(&[clip], from, running.time.min(Self::end(t))),
                    None => play(animations(t.to), from, running.time),
                }
            }
        }
        for _ in 0..MOST_IN_A_STEP {
            if let Some(running) = self.running {
                let t = &machine.transitions[running.transition];
                let end = Self::end(t);
                if running.time < end {
                    return;
                }
                let over = running.time - end;
                // Its target's animations started with it, unless it had its own.
                let time = if t.animation.is_some() { over } else { running.time };
                if t.animation.is_some() {
                    play(animations(t.to), 0.0, over);
                }
                self.enter(machine, t.to);
                self.time = time;
                continue;
            }
            let state = &machine.states[self.state];
            let Some(finish) = state.finish else { return };
            if self.time < finish {
                return;
            }
            let Some(i) = Self::leaving(machine, self.state).find(|&i| machine.transitions[i].when == When::Finished) else {
                return;
            };
            let over = self.time - finish;
            self.start(machine, i, over);
            // (Begun `over` ago: a cut's target, or what the transition plays.)
            let t = &machine.transitions[i];
            match t.animation {
                Some((clip, _)) => play(&[clip], 0.0, over.min(Self::end(t))),
                None => play(animations(t.to), 0.0, over),
            }
        }
    }

    /// How far the transition under way is (0 to 1), if one is.
    pub fn progress(&self, machine: &Machine) -> Option<f32> {
        let running = self.running?;
        let end = Self::end(&machine.transitions[running.transition]);
        Some(if end > 0.0 { (running.time / end).clamp(0.0, 1.0) } else { 1.0 })
    }

    /// The animations to show now: the state's at weight 1; during a
    /// transition, the target's (or the transition's own animation) fading
    /// in over its duration and the state's fading out.
    pub fn layers(&self, machine: &Machine) -> Vec<Layer> {
        let mut out = Vec::new();
        self.each_layer(machine, |layer| out.push(layer));
        out
    }

    /// [`layers`](Self::layers), each given to `each`: no list made.
    pub fn each_layer(&self, machine: &Machine, mut each: impl FnMut(Layer)) {
        let Some(state) = machine.states.get(self.state) else { return };
        let mut all = |clips: &[usize], time, weight| clips.iter().for_each(|&clip| each(Layer { clip, time, weight }));
        let Some(running) = self.running else { return all(&state.animations, self.time, 1.0) };
        let t = &machine.transitions[running.transition];
        let w = if t.duration > 0.0 { (running.time / t.duration).clamp(0.0, 1.0) } else { 1.0 };
        if w < 1.0 {
            all(&state.animations, self.time, 1.0 - w);
        }
        match t.animation {
            Some((clip, _)) => all(&[clip], running.time, w),
            None => all(&machine.states[t.to].animations, running.time, w),
        }
    }
}

// ---- blending -------------------------------------------------------------------------------

/// Values weighed together: `Σ wᵢ·vᵢ + (1 − W)·base` while their weights
/// `W` add to less than 1 (with no base, or `W` at least 1: `Σ wᵢ·vᵢ / W`).
/// Values of another shape than the first's are left out. True or false:
/// whichever weighs more. `None`: none weighs anything.
pub fn blend_values(base: Option<Value>, samples: &[(f32, Value)]) -> Option<Value> {
    let first = samples.iter().find(|(w, _)| *w > 0.0)?.1;
    let mut sum = [0.0f32; 4];
    let mut total = 0.0;
    for (w, v) in samples.iter().filter(|(w, v)| *w > 0.0 && v.same_shape(&first)) {
        for (s, x) in sum.iter_mut().zip(v.as_slice()) {
            *s += w * x;
        }
        total += w;
    }
    let base = base.filter(|b| b.same_shape(&first));
    match base {
        Some(base) if total < 1.0 => {
            for (s, x) in sum.iter_mut().zip(base.as_slice()) {
                *s += (1.0 - total) * x;
            }
        }
        _ => sum.iter_mut().for_each(|s| *s /= total),
    }
    if first.as_bool().is_some() {
        return Some(Value::bool(sum[0] > 0.5));
    }
    Value::from_slice(&sum[..first.len()])
}

/// Rotations weighed together as [`blend_values`] does numbers: a
/// normalized weighted sum of quaternions, each turned to the same side as
/// the first (`q` and `−q` are one rotation), so between two rotations it
/// goes the short way.
///
/// `near`: the rotation shown last frame, if any. The short way flips when
/// a rotation still playing passes halfway round from the one it's
/// blending with (a spinning ring fading to rest), which would jump; so
/// if another way (other sides) lands nearer `near` by more than
/// [`KEEP_WAY`], that way is kept instead. The margin keeps the short way
/// where the ways barely differ (a blend just starting).
pub fn blend_rotations(base: Option<Quat>, samples: &[(f32, Quat)], near: Option<Quat>) -> Option<Quat> {
    // Gone through again for each way, rather than listed: this runs for every turning entity, every step.
    let weighed = samples.iter().filter(|(w, _)| *w > 0.0).map(|(w, q)| (*w, glam::Vec4::from(*q)));
    let total: f32 = weighed.clone().map(|(w, _)| w).sum();
    let first = weighed.clone().next()?.1;
    let rest = base.filter(|_| total < 1.0).map(|base| (1.0 - total, glam::Vec4::from(base)));
    let items = weighed.chain(rest);
    // One way: each on the first's side (bit i set: item i + 1 turned over).
    let way = |flips: u32| {
        let sum = items.clone().enumerate().fold(glam::Vec4::ZERO, |sum, (i, (w, q))| {
            let flipped = i > 0 && flips & (1 << (i - 1)) != 0;
            let sign = if (q.dot(first) < 0.0) != flipped { -1.0 } else { 1.0 };
            sum + q * (sign * w)
        });
        let q = Quat::from_vec4(sum);
        (q.length_squared() > 1e-12).then(|| q.normalize())
    };
    let short = way(0);
    // Up to 8 rotations at once (128 ways); more: the short way.
    let (Some(near), 2..=8) = (near, items.clone().count()) else { return short };
    let off = |q: Quat| 2.0 * q.dot(near).abs().min(1.0).acos();
    let short_off = short.map_or(f32::INFINITY, off);
    let best = (1..1u32 << (items.clone().count() - 1)).filter_map(way).map(|q| (off(q), q)).min_by(|a, b| a.0.total_cmp(&b.0));
    match best {
        Some((best_off, q)) if best_off + KEEP_WAY < short_off => Some(q),
        _ => short,
    }
}

/// How much nearer last frame's rotation another way must land than the
/// short way to be kept ([`blend_rotations`]): 2°.
pub const KEEP_WAY: f32 = 2.0 * std::f32::consts::PI / 180.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Animation;

    fn clip(name: &str, length: f32, looping: bool) -> Clip {
        Clip { animation: Animation { name: name.into(), length: Some(length), looping, autoplay: false }, tracks: Vec::new(), sounds: Vec::new(), poses: Vec::new(), length }
    }

    fn clips() -> Vec<Clip> {
        vec![clip("shut", 1.0, true), clip("ajar", 2.0, true), clip("swing", 1.0, false), clip("knock", 0.5, false)]
    }

    const DOOR: &str = r#"
[[machine]]
name = "door"
initial = "closed"

[[state]]
machine = "door"
name = "knocking"
animations = ["knock"]

[[state]]
machine = "door"
name = "closed"
animations = ["shut"]
place = [0.0, 10.0]

[[state]]
machine = "door"
name = "open"
animations = ["ajar"]

[[transition]]
machine = "door"
from = "closed"
to = "open"
trigger = "open"
duration = 0.5

[[transition]]
machine = "door"
from = "open"
to = "closed"
trigger = "close"
animation = "swing"
duration = 0.25

[[transition]]
machine = "door"
from = "*"
to = "knocking"
trigger = "knock"

[[transition]]
machine = "door"
from = "knocking"
to = "closed"
on_finish = true
"#;

    fn door() -> (Machines, Machine) {
        let machines: Machines = toml::from_str(DOOR).unwrap();
        let built = machines.build(&clips()).unwrap().remove(0);
        (machines, built)
    }

    fn weights(player: &MachinePlayer, machine: &Machine) -> Vec<(usize, f32, f32)> {
        player.layers(machine).iter().map(|l| (l.clip, l.time, l.weight)).collect()
    }

    fn close(a: &[(usize, f32, f32)], b: &[(usize, f32, f32)]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0 && (x.1 - y.1).abs() < 1e-5 && (x.2 - y.2).abs() < 1e-5)
    }

    #[test]
    fn reads_and_builds_the_file() {
        let (machines, door) = door();
        assert_eq!(machines.states[1].place, Some([0.0, 10.0]));
        assert_eq!(door.states[door.initial].name, "closed");
        assert_eq!(door.states[0].finish, Some(0.5), "knocking ends with its one animation");
        assert_eq!(door.states[1].finish, None, "a looping animation never ends");
        assert_eq!(door.transitions[2].from, None, "from any state");
        assert_eq!(machines.triggers("door"), ["open", "close", "knock"]);
    }

    #[test]
    fn mistakes_are_named() {
        let bad = |change: &str| {
            let text = DOOR.replacen(change.split('|').next().unwrap(), change.split('|').nth(1).unwrap(), 1);
            toml::from_str::<Machines>(&text).unwrap().check(&clips()).unwrap_err()
        };
        assert!(bad("initial = \"closed\"|initial = \"ajar\"").contains("`initial` names no state"));
        assert!(bad("animations = [\"shut\"]|animations = [\"slam\"]").contains("no animation is named `slam`"));
        assert!(bad("to = \"open\"|to = \"opened\"").contains("no state `opened`"));
        assert!(bad("trigger = \"open\"|on_finish = true\ntrigger = \"open\"").contains("not both"));
        assert!(bad("duration = 0.5|duration = -1.0").contains("not negative"));
        assert!(bad("machine = \"door\"\nname = \"open\"|machine = \"door\"\nname = \"closed\"").contains("two states"));
        assert!(bad("from = \"*\"\nto = \"knocking\"\ntrigger = \"knock\"|from = \"*\"\nto = \"knocking\"\non_finish = true").contains("from any state"));
    }

    #[test]
    fn a_trigger_blends_into_the_next_state() {
        let (_, door) = door();
        let mut player = MachinePlayer::new(&door);
        player.advance(&door, 1.0);
        assert!(close(&weights(&player, &door), &[(0, 1.0, 1.0)]), "closed: `shut`");
        assert!(!player.fire(&door, "close"), "no transition from `closed` waits for it");
        assert!(player.fire(&door, "open"));
        player.advance(&door, 0.2);
        // `shut` running on, fading out; `ajar` from the trigger, fading in.
        assert!(close(&weights(&player, &door), &[(0, 1.2, 0.6), (1, 0.2, 0.4)]), "{:?}", weights(&player, &door));
        assert_eq!(player.progress(&door), Some(0.4));
        player.advance(&door, 0.4);
        assert_eq!(door.states[player.state].name, "open");
        assert!(close(&weights(&player, &door), &[(1, 0.6, 1.0)]), "its animation runs on from the trigger");
    }

    #[test]
    fn a_transitions_animation_plays_before_its_target() {
        let (_, door) = door();
        let mut player = MachinePlayer::new(&door);
        player.enter(&door, 2); // open
        assert!(player.fire(&door, "close"));
        player.advance(&door, 0.5);
        assert!(close(&weights(&player, &door), &[(2, 0.5, 1.0)]), "faded in over 0.25 s");
        player.advance(&door, 0.75);
        assert_eq!(door.states[player.state].name, "closed", "once `swing` ended");
        assert!(close(&weights(&player, &door), &[(0, 0.25, 1.0)]), "`shut` from when `swing` ended");
    }

    /// A ring spinning while it fades halfway to rest: the short way back
    /// flips as it passes 180° from rest; kept near last frame, it doesn't
    /// jump, and a blend just starting still takes the short way.
    #[test]
    fn a_rotation_fading_out_keeps_its_way_past_halfway_round() {
        let turned = |degrees: f32| Quat::from_rotation_y(degrees.to_radians());
        let angle = |a: Quat, b: Quat| 2.0 * a.dot(b).abs().min(1.0).acos().to_degrees();
        let half = |degrees: f32, near| blend_rotations(Some(Quat::IDENTITY), &[(0.5, turned(degrees))], near).unwrap();
        // The short way alone: 179° and 181° blend to ~90° and ~270°.
        assert!(angle(half(179.0, None), half(181.0, None)) > 170.0, "it would jump");
        // Kept near last frame: a degree's turn moves it half a degree.
        let mut shown = half(170.0, None);
        for step in 1..=40 {
            let next = half(170.0 + step as f32, Some(shown));
            assert!(angle(shown, next) < 0.6, "no jump at {}°", 170 + step);
            shown = next;
        }
        assert!(angle(shown, turned(105.0)) < 0.1, "210° halfway to rest the long way: 105°, not 285°");
        // Starting a blend from 260° (shown as it was): the short way, on through 360.
        let start = blend_rotations(Some(Quat::IDENTITY), &[(0.99, turned(260.0))], Some(turned(259.0))).unwrap();
        assert!(angle(start, turned(260.0 + 0.01 * 100.0)) < 0.3, "the short way: {}", angle(start, turned(261.0)));
        // One rotation alone, or none to keep near: as before.
        let alone = blend_rotations(None, &[(1.0, turned(200.0))], Some(Quat::IDENTITY)).unwrap();
        assert!(angle(alone, turned(200.0)) < 1e-3);
    }

    /// What's told of playing, each animation's together: every moment once.
    #[test]
    fn what_it_plays_is_told_once() {
        let (_, door) = door();
        let played = |player: &mut MachinePlayer, dt: f32, steps: usize| {
            let mut spans: Vec<(usize, f32, f32)> = Vec::new();
            for _ in 0..steps {
                player.advance_through(&door, dt, |clip, from, to| match spans.iter_mut().find(|s| s.0 == clip && (s.2 - from).abs() < 1e-5) {
                    Some(span) => span.2 = to,
                    None if to > from => spans.push((clip, from, to)),
                    None => {}
                });
            }
            spans
        };
        // `shut` until it has faded out, `ajar` from the trigger on.
        let mut player = MachinePlayer::new(&door);
        player.fire(&door, "open");
        let spans = played(&mut player, 0.2, 5);
        assert!(close(&spans, &[(0, 0.0, 0.5), (1, 0.0, 1.0)]), "{spans:?}");
        // `ajar` fades out over 0.25; then `swing` to its end, then `shut` from its start.
        player.fire(&door, "close");
        let spans = played(&mut player, 0.2, 7);
        assert!(close(&spans, &[(1, 1.0, 1.25), (2, 0.0, 1.0), (0, 0.0, 0.4)]), "{spans:?}");
        // Past its end and on, in one step.
        player.fire(&door, "knock");
        let spans = played(&mut player, 0.7, 1);
        assert!(close(&spans, &[(3, 0.0, 0.7), (0, 0.0, 0.2)]), "{spans:?}");
    }

    #[test]
    fn a_transition_taken_by_hand_only_from_its_state() {
        let (_, door) = door();
        let mut player = MachinePlayer::new(&door);
        let leaving_closed = (0..door.transitions.len()).find(|&i| door.transitions[i].from == Some(player.state)).unwrap();
        let elsewhere = (0..door.transitions.len()).find(|&i| door.transitions[i].from.is_some_and(|f| f != player.state)).unwrap();
        let mut probe = player;
        assert!(!probe.take(&door, elsewhere), "not from this state");
        assert_eq!(probe.state, player.state);
        assert!(player.take(&door, leaving_closed));
        let to = door.transitions[leaving_closed].to;
        assert!(player.running.is_some() || player.state == to, "started");
        assert!(!player.take(&door, door.transitions.len()), "no such transition");
    }

    #[test]
    fn any_state_triggers_and_finishing_move_on() {
        let (_, door) = door();
        let mut player = MachinePlayer::new(&door);
        assert!(player.fire(&door, "knock"), "from any state");
        assert_eq!(door.states[player.state].name, "knocking", "a cut");
        player.advance(&door, 0.7);
        assert_eq!(door.states[player.state].name, "closed", "`knock` ended: on to `closed`");
        assert!((player.time - 0.2).abs() < 1e-5, "the time past the end carried on");
    }

    #[test]
    fn a_trigger_during_a_transition_starts_from_its_target() {
        let (_, door) = door();
        let mut player = MachinePlayer::new(&door);
        player.fire(&door, "open");
        player.advance(&door, 0.1);
        assert!(player.fire(&door, "close"), "taken from `open`");
        assert_eq!(player.running.map(|r| r.transition), Some(1));
    }

    #[test]
    fn values_blend_with_the_base_until_they_weigh_one() {
        let v = |x: &[f32]| Value::from_slice(x).unwrap();
        let blended = blend_values(Some(v(&[0.0, 0.0])), &[(0.25, v(&[4.0, 8.0]))]).unwrap();
        assert_eq!(blended.as_slice(), [1.0, 2.0]);
        let blended = blend_values(None, &[(0.5, v(&[2.0])), (1.5, v(&[6.0]))]).unwrap();
        assert_eq!(blended.as_slice(), [5.0]);
        assert_eq!(blend_values(Some(v(&[1.0])), &[(0.0, v(&[9.0]))]), None, "nothing weighs: the caller keeps its value");
        let half = blend_rotations(None, &[(0.5, Quat::IDENTITY), (0.5, -Quat::from_rotation_y(1.0))], None).unwrap();
        assert!(half.angle_between(Quat::from_rotation_y(0.5)) < 1e-3, "the short way, whatever the sign");
    }

    #[test]
    fn true_and_false_blend_to_the_heavier() {
        let (on, off) = (Value::bool(true), Value::bool(false));
        assert_eq!(blend_values(None, &[(0.6, on), (0.4, off)]), Some(on));
        assert_eq!(blend_values(None, &[(0.4, on), (0.6, off)]), Some(off));
        assert_eq!(blend_values(Some(on), &[(0.3, off)]), Some(on), "the file's, while it weighs more");
        assert_eq!(blend_values(Some(Value::number(1.0)), &[(0.3, off)]), Some(off), "a number isn't one");
    }
}
