//! Behaviours (docs/design/behaviours.md): graphs of nodes, written in a
//! scene file under `[behaviours.<name>]`, that an entity runs when a
//! signal reaches it: `on_tick` every step, `on_start` once, `on` a signal
//! another behaviour sent, `on_click`
//! when the mouse is clicked, `on_key` when a key is pressed. Exec wires (`then`) run actions in order (set a
//! component, play an animation, fire a state machine's trigger, send a
//! signal, branch); pure nodes compute the values they need.
//!
//! Plain data and an interpreter, generic over the entity type: the ECS's
//! `Behaviour` component holds a [`Graph`], and the sim's `RunBehaviours`
//! block calls [`run`] for each signal, reading the world through
//! [`World`]. A run only returns what it did ([`Effect`]s), so any number
//! can run at once.

// The derive's code names this crate `::okami_behaviour`: here too.
extern crate self as okami_behaviour;

pub mod catalogue;
mod choice;
mod graph;
mod run;
mod value;

pub use choice::{BehaviourEnum, Choice, SignalName, declare_game_enums, declare_signals, declared_game_enums, declared_signals};
/// `#[derive(BehaviourEnum)]`: the trait of that name, for an enum whose
/// variants hold nothing.
pub use okami_behaviour_derive::BehaviourEnum;
/// Documented where it's used from, `okami_sim::behaviour`.
#[doc(hidden)]
pub use okami_behaviour_derive::behaviour;
pub use okami_core::Key;
pub use graph::{Button, Event, Graph, NavAlgorithm, RESERVED, TRANSFORM_FIELDS, is_path};
pub use run::{Arg, Effect, MAX_ACTIONS, Resume, Signal, World, resume, run};
pub use value::{BinOp, UnOp, Value};
