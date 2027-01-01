//! The cutscene played (`projects/cutscene`): walking into the trigger shows the game
//! through another camera and holds the player still, until the gate is open.

use std::path::PathBuf;

use glam::Vec3;
use okami_character::{FirstPerson, FirstPersonEyes};
use okami_core::Key;
use okami_ecs::{Disabled, Entity, Name, ParentQuery, Query, WorldTransform};
use okami_examples::headless::{Headless, Pace, STEP};
use okami_visual::CameraQuery;

fn named(headless: &Headless, name: &str) -> Entity {
    let world = headless.sim().world();
    let found = world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == name).map(|(e, _)| e);
    found.unwrap_or_else(|| panic!("no {name}"))
}

/// Which camera the renderer draws the game through.
fn shown(headless: &Headless) -> Option<Entity> {
    let (mut cameras, mut parents, mut disabled) = (CameraQuery::default(), ParentQuery::default(), Query::<(Disabled,)>::default());
    cameras.refresh_from(headless.scene());
    parents.refresh_from(headless.scene());
    disabled.refresh_from(headless.scene());
    okami_visual::active_views(&cameras, &parents.view(), &disabled.view()).first().and_then(|view| view.camera)
}

#[test]
fn walking_into_the_trigger_starts_the_cutscene() {
    let _alone = crate::alone();
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content/cutscene_played");
    let (game, controllers) = (okami_examples::cutscene::game, okami_examples::first_person::controllers);
    let pace = Pace::Rounds { step: STEP, deltas: 2 };
    let mut headless = Headless::start_at(&okami_examples::project_dir("cutscene"), game, controllers, (64, 36), &out, pace).expect("it starts");
    let started = |h: &Headless| h.sim().world().storage::<FirstPersonEyes>().is_some_and(|s| !s.entities().is_empty());
    (0..2000).find(|_| {
        headless.round().unwrap();
        started(&headless)
    });
    assert!(started(&headless), "no character");
    (0..60).for_each(|_| headless.round().unwrap());

    let eyes = headless.sim().world().storage::<FirstPersonEyes>().unwrap().entities()[0];
    let [player, gate, camera] = ["player", "gate", "cutscene camera"].map(|name| named(&headless, name));
    let at = |h: &Headless, e| h.sim().world().get::<WorldTransform>(e).unwrap().matrix().w_axis.truncate();
    let frozen = |h: &Headless| h.sim().world().get::<FirstPerson>(player).unwrap().frozen;
    assert_eq!(shown(&headless), Some(eyes), "through the player's own");

    // Walking, W held all along.
    headless.key(Key::KeyW, true);
    let began = (0..120).find(|_| {
        headless.round().unwrap();
        frozen(&headless)
    });
    assert!(began.is_some(), "never started: the player is at {}", at(&headless, player));
    let z = at(&headless, player).z;
    assert!((2.9..3.9).contains(&z), "as it enters the trigger, which doesn't stop it: {z}");
    (0..30).for_each(|_| headless.round().unwrap());
    assert_eq!(shown(&headless), Some(camera));
    let (stood, flown) = (at(&headless, player), at(&headless, camera));
    (0..120).for_each(|_| headless.round().unwrap());
    assert!(at(&headless, player).distance(stood) < 1e-3, "held still, though the key is down");
    assert!(at(&headless, camera).distance(flown) > 0.5, "the camera flies");

    // Six seconds from its start, the player's again, and the gate stays open.
    let ended = (0..300).find(|_| {
        headless.round().unwrap();
        !frozen(&headless)
    });
    assert!(ended.is_some(), "it never ends");
    (0..4).for_each(|_| headless.round().unwrap());
    assert_eq!(shown(&headless), Some(eyes));
    (0..90).for_each(|_| headless.round().unwrap());
    assert!(at(&headless, gate).abs_diff_eq(Vec3::new(0.0, -1.55, -2.0), 1e-3), "{}", at(&headless, gate));
    assert!(at(&headless, player).z < -3.0, "through the gate: {}", at(&headless, player));

    // Back through the trigger: once is enough.
    headless.key(Key::KeyW, false);
    headless.key(Key::KeyS, true);
    (0..150).for_each(|_| {
        headless.round().unwrap();
        assert!(!frozen(&headless));
    });
    assert!(at(&headless, player).z > 4.0, "{}", at(&headless, player));
    assert_eq!(shown(&headless), Some(eyes));
}
