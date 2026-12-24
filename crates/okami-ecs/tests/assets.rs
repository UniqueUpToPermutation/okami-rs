//! The asset section: components by `AssetKey`, change tracking, deltas
//! without an entity map, and the `Assets`/`AssetStore` pins in a
//! workstream (a Begin block feeding database load, as the renderer's GpuUploader
//! will).

use okami_asset::AssetKey;
use okami_block::{Block, In, Io, Nothing, Out, Phased, Ports, Workstream};
use okami_ecs::{AssetStore, Assets, Component, Ecs, DatabaseDelta, EcsParallel, Store, World};

/// Stands in for a GPU backend.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Backend(f32);
impl Component for Backend {}

/// An entity component, to show the two sections don't mix.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Label(u32);
impl Component for Label {}

type Gpu = (Backend, Label);

const A: AssetKey = AssetKey::new(0, 0);
const B: AssetKey = AssetKey::new(1, 0);
/// A's path loaded again after its release.
const A2: AssetKey = AssetKey::new(0, 1);

#[test]
fn the_asset_section_is_keyed_by_path_apart_from_entities() {
    let mut world = World::new();
    world.set_asset(A, Backend(1.0));
    world.set_asset(B, Backend(2.0));
    assert_eq!(world.asset::<Backend>(A), Some(&Backend(1.0)));
    assert_eq!(world.asset::<Backend>(A2), None, "another generation is another asset");
    assert_eq!(world.asset::<Label>(A), None);
    assert_eq!(world.len(), 0, "no entities were made");

    world.set_asset(A, Backend(3.0));
    assert_eq!(world.asset_storage::<Backend>().unwrap().len(), 2, "replaced, not added");
    world.asset_mut::<Backend>(B).unwrap().0 = 4.0;
    assert_eq!(world.remove_asset::<Backend>(A), Some(Backend(3.0)));
    assert_eq!(world.remove_asset::<Backend>(A), None);
    let left: Vec<_> = world.asset_storage::<Backend>().unwrap().iter().map(|(k, v)| (k, *v)).collect();
    assert_eq!(left, [(B, Backend(4.0))]);

    // Despawning entities never touches assets.
    let e = world.spawn();
    world.insert(e, Label(7));
    world.despawn(e);
    assert_eq!(world.asset::<Backend>(B), Some(&Backend(4.0)));
}

#[test]
fn deltas_carry_asset_changes_with_no_map() {
    let mut sender = World::new();
    sender.set_asset(A, Backend(1.0));
    let e = sender.spawn();
    sender.insert(e, Label(1));

    let mut delta = DatabaseDelta::<Gpu>::new();
    sender.collect(&mut delta);
    let first: Vec<_> = delta.changes::<Backend>().unwrap().iter_assets().map(|(k, v)| (k, v.copied())).collect();
    assert_eq!(first, [(A, Some(Backend(1.0)))], "the first delta holds every asset");

    let mut receiver = World::new();
    receiver.apply_delta(&mut delta);
    assert_eq!(receiver.asset::<Backend>(A), Some(&Backend(1.0)), "the same key, no mapping");
    assert_eq!(receiver.len(), 1, "the entity was mirrored as usual");

    // Only what changed: B set twice (once in the delta), A removed, an untouched asset not at all.
    sender.set_asset(B, Backend(2.0));
    sender.set_asset(B, Backend(2.5));
    sender.remove_asset::<Backend>(A);
    sender.collect(&mut delta);
    let changes: Vec<_> = delta.changes::<Backend>().unwrap().iter_assets().map(|(k, v)| (k, v.copied())).collect();
    assert_eq!(changes, [(B, Some(Backend(2.5))), (A, None)]);
    receiver.apply_delta(&mut delta);
    assert!(delta.is_empty(), "applying empties it");
    assert_eq!(receiver.asset::<Backend>(A), None);
    assert_eq!(receiver.asset::<Backend>(B), Some(&Backend(2.5)));

    sender.collect(&mut delta);
    assert!(delta.is_empty(), "nothing changed since");
}

#[test]
fn asset_changes_by_hand_apply_in_order() {
    let mut earlier = DatabaseDelta::<Gpu>::new();
    assert!(earlier.set_asset(A, Backend(1.0)));
    let mut later = DatabaseDelta::<Gpu>::new();
    later.remove_asset::<Backend>(A);
    later.set_asset(B, Backend(2.0));
    earlier.append(&mut later);
    assert!(later.is_empty());

    let mut world = World::new();
    world.apply_delta(&mut earlier);
    assert_eq!(world.asset::<Backend>(A), None, "the later change wins");
    assert_eq!(world.asset::<Backend>(B), Some(&Backend(2.0)));

    let mut other = DatabaseDelta::<(Label,)>::new();
    assert!(!other.set_asset(A, Backend(1.0)), "not in the set");
}

// ---- in a workstream ----------------------------------------------------------------

/// Begin: turns the asset changes it's given into a delta for database load
/// (as the renderer's GpuUploader turns `Loaded`/`Release` mail into one).
#[derive(Ports, Default)]
struct Bridge {
    #[input(take)]
    todo: In<Vec<(AssetKey, Option<f32>)>>,
    #[output]
    gpu: Out<DatabaseDelta<Gpu>>,
}

#[okami_block::block]
impl Block for Bridge {
    fn process(&mut self, io: &Io) {
        let todo = io.take(self.todo);
        let mut gpu = io.write(self.gpu);
        for (key, value) in todo {
            match value {
                Some(v) => gpu.set_asset(key, Backend(v)),
                None => gpu.remove_asset::<Backend>(key),
            };
        }
    }
}

/// Parallel: reads the backends (fed by database load, after it applied Begin's
/// delta), and stages a change to one of them.
#[derive(Ports, Default)]
struct Draw {
    #[input]
    backends: In<Assets<Backend>>,
    #[output]
    seen: Out<Vec<(AssetKey, f32)>>,
    #[output]
    doubled: Out<AssetStore<Backend>>,
    /// An entity store too: both sections in one step.
    #[output]
    labels: Out<Store<Label>>,
}

#[okami_block::block]
impl Block for Draw {
    fn process(&mut self, io: &Io) {
        let backends = io.read(self.backends);
        let view = backends.view();
        let mut seen: Vec<_> = view.iter().map(|(k, b)| (k, b.0)).collect();
        seen.sort_by_key(|&(k, _)| k);
        if let Some(b) = view.get(B) {
            io.write(self.doubled).set(B, Backend(b.0 * 2.0));
        }
        *io.write(self.seen) = seen;
    }
}

type Root = Phased<Bridge, EcsParallel<Draw>, Nothing>;

#[test]
fn a_begin_delta_is_applied_before_the_step_reads_the_assets() {
    let ecs = Ecs::new();
    let mut ws = Workstream::build(okami_ecs::phased(&ecs, Bridge::default(), Draw::default(), Nothing)).unwrap();
    let begin = ws.root::<Root>().unwrap().begin;
    let todo = ws.get(begin).unwrap().todo;
    let seen = ws.parallel::<Draw>().unwrap().seen;

    ws.set(todo, vec![(A, Some(1.0)), (B, Some(3.0))]).unwrap();
    ws.step();
    assert_eq!(*ws.read(seen).unwrap(), [(A, 1.0), (B, 3.0)], "uploaded this step, read this step");
    assert_eq!(ecs.world().asset::<Backend>(B), Some(&Backend(6.0)), "the AssetStore applied at the end");

    ws.set(todo, vec![(A, None)]).unwrap();
    ws.step();
    assert_eq!(*ws.read(seen).unwrap(), [(B, 6.0)], "released");
    assert_eq!(ecs.world().asset::<Backend>(A), None);

    let root = ws.root::<Root>().unwrap();
    let parallel = ws.get(root.parallel).unwrap();
    assert_eq!(ws.get(parallel.load).unwrap().queries(), 1, "the Assets pin is fed like a query");
    assert_eq!(ws.get(parallel.load).unwrap().deltas(), 1);
    assert_eq!(ws.get(parallel.store).unwrap().stores(), 2, "AssetStore and Store");
}

#[test]
fn an_asset_pin_without_an_ecs_is_empty() {
    let assets = Assets::<Backend>::default();
    assert!(assets.view().is_empty());
    assert_eq!(assets.view().get(A), None);
}

#[test]
fn assets_refresh_by_hand_outside_a_workstream() {
    let ecs = Ecs::new();
    ecs.world_mut().set_asset(A, Backend(1.0));
    let mut assets = Assets::<Backend>::default();
    assets.refresh_from(&ecs);
    assert_eq!(assets.view().get(A), Some(&Backend(1.0)));
    ecs.world_mut().set_asset(B, Backend(2.0));
    assert_eq!(assets.view().len(), 2, "a view reads the world as it is");
}
