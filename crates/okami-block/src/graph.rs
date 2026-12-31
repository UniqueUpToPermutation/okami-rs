//! Compiling a built tree into what a workstream runs.
//!
//! - [`Graph`]: what the stepping thread owns: block instances, execution
//!   order, storage slots, mailboxes. Swapped wholesale on a rebuild.
//! - [`Layout`]: an immutable description of a graph (identities, types,
//!   paths, where every port's value lives), shared (`Arc`) by the stepping
//!   side and the control side, so both can check handles and IDs.

use std::{
    any::{Any, TypeId},
    collections::HashMap,
    sync::{Arc, Mutex, atomic::{AtomicU32, AtomicUsize}},
};

use atomic_refcell::AtomicRefCell;
use bumpalo::Bump;

use crate::{
    AccessError, Block, BlockId, BuildError, Interface, InterfaceId, InterfaceKind, MergeMode, Phase, PortHandle,
    SHOULD_LOOP,
    build::Build,
    ids::TagRef,
    mail::{AnyMailbox, MailFns},
    merge::{ClearFn, DrainFn, MergeFn},
};

/// A port's value: shared by the threads of a pooled Parallel phase, so it
/// must be `Sync` as well as `Send` (two blocks may read it at once).
pub(crate) type Value = Box<dyn Any + Send + Sync>;

/// A port value's storage. `AtomicRefCell` is `RefCell` with an atomic
/// borrow flag: still checked, no locks, no allocation, and usable from
/// whichever pool thread runs the block. Links order every access, so the
/// check never actually trips.
pub(crate) type Slot = AtomicRefCell<Value>;

/// One input's fan-in, done before its block runs.
pub(crate) struct MergeStep {
    pub into: usize,
    pub sources: Vec<usize>,
    pub mode: MergeMode,
    pub clear: ClearFn,
    pub merge: MergeFn,
    pub drain: DrainFn,
}

pub(crate) struct BlockInfo {
    pub id: BlockId,
    pub type_id: TypeId,
    pub type_name: &'static str,
    pub doc: &'static str,
    pub label: String,
    pub path: String,
    /// Block indices (`None` for the root).
    pub parent: Option<u32>,
    pub children: Vec<u32>,
    /// In a phased workstream: the phase of this block's subtree (`None`
    /// for the root, and in workstreams without phases).
    pub phase: Option<Phase>,
}

pub(crate) struct PortInfo {
    pub id: InterfaceId,
    /// The declaring block's index.
    pub owner: u32,
    pub label: String,
    pub merge: MergeMode,
    pub kind: InterfaceKind,
    pub type_id: TypeId,
    pub type_name: &'static str,
    pub schema: Option<okami_core::TypeDesc>,
    pub path: String,
    /// The storage slot this port reads or writes (ports only).
    pub slot: Option<u32>,
    /// An output (owns its slot) or an unconnected input holding its own
    /// value (a knob). Values of such slots survive rebuilds.
    pub owns_slot: bool,
    pub knob: bool,
    pub mail: Option<MailFns>,
    /// Inboxes: the mailbox, reused across rebuilds so senders stay valid.
    pub mailbox: Option<AnyMailbox>,
    pub provides: Option<TagRef>,
    pub requests: Option<TagRef>,
}

/// An immutable description of a compiled graph.
pub(crate) struct Layout {
    pub tree: u32,
    pub root_id: BlockId,
    pub realtime: bool,
    /// Indexed by block index (sparse: holes are blocks of earlier builds).
    pub blocks: Vec<Option<BlockInfo>>,
    /// Indexed by port index (sparse).
    pub ports: Vec<Option<PortInfo>>,
    pub block_index: HashMap<BlockId, u32>,
    pub port_index: HashMap<InterfaceId, u32>,
    /// The root's dictionary.
    pub interfaces: Vec<Interface>,
    /// Ports reachable from outside (in the root's dictionary).
    pub exposed: Vec<bool>,
    /// Block indices in registration order (parents before children).
    pub registration: Vec<u32>,
    /// Block indices in execution order.
    pub execution: Vec<u32>,
    /// Port links (output, input) and in-tree mail links (outbox, inbox),
    /// by port index. Kept for inspection ([`crate::EngineSnapshot`]).
    pub links: Vec<(u32, u32)>,
    pub mail_links: Vec<(u32, u32)>,
    /// Which of those links tags made.
    pub tag_links: Vec<(u32, u32)>,
    /// Requests nothing in the tree answered (ports keep their defaults;
    /// mailbox ends may still be answered by an engine).
    pub unresolved: Vec<u32>,
    /// Blocks with children whose impl defines `process` (never run; warned).
    pub ignored_process: Vec<u32>,
    /// The Begin, Parallel and End blocks, if the root is `Phased`.
    pub phases: Option<[u32; 3]>,
    /// The outputs tagged `SHOULD_LOOP` (any phase).
    pub should_loop: Vec<u32>,
    /// The outputs tagged `STEP_AGAIN` (any phase).
    pub step_again: Vec<u32>,
    /// Begin's outputs tagged `RUN_PARALLEL`: the Parallel phase is
    /// skipped in a step one of them is `false`.
    pub run_parallel: Vec<u32>,
}

impl Layout {
    pub fn port(&self, port: usize) -> &PortInfo {
        self.ports[port].as_ref().expect("live port")
    }

    /// The root's dictionary, each port once (aliases name a port twice).
    pub fn exposed_ports(&self) -> impl Iterator<Item = usize> + '_ {
        let mut ports: Vec<usize> = self.interfaces.iter().map(|i| i.port as usize).collect();
        ports.sort_unstable();
        ports.dedup();
        ports.into_iter()
    }

    /// A handle's port, if it's from this tree, still exists, and is
    /// exposed by the root.
    pub fn handle(&self, handle: &impl PortHandle) -> Result<usize, AccessError> {
        if handle.port_tree() == u32::MAX {
            return Err(AccessError::Unregistered);
        }
        if handle.port_tree() != self.tree {
            return Err(AccessError::ForeignHandle);
        }
        let port = handle.port_index() as usize;
        match self.ports.get(port) {
            Some(Some(_)) if self.exposed[port] => Ok(port),
            Some(Some(info)) => Err(AccessError::NotExposed(info.path.clone())),
            _ => Err(AccessError::Gone),
        }
    }

    /// Like [`handle`](Self::handle), also checking the value type (a
    /// handle from before a rebuild may name a port whose type changed).
    pub fn typed<T: 'static>(&self, handle: &impl PortHandle) -> Result<usize, AccessError> {
        let port = self.handle(handle)?;
        self.check_type::<T>(port)?;
        Ok(port)
    }

    pub fn by_id(&self, id: InterfaceId) -> Result<usize, AccessError> {
        self.interfaces
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.port as usize)
            .ok_or(AccessError::UnknownInterface(id))
    }

    pub fn check_type<T: 'static>(&self, port: usize) -> Result<(), AccessError> {
        let info = self.port(port);
        if info.type_id != TypeId::of::<T>() {
            return Err(AccessError::WrongType { path: info.path.clone(), actual: info.type_name });
        }
        Ok(())
    }

    /// The slot of a knob (an unconnected input), for setting it.
    pub fn knob_slot(&self, port: usize) -> Result<usize, AccessError> {
        let info = self.port(port);
        match (info.knob, info.slot) {
            (true, Some(slot)) => Ok(slot as usize),
            _ => Err(AccessError::NotAKnob(info.path.clone())),
        }
    }
}

/// Per outbox port: its targets, as the type-specific `Vec<Arc<Mailbox<M>>>`.
pub(crate) struct TargetTable(pub Vec<Option<Box<dyn Any + Send + Sync>>>);

impl TargetTable {
    /// Typed target lists from type-erased ones.
    pub fn new(layout: &Layout, lists: &[Vec<AnyMailbox>]) -> Self {
        let table = layout
            .ports
            .iter()
            .enumerate()
            .map(|(port, info)| {
                let info = info.as_ref()?;
                let fns = info.mail.filter(|_| info.kind == InterfaceKind::Outbox)?;
                let mut targets = (fns.make_targets)();
                for mailbox in lists.get(port).into_iter().flatten() {
                    (fns.add_target)(&mut *targets, mailbox.clone());
                }
                Some(targets)
            })
            .collect();
        Self(table)
    }
}

/// What a workstream's stepping thread owns.
pub(crate) struct Graph {
    pub blocks: Vec<Option<Box<dyn Block>>>,
    /// Block indices in execution order.
    pub order: Vec<u32>,
    /// Per block: merges to run before it.
    pub merges: Vec<Vec<MergeStep>>,
    pub slots: Vec<Slot>,
    /// Per port: the slot it reads or writes (`u32::MAX` for none).
    pub port_slot: Vec<u32>,
    /// Per port: its block (`u32::MAX` for holes).
    pub port_owner: Vec<u32>,
    /// Per port: an input its block may take the value of (`Io::take`).
    pub takes: Vec<bool>,
    /// Per port: the inbox's mailbox.
    pub mailbox: Vec<Option<AnyMailbox>>,
    /// Per port (inboxes): messages this step may still take.
    pub budget: Vec<AtomicUsize>,
    pub inboxes: Vec<u32>,
    /// How the Parallel phase runs on a pool (phased workstreams only).
    pub parallel: Option<ParallelPlan>,
    /// The scratch memory of the blocks run one after another, on the
    /// workstream's thread.
    pub scratch: Bump,
    pub layout: Arc<Layout>,
}

/// The Parallel phase as a dependency graph, for a thread pool (design §3a):
/// a block may run once every Parallel block it reads from has run. Begin's
/// blocks have all run by then, and End's wait for the whole phase.
pub(crate) struct ParallelPlan {
    /// Parallel blocks run at `order[start..end]` (the phases are contiguous
    /// in the execution order).
    pub start: usize,
    pub end: usize,
    /// The Parallel blocks (block indices), in execution order.
    pub blocks: Vec<u32>,
    /// Per entry of `blocks`: how many other Parallel blocks it reads from.
    pub deps: Vec<u32>,
    /// Per entry: the entries that read from it.
    pub dependents: Vec<Vec<u32>>,
    /// Whether the pool is worth it: more than one Parallel block has ports
    /// (composites have none; they only link). With one, the hand-off
    /// would only add latency, so the phase runs on the workstream's
    /// thread.
    pub parallel: bool,
    /// Per step: dependencies still to run, counted down by the pool.
    pub remaining: Vec<AtomicU32>,
    /// Per step: the blocks, moved here so each pool thread can take the
    /// one it runs (a block runs on one thread at a time; `Mutex` only
    /// needs `Block: Send`). Moved back after the phase.
    pub cells: Vec<Mutex<Cell>>,
}

/// A Parallel block while its phase runs on the pool, and the scratch memory
/// it runs with ([`Io::scratch`](crate::Io::scratch)): one each, so none waits
/// for another's. Not one per pool thread: a block that waits for work it gave
/// the pool may run another block meanwhile, on the same thread.
#[derive(Default)]
pub(crate) struct Cell {
    pub block: Option<Box<dyn Block>>,
    pub scratch: Bump,
}

/// Compile a built tree. Inbox mailboxes of `previous` are reused for
/// inboxes that still exist; `external` targets (links made by the engine)
/// are added to outbox target lists by ID. Returns the graph and each
/// outbox's target list (type-erased).
pub(crate) fn compile(
    mut build: Build,
    root_id: BlockId,
    realtime: bool,
    previous: Option<&Layout>,
    external: &HashMap<InterfaceId, Vec<AnyMailbox>>,
) -> Result<(Graph, Vec<Vec<AnyMailbox>>), BuildError> {
    let port_count = build.ports.len();
    let block_count = build.blocks.len();
    let mut slots = Vec::new();
    let mut port_slot = vec![u32::MAX; port_count];
    let mut owns_slot = vec![false; port_count];
    let mut knob = vec![false; port_count];
    let mut new_slot = |value: Value| {
        slots.push(AtomicRefCell::new(value));
        (slots.len() - 1) as u32
    };

    // The execution order first: draining inputs take their sources in it.
    let phase = phases_of(&build);
    let order = execution_order(&build, &phase)?;
    let executes_at: HashMap<u32, usize> = order.iter().enumerate().map(|(i, &b)| (b, i)).collect();

    // Outputs first: every output owns a slot.
    for (i, port) in build.ports.iter_mut().enumerate() {
        if let Some(port) = port.as_mut().filter(|p| p.kind == InterfaceKind::Out) {
            port_slot[i] = new_slot(port.value.take().expect("value"));
            owns_slot[i] = true;
        }
    }
    // Inputs: a single link reads the source's slot directly (no copy);
    // otherwise the input keeps its own value.
    let mut merges: Vec<Vec<MergeStep>> = (0..block_count).map(|_| Vec::new()).collect();
    for i in 0..port_count {
        let Some(port) = build.ports[i].as_ref().filter(|p| p.kind == InterfaceKind::In) else { continue };
        let mut froms: Vec<u32> = build.links.iter().filter(|&&(_, to)| to as usize == i).map(|&(from, _)| from).collect();
        if port.merge == MergeMode::Drain {
            // Drained in the order the writers run (decision 16: the later
            // writer wins), whatever order the links were made in.
            froms.sort_by_key(|&from| executes_at.get(&build.port(from).owner).copied().unwrap_or(usize::MAX));
        }
        let sources: Vec<usize> = froms.iter().map(|&from| port_slot[from as usize] as usize).collect();
        let (merge, owner, clear, merge_fn, drain_fn) = (port.merge, port.owner, port.clear, port.merge_fn, port.drain_fn);
        match (merge, sources.as_slice()) {
            (MergeMode::Single, [source]) => port_slot[i] = *source as u32,
            (_, []) => {
                let value = build.ports[i].as_mut().and_then(|p| p.value.take()).expect("value");
                port_slot[i] = new_slot(value);
                owns_slot[i] = true;
                knob[i] = true;
            }
            (mode, _) => {
                let value = build.ports[i].as_mut().and_then(|p| p.value.take()).expect("value");
                let into = new_slot(value);
                port_slot[i] = into;
                merges[owner as usize].push(MergeStep {
                    into: into as usize,
                    sources,
                    mode,
                    clear: clear.expect("merging inputs have merge functions"),
                    merge: merge_fn.expect("merging inputs have merge functions"),
                    drain: drain_fn.expect("merging inputs have merge functions"),
                });
            }
        }
    }

    check_takes(&build)?;

    // Mailboxes: one per inbox (the previous one if the inbox survived).
    let mut mailbox: Vec<Option<AnyMailbox>> = vec![None; port_count];
    let mut inboxes = Vec::new();
    for (i, port) in build.live_ports() {
        let Some(fns) = port.mail else { continue };
        match port.kind {
            InterfaceKind::Inbox => {
                let reused = previous
                    .and_then(|p| p.ports.get(i as usize)?.as_ref())
                    .filter(|old| old.kind == InterfaceKind::Inbox && old.type_id == port.type_id)
                    .and_then(|old| old.mailbox.clone());
                let mailbox_here = reused.unwrap_or_else(|| (fns.make_mailbox)(port.delivery, realtime));
                if realtime {
                    // The real-time thread reads it: never grow it there.
                    (fns.make_fixed)(&*mailbox_here);
                }
                mailbox[i as usize] = Some(mailbox_here);
                inboxes.push(i);
            }
            InterfaceKind::Outbox if realtime && fns.drops => {
                return Err(BuildError::NotRealtimeSafe { path: build.port_path(i), type_name: port.type_name });
            }
            _ => {}
        }
    }

    // Outbox targets: links inside the tree, plus those the engine made.
    let mut targets: Vec<Vec<AnyMailbox>> = vec![Vec::new(); port_count];
    for &(from, to) in &build.mail_links {
        targets[from as usize].push(mailbox[to as usize].clone().expect("inbox"));
    }
    let root_index = build.order[0];
    let root_block = build.block(root_index).id;
    for (i, port) in build.live_ports() {
        if port.kind == InterfaceKind::Outbox {
            let id = InterfaceId { block: build.block(port.owner).id, key: port.key };
            targets[i as usize].extend(external.get(&id).into_iter().flatten().cloned());
        }
    }

    let parallel = parallel_plan(&build, &phase, &order);
    let should_loop = flag_ports(&build, SHOULD_LOOP);
    let step_again = flag_ports(&build, crate::STEP_AGAIN);
    let run_parallel = run_parallel_ports(&build, &phase);
    let interfaces = std::mem::take(&mut build.block_mut(root_index).dictionary);
    let mut exposed = vec![false; port_count];
    for interface in &interfaces {
        exposed[interface.port as usize] = true;
    }

    let parents: HashMap<u32, u32> =
        build.order.iter().flat_map(|&p| build.block(p).children.iter().map(move |&c| (c, p))).collect();
    // A block with children is structure only: its process never runs.
    let ignored_process: Vec<u32> = build
        .order
        .iter()
        .copied()
        .filter(|&b| {
            let block = build.block(b);
            !block.children.is_empty() && block.block.as_ref().is_some_and(|i| i.defines_process())
        })
        .collect();
    for &b in &ignored_process {
        let block = build.block(b);
        log::warn!(
            "block {:?} ({}) has children, so its process never runs: move its work into a child block (docs/design/scene-forest.md)",
            block.path,
            block.type_name
        );
    }
    let layout = Layout {
        tree: build.tree,
        root_id: root_block,
        realtime,
        blocks: build
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let b = b.as_ref()?;
                Some(BlockInfo {
                    id: b.id,
                    type_id: b.type_id,
                    type_name: b.type_name,
                    doc: b.doc,
                    label: b.label.clone(),
                    path: b.path.clone(),
                    parent: parents.get(&(i as u32)).copied(),
                    children: b.children.clone(),
                    phase: phase.get(&(i as u32)).copied(),
                })
            })
            .collect(),
        ports: (0..port_count)
            .map(|i| {
                let p = build.ports[i].as_ref()?;
                Some(PortInfo {
                    id: InterfaceId { block: build.block(p.owner).id, key: p.key },
                    owner: p.owner,
                    label: p.label.clone(),
                    merge: p.merge,
                    kind: p.kind,
                    type_id: p.type_id,
                    type_name: p.type_name,
                    schema: p.schema.clone(),
                    path: build.port_path(i as u32),
                    slot: (port_slot[i] != u32::MAX).then_some(port_slot[i]),
                    owns_slot: owns_slot[i],
                    knob: knob[i],
                    mail: p.mail,
                    mailbox: mailbox[i].clone(),
                    provides: p.provides,
                    requests: p.requests,
                })
            })
            .collect(),
        block_index: build.order.iter().map(|&b| (build.block(b).id, b)).collect(),
        port_index: build
            .live_ports()
            .map(|(i, p)| (InterfaceId { block: build.block(p.owner).id, key: p.key }, i))
            .collect(),
        interfaces,
        exposed,
        registration: build.order.clone(),
        execution: order.clone(),
        links: build.links.clone(),
        mail_links: build.mail_links.clone(),
        tag_links: build.tag_links.clone(),
        unresolved: build.unresolved.clone(),
        ignored_process,
        phases: build.phases,
        should_loop,
        step_again,
        run_parallel,
    };
    debug_assert_eq!(layout.root_id, root_id);

    let graph = Graph {
        port_owner: (0..port_count).map(|i| build.ports[i].as_ref().map_or(u32::MAX, |p| p.owner)).collect(),
        takes: (0..port_count).map(|i| build.ports[i].as_ref().is_some_and(|p| p.takes)).collect(),
        blocks: build.blocks.into_iter().map(|b| b.and_then(|b| b.block)).collect(),
        order,
        merges,
        slots,
        port_slot,
        mailbox,
        budget: (0..port_count).map(|_| AtomicUsize::new(0)).collect(),
        inboxes,
        parallel,
        scratch: Bump::new(),
        layout: Arc::new(layout),
    };
    Ok((graph, targets))
}

/// An input whose block takes its value must be the only reader of the
/// output it's linked to (with a single link the two share one slot, so
/// another reader would find the value gone). A merged input has its own
/// slot, so taking from it is always fine. A **draining** input
/// (`MergeMode::Drain`) empties every source, so each of them may have no
/// other reader either.
fn check_takes(build: &Build) -> Result<(), BuildError> {
    for (input, _) in build.live_ports().filter(|(_, p)| p.merge == MergeMode::Drain) {
        for &(output, _) in build.links.iter().filter(|&&(_, to)| to == input) {
            let others: Vec<String> = build
                .links
                .iter()
                .filter(|&&(from, to)| from == output && to != input)
                .map(|&(_, to)| build.port_path(to))
                .collect();
            if !others.is_empty() {
                return Err(BuildError::SharedTake {
                    input: build.port_path(input),
                    output: build.port_path(output),
                    others,
                });
            }
        }
    }
    for (input, port) in build.live_ports().filter(|(_, p)| p.takes && p.merge == MergeMode::Single) {
        let Some(&(output, _)) = build.links.iter().find(|&&(_, to)| to == input) else { continue };
        let others: Vec<String> = build
            .links
            .iter()
            .filter(|&&(from, to)| from == output && to != input)
            .map(|&(_, to)| build.port_path(to))
            .collect();
        if !others.is_empty() {
            debug_assert_eq!(port.kind, InterfaceKind::In);
            return Err(BuildError::SharedTake { input: build.port_path(input), output: build.port_path(output), others });
        }
    }
    Ok(())
}

/// The Parallel phase's plan (see [`ParallelPlan`]), if the workstream has phases.
fn parallel_plan(build: &Build, phase: &HashMap<u32, Phase>, order: &[u32]) -> Option<ParallelPlan> {
    build.phases?;
    let is_parallel = |b: &u32| phase.get(b) == Some(&Phase::Parallel);
    let start = order.iter().position(is_parallel)?;
    let end = start + order[start..].iter().take_while(|b| is_parallel(b)).count();
    debug_assert!(!order[end..].iter().any(is_parallel), "the Parallel phase is contiguous in the execution order");
    let blocks = order[start..end].to_vec();
    let entry: HashMap<u32, u32> = blocks.iter().enumerate().map(|(i, &b)| (b, i as u32)).collect();

    let mut edges: Vec<(u32, u32)> = build
        .links
        .iter()
        .map(|&(from, to)| (build.port(from).owner, build.port(to).owner))
        .chain(build.order_edges.iter().copied())
        .filter_map(|(from, to)| Some((*entry.get(&from)?, *entry.get(&to)?)))
        .filter(|(from, to)| from != to)
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let mut deps = vec![0u32; blocks.len()];
    let mut dependents = vec![Vec::new(); blocks.len()];
    for (from, to) in edges {
        deps[to as usize] += 1;
        dependents[from as usize].push(to);
    }
    let with_ports = blocks.iter().filter(|&&b| !build.block(b).ports.is_empty()).count();
    Some(ParallelPlan {
        start,
        end,
        remaining: deps.iter().map(|&d| AtomicU32::new(d)).collect(),
        cells: blocks.iter().map(|_| Mutex::default()).collect(),
        parallel: with_ports > 1,
        blocks,
        deps,
        dependents,
    })
}

/// Each block's phase, in a phased workstream: everything under the
/// Begin, Parallel or End block. (The root has none.)
fn phases_of(build: &Build) -> HashMap<u32, Phase> {
    let mut result = HashMap::new();
    let Some(phases) = build.phases else { return result };
    for (block, phase) in phases.into_iter().zip(Phase::ALL) {
        let mut stack = vec![block];
        while let Some(b) = stack.pop() {
            result.insert(b, phase);
            stack.extend(build.block(b).children.iter().copied());
        }
    }
    result
}

/// Every `bool` output tagged `flag`, anywhere in the tree. `SHOULD_LOOP`: the
/// workstream steps again if any is `true` (decision 29, owner 2026-12-02).
fn flag_ports(build: &Build, flag: crate::Tag<bool>) -> Vec<u32> {
    build
        .live_ports()
        .filter(|(_, p)| {
            p.kind == InterfaceKind::Out
                && p.provides.is_some_and(|t| t.id == flag.id())
                && p.type_id == std::any::TypeId::of::<bool>()
        })
        .map(|(port, _)| port)
        .collect()
}

/// Every `bool` output tagged `RUN_PARALLEL` in the Begin phase.
fn run_parallel_ports(build: &Build, phase: &HashMap<u32, Phase>) -> Vec<u32> {
    build
        .live_ports()
        .filter(|(_, p)| {
            p.kind == InterfaceKind::Out
                && p.provides.is_some_and(|t| t.id == crate::RUN_PARALLEL.id())
                && p.type_id == std::any::TypeId::of::<bool>()
                && phase.get(&p.owner) == Some(&Phase::Begin)
        })
        .map(|(port, _)| port)
        .collect()
}

/// Topological order of all blocks: a block runs after every block whose
/// outputs it reads, and after any it was ordered after (`order_edges`). Kahn's algorithm, taking blocks in registration order
/// whenever there's a choice, so the order is deterministic. (Mail links
/// don't order anything: messages arrive by the next step.)
///
/// With phases, the choice goes to the earliest phase first, so every
/// Begin block runs before every Parallel block, and those before End's. A
/// port link from a later phase back to an earlier one is an error.
fn execution_order(build: &Build, phase: &HashMap<u32, Phase>) -> Result<Vec<u32>, BuildError> {
    let order = &build.order;
    let position: HashMap<u32, usize> = order.iter().enumerate().map(|(i, &b)| (b, i)).collect();
    let owner = |port: u32| position[&build.port(port).owner];
    // The root (no phase) counts as Begin: it's a composite that does nothing.
    let rank = |b: usize| phase.get(&order[b]).copied().unwrap_or(Phase::Begin);
    for &(from, to) in &build.links {
        let (f, t) = (rank(owner(from)), rank(owner(to)));
        if f > t {
            return Err(BuildError::PhaseOrder {
                from: build.port_path(from),
                to: build.port_path(to),
                from_phase: f,
                to_phase: t,
            });
        }
    }
    for &(from, to) in &build.order_edges {
        let (f, t) = (rank(position[&from]), rank(position[&to]));
        if f > t {
            return Err(BuildError::PhaseOrder {
                from: build.block(from).path.clone(),
                to: build.block(to).path.clone(),
                from_phase: f,
                to_phase: t,
            });
        }
    }
    let edges: Vec<(usize, usize)> = build
        .links
        .iter()
        .map(|&(from, to)| (owner(from), owner(to)))
        .chain(build.order_edges.iter().map(|&(from, to)| (position[&from], position[&to])))
        .collect();
    let mut incoming = vec![0usize; order.len()];
    for &(_, to) in &edges {
        incoming[to] += 1;
    }
    let mut done = vec![false; order.len()];
    let mut result = Vec::with_capacity(order.len());
    while result.len() < order.len() {
        let Some(next) = (0..order.len()).filter(|&b| !done[b] && incoming[b] == 0).min_by_key(|&b| (rank(b), b)) else {
            let stuck = (0..order.len()).filter(|&b| !done[b]).map(|b| build.block(order[b]).path.clone()).collect();
            return Err(BuildError::Cycle(stuck));
        };
        done[next] = true;
        result.push(order[next]);
        for &(from, to) in &edges {
            if from == next {
                incoming[to] -= 1;
            }
        }
    }
    Ok(result)
}
