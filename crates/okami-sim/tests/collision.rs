//! Collision in a real sim: `ColliderChanges` turns the colliders into the
//! sim's delta, `CollisionWorldKeeper` applies it, a game block requests the
//! world by tag (docs/design/collision.md §8).

use std::sync::{Arc, Mutex};

use okami_block::{Block, In, Io, Ports};
use okami_ecs::{DynamicDelta, Ecs, Entity, Parent, PrefabInstance, Prefab, PrefabBackend};
use okami_geometry::Ray;
use okami_sim::{ALL_LAYERS, COLLISION_WORLD, Collider, ColliderShape, Collision, GameBlock, SimParallel, SimSettings};
use okami_visual::okami_asset::{ContentPort, Heightmap, Material, Registry};
use okami_visual::{TextureCollection, terrain::Terrain};
use okami_visual::{Transform, glam::Vec3};

/// Per step: what a ray straight down at x = 2 hit (its height and entity),
/// and whether there's anything at the origin.
type Seen = Arc<Mutex<Vec<(Option<(f32, Entity)>, bool)>>>;

#[derive(Ports)]
struct Probe {
    #[input(requests = COLLISION_WORLD)]
    collision: In<Collision>,
    seen: Seen,
}

#[okami_block::block]
impl Block for Probe {
    fn process(&mut self, io: &Io) {
        let collision = io.read(self.collision);
        let down = collision.raycast(Ray::new(Vec3::new(2.0, 10.0, 0.0), Vec3::NEG_Y), 100.0, ALL_LAYERS);
        let seen = (down.map(|h| (h.point.y, h.entity)), collision.is_solid(Vec3::ZERO, ALL_LAYERS));
        self.seen.lock().unwrap().push(seen);
    }
}

/// A scene instance's root: an entity with a `PrefabInstance` of an empty scene
/// (made in code), so colliders under it have a scene to be in.
fn scene_root(ecs: &Ecs, at: Vec3) -> Entity {
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:root", Prefab::default(), DynamicDelta::new());
    let mut world = ecs.world_mut();
    world.set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(DynamicDelta::new())));
    let root = world.spawn();
    world.insert(root, Transform::from_translation(at));
    world.insert(root, PrefabInstance::new(scene));
    root
}

fn sim(ecs: &Ecs, seen: &Seen) -> okami_block::Workstream {
    let probe = Probe { collision: In::default(), seen: seen.clone() };
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    let parallel = SimParallel::default().with_game([GameBlock::new("probe", probe)]);
    let ws = okami_sim::workstream_with_parallel(&settings, ecs, parallel).unwrap();
    // Content's and the renderer's mail go unanswered here (CSG's collision meshes too); the world doesn't.
    let unanswered = |u: &&okami_block::UnresolvedTag| u.tag.contains("collision") && !u.path.contains("csg collider");
    assert!(!ws.unresolved_tags().iter().any(|u| unanswered(&u)), "{:?}", ws.unresolved_tags());
    ws
}

#[test]
fn a_game_block_finds_colliders_a_step_after_they_move() {
    let ecs = Ecs::new();
    let level = scene_root(&ecs, Vec3::ZERO);
    let block = {
        let mut world = ecs.world_mut();
        let block = world.spawn();
        world.insert(block, Parent::new(level));
        world.insert(block, Transform::from_translation(Vec3::ZERO));
        world.insert(block, Collider::cuboid(Vec3::new(1.0, 2.0, 1.0)));
        block
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut ws = sim(&ecs, &seen);
    ws.step(); // world transforms made…
    ws.step(); // …and the collider placed by them
    ecs.world_mut().insert(block, Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)));
    ws.step(); // the new transform reaches WorldTransform this step…
    ws.step(); // …and the world the next
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[1], (None, true), "at the origin");
    assert_eq!(seen[3], (Some((1.0, block)), false), "moved under the ray: its top at y = 1");
}

/// A prefab placed in the level (a player: its own capsule, offset up, and a
/// hat under it), moving as one: only its node in the level moves.
#[test]
fn a_placed_scene_moves_with_its_root() {
    let ecs = Ecs::new();
    let level = scene_root(&ecs, Vec3::ZERO);
    let player = scene_root(&ecs, Vec3::new(2.0, 0.0, 5.0));
    let hat = {
        let mut world = ecs.world_mut();
        world.insert(player, Parent::new(level));
        let capsule = ColliderShape::Capsule { radius: 0.5, half_height: 0.5 };
        world.insert(player, Collider { shape: capsule, offset: Vec3::Y, ..Collider::default() });
        let hat = world.spawn();
        world.insert(hat, Parent::new(player));
        world.insert(hat, Transform::from_translation(Vec3::new(0.0, 3.0, 0.0)));
        world.insert(hat, Collider::cuboid(Vec3::splat(0.5)));
        hat
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut ws = sim(&ecs, &seen);
    ws.step();
    ws.step();
    ecs.world_mut().insert(player, Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)));
    ws.step();
    ws.step();
    let probe = seen;
    let seen = seen_now(&probe);
    assert_eq!(seen[1].0, None, "at z = 5, away from the ray");
    assert_eq!(seen[3].0, Some((3.25, hat)), "walked under it: the hat's top first");
    // The hat's collider taken off: the ray meets the player's own capsule
    // (offset 1 up, 1 tall above its middle: its top at y = 2).
    ecs.world_mut().remove::<Collider>(hat);
    ws.step();
    // The player gone, scene and all.
    ecs.world_mut().despawn(player);
    ws.step();
    let seen = seen_now(&probe);
    assert_eq!(seen[4].0.map(|(y, e)| ((y * 1e3).round() / 1e3, e)), Some((2.0, player)));
    assert_eq!(seen[5].0, None);
}

fn seen_now(seen: &Seen) -> Vec<(Option<(f32, Entity)>, bool)> {
    seen.lock().unwrap().clone()
}

/// The ground stands as its `Terrain` says: once its heights have come, and again when either changes.
#[test]
fn a_terrains_collider_follows_its_terrain() {
    let ecs = Ecs::new();
    let level = scene_root(&ecs, Vec3::ZERO);
    let registry = Registry::new();
    // Rising along x, from 0 to 1.
    let heights = registry.load(&ContentPort::from_fn(|_| {}), "slope.heightmap.png");
    let material = registry.load::<Material>(&ContentPort::made_in_code(|_| {}), "ground.material.toml");
    let terrain = Terrain::new(material, glam::Vec2::new(16.0, 8.0), 4.0);
    let land = {
        let mut world = ecs.world_mut();
        let land = world.spawn();
        world.insert(land, Parent::new(level));
        world.insert(land, Transform::from_translation(Vec3::Y));
        world.insert(land, terrain.clone());
        world.insert(land, TextureCollection::of_heights(heights.clone()));
        world.insert(land, Collider { shape: ColliderShape::Terrain, ..Collider::default() });
        // Without a terrain beside it: nothing.
        let bare = world.spawn();
        world.insert(bare, Parent::new(level));
        world.insert(bare, Collider { shape: ColliderShape::Terrain, ..Collider::default() });
        land
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut ws = sim(&ecs, &seen);
    let mut steps = |n: usize| {
        (0..n).for_each(|_| ws.step());
        seen_now(&seen).last().unwrap().0
    };
    assert_eq!(steps(4), None, "its heights haven't come");
    assert!(heights.fulfil(Heightmap::from_fn(33, 17, |at| at.x).unwrap()));
    // At x 2 of −8 to 8: five eighths of 4, over the entity's 1.
    let (y, on) = steps(2).expect("the ground");
    assert!((y - 3.5).abs() < 1e-3 && on == land, "{y}");
    ecs.world_mut().insert(land, Terrain { height: 8.0, ..terrain });
    assert!((steps(2).unwrap().0 - 6.0).abs() < 1e-3, "twice as high");
    // Dug out under the ray, in the world alone.
    let dug = ecs.world_mut().get_mut::<TextureCollection>(land).unwrap().edit_heights(glam::UVec2::new(16, 4), glam::UVec2::new(25, 13), |_, _| 0);
    assert!(dug);
    assert!((steps(2).unwrap().0 - 1.0).abs() < 1e-3, "the bottom of the hole");
    assert_eq!(heights.get().unwrap().heights().get(20, 8), 40_959, "the file's are as they were");
    ecs.world_mut().remove::<Terrain>(land);
    assert_eq!(steps(2), None);
}

/// `shape = "terrain"` in a scene file.
#[test]
fn a_terrain_shape_is_a_word() {
    let collider: Collider = toml::from_str("shape = \"terrain\"").unwrap();
    assert_eq!(collider.shape, ColliderShape::Terrain);
    assert!(toml::to_string(&collider).unwrap().contains("shape = \"terrain\""));
}

/// No scene above it: skipped (with a warning), not an error.
#[test]
fn a_collider_with_no_scene_above_it_is_skipped() {
    let ecs = Ecs::new();
    {
        let mut world = ecs.world_mut();
        let loose = world.spawn();
        world.insert(loose, Transform::from_translation(Vec3::ZERO));
        world.insert(loose, Collider::default());
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut ws = sim(&ecs, &seen);
    ws.step();
    ws.step();
    assert_eq!(seen.lock().unwrap()[1], (None, false));
}
