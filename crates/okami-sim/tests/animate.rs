//! Scenes' animation tracks played by the sim (docs/design/timeline.md §3):
//! `Animate` moves them with the scene's time, the game starts them by name.

use std::sync::Arc;

use okami_block::{Block, In, Io, Out, Ports, Workstream};
use okami_ecs::{
    Component, ComponentRegistry, Ecs, Name, PrefabBackend, PrefabImporter, PrefabParams, TrackControl, WorldTransform,
};
use okami_sim::{GameBlock, SIM_STEP, SimParallel, SimSettings, SimStep};
use okami_visual::{
    Transform,
    okami_asset::{
        ContentPort, Registry,
        import::{Importer, LoadContext},
    },
};

/// A level, to animate a component that isn't a transform.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
struct Level {
    value: f32,
}
impl Component for Level {}

/// `ball` moves along x, 1 per second, from the start (the main
/// animation); `Level.value` (animation `glow`) waits for the game, then
/// steps to 1 after half a second.
const SCENE: &str = r#"
[[entity]]
name = "ball"
[entity.Transform]
[entity.Level]
value = 0

[[track]]
entity = "ball"
field = "Transform"
keys = [{ time = 0, translation = [0, 0, 0], interpolation = "linear" }, { time = 10, translation = [10, 0, 0] }]

[[animation]]
name = "glow"
autoplay = false

[[track]]
animation = "glow"
entity = "ball"
field = "Level.value"
keys = [{ time = 0, value = 0, interpolation = "constant" }, { time = 0.5, value = 1 }]
"#;

/// Starts the `glow` animation on its third step.
#[derive(Ports, Default)]
struct StartGlow {
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[output]
    tracks: Out<TrackControl>,
    #[state]
    steps: u32,
}

#[okami_block::block]
impl Block for StartGlow {
    fn process(&mut self, io: &Io) {
        self.steps += 1;
        if self.steps == 3 {
            io.write(self.tracks).play("glow");
        }
    }
}

/// Another game block with track control (writing nothing): any number may.
#[derive(Ports, Default)]
struct Quiet {
    #[output]
    tracks: Out<TrackControl>,
}

#[okami_block::block]
impl Block for Quiet {
    fn process(&mut self, _io: &Io) {}
}

fn sim(ecs: &Ecs) -> Workstream {
    ComponentRegistry::global().write().unwrap().add::<Level>("Level").unwrap();
    let cx = LoadContext::new(Registry::new());
    let compiled = PrefabImporter::compile(SCENE.as_bytes(), &PrefabParams::default()).unwrap();
    let (front, data) = PrefabImporter::load(&compiled, &cx).unwrap();
    let registry = Registry::new();
    let scene = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:anim", front, data.clone());
    ecs.world_mut().set_asset(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
    let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.5), ..SimSettings::default() };
    let parallel =
        SimParallel::default().with_scene(Some(scene)).with_game([GameBlock::new("start glow", StartGlow::default()), GameBlock::new("quiet", Quiet::default())]);
    okami_sim::workstream_with_parallel(&settings, ecs, parallel).unwrap()
}

#[test]
fn tracks_play_with_the_scenes_time_and_the_game_starts_them() {
    let ecs = Ecs::new();
    let mut ws = sim(&ecs);
    let ball = |ecs: &Ecs| {
        let world = ecs.world();
        let ball = world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == "ball").map(|(e, _)| e).unwrap();
        (
            world.get::<Transform>(ball).unwrap().translation.x,
            world.get::<WorldTransform>(ball).map(|w| w.0.w_axis.x),
            world.get::<Level>(ball).unwrap().value,
        )
    };
    // Step 1 makes the instance: the scene's time starts. Step 2: half a
    // second on, as the tracks are.
    ws.step();
    ws.step();
    assert_eq!(ball(&ecs), (0.5, Some(0.5), 0.0), "placed the same step");
    // Step 3: the game starts `glow`, from 0.
    ws.step();
    assert_eq!(ball(&ecs), (1.0, Some(1.0), 0.0));
    // Step 4: `glow` is half a second in: 1.
    ws.step();
    assert_eq!(ball(&ecs), (1.5, Some(1.5), 1.0));
}
