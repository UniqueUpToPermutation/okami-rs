//! Building a content folder: override chains, rebuilding only what
//! changed, failures, and loading the results in a `content` workstream.

use std::path::{Path, PathBuf};

use okami_asset::{
    Asset, ContentPort, LoadState, Material, Mesh, Registry, Shader, Texture, TextureData, TextureFormat,
    mesh::MeshData,
};
use okami_asset::import::HeightmapImporter;
use okami_block::{Delivery, Engine, Workstream};
use okami_content::{BUNDLED, BuildOptions, BuildReport, Content, FontImporter, Importers, MANIFEST, TextureImporter, build, bundle, load, load_from, runtime};
use okami_engine::{Bundle, Project};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("okami-content-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn png(path: &Path, width: u32, height: u32, shade: u8) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([shade, shade, shade, 255]));
    image.save_with_format(path, image::ImageFormat::Png).unwrap();
}

/// A loaded texture's width, height, mips, whether it's sRGB, and its
/// first texel's red.
fn texture(out: &Path, path: &str) -> (u32, u32, u32, bool, u8) {
    let (texture, data) = load::<TextureImporter>(out, path, &Default::default()).unwrap();
    (texture.width, texture.height, texture.mips, texture.format == TextureFormat::Rgba8UnormSrgb, data.levels[0][0])
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn run(content: &Path, out: &Path) -> BuildReport {
    let mut report = build(content, out, &Importers::builtin(), &BuildOptions::default()).unwrap();
    report.compiled.sort();
    report
}

/// ```text
/// content/
///   top.png                       defaults
///   textures.toml                 max_size = 8
///   art/a.png                     ← textures.toml
///   art/b.png + b.png.toml        ← textures.toml ← srgb = false
///   art/deep/textures.toml        mips = false (← textures.toml)
///   art/deep/c.jpg                ← both folders
///   notes.toml                    configures nothing: a warning
/// ```
fn project(name: &str) -> (PathBuf, PathBuf) {
    let root = scratch(name);
    let content = root.join("content");
    png(&content.join("top.png"), 16, 16, 10);
    write(&content.join("textures.toml"), "max_size = 8\n");
    png(&content.join("art/a.png"), 16, 16, 20);
    png(&content.join("art/b.png"), 16, 16, 30);
    write(&content.join("art/b.png.toml"), "srgb = false\n");
    write(&content.join("art/deep/textures.toml"), "mips = false\n");
    let jpg = image::RgbImage::from_pixel(16, 8, image::Rgb([40, 40, 40]));
    std::fs::create_dir_all(content.join("art/deep")).unwrap();
    jpg.save_with_format(content.join("art/deep/c.jpg"), image::ImageFormat::Jpeg).unwrap();
    write(&content.join("notes.toml"), "hello = 1\n");
    (content, root.join("out"))
}

#[test]
fn parameters_flow_down_the_folder_tree() {
    let (content, out) = project("chain");
    let report = run(&content, &out);
    assert_eq!(report.compiled, ["art/a.png", "art/b.png", "art/deep/c.jpg", "top.png"]);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.warnings.len(), 1);
    assert!(report.warnings[0].starts_with("notes.toml"), "{:?}", report.warnings);
    assert!(out.join(MANIFEST).is_file());

    // The root's textures.toml applies everywhere below it, but not above.
    let (width, _, mips, srgb, _) = texture(&out, "top.png");
    assert_eq!((width, mips, srgb), (8, 4, true), "max_size from textures.toml");
    let (width, _, mips, srgb, _) = texture(&out, "art/a.png");
    assert_eq!((width, mips, srgb), (8, 4, true));
    // A file's own TOML overrides only what it sets.
    let (width, _, mips, srgb, _) = texture(&out, "art/b.png");
    assert_eq!((width, mips, srgb), (8, 4, false));
    // A deeper folder's TOML adds to the higher one's.
    let (width, height, mips, _, red) = texture(&out, "art/deep/c.jpg");
    assert_eq!((width, height, mips), (8, 4, 1));
    assert_eq!(red, 40);
}

#[test]
fn only_what_changed_is_rebuilt() {
    let (content, out) = project("incremental");
    run(&content, &out);

    // Nothing changed: nothing compiled.
    let report = run(&content, &out);
    assert!(report.compiled.is_empty(), "{:?}", report.compiled);
    assert_eq!(report.up_to_date, 4);

    // A file's TOML: just that file.
    write(&content.join("art/b.png.toml"), "srgb = false\nmips = false\n");
    assert_eq!(run(&content, &out).compiled, ["art/b.png"]);
    assert_eq!(texture(&out, "art/b.png").2, 1);

    // A folder's TOML: everything below it.
    write(&content.join("art/deep/textures.toml"), "mips = true\n");
    assert_eq!(run(&content, &out).compiled, ["art/deep/c.jpg"]);
    write(&content.join("textures.toml"), "max_size = 4\n");
    assert_eq!(run(&content, &out).compiled, ["art/a.png", "art/b.png", "art/deep/c.jpg", "top.png"]);

    // A source file: just it.
    png(&content.join("art/a.png"), 16, 16, 99);
    assert_eq!(run(&content, &out).compiled, ["art/a.png"]);
    assert_eq!(texture(&out, "art/a.png").4, 99);

    // An output deleted by hand: rebuilt.
    std::fs::remove_file(out.join("top.png.ktx2")).unwrap();
    assert_eq!(run(&content, &out).compiled, ["top.png"]);

    // A source removed: its output goes too.
    std::fs::remove_file(content.join("top.png")).unwrap();
    let report = run(&content, &out);
    assert_eq!(report.removed, ["top.png"]);
    assert!(!out.join("top.png.ktx2").exists());

    // --force: everything.
    let report = build(&content, &out, &Importers::builtin(), &BuildOptions { force: true, ..Default::default() }).unwrap();
    assert_eq!(report.compiled.len(), 3);
}

#[test]
fn a_heightmap_is_not_a_texture() {
    let dir = scratch("heightmap");
    let (content, out) = (dir.join("content"), dir.join("out"));
    std::fs::create_dir_all(&content).unwrap();
    let grey = image::ImageBuffer::<image::Luma<u16>, _>::from_fn(5, 4, |x, y| image::Luma([(x * 10_000 + y) as u16]));
    grey.save(content.join("hills.heightmap.png")).unwrap();
    png(&content.join("hills.png"), 4, 4, 9);

    let report = run(&content, &out);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.compiled, ["hills.heightmap.png", "hills.png"], "each once");
    let (map, _) = load::<HeightmapImporter>(&out, "hills.heightmap.png", &Default::default()).unwrap();
    assert_eq!((map.heights().size().to_array(), map.heights().get(3, 2)), ([5, 4], 30_002));
    assert!(load::<TextureImporter>(&out, "hills.heightmap.png", &Default::default()).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn broken_files_fail_alone_and_are_retried() {
    let (content, out) = project("broken");
    run(&content, &out);

    // A typo in a folder's TOML: every file below it fails, naming the
    // file; the rest is fine.
    write(&content.join("art/deep/textures.toml"), "mip = false\n");
    write(&content.join("art/a.png.toml"), "srgb = [broken\n");
    let report = run(&content, &out);
    let failed: Vec<&str> = report.failed.iter().map(|(file, _)| file.as_str()).collect();
    assert_eq!(failed, ["art/a.png", "art/deep/c.jpg"]);
    assert!(report.failed[0].1.contains("art/a.png.toml"), "{:?}", report.failed[0]);
    assert!(report.failed[1].1.contains("art/deep/textures.toml") && report.failed[1].1.contains("mip"));

    // Failed files are tried again until they build.
    assert_eq!(run(&content, &out).failed.len(), 2);
    write(&content.join("art/deep/textures.toml"), "mips = false\n");
    std::fs::remove_file(content.join("art/a.png.toml")).unwrap();
    let report = run(&content, &out);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.compiled, ["art/a.png", "art/deep/c.jpg"]);

    // A file that isn't an image.
    write(&content.join("fake.png"), "not a png");
    let report = run(&content, &out);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, "fake.png");
}

#[test]
fn fonts_compile_with_their_settings_and_load() {
    let root = scratch("fonts");
    let content = root.join("content");
    let out = root.join("out");
    let noto = include_bytes!("../../okami-visual/examples/fonts/NotoSans-Regular.ttf");
    std::fs::create_dir_all(content.join("fonts")).unwrap();
    std::fs::write(content.join("fonts/Noto.ttf"), noto).unwrap();
    write(&content.join("fonts/fonts.toml"), "chars = \"Ab ?\"
");
    write(&content.join("fonts/Noto.ttf.toml"), "range_px = 4.0
");

    let report = run(&content, &out);
    assert_eq!(report.compiled, ["fonts/Noto.ttf"], "{:?}", report.failed);
    let (font, data) = load::<FontImporter>(&out, "fonts/Noto.ttf", &Default::default()).unwrap();
    assert_eq!(font.glyphs.keys().collect::<String>(), " ?Ab", "chars from fonts.toml");
    assert_eq!(font.px_range, 4.0, "range_px from Noto.ttf.toml");
    assert_eq!(font.check(&data), Ok(()));
    // The atlas is an ordinary (linear) texture too, e.g. to look at it.
    let (atlas, _) = load::<TextureImporter>(&out, "fonts/Noto.ttf", &Default::default()).unwrap();
    assert_eq!(atlas, font.atlas());
}

#[test]
fn the_content_workstream_is_not_phased_and_loops_while_paced() {
    let (_, out) = project("unphased");
    let every = okami_engine::Every::new(1000.0, okami_core::Clock::new()).unwrap();
    let mut ws = Workstream::build(Content::new(&out, Importers::builtin()).paced(every)).unwrap();
    assert!(!ws.is_phased());
    ws.step();
    assert!(ws.should_loop(), "paced: it runs until the engine stops it");

    let mut by_hand = Workstream::build(Content::new(&out, Importers::builtin())).unwrap();
    by_hand.step();
    assert!(!by_hand.should_loop(), "unpaced: stepped by hand");
}

#[test]
fn the_content_workstream_loads_and_releases_resources() {
    let (content, out) = project("runtime");
    run(&content, &out);

    let registry = Registry::new();
    let mut engine = Engine::new();
    let root = Content::new(&out, Importers::builtin()).with_registry(registry.clone());
    engine.add(runtime::WORKSTREAM, Workstream::build(root).unwrap());
    let port = ContentPort::<Texture>::from_engine(&engine).expect("a texture loader");
    let loaded = engine.listen_tag(Texture::LOADED, Delivery::Queue(8)).unwrap();
    let released = engine.listen_tag(Texture::RELEASE, Delivery::Queue(8)).unwrap();

    let a = registry.load(&port, "art/a.png");
    let missing = registry.load(&port, "missing.png");
    let escape = registry.load(&port, "../escape.png");
    let gone = registry.load(&port, "art/b.png");
    let gone_key = gone.key();
    drop(gone); // before it's loaded: skipped, and released
    let white = Texture::d2(TextureFormat::Rgba8UnormSrgb, 1, 1, 1);
    let generated = registry.insert(&port, "gen:white", white, TextureData { levels: vec![vec![255; 4]] });
    assert_eq!(a.state(), LoadState::Pending);
    engine.step_all();

    // Loaded: the front end filled, the data (or the error) mailed.
    let loaded: Vec<_> = loaded.drain().collect();
    let paths: Vec<&str> = loaded.iter().map(|l| &*l.path).collect();
    assert_eq!(paths, ["art/a.png", "missing.png", "../escape.png", "gen:white"], "the released one skipped");
    assert_eq!(loaded[0].key, a.key());
    assert_eq!(a.get().map(|t| (t.width, t.mips)), Some((8, 4)));
    assert_eq!(loaded[0].result.as_ref().unwrap().data.levels.len(), 4);
    // Failures are sent too (backends stand in a default), and stay failed.
    assert!(missing.is_failed());
    assert!(loaded[1].result.is_err());
    assert!(escape.error().unwrap().contains("isn't a path in the content folder"), "{:?}", escape.error());
    assert_eq!(loaded[2].result.as_ref().unwrap_err().as_ref(), escape.error().unwrap());
    // Generated: passed on as it is.
    assert!(generated.is_loaded());
    assert_eq!(loaded[3].result.as_ref().unwrap().data.levels, [vec![255; 4]]);

    // Released: when the last reference goes, on the next step.
    assert_eq!(released.drain().map(|r| r.key).collect::<Vec<_>>(), [gone_key]);
    let a_key = a.key();
    drop(a);
    engine.step_all();
    let released: Vec<_> = released.drain().collect();
    assert_eq!(released.iter().map(|r| (r.key, &*r.path)).collect::<Vec<_>>(), [(a_key, "art/a.png")]);
    assert!(!registry.is_alive::<Texture>(a_key));
}

#[test]
fn a_function_written_in_wgsl_is_read_and_changing_it_rebuilds_what_calls_it() {
    let root = scratch("wgsl_function");
    let (content, out) = (root.join("content"), root.join("out"));
    let glow = |k: &str| format!("fn glow(a: vec3<f32>) -> vec3<f32> {{ return a * {k}; }}\n");
    write(&content.join("functions/glow.wgsl"), &glow("0.5"));
    write(
        &content.join("lib.gen.toml"),
        "[generators.a.nodes]\ng = { op = \"functions/glow\", a = \"world_normal\" }\n\n[generators.a.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\ncolor = \"g\"\n",
    );
    let first = run(&content, &out);
    assert!(first.failed.is_empty() && first.warnings.is_empty(), "{first:?}");
    assert_eq!(first.compiled.len(), 1, "the function itself builds nothing: {first:?}");
    assert!(run(&content, &out).compiled.is_empty(), "nothing changed");
    write(&content.join("functions/glow.wgsl"), &glow("0.25"));
    assert_eq!(run(&content, &out).compiled.len(), 1, "what it's called by is built again");
    write(&content.join("functions/glow.wgsl"), &glow("b"));
    let broken = run(&content, &out);
    assert!(format!("{:?}", broken.failed).contains("line 1: "), "{broken:?}");
    write(&content.join("functions/glow.function.toml"), "");
    assert!(format!("{:?}", run(&content, &out).failed).contains("rename one"), "two files of one path");
}

#[test]
fn a_function_written_in_rust_is_read_and_changing_it_rebuilds_what_calls_it() {
    let root = scratch("rust_function");
    let (content, out) = (root.join("content"), root.join("out"));
    let half = |k: &str| format!("fn half(a: f32) -> f32 {{\n    a * {k}\n}}\n");
    write(&content.join("functions/half.rs"), &half("0.5"));
    write(
        &content.join("lib.gen.toml"),
        "[generators.a]\nsize = 4\n[generators.a.nodes]\nh = { op = \"functions/half\", a = \"uv.x\" }\n\n[generators.a.outputs.gradient]\nvalue = { op = \"vec3\", x = \"h\", y = 0.0, z = 0.0 }\n",
    );
    let first = run(&content, &out);
    assert!(first.failed.is_empty() && first.warnings.is_empty(), "{first:?}");
    assert_eq!(first.compiled.len(), 1, "the function itself builds nothing: {first:?}");
    assert!(run(&content, &out).compiled.is_empty(), "nothing changed");
    write(&content.join("functions/half.rs"), &half("0.25"));
    assert_eq!(run(&content, &out).compiled.len(), 1, "what it's called by is built again");
    write(&content.join("functions/half.rs"), &half("b"));
    assert!(format!("{:?}", run(&content, &out).failed).contains("line 2: no `b`"));
}

#[test]
fn kinds_made_in_code_pass_through_the_content_workstream() {
    let (_, out) = project("made_in_code");
    let registry = Registry::new();
    let mut engine = Engine::new();
    let root = Content::new(&out, Importers::builtin()).with_registry(registry.clone());
    engine.add(runtime::WORKSTREAM, Workstream::build(root).unwrap());
    let meshes = ContentPort::<Mesh>::from_engine(&engine).expect("a mesh loader");
    ContentPort::<Material>::from_engine(&engine).expect("a material loader");
    let loaded = engine.listen_tag(Mesh::LOADED, Delivery::Queue(8)).unwrap();
    let released = engine.listen_tag(Mesh::RELEASE, Delivery::Queue(8)).unwrap();

    let cube = Mesh::insert(&registry, &meshes, "gen:cube", MeshData::cube(1.0));
    let file = registry.load(&meshes, "meshes/a.obj");
    engine.step_all();
    let loaded: Vec<_> = loaded.drain().collect();
    assert_eq!(loaded.len(), 2);
    assert!(loaded[0].result.is_ok());
    assert!(file.is_failed(), "no such file: {:?}", file.error());

    let key = cube.key();
    drop(cube);
    engine.step_all();
    assert_eq!(released.drain().map(|r| r.key).collect::<Vec<_>>(), [key]);
}

#[test]
fn the_build_shows_up_in_vscode_like_an_engine() {
    use std::io::BufRead;

    use okami_content::Inspect;
    use okami_vscode::protocol::ClientMessage;

    let (content, out) = project("vscode");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let inspect = Inspect { address: listener.local_addr().unwrap().to_string(), app: "Show · content".into() };
    let host = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        let mut lines = std::io::BufReader::new(stream).lines();
        let mut next = || serde_json::from_str::<ClientMessage>(&lines.next().unwrap().unwrap()).unwrap();
        (next(), next())
    });
    let options = BuildOptions { vscode: Some(inspect), ..Default::default() };
    let report = build(&content, &out, &Importers::builtin(), &options).unwrap();
    assert_eq!(report.compiled.len(), 4);

    // Sent before build() returned (it waits for that).
    let (hello, snapshot) = host.join().unwrap();
    let ClientMessage::Hello { app, .. } = hello else { panic!("{hello:?}") };
    assert_eq!(app, "Show · content");
    let ClientMessage::Snapshot { engine } = snapshot else { panic!("{snapshot:?}") };
    let labels: Vec<&str> = engine.workstreams.iter().map(|w| w.label.as_str()).collect();
    assert_eq!(labels, ["vscode-writer", "vscode-reader", okami_content::BUILD_WORKSTREAM]);
    let ws = &engine.workstreams[2];
    let labels: Vec<&str> = ws.blocks.iter().map(|b| b.label.as_str()).collect();
    for block in ["@defaults/texture", "textures.toml", "art/b.png.toml", "art/deep/c.jpg"] {
        assert!(labels.contains(&block), "{block} missing from {labels:?}");
    }
    // The links are the parameter chain: one per block with an upstream.
    assert_eq!(ws.links.len(), ws.blocks.len() - 2, "all but the root and the defaults have a parent");
}

#[test]
fn generators_build_materials_and_meshes_and_load_what_they_name() {
    let root = scratch("materials");
    let content = root.join("content");
    let out = root.join("out");
    write(
        &content.join("things.gen.toml"),
        "[generators.red.parameters]\ntint = { type = \"vec3\", default = [1.0, 0.0, 0.0] }\n\
         [generators.red.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\ncolor = \"tint\"\n\
         [generators.crate.outputs.mesh]\nvalue = { op = \"cube\", size = 0.5 }\n",
    );
    write(
        &content.join("bad.gen.toml"),
        "[generators.bad.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\nblend = \"glow\"\ncolor = [1.0, 0.0, 0.0]\n",
    );
    let ball = "[generators.ball.outputs.mesh]\nvalue = { op = \"sphere\", radius = 0.5 }\n";
    write(&content.join("ball.mesh.toml"), ball);
    write(&content.join("odd.material.toml"), ball);

    // An effect, and what it's drawn with: not told to be a `.gen.toml`.
    write(
        &content.join("fizz.particles.toml"),
        "[generators.fizz.outputs.particles]\nop = \"particles\"\nmaterial = \"material\"\n\
         [generators.fizz.outputs.material]\nop = \"material\"\ndomain = \"sprite\"\ncolor = [0.0, 1.0, 1.0]\n",
    );

    let report = run(&content, &out);
    assert_eq!(report.compiled, ["ball.mesh.toml", "fizz.particles.toml", "odd.material.toml", "things.gen.toml"]);
    assert_eq!(report.failed.len(), 1, "bad.gen.toml: {:?}", report.failed);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(report.warnings[0].contains("odd.material.toml: named a material's, yet `mesh` is a mesh"), "{:?}", report.warnings);
    // `<name>.gen.toml` compiles to `<name>.gen`: a part per output.
    assert!(out.join("things.gen").is_file());
    let mut written = report.shared_written.clone();
    written.iter_mut().for_each(|w| *w = w.split('/').next().unwrap().to_owned());
    written.dedup();
    assert_eq!(written, ["@materials", "@meshes", "@particles", "@shaders"], "{:?}", report.shared_written);

    let registry = Registry::new();
    let mut engine = Engine::new();
    let root = Content::new(&out, Importers::builtin()).with_registry(registry.clone());
    engine.add(runtime::WORKSTREAM, Workstream::build(root).unwrap());
    let materials = ContentPort::<Material>::from_engine(&engine).unwrap();
    let meshes = ContentPort::<Mesh>::from_engine(&engine).unwrap();
    let shaders_loaded = engine.listen_tag(Shader::LOADED, Delivery::Queue(8)).unwrap();

    let red = registry.load(&materials, "things.gen.toml#red.material");
    // Making one asset, a file is it.
    let ball = registry.load(&meshes, "ball.mesh.toml");
    let fizz = registry.load(&ContentPort::<okami_asset::ParticleSystem>::from_engine(&engine).unwrap(), "fizz.particles.toml");
    let crate_mesh = registry.load(&meshes, "things.gen.toml#crate.mesh");
    engine.step_all();
    engine.step_all(); // the shader, requested while the material loaded, may wait a step
    engine.step_all(); // and the effect's, whose material was itself requested by it
    let material = red.get().unwrap_or_else(|| panic!("{:?}", red.error()));
    assert!(material.shader.is_loaded(), "its shader was loaded by the content workstream");
    assert_eq!(fizz.get().unwrap_or_else(|| panic!("{:?}", fizz.error())).rate, 20.0);
    let shaders: Vec<_> = report.shared_written.iter().filter(|w| w.starts_with("@shaders/")).cloned().collect();
    assert_eq!(shaders_loaded.drain().map(|l| format!("{}.shader", l.path)).collect::<Vec<_>>(), shaders);
    assert_eq!(crate_mesh.get().unwrap().indices, 36);
    assert!(ball.get().unwrap_or_else(|| panic!("{:?}", ball.error())).indices > 36);
}

/// An effect's inspection has its functions, and those it could have instead.
#[test]
fn an_effect_is_inspected_with_the_functions_there_are() {
    let (content, out) = project("effect-functions");
    let update = "fn drift(p: Particle, dt: f32, push: f32) -> Particle {\n    var q = p;\n    q.position.y += push * dt;\n    return q;\n}\n";
    write(&content.join("fx/drift.wgsl"), update);
    write(&content.join("fx/dot.wgsl"), "fn dot_of(at: vec2<f32>) -> f32 { return at.x; }\n");
    let effect = "[generators.fizz.outputs.particles]\nop = \"particles\"\nmaterial = \"a.material.toml\"\nupdate = \"fx/drift\"\n\
                  [generators.fizz.parameters]\npush = { type = \"f32\", default = 1.0 }\n";
    write(&content.join("fizz.particles.toml"), effect);
    let inspect = || okami_content::inspect_generator(&content, &out, "fizz.particles.toml");
    let found = inspect();
    let used = found.effect.expect("an effect");
    assert_eq!((used.start.as_str(), used.update.as_str()), ("engine:particles/start", "fx/drift"));
    let paths: Vec<_> = found.functions.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["engine:particles/start", "engine:particles/update", "engine:particles/over_life", "fx/drift"], "not the dot");
    let drift = &found.functions[3];
    assert_eq!(drift.code.as_deref(), Some(update));
    assert!(drift.variables.iter().any(|v| &update[v.start..v.end] == "push"));
    assert_eq!(okami_protocol::material::SEEN_RANGE, okami_asset::graph::SEEN_RANGE);
    // Its own, broken: there still, saying why.
    write(&content.join("fx/drift.wgsl"), "nonsense");
    let found = inspect();
    assert!(found.functions.iter().any(|f| f.path == "fx/drift" && f.error.is_some() && f.code.is_some()));
}

#[test]
fn scenes_build_and_load_the_scenes_they_nest() {
    use okami_ecs::{Name, PrefabInstance, Prefab};

    let root = scratch("scenes");
    let content = root.join("content");
    let out = root.join("out");
    write(&content.join("scenes/tree.scene.toml"), "[[entity]]\nname = \"trunk\"\n");
    write(
        &content.join("scenes/main.scene.toml"),
        "[[entity]]\nname = \"ground\"\n[entity.Transform]\ntranslation = [0.0, -1.0, 0.0]\n\
         [[entity]]\nname = \"tree\"\nparent = \"ground\"\n[entity.PrefabInstance]\nprefab = \"scenes/tree.scene.toml\"\n",
    );
    write(&content.join("scenes/broken.scene.toml"), "[[entity]]\nparent = \"nobody\"\n");
    // Scenes naming each other: they wait for each other, so go out together.
    write(&content.join("scenes/ping.scene.toml"), "[[entity]]\n[entity.PrefabInstance]\nprefab = \"scenes/pong.scene.toml\"\n");
    write(&content.join("scenes/pong.scene.toml"), "[[entity]]\n[entity.PrefabInstance]\nprefab = \"scenes/ping.scene.toml\"\n");
    let report = run(&content, &out);
    assert_eq!(
        report.compiled,
        ["scenes/main.scene.toml", "scenes/ping.scene.toml", "scenes/pong.scene.toml", "scenes/tree.scene.toml"]
    );
    assert_eq!(report.failed.len(), 1, "{:?}", report.failed);

    let registry = Registry::new();
    let mut engine = Engine::new();
    let root = Content::new(&out, Importers::builtin()).with_registry(registry.clone());
    engine.add(runtime::WORKSTREAM, Workstream::build(root).unwrap());
    let scenes = ContentPort::<Prefab>::from_engine(&engine).expect("a scene loader");
    let loaded = engine.listen_tag(Prefab::LOADED, Delivery::Queue(8)).unwrap();

    let main = registry.load(&scenes, "scenes/main.scene.toml");
    engine.step_all();
    assert!(!main.is_loaded(), "waiting for the scene it names, requested while it loaded");
    assert_eq!(loaded.drain().count(), 0);
    engine.step_all();
    assert_eq!(main.get().unwrap().find("tree"), Some(1));
    let messages: Vec<_> = loaded.drain().collect();
    let paths: Vec<&str> = messages.iter().map(|l| &*l.path).collect();
    assert_eq!(paths, ["scenes/tree.scene.toml", "scenes/main.scene.toml"], "what's named goes first");
    let data = &messages[1].result.as_ref().unwrap().data;
    let tree = data.entities().nth(1).unwrap();
    assert_eq!(data.get::<Name>(tree), Some(&Name::new("tree")));
    let nested = &data.get::<PrefabInstance>(tree).unwrap().prefab;
    assert_eq!(nested.path(), "scenes/tree.scene.toml");
    assert!(nested.is_loaded(), "held by the scene's data");

    let ping = registry.load(&scenes, "scenes/ping.scene.toml");
    engine.step_all();
    engine.step_all();
    assert!(ping.is_loaded(), "a cycle doesn't wait for itself");
    let paths: Vec<_> = loaded.drain().map(|l| l.path).collect();
    assert_eq!(paths.len(), 2, "{paths:?}");
}

/// A component holding an asset, as draws do.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Model {
    #[allow(dead_code)]
    mesh: okami_asset::Resource<Mesh>,
}
impl okami_ecs::Component for Model {}

#[test]
fn a_scene_is_sent_once_the_assets_it_names_have_settled() {
    use okami_ecs::{ComponentRegistry, Prefab};

    let _ = ComponentRegistry::global().write().unwrap().add::<Model>("Model");
    let root = scratch("scene-waits");
    let content = root.join("content");
    let out = root.join("out");
    // Its meshes are its own generators' outputs, named `#..`.
    let scene = "[[entity]]\n[entity.Model]\nmesh = \"#box.mesh\"\n\
                 [[entity]]\n[entity.Model]\nmesh = \"#missing.mesh\"\n\n\
                 [generators.box.outputs.mesh]\nvalue = { op = \"cube\", size = 1.0 }\n";
    write(&content.join("scenes/room.scene.toml"), scene);
    let report = run(&content, &out);
    assert!(report.failed.is_empty(), "{report:?}");
    // Built twice: its entities, its generators.
    assert_eq!(report.compiled, ["scenes/room.scene.toml", "scenes/room.scene.toml (generator)"]);
    assert!(out.join("scenes/room.scene").is_file() && out.join("scenes/room.scene.toml.gen").is_file());
    // Moving an entity builds the entities only; changing a generator, the generators only.
    write(&content.join("scenes/room.scene.toml"), &scene.replace("[[entity]]\n[entity.Model]\nmesh = \"#missing", "[[entity]]\nname = \"b\"\n[entity.Model]\nmesh = \"#missing"));
    assert_eq!(run(&content, &out).compiled, ["scenes/room.scene.toml"]);
    write(&content.join("scenes/room.scene.toml"), &scene.replace("size = 1.0", "size = 1.5"));
    let rebuilt = run(&content, &out).compiled;
    assert!(rebuilt.contains(&"scenes/room.scene.toml (generator)".to_owned()), "{rebuilt:?}");
    write(&content.join("scenes/room.scene.toml"), scene);
    run(&content, &out);

    let registry = Registry::new();
    let mut engine = Engine::new();
    let root = Content::new(&out, Importers::builtin()).with_registry(registry.clone());
    engine.add(runtime::WORKSTREAM, Workstream::build(root).unwrap());
    let scenes = ContentPort::<Prefab>::from_engine(&engine).unwrap();
    let scene_mail = engine.listen_tag(Prefab::LOADED, Delivery::Queue(8)).unwrap();
    let mesh_mail = engine.listen_tag(Mesh::LOADED, Delivery::Queue(8)).unwrap();

    let room = registry.load(&scenes, "scenes/room.scene.toml");
    let mut steps = 0;
    while !room.is_loaded() {
        assert_eq!(scene_mail.drain().count(), 0, "nothing sent while a mesh it names is pending");
        engine.step_all();
        steps += 1;
        assert!(steps < 5, "the scene never went out");
    }
    // By the time the scene is settled, both meshes' mail is out (one
    // loaded, one failed: failures don't hold a scene back).
    let meshes: Vec<_> = mesh_mail.drain().map(|l| (l.path, l.result.is_ok())).collect();
    assert_eq!(meshes.len(), 2, "{meshes:?}");
    assert!(meshes.iter().any(|(p, ok)| &**p == "scenes/room.scene.toml#box.mesh" && *ok));
    assert!(meshes.iter().any(|(p, ok)| &**p == "scenes/room.scene.toml#missing.mesh" && !*ok));
    assert_eq!(scene_mail.drain().count(), 1);
}

/// A generator file of one generator, `name`, making a material that uses
/// a function of the project's own.
fn graph_material(name: &str, tint: &str, function: &str, input: &str) -> String {
    format!(
        "[generators.{name}.parameters]\n\
         tint = {{ type = \"vec3\", default = {tint} }}\n\
         [generators.{name}.outputs.material]\n\
         op = \"material\"\n\
         domain = \"mesh\"\n\
         color = {{ op = \"{function}\", {input} = \"tint\" }}\n"
    )
}

fn glow(scale: f32) -> String {
    format!("[inputs]\nx = {{ type = \"vec3\" }}\n[outputs]\ny = \"vec3\"\n[output]\ny = {{ op = \"mul\", a = \"x\", b = {scale:?} }}\n")
}

/// The files in `out`'s generated folder `folder` (`@shaders`), sorted.
fn generated(out: &Path, folder: &str) -> Vec<String> {
    let mut files: Vec<String> = std::fs::read_dir(out.join(folder))
        .map(|dir| dir.map(|e| format!("{folder}/{}", e.unwrap().file_name().to_string_lossy())).collect())
        .unwrap_or_default();
    files.sort();
    files
}

/// The `@shaders/...` files in `out`, sorted.
fn registry(out: &Path) -> Vec<String> {
    generated(out, "@shaders")
}

/// Those of `paths` that are shaders.
fn shaders(paths: &[String]) -> Vec<String> {
    paths.iter().filter(|p| p.starts_with("@shaders/")).cloned().collect()
}

/// The shared file `source`'s part `part` was built into.
fn built(out: &Path, source: &str, part: &str) -> String {
    let own = std::fs::read(out.join(source.replace(".gen.toml", ".gen"))).unwrap();
    okami_asset::import::redirect(&own, Some(part)).unwrap().unwrap()
}

#[test]
fn materials_computing_the_same_thing_share_one_shader() {
    let root = scratch("registry");
    let content = root.join("content");
    let out = root.join("out");
    write(&content.join("functions/glow.function.toml"), &glow(2.0));
    write(&content.join("materials/red.gen.toml"), &graph_material("red", "[1.0, 0.0, 0.0]", "functions/glow", "x"));
    write(&content.join("materials/blue.gen.toml"), &graph_material("blue", "[0.0, 0.0, 1.0]", "functions/glow", "x"));

    let report = run(&content, &out);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(report.warnings.is_empty(), "a function file isn't a stray setting: {:?}", report.warnings);
    let shaders_now = registry(&out);
    assert_eq!(shaders_now.len(), 1, "one shader for both: {shaders_now:?}");
    assert_eq!(shaders(&report.shared_written), shaders_now);
    let red = std::fs::read_to_string(out.join(built(&out, "materials/red.gen.toml", "red.material"))).unwrap();
    let name = shaders_now[0].strip_suffix(".shader").unwrap();
    assert!(red.contains(&format!("shader = \"{name}\"")), "{red}");

    // Nothing changed: nothing compiled, nothing written.
    let again = run(&content, &out);
    assert!(again.compiled.is_empty() && again.shared_written.is_empty(), "{again:?}");

    // Only a value changed: the material is rebuilt, its shader isn't.
    write(&content.join("materials/red.gen.toml"), &graph_material("red", "[0.9, 0.1, 0.0]", "functions/glow", "x"));
    let value = run(&content, &out);
    assert_eq!(value.compiled, ["materials/red.gen.toml"]);
    assert!(shaders(&value.shared_written).is_empty() && shaders(&value.shared_removed).is_empty(), "{value:?}");
    assert_eq!(value.shared_removed.len(), 1, "the old material file: {value:?}");
    assert_eq!(registry(&out), shaders_now);

    // The materials load, and so does the shader they name.
    let registry_ = Registry::new();
    let mut engine = Engine::new();
    let root = Content::new(&out, Importers::builtin()).with_registry(registry_.clone());
    engine.add(runtime::WORKSTREAM, Workstream::build(root).unwrap());
    let materials = ContentPort::<Material>::from_engine(&engine).unwrap();
    let red = registry_.load(&materials, "materials/red.gen.toml#red.material");
    engine.step_all();
    engine.step_all();
    let material = red.get().expect("the material");
    assert!(material.shader.is_loaded(), "{:?}", material.shader.state());
}

#[test]
fn changing_a_function_rebuilds_the_generators_that_read_it() {
    let root = scratch("dependencies");
    let content = root.join("content");
    let out = root.join("out");
    write(&content.join("functions/glow.function.toml"), &glow(2.0));
    write(&content.join("materials/red.gen.toml"), &graph_material("red", "[1.0, 0.0, 0.0]", "functions/glow", "x"));
    write(&content.join("plain.gen.toml"), &graph_material("plain", "[1.0, 1.0, 1.0]", "engine:functions/srgb_to_linear", "color"));
    run(&content, &out);
    let before = registry(&out);
    assert_eq!(before.len(), 2);

    write(&content.join("functions/glow.function.toml"), &glow(3.0));
    let report = run(&content, &out);
    assert_eq!(report.compiled, ["materials/red.gen.toml"], "only the file that read it");
    assert_eq!(shaders(&report.shared_written).len(), 1);
    let removed = shaders(&report.shared_removed);
    assert_eq!(removed.len(), 1, "the old shader, named by nothing now");
    assert!(before.contains(&removed[0]));
    assert_eq!(registry(&out).len(), 2);

    // A deleted shader is rebuilt.
    std::fs::remove_file(out.join(&shaders(&report.shared_written)[0])).unwrap();
    assert_eq!(run(&content, &out).compiled, ["materials/red.gen.toml"]);

    // The function gone: the file fails, and keeps its shader until it
    // builds again.
    std::fs::remove_file(content.join("functions/glow.function.toml")).unwrap();
    let report = run(&content, &out);
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert!(report.failed[0].1.contains("no function at `functions/glow`"), "{:?}", report.failed);
    assert!(report.shared_removed.is_empty());
    assert_eq!(registry(&out).len(), 2);
}

#[test]
fn a_shader_is_deleted_once_no_material_names_it() {
    let root = scratch("registry-gc");
    let content = root.join("content");
    let out = root.join("out");
    let text = graph_material("same", "[1.0, 0.0, 0.0]", "engine:functions/srgb_to_linear", "color");
    write(&content.join("a.gen.toml"), &text);
    write(&content.join("b.gen.toml"), &text);
    run(&content, &out);
    assert_eq!(registry(&out).len(), 1);

    std::fs::remove_file(content.join("a.gen.toml")).unwrap();
    let report = run(&content, &out);
    assert_eq!(report.removed, ["a.gen.toml"]);
    assert!(report.shared_removed.is_empty(), "b still names them");
    assert_eq!(registry(&out).len(), 1);

    std::fs::remove_file(content.join("b.gen.toml")).unwrap();
    let report = run(&content, &out);
    assert_eq!(shaders(&report.shared_removed).len(), 1);
    assert!(registry(&out).is_empty() && generated(&out, "@materials").is_empty());
}

#[test]
fn a_source_cant_be_named_like_a_generated_file() {
    let root = scratch("at-names");
    let content = root.join("content");
    write(&content.join("@shaders/x.gen.toml"), "");
    let err = build(&content, &root.join("out"), &Importers::builtin(), &BuildOptions::default()).unwrap_err();
    assert!(err.to_string().contains("kept for generated files"), "{err}");
}

/// A generator file of generator `name`: a `checker` texture of `cells`
/// squares, `size` texels across.
fn checker_texture(name: &str, cells: f32, size: u32) -> String {
    format!(
        "[generators.{name}]\nsize = {size}\nmips = false\n[generators.{name}.nodes]\nboard = {{ op = \"engine:functions/checker\", cells = [{cells:.1}, {cells:.1}] }}\n[generators.{name}.outputs.color]\nvalue = {{ op = \"vec3\", x = \"board.value\", y = \"board.value\", z = \"board.value\" }}\n"
    )
}

/// The `@textures/...` files in `out`, sorted.
fn baked(out: &Path) -> Vec<String> {
    generated(out, "@textures")
}

#[test]
fn textures_bake_once_per_texture_and_load_like_pictures() {
    let root = scratch("texture-graphs");
    let content = root.join("content");
    let out = root.join("out");
    write(&content.join("textures/board.gen.toml"), &checker_texture("board", 2.0, 8));
    write(&content.join("other/same.gen.toml"), &checker_texture("same", 2.0, 8));
    write(&content.join("textures/fine.gen.toml"), &checker_texture("fine", 4.0, 8));
    write(
        &content.join("floor.gen.toml"),
        "[generators.floor.parameters]\nimage = { type = \"texture\", default = \"textures/board.gen.toml#board.color\" }\n[generators.floor.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\ncolor = { op = \"sample\", texture = \"image\", uv = \"uv\" }\n",
    );

    let report = run(&content, &out);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let textures = baked(&out);
    assert_eq!(textures.len(), 2, "board and same compute the same texture: {textures:?}");
    assert!(report.shared_written.iter().filter(|w| w.starts_with("@textures/")).count() == 2, "{report:?}");

    // Loaded by its part, through the redirect: the checker's texels.
    let (width, height, mips, srgb, first) = texture(&out, "textures/board.gen.toml#board.color");
    assert_eq!((width, height, mips, srgb, first), (8, 8, 1, true, 0), "the top-left square is black");
    let (_, data) = load::<TextureImporter>(&out, "other/same.gen.toml#same.color", &Default::default()).unwrap();
    assert_eq!(data.levels[0][4 * 4], 255, "the next square across is white");

    // Nothing changed: nothing baked again. A file deleted: its texture
    // stays while another names it.
    let again = run(&content, &out);
    assert!(again.compiled.is_empty() && again.shared_written.is_empty(), "{again:?}");
    std::fs::remove_file(content.join("other/same.gen.toml")).unwrap();
    assert!(run(&content, &out).shared_removed.is_empty());
    std::fs::remove_file(content.join("textures/fine.gen.toml")).unwrap();
    assert_eq!(run(&content, &out).shared_removed.len(), 1, "fine's texture, named by nothing now");
    assert_eq!(baked(&out).len(), 1);

    // A material in another file samples it, loaded by the content workstream.
    let registry = Registry::new();
    let mut engine = Engine::new();
    let root = Content::new(&out, Importers::builtin()).with_registry(registry.clone());
    engine.add(runtime::WORKSTREAM, Workstream::build(root).unwrap());
    let materials = ContentPort::<Material>::from_engine(&engine).unwrap();
    let floor = registry.load(&materials, "floor.gen.toml#floor.material");
    engine.step_all();
    engine.step_all();
    let material = floor.get().expect("the material");
    let image = material.textures[0].as_ref().expect("its texture");
    assert!(image.is_loaded(), "{:?}", image.state());
    assert_eq!(image.get().unwrap().width, 8);
}

#[test]
fn each_texture_output_is_a_texture_of_its_own_and_a_material_beside_it_binds_one() {
    let root = scratch("texture-graph-outputs");
    let content = root.join("content");
    let out = root.join("out");
    write(
        &content.join("textures/rock.gen.toml"),
        "[generators.rock]\nsize = 8\nmips = false\n[generators.rock.nodes]\nh = { op = \"step\", edge = 0.5, x = \"uv.x\" }\n\
         [generators.rock.outputs.albedo]\nvalue = { op = \"vec3\", x = \"h\", y = \"h\", z = \"h\" }\n\
         [generators.rock.outputs.normal]\nsrgb = false\nvalue = { op = \"height_normal\", height = \"h\", strength = 0.5 }\n\
         [generators.rock.outputs.roughness]\nsrgb = false\nsize = 4\nvalue = \"h\"\n\
         [generators.look.nodes]\nbumps = { op = \"sample\", texture = \"#rock.normal\", uv = \"uv\" }\n\
         [generators.look.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\ncolor = \"bumps.rgb\"\n",
    );
    let report = run(&content, &out);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(baked(&out).len(), 3, "a texture per output");

    let (width, _, _, srgb, _) = texture(&out, "textures/rock.gen.toml#rock.roughness");
    assert_eq!((width, srgb), (4, false));
    let (_, _, _, srgb, _) = texture(&out, "textures/rock.gen.toml#rock.albedo");
    assert!(srgb);
    let err = load::<TextureImporter>(&out, "textures/rock.gen.toml", &Default::default()).err().unwrap();
    assert!(err.to_string().contains("name one"), "{err}");

    // The material binds the baked normal, loaded by the content workstream.
    let registry = Registry::new();
    let mut engine = Engine::new();
    let root = Content::new(&out, Importers::builtin()).with_registry(registry.clone());
    engine.add(runtime::WORKSTREAM, Workstream::build(root).unwrap());
    let materials = ContentPort::<Material>::from_engine(&engine).unwrap();
    let look = registry.load(&materials, "textures/rock.gen.toml#look.material");
    engine.step_all();
    engine.step_all();
    let material = look.get().unwrap_or_else(|| panic!("{:?}", look.error()));
    let image = material.textures[0].as_ref().expect("its texture");
    assert!(image.is_loaded(), "{:?}", image.state());
    assert!(image.path().starts_with("@textures/"), "{}", image.path());
    assert_eq!(image.get().unwrap().format, okami_asset::TextureFormat::Rgba8Unorm, "the normal map: data");
}

#[test]
fn a_generator_reading_a_picture_is_rebuilt_when_it_changes() {
    let root = scratch("texture-graph-picture");
    let content = root.join("content");
    let out = root.join("out");
    png(&content.join("textures/photo.png"), 4, 4, 40);
    write(
        &content.join("textures/blurred.gen.toml"),
        "[generators.blurred]\nsize = 8\nmips = false\n[generators.blurred.parameters]\nphoto = { type = \"texture\", default = \"textures/photo.png\" }\n[generators.blurred.nodes]\nread = { op = \"sample\", texture = \"photo\", uv = \"uv\" }\nsoft = { op = \"blur\", x = \"read\", radius = 0.1 }\n[generators.blurred.outputs.color]\nvalue = \"soft\"\n",
    );
    let report = run(&content, &out);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let (width, _, _, _, red) = texture(&out, "textures/blurred.gen.toml#blurred.color");
    assert_eq!(width, 8, "the output's size, not the picture's");
    assert!(red.abs_diff(40) <= 1, "a flat picture blurred is itself: {red}");
    let before = baked(&out);

    png(&content.join("textures/photo.png"), 4, 4, 200);
    let report = run(&content, &out);
    assert!(report.compiled.contains(&"textures/blurred.gen.toml".to_owned()), "it read the picture: {report:?}");
    assert_ne!(baked(&out), before, "another texture");
    assert!(texture(&out, "textures/blurred.gen.toml#blurred.color").4.abs_diff(200) <= 1);
}

/// A generator makes a scene from what's drawn in another (scene-generators.md
/// §2.2), again when that changes.
#[test]
fn a_generator_reading_a_scene_is_rebuilt_when_it_changes() {
    let root = scratch("scene-input");
    let content = root.join("content");
    let out = root.join("out");
    let drawn = |to: f32| {
        write(
            &content.join("scenes/drawn.scene.toml"),
            &format!("[[entity]]\nname = \"line\"\n[entity.Transform]\n[entity.Points]\npositions = [[0, 0, 0], [{to:?}, 0, 0]]\n[entity.EdgeTopology]\nedges = [[0, 1]]\n"),
        );
    };
    drawn(4.0);
    write(
        &content.join("fence.gen.toml"),
        "[generators.fence.nodes]\nline = { op = \"lines\", scene = { op = \"scene\", path = \"scenes/drawn.scene.toml\", entity = \"line\" } }\npost = { op = \"entity\", name = \"post\", components = { Transform = {} } }\n[generators.fence.outputs]\nposts = { op = \"on_points\", prefab = \"post\", lines = { op = \"resample\", lines = \"line\", spacing = 1.0 } }\n",
    );
    // How many posts are in the scenes made (each an entity where it stands, and the post under it).
    let posts = |out: &Path| -> Vec<usize> {
        let made = std::fs::read_dir(out.join("@prefabs")).unwrap();
        let mut counts: Vec<usize> = made.filter_map(|f| std::fs::read_to_string(f.unwrap().path()).ok()).map(|text| text.matches("name = \"post").count() / 2).collect();
        counts.sort_unstable();
        counts
    };
    let report = run(&content, &out);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(posts(&out), [5]);

    drawn(7.0);
    let report = run(&content, &out);
    assert!(report.compiled.contains(&"fence.gen.toml".to_owned()), "it read the scene: {report:?}");
    assert!(posts(&out).contains(&8), "{:?}", posts(&out));
    let report = run(&content, &out);
    assert!(!report.compiled.contains(&"fence.gen.toml".to_owned()), "nothing changed: {report:?}");
}

/// A project packed, written, read back and run without its folder: its
/// config and its content are the ones on disk.
#[test]
fn a_bundled_project_has_its_config_and_its_content() {
    let (content, out) = project("bundle");
    let root = content.parent().unwrap();
    write(&root.join("okami.toml"), "[project]\nname = \"packed\"\n");
    write(&root.join("config/engine.toml"), "[engine]\nmodules = [\"content\"]\n");
    run(&content, &out);
    write(&out.join("@thumbnails/index.json"), "{}");
    let on_disk = Project::load(root).unwrap();

    let bytes = bundle(&on_disk, &out).unwrap().to_bytes().unwrap();
    let bundle = Bundle::from_bytes(bytes).unwrap();
    assert!(bundle.names().all(|n| !n.contains("@thumbnails") && !n.ends_with(MANIFEST)), "{bundle:?}");
    let (disk_texture, disk_data) = load::<TextureImporter>(&out, "art/a.png", &Default::default()).unwrap();
    std::fs::remove_dir_all(root).unwrap();

    let packed = Project::from_bundle(bundle).unwrap();
    assert_eq!((packed.name(), packed.engine()), ("packed", on_disk.engine()));
    let files = packed.files().folder(BUNDLED);
    let (texture, data) = load_from::<TextureImporter>(&files, "art/a.png", &Default::default()).unwrap();
    assert_eq!((texture.width, texture.height), (disk_texture.width, disk_texture.height));
    assert_eq!(data.levels, disk_data.levels);
    let missing = load_from::<TextureImporter>(&files, "art/none.png", &Default::default()).err().unwrap();
    assert!(missing.to_string().contains("content/art/none.png.ktx2"), "{missing}");
}
