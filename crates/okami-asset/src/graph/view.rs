//! **A node's value, seen:** a material graph changed so that it draws one
//! of its nodes (the inspector's preview of a node, owner 2026-12-07: "I
//! would like to be able to view a node in a material and see what it
//! looks like"). Its `color` becomes the node's output, as a colour: a
//! number grey, a vec2 red and green, a vec3 as it is, a vec4's rgb. What
//! gives it its shape stays (`offset`, `normal`, `discard`; a sprite's and
//! text's `opacity`, which is the shape they cut out); a mesh's opacity
//! goes, so the value isn't seen through.
//!
//! **A node inside a function** (owner: "I can't preview things in
//! functions") is seen as one call computes it: `lit/scaled` is node
//! `scaled` of the function node `lit` calls ([`inline_call`]: the call
//! replaced by the function's own nodes, `lit__scaled` and so on, its
//! inputs given by the call), deeper calls too (`lit/inner/x`).
//!
//! **A variable of a function written in code** is seen the same way
//! ([`view_variable`], `lit/ggx:denom#0`): the call replaced by one of a
//! copy of the function that gives the variable ([`super::variable`]).

use std::{collections::HashSet, rc::Rc};

use super::{
    Constant, Domain, FunctionGraph, FunctionGraphs, Functions, Graph, Input, InputDefault, MaterialGraph, Node, Ref, Signature, Stage, Type, check_material,
    is_function_path, ops, output_stage,
};
use crate::{BlendMode, ShaderKind};

/// The id of the node making a number or a vec2 a colour (a name no file
/// is likely to use).
const VIEW: &str = "okami_view_node";

/// `material` drawing node `node`'s output `output` (`None`: its first) as
/// its colour; a node inside a function its call computes as `call/node`
/// ([`inline_call`]). An `Err` says what's wrong: the graph doesn't check,
/// no such node, or an output that isn't a colour or a number.
pub fn view_node(
    material: &MaterialGraph,
    functions: &dyn FunctionGraphs,
    node: &str,
    output: Option<&str>,
) -> Result<MaterialGraph, String> {
    if node.contains('/') {
        let (inlined, id) = inline_call(material, functions, node)?;
        return view_node(&inlined, functions, &id, output);
    }
    let typed = check_material(material, functions)
        .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))?;
    let found = material.graph.node(node).ok_or_else(|| format!("no node `{node}` in the graph"))?;
    let outputs = typed.outputs(node).ok_or_else(|| format!("`{node}` has no value of its own"))?;
    let (name, ty) = match output {
        Some(name) => outputs.iter().find(|(n, _)| n == name).ok_or_else(|| format!("`{node}` has no output `{name}`"))?,
        None => outputs.first().ok_or_else(|| format!("`{node}` has no outputs"))?,
    };
    // A built-in op's one output is the node itself; a function's by name.
    let base = if ops::builtin(&found.op).is_some() { Vec::new() } else { vec![name.clone()] };
    let at = |part: Option<&str>| {
        let mut path = base.clone();
        path.extend(part.map(str::to_owned));
        Input::Ref(Ref { base: node.to_owned(), path })
    };
    let zero = || Input::Constant(Constant::F32(0.0));
    let made = match ty {
        Type::Vec3 => None,
        Type::Vec4 => None,
        Type::F32 => Some(vec3(at(None), at(None), at(None))),
        Type::Vec2 => Some(vec3(at(Some("x")), at(Some("y")), zero())),
        other => return Err(format!("`{node}`'s `{name}` is a {other}: not something to see")),
    };
    let color = match (&made, ty) {
        (Some(_), _) => Input::Ref(Ref { base: VIEW.to_owned(), path: Vec::new() }),
        (None, Type::Vec4) => at(Some("rgb")),
        (None, _) => at(None),
    };

    let mut view = material.clone();
    let keeps_opacity = matches!(material.domain, Domain::Shader(ShaderKind::Sprite | ShaderKind::Text));
    view.graph.output.retain(|(out, _)| {
        out == "discard" || output_stage(out) == Stage::Vertex || (out == "opacity" && keeps_opacity)
    });
    view.graph.output.push(("color".into(), color));
    view.graph.nodes.extend(made);
    if !keeps_opacity {
        view.blend = BlendMode::Opaque;
    }
    Ok(view)
}

/// The path a graph changed by [`view_variable`] calls its function at.
pub const VARIABLE: &str = "okami:variable";

/// Whether `path` names a variable of a function in code (`lit/ggx:denom#0`),
/// for [`view_variable`], not a node.
pub fn is_variable(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(|last| last.contains(':'))
}

/// `material` drawing a variable of a function written in code as its
/// colour: `path` is the call, as [`view_node`]'s, then the variable's
/// [`id`](super::Variable::id), then perhaps which time it's reached,
/// from 0 (`lit/cook_torrance:n_dot_l#0@1`). With the function the
/// changed graph calls, at [`VARIABLE`].
pub fn view_variable(
    material: &MaterialGraph,
    functions: &dyn FunctionGraphs,
    path: &str,
) -> Result<(MaterialGraph, Rc<FunctionGraph>), String> {
    let (call, variable) = path.rsplit_once('/').ok_or_else(|| format!("`{path}` names no call"))?;
    let (id, time) = match variable.split_once('@') {
        Some((id, time)) => (id, time.parse().map_err(|_| format!("`{time}` isn't a count"))?),
        None => (variable, 0),
    };
    // As the call's own value is seen, but of another function.
    let (mut graph, at) = inline_call(material, functions, call)?;
    let node = graph.graph.node(&at).ok_or_else(|| format!("no node `{at}` in the graph"))?.clone();
    if !is_function_path(&node.op) {
        return Err(format!("`{call}` isn't a function call"));
    }
    let function = functions.function(&node.op)?;
    let code = function.wgsl.as_ref().ok_or_else(|| format!("`{}` is a graph: it has nodes, not variables", node.op))?;
    let seeing = Rc::new(code.seeing(&function, id, time)?);
    let shown = format!("{VIEW}_call");
    graph.graph.nodes.push(Node { id: shown.clone(), op: VARIABLE.to_owned(), ..node });
    let mut view = view_node(&graph, &Seeing { functions, function: seeing.clone() }, &shown, None)?;
    // A sprite keeps its opacity, unless that's what's being computed here:
    // the value would be seen only where the answer is opaque.
    if graph.graph.output.iter().any(|(out, input)| out == "opacity" && reads(&graph.graph, input, &at)) {
        view.graph.output.retain(|(out, _)| out != "opacity");
    }
    Ok((view, seeing))
}

/// Whether `input` is made from node `id`, through others or not.
fn reads(graph: &Graph, input: &Input, id: &str) -> bool {
    let mut seen = HashSet::new();
    let mut next = vec![input];
    while let Some(input) = next.pop() {
        let Input::Ref(r) = input else { continue };
        if r.base == id {
            return true;
        }
        if let Some(node) = graph.node(&r.base).filter(|_| seen.insert(r.base.as_str())) {
            next.extend(node.inputs.iter().map(|(_, input)| input));
            next.extend(node.body.iter().flat_map(|b| &b.nodes).flat_map(|n| &n.inputs).map(|(_, input)| input));
        }
    }
    false
}

/// `functions`, and one at [`VARIABLE`].
struct Seeing<'a> {
    functions: &'a dyn FunctionGraphs,
    function: Rc<FunctionGraph>,
}

impl Functions for Seeing<'_> {
    fn signature(&self, path: &str) -> Result<Signature, String> {
        if path == VARIABLE { Ok(self.function.signature()) } else { self.functions.signature(path) }
    }
}

impl FunctionGraphs for Seeing<'_> {
    fn function(&self, path: &str) -> Result<Rc<FunctionGraph>, String> {
        if path == VARIABLE { Ok(self.function.clone()) } else { self.functions.function(path) }
    }
}

/// `material` with the calls `path` goes through replaced by their
/// functions' nodes, and the id the node `path` names has there: for
/// `lit/scaled`, node `lit`'s call inlined (its nodes `lit__<id>`, its
/// inputs the call's, or their defaults; what read `lit.out` reads what the
/// function's `out` is), so `lit__scaled` is what `lit` computes; each
/// further step inlines a call inside the last (`lit/inner/x`:
/// `lit__inner__x`). A path without a `/` is the node itself.
pub fn inline_call(
    material: &MaterialGraph,
    functions: &dyn FunctionGraphs,
    path: &str,
) -> Result<(MaterialGraph, String), String> {
    let mut steps = path.split('/');
    let mut at = steps.next().unwrap_or_default().to_owned();
    let mut graph = material.clone();
    for step in steps {
        let call = graph.graph.node(&at).ok_or_else(|| format!("no node `{at}` in the graph"))?.clone();
        if !is_function_path(&call.op) {
            return Err(format!("`{at}` isn't a function call: `{step}` isn't inside it"));
        }
        let function = functions.function(&call.op)?;
        if function.wgsl.is_some() {
            return Err(if step.contains(':') {
                format!("a texture is baked by `{}` compiled as Rust: its variables are seen where a material calls it", call.op)
            } else {
                format!("`{}` is written in code: it has no nodes", call.op)
            });
        }
        if function.graph.node(step).is_none() {
            return Err(format!("`{}` has no node `{step}`", call.op));
        }
        let prefix = format!("{at}__");
        let inner: HashSet<String> = function.graph.nodes.iter().map(|n| n.id.clone()).collect();
        // Each function input: what the call gives, or its default.
        let mut given = Vec::new();
        for input in &function.inputs {
            let value = match (call.input(&input.name), &input.default) {
                (Some(value), _) => value.clone(),
                (None, Some(InputDefault::Value(value))) => Input::Constant(*value),
                (None, Some(InputDefault::Stage(stage))) => Input::Ref(Ref::to(stage.clone())),
                (None, None) => return Err(format!("`{at}` gives no `{}` (and it has no default)", input.name)),
            };
            given.push((input.name.clone(), value));
        }
        let renamed = |input: &Input, shadow: &HashSet<String>| -> Result<Input, String> {
            let Input::Ref(r) = input else { return Ok(input.clone()) };
            if shadow.contains(&r.base) {
                return Ok(input.clone());
            }
            if inner.contains(&r.base) {
                return Ok(Input::Ref(Ref { base: format!("{prefix}{}", r.base), path: r.path.clone() }));
            }
            match given.iter().find(|(name, _)| *name == r.base) {
                Some((_, value)) => extended(value, &r.path, &at),
                None => Ok(input.clone()),
            }
        };
        let nodes = function
            .graph
            .nodes
            .iter()
            .map(|node| {
                let mut node = node.clone();
                node.id = format!("{prefix}{}", node.id);
                node.from_function = true;
                rewrite_node(&mut node, &HashSet::new(), &renamed)?;
                Ok(node)
            })
            .collect::<Result<Vec<_>, String>>()?;
        // What read the call's outputs reads what the function's are.
        let outputs: Vec<(String, Input)> = function
            .graph
            .output
            .iter()
            .map(|(name, input)| Ok((name.clone(), renamed(input, &HashSet::new())?)))
            .collect::<Result<_, String>>()?;
        let reads_call = |input: &Input, shadow: &HashSet<String>| -> Result<Input, String> {
            let Input::Ref(r) = input else { return Ok(input.clone()) };
            if r.base != at || shadow.contains(&r.base) {
                return Ok(input.clone());
            }
            let (name, rest) = match r.path.split_first() {
                Some((name, rest)) if outputs.iter().any(|(n, _)| n == name) => (name.as_str(), rest),
                // `lit` alone (or a swizzle of it): its first output.
                _ => (outputs.first().map(|(n, _)| n.as_str()).unwrap_or_default(), r.path.as_slice()),
            };
            let value = &outputs.iter().find(|(n, _)| n == name).ok_or_else(|| format!("`{at}` has no outputs"))?.1;
            extended(value, rest, &at)
        };
        let place = graph.graph.nodes.iter().position(|n| n.id == at).expect("found above");
        graph.graph.nodes.remove(place);
        for node in &mut graph.graph.nodes {
            rewrite_node(node, &HashSet::new(), &reads_call)?;
        }
        for (_, input) in &mut graph.graph.output {
            *input = reads_call(input, &HashSet::new())?;
        }
        graph.graph.nodes.splice(place..place, nodes);
        at = format!("{prefix}{step}");
    }
    Ok((graph, at))
}

/// `value` followed by `path` (a swizzle, a field): a reference's path
/// extended; a constant only as it is.
fn extended(value: &Input, path: &[String], call: &str) -> Result<Input, String> {
    match value {
        Input::Ref(r) => Ok(Input::Ref(Ref { base: r.base.clone(), path: r.path.iter().chain(path).cloned().collect() })),
        Input::Constant(_) if path.is_empty() => Ok(value.clone()),
        Input::Constant(_) => Err(format!("`{call}` is given a constant where its function takes part of it")),
    }
}

/// How an input changes (given the names shadowed where it is).
pub(super) type Rewrite<'a> = dyn Fn(&Input, &HashSet<String>) -> Result<Input, String> + 'a;

/// `node`'s inputs, and its body's (whose own nodes, `item` and `acc`
/// shadow names outside it), through `rewrite`.
pub(super) fn rewrite_node(
    node: &mut Node,
    shadow: &HashSet<String>,
    rewrite: &Rewrite<'_>,
) -> Result<(), String> {
    for (_, input) in &mut node.inputs {
        *input = rewrite(input, shadow)?;
    }
    if let Some(body) = &mut node.body {
        let mut inside = shadow.clone();
        inside.extend(body.nodes.iter().map(|n| n.id.clone()));
        inside.extend(["item".to_owned(), "acc".to_owned()]);
        rewrite_graph(body, &inside, rewrite)?;
    }
    Ok(())
}

fn rewrite_graph(
    graph: &mut Graph,
    shadow: &HashSet<String>,
    rewrite: &Rewrite<'_>,
) -> Result<(), String> {
    for node in &mut graph.nodes {
        rewrite_node(node, shadow, rewrite)?;
    }
    for (_, input) in &mut graph.output {
        *input = rewrite(input, shadow)?;
    }
    Ok(())
}

/// A `vec3` node of three inputs.
fn vec3(x: Input, y: Input, z: Input) -> Node {
    Node {
        id: VIEW.to_owned(),
        op: "vec3".to_owned(),
        inputs: vec![("x".into(), x), ("y".into(), y), ("z".into(), z)],
        body: None,
        inline: false,
        from_function: false,
        left_to_default: false,
        resolution: None,
        settings: Default::default(),
    }
}
