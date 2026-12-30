//! Brushes made in content in a real sim (docs/design/content-brushes.md):
//! a pixel grid's set names a generator's `brushes` output; its cells
//! painted with the set's brushes make what their types make, given the
//! brushes' properties and tiles. The engine's `collider`; a game's own
//! type with typed properties; a brush no set has makes nothing.

use std::path::PathBuf;

use okami_ecs::{Component, Ecs, Entity};
use okami_sim::SignalMail;
use okami_sim::brush::{BrushMade, BrushSets, MadeKey, PixelGrid, BrushTypes};
use okami_sim::{Collider2D, ColliderShape2D, SimParallel, SimSettings};
use okami_visual::{
    Transform,
    glam::{IVec2, UVec2, Vec2},
    okami_asset::{ContentPort, import::BrushesImporter},
};
use std::sync::{Arc, Mutex};

const TILES: &str = r#"
[generators.tiles.parameters]
image = { type = "texture", default = "sheet.png" }

[generators.tiles.nodes.sheet]
op = "tileset"
texture = "image"
columns = 4
rows = 2

[generators.tiles.nodes.sheet.tiles]
0 = { name = "ground", type = "collider", layers = ["level"] }
1 = { name = "grass", type = "collider", joins = ["ground"] }
2 = { variant_of = "grass", above = "filled" }
3 = { name = "coin", type = "pickup", value = 5 }
5 = { name = "mystery", type = "nothing_registered" }

[generators.tiles.nodes.set]
op = "brush_set"
tiles = "sheet"

[generators.tiles.outputs]
brushes = "set"
"#;

/// The game's `pickup` type's properties.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
struct Pickup {
    value: u32,
}

/// What a pickup made: its value and its tile's number.
#[derive(Debug, Clone, PartialEq)]
struct Coin(u32, u32);
impl Component for Coin {}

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

fn folder() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content_brushes");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.gen.toml"), TILES).unwrap();
    dir
}

#[test]
fn a_grids_content_brushes_make_what_their_types_make() {
    let row = |hits: &[&str]| okami_sim::LayerSettings { hits: hits.iter().map(|s| s.to_string()).collect() };
    okami_sim::declare_collision_layers(&std::collections::BTreeMap::from([
        ("level".to_owned(), row(&["player"])),
        ("player".to_owned(), row(&[])),
    ]))
    .unwrap();
    let root = folder();
    let ecs = Ecs::new();
    let mut grid = PixelGrid::new(Vec2::new(2.0, 1.0), UVec2::splat(4))
        .with_kind(1, "ground")
        .with_kind(2, "coin")
        .with_kind(3, "mystery")
        .with_kind(4, "unheard_of")
        .with_kind(5, "grass");
    grid.brushes = grid.brushes.with_set("level.gen.toml#tiles.brushes");
    grid.paint(IVec2::new(0, 0), 1).paint(IVec2::new(3, 1), 2).paint(IVec2::new(4, 0), 3).paint(IVec2::new(5, 0), 4).paint(IVec2::new(7, 0), 5);
    let entity: Entity = {
        let mut world = ecs.world_mut();
        let e = world.spawn();
        world.insert(e, Transform::default());
        grid.insert(&mut world, e);
        e
    };
    let mut types = BrushTypes::with_engine_types();
    types.content_type_of::<okami_sim::brush::Pixels, Pickup>("pickup", |p, tile, event| {
        assert!(tile.material().is_none(), "the set names none");
        vec![okami_sim::brush::MadeEntity::new("coin")
            .with(Transform::from_translation(event.now.centre(event.cell)))
            .with(Coin(p.value, tile.number()))]
    });
    // Each type says its properties' defaults, for the editor.
    let infos = types.content_type_infos();
    let names: Vec<&str> = infos.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["sprite", "collider", "pickup"]);
    assert_eq!(infos[2].properties.get("value").and_then(|v| v.as_integer()), Some(0));
    assert!(infos[1].properties.contains_key("layers") && infos[1].properties.contains_key("color"));
    assert_eq!(infos[0].grid, "pixels");
    types.set_brush_sets(Some(ContentPort::direct::<BrushesImporter>(&root, |_| {})));
    let queue: Arc<Mutex<Vec<SignalMail>>> = Arc::default();
    let editor = okami_sim::GameBlock::new("editor", Editor { edits: okami_block::Out::default(), queue: queue.clone() });
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
    let parallel = SimParallel::default().with_voxels(types).with_game([editor]);
    let mut ws = okami_sim::workstream_with_parallel(&settings, &ecs, parallel).unwrap();
    ws.step();
    ws.step();

    let made = |ecs: &Ecs| {
        let world = ecs.world();
        let mut out: Vec<_> = world
            .entities()
            .filter_map(|e| {
                let m = world.get::<BrushMade>(e)?;
                Some((m.key.clone(), world.get::<Collider2D>(e).copied(), world.get::<Coin>(e).cloned(), e))
            })
            .collect();
        out.sort_by_key(|m| format!("{:?}", m.0));
        out
    };
    let seen = made(&ecs);
    assert_eq!(seen.len(), 3, "ground, grass and coin; the brush of no type and the kind no set has make nothing: {seen:?}");
    let ground = seen.iter().find(|m| m.0 == MadeKey::Pixel(IVec2::new(0, 0))).expect("the ground");
    let collider = ground.1.expect("the engine's `collider`");
    assert_eq!(collider.shape, ColliderShape2D::Rect { size: Vec2::new(2.0, 1.0) }, "the cell's size");
    assert_eq!(collider.layers.names().unwrap(), ["level"], "its properties");
    assert_eq!(collider.mask, None, "the matrix's: level hits player");
    assert_eq!(collider.as_3d().hits().names().unwrap(), ["player"]);
    let coin = seen.iter().find(|m| m.0 == MadeKey::Pixel(IVec2::new(3, 1))).expect("the coin");
    assert_eq!(coin.2, Some(Coin(5, 3)), "the game's type, given its properties and tile");

    // Ground painted above (which grass joins), grass is made again (to
    // show its variant); ground, a static tile, beside what's painted isn't.
    let entity_at = |seen: &[(MadeKey, Option<Collider2D>, Option<Coin>, Entity)], cell: IVec2| {
        seen.iter().find(|m| m.0 == MadeKey::Pixel(cell)).map(|m| m.3)
    };
    let (grass, ground) = (entity_at(&seen, IVec2::new(7, 0)).unwrap(), entity_at(&seen, IVec2::new(0, 0)).unwrap());
    queue.lock().unwrap().extend([SignalMail::paint(entity, IVec2::new(7, 1).extend(0), 1, entity), SignalMail::paint(entity, IVec2::new(1, 0).extend(0), 1, entity)]);
    ws.step();
    ws.step();
    let seen = made(&ecs);
    let again = entity_at(&seen, IVec2::new(7, 0)).expect("the grass, made again");
    assert_ne!(again, grass, "made again");
    assert!(seen.iter().find(|m| m.3 == again).unwrap().1.is_some(), "still solid");
    assert_eq!(entity_at(&seen, IVec2::new(0, 0)), Some(ground), "a collider is kept as it was");

    // Erased: what it made goes.
    queue.lock().unwrap().extend([SignalMail::paint(entity, IVec2::new(3, 1).extend(0), 0, entity)]);
    ws.step();
    ws.step();
    assert!(made(&ecs).iter().all(|m| m.2.is_none()), "the coin is gone");

    // Its brush set taken away: its brushes are no type's, what they made
    // goes; added again, they make it again. The grid isn't touched.
    let count = made(&ecs).len();
    assert!(count > 0);
    let brushes = ecs.world().get::<BrushSets>(entity).unwrap().clone();
    ecs.world_mut().insert(entity, BrushSets { sets: vec![], ..brushes.clone() });
    ws.step();
    ws.step();
    assert_eq!(made(&ecs).len(), 0, "no set has these brushes");
    ecs.world_mut().insert(entity, brushes);
    ws.step();
    ws.step();
    assert_eq!(made(&ecs).len(), count);
}
