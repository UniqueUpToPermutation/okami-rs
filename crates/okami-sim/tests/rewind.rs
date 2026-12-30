//! A sim gone back in time (docs/design/multiplayer.md §2): its world as it
//! was at a step, then the same steps again. Whatever the sim's blocks kept
//! outside the world would make them differ.

use std::sync::{Arc, Mutex};

use glam::{IVec2, UVec2, Vec2};
use okami_block::{Block, In, Io, Out, Ports, Workstream};
use okami_ecs::{Component, Ecs, Entity, Parent, Query, Role, Server, Store};
use okami_sim::brush::{BrushMade, BrushOverride, MadeEntity, PixelGrid, Pixels, BrushTypes};
use okami_sim::{GameBlock, Messages, SIM_STEP, SceneTime, SignalMail, SimParallel, SimSettings, SimStep};
use okami_visual::RenderSceneGlobals;

/// On what the `lamp` brush makes: how long it has been lit.
#[derive(Clone, Debug, PartialEq)]
struct Lit(f32);
impl Component for Lit {}

/// Burns every lamp, and at steps 2 and 4 paints the grid, whose brushes hear of it in the next.
#[derive(Ports, Default)]
struct Rules {
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[input]
    grids: In<Query<(PixelGrid,)>>,
    #[input]
    lamps: In<Query<(Lit,)>>,
    #[output]
    burn: Out<Store<Lit>>,
    #[output]
    edits: Out<Messages<SignalMail>>,
    steps: Arc<Mutex<Vec<SimStep>>>,
}

#[okami_block::block]
impl Block for Rules {
    fn process(&mut self, io: &Io) {
        let step = *io.read(self.step);
        self.steps.lock().unwrap().push(step);
        for (lamp, (lit,)) in io.read(self.lamps).view().iter() {
            io.write(self.burn).set(lamp, Lit(lit.0 + step.dt));
        }
        for (grid, _) in io.read(self.grids).view().iter() {
            let (cell, id) = match step.index {
                2 => (IVec2::new(0, 0), 0),
                4 => (IVec2::new(7, 7), 1),
                _ => continue,
            };
            io.write(self.edits).send(SignalMail::paint(grid, cell.extend(0), id, grid));
        }
    }
}

struct Sim {
    ecs: Ecs,
    ws: Workstream,
    root: Entity,
    steps: Arc<Mutex<Vec<SimStep>>>,
}

fn sim() -> Sim {
    let ecs = Ecs::new();
    let root = {
        let mut world = ecs.world_mut();
        let root = world.spawn();
        world.insert(root, RenderSceneGlobals::default());
        let mut grid = PixelGrid::new(Vec2::ONE, UVec2::splat(4)).with_kind(1, "lamp");
        grid.paint(IVec2::new(0, 0), 1).paint(IVec2::new(2, 0), 1);
        // The scene's root is local, as in a file: its clock goes back all the same.
        let tiles = world.spawn();
        grid.insert(&mut world, tiles);
        world.insert(tiles, Parent::new(root));
        world.insert(tiles, Server::default());
        root
    };
    let mut types = BrushTypes::default();
    types.brush_fn_of::<Pixels>("lamp", 0, |_| vec![MadeEntity::new("lamp").with(Lit(0.0))]);
    let steps: Arc<Mutex<Vec<SimStep>>> = Arc::default();
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let rules = GameBlock::new("rules", Rules { steps: steps.clone(), ..Rules::default() });
    let parallel = SimParallel::default().with_voxels(types).with_game([rules]);
    let ws = okami_sim::workstream_with_parallel(&settings, &ecs, parallel).unwrap();
    Sim { ecs, ws, root, steps }
}

/// The lamps there are, each its cell and how long it has been lit; and the
/// scene's time.
fn seen(sim: &Sim) -> (Vec<(String, Lit)>, SceneTime) {
    let world = sim.ecs.world();
    let mut lamps: Vec<_> = world
        .entities()
        .filter_map(|e| Some((format!("{:?}", world.get::<BrushMade>(e)?.key), world.get::<Lit>(e)?.clone())))
        .collect();
    lamps.sort_by(|a, b| a.0.cmp(&b.0));
    (lamps, *world.get::<SceneTime>(sim.root).unwrap())
}

#[test]
fn the_same_steps_again_come_to_the_same() {
    let mut sim = sim();
    // Snapshots before, between and after the grid's changes.
    let mut snapshots = Vec::new();
    let mut after = Vec::new();
    for _ in 0..8 {
        sim.ws.step();
        snapshots.push(sim.ecs.world().snapshot());
        after.push(seen(&sim));
    }
    assert_eq!(after[2].0.len(), 2);
    assert_eq!(after[3].0.len(), 1, "erased in the step after the one that said so");
    assert_eq!(after[5].0.len(), 2);
    let first = std::mem::take(&mut *sim.steps.lock().unwrap());

    for from in [6, 4, 2, 1, 3, 0, 0] {
        sim.ecs.world_mut().load_snapshot(&snapshots[from]);
        assert_eq!(seen(&sim), after[from], "gone back to {from}");
        for (step, after) in after.iter().enumerate().skip(from + 1) {
            sim.ws.step();
            assert_eq!(seen(&sim), *after, "step {step}, from {from}");
        }
        assert_eq!(std::mem::take(&mut *sim.steps.lock().unwrap()), first[from + 1..], "each step's number, dt and time");
    }
}

#[test]
fn a_brushs_things_come_back_as_themselves() {
    let mut sim = sim();
    (0..3).for_each(|_| sim.ws.step());
    let lamps = |sim: &Sim| sim.ecs.world().storage::<Lit>().unwrap().entities().to_vec();
    let (before, snapshot) = (lamps(&sim), sim.ecs.world().snapshot());
    sim.ws.step();
    assert_ne!(lamps(&sim), before, "one was erased");
    sim.ecs.world_mut().load_snapshot(&snapshot);
    assert_eq!(lamps(&sim), before);
    // The step erases it again; the other was never made again.
    sim.ws.step();
    assert_eq!(lamps(&sim).len(), 1);
    assert!(before.contains(&lamps(&sim)[0]));
}

/// Another grid with two lamps in the scene, not shared: scenery.
fn add_scenery(sim: &Sim) -> Entity {
    let mut world = sim.ecs.world_mut();
    let mut grid = PixelGrid::new(Vec2::ONE, UVec2::splat(4)).with_kind(1, "lamp");
    grid.paint(IVec2::new(0, 0), 1).paint(IVec2::new(3, 0), 1);
    let scenery = world.spawn();
    grid.insert(&mut world, scenery);
    world.insert(scenery, Parent::new(sim.root));
    scenery
}

/// The lamps made of `grid`, and how long each has been lit.
fn lamps_of(sim: &Sim, grid: Entity) -> Vec<(Entity, f32)> {
    let world = sim.ecs.world();
    let mut lamps: Vec<_> = world
        .entities()
        .filter(|&e| world.get::<BrushMade>(e).is_some_and(|made| made.grid == grid))
        .map(|e| (e, world.get::<Lit>(e).unwrap().0))
        .collect();
    lamps.sort_by_key(|&(e, _)| e);
    lamps
}

/// A client hears of a new scene in a step stepped again. What its brushes make is made there, once;
/// how it goes on from there is local, so once a tick.
#[test]
fn scenery_is_made_in_a_step_stepped_again() {
    let mut sim = sim();
    (0..6).for_each(|_| sim.ws.step());
    let snapshot = sim.ecs.world().snapshot();
    (0..2).for_each(|_| sim.ws.step());
    let scenery = add_scenery(&sim);
    sim.ecs.world_mut().load_snapshot(&snapshot);

    sim.ws.step();
    assert!(sim.ecs.world().is_again());
    let made = lamps_of(&sim, scenery);
    assert_eq!(made.iter().map(|&(_, lit)| lit).collect::<Vec<_>>(), [0.0, 0.0], "made at once");
    sim.ws.step();
    assert!(sim.ecs.world().is_again());
    assert_eq!(lamps_of(&sim, scenery), made, "not made again, nor burning yet");
    sim.ws.step();
    assert!(!sim.ecs.world().is_again());
    let burning = lamps_of(&sim, scenery);
    assert!(burning.iter().zip(&made).all(|(now, was)| now.0 == was.0 && (now.1 - 0.1).abs() < 1e-6), "{burning:?}");
}

/// Played with others, one that isn't shared would be another in each program: it stays as it is.
#[test]
fn scenery_cant_change_while_playing_with_others() {
    for (role, left) in [(Role::Alone, 1), (Role::Host { player: 1 }, 2)] {
        let mut sim = sim();
        sim.ecs.world_mut().set_role(role);
        let scenery = add_scenery(&sim);
        // (A cell's painted over in step 2.)
        (0..5).for_each(|_| sim.ws.step());
        assert_eq!(lamps_of(&sim, scenery).len(), left, "{role:?}");
        assert_eq!(seen(&sim).0.len(), 1 + left, "the shared one's is erased");
    }
}

/// A tile edited in the scene is the file's own entity, which the brush only fills in: that's kept in a step
/// stepped again as well, and only what the brush does.
#[test]
fn an_edited_tile_is_filled_in_in_a_step_stepped_again() {
    let mut sim = sim();
    (0..6).for_each(|_| sim.ws.step());
    let snapshot = sim.ecs.world().snapshot();
    (0..2).for_each(|_| sim.ws.step());
    let scenery = add_scenery(&sim);
    let edited = {
        let mut world = sim.ecs.world_mut();
        let edited = world.spawn();
        world.insert(edited, Parent::new(scenery));
        world.insert(edited, toml::from_str::<BrushOverride>("cell = [3, 0]\nname = \"lamp\"").unwrap());
        edited
    };
    sim.ecs.world_mut().load_snapshot(&snapshot);
    let lit = |sim: &Sim| lamps_of(sim, scenery).into_iter().find(|&(e, _)| e == edited).map(|(_, lit)| lit);
    for (again, burnt) in [(true, 0.0), (true, 0.0), (false, 0.1)] {
        sim.ws.step();
        assert_eq!(sim.ecs.world().is_again(), again);
        assert_eq!(lamps_of(&sim, scenery).len(), 2);
        assert_eq!(lit(&sim), Some(burnt), "filled in at once; burning once a tick");
    }
}
