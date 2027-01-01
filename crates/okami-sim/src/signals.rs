//! Signals: what the game's blocks, its behaviours and its players' controllers
//! tell entities ([`SignalMail`]): one of them, or every one with a component of
//! a type ([`To`]).
//!
//! ```text
//!  ui: a controller ── mail (SIGNALS) ──▶ PlayerInput ── PLAYER_INPUT ─┬─▶ the game's blocks
//!                                         records by step             └─▶ RunBehaviours ◀── Messages ── the game's blocks
//!                                              ▲                              │
//!                                              └── mail: what local entities sent in ──┘
//! ```
//!
//! The sim's blocks never see a key: a signal comes the same from a
//! keyboard, a touch screen, another computer, or the record
//! (docs/design/multiplayer.md §4).
//!
//! **What's recorded is what enters the predicted entities from outside them**:
//! from another workstream, or from a local entity (not
//! [`Server`](okami_ecs::Server)); and in which **wave** of its step ([`RunBehaviours`](crate::RunBehaviours)), to be heard in
//! the same one when the step is stepped again.

use std::{any::TypeId, collections::VecDeque};

use okami_behaviour::{BehaviourEnum, SignalName, Value};
use okami_block::{Block, In, Inbox, Io, Out, Outbox, Ports, Tag};
use okami_ecs::{Behaviour, Entity, Query, Role, World};
use okami_engine::Controller;

use crate::remote::{self, CLIENTS_INPUT, Others, PLAYERS_INPUT, PlayersInput, StepInput};


/// Where another workstream (a controller, beside the window) sends signals:
/// `#[outbox(requests = SIGNALS)] signals: Outbox<SignalMail>`, to
/// [`PlayerInput`]. In the sim, a block sends its signals in the same step:
/// `#[output] signals: Out<Messages<SignalMail>>` ([`Messages`]).
pub const SIGNALS: Tag<SignalMail> = Tag::named("okami_sim::signals");

/// What enters from outside in this step ([`PlayerInput`]'s).
pub const PLAYER_INPUT: Tag<PlayerSignals> = Tag::named("okami_sim::player_input");

/// What [`RunBehaviours`](crate::RunBehaviours) found entering, for the record.
pub(crate) const ENTERED: Tag<EnteredIn> = Tag::named("okami_sim::entered");

/// Whom a signal is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    /// This one.
    Entity(Entity),
    /// Each that has a component of this type, in the scenes playing.
    Each(TypeId),
}

impl To {
    /// Those it is for, as `world` is.
    fn entities(self, world: &World) -> Vec<Entity> {
        match self {
            To::Entity(entity) => vec![entity],
            To::Each(component) => {
                let hears = |&e: &Entity| world.has_component(e, component) && !world.is_left_out(e) && world.is_controlled_here(e);
                world.entities().filter(hears).collect()
            }
        }
    }
}

/// A signal sent from Rust, heard as a behaviour's `send` is.
#[derive(Clone, Debug, PartialEq)]
pub struct SignalMail {
    pub to: To,
    /// One of the game's (`Signal::Move.into()`).
    pub signal: SignalName,
    pub value: Value<Entity>,
    /// Who it's from, where an answer goes; `None`: no entity.
    pub from: Option<Entity>,
}

impl SignalMail {
    /// To `entity`, from `from`.
    pub fn to(entity: Entity, signal: impl Into<SignalName>, value: Value<Entity>, from: Entity) -> Self {
        Self { to: To::Entity(entity), signal: signal.into(), value, from: Some(from) }
    }

    /// To every entity the controller `C` controls ([`Controller::Controls`]).
    pub fn from_controller<C: Controller>(signal: impl Into<SignalName>, value: Value<Entity>) -> Self {
        Self { to: To::Each(TypeId::of::<C::Controls>()), signal: signal.into(), value, from: None }
    }

    /// To each entity it's for, as `world` is.
    pub(crate) fn delivered(&self, world: &World) -> impl Iterator<Item = Delivered> {
        self.to.entities(world).into_iter().map(|to| Delivered {
            wave: 0,
            to,
            signal: self.signal.clone(),
            value: self.value.clone(),
            from: self.from,
        })
    }
}

/// A signal on its way to one entity, in one wave of a step.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Delivered {
    pub wave: usize,
    pub to: Entity,
    pub signal: SignalName,
    pub value: Value<Entity>,
    pub from: Option<Entity>,
}

impl Delivered {
    /// Whether it enters what's predicted (and nobody else's) from a local entity.
    pub fn enters(&self, world: &World) -> bool {
        self.from.is_some_and(|from| world.is_local(from)) && world.is_own(self.to)
    }
}

/// What entered in the step that was `frame`.
#[derive(Clone, Debug)]
pub(crate) struct EnteredIn {
    pub frame: u64,
    pub signals: Vec<Delivered>,
}

/// This step's signals from outside ([`PLAYER_INPUT`]), in the order they
/// came, by the entity each reached.
#[derive(Clone, Debug, Default)]
pub struct PlayerSignals(pub(crate) Vec<Delivered>);

impl PlayerSignals {
    /// Those of the game's `S` that reached `entity` from another workstream,
    /// in order. (What a local entity sent, only behaviours hear.)
    pub fn heard_by<S: BehaviourEnum>(&self, entity: Entity) -> impl Iterator<Item = (S, &Value<Entity>)> {
        let mine = self.0.iter().filter(move |s| s.to == entity && s.wave == 0);
        mine.filter_map(|s| Some((S::by_name(s.signal.as_str())?, &s.value)))
    }
}

/// How many steps are remembered: ten seconds of a server's 60 a second.
const REMEMBERED: u64 = 600;

/// What entered the predicted entities in each step, while steps are numbered:
/// those something did, oldest first.
#[derive(Debug, Default)]
struct Record(VecDeque<EnteredIn>);

impl Record {
    fn add(&mut self, entered: EnteredIn) {
        if self.0.back().is_some_and(|last| last.frame > entered.frame) {
            // The frames are others now: the host's, once it's in step.
            self.0.clear();
        }
        if entered.signals.is_empty() {
            return;
        }
        while self.0.front().is_some_and(|e| e.frame + REMEMBERED <= entered.frame) {
            self.0.pop_front();
        }
        match self.0.back_mut() {
            Some(last) if last.frame == entered.frame => last.signals.extend(entered.signals),
            _ => self.0.push_back(entered),
        }
    }

    fn of(&self, frame: u64) -> Vec<Delivered> {
        self.0.iter().find(|e| e.frame == frame).map(|e| e.signals.clone()).unwrap_or_default()
    }
}

/// The signals from outside the sim: what the players' controllers say. Given
/// to the game's blocks and to behaviours ([`PLAYER_INPUT`]), this step.
///
/// While steps are numbered (a fixed tick), those that land on a
/// predicted entity ([`Server`](okami_ecs::Server)) are **recorded** by step, and so
/// are those a local entity's behaviours send one, with
/// their wave. A step stepped again gets what's recorded of it, not what has
/// come since, which waits for the next new one. The record is this block's and
/// not the world's: it's what happened outside, and going back mustn't change it.
///
/// Played together, a client also tells the host what's recorded for its own player
/// ([`CLIENTS_INPUT`]), and the host gives the other players' signals ([`PLAYERS_INPUT`]) to
/// theirs, like its own controllers', in the ticks they're due.
#[derive(Ports, Default)]
pub struct PlayerInput {
    #[inbox(capacity = 256, provides = SIGNALS)]
    pub arrived: Inbox<SignalMail>,
    /// What entered in the step before, from this client's own entities.
    #[inbox(capacity = 16, provides = ENTERED)]
    pub(crate) entered: Inbox<EnteredIn>,
    /// For the world: who has what a controller controls, and what's predicted.
    #[input]
    pub world: In<Query<(Behaviour,)>>,
    #[output(provides = PLAYER_INPUT)]
    pub input: Out<PlayerSignals>,
    /// A client's, to the host.
    #[outbox(provides = CLIENTS_INPUT)]
    pub to_host: Outbox<StepInput>,
    /// The other players', at the host.
    #[inbox(capacity = 256, provides = PLAYERS_INPUT)]
    pub from_players: Inbox<PlayersInput>,
    others: Others,
    record: Record,
    /// It was said that what isn't its player's can't be sent to.
    warned: bool,
}

impl PlayerInput {
    /// On a client: what entered in `frame`, to the host.
    fn tell(&mut self, io: &Io, world: &World, frame: u64, signals: &[Delivered]) {
        let Role::Client { player } = world.role() else { return };
        if signals.is_empty() {
            if let Some(input) = remote::stepping(world, frame) {
                io.send(self.to_host, input);
            }
            return;
        }
        let (own, others): (Vec<_>, Vec<_>) = signals.iter().cloned().partition(|s| world.is_played_by(s.to, player));
        if let Some(signal) = others.first().filter(|_| !self.warned) {
            self.warned = true;
            log::warn!(
                "sim: `{}` went to {:?}, which isn't this program's player: the host won't hear it. Tell the player, and have it \
                 tell others",
                signal.signal,
                signal.to
            );
        }
        if let Some(input) = remote::told(world, frame, &own) {
            io.send(self.to_host, input);
        }
    }
}

#[okami_block::block]
impl Block for PlayerInput {
    fn process(&mut self, io: &Io) {
        let entered: Vec<EnteredIn> = io.receive(self.entered).collect();
        io.receive(self.from_players).for_each(|input| self.others.hear(input));
        let mut input = io.write(self.input);
        input.0.clear();
        let query = io.read(self.world);
        let view = query.view();
        let Some(world) = view.world() else { return };
        for entered in entered {
            self.tell(io, world, entered.frame, &entered.signals);
            self.record.add(entered);
        }
        if let Some(frame) = world.frame().filter(|_| world.is_again()) {
            input.0 = self.record.of(frame);
            return;
        }
        input.0.extend(io.receive(self.arrived).flat_map(|mail| mail.delivered(world).collect::<Vec<_>>()));
        match world.frame() {
            Some(frame) if frame > 0 => {
                match world.role() {
                    Role::Host { .. } => input.0.extend(self.others.due(world, frame)),
                    // (Another host's players, or none.)
                    _ => self.others = Others::default(),
                }
                let signals: Vec<Delivered> = input.0.iter().filter(|s| world.is_own(s.to)).cloned().collect();
                self.tell(io, world, frame, &signals);
                self.record.add(EnteredIn { frame, signals });
            }
            // Never gone back to; or a new game.
            _ => self.record = Record::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_keeps_ten_seconds() {
        let mut world = World::new();
        let to = world.spawn();
        let said = |name: &str, wave| Delivered { wave, to, signal: SignalName::from_file(name.into()), value: Value::None, from: None };
        let mut record = Record::default();
        let mut add = |frame, signals| record.add(EnteredIn { frame, signals });
        add(1, vec![said("jump", 0)]);
        add(2, Vec::new());
        add(3, vec![said("run", 0)]);
        // From behaviours, later.
        add(3, vec![said("move", 1)]);
        add(2 + REMEMBERED, vec![said("stop", 0)]);
        assert_eq!(record.of(3), [said("run", 0), said("move", 1)]);
        assert_eq!(record.of(2), []);
        assert_eq!(record.of(1), [], "forgotten");
    }
}
