//! A sim gone back in time (docs/design/multiplayer.md §2): its world as it
//! was at a step, then the same steps again. Whatever the sim's blocks kept
//! outside the world would make them differ.

use std::sync::{Arc, Mutex};

use glam::{IVec2, UVec2, Vec2};
use okami_block::{Block, In, Io, Out, Ports, Workstream};
use okami_ecs::{Component, Ecs, Entity, Parent, Query, Server, Store};
use okami_sim::voxel::{BrushMade, MadeEntity, PixelGrid, Pixels, SetPixels, VoxelTypes};
use okami_sim::{GameBlock, Messages, SIM_STEP, SceneTime, SimParallel, SimSettings, SimStep};
use okami_visual::RenderSceneGlobals;

/// On what the `lamp` brush makes: how long it has been lit.
#[derive(Clone, Debug, PartialEq)]
struct Lit(f32);
impl Component for Lit {}

/// Burns every lamp, and at steps 3 and 5 changes the grid.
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
    edits: Out<Messages<SetPixels>>,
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
            let cells = match step.index {
                3 => vec![(IVec2::new(0, 0), 0)],
                5 => vec![(IVec2::new(7, 7), 1)],
                _ => continue,
            };
            io.write(self.edits).send(SetPixels { grid, cells });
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
        world.insert(tiles, grid);
        world.insert(tiles, Parent::new(root));
        world.insert(tiles, Server::default());
        root
    };
    let mut types = VoxelTypes::default();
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
    assert_eq!(after[3].0.len(), 1, "erased in the step that said so");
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
