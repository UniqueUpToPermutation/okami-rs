//! The scene's step: `fixed_dt`, the default scene, game blocks (docs/design/scenes.md §5).

use std::sync::{Arc, Mutex};

use okami_block::{Block, Delivery, Engine, In, Io, Out, Outbox, Ports, Workstream};
use okami_ecs::{DynamicDelta, Ecs, Entity, Name, Query, Prefab, PrefabBackend, Store, WorldTransform};
use okami_sim::{CHANGE_SCENE, ChangeScene, GameBlock, SIM_STEP, SimParallel, SimRoot, SimSettings, SimStep};
use okami_visual::{
    DebugDraw, RenderSceneGlobals, Transform,
    okami_asset::{ContentPort, LoadRequest, Registry, Resource},
    glam::{Vec3, Vec4},
};

/// Steps go at once (the deltas never come back, so allow plenty), each
/// half a second.
fn settings() -> SimSettings {
    SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() }
}

fn by_hand(ecs: &Ecs, parallel: SimParallel) -> Workstream {
    okami_sim::workstream_with_parallel(&settings(), ecs, parallel).unwrap()
}

/// The time on the scene's root (none until it has globals).
fn scene_time(ecs: &Ecs) -> Option<f64> {
    ecs.world().storage::<RenderSceneGlobals>()?.iter().next().map(|(_, g)| g.time)
}

/// A scene's root made by hand: an entity with globals.
fn root(ecs: &Ecs) {
    let mut world = ecs.world_mut();
    let root = world.spawn();
    world.insert(root, RenderSceneGlobals::default());
}

#[test]
fn with_fixed_dt_every_step_after_the_first_is_that_long() {
    let ecs = Ecs::new();
    root(&ecs);
    let mut ws = by_hand(&ecs, SimParallel::default());
    let mut times = Vec::new();
    for _ in 0..4 {
        ws.step();
        times.push(scene_time(&ecs).unwrap());
    }
    assert_eq!(times, [0.0, 0.5, 1.0, 1.5]);
}

#[test]
fn the_default_scene_is_made_once_loaded_and_its_time_starts_then() {
    let registry = Registry::new();
    let mut data = DynamicDelta::new();
    let ring = data.spawn();
    data.set(ring, Name::new("ring"));
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:main", Prefab::default(), data.clone());
    let ecs = Ecs::new();
    let mut ws = by_hand(&ecs, SimParallel::default().with_scene(Some(scene.clone())));
    let rings = |ecs: &Ecs| ecs.world().storage::<Name>().map_or(0, |s| s.len());

    for _ in 0..3 {
        ws.step();
        assert_eq!((rings(&ecs), scene_time(&ecs)), (0, None), "not loaded yet: nothing, and no scene");
    }
    // What the scene uploader does when content's mail comes.
    ecs.world_mut().set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
    let mut times = Vec::new();
    for _ in 0..3 {
        ws.step();
        assert_eq!(rings(&ecs), 1, "made once");
        times.push(scene_time(&ecs));
    }
    assert_eq!(
        times,
        [None, Some(0.5), Some(1.0)],
        "the scene's time counts from the step it was made (0), its root's globals given the step after"
    );
}

/// Asks for each scene it's given, once.
#[derive(Ports)]
struct Asks {
    scenes: Arc<Mutex<Vec<&'static str>>>,
    #[outbox(requests = CHANGE_SCENE)]
    change: Outbox<ChangeScene>,
}

#[okami_block::block]
impl Block for Asks {
    fn process(&mut self, io: &Io) {
        for scene in self.scenes.lock().unwrap().drain(..) {
            io.send(self.change, ChangeScene::to(scene));
        }
    }
}

#[test]
fn the_game_changes_scenes_once_the_next_has_loaded() {
    let named = |name: &str| {
        let mut data = DynamicDelta::new();
        for name in [name, "other"] {
            let entity = data.spawn();
            data.set(entity, Name::new(name));
        }
        data
    };
    let first = Registry::new().insert(&ContentPort::made_in_code(|_| {}), "gen:first", Prefab::default(), named("first"));
    let asked: Arc<Mutex<Vec<Resource<Prefab>>>> = Arc::default();
    let content = asked.clone();
    let port = ContentPort::from_fn(move |request: LoadRequest<Prefab>| content.lock().unwrap().extend(request.resource().upgrade()));
    let wanted: Arc<Mutex<Vec<&'static str>>> = Arc::default();
    let asks = Asks { scenes: wanted.clone(), change: Outbox::default() };
    let parallel = SimParallel::default()
        .with_scene(Some(first.clone()))
        .with_scenes(Some(port))
        .with_game([GameBlock::new("asks", asks)]);
    let ecs = Ecs::new();
    let mut ws = by_hand(&ecs, parallel);
    ecs.world_mut().set_asset(first.key(), PrefabBackend::Loaded(Arc::new(named("first"))));
    let names = |ecs: &Ecs| {
        let world = ecs.world();
        let mut names: Vec<String> = world.storage::<Name>().into_iter().flat_map(|s| s.iter()).map(|(_, n)| n.0.clone()).collect();
        names.sort();
        names
    };
    let mut steps = |n: usize| (0..n).for_each(|_| { ws.step(); });
    steps(3);
    assert_eq!(names(&ecs), ["first", "other"]);
    // An entity the game made, in no scene: gone too.
    root(&ecs);

    // One that doesn't load: nothing changes.
    wanted.lock().unwrap().push("scenes/broken.scene.toml");
    steps(3);
    asked.lock().unwrap().pop().expect("asked content for it").fail("broken");
    steps(3);
    assert_eq!(names(&ecs), ["first", "other"]);

    wanted.lock().unwrap().push("scenes/next.scene.toml");
    steps(3);
    let next = asked.lock().unwrap().pop().expect("asked content for it");
    assert_eq!(next.path(), "scenes/next.scene.toml");
    assert_eq!(names(&ecs), ["first", "other"], "goes on until the next is here");
    let before = scene_time(&ecs).unwrap();
    assert!(before > 1.0);
    next.fulfil(Prefab::default());
    ecs.world_mut().set_asset(next.key(), PrefabBackend::Loaded(Arc::new(named("next"))));
    steps(1);
    assert_eq!(names(&ecs), ["next", "other"], "swapped in one step");
    steps(1);
    assert_eq!(scene_time(&ecs), Some(0.5), "its time starts again");
    assert_eq!(ecs.world().storage::<RenderSceneGlobals>().unwrap().len(), 1, "nothing of what was left");
}

/// Moves every entity with a transform to x = the scene's time.
#[derive(Ports, Default)]
struct Mover {
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[input]
    movers: In<Query<(Transform,)>>,
    #[output]
    moved: Out<Store<Transform>>,
}

#[okami_block::block]
impl Block for Mover {
    fn process(&mut self, io: &Io) {
        let time = io.read(self.step).time as f32;
        let movers = io.read(self.movers);
        let mut moved = io.write(self.moved);
        for (entity, (transform,)) in movers.view().iter() {
            let mut transform = *transform;
            transform.translation.x = time;
            moved.set(entity, transform);
        }
    }
}

#[test]
fn game_blocks_run_in_the_sim_and_its_world_transforms_follow() {
    let ecs = Ecs::new();
    let entity = {
        let mut world = ecs.world_mut();
        let entity = world.spawn();
        world.insert(entity, Transform::default());
        entity
    };
    let mut ws = by_hand(&ecs, SimParallel::default().with_game([GameBlock::new("mover", Mover::default())]));
    let x = |ecs: &Ecs| {
        let world = ecs.world();
        (
            world.get::<Transform>(entity).unwrap().translation.x,
            world.get::<WorldTransform>(entity).map(|w| w.0.w_axis.x),
        )
    };
    ws.step();
    assert_eq!(x(&ecs), (0.0, Some(0.0)));
    ws.step();
    assert_eq!(x(&ecs), (0.5, Some(0.5)), "world transforms are the step's, not a step behind");
    ws.step();
    assert_eq!(x(&ecs), (1.0, Some(1.0)));
}

#[test]
fn settings_are_checked() {
    let check = |s: SimSettings| s.check();
    assert!(check(SimSettings { fixed_dt: Some(0.0), ..SimSettings::default() }).unwrap_err().contains("fixed_dt"));
    let ticks = |rate: f64| SimSettings { server_tick_rate: rate, ..SimSettings::default() };
    assert!(check(ticks(5.0)).is_ok());
    assert!([0.0, f64::NAN, 5000.0].iter().all(|&rate| check(ticks(rate)).unwrap_err().contains("server_tick_rate")));
    let players = |max_players: u32| SimSettings { max_players, ..SimSettings::default() };
    assert_eq!(SimSettings::default().max_players, 4);
    assert!(check(players(1)).is_ok() && check(players(32)).is_ok());
    assert!([0, 33].iter().all(|&n| check(players(n)).unwrap_err().contains("max_players")));
    assert!(check(SimSettings { scene: Some("../x.scene.toml".into()), ..SimSettings::default() }).is_err());
    let parsed: SimSettings = toml::from_str("fixed_dt = 0.25\nscene = \"scenes/main.scene.toml\"").unwrap();
    assert_eq!((parsed.fixed_dt, parsed.scene.as_deref()), (Some(0.25), Some("scenes/main.scene.toml")));
    assert!(check(parsed).is_ok());
}

/// Draws a point at x = its number, a line on top too when asked, in the
/// scene whose root is entity 1.
#[derive(Ports, Default)]
struct Draws {
    number: f32,
    on_top: bool,
    #[output]
    draw: Out<DebugDraw>,
}

#[okami_block::block]
impl Block for Draws {
    fn process(&mut self, io: &Io) {
        let mut draw = io.write(self.draw);
        let draw = draw.scene(Entity::from_bits(1));
        draw.point(Vec3::X * self.number, 4.0, Vec4::ONE);
        if self.on_top {
            draw.on_top.line(Vec3::ZERO, Vec3::Y, Vec4::ONE);
        }
    }
}

#[test]
fn every_blocks_debug_drawing_is_collected_and_mailed_each_step() {
    let ecs = Ecs::new();
    let game = [
        GameBlock::new("one", Draws { number: 1.0, ..Default::default() }),
        GameBlock::new("two", Draws { number: 2.0, on_top: true, ..Default::default() }),
    ];
    let mut engine = Engine::new();
    let id = engine.add("sim", by_hand(&ecs, SimParallel::default().with_game(game)));
    // The aggregator's outbox (it requests DEBUG_DRAW: the renderer provides it).
    let root = engine.root::<SimRoot>(id).unwrap();
    let main = engine.get(engine.get(root.parallel).unwrap().main).unwrap();
    let collect = engine.get(main.debug_draw).unwrap().mail;
    let drawings = engine.listen(collect, Delivery::Queue(16)).unwrap();
    for _ in 0..3 {
        engine.step_all();
    }
    let got: Vec<DebugDraw> = std::iter::from_fn(|| drawings.try_recv()).collect();
    assert_eq!(got.len(), 3, "one drawing a step");
    for draw in &got {
        let scenes: Vec<_> = draw.scenes().collect();
        assert_eq!(scenes.len(), 1, "both in the one scene");
        let (scene, draw) = scenes[0];
        assert_eq!(scene, Entity::from_bits(1));
        let mut xs: Vec<f32> = draw.point_positions().map(|p| p.x).collect();
        xs.sort_by(f32::total_cmp);
        assert_eq!(xs, [1.0, 2.0], "both blocks' points, not the steps before's too");
        assert_eq!(draw.on_top.counts(), (0, 1, 0));
    }
}
