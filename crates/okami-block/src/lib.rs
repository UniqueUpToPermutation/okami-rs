//! The block compute platform. Design: `docs/design/blocks.md`.
//!
//! A [`Block`] declares ports ([`In`], [`Out`]) and children in
//! [`register`](Block::register), loads resources in [`load`](Block::load),
//! wires its children together in [`link`](Block::link), and transforms
//! inputs into outputs in [`process`](Block::process). A [`Workstream`]
//! builds a tree of blocks and runs it, step after step, every block after
//! the blocks it depends on.
//!
//! ```
//! use okami_block::{Block, Child, In, Io, LinkError, Linker, Out, Ports, Workstream};
//!
//! #[derive(Ports, Default)]
//! struct Constant {
//!     value: f32,
//!     #[output(initial = self.value)]
//!     out: Out<f32>,
//! }
//! #[okami_block::block]
//! impl Block for Constant {}
//!
//! #[derive(Ports, Default)]
//! struct Double {
//!     #[input(name = "in")]
//!     input: In<f32>,
//!     #[output]
//!     out: Out<f32>,
//! }
//! #[okami_block::block]
//! impl Block for Double {
//!     fn process(&mut self, io: &Io) {
//!         *io.write(self.out) = 2.0 * *io.read(self.input);
//!     }
//! }
//!
//! #[derive(Ports, Default)]
//! struct Patch {
//!     #[child(init = Constant { value: 21.0, ..Default::default() })]
//!     source: Child<Constant>,
//!     #[child]
//!     double: Child<Double>,
//! }
//! #[okami_block::block]
//! impl Block for Patch {
//!     fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
//!         l.connect(l[self.source].out, l[self.double].input)
//!     }
//! }
//!
//! let mut ws = Workstream::build(Patch::default()).unwrap();
//! ws.step();
//! // Reach the output from outside by handle: no names involved.
//! let out = ws.get(ws.root::<Patch>().unwrap().double).unwrap().out;
//! assert_eq!(*ws.read(out).unwrap(), 42.0);
//! ```

// So `#[okami_block::block]` (and derives naming `::okami_block`) work
// inside this crate too.
extern crate self as okami_block;

mod block;
mod build;
mod control;
mod engine;
mod forward;
mod graph;
mod ids;
pub mod late;
mod mail;
mod merge;
mod parallel;
mod phases;
mod snapshot;
mod wake;
mod workstream;

pub use block::{Block, BlockError, Child, In, Inbox, Out, Outbox, PortHandle, PortValue, Ports, describe_port};
pub use engine::{Engine, EngineError};
pub use forward::{Forwarder, WorkstreamThread};
pub use ids::{BlockId, InterfaceId, Key, Spec, Tag, TagId, WorkstreamId};
pub use mail::{AnyInbox, Delivery, MailReceiver, MailSender, Message, RealtimeMessage};
/// `#[derive(Ports)]`; see the [`Ports`](trait@Ports) trait. A derive macro
/// and a trait may share a name: they live in different namespaces (like
/// serde's `Serialize`).
pub use okami_block_derive::Ports;
/// `#[derive(BlockDoc)]`: a block's doc comment as `Self::BLOCK_DOC`, for a
/// hand-written [`Ports`] impl's `doc` to return.
pub use okami_block_derive::BlockDoc;
/// See [`Block::defines_process`].
pub use okami_block_derive::block;
/// What a type is made of (fields, variants), for inspection: shown in the
/// VS Code graph view under each port and mailbox that carries it.
/// `#[derive(Describe)]` writes it; field types without it are shown by
/// name. See `okami_core::describe`.
pub use okami_core::{Describe, describe};
/// `#[derive(Describe)]`: see the [`Describe`](trait@Describe) trait.
pub use okami_block_derive::Describe;
pub use build::{BuildError, Interface, InterfaceKind, LinkError, Linker, LoadContext, Registrar, UnresolvedTag};
pub use merge::{Events, Merge, MergeMode, Stamped};
pub use parallel::{configure_parallel_pool, default_parallel_threads, parallel_threads};
pub use phases::{AwaitMail, Nothing, Phase, Phased, RUN_PARALLEL, Repeat, SHOULD_LOOP, STEP_AGAIN, type_words};
pub use late::{AnyPort, LateScope, Mark, Marked, PortType, Unlinked};
/// What [`Io::read`]/[`Io::write`] and [`Workstream::read`] return: like
/// `std::cell::Ref`/`RefMut`, usable from any thread of the Parallel phase's pool.
pub use atomic_refcell::{AtomicRef, AtomicRefMut};
pub use snapshot::{
    BlockSnapshot, EngineMailLink, EngineSnapshot, InterfaceSnapshot, Link, TagSnapshot, WorkstreamSnapshot,
};
pub use wake::{Interrupter, Waited};
pub use workstream::{AccessError, BlockFailure, BuildOptions, Io, Receive, ValuePort, Workstream};
