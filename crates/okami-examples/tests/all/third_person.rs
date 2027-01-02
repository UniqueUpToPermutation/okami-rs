//! The third person character played (docs/design/third-person.md §3): the
//! example's course, by keys and the mouse as a window gives them.

use std::path::PathBuf;

use glam::{Mat4, Vec3};
use okami_character::{ThirdPerson, ThirdPersonBody, ThirdPersonCamera, ThirdPersonState};
use okami_core::{InputEvent, Key, Modifiers, MouseButton, PointerEvent, PointerEventKind, Timestamp};
use okami_ecs::{Component, Entity, Hidden, Parent, WorldTransform, scene_of};
use okami_examples::headless::{Headless, Pace, STEP};
use okami_sim::{Collider, ColliderShape, KinematicBody, TreePlayer, TreeState};
use okami_visual::{Pose, Transform, View, skinned_mesh::SkinnedDraw};

/// A scene's feet, as its skinned character has them: the balls of the left and the right.
fn balls(played: &Played) -> [Vec3; 2] {
    let world = played.headless.sim().world();
    let (body, _) = world.storage::<TreePlayer>().unwrap().iter().next().unwrap();
    let skeleton = world.storage::<SkinnedDraw>().unwrap().iter().next().unwrap().1.skeleton.get().unwrap();
    let mut joints = Vec::new();
    skeleton.model_space(world.get::<Pose>(body).unwrap().joints(), &mut joints);
    let place = world.get::<WorldTransform>(body).unwrap().matrix();
    ["ball_l", "ball_r"].map(|name| {
        let joint = skeleton.names.iter().position(|n| n == name).unwrap();
        place.transform_point3(joints[joint].w_axis.truncate())
    })
}

/// How high the course's stairs (25 cm each, 40 deep, from z = 2 up towards −z) are there.
fn stair(z: f32) -> f32 {
    0.25 * ((2.0 - z) / 0.4).ceil().clamp(0.0, 6.0)
}

struct Played {
    headless: Headless,
    player: Entity,
}

impl Played {
    fn start() -> Self {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content/third_person_played");
        let dir = okami_examples::project_dir("third_person");
        let (game, controllers) = (okami_examples::third_person::game, okami_examples::first_person::controllers);
        let mut headless =
            Headless::start_at(&dir, game, controllers, (64, 36), &out, Pace::Rounds { step: STEP, deltas: 2 }).expect("it starts");
        for _ in 0..2000 {
            headless.round().unwrap();
            let player = headless.sim().world().storage::<ThirdPersonState>().and_then(|s| s.entities().first().copied());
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

    fn held(&mut self, key: Key, n: usize) {
        self.headless.key(key, true);
        self.rounds(n);
        self.headless.key(key, false);
    }

    fn the<C: Component>(&self) -> Entity {
        self.headless.sim().world().storage::<C>().unwrap().entities()[0]
    }

    fn place(&self, entity: Entity) -> Mat4 {
        self.headless.sim().world().get::<WorldTransform>(entity).unwrap().matrix()
    }

    fn feet(&self) -> Vec3 {
        self.place(self.player).w_axis.truncate()
    }

    /// Which way the model looks.
    fn faces(&self) -> Vec3 {
        self.place(self.the::<ThirdPersonBody>()).z_axis.truncate()
    }

    fn pointer(&self, kind: PointerEventKind) {
        self.headless.input(InputEvent::Pointer(PointerEvent { time: Timestamp::default(), kind, modifiers: Modifiers::NONE }));
    }

    /// The camera turned right by this many degrees.
    fn turn(&self, degrees: f32) {
        self.pointer(PointerEventKind::Motion { dx: degrees / ThirdPerson::default().sensitivity, dy: 0.0 });
    }

    /// Put somewhere, the camera and it looking along −z again.
    fn put(&mut self, at: Vec3) {
        let mut world = self.headless.sim().world_mut();
        let transform = *world.get::<Transform>(self.player).unwrap();
        world.insert(self.player, Transform { translation: at, ..transform });
        world.insert(self.player, ThirdPersonState::default());
        drop(world);
        self.rounds(20);
    }
}

#[test]
fn the_third_person_character_runs_walks_and_strafes() {
    let _alone = crate::alone();
    let mut played = Played::start();
    let start = played.feet();
    assert!((start - Vec3::new(0.0, 0.01, 10.0)).length() < 0.02, "it stands where it was placed: {start}");
    let camera = played.the::<ThirdPersonCamera>();
    assert!(played.headless.sim().world().get::<View>(camera).is_some(), "looked through");
    assert!(played.faces().abs_diff_eq(Vec3::NEG_Z, 1e-4), "seen from behind: {}", played.faces());

    // To the left: it turns there and runs, 5 m/s; the camera goes on looking ahead.
    played.held(Key::KeyA, 60);
    let ran = start.x - played.feet().x;
    assert!((3.9..4.8).contains(&ran), "a second at 5 m/s, but for turning and speeding up: {ran}");
    assert!(played.faces().abs_diff_eq(Vec3::NEG_X, 0.02), "{}", played.faces());
    assert!(played.place(camera).z_axis.truncate().abs_diff_eq(Vec3::Z, 1e-4));
    played.rounds(20);
    let stopped = played.feet();
    played.rounds(10);
    assert!(played.feet().distance(stopped) < 1e-3, "it stops");

    // Shift, and it walks; again, and it runs.
    played.held(Key::ShiftLeft, 1);
    played.held(Key::KeyD, 60);
    let walked = played.feet().x - stopped.x;
    assert!((1.0..1.5).contains(&walked), "a second at 1.5 m/s, but for turning round first: {walked}");
    played.held(Key::ShiftLeft, 1);

    // The right button held: it faces where the camera looks, and goes sideways.
    played.pointer(PointerEventKind::Button { button: MouseButton::Right, pressed: true });
    played.turn(20.0);
    played.headless.key(Key::KeyD, true);
    played.rounds(40);
    let from = played.feet();
    played.rounds(30);
    let went = played.feet() - from;
    let looks = -played.place(camera).z_axis.truncate();
    assert!((went.length() - 1.5).abs() < 0.05, "3 m/s: {went}");
    assert!(went.normalize().dot(looks).abs() < 0.01, "sideways");
    assert!(played.faces().abs_diff_eq(looks, 0.01), "{} {looks}", played.faces());
    played.headless.key(Key::KeyD, false);
    played.pointer(PointerEventKind::Button { button: MouseButton::Right, pressed: false });
}

#[test]
fn its_camera_stays_out_of_walls_and_it_climbs_stairs() {
    let _alone = crate::alone();
    let mut played = Played::start();
    let camera = played.the::<ThirdPersonCamera>();
    let away = |played: &Played| (played.place(camera).w_axis.truncate() - played.feet()).z;
    played.put(Vec3::new(0.0, 0.02, 0.0));
    assert!((away(&played) - 3.4).abs() < 0.01, "{}", away(&played));
    // Its back two metres from the wall (z = 13.5), then as near as it gets.
    played.put(Vec3::new(0.0, 0.02, 11.5));
    assert!((away(&played) - 1.8).abs() < 0.02, "a ball's radius before it: {}", away(&played));
    played.put(Vec3::new(0.0, 0.02, 13.15));
    let hidden = |played: &Played| played.headless.sim().world().get::<Hidden>(played.the::<ThirdPersonBody>()).is_some();
    assert!(hidden(&played), "not in one's own way");
    played.held(Key::KeyW, 60);
    assert!(!hidden(&played));
    assert!((away(&played) - 3.4).abs() < 0.01, "and back out: {}", away(&played));

    // Up the stairs: the camera smoothly, though the feet aren't.
    played.put(Vec3::new(-6.0, 0.02, 3.5));
    let heights = |played: &Played| (played.feet().y, played.place(camera).w_axis.y);
    played.headless.key(Key::KeyW, true);
    let (mut last, mut most) = (heights(&played), (0f32, 0f32));
    for _ in 0..80 {
        played.rounds(1);
        let now = heights(&played);
        most = (most.0.max(now.0 - last.0), most.1.max(now.1 - last.1));
        last = now;
    }
    played.headless.key(Key::KeyW, false);
    assert!((last.0 - 1.51).abs() < 0.02, "on the deck: {}", last.0);
    assert!(most.0 > 0.12 && most.1 < 0.7 * most.0, "a stair at once: {most:?}");
}

#[test]
fn walking_up_the_stairs_its_feet_stand_on_them() {
    let _alone = crate::alone();
    let mut played = Played::start();
    played.put(Vec3::new(-6.0, 0.02, 2.6));
    played.held(Key::ShiftLeft, 1);
    played.headless.key(Key::KeyW, true);
    // How far under the stair's top a foot ever is.
    let mut under: f32 = 0.0;
    for _ in 0..600 {
        played.rounds(1);
        for ball in balls(&played) {
            // (Not as it comes past the edge of one.)
            let edge = ((2.0 - ball.z) / 0.4).fract();
            if (0.25..0.75).contains(&edge) {
                under = under.max(stair(ball.z) - ball.y);
            }
        }
        if played.feet().z < 0.9 {
            break;
        }
    }
    assert!(played.feet().y > 0.7, "walking, it goes up: {}", played.feet());
    assert!(under < 0.08, "a foot is {under} m in a stair");
    // It stops there: each foot on the stair it's over.
    played.headless.key(Key::KeyW, false);
    played.rounds(90);
    for ball in balls(&played) {
        let over = ball.y - stair(ball.z);
        assert!((0.0..0.05).contains(&over), "{over} m over its stair, at {ball}");
    }
}

/// On something that carries it, it goes as fast as it walks there: standing, not at all.
#[test]
fn riding_a_platform_it_stands_still() {
    let _alone = crate::alone();
    let mut played = Played::start();
    let platform = {
        let mut world = played.headless.sim().world_mut();
        let place = Transform::from_translation(Vec3::new(-5.0, 0.5, 10.0));
        let platform = world.spawn();
        let scene = scene_of(played.player, |e| world.get::<Parent>(e).map(|p| p.get()));
        world.insert(platform, Parent::new(scene));
        world.insert(platform, place);
        world.insert(platform, Collider { shape: ColliderShape::Box { size: Vec3::new(8.0, 0.4, 6.0) }, ..Default::default() });
        world.insert(platform, KinematicBody { mass: f32::INFINITY, velocity: Vec3::X * 1.5, ..Default::default() });
        platform
    };
    played.rounds(10); // (solid by then)
    played.put(Vec3::new(-5.0, 0.75, 10.0));
    played.rounds(60);
    let stood = |played: &Played| balls(played).map(|ball| ball - played.place(platform).w_axis.truncate());
    let (then, from) = (stood(&played), played.feet());
    for _ in 0..90 {
        played.rounds(1);
        for (now, then) in stood(&played).into_iter().zip(then) {
            assert!(now.distance(then) < 0.01, "a foot moved on it: {now} from {then}");
        }
    }
    assert!((played.feet().x - from.x - 2.25).abs() < 0.05, "it was carried");

    // Walking across it, the tree goes by how it walks, not by how it's carried as well.
    played.held(Key::ShiftLeft, 1);
    played.headless.key(Key::KeyW, true);
    played.rounds(60);
    let world = played.headless.sim().world();
    let player = world.storage::<TreePlayer>().unwrap().iter().next().unwrap();
    let velocity = player.1.tree.get().unwrap().tree.parameters.iter().position(|p| p.name == "velocity").unwrap();
    let goes = world.get::<TreeState>(player.0).unwrap().place().values[velocity];
    assert!(goes.as_slice()[0].abs() < 0.02 && (goes.as_slice()[1] - 1.5).abs() < 0.02, "{goes:?}");
}
