//! Signals: what the game's blocks, its behaviours and its players' controllers
//! tell entities ([`SignalMail`]): one of them, or every one with a component of
//! a type ([`To`]).
//!
//! ```text
//!  ui: a controller ── mail (SIGNALS) ──▶ PlayerInput ─ recorded by step ─┬─ PLAYER_INPUT ──▶ the game's blocks
//!                                                                         └─ Messages ─┐
//!  sim: a game's block ─────────────────────────────────────── Messages<SignalMail> ───┴──▶ RunBehaviours
//! ```
//!
//! The sim's blocks never see a key: a signal comes the same from a
//! keyboard, a touch screen, another computer, or the record
//! (docs/design/multiplayer.md §4).

use std::{any::TypeId, collections::VecDeque};

use okami_behaviour::{BehaviourEnum, SignalName, Value};
use okami_block::{Block, In, Inbox, Io, Out, Ports, Tag};
use okami_ecs::{Behaviour, Entity, Query, World};
use okami_engine::Controller;

use crate::{Messages, SIM_CLOCK, SimStep};

/// Where another workstream (a controller, beside the window) sends signals:
/// `#[outbox(requests = SIGNALS)] signals: Outbox<SignalMail>`, to
/// [`PlayerInput`]. In the sim, a block sends its signals in the same step:
/// `#[output] signals: Out<Messages<SignalMail>>` ([`Messages`]).
pub const SIGNALS: Tag<SignalMail> = Tag::named("okami_sim::signals");

/// What came from outside for this step ([`PlayerInput`]'s).
pub const PLAYER_INPUT: Tag<PlayerSignals> = Tag::named("okami_sim::player_input");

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
                let has = |&e: &Entity| world.has_component(e, component) && !world.is_excluded(e);
                world.entities().filter(has).collect()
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

    /// One for each entity it's for, as `world` is.
    pub(crate) fn delivered(&self, world: &World) -> impl Iterator<Item = (Entity, SignalMail)> {
        let to = self.to.entities(world).into_iter();
        to.map(|entity| (entity, Self { to: To::Entity(entity), ..self.clone() }))
    }
}

/// This step's signals from outside ([`PLAYER_INPUT`]), in the order they
/// came, by the entity each reached.
#[derive(Clone, Debug, Default)]
pub struct PlayerSignals(Vec<(Entity, SignalMail)>);

impl PlayerSignals {
    /// Those of the game's `S` that reached `entity`, in order.
    pub fn heard_by<S: BehaviourEnum>(&self, entity: Entity) -> impl Iterator<Item = (S, &Value<Entity>)> {
        let mine = self.0.iter().filter(move |(to, _)| *to == entity);
        mine.filter_map(|(_, mail)| Some((S::by_name(mail.signal.as_str())?, &mail.value)))
    }
}

/// How many steps are remembered: ten seconds of a server's 60 a second.
const REMEMBERED: u64 = 600;

/// What came in each step, while steps are numbered.
#[derive(Debug, Default)]
struct Record {
    /// The newest step there's a record of (perhaps that nothing came).
    newest: Option<u64>,
    /// Those something came in, oldest first.
    steps: VecDeque<(u64, Vec<SignalMail>)>,
}

impl Record {
    /// What came in `step`: what's recorded, if it's stepped again; else what
    /// `arrived` gives, recorded.
    fn at(&mut self, step: &SimStep, arrived: impl FnOnce() -> Vec<SignalMail>) -> Vec<SignalMail> {
        if !step.numbered || step.index == 0 {
            // Never gone back to; or a new game.
            *self = Self::default();
            return arrived();
        }
        if self.newest.is_some_and(|newest| step.index <= newest) {
            let found = self.steps.iter().find(|(at, _)| *at == step.index);
            return found.map(|(_, signals)| signals.clone()).unwrap_or_default();
        }
        self.newest = Some(step.index);
        while self.steps.front().is_some_and(|(at, _)| at + REMEMBERED <= step.index) {
            self.steps.pop_front();
        }
        let signals = arrived();
        if !signals.is_empty() {
            self.steps.push_back((step.index, signals.clone()));
        }
        signals
    }
}

/// The signals from outside the sim: what the players' controllers say. Given
/// to the game's blocks ([`PLAYER_INPUT`]) and to behaviours, this step.
///
/// While steps are numbered (a fixed tick) what came is **recorded** by step.
/// A step gone back to gets what it had, not what has come since, which waits
/// for the next new one; whom it's for is asked of the world stepped. The record is this block's and not the world's: it's
/// what happened outside, and going back mustn't change it.
#[derive(Ports, Default)]
pub struct PlayerInput {
    #[input(requests = SIM_CLOCK)]
    pub step: In<SimStep>,
    #[inbox(capacity = 256, provides = SIGNALS)]
    pub arrived: Inbox<SignalMail>,
    /// For the world: who has what a controller controls.
    #[input]
    pub world: In<Query<(Behaviour,)>>,
    #[output(provides = PLAYER_INPUT)]
    pub input: Out<PlayerSignals>,
    /// To the behaviours.
    #[output]
    pub signals: Out<Messages<SignalMail>>,
    record: Record,
}

#[okami_block::block]
impl Block for PlayerInput {
    fn process(&mut self, io: &Io) {
        let step = *io.read(self.step);
        let came = self.record.at(&step, || io.receive(self.arrived).collect());
        let (mut input, mut signals) = (io.write(self.input), io.write(self.signals));
        input.0.clear();
        let query = io.read(self.world);
        let view = query.view();
        let Some(world) = view.world() else { return };
        for (entity, mail) in came.iter().flat_map(|mail| mail.delivered(world)) {
            signals.send(mail.clone());
            input.0.push((entity, mail));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(name: &str) -> Vec<SignalMail> {
        let signal = SignalName::from_file(name.into());
        vec![SignalMail { to: To::Each(TypeId::of::<Behaviour>()), signal, value: Value::None, from: None }]
    }

    #[test]
    fn a_step_gone_back_to_gets_what_it_had() {
        let mut record = Record::default();
        let step = |index| SimStep { index, numbered: true, ..SimStep::default() };
        assert_eq!(record.at(&step(1), || said("jump")), said("jump"));
        assert_eq!(record.at(&step(2), Vec::new), []);
        assert_eq!(record.at(&step(3), || said("run")), said("run"));
        // Back to before 1: what comes meanwhile isn't taken.
        let later = || -> Vec<SignalMail> { panic!("it waits for a new step") };
        assert_eq!(record.at(&step(1), later), said("jump"));
        assert_eq!(record.at(&step(2), later), []);
        assert_eq!(record.at(&step(3), later), said("run"));
        assert_eq!(record.at(&step(4), || said("stop")), said("stop"));
        // Long after, the oldest are forgotten.
        record.at(&step(2 + REMEMBERED), Vec::new);
        assert_eq!(record.steps.front().unwrap().0, 3);
        // A new game, and steps that aren't numbered: nothing to go back to.
        assert_eq!(record.at(&step(0), || said("jump")), said("jump"));
        assert_eq!(record.at(&step(1), || said("run")), said("run"));
        assert_eq!(record.at(&SimStep { index: 1, ..SimStep::default() }, || said("stop")), said("stop"));
        assert!(record.newest.is_none() && record.steps.is_empty());
    }
}
