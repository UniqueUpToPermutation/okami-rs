//! Billboards (docs/design/lod.md §7): a prefab's card, drawn by the
//! content build.

use okami_asset::import::{CompileContext, generator::build, ktx};

/// A prefab of a red cube in front (+Z), a green one on its right (+X), a blue one on top,
/// white behind and on the left, about a grey middle.
const SIGNS: &str = r##"
[generators.parts.outputs]
cube = { op = "cube", size = 1.0 }
[generators.paint.nodes]
lit = { op = "engine:functions/lambert", base_color = "vertex_color.rgb" }
[generators.paint.outputs.material]
op = "material"
domain = "mesh"
color = "lit.color"
[generators.signs.nodes]
front = { op = "entity", name = "front", components = { Transform = { translation = [0, 1, 0.5] }, MeshDraw = { mesh = "#parts.cube", material = "#paint.material", color = [1, 0, 0, 1] } } }
right = { op = "entity", name = "right", components = { Transform = { translation = [0.6, 1, 0], scale = 0.9 }, MeshDraw = { mesh = "#parts.cube", material = "#paint.material", color = [0, 1, 0, 1] } } }
top   = { op = "entity", name = "top", components = { Transform = { translation = [0, 2, 0], scale = [1.2, 1, 1.2] }, MeshDraw = { mesh = "#parts.cube", material = "#paint.material", color = [0, 0, 1, 1] } } }
all   = { op = "combine", a = { op = "combine", a = "front", b = "right" }, b = "top" }
[generators.signs.outputs]
row = { op = "scatter", prefab = { op = "with_billboard", prefab = "all", from = 40.0, size = 64, views = "four", top = true }, count = 3, area = [9, 0, 9] }
"##;

/// The scene `#signs.row` became, and its card's pictures (colour, normals).
fn built(text: &str) -> (toml::Table, [ktx::Rgba8; 2]) {
    let cx = CompileContext::detached();
    let outputs = build(text, &cx).unwrap();
    let shared = cx.finish().shared;
    let file = |path: &str| &shared.iter().find(|(p, _)| p == path).unwrap_or_else(|| panic!("no {path}")).1;
    let scene: toml::Table = std::str::from_utf8(file(&outputs.iter().rfind(|b| b.kind == "scene").unwrap().path)).unwrap().parse().unwrap();
    let sprite = scene["entity"].as_array().unwrap().iter().find_map(|e| e.get("SpriteDraw")).expect("a card");
    let material: toml::Table = std::str::from_utf8(file(&format!("{}.material", sprite["material"].as_str().unwrap()))).unwrap().parse().unwrap();
    let slot = |name: &str| material["parameters"][name].as_str().unwrap().trim_start_matches("texture").parse::<usize>().unwrap();
    let texture = |name| ktx::read(file(&format!("{}.ktx2", material["textures"][slot(name)].as_str().unwrap()))).unwrap();
    let pictures = [texture("color"), texture("normals")];
    (scene, pictures)
}

/// The texel `x`, `y` (0..1) of view `view` of `views`.
fn texel(picture: &ktx::Rgba8, view: f32, views: f32, x: f32, y: f32) -> [u8; 4] {
    let at = [((view + x) / views * picture.width as f32) as usize, (y * picture.height as f32) as usize];
    let i = (at[1] * picture.width as usize + at[0]) * 4;
    picture.levels[0][i..i + 4].try_into().unwrap()
}

#[test]
fn a_card_shows_a_prefab_from_its_sides() {
    let (scene, [color, normals]) = built(SIGNS);
    let entities = scene["entity"].as_array().unwrap();
    let cards: Vec<_> = entities.iter().filter_map(|e| e.get("SpriteDraw")).collect();
    assert_eq!(cards.len(), 3, "one each");
    assert!(cards.iter().all(|c| *c == cards[0]), "the same one");
    let range = |name: &str| entities.iter().find(|e| e["name"].as_str() == Some(name)).unwrap()["VisibleRange"].clone();
    assert_eq!(range("front model").to_string().trim(), "{ to = 40.0 }");
    assert_eq!(range("front card").to_string().trim(), "{ from = 40.0 }");
    assert_eq!(cards[0]["views"].as_str(), Some("four"));
    assert_eq!(cards[0]["top"].as_bool(), Some(true));

    // Low in each view, and the top one's middle: colour and which way it faces.
    let seen = |view: f32, x: f32, y: f32| {
        let n = texel(&normals, view, 5.0, x, y);
        (texel(&color, view, 5.0, x, y), [n[0], n[1], n[2]].map(|v| (f32::from(v) / 127.5 - 1.0).round()))
    };
    assert_eq!(seen(0.0, 0.5, 0.7), ([255, 0, 0, 255], [0.0, 0.0, 1.0]), "front");
    assert_eq!(seen(1.0, 0.5, 0.7), ([0, 255, 0, 255], [1.0, 0.0, 0.0]), "right");
    assert_eq!(seen(4.0, 0.5, 0.5), ([0, 0, 255, 255], [0.0, 1.0, 0.0]), "top");
    // From the back the right one is on the left, and the other way round.
    assert_eq!(seen(2.0, 0.1, 0.7).0, [0, 255, 0, 255]);
    assert_eq!(seen(2.0, 0.9, 0.7).0[3], 0);
    assert_eq!(seen(0.0, 0.9, 0.7).0, [0, 255, 0, 255]);
    // Where nothing is, the colour of what's near: no dark edges.
    assert_ne!(seen(3.0, 0.02, 0.9).0[..3], [0, 0, 0]);
}

#[test]
fn what_cannot_be_a_card_is_said() {
    let refused = |from: &str, to: &str, why: &str| {
        assert!(SIGNS.contains(from), "{from}");
        let said = format!("{:?}", build(&SIGNS.replace(from, to), &CompileContext::detached()).err());
        assert!(said.contains(why), "{to}: {said}");
    };
    refused("views = \"four\"", "views = \"left\"", "how many sides it shows");
    refused("top = true", "top = 1", "`top` is `true`");
    refused("size = 64, views = \"four\"", "size = 1024, views = \"eight\"", "too wide");
    refused("from = 40.0", "from = 0.0", "more than 0");
    refused("size = 64", "size = 5000", "16 to 1024");
    refused("prefab = \"all\"", "prefab = { op = \"entity\", name = \"none\" }", "no meshes");
    refused("material = \"#paint.material\", color = [0, 1, 0, 1]", "material = \"#parts.cube\"", "not a material");
}
