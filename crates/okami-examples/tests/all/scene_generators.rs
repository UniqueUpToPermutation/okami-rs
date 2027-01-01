//! What a generator makes from a scene follows it while it's edited
//! (docs/design/scene-generators.md §2.2), unsaved: in the scene editor and played.

use std::{path::PathBuf, time::Duration};

use okami_ecs::{Name, World, WorldTransform};
use okami_editor::Session;
use okami_protocol::scene::{CsgElement, CsgMode, EditChange, ElementPart, MeshTool, SceneCommand, SceneEvent};
use okami_visual::glam::Vec3;

/// Where every entity named `name…` is, those of a scene's copies too.
fn named(world: &World, name: &str) -> Vec<Vec3> {
    let names = world.storage::<Name>().unwrap();
    let ours = names.iter().filter(|(_, n)| n.as_str() == name || n.as_str().strip_prefix(name).is_some_and(|n| n.trim().parse::<u32>().is_ok()));
    ours.filter_map(|(e, _)| world.get::<WorldTransform>(e)).map(|at| at.matrix().w_axis.truncate()).collect()
}

fn near(places: &[Vec3], at: Vec3) -> bool {
    places.iter().any(|p| p.distance(at) < 1e-3)
}

/// Draw frames until `done`, or for a while.
fn until(session: &mut Session, done: impl Fn(&World) -> bool) -> bool {
    for _ in 0..200 {
        session.render().unwrap();
        if done(&session.world()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// A picture for a look (`OKAMI_PICTURES=<folder>`).
fn picture(session: &mut Session, name: &str) {
    let Some(folder) = std::env::var_os("OKAMI_PICTURES") else { return };
    for _ in 0..8 {
        session.render().unwrap(); // (what a new mesh names may be on its way)
        std::thread::sleep(Duration::from_millis(20));
    }
    let image = session.render().unwrap();
    image::save_buffer(PathBuf::from(folder).join(name), &image.pixels, image.width, image.height, image::ColorType::Rgba8).unwrap();
}

#[test]
fn what_a_generator_makes_from_a_scene_follows_its_edits() {
    let _alone = crate::alone();
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("error")).is_test(true).try_init();
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, okami_examples::garden::game);
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("scene_generators");
    let project = okami_examples::project_dir("garden");
    let scene = "scenes/main.scene.toml";
    let mut session = Session::start(&project, &registry, Some(&out), Some(scene)).unwrap();
    let pictures = std::env::var_os("OKAMI_PICTURES").is_some();
    if pictures { session.resize(1600, 1000) } else { session.resize(160, 120) }
    session.load_file(&project.join("content").join(scene), Some(scene));
    session.set_through(true);

    // (A post stands 0.45 up, in the middle of it.)
    let up = Vec3::Y * 0.45;
    let (was, to) = (Vec3::new(-7.0, 0.0, 2.0), Vec3::new(-10.0, 0.0, 3.0));
    assert!(until(&mut session, |world| named(world, "post").len() > 20), "content's");
    let first = { let world = session.world(); named(&world, "post") };
    assert!(near(&first, was + up) && near(&first, Vec3::new(-0.9, 0.45, 5.4)), "{first:?}");
    let model = session.edited_scene();
    let (fence, path) = (model.named("fence").unwrap().0, model.named("path").unwrap().0);
    session.select(Some(fence as usize));
    picture(&mut session, "1-before.png");

    // A point moved: more posts, along the way it goes now.
    let move_point = |session: &mut Session, step, entity: u32, point: usize, to: &str| {
        let scene = session.edited_scene();
        let entity_now = &scene.entities[&okami_editor::scene::SceneId(entity)];
        let mut positions = entity_now.component("Points").unwrap()["positions"].as_array().unwrap().clone();
        positions[point] = format!("at = {to}").parse::<toml::Table>().unwrap()["at"].clone();
        let change = EditChange::SetField { entity, component: "Points".into(), path: vec!["positions".into()], value: Some(toml::Value::Array(positions).to_string()) };
        let said = session.command(SceneCommand::Edit { step, changes: vec![change] });
        assert!(said.iter().any(|e| matches!(e, SceneEvent::SceneChanged { .. })), "{said:?}");
    };
    move_point(&mut session, 1, fence, 2, "[-10, 0, 3]");
    let wide = |world: &World| {
        let posts = named(world, "post");
        posts.len() > first.len() && near(&posts, to + up)
    };
    assert!(until(&mut session, wide), "{:?}", { let world = session.world(); named(&world, "post") });
    assert_eq!(session.selected(), Some(fence as usize));
    picture(&mut session, "2-fence.png");

    // Undone: as it was.
    session.command(SceneCommand::Undo);
    assert!(until(&mut session, |world| named(world, "post").len() == first.len()));
    session.command(SceneCommand::Redo);
    assert!(until(&mut session, wide));

    // Its end drawn on by a tool, in brush mode: the fence goes on with it.
    let posts = { let world = session.world(); named(&world, "post").len() };
    session.set_brush(true);
    session.set_csg_edit(CsgMode::Point, true);
    let end = CsgElement { entity: fence as usize, part: ElementPart::Vertex(4) };
    for _ in 0..4 {
        session.render().unwrap();
    }
    session.command(SceneCommand::Select { entity: Some(fence as usize), entities: vec![fence as usize], made: None, face: None, elements: vec![end] });
    session.render().unwrap();
    let said = session.mesh_tool(MeshTool::Extend);
    assert!(said.iter().any(|e| matches!(e, SceneEvent::Reshaped { .. })), "{said:?}");
    assert!(until(&mut session, |world| named(world, "post").len() > posts));
    picture(&mut session, "4-extended.png");
    session.set_brush(false);

    // The path, a mesh the scene made has: it, and its lamps.
    let lamps = { let world = session.world(); named(&world, "lamp").len() };
    move_point(&mut session, 2, path, 3, "[-4, 0, -4]");
    assert!(until(&mut session, |world| named(world, "lamp").len() > lamps));
    picture(&mut session, "3-path.png");

    // Played: the same, though nothing's saved.
    assert!(session.play());
    assert!(until(&mut session, |world| named(world, "lamp").len() > lamps && wide(world)));
    session.stop_play();
    session.stop();
}
