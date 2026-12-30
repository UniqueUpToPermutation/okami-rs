//! The first person character played (docs/design/first-person.md): the example's
//! course, by keys and the mouse as a window gives them.

use std::path::PathBuf;

use glam::Vec3;
use okami_character::{FirstPerson, FirstPersonBody, FirstPersonEyes, FirstPersonState};
use okami_core::{InputEvent, Key, Modifiers, PointerEvent, PointerEventKind, Timestamp};
use okami_ecs::{Entity, Hidden, WorldTransform};
use okami_examples::headless::{Headless, Pace, STEP};
use okami_visual::View;

struct Played {
    headless: Headless,
    player: Entity,
}

impl Played {
    fn start() -> Self {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content/first_person_played");
        let dir = okami_examples::project_dir("first_person");
        let (game, controllers) = (okami_examples::first_person::game, okami_examples::first_person::controllers);
        let mut headless =
            Headless::start_at(&dir, game, controllers, (64, 36), &out, Pace::Rounds { step: STEP, deltas: 2 }).expect("it starts");
        for _ in 0..2000 {
            headless.round().unwrap();
            let player = headless.sim().world().storage::<FirstPersonState>().and_then(|s| s.entities().first().copied());
            if let Some(player) = player {
                let mut played = Self { headless, player };
                // The course's meshes come, and it lands.
                played.rounds(60);
                return played;
            }
        }
        panic!("no character");
    }

    fn rounds(&mut self, n: usize) {
        for _ in 0..n {
            self.headless.round().unwrap();
        }
    }

    fn feet(&self) -> Vec3 {
        self.headless.sim().world().get::<WorldTransform>(self.player).unwrap().matrix().w_axis.truncate()
    }

    fn state(&self) -> FirstPersonState {
        *self.headless.sim().world().get::<FirstPersonState>(self.player).unwrap()
    }

    fn eyes(&self) -> (Entity, glam::Mat4) {
        let world = self.headless.sim().world();
        let eyes = world.storage::<FirstPersonEyes>().unwrap().entities()[0];
        (eyes, world.get::<WorldTransform>(eyes).unwrap().matrix())
    }

    /// Turned right by this many degrees.
    fn turn(&self, degrees: f32) {
        let kind = PointerEventKind::Motion { dx: degrees / FirstPerson::default().sensitivity, dy: 0.0 };
        self.headless.input(InputEvent::Pointer(PointerEvent { time: Timestamp::default(), kind, modifiers: Modifiers::NONE }));
    }

    /// Put somewhere, looking along −z again.
    fn put(&mut self, at: Vec3) {
        let mut world = self.headless.sim().world_mut();
        let transform = *world.get::<okami_visual::Transform>(self.player).unwrap();
        world.insert(self.player, okami_visual::Transform { translation: at, ..transform });
        let state = *world.get::<FirstPersonState>(self.player).unwrap();
        world.insert(self.player, FirstPersonState { yaw: 0.0, pitch: 0.0, ..state });
        drop(world);
        self.rounds(20);
    }
}

#[test]
fn the_first_person_character_goes_through_its_course() {
    let _alone = crate::alone();
    let mut played = Played::start();
    let start = played.feet();
    assert!((start - Vec3::new(0.0, 0.01, 10.0)).length() < 0.02, "it stands where it was placed: {start}");

    // Looked through, and its own body not in the way.
    let (eyes, at) = played.eyes();
    assert!((at.w_axis.y - start.y - 1.65).abs() < 1e-3, "{at}");
    {
        let world = played.headless.sim().world();
        assert!(world.get::<View>(eyes).is_some());
        let body = world.storage::<FirstPersonBody>().unwrap().entities()[0];
        assert!(world.get::<Hidden>(body).is_some());
    }

    // Forwards, then a quarter turn right: the same key goes along +x.
    played.headless.key(Key::KeyW, true);
    played.rounds(30);
    let walked = played.feet();
    assert!((start.z - walked.z - 3.7).abs() < 0.4 && walked.x.abs() < 1e-3, "8 m/s for half a second: {walked}");
    played.turn(90.0);
    played.rounds(1);
    let ahead = -played.eyes().1.z_axis.truncate();
    assert!(ahead.abs_diff_eq(Vec3::X, 1e-4), "it looks there in the very next step: {ahead}");
    played.rounds(30);
    assert!(played.feet().x > 1.5, "{}", played.feet());
    played.headless.key(Key::KeyW, false);
    played.rounds(20);
    let stopped = played.feet();
    played.rounds(10);
    assert!(played.feet().distance(stopped) < 1e-3, "it stops");

    // A jump, once a press, 1.1 high.
    played.headless.key(Key::Space, true);
    let mut top = 0f32;
    for _ in 0..60 {
        played.rounds(1);
        top = top.max(played.feet().y);
    }
    played.headless.key(Key::Space, false);
    assert!((top - 1.1).abs() < 0.1, "{top}");
    assert!(played.feet().y < 0.02, "and down again");

    // Up the stairs; the eyes go up smoothly though the feet don't.
    played.put(Vec3::new(-6.0, 0.02, 3.5));
    played.headless.key(Key::KeyW, true);
    let (mut feet, mut eyes) = (played.feet().y, played.eyes().1.w_axis.y);
    let (mut feet_most, mut eyes_most) = (0f32, 0f32);
    for _ in 0..60 {
        played.rounds(1);
        let (f, e) = (played.feet().y, played.eyes().1.w_axis.y);
        (feet_most, eyes_most) = (feet_most.max(f - feet), eyes_most.max(e - eyes));
        (feet, eyes) = (f, e);
    }
    played.headless.key(Key::KeyW, false);
    assert!((feet - 1.51).abs() < 0.02, "on the deck: {feet}");
    assert!(feet_most > 0.12 && eyes_most < 0.7 * feet_most, "a stair at once: feet {feet_most}, eyes {eyes_most}");
}

#[test]
fn it_crouches_through_a_low_passage_and_stands_up_only_after_it() {
    let _alone = crate::alone();
    let mut played = Played::start();
    played.put(Vec3::new(-9.0, 0.02, 11.0));
    played.headless.key(Key::KeyW, true);
    played.rounds(60);
    assert!(played.feet().z > 10.2, "too tall for it: {}", played.feet());
    played.headless.key(Key::ControlLeft, true);
    played.rounds(40);
    let inside = played.feet();
    assert!((6.5..9.8).contains(&inside.z), "in the passage: {inside}");
    assert!((played.eyes().1.w_axis.y - inside.y - 0.95).abs() < 1e-3);
    // Let go in there: it stays down.
    played.headless.key(Key::ControlLeft, false);
    played.headless.key(Key::KeyW, false);
    played.rounds(30);
    assert!(played.state().height < 1.3, "{:?}", played.state());
    played.headless.key(Key::KeyW, true);
    played.rounds(150);
    assert!(played.feet().z < 5.5, "{}", played.feet());
    assert_eq!(played.state().height, FirstPerson::default().standing_height, "up again outside");
}
