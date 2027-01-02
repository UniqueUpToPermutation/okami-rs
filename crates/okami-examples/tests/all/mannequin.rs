//! Characters from a glTF file posed by its clips (docs/design/third-person.md):
//! the example `mannequin`, played and in the scene editor.

use std::path::PathBuf;

use glam::{Mat4, Vec3};
use okami_ecs::{Entity, Name, World};
use okami_examples::headless::Headless;
use okami_sim::ClipPlayer;
use okami_visual::{Pose, skinned_mesh::SkinnedDraw};

/// The entity called `name`.
fn named(world: &World, name: &str) -> Option<Entity> {
    world.storage::<Name>()?.iter().find(|(_, n)| n.as_str() == name).map(|(e, _)| e)
}

/// Where `joint` of the character `name` is, from its feet; `None` until it's posed.
fn joint(world: &World, name: &str, joint: &str) -> Option<Vec3> {
    let character = named(world, name)?;
    let pose = world.get::<Pose>(character)?;
    let draws = world.storage::<SkinnedDraw>()?;
    let mut worn = draws.iter().filter(|(e, _)| world.marked_by::<Pose>(*e) == Some(character));
    let skeleton = worn.next()?.1.skeleton.get()?;
    let mut places: Vec<Mat4> = Vec::new();
    skeleton.model_space(pose.joints(), &mut places);
    let joint = skeleton.names.iter().position(|n| n == joint)?;
    Some(places[joint].w_axis.truncate())
}

fn out(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join(name)
}

#[test]
fn a_walking_character_puts_one_foot_before_the_other() {
    let _alone = crate::alone();
    let mut headless =
        Headless::start(&okami_examples::project_dir("mannequin"), okami_examples::mannequin::game, (64, 36), &out("mannequin_played"), 2).unwrap();
    let mut ahead = Vec::new();
    for _ in 0..2000 {
        headless.round().unwrap();
        let world = headless.sim().world();
        let at = |j| joint(&world, "walk", j);
        let (Some(left), Some(right), Some(head)) = (at("foot_l"), at("foot_r"), at("Head")) else { continue };
        assert!((1.4..1.8).contains(&head.y), "upright, in metres: {head}");
        ahead.push((left - right).z);
        if ahead.len() == 160 {
            break; // two rounds of its clip, 1.33 s
        }
    }
    assert_eq!(ahead.len(), 160, "it's never posed");
    let crossings = ahead.windows(2).filter(|w| (w[0] > 0.0) != (w[1] > 0.0)).count();
    assert!((3..=5).contains(&crossings), "two steps a round: {crossings}");
    assert!(ahead.iter().any(|&a| a > 0.3) && ahead.iter().any(|&a| a < -0.3));

    // The renderer has the pose, one for both of its meshes.
    let scene = headless.scene().world();
    assert_eq!(scene.storage::<Pose>().map(|s| s.len()), Some(5));
    assert_eq!(scene.storage::<SkinnedDraw>().map(|s| s.len()), Some(10));
}

#[test]
fn in_the_editor_a_character_stands_where_its_clip_starts() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, okami_examples::mannequin::game);
    let scene = "scenes/main.scene.toml";
    let project = okami_examples::project_dir("mannequin");
    let mut session = okami_editor::Session::start(&project, &registry, Some(&out("mannequin_edited")), Some(scene)).expect("the helper starts");
    session.resize(64, 36);
    let text = std::fs::read_to_string(project.join("content").join(scene)).unwrap();
    session.scene(&text).unwrap();
    for _ in 0..500 {
        session.render().ok();
        if joint(&session.world(), "jog", "foot_l").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let world = session.world();
    let player = world.get::<ClipPlayer>(named(&world, "jog").unwrap()).unwrap();
    let draws = world.storage::<SkinnedDraw>().unwrap();
    let skeleton = draws.iter().next().unwrap().1.skeleton.get().unwrap();
    let clip = player.clip.get().expect("loaded");
    let mut pose = Vec::new();
    clip.pose(player.start, skeleton, &clip.bind(skeleton), &mut pose);
    assert_eq!(world.get::<Pose>(named(&world, "jog").unwrap()).unwrap().joints(), pose);
}
