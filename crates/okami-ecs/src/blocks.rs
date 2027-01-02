//! Database load and database store: the blocks built last (design E2), in the Parallel
//! phase, and [`phased`], a workstream root with both.

use std::any::{Any, TypeId};

use bumpalo::collections::CollectIn;
use okami_block::{
    AnyPort, Block, Child, InterfaceKind, Io, LateScope, MergeMode, Phase, Phased, Ports, Registrar, Unlinked,
};
use rayon::prelude::*;

use crate::{
    Ecs,
    changed::{ChangedInfo, ChangedKind, TakeFn},
    delta::{DeltaInfo, DeltaKind},
    query::{QueryInfo, QueryKind, Refresh},
    store::{ApplyFn, Resolve, Stage, StoreInfo, StoreKind},
};

/// A workstream root with an ECS: `begin`; `parallel` wrapped with **database
/// load** and **database store** ([`EcsParallel`]); `end`. Unlinked pins find them
/// (one port per type, design E6):
///
/// - `In<Query<Q>>` in Parallel: fed by database load;
/// - `Out<Store<T>>`, `Out<Spawn>`, `Out<Despawn>` in Parallel: applied by database
///   store;
/// - `Out<DatabaseDelta<S>>` in Begin or Parallel: applied by database load, before it
///   refreshes the queries;
/// - `In<DatabaseDelta<S>>` in Parallel or End: what changed in `S` this step,
///   made by database store after it applies the step's writes;
/// - `In<Changed<T>>` in Parallel: the entities whose `T` changed since the
///   previous step (its writes and this step's deltas), from database load.
///
/// The Parallel block is labelled after `work` (`SimParallel` → `sim
/// parallel`), not after the wrapper; give it a better one with
/// [`Phased::named`].
pub fn phased<B: Block, W: Block, E: Block>(ecs: &Ecs, begin: B, work: W, end: E) -> Phased<B, EcsParallel<W>, E> {
    Phased::new(begin, EcsParallel::new(ecs, work), end)
        .named(okami_block::Phase::Parallel, okami_block::type_words::<W>())
}

/// One port per distinct type among the `unlinked` interfaces of mark kind
/// `K` that `wanted` picks, each linked to every pin of its type (from
/// the port to an input, from an output to the port). `make` gets the
/// port's [`Spec`](okami_block::Spec): keyed by the type's full name
/// (stable across builds), named after the pins it's linked to (see
/// [`named_after`]). Returns the ports made, with their mark's info.
fn per_type<K: 'static, I: Any>(
    r: &mut Registrar,
    unlinked: &[Unlinked],
    wanted: impl Fn(&Unlinked) -> bool,
    mut make: impl FnMut(&mut Registrar, okami_block::Spec, &I) -> AnyPort,
) -> Vec<(AnyPort, std::sync::Arc<dyn Any + Send + Sync>)> {
    // The pins of each type, in the order the types were first met.
    let mut groups: Vec<(TypeId, Vec<&Unlinked>)> = Vec::new();
    for pin in unlinked.iter().filter(|u| u.mark.kind == TypeId::of::<K>() && wanted(u)) {
        match groups.iter_mut().find(|(t, _)| *t == pin.type_id) {
            Some((_, pins)) => pins.push(pin),
            None => groups.push((pin.type_id, vec![pin])),
        }
    }
    let mut made = Vec::new();
    for (_, pins) in groups {
        let first = pins[0];
        let Some(info) = first.mark.info.downcast_ref::<I>() else {
            continue;
        };
        let spec = okami_block::Spec::new(okami_block::Key::named(first.type_name), named_after(&pins));
        let port = make(r, spec, info);
        for pin in &pins {
            // Same type, so these can't fail but for a bug: never panic in a build.
            let _ = if pin.kind == InterfaceKind::In {
                r.connect_late(port, pin.port)
            } else {
                r.connect_late(pin.port, port)
            };
        }
        made.push((port, first.mark.info.clone()));
    }
    made
}

/// A generated port's name: the names of the pins it's linked to, each
/// once (`globals`; `meshes, sprites` when two blocks name theirs
/// differently), so the graph reads as the blocks do.
fn named_after(pins: &[&Unlinked]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for pin in pins {
        let name = pin.path.rsplit('/').next().unwrap_or(&pin.path);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(", ")
}

fn in_work(pin: &Unlinked) -> bool {
    pin.phase == Some(Phase::Parallel)
}

/// From how many entities on listing queries' matches side by side is worth handing out.
const SIDE_BY_SIDE: usize = 2000;

/// Applies (database load) or collects into (database store) a type-erased delta.
type DeltaFn = fn(&mut dyn Any, &mut crate::World);

/// **Database load**: brings the workstream's ECS world up to date at the
/// start of the Parallel phase, before any block reads it.
///
/// 1. Applies incoming deltas: what another workstream's world changed
///    (the sim's scene, mailed to the renderer), one input per set of
///    components, every delta that came, in order. Then when the world is
///    ([`WorldTime`](crate::WorldTime)), if a Begin block says so.
/// 2. Hands out what changed: one output per component type that blocks
///    in the Parallel phase ask about (`In<Changed<T>>`), the entities
///    whose `T` changed since the previous step, whoever changed it (the
///    previous step's writes, the deltas just applied).
/// 3. Refreshes the queries: one output per query type that blocks in the
///    Parallel phase read (`In<Query<..>>`), so they all see the world as
///    it was at the start of the step. A query whose matches can't have
///    changed keeps its list (nothing it asks about was added to or taken
///    from an entity); the others are listed side by side.
///
/// It's added by itself, after the workstream's own blocks, and wired to
/// them by what they declare: its pins are made for them.
#[derive(okami_block::BlockDoc)]
pub struct DatabaseLoad {
    ecs: Ecs,
    incoming: Vec<(AnyPort, DeltaFn)>,
    changed: Vec<(AnyPort, TakeFn)>,
    outputs: Vec<(AnyPort, Refresh)>,
}

impl DatabaseLoad {
    pub fn new(ecs: &Ecs) -> Self {
        Self { ecs: ecs.clone(), incoming: Vec::new(), changed: Vec::new(), outputs: Vec::new() }
    }

    /// How many component types it tracks changes of.
    pub fn changes(&self) -> usize {
        self.changed.len()
    }

    /// How many query types it feeds.
    pub fn queries(&self) -> usize {
        self.outputs.len()
    }

    /// How many sets of deltas it applies.
    pub fn deltas(&self) -> usize {
        self.incoming.len()
    }
}

impl Ports for DatabaseLoad {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for DatabaseLoad {
    fn register_late(&mut self, r: &mut Registrar, unlinked: &[Unlinked]) {
        let incoming = |pin: &Unlinked| {
            pin.kind == InterfaceKind::Out && matches!(pin.phase, Some(Phase::Begin | Phase::Parallel))
        };
        let made = per_type::<DeltaKind, DeltaInfo>(r, unlinked, incoming, |r, spec, info| {
            r.input_of(spec, &info.port, MergeMode::Drain)
        });
        let mut made: Vec<_> = made
            .into_iter()
            .filter_map(|(port, info)| {
                let info = info.downcast_ref::<DeltaInfo>()?;
                Some((info.last, (port, info.apply)))
            })
            .collect();
        made.sort_by_key(|&(last, _)| last);
        self.incoming = made.into_iter().map(|(_, incoming)| incoming).collect();

        let readers = |pin: &Unlinked| pin.kind == InterfaceKind::In && in_work(pin);
        let made =
            per_type::<ChangedKind, ChangedInfo>(r, unlinked, readers, |r, spec, info| r.output_of(spec, &info.port));
        let mut components = Vec::new();
        self.changed = made
            .into_iter()
            .filter_map(|(port, info)| {
                let info = info.downcast_ref::<ChangedInfo>()?;
                components.push(info.component);
                Some((port, info.take))
            })
            .collect();
        // From scratch, built or rebuilt: the first step reports everything.
        self.ecs.world_mut().track_also(&components);

        let made =
            per_type::<QueryKind, QueryInfo>(r, unlinked, readers, |r, spec, info| r.output_of(spec, &info.port));
        self.outputs = made
            .into_iter()
            .filter_map(|(port, info)| Some((port, info.downcast_ref::<QueryInfo>()?.refresh)))
            .collect();
    }

    fn process(&mut self, io: &Io) {
        if !self.incoming.is_empty() || !self.changed.is_empty() {
            let mut world = self.ecs.world_mut();
            for &(port, apply) in &self.incoming {
                apply(&mut *io.write_any(port), &mut world);
            }
            for &(port, take) in &self.changed {
                take(&mut *io.write_any(port), &mut world);
            }
        }
        let world = self.ecs.world();
        let stale = self.outputs.iter().filter_map(|&(port, refresh)| {
            let mut query = io.write_any(port);
            (refresh.is_stale)(&mut *query, &self.ecs, &world).then_some((query, refresh.list))
        });
        let mut stale = stale.collect_in::<bumpalo::collections::Vec<_>>(io.scratch());
        if world.len() < SIDE_BY_SIDE {
            stale.iter_mut().for_each(|(query, list)| list(&mut **query, &world));
        } else {
            let world = &*world;
            stale.par_iter_mut().for_each(|(query, list)| list(&mut **query, world));
        }
    }
}

/// **Database store**: writes the step's changes into the workstream's ECS
/// world at the end of the Parallel phase, after every block that reads
/// or writes it.
///
/// 1. Applies what blocks wrote (`Out<Store<..>>`, spawns, despawns), every
///    writer in the order they ran: spawns first, then writes, then
///    despawns. Two blocks writing one component: the later one wins. In a
///    step stepped again, what's written to a local entity (not
///    [`Server`](crate::Server)) is dropped, unless it's derived
///    ([`Store`](crate::Store)).
/// 2. Expands prefabs whose scene has loaded (the scene's entities become
///    the prefab's children) and gives new entities their world position,
///    so they appear where they belong on their first frame.
/// 3. Makes the outgoing deltas: what changed in each watched set of
///    components (`In<DatabaseDelta<..>>`), for another workstream to
///    mirror (the sim's scene, mailed to the renderer).
///
/// It's added by itself, after the workstream's own blocks, and wired to
/// them by what they declare.
#[derive(okami_block::BlockDoc)]
pub struct DatabaseStore {
    ecs: Ecs,
    inputs: Vec<(AnyPort, Stage, ApplyFn)>,
    outgoing: Vec<(AnyPort, DeltaFn)>,
    resolve: Resolve,
}

impl DatabaseStore {
    pub fn new(ecs: &Ecs) -> Self {
        Self { ecs: ecs.clone(), inputs: Vec::new(), outgoing: Vec::new(), resolve: Resolve::default() }
    }

    /// How many store types it applies.
    pub fn stores(&self) -> usize {
        self.inputs.len()
    }

    /// How many sets it makes deltas of.
    pub fn deltas(&self) -> usize {
        self.outgoing.len()
    }
}

impl Ports for DatabaseStore {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for DatabaseStore {
    fn register_late(&mut self, r: &mut Registrar, unlinked: &[Unlinked]) {
        // After every block that reads the world (it writes it). Query
        // pins are still unlinked: database store registers before database load.
        for pin in unlinked
            .iter()
            .filter(|u| u.mark.kind == TypeId::of::<QueryKind>() && u.kind == InterfaceKind::In && in_work(u))
        {
            let _ = r.run_after_late(pin.port);
        }

        let stores = |pin: &Unlinked| pin.kind == InterfaceKind::Out && in_work(pin);
        let made = per_type::<StoreKind, StoreInfo>(r, unlinked, stores, |r, spec, info| {
            r.input_of(spec, &info.port, MergeMode::Drain)
        });
        self.inputs = made
            .into_iter()
            .filter_map(|(port, info)| {
                let info = info.downcast_ref::<StoreInfo>()?;
                Some((port, info.stage, info.apply))
            })
            .collect();
        self.inputs.sort_by_key(|&(_, stage, _)| stage);

        let outgoing =
            |pin: &Unlinked| pin.kind == InterfaceKind::In && matches!(pin.phase, Some(Phase::Parallel | Phase::End));
        let made =
            per_type::<DeltaKind, DeltaInfo>(r, unlinked, outgoing, |r, spec, info| r.output_of(spec, &info.port));
        let mut world = self.ecs.world_mut();
        let mut sets = Vec::new();
        self.outgoing = made
            .into_iter()
            .filter_map(|(port, info)| {
                let info = info.downcast_ref::<DeltaInfo>()?;
                (info.watch)(&mut world);
                sets.push(info.set);
                Some((port, info.collect))
            })
            .collect();
        world.keep_watches(&sets);
    }

    fn process(&mut self, io: &Io) {
        let mut world = self.ecs.world_mut();
        self.resolve.clear();
        for &(port, _, apply) in &self.inputs {
            apply(&mut *io.write_any(port), &mut world, &mut self.resolve);
        }
        self.resolve.finish(&mut world);
        world.expand_prefabs();
        world.place_new();
        if world.holds_deltas() {
            return;
        }
        for &(port, collect) in &self.outgoing {
            collect(&mut *io.write_any(port), &mut world);
        }
    }
}

/// A Parallel phase with an ECS world: the workstream's own blocks
/// (`main`) between **database load** and **database store**.
///
/// Load runs before every block that reads the world, so they all see it
/// as it was at the start of the step; store runs after every block that
/// reads or writes it, and applies their writes all at once. Blocks that
/// don't touch the world run alongside them, on the shared thread pool.
/// (See [`phased`].)
#[derive(okami_block::BlockDoc)]
pub struct EcsParallel<W> {
    parts: Option<(W, Ecs)>,
    pub load: Child<DatabaseLoad>,
    pub main: Child<W>,
    pub store: Child<DatabaseStore>,
}

impl<W: Block> EcsParallel<W> {
    pub fn new(ecs: &Ecs, work: W) -> Self {
        Self {
            parts: Some((work, ecs.clone())),
            load: Child::default(),
            main: Child::default(),
            store: Child::default(),
        }
    }
}

impl<W: Block> Ports for EcsParallel<W> {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl<W: Block> Block for EcsParallel<W> {
    fn register(&mut self, r: &mut Registrar) {
        let Some((work, ecs)) = self.parts.take() else {
            return;
        };
        self.main = r.child("main", work);
        // Store first: it must see the query pins before load links them.
        self.store = r.late_child("database store", DatabaseStore::new(&ecs), LateScope::Tree);
        self.load = r.late_child("database load", DatabaseLoad::new(&ecs), LateScope::Tree);
        r.order(self.load, self.store);
    }
}
