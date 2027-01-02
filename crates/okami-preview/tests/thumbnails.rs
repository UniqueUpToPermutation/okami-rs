//! Thumbnails of a built example project (a GPU adapter is needed, as for
//! the golden tests): every asset gets one, the scene drawn with the
//! engine's components only, and a second run draws nothing again; a
//! scene made of a prefab is drawn with the prefab's entities, and a glTF
//! file as its scene.

use std::path::{Path, PathBuf};

use okami_content::{BuildOptions, Importers, build};
use okami_preview::thumbnails::{FOLDER, SIZE, read_index, run};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("okami-thumbnails-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn content(project: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../okami-examples/projects").join(project).join("content")
}

#[test]
fn every_asset_gets_a_thumbnail_once() {
    let content = content("static_mesh");
    let out = scratch("static_mesh");
    build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();

    let first = run(&content, &out).unwrap();
    assert!(first.failed.is_empty(), "{:?}", first.failed);
    let index = read_index(&out);
    let kinds: Vec<(&str, &str)> = index.items.iter().map(|(p, i)| (p.as_str(), i.kind.as_str())).collect();
    for expected in [
        ("scenes/main.scene.toml", "scene"),
        ("scenes/main.scene.toml#blob.material", "material"),
        ("scenes/main.scene.toml#sphere.mesh", "mesh"),
        ("textures/rock.texture.toml#rock.albedo", "texture"),
        ("textures/checker.png", "picture"),
    ] {
        assert!(kinds.contains(&expected), "{expected:?} in {kinds:?}");
    }
    for item in index.items.values() {
        let picture = image::open(out.join(FOLDER).join(&item.file)).unwrap();
        assert_eq!((picture.width(), picture.height()), (SIZE, SIZE), "{}", item.file);
    }
    // A mesh is cut out: nothing in the corner, all of it in the middle.
    let mesh = image::open(out.join(FOLDER).join(&index.items["scenes/main.scene.toml#sphere.mesh"].file)).unwrap().to_rgba8();
    assert_eq!((mesh.get_pixel(1, 1)[3], mesh.get_pixel(SIZE / 2, SIZE / 2)[3]), (0, 255));
    // The scene is drawn (its blob, in the middle), not just its background.
    let scene = image::open(out.join(FOLDER).join(&index.items["scenes/main.scene.toml"].file)).unwrap().to_rgba8();
    assert!(drawn_in_middle(&scene), "the blob is drawn");

    let again = run(&content, &out).unwrap();
    assert!(again.drawn.is_empty(), "nothing changed: {:?}", again.drawn);
    assert_eq!((again.kept, again.removed), (index.items.len(), 0));
    let _ = std::fs::remove_dir_all(&out);
}

/// A small mesh fills its picture, in the colour its generator gives it; the same mesh in another is another picture.
#[test]
fn a_mesh_is_drawn_in_its_own_color() {
    let content = scratch("colors");
    let out = scratch("colors_out");
    std::fs::create_dir_all(&content).unwrap();
    let text = "[generators.plants.outputs]\nred = { op = \"sphere\", radius = 0.02 }\nplain = { op = \"sphere\", radius = 0.02 }\n[generators.plants.preview]\nred = [0.8, 0.02, 0.02]\n";
    std::fs::write(content.join("plants.gen.toml"), text).unwrap();
    build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();
    let report = run(&content, &out).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let index = read_index(&out);
    let picture = |part: &str| image::open(out.join(FOLDER).join(&index.items[&format!("plants.gen.toml#plants.{part}")].file)).unwrap().to_rgba8();
    let (red, plain) = (picture("red"), picture("plain"));
    let middle = |p: &image::RgbaImage| p.get_pixel(SIZE / 2, SIZE / 2).0;
    let ([r, g, b, a], [pr, pg, ..]) = (middle(&red), middle(&plain));
    assert!(a == 255 && r > 100 && g < 80 && b < 80, "{:?}", middle(&red));
    assert!(pr.abs_diff(pg) < 30, "{:?}", middle(&plain));
    let covered = red.pixels().filter(|p| p[3] > 128).count();
    assert!(covered > (SIZE * SIZE / 2) as usize, "{covered} pixels: it fills the picture");
}

/// Whether the picture's middle differs from its corner: something is
/// drawn there, not just the background.
fn drawn_in_middle(picture: &image::RgbaImage) -> bool {
    let (middle, corner) = (picture.get_pixel(SIZE / 2, SIZE / 2), picture.get_pixel(2, 2));
    middle.0[..3].iter().zip(&corner.0[..3]).any(|(a, b)| a.abs_diff(*b) > 30)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A scene whose only entity is a `PrefabInstance` (as chess's is, of its glTF
/// file) is drawn with the prefab's entities, not left empty.
#[test]
fn a_prefab_scene_draws_its_prefab() {
    let root = scratch("prefab");
    let content = root.join("content");
    copy_dir(&self::content("static_mesh"), &content);
    std::fs::write(
        content.join("scenes/nested.scene.toml"),
        "[[entity]]\nname = \"placed\"\n[entity.PrefabInstance]\nprefab = \"scenes/main.scene.toml\"\n",
    )
    .unwrap();
    let out = root.join("out");
    build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();

    let report = run(&content, &out).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let index = read_index(&out);
    let nested = image::open(out.join(FOLDER).join(&index.items["scenes/nested.scene.toml"].file)).unwrap().to_rgba8();
    assert!(drawn_in_middle(&nested), "the prefab's entities are drawn");
    let _ = std::fs::remove_dir_all(&root);
}

/// A scene that draws nothing (a game's controller) shows its
/// `EditorIcon`, a game's own components beside it skipped.
#[test]
fn a_scene_of_an_icon_draws_the_icon() {
    let root = scratch("icon");
    let content = root.join("content");
    copy_dir(&self::content("static_mesh"), &content);
    let scene = "[[entity]]\nname = \"controller\"\n[entity.Controller]\nspeed = 1\n[entity.EditorIcon]\nicon = \"circle-filled\"\n";
    std::fs::write(content.join("scenes/controller.scene.toml"), scene).unwrap();
    let out = root.join("out");
    build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();

    let report = run(&content, &out).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let index = read_index(&out);
    let drawn = image::open(out.join(FOLDER).join(&index.items["scenes/controller.scene.toml"].file)).unwrap().to_rgba8();
    assert!(drawn_in_middle(&drawn), "the icon");
    let _ = std::fs::remove_dir_all(&root);
}

/// A glTF file of one red square (its data embedded), 2 units up.
const SQUARE: &str = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
  "nodes":[{"name":"square","mesh":0,"translation":[0,2,0]}],
  "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
  "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,0,0,1],"roughnessFactor":0.5},"doubleSided":true}],
  "accessors":[{"bufferView":0,"componentType":5126,"count":6,"type":"VEC3","min":[-1,-1,0],"max":[1,1,0]}],
  "bufferViews":[{"buffer":0,"byteLength":72}],
  "buffers":[{"byteLength":72,"uri":"data:application/octet-stream;base64,POSITIONS"}]}"#;

/// The square's six corners (two triangles facing +Z), base64.
fn square() -> String {
    let corners: [f32; 18] = [-1., -1., 0., 1., -1., 0., 1., 1., 0., -1., -1., 0., 1., 1., 0., -1., 1., 0.];
    let bytes: Vec<u8> = corners.iter().flat_map(|f| f.to_le_bytes()).collect();
    use base64::Engine;
    SQUARE.replace("POSITIONS", &base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// A glTF file gets a thumbnail of its scene, framed on it (most of the
/// picture is the square, not the background).
#[test]
fn a_gltf_file_is_drawn_as_its_scene() {
    let root = scratch("gltf");
    let content = root.join("content");
    std::fs::create_dir_all(content.join("models")).unwrap();
    std::fs::write(content.join("models/square.gltf"), square()).unwrap();
    let out = root.join("out");
    build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();

    let report = run(&content, &out).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let index = read_index(&out);
    let item = &index.items["models/square.gltf"];
    assert_eq!(item.kind, "scene");
    let picture = image::open(out.join(FOLDER).join(&item.file)).unwrap().to_rgba8();
    let background = *picture.get_pixel(0, 0);
    let covered = picture.pixels().filter(|p| p.0[..3].iter().zip(&background.0[..3]).any(|(a, b)| a.abs_diff(*b) > 30)).count();
    let share = covered as f32 / (SIZE * SIZE) as f32;
    assert!(share > 0.15, "the square covers {:.0}% of the picture", share * 100.0);
    let _ = std::fs::remove_dir_all(&root);
}

/// An effect is drawn in full flow, by its file's path too; so is a scene
/// with an emitter.
#[test]
fn an_effect_is_drawn_playing() {
    let root = scratch("effect");
    let content = root.join("content");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../okami-visual/examples/particles"), &content.join("particles"));
    std::fs::create_dir_all(content.join("scenes")).unwrap();
    let scene = "[[entity]]\nname = \"smoke\"\n[entity.Transform]\n[entity.ParticleEmitter]\nparticles = \"particles/smoke.particles.toml\"\n";
    std::fs::write(content.join("scenes/smoke.scene.toml"), scene).unwrap();
    let out = root.join("out");
    build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();

    let report = run(&content, &out).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let index = read_index(&out);
    let picture = |path: &str| {
        if let Some(to) = std::env::var_os("OKAMI_PREVIEW_OUT") {
            let name = format!("thumbnail_{}.png", path.replace(['/', '.', '#'], "_"));
            std::fs::copy(out.join(FOLDER).join(&index.items[path].file), Path::new(&to).join(name)).unwrap();
        }
        image::open(out.join(FOLDER).join(&index.items[path].file)).unwrap().to_rgba8()
    };
    let effects = ["embers", "fountain", "smoke", "comet", "burst"].map(|e| format!("particles/{e}.particles.toml"));
    for (k, path) in effects.iter().enumerate() {
        assert_eq!(index.items[path].kind, "particles");
        let shown = picture(path);
        let file = std::fs::File::open(out.join(FOLDER).join(&index.items[path].file)).unwrap();
        let decoder = image::codecs::png::PngDecoder::new(std::io::BufReader::new(file)).unwrap();
        assert!(decoder.is_apng().unwrap(), "{path}: it moves");
        let other = picture(&effects[(k + 1) % effects.len()]);
        assert_ne!(shown.as_raw(), other.as_raw(), "{path}: not just the backdrop");
    }
    let scene = picture("scenes/smoke.scene.toml");
    assert!(scene.pixels().any(|p| p.0[..3].iter().any(|c| *c > 60)), "the scene's smoke");
    let _ = std::fs::remove_dir_all(&root);
}
