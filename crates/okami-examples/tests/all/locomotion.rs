//! An animation tree going where its character does (docs/design/third-person.md §2): the
//! example `locomotion`.

use std::path::PathBuf;

use glam::{Mat4, Vec3};
use okami_ecs::{World, WorldTransform};
use okami_examples::{headless::Headless, locomotion::{COURSE, Runner}};
use okami_sim::{TreePlayer, TreeState};
use okami_visual::{Pose, skinned_mesh::SkinnedDraw};

/// Where the feet are in the world.
fn feet(world: &World) -> Option<[Vec3; 2]> {
    let (person, _) = world.storage::<TreePlayer>()?.iter().next()?;
    let (pose, place) = (world.get::<Pose>(person)?, world.get::<WorldTransform>(person)?);
    let skeleton = world.storage::<SkinnedDraw>()?.iter().next()?.1.skeleton.get()?;
    let mut joints: Vec<Mat4> = Vec::new();
    skeleton.model_space(pose.joints(), &mut joints);
    let foot = |name: &str| {
        let joint = skeleton.names.iter().position(|n| n == name)?;
        Some((place.matrix() * joints[joint]).w_axis.truncate())
    };
    Some([foot("ball_l")?, foot("ball_r")?])
}

/// The ball of a foot this high is on the ground (it's 1 to 2 cm up, standing).
const DOWN: f32 = 0.04;

/// On every leg, one of the feet that are down nearly stays where it is, and each comes round.
#[test]
fn whichever_way_it_goes_its_feet_hold_the_ground() {
    let _alone = crate::alone();
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content/locomotion_played");
    let mut headless = Headless::start(&okami_examples::project_dir("locomotion"), okami_examples::locomotion::game, (64, 36), &out, 2).unwrap();
    // For each leg: how far a foot that was down slid, how far the character went meanwhile, steps taken.
    let mut legs = vec![(0.0f32, 0.0f32, 0u32); COURSE.len()];
    let mut last: Option<([Vec3; 2], Vec3, usize)> = None;
    for _ in 0..4000 {
        headless.round().unwrap();
        let world = headless.sim().world();
        let Some(feet) = feet(&world) else { continue };
        let (mover, runner) = world.storage::<Runner>().unwrap().iter().next().unwrap();
        let at = world.get::<WorldTransform>(mover).unwrap().matrix().w_axis.truncate();
        let lower = usize::from(feet[1].y < feet[0].y);
        if let Some((then, was, lower_then)) = last {
            let flat = |v: Vec3| v.with_y(0.0).length();
            // (Once it's up to speed.)
            if runner.time > 0.6 {
                let leg = &mut legs[runner.leg];
                // (Running, there are moments with neither down.
                // Strafing, the one that's swung forward is nearly as low as the one stood on.)
                let down = (0..2).filter(|&i| feet[i].y.max(then[i].y) < DOWN).map(|i| flat(feet[i] - then[i]));
                if let Some(slid) = down.min_by(f32::total_cmp) {
                    leg.0 += slid;
                    leg.1 += flat(at - was);
                }
                leg.2 += u32::from(lower != lower_then);
            }
            if runner.leg == 0 && legs[COURSE.len() - 1].1 > 0.0 {
                break;
            }
        }
        last = Some((feet, at, lower));
    }
    for (leg, (slid, went, steps)) in COURSE.iter().zip(&legs) {
        println!("{:30} slid {slid:5.2} m of {went:5.2} m with a foot down, {steps} steps", leg.name);
    }
    for (leg, &(slid, went, steps)) in COURSE.iter().zip(&legs).filter(|(leg, _)| !leg.jumps) {
        if leg.velocity == [0.0, 0.0] {
            assert!(slid < 0.05, "{}: {slid} m", leg.name);
        } else {
            // (Walking backwards is jogging played slowly: the feet swing low, with neither down.)
            let most = match leg.name {
                "walking backwards" => 0.45,
                _ if leg.velocity[0] == 0.0 => 0.08,
                _ => 0.2,
            };
            assert!(slid < went * most && steps >= 2, "{}: {slid} m of {went} m, {steps} steps", leg.name);
        }
    }
    let world = headless.sim().world();
    assert_eq!(world.storage::<TreeState>().map(|s| s.len()), Some(1));
}

#[test]
fn in_the_editor_a_character_stands_as_its_tree_starts() {
    let _alone = crate::alone();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, okami_examples::locomotion::game);
    let scene = "scenes/main.scene.toml";
    let project = okami_examples::project_dir("locomotion");
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content/locomotion_edited");
    let mut session = okami_editor::Session::start(&project, &registry, Some(&out), Some(scene)).expect("the helper starts");
    session.resize(64, 36);
    let text = std::fs::read_to_string(project.join("content").join(scene)).unwrap();
    session.scene(&text).unwrap();
    for _ in 0..500 {
        session.render().ok();
        if feet(&session.world()).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let apart = |session: &okami_editor::Session| feet(&session.world()).map(|[l, r]| (l - r).x.abs());
    let standing = apart(&session).expect("it's posed");
    // What the game would set is typed here: it strafes, staying where it is.
    session.scene(&text.replace("grounded = true", "grounded = true\nvelocity = [-2.3, 0.0]")).unwrap();
    (0..3).for_each(|_| drop(session.render()));
    let strafing = apart(&session).unwrap();
    assert!(strafing > standing + 0.1, "the left foot is furthest to the left: {standing} → {strafing}");
}
