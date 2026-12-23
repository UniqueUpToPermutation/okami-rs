//! Tags: each tag's hash set of entities (docs/design/tags.md), and a placed
//! scene becoming its top entity.

use std::sync::Arc;

use okami_asset::{
    ContentPort, Registry, Transform,
    glam::{Quat, Vec3},
    import::{Importer, LoadContext},
};
use okami_ecs::{
    Animator, Children, Entity, Name, Parent, PrefabInstance, PrefabBackend, PrefabImporter, PrefabParams, Tags, World, check_tag,
    declare_tags, declared_tags,
};

/// One declaration for this whole program (they're the process's).
fn declare() {
    declare_tags(["player", "goal", "blue-team"]).unwrap();
}

fn tagged(world: &World, tag: &str) -> Vec<Entity> {
    let mut all: Vec<Entity> = world.tagged(tag).into_iter().flatten().copied().collect();
    all.sort();
    all
}

#[test]
fn the_world_keeps_each_tags_entities() {
    let mut world = World::new();
    let (a, b) = (world.spawn(), world.spawn());
    world.insert(a, Tags::new(["player", "goal"]));
    world.insert(b, Tags::new(["goal"]));
    assert_eq!(tagged(&world, "player"), [a]);
    assert_eq!(tagged(&world, "goal").len(), 2);
    // Replaced: out of the old sets, into the new.
    world.insert(a, Tags::new(["blue-team"]));
    assert_eq!((tagged(&world, "goal"), tagged(&world, "blue-team")), (vec![b], vec![a]));
    assert!(world.tagged("player").is_none(), "no empty set left");
    // Removed, and despawned (as a child of another, too).
    world.remove::<Tags>(a);
    assert!(world.tagged("blue-team").is_none());
    world.insert(b, Parent::new(a));
    world.despawn(a);
    assert!(world.tagged("goal").is_none());
}

fn load(text: &str) -> Result<PrefabBackend, String> {
    let compiled = PrefabImporter::compile(text.as_bytes(), &PrefabParams::default()).map_err(|e| e.to_string())?;
    let (_, data) = PrefabImporter::load(&compiled, &LoadContext::new(Registry::new())).map_err(|e| e.to_string())?;
    Ok(PrefabBackend::Loaded(Arc::new(data)))
}

/// A world with `text`'s scene placed under a level by an entity with `own`
/// components: the level, the entity.
fn placed(text: &str, own: impl FnOnce(&mut World, Entity)) -> (World, Entity, Entity) {
    let registry = Registry::new();
    let scene = registry.insert(
        &ContentPort::made_in_code(|_| {}),
        "gen:placed",
        okami_ecs::Prefab::default(),
        okami_ecs::DynamicDelta::new(),
    );
    let mut world = World::new();
    world.set_asset(scene.key(), load(text).unwrap());
    let (level, at) = (world.spawn(), world.spawn());
    world.insert(at, Parent::new(level));
    own(&mut world, at);
    world.insert(at, PrefabInstance::new(scene));
    world.expand_prefabs();
    (world, level, at)
}

#[test]
fn a_scene_with_one_top_entity_is_the_entity_placing_it() {
    declare();
    let text = "[[entity]]\nname = \"player\"\n[entity.Transform]\nscale = 2.0\n[entity.Tags]\nplayer = true\n\
                [[entity]]\nname = \"body\"\nparent = \"player\"\n";
    let (world, level, at) = placed(text, |world, at| {
        world.insert(at, Name::new("hero"));
        world.insert(at, Transform::from_translation(Vec3::X * 5.0));
        world.insert(at, Tags::new(["blue-team"]));
    });
    assert_eq!(world.len(), 3, "the level, the player, its body: no entity between");
    assert_eq!(world.get::<Children>(level).unwrap().iter().collect::<Vec<_>>(), [at]);
    assert_eq!(world.get::<Name>(at), Some(&Name::new("hero")), "the placement's name");
    let t = world.get::<Transform>(at).unwrap();
    assert_eq!((t.translation, t.scale), (Vec3::X * 5.0, Vec3::ONE), "the placement's transform, whole");
    assert_eq!((tagged(&world, "player"), tagged(&world, "blue-team")), (vec![at], vec![at]), "both's tags");
    let body = world.get::<Children>(at).unwrap().iter().next().unwrap();
    assert_eq!(world.get::<Name>(body), Some(&Name::new("body")));

    // What the placement doesn't say is the scene's.
    let (world, _, at) = placed(text, |_, _| {});
    assert_eq!(world.get::<Name>(at), Some(&Name::new("player")));
    assert_eq!(world.get::<Transform>(at).unwrap().scale, Vec3::splat(2.0));
}

#[test]
fn a_scene_with_several_top_entities_goes_under_the_entity_placing_it() {
    let (world, _, at) = placed("[[entity]]\nname = \"a\"\n[[entity]]\nname = \"b\"\n", |_, _| {});
    assert_eq!(world.get::<Children>(at).unwrap().iter().count(), 2);
    assert!(world.get::<Name>(at).is_none());
}

/// A door's swing, keyed in its own scene, happens where the door is placed.
#[test]
fn a_placed_scenes_animation_moves_it_from_where_it_is() {
    let text = "[[entity]]\nname = \"door\"\n[entity.Transform]\ntranslation = [1.0, 0.0, 0.0]\n\
                [[animation]]\nname = \"open\"\nautoplay = true\n\
                [[track]]\nanimation = \"open\"\nentity = \"door\"\nfield = \"Transform\"\n\
                keys = [{ time = 0, translation = [1, 0, 0] }, { time = 1, translation = [1, 0, 2] }]\n";
    let quarter = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2); // z → x
    let (world, _, at) =
        placed(text, |world, at| {
            world.insert(at, Transform::from_translation(Vec3::Y * 3.0).with_rotation(quarter));
        });
    let animator = world.storage::<Animator>().unwrap().iter().next().unwrap().1;
    let (target, value) = animator.values_at(1.0, None).next().unwrap();
    assert_eq!(target, at);
    let t = *value.unwrap().into_any().downcast::<Transform>().unwrap();
    assert!(t.translation.abs_diff_eq(Vec3::new(2.0, 3.0, 0.0), 1e-5), "2 along its own z: {}", t.translation);
    assert!(t.rotation.abs_diff_eq(quarter, 1e-5));
}

#[test]
fn only_the_projects_tags_are_tags() {
    declare();
    assert_eq!(declared_tags(), ["player", "goal", "blue-team"]);
    assert!(check_tag("goal").is_ok());
    let err = |text: &str| load(text).map(|_| ()).unwrap_err();
    let e = err("[[entity]]\nname = \"a\"\n[entity.Tags]\nplayr = true\n");
    assert!(e.contains("entity `a`") && e.contains("`playr`") && e.contains("player, goal"), "{e}");
    let e = err("[[entity]]\n[entity.Behaviour]\ngraph = \"b\"\n[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"s\" }\n\
                 s = { op = \"send\", signal = \"x\", to = { op = \"child\", tag = \"gaol\" } }\n");
    assert!(e.contains("behaviour `b`") && e.contains("`gaol`"), "{e}");
    // Editors offer every tag, not had.
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap();
    let mut offered: Vec<String> = registry.defaults("Tags").into_iter().map(|(tag, _)| tag).collect();
    offered.sort();
    assert_eq!(offered, ["blue-team", "goal", "player"]);
}
