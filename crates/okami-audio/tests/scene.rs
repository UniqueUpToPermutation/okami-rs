//! The `audio scene` workstream on a thread, as the engine runs it.

use std::{sync::mpsc, time::{Duration, Instant}};

use glam::{Mat4, Vec3};
use okami_audio::{SOUNDS, SentFrame, scene::{self, APPLIED, SCENE_CHANGES, SceneChanges, SceneDelta}};
use okami_block::{Block, Engine, Inbox, Io, Ports, Workstream, WorkstreamThread};
use okami_ecs::{World, WorldTransform};

/// Stands for the audio thread and the sim: hears what each is told.
#[derive(Ports)]
struct Ends {
    #[inbox(provides = SOUNDS)]
    sounds: Inbox<SentFrame>,
    #[inbox(provides = APPLIED)]
    applied: Inbox<SceneDelta>,
    told: mpsc::Sender<()>,
    emptied: mpsc::Sender<SceneDelta>,
}

#[okami_block::block]
impl Block for Ends {
    fn process(&mut self, io: &Io) {
        io.receive(self.applied).for_each(|delta| self.emptied.send(delta).unwrap());
        io.receive(self.sounds).for_each(|_| self.told.send(()).unwrap());
    }
}

/// From a step's changes being mailed to the audio thread having what plays.
/// The time is this machine's: `cargo test --release --workspace --test scene -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn how_long_the_hand_off_takes() {
    for moving in [0, 100, 1000, 10_000] {
        let mut engine = Engine::new();
        let id = engine.add("audio scene", scene::workstream(vec!["master".to_owned()]).unwrap());
        let mail = engine.sender_tag(SCENE_CHANGES).unwrap();
        let ((tell, told), (empty, emptied)) = (mpsc::channel(), mpsc::channel());
        let ends = Ends { sounds: Inbox::default(), applied: Inbox::default(), told: tell, emptied: empty };
        let ends = engine.add("ends", Workstream::build(ends).unwrap());
        let mut ends = engine.take(ends).unwrap();
        let thread = WorkstreamThread::spawn("audio scene", "audio scene", engine.take(id).unwrap()).unwrap();
        let mut sim = World::default();
        let entities: Vec<_> = (0..moving).map(|_| sim.spawn()).collect();
        let (mut took, mut collected) = (Vec::new(), Vec::new());
        let mut delta = Default::default();
        for round in 0..300 {
            for &entity in &entities {
                sim.insert(entity, WorldTransform(Mat4::from_translation(Vec3::X * round as f32)));
            }
            let start = Instant::now();
            sim.collect(&mut delta);
            collected.push(start.elapsed());
            let start = Instant::now();
            mail.send(SceneChanges { delta, ..SceneChanges::default() });
            while told.try_recv().is_err() {
                assert!(start.elapsed() < Duration::from_secs(5), "nothing told");
                ends.step();
            }
            took.push(start.elapsed());
            delta = emptied.try_recv().unwrap_or_default();
            std::thread::sleep(Duration::from_millis(2)); // asleep again, as between steps
        }
        for times in [&mut took, &mut collected] {
            times.sort();
        }
        println!("{moving:>6} moving: hand-off {:?} (99%: {:?}); the sim's part {:?}", took[150], took[297], collected[150]);
        thread.stop().unwrap();
    }
}
