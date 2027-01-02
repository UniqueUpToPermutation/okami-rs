//! A generator file's output or a material function, described for its
//! inspector (docs/design/materials.md §9, docs/design/scene-generators.md).
//!
//! `okami-content-builder --inspect <file>` prints a [`MaterialInspection`]
//! as JSON: for a `.gen.toml` (`#<generator>.<output>` after it, or its
//! first) the graph making that output; for a `.function.toml`, one with
//! [`MaterialInspection::function`] set. The VS Code extension hands it to the
//! material inspector (`okami-webview`'s `material` app), which draws the
//! graph, the bindings, the shader and the errors. Plain data, so it builds
//! for WebAssembly. Values are text, as the files write them: the inspector
//! only shows them.

use serde::{Deserialize, Serialize};

/// Everything the inspector shows about one material, or one function.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialInspection {
    /// The file, relative to the content folder
    /// (`scenes/main.gen.toml`, `functions/rim.function.toml`).
    pub path: String,
    /// A generator file's output inspected (`rock.albedo`), its kind
    /// (`texture`, `material`, `mesh`), and every output the file makes
    /// (in the order it writes them): what can be inspected instead.
    /// Empty for a function.
    pub output: String,
    pub kind: String,
    pub outputs: Vec<InspectedGeneratorOutput>,
    /// Set when the file is a function: its path (`functions/rim`), inputs
    /// and outputs (and `error` if it doesn't check). Then `graph` is the
    /// function's, `parameters` its inputs (with their defaults), and
    /// `domain`, `blend` and `compiled` are empty: a function compiles only
    /// inside a material.
    pub function: Option<InspectedFunction>,
    /// `"mesh"`, `"sprite"`, ...; empty when the file didn't parse.
    pub domain: String,
    /// `"opaque"`, `"alpha"` or `"additive"`.
    pub blend: String,
    pub double_sided: bool,
    pub parameters: Vec<InspectedParameter>,
    /// Of particles: the tracks their functions take (docs/design/particles.md).
    pub tracks: Vec<InspectedTrack>,
    /// Of particles: which functions move them.
    pub effect: Option<InspectedEffect>,
    /// The graph as written; `None` when the file didn't parse.
    pub graph: Option<InspectedGraph>,
    /// The functions it calls, directly or not, each once, by path; of
    /// particles, every one that could be theirs.
    pub functions: Vec<InspectedFunction>,
    /// `None` when it didn't compile (then `errors` says why).
    pub compiled: Option<CompiledInspection>,
    /// Every problem found, each naming the node and input it's about
    /// when it's about one.
    pub errors: Vec<InspectionError>,
    /// The blocks compiling it builds (docs/design/material-blocks.md §3):
    /// one workstream, a block per node (a call a composite of its
    /// function's), stepped once. Each of `graph`'s nodes names its block
    /// ([`InspectedNode::block`]). `None` when the file didn't parse.
    pub blocks: Option<crate::EngineGraph>,
}

/// A track a particles' function takes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedTrack {
    pub name: String,
    /// `"f32"`, `"vec3"`, ...
    pub ty: String,
    /// What it plays while the effect gives it none.
    pub keys: Vec<okami_animation::Key>,
}

/// The functions of a particle effect, as last saved: in
/// [`MaterialInspection::functions`], with every other particles' function
/// there is to choose, the engine's and the content folder's.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedEffect {
    /// Paths (`engine:particles/start`, `particles/embers_update`): what
    /// runs once for each particle, and what moves it every frame.
    pub start: String,
    pub update: String,
}

/// The settings a preview of a variable of an effect's functions takes: the
/// values drawn black and white (okami-asset's `graph::SEEN_RANGE`).
pub const SEEN_RANGE: [&str; 2] = ["okami_low", "okami_high"];

/// One output of a generator file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedGeneratorOutput {
    /// `<generator>.<output>`.
    pub name: String,
    /// `texture`, `material` or `mesh`.
    pub kind: String,
}

/// One of a material's parameters.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedParameter {
    pub name: String,
    /// `"f32"`, `"vec3"`, `"texture"`, ...
    pub ty: String,
    /// Its default: a value (`[1.0, 0.5, 0.2]`) or a texture's path
    /// (empty: white).
    pub default: String,
    /// The default as numbers, when it's a value.
    pub value: Option<InspectedValue>,
    /// `"material"` or `"instance"`.
    pub per: String,
    /// A texture that stays sharp magnified (`filter = "nearest"`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sharp: bool,
}

/// A graph: nodes, and the outputs wired to them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedGraph {
    pub nodes: Vec<InspectedNode>,
    /// The graph's outputs (a material's `color`, a function's outputs, a
    /// body's `acc`, a compiled stage's outputs).
    pub outputs: Vec<InspectedPort>,
    /// The file's `[layout]`, every entry: where the inspector draws each
    /// box, by the name it saves it under (a node's id, `output`, a
    /// parameter's or stage input's name, a constant's `<node>.<input>`).
    /// Empty but in the file's own graph.
    pub layout: Vec<(String, [f32; 2])>,
    /// The file's `[comments]`, every one (a body's ids start `<node>/`).
    /// Empty but in the file's own graph.
    pub comments: Vec<InspectedComment>,
}

/// A note in a graph: on a node (drawn above it), or free (placed by the
/// layout's `"#<id>"`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedComment {
    pub id: String,
    pub text: String,
    /// The node it's on, by id.
    pub node: Option<String>,
}

impl InspectedGraph {
    pub fn node(&self, id: &str) -> Option<&InspectedNode> {
        self.nodes.iter().find(|n| n.id == id)
    }
}

/// A node: its op, its inputs and outputs, and where it runs.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedNode {
    /// Its id in the file (`base`, `n_dot_l.x` for one written inline), or
    /// in a compiled stage its value (`v3`).
    pub id: String,
    /// A built-in op (`"mul"`) or a function's path (`"functions/rim"`).
    pub op: String,
    /// What the op does (a built-in op's), for a tooltip.
    pub doc: String,
    /// Every input it has, wired or not: a function call's inputs left to
    /// their defaults too (`from` is `None`, `source` says the default).
    pub inputs: Vec<InspectedPort>,
    /// Its outputs: a built-in op's one (`out`), a function's each.
    pub outputs: Vec<InspectedOutput>,
    /// The stages it runs in (`"vertex"`, `"fragment"`, or both), as far as
    /// the material's graph says; empty inside a function, whose stages
    /// are its caller's.
    pub stages: Vec<String>,
    /// A `for_each`'s body, or a compiled `branch`'s two sides.
    pub body: Option<Box<InspectedGraph>>,
    /// Where the file's `[layout]` puts it.
    pub position: Option<[f32; 2]>,
    /// The block it is, by id in [`MaterialInspection::blocks`]; empty
    /// when it has none (a compiled stage's nodes).
    pub block: String,
}

/// One of a node's outputs.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedOutput {
    pub name: String,
    /// `"vec3"`; empty when unknown (a graph that doesn't check).
    pub ty: String,
}

/// An input (or a graph's output) and where its value comes from.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedPort {
    pub name: String,
    /// The type of the value it gets (`"vec3"`); empty when unknown.
    pub ty: String,
    /// As the file writes it: a reference (`texel.rgb`, `tint`, `uv`), a
    /// constant (`0.5`), or for an input left out, its default
    /// (`default 0.5`).
    pub source: String,
    /// Where the value comes from; `None` for an input left out.
    pub from: Option<PortSource>,
}

impl InspectedPort {
    /// The node of the same graph it's wired to, if any.
    pub fn node(&self) -> Option<&str> {
        match &self.from {
            Some(PortSource::Node { node, .. }) => Some(node),
            _ => None,
        }
    }
}

/// Where an input's value comes from. `path` is what follows: a light's
/// field, a swizzle (`["rgb"]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PortSource {
    /// An output of a node of the same graph.
    Node {
        node: String,
        output: String,
        #[serde(default)]
        path: Vec<String>,
    },
    /// A constant written in place.
    Constant { value: InspectedValue },
    /// A material's parameter, a function's input, or in a compiled stage a
    /// slot (`s0`, `i0`, `texture0`).
    Parameter {
        name: String,
        #[serde(default)]
        path: Vec<String>,
    },
    /// What the stage gives (`uv`, `time`, `world_normal`), a body's `item`
    /// or `acc`, or in a compiled stage a varying (`var0`).
    Stage {
        name: String,
        #[serde(default)]
        path: Vec<String>,
        /// Its own type, before `path` (`uv`: `"vec2"`, though `uv.x` is an
        /// `f32`); empty when unknown.
        #[serde(default)]
        ty: String,
    },
    /// In a body: a node of the graph around it.
    Outer {
        node: String,
        #[serde(default)]
        path: Vec<String>,
    },
}

/// A value: its type and its numbers (a `bool` is 0 or 1).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedValue {
    pub ty: String,
    pub values: Vec<f32>,
}

/// A function a graph calls, or a built-in op whose Rust can be read
/// (`path` is the op, `tuft`, then; `graph` empty).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedFunction {
    /// `"functions/rim"`, `"engine:functions/lambert"`.
    pub path: String,
    /// Its file in the content folder (`"functions/rim.wgsl"`); `None` for
    /// the engine's, and when it couldn't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Where it's written in okami's source, for the engine's; `None` if
    /// that isn't there to open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<InspectedSource>,
    /// Its inputs: name and type (`"vec3"`).
    pub inputs: Vec<(String, String)>,
    pub outputs: Vec<(String, String)>,
    /// `None` when it couldn't be read or checked (`error` says why).
    pub graph: Option<InspectedGraph>,
    /// Its code, if it's written in WGSL or Rust (its graph is empty then).
    pub code: Option<String>,
    /// The places in `code` whose values can be seen, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<InspectedVariable>,
    pub error: Option<String>,
}

/// A place in okami's own source code.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedSource {
    /// From the okami folder: `"crates/okami-asset/src/mesh/geometry.rs"`.
    pub file: String,
    /// From 1.
    pub line: u32,
}

/// A variable where it's written in a function's code.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedVariable {
    /// What the preview calls it, after the call's path: `lit/<id>`.
    pub id: String,
    /// Its name's bytes in the code.
    pub start: usize,
    pub end: usize,
    /// It may be reached more than once (a loop, a helper): `<id>@2` is
    /// the third time.
    pub repeats: bool,
}

/// What the material compiled to.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CompiledInspection {
    /// The shader's key in the registry (`@shaders/<key>`).
    pub key: String,
    /// The canonical text, which the key is a hash of.
    pub text: String,
    /// The generated shader.
    pub wgsl: String,
    /// A graph per stage (`"vertex"`, `"fragment"`): canonical values.
    pub stages: Vec<(String, InspectedGraph)>,
    /// Value slots: `struct Material`'s (`s0`..) then `struct Instance`'s
    /// (`i0`..).
    pub slots: Vec<InspectedSlot>,
    /// Texture slots, `texture0`.. in order.
    pub textures: Vec<InspectedTexture>,
    /// The other materials of the content folder whose shader is this one
    /// (paths), as of the last build.
    pub shared_with: Vec<String>,
}

/// A value slot.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedSlot {
    /// `s0`, `i0`, ...
    pub field: String,
    pub ty: String,
    /// The parameter it holds; `None` for an input left to its default.
    pub parameter: Option<String>,
    /// For an input a call left to its default: the call and the input
    /// (`lit.power`).
    pub default_of: Option<String>,
    /// This material's value.
    pub value: String,
}

/// A texture slot.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectedTexture {
    /// `texture0`, ...
    pub field: String,
    pub parameter: String,
    /// Its default texture's path (`None`: white).
    pub default: Option<String>,
}

/// A problem, with the node and input it's about (`node` is `"output"` for
/// the graph's outputs).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectionError {
    pub node: Option<String>,
    pub input: Option<String>,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inspection_survives_json_and_missing_fields_default() {
        let inspection = MaterialInspection {
            path: "materials/a.gen.toml".into(),
            domain: "mesh".into(),
            graph: Some(InspectedGraph {
                nodes: vec![InspectedNode {
                    id: "base".into(),
                    op: "mul".into(),
                    inputs: vec![
                        InspectedPort {
                            name: "a".into(),
                            ty: "vec3".into(),
                            source: "tint".into(),
                            from: Some(PortSource::Parameter { name: "tint".into(), path: Vec::new() }),
                        },
                        InspectedPort {
                            name: "b".into(),
                            ty: "f32".into(),
                            source: "0.5".into(),
                            from: Some(PortSource::Constant {
                                value: InspectedValue { ty: "f32".into(), values: vec![0.5] },
                            }),
                        },
                    ],
                    outputs: vec![InspectedOutput { name: "out".into(), ty: "vec3".into() }],
                    stages: vec!["fragment".into()],
                    ..Default::default()
                }],
                outputs: vec![InspectedPort {
                    name: "color".into(),
                    ty: "vec3".into(),
                    source: "base".into(),
                    from: Some(PortSource::Node { node: "base".into(), output: "out".into(), path: Vec::new() }),
                }],
                layout: vec![("base".into(), [10.0, -20.0])],
                comments: vec![InspectedComment { id: "why".into(), text: "Half".into(), node: Some("base".into()) }],
            }),
            errors: vec![InspectionError { node: Some("base".into()), input: None, message: "bad".into() }],
            ..Default::default()
        };
        let json = serde_json::to_string(&inspection).unwrap();
        assert!(json.contains(r#""kind":"parameter""#), "{json}");
        assert_eq!(inspection.graph.as_ref().unwrap().outputs[0].node(), Some("base"));
        assert_eq!(serde_json::from_str::<MaterialInspection>(&json).unwrap(), inspection);
        let sparse: MaterialInspection = serde_json::from_str(r#"{"path":"x","future":1}"#).unwrap();
        assert_eq!(sparse.path, "x");
        assert!(sparse.graph.is_none());
    }
}
