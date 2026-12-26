//! [`Controllers`]: a game's blocks that turn the window's input into its
//! own signals (docs/design/multiplayer.md §4).
//!
//! ```text
//!  ui workstream (the scene editor's, while it plays):
//!    window ── WINDOW_EVENTS ──▶ controllers/platformer ─┐ the game's signals, mailed
//!                           └──▶ controllers/maze ───────┴──▶ sim (okami-sim's SIGNALS)
//! ```
//!
//! They run **in the workstream that has the input, in the step it comes**,
//! all of them, whatever scene is playing: each has a component type it
//! controls ([`Controller::Controls`]), and with no such entity in the scenes
//! playing nobody hears it. The program says which there are
//! ([`Registry::controller`](crate::Registry::controller)), since the window
//! is configured before the sim, and the scene editor has no window.

use std::sync::Arc;

use okami_block::{Block, Ports, Registrar};
use okami_ecs::Component;

type Make = Arc<dyn Fn() -> (Box<dyn Block>, &'static str) + Send + Sync>;

/// A block that says what a player does, as the game's signals, to the
/// entities it controls.
///
/// ```ignore
/// impl okami_engine::Controller for Controller {
///     type Controls = Runner;
/// }
/// // In its `process`:
/// io.send(self.signals, SignalMail::from_controller::<Self>(Signal::Jump, value));
/// ```
pub trait Controller: Block {
    /// Its signals reach every entity with one of these, and no other.
    type Controls: Component;
}

/// The game's controllers: a block that holds them, a new one of each every
/// time it's built. Added by whatever provides
/// [`WINDOW_EVENTS`](crate::input::WINDOW_EVENTS), beside it. Cheap to clone.
#[derive(Clone, Default, okami_block::BlockDoc)]
pub struct Controllers {
    made_by: Vec<(Arc<str>, Make)>,
}

impl Controllers {
    /// Another, labelled `label`; in place of one that had it.
    pub fn add<C: Controller>(&mut self, label: &str, make: impl Fn() -> C + Send + Sync + 'static) {
        self.made_by.retain(|(l, _)| **l != *label);
        let make: Make = Arc::new(move || (Box::new(make()), std::any::type_name::<C>()));
        self.made_by.push((label.into(), make));
    }

    pub fn is_empty(&self) -> bool {
        self.made_by.is_empty()
    }

    /// Adds them under `r`'s block, if there are any.
    pub fn register(&self, r: &mut Registrar<'_>) {
        if !self.is_empty() {
            r.child("controllers", self.clone());
        }
    }
}

impl Ports for Controllers {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for Controllers {
    fn register(&mut self, r: &mut Registrar<'_>) {
        for (label, make) in &self.made_by {
            let (block, type_name) = make();
            r.child_boxed(label.to_string(), block, type_name);
        }
    }
}
