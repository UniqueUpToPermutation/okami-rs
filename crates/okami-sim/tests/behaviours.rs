//! Behaviours run by the sim (docs/design/behaviours.md): `RunBehaviours`
//! sends `start` and `tick`, runs waves of signals until none is left, and
//! applies what they did at the end of the step.

use std::sync::Arc;

use okami_block::Workstream;
use okami_ecs::{Behaviour, Component, ComponentRegistry, Ecs, Entity, Name, PrefabBackend, PrefabImporter, PrefabParams, Role};
use okami_sim::{SimParallel, SimSettings};
use okami_visual::{
    Transform,
    okami_asset::{
        ContentPort, Registry,
        import::{Importer, LoadContext},
    },
};

/// A level a behaviour sets: a component other than a transform.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize, Component)]
struct Level {
    value: f32,
}

/// - `spinner` follows the scene's time (x = 2 × time), every tick.
/// - `button`, on start, says `press` (3) to `lamp`; `lamp` sets its level
///   to it, counts, and says `lit` to its children; `bulb` grows and says
///   `done` to its parent; `lamp` then plays `bob` (`button` rising).
///   Four waves, one step.
/// - `pinger` pings itself forever: cut off, the rest unharmed; its count
///   goes on from the ping before (a variable changes at once).
const SCENE: &str = r#"
[[entity]]
name = "spinner"
[entity.Transform]
[entity.Behaviour]
graph = "spin"

[[entity]]
name = "button"
[entity.Transform]
[entity.Behaviour]
graph = "button"

[[entity]]
name = "lamp"
[entity.Level]
value = 0
[entity.Behaviour]
graph = "lamp"

[[entity]]
name = "bulb"
parent = "lamp"
[entity.Transform]
[entity.Behaviour]
graph = "bulb"

[[entity]]
name = "pinger"
[entity.Behaviour]
graph = "ping"

[[animation]]
name = "bob"
autoplay = false

[[track]]
animation = "bob"
entity = "button"
field = "Transform"
keys = [{ time = 0, translation = [0, 0, 0], interpolation = "linear" }, { time = 10, translation = [0, 10, 0] }]

[behaviours.spin.nodes]
tick = { op = "on_tick", then = "move" }
move = { op = "set", component = "Transform", field = "translation", value = { op = "vec3", x = { op = "mul", a = "tick.time", b = 2 }, y = 0, z = 0 } }

[behaviours.button.nodes]
start = { op = "on_start", then = "press" }
press = { op = "send", signal = "press", to = { op = "entity", name = "lamp" }, value = 3 }

[behaviours.lamp.variables]
presses = 0
[behaviours.lamp.nodes]
pressed = { op = "on", signal = "press", then = ["level", "count", "tell"] }
level = { op = "set", component = "Level", field = "value", value = "pressed.value" }
count = { op = "set_var", var = "presses", value = { op = "add", a = "presses", b = 1 } }
tell = { op = "send", signal = "lit", to = "children" }
done = { op = "on", signal = "done", then = "bob" }
bob = { op = "play", animation = "bob" }

[behaviours.bulb.nodes]
lit = { op = "on", signal = "lit", then = ["grow", "done"] }
grow = { op = "set", component = "Transform", field = "scale", value = 2 }
done = { op = "send", signal = "done", to = "parent" }

[behaviours.ping.variables]
n = 0
[behaviours.ping.nodes]
start = { op = "on_start", then = "ping" }
again = { op = "on", signal = "ping", then = ["count", "ping"] }
count = { op = "set_var", var = "n", value = { op = "add", a = "n", b = 1 } }
ping = { op = "send", signal = "ping", to = "self" }
"#;

fn load(text: &str) -> Result<(okami_ecs::Prefab, okami_ecs::DynamicDelta), String> {
    ComponentRegistry::global().write().unwrap().add::<Level>("Level").unwrap();
    ComponentRegistry::global().write().unwrap().add::<okami_sim::Collider>("Collider").unwrap();
    ComponentRegistry::global().write().unwrap().add::<okami_sim::NavGraph>("NavGraph").unwrap();
    ComponentRegistry::global().write().unwrap().add::<okami_sim::KinematicBody>("KinematicBody").unwrap();
    ComponentRegistry::global().write().unwrap().add::<okami_sim::NavNode>("NavNode").unwrap();
    ComponentRegistry::global().write().unwrap().add::<okami_visual::Camera>("Camera").unwrap();
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::<okami_visual::okami_asset::Mesh>::made_in_code(|_| {}));
    let compiled = PrefabImporter::compile(text.as_bytes(), &PrefabParams::default()).map_err(|e| e.to_string())?;
    PrefabImporter::load(&compiled, &cx).map_err(|e| e.to_string())
}

fn sim(ecs: &Ecs) -> Workstream {
    sim_of(ecs, SCENE)
}

fn sim_of(ecs: &Ecs, text: &str) -> Workstream {
    sim_with(ecs, text, SimParallel::default())
}

fn sim_with(ecs: &Ecs, text: &str, parallel: SimParallel) -> Workstream {
    let (front, data) = load(text).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:behaviours", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    okami_sim::workstream_with_parallel(&settings, ecs, parallel.with_scene(Some(scene))).unwrap()
}

fn named(ecs: &Ecs, name: &str) -> Entity {
    let world = ecs.world();
    world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == name).map(|(e, _)| e).unwrap()
}

#[test]
fn signals_run_in_waves_and_land_at_the_end_of_the_step() {
    let ecs = Ecs::new();
    let mut ws = sim(&ecs);
    // Step 1 makes the instance; step 2 (time 0.5) its behaviours start.
    ws.step();
    ws.step();
    let (spinner, button, lamp, bulb, pinger) =
        (named(&ecs, "spinner"), named(&ecs, "button"), named(&ecs, "lamp"), named(&ecs, "bulb"), named(&ecs, "pinger"));
    {
        let world = ecs.world();
        assert_eq!(world.get::<Transform>(spinner).unwrap().translation.x, 1.0, "tick: 2 × 0.5");
        assert_eq!(world.get::<Level>(lamp), Some(&Level { value: 3.0 }), "press → lamp, wave 2");
        assert_eq!(world.get::<Transform>(bulb).unwrap().scale.x, 2.0, "lit → bulb, wave 3");
        assert_eq!(world.get::<Behaviour>(lamp).unwrap().variable(0, 0), okami_behaviour::Value::Number(1.0));
        // Pinged MAX_WAVES − 1 times, each counting on from the last.
        assert_eq!(world.get::<Behaviour>(pinger).unwrap().variable(0, 0), okami_behaviour::Value::Number(63.0));
        assert_eq!(world.get::<Transform>(button).unwrap().translation.y, 0.0, "bob starts from 0");
    }
    // Step 3: spinner on; nothing pressed again (start is once); bob plays.
    ws.step();
    let world = ecs.world();
    assert_eq!(world.get::<Transform>(spinner).unwrap().translation.x, 2.0);
    assert_eq!(world.get::<Behaviour>(lamp).unwrap().variable(0, 0), okami_behaviour::Value::Number(1.0));
    assert_eq!(world.get::<Transform>(button).unwrap().translation.y, 0.5, "done → lamp plays bob, wave 4");
    assert_eq!(world.get::<Transform>(bulb).unwrap().scale.x, 2.0, "kept");
}

#[test]
fn mistakes_in_a_scenes_behaviours_fail_its_load() {
    let base = "[[entity]]\nname = \"a\"\n[entity.Behaviour]\ngraph = \"b\"\n";
    let err = |extra: &str| load(&format!("{base}{extra}")).unwrap_err();
    assert!(err("").contains("no behaviour is named `b`"), "{}", err(""));
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"s\" }\ns = { op = \"send\", signal = \"x\", to = { op = \"entity\", name = \"zed\" } }");
    assert!(e.contains("no entity is named `zed`"), "{e}");
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"p\" }\np = { op = \"play\", animation = \"dance\" }");
    assert!(e.contains("no animation is named `dance`"), "{e}");
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"f\" }\nf = { op = \"fire\", machine = \"door\", trigger = \"open\" }");
    assert!(e.contains("no state machine is named `door`"), "{e}");
    let asks = |machine: &str, state: &str| {
        err(&format!(
            "[[machine]]\nname = \"m\"\ninitial = \"idle\"\n[[state]]\nmachine = \"m\"\nname = \"idle\"\n\
             [behaviours.b.nodes]\ns = {{ op = \"in_state\", machine = \"{machine}\", state = \"{state}\" }}"
        ))
    };
    let e = asks("door", "idle");
    assert!(e.contains("no state machine is named `door`"), "{e}");
    let e = asks("m", "busy");
    assert!(e.contains("`m` has no state `busy`"), "{e}");
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"s\" }\ns = { op = \"set\", component = \"Glow\", field = \"x\", value = 1 }");
    assert!(e.contains("no component type is registered as `Glow`"), "{e}");
    let e = err("[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"s\" }\ns = { op = \"sequence\", then = \"s\" }");
    assert!(e.contains("comes back"), "{e}");
    let e = load("[[entity]]\nname = \"a\"\n[entity.Behaviour]\ngraph = 3\n").unwrap_err();
    assert!(e.contains("has `graph`"), "{e}");
    // An entity's own starting values: the graph's variables, of their kind.
    let graph = "[behaviours.b.variables]\nn = 0\n[behaviours.b.nodes]\nt = { op = \"on_tick\" }\n";
    let with = |entity: &str| load(&format!("[[entity]]\nname = \"a\"\n[entity.Behaviour]\n{entity}\n{graph}"));
    assert!(with("graph = \"b\"\nn = 4").is_ok());
    assert!(with("run = [{ graph = \"b\", n = 2 }, { graph = \"b\" }]").is_ok());
    assert!(with("").is_ok(), "no behaviours yet");
    let e = with("graph = \"b\"\nm = 4").unwrap_err();
    assert!(e.contains("no variable `m`"), "{e}");
    let e = with("run = [{ graph = \"b\", n = true }]").unwrap_err();
    assert!(e.contains("`n` is a number"), "{e}");
    let e = with("run = [{ graph = \"zed\" }]").unwrap_err();
    assert!(e.contains("no behaviour is named `zed`"), "{e}");
    let e = with("run = [\"b\"]").unwrap_err();
    assert!(e.contains("{ graph"), "{e}");
}

/// One entity running the same graph twice, the first starting from its
/// own value of `by`: each counts with its own variables.
#[test]
fn an_entity_runs_several_behaviours_each_its_own_variables() {
    let text = r#"
[[entity]]
name = "counter"
[entity.Behaviour]
run = [{ graph = "count", by = 2 }, { graph = "count" }]

[behaviours.count.variables]
n = 0
by = 1
[behaviours.count.nodes]
tick = { op = "on_tick", then = "add" }
add = { op = "set_var", var = "n", value = { op = "add", a = "n", b = "by" } }
"#;
    let ecs = Ecs::new();
    let mut ws = sim_of(&ecs, text);
    // Step 1 makes the instance; steps 2 and 3 tick.
    ws.step();
    ws.step();
    ws.step();
    let counter = named(&ecs, "counter");
    let world = ecs.world();
    let b = world.get::<Behaviour>(counter).unwrap();
    assert_eq!(b.len(), 2);
    // Variables in name order: by, n.
    assert_eq!((b.variable(0, 0), b.variable(0, 1)), (okami_behaviour::Value::Number(2.0), okami_behaviour::Value::Number(4.0)));
    assert_eq!((b.variable(1, 0), b.variable(1, 1)), (okami_behaviour::Value::Number(1.0), okami_behaviour::Value::Number(2.0)));
}

/// A state machine as what a behaviour remembers: it counts a tick only in
/// `ready`, which it then leaves; a transition under way counts as where
/// it's going.
#[test]
fn a_behaviour_asks_its_scenes_state_machine() {
    let text = r#"
[[entity]]
name = "counter"
[entity.Transform]
[entity.Behaviour]
graph = "count"

[[machine]]
name = "gate"
initial = "ready"
[[state]]
machine = "gate"
name = "ready"
[[state]]
machine = "gate"
name = "waiting"
[[transition]]
machine = "gate"
from = "ready"
to = "waiting"
trigger = "wait"
duration = 100.0

[behaviours.count.variables]
n = 0
[behaviours.count.nodes]
tick = { op = "on_tick", then = "free" }
free = { op = "branch", if = { op = "in_state", machine = "gate", state = "ready" }, then = "add" }
add = { op = "set_var", var = "n", value = { op = "add", a = "n", b = 1 }, then = "wait" }
wait = { op = "fire", machine = "gate", trigger = "wait" }
"#;
    let ecs = Ecs::new();
    let mut ws = sim_of(&ecs, text);
    for _ in 0..6 {
        ws.step();
    }
    let counter = named(&ecs, "counter");
    let n = ecs.world().get::<Behaviour>(counter).unwrap().variable(0, 0);
    assert_eq!(n, okami_behaviour::Value::Number(1.0), "once, then it waits");
}

/// Places two instances of [`DOOR`] on its first step: one at x = -1, one
/// at x = 1.
#[derive(okami_block::Ports, Default)]
struct TwoDoors {
    #[output]
    instantiate: okami_block::Out<okami_ecs::Instantiate>,
    #[output]
    transforms: okami_block::Out<okami_ecs::Store<Transform>>,
    #[state]
    scene: Option<okami_visual::okami_asset::Resource<okami_ecs::Prefab>>,
}

#[okami_block::block]
impl okami_block::Block for TwoDoors {
    fn process(&mut self, io: &okami_block::Io) {
        let Some(scene) = self.scene.take() else {
            return;
        };
        for x in [-1.0, 1.0] {
            let instance = io.write(self.instantiate).instantiate(&scene, None);
            io.write(self.transforms).set(instance, Transform::from_translation(glam::Vec3::new(x, 0.0, 0.0)));
        }
    }
}

/// A door that, on start, plays its `spin` if its instance is right of the
/// middle: both instances run the same behaviour, only one plays.
const DOOR: &str = r#"
[[entity]]
name = "door"
[entity.Transform]
[entity.Behaviour]
graph = "door"

[[animation]]
name = "spin"
autoplay = false

[[track]]
animation = "spin"
entity = "door"
field = "Transform"
keys = [{ time = 0, rotation_degrees = [0, 0, 0], interpolation = "linear" }, { time = 1, rotation_degrees = [0, 90, 0] }]

[behaviours.door.nodes]
start = { op = "on_start", then = "check" }
check = { op = "branch", if = { op = "gt", a = { op = "x", of = { op = "get", component = "Transform", field = "translation" } }, b = 0 }, then = "spin" }
spin  = { op = "play", animation = "spin" }
"#;

#[test]
fn instances_of_a_scene_play_their_own_animations() {
    let ecs = Ecs::new();
    let (front, data) = load(DOOR).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:door", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    let parallel = SimParallel::default().with_game([okami_sim::GameBlock::new("two doors", TwoDoors { scene: Some(scene), ..TwoDoors::default() })]);
    let mut ws = okami_sim::workstream_with_parallel(&settings, &ecs, parallel).unwrap();
    // Step 1 places them; step 2 their behaviours start (right plays from
    // 0); step 3 it has turned half a second's worth.
    for _ in 0..3 {
        ws.step();
    }
    let world = ecs.world();
    let doors: Vec<Entity> = world.storage::<Name>().unwrap().iter().filter(|(_, n)| n.as_str() == "door").map(|(e, _)| e).collect();
    assert_eq!(doors.len(), 2);
    // Each door is the entity placing it: it turns where it was placed.
    let side = |door: Entity| world.get::<Transform>(door).unwrap().translation.x;
    assert_eq!(doors.iter().map(|&d| side(d).abs()).collect::<Vec<_>>(), [1.0, 1.0]);
    let turned = |door: Entity| world.get::<Transform>(door).unwrap().rotation.angle_between(glam::Quat::IDENTITY).to_degrees();
    for door in doors {
        if side(door) > 0.0 {
            assert!((turned(door) - 45.0).abs() < 0.1, "the right door spins: {}", turned(door));
        } else {
            assert!(turned(door) < 1e-3, "the left door doesn't: {}", turned(door));
        }
    }
}

/// A game's signals, as it defines them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, okami_behaviour::BehaviourEnum)]
enum GameSignal {
    Look,
}

/// How `glide` turns what it moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, okami_behaviour::BehaviourEnum)]
enum Turn {
    Keep,
    QuarterOver,
}

/// A game's block signalling a behaviour: `look` to the asker, once, on
/// the fourth step, from above x = 1.
#[derive(okami_block::Ports, Default)]
struct Looker {
    #[outbox(requests = okami_sim::SIGNALS)]
    press: okami_block::Outbox<okami_sim::SignalMail>,
    #[input]
    names: okami_block::In<okami_ecs::Query<(Name,)>>,
    #[state]
    step: u32,
}

#[okami_block::block]
impl okami_block::Block for Looker {
    fn process(&mut self, io: &okami_block::Io) {
        self.step += 1;
        if self.step != 4 {
            return;
        }
        let names = io.read(self.names);
        let Some((asker, _)) = names.view().iter().find(|(_, (n,))| n.as_str() == "asker") else {
            return;
        };
        let value = okami_behaviour::Value::Vec3(okami_visual::glam::Vec3::new(1.0, 5.0, 0.0));
        io.send(self.press, okami_sim::SignalMail::to(asker, GameSignal::Look, value, asker));
    }
}

/// How far a glide is, told by its timeline: each quarter passed so far.
#[derive(Clone, Debug, PartialEq)]
struct Passed(Vec<u32>);

impl okami_ecs::Component for Passed {}

/// A game's own blocks: `above` (pure, a path of one place) and `glide` (a
/// timeline, giving the walker a component at each quarter). The asker
/// casts a ray, sends where it hit to the walker (inside a pushed and turned
/// parent), which glides there by a timeline in the scene's root, and once
/// it's over, goes on: it answers who asked.
#[test]
fn raycast_a_games_blocks_and_a_timeline_waited_for() {
    use okami_behaviour::catalogue::{OpInfo, choice, data};
    use okami_sim::{BehaviourBlocks, NewTimeline};
    use okami_visual::glam::{Quat, Vec3};
    static ABOVE: OpInfo = OpInfo::pure("above", &[data("of")], &["value"], "A path to a unit above `of`.");
    static GLIDE: OpInfo =
        OpInfo::timeline("glide", &[data("in"), data("to"), data("time"), choice::<Turn>("turn")], "Glide to `to`.");
    let text = r#"
[[entity]]
name = "floor"
[entity.Transform]
translation = [0.0, -0.5, 0.0]
[entity.Collider]
shape = { box = { size = [10.0, 1.0, 10.0] } }

[[entity]]
name = "asker"
[entity.Transform]
[entity.Behaviour]
graph = "ask"

[[entity]]
name = "pushed"
[entity.Tags]
holder = true
[entity.Transform]
translation = [3.0, 0.0, 0.0]
rotation_degrees = [0.0, 90.0, 0.0]

[[entity]]
name = "walker"
parent = "pushed"
[entity.Tags]
player = true
[entity.Transform]
scale = [2.0, 2.0, 2.0]
[entity.Behaviour]
graph = "walk"

[behaviours.ask.variables]
answered = false
[behaviours.ask.nodes]
look = { op = "on", signal = "look", then = "hit" }
ray = { op = "raycast", origin = "look.value", direction = [0.0, -2.0, 0.0] }
hit = { op = "branch", if = "ray.hit", then = "go" }
go = { op = "send", signal = "go", to = { op = "child", of = { op = "child", of = { op = "parent" }, tag = "holder" }, tag = "player" }, value = "ray.point" }
back = { op = "on", signal = "arrived", then = "done" }
done = { op = "set_var", var = "answered", value = true }

[behaviours.walk.nodes]
go = { op = "on", signal = "go", then = "glide" }
glide = { op = "glide", in = { op = "parent", of = { op = "parent" } }, to = { op = "above", of = "go.value" }, time = 1.0, turn = "quarter_over", then = "tell" }
tell = { op = "send", signal = "arrived", to = "go.from" }
"#;
    let mut blocks = BehaviourBlocks::default();
    blocks
        .add_value(&ABOVE, |_, args| {
            vec![args.vec3("of").map_or(okami_behaviour::Value::None, |v| okami_behaviour::Value::Points([v + Vec3::Y].into()))]
        })
        .unwrap();
    blocks
        .add_timeline(&GLIDE, |cx, args| {
            let (within, time) = (args.entity("in")?, args.number("time")?);
            let to = *args.points("to")?.last()?;
            let (_, turned, from) = cx.world(cx.me())?.to_scale_rotation_translation();
            let end = match args.choice("turn")? {
                Turn::Keep => turned,
                Turn::QuarterOver => Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            };
            let poses = vec![(0.0, from, turned), (time, to, end)];
            let passed = |n: u32| Passed((1..=n).collect());
            // In any order: by time.
            let timeline = NewTimeline::new(cx.me(), within, poses);
            Some([4, 1, 3, 2].into_iter().fold(timeline, |t, n| t.set(time * n as f32 / 4.0, passed(n))))
        })
        .unwrap();
    let ecs = Ecs::new();
    let parallel = SimParallel::default()
        .with_behaviour_blocks(blocks)
        .with_game(vec![okami_sim::GameBlock::new("looker", Looker::default())]);
    let mut ws = sim_with(&ecs, text, parallel);
    let timelines = |ecs: &Ecs| ecs.world().storage::<okami_sim::TimelineEnd>().map_or(0, |s| s.len());
    let place = |ecs: &Ecs| {
        let world = ecs.world();
        world.get::<okami_ecs::WorldTransform>(named(ecs, "walker")).unwrap().matrix().to_scale_rotation_translation()
    };
    let passed = |ecs: &Ecs| ecs.world().get::<Passed>(named(ecs, "walker")).map_or(0, |p| p.0.len());
    let mut halfway = false;
    let mut steps = 0;
    while timelines(&ecs) == 0 {
        ws.step();
        steps += 1;
        assert!(steps < 10, "a timeline is made");
    }
    {
        let world = ecs.world();
        let timeline = world.storage::<okami_sim::TimelineEnd>().unwrap().iter().next().unwrap().0;
        let within = world.get::<okami_ecs::Parent>(timeline).unwrap().get();
        assert_eq!(
            Some(within),
            world.get::<okami_ecs::Parent>(named(&ecs, "pushed")).map(|p| p.get()),
            "above the walker"
        );
    }
    let answered = |ecs: &Ecs| ecs.world().get::<Behaviour>(named(ecs, "asker")).unwrap().variable(0, 0);
    while timelines(&ecs) == 1 {
        assert_eq!(answered(&ecs), okami_behaviour::Value::Bool(false));
        ws.step();
        let x = place(&ecs).2.x;
        halfway |= (1.1..2.9).contains(&x);
        // From x = 3 to 1: what it was given is the quarters it's past.
        let quarters = (3.0 - x) / 2.0 * 4.0;
        assert_eq!(passed(&ecs), (quarters + 1e-3).floor() as usize, "at {x}");
        steps += 1;
        assert!(steps < 20, "it ends");
    }
    assert!(halfway, "it moved there over its time");
    assert_eq!(passed(&ecs), 4, "the last one at its end");
    let (scale, turned, at) = place(&ecs);
    assert!(at.abs_diff_eq(Vec3::new(1.0, 1.0, 0.0), 1e-5), "the ray's hit (1, 0, 0), and one up: {at}");
    assert!(
        turned.dot(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)).abs() > 1.0 - 1e-5,
        "turned in the world: {turned}"
    );
    assert!(scale.abs_diff_eq(Vec3::splat(2.0), 1e-5), "its scale kept");
    assert_eq!(answered(&ecs), okami_behaviour::Value::Bool(true), "told back");
}

/// Calls off the timeline moving whoever has a `Passed`.
#[derive(okami_block::Ports, Default)]
struct CallOff {
    #[input]
    passed: okami_block::In<okami_ecs::Query<(Passed,)>>,
    #[output]
    control: okami_block::Out<okami_ecs::TrackControl>,
}

#[okami_block::block]
impl okami_block::Block for CallOff {
    fn process(&mut self, io: &okami_block::Io) {
        for (entity, _) in io.read(self.passed).view().iter() {
            io.write(self.control).cancel(entity);
        }
    }
}

/// A timeline called off: what it moves stays where it was that step, and nothing after it runs. What it gives
/// at 0 is there as soon as it's made.
#[test]
fn a_timeline_can_be_called_off() {
    use okami_behaviour::catalogue::{OpInfo, data};
    use okami_visual::glam::{Quat, Vec3};
    static SLIDE: OpInfo = OpInfo::timeline("slide_off", &[data("in")], "Slide a unit along x in 10 seconds.");
    let mut blocks = okami_sim::BehaviourBlocks::default();
    blocks
        .add_timeline(&SLIDE, |cx, args| {
            let poses = vec![(0.0, Vec3::ZERO, Quat::IDENTITY), (10.0, Vec3::X, Quat::IDENTITY)];
            Some(okami_sim::NewTimeline::new(cx.me(), args.entity("in")?, poses).set(0.0, Passed(vec![0])))
        })
        .unwrap();
    let text = r#"
[[entity]]
name = "beside"
[[entity]]
name = "slider"
[entity.Transform]
[entity.Behaviour]
graph = "slide"
[behaviours.slide.variables]
there = false
[behaviours.slide.nodes]
start = { op = "on_start", then = "go" }
go = { op = "slide_off", in = { op = "parent" }, then = "arrived" }
arrived = { op = "set_var", var = "there", value = true }
"#;
    let ecs = Ecs::new();
    let parallel = SimParallel::default()
        .with_behaviour_blocks(blocks)
        .with_game(vec![okami_sim::GameBlock::new("call off", CallOff::default())]);
    let mut ws = sim_with(&ecs, text, parallel);
    let timelines = |ecs: &Ecs| ecs.world().storage::<okami_sim::TimelineEnd>().map_or(0, |s| s.len());
    let mut steps = 0;
    while timelines(&ecs) == 0 {
        ws.step();
        steps += 1;
        assert!(steps < 10, "a timeline is made");
    }
    let slider = named(&ecs, "slider");
    assert!(ecs.world().get::<Passed>(slider).is_some());
    (0..30).for_each(|_| ws.step());
    assert_eq!(timelines(&ecs), 0);
    assert_eq!(ecs.world().get::<Transform>(slider).unwrap().translation, Vec3::ZERO);
    assert_eq!(ecs.world().get::<Behaviour>(slider).unwrap().variable(0, 0), okami_behaviour::Value::Bool(false));
}

#[test]
fn a_click_is_a_ray_through_the_camera() {
    use okami_visual::glam::{UVec2, Vec2};
    let camera = okami_visual::PlacedCamera::default();
    let size = UVec2::new(800, 600);
    let (origin, direction) = okami_sim::clicks::ray_through(&camera, Vec2::new(400.0, 300.0), size).unwrap();
    let forward = camera.forward();
    assert!(direction.abs_diff_eq(forward, 1e-4), "{direction} {forward}");
    assert!((origin - camera.eye).cross(forward).length() < 1e-3, "{origin}");
    assert!(okami_sim::clicks::ray_through(&camera, Vec2::ZERO, UVec2::ZERO).is_none(), "minimised");
}

/// The mouse: over the middle of the window, still, then gone.
#[derive(okami_block::Ports, Default)]
struct FakeMouse {
    #[outbox(provides = okami_engine::input::POINTER_INPUT)]
    pointer: okami_block::Outbox<okami_core::PointerEvent>,
    #[outbox(provides = okami_engine::input::WINDOW_INPUT)]
    window: okami_block::Outbox<okami_core::WindowEvent>,
    #[state]
    step: u32,
}

#[okami_block::block]
impl okami_block::Block for FakeMouse {
    fn process(&mut self, io: &okami_block::Io) {
        use okami_core::{Modifiers, PointerEvent, PointerEventKind, Timestamp, WindowEvent, WindowEventKind};
        self.step += 1;
        let time = Timestamp::default();
        let pointer = |kind| PointerEvent { time, kind, modifiers: Modifiers::default() };
        match self.step {
            3 => {
                io.send(self.window, WindowEvent { time, kind: WindowEventKind::Resized { width: 800, height: 600 } });
                io.send(self.pointer, pointer(PointerEventKind::Moved { x: 400.0, y: 300.0 }));
            }
            // Moved, but to where it was.
            8 => io.send(self.pointer, pointer(PointerEventKind::Moved { x: 400.0, y: 300.0 })),
            12 => io.send(self.pointer, pointer(PointerEventKind::Left)),
            _ => {}
        }
    }
}

/// What `mark` was told, each time.
#[derive(Clone, Debug, PartialEq)]
struct Marked(Option<glam::Vec3>);

impl okami_ecs::Component for Marked {}

/// The mouse moving runs `on_mouse_move`, with a ray that meets what's under
/// it, once; leaving runs it again, the ray missing. A game's action block
/// gives a component.
#[test]
fn a_mouse_move_reaches_a_games_action() {
    use okami_behaviour::catalogue::{OpInfo, maybe};
    static MARK: OpInfo = OpInfo::action("mark", &[maybe("at")], "Keep a place.");
    static WAITS: OpInfo = OpInfo::timeline("mark_waits", &[], "");
    let mut blocks = okami_sim::BehaviourBlocks::default();
    assert!(blocks.add_action(&WAITS, |_, _, _| {}).is_err(), "a timeline isn't an action");
    blocks.add_action(&MARK, |cx, args, writes| writes.set(cx.me(), Marked(args.vec3("at")))).unwrap();
    let text = r#"
[[entity]]
name = "camera"
[entity.Transform]
translation = [0.0, 0.0, 10.0]
[entity.Camera]

[[entity]]
name = "box"
[entity.Transform]
[entity.Collider]
shape = { box = { size = [2.0, 2.0, 2.0] } }

[[entity]]
name = "watcher"
[entity.Transform]
[entity.Behaviour]
graph = "watch"

[behaviours.watch.variables]
moves = 0
[behaviours.watch.nodes]
move = { op = "on_mouse_move", then = ["mark", "count"] }
ray = { op = "raycast", origin = "move.origin", direction = "move.direction" }
mark = { op = "mark", at = "ray.point" }
count = { op = "set_var", var = "moves", value = { op = "add", a = "moves", b = 1 } }
"#;
    let ecs = Ecs::new();
    let parallel = SimParallel::default()
        .with_behaviour_blocks(blocks)
        .with_game(vec![okami_sim::GameBlock::new("mouse", FakeMouse::default())]);
    let mut ws = sim_with(&ecs, text, parallel);
    let moves = |ecs: &Ecs| ecs.world().get::<Behaviour>(named(ecs, "watcher")).unwrap().variable(0, 0);
    let marked = |ecs: &Ecs| ecs.world().get::<Marked>(named(ecs, "watcher")).cloned();
    for _ in 0..10 {
        ws.step();
    }
    let Some(Marked(Some(at))) = marked(&ecs) else { panic!("{:?}", marked(&ecs)) };
    assert!(at.abs_diff_eq(glam::Vec3::Z, 1e-3), "the box's near face: {at}");
    assert_eq!(moves(&ecs), okami_behaviour::Value::Number(1.0), "a still mouse says nothing more");
    for _ in 0..6 {
        ws.step();
    }
    assert_eq!(marked(&ecs), Some(Marked(None)), "it left");
    assert_eq!(moves(&ecs), okami_behaviour::Value::Number(2.0));
}

/// `mouse_ray` gives where the mouse points whatever the event (here every
/// step), still or not, and nothing once it left.
#[test]
fn the_mouse_ray_is_there_for_any_event() {
    let text = r#"
[[entity]]
name = "camera"
[entity.Transform]
translation = [0.0, 0.0, 10.0]
[entity.Camera]

[[entity]]
name = "box"
[entity.Transform]
[entity.Collider]
shape = { box = { size = [2.0, 2.0, 2.0] } }

[[entity]]
name = "watcher"
[entity.Transform]
[entity.Behaviour]
graph = "watch"

[behaviours.watch.nodes]
tick = { op = "on_tick", then = ["point", "origin"] }
mouse = { op = "mouse_ray" }
ray = { op = "raycast", origin = "mouse.origin", direction = "mouse.direction" }
point = { op = "set_var", var = "hit_at", value = "ray.point" }
origin = { op = "set_var", var = "from", value = "mouse.origin" }
"#;
    let ecs = Ecs::new();
    let mouse = okami_sim::GameBlock::new("mouse", FakeMouse::default());
    let mut ws = sim_with(&ecs, text, SimParallel::default().with_game(vec![mouse]));
    let var = |ecs: &Ecs, i| ecs.world().get::<Behaviour>(named(ecs, "watcher")).unwrap().variable(0, i).as_vec3();
    for _ in 0..10 {
        ws.step();
    }
    let both = [var(&ecs, 0), var(&ecs, 1)].map(|v| v.expect("the mouse is over the window"));
    assert!(both.iter().any(|v| v.abs_diff_eq(glam::Vec3::Z, 1e-3)), "the box's near face: {both:?}");
    assert!(both.iter().any(|v| v.z > 9.0), "from the camera: {both:?}");
    for _ in 0..6 {
        ws.step();
    }
    assert_eq!([var(&ecs, 0), var(&ecs, 1)], [None, None], "it left");
}

/// Keys: A pressed, held (its repeats) and let go, then the left arrow; D, which
/// nothing hears.
#[derive(okami_block::Ports, Default)]
struct FakeKeys {
    #[outbox(provides = okami_engine::input::KEY_INPUT)]
    keys: okami_block::Outbox<okami_core::KeyEvent>,
    #[state]
    step: u32,
}

#[okami_block::block]
impl okami_block::Block for FakeKeys {
    fn process(&mut self, io: &okami_block::Io) {
        use okami_core::{Key, KeyEvent, Modifiers, Timestamp};
        self.step += 1;
        let (key, pressed, repeat) = match self.step {
            3 => (Key::KeyA, true, false),
            4 | 5 => (Key::KeyA, true, true),
            6 => (Key::KeyA, false, false),
            7 => (Key::ArrowLeft, true, false),
            8 => (Key::KeyD, true, false),
            _ => return,
        };
        io.send(self.keys, KeyEvent { time: Timestamp::default(), key, pressed, repeat, modifiers: Modifiers::default() });
    }
}

/// Somebody types, a few letters in one step; and the network says how it goes.
#[derive(okami_block::Ports, Default)]
struct FakeTyping {
    #[outbox(provides = okami_engine::input::TEXT_INPUT)]
    text: okami_block::Outbox<okami_core::TextEvent>,
    #[outbox(requests = okami_sim::MULTIPLAYER)]
    network: okami_block::Outbox<okami_sim::Multiplayer>,
    #[inbox(requests = okami_sim::MULTIPLAYER_REQUESTS)]
    asked: okami_block::Inbox<okami_sim::MultiplayerRequest>,
    all: Arc<std::sync::Mutex<Vec<okami_sim::MultiplayerRequest>>>,
    #[state]
    step: u32,
}

#[okami_block::block]
impl okami_block::Block for FakeTyping {
    fn process(&mut self, io: &okami_block::Io) {
        self.step += 1;
        let typed: &[&str] = match self.step {
            3 => &["1", "0", "\u{8}", "."],
            4 => &["ü"],
            _ => &[],
        };
        for text in typed {
            io.send(self.text, okami_core::TextEvent { time: Default::default(), text: (*text).into() });
        }
        if self.step == 1 {
            let doing = okami_sim::MultiplayerMode::Hosting;
            io.send(self.network, okami_sim::Multiplayer { available: true, doing, address: "10.0.0.2".into(), players: 3, limit: 4, problem: String::new() });
        }
        self.all.lock().unwrap().extend(io.receive(self.asked));
    }
}

/// What's typed comes as text, all of a step's at once; texts are put together and shortened;
/// and playing with others is asked for, and how it goes read.
#[test]
fn text_is_typed_and_a_game_joined() {
    let text = r#"
[[entity]]
name = "field"
[entity.Behaviour]
graph = "field"

[behaviours.field.variables]
typed = ""
shown = ""
length = 0
short = ""

[behaviours.field.nodes]
on_text = { op = "on_text", then = ["type", "join"] }
type = { op = "set_var", var = "typed", value = { op = "join_text", a = "typed", b = "on_text.text" } }
join = { op = "join_game", address = "on_text.text" }
tick = { op = "on_tick", then = ["show", "count", "cut"] }
others = { op = "multiplayer" }
line = { op = "join_text", a = { op = "text", text = "at " }, b = "others.address" }
show = { op = "set_var", var = "shown", value = { op = "join_text", a = "line", b = "others.players" } }
count = { op = "set_var", var = "length", value = { op = "text_length", text = "typed" } }
cut = { op = "set_var", var = "short", value = { op = "drop_last", text = "typed" } }
"#;
    let ecs = Ecs::new();
    let typing = FakeTyping::default();
    let asked = typing.all.clone();
    let mut ws = sim_with(&ecs, text, SimParallel::default().with_game(vec![okami_sim::GameBlock::new("typing", typing)]));
    (0..10).for_each(|_| ws.step());
    let field = named(&ecs, "field");
    let var = |i| ecs.world().get::<Behaviour>(field).unwrap().variable(0, i);
    let words = |text: &str| okami_behaviour::Value::Text(text.into());
    // (In name order: length, short, shown, typed.)
    assert_eq!([var(0), var(1), var(2), var(3)], [okami_behaviour::Value::Number(4.0), words("10."), words("at 10.0.0.23"), words("10.ü")]);
    use okami_sim::MultiplayerRequest::Join;
    assert_eq!(*asked.lock().unwrap(), [Join("10.".into()), Join("ü".into())]);
}

/// `on_key` runs once a press, for its own key.
#[test]
fn a_key_reaches_the_behaviours_that_name_it() {
    let text = r#"
[[entity]]
name = "listener"
[entity.Transform]
[entity.Behaviour]
graph = "listen"

[behaviours.listen.variables]
presses = 0
[behaviours.listen.nodes]
a = { op = "on_key", key = "KeyA", then = "count" }
left = { op = "on_key", key = "ArrowLeft", then = "count" }
count = { op = "set_var", var = "presses", value = { op = "add", a = "presses", b = 1 } }
"#;
    let ecs = Ecs::new();
    let keys = okami_sim::GameBlock::new("keys", FakeKeys::default());
    let mut ws = sim_with(&ecs, text, SimParallel::default().with_game(vec![keys]));
    let mut seen = Vec::new();
    for _ in 0..12 {
        ws.step();
        if ecs.world().storage::<Name>().is_some_and(|s| s.iter().any(|(_, n)| n.as_str() == "listener")) {
            seen.push(ecs.world().get::<Behaviour>(named(&ecs, "listener")).unwrap().variable(0, 0));
        }
    }
    seen.dedup();
    assert_eq!(seen, [0.0, 1.0, 2.0].map(okami_behaviour::Value::Number), "one for A, however long it's held; one for the arrow");
    let bad = text.replace("KeyA", "A");
    assert!(load(&bad).unwrap_err().contains("no key is named `A`"));
}

/// What a [`Says`] controls, of two kinds.
#[derive(Clone)]
struct Controlled<const KIND: usize>;

impl okami_ecs::Component for Controlled<1> {}
impl okami_ecs::Component for Controlled<2> {}

/// A controller that says `look` once, its value its `KIND`.
#[derive(okami_block::Ports, Default)]
struct Says<const KIND: usize> {
    #[outbox(requests = okami_sim::SIGNALS)]
    signals: okami_block::Outbox<okami_sim::SignalMail>,
    #[state]
    step: u32,
}

#[okami_block::block]
impl<const KIND: usize> okami_block::Block for Says<KIND>
where
    Controlled<KIND>: okami_ecs::Component,
{
    fn process(&mut self, io: &okami_block::Io) {
        self.step += 1;
        if self.step == 4 {
            let value = okami_behaviour::Value::Number(KIND as f32);
            io.send(self.signals, okami_sim::SignalMail::from_controller::<Self>(GameSignal::Look, value));
        }
    }
}

impl<const KIND: usize> okami_engine::Controller for Says<KIND>
where
    Controlled<KIND>: okami_ecs::Component,
{
    type Controls = Controlled<KIND>;
}

/// Two controllers with the same signal: each reaches every entity with the
/// component it controls, and no other that listens for it.
#[test]
fn a_controllers_signals_reach_those_with_its_component() {
    let entity = |name: &str| format!("[[entity]]\nname = \"{name}\"\n[entity.Transform]\n[entity.Behaviour]\ngraph = \"listen\"\n");
    let text = ["one", "two", "also two", "neither"].map(entity).concat()
        + r#"
[behaviours.listen.variables]
heard = 0
[behaviours.listen.nodes]
look = { op = "on", signal = "look", then = "add" }
add = { op = "set_var", var = "heard", value = { op = "add", a = "heard", b = "look.value" } }
"#;
    let ecs = Ecs::new();
    let game = vec![
        okami_sim::GameBlock::new("first", Says::<1>::default()),
        okami_sim::GameBlock::new("second", Says::<2>::default()),
    ];
    let mut ws = sim_with(&ecs, &text, SimParallel::default().with_game(game));
    for _ in 0..2 {
        ws.step();
    }
    let [one, two, also_two] = ["one", "two", "also two"].map(|name| named(&ecs, name));
    ecs.world_mut().insert(one, Controlled::<1>);
    ecs.world_mut().insert(two, Controlled::<2>);
    ecs.world_mut().insert(also_two, Controlled::<2>);
    for _ in 0..10 {
        ws.step();
    }
    let heard = ["one", "two", "also two", "neither"]
        .map(|name| ecs.world().get::<Behaviour>(named(&ecs, name)).unwrap().variable(0, 0));
    assert_eq!(heard, [1.0, 2.0, 2.0, 0.0].map(okami_behaviour::Value::Number));
}

/// What a local entity sends a predicted one is recorded with its wave:
/// stepped again, the predicted one hears the same in the same wave, and the
/// client's own goes on from where it is.
#[test]
fn what_enters_the_predicted_is_heard_in_its_wave_again() {
    // The controller asks itself first, so its `look` is heard in wave 2. The
    // player's own, a hundred, in the same wave, after it: that's the last.
    enters_again("ask", |last| last == 100.0);
    // Or in wave 1, before it.
    enters_again("tell", |last| last < 100.0);
}

fn enters_again(tick: &str, last: fn(f32) -> bool) {
    let text = r#"
[[entity]]
name = "controller"
[entity.Transform]
[entity.Behaviour]
graph = "control"

[[entity]]
name = "player"
[entity.Transform]
[entity.Server]
predicted = true
[entity.Behaviour]
graph = "play"

[behaviours.control.variables]
steps = 0
[behaviours.control.nodes]
tick = { op = "on_tick", then = ["count", "ask"] }
count = { op = "set_var", var = "steps", value = { op = "add", a = "steps", b = 1 } }
ask = { op = "send", signal = "arrived", to = "self" }
asked = { op = "on", signal = "arrived", then = "tell" }
player = { op = "entity", name = "player" }
tell = { op = "send", signal = "look", to = "player", value = "steps" }

[behaviours.play.variables]
sum = 0
last = 0
first = 0
[behaviours.play.nodes]
tick = { op = "on_tick", then = "TICK" }
ask = { op = "send", signal = "arrived", to = "self" }
asked = { op = "on", signal = "arrived", then = "tell" }
tell = { op = "send", signal = "look", to = "self", value = 100 }
look = { op = "on", signal = "look", then = ["keep", "which"] }
keep = { op = "set_var", var = "last", value = "look.value" }
which = { op = "branch", if = { op = "lt", a = "look.value", b = 100 }, then = "add" }
add = { op = "set_var", var = "sum", value = { op = "add", a = "sum", b = "look.value" } }
"#;
    let ecs = Ecs::new();
    let mut ws = sim_of(&ecs, &text.replace("TICK", tick));
    let var = |name: &str, var| match ecs.world().get::<Behaviour>(named(&ecs, name)).unwrap().variable(0, var) {
        okami_behaviour::Value::Number(n) => n,
        other => panic!("{other:?}"),
    };
    // Variables are in the order of their names.
    let player = || (var("player", 1), var("player", 2));
    (0..4).for_each(|_| ws.step());
    let snapshot = ecs.world().snapshot();
    let (steps, before) = (var("controller", 0), player());
    let after: Vec<_> = (0..5).map(|_| { ws.step(); player() }).collect();
    assert_eq!(var("controller", 0), steps + 5.0);
    assert!(after[4].1 > before.1 + 5.0, "it was told something: {after:?}");
    assert!(after.iter().all(|a| last(a.0)), "{tick}: {after:?}");

    for _ in 0..2 {
        ecs.world_mut().load_snapshot(&snapshot);
        assert_eq!(player(), before);
        for (i, after) in after.iter().enumerate() {
            ws.step();
            assert_eq!(player(), *after, "step {i} again");
            assert_eq!(var("controller", 0), steps + 5.0, "it isn't stepped again");
        }
    }
    // A new one: it goes on.
    ws.step();
    assert_eq!(var("controller", 0), steps + 6.0);
    assert_eq!(player().1, after[4].1 + steps + 6.0, "counted, then told");
}

#[test]
fn a_node_no_block_does_fails_the_load() {
    let e = load("[[entity]]\nname = \"a\"\n[entity.Behaviour]\ngraph = \"b\"\n[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"x\" }\nx = { op = \"teleport\", to = 1 }").unwrap_err();
    assert!(e.contains("no node does `teleport`"), "{e}");
}

/// Nodes right under `graph`, and edges between them (by their place in the list), as a game makes them.
fn join(ecs: &Ecs, graph: Entity, nodes: &[[f32; 3]], edges: &[(usize, usize)]) -> (Vec<Entity>, Vec<Entity>) {
    let mut world = ecs.world_mut();
    let nodes: Vec<Entity> = nodes
        .iter()
        .map(|&at| {
            let node = world.spawn();
            world.insert(node, okami_ecs::Parent::new(graph));
            world.insert(node, Transform::from_translation(at.into()));
            world.insert(node, okami_sim::NavNode {});
            node
        })
        .collect();
    let edges = edges
        .iter()
        .map(|&(a, b)| {
            let edge = world.spawn();
            world.insert(edge, okami_ecs::Parent::new(graph));
            world.insert(edge, okami_sim::NavEdge { a: nodes[a], b: nodes[b], cost: None });
            edge
        })
        .collect();
    (nodes, edges)
}

/// `find_path` through a scene's `NavGraph`, its entity moved and turned:
/// from the nearest nodes, the places in the world.
#[test]
fn a_behaviour_finds_its_way_through_a_nav_graph() {
    let text = r#"
[[entity]]
name = "map"
[entity.Transform]
translation = [10.0, 0.0, 0.0]
rotation_degrees = [0.0, 90.0, 0.0]
[entity.NavGraph]

[[entity]]
name = "walker"
[entity.Transform]
[entity.Behaviour]
graph = "walk"

[behaviours.walk.nodes]
tick = { op = "on_tick", then = ["keep_path", "keep_cost", "keep_lost", "keep_none"] }
map = { op = "entity", name = "map" }
way = { op = "find_path", graph = "map", from = [10.2, 0.0, 0.1], to = [10.0, 0.1, -2.3] }
keep_path = { op = "set_var", var = "path", value = "way.path" }
keep_cost = { op = "set_var", var = "cost", value = "way.cost" }
away = { op = "find_path", graph = "map", from = [10.0, 0.0, 0.0], to = [20.0, 9.0, -9.0] }
keep_lost = { op = "set_var", var = "lost", value = "away.found" }
no_graph = { op = "find_path", graph = "self", from = [0, 0, 0], to = [1, 0, 0] }
keep_none = { op = "set_var", var = "none", value = "no_graph.found" }
"#;
    let ecs = Ecs::new();
    let mut ws = sim_of(&ecs, text);
    ws.step();
    let nodes = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 5.0, 0.0], [9.0, 9.0, 9.0]];
    join(&ecs, named(&ecs, "map"), &nodes, &[(0, 1), (1, 2), (0, 3), (3, 2)]);
    for _ in 0..4 {
        ws.step();
    }
    let walker = named(&ecs, "walker");
    let world = ecs.world();
    let behaviour = world.get::<Behaviour>(walker).unwrap();
    let scene: toml::Table = text.parse().unwrap();
    let graph = okami_behaviour::Graph::read(scene["behaviours"]["walk"].as_table().unwrap()).unwrap();
    let var = |name: &str| behaviour.variable(0, graph.variables().iter().position(|(n, _)| n == name).unwrap());
    let path = var("path");
    let path = path.as_points().expect("a path");
    // The map's x is the world's −z.
    let expected = [glam::Vec3::new(10.0, 0.0, 0.0), glam::Vec3::new(10.0, 0.0, -1.0), glam::Vec3::new(10.0, 0.0, -2.0)];
    assert_eq!(path.len(), 3, "{path:?}");
    assert!(path.iter().zip(expected).all(|(a, b)| a.abs_diff_eq(b, 1e-5)), "{path:?}");
    assert_eq!(var("cost"), okami_behaviour::Value::Number(2.0));
    assert_eq!(var("lost"), okami_behaviour::Value::Bool(false), "nothing joins them");
    assert_eq!(var("none"), okami_behaviour::Value::Bool(false), "no graph on it");
}

/// Shut to all but the one it's for.
#[derive(Debug, Clone, Copy, PartialEq)]
struct KeptFor(Entity);
impl okami_ecs::Component for KeptFor {}

#[derive(Clone, Copy, okami_sim::BehaviourEnum)]
enum Kept {
    /// Only where nobody else's kept place is.
    Unkept,
}

impl okami_sim::NavCosts for Kept {
    fn begin<'a>(self, cx: &okami_sim::BlockContext<'a>, search: &okami_sim::NavSearch) -> okami_sim::StepCost<'a> {
        let Kept::Unkept = self;
        let (cx, mover) = (*cx, search.mover);
        Box::new(move |step| match cx.get::<KeptFor>(step.to) {
            Some(kept) if kept.0 != mover => f32::INFINITY,
            _ => step.cost,
        })
    }
}

/// A graph changed while the game runs, and `costs`: a rule of the game's, asked of each step for `mover`.
#[test]
fn a_nav_graph_changes_while_the_game_runs() {
    let text = r#"
[[entity]]
name = "map"
[entity.Transform]
[entity.NavGraph]

[[entity]]
name = "walker"
[entity.Behaviour]
graph = "walk"

[[entity]]
name = "guide"
[entity.Behaviour]
graph = "guide"

[behaviours.walk.nodes]
tick = { op = "on_tick", then = "keep" }
map = { op = "entity", name = "map" }
way = { op = "find_path", graph = "map", from = [0, 0, 0], to = [2, 0, 0], costs = "unkept", algorithm = "dijkstra" }
keep = { op = "set_var", var = "cost", value = "way.cost" }

[behaviours.guide.nodes]
tick = { op = "on_tick", then = "keep" }
map = { op = "entity", name = "map" }
walker = { op = "entity", name = "walker" }
way = { op = "find_path", graph = "map", from = [0, 0, 0], to = [2, 0, 0], mover = "walker", costs = "unkept" }
keep = { op = "set_var", var = "cost", value = "way.cost" }
"#;
    let ecs = Ecs::new();
    let mut blocks = okami_sim::BehaviourBlocks::default();
    blocks.add_nav_costs::<Kept>().unwrap();
    assert!(blocks.add_nav_costs::<Kept>().is_err(), "there's an `unkept` already");
    let mut ws = sim_with(&ecs, text, SimParallel::default().with_behaviour_blocks(blocks));
    ws.step();
    let (map, walker, guide) = (named(&ecs, "map"), named(&ecs, "walker"), named(&ecs, "guide"));
    let (nodes, edges) = join(&ecs, map, &[[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 3.0, 0.0]], &[(0, 1), (1, 2), (0, 3), (3, 2)]);
    // What each finds: the keeper hears of a change, then it's searched, then it's written.
    let mut costs = || {
        (0..3).for_each(|_| ws.step());
        let cost = |e| match ecs.world().get::<Behaviour>(e).unwrap().variable(0, 0) {
            okami_behaviour::Value::Number(cost) => Some(cost),
            _ => None,
        };
        (cost(walker), cost(guide))
    };
    let both = |cost: f32| (Some(cost), Some(cost));
    let round = 3.0 + 13f32.sqrt();
    assert_eq!(costs(), both(2.0));

    // A node kept for the walker: for its guide too, who looks for it. Then for the guide.
    ecs.world_mut().insert(nodes[1], KeptFor(walker));
    assert_eq!(costs(), both(2.0));
    ecs.world_mut().insert(nodes[1], KeptFor(guide));
    assert_eq!(costs(), both(round));
    ecs.world_mut().remove::<KeptFor>(nodes[1]);
    assert_eq!(costs(), both(2.0));

    // Moved, its edges are longer.
    ecs.world_mut().insert(nodes[1], Transform::from_translation([1.0, 1.0, 0.0].into()));
    assert_eq!(costs(), both(8f32.sqrt()));
    // Disabled it's out of the graph, its edges waiting for it.
    ecs.world_mut().insert(nodes[1], okami_ecs::Disabled {});
    assert_eq!(costs(), both(round));
    assert!(ecs.world().contains(edges[0]));
    ecs.world_mut().remove::<okami_ecs::Disabled>(nodes[1]);
    assert_eq!(costs(), both(8f32.sqrt()));
    // Despawned, they go with it.
    ecs.world_mut().despawn(nodes[1]);
    assert_eq!(costs(), both(round));
    assert!(!ecs.world().contains(edges[0]) && !ecs.world().contains(edges[1]) && ecs.world().contains(edges[2]));
    // An edge between two that are there.
    let edge = ecs.world_mut().spawn();
    ecs.world_mut().insert(edge, okami_sim::NavEdge { a: nodes[0], b: nodes[2], cost: Some(0.5) });
    assert_eq!(costs(), both(0.5));
    // No longer a graph: nothing to search.
    ecs.world_mut().remove::<okami_sim::NavGraph>(map);
    costs();
    assert!(ecs.world().get::<okami_sim::NavIndex>(map).is_none());
}

/// `load_scene`: the path in the node, or in a variable (an entity's own
/// value); asked of content, as a game's `ChangeScene` is.
/// A controller finds the player that's played here, whoever else is playing.
#[test]
fn own_player_is_the_one_played_here() {
    let player = |n: u32| format!("[[entity]]\nname = \"player {n}\"\n[entity.Transform]\n[entity.Server]\npredicted = true\n[entity.PlayedBy]\nplayer = {n}\n");
    let text = format!(
        r#"{}{}{}
[entity.Disabled]
[[entity]]
name = "controller"
[entity.Transform]
[entity.Behaviour]
graph = "find"

[behaviours.find.nodes]
tick = {{ op = "on_tick", then = "note" }}
player = {{ op = "own_player" }}
one = {{ op = "equals", a = "player", b = {{ op = "entity", name = "player 1" }} }}
two = {{ op = "equals", a = "player", b = {{ op = "entity", name = "player 2" }} }}
at = {{ op = "vec3", x = {{ op = "select", if = "one", a = 1, b = 0 }}, y = {{ op = "select", if = "two", a = 1, b = 0 }}, z = 0 }}
note = {{ op = "set", component = "Transform", field = "translation", value = "at" }}
"#,
        player(1),
        player(2),
        player(3)
    );
    let found = |role| {
        let ecs = Ecs::new();
        ecs.world_mut().set_role(role);
        let mut ws = sim_of(&ecs, &text);
        for _ in 0..4 {
            ws.step();
        }
        let controller = named(&ecs, "controller");
        ecs.world().get::<Transform>(controller).unwrap().translation.to_array()
    };
    assert_eq!(found(Role::Alone), [1.0, 0.0, 0.0]);
    assert_eq!(found(Role::Host { player: 1 }), [1.0, 0.0, 0.0]);
    assert_eq!(found(Role::Client { player: 2 }), [0.0, 1.0, 0.0]);
    assert_eq!(found(Role::Client { player: 3 }), [0.0; 3], "switched off");
    assert_eq!(found(Role::Client { player: 5 }), [0.0; 3], "it only watches");
}

#[test]
fn load_scene_asks_for_the_scene_named_or_a_variables() {
    let asked = |text: &str| {
        let paths: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let content = paths.clone();
        let port = ContentPort::from_fn(move |request: okami_visual::okami_asset::LoadRequest<okami_ecs::Prefab>| {
            content.lock().unwrap().extend(request.resource().upgrade().map(|r| r.path().to_owned()));
        });
        let ecs = Ecs::new();
        let mut ws = sim_with(&ecs, text, SimParallel::default().with_scenes(Some(port)));
        for _ in 0..4 {
            ws.step();
        }
        std::mem::take(&mut *paths.lock().unwrap())
    };
    let named = r#"
[[entity]]
name = "door"
[entity.Behaviour]
graph = "leave"

[behaviours.leave.nodes]
start = { op = "on_start", then = "go" }
go = { op = "load_scene", scene = "scenes/named.scene.toml" }
"#;
    assert_eq!(asked(named), ["scenes/named.scene.toml"]);
    let variable = r#"
[[entity]]
name = "door"
[entity.Behaviour]
run = [{ graph = "leave", to = "scenes/own.scene.toml" }]

[behaviours.leave.variables]
to = "scenes/other.scene.toml"
[behaviours.leave.nodes]
start = { op = "on_start", then = "go" }
go = { op = "load_scene", scene = "to" }
"#;
    assert_eq!(asked(variable), ["scenes/own.scene.toml"]);
    // Not a scene: nothing is asked for, nothing breaks.
    assert_eq!(asked(&named.replace("\"scenes/named.scene.toml\"", "3")), Vec::<String>::new());
    let misspelt = load(&named.replace("scenes/named.scene.toml", "named")).unwrap_err();
    assert!(misspelt.contains("no node or variable is named `named`"), "{misspelt}");
    let kind = load(&variable.replace("to = \"scenes/own.scene.toml\"", "to = 1")).unwrap_err();
    assert!(kind.contains("`to` is text"), "{kind}");
}

/// A scene's own behaviour paints a grid of it: the cell, then its brush's number.
#[test]
fn a_behaviour_paints_a_grid() {
    let text = r#"
[[entity]]
name = "tiles"
[entity.VoxelGrid]
cell = [1, 1, 1]
chunk = [4, 4, 4]
[entity.BrushSets]
palette = { 1 = "wall", 2 = "door" }

[[entity]]
name = "builder"
[entity.Behaviour]
graph = "build"

[behaviours.build.nodes]
start = { op = "on_start", then = "wall" }
wall = { op = "send", signal = "paint", to = { op = "entity", name = "tiles" }, value = [1, 0, -2, 1], then = "door" }
door = { op = "send", signal = "paint", to = { op = "entity", name = "tiles" }, value = [1, 0, -2, 2] }
"#;
    {
        let mut registry = ComponentRegistry::global().write().unwrap();
        registry.add::<okami_sim::brush::VoxelGrid>("VoxelGrid").unwrap();
        registry.add::<okami_sim::brush::BrushSets>("BrushSets").unwrap();
    }
    let ecs = Ecs::new();
    let mut ws = sim_of(&ecs, text);
    ws.step();
    ws.step();
    let tiles = named(&ecs, "tiles");
    let world = ecs.world();
    let grid = world.get::<okami_sim::brush::VoxelGrid>(tiles).unwrap();
    let cells: Vec<_> = grid.painted().collect();
    assert_eq!(cells, [(okami_visual::glam::IVec3::new(1, 0, -2), 2)], "both, in order");
}

/// What a component a behaviour sets can hold: numbers, and what's read
/// from text (words, one of an enum's, an asset by its path).
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize, Component)]
#[serde(default, deny_unknown_fields)]
struct Sign {
    lit: f32,
    tint: okami_visual::glam::Vec3,
    says: Option<String>,
    mood: Mood,
    mesh: Option<okami_visual::okami_asset::Resource<okami_visual::okami_asset::Mesh>>,
    count: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Mood {
    #[default]
    Calm,
    Cross,
}

/// A `set` changes its field of the component as it is, whoever set the
/// rest; one the entity hasn't is added with its defaults.
#[test]
fn a_set_changes_only_its_field() {
    ComponentRegistry::global().write().unwrap().add::<Sign>("Sign").unwrap();
    let text = r#"
[[entity]]
name = "sign"
[entity.Sign]
lit = 1.0
count = 4
[entity.Behaviour]
graph = "write"

[[entity]]
name = "bare"

[behaviours.write.variables]
words = "open"
feels = "cross"

[behaviours.write.nodes]
tick = { op = "on_tick", then = ["tint", "says", "mood", "mesh", "count", "other", "tag"] }
tint = { op = "set", component = "Sign", field = "tint", value = [0, 1, 0] }
says = { op = "set", component = "Sign", field = "says", value = "words" }
mood = { op = "set", component = "Sign", field = "mood", value = "feels" }
mesh = { op = "set", component = "Sign", field = "mesh", value = "meshes/a.mesh.toml" }
count = { op = "set", component = "Sign", field = "count", value = 9 }
other = { op = "set", of = { op = "entity", name = "bare" }, component = "Sign", field = "lit", value = "tick.time" }
tag = { op = "set", component = "Tags", field = "seen", value = true }
"#;
    let ecs = Ecs::new();
    let mut ws = sim_of(&ecs, text);
    ws.step();
    ws.step();
    let (sign, bare) = (named(&ecs, "sign"), named(&ecs, "bare"));
    let of = |entity| ecs.world().get::<Sign>(entity).cloned().unwrap();
    let is = of(sign);
    assert_eq!((is.lit, is.tint.y, is.says.as_deref(), is.mood), (1.0, 1.0, Some("open"), Mood::Cross));
    assert_eq!(is.mesh.unwrap().path(), "meshes/a.mesh.toml", "found from the scene, as its file's are");
    assert_eq!(is.count, 4, "not a field a number fits: left, the rest set");
    assert_eq!(of(bare), Sign { lit: 0.5, ..Sign::default() });
    assert!(ecs.world().get::<okami_ecs::Tags>(sign).unwrap().has("seen"));
    // The game changes a field nothing sets: it stays.
    ecs.world_mut().get_mut::<Sign>(sign).unwrap().lit = 7.0;
    ws.step();
    assert_eq!((of(sign).lit, of(sign).tint.y), (7.0, 1.0));
    assert_eq!(of(bare).lit, 1.0);

    let wrong = text.replace("field = \"says\"", "field = \"sayz\"");
    let err = load(&wrong).unwrap_err();
    assert!(err.contains("`Sign` has no field `sayz`"), "{err}");
}

/// A body walking over the floor and through a trigger: each hears of the other once,
/// as they meet, and again only when they meet again. The trigger stops nothing.
#[test]
fn on_collision_is_heard_once_each_time_they_meet() {
    let text = r#"
[[entity]]
name = "floor"
[entity.Transform]
translation = [0, -0.5, 0]
[entity.Collider]
shape = { box = { size = [40, 1, 4] } }
[entity.Behaviour]
graph = "count"

[[entity]]
name = "trigger"
[entity.Transform]
translation = [0, 1, 0]
[entity.Collider]
shape = { box = { size = [2, 3, 2] } }
trigger = true
[entity.Behaviour]
graph = "count"

# Neither body nor in a body's way: nothing to hear.
[[entity]]
name = "other trigger"
[entity.Transform]
translation = [0, 1, 1]
[entity.Collider]
shape = { box = { size = [2, 3, 1] } }
trigger = true
mask = []
[entity.Behaviour]
graph = "count"

[[entity]]
name = "body"
[entity.Transform]
translation = [-4, 0.5, 0]
[entity.Collider]
shape = { capsule = { radius = 0.3, half_height = 0.5 } }
offset = [0, 0.8, 0]
[entity.KinematicBody]
velocity = [1, -1, 0]
[entity.Behaviour]
graph = "count"

[behaviours.count.variables]
met = 0
[behaviours.count.nodes]
hit = { op = "on_collision", then = ["add", "keep"] }
add = { op = "set_var", var = "met", value = { op = "add", a = "met", b = 1 } }
keep = { op = "set_var", var = "who", value = "hit.other" }
"#;
    let ecs = Ecs::new();
    let mut ws = sim_of(&ecs, text);
    let heard = |ecs: &Ecs, name: &str| {
        let (e, world) = (named(ecs, name), ecs.world());
        let behaviour = world.get::<Behaviour>(e).unwrap();
        let (a, b) = (behaviour.variable(0, 0), behaviour.variable(0, 1));
        (a.as_number().or(b.as_number()).unwrap(), a.as_entity().or(b.as_entity()))
    };
    (0..4).for_each(|_| ws.step());
    let body = named(&ecs, "body");
    assert_eq!(heard(&ecs, "floor"), (1.0, Some(body)), "landed");
    assert_eq!(heard(&ecs, "trigger"), (0.0, None), "not there yet");
    (0..16).for_each(|_| ws.step());
    let x = |ecs: &Ecs| ecs.world().get::<Transform>(body).unwrap().translation.x;
    assert!(x(&ecs) > 2.0, "through it: {}", x(&ecs));
    assert_eq!(heard(&ecs, "trigger"), (1.0, Some(body)));
    assert_eq!(heard(&ecs, "floor").0, 1.0, "on it all along");
    assert_eq!(heard(&ecs, "other trigger"), (0.0, None), "it meets nothing");
    assert_eq!(heard(&ecs, "body"), (2.0, Some(named(&ecs, "trigger"))));
    assert!(ecs.world().get::<okami_sim::Touching>(named(&ecs, "trigger")).is_none(), "it left");

    // Back again.
    let back = okami_sim::KinematicBody { velocity: glam::Vec3::new(-1.0, -1.0, 0.0), ..*ecs.world().get::<okami_sim::KinematicBody>(body).unwrap() };
    ecs.world_mut().insert(body, back);
    (0..11).for_each(|_| ws.step());
    assert_eq!(heard(&ecs, "trigger"), (2.0, Some(body)));
    assert_eq!(heard(&ecs, "floor").0, 1.0);
}

/// `set_camera` shows the scene through a camera until another's chosen, or none;
/// what has no camera changes nothing.
#[test]
fn set_camera_presents_one_camera_at_a_time() {
    let text = r#"
[[entity]]
name = "a"
[entity.Transform]
[entity.Camera]

[[entity]]
name = "b"
[entity.Transform]
[entity.Camera]

[[entity]]
name = "director"
[entity.Transform]
[entity.Behaviour]
graph = "direct"

[behaviours.direct.nodes]
tick = { op = "on_tick", then = ["one", "two", "three", "four"] }
one = { op = "branch", if = { op = "equals", a = "tick.time", b = 1 }, then = "a" }
two = { op = "branch", if = { op = "equals", a = "tick.time", b = 2 }, then = "b" }
three = { op = "branch", if = { op = "equals", a = "tick.time", b = 3 }, then = "wrong" }
four = { op = "branch", if = { op = "equals", a = "tick.time", b = 4 }, then = "none" }
a = { op = "set_camera", camera = { op = "entity", name = "a" } }
b = { op = "set_camera", camera = { op = "entity", name = "b" } }
wrong = { op = "set_camera", camera = "self" }
none = { op = "set_camera" }
"#;
    let ecs = Ecs::new();
    let mut ws = sim_of(&ecs, text);
    ws.step();
    let mut seen = Vec::new();
    // Half a second a step: to 0.5, 1, 1.5, ... 4.5.
    for _ in 0..9 {
        ws.step();
        let world = ecs.world();
        let presented = world.storage::<okami_visual::Presented>().map_or(Vec::new(), |s| s.entities().to_vec());
        seen.push(presented.iter().map(|&e| world.get::<Name>(e).unwrap().as_str().to_owned()).collect::<Vec<_>>().join("+"));
    }
    assert_eq!(seen, ["", "a", "a", "b", "b", "b", "b", "", ""]);
}
