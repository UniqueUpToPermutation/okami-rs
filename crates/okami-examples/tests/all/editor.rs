//! The scene editor's helper (okami-editor) on a real project: a scene from
//! text, drawn offscreen through the editor's camera, an entity moved,
//! turned and scaled with the gizmo, a text that doesn't load refused,
//! entities picked by clicking. One test, and one
//! session in it.

use std::{path::PathBuf, thread, time::Duration};

use okami_editor::{GizmoMode, Handle, Image, Session};
use okami_geometry::{CsgOp, MeshData, PrimitiveShape};
use okami_protocol::scene::{BrushBase, PaintShape, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, Snap};
use okami_visual::{Camera, Transform, glam::Vec2};

const WIDTH: u32 = 200;
const HEIGHT: u32 = 150;

/// A camera, and a red cube at the origin (with the game's component).
const SCENE: &str = r##"
[[entity]]
name = "camera"
[entity.Transform]
translation = [0, 1.5, 4]
rotation_degrees = [-20.556, 0, 0]
[entity.Camera]

[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]
[entity.MeshDraw]
mesh = "#cube.mesh"
material = "#cube.material"
color = [1, 0, 0, 1]
[entity.Orbit]
index = 0
"##;

/// The marker face brush type's properties: none.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Marker {}

fn session() -> Session {
    let mut registry = okami_engine::Registry::new();
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    // A game with a component of its own (`Orbit`): static_mesh's has none
    // now its motion is tracks; text's game needs nothing loaded.
    okami_sim::register_with_game(&mut registry, |game| {
        okami_examples::text::game(game)?;
        game.add("mesh data in the editor", MeshOfItsOwn::default);
        // One block runs in the editor too, one only when played (sim_blocks_in_the_editor).
        game.add("marks in the editor", || Marks { editor: true, ..Marks::default() });
        game.add("marks when played", Marks::default);
        // A voxel brush type: a crate's box, drawn as the scene's cube
        // (voxels_in_the_editor_and_play, made_entities_are_picked_and_moved).
        let mesh = okami_examples::load::<okami_visual::okami_asset::Mesh>(game, "scenes/main.scene.toml#cube.mesh")?;
        let material = okami_examples::load::<okami_visual::okami_asset::Material>(game, "scenes/main.scene.toml#cube.material")?;
        let (mesh_for_tiles, material_for_tiles) = (mesh.clone(), material.clone());
        game.voxel_brush_fn("crate", 0, move |event| {
            let at = event.now.centre(event.cell);
            let draw = okami_visual::static_mesh::MeshDraw::new(mesh.clone(), material.clone());
            vec![okami_sim::brush::MadeEntity::new("box").with(okami_visual::Transform::from_translation(at)).with(draw)]
        })
        // In the palette: the second of an atlas of 4 × 2.
        .icon(okami_sim::brush::BrushIcon::image("textures/icons.png").cell(1, 0, 4, 2))
        .set("crates");
        // A pixel brush type: a flat tile (pixel_painting).
        let (mesh, material) = (mesh_for_tiles, material_for_tiles);
        game.pixel_brush_fn("tile", 0, move |event| {
            let at = event.now.centre(event.cell);
            let draw = okami_visual::static_mesh::MeshDraw::new(mesh.clone(), material.clone());
            let place = okami_visual::Transform { scale: okami_visual::glam::Vec3::new(1.0, 1.0, 0.1), ..okami_visual::Transform::from_translation(at) };
            vec![okami_sim::brush::MadeEntity::new("tile").with(place).with(draw)]
        })
        .set("tiles");
        // A face brush type: a crate on the face, beside it
        // (csg_brush_mode_hides_what_faces_made).
        let (mesh, material) = (
            okami_examples::load::<okami_visual::okami_asset::Mesh>(game, "scenes/main.scene.toml#cube.mesh")?,
            okami_examples::load::<okami_visual::okami_asset::Material>(game, "scenes/main.scene.toml#cube.material")?,
        );
        game.face_brush_type::<Marker>("marker", move |_, face| {
            let at = face.centre + face.normal * 0.5;
            let draw = okami_visual::static_mesh::MeshDraw::new(mesh.clone(), material.clone());
            okami_sim::FaceMade {
                look: Some(okami_sim::MaterialBrush::default()),
                entities: vec![okami_sim::brush::MadeEntity::new("crate").with(okami_visual::Transform::from_translation(at)).with(draw)],
            }
        });
        Ok(())
    });
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("editor");
    let mut session =
        Session::start(&project(), &registry, Some(&out), Some("scenes/main.scene.toml"))
            .expect("the helper starts");
    session.resize(WIDTH, HEIGHT);
    session
}

/// static_mesh's project with a layer over the scene, `weapon`
/// (layers_are_edited_where_they_are_seen).
fn project() -> PathBuf {
    let (from, to) = (okami_examples::project_dir("static_mesh"), PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("editor_project"));
    for part in ["config", "content"] {
        crate::copy(&from.join(part), &to.join(part));
    }
    std::fs::copy(from.join("okami.toml"), to.join("okami.toml")).unwrap();
    let config = to.join("config/render.toml");
    let mut text = String::new();
    text.push_str("layers = [\"scene\", \"weapon\"]\npasses = [{ type = \"color\" }, { type = \"transparent\" }, ");
    text.push_str("{ type = \"color\", layer = \"weapon\", depth = \"clear\" }, { type = \"transparent\", layer = \"weapon\" }]\n");
    std::fs::write(config, text).unwrap();
    std::fs::create_dir_all(to.join("config/profiles/render")).unwrap();
    std::fs::write(to.join("config/profiles/render/plain.toml"), "").unwrap();
    // Ground (terrain_is_picked_and_outlined).
    crate::copy(&okami_examples::project_dir("terrain").join("content/terrain"), &to.join("content/terrain"));
    // An effect (the_orbit_view_has_the_scene_cameras_effects): only the green.
    let effect = "[generators.green.nodes]\npicture = { op = \"picture\", uv = \"screen_uv\" }\n[generators.green.outputs.material]\nop = \"material\"\ndomain = \"post\"\ncolor = { op = \"vec3\", x = 0.0, y = \"picture.x\", z = 0.0 }\n";
    std::fs::write(to.join("content/green.material.toml"), effect).unwrap();
    // Green, its right half see-through.
    let half = image::RgbaImage::from_fn(16, 16, |x, _| image::Rgba([0, 255, 0, if x < 8 { 255 } else { 0 }]));
    half.save(to.join("content/textures/half.png")).unwrap();
    // It again, twice in one material, one of them with sharp pixels: the
    // colour is one's (the other's, read where it's solid, only tints it).
    let twice = |color: &str| {
        format!(
            "[generators.twice.parameters]\npixels = {{ type = \"texture\", default = \"textures/half.png\", filter = \"nearest\" }}\n\
             smooth = {{ type = \"texture\", default = \"textures/half.png\" }}\n\
             [generators.twice.outputs.material]\nop = \"material\"\ndomain = \"sprite\"\nblend = \"alpha\"\ncolor = {color}\n"
        )
    };
    let sample = |op: &str, texture: &str, uv: &str| format!("{{ op = \"{op}\", texture = \"{texture}\", uv = {uv} }}");
    for (name, op, shown, other) in [
        ("sharp", "sample", "pixels", "smooth"),
        ("smooth", "sample", "smooth", "pixels"),
        // Through a function, which is given the sampler too.
        ("sharp_inside", "engine:functions/sample_inside", "pixels", "smooth"),
        ("smooth_inside", "engine:functions/sample_inside", "smooth", "pixels"),
    ] {
        let color = format!("{{ op = \"mul\", a = {}, b = {} }}", sample(op, shown, "\"uv\""), sample("sample", other, "[0.25, 0.5]"));
        std::fs::write(to.join(format!("content/{name}.material.toml")), twice(&color)).unwrap();
    }
    to
}

/// Entities with an `Orbit`, neither drawn nor given a mesh yet.
type Bare = okami_ecs::Query<(okami_examples::Orbit, okami_ecs::Without<okami_visual::static_mesh::MeshDraw>, okami_ecs::Without<okami_geometry::Points>)>;

/// Gives every entity with an `Orbit` that draws nothing a
/// pyramid's mesh data, as a game's block may.
#[derive(okami_block::Ports, Default)]
struct MeshOfItsOwn {
    #[input]
    orbits: okami_block::In<Bare>,
    #[output(initial = okami_ecs::Store::derived())]
    points: okami_block::Out<okami_ecs::Store<okami_geometry::Points>>,
    #[output(initial = okami_ecs::Store::derived())]
    edges: okami_block::Out<okami_ecs::Store<okami_geometry::EdgeTopology>>,
    #[output(initial = okami_ecs::Store::derived())]
    faces: okami_block::Out<okami_ecs::Store<okami_geometry::FaceTopology>>,
}

#[okami_block::block]
impl okami_block::Block for MeshOfItsOwn {
    fn in_editor(&self) -> bool {
        true
    }

    fn process(&mut self, io: &okami_block::Io) {
        use okami_visual::glam::Vec3;
        for (entity, _) in io.read(self.orbits).view().iter() {
            let points = [Vec3::new(-2.0, 0.0, 2.0), Vec3::new(2.0, 0.0, 2.0), Vec3::new(0.0, 0.0, -2.0), Vec3::Y];
            let faces = [[0u32, 1, 3], [1, 2, 3], [2, 0, 3], [0, 2, 1]].map(|f| vec![f.to_vec()]);
            let mesh = okami_geometry::MeshData::from_loops(points.to_vec(), &faces).unwrap();
            io.write(self.points).set(entity, mesh.points);
            io.write(self.edges).set(entity, mesh.edges);
            io.write(self.faces).set(entity, mesh.faces);
        }
    }
}

/// Which blocks marked an entity: one that runs in the editor too, or one
/// only when played.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Marked {
    editor: bool,
    played: bool,
}

impl okami_ecs::Component for Marked {}

/// Marks every entity with a `Transform` as seen by it.
#[derive(okami_block::Ports, Default)]
struct Marks {
    #[input]
    seen: okami_block::In<okami_ecs::Query<(okami_visual::Transform, Option<Marked>)>>,
    #[output]
    marks: okami_block::Out<okami_ecs::Store<Marked>>,
    editor: bool,
}

#[okami_block::block]
impl okami_block::Block for Marks {
    fn in_editor(&self) -> bool {
        self.editor
    }

    fn process(&mut self, io: &okami_block::Io) {
        let seen = io.read(self.seen);
        let mut marks = io.write(self.marks);
        for (entity, (_, marked)) in seen.view().iter() {
            let mut marked = marked.copied().unwrap_or_default();
            let before = marked;
            if self.editor {
                marked.editor = true;
            } else {
                marked.played = true;
            }
            if marked != before {
                marks.set(entity, marked);
            }
        }
    }
}

/// A game block that says it runs in the editor runs there; one that
/// doesn't, only when played.
fn sim_blocks_in_the_editor(session: &mut Session) {
    assert_eq!(session.scene(SCENE), Ok(2));
    for _ in 0..3 {
        session.render().unwrap();
    }
    let world = session.world();
    let marks: Vec<Marked> = world.entities().filter_map(|e| world.get::<Marked>(e).copied()).collect();
    assert!(!marks.is_empty() && marks.iter().all(|m| m.editor), "the editor ran the block that says so: {marks:?}");
    assert!(marks.iter().all(|m| !m.played), "and not the other: {marks:?}");
}

fn pixel(image: &Image, at: Vec2) -> [u8; 3] {
    let i = ((at.y.round() as u32 * image.width + at.x.round() as u32) * 4) as usize;
    [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
}

/// Frames until the centre is drawn on (what the scene names is loaded
/// by content, on its own thread).
fn render_until_drawn(session: &mut Session) -> Image {
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    for _ in 0..500 {
        let image = session.render().expect("a frame");
        assert_eq!((image.width, image.height), (WIDTH, HEIGHT));
        if pixel(&image, centre).iter().any(|&c| c > 40) {
            return image;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("the cube was never drawn");
}

fn pointer(kind: PointerKind, at: Vec2) -> Pointer {
    Pointer { kind, x: at.x, y: at.y, button: PointerButton::Left, shift: false, ctrl: false, space: false, alt: false, delta: 0.0 }
}

/// A gizmo drag from `from` to `to`: moving, then what it changed.
fn drag(session: &mut Session, from: Vec2, to: Vec2) -> Vec<SceneEvent> {
    assert!(session.pointer(pointer(PointerKind::Down, from)).is_empty());
    let halfway = from.lerp(to, 0.5);
    assert_eq!(session.pointer(pointer(PointerKind::Move, halfway)), [SceneEvent::Moving { entity: 1 }]);
    assert!(session.pointer(pointer(PointerKind::Move, to)).is_empty());
    session.pointer(pointer(PointerKind::Up, to))
}

#[test]
fn a_scene_from_text_is_drawn_and_its_entities_moved_turned_and_scaled_with_the_gizmo() {
    let _alone = crate::alone();
    let mut session = session();
    assert!(okami_editor::components().iter().any(|c| c == "Orbit"), "the game's components are registered");
    sim_blocks_in_the_editor(&mut session);
    // A voxel grid's cells and its brushes' palette are painted, not typed: Properties
    // isn't told of them.
    assert_eq!(okami_editor::tool_fields()["VoxelGrid"], ["cells", "channels"]);
    assert_eq!(okami_editor::tool_fields()["BrushSets"], ["palette"]);
    use okami_protocol::scene::FieldMark;
    let marks = okami_editor::field_marks();
    assert_eq!(marks["Light"]["color"], FieldMark::Color);
    assert_eq!(marks["SpriteDraw"]["anchor"], FieldMark::Range { min: 0.0, max: 1.0 });
    assert_eq!(marks["Sound"]["volume_db"], FieldMark::Range { min: -60.0, max: 12.0 });
    every_component_has_an_icon();
    let grid: Vec<_> = okami_editor::defaults()["VoxelGrid"].iter().map(|d| d.field.clone()).collect();
    assert!(!grid.iter().any(|f| f == "sets" || f == "cells"), "{grid:?}");
    let brushes = &okami_editor::defaults()["BrushSets"];
    assert!(brushes.iter().any(|d| d.field == "sets" && d.value == "[]"), "brush sets are a component of their own: {brushes:?}");
    let configs = okami_editor::EditorConfigs::new(&okami_engine::Project::load(project()).unwrap(), &okami_engine::Registry::new()).unwrap();
    let choices = okami_editor::choices(&configs.render().unwrap(), &configs);
    assert_eq!((choices["Layer"]["name"].len(), choices["LayerCamera"]["layer"].len()), (2, 2), "the project's layers");
    assert_eq!(choices["RenderProfile"]["name"], ["plain"], "its profiles");
    assert_eq!(choices["LayerCamera"]["place"], ["view", "entity"]);
    assert_eq!(choices["SpriteDraw"]["billboard"], ["fixed", "camera", "upright"], "an enum field's words, as files write them");
    assert_eq!(session.scene(SCENE), Ok(2));
    // The brush types' icons, said in `ready`: the palette's.
    let crate_icon = okami_protocol::scene::VoxelIcon {
        kind: "crate".into(),
        image: "textures/icons.png".into(),
        part: Some([0.25, 0.0, 0.25, 0.5]),
    };
    assert_eq!(session.voxel_icons, [crate_icon]);
    let crates = okami_protocol::scene::VoxelSet { name: "crates".into(), kinds: vec!["crate".into()], grids: vec!["voxels".into()] };
    let tiles = okami_protocol::scene::VoxelSet { name: "tiles".into(), kinds: vec!["tile".into()], grids: vec!["pixels".into()] };
    assert_eq!(session.voxel_sets, [crates, tiles], "the brush sets, said in `ready` (a pixel brush's too), and the grids they're for");
    render_until_drawn(&mut session);
    {
        let world = session.world();
        let looked: Vec<_> = world.storage::<okami_visual::View>().map(|s| s.iter().map(|(e, _)| e).collect()).unwrap_or_default();
        assert_eq!(looked, [session.camera()], "only the editor's camera is looked through");
        assert_eq!(world.storage::<Camera>().map(|s| s.len()), Some(2), "the scene's camera stays in the world");
    }
    let home = session.orbit().camera();
    assert!(home.eye.distance(okami_visual::glam::Vec3::new(0.0, 1.5, 4.0)) < 1e-3, "home: the scene's camera");

    // Selected: the gizmo is drawn on it. (Not snapping, to measure drags.)
    assert!(session.snap().on, "snapping is on to start");
    session.set_snap(Snap { on: false, ..Snap::default() });
    session.select(Some(1));
    let image = session.render().unwrap();
    let gizmo = session.gizmo().expect("a gizmo on the cube");
    let (from, tip) = gizmo.line(0).expect("the X arrow is seen");
    assert_eq!(pixel(&image, tip), [230, 70, 70], "the X arrow's tip");

    // Dragged along X: moved there, then said where to.
    let further = tip + (tip - from).normalize() * 30.0;
    let events = drag(&mut session, tip, further);
    let [SceneEvent::Moved { entity: 1, translation: Some([x, y, z]), rotation_degrees: None, scale: None, more: false, .. }] = events[..]
    else {
        panic!("{events:?}")
    };
    assert!(x > 0.1 && y.abs() < 1e-4 && z.abs() < 1e-4, "moved along X: {:?}", [x, y, z]);

    // Dragged by the XZ square: moved in X and Z, not Y.
    session.render().unwrap();
    let gizmo = session.gizmo().unwrap();
    let square = gizmo.plane(1).expect("the XZ square is seen");
    let middle = square.iter().sum::<Vec2>() / 4.0;
    assert_eq!(gizmo.hit(middle), Some(Handle::Plane(1)));
    let events = drag(&mut session, middle, middle + Vec2::new(25.0, 15.0));
    let [SceneEvent::Moved { entity: 1, translation: Some([px, py, pz]), .. }] = events[..] else { panic!("{events:?}") };
    assert!((px - x).abs() > 0.05 && py.abs() < 1e-4 && pz.abs() > 0.05, "moved in XZ: {:?}", [px, py, pz]);

    // Dragged by the middle box: moved in the plane facing the camera.
    session.render().unwrap();
    let gizmo = session.gizmo().unwrap();
    let centre = gizmo.screen(gizmo.origin).unwrap();
    assert_eq!(gizmo.hit(centre), Some(Handle::Centre));
    let before = okami_visual::glam::Vec3::new(px, py, pz);
    let events = drag(&mut session, centre, centre + Vec2::new(20.0, -30.0));
    let [SceneEvent::Moved { entity: 1, translation: Some(after), .. }] = events[..] else { panic!("{events:?}") };
    let step = okami_visual::glam::Vec3::from(after) - before;
    assert!(step.length() > 0.05, "moved: {step}");
    assert!(step.dot(gizmo.forward).abs() < 1e-3, "no nearer the camera, or further: {step}");
    let on_screen = gizmo.screen(gizmo.origin + step).unwrap() - centre;
    assert!(on_screen.distance(Vec2::new(20.0, -30.0)) < 1.0, "under the pointer: {on_screen}");

    // Turned an eighth round the Z ring (Z points at the camera): around Z.
    session.set_mode(GizmoMode::Rotate);
    let gizmo = session.gizmo().unwrap();
    let centre = gizmo.screen(gizmo.origin).unwrap();
    let on_ring = *gizmo.ring(2).iter().find(|&&p| gizmo.hit(p) == Some(Handle::Axis(2))).expect("the Z ring is seen");
    let turned = centre + Vec2::from_angle(std::f32::consts::FRAC_PI_4).rotate(on_ring - centre);
    let events = drag(&mut session, on_ring, turned);
    let [SceneEvent::Moved { entity: 1, translation: None, rotation_degrees: Some([x, y, z]), scale: None, more: false, .. }] = events[..]
    else {
        panic!("{events:?}")
    };
    assert!(x.abs() < 0.1 && y.abs() < 0.1 && (z.abs() - 45.0).abs() < 2.0, "turned around Z: {:?}", [x, y, z]);

    // Stretched along its own X, then scaled evenly from the middle box.
    session.set_mode(GizmoMode::Scale);
    let gizmo = session.gizmo().unwrap();
    let (from, tip) = gizmo.line(0).expect("the X handle is seen");
    let events = drag(&mut session, tip, tip + (tip - from).normalize() * 20.0);
    let [SceneEvent::Moved { entity: 1, translation: None, rotation_degrees: None, scale: Some([x, y, z]), more: false, .. }] = events[..]
    else {
        panic!("{events:?}")
    };
    assert!(x > 1.1 && y == 1.0 && z == 1.0, "stretched along X: {:?}", [x, y, z]);
    let centre = gizmo.screen(gizmo.origin).unwrap();
    assert_eq!(gizmo.hit(centre), Some(Handle::Centre));
    let events = drag(&mut session, centre, centre + Vec2::new(50.0, 0.0));
    let [SceneEvent::Moved { scale: Some([sx, sy, sz]), .. }] = events[..] else { panic!("{events:?}") };
    let even = 2f32.sqrt(); // 50 pixels: half of doubling
    assert!((sx / x - even).abs() < 1e-3 && (sy - even).abs() < 1e-3 && (sz - even).abs() < 1e-3, "{:?}", [sx, sy, sz]);

    // Snapping: a turn in whole 15° steps from where it was; Ctrl held, free.
    session.set_snap(Snap::default());
    session.set_mode(GizmoMode::Rotate);
    session.render().unwrap();
    let rotation = |s: &Session| s.world().get::<Transform>(s.entity(1).unwrap()).unwrap().rotation;
    let gizmo = session.gizmo().unwrap();
    let centre = gizmo.screen(gizmo.origin).unwrap();
    let on_ring = *gizmo.ring(2).iter().find(|&&p| gizmo.hit(p) == Some(Handle::Axis(2))).expect("the Z ring is seen");
    let turned = centre + Vec2::from_angle(40f32.to_radians()).rotate(on_ring - centre);
    let before = rotation(&session);
    drag(&mut session, on_ring, turned);
    let snapped = before.angle_between(rotation(&session)).to_degrees();
    assert!((snapped - 45.0).abs() < 0.01, "40° snapped to 45°: {snapped}");
    let before = rotation(&session);
    let held = |kind, at: Vec2| Pointer { ctrl: true, ..pointer(kind, at) };
    session.pointer(held(PointerKind::Down, on_ring));
    session.pointer(held(PointerKind::Move, on_ring.lerp(turned, 0.5)));
    session.pointer(held(PointerKind::Move, turned));
    session.pointer(held(PointerKind::Up, turned));
    let free = before.angle_between(rotation(&session)).to_degrees();
    assert!((free - 40.0).abs() < 1.0, "Ctrl held: not snapped: {free}");
    // A move in whole 0.25s.
    session.set_mode(GizmoMode::Translate);
    session.render().unwrap();
    let gizmo = session.gizmo().unwrap();
    let (from, tip) = gizmo.line(0).unwrap();
    let x = |s: &Session| s.world().get::<Transform>(s.entity(1).unwrap()).unwrap().translation.x;
    let start = x(&session);
    drag(&mut session, tip, tip + (tip - from).normalize() * 90.0);
    let moved = x(&session) - start;
    assert!(moved > 0.2 && ((moved / 0.25) - (moved / 0.25).round()).abs() < 1e-3, "moved in steps of 0.25: {moved}");

    // A text that doesn't load: refused, the last one stays.
    let error = session.scene("[[entity]]\n[entity.Nope]\n").unwrap_err();
    assert!(error.contains("Nope"), "{error}");
    assert_eq!(session.len(), 2);

    // Animated: drawn as its track is at the timeline's playhead.
    let animated = format!(
        "{SCENE}\n[[track]]\nentity = \"cube\"\nfield = \"Transform\"\n\
         keys = [{{ time = 0, translation = [0, 0, 0], interpolation = \"linear\" }}, {{ time = 2, translation = [2, 0, 0] }}]\n"
    );
    assert_eq!(session.scene(&animated), Ok(2), "the file's entities, not its tracks'");
    session.render().unwrap();
    let x = |s: &Session| s.world().get::<Transform>(s.entity(1).unwrap()).unwrap().translation.x;
    assert_eq!(x(&session), 0.0);
    session.set_time(1.0, None);
    session.render().unwrap();
    assert!((x(&session) - 1.0).abs() < 1e-5, "{}", x(&session));
    session.set_time(5.0, None);
    session.render().unwrap();
    assert_eq!(x(&session), 2.0, "past the end: the last key holds");
    // A machine's preview: the animation at its time, by its weight (with
    // the file's value, x = 0, for the rest); the playhead takes over again.
    let shown = |time, weight| okami_protocol::scene::ShownLayer { animation: "main".into(), time, weight };
    session.show_layers(vec![shown(2.0, 0.25)]);
    session.render().unwrap();
    assert!((x(&session) - 0.5).abs() < 1e-5, "a quarter of the way to x = 2: {}", x(&session));
    session.set_time(1.0, None);
    session.render().unwrap();
    assert!((x(&session) - 1.0).abs() < 1e-5, "the playhead again");

    // What Properties shows for fields a file leaves out.
    let defaults = okami_editor::defaults();
    let text = |component: &str, field: &str| {
        defaults[component].iter().find(|d| d.field == field).map(|d| d.value.clone()).unwrap_or_default()
    };
    assert_eq!(text("Camera", "near"), "0.1");
    assert_eq!(text("Camera", "fov_y"), "1.0471976", "as the f32 it is");
    assert_eq!(text("Transform", "rotation_degrees"), "[0.0, 0.0, 0.0]");
    assert_eq!(text("MeshDraw", "color"), "[1.0, 1.0, 1.0, 1.0]");
    assert!(!defaults["MeshDraw"].iter().any(|d| d.field == "mesh"), "assets have none");
    // Nothing a person sets: known, and empty (Properties says nothing for them).
    for name in ["Client", "Disabled", "PointBvh", "FaceBvh", "Points", "EdgeTopology", "FaceTopology"] {
        assert!(defaults.get(name).is_some_and(Vec::is_empty), "{name}: {:?}", defaults.get(name));
    }

    // Looking through the scene's camera, as its track has it.
    let flying = format!(
        "{SCENE}\n[[track]]\nentity = \"camera\"\nfield = \"Transform\"\n\
         keys = [{{ time = 0, translation = [0, 1.5, 4], interpolation = \"linear\" }}, {{ time = 2, translation = [4, 1.5, 4] }}]\n"
    );
    assert_eq!(session.scene(&flying), Ok(2));
    session.set_time(1.0, None);
    session.render().unwrap();
    assert!(session.has_camera() && !session.through(), "the orbit camera to start");
    session.set_through(true);
    session.render().unwrap();
    assert!(session.through());
    assert!(session.view().eye.distance(okami_visual::glam::Vec3::new(2.0, 1.5, 4.0)) < 1e-4, "{:?}", session.view().eye);
    session.set_time(2.0, None);
    session.render().unwrap();
    assert!(session.view().eye.distance(okami_visual::glam::Vec3::new(4.0, 1.5, 4.0)) < 1e-4, "it follows the playhead");
    // Turning the view leaves it, from where it was.
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    let right = Pointer { button: PointerButton::Right, ..pointer(PointerKind::Down, centre) };
    session.pointer(right);
    session.pointer(pointer(PointerKind::Move, centre));
    session.pointer(pointer(PointerKind::Up, centre));
    assert!(!session.through(), "turning the view leaves the scene's camera");
    assert!(session.orbit().eye().distance(okami_visual::glam::Vec3::new(4.0, 1.5, 4.0)) < 1e-3, "{:?}", session.orbit().eye());
    // A scene without a camera has none to look through.
    session.set_through(true);
    assert_eq!(session.scene(&SCENE.replace("[entity.Camera]\n", "")), Ok(2));
    assert!(!session.has_camera() && !session.through());
    session.set_through(true);
    assert!(!session.through());

    edits_keep_the_picture(&mut session);
    selection_outlined(&mut session);
    hidden_tab_is_disabled(&mut session);
    several_move(&mut session);
    clicks_pick(&mut session);
    terrain_is_picked_and_outlined(&mut session);
    layers_are_edited_where_they_are_seen(&mut session);
    the_orbit_view_has_the_scene_cameras_effects(&mut session);
    clicks_add_and_take_away(&mut session);
    drops_place(&mut session);
    csg_faces_picked(&mut session);
    csg_brush_mode_hides_what_faces_made(&mut session);
    csg_geometry_edit_picks_elements(&mut session);
    transformed_by_keys(&mut session);
    points_edges_and_faces_are_edited(&mut session);
    mesh_tools_cut_and_extrude(&mut session);
    meshes_of_no_object_are_edited(&mut session);
    default_material(&mut session);
    lit_while_it_has_no_lights(&mut session);
    icons_show(&mut session);
    sprites_show_a_texture(&mut session);
    components_are_put_on_their_entities(&mut session);
    visualizers_in_play(&mut session);
    voxels_in_the_editor_and_play(&mut session);
    made_entities_are_picked_and_moved(&mut session);
    painting(&mut session);
    pixel_painting(&mut session);
    two_d_view(&mut session);
    dumps(&mut session);

    // A scene whose camera is in one nested in it: looked through all the
    // same, once that's loaded.
    let nested = "[[entity]]\nname = \"level\"\n[entity.Transform]\n[entity.PrefabInstance]\nprefab = \"scenes/main.scene.toml\"\n";
    assert_eq!(session.scene(nested), Ok(1));
    for _ in 0..500 {
        session.render().unwrap();
        if session.has_camera() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(session.has_camera(), "the nested scene's camera");
    session.set_through(true);
    assert!(session.through());
    session.set_through(false);
    views_and_panes(&mut session);
    the_view_flies(&mut session);
    two_tabs(&mut session);
    session.stop();
}

/// The scene from its sides, in four panes at once, and as wireframes. The
/// tools work in each pane as they do in one view.
fn views_and_panes(session: &mut Session) {
    use okami_protocol::scene::ViewSide;
    let look = |session: &mut Session, side, split, wireframe| {
        session.command(SceneCommand::View { side, split, wireframe });
        session.step(false);
    };
    let keep = |name: &str, image: &Image| {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("views_{name}.png"));
        image::save_buffer(path, &image.pixels, image.width, image.height, image::ExtendedColorType::Rgba8).unwrap();
    };
    // Several steps: the pointer in another pane is the next step's.
    let pointed = |session: &mut Session, kind, at| {
        let mut said = session.pointer(pointer(kind, at));
        said.extend(session.step(false));
        said
    };
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    let red = |image: &Image, at: Vec2| {
        let c = pixel(image, at);
        c[0] > 40 && c[0] > c[2]
    };
    assert_eq!(session.scene(SCENE), Ok(2));
    session.home();
    session.select(None);
    keep("free", &render_until_drawn(session));
    let free = session.view();

    // One side at a time: orthographic, on the scene; the free view as it was after.
    for (name, side, forward) in [
        ("top", ViewSide::Top, okami_visual::glam::Vec3::NEG_Y),
        ("front", ViewSide::Front, okami_visual::glam::Vec3::NEG_Z),
        ("side", ViewSide::Side, okami_visual::glam::Vec3::NEG_X),
    ] {
        look(session, side, false, false);
        let view = session.view();
        assert_eq!(view.camera.projection, okami_visual::Projection::Orthographic);
        assert!(view.forward().abs_diff_eq(forward, 1e-4), "{name}: {}", view.forward());
        let image = session.render().unwrap();
        keep(name, &image);
        let at = view.view_proj(WIDTH as f32 / HEIGHT as f32).project_point3(okami_visual::glam::Vec3::ZERO);
        assert!(at.x.abs() < 1.0 && at.y.abs() < 1.0, "{name}: the cube's in view: {at}");
    }
    look(session, ViewSide::Free, false, false);
    assert_eq!(session.view(), free);

    // Four at once, in a picture as big as ever: a camera and a target each.
    session.select(Some(1));
    look(session, ViewSide::Free, true, false);
    let image = session.render().unwrap();
    assert_eq!((image.width, image.height), (WIDTH, HEIGHT));
    keep("split", &image);
    assert_eq!(pixel(&image, centre), [90, 90, 90], "the line between the panes");
    let views = |session: &Session| session.world().storage::<okami_visual::View>().map_or(0, |s| s.iter().count());
    assert_eq!(views(session), 4);
    // Where the cube is in each pane, by that pane's camera.
    let panes = okami_editor::blocks::layout((WIDTH, HEIGHT));
    let cube_in = |session: &Session, pane: usize| {
        let rect = panes[pane];
        let view = session.view_from(okami_editor::blocks::SIDES[pane]);
        let at = view.view_proj(rect.width as f32 / rect.height as f32).project_point3(okami_visual::glam::Vec3::ZERO);
        Vec2::new(
            rect.x as f32 + (at.x + 1.0) * 0.5 * rect.width as f32,
            rect.y as f32 + (1.0 - at.y) * 0.5 * rect.height as f32,
        )
    };
    session.select(None);
    let image = session.render().unwrap();
    for pane in 0..4 {
        let at = cube_in(session, pane);
        assert!(red(&image, at), "the cube in pane {pane} at {at}: {:?}", pixel(&image, at));
        // Clicked there: picked, and the view the tools work in is that pane's.
        session.select(None);
        pointed(session, PointerKind::Move, at);
        pointed(session, PointerKind::Down, at);
        pointed(session, PointerKind::Up, at);
        session.picks.clear();
        session.render().unwrap();
        assert_eq!(std::mem::take(&mut session.picks), [Some(1)], "pane {pane}");
        assert_eq!(session.selected(), Some(1));
    }

    // The gizmo dragged in the top pane: along X, what's right there.
    let at = cube_in(session, 1);
    pointed(session, PointerKind::Move, at);
    let gizmo = session.gizmo().expect("on the cube");
    let corner = Vec2::new(panes[1].x as f32, panes[1].y as f32);
    let (from, tip) = gizmo.line(0).expect("X, seen from the top");
    let grab = corner + from.lerp(tip, 0.7);
    pointed(session, PointerKind::Down, grab);
    pointed(session, PointerKind::Move, grab + Vec2::new(10.0, 0.0));
    let said = pointed(session, PointerKind::Up, grab + Vec2::new(20.0, 0.0));
    let moved = said.iter().find_map(|e| match e {
        SceneEvent::Moved { translation, .. } => *translation,
        _ => None,
    });
    let moved = moved.unwrap_or_else(|| panic!("moved: {said:?}"));
    assert!(moved[0] > 0.05 && moved[1].abs() < 1e-4 && moved[2].abs() < 1e-4, "{moved:?}");

    // A play is in one free view; the panes are back after.
    assert!(session.play());
    session.render().unwrap();
    session.step(false);
    assert_eq!(views(session), 1, "one view while it plays");
    let image = session.render().unwrap();
    keep("played", &image);
    assert_ne!(pixel(&image, centre), [90, 90, 90]);
    session.stop_play();
    session.step(false);
    let image = session.render().unwrap();
    assert_eq!((views(session), pixel(&image, centre)), (4, [90, 90, 90]));

    // As wireframes: the cube seen through, its edges there.
    session.select(None);
    look(session, ViewSide::Free, true, true);
    keep("split_wireframe", &session.render().unwrap());
    look(session, ViewSide::Free, false, true);
    assert_eq!(views(session), 1, "the panes' cameras gone");
    let wire = session.render().unwrap();
    keep("wireframe", &wire);
    let lines = wire.pixels.as_chunks::<4>().0.iter().filter(|c| c[2] > 100 && c[2] > c[0]).count();
    assert!((100..(WIDTH * HEIGHT / 10) as usize).contains(&lines), "{lines} pixels of edges");
    // Solid again, the cube back where it was.
    look(session, ViewSide::Free, false, false);
    assert_eq!(session.scene(SCENE), Ok(2));
    session.home();
    assert!(red(&render_until_drawn(session), centre));
}

/// Two tabs in the one helper: each its own scene in the one world, its
/// own picture and its own selection; a tab closed takes its scene and
/// picture away, the other drawn on.
fn two_tabs(session: &mut Session) {
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    session.use_tab("");
    assert_eq!(session.scene(SCENE), Ok(2));
    session.home();
    session.select(None);
    let red = pixel(&render_until_drawn(session), centre);
    assert!(red[0] > red[2], "the default tab's cube is red: {red:?}");

    session.open_tab("b", Some("scenes/main.scene.toml"));
    assert!(session.tab_entity().is_some(), "b's entity");
    session.resize(WIDTH, HEIGHT);
    let blue = SCENE.replace("color = [1, 0, 0, 1]", "color = [0, 0, 1, 1]");
    assert_eq!(session.scene(&blue), Ok(2));
    session.home();
    let shown = pixel(&render_until_drawn(session), centre);
    assert!(shown[2] > shown[0], "b's cube is blue: {shown:?}");
    assert_eq!(session.selected(), None, "nothing selected in b");
    session.select(Some(0));
    assert_eq!(session.selected(), Some(0));
    let roots = {
        let world = session.world();
        let b = session.entity(1).expect("b's cube");
        world.scene_of(b)
    };

    session.use_tab("");
    assert_eq!(session.selected(), None, "b's selection is its own");
    let again = pixel(&render_until_drawn(session), centre);
    assert!(again[0] > again[2], "still red beside b: {again:?}");
    let a_root = session.world().scene_of(session.entity(1).expect("the cube"));
    assert_ne!(a_root, roots, "each tab its own scene root");

    // b plays; the default tab stays drawn, and the play leaves its scene
    // alone (its blocks never see it), kept when b stops.
    let a_cube = session.entity(1).expect("the cube");
    session.use_tab("b");
    assert!(session.play(), "b plays");
    for _ in 0..3 {
        session.render().unwrap();
    }
    let b_cube = session.entity(1).expect("b's cube, played");
    let played = |session: &Session, e| session.world().get::<Marked>(e).is_some_and(|m| m.played);
    assert!(played(session, b_cube), "the play's blocks saw b's scene");
    assert!(!played(session, a_cube), "and not the default tab's");
    session.use_tab("");
    let refused = session.command(SceneCommand::Play { on: true });
    assert!(
        refused.iter().any(|e| matches!(e, SceneEvent::Error { message } if message.contains("another scene is playing"))),
        "one tab plays at a time: {refused:?}"
    );
    let during = pixel(&session.render().unwrap(), centre);
    assert!(during[0] > during[2], "the default tab drawn while b plays: {during:?}");
    session.use_tab("b");
    session.stop_play();
    assert!(session.world().contains(a_cube), "the default tab's scene kept");
    assert!(session.entity(1).is_some(), "b's scene made again");
    session.use_tab("");
    assert_eq!(session.entity(1), Some(a_cube), "the default tab's own, untouched");
    assert!(!played(session, a_cube));

    session.use_tab("b");
    session.command(SceneCommand::Close);
    session.step(false);
    assert!(session.tab_entity().is_none(), "b's entity gone");
    session.use_tab("");
    render_until_drawn(session);
}

/// What's selected has a box drawn round it (on top): the active one's
/// brighter; none when nothing is.
/// A tab that isn't visible switches its scene off: the edited root
/// `Disabled` (not drawn), on again when it's shown.
/// While an edit's new scene is made (hidden, the old one still shown),
/// the editor goes on with the scene on screen: every frame through the
/// scene camera's exposure (not the orbit camera's own: the whole picture
/// changed for a frame), the gizmo on the selected entity throughout.
fn edits_keep_the_picture(session: &mut Session) {
    let scene = SCENE.replace("[entity.Camera]\n", "[entity.Camera]\nexposure = 2.5\n");
    assert_eq!(session.scene(&scene), Ok(2));
    session.select(Some(1));
    for _ in 0..3 {
        session.render().unwrap();
    }
    assert_eq!(session.view().camera.exposure, 2.5, "the scene camera's exposure");
    assert!(session.gizmo_drawn().is_some());
    for n in 1..=4 {
        let edited = scene.replace("translation = [0, 0, 0]", &format!("translation = [0.{n}, 0, 0]"));
        session.queue(SceneCommand::Scene { text: edited, path: None });
        for frame in 0..5 {
            session.render().unwrap();
            assert_eq!(session.view().camera.exposure, 2.5, "edit {n}, frame {frame}: the scene camera's exposure");
            assert!(session.gizmo_drawn().is_some(), "edit {n}, frame {frame}: the gizmo on the cube");
        }
    }
    session.select(None);
}

fn hidden_tab_is_disabled(session: &mut Session) {
    let disabled = |session: &Session| {
        let world = session.world();
        world.storage::<okami_ecs::Disabled>().map_or(0, |s| s.len())
    };
    session.command(SceneCommand::Visible { on: false });
    session.step(false);
    assert_eq!(disabled(session), 1, "the edited root, switched off");
    let root = {
        let world = session.world();
        world.storage::<okami_ecs::Disabled>().and_then(|s| s.iter().next().map(|(e, _)| e))
    };
    let camera = session.entity(0).expect("the file's camera");
    assert_eq!(root, Some(session.world().scene_of(camera)), "on the edited scene's root");
    session.command(SceneCommand::Visible { on: true });
    session.step(false);
    assert_eq!(disabled(session), 0, "shown: on again");
    render_until_drawn(session);
}

fn selection_outlined(session: &mut Session) {
    assert_eq!(session.scene(SCENE), Ok(2));
    session.home();
    session.select(None);
    let plain = render_until_drawn(session);
    session.select(Some(1));
    let outlined = session.render().unwrap();
    if let Ok(path) = std::env::var("OKAMI_SAVE_OUTLINE") {
        image::save_buffer(path, &outlined.pixels, outlined.width, outlined.height, image::ColorType::Rgba8).unwrap();
    }
    // The box's colour (255, 204, 64), not the gizmo's.
    let boxed = |image: &Image| {
        (0..image.height)
            .flat_map(|y| (0..image.width).map(move |x| Vec2::new(x as f32, y as f32)))
            .filter(|&at| {
                let [r, g, b] = pixel(image, at);
                r > 220 && (170..235).contains(&g) && b < 120
            })
            .count()
    };
    assert_eq!(boxed(&plain), 0, "nothing selected: no box");
    assert!(boxed(&outlined) > 10, "a box round the cube (much of it under the gizmo, the frame small): {} pixels", boxed(&outlined));

    // Hovered in the Scene panel: a box in its own colour (a bright blue),
    // selected or not, the selection as it was; gone once it's left.
    let hovered = |image: &Image| {
        (0..image.height)
            .flat_map(|y| (0..image.width).map(move |x| Vec2::new(x as f32, y as f32)))
            .filter(|&at| {
                let [r, g, b] = pixel(image, at);
                r < 130 && (180..240).contains(&g) && b > 220
            })
            .count()
    };
    assert_eq!((hovered(&plain), hovered(&outlined)), (0, 0), "nothing hovered");
    session.hover(Some(1));
    let both = session.render().unwrap();
    if let Ok(path) = std::env::var("OKAMI_SAVE_HOVER") {
        image::save_buffer(path, &both.pixels, both.width, both.height, image::ColorType::Rgba8).unwrap();
    }
    assert!(hovered(&both) > 10 && boxed(&both) == 0, "selected and hovered: {} pixels", hovered(&both));
    session.select(None);
    let alone = session.render().unwrap();
    if let Ok(path) = std::env::var("OKAMI_SAVE_HOVER") {
        image::save_buffer(path, &alone.pixels, alone.width, alone.height, image::ColorType::Rgba8).unwrap();
    }
    assert!(hovered(&alone) > 10, "only hovered: {} pixels", hovered(&alone));
    assert_eq!((session.selected(), session.gizmo_drawn().is_some()), (None, false), "not selected");
    // No such entity: nothing.
    session.hover(Some(99));
    assert_eq!(hovered(&session.render().unwrap()), 0);
    session.hover(Some(1));
    session.hover(None);
    assert_eq!(hovered(&session.render().unwrap()), 0, "left");

    // A range: a ring (a light blue) as far off as it ends, drawn while
    // it's selected; seen from further away, the cube isn't there.
    let ranged = |to: f32| format!("{SCENE}\n[entity.VisibleRange]\nto = {to:?}\n");
    assert_eq!(session.scene(&ranged(1.0)), Ok(2));
    session.select(None);
    let gone = session.render().unwrap();
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    assert!(pixel(&gone, centre).iter().all(|&c| c <= 40), "out of range: {:?}", pixel(&gone, centre));
    session.select(Some(1));
    let ringed = session.render().unwrap();
    if let Ok(path) = std::env::var("OKAMI_SAVE_RANGE") {
        image::save_buffer(path, &ringed.pixels, ringed.width, ringed.height, image::ColorType::Rgba8).unwrap();
    }
    let rings = ringed.pixels.chunks(4).filter(|p| (150..210).contains(&p[0]) && p[1] > 220 && p[2] > 240).count();
    assert!(rings > 50, "its ring: {rings} pixels");
    assert_eq!(session.scene(&ranged(1000.0)), Ok(2));
    session.select(None);
    render_until_drawn(session);
    assert_eq!(session.scene(SCENE), Ok(2));
}

/// Several selected: the gizmo on the active one, a drag moves them all
/// by as much (one `moved` each, all but the last `more`), but not one
/// under another selected (it goes with its parent).
fn several_move(session: &mut Session) {
    let scene = format!(
        "{SCENE}\n[[entity]]\nname = \"other\"\n[entity.Transform]\ntranslation = [1, 0, -1]\n\n[[entity]]\nname = \"child\"\nparent = \"cube\"\n[entity.Transform]\ntranslation = [0, 1, 0]\n"
    );
    assert_eq!(session.scene(&scene), Ok(4));
    session.set_snap(Snap { on: false, ..Snap::default() });
    session.select_many(Some(1), &[2, 3, 1]);
    assert_eq!(session.selected(), Some(1), "the gizmo's");
    assert_eq!(session.selection(), [2, 3, 1]);
    session.render().unwrap();
    let gizmo = session.gizmo().expect("a gizmo on the cube");
    let (from, tip) = gizmo.line(0).expect("the X arrow is seen");
    let events = drag(session, tip, tip + (tip - from).normalize() * 30.0);
    let [
        SceneEvent::Moved { entity: 1, translation: Some(cube), more: true, .. },
        SceneEvent::Moved { entity: 2, translation: Some(other), more: false, .. },
    ] = events[..]
    else {
        panic!("{events:?}")
    };
    assert!(cube[0] > 0.1, "moved along X: {cube:?}");
    assert!((other[0] - 1.0 - cube[0]).abs() < 1e-4 && other[1].abs() < 1e-4 && (other[2] + 1.0).abs() < 1e-4, "as far: {other:?}");

    // Turned a quarter round the Z ring: both turn, the other one round
    // the cube (the gizmo's centre), so it moves too.
    session.set_mode(GizmoMode::Rotate);
    session.set_snap(Snap { on: true, rotate_degrees: 90.0, ..Snap::default() });
    session.render().unwrap();
    let gizmo = session.gizmo().unwrap();
    let centre = gizmo.screen(gizmo.origin).unwrap();
    let on_ring = *gizmo.ring(2).iter().find(|&&p| gizmo.hit(p) == Some(Handle::Axis(2))).expect("the Z ring is seen");
    let turned = centre + Vec2::from_angle(std::f32::consts::FRAC_PI_2 * 0.9).rotate(on_ring - centre);
    let events = drag(session, on_ring, turned);
    let [
        SceneEvent::Moved { entity: 1, translation: None, rotation_degrees: Some(cube_turn), more: true, .. },
        SceneEvent::Moved { entity: 2, translation: Some(other_now), rotation_degrees: Some(other_turn), more: false, .. },
    ] = events[..]
    else {
        panic!("{events:?}")
    };
    assert!((cube_turn[2].abs() - 90.0).abs() < 0.1 && (other_turn[2] - cube_turn[2]).abs() < 0.1, "both a quarter: {cube_turn:?} {other_turn:?}");
    // The other was 1 to the cube's right (in X): a quarter round Z puts it 1 above or below.
    let (dx, dy) = (other_now[0] - cube[0], other_now[1] - cube[1]);
    assert!(dx.abs() < 1e-3 && (dy.abs() - 1.0).abs() < 1e-3 && (other_now[2] + 1.0).abs() < 1e-3, "round the cube: {other_now:?}");
    session.set_mode(GizmoMode::Translate);
    session.select(None);
}

/// A Ctrl/Cmd-click adds what it picks to the selection, the active one
/// now; again, takes it away; on nothing, the selection stays.
fn clicks_add_and_take_away(session: &mut Session) {
    assert_eq!(session.scene(SCENE), Ok(2));
    session.select(None);
    session.home();
    // Turning: no box at the gizmo's centre to press on (its rings are
    // further out).
    session.set_mode(GizmoMode::Rotate);
    render_until_drawn(session);
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    let click = |session: &mut Session, at: Vec2| {
        let ctrl = |kind| Pointer { ctrl: true, ..pointer(kind, at) };
        assert!(session.pointer(ctrl(PointerKind::Down)).is_empty());
        assert!(session.pointer(ctrl(PointerKind::Up)).is_empty());
        session.render().unwrap();
        std::mem::take(&mut session.picks)
    };
    assert_eq!(click(session, centre), [Some(1)]);
    assert_eq!(session.selection(), [1], "added");
    assert_eq!(click(session, Vec2::new(4.0, 4.0)), [Some(1)], "nothing there: as it was");
    // With the camera selected too (the cube still the active one): on
    // the cube off its centre, where the gizmo's rings (edge on) aren't.
    // Where the cube is, from a frame with nothing selected (no gizmo or
    // box over it; picking ignores those anyway).
    session.select(None);
    let image = session.render().unwrap();
    session.select_many(Some(1), &[0, 1]);
    session.render().unwrap();
    let gizmo = session.gizmo().expect("on the cube");
    let off = (-20..=20)
        .flat_map(|y| (-20..=20).map(move |x| centre + Vec2::new(x as f32, y as f32)))
        .find(|&at| gizmo.hit(at).is_none() && pixel(&image, at)[0] > 80 && pixel(&image, at)[1] < 60)
        .expect("somewhere on the cube no handle is");
    assert_eq!(click(session, off), [Some(0)], "taken away: the one left is active");
    assert_eq!(session.selection(), [0]);
    session.select(None);
    session.set_mode(GizmoMode::Translate);
}

/// Where a drop lands (`place`): on the cube, it says the cube (a
/// material's target) and selects nothing; below the horizon, on the
/// ground; above it, in front of the camera, as far as what it
/// turns around.
fn drops_place(session: &mut Session) {
    use okami_visual::glam::Vec3;
    assert_eq!(session.scene(SCENE), Ok(2));
    session.select(None);
    session.home();
    render_until_drawn(session);
    let place = |session: &mut Session, at: Vec2| {
        session.place(at.x, at.y);
        session.render().unwrap();
        std::mem::take(&mut session.placed)
    };
    let on_cube = place(session, Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0));
    assert_eq!(on_cube.len(), 1);
    assert_eq!(on_cube[0].1, Some(1), "the cube is under it");
    assert_eq!(session.selected(), None, "a drop selects nothing");
    assert!(session.picks.is_empty(), "nor is it a click's pick");
    let ground = place(session, Vec2::new(4.0, HEIGHT as f32 - 4.0));
    assert_eq!(ground[0].1, None);
    assert!(ground[0].0.y.abs() < 1e-3, "on the ground: {:?}", ground[0].0);
    let sky = place(session, Vec2::new(WIDTH as f32 / 2.0, 2.0));
    let camera = session.view();
    let distance = sky[0].0.distance(camera.eye);
    assert!((distance - session.orbit().distance).abs() < 1e-3, "in front of the camera: {:?}", sky[0].0);
    assert!(sky[0].0.y > 0.0 && sky[0].0 != Vec3::ZERO);
}

/// `shape` as a file has it, a piece of a CSG object joined by `op`: its
/// components' tables. `top`: its top's brush.
fn piece(shape: PrimitiveShape, op: CsgOp, top: u32) -> String {
    let mut mesh = shape.to_mesh().data().unwrap();
    if top != 0 {
        let brushes: Vec<u32> = (0..mesh.faces.len() as u32).map(|face| if mesh.faces.name(face) == "top" { top } else { 0 }).collect();
        mesh.faces.channels.set(okami_geometry::BRUSH, brushes);
    }
    let (csg, points) = (toml::to_string(&okami_sim::Csg::piece(op)).unwrap(), toml::to_string(&mesh.points).unwrap());
    let (edges, faces) = (toml::to_string(&mesh.edges).unwrap(), toml::to_string(&mesh.faces).unwrap());
    format!("[entity.Csg]\n{csg}[entity.Points]\n{points}[entity.EdgeTopology]\n{edges}[entity.FaceTopology]\n{faces}\n")
}

/// A box, `size` by `height` by `size`.
fn slab(size: f32, height: f32) -> PrimitiveShape {
    PrimitiveShape::Box { size: okami_visual::glam::Vec3::new(size, height, size) }
}

/// What `reshaped` said an entity's mesh is.
fn mesh_of(components: &[okami_protocol::scene::ComponentText]) -> MeshData {
    let text = |name: &str| components.iter().find(|c| c.name == name).unwrap().text.as_str();
    MeshData {
        points: toml::from_str(text("Points")).unwrap(),
        edges: toml::from_str(text("EdgeTopology")).unwrap(),
        faces: toml::from_str(text("FaceTopology")).unwrap(),
    }
}

/// A click on a CSG object selects the primitive whose face is there (not
/// the object, nor the mesh it made), whole: a face only in geometry edit;
/// a drop there says the face.
fn csg_faces_picked(session: &mut Session) {
    let scene = "[[entity]]\nname = \"room\"\n[entity.Transform]\n[entity.Csg]\n\n\
                 [[entity]]\nname = \"floor\"\nparent = \"room\"\n[entity.Transform]\ntranslation = [0, -0.5, 0]\n\
                 FLOOR\n\
                 [[entity]]\nname = \"pit\"\nparent = \"room\"\n[entity.Transform]\n";
    let scene = |top| scene.replace("FLOOR", &piece(slab(6.0, 1.0), CsgOp::Union, top)) + &piece(slab(1.0, 1.0), CsgOp::Subtract, 0);
    assert_eq!(session.scene(&scene(0)), Ok(3));
    session.select(None);
    session.home();
    render_until_drawn(session);
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    session.picked_faces.clear();
    // Looking into the pit: its walls and floor are the cutter's faces.
    assert!(session.pointer(pointer(PointerKind::Down, centre)).is_empty());
    assert!(session.pointer(pointer(PointerKind::Up, centre)).is_empty());
    session.render().unwrap();
    assert_eq!(std::mem::take(&mut session.picks), [Some(2)], "the pit, whose face is there");
    assert_eq!(session.selected(), Some(2));
    assert_eq!(std::mem::take(&mut session.picked_faces), [None], "the primitive whole, as in brush mode's object mode");
    // The view looks down from +z at a slant: the pit's far wall, the cutter's back face.
    session.place(centre.x, centre.y);
    session.render().unwrap();
    let placed = std::mem::take(&mut session.placed);
    assert_eq!((placed[0].1, placed[0].2.as_deref()), (Some(2), Some("back")), "{placed:?}");
    session.select(None);

    // Edited again and again (a face's brush, as Properties writes it):
    // made again each time, never a frame without it (its new meshes reach
    // the renderer by content, after the delta: the old ones stay until then).
    let floor = Vec2::new(WIDTH as f32 * 0.2, HEIGHT as f32 * 0.85);
    let background = pixel(&render_until_drawn(session), Vec2::new(2.0, 2.0));
    for scale in 1..=6 {
        let palette = format!("[entity.Csg]\n[entity.BrushSets]\npalette.1 = {{ type = \"material\", uv = {{ scale = {scale} }} }}\n");
        let edited = scene(1).replacen("[entity.Csg]\n", &palette, 1);
        // Every step drawn, as the helper draws them.
        session.queue(okami_protocol::scene::SceneCommand::Scene { text: edited, path: None });
        for frame in 0..4 {
            let image = session.render().unwrap();
            assert_ne!(pixel(&image, floor), background, "edit {scale}, frame {frame}: the floor isn't drawn");
        }
    }
}

/// Vertex and face mode on mesh data of no CSG object: the file's own
/// (edited, as an object's pieces are), and what a block gave its mesh (selected
/// only: the file has nothing to write its edits to).
fn meshes_of_no_object_are_edited(session: &mut Session) {
    use okami_protocol::scene::{CsgElement, CsgMode, ElementPart};
    use okami_visual::glam::Vec3;
    // `entity`, second in a scene, its elements edited in `mode`.
    let open = |session: &mut Session, entity: &str, mode| {
        let scene = format!(
            "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 7, 9]\nrotation_degrees = [-38, 0, 0]\n[entity.Camera]\n\n\
             [[entity]]\n{entity}# {mode:?}\n"
        );
        assert_eq!(session.scene(&scene), Ok(2));
        session.select(None);
        session.home();
        session.set_brush(true);
        session.select(Some(1));
        session.set_csg_edit(mode, false);
        for _ in 0..6 {
            session.render().unwrap();
        }
        assert_eq!(session.paint_bases.last(), Some(&Some(BrushBase::Mesh)));
    };
    // A press where `p` is drawn, let go `up` pixels above: what it picked,
    // and what was said of it dragged.
    let press = |session: &mut Session, p: Vec3, up: f32| {
        let clip = session.view().view_proj(WIDTH as f32 / HEIGHT as f32) * p.extend(1.0);
        let at = Vec2::new((clip.x / clip.w + 1.0) * 0.5 * WIDTH as f32, (1.0 - clip.y / clip.w) * 0.5 * HEIGHT as f32);
        session.picked_elements.clear();
        let mut said = session.pointer(pointer(PointerKind::Down, at));
        for part in [0.5, 1.0].into_iter().filter(|_| up > 0.0) {
            said.extend(session.pointer(pointer(PointerKind::Move, at - Vec2::new(0.0, up * part))));
        }
        said.extend(session.pointer(pointer(PointerKind::Up, at - Vec2::new(0.0, up))));
        for _ in 0..4 {
            session.render().unwrap();
        }
        (session.picked_elements.last().cloned().unwrap_or_default(), said)
    };
    let element = |part| CsgElement { entity: 1, part };

    let floor = piece(slab(6.0, 1.0), CsgOp::Union, 0);
    let floor = format!("name = \"floor\"\n[entity.Transform]\ntranslation = [0, -0.5, 0]\n{}", &floor[floor.find("[entity.Points]").unwrap()..]);
    open(session, &floor, CsgMode::Face);
    let (picked, said) = press(session, Vec3::new(-1.5, 0.0, -1.0), 30.0);
    assert_eq!(picked, [element(ElementPart::Face("top".into()))], "the top, by its shape's name");
    let Some(SceneEvent::Reshaped { entity: 1, components, .. }) = said.last() else { panic!("pushed: {said:?}") };
    let points = mesh_of(components).points.positions;
    assert!(points[2].y > 0.7 && points[0].y == -0.5, "taller, its bottom put: {points:?}");

    let pyramid = "name = \"pyramid\"\n[entity.Transform]\n[entity.Orbit]\nindex = 0\n";
    open(session, pyramid, CsgMode::Face);
    let (picked, said) = press(session, Vec3::new(0.0, 0.3, 1.4), 30.0);
    assert_eq!(picked, [element(ElementPart::Face("0".into()))], "a face without a name, by its number");
    assert!(said.is_empty(), "not pushed: {said:?}");
    open(session, pyramid, CsgMode::Vertex);
    assert_eq!(press(session, Vec3::new(2.0, 0.0, 2.0), 0.0).0, [element(ElementPart::Vertex(1))]);
    assert!(session.gizmo().is_none(), "no gizmo: nothing to write its moves to");
    assert_eq!(press(session, Vec3::new(0.0, 0.0, 2.0), 0.0).0, [element(ElementPart::Edge([0, 1]))]);

    session.set_csg_edit(CsgMode::Object, false);
    session.set_brush(false);
    session.select(None);
    session.picks.clear();
    session.picked_faces.clear();
    session.picked_elements.clear();
}

/// G, R and S, as in Blender: what's selected moved, turned or scaled with
/// no button held, along an axis, by a number; cancelled, back as it was.
fn transformed_by_keys(session: &mut Session) {
    use okami_protocol::scene::{CsgMode, KeyTransform, TransformAxis, TransformPhase};
    use okami_visual::glam::{Quat, Vec3};
    let place = |session: &Session| *session.world().get::<Transform>(session.entity(1).unwrap()).unwrap();
    let hold = |mode| KeyTransform { mode, ..KeyTransform::default() };
    let done = KeyTransform { phase: TransformPhase::Done, ..KeyTransform::default() };
    let cancel = KeyTransform { phase: TransformPhase::Cancel, ..KeyTransform::default() };
    let (x, y, z) = (Some(TransformAxis::X), Some(TransformAxis::Y), Some(TransformAxis::Z));
    // (The cube turned a quarter round Y: its own X is the world's -Z.)
    let scene = "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 7, 9]\nrotation_degrees = [-38, 0, 0]\n[entity.Camera]\n\n\
                 [[entity]]\nname = \"thing\"\n[entity.Transform]\nrotation_degrees = [0, 90, 0]\n";
    assert_eq!(session.scene(scene), Ok(2));
    session.set_brush(false);
    session.select(None);
    session.home();
    session.render().unwrap();
    assert_eq!(session.transform(hold(GizmoMode::Translate)), [SceneEvent::Transforming { on: false }], "nothing selected");
    session.select(Some(1));
    session.set_snap(Snap { on: false, ..Snap::default() });
    for _ in 0..3 {
        session.render().unwrap();
    }

    // G X 2.5: as typed, whatever the pointer does; said once it's done.
    let began = place(session);
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    session.pointer(pointer(PointerKind::Move, centre + Vec2::new(30.0, 0.0)));
    assert_eq!(session.transform(hold(GizmoMode::Translate)), [SceneEvent::Moving { entity: 1 }]);
    let keys = KeyTransform { axis: x, amount: Some(2.5), ..hold(GizmoMode::Translate) };
    assert_eq!(session.transform(keys), []);
    session.pointer(pointer(PointerKind::Move, centre));
    assert_eq!(place(session).translation, Vec3::X * 2.5);
    // The line it keeps to, right across the view.
    session.render().unwrap();
    let image = session.render().unwrap();
    let png = image::RgbaImage::from_raw(image.width, image.height, image.pixels.clone()).unwrap();
    png.save(std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("keyed.png")).unwrap();
    let view_proj = session.view().view_proj(WIDTH as f32 / HEIGHT as f32);
    let clip = view_proj.project_point3(Vec3::X * -2.0);
    let on_line = Vec2::new((clip.x + 1.0) * 0.5 * WIDTH as f32, (1.0 - clip.y) * 0.5 * HEIGHT as f32);
    let [r, g, b] = pixel(&image, on_line);
    assert!(r > 100 && r > g * 2 && r > b * 2, "{:?}", [r, g, b]);
    let said = session.transform(done);
    assert!(matches!(said[..], [SceneEvent::Moved { entity: 1, translation: Some([2.5, 0.0, 0.0]), rotation_degrees: None, scale: None, .. }]), "{said:?}");

    // Its own X, another axis's plane, and cancelled: back where it was.
    let before = place(session);
    session.transform(KeyTransform { local: true, ..keys });
    assert!(place(session).translation.abs_diff_eq(Vec3::new(2.5, 0.0, -2.5), 1e-4), "{}", place(session).translation);
    session.transform(KeyTransform { axis: y, plane: true, ..hold(GizmoMode::Translate) });
    session.pointer(pointer(PointerKind::Move, centre + Vec2::new(25.0, 20.0)));
    let moved = place(session).translation - before.translation;
    assert!(moved.y.abs() < 1e-4 && moved.x > 0.1 && moved.z > 0.1, "on the ground: {moved}");
    assert_eq!(session.transform(cancel), []);
    assert_eq!(place(session), before);

    // R Z 90, then S instead: from where it was; scaled twice by the pointer
    // twice as far from its middle, along its own axes.
    session.transform(KeyTransform { axis: z, amount: Some(90.0), ..hold(GizmoMode::Rotate) });
    let turned = Quat::from_rotation_z(90f32.to_radians()) * before.rotation;
    assert!(place(session).rotation.abs_diff_eq(turned, 1e-4) && place(session).translation == before.translation);
    let clip = session.view().view_proj(WIDTH as f32 / HEIGHT as f32).project_point3(before.translation);
    let middle = Vec2::new((clip.x + 1.0) * 0.5 * WIDTH as f32, (1.0 - clip.y) * 0.5 * HEIGHT as f32);
    session.transform(cancel);
    session.pointer(pointer(PointerKind::Move, middle + Vec2::new(0.0, 20.0)));
    session.transform(KeyTransform { axis: x, ..hold(GizmoMode::Scale) });
    session.pointer(pointer(PointerKind::Move, middle + Vec2::new(-40.0, 0.0)));
    let now = place(session);
    assert!(now.scale.abs_diff_eq(Vec3::new(2.0, 1.0, 1.0), 1e-3) && now.rotation == before.rotation, "{now:?}");
    // R with the pointer: a quarter turn round the middle, seen as it goes.
    session.transform(cancel);
    session.pointer(pointer(PointerKind::Move, middle + Vec2::new(30.0, 0.0)));
    session.transform(hold(GizmoMode::Rotate));
    session.pointer(pointer(PointerKind::Move, middle + Vec2::new(21.0, -21.0)));
    session.pointer(pointer(PointerKind::Move, middle + Vec2::new(0.0, -30.0)));
    let about = Quat::from_axis_angle(-session.view().forward(), 90f32.to_radians());
    assert!(place(session).rotation.angle_between(about * before.rotation) < 1e-2, "anticlockwise");
    // The mouse gone, and back: it goes on. Done, it's the file's.
    session.pointer(pointer(PointerKind::Leave, middle));
    let said = session.transform(done);
    assert!(matches!(said[..], [SceneEvent::Moved { rotation_degrees: Some(_), translation: None, .. }]), "{said:?}");
    assert!(place(session) != began);

    // Selected points: S Z 0 flattens them onto their middle's plane.
    let mesh = "[entity.Points]\npositions = [[-1, 0, 1], [1, 0, 3]]\n";
    assert_eq!(session.scene(&(scene.replace("rotation_degrees = [0, 90, 0]\n", "") + mesh)), Ok(2));
    session.set_brush(true);
    session.select(Some(1));
    session.set_csg_edit(CsgMode::Point, true);
    for _ in 0..6 {
        session.render().unwrap();
    }
    session.pointer(pointer(PointerKind::Down, Vec2::splat(1.0)));
    session.pointer(pointer(PointerKind::Move, Vec2::new(60.0, 60.0)));
    session.pointer(pointer(PointerKind::Move, Vec2::new(WIDTH as f32 - 2.0, HEIGHT as f32 - 2.0)));
    session.pointer(pointer(PointerKind::Up, Vec2::new(WIDTH as f32 - 2.0, HEIGHT as f32 - 2.0)));
    for _ in 0..4 {
        session.render().unwrap();
    }
    assert_eq!(session.picked_elements.last().map(Vec::len), Some(2), "both points");
    session.transform(KeyTransform { axis: z, amount: Some(0.0), ..hold(GizmoMode::Scale) });
    let said = session.transform(done);
    let Some(SceneEvent::Reshaped { entity: 1, components, .. }) = said.first() else { panic!("{said:?}") };
    let points: okami_geometry::Points = toml::from_str(&components[0].text).unwrap();
    assert_eq!(points.positions[..], [Vec3::new(-1.0, 0.0, 2.0), Vec3::new(1.0, 0.0, 2.0)]);

    session.set_csg_edit(CsgMode::Object, false);
    session.set_brush(false);
    session.select(None);
    session.picks.clear();
    session.picked_faces.clear();
    session.picked_elements.clear();
}

/// Points, edges and faces of meshes of no CSG object, each edited in a
/// mode of its own, and only those a mesh has: points alone, lines, a
/// surface open all round (no solid).
fn points_edges_and_faces_are_edited(session: &mut Session) {
    use okami_protocol::scene::{CsgMode, ElementPart};
    use okami_visual::glam::Vec3;
    let corners = [Vec3::new(-2.0, 0.0, 2.0), Vec3::new(2.0, 0.0, 2.0), Vec3::new(2.0, 0.0, -2.0), Vec3::new(-2.0, 0.0, -2.0)];
    let sheet = MeshData::from_loops(corners.to_vec(), &[vec![vec![0, 1, 2, 3]]]).unwrap();
    let component = |name: &str, text: String| format!("[entity.{name}]\n{text}\n");
    let points = component("Points", toml::to_string(&sheet.points).unwrap());
    let edges = component("EdgeTopology", toml::to_string(&sheet.edges).unwrap());
    let faces = component("FaceTopology", toml::to_string(&sheet.faces).unwrap());
    let open = |session: &mut Session, mesh: &str| {
        let scene = format!(
            "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 7, 9]\nrotation_degrees = [-38, 0, 0]\n[entity.Camera]\n\n\
             [[entity]]\nname = \"mesh\"\n[entity.Transform]\n{mesh}"
        );
        assert_eq!(session.scene(&scene), Ok(2));
        session.select(None);
        session.home();
        session.set_brush(true);
        session.select(Some(1));
        settle(session);
        assert_eq!(session.paint_bases.last(), Some(&Some(BrushBase::Mesh)));
    };
    fn settle(session: &mut Session) {
        for _ in 0..6 {
            session.render().unwrap();
        }
    }
    let at = |session: &Session, p: Vec3| {
        let clip = session.view().view_proj(WIDTH as f32 / HEIGHT as f32) * p.extend(1.0);
        Vec2::new((clip.x / clip.w + 1.0) * 0.5 * WIDTH as f32, (1.0 - clip.y / clip.w) * 0.5 * HEIGHT as f32)
    };
    // A left press at `from`, dragged to `to`: what's selected after, and what was said.
    let drag = |session: &mut Session, from: Vec2, to: Vec2| {
        session.picked_elements.clear();
        let mut said = session.pointer(pointer(PointerKind::Down, from));
        if from != to {
            said.extend(session.pointer(pointer(PointerKind::Move, from.midpoint(to))));
            said.extend(session.pointer(pointer(PointerKind::Move, to)));
        }
        said.extend(session.pointer(pointer(PointerKind::Up, to)));
        settle(session);
        let parts: Vec<ElementPart> = session.picked_elements.last().cloned().unwrap_or_default().into_iter().map(|e| e.part).collect();
        (parts, said)
    };
    let click = |session: &mut Session, p: Vec3| {
        let at = at(session, p);
        drag(session, at, at).0
    };
    let mode = |session: &mut Session, mode| {
        session.set_csg_edit(mode, false);
        settle(session);
    };
    // What the gizmo's blue arrow pulled towards the eye says.
    let pull = |session: &mut Session| {
        let gizmo = session.gizmo().expect("a gizmo on what's selected");
        let (from, end) = gizmo.line(2).unwrap();
        let tip = from.lerp(end, 0.8);
        let to = at(session, gizmo.origin + Vec3::Z * (gizmo.along(Vec3::Z, tip).unwrap() + 1.0));
        let (_, said) = drag(session, tip, to);
        let Some(SceneEvent::Reshaped { entity: 1, components, more: false }) = said.last().cloned() else { panic!("moved: {said:?}") };
        components
    };
    let names = |components: &[okami_protocol::scene::ComponentText]| components.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
    let corner = |components: &[okami_protocol::scene::ComponentText], i: usize| {
        let points: okami_geometry::Points = toml::from_str(&components[0].text).unwrap();
        points.positions[i]
    };

    // Points alone: no edges or faces to edit, seen though nothing draws them.
    open(session, &points);
    assert_eq!(session.paint_modes, [CsgMode::Object, CsgMode::Point]);
    mode(session, CsgMode::Point);
    assert_eq!(click(session, corners[1]), [ElementPart::Vertex(1)]);
    let components = pull(session);
    assert_eq!(names(&components), ["Points"], "nothing it hasn't got");
    assert!((corner(&components, 1).z - 3.0).abs() < 0.05 && corner(&components, 0) == corners[0], "{components:?}");
    for none in [CsgMode::Edge, CsgMode::Face] {
        mode(session, none);
        assert_eq!(click(session, Vec3::new(0.0, 0.0, 2.0)), [], "{none:?}");
    }

    // Lines: a point's mode takes only points, an edge's only edges.
    open(session, &format!("{points}{edges}"));
    assert_eq!(session.paint_modes, [CsgMode::Object, CsgMode::Point, CsgMode::Edge]);
    mode(session, CsgMode::Point);
    assert_eq!(click(session, Vec3::new(0.0, 0.0, 2.0)), [], "an edge, in point mode");
    // Drawn on from a point, one with no line yet too.
    for (scene, edges) in [(format!("{points}{edges}"), 5), (points.clone(), 1)] {
        open(session, &scene);
        mode(session, CsgMode::Point);
        assert_eq!(click(session, corners[1]), [ElementPart::Vertex(1)]);
        let said = session.mesh_tool(okami_protocol::scene::MeshTool::Extend);
        let Some(SceneEvent::Reshaped { components, .. }) = said.iter().find(|e| matches!(e, SceneEvent::Reshaped { .. })) else { panic!("{said:?}") };
        let (drawn, lines): (okami_geometry::Points, okami_geometry::EdgeTopology) =
            (toml::from_str(&components[0].text).unwrap(), toml::from_str(&components[1].text).unwrap());
        assert_eq!((names(components), drawn.positions.len(), lines.len()), (vec!["Points".into(), "EdgeTopology".into()], corners.len() + 1, edges));
    }
    open(session, &format!("{points}{edges}"));
    mode(session, CsgMode::Edge);
    assert_eq!(click(session, corners[0] + Vec3::X * 0.05).len(), 1, "at a corner, an edge in edge mode");
    // (Its gizmo is where the next click goes: cleared first.)
    assert_eq!(drag(session, Vec2::splat(4.0), Vec2::splat(4.0)).0, []);
    assert_eq!(click(session, Vec3::new(0.0, 0.0, 2.0)), [ElementPart::Edge([0, 1])]);
    let components = pull(session);
    assert_eq!(names(&components), ["Points", "EdgeTopology"]);
    assert!((corner(&components, 0).z - 3.0).abs() < 0.05 && (corner(&components, 1).z - 3.0).abs() < 0.05, "both its ends");

    // An open surface: a box of edges, a face pushed, a corner bending it.
    open(session, &format!("{points}{edges}{faces}"));
    assert_eq!(session.paint_modes, [CsgMode::Object, CsgMode::Point, CsgMode::Edge, CsgMode::Face]);
    mode(session, CsgMode::Edge);
    let (low, high) = (at(session, Vec3::new(-2.6, 0.0, 2.6)), at(session, Vec3::new(2.6, 0.0, -1.0)));
    assert_eq!(drag(session, low, high).0, [ElementPart::Edge([0, 1])], "both ends in the box");
    mode(session, CsgMode::Face);
    let middle = at(session, Vec3::ZERO);
    let (picked, said) = drag(session, middle, middle - Vec2::new(0.0, 30.0));
    assert!(matches!(picked[..], [ElementPart::Face(_)]), "{picked:?}");
    let Some(SceneEvent::Reshaped { components, .. }) = said.last() else { panic!("pushed: {said:?}") };
    let pushed = mesh_of(components);
    assert!(pushed.points.positions.iter().all(|p| p.y > 0.3) && pushed.faces.len() == 1, "up, though no solid: {pushed:?}");

    // Its edges and faces gone from the file: their modes too.
    open(session, &points);
    assert_eq!(session.paint_modes, [CsgMode::Object, CsgMode::Point]);
    mode(session, CsgMode::Point);
    let drawn = session.render().unwrap();
    let clip = at(session, corners[1]);
    let white = pixel(&drawn, clip);
    assert!(white.iter().take(3).all(|&c| c > 120), "a point drawn, with nothing else to show it: {white:?}");

    // Out of brush mode, nothing of it is edited.
    session.set_brush(false);
    settle(session);
    assert_eq!(click(session, corners[1]), []);
    session.set_csg_edit(CsgMode::Object, false);
    session.select(None);
    session.picks.clear();
    session.picked_faces.clear();
    session.picked_elements.clear();
}

/// The tools on what's selected, alike on a CSG object's piece and on a mesh
/// of its own: two edges subdivided cut the face between them, and one of the
/// two halves moved (dragged, or by the gizmo) is extruded; undone, whole again.
fn mesh_tools_cut_and_extrude(session: &mut Session) {
    use okami_protocol::scene::{CsgElement, CsgMode, ElementPart, KeyTransform, MeshTool, TransformAxis, TransformPhase};
    use okami_visual::glam::Vec3;
    let floor = piece(slab(6.0, 1.0), CsgOp::Union, 5);
    let bare = &floor[floor.find("[entity.Points]").unwrap()..];
    let camera = "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 7, 9]\nrotation_degrees = [-38, 0, 0]\n[entity.Camera]\n\n";
    let low = "[entity.Transform]\ntranslation = [0, -0.5, 0]\n";
    let object = format!("{camera}[[entity]]\nname = \"room\"\n[entity.Transform]\n[entity.Csg]\n\n[[entity]]\nname = \"floor\"\nparent = \"room\"\n{low}{floor}");
    let mesh = format!("{camera}[[entity]]\nname = \"floor\"\n{low}{bare}");
    fn settle(session: &mut Session) {
        for _ in 0..6 {
            session.render().unwrap();
        }
    }
    let at = |session: &Session, p: Vec3| {
        let clip = session.view().view_proj(WIDTH as f32 / HEIGHT as f32) * p.extend(1.0);
        Vec2::new((clip.x / clip.w + 1.0) * 0.5 * WIDTH as f32, (1.0 - clip.y / clip.w) * 0.5 * HEIGHT as f32)
    };
    let reshaped = |said: &[SceneEvent], entity: usize| match said.last() {
        Some(SceneEvent::Reshaped { entity: of, components, more: false }) if *of == entity => mesh_of(components),
        _ => panic!("{said:?}"),
    };
    let now = |session: &Session, entity: usize| {
        let (world, entity) = (session.world(), session.entity(entity).unwrap());
        let faces = world.get::<okami_geometry::FaceTopology>(entity).unwrap();
        (faces.len(), world.get::<okami_geometry::Points>(entity).unwrap().positions.len())
    };
    for (scene, entity, mode) in [(object, 2, CsgMode::Vertex), (mesh, 1, CsgMode::Edge)] {
        assert_eq!(session.scene(&scene), Ok(entity + 1));
        session.select(None);
        session.home();
        session.set_brush(true);
        session.select(Some(entity));
        session.set_csg_edit(mode, true);
        settle(session);
        let why = session.mesh_tool(MeshTool::Subdivide);
        assert_eq!(why, [SceneEvent::ToolRefused { message: "Subdivide: select an edge first".into() }]);
        // The top's front edge, and its back one.
        let element = |part| CsgElement { entity, part };
        session.picked_elements.clear();
        for (z, ctrl) in [(3.0, false), (-3.0, true)] {
            let edge = at(session, Vec3::new(-1.5, 0.0, z));
            session.pointer(Pointer { ctrl, ..pointer(PointerKind::Down, edge) });
            session.pointer(Pointer { ctrl, ..pointer(PointerKind::Up, edge) });
            settle(session);
        }
        let sides = [[6, 7], [2, 3]].map(|ends| element(ElementPart::Edge(ends)));
        assert_eq!(session.picked_elements.last().unwrap()[..], sides);
        let cut = reshaped(&session.mesh_tool(MeshTool::Subdivide), entity);
        assert_eq!((cut.faces.len(), cut.points.positions.len()), (7, 10));
        assert_eq!(cut.faces.channels.get::<u32>(okami_geometry::BRUSH).unwrap().iter().filter(|b| **b == 5).count(), 2, "its brush on both halves");
        settle(session);
        assert_eq!(session.picked_elements.last().unwrap()[..], [element(ElementPart::Edge([8, 9]))], "the cut is selected");

        // A half dragged up: the other stays, a wall between them.
        session.set_csg_edit(CsgMode::Face, false);
        session.set_snap(Snap { on: false, ..Snap::default() });
        settle(session);
        let half = at(session, Vec3::new(1.5, 0.0, 1.0));
        session.pointer(pointer(PointerKind::Down, half));
        session.pointer(pointer(PointerKind::Move, half - Vec2::new(0.0, 12.0)));
        session.pointer(pointer(PointerKind::Move, half - Vec2::new(0.0, 25.0)));
        let made = reshaped(&session.pointer(pointer(PointerKind::Up, half - Vec2::new(0.0, 25.0))), entity);
        settle(session);
        assert_eq!((made.faces.len(), made.points.positions.len()), (8, 12), "extruded");
        let image = session.render().unwrap();
        let png = image::RgbaImage::from_raw(image.width, image.height, image.pixels.clone()).unwrap();
        png.save(std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("extruded_{entity}.png"))).unwrap();
        let left = made.points.positions.iter().filter(|p| p.x < 0.0).map(|p| p.y).fold(f32::MIN, f32::max);
        let right = made.points.positions.iter().filter(|p| p.x > 0.0).map(|p| p.y).fold(f32::MIN, f32::max);
        assert!(left == 0.5 && right > 0.8, "{left}, {right}");

        // Undone; the same half by the gizmo's keys, G Y 1; cancelled, as it was.
        session.queue(okami_protocol::scene::SceneCommand::Undo);
        settle(session);
        assert_eq!(now(session, entity), (7, 10));
        let up = KeyTransform { mode: GizmoMode::Translate, axis: Some(TransformAxis::Y), amount: Some(1.0), ..KeyTransform::default() };
        session.transform(up);
        settle(session);
        assert_eq!(now(session, entity), (8, 12), "extruded as it's held");
        session.transform(KeyTransform { phase: TransformPhase::Cancel, ..up });
        settle(session);
        assert_eq!(now(session, entity), (7, 10));
        session.transform(up);
        let made = reshaped(&session.transform(KeyTransform { phase: TransformPhase::Done, ..up }), entity);
        assert_eq!(made.points.positions.iter().filter(|p| p.y == 1.5).count(), 4);
        settle(session);
        // Inset what's selected, still that face.
        let inset = reshaped(&session.mesh_tool(MeshTool::Inset), entity);
        assert_eq!(inset.faces.len(), 12);
        for faces in [8, 7, 6] {
            settle(session);
            session.queue(okami_protocol::scene::SceneCommand::Undo);
            settle(session);
            assert_eq!(now(session, entity).0, faces);
        }
        session.set_csg_edit(CsgMode::Object, false);
        session.set_brush(false);
        session.select(None);
    }
    session.set_snap(Snap::default());
    session.picks.clear();
    session.picked_faces.clear();
    session.picked_elements.clear();
}

/// Brush mode on a CSG object (csg.md §9): what its face brushes made is
/// `Hidden` (not drawn, not picked), its meshes still drawn; back when
/// brush mode goes off.
fn csg_brush_mode_hides_what_faces_made(session: &mut Session) {
    use okami_ecs::Hidden;
    let scene = "[[entity]]\nname = \"room\"\n[entity.Transform]\n[entity.Csg]\n[entity.BrushSets]\npalette.1 = { type = \"marker\" }\n\n\
                 [[entity]]\nname = \"floor\"\nparent = \"room\"\n[entity.Transform]\ntranslation = [0, -0.5, 0]\n\
                 ";
    let scene = |size| scene.to_owned() + &piece(slab(size, 1.0), CsgOp::Union, 1);
    assert_eq!(session.scene(&scene(6.0)), Ok(2));
    session.select(None);
    session.home();
    // The crate sits on the floor's middle, where the view looks.
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    let crates = |session: &Session| -> Vec<bool> {
        let world = session.world();
        let made: Vec<_> = world.entities().filter(|&e| world.get::<okami_sim::brush::BrushMade>(e).is_some_and(|m| matches!(m.key, okami_sim::brush::MadeKey::Face { .. }))).collect();
        made.into_iter().map(|e| world.get::<Hidden>(e).is_some()).collect()
    };
    let mut with = render_until_drawn(session);
    for _ in 0..200 {
        if !crates(session).is_empty() {
            break;
        }
        with = session.render().unwrap();
    }
    assert_eq!(crates(session), [false], "the face brush made its crate, drawn");
    session.set_brush(true);
    session.select(Some(1)); // the floor: its object is what brush mode works on
    let mut without = session.render().unwrap();
    for _ in 0..3 {
        without = session.render().unwrap();
    }
    assert_eq!(crates(session), [true], "hidden while brush mode is on the object");
    assert_eq!(session.paint_bases.last(), Some(&Some(BrushBase::Csg)));
    assert_ne!(pixel(&with, centre), pixel(&without, centre), "the crate isn't drawn");
    // Edited while brush mode is on (the object made again each time, its
    // crate anew): never a frame with it shown.
    for size in 7..=9 {
        session.queue(SceneCommand::Scene { text: scene(size as f32), path: None });
        for frame in 0..6 {
            session.render().unwrap();
            let shown = crates(session);
            assert!(shown.iter().all(|&hidden| hidden), "size {size}, frame {frame}: a crate shown {shown:?}");
        }
    }
    session.set_brush(false);
    session.render().unwrap();
    assert_eq!(crates(session), [false], "drawn again with brush mode off");
    session.select(None);
}

/// Brush mode on a CSG object: in object mode a click selects primitives
/// and the gizmo is there; in geometry edit there's no gizmo, a click picks
/// the vertex, edge or face of a primitive under the pointer (Ctrl/Cmd adds
/// or takes away vertices and edges; one face at a time), a box the
/// vertices or edges in it, what a click would pick is drawn, and a face
/// dragged is pushed (csg.md §9 steps 3 and 4).
fn csg_geometry_edit_picks_elements(session: &mut Session) {
    use okami_protocol::scene::{CsgElement, CsgMode, ElementPart};
    use okami_visual::glam::Vec3;
    let scene = "[[entity]]\nname = \"room\"\n[entity.Transform]\n[entity.Csg]\n\n\
                 [[entity]]\nname = \"floor\"\nparent = \"room\"\n[entity.Transform]\ntranslation = [0, -0.5, 0]\n\
                 FLOOR\n\
                 [[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 7, 9]\nrotation_degrees = [-38, 0, 0]\n[entity.Camera]\n";
    let scene = scene.replace("FLOOR", &piece(slab(6.0, 1.0), CsgOp::Union, 5));
    assert_eq!(session.scene(&scene), Ok(3));
    session.select(None);
    session.home(); // from the scene's camera: the floor in view
    render_until_drawn(session);
    session.set_brush(true);
    session.select(Some(1));
    for _ in 0..3 {
        session.render().unwrap();
    }
    // Where the floor's top's points are drawn (its top at y = 0).
    let size = Vec2::new(WIDTH as f32, HEIGHT as f32);
    let view_proj = session.view().view_proj(size.x / size.y);
    let screen = |p: Vec3| {
        let clip = view_proj * p.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        Vec2::new((ndc.x + 1.0) * 0.5 * size.x, (1.0 - ndc.y) * 0.5 * size.y)
    };
    let click = |session: &mut Session, at: Vec2, ctrl: bool, selected: usize| -> Vec<CsgElement> {
        let press = |kind| Pointer { ctrl, ..pointer(kind, at) };
        let picks = session.picks.len();
        session.pointer(press(PointerKind::Down));
        session.pointer(press(PointerKind::Up));
        for _ in 0..4 {
            if session.picks.len() > picks {
                break;
            }
            session.render().unwrap();
        }
        assert!(session.picks.len() > picks, "a click at {at} said nothing");
        assert_eq!(session.picks.last(), Some(&Some(selected)), "what's selected after the click");
        session.picked_elements.last().cloned().unwrap_or_default()
    };
    let element = |part| CsgElement { entity: 1, part };
    // Object mode (brush mode's start): the gizmo on the floor.
    assert!(session.gizmo_drawn().is_some(), "object mode: the gizmo moves primitives");
    session.set_csg_edit(CsgMode::Vertex, false);
    session.render().unwrap();
    assert!(session.gizmo_drawn().is_none(), "vertex mode: no gizmo");
    // The floor was selected: the room now (its elements are what a click picks).
    assert_eq!(session.picks.last(), Some(&Some(0)), "vertex mode selects the object, not its primitive");
    // The front left corner of the top (a box's corner 6: −x, +y, +z), an
    // edge's middle along the front, the top's middle (away from every
    // edge, the hidden ones under it too).
    let (corner, edge, top) = (Vec3::new(-3.0, 0.0, 3.0), Vec3::new(-1.5, 0.0, 3.0), Vec3::new(0.5, 0.0, 0.5));
    // A box dragged from one pixel to another (Ctrl/Cmd, Alt held), its
    // elements once released; drawn while it's dragged.
    let drag = |session: &mut Session, from: Vec2, to: Vec2, ctrl: bool, alt: bool| -> Vec<CsgElement> {
        let press = |kind, at: Vec2| Pointer { ctrl, alt, ..pointer(kind, at) };
        let picks = session.picks.len();
        session.pointer(press(PointerKind::Down, from));
        session.pointer(press(PointerKind::Move, from.lerp(to, 0.5)));
        session.pointer(press(PointerKind::Move, to));
        session.pointer(press(PointerKind::Up, to));
        for _ in 0..4 {
            if session.picks.len() > picks {
                break;
            }
            session.render().unwrap();
        }
        assert!(session.picks.len() > picks, "a box from {from} to {to} said nothing");
        session.picked_elements.last().cloned().unwrap_or_default()
    };
    // Vertex mode: a click picks a vertex first, then an edge; never a
    // face (Ctrl on the top's middle, away from corners and edges, adds
    // nothing to the corner).
    let face = element(ElementPart::Face("top".into()));
    assert_eq!(click(session, screen(corner) + Vec2::new(3.0, -2.0), false, 0), [element(ElementPart::Vertex(6))], "a corner first");
    let picks = session.picks.len();
    session.pointer(Pointer { ctrl: true, ..pointer(PointerKind::Down, screen(top)) });
    session.pointer(Pointer { ctrl: true, ..pointer(PointerKind::Up, screen(top)) });
    for _ in 0..3 {
        session.render().unwrap();
    }
    assert!(
        session.picks.len() == picks || session.picked_elements.last() == Some(&vec![element(ElementPart::Vertex(6))]),
        "vertex mode: no faces: {:?}",
        session.picked_elements.last()
    );
    // Selected, it has the gizmo: a press near it takes the gizmo, not
    // a vertex. Cleared (a click on nothing), just past the outline, off
    // the object: the corner still.
    assert!(session.gizmo().is_some_and(|g| g.origin.abs_diff_eq(corner, 1e-4)), "the gizmo on the selected corner");
    assert_eq!(click(session, Vec2::new(4.0, 4.0), false, 0), [], "a click on nothing clears it");
    assert!(session.gizmo().is_none(), "nothing selected: no gizmo");
    assert_eq!(click(session, screen(corner) + Vec2::new(-5.0, 0.0), false, 0), [element(ElementPart::Vertex(6))], "past the outline");
    // Right on the back bottom corner (0), hidden behind the floor: the back
    // top one (2), a few pixels above it and seen, instead.
    let hidden = screen(Vec3::new(-3.0, -1.0, -3.0));
    assert_eq!(click(session, hidden, false, 0), [element(ElementPart::Vertex(2))], "a hidden corner isn't picked");
    // Ctrl: added, then (the first) taken away; clicked clear of the
    // gizmo, between them (the test's view is small).
    let right = Vec3::new(3.0, 0.0, 3.0);
    let both = click(session, screen(right) + Vec2::new(-3.0, -2.0), true, 0);
    assert_eq!(both, [element(ElementPart::Vertex(2)), element(ElementPart::Vertex(7))]);
    let one = click(session, hidden, true, 0);
    assert_eq!(one, [element(ElementPart::Vertex(7))]);
    // A box round the front left corner: it alone.
    let round = |p: Vec3, r: f32| (screen(p) - Vec2::splat(r), screen(p) + Vec2::splat(r));
    let (from, to) = round(corner, 3.0);
    assert_eq!(drag(session, from, to, false, false), [element(ElementPart::Vertex(6))], "a box: what's in it");
    // An edge: clicked along its middle (the corner cleared first, and
    // the edge after: their gizmos would take the presses).
    assert_eq!(click(session, Vec2::new(4.0, 4.0), false, 0), []);
    assert_eq!(click(session, screen(edge) + Vec2::new(0.0, -2.0), false, 0), [element(ElementPart::Edge([6, 7]))]);
    assert!(session.gizmo().is_some_and(|g| g.origin.abs_diff_eq(Vec3::new(0.0, 0.0, 3.0), 1e-4)), "the gizmo on the edge's middle");
    assert_eq!(click(session, Vec2::new(4.0, 4.0), false, 0), [], "the view's corner: nothing");
    // A box takes only vertices: round the front top edge, its two ends.
    let (front_left, front_right) = (screen(corner), screen(right));
    let (from, to) = (front_left.min(front_right) - Vec2::splat(3.0), front_left.max(front_right) + Vec2::splat(3.0));
    let ends = [element(ElementPart::Vertex(6)), element(ElementPart::Vertex(7))];
    assert_eq!(drag(session, to, from, false, false), ends, "a box: the vertices in it");
    let (from, to) = round(edge, 2.0);
    assert_eq!(drag(session, from, to, false, false), [], "a box with no corner in it: nothing");
    // While it's dragged, the box is drawn.
    let (from, to) = (Vec2::new(20.0, 20.0), Vec2::new(60.0, 50.0));
    let edge_at = Vec2::new(40.0, 20.0);
    let before = session.render().unwrap();
    session.pointer(pointer(PointerKind::Down, from));
    session.pointer(pointer(PointerKind::Move, to));
    let mut dragged = session.render().unwrap();
    for _ in 0..2 {
        dragged = session.render().unwrap();
    }
    assert_ne!(pixel(&before, edge_at), pixel(&dragged, edge_at), "the box is drawn");
    session.pointer(pointer(PointerKind::Leave, to));
    session.render().unwrap();
    let picks = session.picks.len();
    session.render().unwrap();
    assert_eq!(session.picks.len(), picks, "a box that left the viewport selects nothing");
    // Vertices and edges mix: the back left corner, then Ctrl the front edge.
    let corner2 = click(session, screen(Vec3::new(-3.0, 0.0, -3.0)) + Vec2::new(3.0, 2.0), false, 0);
    assert_eq!(corner2, [element(ElementPart::Vertex(2))]);
    let mixed = click(session, screen(edge) + Vec2::new(0.0, -2.0), true, 0);
    assert_eq!(mixed, [element(ElementPart::Vertex(2)), element(ElementPart::Edge([6, 7]))], "an edge added to the corner");

    // Face mode: only faces stay (none of these), a click picks the face
    // seen, even beside a corner (one at a time: a press never toggles).
    session.set_csg_edit(CsgMode::Face, false);
    session.render().unwrap();
    assert_eq!(session.picked_elements.last(), Some(&vec![]), "face mode: the vertex and the edge go");
    assert_eq!(click(session, screen(corner) + Vec2::new(3.0, -2.0), false, 0), std::slice::from_ref(&face), "the top, beside a corner");
    assert_eq!(click(session, Vec2::new(4.0, 4.0), false, 0), [], "cleared");

    // What a click would pick is drawn: the top, tinted, under the pointer.
    let at = screen(top);
    session.pointer(pointer(PointerKind::Leave, at));
    let away = session.render().unwrap();
    session.pointer(pointer(PointerKind::Move, at));
    let mut hovered = session.render().unwrap();
    for _ in 0..2 {
        hovered = session.render().unwrap();
    }
    assert_ne!(pixel(&away, at), pixel(&hovered, at), "what a click would pick is drawn");

    // Object mode again: the elements go, the room stays selected; a click
    // selects the floor whole.
    session.set_csg_edit(CsgMode::Object, false);
    session.render().unwrap();
    assert_eq!((session.picks.last(), session.picked_elements.last()), (Some(&Some(0)), Some(&vec![])));
    // (Away from the gizmo, in the top's middle again now.)
    assert_eq!(click(session, screen(Vec3::new(-1.5, 0.0, -1.0)), false, 1), []);
    assert_eq!(session.picked_faces.last(), Some(&None), "object mode: the primitive whole, no face of it");
    assert!(session.gizmo_drawn().is_some());

    // Push and pull (face mode): the top dragged up from a point of it,
    // not selected first, the floor grows taller, its bottom staying put,
    // said as `reshaped` when let go; the top selected by the press.
    session.set_csg_edit(CsgMode::Face, false);
    session.render().unwrap();
    let grab = screen(Vec3::new(-1.5, 0.0, -1.0));
    let up = Vec2::new(0.0, -30.0);
    assert!(session.pointer(pointer(PointerKind::Down, grab)).is_empty());
    assert!(session.pointer(pointer(PointerKind::Move, grab + Vec2::new(0.0, -2.0))).is_empty(), "not past the slop yet");
    let moving = session.pointer(pointer(PointerKind::Move, grab + up * 0.5));
    assert!(matches!(moving.as_slice(), [SceneEvent::Moving { entity: 1 }]), "moving: {moving:?}");
    session.pointer(pointer(PointerKind::Move, grab + up));
    let said = session.pointer(pointer(PointerKind::Up, grab + up));
    let [SceneEvent::Reshaped { entity: 1, components, more: false }] = said.as_slice() else {
        panic!("let go: {said:?}");
    };
    let points = mesh_of(components).points.positions;
    let raised = points[2].y;
    assert!(raised > 0.7, "taller: {points:?}");
    for (i, point) in points.iter().enumerate() {
        let want = if i & 2 != 0 { raised } else { -0.5 };
        assert!(point.y == want && point.x.abs() == 3.0 && point.z.abs() == 3.0, "taller only, its bottom put: {points:?}");
    }
    session.render().unwrap();
    assert_eq!(session.picked_elements.last(), Some(&vec![face.clone()]), "the face pushed stays selected");
    // The world shows it so already (the file is the editor's to write):
    // the selected top's gizmo, on its middle, went up with it.
    let gizmo = session.gizmo().expect("the top still selected: its gizmo");
    assert!((gizmo.origin.y - (raised - 0.5)).abs() < 1e-3, "the top raised in the world: {}", gizmo.origin);

    // Vertices moved by the gizmo (csg.md §9 step 5): the scene afresh,
    // the top front right corner (7) selected, the gizmo on it; dragged up
    // its Y arrow, the floor's top is bent and split (the
    // right and the front stay flat: the corner keeps to their planes),
    // said as `reshaped` when let go. (The text changed, or it isn't made
    // again: the push above stays in the world.)
    assert_eq!(session.scene(&format!("{scene}# afresh\n")), Ok(3));
    session.select(Some(1));
    session.set_csg_edit(CsgMode::Vertex, false);
    for _ in 0..3 {
        session.render().unwrap();
    }
    let right = Vec3::new(3.0, 0.0, 3.0);
    assert_eq!(click(session, screen(right) + Vec2::new(-3.0, -2.0), false, 0), [element(ElementPart::Vertex(7))]);
    let gizmo = session.gizmo().expect("a vertex selected: the gizmo on it");
    assert!(gizmo.origin.abs_diff_eq(right, 1e-4), "on the corner: {}", gizmo.origin);
    let (centre, tip) = gizmo.line(1).expect("the Y arrow on screen");
    let grab = centre.lerp(tip, 0.7);
    let up = (tip - centre).normalize() * 30.0;
    assert!(session.pointer(pointer(PointerKind::Down, grab)).is_empty());
    let moving = session.pointer(pointer(PointerKind::Move, grab + up * 0.5));
    assert!(matches!(moving.as_slice(), [SceneEvent::Moving { entity: 1 }]), "moving: {moving:?}");
    session.pointer(pointer(PointerKind::Move, grab + up));
    let said = session.pointer(pointer(PointerKind::Up, grab + up));
    let [SceneEvent::Reshaped { entity: 1, components, more: false }] = said.as_slice() else {
        panic!("let go: {said:?}");
    };
    let MeshData { points, faces, .. } = mesh_of(components);
    let vertices: Vec<[f32; 3]> = points.positions.iter().map(|p| p.to_array()).collect();
    // A box's corner i: −/+ half its size in x, y, z by bits 0, 1, 2 of i.
    let half = Vec3::new(3.0, 0.5, 3.0);
    let corners: Vec<Vec3> =
        (0..8).map(|i| half * Vec3::new([-1.0, 1.0][i & 1], [-1.0, 1.0][(i >> 1) & 1], [-1.0, 1.0][(i >> 2) & 1])).collect();
    for (i, (v, c)) in vertices.iter().zip(&corners).enumerate() {
        if i == 7 {
            assert!(v[1] > 0.7 && v[0] == c.x && v[2] == c.z, "the corner raised, straight up: {v:?}");
        } else {
            assert_eq!(Vec3::from(*v), *c, "corner {i} stays");
        }
    }
    assert_eq!(faces.len(), 7, "the top in two");
    assert!(faces.find("top").is_some(), "the top keeps its name");
    let brushes: Vec<u32> = faces.channels.get(okami_geometry::BRUSH).unwrap().to_vec();
    assert_eq!(brushes.iter().filter(|&&brush| brush == 5).count(), 2, "both have the top's brush: {brushes:?}");
    // The world has it so already: the gizmo where the corner went.
    let raised = session.gizmo().expect("the gizmo still on the corner");
    assert!((raised.origin.y - (vertices[7][1] - 0.5)).abs() < 1e-3, "the corner raised in the world: {}", raised.origin);

    // A face selected has the gizmo too (on its middle): dragged, its
    // corners move as if they were selected. The top up its Y arrow: its
    // four corners (those with bit 1) raised alike, still one flat face.
    assert_eq!(session.scene(&format!("{scene}# afresh again\n")), Ok(3));
    session.select(Some(1));
    session.set_csg_edit(CsgMode::Face, false);
    for _ in 0..3 {
        session.render().unwrap();
    }
    assert_eq!(click(session, screen(Vec3::new(-1.5, 0.0, 1.0)), false, 0), std::slice::from_ref(&face));
    let gizmo = session.gizmo().expect("a face selected: the gizmo on it");
    assert!(gizmo.origin.abs_diff_eq(Vec3::ZERO, 1e-4), "on the top's middle: {}", gizmo.origin);
    let (centre, tip) = gizmo.line(1).expect("the Y arrow on screen");
    let grab = centre.lerp(tip, 0.7);
    let up = (tip - centre).normalize() * 30.0;
    assert!(session.pointer(pointer(PointerKind::Down, grab)).is_empty());
    session.pointer(pointer(PointerKind::Move, grab + up * 0.5));
    session.pointer(pointer(PointerKind::Move, grab + up));
    let said = session.pointer(pointer(PointerKind::Up, grab + up));
    let [SceneEvent::Reshaped { entity: 1, components, more: false }] = said.as_slice() else {
        panic!("let go: {said:?}");
    };
    let MeshData { points, faces, .. } = mesh_of(components);
    let vertices: Vec<[f32; 3]> = points.positions.iter().map(|p| p.to_array()).collect();
    let raised = vertices[2][1];
    assert!(raised > 0.7, "raised: {vertices:?}");
    for (i, (v, c)) in vertices.iter().zip(&corners).enumerate() {
        let want = if i & 2 != 0 { Vec3::new(c.x, raised, c.z) } else { *c };
        assert!(Vec3::from(*v).abs_diff_eq(want, 1e-5), "corner {i}: {v:?}");
    }
    assert_eq!(faces.len(), 6, "the top moved flat: still six faces");
    // Off the gizmo, the selected face is still pushed by dragging it.
    session.render().unwrap();
    let on_top = screen(Vec3::new(-1.5, raised - 0.5, 1.0));
    assert!(session.pointer(pointer(PointerKind::Down, on_top)).is_empty());
    session.pointer(pointer(PointerKind::Move, on_top + up * 0.5));
    session.pointer(pointer(PointerKind::Move, on_top + up));
    let said = session.pointer(pointer(PointerKind::Up, on_top + up));
    assert!(matches!(said.as_slice(), [SceneEvent::Reshaped { entity: 1, more: false, .. }]), "pushed: {said:?}");

    // Only faces seen: a pit cut into the floor, its box's top in the
    // floor's plane. Into it, its floor (the pit's bottom), not that lid,
    // where there's nothing to see.
    let scene = scene + "\n[[entity]]\nname = \"pit\"\nparent = \"room\"\n[entity.Transform]\ntranslation = [0, -0.45, 0]\n"
        + &piece(slab(5.0, 0.9), CsgOp::Subtract, 0);
    assert_eq!(session.scene(&scene), Ok(4));
    session.select(Some(1));
    session.set_csg_edit(CsgMode::Face, false);
    for _ in 0..3 {
        session.render().unwrap();
    }
    let pit = click(session, screen(Vec3::new(0.0, -0.9, 0.0)), false, 0);
    assert_eq!(pit, [CsgElement { entity: 3, part: ElementPart::Face("bottom".into()) }], "a face seen, not the cutter's lid");
    session.set_csg_edit(CsgMode::Vertex, false);
    session.render().unwrap();
    // A cutter's corner in sight: the pit's far bottom left (0), seen across it.
    let far = click(session, screen(Vec3::new(-2.5, -0.9, -2.5)), false, 0);
    assert_eq!(far, [CsgElement { entity: 3, part: ElementPart::Vertex(0) }], "a cutter's corner seen");
    // Its near bottom left (4), behind the lip: not picked (the far one
    // cleared first: its gizmo reaches over it in the test's small view).
    assert_eq!(click(session, Vec2::new(4.0, 4.0), false, 0), []);
    let near_at = screen(Vec3::new(-2.5, -0.9, 2.5));
    let near = click(session, near_at, false, 0);
    assert_ne!(near, [CsgElement { entity: 3, part: ElementPart::Vertex(4) }], "a cutter's corner hidden");
    // X-ray: every vertex drawn (the hidden back bottom corner of the
    // floor too) and picked, seen or not.
    assert_eq!(click(session, Vec2::new(4.0, 4.0), false, 0), []);
    let behind = screen(Vec3::new(3.0, -1.0, -3.0));
    let plain = session.render().unwrap();
    session.set_csg_edit(CsgMode::Vertex, true);
    let mut xrayed = session.render().unwrap();
    for _ in 0..2 {
        xrayed = session.render().unwrap();
    }
    assert_ne!(pixel(&plain, behind), pixel(&xrayed, behind), "X-ray: a hidden corner drawn");
    let near = click(session, near_at, false, 0);
    assert_eq!(near, [CsgElement { entity: 3, part: ElementPart::Vertex(4) }], "X-ray: a hidden corner picked");

    session.set_csg_edit(CsgMode::Object, false);
    session.set_brush(false);
    session.select(None);
    session.picks.clear();
    session.picked_faces.clear();
    session.picked_elements.clear();
}

/// A mesh dropped without a material wears the engine's default one
/// (`engine:materials/default.material.toml`): a purple and orange checker,
/// both colours somewhere on the cube.
fn default_material(session: &mut Session) {
    let plain = SCENE.replace("material = \"#cube.material\"\n", "").replace("color = [1, 0, 0, 1]\n", "");
    assert!(!plain.contains("material ="));
    assert_eq!(session.scene(&plain), Ok(2));
    session.select(None);
    session.home();
    let image = render_until_drawn(session);
    let (mut purple, mut orange) = (0, 0);
    for y in (HEIGHT / 4..HEIGHT * 3 / 4).step_by(2) {
        for x in (WIDTH / 4..WIDTH * 3 / 4).step_by(2) {
            let [r, g, b] = pixel(&image, Vec2::new(x as f32, y as f32)).map(i32::from);
            if b > g + 20 && r > g + 10 {
                purple += 1;
            }
            if r > b + 60 && g > b + 20 {
                orange += 1;
            }
        }
    }
    assert!(purple > 20 && orange > 20, "a purple and orange checker: {purple} purple, {orange} orange");
}

/// A scene without lights (a prefab, usually) is lit while it's looked at; with one of its own it's as dark as that makes it,
/// and played it's as the game has it.
fn lit_while_it_has_no_lights(session: &mut Session) {
    let plain = SCENE.replace("material = \"#cube.material\"\n", "").replace("color = [1, 0, 0, 1]\n", "");
    let brightness = |session: &mut Session| {
        session.select(None);
        session.home();
        let image = render_until_drawn(session);
        pixel(&image, Vec2::new(WIDTH as f32, HEIGHT as f32) / 2.0).iter().map(|c| u32::from(*c)).sum::<u32>()
    };
    assert_eq!(session.scene(&plain), Ok(2));
    let lit = brightness(session);
    assert_eq!(session.all::<okami_visual::Light>().len(), 0, "no light is added to it");
    assert!(session.play());
    session.render().unwrap();
    let played = pixel(&session.render().unwrap(), Vec2::new(WIDTH as f32, HEIGHT as f32) / 2.0).iter().map(|c| u32::from(*c)).sum::<u32>();
    session.stop_play();
    // Above the cube: its icon isn't in the middle, where the brightness is read.
    let off = format!("{plain}\n[[entity]]\nname = \"off\"\n[entity.Transform]\ntranslation = [0, 3, 0]\n[entity.Light]\nintensity = 0\n");
    assert_eq!(session.scene(&off), Ok(3));
    let dark = brightness(session);
    assert!(lit > dark * 2 && lit > played * 2, "{lit} lit, {played} played, {dark} with a light that's off");
}

/// An edit of components (`components`) is put on the entities there are:
/// nothing is made again, and what follows from them (an icon, an animated
/// value) follows.
fn components_are_put_on_their_entities(session: &mut Session) {
    use okami_protocol::scene::EditChange;
    use okami_visual::{Transform, glam::Vec3, sprite::SpriteDraw, static_mesh::MeshDraw};

    let scene = |cube: &str, light: &str, slider: &str| {
        format!(
            "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 0, 4]\n[entity.Camera]\n\n\
             [[entity]]\nname = \"cube\"\n[entity.Transform]\n[entity.MeshDraw]\n{cube}\n\n\
             [[entity]]\nname = \"lamp\"\n{light}\n\
             [[entity]]\nname = \"slider\"\n[entity.Transform]\n{slider}\n\n\
             [[track]]\nentity = \"slider\"\nfield = \"Transform\"\nkeys = [{{ time = 0, translation = [1, 2, 3] }}]\n"
        )
    };
    let mesh = |color: &str| format!("mesh = \"#cube.mesh\"\nmaterial = \"#cube.material\"\ncolor = {color}");
    let (red, green, lamp) = (mesh("[1, 0, 0, 1]"), mesh("[0, 1, 0, 1]"), "[entity.Transform]\n[entity.Light]\ncolor = [1, 0, 0]\n");
    assert_eq!(session.scene(&scene(&red, lamp, "scale = 1")), Ok(4));
    session.render().unwrap();
    session.render().unwrap();
    let all = |s: &Session| (0..4).map(|i| s.entity(i).unwrap()).collect::<Vec<_>>();
    let before = all(session);
    let edit = |entity, component: &str, value: Option<&str>| match value {
        Some(value) => EditChange::Set { entity, component: component.into(), value: value.into() },
        None => EditChange::Remove { entity, component: component.into() },
    };
    let mut step = 0;
    let mut send = |s: &mut Session, changes: Vec<EditChange>| {
        step += 1;
        let said = s.command(SceneCommand::Edit { step, changes });
        (0..3).for_each(|_| drop(s.render().unwrap()));
        said
    };

    let light = edit(2, "Light", Some("color = [0, 0, 1]"));
    let said = send(session, vec![edit(1, "MeshDraw", Some(&green)), light, edit(3, "Transform", Some("scale = 2"))]);
    assert!(!said.iter().any(|e| matches!(e, SceneEvent::Refused { .. })), "{said:?}");
    assert_eq!(all(session), before, "the same entities");
    {
        let world = session.world();
        assert_eq!(world.get::<MeshDraw>(before[1]).unwrap().color.to_array(), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(world.get::<SpriteDraw>(before[2]).unwrap().color.to_array(), [0.0, 0.0, 1.0, 1.0], "the lamp's icon too");
        let slider = world.get::<Transform>(before[3]).unwrap();
        assert_eq!((slider.scale, slider.translation), (Vec3::splat(2.0), Vec3::new(1.0, 2.0, 3.0)), "where its track has it, as big as the file says");
    }

    // One that doesn't load: said, and nothing changes.
    let said = send(session, vec![edit(1, "MeshDraw", Some(&mesh("\"green\"")))]);
    assert!(said.iter().any(|e| matches!(e, SceneEvent::Refused { message } if message.contains("cube"))), "{said:?}");
    assert_eq!(all(session), before);

    // Played: what's on screen, the scene as edited; and after it.
    let color = |s: &Session| s.world().get::<MeshDraw>(s.entity(1).unwrap()).unwrap().color.to_array();
    assert!(session.play());
    session.stop_play();
    session.render().unwrap();
    assert_eq!(color(session), [0.0, 1.0, 0.0, 1.0], "the edit, there through the play");

    // Taken away: off its entity, with its icon; nothing is made again.
    let before = all(session);
    send(session, vec![edit(2, "Light", None)]);
    let after = all(session);
    assert_eq!(after, before);
    assert!(session.world().get::<SpriteDraw>(after[2]).is_none());
}

/// A sprite naming only a texture is drawn in the engine's sprite material:
/// tinted, see-through (to a click too) where the texture is; one naming
/// nothing, a plain square.
fn sprites_show_a_texture(session: &mut Session) {
    let scene = |look: &str| {
        format!(
            "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 0, 4]\n[entity.Camera]\n\n\
             [[entity]]\nname = \"behind\"\n[entity.Transform]\ntranslation = [0, 0, -1]\n[entity.SpriteDraw]\ncolor = [1, 0, 0, 1]\nsize = [3, 3]\n\n\
             [[entity]]\nname = \"front\"\n[entity.Transform]\n[entity.SpriteDraw]\nsize = [2, 2]\n{look}\n"
        )
    };
    let (left, right) = (Vec2::new(WIDTH as f32 / 2.0 - 12.0, HEIGHT as f32 / 2.0), Vec2::new(WIDTH as f32 / 2.0 + 12.0, HEIGHT as f32 / 2.0));
    let last_image = std::cell::RefCell::new(session.render().unwrap());
    let mut shows = |look: &str, expected: fn([u8; 3], [u8; 3]) -> bool| {
        assert_eq!(session.scene(&scene(look)), Ok(3));
        session.select(None);
        session.home();
        let mut last = Default::default();
        let drawn = (0..500).any(|_| {
            thread::sleep(Duration::from_millis(10));
            let image = session.render().expect("a frame");
            last = (pixel(&image, left), pixel(&image, right));
            if let Ok(path) = std::env::var("OKAMI_SAVE_SPRITE") {
                image::save_buffer(path, &image.pixels, image.width, image.height, image::ColorType::Rgba8).unwrap();
            }
            // From its middle on all red: no line of its other side at its edge.
            let clear = (102..135).all(|x| is(pixel(&image, Vec2::new(x as f32, right.y)), [true, false, false]));
            *last_image.borrow_mut() = image;
            expected(last.0, last.1) && (clear || !look.starts_with("texture"))
        });
        assert!(drawn, "{look}: {last:?}");
        [left, right].map(|at| {
            // (What the last one selected has a gizmo in the way.)
            session.select(None);
            session.pointer(pointer(PointerKind::Down, at));
            session.pointer(pointer(PointerKind::Up, at));
            let answered = (0..100).any(|_| {
                session.render().unwrap();
                !session.picks.is_empty()
            });
            assert!(answered, "{look}: no answer to a click at {at}");
            std::mem::take(&mut session.picks)[0]
        })
    };
    fn is([r, g, b]: [u8; 3], want: [bool; 3]) -> bool {
        [r, g, b].iter().zip(want).all(|(&c, on)| if on { c > 180 } else { c < 60 })
    }
    let picked = shows("texture = \"textures/half.png\"", |l, r| is(l, [false, true, false]) && is(r, [true, false, false]));
    assert_eq!(picked, [Some(2), Some(1)], "through its clear half, the one behind");
    // A material may ask for sharp pixels of one texture: no mix where the two
    // halves meet, and still one in its other texture.
    let row = |image: &Image| -> Vec<[u8; 3]> { (75..125).map(|x| pixel(image, Vec2::new(x as f32, HEIGHT as f32 / 2.0))).collect() };
    let mixed = |row: &[[u8; 3]]| row.iter().filter(|p| !is(**p, [false, true, false]) && !is(**p, [true, false, false])).count();
    for (look, sharp) in [
        ("material = \"sharp.material.toml\"", true),
        ("material = \"smooth.material.toml\"", false),
        ("material = \"sharp_inside.material.toml\"", true),
        ("material = \"smooth_inside.material.toml\"", false),
        ("texture = \"textures/half.png\"", false),
    ] {
        shows(look, |l, r| is(l, [false, true, false]) && is(r, [true, false, false]));
        let mixed = mixed(&row(&last_image.borrow()));
        assert_eq!(mixed == 0, sharp, "{look}: {mixed} mixed pixels");
    }
    let picked = shows("color = [0, 0, 1, 1]", |l, r| is(l, [false, false, true]) && is(r, [false, false, true]));
    assert_eq!(picked, [Some(2), Some(2)]);
}

/// An entity with an `EditorIcon` (here behind the cube) is drawn as it, in
/// front of everything but nearer icons, by the sprite renderer, and picked
/// by a click; not while the scene plays.
fn icons_show(session: &mut Session) {
    use okami_visual::sprite::SpriteDraw;
    let scene = format!(
        "{SCENE}\n[[entity]]\nname = \"controller\"\n[entity.Transform]\ntranslation = [0, -0.5625, -1.5]\n[entity.EditorIcon]\nicon = \"circle-filled\"\ncolor = [0, 1, 0, 1]\n"
    );
    assert!(!okami_editor::choices(&Default::default(), &Default::default())["EditorIcon"]["icon"].is_empty(), "a drop-down in Properties");
    assert_eq!(session.scene(&scene), Ok(3));
    session.select(None);
    session.home();
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    let green = |image: &Image| matches!(pixel(image, centre), [r, g, b] if g > 200 && r < 60 && b < 60);
    let drawn = (0..500).any(|_| {
        thread::sleep(Duration::from_millis(10));
        let image = session.render().expect("a frame");
        if let (true, Ok(path)) = (green(&image), std::env::var("OKAMI_SAVE_ICON")) {
            image::save_buffer(path, &image.pixels, image.width, image.height, image::ColorType::Rgba8).unwrap();
        }
        green(&image)
    });
    assert!(drawn, "the icon, in front of the cube before it");
    session.pointer(pointer(PointerKind::Down, centre));
    session.pointer(pointer(PointerKind::Up, centre));
    session.render().unwrap();
    assert_eq!(std::mem::take(&mut session.picks), [Some(2)], "the icon picked, not the cube");
    // Icons among themselves, back to front: a nearer red one covers it,
    // whichever is first in the file.
    session.select(None);
    let nearer = "\n[[entity]]\nname = \"nearer\"\n[entity.Transform]\ntranslation = [0, 0.5625, 1.5]\n\
                  [entity.EditorIcon]\nicon = \"circle-filled\"\ncolor = [1, 0, 0, 1]\n";
    for text in [format!("{scene}{nearer}"), format!("{nearer}{scene}")] {
        assert_eq!(session.scene(&text), Ok(4));
        let image = render_until_drawn(session);
        assert!(matches!(pixel(&image, centre), [r, g, b] if r > 200 && g < 60 && b < 60), "{:?}", pixel(&image, centre));
    }

    // Lights have one without the component: a sun (its disc here) and a
    // bulb, in their colour; one's own `EditorIcon` comes first.
    let light = |name: &str, x: i32, more: &str| {
        format!("\n[[entity]]\nname = \"{name}\"\n[entity.Transform]\ntranslation = [{x}, 0, 0]\n{more}")
    };
    let lit = "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 0, 4]\n[entity.Camera]\n".to_owned()
        + &light("sun", 0, "[entity.Light]\ncolor = [0, 2, 0]\n")
        + &light("bulb", 1, "[entity.Light]\nkind = \"point\"\n")
        + &light("own", -1, "[entity.Light]\n[entity.EditorIcon]\ncolor = [1, 0, 0, 1]\n");
    assert_eq!(session.scene(&lit), Ok(4));
    session.home();
    let drawn = (0..500).any(|_| {
        thread::sleep(Duration::from_millis(10));
        green(&session.render().expect("a frame"))
    });
    assert!(drawn, "the sun, in its light's colour");
    let sprite = |i: usize| session.world().get::<SpriteDraw>(session.entity(i).unwrap()).unwrap().clone();
    assert_ne!(sprite(1).material, sprite(2).material, "a directional light's isn't a point's");
    assert_eq!(sprite(3).color.to_array(), [1.0, 0.0, 0.0, 1.0], "its own icon");

    // A camera's: not from Home (it's where the view is), but once the view
    // is elsewhere. The gizmo moves it, but isn't there from inside it.
    let second = "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 0, 4]\n[entity.Camera]\n\n\
                  [[entity]]\nname = \"second\"\n[entity.Camera]\n\
                  [entity.EditorIcon]\nicon = \"circle-filled\"\ncolor = [0, 1, 0, 1]\n";
    assert_eq!(session.scene(second), Ok(2));
    session.home();
    let drawn = (0..500).any(|_| {
        thread::sleep(Duration::from_millis(10));
        green(&session.render().expect("a frame"))
    });
    assert!(drawn, "the second camera, its own icon");
    let sprites = |s: &Session| s.world().storage::<SpriteDraw>().map_or(0, |s| s.len());
    assert_eq!(sprites(session), 1, "not the one looked through");
    session.pointer(pointer(PointerKind::Down, centre));
    session.pointer(pointer(PointerKind::Up, centre));
    session.render().unwrap();
    assert_eq!(std::mem::take(&mut session.picks), [Some(1)], "the camera picked by its icon");
    assert!(session.gizmo().is_some(), "moving it gives it a `Transform`");
    session.select(Some(0));
    assert!(session.gizmo().is_none(), "the view is there");
    session.pointer(Pointer { delta: 2000.0, ..pointer(PointerKind::Wheel, centre) });
    session.render().unwrap();
    assert_eq!(sprites(session), 2, "from further off, the first one's too");
    assert!(session.gizmo().is_some(), "and it can be moved");
    session.select(None);

    // Nothing at its sprite's sides: a line there was the texture's other
    // side, as sampling wraps round. (189.1 pixels across: the middles of
    // pixels 5 and 194 are just inside its edges.)
    let alone = "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 0, 4]\n[entity.Camera]\n\n[[entity]]\nname = \"controller\"\n\
                 [entity.Transform]\n[entity.EditorIcon]\nicon = \"game\"\nsize = 5.823\n";
    assert_eq!(session.scene(alone), Ok(2));
    session.home();
    let white = |image: &Image| (0..WIDTH).any(|x| pixel(image, Vec2::new(x as f32, centre.y)).iter().all(|&c| c > 180));
    let image = (0..500).find_map(|_| {
        thread::sleep(Duration::from_millis(10));
        session.render().ok().filter(white)
    });
    let image = image.expect("the icon alone");
    let background = pixel(&image, Vec2::new(2.0, 2.0));
    for x in [4, 5, 6, 7, 8, 191, 192, 193, 194, 195] {
        for y in 0..HEIGHT {
            assert_eq!(pixel(&image, Vec2::new(x as f32, y as f32)), background, "a line by the icon at {x}, {y}");
        }
    }
    assert_eq!(session.scene(&scene), Ok(3));

    // (Of the play's scene while it plays: the edited one stands aside.)
    fn count<T: okami_ecs::Component>(s: &Session) -> usize {
        let world = s.world();
        world.storage::<T>().map_or(0, |all| all.iter().filter(|(e, _)| !world.is_excluded(*e)).count())
    }
    let sprites = count::<SpriteDraw>;
    // Home: the view is the scene camera's (no icon for it), not 1.5 off,
    // right at the edge of "near".
    session.home();
    session.render().unwrap();
    assert_eq!(sprites(session), 1);
    assert!(session.play(), "it plays");
    session.render().unwrap();
    let names = count::<okami_ecs::Name>;
    assert_eq!(names(session), 3, "a copy of the scene is the play's");
    assert_eq!(sprites(session), 0, "the game gets no sprite for its icon");
    session.stop_play();
    session.render().unwrap();
    assert_eq!(names(session), 3, "the edited one again");
    assert_eq!(sprites(session), 1, "back");
}

/// A click picks what's drawn there (render-passes.md §4): the cube, then
/// nothing (deselected); a press that barely moves is still a click (the
/// view holds), one that moves further turns the view and picks nothing.
/// (Part of the test above: one session per process, its registries are
/// global.)
fn clicks_pick(session: &mut Session) {
    assert_eq!(session.scene(SCENE), Ok(2));
    session.select(None);
    session.home();
    render_until_drawn(session);
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    let corner = Vec2::new(4.0, 4.0);
    let click = |session: &mut Session, from: Vec2, to: Vec2| {
        assert!(session.pointer(pointer(PointerKind::Down, from)).is_empty());
        assert!(session.pointer(pointer(PointerKind::Move, to)).is_empty());
        assert!(session.pointer(pointer(PointerKind::Up, to)).is_empty());
        session.render().unwrap();
        std::mem::take(&mut session.picks)
    };

    // The cube: picked and selected (the gizmo on it).
    assert_eq!(click(session, centre, centre), [Some(1)]);
    assert_eq!(session.selected(), Some(1));
    assert!(session.gizmo().is_some());

    // Nothing there: deselected.
    assert_eq!(click(session, corner, corner), [None]);
    assert_eq!(session.selected(), None);

    // A nudge under the slop is a click; the view doesn't turn.
    let view = session.orbit().camera();
    assert_eq!(click(session, centre, centre + Vec2::new(2.0, 1.0)), [Some(1)]);
    assert_eq!(session.orbit().camera().eye, view.eye, "the view held");

    // A drag turns the view and picks nothing.
    session.select(None);
    assert!(click(session, centre, centre + Vec2::new(30.0, 0.0)).is_empty());
    assert_ne!(session.orbit().camera().eye, view.eye, "the view turned");
    assert_eq!(session.selected(), None);
}

/// Ground is selected by a click, a box round all of it.
fn terrain_is_picked_and_outlined(session: &mut Session) {
    let scene = "[[entity]]\nname = \"land\"\n[entity.Transform]\n[entity.TextureCollection]\ntextures.height = { file = \"terrain/hills.heightmap.png\", use = \"height\" }\n[entity.Terrain]\nmaterial = \"terrain/ground.material.toml#ground.material\"\nsize = [4.0, 4.0]\nheight = 1.0\n[entity.Ambient]\nintensity = 1.0\n";
    assert_eq!(session.scene(scene), Ok(1));
    session.select(None);
    session.home();
    let plain = render_until_drawn(session);
    session.picks.clear();
    // Beside the middle, where the gizmo comes.
    let at = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0 + 6.0);
    session.pointer(pointer(PointerKind::Down, at));
    session.pointer(pointer(PointerKind::Up, at));
    let outlined = session.render().unwrap();
    assert_eq!(std::mem::take(&mut session.picks), [Some(0)]);
    let boxed = |image: &Image| {
        let pixels = image.pixels.as_chunks::<4>().0.iter();
        pixels.filter(|p| p[0] > 220 && (200..245).contains(&p[1]) && (100..190).contains(&p[2])).count()
    };
    assert_eq!(boxed(&plain), 0);
    // (Drawn a step behind.)
    let boxed = boxed(&outlined).max(boxed(&session.render().unwrap()));
    assert!(boxed > 60, "a box round the land: {boxed} pixels");
    session.select(None);
}

/// The orbit camera isn't the scene's, but its picture is drawn through the
/// scene camera's effects: the red cube comes out green.
fn the_orbit_view_has_the_scene_cameras_effects(session: &mut Session) {
    let post = "\n[[entity]]\nname = \"post\"\nparent = \"camera\"\n[entity.PostProcess]\neffects = [{ material = \"green.material.toml#green.material\" }]\n";
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    assert_eq!(session.scene(SCENE), Ok(2));
    session.select(None);
    session.home();
    render_until_drawn(session);
    let [r, g, _] = pixel(&session.render().unwrap(), centre);
    assert!(r > 100 && g < 60, "red: {r} {g}");
    assert_eq!(session.scene(&format!("{SCENE}{post}")), Ok(3));
    render_until_drawn(session);
    // (Its material may still be loading.)
    for _ in 0..200 {
        let [r, g, _] = pixel(&session.render().unwrap(), centre);
        if g > 100 && r < 10 {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("the effect isn't drawn: {:?}", pixel(&session.render().unwrap(), centre));
}

/// An entity in a layer over the scene, behind a wall and through a lens of
/// its own: seen, picked, outlined and moved by the gizmo where it's seen.
/// The scene's camera is still the scene's, though the lens is first in the file.
fn layers_are_edited_where_they_are_seen(session: &mut Session) {
    let lens = "[[entity]]\nname = \"lens\"\n[entity.Transform]\ntranslation = [0, 40, 0]\n[entity.Camera]\nfov_y = 0.4\n[entity.LayerCamera]\nlayer = \"weapon\"\n\n";
    let wall = "\n[[entity]]\nname = \"wall\"\n[entity.Transform]\ntranslation = [0, 0, 1.5]\nscale = [9, 9, 0.1]\n[entity.MeshDraw]\nmesh = \"#cube.mesh\"\nmaterial = \"#cube.material\"\ncolor = [0, 0, 1, 1]\n";
    let hidden = format!("{lens}{SCENE}{wall}").replace("translation = [0, 0, 0]", "translation = [0.6, 0, 0]");
    let scene = hidden.replace("[entity.Orbit]\n", "[entity.Layer]\nname = \"weapon\"\n[entity.Orbit]\n");
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    let click = |session: &mut Session, at: Vec2| {
        session.pointer(pointer(PointerKind::Down, at));
        session.pointer(pointer(PointerKind::Up, at));
        session.render().unwrap();
        std::mem::take(&mut session.picks)
    };
    // In the scene's own layer: behind the wall.
    assert_eq!(session.scene(&hidden), Ok(4));
    session.select(None);
    session.home();
    render_until_drawn(session);
    let eye = session.orbit().camera().eye;
    assert!(eye.distance(okami_visual::glam::Vec3::new(0.0, 1.5, 4.0)) < 1e-3, "home: the scene's camera, not the layer's: {eye}");
    assert_eq!(click(session, centre), [Some(3)], "the wall");

    // In the layer `weapon`: over it, further out than the scene's lens has it.
    assert_eq!(session.scene(&scene), Ok(4));
    session.select(Some(2));
    for _ in 0..3 {
        session.render().unwrap();
    }
    let gizmo = session.gizmo().expect("a gizmo on it");
    let there = gizmo.screen(gizmo.origin).unwrap();
    assert!(there.x > centre.x + 40.0, "through its layer's lens: {there}");
    let (from, tip) = gizmo.line(1).expect("the Y arrow is seen");
    let image = session.render().unwrap();
    let [r, g, b] = pixel(&image, tip);
    assert!(g > 150 && r < 150 && b < 150, "the Y arrow drawn there: {:?}", [r, g, b]);
    // Moved as far as the pointer goes there (not snapping, to measure it).
    let snap = session.snap();
    session.set_snap(Snap { on: false, ..snap });
    assert!(session.pointer(pointer(PointerKind::Down, tip)).is_empty());
    let up = (tip - from).normalize();
    assert_eq!(session.pointer(pointer(PointerKind::Move, tip + up * 15.0)), [SceneEvent::Moving { entity: 2 }]);
    let events = session.pointer(pointer(PointerKind::Up, tip + up * 15.0));
    let [SceneEvent::Moved { entity: 2, translation: Some([x, y, z]), .. }] = events[..] else { panic!("{events:?}") };
    let moved = gizmo.screen(okami_visual::glam::Vec3::new(x, y, z)).unwrap() - there;
    // (The tip is nearer the camera, so its 15 are a few less here; through the
    // scene's lens they'd be half as many.)
    assert!(moved.distance(up * 15.0) < 4.0, "with the pointer: {moved}, snapping before: {snap:?}");
    session.set_snap(snap);

    // Picked where it's seen, the wall beside it.
    assert_eq!(session.scene(&scene), Ok(4));
    session.select(None);
    for _ in 0..3 {
        session.render().unwrap();
    }
    assert_eq!(click(session, there), [Some(2)]);
    session.select(None);
    assert_eq!(click(session, Vec2::new(20.0, centre.y)), [Some(3)]);
}

/// VS Code's visualizers reach the play while it plays (the command isn't
/// held until ■): its colliders drawn, then not.
fn visualizers_in_play(session: &mut Session) {
    let scene = "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 1.5, 4]\nrotation_degrees = [-20.556, 0, 0]\n[entity.Camera]\n\n\
                 [[entity]]\nname = \"box\"\n[entity.Transform]\n[entity.Collider]\n";
    assert_eq!(session.scene(scene), Ok(2));
    assert!(session.play(), "it plays");
    let frame = |session: &mut Session| {
        // A few frames: the play's drawing comes with its steps.
        let mut image = session.render().unwrap();
        for _ in 0..5 {
            thread::sleep(Duration::from_millis(10));
            image = session.render().unwrap();
        }
        image
    };
    let off = frame(session);
    session.command(okami_protocol::scene::SceneCommand::Visualizers { shown: vec!["colliders".into()] });
    let on = frame(session);
    let differ = |a: &Image, b: &Image| a.pixels.chunks(4).zip(b.pixels.chunks(4)).filter(|(p, q)| p != q).count();
    assert!(differ(&off, &on) > 50, "the box's collider drawn while playing: {} pixels changed", differ(&off, &on));
    session.command(okami_protocol::scene::SceneCommand::Visualizers { shown: vec![] });
    let off_again = frame(session);
    assert_eq!(differ(&off, &off_again), 0, "and gone again");
    session.stop_play();
}

/// `dump`: the world as a scene file, flat; during Play the played world,
/// as the game left it; and the dump loads again.
/// A scene's voxel grid makes its brushes in the editor (the game's brush
/// types run there too); ▶ plays a copy (each made once), ■ shows the
/// edited ones again.
fn voxels_in_the_editor_and_play(session: &mut Session) {
    use okami_sim::brush::{BrushMade, VoxelGrid};
    use okami_visual::glam::{IVec3, UVec3, Vec3};
    let mut grid = VoxelGrid::new(Vec3::ONE, UVec3::splat(8)).with_kind(1, "crate");
    grid.paint(IVec3::new(0, 0, 0), 1).paint(IVec3::new(2, 0, 0), 1).paint(IVec3::new(-9, 0, 4), 1);
    let cells = toml::Value::try_from(&grid.grid).unwrap()["cells"].as_str().unwrap().to_owned();
    let scene = format!(
        "[[entity]]\nname = \"grid\"\n[entity.Transform]\n[entity.VoxelGrid]\nchunk = [8, 8, 8]\n\
         cells = \"{cells}\"\n[entity.BrushSets]\npalette = {{ 1 = \"crate\" }}\n\n\
         [[entity]]\nname = \"raised\"\nparent = \"grid\"\n[entity.BrushOverride]\ncell = [2, 0, 0]\nname = \"box\"\n\
         [entity.Transform]\ntranslation = [2.5, 3, 0.5]\n"
    );
    assert_eq!(session.scene(&scene), Ok(2), "{scene}");
    // The override is the crate's box, raised: its own Transform wins.
    let raised = |session: &mut Session| {
        session.render().unwrap();
        let world = session.world();
        let found = world.entities().find(|&e| world.get::<okami_sim::brush::BrushOverride>(e).is_some());
        let o = found.expect("the override entity");
        assert!(world.get::<BrushMade>(o).is_some(), "it is the made box");
        world.get::<okami_visual::Transform>(o).unwrap().translation.y
    };
    let boxes = |session: &mut Session| {
        session.render().unwrap();
        let world = session.world();
        // (While playing, the play's: the edited scene stands aside.)
        world.entities().filter(|&e| world.get::<BrushMade>(e).is_some() && !world.is_excluded(e)).count()
    };
    assert_eq!(boxes(session), 3, "made in the editor");
    assert_eq!(boxes(session), 3);
    assert_eq!(raised(session), 3.0);
    // The override selected: its components as the world has them, its
    // own Transform and the brush's MeshDraw, said once.
    let said = session.command(okami_protocol::scene::SceneCommand::Select { entity: Some(1), entities: vec![1], made: None, face: None, elements: vec![] });
    let found: Vec<_> = said.iter().filter(|e| matches!(e, SceneEvent::MadeComponents { .. })).collect();
    let [SceneEvent::MadeComponents { entity: 1, components }] = &found[..] else { panic!("{said:?}") };
    let names: Vec<&str> = components.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"MeshDraw") && names.contains(&"Transform"), "{names:?}");
    let transform = components.iter().find(|c| c.name == "Transform").unwrap();
    assert!(transform.text.contains("translation = [2.5, 3.0, 0.5]"), "the file's own: {}", transform.text);
    let again = session.step(true);
    assert!(!again.iter().any(|e| matches!(e, SceneEvent::MadeComponents { .. })), "not again unchanged: {again:?}");
    session.select(None);
    assert!(session.play(), "it plays");
    for _ in 0..10 {
        thread::sleep(Duration::from_millis(10));
        assert_eq!(boxes(session), 3, "each made once");
    }
    session.stop_play();
    for _ in 0..3 {
        assert_eq!(boxes(session), 3, "the edited ones");
    }
    assert_eq!(raised(session), 3.0);
}

/// An entity a brush made (not in the file) is picked by a click, said
/// with its components, and moved by the gizmo: `moved` names it (its
/// grid's place and which), for the editor to write an override.
fn made_entities_are_picked_and_moved(session: &mut Session) {
    use okami_protocol::scene::MadeRef;
    use okami_sim::brush::VoxelGrid;
    use okami_visual::glam::{IVec3, UVec3, Vec3};
    let mut grid = VoxelGrid::new(Vec3::ONE, UVec3::splat(8)).with_kind(1, "crate");
    grid.paint(IVec3::ZERO, 1);
    let cells = toml::Value::try_from(&grid.grid).unwrap()["cells"].as_str().unwrap().to_owned();
    // The crate's box at the origin, where the view looks.
    let scene = format!(
        "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 1.5, 4]\nrotation_degrees = [-20.556, 0, 0]\n[entity.Camera]\n\n\
         [[entity]]\nname = \"grid\"\n[entity.Transform]\ntranslation = [-0.5, -0.5, -0.5]\n[entity.VoxelGrid]\nchunk = [8, 8, 8]\n\
         cells = \"{cells}\"\n[entity.BrushSets]\npalette = {{ 1 = \"crate\" }}\n"
    );
    assert_eq!(session.scene(&scene), Ok(2), "{scene}");
    session.select(None);
    session.home();
    session.set_mode(GizmoMode::Translate);
    render_until_drawn(session);
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    assert!(session.pointer(pointer(PointerKind::Down, centre)).is_empty());
    assert!(session.pointer(pointer(PointerKind::Up, centre)).is_empty());
    session.render().unwrap();
    assert!(session.picks.is_empty(), "not the file's grid: {:?}", session.picks);
    let made = MadeRef { grid: 1, cell: Some(vec![0, 0, 0]), chunk: None, generator: None, point: None, name: "box".into() };
    let [(picked, components)] = &std::mem::take(&mut session.made_picks)[..] else { panic!("the box picked once") };
    assert_eq!(*picked, made);
    {
        // The grid has an icon of its own (a grid), drawn as a sprite.
        let world = session.world();
        let grid = world.entities().find(|&e| world.get::<VoxelGrid>(e).is_some()).expect("the grid");
        assert!(world.get::<okami_visual::sprite::SpriteDraw>(grid).is_some(), "the grid's icon");
    }
    let names: Vec<&str> = components.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"Transform") && names.contains(&"MeshDraw"), "{components:?}");
    let transform = components.iter().find(|c| c.name == "Transform").unwrap();
    assert!(transform.text.contains("translation = [0.5, 0.5, 0.5]"), "{}", transform.text);

    // The gizmo's on it; a drag along X says `moved` of the made box.
    session.set_snap(Snap { on: false, ..Snap::default() });
    session.render().unwrap();
    let gizmo = session.gizmo().expect("a gizmo on the made box");
    let (from, tip) = gizmo.line(0).expect("the X arrow is seen");
    let further = tip + (tip - from).normalize() * 30.0;
    assert!(session.pointer(pointer(PointerKind::Down, tip)).is_empty());
    let moving = session.pointer(pointer(PointerKind::Move, tip.lerp(further, 0.5)));
    assert_eq!(moving, [SceneEvent::Moving { entity: 1 }], "named by its grid");
    session.pointer(pointer(PointerKind::Move, further));
    let events = session.pointer(pointer(PointerKind::Up, further));
    let [SceneEvent::Moved { entity: 1, translation: Some([x, _, _]), made: Some(ref moved), .. }] = events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(*moved, made);
    assert!(x > 0.6, "moved along X, in the grid's space: {x}");

    // The Scene panel's list: the box, under the grid; selected by name
    // (`select { made }`), said back with its components as a pick is.
    let listed = session.made.clone().expect("made said");
    assert_eq!(listed, [okami_protocol::scene::MadeItem { made: made.clone(), parent: None }]);
    session.command(SceneCommand::Select { entity: None, entities: vec![], made: Some(made.clone()), face: None, elements: vec![] });
    let [(selected, components)] = &std::mem::take(&mut session.made_picks)[..] else { panic!("said back once") };
    assert_eq!(*selected, made);
    assert!(components.iter().any(|c| c.name == "MeshDraw"), "{components:?}");

    // Hovered there, by name or by its cell's row: marked. Another cell's isn't.
    let hovered = |session: &mut Session, made: MadeRef, group| {
        session.command(SceneCommand::Hover { entity: None, made: Some(made), group });
        session.step(false);
        let world = session.world();
        let marked = world.entities().filter(|&e| world.get::<okami_editor::blocks::Hovered>(e).is_some());
        marked.filter_map(|e| Some(world.get::<okami_sim::brush::BrushMade>(e)?.name.clone())).collect::<Vec<_>>()
    };
    assert_eq!(hovered(session, made.clone(), false), ["box"]);
    assert_eq!(hovered(session, MadeRef { name: String::new(), ..made.clone() }, false), [""; 0]);
    assert_eq!(hovered(session, MadeRef { name: String::new(), ..made.clone() }, true), ["box"]);
    assert_eq!(hovered(session, MadeRef { cell: Some(vec![5, 0, 0]), ..made.clone() }, true), [""; 0]);
    session.hover(None);

    // Selecting the file's entity: the made one isn't any more.
    session.select(Some(0));
    session.render().unwrap();
    let world = session.world();
    let marked = world.entities().filter(|&e| world.get::<okami_sim::brush::BrushMade>(e).is_some()).filter(|&e| {
        world.get::<okami_editor::blocks::Selected>(e).is_some()
    });
    assert_eq!(marked.count(), 0);
}

/// The free view moved by another controller: the same picture when it's
/// switched, then it looks around from where it is and flies, until told to
/// stop (or it can't: playing, hidden, from a side).
fn the_view_flies(session: &mut Session) {
    use okami_protocol::scene::{CameraController, Flight, ViewSide};
    use okami_visual::glam::Vec3;
    let controller = |session: &mut Session, controller| session.command(SceneCommand::Controller { controller });
    let fly = |session: &mut Session, flight: Flight| session.command(SceneCommand::Fly(flight));
    let on = Flight { on: true, speed: 5.0, ..Flight::default() };
    let wait = || thread::sleep(Duration::from_millis(30));
    assert_eq!(session.scene(SCENE), Ok(2));
    session.home();
    session.select(None);
    render_until_drawn(session);
    let start = session.view();
    assert_eq!(session.controller(), CameraController::Orbit);
    // Orbiting, it doesn't fly.
    fly(session, Flight { forward: 1.0, ..on });
    wait();
    session.step(false);
    assert_eq!(session.view(), start);
    controller(session, CameraController::Fly);
    assert_eq!((session.controller(), session.view()), (CameraController::Fly, start), "switching moves nothing");

    // Looking around: the eye stays.
    fly(session, on);
    session.command(SceneCommand::Motion { dx: 60.0, dy: 0.0 });
    let looked = session.view();
    assert!(looked.eye.distance(start.eye) < 1e-4);
    assert!(looked.forward().dot(start.rotation * Vec3::X) > 0.1, "to the right: {}", looked.forward());

    // Forward, step after step with nothing more said; by the time, not the steps.
    let (from, began) = (session.view().eye, std::time::Instant::now());
    fly(session, Flight { forward: 1.0, ..on });
    for _ in 0..4 {
        wait();
        session.step(false);
    }
    let (gone, most) = (session.view().eye - from, 5.0 * began.elapsed().as_secs_f32() + 1e-3);
    assert!(gone.length() > 0.5 && gone.length() <= most, "{} of at most {most}", gone.length());
    assert!(gone.normalize().abs_diff_eq(looked.forward(), 1e-3));

    // Let go: it stays, and the mouse no longer turns it.
    fly(session, Flight::default());
    let stopped = session.view();
    wait();
    session.command(SceneCommand::Motion { dx: 60.0, dy: 0.0 });
    assert_eq!(session.view(), stopped);

    // Hidden, or seen from a side: it stops, and doesn't go on after.
    for (away, back) in [
        (SceneCommand::Visible { on: false }, SceneCommand::Visible { on: true }),
        (
            SceneCommand::View { side: ViewSide::Top, split: false, wireframe: false },
            SceneCommand::View { side: ViewSide::Free, split: false, wireframe: false },
        ),
    ] {
        fly(session, Flight { up: 1.0, ..on });
        session.command(away.clone());
        session.command(back);
        let there = session.view_from(ViewSide::Free);
        wait();
        session.step(false);
        assert_eq!(session.view_from(ViewSide::Free), there, "{away:?}");
    }
    // Playing too; the controller is the one it was.
    fly(session, Flight { up: 1.0, ..on });
    assert!(session.play());
    session.stop_play();
    session.step(false);
    let there = session.view();
    wait();
    session.step(false);
    assert_eq!((session.view(), session.controller()), (there, CameraController::Fly));

    // Orbiting again: the same view, around what's ahead of it.
    session.command(SceneCommand::Through { on: false, entity: None });
    let flown = session.view();
    controller(session, CameraController::Orbit);
    let (now, orbit) = (session.view(), session.orbit());
    assert!(now.eye.distance(flown.eye) < 1e-3 && now.forward().abs_diff_eq(flown.forward(), 1e-3));
    assert!(orbit.target.distance(orbit.eye()) > 0.05);

    // Looking at the cube from wherever, its near side is the pivot, and about
    // a second away: where it's drawn, known a frame after it's asked.
    session.home();
    session.step(false);
    let speed = |said: &[SceneEvent]| said.iter().find_map(|e| if let SceneEvent::FlySpeed { speed } = e { Some(*speed) } else { None });
    // Flying from now on, or orbiting, and what it said once it was drawn.
    let switch = |session: &mut Session, to| {
        let mut said = controller(session, to);
        said.extend(session.step(true));
        session.render_step();
        said.extend(session.step(false));
        said
    };
    // From the cube's middle to a side of it or a corner, a little more or less.
    let near = |on: f32, middle: f32| (0.3..=0.9).contains(&(middle - on));
    let said = switch(session, CameraController::Fly);
    let first = speed(&said).unwrap_or_else(|| panic!("how fast: {said:?}"));
    assert!(near(first, session.view().eye.length()), "{first}: the cube is {} away", session.view().eye.length());
    // Behind the scene's camera: its icon is the editor's own, not what's
    // looked at.
    fly(session, Flight { forward: -1.0, speed: 50.0, ..on });
    wait();
    fly(session, Flight::default());
    switch(session, CameraController::Orbit);
    assert!(session.orbit().target.length() < 0.1, "not the icon: {}", session.orbit().target);
    session.home();
    session.step(false);
    let home = session.view().eye.length();
    controller(session, CameraController::Fly);
    fly(session, Flight { forward: 1.0, speed: 10.0, ..on });
    wait();
    fly(session, Flight::default());
    let away = session.view().eye.length();
    assert!(away < home - 0.2, "nearer: {away}, not {home}");
    let before = session.view();
    controller(session, CameraController::Orbit);
    assert!(session.orbit().target.length() < 0.1, "at once, the middle of its box: {}", session.orbit().target);
    session.render().unwrap();
    assert!(near(session.orbit().distance, away), "then its near side: {}", session.orbit().target);
    assert!(session.view().eye.distance(before.eye) < 1e-3 && session.view().forward().abs_diff_eq(before.forward(), 1e-3), "the same picture");
    let again = speed(&switch(session, CameraController::Fly)).unwrap();
    assert!(near(again, away), "{again}: {away} away");
    controller(session, CameraController::Orbit);
    // Split: in the free view's pane.
    session.command(SceneCommand::View { side: ViewSide::Free, split: true, wireframe: false });
    let split = speed(&switch(session, CameraController::Fly)).expect("how fast, split");
    assert!(near(split, away), "{split}: {away} away");
    session.command(SceneCommand::View { side: ViewSide::Free, split: false, wireframe: false });
    switch(session, CameraController::Orbit);

    // Over ground: what's in the middle of the picture, on it.
    let land = "[[entity]]\nname = \"land\"\n[entity.Transform]\n[entity.TextureCollection]\ntextures.height = { file = \"terrain/hills.heightmap.png\", use = \"height\" }\n[entity.Terrain]\nmaterial = \"terrain/ground.material.toml#ground.material\"\nsize = [400.0, 400.0]\nheight = 10.0\n\n\
                [[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 60, 0]\nrotation_degrees = [-60, 0, 0]\n[entity.Camera]\n[entity.Ambient]\nintensity = 1.0\n";
    assert_eq!(session.scene(land), Ok(2));
    session.home();
    render_until_drawn(session);
    controller(session, CameraController::Fly);
    switch(session, CameraController::Orbit);
    let target = session.orbit().target;
    assert!((0.0..=10.0).contains(&target.y) && target.z < -20.0, "on the ground: {target}");

    // In a room cut out of a CSG object: its wall, not the box of its mesh.
    let room = "[[entity]]\nname = \"room\"\n[entity.Transform]\n[entity.Csg]\n\n[[entity]]\nname = \"block\"\nparent = \"room\"\n[entity.Transform]\n".to_owned()
        + &piece(slab(12.0, 12.0), CsgOp::Union, 0)
        + "\n[[entity]]\nname = \"inside\"\nparent = \"room\"\n[entity.Transform]\n"
        + &piece(slab(10.0, 10.0), CsgOp::Subtract, 0)
        + "\n[[entity]]\nname = \"camera\"\n[entity.Transform]\n[entity.Camera]\n[entity.Ambient]\nintensity = 1.0\n";
    assert_eq!(session.scene(&room), Ok(4));
    session.home();
    render_until_drawn(session);
    controller(session, CameraController::Fly);
    switch(session, CameraController::Orbit);
    assert!(session.orbit().target.distance(Vec3::NEG_Z * 5.0) < 0.05, "the wall: {}", session.orbit().target);

    assert_eq!(session.scene(SCENE), Ok(2));
    session.home();
    render_until_drawn(session);
}

/// A 2D scene (a `Scene2D` in the file): the view is flat (orthographic,
/// down −Z; Home through the scene's camera's height), pans with the right
/// button or Space and the left, never turns (a plain left drag does
/// nothing), zooms about the pointer; the gizmo changes nothing along Z.
fn two_d_view(session: &mut Session) {
    use okami_visual::glam::Vec3;
    let scene = "[[entity]]\nname = \"level\"\n[entity.Transform]\n[entity.Scene2D]\n\n\
                 [[entity]]\nname = \"box\"\nparent = \"level\"\n[entity.Transform]\ntranslation = [2, 1, 0]\n\n\
                 [[entity]]\nname = \"camera\"\nparent = \"level\"\n[entity.Transform]\ntranslation = [2, 1, 10]\n\
                 [entity.Camera]\nprojection = \"orthographic\"\nheight = 8.0\n";
    assert_eq!(session.scene(scene), Ok(3));
    session.set_snap(Snap { on: false, ..Snap::default() });
    session.select(None);
    session.home();
    session.render().unwrap();
    let orbit = session.orbit();
    assert!(orbit.flat, "a 2D scene's view is flat");
    let view = orbit.camera();
    assert_eq!(view.camera.projection, okami_visual::Projection::Orthographic);
    assert!(view.forward().abs_diff_eq(Vec3::NEG_Z, 1e-5));
    assert!((orbit.half_height() - 4.0).abs() < 1e-3, "Home: as tall as the scene's camera sees: {}", orbit.half_height());
    assert!(orbit.target.truncate().distance(okami_visual::glam::Vec2::new(2.0, 1.0)) < 1e-3, "{}", orbit.target);

    // A plain left drag on nothing: the view holds.
    let size = Vec2::new(WIDTH as f32, HEIGHT as f32);
    let (a, b) = (Vec2::new(20.0, 20.0), Vec2::new(80.0, 60.0));
    let gesture = |session: &mut Session, button: PointerButton, space: bool, from: Vec2, to: Vec2| {
        let at = |kind, p| Pointer { button, space, ..pointer(kind, p) };
        session.pointer(at(PointerKind::Down, from));
        session.pointer(at(PointerKind::Move, from.lerp(to, 0.5)));
        session.pointer(at(PointerKind::Move, to));
        session.pointer(at(PointerKind::Up, to));
        session.render().unwrap();
    };
    gesture(session, PointerButton::Left, false, a, b);
    assert_eq!(session.orbit(), orbit, "never turned");
    // The right button pans: in X and Y, as far as the pointer went.
    gesture(session, PointerButton::Right, false, a, b);
    let panned = session.orbit();
    let per_pixel = 2.0 * orbit.half_height() / size.y;
    let moved = panned.target - orbit.target;
    assert!((moved.x + 60.0 * per_pixel).abs() < 1e-3 && (moved.y - 40.0 * per_pixel).abs() < 1e-3 && moved.z == 0.0, "{moved}");
    // Space and the left button too.
    gesture(session, PointerButton::Left, true, b, a);
    assert!(session.orbit().target.distance(orbit.target) < 1e-3, "panned back: {}", session.orbit().target);
    // The wheel zooms about the pointer.
    let on_plane = |orbit: &okami_editor::OrbitCamera, at: Vec2| {
        let inverse = orbit.view_proj(size).inverse();
        inverse.project_point3(Vec2::new(at.x / size.x * 2.0 - 1.0, 1.0 - at.y / size.y * 2.0).extend(0.5)).truncate()
    };
    let corner = Vec2::new(30.0, 25.0);
    let under = on_plane(&session.orbit(), corner);
    session.pointer(Pointer { delta: -2.0, ..pointer(PointerKind::Wheel, corner) });
    session.render().unwrap();
    assert!(session.orbit().half_height() < orbit.half_height(), "zoomed in");
    assert!(on_plane(&session.orbit(), corner).distance(under) < 1e-3, "what was under the pointer still is");

    // The gizmo: flat; the middle box moves in X and Y only.
    session.select(Some(1));
    session.render().unwrap();
    let gizmo = session.gizmo().expect("a gizmo on the box");
    assert!(gizmo.flat && gizmo.line(2).is_none() && gizmo.plane(2).is_some());
    let centre = gizmo.screen(gizmo.origin).unwrap();
    let events = drag(session, centre, centre + Vec2::new(30.0, -20.0));
    let [SceneEvent::Moved { entity: 1, translation: Some([x, y, z]), .. }] = events[..] else { panic!("{events:?}") };
    assert!(x > 2.05 && y > 1.05 && z == 0.0, "moved in X and Y: {:?}", [x, y, z]);
    // Scaled evenly: X and Y, not Z.
    session.set_mode(GizmoMode::Scale);
    session.render().unwrap();
    let gizmo = session.gizmo().unwrap();
    let centre = gizmo.screen(gizmo.origin).unwrap();
    let events = drag(session, centre, centre + Vec2::new(40.0, 0.0));
    let [SceneEvent::Moved { entity: 1, scale: Some([sx, sy, sz]), .. }] = events[..] else { panic!("{events:?}") };
    assert!(sx > 1.1 && (sx - sy).abs() < 1e-5 && sz == 1.0, "{:?}", [sx, sy, sz]);
    // Rotating: only the ring around Z.
    session.set_mode(GizmoMode::Rotate);
    session.render().unwrap();
    let gizmo = session.gizmo().unwrap();
    assert!(gizmo.ring(0).is_empty() && gizmo.ring(1).is_empty() && !gizmo.ring(2).is_empty());
    session.set_mode(GizmoMode::Translate);
    session.select(None);
    session.render().unwrap();

    // An edit to the text (as a paint stroke writes one): the view stays
    // where it was panned to.
    gesture(session, PointerButton::Right, false, a, b);
    let before = session.orbit();
    assert_eq!(session.scene(&scene.replace("translation = [2, 1, 0]", "translation = [3, 1, 0]")), Ok(3));
    for _ in 0..4 {
        session.render().unwrap();
    }
    assert_eq!(session.orbit(), before, "an edit doesn't move the view");
}

/// The painting tool on a pixel grid: a click paints the cell where the
/// pointer's ray meets the grid's plane, said as `voxels_painted` of its
/// `PixelGrid`; Ctrl erases; a drag paints a row on the plane; replace
/// paints empty cells too; brushes outside the grid's sets are refused.
fn pixel_painting(session: &mut Session) {
    use okami_sim::brush::{BrushMade, PixelGrid};
    use okami_visual::glam::{IVec2, Vec3};
    let scene = "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 0, 10]\n[entity.Camera]\nprojection = \"orthographic\"\n\n\
                 [[entity]]\nname = \"grid\"\n[entity.Transform]\ntranslation = [-0.5, -0.5, 0]\n[entity.PixelGrid]\nchunk = [8, 8]\n[entity.BrushSets]\nsets = [\"tiles\"]\n";
    assert_eq!(session.scene(scene), Ok(2));
    session.select(None);
    session.home();
    session.render().unwrap();
    session.set_brush(true);
    session.select(Some(1));
    session.render().unwrap();
    assert_eq!(session.paint_bases.last(), Some(&Some(BrushBase::Pixels)), "the pixel grid is what brush mode works on");
    assert_eq!(session.paint_sets.last().map(|s| &s[..]), Some(&["tiles".to_owned()][..]), "the pixel grid's sets said");
    session.command(SceneCommand::Paint { kind: "tile".into(), replace: false, shape: PaintShape::Free });
    // Where the view's middle ray meets the plane z = 0, in the grid's cells.
    let orbit = session.orbit();
    let (eye, target) = (orbit.eye(), orbit.target);
    let t = -eye.z / (target - eye).z;
    let hit = eye + (target - eye) * t - Vec3::new(-0.5, -0.5, 0.0);
    let expected = IVec2::new(hit.x.floor() as i32, hit.y.floor() as i32);
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    let click = |session: &mut Session, at: Vec2, ctrl: bool| -> Option<PixelGrid> {
        session.pointer(Pointer { ctrl, ..pointer(PointerKind::Down, at) });
        let events = session.pointer(Pointer { ctrl, ..pointer(PointerKind::Up, at) });
        let painted = events.iter().find_map(|e| match e {
            SceneEvent::VoxelsPainted { grid: 1, component, palette, cells, .. } => {
                assert_eq!(component, "PixelGrid");
                assert_eq!(kinds(palette), ["tile"]);
                Some(toml::from_str(&format!("chunk = [8, 8]\ncells = \"{cells}\"\n")).expect("reads back"))
            }
            _ => None,
        });
        session.render().unwrap();
        painted
    };
    let painted = |grid: &PixelGrid| grid.painted().map(|(cell, _)| cell).collect::<Vec<_>>();
    let grid = click(session, centre, false).expect("painted");
    assert_eq!(painted(&grid), [expected]);
    {
        let world = session.world();
        let held = world.entities().find_map(|e| world.get::<PixelGrid>(e).cloned()).expect("the grid");
        assert_eq!(painted(&held), [expected], "in the world at once");
        let tiles = world.entities().filter(|&e| world.get::<BrushMade>(e).is_some_and(|m| m.name == "tile")).count();
        assert_eq!(tiles, 1, "its brush made its tile");
    }
    // Painting over it again with the same kind: nothing changes (no stacking up).
    assert!(click(session, centre, false).is_none_or(|g| painted(&g) == [expected]));
    // A drag to the right: a row on the plane.
    session.pointer(pointer(PointerKind::Down, centre));
    for k in 1..=8 {
        session.pointer(pointer(PointerKind::Move, centre + Vec2::new(k as f32 * 20.0, 0.0)));
    }
    let events = session.pointer(pointer(PointerKind::Up, centre + Vec2::new(160.0, 0.0)));
    let [SceneEvent::VoxelsPainted { cells, .. }] = &events[..] else { panic!("one edit a stroke: {events:?}") };
    let grid: PixelGrid = toml::from_str(&format!("chunk = [8, 8]\ncells = \"{cells}\"\n")).unwrap();
    let row = painted(&grid);
    assert!(row.len() > 1 && row.contains(&expected), "{row:?}");
    session.render().unwrap();
    // Ctrl: erased.
    let grid = click(session, centre, true).expect("erased");
    assert!(!painted(&grid).contains(&expected));
    // Replace on a pixel grid paints an empty cell too (nothing hides it).
    session.command(SceneCommand::Paint { kind: "tile".into(), replace: true, shape: PaintShape::Free });
    let grid = click(session, centre, false).expect("replace paints the empty cell");
    assert!(painted(&grid).contains(&expected));
    // A brush outside the grid's sets: refused.
    session.command(SceneCommand::Paint { kind: "crate".into(), replace: false, shape: PaintShape::Free });
    assert!(click(session, centre, false).is_none(), "crate isn't in the tiles set");
    session.set_brush(false);
    session.render().unwrap();
}

/// The brush types of a palette, as `voxels_painted` says it.
fn kinds(palette: &str) -> Vec<String> {
    let brushes: okami_sim::brush::BrushSets = toml::from_str(&format!("palette = {palette}")).expect("the palette reads back");
    brushes.palette.iter().map(|(_, kind)| kind.to_string()).collect()
}

/// The painting tool: clicks paint a grid's cells (on its floor, against
/// a face, over a cell), Ctrl-clicks erase, each said as `voxels_painted`
/// and put in the world at once.
fn painting(session: &mut Session) {
    use okami_sim::brush::{BrushMade, VoxelGrid};
    use okami_visual::glam::IVec3;
    // An empty grid, its cell (0, 0, 0) at the origin, where the view looks.
    let scene = "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 1.5, 4]\nrotation_degrees = [-20.556, 0, 0]\n[entity.Camera]\n\n\
                 [[entity]]\nname = \"grid\"\n[entity.Transform]\ntranslation = [-0.5, 0, -0.5]\n[entity.VoxelGrid]\nchunk = [8, 8, 8]\n";
    assert_eq!(session.scene(scene), Ok(2));
    session.select(None);
    session.home();
    session.render().unwrap();
    session.set_brush(true);
    session.command(SceneCommand::Paint { kind: "crate".into(), replace: false, shape: PaintShape::Free });
    let centre = Vec2::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    // Brush mode with nothing selected: nothing to paint, a click selects.
    session.render().unwrap();
    assert_eq!(session.paint_bases.last(), Some(&None), "nothing selected: no brush base");
    session.pointer(pointer(PointerKind::Down, centre));
    let events = session.pointer(pointer(PointerKind::Up, centre));
    assert!(!events.iter().any(|e| matches!(e, SceneEvent::VoxelsPainted { .. })), "nothing painted without a grid selected");
    for _ in 0..2 {
        session.render().unwrap(); // the click's pick answered (nothing there)
    }
    assert!(!session.picks.is_empty(), "the click picked instead");
    session.picks.clear();
    session.made_picks.clear();
    // The grid selected: it's painted, and the gizmo makes way.
    session.select(Some(1));
    session.render().unwrap();
    assert_eq!(session.paint_bases.last(), Some(&Some(BrushBase::Voxels)), "the selected grid is what brush mode works on");
    assert!(session.gizmo().is_none(), "no gizmo while painting");
    let click = |session: &mut Session, ctrl: bool| -> (String, VoxelGrid) {
        session.pointer(Pointer { ctrl, ..pointer(PointerKind::Down, centre) });
        let events = session.pointer(Pointer { ctrl, ..pointer(PointerKind::Up, centre) });
        let painted = events.iter().find_map(|e| match e {
            SceneEvent::VoxelsPainted { grid: 1, palette, cells, .. } => Some((palette.clone(), cells.clone())),
            _ => None,
        });
        let (palette, cells) = painted.unwrap_or_else(|| panic!("painted: {events:?}"));
        let grid = toml::from_str(&format!("chunk = [8, 8, 8]\ncells = \"{cells}\"\n")).expect("the grid reads back");
        assert!(session.picks.is_empty() && session.made_picks.is_empty(), "a paint click picks nothing");
        (palette, grid)
    };
    let painted = |grid: &VoxelGrid| grid.cells.painted().map(|(cell, _)| cell).collect::<Vec<_>>();

    // On the empty grid's floor, under the pointer.
    let (palette, grid) = click(session, false);
    let one_cell = (palette.clone(), grid.cells_text());
    assert_eq!(palette, r#"{ 1 = "crate" }"#);
    assert_eq!(painted(&grid), [IVec3::ZERO]);
    session.render().unwrap();
    {
        let world = session.world();
        let held = world.entities().find_map(|e| world.get::<VoxelGrid>(e).cloned()).expect("the grid");
        assert_eq!(painted(&held), [IVec3::ZERO], "in the world at once");
        let boxes = world.entities().filter(|&e| world.get::<BrushMade>(e).is_some()).count();
        assert_eq!(boxes, 1, "its brush made its box");
    }
    // Where a click would paint is drawn under the pointer, and goes when it leaves.
    if let Ok(path) = std::env::var("OKAMI_SAVE_PAINT") {
        session.resize(800, 600);
        // The cube's front face, then its top (a cell above the floor).
        for (at, suffix) in [(Vec2::new(400.0, 300.0), "front"), (Vec2::new(150.0, 470.0), "floor")] {
            session.pointer(pointer(PointerKind::Move, at));
            for _ in 0..3 {
                session.render().unwrap();
            }
            let image = session.render().unwrap();
            let path = path.replace(".png", &format!("-{suffix}.png"));
            image::save_buffer(path, &image.pixels, image.width, image.height, image::ColorType::Rgba8).unwrap();
        }
        session.resize(WIDTH, HEIGHT);
    }
    session.pointer(pointer(PointerKind::Leave, centre));
    let away = session.render().unwrap();
    session.pointer(pointer(PointerKind::Move, centre));
    let over = session.render().unwrap();
    let changed = away.pixels.chunks(4).zip(over.pixels.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(changed > 200, "the preview drawn: {changed} pixels changed");
    // Ctrl held, the pointer still: the cell under it, to erase (red).
    session.pointer(Pointer { ctrl: true, ..pointer(PointerKind::Move, centre) });
    let erasing = session.render().unwrap();
    if let Ok(path) = std::env::var("OKAMI_SAVE_PAINT") {
        let path = path.replace(".png", "-erase.png");
        image::save_buffer(path, &erasing.pixels, erasing.width, erasing.height, image::ColorType::Rgba8).unwrap();
    }
    let reddish = |image: &Image| image.pixels.chunks(4).filter(|p| p[0] > 150 && p[1] < 120 && p[2] < 120).count();
    assert!(reddish(&erasing) > reddish(&over) + 50, "red to erase: {} vs {}", reddish(&erasing), reddish(&over));
    // Ctrl let go, the pointer still: back to adding (no red).
    session.pointer(pointer(PointerKind::Move, centre));
    let released = session.render().unwrap();
    assert!(reddish(&released) + 50 < reddish(&erasing), "back from red: {} vs {}", reddish(&released), reddish(&erasing));
    // Against the face the pointer is on: a neighbour.
    let (_, grid) = click(session, false);
    let cells = painted(&grid);
    assert_eq!(cells.len(), 2, "{cells:?}");
    let added = *cells.iter().find(|&&c| c != IVec3::ZERO).unwrap();
    assert_eq!((added.abs().element_sum(), added.min_element() >= 0), (1, true), "beside it, towards the view: {added}");
    session.render().unwrap();
    // Ctrl: the cell under the pointer erased (the nearer one).
    let (_, grid) = click(session, true);
    assert_eq!(painted(&grid), [IVec3::ZERO]);
    session.render().unwrap();
    // Replace: painted over with a new kind, the palette's next number; the
    // old kind's last cell gone, it leaves the palette.
    // With what the brush made selected, which goes as its cell is painted
    // over: still its grid's to paint, and nothing else said meanwhile (the
    // palette flickered).
    let made = session.made.as_ref().and_then(|made| made.first()).expect("the crate").made.clone();
    session.command(SceneCommand::Select { entity: None, entities: vec![], made: Some(made), face: None, elements: vec![] });
    session.render().unwrap();
    assert_eq!(session.paint_bases.last(), Some(&Some(BrushBase::Voxels)));
    session.made_picks.clear(); // the selecting's own
    let said = session.paint_bases.len();
    session.command(SceneCommand::Paint { kind: "other".into(), replace: true, shape: PaintShape::Free });
    let (palette, grid) = click(session, false);
    for _ in 0..4 {
        session.render().unwrap();
    }
    assert_eq!(session.paint_bases[said..], [], "the same grid all along");
    session.select(Some(1));
    assert_eq!(palette, r#"{ 2 = "other" }"#);
    assert_eq!(grid.get(IVec3::ZERO), 2);
    session.render().unwrap();

    // A drag paints a stroke: said once, when it's let go; the view holds.
    let drag = |session: &mut Session, from: Vec2, to: Vec2, ctrl: bool| -> VoxelGrid {
        let eye = session.orbit().eye();
        assert!(session.pointer(Pointer { ctrl, ..pointer(PointerKind::Down, from) }).is_empty(), "nothing said on the press");
        for k in 1..=8 {
            let at = from.lerp(to, k as f32 / 8.0);
            assert!(session.pointer(Pointer { ctrl, ..pointer(PointerKind::Move, at) }).is_empty(), "nothing said while dragging");
        }
        let events = session.pointer(Pointer { ctrl, ..pointer(PointerKind::Up, to) });
        let [SceneEvent::VoxelsPainted { grid: 1, cells, .. }] = &events[..] else { panic!("one edit a stroke: {events:?}") };
        assert!(session.orbit().eye().distance(eye) < 1e-5, "the view didn't turn");
        session.render().unwrap();
        toml::from_str(&format!("chunk = [8, 8, 8]\ncells = \"{cells}\"\n")).unwrap()
    };
    session.command(SceneCommand::Paint { kind: "crate".into(), replace: false, shape: PaintShape::Free });
    // Along the floor in front of the cell, left to right: a row on layer 0, no gaps.
    let row_at = Vec2::new(centre.x, centre.y + 45.0);
    let grid = drag(session, row_at - Vec2::X * 60.0, row_at + Vec2::X * 60.0, false);
    let row: Vec<IVec3> = painted(&grid).into_iter().filter(|&c| c != IVec3::ZERO).collect();
    assert!(row.len() >= 3, "a row: {row:?}");
    assert!(row.iter().all(|c| c.y == 0 && c.z == row[0].z && c.z > 0), "on the floor, one row in front: {row:?}");
    let (min, max) = (row.iter().map(|c| c.x).min().unwrap(), row.iter().map(|c| c.x).max().unwrap());
    assert_eq!((max - min + 1) as usize, row.len(), "no gaps: {row:?}");
    // Ctrl: back across it, on its front faces' plane: erased, the first cell left alone.
    let grid = drag(session, row_at + Vec2::X * 60.0, row_at - Vec2::X * 60.0, true);
    assert_eq!(painted(&grid), [IVec3::ZERO], "the row erased");
    // A rectangle: from the cell the drag began on to the one it ends on, every
    // cell between, on the floor; one edit.
    session.command(SceneCommand::Paint { kind: "crate".into(), replace: false, shape: PaintShape::Rect });
    let grid = drag(session, Vec2::new(centre.x - 50.0, centre.y + 35.0), Vec2::new(centre.x + 50.0, centre.y + 60.0), false);
    let cells: Vec<IVec3> = painted(&grid).into_iter().filter(|&c| c != IVec3::ZERO).collect();
    let low = cells.iter().fold(IVec3::MAX, |a, &c| a.min(c));
    let high = cells.iter().fold(IVec3::MIN, |a, &c| a.max(c));
    let (wide, deep) = (high.x - low.x + 1, high.z - low.z + 1);
    assert!(wide >= 3 && deep >= 2, "a rectangle, not a line: {low} to {high}");
    assert_eq!((low.y, high.y), (0, 0), "on the floor");
    assert_eq!(cells.len() as i32, wide * deep, "filled: {cells:?}");
    // Erasing a rectangle may begin on an empty cell (the floor's): all of it goes.
    // Begun off to the right on the bare floor (cell (8, 0, 0): no cube in
    // the way), ended beyond the rectangle's near left corner.
    let grid = drag(session, Vec2::new(centre.x + 250.0, centre.y), Vec2::new(centre.x - 95.0, centre.y + 60.0), true);
    let left: Vec<IVec3> = painted(&grid).into_iter().filter(|&c| c != IVec3::ZERO).collect();
    assert!(left.is_empty(), "the rectangle erased: {left:?} of {cells:?}");
    // Shift while dragging a rectangle raises it into a box: a filled one.
    let (a, b) = (Vec2::new(centre.x - 40.0, centre.y + 40.0), Vec2::new(centre.x + 40.0, centre.y + 55.0));
    session.pointer(pointer(PointerKind::Down, a));
    session.pointer(pointer(PointerKind::Move, b));
    for k in 1..=4 {
        session.pointer(Pointer { shift: true, ..pointer(PointerKind::Move, b - Vec2::Y * (35.0 * k as f32)) });
    }
    let events = session.pointer(Pointer { shift: true, ..pointer(PointerKind::Up, b - Vec2::Y * 140.0) });
    let [SceneEvent::VoxelsPainted { cells, .. }] = &events[..] else { panic!("one edit: {events:?}") };
    let grid: VoxelGrid = toml::from_str(&format!("chunk = [8, 8, 8]\ncells = \"{cells}\"\n")).unwrap();
    let cells: Vec<IVec3> = painted(&grid).into_iter().filter(|&c| c != IVec3::ZERO).collect();
    let low = cells.iter().fold(IVec3::MAX, |a, &c| a.min(c));
    let high = cells.iter().fold(IVec3::MIN, |a, &c| a.max(c));
    let size = high - low + IVec3::ONE;
    assert!(low.y == 0 && size.y >= 2, "raised from the floor: {low} to {high}");
    assert_eq!(cells.len() as i32, size.x * size.y * size.z, "a filled box: {low} to {high}");
    session.render().unwrap();
    if let Ok(path) = std::env::var("OKAMI_SAVE_PAINT") {
        // A rectangle being dragged, larger: its slab.
        session.resize(800, 600);
        session.render().unwrap();
        session.pointer(pointer(PointerKind::Down, Vec2::new(250.0, 520.0)));
        session.pointer(pointer(PointerKind::Move, Vec2::new(500.0, 560.0)));
        for _ in 0..3 {
            session.render().unwrap();
        }
        let image = session.render().unwrap();
        image::save_buffer(path.replace(".png", "-rect.png"), &image.pixels, image.width, image.height, image::ColorType::Rgba8).unwrap();
        session.pointer(pointer(PointerKind::Up, Vec2::new(500.0, 560.0)));
        session.resize(WIDTH, HEIGHT);
    }
    // Erasing a cell takes its overrides with it, and its type, if no other
    // cell is one, leaves the palette: one edit, undone together.
    let (palette, cells) = one_cell;
    let with_override = format!(
        "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 1.5, 4]\nrotation_degrees = [-20.556, 0, 0]\n[entity.Camera]\n\n\
         [[entity]]\nname = \"grid\"\n[entity.Transform]\ntranslation = [-0.5, 0, -0.5]\n[entity.VoxelGrid]\nchunk = [8, 8, 8]\ncells = \"{cells}\"\n[entity.BrushSets]\npalette = {palette}\n\n\
         [[entity]]\nname = \"edited\"\nparent = \"grid\"\n[entity.BrushOverride]\ncell = [0, 0, 0]\nname = \"box\"\n"
    );
    assert_eq!(session.scene(&with_override), Ok(3));
    session.command(SceneCommand::Paint { kind: "crate".into(), replace: false, shape: PaintShape::Free });
    session.render().unwrap();
    session.pointer(Pointer { ctrl: true, ..pointer(PointerKind::Down, centre) });
    let events = session.pointer(Pointer { ctrl: true, ..pointer(PointerKind::Up, centre) });
    let [SceneEvent::VoxelsPainted { grid: 1, palette, gone, .. }] = &events[..] else { panic!("one edit: {events:?}") };
    assert_eq!(gone, &[2], "the erased cell's override goes");
    assert_eq!(palette, "{}", "its type with it");

    // Brush sets: a grid naming sets is painted only with theirs, and
    // they're said for the palette.
    let with_sets = |sets: &str, cells: &str| {
        format!(
            "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 1.5, 4]\nrotation_degrees = [-20.556, 0, 0]\n[entity.Camera]\n\n\
             [[entity]]\nname = \"grid\"\n[entity.Transform]\ntranslation = [-0.5, 0, -0.5]\n[entity.VoxelGrid]\nchunk = [8, 8, 8]\ncells = \"{cells}\"\n[entity.BrushSets]\nsets = {sets}\n"
        )
    };
    assert_eq!(session.scene(&with_sets(r#"["walls"]"#, "")), Ok(2));
    session.render().unwrap();
    assert_eq!(session.paint_sets.last().map(Vec::as_slice), Some(&["walls".to_string()][..]), "the painted grid's sets said");
    session.pointer(pointer(PointerKind::Down, centre));
    let events = session.pointer(pointer(PointerKind::Up, centre));
    assert!(!events.iter().any(|e| matches!(e, SceneEvent::VoxelsPainted { .. })), "crate isn't a wall: {events:?}");
    assert_eq!(session.scene(&with_sets(r#"["walls", "crates"]"#, "")), Ok(2));
    session.render().unwrap();
    assert_eq!(session.paint_sets.last().map(Vec::len), Some(2));
    let (palette, grid) = click(session, false);
    assert_eq!(palette, r#"{ 1 = "crate" }"#, "crate is in crates");
    // The text written back (as the extension does after a stroke): placed
    // again, the grid's sets aren't said to be none on the way.
    let said = session.paint_sets.len();
    let painted = format!("{}palette = {palette}\n", with_sets(r#"["walls", "crates"]"#, &grid.cells_text()));
    assert_eq!(session.scene(&painted), Ok(2));
    for _ in 0..3 {
        session.render().unwrap();
    }
    assert!(session.paint_sets[said..].iter().all(|s| s.len() == 2), "never none while reloading: {:?}", &session.paint_sets[said..]);
    session.set_brush(false);
}

fn dumps(session: &mut Session) {
    let scene = "[[entity]]\nname = \"camera\"\n[entity.Transform]\ntranslation = [0, 1.5, 4]\n[entity.Camera]\n\n\
                 [[entity]]\nname = \"box\"\n[entity.Transform]\ntranslation = [0, 0, 0]\n[entity.Collider]\n\n\
                 [[animation]]\nname = \"slide\"\nlength = 100\nautoplay = true\n\n\
                 [[track]]\nanimation = \"slide\"\nentity = \"box\"\nfield = \"Transform\"\n\
                 keys = [{ time = 0, translation = [0, 0, 0], interpolation = \"linear\" }, { time = 100, translation = [100, 0, 0] }]\n";
    assert_eq!(session.scene(scene), Ok(2));
    let entities = |text: &str| -> Vec<toml::Table> {
        let file: toml::Table = toml::from_str(text).unwrap_or_else(|err| panic!("the dump is TOML: {err}\n{text}"));
        file["entity"].as_array().expect("[[entity]]").iter().map(|e| e.as_table().unwrap().clone()).collect()
    };
    let named = |list: &[toml::Table], name: &str| -> toml::Table {
        list.iter().find(|e| e["name"].as_str() == Some(name)).unwrap_or_else(|| panic!("`{name}` in {list:#?}")).clone()
    };
    let x = |entity: &toml::Table| entity["Transform"]["translation"][0].as_float().expect("a translation");

    let edited = session.dump().expect("a dump while editing");
    let list = entities(&edited);
    assert!(named(&list, "box").contains_key("Collider"), "{edited}");
    let cameras = list.iter().filter(|e| e.contains_key("Camera")).count();
    assert_eq!(cameras, 1, "the scene's camera, not the editor's: {edited}");

    assert!(session.play(), "it plays");
    for _ in 0..20 {
        thread::sleep(Duration::from_millis(10));
        session.render().unwrap();
    }
    let played = session.dump().expect("a dump while playing");
    let list = entities(&played);
    // Played from 0, a few steps in (editing, the playhead may be anywhere).
    let moved = x(&named(&list, "box"));
    assert!(moved > 0.0 && moved < 2.0, "the box where the animation has moved it: {played}");
    assert_eq!(list.iter().filter(|e| e.contains_key("Camera")).count(), 1, "{played}");
    assert!(played.contains("animations left out"), "said, at the top: {played}");
    session.stop_play();

    // It loads again: the same entities (and nothing made twice).
    assert_eq!(session.scene(&played), Ok(list.len()), "{played}");
}

/// Every component scene files can use has an icon of its own, one VS Code's font has.
fn every_component_has_an_icon() {
    let table = include_str!("../../../../third_party/codicons/codicon.csv");
    let icons = okami_editor::component_icons();
    // Tests' own, and behaviours in Rust (they share one).
    let ours = okami_editor::components().into_iter().filter(|name| icons.get(name).is_none_or(|icon| icon != "symbol-event"));
    let mut used = std::collections::BTreeMap::new();
    for name in ours {
        let icon = icons.get(&name).unwrap_or_else(|| panic!("{name} has no icon (ComponentRegistry::set_icon)"));
        assert!(table.lines().any(|line| line.split(',').next() == Some(icon)), "{name}: no icon is called {icon:?}");
        if let Some(other) = used.insert(icon.clone(), name.clone()) {
            panic!("{name} and {other} have the same icon, {icon:?}");
        }
    }
}
