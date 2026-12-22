//! `dump_world`: a world written as a scene file.

use okami_asset::Transform;
use okami_ecs::{Component, ComponentRegistry, Name, Parent, World, dump_world};

/// Speed, as a game's component.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
struct Speed {
    value: f32,
}
impl Component for Speed {}

/// Makes entities of its own when the game starts (as the maze's `Maze`).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
struct Builds {
    rows: u32,
}
impl Component for Builds {}

/// The editor's own, never written.
#[derive(Debug, Clone)]
struct Hidden;
impl Component for Hidden {}

fn registry() -> ComponentRegistry {
    let mut registry = ComponentRegistry::with_builtins();
    registry.add::<Speed>("Speed").unwrap();
    registry.add::<Builds>("Builds").unwrap();
    registry.set_generates("Builds").unwrap();
    registry
}

#[test]
fn a_world_is_written_flat_with_its_parents_by_unique_names() {
    let mut world = World::new();
    let level = world.spawn();
    world.insert(level, Name::new("level"));
    world.insert(level, Transform::default());
    world.insert(level, Builds { rows: 3 });
    let mut walls = Vec::new();
    for x in 0..2 {
        let wall = world.spawn();
        world.insert(wall, Name::new("wall"));
        world.insert(wall, Transform::from_translation([x as f32, 0.0, 0.0].into()));
        world.insert(wall, Parent::new(level));
        walls.push(wall);
    }
    let runner = world.spawn();
    world.insert(runner, Speed { value: 0.3 });
    world.insert(runner, Transform::default());
    // Kept out by `keep`, and a child of one kept out: a top entity.
    let editor = world.spawn();
    world.insert(editor, Hidden);
    world.insert(editor, Transform::default());
    let under = world.spawn();
    world.insert(under, Speed { value: 1.0 });
    world.insert(under, Parent::new(editor));
    // Nothing to write: left out.
    let empty = world.spawn();
    world.insert(empty, Name::new("empty"));

    let dump = dump_world(&world, &registry(), |world, e| world.get::<Hidden>(e).is_none());
    assert!(dump.warnings.is_empty(), "{:?}", dump.warnings);
    let file: toml::Table = toml::from_str(&dump.text).unwrap();
    let entities: Vec<&toml::Table> = file["entity"].as_array().unwrap().iter().map(|e| e.as_table().unwrap()).collect();
    let names: Vec<&str> = entities.iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["level", "wall", "wall.2", "entity.4", "entity.5"], "parents first, names unique:\n{}", dump.text);
    assert!(!entities[0].contains_key("Builds"), "what makes entities of its own is left out");
    assert_eq!(entities[1]["parent"].as_str(), Some("level"));
    assert_eq!(entities[2]["parent"].as_str(), Some("level"));
    assert_eq!(entities[2]["Transform"]["translation"][0].as_float(), Some(1.0));
    assert_eq!(entities[3]["Speed"]["value"].as_float(), Some(0.3), "an f32 written as the f32: {}", dump.text);
    assert!(!entities[4].contains_key("parent"), "its parent isn't written: a top entity");
}
