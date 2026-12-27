//! Material functions written in WGSL (docs/design/materials.md §2.4): what
//! their files say, and what calling them compiles to. That the shaders are
//! right is okami-visual's to check (`tests/shading.rs`).

use std::collections::BTreeMap;

use okami_asset::graph::{
    CompiledMaterial, Constant, FunctionGraph, InputDefault, Library, MaterialGraph, Type, compile_material, view_node,
};

const GLOW: &str = "\
// Brighter where it faces up.
struct Glow {
    color: vec3<f32>,  // a field named as a helper is
    amount: f32,
};
const LIFT: f32 = 0.5;
fn color(c: vec3<f32>) -> vec3<f32> { return c * LIFT; }
fn glow(
    tint: vec3<f32>,
    up: vec3<f32>,           //= world_normal
    strength: f32,           //= 0.25
    scale: vec2<f32>,        //= [1.0, 2.0]
) -> Glow {
    return Glow(color(tint) * scale.x, strength * up.y * scale.y);
}
";

fn parse(text: &str) -> Result<FunctionGraph, String> {
    FunctionGraph::parse_wgsl("functions/glow", text)
        .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

fn library(files: &[(&str, &str)]) -> Library<BTreeMap<String, String>> {
    Library::new(files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect())
}

fn compile(text: &str, files: &[(&str, &str)]) -> Result<CompiledMaterial, String> {
    let material = MaterialGraph::parse(text).unwrap();
    compile_material(&material, &library(files))
        .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

#[test]
fn a_files_signature_is_the_nodes_inputs_and_outputs() {
    let glow = parse(GLOW).unwrap();
    let inputs: Vec<_> = glow.inputs.iter().map(|i| (i.name.as_str(), i.ty)).collect();
    assert_eq!(inputs, [("tint", Type::Vec3), ("up", Type::Vec3), ("strength", Type::F32), ("scale", Type::Vec2)]);
    assert_eq!(glow.inputs[0].default, None);
    assert_eq!(glow.inputs[1].default, Some(InputDefault::Stage("world_normal".into())));
    assert_eq!(glow.inputs[2].default, Some(InputDefault::Value(Constant::F32(0.25))));
    assert_eq!(glow.outputs, [("color".to_owned(), Type::Vec3), ("amount".to_owned(), Type::F32)]);

    let one = parse("fn glow(a: f32) -> f32 { return a; }").unwrap();
    assert_eq!(one.outputs, [("out".to_owned(), Type::F32)]);
    let named = parse("fn glow(a: f32) -> f32 {  //= light\n    return a;  //= not this\n}").unwrap();
    assert_eq!(named.outputs, [("light".to_owned(), Type::F32)]);
}

#[test]
fn what_a_file_cant_be_is_said_with_its_line() {
    let error = |text: &str| parse(text).expect_err(text);
    assert!(error("fn glow(a: f32) -> f32 {\n    return b;\n}").starts_with("line 2: "), "{}", error("fn glow(a: f32) -> f32 {\n    return b;\n}"));
    let types = error("fn glow(a: f32) -> f32 {\n    let v = vec3<f32>(a);\n    return v;\n}");
    assert!(types.starts_with("line "), "{types}");
    assert!(error("fn other(a: f32) -> f32 { return a; }").contains("no `fn glow`"));
    assert!(error("\nvar<private> x: f32;\nfn glow() -> f32 { return x; }").starts_with("line 2: `var`"));
    assert!(error("fn glow() -> f32 { discard; }").contains("`discard`"));
    assert!(error("@fragment fn glow() -> @location(0) vec4<f32> { return vec4<f32>(); }").contains("isn't a stage"));
    assert!(error("fn glow(t: texture_2d<f32>) -> f32 { return 1.0; }").contains("input `t`"));
    assert!(error("fn glow(n: vec3<f32>) { }").contains("returns nothing"));
    assert!(error("fn glow(n: vec3<f32>,  //= 0.5\n) -> f32 { return n.x; }").contains("isn't a vec3"));
    assert!(error("fn glow(n: vec3<f32>,  //= uv\n) -> f32 { return n.x; }").contains("isn't a vec3"));
}

#[test]
fn a_call_is_one_instruction_and_its_code_comes_with_it() {
    let text = "domain = \"mesh\"\n[parameters]\ntint = { type = \"vec3\", default = [1.0, 0.0, 0.0] }\n[nodes]\ng = { op = \"functions/glow\", tint = 0.5, strength = 2.0 }\n[output]\ncolor = { op = \"mul\", a = \"g.color\", b = \"tint\" }\nopacity = \"g.amount\"\n";
    let m = compile(text, &[("functions/glow.wgsl", GLOW)]).unwrap();
    assert_eq!(m.functions.len(), 1);
    let fs = &m.wgsl[m.wgsl.find("fn fs_main").unwrap()..m.wgsl.find("okami_cutoff").unwrap()];
    assert_eq!(fs.matches("= glow_").count(), 1, "both outputs of one call:\n{fs}");
    assert!(fs.contains("v0.color") && fs.contains("v0.amount"), "{fs}");
    // `scale` was left to its default: a slot (M18); `strength` is code (M9).
    assert_eq!(m.uniforms.iter().filter_map(|s| s.default_of.as_deref()).collect::<Vec<_>>(), ["g/scale"]);
    // A number for a vec3 is widened to it.
    assert!(fs.contains("(vec3<f32>(0.5), ") && fs.contains(", 2.0, "), "{fs}");
    // The file's names have its suffix; a field named as one doesn't.
    let code = &m.functions[0].wgsl.as_ref().unwrap().text;
    assert!(code.contains("fn color_") && code.contains("    color: vec3<f32>") && code.contains("Glow_"), "{code}");
    assert!(m.wgsl.contains(code.trim()));
}

#[test]
fn the_code_is_part_of_what_a_shader_is() {
    let text = "domain = \"mesh\"\n[output]\ncolor = { op = \"functions/glow\", a = \"world_normal\" }\n";
    let key = |code: &str| compile(text, &[("functions/glow.wgsl", code)]).unwrap().key;
    let half = "fn glow(a: vec3<f32>) -> vec3<f32> { return a * 0.5; }";
    assert_eq!(key(half), key(half));
    assert_ne!(key(half), key(&half.replace("0.5", "0.6")));
}

#[test]
fn two_files_helpers_dont_clash() {
    let one = "fn half(a: vec3<f32>) -> vec3<f32> { return a * 0.5; }\nfn glow(a: vec3<f32>) -> vec3<f32> { return half(a); }";
    let two = "fn half(a: vec3<f32>) -> vec3<f32> { return a / 2.0; }\nfn dim(a: vec3<f32>) -> vec3<f32> { return half(a); }";
    let text = "domain = \"mesh\"\n[output]\ncolor = { op = \"functions/glow\", a = { op = \"functions/dim\", a = \"world_normal\" } }\n";
    let m = compile(text, &[("functions/glow.wgsl", one), ("functions/dim.wgsl", two)]).unwrap();
    assert_eq!(m.wgsl.matches("fn half_").count(), 2);
}

#[test]
fn a_graph_function_can_call_one_and_a_texture_cant() {
    let glow = "fn glow(a: vec3<f32>) -> vec3<f32> { return a * 0.5; }";
    let twice = "[inputs]\na = \"vec3\"\n[outputs]\nv = \"vec3\"\n[output]\nv = { op = \"functions/glow\", a = { op = \"functions/glow\", a = \"a\" } }\n";
    let files = [("functions/glow.wgsl", glow), ("functions/twice", twice)];
    let m = compile("domain = \"mesh\"\n[output]\ncolor = { op = \"functions/twice\", a = \"world_normal\" }\n", &files).unwrap();
    assert_eq!(m.functions.len(), 1);
    let texture = compile("domain = \"texture\"\n[nodes]\ng = { op = \"functions/glow\", a = [1.0, 0.0, 0.0] }\n[output]\nout = \"g\"\n", &files);
    let error = texture.unwrap_err();
    assert!(error.contains("node `g`") && error.contains("baked on the CPU"), "{error}");
}

#[test]
fn derivatives_are_per_pixel_only_and_never_in_a_branch() {
    let edge = "fn glow(a: f32) -> f32 { return fwidth(a); }";
    let files = [("functions/glow.wgsl", edge)];
    let vertex = "domain = \"mesh\"\n[nodes]\ng = { op = \"functions/glow\", a = \"uv.x\" }\n[output]\ncolor = [1.0, 1.0, 1.0]\noffset = { op = \"vec3\", x = \"g\", y = 0.0, z = 0.0 }\n";
    assert!(compile(vertex, &files).unwrap_err().contains("per vertex"));
    let branch = "domain = \"mesh\"\n[nodes]\ng = { op = \"functions/glow\", a = \"uv.x\" }\nb = { op = \"branch\", if = { op = \"gt\", a = \"uv.y\", b = 0.5 }, then = \"g\", else = 0.0 }\n[output]\ncolor = { op = \"vec3\", x = \"b\", y = 0.0, z = 0.0 }\n";
    let m = compile(branch, &files).unwrap();
    assert!(m.wgsl.find("= glow_").unwrap() < m.wgsl.find("if ").unwrap(), "{}", m.wgsl);
}

#[test]
fn a_calls_output_is_seen_but_nothing_inside() {
    let material =
        MaterialGraph::parse("domain = \"mesh\"\n[nodes]\ng = { op = \"functions/glow\", tint = [1.0, 0.0, 0.0] }\n[output]\ncolor = \"g.color\"\n")
            .unwrap();
    let functions = library(&[("functions/glow.wgsl", GLOW)]);
    let seen = view_node(&material, &functions, "g", Some("amount")).unwrap();
    assert!(compile_material(&seen, &functions).unwrap().wgsl.contains(".amount"));
    assert!(view_node(&material, &functions, "g/lifted", None).unwrap_err().contains("written in WGSL"));
}
