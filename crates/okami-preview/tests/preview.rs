//! The preview drawing the example projects' generator outputs (a
//! material per domain, textures, meshes) offscreen (a GPU adapter is
//! needed, as for the golden tests); hot reload, parameter values, another
//! domain after a reload, another output, nodes.
//!
//! `OKAMI_PREVIEW_OUT=<dir>` saves each frame there as a PNG, to look at.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use okami_block::{Engine, MailReceiver, MailSender, WorkstreamId};
use okami_preview::{AssetMail, Command, Event, Image, Preview, domain_name, viewport::{Viewport, add_render}};
use okami_visual::{RenderDelta, okami_asset::graph::Domain, runtime::FRAME_DELTA};

const SIZE: (u32, u32) = (256, 256);

fn content(project: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../okami-examples/projects").join(project).join("content")
}

fn save(name: &str, image: &Image) {
    let Some(dir) = std::env::var_os("OKAMI_PREVIEW_OUT") else { return };
    let path = Path::new(&dir).join(format!("{name}.png"));
    image::save_buffer(&path, &image.pixels, image.width, image.height, image::ExtendedColorType::Rgba8).unwrap();
}

/// A preview and the render workstream it draws with, **stepped by
/// hand** (the program runs the same pieces as blocks: `okami_preview::app`,
/// tested in `app.rs`).
struct Previewing {
    engine: Engine,
    render: WorkstreamId,
    deltas: MailSender<RenderDelta>,
    frames: MailReceiver<Image>,
    preview: Preview,
}

impl Previewing {
    /// The scene at `time`, drawn: one render step, the frame read back.
    fn render(&mut self, time: f64) -> Image {
        let mut delta = RenderDelta::default();
        self.preview.frame(time, &mut delta);
        self.deltas.send(delta);
        self.engine.workstream_mut(self.render).unwrap().step();
        self.engine.collect_garbage();
        self.frames.drain().last().expect("a frame back")
    }
}

fn preview(content: &Path, output: &str) -> Result<Previewing, String> {
    let mut engine = Engine::new();
    let viewport = Viewport::new(SIZE)?;
    let (render, readback) = add_render(&mut engine, &viewport, &okami_visual::runtime::RenderSettings::default())?;
    let deltas = engine.sender_tag(FRAME_DELTA).map_err(|err| err.to_string())?;
    let frames = engine.listen(readback, okami_block::Delivery::default()).map_err(|err| err.to_string())?;
    let preview = Preview::new(AssetMail::to_uploader(&engine, render)?, content, output)?;
    Ok(Previewing { engine, render, deltas, frames, preview })
}

/// A few frames in (backends are built on the first steps).
fn settle(p: &mut Previewing) -> Image {
    let mut image = None;
    for k in 0..4 {
        image = Some(p.render(1.0 + k as f64 / 30.0));
    }
    image.unwrap()
}

/// The pixel at (x, y), 0..1 across and down.
fn at(image: &Image, x: f32, y: f32) -> [u8; 3] {
    let (px, py) = ((x * image.width as f32) as u32, (y * image.height as f32) as u32);
    let i = ((py * image.width + px) * 4) as usize;
    [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
}

/// How much of the frame's upper part (above the floor's horizon) isn't
/// backdrop: differs from its row's left end.
fn drawn_above_the_horizon(image: &Image) -> f32 {
    let (mut drawn, mut all) = (0, 0);
    for row in 1..30 {
        let y = row as f32 / 100.0;
        let backdrop = at(image, 0.01, y);
        for column in 0..100 {
            all += 1;
            drawn += usize::from(differs(at(image, column as f32 / 100.0, y), backdrop) > 30);
        }
    }
    drawn as f32 / all as f32
}

fn differs(a: [u8; 3], b: [u8; 3]) -> u32 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(y) as u32).sum()
}

/// A content folder of its own in the temp folder, `files` written in it.
fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("okami-preview-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, text) in files {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    dir
}

/// The output shown, and the file's outputs (`name:kind`), as `loaded` says.
fn loaded(p: &Previewing) -> (String, Vec<String>) {
    let Event::Loaded { output, outputs, .. } = p.preview.loaded() else { panic!("not loaded") };
    (output, outputs.into_iter().map(|o| format!("{}:{}", o.name, o.kind)).collect())
}

#[test]
fn each_domain_draws_its_stand_in_scene() {
    for (name, project, output, domain) in [
        ("mesh", "static_mesh", "blob.material", "mesh"),
        ("lit_mesh", "lights", "ridged.material", "mesh"),
        ("skinned", "tentacles", "tentacle.material", "skinned"),
        ("sprite", "sprites", "orb.material", "sprite"),
        ("text", "text", "title.material", "text"),
        ("sky", "sky", "sky.material", "sky"),
        ("terrain", "terrain", "ground.material", "terrain"),
    ] {
        let file = if domain == "terrain" { "terrain/ground.material.toml" } else { "scenes/main.scene.toml" };
        let path = format!("{file}#{output}");
        let mut p = preview(&content(project), &path).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(domain_name(p.preview.domain()), domain);
        assert_eq!(loaded(&p).0, output);
        let image = settle(&mut p);
        save(name, &image);
        if domain == "sky" {
            // The sky fills it all: it differs from top to bottom.
            let seen = differs(at(&image, 0.5, 0.1), at(&image, 0.5, 0.9));
            assert!(seen > 30, "{name}: the same colour top and bottom?");
        } else {
            // Above the horizon a row of backdrop is one colour: what
            // differs from its row's left end was drawn.
            let drawn = drawn_above_the_horizon(&image);
            assert!(drawn > 0.01, "{name}: nothing drawn? ({:.3} of the upper frame)", drawn);
        }
    }
}

/// An effect is seen over the ball: here the picture inverted, or by how
/// much its `per = "instance"` value says.
#[test]
fn an_effect_over_the_picture_draws_the_ball_through_it() {
    let color = "{ op = \"mix\", a = \"p.rgb\", b = [0.0, 1.0, 0.0], t = \"strength\" }";
    let file = |strength: f32| {
        material("post", &format!("strength = {{ type = \"f32\", default = {strength:?}, per = \"instance\" }}\n[generators.m.nodes]\np = {{ op = \"picture\", uv = \"screen_uv\" }}"), color)
    };
    let dir = folder("post", &[("clear.gen.toml", &file(0.0)), ("green.gen.toml", &file(1.0))]);
    let clear = settle(&mut preview(&dir, "clear.gen.toml").unwrap());
    save("post", &clear);
    assert!(drawn_above_the_horizon(&clear) > 0.01, "the ball");
    let green = settle(&mut preview(&dir, "green.gen.toml").unwrap());
    let [r, g, b] = at(&green, 0.5, 0.5);
    assert!(g > 180 && r < 60 && b < 60, "all green: {r} {g} {b}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A mesh output stands on the floor in clay: a static one, and a skinned
/// one (the tentacles' tube) swaying on a chain.
#[test]
fn a_mesh_output_is_drawn_in_clay() {
    for (name, project, output, domain) in [
        ("mesh_cube", "static_mesh", "cube.mesh", "mesh"),
        ("mesh_sphere", "static_mesh", "sphere.mesh", "mesh"),
        ("mesh_tube", "tentacles", "tube.mesh", "skinned"),
    ] {
        let mut p = preview(&content(project), &format!("scenes/main.scene.toml#{output}")).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(domain_name(p.preview.domain()), domain, "{name}");
        let image = settle(&mut p);
        save(name, &image);
        // In the middle of the frame: the mesh, not the backdrop.
        let drawn = drawn_above_the_horizon(&image);
        assert!(drawn > 0.01 || differs(at(&image, 0.5, 0.45), at(&image, 0.01, 0.45)) > 30, "{name}: nothing drawn?");
    }
}

/// A mesh sized by a parameter through a number node: built by its blocks,
/// built again for a value set in Bindings; a node of it viewed.
#[test]
fn a_mesh_is_built_with_the_values_set() {
    let dir = folder(
        "mesh-values",
        &[(
            "shapes.gen.toml",
            r#"
[generators.box.parameters]
size = { type = "f32", default = 0.3 }

[generators.box.nodes]
twice = { op = "mul", a = "size", b = 2.0 }

[generators.box.outputs.mesh]
value = { op = "sphere", radius = "twice", segments = 6, rings = 3 }
"#,
        )],
    );
    let mut p = preview(&dir, "shapes.gen.toml#box.mesh").unwrap();
    assert_eq!(loaded(&p).0, "box.mesh");
    let coarse = settle(&mut p);
    save("mesh_values", &coarse);
    assert!(drawn_above_the_horizon(&coarse) > 0.01, "a ball drawn");

    // A value: built again, at once: a smaller ball (framed again).
    p.preview.command(Command::Set { name: "size".into(), value: vec![0.1] });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    assert_eq!(p.preview.bake_if_asked(), None, "once");
    let small = settle(&mut p);
    save("mesh_values_small", &small);
    assert!(coarse.pixels != small.pixels, "another mesh");

    // The number node viewed: the mesh it sizes; the primitive: its mesh.
    for node in ["twice", "output.mesh.value"] {
        p.preview.command(Command::Show { output: None, node: Some(node.into()) });
        assert_eq!(p.preview.bake_if_asked(), Some(Ok(())), "{node}");
        assert!(drawn_above_the_horizon(&settle(&mut p)) > 0.0, "{node}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// With no output named, the file's first is shown; `show` another, of
/// any kind, and the scene is that kind's.
#[test]
fn any_output_of_the_file_is_shown() {
    let mut p = preview(&content("static_mesh"), "scenes/main.scene.toml").unwrap();
    let (output, outputs) = loaded(&p);
    assert_eq!(output, "blob.material");
    assert_eq!(outputs, ["blob.material:material", "cube.material:material", "cube.mesh:mesh", "sphere.mesh:mesh"]);
    settle(&mut p);
    p.preview.command(Command::Show { output: Some("cube.mesh".into()), node: None });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    assert_eq!(loaded(&p).0, "cube.mesh");
    let cube = settle(&mut p);
    save("show_cube_mesh", &cube);
    p.preview.command(Command::Show { output: Some("sphere.mesh".into()), node: None });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    let sphere = settle(&mut p);
    save("show_sphere_mesh", &sphere);
    assert!(cube.pixels != sphere.pixels, "another mesh");
    // A name the file doesn't make: its first.
    p.preview.command(Command::Show { output: Some("nope.nothing".into()), node: None });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    assert_eq!(loaded(&p).0, "blob.material");
    assert_eq!(domain_name(p.preview.domain()), "mesh");
}

#[test]
fn values_set_in_the_inspector_change_the_frame() {
    // The blob's glow colour: green.
    let mut p = preview(&content("static_mesh"), "scenes/main.scene.toml#blob.material").unwrap();
    let before = settle(&mut p);
    p.preview.command(Command::Set { name: "glow_color".into(), value: vec![0.0, 1.0, 0.0] });
    let after = settle(&mut p);
    save("mesh_green", &after);
    let changed = before.pixels.chunks(4).zip(after.pixels.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(changed > 100, "{changed} pixels changed");
    // Back to the file's.
    p.preview.command(Command::Reset { name: None });
    let reset = settle(&mut p);
    let left = before.pixels.chunks(4).zip(reset.pixels.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(left < changed / 10, "{left} pixels still differ");
}

/// One generator `m` making a material: `domain`, its `[parameters]`
/// table's lines, and its colour.
fn material(domain: &str, parameters: &str, color: &str) -> String {
    format!(
        "[generators.m.parameters]\n{parameters}\n[generators.m.outputs.material]\nop = \"material\"\ndomain = \"{domain}\"\ncolor = {color}\n"
    )
}

#[test]
fn a_changed_file_is_drawn_again_even_as_another_domain() {
    let dir = folder("reload", &[("m.gen.toml", &material("mesh", "", "[1.0, 0.0, 0.0]"))]);
    let file = dir.join("m.gen.toml");

    let mut p = preview(&dir, "m.gen.toml").unwrap();
    assert_eq!(p.preview.reload_if_changed(), None, "nothing changed yet");
    let red = settle(&mut p);
    save("reload_red", &red);
    // The ball's middle: red.
    let [r, g, _] = at(&red, 0.5, 0.45);
    assert!(r > 150 && g < 60, "{:?}", at(&red, 0.5, 0.45));

    // Another structure (a parameter: another shader), saved.
    std::fs::write(&file, material("mesh", "tint = { type = \"vec3\", default = [0.0, 0.0, 1.0] }", "\"tint\"")).unwrap();
    touch_later(&file);
    assert_eq!(p.preview.reload_if_changed(), Some(Ok(())));
    let blue = settle(&mut p);
    save("reload_blue", &blue);
    let [r, _, b] = at(&blue, 0.5, 0.45);
    assert!(b > 150 && r < 60, "{:?}", at(&blue, 0.5, 0.45));

    // Broken: an error, the last good one still drawn.
    std::fs::write(&file, material("mesh", "", "\"nowhere\"")).unwrap();
    touch_later(&file);
    assert!(matches!(p.preview.reload_if_changed(), Some(Err(_))));
    assert_eq!(at(&settle(&mut p), 0.5, 0.45), at(&blue, 0.5, 0.45));

    // Another domain: the sky's scene.
    std::fs::write(&file, material("sky", "", "[0.0, 1.0, 0.0]")).unwrap();
    touch_later(&file);
    assert_eq!(p.preview.reload_if_changed(), Some(Ok(())));
    assert_eq!(domain_name(p.preview.domain()), "sky");
    let sky = settle(&mut p);
    save("reload_sky", &sky);
    let [r, g, b] = at(&sky, 0.1, 0.1);
    assert!(g > 150 && r < 60 && b < 60, "{:?}", at(&sky, 0.1, 0.1));
    std::fs::remove_dir_all(&dir).ok();
}

/// A modified time later than the last one seen (file systems may keep
/// only coarse times).
fn touch_later(file: &Path) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
    std::fs::File::options().write(true).open(file).unwrap().set_modified(later).unwrap();
}

#[test]
fn a_texture_is_baked_onto_a_card_and_baked_again_for_its_values() {
    // The top half `top`, the bottom green: which way up it's drawn shows.
    let dir = folder(
        "texture",
        &[(
            "halves.gen.toml",
            r#"
[generators.halves]
size = [64, 32]

[generators.halves.parameters]
top = { type = "vec3", default = [1.0, 0.0, 0.0] }

[generators.halves.outputs.color]
value = { op = "select", if = { op = "lt", a = "uv.y", b = 0.5 }, then = "top", else = [0.0, 1.0, 0.0] }
"#,
        )],
    );
    let mut p = preview(&dir, "halves.gen.toml").unwrap();
    assert_eq!(domain_name(p.preview.domain()), "texture");
    let image = settle(&mut p);
    save("texture", &image);
    // The card: 2:1, centred; its top half above the middle.
    let [r, g, b] = at(&image, 0.5, 0.42);
    assert!(r > 200 && g < 40 && b < 40, "red on top: {:?}", [r, g, b]);
    let [r, g, b] = at(&image, 0.5, 0.58);
    assert!(g > 200 && r < 40 && b < 40, "green below: {:?}", [r, g, b]);
    assert!(differs(at(&image, 0.5, 0.25), at(&image, 0.01, 0.25)) < 10, "2:1: backdrop above the card");

    // A value set in Bindings: baked again, at once.
    p.preview.command(Command::Set { name: "top".into(), value: vec![0.0, 0.0, 1.0] });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    assert_eq!(p.preview.bake_if_asked(), None, "once");
    let image = settle(&mut p);
    save("texture_blue", &image);
    let [r, g, b] = at(&image, 0.5, 0.42);
    assert!(b > 200 && r < 40 && g < 40, "blue on top now: {:?}", [r, g, b]);
    std::fs::remove_dir_all(&dir).ok();
}

/// The example project's textures bake and are drawn (look at them with
/// `OKAMI_PREVIEW_OUT`).
#[test]
fn the_example_textures_draw() {
    for output in ["cobbles.color", "bricks.color", "clouds.color", "rock.albedo", "rock.normal", "rock.roughness"] {
        let mut p = preview(&content("static_mesh"), &format!("textures/{}.texture.toml#{output}", output.split('.').next().unwrap())).unwrap_or_else(|e| panic!("{output}: {e}"));
        let image = settle(&mut p);
        save(&format!("texture_{}", output.replace('.', "_")), &image);
        // Somewhere on the card (a grid over it) isn't the backdrop.
        let backdrop = at(&image, 0.01, 0.5);
        let grid = (0..64).map(|k| (0.2 + (k % 8) as f32 * 0.08, 0.2 + (k / 8) as f32 * 0.08));
        assert!(grid.map(|(x, y)| differs(at(&image, x, y), backdrop)).max() > Some(60), "{output}: the card is drawn");
    }
}

/// The normal map: blue (straight up) on the whole.
#[test]
fn a_data_texture_is_shown_as_stored() {
    let mut p = preview(&content("static_mesh"), "textures/rock.texture.toml#rock.normal").unwrap();
    let image = settle(&mut p);
    let grid = (0..64).map(|k| at(&image, 0.3 + (k % 8) as f32 * 0.05, 0.3 + (k / 8) as f32 * 0.05));
    let [r, g, b] = grid.fold([0u32; 3], |sum, p| [sum[0] + p[0] as u32, sum[1] + p[1] as u32, sum[2] + p[2] as u32]).map(|s| s / 64);
    assert!(b > 180 && b > r && b > g, "the normal map: {:?}", [r, g, b]);
}

/// Inside a function that's a graph (`call/node`): baked as that call
/// makes it.
#[test]
fn a_node_inside_a_textures_function_is_seen() {
    let folder = std::env::temp_dir().join(format!("okami_preview_inside_{}", std::process::id()));
    std::fs::create_dir_all(folder.join("functions")).unwrap();
    std::fs::write(
        folder.join("functions/bands.function.toml"),
        "[inputs]\nx = \"f32\"\n[outputs]\nv = \"f32\"\n[nodes]\nmany = { op = \"mul\", a = \"x\", b = 4.0 }\n[output]\nv = { op = \"fract\", x = \"many\" }\n",
    )
    .unwrap();
    std::fs::write(
        folder.join("t.gen.toml"),
        "[generators.a]\nsize = 32\n[generators.a.nodes]\nb = { op = \"functions/bands\", x = \"uv.x\" }\n[generators.a.outputs.out]\nvalue = \"b\"\n",
    )
    .unwrap();
    let mut p = preview(&folder, "t.gen.toml#a.out").unwrap();
    let whole = settle(&mut p);
    p.preview.command(Command::Show { output: None, node: Some("b/many".into()) });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    assert!(settle(&mut p).pixels != whole.pixels, "not the call's own texture");
    p.preview.command(Command::Show { output: None, node: Some("b/nope".into()) });
    let err = p.preview.bake_if_asked().unwrap().unwrap_err();
    assert!(err.contains("has no node `nope`"), "{err}");
    std::fs::remove_dir_all(&folder).ok();
}

/// A variable of a function in code: drawn on the ball, and again when the
/// file changes; a texture's functions run as Rust, which says so.
#[test]
fn a_variable_of_a_function_is_seen() {
    let code = "fn lit(a: vec3<f32>, n: vec3<f32>) -> vec3<f32> { //= color\n    let up = n.y * 0.5 + 0.5;\n    return a * up;\n}\n";
    let dir = folder(
        "variable",
        &[
            ("lit.wgsl", code),
            ("m.gen.toml", &material("mesh", "", "{ op = \"functions/lit\", a = [1.0, 0.0, 0.0], n = \"world_normal\" }")),
            ("t.gen.toml", "[generators.a]\nsize = 32\n[generators.a.nodes]\nb = { op = \"engine:functions/noise\", p = \"uv\" }\n[generators.a.outputs.out]\nvalue = \"b.value\"\n"),
        ],
    );
    std::fs::create_dir_all(dir.join("functions")).unwrap();
    std::fs::rename(dir.join("lit.wgsl"), dir.join("functions/lit.wgsl")).unwrap();
    let mut p = preview(&dir, "m.gen.toml").unwrap();
    let red = settle(&mut p);
    let show = |p: &mut _, node: &str| -> Result<(), String> {
        let p: &mut Previewing = p;
        p.preview.command(Command::Show { output: None, node: Some(node.into()) });
        p.preview.bake_if_asked().expect("asked")
    };
    assert_eq!(show(&mut p, "output.material.color/lit:up#0"), Ok(()));
    let up = settle(&mut p);
    save("variable_up", &up);
    let ([r, g, b, ..], was) = (at(&up, 0.5, 0.35), at(&red, 0.5, 0.35));
    assert!(g > 60 && r.abs_diff(g) < 12 && g.abs_diff(b) < 12 && was[1] < 30, "grey where it was red: {r} {g} {b}, {was:?}");
    let err = show(&mut p, "output.material.color/lit:down#0").unwrap_err();
    assert!(err.contains("`down` isn't in the code"), "{err}");
    let mut t = preview(&dir, "t.gen.toml").unwrap();
    settle(&mut t);
    let err = show(&mut t, "b/noise:cell#0").unwrap_err();
    assert!(err.contains("where a material calls it"), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A texture's node: baked on its own when asked, a card per output of
/// it; one making no texture is said, and the last bake stays.
#[test]
fn a_textures_node_is_seen() {
    let mut p = preview(&content("static_mesh"), "textures/rock.texture.toml#rock.albedo").unwrap();
    let all = settle(&mut p);
    p.preview.command(Command::Show { output: None, node: Some("cells".into()) });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())), "baked on the fly");
    let image = settle(&mut p);
    save("texture_rock_node_cells", &image);
    assert!(image.pixels != all.pixels, "the node's cards, not the output's");
    p.preview.command(Command::Show { output: None, node: Some("cells".into()) });
    assert_eq!(p.preview.bake_if_asked(), None, "the same node: not again");
    p.preview.command(Command::Show { output: None, node: Some("stone".into()) });
    let err = p.preview.bake_if_asked().unwrap().unwrap_err();
    assert!(err.contains("makes no texture of its own"), "a parameter: {err}");
    // The engine's voronoi is written in Rust: nothing inside to see.
    p.preview.command(Command::Show { output: None, node: Some("cells/cell".into()) });
    let err = p.preview.bake_if_asked().unwrap().unwrap_err();
    assert!(err.contains("written in code"), "{err}");
    // A node only another output reads (the normal's blurred height):
    // baked as that output reads it.
    p.preview.command(Command::Show { output: None, node: Some("soft".into()) });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())), "soft, from rock.normal");
    p.preview.command(Command::Show { output: None, node: None });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())), "the output again");
}

/// A material's node: the material drawn with it as its colour.
#[test]
fn a_materials_node_is_seen() {
    let root = folder(
        "view",
        &[(
            "view.gen.toml",
            "[generators.m.nodes]\npaint = { op = \"vec3\", x = 0.0, y = 0.0, z = 1.0 }\ndim = { op = \"mul\", a = \"paint\", b = 0.05 }\n[generators.m.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\ncolor = \"dim\"\n",
        )],
    );
    let mut p = preview(&root, "view.gen.toml").unwrap();
    let dim = settle(&mut p);
    let ball = |image: &Image| at(image, 0.5, 0.45);
    assert!(ball(&dim)[2] < 120, "dim: {:?}", ball(&dim));
    p.preview.command(Command::Show { output: None, node: Some("paint".into()) });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    let seen = settle(&mut p);
    save("material_node_paint", &seen);
    assert!(ball(&seen)[2] > 240 && ball(&seen)[0] < 20, "the node's blue: {:?}", ball(&seen));
    p.preview.command(Command::Show { output: None, node: Some("nope".into()) });
    let err = p.preview.bake_if_asked().unwrap().unwrap_err();
    assert!(err.contains("no node `nope`"), "{err}");
    // Back to the material.
    p.preview.command(Command::Show { output: None, node: None });
    assert_eq!(p.preview.bake_if_asked(), Some(Ok(())));
    assert!(ball(&settle(&mut p))[2] < 120);
    let _ = std::fs::remove_dir_all(&root);
}

/// A material reading its file's textures: they're baked first, and bound.
#[test]
fn a_material_reading_its_files_texture_draws_it() {
    let root = folder(
        "bound",
        &[(
            "m.gen.toml",
            r##"
[generators.paint]
size = 8

[generators.paint.outputs.color]
value = [0.0, 0.0, 1.0]

[generators.m.nodes]
texel = { op = "sample", texture = "#paint.color", uv = "uv" }

[generators.m.outputs.material]
op = "material"
domain = "mesh"
color = "texel.rgb"
"##,
        )],
    );
    let mut p = preview(&root, "m.gen.toml#m.material").unwrap();
    let image = settle(&mut p);
    save("material_bound_texture", &image);
    let [r, g, b] = at(&image, 0.5, 0.45);
    assert!(b > 200 && r < 40 && g < 40, "the baked blue: {:?}", [r, g, b]);
    let _ = std::fs::remove_dir_all(&root);
}

/// The renderer's own example effects.
fn effects() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../okami-visual/examples")
}

/// How much of the picture differs from `from`, 0 to 1.
fn changed(image: &Image, from: &Image) -> f32 {
    let pixels = image.pixels.chunks(4).zip(from.pixels.chunks(4));
    let other = pixels.filter(|(a, b)| a[..3].iter().zip(&b[..3]).any(|(a, b)| a.abs_diff(*b) > 24)).count();
    other as f32 / (image.width * image.height) as f32
}

/// `p` played for `seconds` from `from`.
fn play(p: &mut Previewing, from: f64, seconds: f64) -> Image {
    let steps = (seconds * 20.0) as u32;
    (1..=steps).map(|k| p.render(from + f64::from(k) / 20.0)).last().unwrap()
}

/// An effect's particles rise from the floor, and follow the inspector.
#[test]
fn an_effect_plays() {
    for effect in ["embers", "fountain", "smoke", "comet", "burst"] {
        let mut p = preview(&effects(), &format!("particles/{effect}.particles.toml")).unwrap();
        let okami_preview::Event::Loaded { domain, output, .. } = p.preview.loaded() else { panic!("loaded") };
        assert_eq!((domain.as_str(), output), ("particles", format!("{effect}.particles")));
        assert!(p.preview.plays_for() > 0.3);
        let still = p.render(0.0);
        p.render(0.0);
        let for_a_while = p.preview.plays_for();
        // (The comet is a trail: standing still, a small glow.)
        let image = play(&mut p, 0.0, for_a_while);
        save(&format!("effect_{effect}"), &image);
        assert!(changed(&image, &still) > 0.001, "{effect}: {}", changed(&image, &still));
    }

    // `heat` is read by its motion and its material: dark, they add nothing.
    let mut p = preview(&effects(), "particles/embers.particles.toml").unwrap();
    let still = p.render(0.0);
    p.render(0.0);
    p.preview.command(Command::Set { name: "heat".into(), value: vec![0.0] });
    let dark = play(&mut p, 0.0, 1.5);
    assert!(changed(&dark, &still) < 0.001, "{}", changed(&dark, &still));

    // A node of its material: on a sprite; and back.
    p.preview.command(Command::Show { output: None, node: Some("dot".into()) });
    p.preview.bake_if_asked().unwrap().unwrap();
    assert_eq!(p.preview.domain(), okami_visual::okami_asset::ShaderKind::Sprite);
    p.preview.command(Command::Show { output: None, node: None });
    p.preview.bake_if_asked().unwrap().unwrap();
    assert_eq!(p.preview.domain(), Domain::Particles);
}

/// A variable of its functions: every particle a dot of its value, going the way it went; and back.
#[test]
fn a_variable_of_an_effect_is_seen() {
    let mut p = preview(&effects(), "particles/embers.particles.toml").unwrap();
    let still = p.render(0.0);
    p.render(0.0);
    let playing = play(&mut p, 0.0, 1.5);
    let content = okami_visual::okami_asset::graph::particle_function("particles/embers_update", &okami_visual::okami_asset::graph::Folder(effects()));
    assert!(content.error.is_none() && !content.variables.is_empty(), "{content:?}");
    for (i, v) in content.variables.iter().enumerate() {
        p.preview.command(Command::Show { output: None, node: Some(format!("update/{}", v.id)) });
        p.preview.bake_if_asked().unwrap().unwrap_or_else(|e| panic!("{}: {e}", v.id));
        assert_eq!(p.preview.domain(), Domain::Particles);
        if i % 6 == 0 {
            let image = p.render(1.5);
            save(&format!("effect_seen_{i}_{}", v.id.replace([':', '#', '.'], "_")), &image);
            assert!(changed(&image, &still) > 0.001, "{}: they're still there", v.id);
        }
    }
    p.preview.command(Command::Show { output: None, node: Some("update/embers_update:nothing#0".into()) });
    assert!(p.preview.bake_if_asked().unwrap().is_err());
    p.preview.command(Command::Show { output: None, node: None });
    p.preview.bake_if_asked().unwrap().unwrap();
    let image = p.render(1.5);
    assert!(changed(&image, &playing) < 0.02, "the same particles: {}", changed(&image, &playing));
}

/// Its file changed in the editor, not saved: shown as it is there; broken, the last good one stays.
#[test]
fn an_effect_is_shown_unsaved() {
    let mut p = preview(&effects(), "particles/embers.particles.toml").unwrap();
    let still = p.render(0.0);
    p.render(0.0);
    let playing = play(&mut p, 0.0, 1.5);
    // (Its size is a track here.)
    let huge = |size: f32| {
        format!(
            "[generators.embers.outputs.particles]\nop = \"particles\"\nrate = 30.0\nlifetime = [2.0, 2.0]\nmaterial = \"engine:materials/sprite.material.toml\"\nupdate = \"engine:particles/over_life\"\n\
             [generators.embers.outputs.particles.tracks]\nsize = [{{ time = 0.0, value = {size:?} }}]\n"
        )
    };
    let unsaved = |text: String| Command::Unsaved { files: BTreeMap::from([("particles/embers.particles.toml".to_owned(), text)]) };
    p.preview.command(unsaved(huge(2.0)));
    p.preview.bake_if_asked().unwrap().unwrap();
    let big = p.render(1.5);
    save("effect_unsaved_big", &big);
    assert!(changed(&big, &still) > 4.0 * changed(&playing, &still), "{} {}", changed(&big, &still), changed(&playing, &still));
    // The same again: nothing to do.
    p.preview.command(unsaved(huge(2.0)));
    assert!(p.preview.bake_if_asked().is_none());
    p.preview.command(unsaved("size = [".into()));
    assert!(p.preview.bake_if_asked().unwrap().is_err());
    assert!(changed(&p.render(1.5), &big) < 0.02, "the last good one stays");
    // As saved again.
    p.preview.command(Command::Unsaved { files: BTreeMap::new() });
    p.preview.bake_if_asked().unwrap().unwrap();
    assert!(changed(&p.render(1.5), &playing) < 0.02);
}

/// Any file it's made of, changed and not saved: a material's own, a function's
/// it calls (WGSL or a graph), another generator's texture it samples. One it
/// doesn't read builds nothing again.
#[test]
fn whatever_it_reads_is_shown_unsaved() {
    let colour = |rgb: &str| format!("[inputs]\nk = \"f32\"\n[outputs]\ncolor = \"vec3\"\n[output]\ncolor = {{ op = \"mul\", a = {rgb}, b = \"k\" }}\n");
    let wgsl = |rgb: &str| format!("fn paint(k: f32) -> vec3f {{\n    return vec3f({rgb}) * k;\n}}\n");
    let own = |call: &str| material("sprite", "", call);
    let texture = |rgb: &str| format!("[generators.flat]\nsize = 8\n[generators.flat.outputs.color]\nvalue = {rgb}\n");
    let dir = folder(
        "unsaved",
        &[
            ("m.material.toml", &own("[0.0, 0.0, 1.0]")),
            ("other.material.toml", &own("[0.0, 0.0, 1.0]")),
            ("functions/graph.function.toml", &colour("[1.0, 0.0, 0.0]")),
            ("functions/paint.wgsl", &wgsl("1.0, 0.0, 0.0")),
            ("flat.texture.toml", &texture("[1.0, 0.0, 0.0]")),
        ],
    );
    let mut p = preview(&dir, "m.material.toml").unwrap();
    let mut files = BTreeMap::new();
    let mut shows = |p: &mut Previewing, file: &str, text: String, channel: usize| {
        files.insert(file.to_owned(), text);
        p.preview.command(Command::Unsaved { files: files.clone() });
        p.preview.bake_if_asked().unwrap_or_else(|| panic!("{file}: not built again")).unwrap_or_else(|e| panic!("{file}: {e}"));
        let c = at(&settle(p), 0.5, 0.5);
        assert!((0..3).all(|i| (c[i] > 128) == (i == channel)), "{file}: {c:?}");
    };
    shows(&mut p, "m.material.toml", own("[0.0, 1.0, 0.0]"), 1);
    shows(&mut p, "m.material.toml", own("{ op = \"functions/graph\", k = 1.0 }"), 0);
    shows(&mut p, "functions/graph.function.toml", colour("[0.0, 0.0, 1.0]"), 2);
    shows(&mut p, "m.material.toml", own("{ op = \"functions/paint\", k = 1.0 }"), 0);
    shows(&mut p, "functions/paint.wgsl", wgsl("0.0, 1.0, 0.0"), 1);
    let sampling = material("sprite", "", "\"texel.rgb\"") + "[generators.m.nodes]\ntexel = { op = \"sample\", texture = \"flat.texture.toml#flat.color\", uv = \"uv\" }\n";
    shows(&mut p, "m.material.toml", sampling, 0);
    shows(&mut p, "flat.texture.toml", texture("[0.0, 0.0, 1.0]"), 2);
    files.insert("other.material.toml".into(), own("[1.0, 1.0, 1.0]"));
    p.preview.command(Command::Unsaved { files });
    assert!(p.preview.bake_if_asked().is_none(), "it doesn't read that one");
}

/// Its WGSL saved: it moves by the new one, the particles there going on;
/// broken, it's said and the last good one stays.
#[test]
fn an_effects_functions_reload() {
    let dir = std::env::temp_dir().join(format!("okami-effect-reload-{}", std::process::id()));
    let folder = dir.join("particles");
    std::fs::create_dir_all(&folder).unwrap();
    for file in ["embers.particles.toml", "embers_update.wgsl", "soft_dot.wgsl"] {
        std::fs::copy(effects().join("particles").join(file), folder.join(file)).unwrap();
    }
    let function = folder.join("embers_update.wgsl");
    let good = std::fs::read_to_string(&function).unwrap();
    let mut p = preview(&dir, "particles/embers.particles.toml").unwrap();
    let still = p.render(0.0);
    p.render(0.0);
    let playing = play(&mut p, 0.0, 1.5);

    std::fs::write(&function, "nonsense").unwrap();
    let error = p.preview.reload().unwrap_err();
    assert!(error.contains("embers_update"), "{error}");
    let image = p.render(1.55);
    assert!(changed(&image, &still) > 0.5 * changed(&playing, &still), "the last good one goes on");

    // Every one flung far away as soon as it moves.
    let last = good.rfind("return").expect("it gives the particle back");
    let returned = good[last..].split(';').next().unwrap()["return".len()..].trim().to_owned();
    let away = format!("{}var moved = {returned}; moved.position.y += 1000.0; return moved;{}", &good[..last], good[last..].split_once(';').unwrap().1);
    std::fs::write(&function, away).unwrap();
    p.preview.reload().unwrap();
    let image = play(&mut p, 1.55, 0.2);
    assert!(changed(&image, &still) < 0.3 * changed(&playing, &still), "moved by the new one");
    let _ = std::fs::remove_dir_all(&dir);
}
