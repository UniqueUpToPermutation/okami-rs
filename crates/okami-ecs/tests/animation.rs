//! A scene's animation tracks in a world (docs/design/timeline.md §3):
//! the file's `[[track]]`s checked and kept, `Animator`s made by loading,
//! instances animating their own entities, playback, `DynamicStore`.

use std::sync::Arc;

use okami_asset::{ContentPort, Registry, Resource, SoundClip, Transform, glam::{Quat, Vec3}, import::{Importer, LoadContext}, PoseClip};
use okami_block::{Block, Io, Nothing, Out, Ports, Workstream};
use okami_ecs::{
    Animator, Component, ComponentRegistry, DynamicDelta, DynamicStore, Ecs, Entity, Instantiate, Name, Parent, PrefabInstance,
    PlayedBy, Prefab, PrefabBackend, PrefabImporter, PrefabIndex, PrefabParams, Role, Server, SpawnedBy, StateReader, StateWriter, TrackAction, TrackControl, World,
};

fn compile(text: &str) -> Result<Vec<u8>, String> {
    PrefabImporter::compile(text.as_bytes(), &PrefabParams::default()).map_err(|e| e.to_string())
}

fn load(text: &str) -> Result<(Prefab, DynamicDelta), String> {
    let cx = LoadContext::new(Registry::new());
    PrefabImporter::load(&compile(text)?, &cx).map_err(|e| e.to_string())
}

/// A brightness, to animate a number.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize, Component)]
#[serde(deny_unknown_fields)]
struct Glow {
    level: f32,
    #[serde(default)]
    color: [f32; 3],
}

/// Every type of this file's, at once: the tests run side by side, and a
/// host and a guest name components by their place among all registered. (A
/// game registers its before it starts.)
fn register() {
    let mut registry = ComponentRegistry::global().write().unwrap();
    registry.add::<Glow>("Glow").unwrap();
    registry.add::<Hint>("Hint").unwrap();
    registry.add::<Kinds>("Kinds").unwrap();
}

/// `cube` moving up over two seconds (its Transform's translation only) and
/// a spin keyed in degrees on `lid` (which has a quaternion rotation in the
/// file), in the main animation;
/// `cube`'s `Glow` stepping in `pulse`, looping, waiting for the game.
const SCENE: &str = r#"
[[entity]]
name = "cube"
[entity.Transform]
translation = [1, 0, 0]
scale = 2
[entity.Glow]
level = 0.5
color = [1, 0, 0]

[[entity]]
name = "lid"
parent = "cube"
[entity.Transform]
rotation = [0, 0, 0, 1]

[[animation]]
name = "pulse"
loop = true
autoplay = false
length = 2

[[track]]
entity = "cube"
field = "Transform"
keys = [{ time = 0, translation = [1, 0, 0] }, { time = 2, translation = [1, 4, 0], interpolation = "linear" }]

[[track]]
animation = "pulse"
entity = "cube"
field = "Glow.level"
keys = [{ time = 0, value = 0, interpolation = "constant" }, { time = 1, value = 1, interpolation = "constant" }]

[[track]]
entity = "lid"
field = "Transform"
keys = [{ time = 0, rotation_degrees = [0, 0, 0], interpolation = "linear" }, { time = 1, rotation_degrees = [0, 90, 0] }]
"#;

fn animator_of(data: &DynamicDelta) -> (Entity, Animator) {
    data.entities().find_map(|e| data.get::<Animator>(e).map(|a| (e, a.clone()))).expect("an animator")
}

/// `entity`'s value of `T` made by the animator at `time`.
fn value_at<T: Component + Clone>(animator: &Animator, time: f32, entity: Entity) -> Option<T> {
    animator.values_at(time, None).filter(|(e, _)| *e == entity).find_map(|(_, v)| v.into_any().downcast::<T>().ok().map(|b| *b))
}

#[test]
fn tracks_are_checked_when_the_scene_builds_and_kept() {
    let compiled = String::from_utf8(compile(SCENE).unwrap()).unwrap();
    assert!(compiled.contains("[[track]]") && compiled.contains("Glow.level"), "{compiled}");
    let err = |text: &str| compile(&format!("[[entity]]\nname = \"a\"\n{text}")).unwrap_err();
    assert!(err("[[track]]\nentity = \"b\"\nfield = \"T.x\"\nkeys = [{ time = 0, value = 1 }]").contains("`b`"));
    assert!(err("[[track]]\nentity = \"a\"\nfield = \"x\"\nkeys = [{ time = 0, value = 1 }]").contains("Component.field"));
    assert!(err("[[track]]\nentity = \"a\"\nfield = \"Transform.scale\"\nkeys = [{ time = 0, value = 1 }]").contains("one track"));
    assert!(err("[[track]]\nentity = \"a\"\nfield = \"T.x\"\nkeys = []").contains("no keys"));
    assert!(err("[[track]]\nentity = \"a\"\nfield = \"T.x\"\nkeys = [{ time = 0, value = 1 }]\nloop = true").contains("track 1"));
    assert!(err("[[animation]]\nname = \"x\"\n[[animation]]\nname = \"x\"").contains("two animations"));
    assert!(err("[timeline]\nfps = -1").contains("fps"));
    // The frame rate is the editor's: checked, not kept.
    let kept = String::from_utf8(compile("[timeline]\nfps = 30\n[[animation]]\nname = \"a\"").unwrap()).unwrap();
    assert!(!kept.contains("timeline") && kept.contains("[[animation]]"), "{kept}");
    assert!(compile("track = 3").unwrap_err().contains("[[track]]"));
}

#[test]
fn loading_makes_an_animator_for_the_scenes_entities() {
    register();
    let (scene, data) = load(SCENE).unwrap();
    assert_eq!(scene.entities.len(), 2, "the animator isn't one of the file's entities");
    let ids: Vec<Entity> = data.entities().collect();
    assert_eq!(ids.len(), 3, "one more entity: the animator, last");
    let (at, animator) = animator_of(&data);
    assert_eq!((at, data.get::<Name>(at)), (ids[2], Some(&Name::new("animation"))));
    assert_eq!(animator.targets(), &ids[..2]);
    assert_eq!(animator.tracks().len(), 3);
    let names: Vec<&str> = animator.animations().iter().map(|c| c.animation.name.as_str()).collect();
    assert_eq!(names, ["pulse", "main"], "declared first, then those only tracks name");

    // Halfway: moved halfway; the rest of the base kept (scale 2).
    let cube: Transform = value_at(&animator, 1.0, ids[0]).unwrap();
    assert_eq!((cube.translation, cube.scale), (Vec3::new(1.0, 2.0, 0.0), Vec3::splat(2.0)));
    // A number field; the rest of the component as the file has it.
    assert_eq!(value_at::<Glow>(&animator, 1.5, ids[0]), Some(Glow { level: 1.0, color: [1.0, 0.0, 0.0] }));
    assert_eq!(value_at::<Glow>(&animator, 2.5, ids[0]).unwrap().level, 0.0, "looping (length 2)");
    // One animation shown, the other's fields as the file has them.
    let only = |name| animator.values_at(1.5, Some(name)).filter(|(e, _)| *e == ids[0]).filter_map(|(_, v)| v.into_any().downcast::<Glow>().ok()).next();
    assert_eq!(only("main").unwrap().level, 0.5, "pulse not shown: the file's level");
    assert_eq!(only("pulse").unwrap().level, 1.0);
    // Keyed in degrees, though the file's base is a quaternion; slerped.
    let lid: Transform = value_at(&animator, 1.0, ids[1]).unwrap();
    let (_, y, _) = lid.rotation.to_euler(okami_asset::glam::EulerRot::XYZ);
    assert!((y.to_degrees() - 90.0).abs() < 1e-3, "{y}");
    let half: Transform = value_at(&animator, 0.5, ids[1]).unwrap();
    assert!(half.rotation.abs_diff_eq(okami_asset::glam::Quat::from_rotation_y(45f32.to_radians()), 1e-5));
}

#[test]
fn a_track_the_component_refuses_fails_the_load() {
    register();
    let bad = "[[entity]]\nname = \"a\"\n[entity.Glow]\nlevel = 1\n\
               [[track]]\nentity = \"a\"\nfield = \"Glow.level\"\nkeys = [{ time = 0, value = [1, 2] }]\n";
    let err = load(bad).unwrap_err();
    assert!(err.contains("`a`") && err.contains("Glow"), "{err}");
    let unknown = "[[entity]]\nname = \"a\"\n[[track]]\nentity = \"a\"\nfield = \"Teapot.spout\"\nkeys = [{ time = 0, value = 1 }]\n";
    assert!(load(unknown).unwrap_err().contains("Teapot"));
    // A tool knowing only the engine's components leaves such tracks out.
    let cx = LoadContext::new(Registry::new());
    let (_, data, _) = PrefabImporter::load_known(&compile(unknown).unwrap(), &cx).unwrap();
    assert_eq!(data.len(), 1, "no animator: no track left");
}

#[test]
fn playback_is_controlled_by_name() {
    register();
    let (_, data) = load(SCENE).unwrap();
    let (_, mut animator) = animator_of(&data);
    let (pulse, main) = (0, 1);
    assert!(animator.playback(main).unwrap().playing && !animator.playback(pulse).unwrap().playing, "autoplay = false waits");
    animator.advance(0.5);
    assert_eq!((animator.playback(main).unwrap().time, animator.playback(pulse).unwrap().time), (0.5, 0.0));
    assert!(animator.control("pulse", TrackAction::Play));
    assert!(animator.control("pulse", TrackAction::Speed(2.0)));
    animator.advance(0.5);
    assert_eq!(animator.playback(pulse).unwrap().time, 1.0);
    assert!(animator.control("main", TrackAction::Seek(0.25)));
    assert!(animator.control("main", TrackAction::Stop));
    animator.advance(1.0);
    assert_eq!(animator.playback(main).unwrap().time, 0.25);
    assert!(!animator.control("nobody", TrackAction::Play));
    // The values follow the playback.
    let ids: Vec<Entity> = data.entities().collect();
    let now = animator.values().find(|(e, _)| *e == ids[0]).unwrap();
    assert!(now.1.as_any().is::<Transform>() || now.1.as_any().is::<Glow>());

    let mut control = TrackControl::default();
    control.play("pulse").seek("pulse", 1.0).on(ids[0]).stop("pulse");
    let commands = control.take();
    assert_eq!(commands.len(), 3);
    assert_eq!((commands[2].instance, commands[2].action), (Some(ids[0]), TrackAction::Stop));
    assert!(control.is_empty());
}

// ---- in a world ------------------------------------------------------------------------

/// Instantiates `scene` twice, side by side.
#[derive(Ports, Default)]
struct PlaceTwo {
    scene: Option<Resource<Prefab>>,
    #[output]
    instantiate: Out<Instantiate>,
}

#[okami_block::block]
impl Block for PlaceTwo {
    fn process(&mut self, io: &Io) {
        let Some(scene) = self.scene.take() else { return };
        let mut out = io.write(self.instantiate);
        out.instantiate(&scene, None);
        out.instantiate(&scene, None);
    }
}

#[test]
fn each_instance_animates_its_own_entities() {
    register();
    let (_, data) = load(SCENE).unwrap();
    let registry = Registry::new();
    let ecs = Ecs::new();
    let resource = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:anim", Prefab::default(), data.clone());
    ecs.world_mut().set_asset(resource.key(), PrefabBackend::Loaded(Arc::new(data)));
    let place = PlaceTwo { scene: Some(resource), ..PlaceTwo::default() };
    let mut ws = Workstream::build(okami_ecs::phased(&ecs, Nothing, place, Nothing)).unwrap();
    ws.step();

    let world = ecs.world();
    let animators: Vec<(Entity, Animator)> = world.storage::<Animator>().unwrap().iter().map(|(e, a)| (e, a.clone())).collect();
    assert_eq!(animators.len(), 2);
    for (at, animator) in &animators {
        let instance = world.get::<Parent>(*at).unwrap().get();
        assert!(world.get::<PrefabInstance>(instance).is_some(), "under its instance");
        for &target in animator.targets() {
            assert!(target == instance || is_under(&world, target, instance), "animates its own instance's entities");
        }
    }
    assert_ne!(animators[0].1.targets(), animators[1].1.targets());
}

fn is_under(world: &World, mut entity: Entity, ancestor: Entity) -> bool {
    while let Some(parent) = world.get::<Parent>(entity) {
        if parent.get() == ancestor {
            return true;
        }
        entity = parent.get();
    }
    false
}

/// Writes a `Glow` made from TOML through a `DynamicStore`.
#[derive(Ports, Default)]
struct WriteGlow {
    target: Option<Entity>,
    #[output]
    out: Out<DynamicStore>,
}

#[okami_block::block]
impl Block for WriteGlow {
    fn process(&mut self, io: &Io) {
        let Some(target) = self.target.take() else { return };
        let make = ComponentRegistry::global().read().unwrap().maker("Glow").unwrap();
        let value = make(toml::from_str::<toml::Value>("level = 3.0").unwrap()).unwrap();
        io.write(self.out).set(target, value);
    }
}

#[test]
fn a_dynamic_store_writes_a_type_chosen_at_run_time() {
    register();
    let ecs = Ecs::new();
    let target = ecs.world_mut().spawn();
    let block = WriteGlow { target: Some(target), ..WriteGlow::default() };
    let mut ws = Workstream::build(okami_ecs::phased(&ecs, Nothing, block, Nothing)).unwrap();
    ws.step();
    assert_eq!(ecs.world().get::<Glow>(target), Some(&Glow { level: 3.0, color: [0.0; 3] }));
}

/// A machine over the scene's `Glow`: `dim` holds it at 0, `lit` at 1,
/// blending over a second on `light`; `flash` is the trigger anywhere.
const MACHINE: &str = r#"
[[entity]]
name = "lamp"
[entity.Glow]
level = 0.5

[[animation]]
name = "dim"
loop = true
length = 1

[[animation]]
name = "lit"
loop = true
length = 1

[[track]]
animation = "dim"
entity = "lamp"
field = "Glow.level"
keys = [{ time = 0, value = 0 }]

[[track]]
animation = "lit"
entity = "lamp"
field = "Glow.level"
keys = [{ time = 0, value = 1 }]

[[machine]]
name = "lamp"
initial = "off"

[[state]]
machine = "lamp"
name = "off"
animations = ["dim"]

[[state]]
machine = "lamp"
name = "on"
animations = ["lit"]

[[transition]]
machine = "lamp"
from = "off"
to = "on"
trigger = "light"
duration = 1.0
"#;

#[test]
fn a_machine_plays_its_state_and_blends_on_a_trigger() {
    register();
    let (_, data) = load(MACHINE).unwrap();
    let (_, mut animator) = animator_of(&data);
    let lamp = data.entities().find(|&e| data.get::<Name>(e).is_some_and(|n| n.as_str() == "lamp")).unwrap();
    let level = |animator: &Animator| {
        animator.values().filter(|(e, _)| *e == lamp).find_map(|(_, v)| v.into_any().downcast::<Glow>().ok()).unwrap().level
    };
    assert_eq!(animator.machines().len(), 1);
    assert_eq!(animator.playback(1).map(|p| p.playing), Some(false), "`lit` is the machine's: no autoplay");
    assert_eq!(level(&animator), 0.0, "in `off`: `dim` alone");
    assert!(!animator.fire("lamp", "nothing"));
    assert!(animator.fire("lamp", "light"));
    animator.advance(0.25);
    assert!((level(&animator) - 0.25).abs() < 1e-5, "a quarter into the blend: {}", level(&animator));
    animator.advance(1.0);
    assert_eq!(level(&animator), 1.0, "in `on`");

    // Mistakes are the load's.
    let err = |from: &str, to: &str| compile(&MACHINE.replace(from, to)).unwrap_err();
    assert!(err("animations = [\"lit\"]", "animations = [\"bright\"]").contains("no animation is named `bright`"));
    assert!(err("[[machine]]", "[[machines]]").contains("`machines`"));
}

/// The host's machine enters another state: its clients' are in it too, and go on from there alike.
#[test]
fn a_shared_machine_is_in_the_same_state_everywhere() {
    register();
    let (_, data) = load(MACHINE).unwrap();
    let scene = |player: u32| {
        let mut world = World::new();
        let root = world.spawn();
        let animator = world.spawn();
        world.insert(animator, Parent::new(root));
        world.insert(animator, PrefabIndex { instance: root, index: 1 });
        world.insert(animator, Server { predicted: true });
        world.insert(animator, PlayedBy { player });
        world.insert(animator, animator_of(&data).1);
        (world, root, animator)
    };
    // The guest is player 2: another's machine, and its own.
    for player in [1, 2] {
        let (mut host, h_root, h_animator) = scene(player);
        let (mut guest, root, animator) = scene(player);
        guest.set_role(Role::Client { player: 2 });
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        reader.follow(&guest, root);
        let is_on = |world: &World, e| world.get::<Animator>(e).unwrap().in_state("lamp", "on").unwrap();
        let mut tick = 0;
        // `heard`: it comes to the guest, who had the last one that did.
        let mut step = |host: &mut World, light: bool, heard: bool| {
            tick += 1;
            let mut lamp = host.get::<Animator>(h_animator).unwrap().clone();
            lamp.advance(0.3);
            if light {
                assert!(lamp.fire("lamp", "light"));
            }
            host.insert(h_animator, lamp);
            let state = writer.write(host, tick, 0.3).since(reader.has());
            if !heard {
                return state.len();
            }
            reader.read(&mut guest, root, &state).unwrap();
            let at = |world: &World, e| world.get::<Animator>(e).unwrap().player(0);
            assert_eq!(at(&guest, animator), at(host, h_animator), "to the last digit");
            assert_eq!(is_on(&guest, animator), is_on(host, h_animator));
            state.len()
        };
        step(&mut host, false, true);
        let nothing = step(&mut host, false, true);
        assert!(nothing < 16, "it only runs on, which isn't said: {nothing} bytes");
        step(&mut host, false, false);
        step(&mut host, false, false);
        assert_eq!(step(&mut host, false, true), nothing, "through what was lost");
        // Lost, and said again.
        assert!(step(&mut host, true, false) > nothing);
        assert!(step(&mut host, false, false) > nothing);
        assert!(step(&mut host, false, true) > nothing);
        assert_eq!(step(&mut host, false, true), nothing, "there, so not again");
        assert!(is_on(&guest, animator));
    }
}

/// Something shown or not, as a state machine's states say.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize, Component)]
#[serde(deny_unknown_fields, default)]
struct Hint {
    show: bool,
    width: f32,
}
impl Default for Hint {
    fn default() -> Self {
        Self { show: true, width: 1.0 }
    }
}

#[test]
fn a_states_animation_sets_a_bool() {
    register();
    let text = r#"
[[entity]]
name = "a"
[entity.Hint]
width = 3.0
[[animation]]
name = "shown"
[[animation]]
name = "hidden"
[[track]]
animation = "shown"
entity = "a"
field = "Hint.show"
keys = [{ time = 0, value = true }]
[[track]]
animation = "hidden"
entity = "a"
field = "Hint.show"
keys = [{ time = 0, value = false }]
[[machine]]
name = "hint"
initial = "shown"
[[state]]
machine = "hint"
name = "shown"
animations = ["shown"]
[[state]]
machine = "hint"
name = "hidden"
animations = ["hidden"]
[[transition]]
machine = "hint"
from = "shown"
to = "hidden"
trigger = "hide"
[[transition]]
machine = "hint"
from = "hidden"
to = "shown"
trigger = "show"
duration = 1.0
"#;
    let (_, data) = load(text).unwrap();
    let (_, mut animator) = animator_of(&data);
    let hint = |animator: &Animator| *animator.values().next().unwrap().1.into_any().downcast::<Hint>().unwrap();
    assert_eq!(hint(&animator), Hint { show: true, width: 3.0 });
    assert!(animator.fire("hint", "hide"));
    assert_eq!(hint(&animator), Hint { show: false, width: 3.0 }, "at once, the rest as the file has it");
    assert!(animator.fire("hint", "show"));
    animator.advance(0.4);
    assert!(!hint(&animator).show, "the state being left weighs more");
    animator.advance(0.2);
    assert!(hint(&animator).show);
}

/// A timeline made while playing is sent once, and then nothing of it, nor of what it moves, until it's
/// over: a client works out where that is. What a client made ahead of the host is the host's own if it's of the
/// same tick, else the host's takes its place.
#[test]
fn a_timeline_is_sent_and_not_what_it_moves() {
    register();
    let timeline = |target: Entity, height: f32| {
        let poses: Vec<_> = (0..=20).map(|i| (i as f32 * 0.05, Vec3::new(i as f32 / 3.0, height, 0.0), Quat::from_rotation_y(i as f32 / 7.0))).collect();
        Animator::through(target, &poses, Vec3::ONE).unwrap()
    };
    let scene = || {
        let mut world = World::new();
        let root = world.spawn();
        let cube = world.spawn();
        world.insert(cube, Parent::new(root));
        world.insert(cube, PrefabIndex { instance: root, index: 1 });
        world.insert(cube, Server { predicted: true });
        world.insert(cube, PlayedBy { player: 2 });
        world.insert(cube, Transform::IDENTITY);
        (world, root, cube)
    };
    // As the sim does: under the scene's root, which is nobody's.
    let make = |world: &mut World, root: Entity, cube: Entity, key: &str, height: f32| {
        let at = world.spawn();
        world.insert(at, Parent::new(root));
        world.insert(at, SpawnedBy { by: cube, key: key.into() });
        world.insert(at, timeline(cube, height));
        at
    };
    let play = |world: &mut World, at: Entity, cube: Entity| {
        let mut animator = world.get::<Animator>(at).unwrap().clone();
        animator.advance(0.02);
        let (_, value) = animator.values().next().unwrap();
        world.insert(cube, *value.as_any().downcast_ref::<Transform>().unwrap());
        world.insert(at, animator);
    };
    // Watching another's (1), and its own (2).
    for me in [1, 2] {
        let (mut host, h_root, h_cube) = scene();
        let (mut guest, root, cube) = scene();
        guest.set_role(Role::Client { player: me });
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        reader.follow(&guest, root);
        let count = |world: &World| world.storage::<Animator>().map_or(0, |s| s.iter().count());
        let mut tick = 0;
        let mut step = |host: &mut World, guest: &mut World, heard: bool| {
            tick += 1;
            let state = writer.write(host, tick, 0.02).since(reader.has());
            if heard {
                let corrected = reader.read(guest, root, &state).unwrap();
                assert_eq!(guest.get::<Transform>(cube), host.get::<Transform>(h_cube), "tick {tick}, to the last digit");
                assert_eq!(count(guest), count(host), "tick {tick}");
                return (state.len(), corrected.components);
            }
            (state.len(), 0)
        };
        step(&mut host, &mut guest, true);
        let h_line = make(&mut host, h_root, h_cube, "1", 1.0);
        let (whole, _) = step(&mut host, &mut guest, true);
        assert!(whole > 21 * 7 * 4 && whole < 21 * 32 + 250, "its poses: {whole} bytes");
        let mut sizes = Vec::new();
        for i in 0..20 {
            play(&mut host, h_line, h_cube);
            sizes.push(step(&mut host, &mut guest, i % 3 != 1).0);
        }
        assert!(sizes[1..].iter().all(|&size| size < 16), "no more of it: {sizes:?}");
        // Something else moves it: then where it is is said, until the timeline has it again.
        play(&mut host, h_line, h_cube);
        host.insert(h_cube, Transform::from_translation(Vec3::Z));
        assert!(step(&mut host, &mut guest, true).0 > 16);
        play(&mut host, h_line, h_cube);
        step(&mut host, &mut guest, true);
        // Over: gone at the client's too, the cube left where it was.
        host.despawn(h_line);
        step(&mut host, &mut guest, true);
        assert_eq!(count(&guest), 0);
        if me == 1 {
            continue;
        }
        // Made here in the same tick: right as it is, and the same entity.
        make(&mut host, h_root, h_cube, "2", 2.0);
        let line = make(&mut guest, root, cube, "2", 2.0);
        assert_eq!(step(&mut host, &mut guest, true).1, 0, "nothing to put right");
        assert!(guest.contains(line));
        // One the host never made goes, and one of another tick is the host's instead.
        let wrong = make(&mut guest, root, cube, "3", 3.0);
        make(&mut host, h_root, h_cube, "4", 4.0);
        step(&mut host, &mut guest, true);
        assert!(!guest.contains(wrong));
        assert_eq!(count(&guest), 2);
    }
}

/// A field of each type a track may set, and one it may not.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize, Component)]
#[serde(default)]
struct Kinds {
    number: f64,
    #[serde(rename = "pair")]
    two: [f32; 2],
    maybe: Option<f32>,
    on: bool,
    count: u32,
    label: String,
}

/// Played, a component is what the scene's own reading of the file gives
/// with the animated fields replaced; what a track can't set is refused as
/// the scene loads, naming the field.
#[test]
fn a_track_sets_its_field_of_the_component_the_file_has() {
    register();
    let scene = |tracks: &[(&str, &str)]| {
        let mut text = "[[entity]]\nname = \"a\"\n[entity.Kinds]\ncount = 7\nlabel = \"kept\"\nnumber = 9\n".to_owned();
        for (field, value) in tracks {
            text += &format!("[[track]]\nentity = \"a\"\nfield = \"Kinds.{field}\"\nkeys = [{{ time = 0, value = {value} }}]\n");
        }
        load(&text)
    };
    let (_, data) = scene(&[("number", "0.5"), ("pair", "[1, 2]"), ("maybe", "3"), ("on", "true")]).unwrap();
    let (_, animator) = animator_of(&data);
    let (_, value) = animator.values().next().unwrap();
    let is = Kinds { number: 0.5, two: [1.0, 2.0], maybe: Some(3.0), on: true, count: 7, label: "kept".into() };
    assert_eq!(value.as_any().downcast_ref::<Kinds>(), Some(&is));

    for (field, value, why) in [
        ("two", "[1, 2]", "no such field"), // the file's name is `pair`
        ("label", "1", "isn't a field of numbers"),
        ("count", "1", "isn't a field of numbers"),
        ("pair", "[1, 2, 3]", "2 numbers, not 3 numbers"),
        ("on", "1", "true or false, not a number"),
    ] {
        let err = scene(&[(field, value)]).err().unwrap();
        assert!(err.contains(why) && err.contains(field) && err.contains("`a`"), "{field}: {err}");
    }
}

/// A component the file doesn't have, with a field that has no default: its
/// track's first key gives it.
#[test]
fn a_track_gives_a_field_the_component_needs() {
    register();
    let text = "[[entity]]\nname = \"a\"\n[[track]]\nentity = \"a\"\nfield = \"Glow.level\"\n\
                keys = [{ time = 0, value = 1 }, { time = 2, value = 3 }]\n";
    let (_, data) = load(text).unwrap();
    let a = data.entities().next().unwrap();
    let (_, animator) = animator_of(&data);
    assert_eq!(value_at::<Glow>(&animator, 1.0, a), Some(Glow { level: 2.0, color: [0.0; 3] }));
}

/// A scene's sounds: loaded with it, and started as its animation gets to them.
#[test]
fn sounds_are_loaded_and_started_as_they_are_gotten_to() {
    let scene = "[[animation]]\nname = \"open\"\nlength = 2\nloop = true\n\
                 [[sound]]\nanimation = \"open\"\ntime = 0\nclip = \"a.wav\"\n\
                 [[sound]]\nanimation = \"open\"\ntime = 1.5\nclip = \"b.wav\"\nbus = \"effects\"\npan = -1\n";
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::<SoundClip>::made_in_code(|_| {}));
    let (_, data) = PrefabImporter::load(&compile(scene).unwrap(), &cx).unwrap();
    let (_, mut animator) = animator_of(&data);
    assert_eq!(animator.sounds().iter().map(|s| s.clip.path()).collect::<Vec<_>>(), ["a.wav", "b.wav"]);
    let mut started = Vec::new();
    for step in 0..9 {
        animator.advance_through(0.5, |i, sound| started.push((step, i, sound.cue.bus.clone())));
    }
    let (master, effects) = ("master".to_owned(), "effects".to_owned());
    assert_eq!(started, [(0, 0, master.clone()), (3, 1, effects.clone()), (4, 0, master.clone()), (7, 1, effects), (8, 0, master)]);

    // Sought, it isn't heard; stopped, nothing is.
    started.clear();
    animator.control("open", TrackAction::Seek(1.75));
    animator.advance_through(0.1, |i, _| started.push((0, i, String::new())));
    animator.control("open", TrackAction::Stop);
    animator.advance_through(5.0, |i, _| started.push((0, i, String::new())));
    assert!(started.is_empty(), "{started:?}");

    let err = |sound: &str| compile(&format!("[[sound]]\n{sound}")).unwrap_err();
    assert!(err("time = -1\nclip = \"a.wav\"").contains("time"));
    assert!(err("time = 0\nclip = \"a.wav\"\npan = 2").contains("pan"));
    assert!(err("time = 0\nclip = \"a.wav\"\nvolume = 2").contains("volume"));
}

/// A scene's clips and keys while its animation goes on: what they lay on a character, and where they
/// have it; nothing once it's over.
#[test]
fn clips_are_laid_while_their_animation_goes_on() {
    register();
    let scene = "[[entity]]\nname = \"a\"\n[entity.Transform]\n\
                 [[animation]]\nname = \"wave\"\nlength = 4\nautoplay = false\n\
                 [[clip]]\nanimation = \"wave\"\nentity = \"a\"\nclip = \"p.glb#anim.Wave\"\ntime = 1\nlength = 2\nstart = 0.5\nfade_in = 1\n\
                 [[track]]\nanimation = \"wave\"\nentity = \"a\"\nfield = \"Transform\"\n\
                 keys = [{ time = 1, translation = [2, 0, 0], interpolation = \"linear\" }, { time = 3, translation = [4, 0, 0] }]\n\
                 [[track]]\nanimation = \"wave\"\nentity = \"a\"\nfield = \"Glow.level\"\nkeys = [{ time = 0, value = 0.25 }]\n";
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::<PoseClip>::made_in_code(|_| {}));
    let (_, data) = PrefabImporter::load(&compile(scene).unwrap(), &cx).unwrap();
    let a = data.entities().next().unwrap();
    let (_, mut animator) = animator_of(&data);
    let from = Transform::from_translation(Vec3::new(0.0, 0.0, 8.0));
    let now = |animator: &Animator| {
        let layers = animator.acting();
        let laid: Vec<_> = animator.laid(&layers).map(|(e, clip, at, weight)| (e == a, clip.clip.path().to_owned(), at, weight)).collect();
        let told: Vec<_> = animator.fields("Glow", &layers).map(|(_, name, value)| (name.to_owned(), value.as_slice()[0])).collect();
        (laid, told, animator.keyed(a, &layers, &from).map(|t| t.translation))
    };
    assert_eq!(now(&animator), (vec![], vec![], None), "not playing");
    animator.control("wave", TrackAction::Play);
    let level = vec![("level".to_owned(), 0.25)];
    animator.advance(0.5);
    // On its way from where it stood to the first key.
    assert_eq!(now(&animator), (vec![], level.clone(), Some(Vec3::new(1.0, 0.0, 4.0))));
    animator.advance(1.0);
    assert_eq!(now(&animator), (vec![(true, "p.glb#anim.Wave".into(), 1.0, 0.5)], level, Some(Vec3::new(2.5, 0.0, 0.0))));
    animator.advance(3.0);
    assert_eq!(now(&animator), (vec![], vec![], None), "over");

    let err = compile("[[entity]]\nname = \"a\"\n[[clip]]\nentity = \"b\"\nclip = \"p.glb#anim.Wave\"\ntime = 0\nlength = 1\n").unwrap_err();
    assert!(err.contains("`b`"), "{err}");
}
