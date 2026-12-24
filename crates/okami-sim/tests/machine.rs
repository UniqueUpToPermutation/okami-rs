//! A scene's state machine played by the sim (docs/design/state-machines.md):
//! its initial state's animation plays from the start; the game fires a
//! trigger (`TrackControl::fire`) and the values blend into the next state's.
//! A file of its own: the registries are global, one process per file.

use std::sync::Arc;

use okami_block::{Block, In, Io, Out, Ports, Workstream};
use okami_ecs::{Ecs, Name, PrefabBackend, PrefabImporter, PrefabParams, TrackControl};
use okami_sim::{GameBlock, SIM_STEP, SimParallel, SimSettings, SimStep};
use okami_visual::{
    Transform,
    okami_asset::{
        ContentPort, Registry,
        import::{Importer, LoadContext},
    },
};

/// `ball` slides along x, 1 per second, while `moving`; `halt` blends it
/// over a second into `resting` (no animations: the file's x, 0).
const SCENE: &str = r#"
[[entity]]
name = "ball"
[entity.Transform]

[[animation]]
name = "slide"
length = 10

[[track]]
animation = "slide"
entity = "ball"
field = "Transform"
keys = [{ time = 0, translation = [0, 0, 0], interpolation = "linear" }, { time = 10, translation = [10, 0, 0] }]

[[machine]]
name = "ball"
initial = "moving"

[[state]]
machine = "ball"
name = "moving"
animations = ["slide"]

[[state]]
machine = "ball"
name = "resting"

[[transition]]
machine = "ball"
from = "moving"
to = "resting"
trigger = "halt"
duration = 1.0
"#;

/// Fires `halt` on its third step.
#[derive(Ports, Default)]
struct Halt {
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[output]
    tracks: Out<TrackControl>,
    #[state]
    steps: u32,
}

#[okami_block::block]
impl Block for Halt {
    fn process(&mut self, io: &Io) {
        self.steps += 1;
        if self.steps == 3 {
            io.write(self.tracks).fire("ball", "halt");
        }
    }
}

fn sim(ecs: &Ecs) -> Workstream {
    let cx = LoadContext::new(Registry::new());
    let compiled = PrefabImporter::compile(SCENE.as_bytes(), &PrefabParams::default()).unwrap();
    let (front, data) = PrefabImporter::load(&compiled, &cx).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:machine", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    let parallel = SimParallel::default().with_scene(Some(scene)).with_game([GameBlock::new("halt", Halt::default())]);
    okami_sim::workstream_with_parallel(&settings, ecs, parallel).unwrap()
}

#[test]
fn the_initial_state_plays_and_a_fired_trigger_blends_into_the_next() {
    let ecs = Ecs::new();
    let mut ws = sim(&ecs);
    let x = |ecs: &Ecs| {
        let world = ecs.world();
        let ball = world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == "ball").map(|(e, _)| e).unwrap();
        world.get::<Transform>(ball).unwrap().translation.x
    };
    let mut seen = Vec::new();
    for _ in 0..6 {
        ws.step();
        seen.push(x(&ecs));
    }
    // `moving` slides from the start (not autoplayed: the machine plays it).
    assert_eq!(&seen[..3], &[0.0, 0.5, 1.0], "{seen:?}");
    // Fired on step 3: over the next second, `slide` (still going) fades
    // out. Half a second in: half of its 1.5, half of the file's 0.
    assert_eq!(seen[3], 0.75, "half blended: {seen:?}");
    // Then `resting`: the file's value.
    assert_eq!(&seen[4..], &[0.0, 0.0], "{seen:?}");
}

/// `ring` spins a turn every 4 s while `spinning`; `stop` fades it to rest
/// over 4 s, the spin still going as it fades, so it passes halfway round
/// from rest mid-blend.
const SPIN: &str = r#"
[[entity]]
name = "ring"
[entity.Transform]

[[animation]]
name = "spin"
length = 4
loop = true

[[track]]
animation = "spin"
entity = "ring"
field = "Transform"
keys = [
  { time = 0, rotation_degrees = [0, 0, 0], interpolation = "linear" },
  { time = 1, rotation_degrees = [0, 90, 0], interpolation = "linear" },
  { time = 2, rotation_degrees = [0, 180, 0], interpolation = "linear" },
  { time = 3, rotation_degrees = [0, 270, 0], interpolation = "linear" },
  { time = 4, rotation_degrees = [0, 360, 0] },
]

[[machine]]
name = "ring"

[[state]]
machine = "ring"
name = "spinning"
animations = ["spin"]

[[state]]
machine = "ring"
name = "resting"

[[transition]]
machine = "ring"
from = "spinning"
to = "resting"
trigger = "stop"
duration = 4.0
"#;

/// Fires `stop` on its second step.
#[derive(Ports, Default)]
struct Stop {
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[output]
    tracks: Out<TrackControl>,
    #[state]
    steps: u32,
}

#[okami_block::block]
impl Block for Stop {
    fn process(&mut self, io: &Io) {
        self.steps += 1;
        if self.steps == 2 {
            io.write(self.tracks).fire("ring", "stop");
        }
    }
}

#[test]
fn a_spin_fading_to_rest_never_jumps() {
    let ecs = Ecs::new();
    let cx = LoadContext::new(Registry::new());
    let compiled = PrefabImporter::compile(SPIN.as_bytes(), &PrefabParams::default()).unwrap();
    let (front, data) = PrefabImporter::load(&compiled, &cx).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:spin", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    let parallel = SimParallel::default().with_scene(Some(scene)).with_game([GameBlock::new("stop", Stop::default())]);
    let mut ws = okami_sim::workstream_with_parallel(&settings, &ecs, parallel).unwrap();
    let rotation = |ecs: &Ecs| {
        let world = ecs.world();
        let ring = world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == "ring").map(|(e, _)| e).unwrap();
        world.get::<Transform>(ring).unwrap().rotation
    };
    let mut shown = Vec::new();
    for _ in 0..12 {
        ws.step();
        shown.push(rotation(&ecs));
    }
    let degrees = |a: glam::Quat, b: glam::Quat| 2.0 * a.dot(b).abs().min(1.0).acos().to_degrees();
    // 45° a step spinning; fading, it winds back to rest (unevenly: a
    // blend of quaternions doesn't turn at an even rate, up to ~52° a
    // step here). Never a jump: the short way back alone flips 180° on
    // the step it passes halfway round (225°, halfway faded).
    let steps: Vec<f32> = shown.windows(2).map(|w| degrees(w[0], w[1])).collect();
    assert!(steps.iter().all(|&d| d < 60.0), "a jump: {steps:?}");
    assert!(degrees(shown[11], glam::Quat::IDENTITY) < 1e-3, "at rest: {steps:?}");
}
