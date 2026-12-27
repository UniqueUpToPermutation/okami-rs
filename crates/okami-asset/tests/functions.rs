//! Material functions: the library, and calls compiled as composites of
//! the function's blocks (docs/design/materials.md step 2,
//! material-blocks.md B5).

use std::collections::BTreeMap;

use okami_asset::graph::{
    EngineOnly, FunctionGraph, FunctionGraphs, GraphError, InputDefault, Library, MaterialGraph, engine_functions,
    check_material, compile_keys, compile_material,
};

fn show(errors: &[GraphError]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

fn library(files: &[(&str, &str)]) -> Library<BTreeMap<String, String>> {
    Library::new(files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect())
}

/// A shading model as a graph, with a `for_each` over the lights.
const SHADING: (&str, &str) = ("functions/blinn_phong", include_str!("files/blinn_phong.function.toml"));

/// `text` read, checked and compiled: the keys of the blocks compiling it
/// built (a call's: its function's, prefixed with the call's).
fn compiled(text: &str, library: &Library<BTreeMap<String, String>>) -> Vec<String> {
    let material = MaterialGraph::parse(text).unwrap_or_else(|e| panic!("{}", show(&e)));
    check_material(&material, library).unwrap_or_else(|e| panic!("{}", show(&e)));
    compile_material(&material, library).unwrap_or_else(|e| panic!("{}", show(&e)));
    compile_keys(&material, library)
}

fn has(keys: &[String], key: &str) -> bool {
    keys.iter().any(|k| k == key)
}

#[test]
fn the_engines_functions_read_and_check() {
    let library = Library::new(EngineOnly);
    let all = engine_functions();
    assert!(all.len() > 20 && all.contains(&"engine:functions/noise".to_owned()), "{all:?}");
    for path in &all {
        let function = library.function(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert!(!function.outputs.is_empty(), "{path}");
    }
    assert!(library.dependencies().is_empty(), "the engine's aren't files");
}

#[test]
fn a_call_is_a_composite_of_the_functions_blocks() {
    let library = library(&[SHADING]);
    let text = r#"
domain = "mesh"
[parameters]
tint = { type = "vec3", default = [1.0, 0.5, 0.25] }
[nodes]
lit = { op = "functions/blinn_phong", base_color = "tint", normal = "world_normal" }
[output]
color = "lit.color.rgb"
"#;
    let material = MaterialGraph::parse(text).unwrap();
    check_material(&material, &library).unwrap_or_else(|e| panic!("{}", show(&e)));
    compile_material(&material, &library).unwrap_or_else(|e| panic!("{}", show(&e)));
    let keys = compile_keys(&material, &library);
    for key in ["lit/base_color", "lit/normal", "lit/position", "lit/position.default", "lit/light", "lit.color"] {
        assert!(has(&keys, key), "{key}: inputs (position: its default), the function's nodes, its output: {keys:?}");
    }
    assert!(keys.iter().any(|k| k.starts_with("lit/light/")), "the loop's body, inside the call: {keys:?}");
    assert!(has(&keys, "tint") && has(&keys, "world_normal"), "the material's own sources: {keys:?}");
}

/// A call inside a function's body makes nodes named after it (`f/f0`);
/// the function's own nodes, prefixed by the call into it (`f/` + `f0`),
/// mustn't be captured by them.
#[test]
fn a_calls_prefix_cant_collide_with_a_bodys_names() {
    let library = library(&[(
        "functions/outer",
        r#"
[outputs]
v = "vec3"
[nodes]
f0 = { op = "value", x = [0.25, 0.25, 0.25] }
[nodes.loop]
op   = "for_each"
over = "lights"
init = [0.0, 0.0, 0.0]
[nodes.loop.body]
f    = { op = "engine:functions/fresnel_schlick", f0 = "f0", cos_theta = 1.0 }
next = { op = "add", a = "acc", b = "f" }
[nodes.loop.output]
acc = "next"
[output]
v = "loop"
"#,
    )]);
    // The material's call is named `f`, as the body's is.
    let keys =
        compiled("domain = \"mesh\"\n[nodes]\nf = { op = \"functions/outer\" }\n[output]\ncolor = \"f\"\n", &library);
    assert!(has(&keys, "f/f0"), "the function's own `f0`: {keys:?}");
    assert!(has(&keys, "f/loop/f/f0"), "the body's call's input, inside the loop and the call: {keys:?}");
}

#[test]
fn a_functions_stage_inputs_cant_be_captured_by_the_callers_nodes() {
    let library =
        library(&[("functions/pulse", "[outputs]\nv = \"f32\"\n[output]\nv = { op = \"sin\", x = \"time\" }\n")]);
    let keys = compiled(
        r#"
domain = "sky"
[nodes]
time  = { op = "value", x = 5.0 }
pulse = { op = "functions/pulse" }
[output]
color = { op = "mul", a = [1.0, 1.0, 1.0], b = { op = "add", a = "pulse", b = "time" } }
"#,
        &library,
    );
    assert!(has(&keys, "pulse/time"), "the function's `time`: a stage input of its own, not the material's node");
    assert!(has(&keys, "pulse/output.v") && has(&keys, "time"), "{keys:?}");
    assert_eq!(library.dependencies(), ["functions/pulse"]);
}

#[test]
fn functions_call_functions_and_calls_in_bodies_expand() {
    let library = library(&[
        SHADING,
        (
            "functions/shade",
            "[inputs]\nc = \"vec3\"\n[outputs]\ncolor = \"vec3\"\n[nodes]\nl = { op = \"functions/blinn_phong\", base_color = \"c\", normal = \"world_normal\" }\n[output]\ncolor = \"l\"\n",
        ),
        (
            "functions/split",
            "[inputs]\nlight = \"light\"\n[outputs]\nwarm = \"vec3\"\ncold = \"vec3\"\n[output]\nwarm = \"light.color\"\ncold = { op = \"mul\", a = \"light.color\", b = 0.5 }\n",
        ),
    ]);
    let keys = compiled(
        r#"
domain = "mesh"
[nodes]
outer = { op = "functions/shade", c = [1.0, 1.0, 1.0] }

[nodes.sum]
op   = "for_each"
over = "lights"
init = [0.0, 0.0, 0.0]
[nodes.sum.body]
parts = { op = "functions/split", light = "item" }
next  = { op = "add", a = "acc", b = { op = "add", a = "parts.cold", b = "outer" } }
[nodes.sum.output]
acc = "next"

[output]
color = "sum"
"#,
        &library,
    );
    assert!(has(&keys, "outer/l/light"), "a call inside a function: two prefixes: {keys:?}");
    assert!(has(&keys, "outer.color"), "{keys:?}");
    assert!(has(&keys, "sum/parts/light") && has(&keys, "sum/parts.cold"), "a call in a body: {keys:?}");
    assert_eq!(library.dependencies(), ["functions/blinn_phong", "functions/shade", "functions/split"]);
}

#[test]
fn a_function_that_calls_itself_is_refused() {
    let library = library(&[
        ("functions/a", "[outputs]\nv = \"f32\"\n[nodes]\nb = { op = \"functions/b\" }\n[output]\nv = \"b\"\n"),
        ("functions/b", "[outputs]\nv = \"f32\"\n[nodes]\na = { op = \"functions/a\" }\n[output]\nv = \"a\"\n"),
    ]);
    let material =
        MaterialGraph::parse("domain = \"sky\"\n[nodes]\nx = { op = \"functions/a\" }\n[output]\ncolor = \"x\"\n")
            .unwrap();
    let errors: Vec<String> =
        check_material(&material, &library).unwrap_err().iter().map(ToString::to_string).collect();
    assert_eq!(
        errors,
        [
            "node `x`: `functions/a`: broken: node `b`: `functions/b`: broken: node `a`: `functions/a`: calls itself (functions/a → functions/b → functions/a)"
        ]
    );
}

#[test]
fn broken_and_missing_functions_are_named() {
    let library = library(&[("functions/bad", "[outputs]\nv = \"f32\"\n[output]\nv = { op = \"nope\" }\n")]);
    let errors = |op: &str| {
        let material = MaterialGraph::parse(&format!(
            "domain = \"sky\"\n[nodes]\nx = {{ op = \"{op}\" }}\n[output]\ncolor = \"x\"\n"
        ))
        .unwrap();
        check_material(&material, &library).unwrap_err().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    assert_eq!(
        errors("functions/bad"),
        [
            "node `x`: `functions/bad`: broken: node `output.v`: no op `nope` (a built-in op, or a function's path: `functions/nope`)"
        ]
    );
    assert_eq!(errors("functions/gone"), ["node `x`: `functions/gone`: no function at `functions/gone`"]);
    assert_eq!(
        errors("functions/../secret"),
        ["node `x`: `functions/../secret`: `functions/../secret` isn't a path in the content folder"]
    );
    assert!(errors("engine:functions/fancy")[0].starts_with("node `x`: `engine:functions/fancy`: the engine has no such function (it has engine:functions/blinn_phong, "));
    assert!(errors("engine:functions/fancy")[0].contains("engine:functions/lambert"), "those in WGSL too");
    assert!(errors("engine:functions/fancy")[0].contains("engine:functions/noise"), "and in Rust");
}

#[test]
fn an_inputs_default_can_be_a_stage_input_of_its_type() {
    let read = |inputs: &str| {
        FunctionGraph::parse(&format!("[inputs]\n{inputs}\n[outputs]\nv = \"vec3\"\n[output]\nv = \"p\"\n"))
            .map(|f| f.inputs[0].default.clone())
            .map_err(|e| show(&e))
    };
    assert_eq!(
        read("p = { type = \"vec3\", default = \"world_position\" }"),
        Ok(Some(InputDefault::Stage("world_position".into())))
    );
    for bad in ["\"uv\"", "\"nonsense\""] {
        let err = read(&format!("p = {{ type = \"vec3\", default = {bad} }}")).unwrap_err();
        assert!(err.contains("`default` isn't a vec3"), "{bad}: {err}");
    }
}
