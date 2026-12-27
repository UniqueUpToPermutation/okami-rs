//! A node's value, seen (graph::view_node): a material changed to draw one
//! of its nodes as its colour, for the inspector's preview.

use okami_asset::{
    BlendMode,
    graph::{EngineOnly, Library, MaterialGraph, Point, Value, compile_material, evaluate, view_node},
};

const MATERIAL: &str = r#"
domain = "mesh"
blend = "alpha"

[nodes]
h     = { op = "mul", a = "uv.x", b = 2.0 }
both  = { op = "vec2", x = "h", y = 0.25 }
board = { op = "engine:functions/checker", cells = [2.0, 2.0] }
lit   = { op = "vec3", x = "h", y = 0.0, z = 1.0 }

[output]
color   = "lit"
opacity = 0.5
"#;

/// The colour `node` (its `output`) is drawn with at `uv`.
fn seen(node: &str, output: Option<&str>, uv: [f32; 2]) -> Vec<f32> {
    let material = MaterialGraph::parse(MATERIAL).unwrap();
    let functions = Library::new(EngineOnly);
    let view = view_node(&material, &functions, node, output).unwrap();
    assert_eq!(view.blend, BlendMode::Opaque, "not seen through");
    assert!(!view.graph.output.iter().any(|(n, _)| n == "opacity"));
    let compiled = compile_material(&view, &functions).unwrap();
    let values = evaluate(&compiled, &Point::default().with("uv", Value::vec2(uv.into())));
    values["color"].floats().to_vec()
}

#[test]
fn a_node_is_drawn_as_the_colour() {
    // A number: grey.
    assert_eq!(seen("h", None, [0.25, 0.5]), [0.5, 0.5, 0.5]);
    // A vec2: red and green.
    assert_eq!(seen("both", None, [0.25, 0.5]), [0.5, 0.25, 0.0]);
    // A vec3: itself; a function's output by name.
    assert_eq!(seen("lit", None, [0.25, 0.5]), [0.5, 0.0, 1.0]);
    assert_eq!(seen("board", Some("value"), [0.75, 0.25]), [1.0, 1.0, 1.0]);
}

#[test]
fn what_cant_be_seen_is_said() {
    let material = MaterialGraph::parse(MATERIAL).unwrap();
    let functions = Library::new(EngineOnly);
    let err = |node, output| view_node(&material, &functions, node, output).unwrap_err();
    assert!(err("nope", None).contains("no node `nope`"));
    assert!(err("board", Some("colour")).contains("no output `colour`"));
}

/// A node inside a function (owner: "I can't preview things in
/// functions"): `call/node`, as that call computes it: its inputs the
/// call's, or the function's defaults.
#[test]
fn a_node_inside_a_call_is_seen_as_the_call_computes_it() {
    let material = MaterialGraph::parse(
        r#"
domain = "mesh"

[nodes]
r   = { op = "functions/remap", x = "uv.x", from_high = 2.0, to_high = 10.0 }
lit = { op = "vec3", x = "r", y = 0.0, z = 0.0 }

[output]
color = "lit"
"#,
    )
    .unwrap();
    let remap = r#"
[inputs]
x         = "f32"
from_low  = { type = "f32", default = 0.0 }
from_high = { type = "f32", default = 1.0 }
to_high   = { type = "f32", default = 1.0 }
[outputs]
x = "f32"
[nodes]
t = { op = "div", a = { op = "sub", a = "x", b = "from_low" }, b = { op = "sub", a = "from_high", b = "from_low" } }
[output]
x = { op = "mul", a = "t", b = "to_high" }
"#;
    let functions = Library::new(std::collections::BTreeMap::from([("functions/remap".to_owned(), remap.to_owned())]));
    let seen = |node: &str| {
        let view = view_node(&material, &functions, node, None).unwrap();
        let compiled = compile_material(&view, &functions).unwrap();
        let values = evaluate(&compiled, &Point::default().with("uv", Value::vec2([0.5, 0.5].into())));
        values["color"].floats().to_vec()
    };
    // t = (x - from_low) / (from_high - from_low): 0.5 / 2.
    assert_eq!(seen("r/t"), [0.25, 0.25, 0.25]);
    // What read the call still reads its output (lit = remapped x, 2.5).
    assert_eq!(seen("lit"), [2.5, 0.0, 0.0]);
    let (inlined, id) = okami_asset::graph::inline_call(&material, &functions, "r/t").unwrap();
    assert_eq!(id, "r__t");
    assert!(inlined.graph.node("r").is_none(), "the call is its nodes now");
    let err = |node| view_node(&material, &functions, node, None).unwrap_err();
    assert!(err("lit/x").contains("isn't a function call"));
    assert!(err("r/nope").contains("has no node `nope`"));
}
