//! Voxel brushes in a real sim (docs/design/brushes.md §8 step 1): a grid
//! makes its brushes when it's there; erased and repainted cells' brushes
//! hear it before what they made goes; neighbours within reach hear
//! changes and keep or make themselves again; chunks build after
//! `rebuild_after` edits; painted while it runs (`SignalMail::paint`).

use std::sync::{Arc, Mutex};

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Component, Ecs, Entity, Parent, Query};
use okami_sim::SignalMail;
use okami_sim::brush::{
    BrushMade, BrushOutputs, BrushOverride, BrushTypes, ChunkPolicy, ChunkSettings, MadeEntity, MadeKey, Output,
    VOXEL_EVENTS, VoxelChange, VoxelEvents, BrushSets, PaintedVoxels, VoxelGrid, Voxels,
};
use okami_sim::{SimParallel, SimSettings};
use okami_visual::{
    Transform,
    glam::{IVec3, UVec3, Vec3},
};

/// What a test brush made: its cell, and how many times it was made.
#[derive(Debug, Clone, PartialEq)]
struct Made(IVec3, u32);
impl Component for Made {}

/// What the chunk generator made: how many cells its chunk has painted.
#[derive(Debug, Clone, PartialEq)]
struct Count(usize);
impl Component for Count {}

/// The chunk generator's component.
#[derive(Debug, Clone)]
struct Walls {
    policy: ChunkPolicy,
}
impl Component for Walls {}
impl ChunkSettings for Walls {
    fn policy(&self) -> ChunkPolicy {
        self.policy
    }
}

type Log = Arc<Mutex<Vec<String>>>;

/// The `crate` type: makes a box (and a lid under it) on `Create`, makes
/// itself again when a neighbour changes, and says on `Remove` whether
/// what it made is still there.
#[derive(Ports)]
struct CrateBrush {
    #[input(requests = VOXEL_EVENTS)]
    events: In<VoxelEvents>,
    #[input]
    made_now: In<Query<(BrushMade,)>>,
    #[output]
    made: Out<BrushOutputs>,
    log: Log,
    times: u32,
}

#[okami_block::block]
impl Block for CrateBrush {
    fn process(&mut self, io: &Io) {
        let events = io.read(self.events);
        let existing = io.read(self.made_now);
        let mut made = io.write(self.made);
        for event in events.of("crate") {
            let mut log = self.log.lock().unwrap();
            match event.change {
                VoxelChange::Create | VoxelChange::ValueChanged | VoxelChange::NeighbourChanged { .. } => {
                    self.times += 1;
                    log.push(format!("{:?} {}", event.change, event.cell));
                    let centre = event.now.centre(event.cell);
                    made.push(event.made(vec![
                        MadeEntity::new("box")
                            .with(Transform::from_translation(centre))
                            .with(Made(event.cell, self.times)),
                        MadeEntity::new("lid").under("box").with(Transform::default()),
                    ]));
                }
                VoxelChange::Remove { by } => {
                    let still = existing
                        .view()
                        .iter()
                        .filter(|(_, (m,))| m.grid == event.grid && m.key == MadeKey::Cell(event.cell))
                        .count();
                    log.push(format!("Remove by {by} {} ({still} still there)", event.cell));
                }
            }
        }
    }
}

/// Sends the edits the test puts in, at its next step.
#[derive(Ports)]
struct Editor {
    #[output]
    edits: okami_block::Out<okami_sim::Messages<SignalMail>>,
    queue: Arc<Mutex<Vec<SignalMail>>>,
}

#[okami_block::block]
impl Block for Editor {
    fn process(&mut self, io: &Io) {
        for edit in self.queue.lock().unwrap().drain(..) {
            io.write(self.edits).send(edit);
        }
    }
}

struct Game {
    ecs: Ecs,
    ws: okami_block::Workstream,
    grid: Entity,
    log: Log,
    queue: Arc<Mutex<Vec<SignalMail>>>,
}

fn game(grid: impl Into<PaintedVoxels>, rebuild_after: u32) -> Game {
    let ecs = Ecs::new();
    let entity = {
        let mut world = ecs.world_mut();
        let e = world.spawn();
        world.insert(e, Transform::default());
        grid.into().insert(&mut world, e);
        world.insert(e, Walls { policy: ChunkPolicy { rebuild_after } });
        e
    };
    let log: Log = Arc::default();
    let queue: Arc<Mutex<Vec<SignalMail>>> = Arc::default();
    let mut types = BrushTypes::default();
    let l = log.clone();
    types.brush("crate", 1, move || CrateBrush {
        events: In::default(),
        made_now: In::default(),
        made: Out::default(),
        log: l.clone(),
        times: 0,
    });
    types.brush_fn("wall", 1, |e| vec![MadeEntity::new("cube").with(Made(e.cell, 1))]);
    // Made again when a neighbour is painted, left alone when one is erased.
    types.brush_output_of::<Voxels>("fence", 1, |e| match e.change {
        VoxelChange::NeighbourChanged { now: 0, .. } => Output::Keep,
        _ => {
            let beside = [IVec3::X, IVec3::NEG_X].into_iter().filter(|&d| e.kind_at(e.cell + d).is_some()).count();
            Output::Replace(vec![MadeEntity::new("rails").with(Made(e.cell, beside as u32))])
        }
    });
    types.chunk_generator::<Walls>(|_, chunk| vec![MadeEntity::new("count").with(Count(chunk.painted().count()))]);
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let editor = okami_sim::GameBlock::new("editor", Editor { edits: okami_block::Out::default(), queue: queue.clone() });
    let parallel = SimParallel::default().with_voxels(types).with_game([editor]);
    let ws = okami_sim::workstream_with_parallel(&settings, &ecs, parallel).unwrap();
    Game { ecs, ws, grid: entity, log, queue }
}

/// A made entity: its key, name, parent and `Made`/`Count`.
type Seen = (MadeKey, String, Entity, Option<Made>, Option<Count>);

/// What's made, by key and name.
fn made(g: &Game) -> Vec<Seen> {
    let world = g.ecs.world();
    let mut out: Vec<_> = world
        .entities()
        .filter_map(|e| {
            let m = world.get::<BrushMade>(e)?;
            let parent = world.get::<Parent>(e).map(|p| p.get())?;
            Some((m.key.clone(), m.name.clone(), parent, world.get::<Made>(e).cloned(), world.get::<Count>(e).cloned()))
        })
        .collect();
    out.sort_by(|a, b| format!("{:?}{}", a.0, a.1).cmp(&format!("{:?}{}", b.0, b.1)));
    out
}

fn of_cell(g: &Game, cell: IVec3, name: &str) -> Option<Made> {
    made(g).into_iter().find(|m| m.0 == MadeKey::Cell(cell) && m.1 == name).and_then(|m| m.3)
}

fn count(g: &Game) -> Vec<usize> {
    made(g).into_iter().filter_map(|m| m.4).map(|c| c.0).collect()
}

fn maze() -> PaintedVoxels {
    let mut grid = VoxelGrid::new(Vec3::ONE, UVec3::splat(8)).with_kind(1, "wall").with_kind(2, "crate");
    grid.paint(IVec3::new(0, 0, 0), 1).paint(IVec3::new(1, 0, 0), 1).paint(IVec3::new(5, 0, 5), 2);
    grid
}

#[test]
fn a_grid_makes_its_brushes_and_chunks_when_its_there() {
    let mut g = game(maze(), 1);
    g.ws.step();
    let all = made(&g);
    // Two walls, a crate's box and lid, one chunk's count.
    assert_eq!(all.len(), 5, "{all:#?}");
    assert_eq!(of_cell(&g, IVec3::new(5, 0, 5), "box"), Some(Made(IVec3::new(5, 0, 5), 1)));
    assert_eq!(count(&g), [3]);
    let world = g.ecs.world();
    let (box_, lid) = (
        all.iter().find(|m| m.1 == "box").unwrap(),
        all.iter().find(|m| m.1 == "lid").unwrap(),
    );
    assert_eq!(box_.2, g.grid, "made entities are the grid's children");
    let box_entity = world.entities().find(|&e| world.get::<BrushMade>(e).is_some_and(|m| m.name == "box")).unwrap();
    assert_eq!(lid.2, box_entity, "a parent of the same description");
    assert_eq!(world.get::<Transform>(box_entity).unwrap().translation, Vec3::new(5.5, 0.5, 5.5));
    drop(world);
    assert_eq!(*g.log.lock().unwrap(), ["Create [5, 0, 5]"]);
    // Nothing changes: nothing is made again.
    g.ws.step();
    g.ws.step();
    assert_eq!(made(&g).len(), 5);
    assert_eq!(g.log.lock().unwrap().len(), 1);
}

#[test]
fn an_erased_brush_hears_it_before_what_it_made_goes() {
    let mut g = game(maze(), 1);
    g.ws.step();
    let mut grid = g.ecs.world().get::<VoxelGrid>(g.grid).unwrap().clone();
    grid.paint(IVec3::new(5, 0, 5), 0);
    g.ecs.world_mut().insert(g.grid, grid);
    g.ws.step();
    assert_eq!(g.log.lock().unwrap().last().unwrap(), "Remove by 0 [5, 0, 5] (2 still there)");
    assert_eq!(of_cell(&g, IVec3::new(5, 0, 5), "box"), None, "gone at the end of the step");
    assert_eq!(made(&g).len(), 3);
    assert_eq!(count(&g), [2], "the chunk built again");
}

#[test]
fn a_repainted_cell_is_the_new_types() {
    let mut g = game(maze(), 1);
    g.ws.step();
    let mut grid = g.ecs.world().get::<VoxelGrid>(g.grid).unwrap().clone();
    grid.paint(IVec3::new(1, 0, 0), 2); // a wall becomes a crate
    g.ecs.world_mut().insert(g.grid, grid);
    g.ws.step();
    assert_eq!(of_cell(&g, IVec3::new(1, 0, 0), "cube"), None, "the wall's cube went");
    assert!(of_cell(&g, IVec3::new(1, 0, 0), "box").is_some(), "the crate's box came");
    // The wall at (0, 0, 0) is within reach: a function brush keeps what it made.
    assert_eq!(of_cell(&g, IVec3::ZERO, "cube"), Some(Made(IVec3::ZERO, 1)));
}

#[test]
fn neighbours_within_reach_hear_changes_and_make_themselves_again() {
    let mut g = game(maze(), 1);
    g.ws.step();
    // Next to the crate (reach 1): it hears it and makes itself again.
    g.queue.lock().unwrap().extend([SignalMail::paint(g.grid, IVec3::new(6, 1, 5), 1, g.grid)]);
    g.ws.step(); // the editor block sends
    g.ws.step(); // its brushes hear of it
    let log = g.log.lock().unwrap().clone();
    assert_eq!(log.last().unwrap(), "NeighbourChanged { at: IVec3(6, 1, 5), was: 0, now: 1 } [5, 0, 5]", "{log:?}");
    assert_eq!(of_cell(&g, IVec3::new(5, 0, 5), "box"), Some(Made(IVec3::new(5, 0, 5), 2)));
    assert!(of_cell(&g, IVec3::new(6, 1, 5), "cube").is_some());
    // Out of reach: not heard.
    g.queue.lock().unwrap().extend([SignalMail::paint(g.grid, IVec3::new(7, 0, 5), 1, g.grid)]);
    g.ws.step();
    g.ws.step();
    assert_eq!(g.log.lock().unwrap().len(), log.len());
    // The edit is written back into the component (a dump keeps it).
    let world = g.ecs.world();
    assert_eq!(PaintedVoxels::of(&world, g.grid).unwrap().kind_at(IVec3::new(7, 0, 5)).map(|k| &**k), Some("wall"));
}

#[test]
fn chunks_build_after_rebuild_after_edits() {
    let mut g = game(maze(), 3);
    g.ws.step();
    assert_eq!(count(&g), [3], "a new grid builds every chunk");
    let edit = |g: &mut Game, cell: IVec3| {
        g.queue.lock().unwrap().extend([SignalMail::paint(g.grid, cell, 1, g.grid)]);
        g.ws.step();
        g.ws.step();
    };
    edit(&mut g, IVec3::new(0, 2, 0));
    edit(&mut g, IVec3::new(0, 3, 0));
    assert_eq!(count(&g), [3], "two edits: not yet");
    edit(&mut g, IVec3::new(0, 4, 0));
    assert_eq!(count(&g), [6], "the third: built");
    // Another chunk (8 cells a side), painted far away: its own count.
    edit(&mut g, IVec3::new(-100, 0, 40));
    edit(&mut g, IVec3::new(-100, 1, 40));
    edit(&mut g, IVec3::new(-100, 2, 40));
    let mut counts = count(&g);
    counts.sort();
    assert_eq!(counts, [3, 6]);
}

#[test]
fn a_grid_gone_takes_what_it_made() {
    let mut g = game(maze(), 1);
    g.ws.step();
    g.ecs.world_mut().remove::<VoxelGrid>(g.grid);
    g.ws.step();
    assert!(made(&g).is_empty(), "{:#?}", made(&g));
}

/// An override entity under the grid for the crate's box, its own `Made`.
fn with_override(g: &mut Game) -> Entity {
    let mut world = g.ecs.world_mut();
    let o = world.spawn();
    world.insert(o, Parent::new(g.grid));
    world.insert(o, BrushOverride { key: MadeKey::Cell(IVec3::new(5, 0, 5)), name: "box".into() });
    world.insert(o, Made(IVec3::new(-1, -1, -1), 42));
    o
}

#[test]
fn an_override_is_the_made_entity_and_its_own_components_win() {
    let mut g = game(maze(), 1);
    let o = with_override(&mut g);
    g.ws.step();
    {
        let world = g.ecs.world();
        assert_eq!(world.get::<Made>(o), Some(&Made(IVec3::new(-1, -1, -1), 42)), "the file's own Made wins");
        assert_eq!(world.get::<Transform>(o).unwrap().translation, Vec3::new(5.5, 0.5, 5.5), "the brush's Transform given");
        let placed = world.get::<okami_ecs::WorldTransform>(o).unwrap().matrix().w_axis.truncate();
        assert_eq!(placed, Vec3::new(5.5, 0.5, 5.5), "its world transform right the same step");
        assert_eq!(world.get::<BrushMade>(o).map(|m| m.name.as_str()), Some("box"));
    }
    let boxes = made(&g).into_iter().filter(|m| m.1 == "box").count();
    assert_eq!(boxes, 1, "no second box");
    let lid = made(&g).into_iter().find(|m| m.1 == "lid").unwrap();
    assert_eq!(lid.2, o, "the lid under the override");

    // Made again (a neighbour changed): the same entity, still its own Made.
    g.queue.lock().unwrap().extend([SignalMail::paint(g.grid, IVec3::new(6, 0, 5), 1, g.grid)]);
    g.ws.step();
    g.ws.step();
    assert!(g.log.lock().unwrap().last().unwrap().starts_with("NeighbourChanged"));
    assert!(g.ecs.world().contains(o), "kept");
    assert_eq!(g.ecs.world().get::<Made>(o), Some(&Made(IVec3::new(-1, -1, -1), 42)));
    assert_eq!(made(&g).into_iter().filter(|m| m.1 == "box" || m.1 == "lid").count(), 2);

    // Erased at run time: it goes with its cell.
    g.queue.lock().unwrap().extend([SignalMail::paint(g.grid, IVec3::new(5, 0, 5), 0, g.grid)]);
    g.ws.step();
    g.ws.step();
    assert!(!g.ecs.world().contains(o));
}

/// One that comes once its cell's brush has made its things is what the
/// brush makes from then on, and gone, the brush makes its own again.
#[test]
fn an_override_that_comes_or_goes_has_its_brush_make_again() {
    let mut g = game(maze(), 1);
    g.ws.step();
    let before = made(&g);
    let others = |g: &Game, o: Entity| {
        let world = g.ecs.world();
        world.entities().filter(|&e| e != o && world.get::<BrushMade>(e).is_some_and(|m| m.key != MadeKey::Cell(IVec3::new(5, 0, 5)))).collect::<Vec<_>>()
    };
    let o = with_override(&mut g);
    let rest = others(&g, o);
    g.ws.step();
    assert!(g.ecs.world().get::<BrushMade>(o).is_some(), "it is the made box");
    assert_eq!((made(&g).len(), others(&g, o)), (before.len(), rest.clone()), "in its place, the others left alone");
    let count = g.log.lock().unwrap().len();
    g.ws.step();
    assert_eq!(g.log.lock().unwrap().len(), count, "told once");

    g.ecs.world_mut().despawn(o);
    g.ws.step();
    assert_eq!((made(&g).len(), others(&g, o)), (before.len(), rest));
    assert!(of_cell(&g, IVec3::new(5, 0, 5), "box").is_some_and(|m| m.0 == IVec3::new(5, 0, 5)), "the brush's own box again");
}

#[test]
fn an_override_reads_and_writes_as_a_file_does() {
    let cell: BrushOverride = toml::from_str("cell = [0, 0, 2]\nname = \"block\"").unwrap();
    assert_eq!(cell, BrushOverride { key: MadeKey::Cell(IVec3::new(0, 0, 2)), name: "block".into() });
    let chunk: BrushOverride = toml::from_str("chunk = [1, 0, 0]\ngenerator = \"Maze\"\nname = \"floor 0\"").unwrap();
    assert_eq!(toml::from_str::<BrushOverride>(&toml::to_string(&chunk).unwrap()).unwrap(), chunk);
    assert!(toml::from_str::<BrushOverride>("chunk = [1, 0, 0]\nname = \"x\"").is_err(), "a chunk needs its generator");
    assert!(toml::from_str::<BrushOverride>("name = \"x\"").is_err());
}

/// Brushes are compared by value and a removal is by the palette the cell
/// was painted with: a number taken out takes what its cells made along.
#[test]
fn a_number_taken_out_of_the_palette_takes_what_it_made() {
    let mut g = game(maze(), 1);
    g.ws.step();
    // (Its brushes alone: the grid is as it was.)
    let mut brushes = g.ecs.world().get::<BrushSets>(g.grid).unwrap().clone();
    Arc::make_mut(&mut brushes.palette).remove(2);
    g.ecs.world_mut().insert(g.grid, brushes);
    g.ws.step();
    assert_eq!(g.log.lock().unwrap().last().unwrap(), "Remove by 2 [5, 0, 5] (2 still there)");
    assert_eq!(of_cell(&g, IVec3::new(5, 0, 5), "box"), None, "nothing is left of the crate");
}

#[test]
fn a_number_given_another_brush_tells_the_one_it_had() {
    let mut g = game(maze(), 1);
    g.ws.step();
    let mut brushes = g.ecs.world().get::<BrushSets>(g.grid).unwrap().clone();
    let palette = Arc::make_mut(&mut brushes.palette);
    palette.set(1, "crate");
    palette.set(2, "wall");
    g.ecs.world_mut().insert(g.grid, brushes);
    g.ws.step();
    let log = g.log.lock().unwrap().clone();
    assert!(log.iter().any(|l| l.starts_with("Remove by 2 [5, 0, 5]")), "the crate hears it goes: {log:?}");
    assert!(!log.iter().any(|l| l.starts_with("Remove by 1")), "it had no crates: {log:?}");
    assert!(of_cell(&g, IVec3::new(5, 0, 5), "cube").is_some(), "a wall now");
    assert!(of_cell(&g, IVec3::ZERO, "box").is_some(), "a crate now");
}

/// The component taken away takes what every brush made; back, they make it
/// again. Which of the game's sets it names changes nothing.
#[test]
fn brushes_come_and_go_with_their_component() {
    let mut g = game(maze(), 1);
    g.ws.step();
    let brushes = g.ecs.world().get::<BrushSets>(g.grid).unwrap().clone();
    let cells = |g: &Game| made(g).into_iter().filter(|m| matches!(m.0, MadeKey::Cell(_))).count();
    let there = cells(&g);
    assert!(there > 0);
    g.ecs.world_mut().insert(g.grid, brushes.clone().with_set("maze"));
    let told = g.log.lock().unwrap().len();
    g.ws.step();
    assert_eq!((cells(&g), g.log.lock().unwrap().len()), (there, told), "only what the editor offers");
    g.ecs.world_mut().remove::<BrushSets>(g.grid);
    g.ws.step();
    assert_eq!(cells(&g), 0, "numbers that mean nothing");
    g.ecs.world_mut().insert(g.grid, brushes);
    g.ws.step();
    assert_eq!(cells(&g), there);
}

/// A function brush answers its neighbours' changes: another, or as it was.
#[test]
fn a_function_brush_makes_itself_again_or_keeps_what_it_made() {
    let mut g = game(VoxelGrid::new(Vec3::ONE, UVec3::splat(8)).with_kind(1, "wall").with_kind(3, "fence"), 1);
    let at = IVec3::new(2, 0, 0);
    let paint = |g: &mut Game, cell: IVec3, id: u32| {
        let mut grid = g.ecs.world().get::<VoxelGrid>(g.grid).unwrap().clone();
        grid.paint(cell, id);
        g.ecs.world_mut().insert(g.grid, grid);
        g.ws.step();
        g.ecs.world().entities().find(|&e| g.ecs.world().get::<BrushMade>(e).is_some_and(|m| m.name == "rails"))
    };
    let first = paint(&mut g, at, 3);
    assert_eq!(of_cell(&g, at, "rails"), Some(Made(at, 0)));
    let second = paint(&mut g, at + IVec3::X, 1);
    assert_eq!(of_cell(&g, at, "rails"), Some(Made(at, 1)), "made again");
    assert_ne!(first, second, "in place of the first");
    let third = paint(&mut g, at + IVec3::X, 0);
    assert_eq!(of_cell(&g, at, "rails"), Some(Made(at, 1)), "kept");
    assert_eq!(second, third, "the same entity");
}

/// A value in a channel is its cell's as its number is: changed, the cell's
/// brush runs again, and those near it hear.
#[test]
fn a_value_changed_runs_its_cells_brush_and_those_near() {
    let mut g = game(maze(), 1);
    g.ws.step();
    let (crate_, wall) = (IVec3::new(5, 0, 5), IVec3::ZERO);
    let set = |g: &mut Game, cell: IVec3, value: f32| {
        let mut grid = g.ecs.world().get::<VoxelGrid>(g.grid).unwrap().clone();
        assert!(grid.set_value("height", cell, value));
        g.ecs.world_mut().insert(g.grid, grid);
        g.ws.step();
        g.log.lock().unwrap().clone()
    };
    let entity = |g: &Game, name: &str, cell: IVec3| {
        let world = g.ecs.world();
        world.entities().find(|&e| world.get::<BrushMade>(e).is_some_and(|m| m.name == name && m.key == MadeKey::Cell(cell)))
    };
    let (cube, other) = (entity(&g, "cube", wall), entity(&g, "cube", IVec3::X));
    // Its own: heard as that, not as erased and painted.
    let log = set(&mut g, crate_, 2.0);
    assert_eq!(log[1..], ["ValueChanged [5, 0, 5]"]);
    assert_eq!(of_cell(&g, crate_, "box"), Some(Made(crate_, 2)), "made again");
    // An empty neighbour's: heard as a neighbour's change, its number the same.
    let log = set(&mut g, crate_ + IVec3::X, 1.0);
    assert_eq!(log[2..], ["NeighbourChanged { at: IVec3(6, 0, 5), was: 0, now: 0 } [5, 0, 5]"]);
    // The same value again: nothing changed.
    assert_eq!(set(&mut g, crate_, 2.0).len(), 3);
    // A function brush makes itself again; the wall beside it keeps its own.
    set(&mut g, wall, 1.0);
    assert!(entity(&g, "cube", wall).is_some());
    assert_ne!(entity(&g, "cube", wall), cube);
    assert_eq!(entity(&g, "cube", IVec3::X), other);
}

/// A chunk with values and nothing painted is a chunk generator's too.
#[test]
fn a_chunk_of_values_alone_is_built() {
    let mut grid = maze();
    grid.set_value("water", IVec3::new(40, 0, 0), 1.0f32);
    let mut g = game(grid, 1);
    g.ws.step();
    let mut counts = count(&g);
    counts.sort();
    assert_eq!(counts, [0, 3]);
}

/// The game's brush types and chunk generators are one block's children,
/// beside the engine's own brush blocks; without any, there's no such block.
#[test]
fn the_games_brushes_are_in_a_block_of_their_own() {
    let children = |ws: okami_block::Workstream, parent: &str| -> Option<Vec<String>> {
        let mut engine = okami_block::Engine::new();
        engine.add("sim", ws);
        let snapshot = engine.snapshot();
        let blocks = &snapshot.workstreams[0].blocks;
        let parent = blocks.iter().find(|b| b.label == parent)?;
        Some(parent.children.iter().map(|id| blocks.iter().find(|b| b.id == *id).unwrap().label.clone()).collect())
    };
    let custom = children(game(maze(), 1).ws, "custom brushes").unwrap();
    assert_eq!(custom, ["crate brush", "wall brush", "fence brush", "Walls chunks"]);
    let voxels = children(game(maze(), 1).ws, "voxels").unwrap();
    assert!(voxels.contains(&"custom brushes".to_owned()) && !voxels.contains(&"crate brush".to_owned()), "{voxels:?}");
    let settings = SimSettings { deltas: 1000, ..SimSettings::default() };
    let none = okami_sim::workstream_with_parallel(&settings, &Ecs::new(), SimParallel::default()).unwrap();
    assert_eq!(children(none, "custom brushes"), None);
}
