//! [`Workstream`]: runs one block tree, step after step, and swaps in
//! rebuilt graphs between steps.

use std::{
    any::Any,
    cell::RefCell,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

use atomic_refcell::{AtomicRef, AtomicRefMut};
use bumpalo::Bump;

use crate::{
    Block, BlockId, BuildError, Child, In, Inbox, Interface, InterfaceId, Message, Out, Outbox, PortHandle,
    control::{Command, Control, Garbage, RunnerQueues},
    forward::{Forwarder, Forwarding},
    graph::{Cell, Graph, MergeStep, Slot, TargetTable, ParallelPlan},
    mail::{AnyMailbox, Mailbox},
    wake::{Interrupt, Interrupter, Waited},
};

/// How to build a [`Workstream`]; see [`Workstream::build_with`].
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildOptions {
    /// The root block's ID. Every other block's ID derives from it, so give
    /// the same ID on every run to keep saved references valid. Default:
    /// random.
    pub id: Option<BlockId>,
    /// Stepped on a real-time thread (see [`Workstream::build_realtime`]).
    pub realtime: bool,
}

/// Runs one block tree: [`step`](Self::step) runs every block once, in
/// dependency order, on the thread that steps it. A phased workstream's
/// **Parallel phase runs on rayon's (global) thread pool**, every block as
/// soon as the blocks it reads from have run: no setting needed. Not for
/// a real-time workstream (audio: a pool can't make real-time
/// guarantees), nor while the Parallel phase has at most one block with
/// ports (nothing to run in parallel; the hand-off would only add
/// latency). Blocks in the Parallel phase must not block: [`Io::wait`]
/// and [`Io::sleep`] switch them off.
///
/// Port values live here, one storage slot per output (and per input that
/// keeps its own value), each in an `AtomicRefCell` (a `RefCell` with an
/// atomic borrow flag). That's what lets [`Io::read`] and [`Io::write`]
/// hand out references to different slots at once, from any pool thread.
/// Borrows are checked with a counter: no locks, no allocation, fine on
/// the audio thread.
///
/// **Changing it while it runs** (step 3): [`rebuild`](Self::rebuild) (or
/// `Engine::rebuild` once an engine controls it) builds the new tree
/// elsewhere and hands it over; the next `step` swaps it in by moving
/// pointers. Blocks that still exist with the same type and interfaces keep
/// running, with their state; knob values, output values and inbox
/// mailboxes carry over; handles stay valid.
///
/// A workstream is `Send`: build it anywhere, then move it to the thread
/// that steps it.
pub struct Workstream {
    graph: Box<Graph>,
    targets: Box<TargetTable>,
    queues: RunnerQueues,
    /// The control side, until an [`Engine`](crate::Engine) takes it over.
    control: Option<Control>,
    steps: u64,
    disabled: Vec<u32>,
    /// Why each switched-off block stopped: (block, message).
    failures: Vec<(u32, String)>,
    /// Wakes waits in the Begin phase for good (shutting down).
    interrupt: Arc<Interrupt>,
    /// Forwarders given out ([`Io::forward`]), refreshed when targets
    /// change.
    forwarding: Mutex<Vec<Forwarding>>,
    /// See [`take_turns`](Self::take_turns).
    turns: bool,
}

impl Workstream {
    /// Register, load and link `root` and its children, then compile them
    /// into a runnable graph. The root gets a random [`BlockId`].
    pub fn build(root: impl Block) -> Result<Self, BuildError> {
        Self::build_with(root, BuildOptions::default())
    }

    /// Like [`build`](Self::build), for a workstream stepped on a real-time
    /// thread (audio). Its outboxes may only carry messages that own no
    /// memory (decision 13), so sending, or evicting from a full queue,
    /// never frees memory on that thread. Checked here and whenever the
    /// engine connects one of its outboxes. Rebuild it through an
    /// [`Engine`](crate::Engine), so old graphs are freed on the control
    /// thread.
    pub fn build_realtime(root: impl Block) -> Result<Self, BuildError> {
        Self::build_with(root, BuildOptions { realtime: true, ..Default::default() })
    }

    pub fn build_with<R: Block>(root: R, options: BuildOptions) -> Result<Self, BuildError> {
        let id = options.id.unwrap_or_else(BlockId::random);
        let root_type = std::any::type_name::<R>();
        let (control, graph, targets, queues) = Control::new(Box::new(root), root_type, id, options.realtime)?;
        Ok(Self {
            graph,
            targets,
            queues,
            control: Some(control),
            steps: 0,
            disabled: Vec::new(),
            failures: Vec::new(),
            interrupt: Arc::default(),
            forwarding: Mutex::default(),
            turns: false,
        })
    }

    /// Replace the tree with one built from `root`, keeping what can be
    /// kept (see the type's docs). Takes effect immediately. Only for
    /// workstreams not controlled by an engine; otherwise use
    /// `Engine::rebuild`.
    pub fn rebuild<R: Block>(&mut self, root: R) -> Result<(), BuildError> {
        let control = self.control.as_mut().ok_or(BuildError::Controlled)?;
        control.rebuild(Box::new(root), std::any::type_name::<R>())?;
        self.apply_commands();
        self.collect_garbage();
        Ok(())
    }

    /// Run every block once, in dependency order. First applies pending
    /// changes (rebuilds, knob settings, new mailbox links). Inboxes then
    /// deliver what had arrived when the step began; later messages wait for
    /// the next step. A block that panics is switched off (see
    /// [`disabled`](Self::disabled)); the rest carry on.
    pub fn step(&mut self) {
        self.step_with(&());
    }

    /// Like [`step`](Self::step), handing every block `context`: whatever
    /// the host knows about this step (for audio: sample rate, frame count,
    /// the step's time window). Blocks read it with [`Io::context`]. Keeps
    /// the platform domain-agnostic: the workstream never looks inside.
    pub fn step_with(&mut self, context: &(dyn Any + Sync)) {
        self.apply_commands();

        let graph = &mut *self.graph;
        for &inbox in &graph.inboxes {
            let inbox = inbox as usize;
            let (Some(fns), Some(mailbox)) = (graph.layout.port(inbox).mail, &graph.mailbox[inbox]) else { continue };
            graph.budget[inbox].store((fns.pending)(&**mailbox), Ordering::Relaxed);
        }

        let shared = Shared {
            slots: &graph.slots,
            port_slot: &graph.port_slot,
            port_owner: &graph.port_owner,
            takes: &graph.takes,
            mailbox: &graph.mailbox,
            targets: &self.targets.0,
            budget: &graph.budget,
            merges: &graph.merges,
            step: self.steps,
            context,
            interrupt: &self.interrupt,
            forwarding: &self.forwarding,
            realtime: graph.layout.realtime,
            turns: self.turns,
            layout: &graph.layout,
        };
        let mut failed = Vec::new();
        let realtime = graph.layout.realtime;
        match &mut graph.parallel {
            // Begin and End here; Parallel on rayon's pool, as parallel as
            // the links allow (or here, if that isn't worth it), unless
            // Begin says to skip it (`RUN_PARALLEL`).
            Some(plan) => {
                let (start, end) = (plan.start, plan.end);
                run_inline(&shared, &graph.order[..start], &mut graph.blocks, &mut graph.scratch, &mut failed);
                let run = graph.layout.run_parallel.iter().all(|&port| {
                    let slot = graph.slots.get(graph.port_slot[port as usize] as usize);
                    slot.and_then(|s| s.try_borrow().ok().and_then(|v| v.downcast_ref::<bool>().copied())).unwrap_or(true)
                });
                if run && plan.parallel && !realtime {
                    run_pooled(&shared, plan, &mut graph.blocks, &mut failed);
                } else if run {
                    run_inline(&shared, &graph.order[start..end], &mut graph.blocks, &mut graph.scratch, &mut failed);
                }
                run_inline(&shared, &graph.order[end..], &mut graph.blocks, &mut graph.scratch, &mut failed);
            }
            None => run_inline(&shared, &graph.order, &mut graph.blocks, &mut graph.scratch, &mut failed),
        }
        for (block, message) in failed {
            self.disabled.push(block);
            self.failures.push((block, message));
        }
        self.steps += 1;

        // Free swapped-out graphs here, unless this thread is real-time
        // (an engine frees those on its own thread).
        if !self.graph.layout.realtime {
            self.collect_garbage();
        }
    }

    /// Whether the Parallel phase runs on rayon's pool: a phased,
    /// non-real-time workstream whose Parallel phase has more than one
    /// block with ports (see the type's docs).
    pub fn is_pooled(&self) -> bool {
        !self.graph.layout.realtime && self.graph.parallel.as_ref().is_some_and(|p| p.parallel)
    }

    /// Apply what the control side sent, while there's room to send back
    /// what it replaces. Moves pointers only: no allocation, no freeing.
    fn apply_commands(&mut self) {
        let mut retargeted = false;
        while self.queues.garbage.slots() > 0 {
            let Ok(command) = self.queues.commands.pop() else { break };
            let garbage = match command {
                Command::Swap(mut swap) => {
                    // Fresh instances take over the running ones' state
                    // (`#[state]` fields, then `Block::carry_over`). A
                    // switched-off (crashed) block has none: it starts fresh.
                    for &block in &swap.carry_blocks {
                        let block = block as usize;
                        let running = self.graph.blocks.get_mut(block).and_then(Option::as_mut);
                        let fresh = swap.graph.blocks.get_mut(block).and_then(Option::as_mut);
                        if let (Some(running), Some(fresh)) = (running, fresh) {
                            let previous: &mut dyn Any = &mut **running;
                            fresh.carry_state(previous);
                            fresh.carry_over(previous);
                        }
                    }
                    for &(old, new) in &swap.keep_slots {
                        let (old, new) = (&self.graph.slots[old as usize], &swap.graph.slots[new as usize]);
                        std::mem::swap(&mut *old.borrow_mut(), &mut *new.borrow_mut());
                    }
                    std::mem::swap(&mut self.graph, &mut swap.graph);
                    std::mem::swap(&mut self.targets, &mut swap.targets);
                    self.disabled.clear();
                    self.failures.clear();
                    retargeted = true;
                    Garbage::Swap(swap)
                }
                Command::Targets(mut targets) => {
                    std::mem::swap(&mut self.targets, &mut targets);
                    retargeted = true;
                    Garbage::Targets(targets)
                }
                Command::Set { slot, mut value } => {
                    if let Some(slot) = self.graph.slots.get(slot as usize) {
                        std::mem::swap(&mut *slot.borrow_mut(), &mut value);
                    }
                    Garbage::Value(value)
                }
            };
            // Can't fail: we checked for room.
            let _ = self.queues.garbage.push(garbage);
        }
        // Forwarders follow (never on a real-time workstream: `Io::forward`
        // refuses there, as refreshing allocates).
        if retargeted && !self.graph.layout.realtime {
            let mut forwarding = self.forwarding.lock().unwrap_or_else(PoisonError::into_inner);
            let targets = &self.targets.0;
            forwarding.retain(|f| f.refresh(targets.get(f.port as usize).and_then(Option::as_deref)));
        }
    }

    /// Free what was swapped out (when not controlled by an engine).
    pub fn collect_garbage(&mut self) {
        if let Some(control) = &mut self.control {
            control.collect_garbage();
        }
    }

    /// Steps run so far.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// From now on it's stepped in turn with others on one thread
    /// (docs/design/web.md), so nothing in it may wait: what it would wait
    /// for could only come from a workstream whose turn is later.
    /// [`Io::wait`] and [`Io::sleep`] then return at once, whatever they
    /// find.
    pub fn take_turns(&mut self) {
        self.turns = true;
    }

    /// Whether this workstream was built with [`build_realtime`](Self::build_realtime).
    pub fn is_realtime(&self) -> bool {
        self.graph.layout.realtime
    }

    /// The root block's identity.
    pub fn id(&self) -> BlockId {
        self.graph.layout.root_id
    }

    /// The root block's dictionary: everything it exposes, with IDs.
    pub fn interfaces(&self) -> &[Interface] {
        &self.graph.layout.interfaces
    }

    /// The root block, as its own type: the starting point for reaching
    /// handles from outside (`ws.get(ws.root::<Patch>()?.voice)`).
    pub fn root<R: Block>(&self) -> Option<&R> {
        let root = *self.graph.layout.block_index.get(&self.graph.layout.root_id)?;
        self.graph.blocks.get(root as usize)?.as_deref().and_then(|b| (b as &dyn Any).downcast_ref::<R>())
    }

    /// The Parallel phase's block, as its own type, if this workstream's
    /// root is [`Phased`](crate::Phased) (the starting point for reaching
    /// handles in it, as [`root`](Self::root) is without phases). If the
    /// Parallel block isn't a `P` (it wraps the user's, as an ECS's does),
    /// the first block of type `P` inside it, in registration order.
    pub fn parallel<P: Block>(&self) -> Option<&P> {
        let layout = &self.graph.layout;
        let [_, parallel, _] = layout.phases?;
        let as_p = |b: u32| self.graph.blocks.get(b as usize)?.as_deref().and_then(|b| (b as &dyn Any).downcast_ref::<P>());
        as_p(parallel).or_else(|| {
            layout
                .registration
                .iter()
                .copied()
                .filter(|&b| layout.blocks[b as usize].as_ref().is_some_and(|i| i.phase == Some(crate::Phase::Parallel)))
                .find_map(as_p)
        })
    }

    /// Whether the last step asked for another (decision 29): **any**
    /// `bool` output tagged [`SHOULD_LOOP`](crate::SHOULD_LOOP), in any
    /// block, phased or not, is `true`. Without one: `false`, the
    /// workstream has finished. Never allocates.
    pub fn should_loop(&self) -> bool {
        self.any_true(&self.graph.layout.should_loop)
    }

    /// Whether the last step asked for another in the same round: a `bool`
    /// output tagged [`STEP_AGAIN`](crate::STEP_AGAIN) is `true`. For whoever
    /// steps workstreams in turn.
    pub fn step_again(&self) -> bool {
        self.any_true(&self.graph.layout.step_again)
    }

    fn any_true(&self, ports: &[u32]) -> bool {
        ports.iter().any(|&port| {
            let Some(slot) = self.graph.slots.get(self.graph.port_slot[port as usize] as usize) else { return false };
            slot.try_borrow().ok().and_then(|v| v.downcast_ref::<bool>().copied()).unwrap_or(false)
        })
    }

    /// A handle that wakes this workstream if it waits in its Begin phase
    /// ([`Io::wait`], [`Io::sleep`]) and makes later waits return at once:
    /// for shutting it down from another thread. Get it before moving the
    /// workstream to its thread.
    pub fn interrupter(&self) -> Interrupter {
        Interrupter(self.interrupt.clone())
    }

    /// Whether the root is [`Phased`](crate::Phased).
    pub fn is_phased(&self) -> bool {
        self.graph.layout.phases.is_some()
    }

    /// A block of this tree, as its own type, to read its handles. `None`
    /// for a handle of another tree or a block that was switched off.
    pub fn get<B: Block>(&self, child: Child<B>) -> Option<&B> {
        if child.tree != self.graph.layout.tree {
            return None;
        }
        self.graph.blocks.get(child.index as usize)?.as_deref().and_then(|b| (b as &dyn Any).downcast_ref::<B>())
    }

    /// The current value of a port (an output, or what an input sees). It
    /// must be exposed by the root.
    pub fn read<T: 'static>(&self, port: impl ValuePort<T>) -> Result<AtomicRef<'_, T>, AccessError> {
        let port = self.graph.layout.typed::<T>(&port)?;
        Ok(self.value(port))
    }

    /// Like [`read`](Self::read), but never allocates, even when it fails
    /// (`None`: foreign, removed, unexposed, or of another type). For hosts
    /// reading results on a real-time thread, e.g. the audio output.
    pub fn peek<T: 'static>(&self, port: impl ValuePort<T>) -> Option<AtomicRef<'_, T>> {
        let layout = &self.graph.layout;
        let index = port.port_index() as usize;
        let info = layout.ports.get(index)?.as_ref()?;
        let ok = port.port_tree() == layout.tree && layout.exposed[index] && info.type_id == std::any::TypeId::of::<T>();
        let slot = self.graph.slots.get(*self.graph.port_slot.get(index)? as usize).filter(|_| ok)?;
        Some(AtomicRef::map(slot.borrow(), |v| (**v).downcast_ref::<T>().expect("type checked")))
    }

    /// Like [`read`](Self::read), by ID (for tools working from data).
    pub fn read_id<T: 'static>(&self, id: InterfaceId) -> Result<AtomicRef<'_, T>, AccessError> {
        let layout = &self.graph.layout;
        let port = layout.by_id(id)?;
        if layout.port(port).kind.is_mailbox() {
            return Err(AccessError::NotAPort(layout.port(port).path.clone()));
        }
        layout.check_type::<T>(port)?;
        Ok(self.value(port))
    }

    /// Turn a knob: set the value of an unconnected input (exposed by the
    /// root). Call between steps, on the thread that steps it (from
    /// elsewhere, use `Engine::set`).
    pub fn set<T: Send + Sync + 'static>(&mut self, input: In<T>, value: T) -> Result<(), AccessError> {
        let port = self.graph.layout.typed::<T>(&input)?;
        self.set_port(port, value)
    }

    /// Like [`set`](Self::set), by ID.
    pub fn set_id<T: Send + Sync + 'static>(&mut self, id: InterfaceId, value: T) -> Result<(), AccessError> {
        let port = self.graph.layout.by_id(id)?;
        self.graph.layout.check_type::<T>(port)?;
        self.set_port(port, value)
    }

    /// Messages an inbox (exposed by the root) lost to a full queue: only
    /// ever more than 0 for a fixed-size (real-time) mailbox.
    pub fn dropped<M>(&self, inbox: Inbox<M>) -> Result<u64, AccessError> {
        let layout = &self.graph.layout;
        let port = layout.handle(&inbox)?;
        match (layout.port(port).mail, &self.graph.mailbox[port]) {
            (Some(fns), Some(mailbox)) => Ok((fns.dropped)(&**mailbox)),
            _ => Err(AccessError::NotAnInbox(layout.port(port).path.clone())),
        }
    }

    /// Paths of blocks with children whose impl defines `process`
    /// (`#[okami_block::block]`): it never runs, a block with children
    /// being structure only. Warned at build too.
    pub fn ignored_process(&self) -> Vec<&str> {
        let layout = &self.graph.layout;
        layout
            .ignored_process
            .iter()
            .filter_map(|&b| Some(layout.blocks.get(b as usize)?.as_ref()?.path.as_str()))
            .collect()
    }

    /// Interfaces that request a tag nothing in this tree provides (§5a):
    /// inputs keep their defaults, mailbox ends stay unconnected. Within an
    /// [`Engine`](crate::Engine), mailbox requests may still be answered by
    /// other workstreams; ask `Engine::unresolved_tags` there.
    pub fn unresolved_tags(&self) -> Vec<crate::UnresolvedTag> {
        let layout = &self.graph.layout;
        layout.unresolved.iter().map(|&p| unresolved(layout, p as usize, "")).collect()
    }

    /// Display paths of blocks switched off because they panicked (since
    /// the last rebuild, which gives them a fresh start).
    pub fn disabled(&self) -> impl Iterator<Item = &str> {
        let layout = &self.graph.layout;
        self.disabled.iter().filter_map(|&b| Some(layout.blocks.get(b as usize)?.as_ref()?.path.as_str()))
    }

    /// Blocks switched off since the last rebuild, and why: what they
    /// passed to [`Io::fail`], or their panic's message.
    pub fn failures(&self) -> Vec<BlockFailure> {
        let layout = &self.graph.layout;
        self.failures
            .iter()
            .map(|(block, message)| BlockFailure {
                path: layout.blocks.get(*block as usize).and_then(Option::as_ref).map_or_else(String::new, |b| b.path.clone()),
                message: message.clone(),
            })
            .collect()
    }

    fn value<T: 'static>(&self, port: usize) -> AtomicRef<'_, T> {
        let slot = &self.graph.slots[self.graph.port_slot[port] as usize];
        AtomicRef::map(slot.borrow(), |v| (**v).downcast_ref::<T>().expect("type checked"))
    }

    fn set_port<T: Send + Sync + 'static>(&mut self, port: usize, value: T) -> Result<(), AccessError> {
        let slot = self.graph.layout.knob_slot(port)?;
        *self.graph.slots[slot].borrow_mut() = Box::new(value);
        Ok(())
    }

    // ---- for the engine ------------------------------------------------------------

    /// Hand the control side over (to an engine).
    pub(crate) fn take_control(&mut self) -> Option<Control> {
        self.control.take()
    }
}

/// The warning for request `port`, its path prefixed with `prefix`.
pub(crate) fn unresolved(layout: &crate::graph::Layout, port: usize, prefix: &str) -> crate::UnresolvedTag {
    let info = layout.port(port);
    crate::UnresolvedTag {
        interface: info.id,
        path: crate::build::join(prefix, &info.path),
        tag: info.requests.map_or("", |t| t.name),
    }
}

/// A block that failed while stepping: see [`Workstream::failures`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockFailure {
    /// The block's labels from the root (`""` for the root).
    pub path: String,
    pub message: String,
}

impl std::fmt::Display for BlockFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.path, self.message)
    }
}

/// A panic's message, if it carried one (`panic!("...")` does).
fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .map_or_else(|| "panicked".to_owned(), |m| format!("panicked: {m}"))
}

/// Handles whose value can be read from outside: [`In`] and [`Out`].
pub trait ValuePort<T>: PortHandle {}
impl<T> ValuePort<T> for In<T> {}
impl<T> ValuePort<T> for Out<T> {}

/// Reaching a workstream from outside failed. Paths are display labels.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AccessError {
    #[error("the root block exposes no interface {0:?}")]
    UnknownInterface(InterfaceId),
    #[error("a handle wasn't registered")]
    Unregistered,
    #[error("the handle belongs to a different workstream")]
    ForeignHandle,
    #[error("the handle's interface no longer exists (removed by a rebuild)")]
    Gone,
    #[error("{0:?} isn't exposed by the root block (private somewhere on the way up?)")]
    NotExposed(String),
    #[error("{path:?} carries {actual}")]
    WrongType { path: String, actual: &'static str },
    #[error("{0:?} isn't an unconnected input")]
    NotAKnob(String),
    #[error("{0:?} is a mailbox, not a port")]
    NotAPort(String),
    #[error("{0:?} isn't an inbox")]
    NotAnInbox(String),
    #[error("the workstream isn't keeping up with changes (is it being stepped?)")]
    Busy,
}

/// What every block of a step shares: the graph's storage, read by the
/// workstream's thread or by any thread of its pool. All of it is `Sync`.
struct Shared<'a> {
    slots: &'a [Slot],
    port_slot: &'a [u32],
    port_owner: &'a [u32],
    takes: &'a [bool],
    mailbox: &'a [Option<AnyMailbox>],
    targets: &'a [Option<Box<dyn Any + Send + Sync>>],
    budget: &'a [AtomicUsize],
    merges: &'a [Vec<MergeStep>],
    step: u64,
    context: &'a (dyn Any + Sync),
    interrupt: &'a Interrupt,
    forwarding: &'a Mutex<Vec<Forwarding>>,
    realtime: bool,
    /// Stepped in turn with others ([`Workstream::take_turns`]).
    turns: bool,
    /// Which blocks have children: those never run (structure only).
    layout: &'a crate::graph::Layout,
}

impl Shared<'_> {
    /// Merge `block`'s fan-in inputs (before it runs).
    fn merge(&self, block: usize) {
        for merge in &self.merges[block] {
            let mut into = self.slots[merge.into].borrow_mut();
            (merge.clear)(&mut **into);
            for &source in &merge.sources {
                if merge.mode == crate::MergeMode::Drain {
                    (merge.drain)(&mut **into, &mut **self.slots[source].borrow_mut());
                } else {
                    (merge.merge)(&mut **into, &**self.slots[source].borrow(), merge.mode);
                }
            }
        }
    }

    /// Run `block`'s routine: `Some(why)` if it failed (panicked, or
    /// called [`Io::fail`]). A block with children is structure only
    /// (docs/design/scene-forest.md): its `process` is never called.
    fn run(&self, block: usize, routine: &mut dyn Block, scratch: &mut Bump, pooled: bool) -> Option<String> {
        if self.layout.blocks.get(block).and_then(Option::as_ref).is_some_and(|b| !b.children.is_empty()) {
            return None;
        }
        // Nothing of the last run is left: `scratch` was lent to it.
        scratch.reset();
        let failure = RefCell::new(None);
        let io = Io {
            block: block as u32,
            slots: self.slots,
            port_slot: self.port_slot,
            port_owner: self.port_owner,
            takes: self.takes,
            mailbox: self.mailbox,
            targets: self.targets,
            budget: self.budget,
            step: self.step,
            context: self.context,
            failure: &failure,
            interrupt: self.interrupt,
            forwarding: self.forwarding,
            realtime: self.realtime,
            turns: self.turns,
            pooled,
            scratch,
        };
        match catch_unwind(AssertUnwindSafe(|| routine.process(&io))) {
            Ok(()) => failure.into_inner(),
            Err(payload) => Some(panic_message(&*payload)),
        }
    }
}

/// Run `order`'s blocks one after another on this thread. A block that
/// fails is switched off (dropped here) and added to `failed`.
fn run_inline(
    shared: &Shared,
    order: &[u32],
    blocks: &mut [Option<Box<dyn Block>>],
    scratch: &mut Bump,
    failed: &mut Vec<(u32, String)>,
) {
    for &block in order {
        let block = block as usize;
        shared.merge(block);
        let Some(routine) = blocks[block].as_deref_mut() else { continue };
        if let Some(message) = shared.run(block, routine, scratch, false) {
            blocks[block] = None;
            failed.push((block as u32, message));
        }
    }
}

/// Run the Parallel phase on rayon's global pool: every block whose
/// Parallel dependencies have all run is handed to the pool at once, so
/// independent blocks run in parallel; each block, when done, hands on the
/// ones that were waiting only for it. Returns when all have run.
fn run_pooled(
    shared: &Shared,
    plan: &mut ParallelPlan,
    blocks: &mut [Option<Box<dyn Block>>],
    failed: &mut Vec<(u32, String)>,
) {
    // Move the blocks where pool threads can take them (pointers only).
    for (i, &block) in plan.blocks.iter().enumerate() {
        plan.cells[i].get_mut().unwrap_or_else(PoisonError::into_inner).block = blocks[block as usize].take();
        plan.remaining[i].store(plan.deps[i], Ordering::Relaxed);
    }
    let failures = Mutex::new(Vec::new());
    let task = Task { shared, plan, failures: &failures };
    rayon::in_place_scope(|scope| {
        for (i, &deps) in plan.deps.iter().enumerate() {
            if deps == 0 {
                scope.spawn(move |scope| task.run(scope, i));
            }
        }
    });
    for (i, &block) in plan.blocks.iter().enumerate() {
        blocks[block as usize] = plan.cells[i].get_mut().unwrap_or_else(PoisonError::into_inner).block.take();
    }
    failed.extend(failures.into_inner().unwrap_or_else(PoisonError::into_inner));
}

/// One Parallel block's turn on a pool thread (`Copy`: only references).
#[derive(Clone, Copy)]
struct Task<'a> {
    shared: &'a Shared<'a>,
    plan: &'a ParallelPlan,
    failures: &'a Mutex<Vec<(u32, String)>>,
}

impl<'a> Task<'a> {
    fn run<'scope>(self, scope: &rayon::Scope<'scope>, i: usize)
    where
        'a: 'scope,
    {
        let block = self.plan.blocks[i] as usize;
        self.shared.merge(block);
        {
            let mut cell = self.plan.cells[i].lock().unwrap_or_else(PoisonError::into_inner);
            let Cell { block: routine, scratch } = &mut *cell;
            if let Some(running) = routine.as_deref_mut()
                && let Some(message) = self.shared.run(block, running, scratch, true)
            {
                *routine = None;
                self.failures.lock().unwrap_or_else(PoisonError::into_inner).push((block as u32, message));
            }
        }
        // Whoever finishes a block's last dependency hands it on. AcqRel:
        // what this block wrote is visible to the thread that runs it.
        for &next in &self.plan.dependents[i] {
            if self.plan.remaining[next as usize].fetch_sub(1, Ordering::AcqRel) == 1 {
                scope.spawn(move |scope| self.run(scope, next as usize));
            }
        }
    }
}

/// A block's access to its ports and mailboxes during [`Block::process`].
pub struct Io<'a> {
    block: u32,
    slots: &'a [Slot],
    port_slot: &'a [u32],
    port_owner: &'a [u32],
    takes: &'a [bool],
    mailbox: &'a [Option<AnyMailbox>],
    targets: &'a [Option<Box<dyn Any + Send + Sync>>],
    budget: &'a [AtomicUsize],
    step: u64,
    context: &'a (dyn Any + Sync),
    failure: &'a RefCell<Option<String>>,
    interrupt: &'a Interrupt,
    forwarding: &'a Mutex<Vec<Forwarding>>,
    /// The workstream is real-time (audio).
    realtime: bool,
    /// Stepped in turn with others: waits return at once.
    turns: bool,
    /// Running on a pool thread (the Parallel phase): may not block.
    pooled: bool,
    scratch: &'a Bump,
}

impl Io<'_> {
    /// Memory for what this block needs only until its `process` returns: a
    /// bump allocator (a pointer moved along a chunk), its own, all given back
    /// at once when it next runs. The chunk is kept, so once it has grown to
    /// what a step takes, a step allocates nothing.
    ///
    /// ```
    /// use bumpalo::collections::{CollectIn, Vec};
    /// # use okami_block::{Block, In, Io, Out, Ports};
    /// # #[derive(Ports, Default)]
    /// # struct Middle { #[input(name = "in")] input: In<std::vec::Vec<f32>>, #[output] out: Out<f32> }
    /// # #[okami_block::block]
    /// # impl Block for Middle {
    /// fn process(&mut self, io: &Io) {
    ///     let mut sorted: Vec<f32> = io.read(self.input).iter().copied().collect_in(io.scratch());
    ///     sorted.sort_unstable_by(f32::total_cmp);
    ///     *io.write(self.out) = sorted.get(sorted.len() / 2).copied().unwrap_or_default();
    /// }
    /// # }
    /// ```
    ///
    /// What's in it can't be kept: it borrows from `io`, so putting it in the
    /// block, an output or a message doesn't compile.
    ///
    /// ```compile_fail
    /// # use okami_block::{Block, Io, Ports};
    /// #[derive(Ports, Default)]
    /// struct Keeps { #[state] last: Option<&'static u32> }
    /// #[okami_block::block]
    /// impl Block for Keeps {
    ///     fn process(&mut self, io: &Io) {
    ///         self.last = Some(io.scratch().alloc(1));
    ///     }
    /// }
    /// ```
    ///
    /// For lists built and dropped in a step; an output or a message goes on
    /// reusing its own buffer. Values put in it with `alloc` aren't dropped
    /// (bumpalo's `Vec` drops its own). It's for one thread: work given to
    /// `rayon` needs memory of its own, kept by the block. Not on a real-time
    /// workstream (it panics, so the block is switched off): the first steps
    /// allocate.
    pub fn scratch(&self) -> &Bump {
        assert!(!self.realtime, "Io::scratch on a real-time workstream: it allocates until it has grown (keep a buffer)");
        self.scratch
    }

    /// Read an input: the linked output's value, the merged inputs, or the
    /// knob's value.
    pub fn read<T: 'static>(&self, input: In<T>) -> AtomicRef<'_, T> {
        let slot = &self.slots[self.port_slot[self.own(input.index)] as usize];
        AtomicRef::map(slot.borrow(), |v| (**v).downcast_ref::<T>().expect("port type"))
    }

    /// Write an output. Downstream blocks read it later in this step.
    pub fn write<T: 'static>(&self, output: Out<T>) -> AtomicRefMut<'_, T> {
        let slot = &self.slots[self.port_slot[self.own(output.index)] as usize];
        AtomicRefMut::map(slot.borrow_mut(), |v| (**v).downcast_mut::<T>().expect("port type"))
    }

    /// Read a port declared by type ID ([`crate::AnyPort`]: a late
    /// block's), as `dyn Any` (downcast it, or hand it to type-erased code
    /// that knows its type).
    pub fn read_any(&self, port: crate::AnyPort) -> AtomicRef<'_, dyn Any + Send + Sync> {
        let slot = &self.slots[self.port_slot[self.own(port.index)] as usize];
        AtomicRef::map(slot.borrow(), |v| &**v)
    }

    /// Write a port declared by type ID (see [`read_any`](Self::read_any)).
    pub fn write_any(&self, port: crate::AnyPort) -> AtomicRefMut<'_, dyn Any + Send + Sync> {
        let slot = &self.slots[self.port_slot[self.own(port.index)] as usize];
        AtomicRefMut::map(slot.borrow_mut(), |v| &mut **v)
    }

    /// Move an input's value out, leaving `T::default()` behind: for
    /// handing on something that owns memory (a world to fill) without
    /// copying it. Only for inputs registered with
    /// [`Registrar::takes`](crate::Registrar::takes) (`#[input(take)]`),
    /// which the build checks no other block reads; on any other input it
    /// panics, which switches the block off (a bug in the block).
    pub fn take<T: Default + 'static>(&self, input: In<T>) -> T {
        let port = self.own(input.index);
        assert!(self.takes[port], "Io::take on an input not registered with `takes` (port {port})");
        let slot = &self.slots[self.port_slot[port] as usize];
        std::mem::take(slot.borrow_mut().downcast_mut::<T>().expect("port type"))
    }

    /// Put `value` in an input's place and return what was there: like
    /// [`take`](Self::take) (and only for the same inputs), but leaving
    /// something to reuse instead of the default. For handing a writer a
    /// buffer back to fill (an emptied delta) as you take its full one.
    pub fn replace<T: 'static>(&self, input: In<T>, value: T) -> T {
        let port = self.own(input.index);
        assert!(self.takes[port], "Io::replace on an input not registered with `takes` (port {port})");
        let slot = &self.slots[self.port_slot[port] as usize];
        std::mem::replace(slot.borrow_mut().downcast_mut::<T>().expect("port type"), value)
    }

    /// Take the messages that had arrived in `inbox` when this step began,
    /// oldest first. They're yours now: whatever you don't keep is freed when
    /// you drop it (on this thread; on a real-time workstream, receive only
    /// messages that own no memory, or pass them on to be freed elsewhere).
    /// Messages you don't take stay for the next step.
    pub fn receive<M: 'static>(&self, inbox: Inbox<M>) -> Receive<'_, M> {
        let port = self.own(inbox.index);
        let mailbox = self.mailbox[port].as_deref().and_then(|m| m.downcast_ref::<Mailbox<M>>());
        Receive { mailbox, budget: &self.budget[port] }
    }

    /// Send `message` to every inbox linked to `outbox` (cloned for all but
    /// the last). Never blocks, never drops, except into a fixed-size
    /// (real-time) mailbox, which drops its oldest when full.
    pub fn send<M: Message>(&self, outbox: Outbox<M>, message: M) {
        let port = self.own(outbox.index);
        let targets = self.targets.get(port).and_then(Option::as_deref);
        let Some(targets) = targets.and_then(|t| t.downcast_ref::<Vec<Arc<Mailbox<M>>>>()) else {
            return;
        };
        if let Some((last, rest)) = targets.split_last() {
            for target in rest {
                target.post(message.clone());
            }
            last.post(message);
        }
    }

    /// A [`Forwarder`]: sends through `outbox` from another thread (a
    /// device's callback), to wherever it's linked, now and after links
    /// change. Get it once and keep it (each call makes another for the
    /// workstream to keep up to date). Allocates: panics (switching the
    /// block off) on a real-time workstream.
    pub fn forward<M: Message>(&self, outbox: Outbox<M>) -> Forwarder<M> {
        let port = self.own(outbox.index);
        assert!(!self.realtime, "Io::forward on a real-time workstream (keeping a forwarder current allocates)");
        let targets = self.targets.get(port).and_then(Option::as_deref);
        let (forwarding, forwarder) = Forwarding::new::<M>(port as u32, targets);
        self.forwarding.lock().unwrap_or_else(PoisonError::into_inner).push(forwarding);
        forwarder
    }

    /// Run `work`, which blocks on something outside the engine (a socket
    /// read, connecting), so that interrupting the workstream (shutting
    /// down) calls `cancel` on the interrupting thread to make `work`
    /// return early: shut the socket down, say. `None`, without running
    /// `work`, if the workstream is already interrupted. Not in the Parallel
    /// phase, like [`wait`](Self::wait).
    ///
    /// For a thread that has to block where mail can't wake it, so it can
    /// still be a workstream (and be stopped): its own reader workstream,
    /// mailing what it reads to the one that handles it.
    pub fn blocking<R>(&self, cancel: impl FnOnce() + Send + 'static, work: impl FnOnce() -> R) -> Option<R> {
        self.may_block("blocking");
        if !self.interrupt.arm(Box::new(cancel)) {
            return None;
        }
        let result = work();
        self.interrupt.disarm();
        Some(result)
    }

    /// Whether the workstream is being shut down (it was interrupted): a
    /// block looping on its own should stop. False when a wait returned
    /// [`Waited::Interrupted`] only because the workstream
    /// [takes turns](Workstream::take_turns).
    pub fn is_interrupted(&self) -> bool {
        self.interrupt.is_set()
    }

    /// Which step this is (0, 1, 2, ...).
    pub fn step(&self) -> u64 {
        self.step
    }

    /// What the host handed to [`Workstream::step_with`] for this step, if
    /// it's a `C`. Audio blocks read an `AudioContext` here.
    pub fn context<C: 'static>(&self) -> Option<&C> {
        let context: &dyn Any = self.context;
        context.downcast_ref::<C>()
    }

    /// Wait until `inbox` has mail to take, `timeout` passes (`None`:
    /// no limit), or the workstream is interrupted (shutting down). Mail
    /// that arrives while waiting can be taken in this step (unlike mail
    /// that arrives during other blocks' turns, which waits for the next
    /// step). Returns at once if mail is already there.
    ///
    /// **For the Begin phase**, which runs on the workstream's own thread
    /// and may block (design §3a): it's how a workstream steps when mail
    /// arrives (the renderer, when the sim's world comes). Never on a
    /// real-time workstream, nor (later) in Parallel, which shares a pool.
    pub fn wait<M: 'static>(&self, inbox: Inbox<M>, timeout: Option<std::time::Duration>) -> Waited {
        self.may_block("wait");
        let port = self.own(inbox.index);
        let mailbox = self.mailbox[port].as_deref().and_then(|m| m.downcast_ref::<Mailbox<M>>());
        let Some(mailbox) = mailbox else { return Waited::TimedOut };
        let budget = &self.budget[port];
        let deadline = timeout.map(|t| okami_core::Instant::now() + t);
        loop {
            if budget.load(Ordering::Relaxed) > 0 {
                return Waited::Ready;
            }
            let pending = mailbox.pending();
            if pending > 0 {
                // Arrived since the step began: let this step take it.
                budget.store(pending, Ordering::Relaxed);
                return Waited::Ready;
            }
            if let Some(over) = self.no_wait(timeout.is_some()) {
                return over;
            }
            if deadline.is_some_and(|d| okami_core::Instant::now() >= d) {
                return Waited::TimedOut;
            }
            mailbox.waiter.register();
            self.interrupt.waiter.register();
            // Look again after registering: a sender that came in between
            // saw nobody waiting.
            if mailbox.pending() == 0 && !self.interrupt.is_set() {
                Interrupt::park(deadline);
            }
            mailbox.waiter.unregister();
            self.interrupt.waiter.unregister();
        }
    }

    /// [`wait`](Self::wait) for any of `inboxes` (`inbox.into()`): returns
    /// once one has mail to take (each that has can be taken from in this
    /// step), `timeout` passes, or the workstream is interrupted. For a
    /// Begin block that wakes for several kinds of mail, and a deadline
    /// of its own (the scene editor's: commands, frames drawn, a frame
    /// due).
    pub fn wait_any(&self, inboxes: &[crate::AnyInbox], timeout: Option<std::time::Duration>) -> Waited {
        self.may_block("wait");
        let boxes: Vec<(&dyn crate::mail::Pending, &AtomicUsize)> = inboxes
            .iter()
            .filter_map(|inbox| {
                let port = self.own(inbox.index);
                let mailbox = (inbox.mailbox)(self.mailbox[port].as_deref()?)?;
                Some((mailbox, &self.budget[port]))
            })
            .collect();
        let deadline = timeout.map(|t| okami_core::Instant::now() + t);
        loop {
            let mut ready = false;
            for (mailbox, budget) in &boxes {
                if budget.load(Ordering::Relaxed) > 0 {
                    ready = true;
                    continue;
                }
                let pending = mailbox.pending();
                if pending > 0 {
                    // Arrived since the step began: let this step take it.
                    budget.store(pending, Ordering::Relaxed);
                    ready = true;
                }
            }
            if ready {
                return Waited::Ready;
            }
            if let Some(over) = self.no_wait(timeout.is_some()) {
                return over;
            }
            if deadline.is_some_and(|d| okami_core::Instant::now() >= d) {
                return Waited::TimedOut;
            }
            for (mailbox, _) in &boxes {
                mailbox.waiter().register();
            }
            self.interrupt.waiter.register();
            // Look again after registering: a sender that came in between
            // saw nobody waiting.
            if boxes.iter().all(|(mailbox, _)| mailbox.pending() == 0) && !self.interrupt.is_set() {
                Interrupt::park(deadline);
            }
            for (mailbox, _) in &boxes {
                mailbox.waiter().unregister();
            }
            self.interrupt.waiter.unregister();
        }
    }

    /// Sleep for `duration`, unless the workstream is interrupted first
    /// ([`Waited::Interrupted`]). For pacing in the Begin phase (see
    /// [`wait`](Self::wait)).
    pub fn sleep(&self, duration: std::time::Duration) -> Waited {
        self.may_block("sleep");
        let deadline = okami_core::Instant::now() + duration;
        loop {
            if let Some(over) = self.no_wait(false) {
                return over;
            }
            if okami_core::Instant::now() >= deadline {
                return Waited::Ready;
            }
            self.interrupt.waiter.register();
            if !self.interrupt.is_set() {
                Interrupt::park(Some(deadline));
            }
            self.interrupt.waiter.unregister();
        }
    }

    /// Report that this block can't do its job (no window to draw into, no
    /// GPU): once `process` returns, the block is switched off like one
    /// that panicked, and `message` is listed by
    /// [`Workstream::failures`]. For blocks that run once at startup more
    /// than for running ones. Allocates: not on real-time workstreams.
    pub fn fail(&self, message: impl Into<String>) {
        *self.failure.borrow_mut() = Some(message.into());
    }

    /// Panics (and so switches the block off) in a pooled Parallel phase,
    /// which shares its threads with every workstream: blocking there
    /// would stall them all (design §3a). A bug in the block.
    fn may_block(&self, what: &str) {
        assert!(!self.pooled, "Io::{what} in the Parallel phase: it runs on the shared pool and must not block (wait in Begin)");
    }

    /// How a wait that found nothing ends without waiting: interrupted, or
    /// (taking turns) at once, as if its time were up or, without a time
    /// limit, as if interrupted: a block that loops until its mail comes
    /// gives up then.
    fn no_wait(&self, limited: bool) -> Option<Waited> {
        match (self.interrupt.is_set(), self.turns) {
            (true, _) => Some(Waited::Interrupted),
            (false, true) => Some(if limited { Waited::TimedOut } else { Waited::Interrupted }),
            (false, false) => None,
        }
    }

    /// Panics (and so switches the block off) on another block's
    /// interface: a bug in the block, never user input.
    fn own(&self, port: u32) -> usize {
        let port = port as usize;
        assert!(
            self.port_owner.get(port) == Some(&self.block),
            "a block may only use its own ports and mailboxes (port {port})"
        );
        port
    }
}

/// The messages an inbox delivers this step: see [`Io::receive`].
pub struct Receive<'a, M> {
    mailbox: Option<&'a Mailbox<M>>,
    budget: &'a AtomicUsize,
}

impl<M> Iterator for Receive<'_, M> {
    type Item = M;

    fn next(&mut self) -> Option<M> {
        // Only the inbox's own block uses its budget: no ordering needed.
        let left = self.budget.load(Ordering::Relaxed);
        if left == 0 {
            return None;
        }
        let message = self.mailbox?.take()?;
        self.budget.store(left - 1, Ordering::Relaxed);
        Some(message)
    }
}
