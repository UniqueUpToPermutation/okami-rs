//! `inspect_generator`: a generator file's output described for its
//! inspector (`okami-content-builder --inspect`); `inspect`, a function's.

use std::path::{Path, PathBuf};

use okami_content::{BuildOptions, Importers, build, inspect_generator as inspect_material};
use okami_protocol::material::{InspectedComment, InspectedOutput, InspectedValue, PortSource};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("okami-content-inspect-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A material file's text (`domain = ...`, `[parameters]`, `[nodes]`,
/// `[output]`, `[layout]`, `[comments]`) as generator `name`'s, its output
/// `material`.
fn generator(name: &str, material: &str) -> String {
    let mut settings = Vec::new();
    let mut out = String::new();
    let mut header = false;
    for line in material.lines() {
        if let Some(table) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            header = true;
            if table == "output" {
                out.push_str(&format!("[generators.{name}.outputs.material]\nop = \"material\"\n{}", settings.join("")));
            } else {
                out.push_str(&format!("[generators.{name}.{table}]\n"));
            }
        } else if !header {
            settings.push(format!("{line}\n"));
        } else {
            out.push_str(&format!("{line}\n"));
        }
    }
    out
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

const GLOW: &str = "[inputs]\nx = { type = \"vec3\" }\n[outputs]\ny = \"vec3\"\n[output]\ny = { op = \"mul\", a = \"x\", b = 2.0 }\n\
     [layout]\nx = [5.0, 6.0]\n";

/// `pre` runs per vertex (it feeds an `interpolate`), the rest per pixel.
const LIT: &str = "domain = \"mesh\"\n\
    [parameters]\n\
    tint = { type = \"vec3\", default = [1.0, 0.5, 0.0] }\n\
    [nodes]\n\
    pre = { op = \"functions/glow\", x = \"tint\" }\n\
    lifted = { op = \"interpolate\", value = \"pre.y\" }\n\
    base = { op = \"mul\", a = \"lifted\", b = \"tint\" }\n\
    [output]\n\
    color = \"base\"\n\
    [layout]\n\
    base = [300.0, 40.0]\n\
    \"base.b\" = [100.0, 90.0]\n\
    [comments]\n\
    tinted = { text = \"Tinted twice\", node = \"base\" }\n";

#[test]
fn a_material_is_described_with_its_functions_stages_and_bindings() {
    let root = scratch("lit");
    let content = root.join("content");
    let out = root.join("out");
    write(&content.join("functions/glow.function.toml"), GLOW);
    write(&content.join("materials/lit.gen.toml"), &generator("lit", LIT));
    write(&content.join("materials/twin.gen.toml"), &generator("twin", &LIT.replace("[1.0, 0.5, 0.0]", "[0.0, 0.0, 1.0]")));
    let report = build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    let inspection = inspect_material(&content, &out, "materials/lit.gen.toml");
    assert!(inspection.errors.is_empty(), "{:?}", inspection.errors);
    assert_eq!((inspection.path.as_str(), inspection.output.as_str(), inspection.kind.as_str()), ("materials/lit.gen.toml", "lit.material", "material"));
    assert_eq!((inspection.domain.as_str(), inspection.blend.as_str()), ("mesh", "opaque"));
    assert_eq!(inspection.parameters[0].name, "tint");
    assert_eq!(inspection.parameters[0].default, "[1.0, 0.5, 0.0]");

    let graph = inspection.graph.as_ref().expect("the authored graph");
    let stages = |id: &str| graph.node(id).unwrap().stages.clone();
    assert_eq!(stages("pre"), ["vertex"]);
    assert_eq!(stages("lifted"), ["fragment"]);
    assert_eq!(stages("base"), ["fragment"]);
    let base = graph.node("base").unwrap();
    assert_eq!(base.position, Some([300.0, 40.0]));
    // Every entry, for the boxes that aren't nodes (a parameter's, a constant's).
    assert_eq!(graph.layout, [("base".to_owned(), [300.0, 40.0]), ("base.b".to_owned(), [100.0, 90.0])]);
    assert_eq!(
        graph.comments,
        [InspectedComment { id: "tinted".into(), text: "Tinted twice".into(), node: Some("base".into()) }]
    );
    assert_eq!(base.outputs, [InspectedOutput { name: "out".into(), ty: "vec3".into() }]);
    let a = base.inputs.iter().find(|p| p.name == "a").unwrap();
    assert_eq!((a.source.as_str(), a.node(), a.ty.as_str()), ("lifted", Some("lifted"), "vec3"));
    let b = base.inputs.iter().find(|p| p.name == "b").unwrap();
    assert_eq!(b.from, Some(PortSource::Parameter { name: "tint".into(), path: vec![] }), "a parameter, not a node");
    assert_eq!(graph.outputs[0].node(), Some("base"));
    assert_eq!(graph.outputs[0].ty, "vec3");
    // A function call: each output, and the output a reference picks.
    let pre = graph.node("pre").unwrap();
    assert_eq!(pre.outputs, [InspectedOutput { name: "y".into(), ty: "vec3".into() }]);
    let value = &graph.node("lifted").unwrap().inputs[0];
    assert_eq!(value.from, Some(PortSource::Node { node: "pre".into(), output: "y".into(), path: vec![] }));
    // A constant, with its value.
    write(
        &content.join("materials/swatch.gen.toml"),
        &generator("swatch", "domain = \"mesh\"\n[output]\ncolor = { op = \"mul\", a = [1.0, 0.5, 0.0], b = \"uv.x\" }\n"),
    );
    let swatch = inspect_material(&content, &out, "materials/swatch.gen.toml");
    let mul = &swatch.graph.as_ref().unwrap().nodes[0];
    assert_eq!(
        mul.inputs[0].from,
        Some(PortSource::Constant { value: InspectedValue { ty: "vec3".into(), values: vec![1.0, 0.5, 0.0] } })
    );
    assert_eq!(
        mul.inputs[1].from,
        Some(PortSource::Stage { name: "uv".into(), path: vec!["x".into()], ty: "vec2".into() })
    );
    assert_eq!(mul.inputs[1].ty, "f32", "a swizzle's type");

    assert_eq!(inspection.functions.len(), 1);
    let glow = &inspection.functions[0];
    assert_eq!(glow.path, "functions/glow");
    assert_eq!(glow.inputs, [("x".to_owned(), "vec3".to_owned())]);
    assert!(glow.graph.as_ref().is_some_and(|g| g.nodes.len() == 1), "{glow:?}");
    // Its file's `[layout]`, to draw it as saved there.
    assert_eq!(glow.graph.as_ref().unwrap().layout, [("x".to_owned(), [5.0, 6.0])]);

    let compiled = inspection.compiled.as_ref().expect("it compiles");
    assert_eq!(compiled.shared_with, ["materials/twin.gen.toml"]);
    let stage_names: Vec<&str> = compiled.stages.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(stage_names, ["vertex", "fragment"]);
    assert!(compiled.slots.iter().any(|s| s.parameter.as_deref() == Some("tint") && s.ty == "vec3"));
    assert!(compiled.wgsl.contains("fn fs_main"), "{}", compiled.wgsl);
    // A compiled stage's wires: each output names the value it reads.
    let (_, fragment) = &compiled.stages[1];
    let color = &fragment.outputs[0];
    let linked = color.node().expect("color is computed");
    assert!(fragment.node(linked).is_some(), "{fragment:?}");
    // Compiled inputs are named as the op names them, and typed.
    let mul = fragment.nodes.iter().find(|n| n.op == "mul").expect("a mul");
    assert_eq!(mul.inputs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert!(mul.inputs.iter().all(|p| !p.ty.is_empty()), "{mul:?}");
}

#[test]
fn a_broken_material_still_shows_what_it_can() {
    let root = scratch("broken");
    let content = root.join("content");
    let out = root.join("out");
    write(
        &content.join("broken.gen.toml"),
        &generator("broken", "domain = \"mesh\"\n[nodes]\nbase = { op = \"mul\", a = \"nowhere\", b = 2.0 }\n[output]\ncolor = \"base\"\n"),
    );
    let inspection = inspect_material(&content, &out, "broken.gen.toml");
    assert!(inspection.graph.is_some(), "the graph is drawn even so");
    assert!(inspection.compiled.is_none());
    assert!(inspection.errors.iter().any(|e| e.node.as_deref() == Some("base")), "{:?}", inspection.errors);

    let missing = inspect_material(&content, &out, "nothing.gen.toml");
    assert!(missing.graph.is_none());
    assert_eq!(missing.errors.len(), 1);
    assert!(missing.errors[0].message.contains("can't read"), "{:?}", missing.errors);

    write(&content.join("unparsed.gen.toml"), "[generators.u.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\ncolor = 3\n[nope]\n");
    let unparsed = inspect_material(&content, &out, "unparsed.gen.toml");
    assert!(unparsed.graph.is_none() && !unparsed.errors.is_empty(), "{unparsed:?}");
}

#[test]
fn a_function_is_described_with_its_signature_and_the_functions_it_calls() {
    let root = scratch("function");
    let content = root.join("content");
    let out = root.join("out");
    write(
        &content.join("functions/shade.function.toml"),
        "[inputs]\nx = { type = \"vec3\" }\nk = { type = \"f32\", default = 2.0 }\n[outputs]\ny = \"vec3\"\n\
         [nodes]\ng = { op = \"functions/glow\", x = \"x\" }\n[output]\ny = { op = \"mul\", a = \"g.y\", b = \"k\" }\n\
         [layout]\ng = [10.0, 20.0]\n",
    );
    write(&content.join("functions/glow.function.toml"), GLOW);

    let inspection = okami_content::inspect(&content, &out, "functions/shade.function.toml");
    assert!(inspection.errors.is_empty(), "{:?}", inspection.errors);
    let function = inspection.function.as_ref().expect("a function");
    assert_eq!(function.path, "functions/shade");
    assert_eq!(function.outputs, [("y".to_owned(), "vec3".to_owned())]);
    let k = inspection.parameters.iter().find(|p| p.name == "k").unwrap();
    assert_eq!((k.default.as_str(), k.per.as_str()), ("2.0", "input"));
    assert!(inspection.compiled.is_none() && inspection.domain.is_empty());
    let graph = inspection.graph.as_ref().unwrap();
    assert!(graph.node("g").is_some());
    assert_eq!(graph.layout, [("g".to_owned(), [10.0, 20.0])], "a function's `[layout]` too");
    assert_eq!(graph.node("g").unwrap().inputs[0].from, Some(PortSource::Parameter { name: "x".into(), path: vec![] }));
    assert_eq!(inspection.functions.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["functions/glow"]);

    assert_eq!(inspection.functions[0].file.as_deref(), Some("functions/glow.function.toml"));

    // Calling one in Rust: its code, and the file to open.
    write(
        &content.join("functions/half.function.toml"),
        "[inputs]\nx = \"f32\"\n[outputs]\ny = \"f32\"\n[nodes]\ng = { op = \"functions/halve\", x = \"x\" }\n[output]\ny = \"g\"\n",
    );
    let code = "pub fn halve(x: f32) -> f32 {\n    let y = x * 0.5;\n    y\n}\n";
    write(&content.join("functions/halve.rs"), code);
    let half = okami_content::inspect(&content, &out, "functions/half.function.toml");
    assert!(half.errors.is_empty(), "{:?}", half.errors);
    let halve = &half.functions[0];
    assert_eq!((halve.code.as_deref(), halve.file.as_deref()), (Some(code), Some("functions/halve.rs")));
    assert!(halve.variables.iter().any(|v| &code[v.start..v.end] == "y"), "{:?}", halve.variables);

    // Broken: still described, the error named.
    write(
        &content.join("functions/bad.function.toml"),
        "[inputs]\nx = { type = \"vec3\" }\n[outputs]\ny = \"vec3\"\n[output]\ny = \"nowhere\"\n",
    );
    let bad = okami_content::inspect(&content, &out, "functions/bad.function.toml");
    assert!(bad.function.is_some() && bad.graph.is_some());
    assert!(!bad.errors.is_empty());
    // A generator file goes to the generator inspection.
    write(&content.join("m.gen.toml"), &generator("m", LIT));
    let m = okami_content::inspect(&content, &out, "m.gen.toml");
    assert!(m.function.is_none() && m.output == "m.material", "{m:?}");
}

/// A `for_each` whose body's result is a node named `next`: its block's
/// path must name it, not the loop's tail.
const SUMMED: &str = "domain = \"mesh\"\n\
    [parameters]\n\
    tint = { type = \"vec3\", default = [1.0, 1.0, 1.0] }\n\
    [nodes.light]\n\
    op = \"for_each\"\n\
    over = \"lights\"\n\
    init = [0.0, 0.0, 0.0]\n\
    [nodes.light.body]\n\
    next = { op = \"add\", a = \"acc\", b = \"item.color\" }\n\
    [nodes.light.output]\n\
    acc = \"next\"\n\
    [nodes]\n\
    base = { op = \"mul\", a = \"light\", b = \"tint\" }\n\
    [output]\n\
    color = \"base\"\n";

#[test]
fn each_node_names_its_block_in_the_compile_workstream() {
    let root = scratch("blocks");
    let content = root.join("content");
    let out = root.join("out");
    write(&content.join("materials/summed.gen.toml"), &generator("summed", SUMMED));
    let inspection = inspect_material(&content, &out, "materials/summed.gen.toml");
    assert!(inspection.errors.is_empty(), "{:?}", inspection.errors);

    let blocks = inspection.blocks.as_ref().expect("the compile workstream");
    assert_eq!(blocks.workstreams.len(), 1);
    let ws = &blocks.workstreams[0];
    assert_eq!(ws.label, "summed", "labelled by the generator's name");
    let path_of = |id: &str| ws.blocks.iter().find(|b| b.id == id).map(|b| b.path.as_str());
    let has = |path: &str| ws.blocks.iter().any(|b| b.path == path);
    for path in ["tint", "lights", "light/for each", "light/next run", "output", "compile"] {
        assert!(has(path), "a block at {path}");
    }

    let graph = inspection.graph.as_ref().unwrap();
    assert_eq!(path_of(&graph.node("base").unwrap().block), Some("base"));
    let light = graph.node("light").unwrap();
    assert_eq!(path_of(&light.block), Some("light"), "the for_each: its body's composite");
    let body = light.body.as_ref().unwrap();
    assert_eq!(path_of(&body.node("next").unwrap().block), Some("light/next"), "the node, not the tail");
    // Only one block has each node's path.
    assert_eq!(ws.blocks.iter().filter(|b| b.path == "light/next").count(), 1);
}

/// One file, every kind: the output asked for (or the first), the file's
/// outputs listed, a texture's bake blocks, a mesh's generator as written,
/// another generator's problem not this one's.
#[test]
fn any_output_of_a_generator_file_is_inspected() {
    let root = scratch("outputs");
    let content = root.join("content");
    let out = root.join("out");
    write(
        &content.join("rock.gen.toml"),
        r##"
[generators.rock]
size = 8

[generators.rock.parameters]
tint = { type = "vec3", default = [1.0, 1.0, 1.0] }

[generators.rock.comments]
about = { text = "a rock" }
lit = { text = "the material's", node = "texel" }
shaded = { text = "the material's output", node = "output.material" }
round = { text = "the mesh's", node = "ball" }

[generators.rock.nodes]
face = { op = "step", edge = 0.5, x = "uv.x" }
texel = { op = "sample", texture = "albedo", uv = "uv" }

[generators.rock.layout]
face = [1.0, 2.0]

[generators.rock.outputs.albedo]
value = { op = "mix", a = [0.1, 0.1, 0.1], b = [0.5, 0.4, 0.3], t = "face" }

[generators.rock.outputs.material]
op = "material"
domain = "mesh"
color = { op = "mul", a = "texel.rgb", b = "tint" }

[generators.rock.outputs.mesh]
value = "ball"

[generators.rock.nodes.ball]
op = "sphere"
radius = 0.5
"##,
    );
    let first = inspect_material(&content, &out, "rock.gen.toml");
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert_eq!(first.output, "rock.albedo", "the first");
    let listed: Vec<_> = first.outputs.iter().map(|o| format!("{}:{}", o.name, o.kind)).collect();
    assert_eq!(listed, ["rock.albedo:texture", "rock.material:material", "rock.mesh:mesh"]);
    assert_eq!((first.kind.as_str(), first.domain.as_str()), ("texture", "texture"));
    let graph = first.graph.as_ref().unwrap();
    assert!(graph.node("face").is_some() && graph.node("texel").is_none(), "only what the albedo reads");
    assert_eq!(graph.layout, [("face".to_owned(), [1.0, 2.0])], "its generator's layout");
    let ws = &first.blocks.as_ref().expect("the bake's blocks").workstreams[0];
    assert!(ws.blocks.iter().any(|b| b.path == "bake/face"), "{:?}", ws.blocks.iter().map(|b| &b.path).collect::<Vec<_>>());

    let material = inspect_material(&content, &out, "rock.gen.toml#rock.material");
    assert!(material.errors.is_empty(), "{:?}", material.errors);
    assert_eq!((material.kind.as_str(), material.domain.as_str()), ("material", "mesh"));
    assert!(material.compiled.is_some(), "compiled");
    let albedo = material.parameters.iter().find(|p| p.name == "albedo").expect("the texture it reads, a parameter");
    assert_eq!((albedo.ty.as_str(), albedo.default.as_str()), ("texture", "#rock.albedo"));

    let mesh = inspect_material(&content, &out, "rock.gen.toml#rock.mesh");
    assert_eq!(mesh.kind, "mesh");
    let graph = mesh.graph.as_ref().unwrap();
    let nodes: Vec<_> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(nodes, ["ball"], "only what the mesh reads, as written: not the material's nodes");
    assert!(mesh.parameters.is_empty(), "the material's parameters aren't the mesh's");
    let comments: Vec<_> = graph.comments.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(comments, ["about", "round"], "free ones and its own, not the material's");
    assert!(mesh.errors.is_empty(), "{:?}", mesh.errors);
    assert_eq!(mesh.domain, "geometry");
    let ball = graph.node("ball").unwrap();
    assert_eq!(ball.outputs[0].ty, "mesh", "a primitive gives a mesh");
    assert_eq!(graph.outputs[0].ty, "mesh");
    assert!(!ball.doc.is_empty(), "described, from the op table");
    // Its blocks: the build's, a block per node.
    assert!(mesh.compiled.is_none(), "not a shader");
    let ws = &mesh.blocks.as_ref().expect("the build's blocks").workstreams[0];
    let paths: Vec<_> = ws.blocks.iter().map(|b| b.path.as_str()).collect();
    assert!(paths.contains(&"build/ball") && paths.contains(&"build/output mesh"), "{paths:?}");
    assert!(!ball.block.is_empty(), "the node knows its block");
    // The Rust that builds it, and where that is.
    let sphere = mesh.functions.iter().find(|f| f.path == "sphere").expect("the op's code");
    assert!(sphere.code.as_ref().unwrap().contains("pub fn uv_sphere("), "{:?}", sphere.code);
    let source = sphere.source.as_ref().expect("okami's source is here");
    assert!(source.file.ends_with("src/mesh/geometry.rs") && source.line > 1, "{source:?}");
    let shaded = material.graph.as_ref().unwrap().comments.iter().find(|c| c.id == "shaded").expect("the material's");
    assert_eq!(shaded.node.as_deref(), Some("output"), "on its output, as the graph names it");

    // Not an output: the first. Another generator broken: not this one's
    // errors.
    assert_eq!(inspect_material(&content, &out, "rock.gen.toml#rock.nope").output, "rock.albedo");
    let text = std::fs::read_to_string(content.join("rock.gen.toml")).unwrap();
    write(
        &content.join("rock.gen.toml"),
        &format!("{text}\n[generators.bad.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\ncolor = \"nowhere\"\n"),
    );
    let rock = inspect_material(&content, &out, "rock.gen.toml#rock.albedo");
    assert!(rock.errors.is_empty(), "{:?}", rock.errors);
    assert!(rock.blocks.is_some(), "split even so: its bake's blocks");
    let bad = inspect_material(&content, &out, "rock.gen.toml#bad.material");
    assert!(!bad.errors.is_empty() && bad.compiled.is_none());
}

#[test]
fn a_brush_set_is_inspected_without_a_shader() {
    let root = scratch("brushes");
    let content = root.join("content");
    let out = root.join("out");
    write(
        &content.join("tiles.gen.toml"),
        r##"
[generators.tiles.parameters]
image = { type = "texture", default = "sheet.png" }

[generators.tiles.nodes.sheet]
op = "tileset"
texture = "image"
columns = 4
rows = 2

[generators.tiles.nodes.sheet.tiles]
0 = { name = "ground", type = "collider" }

[generators.tiles.nodes.set]
op = "brush_set"
tiles = "sheet"

[generators.tiles.outputs]
brushes = "set"
"##,
    );
    let inspection = inspect_material(&content, &out, "tiles.gen.toml#tiles.brushes");
    assert!(inspection.errors.is_empty(), "{:?}", inspection.errors);
    assert_eq!((inspection.kind.as_str(), inspection.domain.as_str()), ("brushes", "brushes"));
    assert!(inspection.compiled.is_none(), "cut into brushes, never compiled into a shader");
    assert_eq!(inspection.blend, "", "not drawn");
    let sheet = inspection.graph.as_ref().unwrap().node("sheet").expect("its tileset");
    assert!(sheet.stages.is_empty(), "no shader stages: {:?}", sheet.stages);
}
