//! Pixel grids in a real sim (docs/design/2d.md §1): the voxel brushes'
//! runtime over two dimensions. A grid makes its brushes and chunks with
//! 2D cells; neighbours are the 8 around a cell (none above or below),
//! heard by a block brush; a plain-function one keeps what it made;
//! painted while it runs (`SignalMail::paint`); overrides name a pixel by `cell = [x, y]`;
//! voxel brushes never hear a pixel grid.

use okami_ecs::{Component, Ecs, Entity, Parent};
use okami_sim::SignalMail;
use okami_sim::brush::{
    BrushMade, BrushOverride, ChunkPolicy, ChunkSettings, MadeEntity, MadeKey, PIXEL_EVENTS, PixelChange, PixelEvents,
    PaintedPixels, PixelGrid, BrushOutputs, BrushTypes,
};
use okami_sim::{SimParallel, SimSettings};
use okami_visual::{
    Transform,
    glam::{IVec2, UVec2, Vec2, Vec3},
};
use std::sync::{Arc, Mutex};

/// What a pixel brush made: its cell and what it heard.
#[derive(Debug, Clone, PartialEq)]
struct Made(IVec2, String);
impl Component for Made {}

/// What the chunk generator made: its chunk and how many cells it has painted.
#[derive(Debug, Clone, PartialEq)]
struct Count(IVec2, usize);
impl Component for Count {}

#[derive(Debug, Clone)]
struct Ground;
impl Component for Ground {}
impl ChunkSettings for Ground {
    fn policy(&self) -> ChunkPolicy {
        ChunkPolicy { rebuild_after: 1 }
    }
}

type Log = Arc<Mutex<Vec<String>>>;

/// The `flag` type, a block: logs what it hears and makes a marker.
#[derive(okami_block::Ports)]
struct FlagBrush {
    #[input(requests = PIXEL_EVENTS)]
    events: okami_block::In<PixelEvents>,
    #[output]
    made: okami_block::Out<BrushOutputs>,
    log: Log,
}

#[okami_block::block]
impl okami_block::Block for FlagBrush {
    fn process(&mut self, io: &okami_block::Io) {
        let events = io.read(self.events);
        let mut made = io.write(self.made);
        for event in events.of("flag") {
            self.log.lock().unwrap().push(format!("{:?} {}", event.change, event.cell));
            if !matches!(event.change, PixelChange::Remove { .. }) {
                made.push(event.made(vec![MadeEntity::new("flag").with(Made(event.cell, format!("{:?}", event.change)))]));
            }
        }
    }
}

/// Sends the edits the test puts in, at its next step.
#[derive(okami_block::Ports)]
struct Editor {
    #[output]
    edits: okami_block::Out<okami_sim::Messages<SignalMail>>,
    queue: Arc<Mutex<Vec<SignalMail>>>,
}

#[okami_block::block]
impl okami_block::Block for Editor {
    fn process(&mut self, io: &okami_block::Io) {
        for edit in self.queue.lock().unwrap().drain(..) {
            io.write(self.edits).send(edit);
        }
    }
}

struct Game {
    ecs: Ecs,
    ws: okami_block::Workstream,
    grid: Entity,
    queue: Arc<Mutex<Vec<SignalMail>>>,
    log: Log,
}

fn level() -> PaintedPixels {
    let mut grid =
        PixelGrid::new(Vec2::new(2.0, 1.0), UVec2::splat(4)).with_kind(1, "ground").with_kind(2, "coin").with_kind(3, "flag");
    grid.paint(IVec2::new(0, 0), 1).paint(IVec2::new(1, 0), 1).paint(IVec2::new(5, 1), 2).paint(IVec2::new(9, 9), 3);
    grid
}

fn game(grid: impl Into<PaintedPixels>, extra: impl FnOnce(&mut Ecs, Entity)) -> Game {
    let mut ecs = Ecs::new();
    let entity = {
        let mut world = ecs.world_mut();
        let e = world.spawn();
        world.insert(e, Transform::default());
        grid.into().insert(&mut world, e);
        world.insert(e, Ground);
        e
    };
    extra(&mut ecs, entity);
    let queue: Arc<Mutex<Vec<SignalMail>>> = Arc::default();
    let log: Log = Arc::default();
    let mut types = BrushTypes::default();
    let l = log.clone();
    types.brush_of::<okami_sim::brush::Pixels, _>("flag", 1, move || FlagBrush {
        events: okami_block::In::default(),
        made: okami_block::Out::default(),
        log: l.clone(),
    });
    types.brush_fn_of::<okami_sim::brush::Pixels>("coin", 1, |e| {
        let heard = match e.change {
            PixelChange::Create => "create".to_owned(),
            PixelChange::ValueChanged => "value".to_owned(),
            PixelChange::NeighbourChanged { at, .. } => format!("neighbour {at}"),
            PixelChange::Remove { .. } => return vec![],
        };
        vec![MadeEntity::new("coin").with(Transform::from_translation(e.now.centre(e.cell))).with(Made(e.cell, heard))]
    });
    types.brush_fn_of::<okami_sim::brush::Pixels>("ground", 0, |_| vec![]);
    // A voxel brush of the same palette name never hears a pixel grid.
    types.brush_fn("coin3d", 1, |_| panic!("a voxel brush heard a pixel grid"));
    types.chunk_generator_of::<Ground, okami_sim::brush::Pixels>(|_, chunk| {
        vec![MadeEntity::new("ground").with(Count(chunk.chunk, chunk.painted().count()))]
    });
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let editor = okami_sim::GameBlock::new("editor", Editor { edits: okami_block::Out::default(), queue: queue.clone() });
    let parallel = SimParallel::default().with_voxels(types).with_game([editor]);
    let ws = okami_sim::workstream_with_parallel(&settings, &ecs, parallel).unwrap();
    Game { ecs, ws, grid: entity, queue, log }
}

/// What's made: key, name, `Made`, `Count`, translation.
type Seen = (MadeKey, String, Option<Made>, Option<Count>, Option<Vec3>);

fn made(g: &Game) -> Vec<Seen> {
    let world = g.ecs.world();
    let mut out: Vec<_> = world
        .entities()
        .filter_map(|e| {
            let m = world.get::<BrushMade>(e)?;
            Some((
                m.key.clone(),
                m.name.clone(),
                world.get::<Made>(e).cloned(),
                world.get::<Count>(e).cloned(),
                world.get::<Transform>(e).map(|t| t.translation),
            ))
        })
        .collect();
    out.sort_by(|a, b| format!("{:?}{}", a.0, a.1).cmp(&format!("{:?}{}", b.0, b.1)));
    out
}

#[test]
fn a_pixel_grid_makes_its_brushes_and_chunks_in_two_dimensions() {
    let mut g = game(level(), |_, _| {});
    g.ws.step();
    let made = made(&g);
    let coin = made.iter().find(|m| m.1 == "coin").expect("the coin");
    assert_eq!(coin.0, MadeKey::Pixel(IVec2::new(5, 1)));
    assert_eq!(coin.2, Some(Made(IVec2::new(5, 1), "create".into())));
    assert_eq!(coin.4, Some(Vec3::new(11.0, 1.5, 0.0)), "a cell 2 × 1, centred on the plane z = 0");
    let mut counts: Vec<_> = made.iter().filter_map(|m| m.3.clone()).collect();
    counts.sort_by_key(|c| (c.0.x, c.0.y));
    assert_eq!(counts, [Count(IVec2::new(0, 0), 2), Count(IVec2::new(1, 0), 1), Count(IVec2::new(2, 2), 1)], "a chunk per 4 × 4 painted");
    assert!(made.iter().all(|m| !matches!(m.0, MadeKey::Cell(_) | MadeKey::Chunk { .. })), "no 3D keys");
}

#[test]
fn neighbours_in_the_plane_hear_whats_painted() {
    let mut g = game(level(), |_, _| {});
    g.ws.step();
    assert_eq!(*g.log.lock().unwrap(), ["Create [9, 9]"]);
    // Diagonally beside the flag and the coin: the flag (a block) hears it.
    g.queue.lock().unwrap().extend([SignalMail::paint(g.grid, IVec2::new(10, 10).extend(0), 1, g.grid), SignalMail::paint(g.grid, IVec2::new(6, 2).extend(0), 1, g.grid)]);
    g.ws.step();
    g.ws.step();
    assert_eq!(PaintedPixels::of(&g.ecs.world(), g.grid).unwrap().kind_at(IVec2::new(6, 2)).map(|k| &**k), Some("ground"));
    assert_eq!(g.log.lock().unwrap()[1], "NeighbourChanged { at: IVec2(10, 10), was: 0, now: 1 } [9, 9]");
    let flag = made(&g).into_iter().find(|m| m.1 == "flag").unwrap();
    assert!(flag.2.unwrap().1.starts_with("NeighbourChanged"), "made again");
    // The coin, a plain function, keeps what it made.
    let coin = made(&g).into_iter().find(|m| m.1 == "coin").unwrap();
    assert_eq!(coin.2, Some(Made(IVec2::new(5, 1), "create".into())));
    // Erased: what it made goes, after it heard.
    g.queue.lock().unwrap().extend([SignalMail::paint(g.grid, IVec2::new(5, 1).extend(0), 0, g.grid), SignalMail::paint(g.grid, IVec2::new(9, 9).extend(0), 0, g.grid)]);
    g.ws.step();
    g.ws.step();
    assert!(made(&g).iter().all(|m| m.1 != "coin" && m.1 != "flag"));
    assert_eq!(g.log.lock().unwrap().last().unwrap(), "Remove { by: 0 } [9, 9]");
}

#[test]
fn a_pixel_override_is_named_by_its_two_numbers() {
    let mut override_entity = None;
    let mut g = game(level(), |ecs, grid| {
        let mut world = ecs.world_mut();
        let o = world.spawn();
        world.insert(o, Parent::new(grid));
        world.insert(o, toml::from_str::<BrushOverride>("cell = [5, 1]\nname = \"coin\"").unwrap());
        world.insert(o, Made(IVec2::new(-1, -1), "mine".into()));
        override_entity = Some(o);
    });
    g.ws.step();
    let o = override_entity.unwrap();
    let world = g.ecs.world();
    assert_eq!(world.get::<Made>(o), Some(&Made(IVec2::new(-1, -1), "mine".into())), "the file's own wins");
    assert_eq!(world.get::<BrushMade>(o).map(|m| m.key.clone()), Some(MadeKey::Pixel(IVec2::new(5, 1))));
    assert_eq!(world.get::<Transform>(o).unwrap().translation, Vec3::new(11.0, 1.5, 0.0), "the brush's Transform given");
}

#[test]
fn a_pixel_grid_reads_and_writes_as_a_file_does() {
    let grid = level();
    let text = toml::to_string(&grid.grid).unwrap();
    assert!(text.contains("cell = [2.0, 1.0]") && text.contains("chunk = [4, 4]"), "{text}");
    let back: PixelGrid = toml::from_str(&text).unwrap();
    assert_eq!(back, grid.grid);
    assert_eq!(back.painted().count(), 4);
    assert!(toml::from_str::<PixelGrid>("chunk = [4, 4, 4]").is_err(), "two numbers for a pixel grid");
    let chunk: BrushOverride = toml::from_str("chunk = [1, 0]\ngenerator = \"Ground\"\nname = \"ground\"").unwrap();
    assert_eq!(chunk.key, MadeKey::PixelChunk { generator: "Ground".into(), chunk: IVec2::new(1, 0) });
    assert_eq!(toml::from_str::<BrushOverride>(&toml::to_string(&chunk).unwrap()).unwrap(), chunk);
}
