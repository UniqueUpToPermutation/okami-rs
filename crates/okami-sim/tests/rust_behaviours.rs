//! Behaviours written in Rust (docs/design/rust-behaviours.md), run by the sim: what they hear and
//! do, how their functions wait, and that a sim gone back to the middle of a wait goes on the same.

use std::sync::Arc;

use glam::{Quat, Vec3};
use okami_block::Workstream;
use okami_ecs::{ComponentRegistry, Ecs, Entity, Name, PrefabBackend, PrefabImporter, PrefabParams, StateReader, StateWriter};
use okami_sim::{BehaviourBlocks, BehaviourEnum, Collided, Cx, GameBlock, KinematicBody, Messages, NewTimeline, Sender, SignalMail, SimParallel, SimSettings, TimelineEnd, behaviour};
use okami_visual::{
    Transform,
    okami_asset::{
        ContentPort, Registry,
        import::{Importer, LoadContext},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum)]
enum Signal {
    Open,
    Opened,
    Close,
    Count,
    Roll,
}

/// Opens (a timeline), says so to whoever asked, waits, and closes.
#[behaviour]
#[derive(Debug)]
struct Door {
    #[range(-1.0..=10.0)]
    wait: f32,
    #[color]
    light: Vec3,
    #[state]
    open: bool,
    #[state]
    times: u32,
}

impl Default for Door {
    fn default() -> Self {
        Self { wait: 1.0, light: Vec3::ONE, open: false, times: 0 }
    }
}

#[behaviour]
impl Door {
    #[on(Signal::Open)]
    async fn open(&mut self, cx: &mut Cx, by: Sender) {
        if self.open {
            return;
        }
        self.open = true;
        cx.play(self.slide(cx, 2.0)).await;
        cx.send(by.0, Signal::Opened);
        cx.wait(self.wait).await;
        cx.play(self.slide(cx, 0.0)).await;
        self.open = false;
        self.times += 1;
    }

    /// Up or down to `y`, in a second.
    fn slide(&self, cx: &Cx, y: f32) -> NewTimeline {
        let (at, ..) = cx.transform(cx.me()).unwrap();
        NewTimeline::new(cx.me(), cx.parent(cx.me()).unwrap_or(cx.me()), vec![(0.0, at, Quat::IDENTITY), (1.0, Vec3::new(0.0, y, 0.0), Quat::IDENTITY)])
    }
}

/// Asks for the door to be opened as it starts, and writes down what it hears.
#[behaviour]
#[derive(Debug, Default)]
struct Visitor {
    door: String,
    #[state]
    asked: Option<Entity>,
    #[state]
    heard: Vec<String>,
}

#[behaviour]
impl Visitor {
    #[on(start)]
    fn ask(&mut self, cx: &mut Cx) {
        self.asked = cx.named(&self.door);
        if let Some(door) = self.asked {
            cx.send(door, Signal::Open);
            cx.send(door, Signal::Open);
        }
    }

    #[on(Signal::Opened)]
    fn opened(&mut self, cx: &mut Cx, by: Sender) {
        assert_eq!(Some(by.0), self.asked);
        self.heard.push(format!("opened at {}", cx.time()));
    }
}

/// Counts what it's told, in all the ways a function can go around a wait.
#[behaviour]
#[derive(Debug, Default)]
struct Counter {
    #[state]
    log: Vec<f32>,
    #[state]
    ticks: u32,
    #[state]
    who: Option<Entity>,
}

#[behaviour]
impl Counter {
    /// Up to a negative number, which ends it; `0` is let by; the third gives an extra step's wait.
    #[on(start)]
    async fn listen(&mut self, cx: &mut Cx) {
        let mut sum: f32 = 0.0;
        let mut told: u32 = 0;
        'all: loop {
            let n: f32 = cx.signal(Signal::Count).await;
            for _ in 0..1 {
                if n == 0.0 {
                    continue 'all;
                }
                if n < 0.0 {
                    break 'all;
                }
            }
            sum += n;
            told += 1;
            match told {
                3 => {
                    self.log.push(-1.0);
                    cx.wait(0.5).await;
                    self.log.push(-2.0);
                }
                _ if sum > 100.0 => return,
                _ => {}
            }
            self.log.push(sum);
        }
        let mut left: u32 = 2;
        while left > 0 {
            cx.wait(0.5).await;
            left -= 1;
            self.log.push(1000.0 + left as f32);
        }
        if let Some(who) = self.who {
            let who: Entity = who;
            cx.wait(0.5).await;
            cx.send(who, Signal::Close);
        } else {
            self.log.push(-9.0);
        }
    }

    #[on(tick)]
    fn tick(&mut self, _cx: &mut Cx) {
        self.ticks += 1;
    }

    /// (Several at once: each its own `n`.)
    #[on(Signal::Roll)]
    async fn roll(&mut self, cx: &mut Cx, n: f32) {
        self.log.push(n);
        cx.wait(n).await;
        self.log.push(-n);
    }
}

/// A body that goes along x at 4 a second from the step it hears `open`, and is put back by `close`.
#[behaviour]
#[derive(Debug, Default)]
struct Mover {
    #[state]
    going: bool,
}

#[behaviour]
impl Mover {
    #[on(Signal::Open)]
    fn go(&mut self, _cx: &mut Cx) {
        self.going = true;
    }

    #[on(Signal::Close)]
    fn back(&mut self, cx: &mut Cx) {
        cx.teleport(cx.me(), Vec3::ZERO);
    }

    #[on(tick)]
    fn tick(&mut self, cx: &mut Cx) {
        let me = cx.me();
        let want = if self.going { Vec3::X * 4.0 } else { Vec3::ZERO };
        let now = cx.get::<KinematicBody>(me).unwrap().velocity;
        cx.add_velocity(me, want - now);
    }
}

/// Shows the scene through what last moved into it.
#[behaviour]
#[derive(Debug, Default)]
struct Spotter {
    #[state]
    met: Vec<Entity>,
}

#[behaviour]
impl Spotter {
    #[on(collision)]
    fn met(&mut self, cx: &mut Cx, by: Collided) {
        self.met.push(by.0);
        cx.set_camera(Some(by.0));
    }
}

/// Sends the mover `open` in the fourth step, `close` in the eighth, as a player's input comes.
#[derive(okami_block::Ports, Default)]
struct Player {
    #[output]
    says: okami_block::Out<Messages<SignalMail>>,
    #[input]
    movers: okami_block::In<okami_ecs::Query<(Mover,)>>,
    #[state]
    step: u32,
}

#[okami_block::block]
impl okami_block::Block for Player {
    fn process(&mut self, io: &okami_block::Io) {
        self.step += 1;
        let signal = match self.step {
            4 => Signal::Open,
            8 => Signal::Close,
            _ => return,
        };
        for (mover, _) in io.read(self.movers).view().iter() {
            io.write(self.says).send(SignalMail::to(mover, signal, Default::default(), mover));
        }
    }
}

fn sim(ecs: &Ecs, text: &str) -> Workstream {
    okami_sim::register_components(); // as a program does as it starts
    ComponentRegistry::global().write().unwrap().add::<okami_visual::Camera>("Camera").unwrap();
    let mut blocks = BehaviourBlocks::default();
    blocks.add_behaviour::<Door>("Door").unwrap();
    blocks.add_behaviour::<Visitor>("Visitor").unwrap();
    blocks.add_behaviour::<Counter>("Counter").unwrap();
    blocks.add_behaviour::<Mover>("Mover").unwrap();
    blocks.add_behaviour::<Spotter>("Spotter").unwrap();
    okami_sim::okami_behaviour::declare_signals(Signal::CHOICES.iter().copied());
    let cx = LoadContext::new(Registry::new());
    let compiled = PrefabImporter::compile(text.as_bytes(), &PrefabParams::default()).unwrap();
    let (front, data) = PrefabImporter::load(&compiled, &cx).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:rust", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.25), ..SimSettings::default() };
    let parallel = SimParallel::default()
        .with_behaviour_blocks(blocks)
        .with_game([GameBlock::new("player", Player::default())])
        .with_scene(Some(scene));
    okami_sim::workstream_with_parallel(&settings, ecs, parallel).unwrap()
}

fn named(ecs: &Ecs, name: &str) -> Entity {
    let world = ecs.world();
    world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == name).map(|(e, _)| e).unwrap()
}

const DOOR: &str = r#"
[[entity]]
name = "door"
[entity.Transform]
[entity.Server]
[entity.Door]
wait = 0.5

[[entity]]
name = "visitor"
[entity.Server]
[entity.Visitor]
door = "door"
"#;

/// Where the door is, itself, and what the visitor heard.
fn seen(ecs: &Ecs) -> (f32, Door, Visitor, usize) {
    let (door, visitor) = (named(ecs, "door"), named(ecs, "visitor"));
    let world = ecs.world();
    let timelines = world.storage::<TimelineEnd>().map_or(0, |s| s.len());
    let y = world.get::<Transform>(door).unwrap().translation.y;
    (y, world.get::<Door>(door).unwrap().clone(), world.get::<Visitor>(visitor).unwrap().clone(), timelines)
}

#[test]
fn a_function_goes_on_after_each_wait() {
    let ecs = Ecs::new();
    let mut ws = sim(&ecs, DOOR);
    (0..3).for_each(|_| ws.step());
    let all: Vec<_> = (0..24)
        .map(|_| {
            ws.step();
            seen(&ecs)
        })
        .collect();
    let ys: Vec<f32> = all.iter().map(|s| s.0).collect();
    let top = ys.iter().position(|&y| y == 2.0).expect("it opens");
    assert!(ys[..top].windows(2).all(|w| w[0] <= w[1]), "{ys:?}");
    let down = top + ys[top..].iter().position(|&y| y < 2.0).expect("it closes");
    assert!(down - top >= 2, "it stays open half a second: {ys:?}");
    let last = all.last().unwrap();
    assert_eq!((last.0, last.1.open, last.1.times, last.3), (0.0, false, 1, 0), "asked twice in one wave, it opened once: {last:?}");
    assert_eq!(last.2.heard.len(), 1, "{:?}", last.2);
}

/// The riskiest: a snapshot in the middle of any wait, gone back to.
#[test]
fn gone_back_to_the_middle_of_a_wait_it_goes_on_the_same() {
    let ecs = Ecs::new();
    let mut ws = sim(&ecs, DOOR);
    (0..3).for_each(|_| ws.step());
    let (mut snapshots, mut after) = (Vec::new(), Vec::new());
    for _ in 0..20 {
        ws.step();
        snapshots.push(ecs.world().snapshot());
        after.push(seen(&ecs));
    }
    assert!(after.iter().any(|s| s.3 == 1) && after.iter().any(|s| s.3 == 0 && s.1.open), "timelines, and time");
    assert_eq!(after.last().unwrap().1.times, 1);
    for from in (0..19).rev().chain([0, 7, 3]) {
        ecs.world_mut().load_snapshot(&snapshots[from]);
        for (step, after) in after.iter().enumerate().skip(from + 1) {
            ws.step();
            assert_eq!(seen(&ecs), *after, "step {step}, from {from}");
        }
    }
}

const COUNTER: &str = r#"
[[entity]]
name = "counter"
[entity.Counter]

[[entity]]
name = "teller"
[entity.Behaviour]
graph = "tell"

[behaviours.tell.variables]
n = 0
[behaviours.tell.nodes]
who = { op = "entity", name = "counter" }
tick = { op = "on_tick", then = ["more", "first"] }
more = { op = "set_var", var = "n", value = { op = "add", a = "n", b = 1 } }
first = { op = "branch", if = { op = "eq", a = "n", b = 1 }, then = ["a", "b", "c", "d", "roll", "roll_too"], else = "later" }
a = { op = "send", signal = "count", to = "who", value = 5 }
b = { op = "send", signal = "count", to = "who", value = 0 }
c = { op = "send", signal = "count", to = "who", value = true }
d = { op = "send", signal = "count", to = "who", value = 7 }
roll = { op = "send", signal = "roll", to = "who", value = 0.5 }
roll_too = { op = "send", signal = "roll", to = "who", value = 0.25 }
later = { op = "branch", if = { op = "eq", a = "n", b = 2 }, then = ["e", "f"], else = "end" }
e = { op = "send", signal = "count", to = "who", value = 1 }
f = { op = "send", signal = "count", to = "who", value = 50 }
end = { op = "branch", if = { op = "eq", a = "n", b = 8 }, then = "g" }
g = { op = "send", signal = "count", to = "who", value = -1 }
"#;

#[test]
fn waits_go_through_branches_and_loops() {
    let ecs = Ecs::new();
    let mut ws = sim(&ecs, COUNTER);
    (0..30).for_each(|_| ws.step());
    let counter = named(&ecs, "counter");
    let world = ecs.world();
    let Counter { log, ticks, .. } = world.get::<Counter>(counter).unwrap();
    // 5 and 7 in one wave, the 0 and the `true` let by; the two rolls, begun together, the shorter
    // over first; the third number's extra wait, in which the 50 went unheard; the end, counted down.
    assert_eq!(*log, [5.0, 12.0, 0.5, 0.25, -0.25, -1.0, -0.5, -2.0, 13.0, 1001.0, 1000.0, -9.0]);
    assert!(*ticks > 20, "{ticks}");
}

/// Played with others, what's left of a function is sent with the rest: another program goes on from
/// there, in the middle of a timeline or of a time.
#[test]
fn a_wait_goes_to_others_playing() {
    for steps in [2, 6] {
        let (host, guest) = (Ecs::new(), Ecs::new());
        let mut hosts = sim(&host, DOOR);
        // Nobody asks here: its door stays shut unless it's told.
        let mut guests = sim(&guest, &DOOR.replace("door = \"door\"", "door = \"nobody\""));
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        let root = |ecs: &Ecs| ecs.world().scene_of(named(ecs, "door"));
        while host.world().storage::<Door>().is_none_or(|all| all.is_empty()) {
            hosts.step();
            guests.step();
        }
        writer.follow(&host.world(), root(&host));
        reader.follow(&guest.world(), root(&guest));
        for _ in 0..steps {
            hosts.step();
            guests.step();
        }
        assert!(seen(&host).1.open && !seen(&guest).1.open);
        let state = writer.write(&host.world(), 1, 0.25).since(None);
        let at = root(&guest);
        reader.read(&mut guest.world_mut(), at, &state).expect("it can be read");
        for step in 0..14 {
            let (h, g) = (seen(&host), seen(&guest));
            assert_eq!((h.0, h.1, h.3), (g.0, g.1, g.3), "{step} steps after, sent {steps} in");
            hosts.step();
            guests.step();
        }
        assert_eq!(seen(&guest).1.times, 1, "it opened and closed");
    }
}

/// A graph's variable is what it was set to at once: for what follows in the same run, and for the
/// next signal of the same step.
#[test]
fn a_graphs_variable_changes_at_once() {
    let text = r#"
[[entity]]
name = "a"
[entity.Transform]
[entity.Behaviour]
graph = "count"

[behaviours.count.variables]
n = 0
[behaviours.count.nodes]
start = { op = "on_start", then = ["one", "two"] }
one = { op = "send", signal = "count", to = "self" }
two = { op = "send", signal = "count", to = "self" }
counted = { op = "on", signal = "count", then = ["more", "show"] }
next = { op = "add", a = "n", b = 1 }
more = { op = "set_var", var = "n", value = "next" }
show = { op = "set", component = "Transform", field = "translation", value = { op = "vec3", x = "n", y = "next", z = 0 } }
"#;
    let ecs = Ecs::new();
    let mut ws = sim(&ecs, text);
    (0..4).for_each(|_| ws.step());
    let a = named(&ecs, "a");
    assert_eq!(ecs.world().get::<Transform>(a).unwrap().translation, Vec3::new(2.0, 3.0, 0.0));
}

/// `#[range]` and `#[color]` say what a field's numbers mean, for editors.
#[test]
fn a_behaviours_marked_fields() {
    use okami_ecs::FieldMark;
    use okami_sim::BehaviourData;
    assert_eq!(Door::MARKS, [("wait", FieldMark::Range { min: -1.0, max: 10.0 }), ("light", FieldMark::Color)]);
    assert_eq!(Door::STATE, ["open", "times"]);
}

/// What a behaviour is told, its `tick` of the same step acts on, and the solver moves its body in
/// that step too: none is lost between a key and the picture.
#[test]
fn a_body_goes_in_the_step_its_behaviour_is_told() {
    let ecs = Ecs::new();
    let text = r#"
[[entity]]
name = "mover"
[entity.Transform]
[entity.Collider]
shape = { sphere = { radius = 0.5 } }
[entity.KinematicBody]
[entity.Mover]
"#;
    let mut ws = sim(&ecs, text);
    let xs: Vec<f32> = (0..9)
        .map(|_| {
            ws.step();
            let found = ecs.world().storage::<Mover>().and_then(|all| all.entities().first().copied());
            found.map_or(0.0, |mover| ecs.world().get::<Transform>(mover).unwrap().translation.x)
        })
        .collect();
    // A step is a quarter of a second.
    assert_eq!(xs, [0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 0.0, 1.0]);
}

/// `#[on(collision)]` is given who, and `set_camera` shows the scene through it.
#[test]
fn a_behaviour_hears_what_moves_into_its_trigger() {
    let ecs = Ecs::new();
    let text = r#"
[[entity]]
name = "walker"
[entity.Transform]
translation = [-3, 0, 0]
[entity.Camera]
[entity.Collider]
shape = { sphere = { radius = 0.5 } }
[entity.KinematicBody]
velocity = [4, 0, 0]

[[entity]]
name = "trigger"
[entity.Transform]
[entity.Collider]
shape = { box = { size = [2, 2, 2] } }
trigger = true
[entity.Spotter]
"#;
    let mut ws = sim(&ecs, text);
    (0..12).for_each(|_| ws.step());
    let (walker, trigger) = (named(&ecs, "walker"), named(&ecs, "trigger"));
    let world = ecs.world();
    assert!(world.get::<Transform>(walker).unwrap().translation.x > 3.0, "through it");
    assert_eq!(world.get::<Spotter>(trigger).unwrap().met, [walker]);
    assert!(world.get::<okami_visual::Presented>(walker).is_some());
}
