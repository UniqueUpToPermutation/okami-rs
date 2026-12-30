//! Loading without content: `ContentPort::direct` (source files, their
//! TOML settings, on the caller's thread) and `ContentPort::made_in_code`;
//! and the kinds made in code (meshes, skeletons, materials).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use okami_asset::{
    Asset, BlendMode, ContentPort, Loaded, Material, Mesh, MeshGeometry, ParamValue, Registry, Shader, ShaderData,
    ShaderKind, Skeleton, Texture,
    glam::Vec3,
    import::{LoadContext, MaterialImporter, MeshImporter, ShaderImporter, TextureImporter},
    mesh::{MeshData, SkinnedMeshData},
};

/// A fresh folder for one test, under Cargo's scratch folder for tests.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("direct").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// A port of kind `T` whose `Loaded` messages are kept.
type Inbox<T> = Arc<Mutex<Vec<Loaded<T>>>>;

fn keep<T: Asset>() -> (Inbox<T>, impl Fn(Loaded<T>) + Send + Sync + 'static) {
    let inbox: Inbox<T> = Arc::default();
    let sink = inbox.clone();
    (inbox, move |loaded| sink.lock().unwrap().push(loaded))
}

#[test]
fn missing_files_broken_toml_and_bad_paths_fail() {
    let root = folder("failures");
    write(&root, "broken/textures.toml", "mips = ");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255])).save(root.join("broken/a.png")).unwrap();
    let registry = Registry::new();
    let (inbox, sink) = keep::<Texture>();
    let port = ContentPort::direct::<TextureImporter>(&root, sink);

    let missing = registry.load(&port, "missing.png");
    let broken = registry.load(&port, "broken/a.png");
    let escaping = registry.load(&port, "../a.png");
    assert!(missing.is_failed() && broken.is_failed() && escaping.is_failed());
    assert!(broken.error().unwrap().contains("textures.toml"), "names the file: {:?}", broken.error());
    assert_eq!(inbox.lock().unwrap().len(), 3);
    let generated = registry.load(&port, "@textures/x");
    assert!(generated.error().unwrap().contains("no compile made it"), "{:?}", generated.error());
}

#[test]
fn textures_load_directly_from_their_source() {
    let root = folder("textures");
    let image = image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255]));
    image.save(root.join("red.png")).unwrap();
    write(&root, "red.png.toml", "mips = false");

    let registry = Registry::new();
    let (_, sink) = keep::<Texture>();
    let texture = registry.load(&ContentPort::direct::<TextureImporter>(&root, sink), "red.png");
    let texture = texture.get().expect("loaded on the caller's thread");
    assert_eq!((texture.width, texture.height, texture.mips), (4, 2, 1));
}

#[test]
fn meshes_and_skeletons_are_made_in_code() {
    let registry = Registry::new();
    let (meshes, sink) = keep::<Mesh>();
    let mesh_port = ContentPort::made_in_code(sink);
    let cube = Mesh::insert(&registry, &mesh_port, "gen:cube", MeshData::cube(1.0));
    assert_eq!(cube.get().unwrap().indices, 36);
    let tube = Mesh::insert(&registry, &mesh_port, "gen:tube", SkinnedMeshData::tube(0.2, 2.0, 8, 4, 3));
    assert!(tube.get().unwrap().skinned);
    assert_eq!(meshes.lock().unwrap().len(), 2);

    let from_file = registry.load(&mesh_port, "meshes/a.obj");
    assert!(from_file.error().unwrap().contains("made in code"));

    let (skeletons, sink) = keep::<Skeleton>();
    let skeleton_port = ContentPort::made_in_code(sink);
    let chain = Skeleton::chain(3, 2.0).insert(&registry, &skeleton_port, "gen:chain").unwrap();
    assert_eq!(chain.get().unwrap().joint_count(), 3);
    assert_eq!(skeletons.lock().unwrap()[0].result.as_ref().unwrap().data.inverse_bind.len(), 3);
    let broken = Skeleton { parents: vec![], rest_pose: vec![] };
    assert!(broken.insert(&registry, &skeleton_port, "gen:none").is_err());
}

#[test]
fn a_material_keeps_its_shader_alive() {
    let registry = Registry::new();
    let shader_port = ContentPort::made_in_code(|_| {});
    let (materials, sink) = keep::<Material>();
    let material_port = ContentPort::made_in_code(sink);
    let shader = registry.insert(
        &shader_port,
        "gen:water",
        Shader { kind: ShaderKind::Mesh },
        ShaderData { source: String::new() },
    );

    let water = Material::new(shader)
        .with_blend(BlendMode::Alpha)
        .with_param("tint", Vec3::new(0.2, 0.5, 0.9))
        .with_param("tint", 1.0)
        .insert(&registry, &material_port, "gen:water");
    assert_eq!(water.get().unwrap().defaults, vec![("tint".to_owned(), ParamValue::F32(1.0))], "replaced");
    assert_eq!(materials.lock().unwrap().len(), 1);

    assert!(registry.get::<Shader>("gen:water").is_some(), "held by the material");
    materials.lock().unwrap().clear(); // its `Loaded` holds a copy of the front end, so the shader too
    drop(water);
    assert!(registry.get::<Shader>("gen:water").is_none(), "released with it");
    let released: Vec<_> = registry.take_released::<Shader>().into_iter().map(|r| r.path).collect();
    assert_eq!(released, vec!["gen:water".into()]);
}

/// A generator making a material, as a project writes it, using a
/// function of its own: `a`, and `b` (its tint another).
const GLOWING: &str = r#"
[generators.a.parameters]
tint  = { type = "vec3", default = [0.1, 0.2, 0.3] }
decal = { type = "texture" }
skin  = { type = "texture", default = "green.png" }
[generators.a.nodes]
both = { op = "mul", a = { op = "sample", texture = "decal", uv = "uv" }, b = { op = "sample", texture = "skin", uv = "uv" } }
[generators.a.outputs.material]
kind = "material"
domain = "mesh"
blend = "additive"
color = { op = "functions/glow", x = "both.rgb", tint = "tint" }

[generators.b.parameters]
tint  = { type = "vec3", default = [0.9, 0.9, 0.9] }
decal = { type = "texture" }
skin  = { type = "texture", default = "green.png" }
[generators.b.nodes]
both = { op = "mul", a = { op = "sample", texture = "decal", uv = "uv" }, b = { op = "sample", texture = "skin", uv = "uv" } }
[generators.b.outputs.material]
kind = "material"
domain = "mesh"
blend = "additive"
color = { op = "functions/glow", x = "both.rgb", tint = "tint" }

[generators.crate.outputs.mesh]
kind = "mesh"
value = { op = "cube", size = 0.5 }
"#;

#[test]
fn a_generators_material_loads_directly_with_its_generated_shader() {
    let root = folder("material_file");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255])).save(root.join("green.png")).unwrap();
    write(
        &root,
        "functions/glow.function.toml",
        "[inputs]\nx = \"vec3\"\ntint = \"vec3\"\n[outputs]\ny = \"vec3\"\n[output]\ny = { op = \"mul\", a = \"x\", b = \"tint\" }\n",
    );
    write(&root, "materials.gen.toml", GLOWING);

    let registry = Registry::new();
    let cx = LoadContext::new(registry.clone());
    let (shaders, sink) = keep::<Shader>();
    cx.set_port(ContentPort::direct_in::<ShaderImporter>(&root, &cx, sink));
    cx.set_port(ContentPort::direct_in::<TextureImporter>(&root, &cx, |_| {}));
    let (materials, sink) = keep::<Material>();
    cx.set_port(ContentPort::direct_in::<MaterialImporter>(&root, &cx, sink));

    let a = cx.load::<Material>("materials.gen.toml#a.material").unwrap();
    let b = cx.load::<Material>("materials.gen.toml#b.material").unwrap();
    let (a, b) = (a.get().unwrap_or_else(|| panic!("{:?}", a.error())), b.get().expect("loaded"));
    assert!(a.shader.path().starts_with("@shaders/"), "{}", a.shader.path());
    assert_eq!(a.shader.get().unwrap().kind, ShaderKind::Mesh);
    assert_eq!(a.shader.key(), b.shader.key(), "one shader for both");
    assert_eq!(shaders.lock().unwrap().len(), 1, "loaded once");
    assert!(a.textures[0].is_none(), "decal: no default, white");
    assert!(a.textures[1].as_ref().unwrap().is_loaded(), "skin: its default");
    assert_eq!(a.blend, BlendMode::Additive);
    assert!(a.parameters.contains(&("tint".to_owned(), "s0".to_owned())), "{:?}", a.parameters);
    assert_eq!(b.defaults, vec![("s0".to_owned(), ParamValue::Vec3(Vec3::new(0.9, 0.9, 0.9)))]);
    let data = materials.lock().unwrap()[0].result.as_ref().unwrap().data.clone();
    assert_eq!(data.shader, a.shader.key(), "the backends get the keys");

    // A texture set by its parameter's name.
    let red = registry.insert(
        &ContentPort::made_in_code(|_| {}),
        "gen:red",
        Texture::d2(okami_asset::TextureFormat::Rgba8UnormSrgb, 1, 1, 1),
        okami_asset::TextureData { levels: vec![vec![255, 0, 0, 255]] },
    );
    let decorated = a.clone().with_texture_named("decal", red.clone()).with_texture_named("nothing", red);
    assert!(decorated.textures[0].is_some() && decorated.textures.len() == 2);

    // Without a port for shaders, a material fails, saying why.
    let bare = LoadContext::new(Registry::new());
    bare.set_port(ContentPort::direct_in::<MaterialImporter>(&root, &bare, |_| {}));
    let failed = bare.load::<Material>("materials.gen.toml#a.material").unwrap();
    assert!(failed.error().unwrap().contains("nothing loads a shader"), "{:?}", failed.error());
}

#[test]
fn a_generators_mesh_loads_like_one_made_in_code() {
    let root = folder("mesh_file");
    write(&root, "things.gen.toml", "[generators.crate.outputs.mesh]\nkind = \"mesh\"\nvalue = { op = \"cube\", size = 0.5 }\n");
    let registry = Registry::new();
    let port = ContentPort::direct::<MeshImporter>(&root, |_| {});
    let mesh = registry.load(&port, "things.gen.toml#crate.mesh");
    assert_eq!(*mesh.get().unwrap_or_else(|| panic!("{:?}", mesh.error())), MeshGeometry::from(MeshData::cube(0.5)).front());
}

#[test]
fn a_resource_reads_from_a_path_through_the_current_context() {
    #[derive(serde::Deserialize)]
    struct Draw {
        mesh: okami_asset::Resource<Mesh>,
    }
    let root = folder("serde");
    write(&root, "scenes/a.gen.toml", "[generators.box.outputs.mesh]\nkind = \"mesh\"\nvalue = { op = \"cube\", size = 1.0 }\n");
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::direct_in::<MeshImporter>(&root, &cx, |_| {}));

    assert!(toml::from_str::<Draw>("mesh = \"scenes/a.gen.toml#box.mesh\"").is_err(), "no context entered");
    let draw: Draw = cx.enter(|| toml::from_str("mesh = \"scenes/a.gen.toml#box.mesh\"")).unwrap();
    assert_eq!(draw.mesh.get().unwrap().indices, 36);
    // In a scene, `#` names a part of its own generators.
    write(&root, "scenes/b.scene.toml", "[[entity]]\nname = \"x\"\n\n[generators.ball.outputs.mesh]\nkind = \"mesh\"\nvalue = { op = \"cube\", size = 2.0 }\n");
    let draw: Draw = cx.within("scenes/b.scene.toml", || cx.enter(|| toml::from_str("mesh = \"#ball.mesh\""))).unwrap();
    assert_eq!(draw.mesh.path(), "scenes/b.scene.toml#ball.mesh");
    assert_eq!(draw.mesh.get().unwrap().indices, 36, "built from the scene's generators");
    let err = cx.within("textures/a.png", || cx.enter(|| toml::from_str::<Draw>("mesh = \"#box.mesh\""))).err().unwrap();
    assert!(err.to_string().contains("has no generators"), "{err}");
    let err = cx.enter(|| toml::from_str::<Draw>("mesh = \"#box.mesh\"")).err().unwrap();
    assert!(err.to_string().contains("a part of which file"), "{err}");
    assert!(LoadContext::current().is_none(), "left again");
    let err = cx.enter(|| toml::from_str::<Draw>("mesh = \"../x\"")).err().unwrap();
    assert!(err.to_string().contains("content folder"), "{err}");
}

/// A tileset's tiles as brushes (docs/design/content-brushes.md).
const TILES: &str = r##"
[generators.tiles.parameters]
image = { type = "texture", default = "sheet.png" }

[generators.tiles.nodes.sheet]
op = "tileset"
texture = "image"
columns = 4
rows = 2

[generators.tiles.nodes.sheet.tiles]
0 = { name = "ground", type = "collider" }
1 = { name = "dirt", type = "collider", variant_of = "ground", above = "filled", depth = 2 }
3 = { name = "coin", type = "pickup", value = 2, sound = "ding" }
6 = { variant_of = "ground", left = "empty", above = "empty", right = "any" }

[generators.tiles.outputs.brushes]
kind = "brushes"
tiles = "sheet"
material = "#look.material"

[generators.look.parameters]
image = { type = "texture", default = "sheet.png" }

[generators.look.outputs.material]
kind = "material"
domain = "sprite"
color = { op = "sample", texture = "image", uv = "uv" }
"##;

#[test]
fn a_tilesets_tiles_load_as_a_brush_set() {
    use okami_asset::import::{BrushLibrary, BrushesImporter};
    let root = folder("brushes");
    image::RgbaImage::from_pixel(64, 32, image::Rgba([0, 255, 0, 255])).save(root.join("sheet.png")).unwrap();
    write(&root, "level.gen.toml", TILES);

    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::direct_in::<ShaderImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<TextureImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<MaterialImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<BrushesImporter>(&root, &cx, |_| {}));
    let set = cx.load::<BrushLibrary>("level.gen.toml#tiles.brushes").unwrap();
    let set = set.get().unwrap_or_else(|| panic!("{:?}", set.error()));
    assert_eq!((set.columns, set.rows, set.texture.as_str()), (4, 2, "sheet.png"));
    let names: Vec<_> = set.brushes.iter().map(|b| (&*b.name, &*b.kind, b.tile)).collect();
    assert_eq!(names, [("ground", "collider", 0), ("dirt", "collider", 1), ("coin", "pickup", 3)], "in tile order, blank tiles and variants only left out");
    // Variants: by their surroundings, in tile order, on their brush.
    use okami_asset::import::Neighbour;
    let ground = set.brush("ground").unwrap();
    let looks: Vec<_> = ground.variants.iter().map(|v| (v.tile, v.when.clone())).collect();
    assert_eq!(looks, [(1, vec![(Neighbour::Above, true)]), (6, vec![(Neighbour::Above, false), (Neighbour::Left, false)])]);
    let dirt = set.brush("dirt").unwrap();
    assert!(dirt.variants.is_empty());
    assert_eq!(dirt.properties.keys().collect::<Vec<_>>(), ["depth"], "surroundings and `variant_of` aren't properties");
    let coin = set.brush("coin").unwrap();
    // Tile 3: the top row's last; half a texel (of 64 × 32) in.
    let want = [0.75 + 0.5 / 64.0, 0.5 / 32.0, 1.0 - 0.5 / 64.0, 0.5 - 0.5 / 32.0];
    assert!(coin.uv_rect.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{:?}", coin.uv_rect);
    assert_eq!(coin.properties.get("value").and_then(|v| v.as_integer()), Some(2));
    assert_eq!(coin.properties.len(), 2, "name and type aren't properties");
    let material = set.material.as_ref().expect("named");
    assert_eq!(material.path(), "level.gen.toml#look.material", "`#` resolved in the file that made it");
    assert!(material.get().is_some(), "{:?}", material.error());
}

#[test]
fn a_subtile_brush_takes_its_quarters_from_its_block() {
    use okami_asset::import::{BrushLibrary, BrushesImporter, Piece, Quarter};
    let root = folder("brushes_subtiles");
    image::RgbaImage::from_pixel(64, 48, image::Rgba([0, 255, 0, 255])).save(root.join("sheet.png")).unwrap();
    let text = TILES
        .replace("rows = 2", "rows = 3")
        .replace("1 = { name = \"dirt\", type = \"collider\", variant_of = \"ground\", above = \"filled\", depth = 2 }\n", "")
        .replace("6 = { variant_of = \"ground\", left = \"empty\", above = \"empty\", right = \"any\" }\n", "")
        .replace(
            "0 = { name = \"ground\", type = \"collider\" }",
            "0 = { name = \"ground\", type = \"collider\", look = \"subtiles\", joins = [\"coin\"], depth = 1 }",
        );
    write(&root, "level.gen.toml", &text);
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::direct_in::<ShaderImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<TextureImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<MaterialImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<BrushesImporter>(&root, &cx, |_| {}));
    let set = cx.load::<BrushLibrary>("level.gen.toml#tiles.brushes").unwrap();
    let set = set.get().unwrap_or_else(|| panic!("{:?}", set.error()));
    let ground = set.brush("ground").unwrap();
    assert!(ground.joins("ground") && ground.joins("coin") && !ground.joins("dirt"), "its own and what it joins");
    assert_eq!(ground.properties.keys().collect::<Vec<_>>(), ["depth"], "`look` and `joins` aren't properties");
    let quarters = ground.subtiles.as_ref().expect("subtiles");
    // Tiles are 16 × 16 texels, quarters 8 × 8: (left, top) in texels.
    let at = |q, p| {
        let r: [f32; 4] = quarters.rect(q, p);
        ((r[0] * 64.0).floor() as u32, (r[1] * 48.0).floor() as u32)
    };
    assert_eq!(at(Quarter::TopLeft, Piece::Inner), (16, 0), "the inner corners: the tile to its right");
    assert_eq!(at(Quarter::BottomRight, Piece::Inner), (24, 8));
    assert_eq!(at(Quarter::TopLeft, Piece::Outer), (0, 16), "the island's corner");
    assert_eq!(at(Quarter::BottomRight, Piece::Outer), (24, 40));
    assert_eq!(at(Quarter::TopLeft, Piece::Horizontal), (16, 16), "along the island's top, inside it");
    assert_eq!(at(Quarter::TopRight, Piece::Horizontal), (8, 16));
    assert_eq!(at(Quarter::TopLeft, Piece::Vertical), (0, 32), "down the island's left side");
    assert_eq!(at(Quarter::TopLeft, Piece::Middle), (16, 32));
    assert_eq!(at(Quarter::BottomRight, Piece::Middle), (8, 24));
    assert_eq!(Piece::of(true, true, false), Piece::Inner);
}

#[test]
fn a_broken_tileset_says_what_is_wrong() {
    use okami_asset::import::{BrushLibrary, BrushesImporter};
    let root = folder("brushes_broken");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 255])).save(root.join("sheet.png")).unwrap();
    let error = |text: &str| {
        write(&root, "level.gen.toml", text);
        let cx = LoadContext::new(Registry::new());
        cx.set_port(ContentPort::direct_in::<BrushesImporter>(&root, &cx, |_| {}));
        let set = cx.load::<BrushLibrary>("level.gen.toml#tiles.brushes").unwrap();
        set.error().unwrap_or_else(|| panic!("loaded: {text}")).to_string()
    };
    let base = TILES.split("[generators.look").next().unwrap().replace("material = \"#look.material\"\n", "");
    let swap = |a: &str, b: &str| {
        assert!(base.contains(a), "{a}");
        error(&base.replace(a, b))
    };
    assert!(swap("3 = {", "8 = {").contains("0 to 7"), "past the last tile");
    assert!(swap("name = \"coin\"", "name = \"ground\"").contains("one name each"));
    assert!(swap(", type = \"pickup\"", "").contains("no `type`"));
    assert!(swap("columns = 4", "columns = 1.5").contains("whole number"));
    assert!(swap("3 = {", "4 = { variant_of = \"mud\" }\n3 = {").contains("no tile's brush is called that"));
    let subtiles = |t: &str| swap("0 = { name = \"ground\", type = \"collider\" }", t);
    assert!(subtiles("0 = { name = \"ground\", type = \"collider\", look = \"subtiles\" }").contains("2 tiles wide and 3 high"), "two rows only");
    assert!(subtiles("0 = { name = \"ground\", type = \"collider\", look = \"blob\" }").contains("\"subtiles\""));
    assert!(subtiles("0 = { name = \"ground\", type = \"collider\", joins = \"dirt\" }").contains("list of brush names"));
    assert!(swap("3 = {", "4 = { variant_of = \"ground\", above = \"full\" }\n3 = {").contains("\"filled\""));
    assert!(swap("tiles = \"sheet\"", "tiles = \"image\"").contains("tileset"), "not a tileset node");
    let wrong = swap("tiles = \"sheet\"", "tiles = { op = \"mul\", a = 1.0, b = 2.0 }");
    assert!(wrong.contains("reads only its `tileset` node"), "{wrong}");
    let mixed = error(&format!("{base}\n[generators.tiles.outputs.t]\nkind = \"texture\"\nvalue = {{ op = \"tileset\", texture = \"image\", columns = 1, rows = 1 }}\n"));
    assert!(mixed.contains("only a `brushes` output"), "{mixed}");
}
