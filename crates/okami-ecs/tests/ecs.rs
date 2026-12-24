//! The ECS in a workstream: queries see the start-of-step world, stores
//! apply at the end of Parallel (last writer wins), placeholders resolve,
//! despawns come last, buffers drain, hand-linked pins are left alone;
//! deltas are made by database store and applied by database load.

use okami_block::{Block, Child, Engine, In, Io, LinkError, Linker, Nothing, Out, Phase, Phased, Ports, Workstream};
use okami_ecs::{
    Component, DatabaseDelta, Despawn, Ecs, EcsParallel, Entity, Query, Spawn, Store, With, Without, World,
};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Position(f32);
impl Component for Position {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Velocity(f32);
impl Component for Velocity {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Frozen;

/// What the tests watch and send.
type Moving = (Position, Velocity);
impl Component for Frozen {}

fn ecs_with(things: &[(f32, Option<f32>)]) -> (Ecs, Vec<Entity>) {
    let ecs = Ecs::new();
    let entities = {
        let mut world = ecs.world_mut();
        things
            .iter()
            .map(|&(p, v)| {
                let e = world.spawn();
                world.insert(e, Position(p));
                if let Some(v) = v {
                    world.insert(e, Velocity(v));
                }
                e
            })
            .collect()
    };
    (ecs, entities)
}

fn position(ecs: &Ecs, e: Entity) -> Option<f32> {
    ecs.world().get::<Position>(e).map(|p| p.0)
}

type Root<W> = Phased<Nothing, EcsParallel<W>, Nothing>;

fn workstream<W: Block>(ecs: &Ecs, work: W) -> Workstream {
    Workstream::build(okami_ecs::phased(ecs, Nothing, work, Nothing)).unwrap()
}

// ---- moving -------------------------------------------------------------------------

/// Moves everything with a velocity that isn't frozen.
#[derive(Ports, Default)]
struct Move {
    #[input]
    movers: In<Query<(Position, Velocity, Without<Frozen>)>>,
    #[output]
    moved: Out<Store<Position>>,
}

#[okami_block::block]
impl Block for Move {
    fn process(&mut self, io: &Io) {
        let movers = io.read(self.movers);
        let mut moved = io.write(self.moved);
        for (entity, (p, v, ())) in movers.view().iter() {
            moved.set(entity, Position(p.0 + v.0));
        }
    }
}

/// Reads positions in the same step as `Move`, after it (by a link): sees
/// the start-of-step world anyway.
#[derive(Ports, Default)]
struct Watch {
    #[input]
    after: In<u32>,
    #[input]
    all: In<Query<(Position,)>>,
    #[output]
    sum: Out<f32>,
}

#[okami_block::block]
impl Block for Watch {
    fn process(&mut self, io: &Io) {
        *io.write(self.sum) = io.read(self.all).view().iter().map(|(_, (p,))| p.0).sum();
    }
}

/// Runs first (its output orders `Watch` after `Move`'s step-mate).
#[derive(Ports, Default)]
struct Tick {
    #[output]
    out: Out<u32>,
}
#[okami_block::block]
impl Block for Tick {}

#[derive(Ports, Default)]
struct MoveAndWatch {
    #[child]
    movement: Child<Move>,
    #[child]
    tick: Child<Tick>,
    #[child]
    watch: Child<Watch>,
}

#[okami_block::block]
impl Block for MoveAndWatch {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.tick].out, l[self.watch].after)
    }
}

#[test]
fn queries_read_the_start_of_step_world_and_stores_apply_at_the_end() {
    let (ecs, e) = ecs_with(&[(0.0, Some(1.0)), (10.0, Some(2.0)), (100.0, None)]);
    let mut ws = workstream(&ecs, MoveAndWatch::default());
    ws.step();
    assert_eq!(
        [position(&ecs, e[0]), position(&ecs, e[1]), position(&ecs, e[2])],
        [Some(1.0), Some(12.0), Some(100.0)]
    );
    // `Watch` read the world as it was when the step began.
    let sum = |ws: &Workstream| {
        let work = ws.parallel::<MoveAndWatch>().unwrap();
        *ws.read(ws.get(work.watch).unwrap().sum).unwrap()
    };
    assert_eq!(sum(&ws), 110.0);
    ws.step();
    assert_eq!(sum(&ws), 113.0);
    assert_eq!(position(&ecs, e[0]), Some(2.0));
}

#[test]
fn one_port_per_type_and_filters_apply() {
    let (ecs, e) = ecs_with(&[(0.0, Some(1.0)), (0.0, Some(1.0))]);
    ecs.world_mut().insert(e[1], Frozen);
    let mut ws = workstream(&ecs, MoveAndWatch::default());
    ws.step();
    assert_eq!(position(&ecs, e[0]), Some(1.0));
    assert_eq!(position(&ecs, e[1]), Some(0.0), "frozen: Without<Frozen> excludes it");

    let root = ws.root::<Root<MoveAndWatch>>().unwrap();
    let work = ws.get(root.parallel).unwrap();
    let (load, store) = (ws.get(work.load).unwrap(), ws.get(work.store).unwrap());
    assert_eq!(load.queries(), 2, "two query types: (Position, Velocity, Without<Frozen>) and (Position,)");
    assert_eq!(store.stores(), 1);
}

#[test]
fn the_ecs_runs_the_same_on_a_pool() {
    let (ecs, e) = ecs_with(&[(0.0, Some(1.0)), (5.0, Some(-1.0))]);
    let mut ws = workstream(&ecs, MoveAndWatch::default());
    assert!(ws.is_pooled());
    for _ in 0..4 {
        ws.step();
    }
    assert_eq!([position(&ecs, e[0]), position(&ecs, e[1])], [Some(4.0), Some(1.0)]);
}

// ---- several writers -----------------------------------------------------------------

/// Sets every position to `value`.
#[derive(Ports, Default)]
struct SetAll {
    value: f32,
    #[input]
    all: In<Query<(With<Position>,)>>,
    #[output]
    out: Out<Store<Position>>,
}

#[okami_block::block]
impl Block for SetAll {
    fn process(&mut self, io: &Io) {
        let all = io.read(self.all);
        let mut out = io.write(self.out);
        for &entity in all.entities() {
            out.set(entity, Position(self.value));
        }
    }
}

#[derive(Ports, Default)]
struct TwoWriters {
    #[child(init = SetAll { value: 1.0, ..Default::default() })]
    first: Child<SetAll>,
    #[child(init = SetAll { value: 2.0, ..Default::default() })]
    second: Child<SetAll>,
}

#[okami_block::block]
impl Block for TwoWriters {}

#[test]
fn the_later_writer_wins_and_buffers_start_each_step_empty() {
    let (ecs, e) = ecs_with(&[(0.0, None)]);
    let mut ws = workstream(&ecs, TwoWriters::default());
    for _ in 0..5 {
        ws.step();
        // `second` runs after `first` (registration order), so it wins,
        // even when the pool runs them at once.
        assert_eq!(position(&ecs, e[0]), Some(2.0));
    }
    let work = ws.parallel::<TwoWriters>().unwrap();
    let first = ws.get(work.first).unwrap().out;
    assert!(ws.read(first).unwrap().is_empty(), "drained by database store");
}

// ---- spawning and despawning --------------------------------------------------------

/// Spawns one entity a step with a position and a velocity, and despawns
/// everything at or past 3.
#[derive(Ports, Default)]
struct Life {
    #[input]
    all: In<Query<(Position,)>>,
    #[output]
    spawn: Out<Spawn>,
    #[output]
    positions: Out<Store<Position>>,
    #[output]
    velocities: Out<Store<Velocity>>,
    #[output]
    despawn: Out<Despawn>,
}

#[okami_block::block]
impl Block for Life {
    fn process(&mut self, io: &Io) {
        let born = io.write(self.spawn).spawn();
        assert!(born.is_placeholder());
        io.write(self.positions).set(born, Position(0.0));
        io.write(self.velocities).set(born, Velocity(1.0));
        let all = io.read(self.all);
        let mut despawn = io.write(self.despawn);
        let mut positions = io.write(self.positions);
        for (entity, (p,)) in all.view().iter() {
            if p.0 >= 3.0 {
                despawn.despawn(entity);
                // Dropped: the despawn comes last.
                positions.set(entity, Position(-1.0));
            }
        }
    }
}

#[derive(Ports, Default)]
struct LifeAndMove {
    #[child]
    life: Child<Life>,
    #[child]
    movement: Child<Move>,
}
#[okami_block::block]
impl Block for LifeAndMove {}

#[test]
fn spawned_placeholders_resolve_and_despawn_comes_last() {
    let ecs = Ecs::new();
    let mut ws = workstream(&ecs, LifeAndMove::default());
    ws.step();
    {
        let world = ecs.world();
        assert_eq!(world.len(), 1, "spawned at the end of the step");
        let e = world.entities().next().unwrap();
        assert!(!e.is_placeholder());
        assert_eq!(world.get::<Position>(e), Some(&Position(0.0)));
        assert_eq!(world.get::<Velocity>(e), Some(&Velocity(1.0)));
    }
    for _ in 0..10 {
        ws.step();
    }
    let world = ecs.world();
    // Born each step, moving 1 a step, gone at 3: never more than 4 alive.
    assert_eq!(world.len(), 4);
    // The -1 writes to despawning entities never show: the despawn is last.
    assert!(world.storage::<Position>().unwrap().iter().all(|(_, p)| (0.0..=3.0).contains(&p.0)));
}

/// Writes to one entity, whatever happened to it.
#[derive(Ports, Default)]
struct WriteTo {
    target: Option<Entity>,
    #[output]
    out: Out<Store<Position>>,
}

#[okami_block::block]
impl Block for WriteTo {
    fn process(&mut self, io: &Io) {
        if let Some(target) = self.target {
            io.write(self.out).set(target, Position(7.0));
        }
    }
}

#[test]
fn writes_to_entities_already_gone_are_dropped_and_counted() {
    let (ecs, e) = ecs_with(&[(0.0, None)]);
    ecs.world_mut().despawn(e[0]);
    let mut ws = workstream(&ecs, WriteTo { target: Some(e[0]), out: Out::default() });
    ws.step();
    ws.step();
    let world = ecs.world();
    assert_eq!(world.dropped(), 2);
    assert!(world.is_empty(), "nothing was brought back");
}

// ---- left alone -----------------------------------------------------------------------

/// Provides a query value of its own, linked by hand.
#[derive(Ports, Default)]
struct Fake {
    #[output]
    out: Out<Query<(Position,)>>,
}
#[okami_block::block]
impl Block for Fake {}

#[derive(Ports, Default)]
struct HandLinked {
    #[child]
    fake: Child<Fake>,
    #[child]
    watch: Child<Watch>,
}

#[okami_block::block]
impl Block for HandLinked {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.fake].out, l[self.watch].all)
    }
}

#[test]
fn a_hand_linked_query_pin_is_left_alone() {
    let (ecs, _) = ecs_with(&[(5.0, None)]);
    let mut ws = workstream(&ecs, HandLinked::default());
    ws.step();
    let root = ws.root::<Root<HandLinked>>().unwrap();
    let load = ws.get(ws.get(root.parallel).unwrap().load).unwrap();
    assert_eq!(load.queries(), 0);
    let work = ws.parallel::<HandLinked>().unwrap();
    assert_eq!(*ws.read(ws.get(work.watch).unwrap().sum).unwrap(), 0.0, "the fake query is empty");
}

#[test]
fn without_an_ecs_queries_are_empty() {
    // The same block in a workstream without database load: its pin keeps its
    // default, an empty query.
    let mut ws = Workstream::build(Phased::new(Nothing, Watch::default(), Nothing)).unwrap();
    ws.step();
    let watch = ws.parallel::<Watch>().unwrap();
    assert_eq!(*ws.read(watch.sum).unwrap(), 0.0);
}

// ---- the world itself -----------------------------------------------------------------

#[test]
fn stale_entities_are_recognised() {
    let mut world = World::new();
    let a = world.spawn();
    world.insert(a, Position(1.0));
    assert!(world.despawn(a));
    // (Its index comes back later, with the next generation: one
    // allocator serves every world, tested in entity.rs.)
    let b = world.spawn();
    assert_ne!(a, b);
    assert!(!world.contains(a));
    assert!(!world.insert(a, Position(2.0)), "a stale entity can't be written");
    assert_eq!(world.get::<Position>(b), None);
    assert!(!world.despawn(a));
}

#[test]
fn sparse_sets_stay_dense() {
    let mut world = World::new();
    let es: Vec<Entity> = (0..5).map(|_| world.spawn()).collect();
    for (i, &e) in es.iter().enumerate() {
        world.insert(e, Position(i as f32));
    }
    world.remove::<Position>(es[1]);
    world.remove::<Position>(es[3]);
    let set = world.storage::<Position>().unwrap();
    assert_eq!(set.len(), 3);
    for (i, &e) in es.iter().enumerate() {
        let expected = (i != 1 && i != 3).then_some(Position(i as f32));
        assert_eq!(set.get(e).copied(), expected);
    }
    // A large index gets its own page, not a huge array.
    let far = (0..5000).map(|_| world.spawn()).last().unwrap();
    world.insert(far, Position(9.0));
    assert_eq!(world.get::<Position>(far), Some(&Position(9.0)));
}

#[test]
fn a_query_refreshes_by_hand_and_values_change_in_place() {
    let (ecs, e) = ecs_with(&[(1.0, Some(2.0)), (5.0, None)]);
    // Outside a workstream: no database load, so refresh it yourself.
    let mut movers = Query::<(Position, Velocity)>::default();
    assert!(movers.is_empty());
    movers.refresh_from(&ecs);
    assert_eq!(movers.entities(), &[e[0]]);

    if let Some(p) = ecs.world_mut().get_mut::<Position>(e[1]) {
        p.0 += 1.0;
    }
    assert_eq!(position(&ecs, e[1]), Some(6.0));
    ecs.world_mut().despawn(e[1]);
    assert!(ecs.world_mut().get_mut::<Position>(e[1]).is_none(), "a stale entity has nothing to change");
}

// ---- where load and store run ----------------------------------------------------------

#[test]
fn load_and_store_run_in_work_around_the_blocks_using_the_world() {
    let (ecs, _) = ecs_with(&[(0.0, Some(1.0))]);
    let mut engine = Engine::new();
    engine.add("ecs", workstream(&ecs, MoveAndWatch::default()));
    let snapshot = engine.snapshot();
    let blocks = &snapshot.workstreams[0].blocks;
    let block = |path: &str| blocks.iter().find(|b| b.path == path).unwrap_or_else(|| panic!("no {path}: {blocks:#?}"));
    let (load, store) = (block("move and watch/database load"), block("move and watch/database store"));
    assert_eq!((load.phase, store.phase), (Some(Phase::Parallel), Some(Phase::Parallel)));
    for user in ["move and watch/main/movement", "move and watch/main/watch"] {
        assert!(load.order < block(user).order && block(user).order < store.order, "{user}");
    }
    // `tick` touches no ECS: nothing orders it after load.
    assert!(block("move and watch/main/tick").order < load.order);

    // Generated ports are named after the pins they're linked to.
    let labels = |b: &okami_block::BlockSnapshot| b.interfaces.iter().map(|i| i.label.clone()).collect::<Vec<_>>();
    assert_eq!(labels(load), ["movers", "all"]);
    assert_eq!(labels(store), ["moved"]);
}

// ---- deltas -----------------------------------------------------------------------------

#[test]
fn the_first_delta_holds_everything_later_ones_only_changes() {
    let (ecs, e) = ecs_with(&[(1.0, Some(2.0)), (3.0, None)]);
    let mut world = ecs.world_mut();
    let mut delta = DatabaseDelta::<Moving>::new();
    world.collect(&mut delta);
    assert_eq!(delta.changes::<Position>().unwrap().len(), 2);
    assert_eq!(delta.changes::<Velocity>().unwrap().len(), 1);

    world.collect(&mut delta);
    assert!(delta.is_empty(), "nothing changed since");

    world.insert(e[1], Position(4.0));
    world.insert(e[1], Position(5.0)); // twice: sent once, as it is now
    world.remove::<Velocity>(e[0]);
    world.insert(e[0], Frozen); // not watched
    world.collect(&mut delta);
    let positions: Vec<_> = delta.changes::<Position>().unwrap().iter().map(|(e, p)| (e, p.copied())).collect();
    assert_eq!(positions, [(e[1], Some(Position(5.0)))]);
    let velocities: Vec<_> = delta.changes::<Velocity>().unwrap().iter().map(|(e, v)| (e, v.copied())).collect();
    assert_eq!(velocities, [(e[0], None)]);
    assert!(delta.changes::<Frozen>().is_none());

    world.despawn(e[0]);
    let other = world.spawn();
    world.insert(other, Frozen);
    world.despawn(other); // had nothing watched
    world.collect(&mut delta);
    assert_eq!(delta.despawned(), &[e[0]]);
}

#[test]
fn applied_in_order_deltas_rebuild_the_set_in_another_world() {
    let (ecs, e) = ecs_with(&[(1.0, Some(2.0)), (3.0, None)]);
    let mut other = World::new();
    let mut delta = DatabaseDelta::<Moving>::new();
    let mut step = |change: &dyn Fn(&mut World)| {
        change(&mut ecs.world_mut());
        ecs.world_mut().collect(&mut delta);
        other.apply_delta(&mut delta);
        assert!(delta.is_empty(), "applying empties it");
        // The same ids in both worlds.
        let mirror = |e: Entity| other.contains(e).then_some(e);
        let a = mirror(e[0]).map(|a| (other.get::<Position>(a).copied(), other.get::<Velocity>(a).copied()));
        let b = mirror(e[1]).map(|b| (other.get::<Position>(b).copied(), other.get::<Velocity>(b).copied()));
        (a, b, other.len())
    };
    assert_eq!(step(&|_| {}), (Some((Some(Position(1.0)), Some(Velocity(2.0)))), Some((Some(Position(3.0)), None)), 2));
    assert_eq!(
        step(&|w| {
            w.insert(e[1], Velocity(-1.0));
            w.remove::<Position>(e[0]);
        }),
        (Some((None, Some(Velocity(2.0)))), Some((Some(Position(3.0)), Some(Velocity(-1.0)))), 2)
    );
    assert_eq!(
        step(&|w| {
            w.despawn(e[0]);
        }),
        (None, Some((Some(Position(3.0)), Some(Velocity(-1.0)))), 1)
    );
}

#[test]
fn appended_deltas_apply_as_the_two_would() {
    let mut first = DatabaseDelta::<Moving>::new();
    let mut world = World::new();
    let source = world.spawn();
    first.set(source, Position(1.0));
    let mut second = DatabaseDelta::<Moving>::new();
    second.set(source, Position(2.0));
    assert!(!second.set(source, Frozen), "not in the set");
    first.append(&mut second);
    assert!(second.is_empty());
    let mut other = World::new();
    other.apply_delta(&mut first);
    assert_eq!(other.get::<Position>(source), Some(&Position(2.0)), "under the sender's id");
}

/// End: takes this step's delta of `Moving` from database store.
#[derive(Ports, Default)]
struct Publish {
    #[input(take)]
    changes: In<DatabaseDelta<Moving>>,
    #[output]
    sent: Out<Vec<DatabaseDelta<Moving>>>,
}

#[okami_block::block]
impl Block for Publish {
    fn process(&mut self, io: &Io) {
        let delta = io.take(self.changes);
        io.write(self.sent).push(delta);
    }
}

/// Begin: hands database load whatever deltas it's given (its `next` knob).
#[derive(Ports, Default)]
struct Receive {
    #[input(take)]
    next: In<DatabaseDelta<Moving>>,
    #[output]
    apply: Out<DatabaseDelta<Moving>>,
}

#[okami_block::block]
impl Block for Receive {
    fn process(&mut self, io: &Io) {
        let mut next = io.take(self.next);
        io.write(self.apply).append(&mut next);
    }
}

#[test]
fn database_store_makes_deltas_and_database_load_applies_them_before_the_queries() {
    // The sender moves things; its database store sends what changed.
    let (sender, e) = ecs_with(&[(0.0, Some(1.0)), (10.0, None)]);
    let mut sending =
        Workstream::build(okami_ecs::phased(&sender, Nothing, Move::default(), Publish::default())).unwrap();
    // The receiver mirrors it, and reads it through a query in the same step.
    let receiver = Ecs::new();
    let mut receiving =
        Workstream::build(okami_ecs::phased(&receiver, Receive::default(), Watch::default(), Nothing)).unwrap();
    let next = receiving.root::<Phased<Receive, EcsParallel<Watch>, Nothing>>().map(|r| r.begin).unwrap();
    let next = receiving.get(next).unwrap().next;
    let sum = receiving.parallel::<Watch>().unwrap().sum;

    let mut sums = Vec::new();
    for _ in 0..3 {
        sending.step();
        let publish = sending.root::<Phased<Nothing, EcsParallel<Move>, Publish>>().map(|r| r.end).unwrap();
        let sent = sending.get(publish).unwrap().sent;
        let delta = sending.read(sent).unwrap().last().cloned().unwrap();
        receiving.set(next, delta).unwrap();
        receiving.step();
        sums.push(*receiving.read(sum).unwrap());
    }
    // Positions after each sender step: (1, 10), (2, 10), (3, 10).
    assert_eq!(sums, [11.0, 12.0, 13.0], "the step reads the delta it applied");
    let world = receiver.world();
    assert_eq!(world.len(), 2);
    assert_eq!(world.get::<Velocity>(e[0]), Some(&Velocity(1.0)), "the sender's entity, the same id");

    let root = receiving.root::<Phased<Receive, EcsParallel<Watch>, Nothing>>().unwrap();
    assert_eq!(receiving.get(receiving.get(root.parallel).unwrap().load).unwrap().deltas(), 1);
    let root = sending.root::<Phased<Nothing, EcsParallel<Move>, Publish>>().unwrap();
    assert_eq!(sending.get(sending.get(root.parallel).unwrap().store).unwrap().deltas(), 1);
}
