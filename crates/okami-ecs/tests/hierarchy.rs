//! The entity hierarchy, world transforms, dynamic deltas and the
//! component registry (docs/design/scenes.md S6, S10, S11).

use okami_asset::Transform;
use okami_block::{Block, Child, In, Io, LateScope, Nothing, Out, Ports, Registrar, Workstream};
use okami_ecs::{
    Children, Component, ComponentError, ComponentRegistry, DatabaseDelta, Disabled, DynamicDelta, Ecs, Entity, Name, Parent,
    PropagateTransforms, Query, Spawn, Store, With, Without, World, WorldTransform,
};
use glam::Vec3;

fn children(world: &World, e: Entity) -> Vec<Entity> {
    world.get::<Children>(e).map(|c| c.iter().collect()).unwrap_or_default()
}

fn at(x: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, 0.0, 0.0))
}

fn world_x(world: &World, e: Entity) -> Option<f32> {
    world.get::<WorldTransform>(e).map(|w| w.matrix().w_axis.x)
}

// ---- the hierarchy ------------------------------------------------------------------

#[test]
fn the_world_keeps_children_in_step_with_parents() {
    let mut world = World::new();
    let [a, b, c] = [world.spawn(), world.spawn(), world.spawn()];
    assert!(world.insert(b, Parent::new(a)));
    assert!(world.insert(c, Parent::new(a)));
    assert_eq!(children(&world, a), [b, c], "in the order they got their parent");

    // Moving c under b.
    assert!(world.insert(c, Parent::new(b)));
    assert_eq!(children(&world, a), [b]);
    assert_eq!(children(&world, b), [c]);

    // Removing the parent makes a root; an empty Children goes away.
    assert_eq!(world.remove::<Parent>(c), Some(Parent::new(b)));
    assert!(world.get::<Children>(b).is_none());
}

#[test]
fn every_entity_without_a_parent_is_a_scene() {
    let mut world = World::new();
    let level = world.spawn();
    let room = world.spawn();
    let lamp = world.spawn();
    let other = world.spawn();
    world.insert(room, Parent::new(level));
    world.insert(lamp, Parent::new(room));
    // In index order: the ids come from the process's allocator, shared by
    // the tests running beside this one, so not necessarily spawn order.
    let sorted = |mut v: Vec<Entity>| {
        v.sort();
        v
    };
    assert_eq!(world.scenes().collect::<Vec<_>>(), sorted(vec![level, other]));
    assert_eq!([world.scene_of(lamp), world.scene_of(room), world.scene_of(level)], [level; 3]);
    assert_eq!(world.scene_of(other), other);
    world.remove::<Parent>(room);
    assert_eq!(world.scene_of(lamp), room, "moved out: a scene of its own");
    assert_eq!(world.scenes().collect::<Vec<_>>(), sorted(vec![level, room, other]));
}

#[test]
fn cycles_missing_parents_and_hand_made_children_are_refused() {
    let mut world = World::new();
    let [a, b, c] = [world.spawn(), world.spawn(), world.spawn()];
    world.insert(b, Parent::new(a));
    world.insert(c, Parent::new(b));
    assert!(!world.insert(a, Parent::new(c)), "a under its own grandchild");
    assert!(!world.insert(a, Parent::new(a)), "a under itself");
    assert!(world.get::<Parent>(a).is_none());

    let gone = world.spawn();
    world.despawn(gone);
    assert!(!world.insert(a, Parent::new(gone)));

    assert!(!world.insert(c, Children::default()), "the world keeps Children");
    assert!(world.remove::<Children>(a).is_none());
    assert_eq!(children(&world, a), [b]);
}

#[test]
fn despawning_takes_the_descendants() {
    let mut world = World::new();
    let [root, a, b, a1, other] = [world.spawn(), world.spawn(), world.spawn(), world.spawn(), world.spawn()];
    world.insert(a, Parent::new(root));
    world.insert(b, Parent::new(root));
    world.insert(a1, Parent::new(a));

    assert!(world.despawn(a));
    assert!(!world.contains(a1), "a's child went with it");
    assert_eq!(children(&world, root), [b], "and root no longer lists a");

    assert!(world.despawn(root));
    assert!(!world.contains(b));
    assert_eq!(world.len(), 1);
    assert!(world.contains(other));
}

/// Spawns a parent and a child in one step, the child's `Parent` naming
/// the parent's placeholder.
#[derive(Ports, Default)]
struct SpawnFamily {
    #[output]
    spawn: Out<Spawn>,
    #[output]
    parents: Out<Store<Parent>>,
    #[output]
    names: Out<Store<Name>>,
    done: bool,
}

#[okami_block::block]
impl Block for SpawnFamily {
    fn process(&mut self, io: &Io) {
        if std::mem::replace(&mut self.done, true) {
            return;
        }
        let mut spawn = io.write(self.spawn);
        let (parent, child) = (spawn.spawn(), spawn.spawn());
        io.write(self.parents).set(child, Parent::new(parent));
        let mut names = io.write(self.names);
        names.set(parent, Name::new("parent"));
        names.set(child, Name::new("child"));
    }
}

#[test]
fn a_parent_spawned_the_same_step_resolves() {
    let ecs = Ecs::new();
    let mut ws = Workstream::build(okami_ecs::phased(&ecs, Nothing, SpawnFamily::default(), Nothing)).unwrap();
    ws.step();
    let world = ecs.world();
    assert_eq!(world.dropped(), 0);
    let named = |name: &str| world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == name).unwrap().0;
    let (parent, child) = (named("parent"), named("child"));
    assert_eq!(world.get::<Parent>(child), Some(&Parent::new(parent)));
    assert_eq!(children(&world, parent), [child]);
}

#[test]
fn a_delta_carries_the_hierarchy_to_another_world() {
    type Tree = (Parent, Transform);
    let mut sender = World::new();
    let [a, b] = [sender.spawn(), sender.spawn()];
    sender.insert(a, at(1.0));
    sender.insert(b, Parent::new(a));
    let mut delta = DatabaseDelta::<Tree>::new();
    sender.collect(&mut delta);

    let mut receiver = World::new();
    let own = receiver.spawn();
    receiver.apply_delta(&mut delta);
    assert!(receiver.contains(a) && receiver.contains(b), "the sender's ids, held here");
    assert_eq!(receiver.get::<Parent>(b), Some(&Parent::new(a)));
    assert_eq!(children(&receiver, a), [b], "and Children rebuilt");
    assert!(![a, b].contains(&own), "one allocator: no world reuses another's ids");

    // The sender despawns: the receiver follows, and only the sender frees the id.
    sender.despawn(a);
    sender.collect(&mut delta);
    receiver.apply_delta(&mut delta);
    assert!(!receiver.contains(a) && !receiver.contains(b));
    assert_eq!(receiver.len(), 1);
}

// ---- world transforms ---------------------------------------------------------------

/// The game's work and `PropagateTransforms`, side by side in Parallel.
struct WithPropagate<W> {
    work: Option<W>,
    main: Child<W>,
    propagate_transforms: Child<PropagateTransforms>,
}

impl<W: Block> Ports for WithPropagate<W> {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}
}

#[okami_block::block]
impl<W: Block> Block for WithPropagate<W> {
    fn register(&mut self, r: &mut Registrar) {
        let Some(work) = self.work.take() else { return };
        self.main = r.child("main", work);
        self.propagate_transforms =
            r.late_child("propagate transforms", PropagateTransforms::default(), LateScope::Parallel);
    }
}

/// A workstream that runs `PropagateTransforms` (and `work`) each step.
fn propagating<W: Block>(ecs: &Ecs, work: W) -> Workstream {
    let parallel = WithPropagate { work: Some(work), main: Child::default(), propagate_transforms: Child::default() };
    Workstream::build(okami_ecs::phased(ecs, Nothing, parallel, Nothing)).unwrap()
}

#[test]
fn world_transforms_compose_down_the_hierarchy() {
    let ecs = Ecs::new();
    let [root, group, leaf, loose] = {
        let mut world = ecs.world_mut();
        let [root, group, leaf, loose] = [world.spawn(), world.spawn(), world.spawn(), world.spawn()];
        world.insert(root, at(1.0).with_uniform_scale(2.0));
        world.insert(group, Parent::new(root)); // no Transform: follows root
        world.insert(leaf, Parent::new(group));
        world.insert(leaf, at(3.0));
        world.insert(loose, at(5.0));
        [root, group, leaf, loose]
    };
    let mut ws = propagating(&ecs, Nothing);
    ws.step();
    {
        let world = ecs.world();
        assert_eq!(world_x(&world, root), Some(1.0));
        assert_eq!(world_x(&world, group), Some(1.0));
        assert_eq!(world_x(&world, leaf), Some(7.0), "1 + 2 × 3: the parent's scale applies");
        assert_eq!(world_x(&world, loose), Some(5.0));
    }

    // Unparented and untransformed: no world transform any more.
    ecs.world_mut().remove::<Parent>(group);
    ws.step();
    let world = ecs.world();
    assert!(world.get::<WorldTransform>(group).is_none());
    assert_eq!(world_x(&world, leaf), Some(3.0));
}

#[test]
fn only_changed_world_transforms_are_written() {
    let ecs = Ecs::new();
    let [a, b] = {
        let mut world = ecs.world_mut();
        let [a, b] = [world.spawn(), world.spawn()];
        world.insert(a, at(1.0));
        world.insert(b, at(2.0));
        [a, b]
    };
    let mut ws = propagating(&ecs, Nothing);
    let mut delta = DatabaseDelta::<(WorldTransform,)>::new();
    ws.step();
    ecs.world_mut().collect(&mut delta); // the first: everything
    assert_eq!(delta.changes::<WorldTransform>().unwrap().len(), 2);

    ws.step();
    ecs.world_mut().collect(&mut delta);
    assert!(delta.is_empty(), "nothing moved, nothing written");

    ecs.world_mut().insert(a, at(4.0));
    ws.step();
    ecs.world_mut().collect(&mut delta);
    let changes: Vec<_> = delta.changes::<WorldTransform>().unwrap().iter().map(|(e, _)| e).collect();
    assert_eq!(changes, [a]);
    let _ = b;
}

/// Moves every root one unit along x each step.
#[derive(Ports, Default)]
struct Slide {
    #[input]
    roots: In<Query<(Transform, Without<Parent>)>>,
    #[output]
    moved: Out<Store<Transform>>,
}

#[okami_block::block]
impl Block for Slide {
    fn process(&mut self, io: &Io) {
        let roots = io.read(self.roots);
        let mut moved = io.write(self.moved);
        for (e, (t, ())) in roots.view().iter() {
            moved.set(e, t.with_translation(t.translation + Vec3::X));
        }
    }
}

#[test]
fn propagate_follows_the_game_in_the_same_step() {
    let ecs = Ecs::new();
    let (root, child) = {
        let mut world = ecs.world_mut();
        let (root, child) = (world.spawn(), world.spawn());
        world.insert(root, at(0.0));
        world.insert(child, Parent::new(root));
        world.insert(child, at(10.0));
        (root, child)
    };
    let mut ws = propagating(&ecs, Slide::default());
    ws.step();
    ws.step();
    let world = ecs.world();
    assert_eq!(world.get::<Transform>(root).unwrap().translation.x, 2.0);
    assert_eq!(world_x(&world, root), Some(2.0), "from this step's transform, not the last");
    assert_eq!(world_x(&world, child), Some(12.0), "and its children with it");
}

/// Spawns one entity, under `parent`, at x = 3 (once).
#[derive(Ports)]
struct SpawnUnder {
    parent: Option<Entity>,
    #[output]
    spawn: Out<okami_ecs::Spawn>,
    #[output]
    parents: Out<Store<Parent>>,
    #[output]
    transforms: Out<Store<Transform>>,
}

#[okami_block::block]
impl Block for SpawnUnder {
    fn process(&mut self, io: &Io) {
        let Some(parent) = self.parent.take() else { return };
        let e = io.write(self.spawn).spawn();
        io.write(self.parents).set(e, Parent::new(parent));
        io.write(self.transforms).set(e, at(3.0));
    }
}

#[test]
fn something_spawned_is_placed_the_step_it_appears() {
    let ecs = Ecs::new();
    let root = {
        let mut world = ecs.world_mut();
        let root = world.spawn();
        world.insert(root, at(1.0).with_uniform_scale(2.0));
        root
    };
    let spawner =
        SpawnUnder { parent: Some(root), spawn: Out::default(), parents: Out::default(), transforms: Out::default() };
    let mut ws = propagating(&ecs, spawner);
    ws.step();
    let world = ecs.world();
    let spawned = world.storage::<Parent>().unwrap().entities()[0];
    assert_eq!(world_x(&world, root), Some(1.0), "placed too: it had no world transform");
    assert_eq!(world_x(&world, spawned), Some(7.0), "not at the origin until PropagateTransforms gets to it");
}

// ---- dynamic deltas and the registry --------------------------------------------------

#[test]
fn a_dynamic_delta_spawns_fresh_instances() {
    let mut scene = DynamicDelta::new();
    let (ring, cube) = (scene.spawn(), scene.spawn());
    scene.set(ring, Name::new("ring"));
    scene.set(cube, Name::new("cube"));
    scene.set(cube, Parent::new(ring));
    scene.set(cube, at(3.0));
    assert_eq!(scene.len(), 2);
    assert_eq!(scene.get::<Name>(cube), Some(&Name::new("cube")));

    let mut world = World::new();
    let first = scene.spawn_into(&mut world);
    let second = scene.spawn_into(&mut world);
    assert_eq!(world.len(), 4);
    assert_ne!(first, second);
    for instance in [&first, &second] {
        assert_eq!(world.get::<Parent>(instance[1]), Some(&Parent::new(instance[0])), "each its own parent");
        assert_eq!(world.get::<Name>(instance[0]).map(Name::as_str), Some("ring"));
    }
    assert_eq!(children(&world, first[0]), [first[1]]);
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Spin {
    speed: f32,
}
impl Component for Spin {}

#[test]
fn registered_types_are_read_by_name() {
    let mut registry = ComponentRegistry::with_builtins();
    registry.add::<Spin>("Spin").unwrap();
    registry.add::<Spin>("Spin").unwrap(); // again: no change
    assert_eq!(registry.names(), ["Client", "Disabled", "Hidden", "PlayedBy", "PrefabInstance", "Server", "Spin", "Tags", "Transform"]);
    assert_eq!(registry.name_of::<Spin>(), Some("Spin"));

    let file: toml::Table = toml::from_str("[Spin]\nspeed = 2.0\n[Transform]\ntranslation = [1.0, 2.0, 3.0]").unwrap();
    let mut delta = DynamicDelta::new();
    let e = delta.spawn();
    for (name, value) in file {
        registry.set(&mut delta, e, &name, value).unwrap();
    }
    assert_eq!(delta.get::<Spin>(e), Some(&Spin { speed: 2.0 }));
    assert_eq!(delta.get::<Transform>(e).unwrap().translation, Vec3::new(1.0, 2.0, 3.0));

    let value = |s: &str| toml::from_str::<toml::Table>(s).unwrap().into();
    assert_eq!(
        registry.set(&mut delta, e, "Spinn", value("speed = 1.0")),
        Err(ComponentError::Unknown("Spinn".into()))
    );
    let invalid = registry.set(&mut delta, e, "Spin", value("sped = 1.0")).unwrap_err();
    assert!(
        matches!(&invalid, ComponentError::Invalid { name, message } if name == "Spin" && message.contains("sped")),
        "{invalid}"
    );
    assert!(matches!(registry.add::<Name>("Spin"), Err(ComponentError::NameTaken { .. })));

    assert!(ComponentRegistry::global().read().unwrap().contains("Transform"), "the global one has the builtins");
}

// ---- per scene (docs/design/scene-forest.md step 4) ---------------------------------

/// A query's matches grouped by scene, and one scene's alone.
#[test]
fn a_querys_matches_by_scene() {
    let ecs = Ecs::new();
    let (a, b, a_child, b_child, a_grandchild) = {
        let mut world = ecs.world_mut();
        let [a, b, ac, bc, ag] = [world.spawn(), world.spawn(), world.spawn(), world.spawn(), world.spawn()];
        for (e, x) in [(a, 0.0), (b, 1.0), (ac, 2.0), (bc, 3.0), (ag, 4.0)] {
            world.insert(e, at(x));
        }
        world.insert(ac, Parent::new(a));
        world.insert(bc, Parent::new(b));
        world.insert(ag, Parent::new(ac));
        (a, b, ac, bc, ag)
    };
    let mut query = Query::<(Transform,)>::default();
    query.refresh_from(&ecs);
    let view = query.view();
    assert_eq!(view.scene_of(a_grandchild), a);
    let grouped: Vec<(Entity, Vec<Entity>)> =
        view.by_scene().into_iter().map(|(s, m)| (s, m.into_iter().map(|(e, _)| e).collect())).collect();
    assert_eq!(grouped, [(a, vec![a, a_child, a_grandchild]), (b, vec![b, b_child])], "each scene's, in order");
    let in_b: Vec<Entity> = view.in_scene(b).map(|(e, _)| e).collect();
    assert_eq!(in_b, [b, b_child]);
}

/// Numbers that look random, the same every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % sides
    }
}

/// One change of any kind to one of `entities`.
fn change_something(world: &mut World, entities: &mut Vec<Entity>, dice: &mut Dice) {
    let pick = |dice: &mut Dice, entities: &[Entity]| entities[dice.roll(entities.len())];
    if entities.len() < 30 {
        entities.push(world.spawn());
    }
    let (e, other) = (pick(dice, entities), pick(dice, entities));
    match dice.roll(9) {
        0..=2 => drop(world.insert(e, at(dice.roll(50) as f32))),
        3 => drop(world.remove::<Transform>(e)),
        4 | 5 => drop(world.insert(e, Parent::new(other))),
        6 => drop(world.remove::<Parent>(e)),
        7 if dice.roll(3) == 0 => drop(world.despawn(e)),
        7 => drop(world.insert(e, Disabled {})),
        _ => drop(world.remove::<Disabled>(e)),
    }
    entities.retain(|&e| world.contains(e));
}

#[test]
fn what_moved_ends_up_where_going_through_everything_puts_it() {
    let ecs = Ecs::new();
    let mut ws = propagating(&ecs, Slide::default());
    let (mut entities, mut dice) = (Vec::new(), Dice(7));
    for round in 0..600 {
        for _ in 0..dice.roll(4) {
            change_something(&mut ecs.world_mut(), &mut entities, &mut dice);
        }
        ws.step();
        let mut world = ecs.world_mut();
        let placed = |world: &World| entities.iter().map(|&e| world.get::<WorldTransform>(e).copied()).collect::<Vec<_>>();
        let now = placed(&world);
        okami_ecs::propagate_transforms(&mut world);
        assert_eq!(now, placed(&world), "round {round}");
    }
}

#[test]
fn a_query_kept_lists_what_a_new_one_does() {
    fn same<Q: okami_ecs::QueryData>(kept: &mut Query<Q>, ecs: &Ecs, round: usize) {
        kept.refresh_from(ecs);
        let mut new = Query::<Q>::default();
        new.refresh_from(ecs);
        assert_eq!(kept.entities(), new.entities(), "round {round}");
    }
    let ecs = Ecs::new();
    let (mut entities, mut dice) = (Vec::new(), Dice(3));
    let (mut transforms, mut roots, mut free, mut all) = <(
        Query<(Transform,)>,
        Query<(Transform, Without<Parent>)>,
        Query<(Without<Transform>, Option<Parent>)>,
        Query<okami_ecs::EvenDisabled<(Transform, With<Parent>)>>,
    )>::default();
    for round in 0..3000 {
        change_something(&mut ecs.world_mut(), &mut entities, &mut dice);
        if dice.roll(10) == 0 {
            let excluded: Vec<Entity> = entities.iter().copied().filter(|_| dice.roll(4) == 0).collect();
            ecs.world_mut().exclude_scenes(excluded);
        }
        same(&mut transforms, &ecs, round);
        same(&mut roots, &ecs, round);
        same(&mut free, &ecs, round);
        same(&mut all, &ecs, round);
    }
}
