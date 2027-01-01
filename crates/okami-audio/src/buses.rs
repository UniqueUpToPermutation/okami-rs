//! **Buses**: where sounds are mixed. Each bus plays the sounds sent to it
//! (and the buses that output to it), through its filters in order, at its
//! volume, into another bus; the last is `master`, which the speakers play.
//!
//! ```text
//!  sounds ─▶ [listener] ─┐
//!  other buses ──────────┴─▶ filter ─▶ filter ─▶ volume ─▶ its output's bus ... ─▶ master ─▶ speakers
//! ```
//!
//! Plain settings ([`Buses`]), made into nodes of an [`AudioEngine`] by
//! [`BusNodes`], which can go over to others while sounds play.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::{AudioEngine, AudioError, AudioWorld, BusId, ListenerKind, NodeDesc, NodeId};

/// The bus every other ends in. Always there, whether it's set up or not.
pub const MASTER: &str = "master";

/// Buses, by name.
pub type Buses = BTreeMap<String, BusSettings>;

/// One bus's settings.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BusSettings {
    /// 0: as it is; -6: about half as loud; -60 or less: silent.
    pub volume_db: f32,
    /// Silent, whatever its volume; what goes into it too. Its sounds go on
    /// unheard, to be where they would be when it's heard again.
    pub muted: bool,
    /// The bus it goes into. Not given: `master`.
    pub output: Option<String>,
    /// What its sound goes through, in order.
    pub filters: Vec<Filter>,
    /// The icon tools show it with: a Codicon's name (`music`). Nothing to
    /// how it sounds.
    pub icon: Option<String>,
}

impl BusSettings {
    /// What its sounds go through: its filters, then its volume, each with the
    /// parameters given.
    fn nodes(&self) -> impl Iterator<Item = (NodeDesc, Vec<(&'static str, f32)>)> {
        let volume = (NodeDesc::Gain, vec![("db", if self.muted { f32::MIN } else { self.volume_db })]);
        // Quieter than silent is silent.
        let audible = |(name, value)| (name, if name == "db" { f32::max(value, -60.0) } else { value });
        let nodes = self.filters.iter().filter_map(Filter::node).chain([volume]);
        nodes.map(move |(desc, params)| (desc, params.into_iter().map(audible).collect()))
    }
}

/// A bus's filter, by its `kind`. What isn't given is as the node has it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Filter {
    /// Places each of the bus's sounds around the scene's `Listener2D`.
    /// Only first: past it they're mixed.
    #[serde(rename = "listener_2d")]
    Listener2d {},
    /// Around its `Listener3D`.
    #[serde(rename = "listener_3d")]
    Listener3d {},
    #[serde(rename = "gain")]
    Gain { db: Option<f32> },
    #[serde(rename = "low_pass")]
    LowPass { cutoff: Option<f32>, resonance: Option<f32> },
    #[serde(rename = "delay")]
    Delay { time: Option<f32>, feedback: Option<f32>, mix: Option<f32> },
}

impl Filter {
    fn listener(&self) -> Option<ListenerKind> {
        match self {
            Self::Listener2d {} => Some(ListenerKind::TwoD),
            Self::Listener3d {} => Some(ListenerKind::ThreeD),
            _ => None,
        }
    }

    /// Its node and the parameters given.
    fn node(&self) -> Option<(NodeDesc, Vec<(&'static str, f32)>)> {
        let (desc, params) = match *self {
            Self::Listener2d {} | Self::Listener3d {} => return None,
            Self::Gain { db } => (NodeDesc::Gain, vec![("db", db)]),
            Self::LowPass { cutoff, resonance } => (NodeDesc::LowPass, vec![("cutoff", cutoff), ("resonance", resonance)]),
            Self::Delay { time, feedback, mix } => (NodeDesc::Delay, vec![("time", time), ("feedback", feedback), ("mix", mix)]),
        };
        Some((desc, params.into_iter().filter_map(|(name, value)| Some((name, value?))).collect()))
    }
}

/// What's wrong with some [`Buses`].
#[derive(Debug, thiserror::Error)]
pub enum BusError {
    #[error("bus `{bus}` outputs to `{output}`, which isn't a bus (there are: {buses})")]
    NoSuchOutput { bus: String, output: String, buses: String },
    #[error("bus `master` can't have an `output`: it's what the speakers play")]
    MasterOutput,
    #[error("bus `{0}` ends up in itself: follow its `output`s to `master`")]
    Loop(String),
    #[error("bus `{0}`: a listener filter must be the first of its filters, and the only listener: it places each sound, and past the first filter they're mixed")]
    LateListener(String),
    #[error("bus `{bus}`: {node} `{param}` is {value}, not from {min} to {max}")]
    OutOfRange { bus: String, node: &'static str, param: String, value: f32, min: f32, max: f32 },
    #[error(transparent)]
    Audio(#[from] AudioError),
}

/// The names of `buses`, `master` too.
pub fn bus_names(buses: &Buses) -> Vec<String> {
    let mut names: Vec<String> = buses.keys().cloned().collect();
    if !buses.contains_key(MASTER) {
        names.push(MASTER.into());
    }
    names
}

/// Whether `buses` make sense.
pub fn check_buses(buses: &Buses) -> Result<(), BusError> {
    for (name, bus) in buses {
        for (desc, given) in bus.nodes() {
            for (param, value) in given {
                let Some(info) = desc.params().iter().find(|p| p.name == param) else { continue };
                let (min, max) = (info.min, info.max);
                if !(min..=max).contains(&value) {
                    return Err(BusError::OutOfRange { bus: name.clone(), node: desc.title(), param: param.into(), value, min, max });
                }
            }
        }
        if bus.filters.iter().skip(1).any(|f| f.listener().is_some()) {
            return Err(BusError::LateListener(name.clone()));
        }
        if let Some(output) = &bus.output {
            if name == MASTER {
                return Err(BusError::MasterOutput);
            }
            if output != MASTER && !buses.contains_key(output) {
                let buses = bus_names(buses).join(", ");
                return Err(BusError::NoSuchOutput { bus: name.clone(), output: output.clone(), buses });
            }
        }
        // As many steps as there are buses must reach the master.
        let (mut at, mut steps) = (name.as_str(), 0);
        while at != MASTER {
            if steps > buses.len() {
                return Err(BusError::Loop(name.clone()));
            }
            at = buses.get(at).and_then(|b| b.output.as_deref()).unwrap_or(MASTER);
            steps += 1;
        }
    }
    Ok(())
}

/// Make `buses` (and `master`) out of `audio`'s nodes, heard at the
/// speakers: the world to submit, with nothing submitted yet.
pub fn build_buses(audio: &mut impl AudioEngine, buses: &Buses) -> Result<AudioWorld, BusError> {
    BusNodes::default().world(audio, buses)
}

/// What a node is of its bus: a bus's sounds, or its filter at this place
/// (of this kind), or its volume.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    Sounds,
    Filter(usize),
    Volume,
}

/// The nodes some buses are made of, kept to make others of: another
/// profile's (docs/design/profiles.md). What both have is the same node, so
/// sounds play on, and numbers glide to what they become.
#[derive(Debug, Default)]
pub struct BusNodes(Vec<(String, Part, NodeDesc, NodeId)>);

impl BusNodes {
    /// The world with `buses`, to submit in the place of the one before.
    pub fn world(&mut self, audio: &mut impl AudioEngine, buses: &Buses) -> Result<AudioWorld, BusError> {
        check_buses(buses)?;
        let mut world = AudioWorld::new();
        // Each bus's first node past its sounds, and its last.
        let mut ends: BTreeMap<String, (NodeId, NodeId)> = BTreeMap::new();
        let nothing = BusSettings::default();
        for name in bus_names(buses) {
            let bus = buses.get(&name).unwrap_or(&nothing);
            let listener = bus.filters.first().and_then(Filter::listener);
            let sounds = self.node(audio, &name, Part::Sounds, NodeDesc::Sounds { bus: BusId::of(&name), listener })?;
            let (mut first, mut last) = (None, sounds);
            let nodes: Vec<_> = bus.nodes().collect();
            for (i, (desc, given)) in nodes.iter().enumerate() {
                let part = if i + 1 == nodes.len() { Part::Volume } else { Part::Filter(i) };
                let node = self.node(audio, &name, part, *desc)?;
                // All of them: one that isn't given may have been, by the buses before.
                for info in desc.params() {
                    let value = given.iter().find(|(param, _)| *param == info.name).map_or(info.default, |(_, value)| *value);
                    let key = audio.param::<f32>(node, &info.name)?;
                    world.set_param(node, key, value);
                }
                world.connect(last, node);
                first.get_or_insert(node);
                last = node;
            }
            ends.insert(name, (first.unwrap_or(last), last));
        }
        for (name, &(_, last)) in &ends {
            if name == MASTER {
                world.connect(last, NodeId::SPEAKERS);
                continue;
            }
            let output = buses.get(name).and_then(|b| b.output.as_deref()).unwrap_or(MASTER);
            if let Some(&(first, _)) = ends.get(output) {
                world.connect(last, first);
            }
        }
        Ok(world)
    }

    /// The one there is, or a new one.
    fn node(&mut self, audio: &mut impl AudioEngine, bus: &str, part: Part, desc: NodeDesc) -> Result<NodeId, AudioError> {
        if let Some((.., node)) = self.0.iter().find(|(b, p, d, _)| b == bus && *p == part && *d == desc) {
            return Ok(*node);
        }
        let node = audio.create_node(&desc)?;
        self.0.push((bus.to_owned(), part, desc, node));
        Ok(node)
    }
}
