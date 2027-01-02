//! Generator files (docs/design/scene-generators.md, step 1): read,
//! checked and split into the graphs that make each output.

use okami_asset::graph::{
    Domain, EngineOnly, GeneratorError, Library, OutputKind, ParamDefault, Part, GeneratorFile, Split, SplitOutput, Type,
    no_scenes, plan_mesh,
};
use okami_asset::MeshGeometry;
use okami_asset::{BlendMode, ShaderKind};

/// The design's rock (§2), `prefabs/rock.gen.toml`: one generator, three
/// kinds of output.
const ROCK: &str = r##"
[parameters]
tint = { type = "vec3", default = [0.42, 0.38, 0.33] }

[generators.rock]
size = 64

[generators.rock.nodes]
cells = { op = "engine:functions/voronoi", p = { op = "mul", a = "uv", b = 5.0 } }
face  = { op = "smoothstep", low = 0.0, high = 0.3, x = "cells.edge" }
soft  = { op = "blur", x = "face", radius = 0.006 }
texel = { op = "sample", texture = "albedo", uv = "uv" }
light = { op = "max", a = { op = "dot", a = "world_normal", b = [0.37, 0.86, 0.28] }, b = 0.2 }

[generators.rock.outputs.albedo]
value = { op = "mix", a = [0.08, 0.07, 0.06], b = "scene.tint", t = "face" }

[generators.rock.outputs.normal]
srgb  = false
value = { op = "height_normal", height = "soft", strength = 0.12 }

[generators.rock.outputs.material]
op   = "material"
domain = "mesh"
color  = { op = "mul", a = "texel.rgb", b = "light" }

[generators.rock.outputs.mesh]
value = { op = "sphere", radius = 0.5, segments = 24, rings = 12 }

[generators.rock.layout]
cells = [0.0, 0.0]
"##;

fn split(text: &str) -> Result<Vec<SplitOutput>, Vec<GeneratorError>> {
    let scene = GeneratorFile::parse(text)?;
    scene.split(&Library::new(EngineOnly))
}

/// Every error's text, one per line.
fn errors(text: &str) -> String {
    let found = match GeneratorFile::parse(text) {
        Ok(scene) => scene.split(&Library::new(EngineOnly)).expect_err("it should fail"),
        Err(found) => found,
    };
    found.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

fn names(made: &[SplitOutput]) -> Vec<String> {
    made.iter().map(|m| m.part.to_string()).collect()
}

#[test]
fn one_generator_makes_textures_a_mesh_and_a_material() {
    let scene = GeneratorFile::parse(ROCK).unwrap();
    let rock = scene.generator("rock").unwrap();
    assert_eq!(rock.outputs.len(), 4);
    assert!(matches!(rock.output("normal").unwrap().kind, OutputKind::Texture(set) if set.srgb == Some(false)));
    assert!(matches!(
        rock.output("material").unwrap().kind,
        OutputKind::Material { domain: ShaderKind::Mesh, blend: BlendMode::Opaque, double_sided: false }
    ));
    assert_eq!(rock.layout, vec![("cells".to_owned(), [0.0, 0.0])]);

    let made = split(ROCK).unwrap();
    // Textures, then the mesh, then the material (each in file order).
    assert_eq!(names(&made), ["#rock.albedo", "#rock.normal", "#rock.mesh", "#rock.material"]);

    // The albedo: only the nodes it reads, the scene's tint a parameter.
    let Split::Texture(albedo) = &made[0].made else { panic!("a texture") };
    let ids: Vec<&str> = albedo.graph.nodes.iter().map(|n| n.id.as_str()).collect();
    assert!(ids.contains(&"cells") && ids.contains(&"face") && !ids.contains(&"soft") && !ids.contains(&"texel"));
    let tint = albedo.parameters.iter().find(|p| p.name == "scene__tint").unwrap();
    assert_eq!(tint.ty, Type::Vec3);
    assert_eq!(albedo.graph.output[0].0, "albedo");
    assert_eq!(albedo.output_settings("albedo").width, 64);
    assert!(made[0].reads.is_empty());

    // The normal keeps its own setting.
    let Split::Texture(normal) = &made[1].made else { panic!("a texture") };
    assert!(!normal.output_settings("normal").srgb);

    // The mesh: a graph of its own (domain geometry), built to a sphere.
    let Split::Mesh(mesh) = &made[2].made else { panic!("a mesh") };
    assert_eq!(mesh.domain, Domain::Geometry);
    assert_eq!(mesh.graph.output[0].0, "mesh");
    let MeshGeometry::Static(sphere) = plan_mesh(mesh, &Library::new(EngineOnly), &[], &no_scenes).unwrap().build().unwrap() else {
        panic!("a static mesh")
    };
    assert_eq!(sphere.vertices.len(), (24 + 1) * (12 + 1), "24 segments, 12 rings");

    // The material samples the albedo through a texture parameter naming it.
    let Split::Material(material) = &made[3].made else { panic!("a material") };
    let albedo = material.parameters.iter().find(|p| p.name == "albedo").unwrap();
    assert_eq!(albedo.default, ParamDefault::Texture(Some("#rock.albedo".into())));
    assert!(material.graph.node("face").is_none(), "baked nodes stay out of the shader");
    assert_eq!(made[3].reads, vec![Part::here("rock", "albedo")]);
}

#[test]
fn generators_read_each_others_textures_and_are_ordered_by_it() {
    // `a_rock` sorts first but reads `z_ground`'s mask.
    let made = split(
        r##"
[generators.a_rock.nodes]
mask = { op = "sample", texture = "#z_ground.mask", uv = "uv" }
[generators.a_rock.outputs.color]
value = "mask.rgb"

[generators.z_ground.outputs.mask]
value = { op = "smoothstep", low = 0.2, high = 0.8, x = "uv.x" }
"##,
    )
    .unwrap();
    assert_eq!(names(&made), ["#z_ground.mask", "#a_rock.color"]);
    let Split::Texture(color) = &made[1].made else { panic!("a texture") };
    assert!(color.parameters.iter().any(|p| p.name == "z_ground__mask" && p.ty == Type::Texture));
    assert_eq!(made[1].reads, vec![Part::here("z_ground", "mask")]);
}

#[test]
fn another_files_output_is_read_by_its_path() {
    let made = split(
        r##"
[generators.pier.nodes]
texel = { op = "sample", texture = "materials.gen.toml#rock.albedo", uv = "uv" }
[generators.pier.outputs.material]
op = "material"
domain = "mesh"
color = "texel.rgb"
"##,
    )
    .unwrap();
    let part = Part::parse("materials.gen.toml#rock.albedo").unwrap();
    assert_eq!(made[0].reads, vec![part.clone()]);
    let Split::Material(material) = &made[0].made else { panic!("a material") };
    let parameter = material.parameters.iter().find(|p| p.ty == Type::Texture).unwrap();
    assert_eq!(parameter.default, ParamDefault::Texture(Some(part.to_string())));
}

#[test]
fn parts_are_read_and_written() {
    let here = Part::parse("#rock.albedo").unwrap();
    assert_eq!(here, Part::here("rock", "albedo"));
    assert_eq!(here.to_string(), "#rock.albedo");
    let there = Part::parse("prefabs/rock.gen.toml#rock.mesh").unwrap();
    assert_eq!(there.file.as_deref(), Some("prefabs/rock.gen.toml"));
    assert_eq!(there.to_string(), "prefabs/rock.gen.toml#rock.mesh");
    for bad in ["rock.albedo", "#rock", "#rock.albedo.rgb", "a#b#c.d", "#1rock.x", "prefabs/rock.png#rock.mesh"] {
        assert!(Part::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_shader_reads_baked_values_only_as_textures() {
    // G12: `face` is baked for the texture and read directly by the material.
    let text = errors(
        r##"
[generators.rock.nodes]
face = { op = "smoothstep", low = 0.0, high = 0.3, x = "uv.x" }
[generators.rock.outputs.mask]
value = "face"
[generators.rock.outputs.material]
op = "material"
domain = "mesh"
color = { op = "vec3", x = "face", y = "face", z = "face" }
"##,
    );
    assert!(text.contains("generator `rock`: node `face`: read by material `material` and by `mask`"), "{text}");
    assert!(text.contains("texture output and sample it"), "{text}");
}

#[test]
fn a_graph_reads_only_texture_outputs() {
    let text = errors(
        r##"
[generators.rock.nodes]
texel = { op = "sample", texture = "#rock.mesh", uv = "uv" }
[generators.rock.outputs.mesh]
value = { op = "cube", size = 1.0 }
[generators.rock.outputs.color]
value = "texel"
"##,
    );
    assert!(text.contains("output `color`: reads `#rock.mesh`, a mesh: a graph reads only texture outputs"), "{text}");
    let text = errors(
        r##"
[generators.rock.nodes]
texel = { op = "sample", texture = "#stone.albedo", uv = "uv" }
[generators.rock.outputs.color]
value = "texel"
"##,
    );
    assert!(text.contains("reads `#stone.albedo`, which no generator makes"), "{text}");
}

#[test]
fn an_output_that_reads_itself_is_refused_with_its_path() {
    let text = errors(
        r##"
[generators.a.nodes]
x = { op = "sample", texture = "#b.y", uv = "uv" }
[generators.a.outputs.x_out]
value = "x"

[generators.b.nodes]
y = { op = "sample", texture = "#a.x_out", uv = "uv" }
[generators.b.outputs.y]
value = { op = "mul", a = "y_in", b = 1.0 }
[generators.b.nodes.y_in]
op = "sample"
texture = "#a.x_out"
uv = "uv"
"##,
    );
    // `b.y` is both a node and an output there: refused before the cycle.
    assert!(text.contains("is both a node and an output"), "{text}");

    let text = errors(
        r##"
[generators.a.nodes]
x = { op = "sample", texture = "#b.y", uv = "uv" }
[generators.a.outputs.out]
value = "x"

[generators.b.nodes]
y_in = { op = "sample", texture = "#a.out", uv = "uv" }
[generators.b.outputs.y]
value = "y_in"
"##,
    );
    assert!(text.contains("reads itself: #a.out → #b.y → #a.out"), "{text}");
}

#[test]
fn the_scenes_parameters_are_read_as_scene_dot_name() {
    let text = errors(
        r##"
[parameters]
seed = { type = "f32", default = 1.0 }
[generators.rock.outputs.color]
value = "scene.tint"
"##,
    );
    assert!(text.contains("`scene.tint`: the file has no parameter `tint` (it has \"seed\")"), "{text}");
    let text = errors(
        r##"
[parameters]
photo = { type = "texture", default = "textures/a.png" }
"##,
    );
    assert!(text.contains("a placement's parameters are values"), "{text}");
}

#[test]
fn a_mesh_is_a_graph_making_a_mesh() {
    let text = errors(
        r##"
[generators.rock.outputs.mesh]
value = { op = "teapot", size = 1.0 }
"##,
    );
    assert!(text.contains("no op `teapot`"), "{text}");
    // Called `mesh`, yet a number: the value says what's saved, not the name.
    let made = split("[generators.rock.outputs]\nmesh = 1.0\n").unwrap();
    assert!(matches!(made[0].made, Split::Texture(_)));
    // A primitive anywhere else: refused, plainly (not left to the shader).
    let text = errors(
        r##"
[generators.rock.outputs.material]
op = "material"
domain = "mesh"
color = { op = "sphere", radius = 1.0 }
"##,
    );
    assert!(text.contains("`sphere` makes a mesh, which a material isn't made of"), "{text}");
    // Sizes from the scene's parameters and number nodes.
    let made = split(
        r##"
[parameters]
size = { type = "f32", default = 1.0 }
[generators.rock.nodes]
half = { op = "mul", a = "scene.size", b = 0.5 }
[generators.rock.outputs.mesh]
value = { op = "cube", size = "half" }
"##,
    )
    .unwrap();
    let Split::Mesh(mesh) = &made[0].made else { panic!("a mesh") };
    assert!(plan_mesh(mesh, &Library::new(EngineOnly), &[], &no_scenes).unwrap().build().is_ok());
    let text = errors(
        r##"
[generators.rock.outputs.mesh]
value = { op = "cube" }
"##,
    );
    assert!(text.contains("size"), "{text}");
}

#[test]
fn the_file_shape_is_checked_with_the_generator_named() {
    let text = errors(
        r##"
[generators.rock]
domain = "texture"
[generators.rock.nodes]
albedo = { op = "mul", a = 1.0, b = 2.0 }
scene = { op = "mul", a = 1.0, b = 2.0 }
a__b = { op = "mul", a = 1.0, b = 2.0 }
[generators.rock.outputs.albedo]
value = "albedo"
[generators.rock.outputs.mat]
op = "material"
color = [1.0, 0.0, 0.0]
[generators.rock.outputs.what]
kind = "sound"
"##,
    );
    for expected in [
        "generator `rock`: `domain` is a graph file's",
        "generator `rock`: node `albedo`: is both a node and an output",
        "generator `rock`: node `scene`: `scene` is the file's parameters",
        "generator `rock`: node `a__b`: `__` is kept",
        "generator `rock`: output `mat`: no `domain`",
        "generator `rock`: output `what`: `kind` isn't written any more",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    let text = errors("[generators.rock]\nsize = 64\n");
    assert!(text.contains("generator `rock`: no `[outputs]`"), "{text}");
    let text = errors(
        r##"
[generators.rock.outputs.mat]
op = "material"
domain = "texture"
"##,
    );
    assert!(text.contains("a material's `domain` is the pass it draws in"), "{text}");
}

#[test]
fn graph_errors_name_the_generator_and_output() {
    let text = errors(
        r##"
[generators.rock.nodes]
dim = { op = "mul", a = "uv", b = "nowhere" }
[generators.rock.outputs.material]
op = "material"
domain = "sprite"
colour = [1.0, 0.0, 0.0]
color = { op = "vec3", x = "dim.x", y = 0.0, z = 0.0 }
"##,
    );
    assert!(text.contains("generator `rock`: output `material.colour`:"), "{text}");
    assert!(text.contains("generator `rock`: node `dim`, input `b`:"), "{text}");
    // A whole-texture op in a material is the material check's refusal.
    let text = errors(
        r##"
[generators.rock.outputs.material]
op = "material"
domain = "mesh"
color = { op = "blur", x = [1.0, 0.0, 0.0], radius = 0.1 }
"##,
    );
    assert!(text.contains("generator `rock`") && text.contains("whole textures"), "{text}");
}

#[test]
fn an_empty_file_makes_nothing_and_entities_are_the_scenes() {
    let file = GeneratorFile::parse("").unwrap();
    assert_eq!(file, GeneratorFile::default());
    assert!(file.split(&Library::new(EngineOnly)).unwrap().is_empty());
    // A scene's entities are beside its generators, not read with them.
    let scene = "[[entity]]\nname = \"a\"\n[entity.MeshDraw]\nmesh = \"#rock.mesh\"\n\n[generators.rock.outputs.mesh]\nvalue = { op = \"cube\", size = 1.0 }\n";
    let file = GeneratorFile::parse(scene).unwrap();
    assert_eq!(file.generators.len(), 1);
    let text = errors("[stuff]\nx = 1\n");
    assert!(text.contains("unknown key `stuff`"), "{text}");
}

#[test]
fn generators_are_in_scenes_and_libraries() {
    assert!(GeneratorFile::holds("prefabs/rock.scene.toml") && GeneratorFile::holds("rock.gen.toml"));
    assert!(!GeneratorFile::holds("prefabs/rockscene.toml") && !GeneratorFile::holds("textures/rock.png"));
    assert!(GeneratorFile::is_library("a/Rock.Gen.toml") && !GeneratorFile::is_library("rock.scene.toml"));
    // What a build checks: generators and parameters, not entities.
    let section = |text: &str| GeneratorFile::section(text);
    assert_eq!(section("[[entity]]\nname = \"a\"\n"), None, "no generators");
    let a = section("[[entity]]\nname = \"a\"\n[generators.g.outputs.mesh]\nvalue = { op = \"cube\" }\n");
    let b = section("[generators.g.outputs.mesh]\nvalue = { op = \"cube\" }\n[[entity]]\nname = \"b\"\n");
    assert!(a.is_some() && a == b, "{a:?} {b:?}");
    let there = Part::parse("scenes/main.scene.toml#rock.mesh").unwrap();
    assert_eq!(there.file.as_deref(), Some("scenes/main.scene.toml"));
    assert!(Part::parse("textures/rock.png#rock.mesh").is_err());
}

/// What an output saves is its value's type: nothing else says it.
#[test]
fn an_outputs_value_says_what_it_saves() {
    let text = r##"
[generators.g.nodes]
ball = { op = "sphere", radius = 1.0 }
look = { op = "material", domain = "sprite", color = [1.0, 0.0, 0.0] }
sheet = { op = "tileset", texture = "grey", columns = 1, rows = 1, tiles = { 0 = { name = "a", type = "collider" } } }
set = { op = "brush_set", tiles = "sheet", material = "look_saved" }
rock = { op = "entity", name = "rock", components = { MeshDraw = { mesh = "#ball_saved" }, PixelGrid = { sets = ["#g.set_saved"] } } }
field = { op = "scatter", prefab = "rock", count = 4, area = [8.0, 0.0, 8.0] }
[generators.g.outputs]
ball_saved = "ball"
look_saved = "look"
set_saved = "set"
field_saved = "field"
both = { op = "combine", a = "field_saved", b = { op = "prefab", path = "trees/oak.prefab.toml" } }
grey = { value = 0.5, size = 4 }
"##;
    let file = GeneratorFile::parse(text).unwrap();
    let kinds: Vec<&str> = file.generators[0].outputs.iter().map(|o| o.kind.name()).collect();
    // (In name order, as the file's tables are read.)
    assert_eq!(kinds, ["mesh", "scene", "scene", "texture", "material", "brushes"]);
    let cx = okami_asset::import::CompileContext::detached();
    let mut build = okami_asset::import::GeneratorBuild::new(text, cx, Vec::new()).unwrap();
    let built: Vec<_> = build.outputs().iter().map(|(part, _)| build.build(part).unwrap()).collect();
    let shared = build.shared();
    let text_of = |output: &str| {
        let path = &built.iter().find(|b| b.part.output == output).unwrap().path;
        String::from_utf8(shared.iter().find(|(p, _)| p == path).unwrap().1.clone()).unwrap()
    };
    let field = text_of("field_saved");
    assert_eq!(field.matches("[[entity]]").count(), 8, "a rock and its place, four times: {field}");
    assert!(field.contains("#g.ball_saved") && field.contains("#g.set_saved"), "named in full: {field}");
    assert!(text_of("both").contains("#g.field_saved"), "another output is placed, not copied");
    assert!(text_of("set_saved").contains("#g.look_saved"));

    let errors = |outputs: &str, nodes: &str| {
        let text = format!("[generators.g.nodes]\n{nodes}\n[generators.g.outputs]\n{outputs}\n");
        let found = GeneratorFile::parse(&text).and_then(|f| f.split(&Library::new(EngineOnly)).map(drop));
        found.unwrap_err().iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
    };
    assert!(errors("a = { kind = \"mesh\", value = { op = \"cube\", size = 1.0 } }", "").contains("isn't written any more"));
    assert!(errors("a = 1.0", "m = { op = \"material\", domain = \"mesh\", color = 1.0 }").contains("none is wired to it"));
    assert!(errors("a = \"r\"", "r = { op = \"attach\", prefab = { op = \"cube\", size = 1.0 }, to = { op = \"entity\" } }").contains("makes a mesh"));
    assert!(errors("a = \"e\"", "e = { op = \"entity\", components = { MeshDraw = { mesh = \"#g.gone\" } } }").contains("no generator makes it"));
    assert!(errors("a = { op = \"prefab\", path = \"#g.a\" }", "").contains("reads itself"));
}

/// Points and lines drawn in a scene, read by a generator: in the scene
/// it's in, or another.
#[test]
fn a_generator_reads_what_a_scene_has_drawn() {
    use okami_asset::import::{CompileContext, GeneratorBuild};
    let drawn = r##"
[[entity]]
name = "yard"
[entity.Transform]
translation = [10, 0, 0]
[[entity]]
name = "path"
parent = "yard"
[entity.Points]
positions = [[0, 0, 0], [4, 0, 0], [4, 0, 4]]
brush = [0, 2, 0]
[entity.EdgeTopology]
edges = [[0, 1], [1, 2]]
[[entity]]
name = "sign"
parent = "path"
[entity.MeshDraw]
mesh = "#made.road"
[[entity]]
name = "other"
[entity.Points]
positions = [[50, 0, 0]]
"##;
    let generators = |path: &str| {
        format!(
            r##"
[generators.made.nodes]
here = {{ op = "scene", entity = "path"{path} }}
drawn = {{ op = "lines", scene = "here" }}
post = {{ op = "entity", name = "post", components = {{ MeshDraw = {{ mesh = "#road" }} }} }}
[generators.made.outputs]
road = {{ op = "ribbon", lines = {{ op = "curve", lines = "drawn", steps = 4 }}, width = 1.0 }}
posts = {{ op = "on_points", prefab = "post", lines = {{ op = "resample", lines = "drawn", spacing = 1.0 }} }}
corner = {{ op = "on_points", prefab = "post", lines = {{ op = "numbered", lines = "drawn", number = 2 }}, turn = 45.0 }}
rails = {{ op = "on_lines", prefab = "post", lines = "drawn", length = 2.0 }}
copy = "here"
"##
        )
    };
    let dir = std::env::temp_dir().join(format!("okami-drawn-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("scenes")).unwrap();
    std::fs::write(dir.join("scenes/drawn.scene.toml"), drawn).unwrap();
    let build = |text: &str| {
        let mut build = GeneratorBuild::new(text, CompileContext::new(&dir), Vec::new()).unwrap();
        let parts: Vec<Part> = build.outputs().into_iter().map(|(part, _)| part).collect();
        let built: Vec<_> = parts.iter().map(|part| build.build(part).unwrap_or_else(|err| panic!("{part}: {err}"))).collect();
        let shared = build.shared();
        let bytes = |output: &str| {
            let path = &built.iter().find(|b| b.part.output == output).unwrap().path;
            shared.iter().find(|(p, _)| p == path).unwrap().1.clone()
        };
        ["posts", "corner", "rails", "copy"].map(|output| String::from_utf8(bytes(output)).unwrap()).into_iter().chain([format!("{:?}", bytes("road"))]).collect::<Vec<_>>()
    };
    let own = build(&format!("{drawn}{}", generators("")));
    let count = |text: &str| text.matches("MeshDraw").count();
    assert_eq!((count(&own[0]), count(&own[1]), count(&own[2])), (9, 1, 2), "{own:?}");
    // Where the line is in the scene, not in its entity; a corner's turned halfway, and by `turn`.
    assert!(own[1].contains("translation = [14.0, 0.0, 0.0]") && !own[1].contains("rotation"), "{}", own[1]);
    assert!(own[2].contains("scale = [2.0, 1.0, 1.0]"), "{}", own[2]);
    // Only what's under `path`, in its place; names of this file as they are.
    assert!(own[3].contains("\"yard\"") && own[3].contains("\"#made.road\"") && !own[3].contains("\"other\""), "{}", own[3]);
    // From another file: the same, but for what the scene names of itself.
    let other = build(&generators(", path = \"scenes/drawn.scene.toml\""));
    assert_eq!((&own[..3], &own[4]), (&other[..3], &other[4]));
    assert!(other[3].contains("\"scenes/drawn.scene.toml#made.road\""), "{}", other[3]);

    // A build sees the drawing change, if a generator reads it.
    let section = |drawn: &str| GeneratorFile::section(&format!("{drawn}{}", generators("")));
    assert_ne!(section(drawn), section(&drawn.replace("50", "51")));

    let fails = |nodes: &str, output: &str| {
        let text = format!("{drawn}[generators.g.nodes]\n{nodes}\n[generators.g.outputs]\na = {output}\n");
        let built = GeneratorBuild::new(&text, CompileContext::new(&dir), Vec::new()).and_then(|mut b| b.build(&Part::here("g", "a")));
        built.unwrap_err().to_string()
    };
    for (nodes, output, why) in [
        ("s = { op = \"scene\" }", "{ op = \"ribbon\", lines = \"s\", width = 1.0 }", "a `lines` node's"),
        ("s = { op = \"scene\", entity = \"gone\" }", "\"s\"", "no entity is named `gone`"),
        ("s = { op = \"scene\", path = \"scenes/gone.scene.toml\" }", "\"s\"", "gone.scene.toml"),
        ("s = { op = \"scene\", path = \"rock.glb\" }", "\"s\"", "a scene's path"),
        ("l = { op = \"lines\", scene = { op = \"scene\" } }", "\"l\"", "not a lines"),
        ("l = { op = \"lines\", scene = { op = \"scene\" } }", "{ op = \"resample\", lines = \"l\", spacing = 0.0 }", "not a lines"),
        ("l = { op = \"lines\", scene = { op = \"scene\" } }", "{ op = \"pipe\", lines = \"l\", radius = 0.0 }", "radius must be > 0"),
    ] {
        let err = fails(nodes, output);
        assert!(err.contains(why), "{nodes} {output}: {err}");
    }
    let itself = format!("{drawn}[[entity]]\nname = \"made\"\n[entity.PrefabInstance]\nprefab = \"#g.a\"\n[generators.g.outputs]\na = {{ op = \"scene\" }}\n");
    let err = GeneratorBuild::new(&itself, CompileContext::detached(), Vec::new()).and_then(|mut b| b.build(&Part::here("g", "a")));
    assert!(err.unwrap_err().to_string().contains("places itself"));
    std::fs::remove_dir_all(&dir).ok();
}
