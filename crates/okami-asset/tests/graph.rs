//! Material graphs: reading and checking (docs/design/materials.md, step 1).

use okami_asset::{
    BlendMode, ShaderKind,
    graph::{
        Constant, FunctionGraph, GraphError, Input, MaterialGraph, NoFunctions, ParamDefault, Per, Ref, Signature,
        Type, Typed, check_function, check_material,
    },
};

/// The design's example (§2.1), its function given by signature.
const BRICK: &str = r#"
domain = "mesh"
blend = "opaque"

[parameters]
tint      = { type = "vec3", default = [1.0, 0.9, 0.8] }
roughness = { type = "f32",  default = 0.6, range = [0.0, 1.0] }
albedo    = { type = "texture", default = "textures/brick.png" }
sway      = { type = "f32", default = 0.0, per = "instance" }

[nodes]
uv     = { op = "uv" }
texel  = { op = "sample", texture = "albedo", uv = "uv" }
base   = { op = "mul", a = "texel.rgb", b = "tint" }
up     = { op = "vec3", x = 0.0, y = "sway", z = 0.0 }
lit    = { op = "engine:functions/cook_torrance", base_color = "base",
           roughness = "roughness", metallic = 0.0, normal = "world_normal" }

[output]
color  = "lit"
offset = "up"
"#;

fn cook_torrance(path: &str) -> Result<Signature, String> {
    match path {
        "engine:functions/cook_torrance" => Ok(Signature {
            inputs: vec![
                ("base_color".into(), Type::Vec3, false),
                ("roughness".into(), Type::F32, false),
                ("metallic".into(), Type::F32, true),
                ("normal".into(), Type::Vec3, false),
            ],
            outputs: vec![("color".into(), Type::Vec3)],
        }),
        "functions/split_light" => Ok(Signature {
            inputs: vec![],
            outputs: vec![("diffuse".into(), Type::Vec3), ("specular".into(), Type::Vec3)],
        }),
        other => Err(format!("no function at `{other}`")),
    }
}

fn material(text: &str) -> MaterialGraph {
    MaterialGraph::parse(text).unwrap_or_else(|errors| panic!("{}", show(&errors)))
}

fn checked(text: &str) -> Typed {
    check_material(&material(text), &cook_torrance).unwrap_or_else(|errors| panic!("{}", show(&errors)))
}

/// The errors checking `text` gives, as text.
fn errors_of(text: &str) -> Vec<String> {
    match MaterialGraph::parse(text) {
        Err(errors) => errors.iter().map(ToString::to_string).collect(),
        Ok(m) => match check_material(&m, &cook_torrance) {
            Ok(_) => Vec::new(),
            Err(errors) => errors.iter().map(ToString::to_string).collect(),
        },
    }
}

fn show(errors: &[GraphError]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

/// A mesh material with `nodes` and `color = <color>`.
fn mesh(nodes: &str, color: &str) -> String {
    format!(
        "domain = \"mesh\"\n[parameters]\ntint = {{ type = \"vec3\" }}\n[nodes]\n{nodes}\n[output]\ncolor = {color}\n"
    )
}

#[test]
fn the_designs_example_reads_and_checks() {
    let m = material(BRICK);
    assert_eq!((m.domain, m.blend, m.double_sided), (ShaderKind::Mesh.into(), BlendMode::Opaque, false));
    let names: Vec<_> = m.parameters.iter().map(|p| (p.name.as_str(), p.ty)).collect();
    assert_eq!(
        names,
        [("albedo", Type::Texture), ("roughness", Type::F32), ("sway", Type::F32), ("tint", Type::Vec3)],
        "sorted, as TOML tables are"
    );
    let albedo = &m.parameters[0];
    assert_eq!(albedo.default, ParamDefault::Texture(Some("textures/brick.png".into())));
    assert_eq!(m.parameters[1].range, Some([0.0, 1.0]));
    assert_eq!(m.parameters[2].per, Per::Instance);
    let lit = m.graph.node("lit").unwrap();
    assert!(lit.calls_function());
    assert_eq!(lit.input("metallic"), Some(&Input::Constant(Constant::F32(0.0))));
    assert_eq!(lit.input("normal"), Some(&Input::Ref(Ref::to("world_normal"))));

    let typed = check_material(&m, &cook_torrance).unwrap();
    assert_eq!(typed.ty("texel"), Some(Type::Vec4));
    assert_eq!(typed.ty("base"), Some(Type::Vec3), "texel.rgb × tint");
    assert_eq!(typed.ty("up"), Some(Type::Vec3));
    assert_eq!(typed.outputs("lit").unwrap(), [("color".to_owned(), Type::Vec3)]);
    assert_eq!(typed.ty("uv"), Some(Type::Vec2), "a node named after a stage input shadows it");
}

#[test]
fn nodes_written_inline_get_ids_of_their_own() {
    let typed = checked(&mesh(
        r#"shade = { op = "mul", a = "tint", b = { op = "saturate", x = { op = "dot", a = "world_normal", b = [0.0, 1.0, 0.0] } } }"#,
        r#"{ op = "append", a = "shade", b = 1.0 }"#,
    ));
    assert_eq!(typed.ty("shade.b.x"), Some(Type::F32), "dot");
    assert_eq!(typed.ty("shade.b"), Some(Type::F32), "saturate");
    assert_eq!(typed.ty("shade"), Some(Type::Vec3), "an f32 widens to the vec3");
    assert_eq!(typed.ty("output.color"), Some(Type::Vec4), "vec3 appended with an f32");
}

const LAMBERT_BODY: &str = r#"
[nodes.direct]
op   = "for_each"
over = "lights"
init = [0.0, 0.0, 0.0]

[nodes.direct.body]
l       = { op = "light_direction", light = "item", position = "world_position" }
n_dot_l = { op = "saturate", x = { op = "dot", a = "world_normal", b = "l" } }
next    = { op = "add", a = "acc", b = { op = "mul", a = "item.color", b = "n_dot_l" } }

[nodes.direct.output]
acc = "next"
"#;

#[test]
fn for_each_folds_its_body_over_the_lights() {
    let text = format!("domain = \"mesh\"\n{LAMBERT_BODY}\n[output]\ncolor = \"direct\"\n");
    let m = material(&text);
    let direct = m.graph.node("direct").unwrap();
    let body = direct.body.as_ref().unwrap();
    let ids: Vec<_> = body.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["l", "n_dot_l.x", "n_dot_l", "next.b", "next"], "inline nodes stay in the body");

    let typed = check_material(&m, &NoFunctions).unwrap();
    assert_eq!(typed.ty("direct"), Some(Type::Vec3), "acc's type, init's");
    assert_eq!(typed.ty("direct/l"), Some(Type::Vec3));
    assert_eq!(typed.ty("direct/next.b"), Some(Type::Vec3), "item.color × n_dot_l");
    assert_eq!(typed.ty("direct/next"), Some(Type::Vec3));
}

#[test]
fn a_function_reads_and_checks_against_its_inputs_and_outputs() {
    let text = format!(
        r#"
[inputs]
base_color = "vec3"
normal     = "vec3"
position   = {{ type = "vec3", default = [0.0, 0.0, 0.0] }}

[outputs]
color = "vec3"
{}
[output]
color = {{ op = "mul", a = "base_color", b = "direct" }}
"#,
        LAMBERT_BODY.replace("\"world_position\"", "\"position\"").replace("\"world_normal\"", "\"normal\"")
    );
    let function = FunctionGraph::parse(&text).unwrap_or_else(|e| panic!("{}", show(&e)));
    let signature = function.signature();
    assert_eq!(
        signature.inputs,
        [
            ("base_color".into(), Type::Vec3, false),
            ("normal".into(), Type::Vec3, false),
            ("position".into(), Type::Vec3, true)
        ]
    );
    assert_eq!(signature.outputs, [("color".into(), Type::Vec3)]);
    let typed = check_function(&function, &NoFunctions).unwrap_or_else(|e| panic!("{}", show(&e)));
    assert_eq!(typed.ty("output.color"), Some(Type::Vec3));

    // Declared but not wired, and wired but not declared.
    let errors = FunctionGraph::parse("[outputs]\na = \"f32\"\n[output]\nb = 1.0\n").unwrap_err();
    let errors: Vec<_> = errors.iter().map(ToString::to_string).collect();
    assert_eq!(
        errors,
        ["output `a`: output `a` isn't wired in `[output]`", "output `b`: `b` isn't one of the `[outputs]`"]
    );
}

#[test]
fn type_errors_name_the_node_and_input() {
    assert_eq!(
        errors_of(&mesh(r#"bad = { op = "add", a = [1.0, 2.0], b = "tint" }"#, "\"bad\"")),
        ["node `bad`, input `a`: vec2 doesn't go with vec3"]
    );
    assert_eq!(
        errors_of(&mesh(r#"s = { op = "sample", texture = "tint", uv = "uv" }"#, "\"s\"")),
        ["node `s`, input `texture`: a texture parameter, not vec3"]
    );
    assert_eq!(
        errors_of(&mesh(r#"c = { op = "branch", if = 1.0, then = "tint", else = "tint" }"#, "\"c\"")),
        ["node `c`, input `if`: a bool, not f32"]
    );
    assert_eq!(
        errors_of(&mesh(r#"n = { op = "normalize", x = 2.0 }"#, "\"tint\"")),
        ["node `n`: `normalize` is for vectors, not f32"],
        "a node no output reaches is checked too"
    );
}

#[test]
fn ops_and_inputs_that_dont_exist_are_named() {
    assert_eq!(
        errors_of(&mesh(r#"x = { op = "blend", a = 1.0 }"#, "\"tint\"")),
        ["node `x`: no op `blend` (a built-in op, or a function's path: `functions/blend`)"]
    );
    assert_eq!(
        errors_of(&mesh(r#"x = { op = "add", a = 1.0, c = 2.0 }"#, "\"tint\"")),
        [
            "node `x`, input `c`: `add` has no input `c` (it takes a, b)",
            "node `x`, input `b`: missing (`add` takes a, b)"
        ]
    );
    assert_eq!(
        errors_of(&mesh(r#"x = { op = "mul", a = "tnit", b = 2.0 }"#, "\"x\"")),
        ["node `x`, input `a`: `tnit` isn't a node, parameter or stage input here"]
    );
    assert_eq!(
        errors_of(&mesh(r#"x = { op = "functions/missing" }"#, "\"tint\"")),
        ["node `x`: `functions/missing`: no function at `functions/missing`"]
    );
    assert_eq!(
        errors_of(&mesh(
            r#"lit = { op = "engine:functions/cook_torrance", base_color = "tint", normal = "world_normal" }"#,
            "\"lit\""
        )),
        ["node `lit`, input `roughness`: missing: a f32"],
        "metallic has a default; roughness doesn't"
    );
}

#[test]
fn references_reach_outputs_fields_and_swizzles() {
    let both = |color: &str| mesh(r#"two = { op = "functions/split_light" }"#, color);
    assert_eq!(checked(&both("\"two.specular\"")).ty("two"), None, "two outputs: no single type");
    assert_eq!(
        errors_of(&both("\"two\"")),
        ["output `color`: `two` has several outputs: name one (`two.diffuse`, `two.specular`)"]
    );
    assert!(errors_of(&mesh("", "{ op = \"append\", a = \"tint.zyx\", b = \"tint.r\" }")).is_empty());
    assert_eq!(errors_of(&mesh("", "\"tint.xyzw\"")), ["output `color`: `tint.xyzw`: a vec3 has no `w`"]);
    assert_eq!(
        errors_of(&mesh("", "\"tint.xg\"")),
        ["output `color`: `tint.xg`: `xg` isn't an output or a swizzle (`xyz`, `rgb`, `x`)"]
    );
    assert_eq!(errors_of(&mesh("", "\"tint.x.y\"")), ["output `color`: `tint.x.y`: nothing after a swizzle"]);
    assert_eq!(
        errors_of(&mesh(r#"c = { op = "mul", a = "item.color", b = 1.0 }"#, "\"c\"")),
        ["node `c`, input `a`: `item` isn't a node, parameter or stage input here"],
        "`item` only in a body"
    );
}

#[test]
fn cycles_and_clashes_are_refused() {
    assert_eq!(
        errors_of(&mesh("a = { op = \"add\", a = \"b\", b = 1.0 }\nb = { op = \"add\", a = \"a\", b = 1.0 }", "\"a\"")),
        ["node `a`: is part of a cycle: it depends on itself"]
    );
    assert_eq!(
        errors_of(&mesh("tint = { op = \"uv\" }", "[1.0, 0.0, 0.0]")),
        ["node `tint`: `tint` is also a parameter: rename one"]
    );
}

#[test]
fn a_bodys_output_and_names_are_checked() {
    let body = |init: &str, acc: &str, extra: &str| {
        format!(
            "domain = \"sky\"\n[nodes.sum]\nop = \"for_each\"\nover = \"lights\"\ninit = {init}\n[nodes.sum.body]\n{extra}\n[nodes.sum.output]\nacc = {acc}\n[output]\ncolor = [0.0, 0.0, 0.0]\n"
        )
    };
    assert!(errors_of(&body("0.0", "{ op = \"add\", a = \"acc\", b = \"item.intensity\" }", "")).is_empty());
    assert_eq!(errors_of(&body("0.0", "\"item.color\"", "")), ["node `sum`, input `acc`: a f32 (as init), not vec3"]);
    assert_eq!(
        errors_of(&body("0.0", "\"acc\"", "item = { op = \"time\" }")),
        ["node `sum/item`: `item` is the body's own name: rename the node"]
    );
    assert_eq!(
        errors_of(&body("0.0", "\"item.colour\"", "")),
        ["node `sum`, input `acc`: a light has color, intensity, position, direction, range, not `colour`"]
    );
    let over_time = "domain = \"sky\"\n[nodes.s]\nop = \"for_each\"\nover = \"time\"\ninit = 0.0\n[nodes.s.body]\n[nodes.s.output]\nacc = \"acc\"\n[output]\ncolor = [0.0, 0.0, 0.0]\n";
    assert_eq!(errors_of(over_time), ["node `s`, input `over`: a list (`lights`), not f32"]);
}

#[test]
fn outputs_are_checked_against_the_domain() {
    assert_eq!(
        errors_of("domain = \"sky\"\n[output]\ncolor = [1.0, 0.0, 0.0]\noffset = [0.0, 0.0, 0.0]\n"),
        ["output `offset`: a sky material's outputs are color"]
    );
    assert_eq!(
        errors_of("domain = \"sprite\"\n[output]\ncolor = true\n"),
        ["output `color`: a vec3 or vec4, not bool"]
    );
    assert!(errors_of("domain = \"sprite\"\n[output]\ncolor = 0.5\n").is_empty(), "an f32 widens: grey");
    assert_eq!(
        errors_of("domain = \"text\"\n[output]\nopacity = 1.0\n"),
        ["output `color`: no `color`: what the material draws"]
    );
    assert_eq!(
        errors_of("domain = \"mesh\"\n[output]\ncolor = [1.0, 1.0, 1.0, 1.0]\nopacity = 0.5\n"),
        [
            "output `opacity`: `color` is a vec4, whose alpha is the opacity: leave `opacity` out, or make `color` a vec3"
        ]
    );
}

#[test]
fn the_files_shape_is_checked_and_every_problem_reported() {
    let errors = errors_of(
        r#"
domain = "volume"
colour = 1
[parameters]
a = { type = "vec3", default = 1.0 }
b = { type = "matrix" }
c = { type = "texture", per = "instance" }
[nodes]
x = { a = 1.0 }
y = { op = "add", a = "1st", b = ["one", "two"] }
"#,
    );
    assert_eq!(
        errors,
        [
            "unknown key `colour` (a graph has domain, [parameters], [nodes], [output], [layout], [comments]; a material blend and double_sided; a texture size, srgb, mips and [textures])",
            "`domain` is one of \"mesh\", \"skinned\", \"sky\", \"sprite\", \"text\", \"terrain\", \"post\", \"texture\"",
            // In the file's key order: TOML tables are sorted.
            "node `x`: no `op`: what the node does (`\"mul\"`, `\"functions/lambert\"`)",
            "node `y`, input `a`: `1st` isn't a reference (`node`, `node.output`, `param.xyz`)",
            "node `y`, input `b`: a number, 2 to 4 numbers, true/false, a reference (\"node\") or a node ({ op = .. })",
            "parameter `a`: `default` isn't a vec3",
            "parameter `b`: `type` is \"f32\", \"vec2\", \"vec3\", \"vec4\", \"bool\" or \"texture\"",
            "parameter `c`: `per` is \"material\" or \"instance\" (not for textures)",
        ]
    );
    assert_eq!(
        errors_of("blend = \"opaque\"\n"),
        ["no `domain`: what it makes (\"mesh\", \"skinned\", \"sky\", \"sprite\", \"text\", \"terrain\", \"post\", \"texture\")"]
    );
    assert_eq!(errors_of("domain = \"mesh\"\nnodes = 1\n"), ["`[nodes]` is a table"]);
}

#[test]
fn every_error_is_found_not_only_the_first() {
    let errors = errors_of(&mesh(
        "a = { op = \"add\", a = [1.0, 2.0], b = \"tint\" }\nb = { op = \"nope\" }\nc = { op = \"dot\", a = \"tint\", b = \"a\" }",
        "\"missing\"",
    ));
    assert_eq!(
        errors,
        [
            "node `a`, input `a`: vec2 doesn't go with vec3",
            "node `b`: no op `nope` (a built-in op, or a function's path: `functions/nope`)",
            "output `color`: `missing` isn't a node, parameter or stage input here",
        ],
        "c depends on the broken a: not reported again"
    );
}

#[test]
fn choices_and_comparisons_type() {
    let typed = checked(&mesh(
        r#"
up   = { op = "gt", a = "world_normal.y", b = 0.0 }
both = { op = "and", a = "up", b = { op = "not", x = false } }
pick = { op = "select", if = "both", then = "tint", else = 0.5 }
skip = { op = "branch", if = "up", then = "pick", else = [0.0, 0.0, 0.0] }
"#,
        "\"skip\"",
    ));
    assert_eq!(typed.ty("up"), Some(Type::Bool));
    assert_eq!(typed.ty("both"), Some(Type::Bool));
    assert_eq!(typed.ty("pick"), Some(Type::Vec3), "an f32 else widens");
    assert_eq!(typed.ty("skip"), Some(Type::Vec3));
}

#[test]
fn comments_are_on_a_node_or_free_and_the_compiler_ignores_them() {
    let text = format!(
        "{}\n[comments]\nwhy = {{ text = \"Half as bright\", node = \"base\" }}\nlonely = {{ text = \"Free\" }}\n",
        mesh("base = { op = \"mul\", a = [1.0, 1.0, 1.0], b = 0.5 }", "\"base\"")
    );
    let m = material(&text);
    assert_eq!(m.comments.len(), 2);
    let why = m.comments.iter().find(|c| c.id == "why").unwrap();
    assert_eq!((why.text.as_str(), why.node.as_deref()), ("Half as bright", Some("base")));
    assert_eq!(m.comments.iter().find(|c| c.id == "lonely").unwrap().node, None);
    assert!(errors_of(&text).is_empty());

    let bad = format!(
        "{}\n[comments]\na = {{ node = \"base\" }}\nb = \"text\"\nc = {{ text = \"x\", at = 1 }}\n",
        mesh("", "[1.0, 1.0, 1.0]")
    );
    let errors = errors_of(&bad);
    assert!(errors.iter().any(|e| e.contains("comment `a`: no `text`")), "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("comment `b`: a table")), "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("comment `c`: unknown key `at`")), "{errors:?}");
    let function = FunctionGraph::parse(
        "[inputs]\nx = \"f32\"\n[outputs]\ny = \"f32\"\n[output]\ny = \"x\"\n[comments]\nc = { text = \"Passes x\" }\n",
    )
    .unwrap_or_else(|e| panic!("{}", show(&e)));
    assert_eq!(function.comments[0].text, "Passes x");
}
