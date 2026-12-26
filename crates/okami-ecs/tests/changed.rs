//! `Changed<T>`: which entities' `T` changed since the previous step, from
//! the world's log (`World::take_changes`) and, in a workstream, from
//! database load: this step's deltas and the previous step's writes, each
//! change seen once, the first step after a build reporting everything.

use okami_block::{Block, Child, In, Io, Nothing, Out, Phased, Ports, Workstream};
use okami_ecs::{Changed, Component, DatabaseDelta, EcsParallel, Ecs, Entity, Parent, Store, World};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Position(f32);
impl Component for Position {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Velocity(f32);
impl Component for Velocity {}

fn take(world: &mut World) -> (Vec<Entity>, Vec<Entity>) {
    let mut changed = Changed::<Position>::default();
    world.take_changes(&mut changed);
    (changed.set().to_vec(), changed.removed().to_vec())
}

#[test]
fn the_first_take_reports_every_entity_with_one() {
    let mut world = World::new();
    let a = world.spawn();
    world.insert(a, Position(1.0));
    let b = world.spawn();
    world.insert(b, Velocity(1.0));
    let c = world.spawn();
    world.insert(c, Position(2.0));
    assert!(!world.is_tracked::<Position>());
    assert_eq!(take(&mut world), (vec![a, c], vec![]));
    assert!(world.is_tracked::<Position>());
    assert_eq!(take(&mut world), (vec![], vec![]), "nothing since");
}

#[test]
fn each_entity_once_by_where_it_ended_up() {
    let mut world = World::new();
    let [kept, replaced, removed, despawned, other] = std::array::from_fn(|i| {
        let e = world.spawn();
        if i < 4 {
            world.insert(e, Position(i as f32));
        }
        e
    });
    world.track::<Position>();
    take(&mut world);

    world.insert(replaced, Position(10.0));
    world.insert(replaced, Position(11.0));
    world.remove::<Position>(removed);
    world.despawn(despawned);
    let added = world.spawn();
    world.insert(added, Position(5.0));
    // Added and gone again before the take: in neither list.
    let fleeting = world.spawn();
    world.insert(fleeting, Position(6.0));
    world.despawn(fleeting);
    // Removed, then given one again: set.
    world.remove::<Position>(kept);
    world.insert(kept, Position(0.5));
    // Another type, or a despawn of an entity without one: not reported.
    world.insert(other, Velocity(1.0));
    world.despawn(other);
    world.get_mut::<Position>(replaced).unwrap().0 = 12.0;

    // In the order they were first changed.
    assert_eq!(take(&mut world), (vec![replaced, added, kept], vec![removed, despawned]));
    assert_eq!(take(&mut world), (vec![], vec![]));
}

#[test]
fn the_hierarchy_counts_as_changes() {
    let mut world = World::new();
    let (parent, child) = (world.spawn(), world.spawn());
    let mut changed = Changed::<Parent>::default();
    world.take_changes(&mut changed);
    world.insert(child, Parent::new(parent));
    world.take_changes(&mut changed);
    assert_eq!((changed.set(), changed.removed()), (&[child][..], &[][..]));
    world.despawn(parent); // takes the child with it
    world.take_changes(&mut changed);
    assert_eq!((changed.set(), changed.removed()), (&[][..], &[child][..]));
}

// ---- in a workstream ----------------------------------------------------------------

type Positions = (Position,);

/// Begin: hands database load whatever delta it's given.
#[derive(Ports, Default)]
struct Receive {
    #[input(take)]
    next: In<DatabaseDelta<Positions>>,
    #[output]
    apply: Out<DatabaseDelta<Positions>>,
}

#[okami_block::block]
impl Block for Receive {
    fn process(&mut self, io: &Io) {
        let mut next = io.take(self.next);
        io.write(self.apply).append(&mut next);
    }
}

/// Records what it was told changed, each step.
#[derive(Ports, Default)]
struct See {
    #[input]
    changed: In<Changed<Position>>,
    #[output]
    seen: Out<Vec<(Vec<Entity>, Vec<Entity>)>>,
}

#[okami_block::block]
impl Block for See {
    fn process(&mut self, io: &Io) {
        let changed = io.read(self.changed);
        io.write(self.seen).push((changed.set().to_vec(), changed.removed().to_vec()));
    }
}

/// Writes a position to the entity it's given (once).
#[derive(Ports, Default)]
struct Nudge {
    #[input(take)]
    target: In<Option<Entity>>,
    #[output]
    write: Out<Store<Position>>,
}

#[okami_block::block]
impl Block for Nudge {
    fn process(&mut self, io: &Io) {
        if let Some(e) = io.take(self.target) {
            io.write(self.write).set(e, Position(100.0));
        }
    }
}

#[derive(Ports, Default)]
struct Work {
    #[child]
    see: Child<See>,
    #[child]
    also: Child<See>,
    #[child]
    nudge: Child<Nudge>,
}

#[okami_block::block]
impl Block for Work {}

type Root = Phased<Receive, EcsParallel<Work>, Nothing>;

#[test]
fn database_load_hands_out_the_deltas_and_the_previous_writes() {
    let ecs = Ecs::new();
    let before = {
        let mut world = ecs.world_mut();
        let e = world.spawn();
        world.insert(e, Position(0.0));
        e
    };
    let mut ws = Workstream::build(okami_ecs::phased(&ecs, Receive::default(), Work::default(), Nothing)).unwrap();
    let root = ws.root::<Root>().unwrap();
    let next = ws.get(root.begin).unwrap().next;
    let load = ws.get(root.parallel).unwrap().load;
    assert_eq!(ws.get(load).unwrap().changes(), 1, "one port for both readers");
    let work = ws.parallel::<Work>().unwrap();
    let (see, also, nudge) = (work.see, work.also, work.nudge);
    let target = ws.get(nudge).unwrap().target;

    // Step 1: everything there (the first step after the build).
    ws.step();
    // Step 2: a delta from elsewhere: a new entity, applied this step;
    // and a write of this workstream's own, applied at the end of it.
    let mut world = World::new();
    let sent = world.spawn();
    let mut delta = DatabaseDelta::<Positions>::new();
    delta.set(sent, Position(1.0));
    ws.set(next, delta).unwrap();
    ws.set(target, Some(before)).unwrap();
    ws.step();
    // Step 3: the write (the previous step's), and the sender's despawn.
    let mut delta = DatabaseDelta::<Positions>::new();
    delta.despawn(sent);
    ws.set(next, delta).unwrap();
    ws.step();
    // Step 4: nothing.
    ws.step();

    let seen = |port: Child<See>| ws.read(ws.get(port).unwrap().seen).unwrap().clone();
    let expected = vec![
        (vec![before], vec![]),
        (vec![sent], vec![]),
        (vec![before], vec![sent]),
        (vec![], vec![]),
    ];
    assert_eq!(seen(see), expected);
    assert_eq!(seen(also), expected, "every reader sees the same");
}

#[test]
fn a_type_nobody_asks_about_isnt_tracked() {
    let ecs = Ecs::new();
    let mut ws = Workstream::build(okami_ecs::phased(&ecs, Receive::default(), Nudge::default(), Nothing)).unwrap();
    ws.step();
    assert!(!ecs.world().is_tracked::<Position>());
}

/// Two workstreams taking turns on one world (the scene editor's and
/// Play's): building one keeps the other's tracks.
#[test]
fn a_second_workstream_on_the_world_keeps_the_firsts_tracks() {
    let ecs = Ecs::new();
    let _first = Workstream::build(okami_ecs::phased(&ecs, Receive::default(), See::default(), Nothing)).unwrap();
    assert!(ecs.world().is_tracked::<Position>());
    let _second = Workstream::build(okami_ecs::phased(&ecs, Nothing, Nudge::default(), Nothing)).unwrap();
    assert!(ecs.world().is_tracked::<Position>(), "still the first's");
}

/// Restarting: the next take reports everything; meanwhile nothing is
/// logged.
#[test]
fn restarting_the_changes_reports_every_entity_next() {
    let mut world = World::new();
    let a = world.spawn();
    world.insert(a, Position(1.0));
    let b = world.spawn();
    world.insert(b, Position(2.0));
    take(&mut world);
    world.insert(a, Position(3.0));
    world.restart_changes();
    world.insert(b, Position(4.0));
    assert_eq!(take(&mut world), (vec![a, b], vec![]), "all, as a first take");
    assert_eq!(take(&mut world), (vec![], vec![]));
}

/// Scenes left out (`World::exclude_scenes`: the scene editor's other tabs
/// while one plays): queries don't match their entities and `Changed`s
/// don't list them, though they're still in the world; a new scene isn't
/// left out; letting them in again shows them.
#[test]
fn excluded_scenes_are_left_out_of_queries_and_changes() {
    let ecs = Ecs::new();
    let (played, other, child) = {
        let mut world = ecs.world_mut();
        let [played, other, child] = [(); 3].map(|_| world.spawn());
        world.insert(child, Parent::new(other));
        for e in [played, other, child] {
            world.insert(e, Position(0.0));
        }
        (played, other, child)
    };
    take(&mut ecs.world_mut());
    let matched = || {
        let mut query = okami_ecs::Query::<(Position,)>::default();
        query.refresh_from(&ecs);
        let mut all = query.entities().to_vec();
        all.sort();
        all
    };
    ecs.world_mut().exclude_scenes([other]);
    assert!(ecs.world().is_excluded(child) && !ecs.world().is_excluded(played));
    assert_eq!(matched(), [played], "the other scene, its child too, not matched");
    {
        let mut world = ecs.world_mut();
        for e in [played, other, child] {
            world.insert(e, Position(1.0));
        }
    }
    assert_eq!(take(&mut ecs.world_mut()).0, [played], "nor listed as changed");
    assert!(ecs.world().get::<Position>(child).is_some(), "still in the world");
    let new = ecs.world_mut().spawn();
    ecs.world_mut().insert(new, Position(0.0));
    // Ids are the whole process's: `new` may have a lower one (a despawned
    // entity's of another test).
    let mut both = [played, new];
    both.sort();
    assert_eq!(matched(), both, "a new scene isn't left out");
    ecs.world_mut().exclude_scenes([]);
    assert_eq!(matched().len(), 4, "let in again");
}
