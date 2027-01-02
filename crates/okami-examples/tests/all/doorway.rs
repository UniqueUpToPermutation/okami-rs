//! A cutscene with a character (docs/design/third-person.md §4, the example `doorway`): keys move
//! it, its tree walks to match, a clip laid over that presses a button, and then it's the player's.

use std::path::PathBuf;

use glam::Vec3;
use okami_character::{ThirdPersonBody, ThirdPersonCamera, ThirdPersonState};
use okami_core::Key;
use okami_ecs::{Animator, Component, Entity, World, WorldTransform};
use okami_examples::headless::{Headless, Pace, STEP};
use okami_visual::{Pose, View, skinned_mesh::SkinnedDraw};

/// Where the joint `name` of the character at `body` is.
fn joint(world: &World, body: Entity, name: &str) -> Vec3 {
    let skeleton = world.storage::<SkinnedDraw>().unwrap().iter().next().unwrap().1.skeleton.get().unwrap();
    let mut joints = Vec::new();
    skeleton.model_space(world.get::<Pose>(body).unwrap().joints(), &mut joints);
    let joint = skeleton.names.iter().position(|n| n == name).unwrap();
    world.get::<WorldTransform>(body).unwrap().matrix().transform_point3(joints[joint].w_axis.truncate())
}

struct Played {
    headless: Headless,
    player: Entity,
}

impl Played {
    fn the<C: Component>(&self) -> Entity {
        self.headless.sim().world().storage::<C>().unwrap().entities()[0]
    }

    fn at(&self, entity: Entity) -> Vec3 {
        self.headless.sim().world().get::<WorldTransform>(entity).unwrap().matrix().w_axis.truncate()
    }

    /// Where a joint of the character is.
    fn joint(&self, name: &str) -> Vec3 {
        joint(&self.headless.sim().world(), self.the::<ThirdPersonBody>(), name)
    }

    /// How far into the cutscene it is: `None` once it's over.
    fn time(&self) -> Option<f32> {
        let world = self.headless.sim().world();
        let (_, animator) = world.storage::<Animator>()?.iter().find(|(_, a)| a.animation_index("opening").is_some())?;
        let opening = animator.animation_index("opening")?;
        animator.acting().iter().find(|l| l.clip == opening).map(|l| l.time)
    }
}

#[test]
fn a_character_walks_up_to_a_door_opens_it_and_then_is_the_players() {
    let _alone = crate::alone();
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content/doorway_played");
    let dir = okami_examples::project_dir("doorway");
    let (game, controllers) = (okami_examples::doorway::game, okami_examples::first_person::controllers);
    let mut headless = Headless::start_at(&dir, game, controllers, (64, 36), &out, Pace::Rounds { step: STEP, deltas: 2 }).expect("it starts");
    let mut player = None;
    for _ in 0..2000 {
        headless.round().unwrap();
        player = headless.sim().world().storage::<ThirdPersonState>().and_then(|s| s.entities().first().copied());
        if player.is_some() && headless.sim().world().storage::<SkinnedDraw>().is_some_and(|s| !s.is_empty()) {
            break;
        }
    }
    let mut played = Played { headless, player: player.expect("a character") };
    // What the keys say, and how the character is meanwhile.
    let (mut last, mut slid, mut went, mut reached) = (None, 0.0, 0.0, f32::MAX);
    while let Some(time) = played.time() {
        let at = played.at(played.player);
        let now = [at, played.joint("ball_l"), played.joint("ball_r")];
        assert!(now[1].y.min(now[2].y) < 0.25, "it walks on the floor: {now:?}");
        if let Some(was) = last.replace(now) {
            let by = |k: usize| (now[k] - was[k]).with_y(0.0).length();
            // (Walking on from the button: one foot is always down.)
            if time > 6.0 {
                went += by(0);
                slid += by(1).min(by(2));
            }
            assert!(by(0) < 0.07, "at {time}: no jump, {was:?} {now:?}");
        }
        let hand = played.joint("hand_l");
        match time {
            4.2..5.6 => assert!(at.distance(Vec3::new(1.65, 0.01, -1.12)) < 1e-3, "before the button at {time}: {at}"),
            7.9..8.1 => assert!(at.x.abs() < 0.3 && at.z < -2.0, "through the door at {time}: {at}"),
            _ => {}
        }
        reached = hand.distance(Vec3::new(1.5, 1.3, -1.8)).min(reached);
        played.headless.round().unwrap();
    }
    assert!(reached < 0.2, "its hand's joint from the button: {reached}");
    assert!(slid < 0.15 * went, "its feet hold the ground: {slid} m of {went} m");

    // And it's the player's: no jump, through their own camera, and it runs when told to.
    let rounds = |played: &mut Played, n: usize| (0..n).for_each(|_| played.headless.round().unwrap());
    rounds(&mut played, 20);
    let end = played.at(played.player);
    assert!(end.distance(Vec3::new(0.0, 0.01, -5.0)) < 0.05, "{end}");
    let camera = played.the::<ThirdPersonCamera>();
    assert!(played.headless.sim().world().get::<View>(camera).is_some(), "seen through its own camera");
    played.headless.key(Key::KeyW, true);
    rounds(&mut played, 30);
    let ran = end.z - played.at(played.player).z;
    assert!((1.5..2.5).contains(&ran), "half a second at 5 m/s, but for speeding up: {ran}");
}

/// The playhead dragged about: the character stands, walks and reaches as it does then, its feet down.
#[test]
fn in_the_editor_the_playhead_shows_it_walk_and_press() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, okami_examples::doorway::game);
    let scene = "scenes/main.scene.toml";
    let project = okami_examples::project_dir("doorway");
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content/doorway_edited");
    let mut session = okami_editor::Session::start(&project, &registry, Some(&out), Some(scene)).expect("the helper starts");
    session.resize(64, 36);
    session.scene(&std::fs::read_to_string(project.join("content").join(scene)).unwrap()).unwrap();
    for _ in 0..500 {
        session.render().ok();
        let world = session.world();
        if world.storage::<SkinnedDraw>().is_some_and(|s| !s.is_empty()) && world.storage::<Pose>().is_some_and(|s| !s.is_empty()) {
            break;
        }
        drop(world);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // The left hand and both feet, in the world.
    let mut at = |time: f32| {
        session.set_time(time, Some("opening".into()));
        (0..3).for_each(|_| drop(session.render()));
        let world = session.world();
        ["hand_l", "ball_l", "ball_r"].map(|name| joint(&world, world.storage::<ThirdPersonBody>().unwrap().entities()[0], name))
    };
    let apart = |[_, l, r]: [Vec3; 3]| (l - r).with_y(0.0).length();
    let button = Vec3::new(1.5, 1.3, -1.8);
    let pressing = at(4.8);
    assert!(pressing[0].distance(button) < 0.25, "{pressing:?}");
    let running = (0..6).map(|i| apart(at(1.8 + 0.1 * i as f32))).fold(0.0, f32::max);
    assert!(running > 0.9, "strides, running: {running}");
    let again = at(4.8);
    assert!(pressing.iter().zip(&again).all(|(a, b)| a.distance(*b) < 1e-3), "the same, whichever way one came: {pressing:?} {again:?}");
    let start = at(0.0);
    assert!(apart(start) < 0.7 && start[0].y < 1.0, "it stands: {start:?}");
}
