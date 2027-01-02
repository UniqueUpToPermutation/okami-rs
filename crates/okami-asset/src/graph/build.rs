//! Building a mesh output's graph (domain `geometry`,
//! docs/design/scene-generators.md), or a prefab output's (`prefab`): **every node a block**, run once when
//! the content builds, as the texture bake's are run per texel
//! ([`bake`](super::bake)).
//!
//! - **Number nodes** (`add`, `mul`, `vec3`, ...) compute their value once,
//!   from the numbers and parameters they read (the evaluator's
//!   [`apply_op`]).
//! - **Primitives** (`cube`, `quad`, `sphere`, `tube`: the op table's
//!   mesh ops) make a mesh from their sizes ([`MeshSource`]).
//! - **Prefab ops** (`entity`, `place`, `scatter`, ...) make entities
//!   ([`Entities`]).
//! - **`scene`** has the entities of a scene file, read when planning.
//! - **Line ops** (`lines`, `curve`, ...) take the points and lines drawn in
//!   a scene and change them ([`Lines`]); `pipe` and `ribbon` make meshes along them.
//! - **The output** passes on the mesh or the entities its `value` reads.
//!
//! Neither graph has stage inputs (no point, no texel), calls
//! functions or reads textures, for now: planning says so.

use std::{collections::HashMap, sync::Arc};

use okami_block::{Block, Child, In, Io, Key, LinkError, Linker, Nothing, Out, Phase, Phased, Ports, Registrar, Spec, Workstream};

use super::{
    Constant, Entities, FunctionGraphs, Lines, Graph, GraphError, Input, MaterialGraph, ParamDefault, Parameter, Ref, Type, Typed,
    Value, apply_op, check_material, eval::swizzle, ops,
};
use crate::{MeshGeometry, import::mesh::MeshSource};

/// What a node of a mesh graph made.
#[derive(Debug, Clone)]
pub enum Made {
    /// A number node's value.
    Value(Value),
    /// A primitive's mesh.
    Mesh(Arc<MeshGeometry>),
    /// A prefab op's entities.
    Prefab(Arc<Entities>),
    /// A line op's points and lines.
    Lines(Arc<Lines>),
    /// Nothing: what went wrong (a size out of range), or what it read
    /// failed.
    Failed(String),
}

impl Default for Made {
    fn default() -> Self {
        Self::Failed("not built yet".into())
    }
}

/// Where a node input's value comes from.
#[derive(Debug, Clone)]
enum Source {
    /// A number written in the graph, or a parameter's value.
    Value(Value),
    /// Planned node `node`'s output (then a swizzle).
    Node { node: usize, swizzle: Option<String> },
}

/// What a node does.
#[derive(Clone)]
enum Kind {
    /// A number op, computed once.
    Op(&'static ops::Op),
    /// A mesh op: its sizes in, a mesh out.
    Primitive(&'static ops::Op),
    /// A prefab op, with what's written on its node: entities out.
    Prefab(&'static ops::Op, toml::Table),
    /// A `scene` op: the entities it read.
    Scene(&'static ops::Op, Arc<Entities>),
    /// A line op: points and lines out.
    Lines(&'static ops::Op),
    /// The output: the mesh or entities its value reads.
    Output,
}

/// A node to build.
#[derive(Clone)]
struct Planned {
    /// Its id in the file (`#out:<name>` for the output): its block's key.
    id: String,
    kind: Kind,
    /// Its inputs: name, type, source (an input left to its default
    /// isn't here).
    inputs: Vec<(String, Type, Source)>,
    /// What it gives.
    ty: Type,
}

/// A mesh or prefab graph checked and planned: each node after what it reads, the
/// output last. Built into blocks by [`workstream`](Self::workstream), or
/// run by [`build`](Self::build).
pub struct MeshPlan {
    nodes: Vec<Planned>,
}

impl MeshPlan {
    /// Its blocks, built (not yet stepped): `Nothing` → the nodes (the
    /// Parallel phase, the output last) → `Nothing`.
    pub fn workstream(&self) -> Result<Workstream, String> {
        let root = Phased::new(Nothing, MeshGraph::new(&self.nodes), Nothing)
            .named(Phase::Begin, "start")
            .named(Phase::Parallel, "build")
            .named(Phase::End, "done");
        Workstream::build(root).map_err(|err| err.to_string())
    }

    /// Build it: the mesh its output reads.
    pub fn build(&self) -> Result<MeshGeometry, String> {
        match self.run(self.nodes.len().checked_sub(1).ok_or("nothing to build")?)? {
            Made::Mesh(mesh) => Ok(Arc::unwrap_or_clone(mesh)),
            Made::Value(_) | Made::Prefab(_) | Made::Lines(_) => Err("its output isn't a mesh".into()),
            Made::Failed(message) => Err(message),
        }
    }

    /// Build a prefab graph's: the entities its output reads.
    pub fn build_prefab(&self) -> Result<Entities, String> {
        match self.run(self.nodes.len().checked_sub(1).ok_or("nothing to build")?)? {
            Made::Prefab(entities) => Ok(Arc::unwrap_or_clone(entities)),
            Made::Value(_) | Made::Mesh(_) | Made::Lines(_) => Err("its output isn't a prefab".into()),
            Made::Failed(message) => Err(message),
        }
    }

    /// Build only node `id`, and what it reads (the inspector's preview of
    /// a node): what it made.
    pub fn build_node(&self, id: &str) -> Result<Made, String> {
        let at = self
            .nodes
            .iter()
            .position(|n| n.id == id && !matches!(n.kind, Kind::Output))
            .ok_or_else(|| format!("`{id}` isn't a node the mesh is built from (a number, or no output reads it)"))?;
        self.run(at)
    }

    /// Run node `at` and what it reads: what it made.
    fn run(&self, at: usize) -> Result<Made, String> {
        let order = upstream(&self.nodes, at);
        let new: HashMap<usize, usize> = order.iter().enumerate().map(|(k, &old)| (old, k)).collect();
        let nodes: Vec<Planned> = order
            .iter()
            .map(|&old| {
                let mut node = self.nodes[old].clone();
                for (_, _, source) in &mut node.inputs {
                    if let Source::Node { node, .. } = source {
                        *node = new[node];
                    }
                }
                node
            })
            .collect();
        let mut ws = MeshPlan { nodes }.workstream()?;
        ws.step();
        let graph = ws.parallel::<MeshGraph>().ok_or("the build's blocks")?;
        let last = graph.nodes.last().and_then(|&last| ws.get(last)).ok_or("the node's block")?;
        Ok(last.made.clone())
    }
}

/// Node `at` and every node it reads, each after what it reads.
fn upstream(nodes: &[Planned], at: usize) -> Vec<usize> {
    fn visit(nodes: &[Planned], k: usize, seen: &mut Vec<bool>, order: &mut Vec<usize>) {
        if std::mem::replace(&mut seen[k], true) {
            return;
        }
        for (_, _, source) in &nodes[k].inputs {
            if let Source::Node { node, .. } = source {
                visit(nodes, *node, seen, order);
            }
        }
        order.push(k);
    }
    let (mut seen, mut order) = (vec![false; nodes.len()], Vec::new());
    visit(nodes, at, &mut seen, &mut order);
    order
}

/// Reads the entities of the scene at a path (`None`: the scene the graph
/// is in), for a `scene` node.
pub type Scenes<'a> = &'a dyn Fn(Option<&str>) -> Result<Entities, String>;

/// [`Scenes`] of a graph with no files around it: none.
pub fn no_scenes(_: Option<&str>) -> Result<Entities, String> {
    Err("no scene can be read here".into())
}

/// Check `graph` (a mesh graph: domain `geometry`, one output) and plan
/// its build: `functions` for checking, `values` for its parameters (in
/// place of their defaults), `scenes` for what it reads.
pub fn plan_mesh(
    graph: &MaterialGraph,
    functions: &dyn FunctionGraphs,
    values: &[(String, Constant)],
    scenes: Scenes<'_>,
) -> Result<MeshPlan, Vec<GraphError>> {
    let typed = check_material(graph, functions)?;
    let mut planner = Planner { graph, values, scenes, typed, nodes: Vec::new(), done: HashMap::new(), errors: Vec::new() };
    planner.refuse_what_a_mesh_lacks(&graph.graph);
    if planner.errors.is_empty() {
        planner.output();
    }
    if planner.errors.is_empty() { Ok(MeshPlan { nodes: planner.nodes }) } else { Err(planner.errors) }
}

/// As [`plan_mesh`], for a prefab graph (domain `prefab`, one output):
/// built by [`MeshPlan::build_prefab`].
pub fn plan_prefab(
    graph: &MaterialGraph,
    functions: &dyn FunctionGraphs,
    values: &[(String, Constant)],
    scenes: Scenes<'_>,
) -> Result<MeshPlan, Vec<GraphError>> {
    plan_mesh(graph, functions, values, scenes)
}

struct Planner<'g> {
    graph: &'g MaterialGraph,
    values: &'g [(String, Constant)],
    scenes: Scenes<'g>,
    typed: Typed,
    nodes: Vec<Planned>,
    /// Node id → its index in `nodes`, once planned.
    done: HashMap<String, usize>,
    errors: Vec<GraphError>,
}

impl Planner<'_> {
    /// What a mesh graph doesn't have: stage inputs, lights, functions,
    /// textures (whole-texture ops, `sample`, texture parameters).
    fn refuse_what_a_mesh_lacks(&mut self, graph: &Graph) {
        let what = self.what();
        for node in &graph.nodes {
            let refuse = if node.op == "for_each" {
                Some(format!("a {what} graph has no lights to run a `for_each` over"))
            } else if node.calls_function() {
                Some(format!("`{}`: a {what} graph doesn't call functions yet", node.op))
            } else if node.op == "sample" || ops::builtin(&node.op).is_some_and(|o| o.whole_texture()) {
                Some(format!("`{}` works on textures: a {what} graph doesn't read textures yet", node.op))
            } else if ops::builtin(&node.op).is_some_and(|o| o.reads_picture()) {
                Some(ops::no_picture(&node.op))
            } else if node.inputs.is_empty() && ops::stage_input(&node.op).is_some() {
                Some(stage_message(&node.op, what))
            } else {
                None
            };
            if let Some(message) = refuse {
                self.errors.push(GraphError::node(&node.id, message));
            }
            for (name, input) in &node.inputs {
                if let Some(message) = self.refused(input) {
                    self.errors.push(GraphError::at(&node.id, name, message));
                }
            }
        }
        for (name, input) in &graph.output {
            if let Some(message) = self.refused(input) {
                self.errors.push(GraphError::at("output", name, message));
            }
        }
    }

    /// Why `input` can't be read in a mesh graph (`None`: it can).
    fn refused(&self, input: &Input) -> Option<String> {
        let Input::Ref(r) = input else { return None };
        if self.graph.graph.node(&r.base).is_some() {
            return None;
        }
        match self.parameter(&r.base) {
            Some(p) if p.ty == Type::Texture => Some(format!(
                "`{}` is a texture: a {} graph doesn't read textures yet",
                if let ParamDefault::Texture(Some(path)) = &p.default { path.as_str() } else { r.base.as_str() },
                self.what()
            )),
            Some(_) => None,
            None => ops::stage_input(&r.base).map(|_| stage_message(&r.base, self.what())),
        }
    }

    /// What the graph makes, for messages.
    fn what(&self) -> &'static str {
        if self.graph.domain.is_prefab() { "prefab" } else { "mesh" }
    }

    fn parameter(&self, name: &str) -> Option<&Parameter> {
        self.graph.parameters.iter().find(|p| p.name == name)
    }

    fn input_type(&self, node: &str, input: &str) -> Type {
        self.typed.inputs.get(&(node.to_owned(), input.to_owned())).copied().unwrap_or(Type::F32)
    }

    /// The graph's output (one: the mesh), and every node it reads.
    fn output(&mut self) {
        let [(name, input)] = &self.graph.graph.output[..] else {
            self.errors.push(GraphError::file(format!("a {0} graph has one output: the {0}", self.what())));
            return;
        };
        let (name, input) = (name.clone(), input.clone());
        let ty = self.input_type("output", &name);
        let Some(source) = self.source(&input, "output", &name) else { return };
        self.nodes.push(Planned {
            id: format!("#out:{name}"),
            kind: Kind::Output,
            inputs: vec![(name, ty, source)],
            ty,
        });
    }

    /// Where input `input` of `node` gets its value; the node it reads
    /// planned first.
    fn source(&mut self, value: &Input, node: &str, input: &str) -> Option<Source> {
        let reference = match value {
            Input::Constant(c) => return Some(Source::Value(Value::constant(c))),
            Input::Ref(r) => r,
        };
        let part = |r: &Ref| (!r.path.is_empty()).then(|| r.path.join("."));
        if self.graph.graph.node(&reference.base).is_some() {
            let index = self.node(&reference.base)?;
            return Some(Source::Node { node: index, swizzle: part(reference) });
        }
        match self.parameter(&reference.base).map(|p| p.default.clone()) {
            Some(ParamDefault::Value(default)) => {
                let given = self.values.iter().find(|(n, _)| *n == reference.base).map(|(_, c)| c);
                let value = Value::constant(given.filter(|c| c.ty() == default.ty()).unwrap_or(&default));
                Some(Source::Value(match part(reference) {
                    Some(p) => swizzle(value, &p),
                    None => value,
                }))
            }
            _ => {
                // Refused before planning; checked again so it can't slip.
                self.errors.push(GraphError::at(node, input, format!("`{}` isn't something a {} graph reads", reference.base, self.what())));
                None
            }
        }
    }

    /// Plan node `id` (once), and what it reads first.
    fn node(&mut self, id: &str) -> Option<usize> {
        if let Some(&index) = self.done.get(id) {
            return Some(index);
        }
        let node = self.graph.graph.node(id).expect("a node of the graph").clone();
        let Some(op) = ops::builtin(&node.op) else {
            self.errors.push(GraphError::node(id, format!("no op `{}`", node.op)));
            return None;
        };
        let ty = self.typed.outputs(id).and_then(|o| o.first()).map_or(Type::F32, |(_, ty)| *ty);
        let mut inputs = Vec::new();
        for name in op.inputs {
            let Some(value) = node.input(name) else { continue };
            let input_ty = self.input_type(id, name);
            inputs.push(((*name).to_owned(), input_ty, self.source(value, id, name)?));
        }
        let kind = if op.makes_mesh() {
            Kind::Primitive(op)
        } else if op.makes_lines() {
            Kind::Lines(op)
        } else if op.name == "scene" {
            let setting = |name: &str| node.settings.get(name).and_then(|v| v.as_str());
            let read = (self.scenes)(setting("path")).map_err(|message| ("path", message)).and_then(|all| match setting("entity") {
                Some(name) => all.only(name).map_err(|message| ("entity", message)),
                None => Ok(all),
            });
            match read {
                Ok(entities) => Kind::Scene(op, Arc::new(entities)),
                Err((setting, message)) => {
                    self.errors.push(GraphError::at(id, setting, message));
                    return None;
                }
            }
        } else if op.makes_prefab() {
            Kind::Prefab(op, node.settings.clone())
        } else {
            Kind::Op(op)
        };
        let index = self.nodes.len();
        self.nodes.push(Planned { id: id.to_owned(), kind, inputs, ty });
        self.done.insert(id.to_owned(), index);
        Some(index)
    }
}

fn stage_message(name: &str, what: &str) -> String {
    format!("`{name}` isn't available in a {what} graph: it's built once, with no point or texel to be at")
}

// ---- the blocks -----------------------------------------------------------------------

/// The build's Parallel phase: a block per node, linked by what each
/// reads, the output last.
pub struct MeshGraph {
    planned: Vec<Planned>,
    nodes: Vec<Child<MeshNode>>,
}

impl MeshGraph {
    fn new(planned: &[Planned]) -> Self {
        Self { planned: planned.to_vec(), nodes: Vec::new() }
    }
}

impl Ports for MeshGraph {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "The mesh graph's nodes, each a block computing its value or making its mesh once from what it reads \
         (side by side where the links allow), and the output passing on the mesh."
    }
}

#[okami_block::block]
impl Block for MeshGraph {
    fn register(&mut self, r: &mut Registrar<'_>) {
        for planned in std::mem::take(&mut self.planned) {
            let label = match planned.kind {
                Kind::Output => format!("output {}", planned.inputs.first().map_or("", |(n, _, _)| n.as_str())),
                _ => planned.id.clone(),
            };
            let key = planned.id.clone();
            self.nodes.push(r.child(Spec::new(Key::named(&key), label), MeshNode::new(planned)));
        }
    }

    fn link(&mut self, l: &mut Linker<'_>) -> Result<(), LinkError> {
        for &to in &self.nodes {
            let reads: Vec<(usize, In<Made>)> = l[to].reads.clone();
            for (from, input) in reads {
                let output = l[self.nodes[from]].out;
                l.connect(output, input)?;
            }
        }
        Ok(())
    }
}

/// The points and lines given for the input `name`.
fn given_lines(values: &[(String, Made)], name: &str) -> Result<Arc<Lines>, String> {
    match values.iter().find(|(n, _)| n == name) {
        Some((_, Made::Lines(lines))) => Ok(lines.clone()),
        _ => Err(format!("{name} isn't lines")),
    }
}

/// The number given for `op`'s input `name`, or its default.
fn given_number(op: &ops::Op, values: &[(String, Made)], name: &str) -> Result<f32, String> {
    match values.iter().find(|(n, _)| n == name) {
        Some((_, Made::Value(v))) => Ok(v.as_f32()),
        Some(_) => Err(format!("{name} isn't a number")),
        None => op.default_of(name).ok_or_else(|| format!("no {name}")),
    }
}

/// A mesh graph's node: computes its value, or makes its mesh, from what
/// it reads.
pub struct MeshNode {
    planned: Planned,
    /// An input per node it reads: (that node's index, the input).
    reads: Vec<(usize, In<Made>)>,
    out: Out<Made>,
    /// What it made in the last step.
    pub made: Made,
}

impl MeshNode {
    fn new(planned: Planned) -> Self {
        Self { planned, reads: Vec::new(), out: Default::default(), made: Made::default() }
    }

    /// Its inputs' values, by name, or why one has none.
    fn values(&self, io: &Io) -> Result<Vec<(String, Made)>, String> {
        let read: HashMap<usize, Made> = self.reads.iter().map(|(node, port)| (*node, io.read(*port).clone())).collect();
        self.planned
            .inputs
            .iter()
            .map(|(name, _, source)| {
                let made = match source {
                    Source::Value(v) => Made::Value(*v),
                    Source::Node { node, swizzle: part } => match read.get(node).cloned().unwrap_or_default() {
                        Made::Value(v) => Made::Value(part.as_deref().map_or(v, |p| swizzle(v, p))),
                        Made::Failed(message) => return Err(message),
                        mesh => mesh,
                    },
                };
                Ok((name.clone(), made))
            })
            .collect()
    }

    fn lines(&self, op: &ops::Op, values: &[(String, Made)]) -> Result<Lines, String> {
        let number = |name: &str| given_number(op, values, name);
        match op.name {
            "lines" => match values.iter().find(|(name, _)| name == "scene") {
                Some((_, Made::Prefab(entities))) => Lines::of(entities),
                _ => Err("scene isn't a prefab".into()),
            },
            "numbered" => match number("number")? {
                n if n >= 0.0 && n.fract() == 0.0 => Ok(given_lines(values, "lines")?.numbered(n as u32)),
                n => Err(format!("number: a whole number, 0 or more, not {n}")),
            },
            "curve" => match number("steps")? {
                n if (1.0..=1000.0).contains(&n) && n.fract() == 0.0 => given_lines(values, "lines")?.curved(n as u32),
                n => Err(format!("steps: a whole number, 1 to 1000, not {n}")),
            },
            "resample" => given_lines(values, "lines")?.resampled(number("spacing")?, number("corner")?),
            other => Err(format!("`{other}` makes no lines")),
        }
    }

    fn make(&self, io: &Io) -> Made {
        let values = match self.values(io) {
            Ok(values) => values,
            Err(message) => return Made::Failed(message),
        };
        match &self.planned.kind {
            Kind::Op(op) => {
                let args: Vec<Value> =
                    values.iter().filter_map(|(_, m)| if let Made::Value(v) = m { Some(*v) } else { None }).collect();
                if args.len() != values.len() {
                    return Made::Failed(format!("`{}`: a mesh where a number goes", self.planned.id));
                }
                Made::Value(apply_op(op.name, &args, self.planned.ty))
            }
            Kind::Scene(_, entities) => Made::Prefab(entities.clone()),
            Kind::Lines(op) => match self.lines(op, &values) {
                Ok(lines) => Made::Lines(Arc::new(lines)),
                Err(message) => Made::Failed(format!("`{}`: {message}", self.planned.id)),
            },
            Kind::Primitive(op) if op.makes_mesh_along() => {
                let made = given_lines(&values, "lines").and_then(|lines| match op.name {
                    "pipe" => lines.pipe(given_number(op, &values, "radius")?, given_number(op, &values, "around")?),
                    _ => lines.ribbon(given_number(op, &values, "width")?),
                });
                match made {
                    Ok(mesh) => Made::Mesh(Arc::new(mesh.into())),
                    Err(message) => Made::Failed(format!("`{}`: {message}", self.planned.id)),
                }
            }
            Kind::Primitive(op) => {
                let mut sizes = Vec::new();
                for name in op.inputs {
                    let size = match values.iter().find(|(n, _)| n == name) {
                        Some((_, Made::Value(Value::Float { v, .. }))) => v.x,
                        Some(_) => return Made::Failed(format!("`{}`: {name} isn't a number", self.planned.id)),
                        None => match op.default_of(name) {
                            Some(default) => default,
                            None => return Made::Failed(format!("`{}`: no {name}", self.planned.id)),
                        },
                    };
                    sizes.push((*name, size));
                }
                match MeshSource::from_sizes(op.name, &sizes).and_then(|s| s.geometry().map_err(|e| e.to_string())) {
                    Ok(mesh) => Made::Mesh(Arc::new(mesh)),
                    Err(message) => Made::Failed(format!("`{}`: {message}", self.planned.id)),
                }
            }
            Kind::Prefab(op, settings) => {
                let given = |name: &str| values.iter().find(|(n, _)| n == name).map(|(_, made)| made);
                let number = |name: &str| match given(name) {
                    Some(Made::Value(v)) => Ok(*v),
                    Some(_) => Err(format!("{name} isn't a number")),
                    None => op.default_of(name).map(|d| Value::constant(&Constant::F32(d))).ok_or_else(|| format!("no {name}")),
                };
                let entities = |name: &str| match given(name) {
                    Some(Made::Prefab(entities)) => Ok(Entities::clone(entities)),
                    _ => Err(format!("{name} isn't a prefab")),
                };
                match Entities::make(op.name, settings, &number, &entities, &|name| given_lines(&values, name)) {
                    Ok(made) => Made::Prefab(Arc::new(made)),
                    Err(message) => Made::Failed(format!("`{}`: {message}", self.planned.id)),
                }
            }
            Kind::Output => values.into_iter().next().map_or(Made::Failed("no value".into()), |(_, made)| made),
        }
    }
}

impl Ports for MeshNode {
    fn register_ports(&mut self, r: &mut Registrar<'_>) {
        let mut seen = Vec::new();
        for (name, _, source) in &self.planned.inputs {
            if let Source::Node { node, .. } = source
                && !seen.contains(node)
            {
                seen.push(*node);
                // The output's one input is its value (its name is the
                // output's, which its own output port has).
                let name = if matches!(self.planned.kind, Kind::Output) { "value" } else { name.as_str() };
                self.reads.push((*node, r.input(Spec::from(name), Made::default())));
            }
        }
        let name = match self.planned.ty {
            Type::Mesh => "mesh",
            Type::Prefab => "entities",
            Type::Lines => "drawn",
            _ => "value",
        };
        self.out = r.output(name, Made::default());
    }

    fn doc(&self) -> &'static str {
        match &self.planned.kind {
            Kind::Op(op) | Kind::Primitive(op) | Kind::Prefab(op, _) | Kind::Scene(op, _) | Kind::Lines(op) => op.doc,
            Kind::Output => "The graph's output: the mesh or prefab it makes.",
        }
    }
}

#[okami_block::block]
impl Block for MeshNode {
    fn process(&mut self, io: &Io) {
        let made = self.make(io);
        self.made = made.clone();
        *io.write(self.out) = made;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Domain, EngineOnly, Library, Node};

    fn graph(nodes: Vec<Node>, output: Input, parameters: Vec<Parameter>) -> MaterialGraph {
        MaterialGraph {
            domain: Domain::Geometry,
            blend: Default::default(),
            double_sided: false,
            texture: Default::default(),
            texture_outputs: Default::default(),
            parameters,
            graph: Graph { nodes, output: vec![("mesh".into(), output)] },
            layout: Vec::new(),
            comments: Vec::new(),
            layers: Vec::new(),
        }
    }

    fn node(id: &str, op: &str, inputs: &[(&str, Input)]) -> Node {
        Node {
            id: id.into(),
            op: op.into(),
            inputs: inputs.iter().map(|(n, i)| ((*n).to_owned(), i.clone())).collect(),
            body: None,
            inline: false,
            from_function: false,
            left_to_default: false,
            resolution: None,
            settings: Default::default(),
        }
    }

    fn number(v: f32) -> Input {
        Input::Constant(Constant::F32(v))
    }

    fn vertices(mesh: &MeshGeometry) -> usize {
        match mesh {
            MeshGeometry::Static(m) => m.vertices.len(),
            MeshGeometry::Skinned(m) => m.vertices.len(),
        }
    }

    #[test]
    fn a_primitive_takes_its_sizes_from_number_nodes_and_parameters() {
        let library = Library::new(EngineOnly);
        let detail = Parameter {
            name: "detail".into(),
            ty: Type::F32,
            default: ParamDefault::Value(Constant::F32(4.0)),
            range: None,
            smooth: true,
            filter: Default::default(),
            per: Default::default(),
        };
        let g = graph(
            vec![
                node("around", "mul", &[("a", Input::Ref(Ref::to("detail"))), ("b", number(2.0))]),
                node("ball", "sphere", &[("radius", number(0.5)), ("segments", Input::Ref(Ref::to("around")))]),
            ],
            Input::Ref(Ref::to("ball")),
            vec![detail],
        );
        let plan = plan_mesh(&g, &library, &[], &no_scenes).unwrap();
        let ws = plan.workstream().unwrap();
        assert!(ws.parallel::<MeshGraph>().is_some(), "a block per node, in the build's Parallel phase");
        // 8 segments around, 16 rings (its default): (8 + 1) × (16 + 1).
        assert_eq!(vertices(&plan.build().unwrap()), 9 * 17);
        // A value for the parameter: 3 × 2 = 6 segments.
        let six = plan_mesh(&g, &library, &[("detail".into(), Constant::F32(3.0))], &no_scenes).unwrap();
        assert_eq!(vertices(&six.build().unwrap()), 7 * 17);
        assert!(matches!(plan.build_node("around").unwrap(), Made::Value(v) if v.floats()[0] == 8.0));
        assert!(matches!(plan.build_node("ball").unwrap(), Made::Mesh(_)));
    }

    #[test]
    fn what_a_mesh_graph_lacks_is_refused() {
        let library = Library::new(EngineOnly);
        let uv = graph(
            vec![node("c", "cube", &[("size", Input::Ref(Ref { base: "uv".into(), path: vec!["x".into()] }))])],
            Input::Ref(Ref::to("c")),
            Vec::new(),
        );
        let errors = plan_mesh(&uv, &library, &[], &no_scenes).err().unwrap();
        assert!(errors.iter().any(|e| e.message.contains("built once")), "{errors:?}");
        // A number isn't a mesh; a mesh isn't a number.
        let number_out = graph(vec![node("n", "add", &[("a", number(1.0)), ("b", number(2.0))])], Input::Ref(Ref::to("n")), Vec::new());
        let errors = plan_mesh(&number_out, &library, &[], &no_scenes).err().unwrap();
        assert!(errors.iter().any(|e| e.message.contains("a mesh (a primitive")), "{errors:?}");
        // A size out of range fails when built, not when planned.
        let flat = graph(vec![node("c", "cube", &[("size", number(0.0))])], Input::Ref(Ref::to("c")), Vec::new());
        let err = plan_mesh(&flat, &library, &[], &no_scenes).unwrap().build().unwrap_err();
        assert!(err.contains("size must be > 0"), "{err}");
    }
}
