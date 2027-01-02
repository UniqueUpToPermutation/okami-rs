//! Animation trees (docs/design/third-person.md §2): which of a character's
//! clips are played now, each how much, and where in it. A tree is a content
//! file, `person.animation.toml`, that any number of characters share:
//!
//! ```toml
//! clips = "models/person.glb"       # where clips named without a path are
//! root = "body"                     # the node that's shown
//!
//! [stride]                          # clips that walk keep step with each other, and with the ground
//! by = "velocity"                   # how fast the character goes, in m/s: right, ahead
//! feet = ["foot_l", "foot_r"]
//!
//! [feet]                            # stay where they're put down, on slopes and stairs too
//! joints = ["foot_l", "foot_r"]
//! toes = ["ball_l", "ball_r"]
//! when = { grounded = true }
//!
//! [parameters]                      # what the game sets (`TreeValues`), and what it starts as
//! velocity = { from = "velocity", smooth = 0.1 }   # measured, unless the game sets it
//! grounded = true
//!
//! [nodes.move]
//! op = "blend_2d"
//! by = "velocity"
//! points = [
//!   { clip = "Idle", at = [0, 0] },
//!   { clip = "Walk", at = [0, 1.0] },          # blended by the stride's velocity, `at` is how
//!   { clip = "Run", at = [0, 5.4] },           # fast the clip walks
//!   { clip = "Run_Right", at = [3.2, 0] },
//! ]
//!
//! [nodes.body]
//! op = "states"
//! initial = "move"
//! states = { move = { node = "move" }, fall = { clip = "Fall" } }
//! transitions = [
//!   { from = "move", to = "fall", when = { grounded = false }, duration = 0.2 },
//!   { from = "fall", to = "move", when = { grounded = true }, duration = 0.1 },
//! ]
//! ```
//!
//! [`TreeFile`] is the file, [`Tree`] is it checked, its names numbers.
//! Where a character is in it is a [`TreeState`], all there is to keep:
//! [`Tree::advance`] moves it on, and the pose is worked out from it by
//! who has the clips (okami-sim).
//!
//! **Steps are matched** by one *stride* for the whole tree, 0 to 1 over a
//! left and a right step. Every clip that [walks](ClipUse::moves) is played at
//! that point of its own stride, so blending them never crosses legs, and the
//! stride goes on as fast as makes the blend's steps cover the ground the
//! character does.

use std::collections::BTreeMap;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::{Value, machine::ANY};

/// Transitions one machine takes in one step, at most (states could pass it
/// round for ever).
const MOST_IN_A_STEP: usize = 8;
/// States blended at once in one machine, at most: the oldest is let go.
const MOST_ACTIVE: usize = 4;
/// Points of a blend, at most.
const MOST_POINTS: usize = 32;
/// The stride goes at most this much faster than the clips were recorded.
pub const FASTEST_STRIDE: f32 = 2.0;
/// A blend's nodes, each a `f32` of it.
pub type Shares = [(usize, f32); 3];

/// A `.animation.toml` file: see the [module docs](self).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clips: Option<String>,
    pub root: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stride: Option<StrideTable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feet: Option<FeetTable>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, ParameterTable>,
    pub nodes: BTreeMap<String, NodeTable>,
    /// Where each node is in the editor's graph; a state's, and any state's, by [`state_place`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub layout: BTreeMap<String, [f32; 2]>,
}

/// Node `node`'s state `state` (or [`ANY`]) in [`TreeFile::layout`].
pub fn state_place(node: &str, state: &str) -> String {
    format!("{node}/{state}")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrideTable {
    /// The parameter that's the character's velocity.
    pub by: String,
    /// The joints of the left foot and the right.
    pub feet: [String; 2],
}

/// Feet that hold the ground: each leg is its foot's joint and the two it hangs from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeetTable {
    /// The left foot's (its ankle) and the right's.
    pub joints: [String; 2],
    /// What they stand on last: the balls of the feet, or the toes.
    pub toes: [String; 2],
    /// Only while all of these hold; not in the air.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub when: BTreeMap<String, TestTable>,
}

/// A parameter: what it starts as, or a table saying more.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParameterTable {
    Value(Value),
    More(MoreTable),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoreTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Measured>,
    /// Seconds it takes to go most of the way (63%) to what it's set to.
    #[serde(default)]
    pub smooth: f32,
}

/// What a parameter can be measured from: how the character's entity moves,
/// seen from the character, which looks along its +Z (as glTF files' do).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Measured {
    /// To its right and ahead, m/s.
    Velocity,
    /// Over the ground, m/s.
    Speed,
    /// To its right, degrees a second.
    Turning,
}

impl Measured {
    fn zero(self) -> Value {
        match self {
            Self::Velocity => vec2(Vec2::ZERO),
            Self::Speed | Self::Turning => Value::number(0.0),
        }
    }
}

/// A clip or another node, and how the clip is played.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looping: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moves: Option<[f32; 2]>,
    /// A blend's: where the parameter has to be for only this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum NodeTable {
    Clip {
        clip: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speed: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        looping: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        moves: Option<[f32; 2]>,
    },
    /// Between the two points a number is between.
    Blend {
        by: String,
        points: Vec<PartTable>,
    },
    /// Between the three points a pair of numbers is between.
    #[serde(rename = "blend_2d")]
    Blend2d {
        by: String,
        points: Vec<PartTable>,
    },
    States {
        initial: String,
        states: BTreeMap<String, PartTable>,
        #[serde(default)]
        transitions: Vec<TreeTransitionTable>,
    },
    /// `over` laid over `base`, on some of the joints.
    Layer {
        base: String,
        over: String,
        /// These and all that hang from them.
        joints: Vec<String>,
        /// How much of `over`: a number, or a parameter's name.
        #[serde(default = "whole")]
        weight: AmountTable,
    },
    /// `base`, turned about the vertical along a chain of joints, each by as
    /// much, until the last of them (the head) looks `by` degrees to the
    /// character's right, whichever way `base` had it.
    Look {
        base: String,
        /// From the lowest up: each hangs from the one before it.
        joints: Vec<String>,
        by: String,
        #[serde(default = "whole")]
        weight: AmountTable,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AmountTable {
    Number(f32),
    Parameter(String),
}

fn whole() -> AmountTable {
    AmountTable::Number(1.0)
}

/// Taken once all of `when` holds, and, with `on_finish`, the state's clip ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeTransitionTable {
    /// A state, or `"*"`: any other than `to`.
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub when: BTreeMap<String, TestTable>,
    /// So that it's over as the clip is: it begins `duration` before its end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_finish: bool,
    /// Seconds of blending.
    #[serde(default)]
    pub duration: f32,
}

/// What a parameter has to be: true or false, or a number (a pair's length)
/// in a range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TestTable {
    Is(bool),
    Within(WithinTable),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WithinTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub below: Option<f32>,
}

/// A tree, checked, its names numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    pub parameters: Vec<Parameter>,
    pub clips: Vec<ClipUse>,
    pub nodes: Vec<Node>,
    pub root: usize,
    pub machines: Vec<TreeMachine>,
    pub stride: Option<Stride>,
    pub feet: Option<Feet>,
}

/// See [`FeetTable`].
#[derive(Debug, Clone, PartialEq)]
pub struct Feet {
    pub joints: [String; 2],
    pub toes: [String; 2],
    pub when: Vec<(usize, Test)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    pub name: String,
    pub value: Value,
    pub from: Option<Measured>,
    pub smooth: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stride {
    pub by: usize,
    pub feet: [String; 2],
}

/// A clip as some node plays it.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipUse {
    /// The asset's.
    pub path: String,
    pub speed: f32,
    pub looping: bool,
    /// It walks: how fast the ground goes by under it at this `speed`, in m/s
    /// to the right and ahead. Played by the tree's stride.
    pub moves: Option<Vec2>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Clip(usize),
    /// By a number: points in order, each its node.
    Line { by: usize, points: Vec<(f32, usize)> },
    Plane { by: usize, plane: Plane, nodes: Vec<usize> },
    States(usize),
    Layer { base: usize, over: usize, joints: Vec<String>, weight: Amount },
    Look { base: usize, joints: Vec<String>, by: usize, weight: Amount },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Amount {
    Number(f32),
    Parameter(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TreeMachine {
    pub initial: usize,
    /// Each its name and node.
    pub states: Vec<(String, usize)>,
    pub transitions: Vec<TreeTransition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TreeTransition {
    pub from: Option<usize>,
    pub to: usize,
    pub when: Vec<(usize, Test)>,
    /// The clip whose end it waits for.
    pub finish: Option<usize>,
    pub duration: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Test {
    Is(bool),
    Within { above: f32, below: f32 },
}

impl Test {
    fn holds(self, value: &Value) -> bool {
        match self {
            Self::Is(on) => value.as_bool() == Some(on),
            Self::Within { above, below } => {
                let size = match value.as_slice() {
                    [x] => *x,
                    more => more.iter().map(|x| x * x).sum::<f32>().sqrt(),
                };
                size > above && size < below
            }
        }
    }
}

fn all_hold(when: &[(usize, Test)], values: &[Value]) -> bool {
    when.iter().all(|(p, test)| values.get(*p).is_some_and(|v| test.holds(v)))
}

/// Where a character is in its tree: all that's kept from step to step.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TreeState {
    /// Seconds since it started.
    pub time: f64,
    /// Where it is in its stride, 0 to 1: at 0 the left foot is furthest ahead.
    pub stride: f32,
    /// The parameters, smoothed.
    pub values: Vec<Value>,
    /// The machines' states that show, each machine's oldest first.
    pub active: Vec<Active>,
}

/// A state of a machine that shows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Active {
    pub machine: usize,
    pub state: usize,
    /// Seconds since it was entered.
    pub time: f64,
    /// Seconds it takes to cover what was there before.
    pub duration: f32,
}

impl Active {
    /// How much of what was there before it covers, 0 to 1: slowly at first and at last.
    pub fn covers(&self) -> f32 {
        if f64::from(self.duration) <= self.time {
            return 1.0;
        }
        let t = (self.time as f32 / self.duration).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

fn vec2(v: Vec2) -> Value {
    Value::vector(&v.to_array()).unwrap_or(Value::number(0.0))
}

fn as_vec2(value: &Value) -> Option<Vec2> {
    match value.as_slice() {
        &[x, y] => Some(Vec2::new(x, y)),
        _ => None,
    }
}

fn kind(value: &Value) -> &'static str {
    match (value.as_bool(), value.len()) {
        (Some(_), _) => "true or false",
        (_, 1) => "a number",
        _ => "a pair of numbers",
    }
}

/// How a node table becomes a [`Node`]: what's been made so far.
struct Builder<'a> {
    file: &'a TreeFile,
    tree: Tree,
    /// The nodes' names, each its place.
    names: Vec<&'a str>,
}

impl TreeFile {
    /// Every name found and every number sensible, or what isn't.
    pub fn build(&self) -> Result<Tree, String> {
        let mut parameters = Vec::new();
        for (name, table) in &self.parameters {
            let (value, from, smooth) = match table {
                ParameterTable::Value(value) => (Some(*value), None, 0.0),
                ParameterTable::More(more) => (more.value, more.from, more.smooth),
            };
            let value = value.or(from.map(Measured::zero)).ok_or_else(|| format!("parameter `{name}`: what it starts as (`value`) is missing"))?;
            if value.len() > 2 || !value.as_slice().iter().all(|x| x.is_finite()) {
                return Err(format!("parameter `{name}`: a number, a pair of them, or true or false"));
            }
            if from.is_some_and(|from| !from.zero().same_shape(&value)) {
                return Err(format!("parameter `{name}`: what it's measured from isn't {}", kind(&value)));
            }
            if !(0.0..=60.0).contains(&smooth) {
                return Err(format!("parameter `{name}`: `smooth` is {smooth}: seconds, 0 to 60"));
            }
            parameters.push(Parameter { name: name.clone(), value, from, smooth });
        }
        let names: Vec<&str> = self.nodes.keys().map(String::as_str).collect();
        let tree = Tree { parameters, clips: Vec::new(), nodes: Vec::new(), root: 0, machines: Vec::new(), stride: None, feet: None };
        let mut b = Builder { file: self, tree, names };
        if let Some(stride) = &self.stride {
            let by = b.parameter(&stride.by, &vec2(Vec2::ZERO), "stride")?;
            b.tree.stride = Some(Stride { by, feet: stride.feet.clone() });
        }
        if let Some(feet) = &self.feet {
            b.tree.feet = Some(Feet { joints: feet.joints.clone(), toes: feet.toes.clone(), when: b.tests(&feet.when, "feet")? });
        }
        b.tree.root = b.node(&self.root, "root")?;
        // The named ones have their places; what they're made of comes after.
        b.tree.nodes.resize(self.nodes.len(), Node::Clip(0));
        for (at, (name, table)) in self.nodes.iter().enumerate() {
            b.tree.nodes[at] = b.make(table, &format!("node `{name}`"))?;
        }
        b.tree.check_shape(&b.names)?;
        Ok(b.tree)
    }
}

impl Builder<'_> {
    fn node(&self, name: &str, whose: &str) -> Result<usize, String> {
        self.names.iter().position(|n| *n == name).ok_or_else(|| format!("{whose}: no node is named `{name}`"))
    }

    fn parameter(&self, name: &str, like: &Value, whose: &str) -> Result<usize, String> {
        let found = self.tree.parameters.iter().position(|p| p.name == name).ok_or_else(|| format!("{whose}: no parameter is named `{name}`"))?;
        let value = &self.tree.parameters[found].value;
        if !value.same_shape(like) {
            return Err(format!("{whose}: `{name}` is {}, not {}", kind(value), kind(like)));
        }
        Ok(found)
    }

    fn clip(&mut self, clip: &str, speed: Option<f32>, looping: Option<bool>, moves: Option<[f32; 2]>, whose: &str) -> Result<usize, String> {
        let path = match &self.file.clips {
            _ if clip.contains(['#', '/']) => clip.to_owned(),
            Some(file) => format!("{file}#anim.{clip}"),
            None => return Err(format!("{whose}: where is clip `{clip}`? Its path, or the file they're all in as `clips`")),
        };
        let speed = speed.unwrap_or(1.0);
        if !speed.is_finite() {
            return Err(format!("{whose}: `speed` is {speed}"));
        }
        let looping = looping.unwrap_or(true);
        let moves = moves.map(Vec2::from_array).filter(|m| *m != Vec2::ZERO);
        if let Some(moves) = moves {
            if !moves.is_finite() {
                return Err(format!("{whose}: `moves` isn't a velocity"));
            }
            if self.tree.stride.is_none() {
                return Err(format!("{whose}: clip `{clip}` walks (`moves`): the tree needs a [stride]"));
            }
            if !looping || speed == 0.0 {
                return Err(format!("{whose}: clip `{clip}` walks (`moves`): it goes round, at some speed"));
            }
        }
        self.tree.clips.push(ClipUse { path, speed, looping, moves });
        Ok(self.tree.clips.len() - 1)
    }

    fn weight(&self, weight: &AmountTable, whose: &str) -> Result<Amount, String> {
        Ok(match weight {
            AmountTable::Number(x) if (0.0..=1.0).contains(x) => Amount::Number(*x),
            AmountTable::Number(x) => return Err(format!("{whose}: `weight` is {x}: 0 to 1")),
            AmountTable::Parameter(name) => Amount::Parameter(self.parameter(name, &Value::number(0.0), whose)?),
        })
    }

    /// A part of a node: the node it names, or a new one for its clip.
    fn part(&mut self, part: &PartTable, moves: Option<[f32; 2]>, whose: &str) -> Result<usize, String> {
        match (&part.node, &part.clip) {
            (Some(node), None) => {
                if part.speed.is_some() || part.looping.is_some() || part.moves.is_some() {
                    return Err(format!("{whose}: `speed`, `looping` and `moves` are a clip's, not a node's"));
                }
                self.node(node, whose)
            }
            (None, Some(clip)) => {
                let clip = self.clip(clip, part.speed, part.looping, part.moves.or(moves), whose)?;
                self.tree.nodes.push(Node::Clip(clip));
                Ok(self.tree.nodes.len() - 1)
            }
            _ => Err(format!("{whose}: a `clip` or a `node`, one of them")),
        }
    }

    fn make(&mut self, table: &NodeTable, whose: &str) -> Result<Node, String> {
        Ok(match table {
            NodeTable::Clip { clip, speed, looping, moves } => Node::Clip(self.clip(clip, *speed, *looping, *moves, whose)?),
            NodeTable::Blend { by, points } => {
                let by = self.parameter(by, &Value::number(0.0), whose)?;
                let mut made = Vec::new();
                for part in points {
                    let at = part.at.as_ref().filter(|v| v.is_number()).map(|v| v.as_slice()[0]).ok_or_else(|| format!("{whose}: a point without `at`, a number"))?;
                    made.push((at, self.part(part, None, whose)?));
                }
                made.sort_by(|a, b| a.0.total_cmp(&b.0));
                if made.is_empty() || !made.iter().all(|p| p.0.is_finite()) || made.windows(2).any(|w| w[0].0 == w[1].0) {
                    return Err(format!("{whose}: its points: at least one, no two at one place"));
                }
                Node::Line { by, points: made }
            }
            NodeTable::Blend2d { by, points } => {
                let by = self.parameter(by, &vec2(Vec2::ZERO), whose)?;
                let strides = self.tree.stride.as_ref().is_some_and(|s| s.by == by);
                let (mut places, mut nodes) = (Vec::new(), Vec::new());
                for part in points {
                    let at = part.at.as_ref().and_then(as_vec2).ok_or_else(|| format!("{whose}: a point without `at`, a pair of numbers"))?;
                    places.push(at);
                    nodes.push(self.part(part, strides.then_some(at.to_array()), whose)?);
                }
                Node::Plane { by, plane: Plane::new(places).map_err(|why| format!("{whose}: {why}"))?, nodes }
            }
            NodeTable::States { initial, states, transitions } => {
                let mut made = Vec::new();
                for (name, part) in states {
                    if part.at.is_some() {
                        return Err(format!("{whose}: `at` is a blend's, not a state's"));
                    }
                    made.push((name.clone(), self.part(part, None, &format!("{whose}: state `{name}`"))?));
                }
                let state = |name: &str| made.iter().position(|(n, _)| n == name).ok_or_else(|| format!("{whose}: no state is named `{name}`"));
                let initial = state(initial)?;
                let transitions = transitions.iter().map(|t| {
                    let from = if t.from == ANY { None } else { Some(state(&t.from)?) };
                    self.transition(t, from, state(&t.to)?, from.map(|s| made[s].1), &format!("{whose}: `{}` → `{}`", t.from, t.to))
                });
                let transitions = transitions.collect::<Result<_, String>>()?;
                self.tree.machines.push(TreeMachine { initial, states: made, transitions });
                Node::States(self.tree.machines.len() - 1)
            }
            NodeTable::Layer { base, over, joints, weight } => {
                let weight = self.weight(weight, whose)?;
                if joints.is_empty() {
                    return Err(format!("{whose}: no `joints` to lay it on"));
                }
                Node::Layer { base: self.node(base, whose)?, over: self.node(over, whose)?, joints: joints.clone(), weight }
            }
            NodeTable::Look { base, joints, by, weight } => {
                let weight = self.weight(weight, whose)?;
                if joints.is_empty() {
                    return Err(format!("{whose}: no `joints` to turn"));
                }
                Node::Look { base: self.node(base, whose)?, joints: joints.clone(), by: self.parameter(by, &Value::number(0.0), whose)?, weight }
            }
        })
    }

    fn tests(&self, when: &BTreeMap<String, TestTable>, whose: &str) -> Result<Vec<(usize, Test)>, String> {
        let test = |(name, test): (&String, &TestTable)| {
            Ok(match test {
                TestTable::Is(on) => (self.parameter(name, &Value::bool(true), whose)?, Test::Is(*on)),
                TestTable::Within(within) => {
                    let found = self.tree.parameters.iter().position(|p| p.name == *name && p.value.as_bool().is_none());
                    let found = found.ok_or_else(|| format!("{whose}: no number is named `{name}`"))?;
                    (found, Test::Within { above: within.above.unwrap_or(f32::NEG_INFINITY), below: within.below.unwrap_or(f32::INFINITY) })
                }
            })
        };
        when.iter().map(test).collect()
    }

    fn transition(&self, t: &TreeTransitionTable, from: Option<usize>, to: usize, leaves: Option<usize>, whose: &str) -> Result<TreeTransition, String> {
        if !(0.0..=60.0).contains(&t.duration) {
            return Err(format!("{whose}: `duration` is {}: seconds, 0 to 60", t.duration));
        }
        if t.when.is_empty() && !t.on_finish {
            return Err(format!("{whose}: what does it wait for? `when`, or `on_finish`"));
        }
        let when = self.tests(&t.when, whose)?;
        // (A node's clip may not be made yet: by its table.)
        let finish = match leaves.filter(|_| t.on_finish) {
            Some(node) => match self.tree.nodes.get(node) {
                Some(Node::Clip(clip)) if node >= self.names.len() && !self.tree.clips[*clip].looping && self.tree.clips[*clip].speed > 0.0 => Some(*clip),
                _ => return Err(format!("{whose}: `on_finish` is for a state that's a `clip`, with `looping = false`")),
            },
            None if t.on_finish => return Err(format!("{whose}: `on_finish` needs to know the state it's from")),
            None => None,
        };
        Ok(TreeTransition { from, to, when, finish, duration: t.duration })
    }
}

impl Tree {
    /// What each node is made of.
    fn parts(&self, node: usize) -> Vec<usize> {
        match &self.nodes[node] {
            Node::Clip(_) => Vec::new(),
            Node::Line { points, .. } => points.iter().map(|p| p.1).collect(),
            Node::Plane { nodes, .. } => nodes.clone(),
            Node::States(machine) => self.machines[*machine].states.iter().map(|s| s.1).collect(),
            Node::Layer { base, over, .. } => vec![*base, *over],
            Node::Look { base, .. } => vec![*base],
        }
    }

    /// No node is made of itself, nor a state of states (each machine is in
    /// one state, whoever shows it).
    fn check_shape(&self, names: &[&str]) -> Result<(), String> {
        fn walk(tree: &Tree, node: usize, above: &mut Vec<usize>, names: &[&str]) -> Result<(), String> {
            let name = |n: usize| names.get(n).copied().unwrap_or("a clip");
            if above.contains(&node) {
                return Err(format!("node `{}` is made of itself", name(node)));
            }
            if matches!(tree.nodes[node], Node::States(_))
                && let Some(outer) = above.iter().find(|n| matches!(tree.nodes[**n], Node::States(_)))
            {
                return Err(format!("node `{}`: its states can't have states (`{}`) in them", name(*outer), name(node)));
            }
            above.push(node);
            tree.parts(node).into_iter().try_for_each(|part| walk(tree, part, above, names))?;
            above.pop();
            Ok(())
        }
        (0..self.nodes.len()).try_for_each(|node| walk(self, node, &mut Vec::new(), names))
    }

    /// Whether its feet hold the ground now.
    pub fn holds_feet(&self, state: &TreeState) -> bool {
        self.feet.as_ref().is_some_and(|feet| all_hold(&feet.when, &state.values))
    }

    /// Just started, with the parameters as they are.
    pub fn start(&self, values: &[Value]) -> TreeState {
        let active = self.machines.iter().enumerate().map(|(machine, m)| Active { machine, state: m.initial, time: 0.0, duration: 0.0 });
        TreeState { time: 0.0, stride: 0.0, values: values.to_vec(), active: active.collect() }
    }

    /// `dt` seconds on, the parameters going to `values`. `length`: a clip's, in seconds.
    pub fn advance(&self, state: &mut TreeState, dt: f32, values: &[Value], length: impl Fn(usize) -> f32) {
        for ((value, to), parameter) in state.values.iter_mut().zip(values).zip(&self.parameters) {
            *value = match Value::from_slice(value.as_slice()) {
                Some(from) if to.as_bool().is_none() && parameter.smooth > 0.0 && from.same_shape(to) => {
                    let t = 1.0 - (-dt / parameter.smooth).exp();
                    let mut mixed = [0.0; 4];
                    mixed.iter_mut().zip(from.as_slice().iter().zip(to.as_slice())).for_each(|(m, (a, b))| *m = a + (b - a) * t);
                    Value::from_slice(&mixed[..to.len()]).unwrap_or(*to)
                }
                _ => *to,
            };
        }
        state.time += f64::from(dt);
        state.active.iter_mut().for_each(|a| a.time += f64::from(dt));
        for machine in 0..self.machines.len() {
            self.take_transitions(machine, state, &length);
        }
        let pace = self.pace(state, &length);
        state.stride = (state.stride + pace * dt).rem_euclid(1.0);
    }

    fn take_transitions(&self, machine: usize, state: &mut TreeState, length: &impl Fn(usize) -> f32) {
        let transitions = &self.machines[machine].transitions;
        for _ in 0..MOST_IN_A_STEP {
            let Some(now) = state.active.iter().rfind(|a| a.machine == machine).copied() else { return };
            let ready = |t: &&TreeTransition| {
                let ending = t.finish.is_none_or(|clip| {
                    let long = length(clip) / self.clips[clip].speed;
                    now.time >= f64::from((long - t.duration).max(0.0))
                });
                ending && all_hold(&t.when, &state.values)
            };
            let own = transitions.iter().filter(|t| t.from == Some(now.state));
            let any = transitions.iter().filter(|t| t.from.is_none() && t.to != now.state);
            let Some(t) = own.chain(any).find(ready) else { break };
            state.active.push(Active { machine, state: t.to, time: 0.0, duration: t.duration });
        }
        // What's wholly covered doesn't show.
        let its = |a: &Active| a.machine == machine;
        let count = state.active.iter().filter(|a| its(a)).count();
        let covered = state.active.iter().filter(|a| its(a)).enumerate().filter(|(_, a)| a.covers() >= 1.0).last().map_or(0, |(i, _)| i);
        let gone = covered.max(count.saturating_sub(MOST_ACTIVE));
        let mut seen = 0;
        state.active.retain(|a| {
            seen += usize::from(its(a));
            !its(a) || seen > gone
        });
    }

    /// Strides a second: as fast as makes the steps of what shows cover the
    /// ground the character does.
    fn pace(&self, state: &TreeState, length: &impl Fn(usize) -> f32) -> f32 {
        let Some(stride) = &self.stride else { return 0.0 };
        let velocity = state.values.get(stride.by).and_then(as_vec2).unwrap_or_default();
        // The ground a stride covers, and how long it was recorded to take.
        let (mut covers, mut takes, mut total) = (Vec2::ZERO, 0.0, 0.0);
        self.clips_shown(self.root, 1.0, state, &mut |clip, share| {
            let used = &self.clips[clip];
            if let Some(moves) = used.moves {
                let long = length(clip) / used.speed.abs();
                covers += moves * long * share;
                takes += long * share;
                total += share;
            }
        });
        if takes <= 0.0 {
            return 0.0;
        }
        let recorded = total / takes;
        let ground = covers.length();
        if ground < 1e-4 { recorded } else { (velocity.length() / ground).min(recorded * FASTEST_STRIDE) }
    }

    /// Each clip that shows, and how much of the whole.
    pub fn clips_shown(&self, node: usize, share: f32, state: &TreeState, each: &mut impl FnMut(usize, f32)) {
        if share <= 0.0 {
            return;
        }
        match &self.nodes[node] {
            Node::Clip(clip) => each(*clip, share),
            Node::Line { .. } | Node::Plane { .. } => {
                self.shares(node, state).into_iter().for_each(|(part, its)| self.clips_shown(part, share * its, state, each));
            }
            Node::States(machine) => {
                let mut left = share;
                for active in state.active.iter().rev().filter(|a| a.machine == *machine) {
                    let its = left * active.covers();
                    left -= its;
                    self.clips_shown(self.machines[*machine].states[active.state].1, its, state, each);
                }
            }
            // (The legs are most often the base's.)
            Node::Layer { base, .. } | Node::Look { base, .. } => self.clips_shown(*base, share, state, each),
        }
    }

    /// How much of what's shown each node has a part in, 0 to 1, by its place in [`Self::nodes`]:
    /// what an editor draws.
    pub fn weights(&self, state: &TreeState) -> Vec<f32> {
        fn walk(tree: &Tree, node: usize, share: f32, state: &TreeState, out: &mut [f32]) {
            if share <= 0.0 {
                return;
            }
            out[node] += share;
            match &tree.nodes[node] {
                Node::Clip(_) => {}
                Node::Line { .. } | Node::Plane { .. } => {
                    tree.shares(node, state).into_iter().for_each(|(part, its)| walk(tree, part, share * its, state, out));
                }
                Node::States(machine) => {
                    let mut left = share;
                    for active in state.active.iter().rev().filter(|a| a.machine == *machine) {
                        let its = left * active.covers();
                        left -= its;
                        walk(tree, tree.machines[*machine].states[active.state].1, its, state, out);
                    }
                }
                Node::Layer { base, over, weight, .. } => {
                    walk(tree, *base, share, state, out);
                    walk(tree, *over, share * tree.amount(*weight, state), state, out);
                }
                Node::Look { base, .. } => walk(tree, *base, share, state, out),
            }
        }
        let mut out = vec![0.0; self.nodes.len()];
        walk(self, self.root, 1.0, state, &mut out);
        out
    }

    /// Whether `state` is one of this tree's (not of the tree as it was before an edit).
    pub fn fits(&self, state: &TreeState) -> bool {
        let values = state.values.len() == self.parameters.len()
            && state.values.iter().zip(&self.parameters).all(|(v, p)| v.same_shape(&p.value) && v.as_slice().iter().all(|x| x.is_finite()));
        let active = |a: &Active| self.machines.get(a.machine).is_some_and(|m| a.state < m.states.len()) && a.time.is_finite();
        values
            && state.active.iter().all(active)
            && (0..self.machines.len()).all(|m| state.active.iter().any(|a| a.machine == m))
            && state.time.is_finite()
            && state.stride.is_finite()
    }

    /// Which nodes blend `node` shows, and how much of each (together 1).
    /// Only the first, of another kind of node.
    pub fn shares(&self, node: usize, state: &TreeState) -> Shares {
        let mut shares = [(node, 0.0); 3];
        match &self.nodes[node] {
            Node::Line { by, points } => {
                let at = state.values.get(*by).map_or(0.0, |v| v.as_slice()[0]);
                let after = points.partition_point(|p| p.0 <= at);
                let (from, to) = (points[after.saturating_sub(1)], points[after.min(points.len() - 1)]);
                let t = if to.0 > from.0 { ((at - from.0) / (to.0 - from.0)).clamp(0.0, 1.0) } else { 0.0 };
                shares[0] = (from.1, 1.0 - t);
                shares[1] = (to.1, t);
            }
            Node::Plane { by, plane, nodes } => {
                let at = state.values.get(*by).and_then(as_vec2).unwrap_or_default();
                for (share, (point, its)) in shares.iter_mut().zip(plane.shares(at)) {
                    *share = (nodes[point], its);
                }
            }
            _ => shares[0].1 = 1.0,
        }
        shares
    }

    /// How much of layer `amount` there is.
    pub fn amount(&self, amount: Amount, state: &TreeState) -> f32 {
        match amount {
            Amount::Number(x) => x,
            Amount::Parameter(p) => state.values.get(p).map_or(0.0, |v| v.as_slice()[0].clamp(0.0, 1.0)),
        }
    }
}

/// Points joined into triangles (Delaunay's: as near to equal-sided as they
/// get), so that any place is a blend of the three round it, that gives
/// exactly that place.
#[derive(Debug, Clone, PartialEq)]
pub struct Plane {
    points: Vec<Vec2>,
    triangles: Vec<[usize; 3]>,
}

impl Plane {
    pub fn new(points: Vec<Vec2>) -> Result<Self, String> {
        if points.len() > MOST_POINTS {
            return Err(format!("{} points: at most {MOST_POINTS}", points.len()));
        }
        if !points.iter().all(|p| p.is_finite()) {
            return Err("a point that isn't a place".into());
        }
        let size = points.iter().map(|p| p.abs().max_element()).fold(0.0, f32::max).max(1e-6);
        // (Measured with the largest about 1, whatever the numbers are of.)
        let scaled: Vec<Vec2> = points.iter().map(|p| *p / size).collect();
        let n = points.len();
        if (0..n).any(|i| (0..i).any(|j| scaled[i].distance(scaled[j]) < 1e-4)) {
            return Err("two points at one place".into());
        }
        let mut triangles: Vec<[usize; 3]> = Vec::new();
        for a in 0..n {
            for b in a + 1..n {
                for c in b + 1..n {
                    let t = if (scaled[b] - scaled[a]).perp_dot(scaled[c] - scaled[a]) > 0.0 { [a, b, c] } else { [a, c, b] };
                    let corners = t.map(|i| scaled[i]);
                    let Some((center, radius)) = circle(corners) else { continue };
                    let empty = (0..n).all(|i| t.contains(&i) || scaled[i].distance(center) > radius - 1e-5);
                    // (Four on one circle can be joined two ways: the first.)
                    if empty && !triangles.iter().any(|other| overlap(corners, other.map(|i| scaled[i]))) {
                        triangles.push(t);
                    }
                }
            }
        }
        if triangles.is_empty() {
            return Err("its points: at least three, not all on one line (`blend` is for a line of them)".into());
        }
        Ok(Self { points, triangles })
    }

    pub fn points(&self) -> &[Vec2] {
        &self.points
    }

    /// Each by its points' places in [`Self::points`].
    pub fn triangles(&self) -> &[[usize; 3]] {
        &self.triangles
    }

    /// Up to three points, each its share, together 1: those round `at`, or
    /// round the nearest place to it that's between any.
    pub fn shares(&self, at: Vec2) -> [(usize, f32); 3] {
        let mut nearest = ([(0, 1.0), (0, 0.0), (0, 0.0)], f32::INFINITY);
        for &t in &self.triangles {
            let [a, b, c] = t.map(|i| self.points[i]);
            let whole = (b - a).perp_dot(c - a);
            let shares = [(c - b).perp_dot(at - b) / whole, (a - c).perp_dot(at - c) / whole, (b - a).perp_dot(at - a) / whole];
            if shares.iter().all(|s| *s >= 0.0) {
                return [(t[0], shares[0]), (t[1], shares[1]), (t[2], shares[2])];
            }
            for (from, to) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let (p, along) = (self.points[from], self.points[to] - self.points[from]);
                let share = ((at - p).dot(along) / along.length_squared()).clamp(0.0, 1.0);
                let away = at.distance_squared(p + along * share);
                if away < nearest.1 {
                    nearest = ([(from, 1.0 - share), (to, share), (to, 0.0)], away);
                }
            }
        }
        nearest.0
    }
}

/// The circle through three points; `None`: they're on a line.
fn circle([a, b, c]: [Vec2; 3]) -> Option<(Vec2, f32)> {
    let (b, c) = (b - a, c - a);
    let d = 2.0 * b.perp_dot(c);
    if d.abs() < 1e-6 {
        return None;
    }
    let center = Vec2::new(c.y * b.length_squared() - b.y * c.length_squared(), b.x * c.length_squared() - c.x * b.length_squared()) / d;
    Some((a + center, center.length()))
}

/// Whether two triangles (anticlockwise) share more than an edge: no edge
/// of either has the other all on its far side.
fn overlap(a: [Vec2; 3], b: [Vec2; 3]) -> bool {
    let apart = |a: [Vec2; 3], b: [Vec2; 3]| (0..3).any(|i| b.iter().all(|p| (a[(i + 1) % 3] - a[i]).perp_dot(*p - a[i]) <= 1e-6));
    !apart(a, b) && !apart(b, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
clips = "person.glb"
root = "body"
[stride]
by = "velocity"
feet = ["l", "r"]
[parameters]
velocity = { from = "velocity" }
grounded = true
tired = 0.0
[nodes.move]
op = "blend_2d"
by = "velocity"
points = [
  { clip = "Idle", at = [0, 0] },
  { clip = "Walk", at = [0, 1] },
  { clip = "Run", at = [0, 5] },
  { clip = "Left", at = [-3, 0] },
  { clip = "Right", at = [3, 0] },
]
[nodes.body]
op = "states"
initial = "move"
states = { move = { node = "move" }, jump = { clip = "Jump", looping = false }, fall = { clip = "Fall" } }
transitions = [
  { from = "move", to = "jump", when = { grounded = false }, duration = 0.2 },
  { from = "jump", to = "fall", on_finish = true, duration = 0.1 },
  { from = "*", to = "move", when = { grounded = true }, duration = 0.1 },
]
"#;

    fn tree(text: &str) -> Result<Tree, String> {
        toml::from_str::<TreeFile>(text).map_err(|e| e.message().to_owned())?.build()
    }

    /// Walk takes 1.2 s a stride, the jump 0.5, all else 1.
    fn length(tree: &Tree) -> impl Fn(usize) -> f32 {
        |clip| match &tree.clips[clip].path {
            p if p.ends_with("Walk") => 1.2,
            p if p.ends_with("Jump") => 0.5,
            _ => 1.0,
        }
    }

    fn shown(tree: &Tree, state: &TreeState) -> Vec<(String, f32)> {
        let mut out: Vec<(String, f32)> = Vec::new();
        tree.clips_shown(tree.root, 1.0, state, &mut |clip, share| out.push((tree.clips[clip].path.replace("person.glb#anim.", ""), share)));
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }

    /// `velocity`, `grounded`.
    fn values(tree: &Tree, velocity: [f32; 2], grounded: bool) -> Vec<Value> {
        let of = |p: &Parameter| match &p.name[..] {
            "velocity" => vec2(Vec2::from_array(velocity)),
            "grounded" => Value::bool(grounded),
            _ => p.value,
        };
        tree.parameters.iter().map(of).collect()
    }

    #[test]
    fn a_blend_gives_exactly_the_velocity_it_s_asked_for() {
        let tree = tree(FILE).unwrap();
        for velocity in [[0.0, 0.0], [0.0, 1.0], [0.0, 3.0], [-3.0, 0.0], [-1.0, 2.0], [0.4, 0.2], [2.9, 0.1]] {
            let state = tree.start(&values(&tree, velocity, true));
            let (mut sum, mut total) = (Vec2::ZERO, 0.0);
            tree.clips_shown(tree.root, 1.0, &state, &mut |clip, share| {
                sum += tree.clips[clip].moves.unwrap_or_default() * share;
                total += share;
            });
            assert!((total - 1.0).abs() < 1e-5 && sum.distance(Vec2::from_array(velocity)) < 1e-4, "{velocity:?}: {sum}");
        }
        // Beyond them all, the nearest.
        assert_eq!(shown(&tree, &tree.start(&values(&tree, [0.0, 9.0], true)))[0], ("Run".into(), 1.0));
    }

    #[test]
    fn a_stride_covers_the_ground_the_character_does() {
        let tree = tree(FILE).unwrap();
        // Alone, a clip goes as it was recorded; faster than any, it's hurried; standing, nothing walks.
        for (velocity, a_second) in [([0.0, 1.0], 1.0 / 1.2), ([0.0, 5.0], 1.0), ([0.0, 7.5], 1.5), ([0.0, 50.0], FASTEST_STRIDE), ([0.0, 0.0], 0.0)] {
            let values = values(&tree, velocity, true);
            let mut state = tree.start(&values);
            tree.advance(&mut state, 0.1, &values, length(&tree));
            assert!((state.stride - a_second * 0.1).abs() < 1e-4, "{velocity:?}: {}", state.stride);
        }
    }

    #[test]
    fn states_go_by_their_transitions_and_nothing_jumps() {
        let tree = tree(FILE).unwrap();
        let (on, off) = (values(&tree, [0.0, 1.0], true), values(&tree, [0.0, 1.0], false));
        let mut state = tree.start(&on);
        let mut last = shown(&tree, &state);
        let mut seen = Vec::new();
        // In the air from 0.1 s to 0.8 s, and again from 0.84 s, before it's back on its feet.
        for step in 0..150 {
            let air = (10..80).contains(&step) || (84..120).contains(&step);
            tree.advance(&mut state, 0.01, if air { &off } else { &on }, length(&tree));
            let now = shown(&tree, &state);
            assert!((now.iter().map(|s| s.1).sum::<f32>() - 1.0).abs() < 1e-5);
            let share = |of: &[(String, f32)], clip: &str| of.iter().filter(|s| s.0 == clip).map(|s| s.1).sum::<f32>();
            for clip in ["Walk", "Jump", "Fall"] {
                assert!((share(&now, clip) - share(&last, clip)).abs() < 0.16, "{step}: {clip} jumps, {last:?} → {now:?}");
            }
            if seen.last() != Some(&now[0].0) {
                seen.push(now[0].0.clone());
            }
            last = now;
        }
        assert_eq!(seen, ["Walk", "Jump", "Fall", "Walk", "Jump", "Walk"]);
        assert_eq!(state.active.len(), 1, "what's covered is let go");
    }

    #[test]
    fn a_parameter_goes_smoothly_to_what_it_s_set_to() {
        let tree = tree(&FILE.replace("tired = 0.0", "tired = { value = 0.0, smooth = 0.5 }")).unwrap();
        let at = tree.parameters.iter().position(|p| p.name == "tired").unwrap();
        let mut to = values(&tree, [0.0; 2], true);
        let mut state = tree.start(&to);
        to[at] = Value::number(1.0);
        (0..50).for_each(|_| tree.advance(&mut state, 0.01, &to, length(&tree)));
        assert!((state.values[at].as_slice()[0] - 0.632).abs() < 0.01);
    }

    #[test]
    fn what_s_wrong_with_a_file_is_said() {
        let wrong = |from: &str, to: &str| {
            assert!(FILE.contains(from), "{from}");
            tree(&FILE.replace(from, to)).expect_err(to)
        };
        for (from, to, says) in [
            ("root = \"body\"", "root = \"boy\"", "no node is named `boy`"),
            ("by = \"velocity\"\npoints", "by = \"tired\"\npoints", "`tired` is a number, not a pair"),
            ("{ node = \"move\" }", "{ node = \"body\" }", "made of itself"),
            ("looping = false", "looping = true", "`on_finish` is for"),
            ("to = \"fall\"", "to = \"fly\"", "no state is named `fly`"),
            ("at = [0, 5]", "at = [0, 1]", "two points at one place"),
            ("when = { grounded = false }, ", "", "what does it wait for"),
            ("clips = \"person.glb\"", "", "where is clip"),
            ("[stride]\nby = \"velocity\"", "[stride]\nby = \"grounded\"", "true or false"),
            ("clip = \"Walk\"", "clip = \"Walk\", speed = 0", "some speed"),
        ] {
            let said = wrong(from, to);
            assert!(said.contains(says), "{to}: {said}");
        }
    }

    #[test]
    fn points_on_one_circle_are_joined_once() {
        let ring = (0..8).map(|i| Vec2::from_angle(i as f32 * std::f32::consts::FRAC_PI_4) * 3.0);
        for with_middle in [true, false] {
            let points: Vec<Vec2> = ring.clone().chain(with_middle.then_some(Vec2::ZERO)).collect();
            let plane = Plane::new(points.clone()).unwrap();
            assert_eq!(plane.triangles.len(), if with_middle { 8 } else { 6 });
            let at = Vec2::new(0.7, -1.1);
            let back: Vec2 = plane.shares(at).iter().map(|(i, s)| points[*i] * *s).sum();
            assert!(back.distance(at) < 1e-4, "{back}");
        }
        assert!(Plane::new(vec![Vec2::ZERO, Vec2::X, Vec2::X * 2.0]).is_err());
    }

    #[test]
    fn weights_are_how_much_of_each_node_shows() {
        let tree = tree(FILE).unwrap();
        let mut values: Vec<Value> = tree.parameters.iter().map(|p| p.value).collect();
        let velocity = tree.parameters.iter().position(|p| p.name == "velocity").unwrap();
        values[velocity] = Value::vector(&[0.0, 2.0]).unwrap();
        let state = tree.start(&values);
        assert!(tree.fits(&state));
        let weights = tree.weights(&state);
        let of = |clip: &str| weights[tree.nodes.iter().position(|n| matches!(n, Node::Clip(c) if tree.clips[*c].path.ends_with(clip))).unwrap()];
        assert_eq!(weights[tree.root], 1.0);
        assert!((of("Walk") - 0.75).abs() < 1e-5 && (of("Run") - 0.25).abs() < 1e-5, "{weights:?}");
        assert_eq!(of("Jump"), 0.0);
        assert!(!tree.fits(&TreeState { active: Vec::new(), ..state.clone() }) && !tree.fits(&TreeState { values: Vec::new(), ..state }));
    }
}
