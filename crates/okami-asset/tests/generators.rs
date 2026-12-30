//! Generator files (docs/design/scene-generators.md, step 1): read,
//! checked and split into the graphs that make each output.

use okami_asset::graph::{
    Domain, EngineOnly, GeneratorError, Library, OutputKind, ParamDefault, Part, GeneratorFile, Split, SplitOutput, Type,
    plan_mesh,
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
kind  = "texture"
value = { op = "mix", a = [0.08, 0.07, 0.06], b = "scene.tint", t = "face" }

[generators.rock.outputs.normal]
kind  = "texture"
srgb  = false
value = { op = "height_normal", height = "soft", strength = 0.12 }

[generators.rock.outputs.material]
kind   = "material"
domain = "mesh"
color  = { op = "mul", a = "texel.rgb", b = "light" }

[generators.rock.outputs.mesh]
kind  = "mesh"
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
    let MeshGeometry::Static(sphere) = plan_mesh(mesh, &Library::new(EngineOnly), &[]).unwrap().build().unwrap() else {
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
kind = "texture"
value = "mask.rgb"

[generators.z_ground.outputs.mask]
kind = "texture"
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
kind = "material"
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
kind = "texture"
value = "face"
[generators.rock.outputs.material]
kind = "material"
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
kind = "mesh"
value = { op = "cube", size = 1.0 }
[generators.rock.outputs.color]
kind = "texture"
value = "texel"
"##,
    );
    assert!(text.contains("output `color`: reads `#rock.mesh`, a mesh: a graph reads only texture outputs"), "{text}");
    let text = errors(
        r##"
[generators.rock.nodes]
texel = { op = "sample", texture = "#stone.albedo", uv = "uv" }
[generators.rock.outputs.color]
kind = "texture"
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
kind = "texture"
value = "x"

[generators.b.nodes]
y = { op = "sample", texture = "#a.x_out", uv = "uv" }
[generators.b.outputs.y]
kind = "texture"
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
kind = "texture"
value = "x"

[generators.b.nodes]
y_in = { op = "sample", texture = "#a.out", uv = "uv" }
[generators.b.outputs.y]
kind = "texture"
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
kind = "texture"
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
kind = "mesh"
value = { op = "teapot", size = 1.0 }
"##,
    );
    assert!(text.contains("no op `teapot`"), "{text}");
    let text = errors(
        r##"
[generators.rock.outputs.mesh]
kind = "mesh"
value = 1.0
"##,
    );
    assert!(text.contains("a mesh (a primitive: cube, quad, sphere, tube), not f32"), "{text}");
    // A primitive anywhere else: refused, plainly (not left to the shader).
    let text = errors(
        r##"
[generators.rock.outputs.material]
kind = "material"
domain = "mesh"
color = { op = "sphere", radius = 1.0 }
"##,
    );
    assert!(text.contains("`sphere` makes a mesh: only a mesh output can use it"), "{text}");
    // Sizes from the scene's parameters and number nodes.
    let made = split(
        r##"
[parameters]
size = { type = "f32", default = 1.0 }
[generators.rock.nodes]
half = { op = "mul", a = "scene.size", b = 0.5 }
[generators.rock.outputs.mesh]
kind = "mesh"
value = { op = "cube", size = "half" }
"##,
    )
    .unwrap();
    let Split::Mesh(mesh) = &made[0].made else { panic!("a mesh") };
    assert!(plan_mesh(mesh, &Library::new(EngineOnly), &[]).unwrap().build().is_ok());
    let text = errors(
        r##"
[generators.rock.outputs.mesh]
kind = "mesh"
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
kind = "texture"
value = "albedo"
[generators.rock.outputs.mat]
kind = "material"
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
        "generator `rock`: output `what`: `kind` is \"texture\", \"material\", \"mesh\", \"brushes\" or \"particles\"",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    let text = errors("[generators.rock]\nsize = 64\n");
    assert!(text.contains("generator `rock`: no `[outputs]`"), "{text}");
    let text = errors(
        r##"
[generators.rock.outputs.mat]
kind = "material"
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
kind = "material"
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
kind = "material"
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
    let scene = "[[entity]]\nname = \"a\"\n[entity.MeshDraw]\nmesh = \"#rock.mesh\"\n\n[generators.rock.outputs.mesh]\nkind = \"mesh\"\nvalue = { op = \"cube\", size = 1.0 }\n";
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
    let a = section("[[entity]]\nname = \"a\"\n[generators.g.outputs.mesh]\nkind = \"mesh\"\nvalue = { op = \"cube\" }\n");
    let b = section("[generators.g.outputs.mesh]\nkind = \"mesh\"\nvalue = { op = \"cube\" }\n[[entity]]\nname = \"b\"\n");
    assert!(a.is_some() && a == b, "{a:?} {b:?}");
    let there = Part::parse("scenes/main.scene.toml#rock.mesh").unwrap();
    assert_eq!(there.file.as_deref(), Some("scenes/main.scene.toml"));
    assert!(Part::parse("textures/rock.png#rock.mesh").is_err());
}
