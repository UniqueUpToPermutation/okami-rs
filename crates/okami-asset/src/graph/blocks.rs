//! **Material graphs as blocks** (docs/design/material-blocks.md): every
//! node of a material (or function) becomes a block of a workstream built
//! from its graph, stepped once.
//!
//! ```text
//!  material (root)
//!  ├─ tint          a parameter: its slot's value
//!  ├─ uv            a stage input
//!  ├─ 0.5           a constant (one per use)
//!  ├─ base          an op: types its inputs, builds its term
//!  ├─ lit           a function call: a composite of the function's nodes
//!  │  ├─ base_color     the input's value (what the call gives, or its default)
//!  │  ├─ …              the function's own nodes
//!  │  └─ out.color      the output's value
//!  ├─ sum           a `for_each`: a composite of its body
//!  │  ├─ #head          over and init in; item and acc out
//!  │  ├─ …              the body's nodes
//!  │  └─ #tail          the body's acc in: the loop's term
//!  ├─ output        the domain's outputs, checked
//!  └─ compile       the whole-graph part: stages, slots, WGSL
//! ```
//!
//! What flows on every wire is an [`Expr`]: the value's material type and
//! the term computing it. Each block checks what it gets, as the checker
//! did, and reports its errors; a block that got nothing (its source
//! failed, and said so) gives nothing, silently.
//!
//! **Building** ([`plan`]) walks the graph as the checker did (each node's
//! inputs first, depth first, in file order), resolving every reference to
//! the block and output it reads, so a cycle is refused before it's a
//! link, and every error gets a place in that walk ([`Sort`]): the blocks'
//! errors, sorted by it, come out in the checker's order.
//!
//! **Function calls:** checking a graph (with only the functions'
//! signatures) makes a call one block typed by the signature; compiling
//! (with their graphs) makes it a composite of the function's own blocks,
//! keyed as the expansion keyed them (`lit/base_color`), which is all
//! lowering needs.

use std::{
    cell::RefCell,
    collections::HashMap,
    sync::Arc,
};

use okami_block::{Block, Child, In, Io, Key, LinkError, Linker, Out, Ports, Registrar, Spec, Workstream};

use super::{
    Constant, FunctionGraph, FunctionGraphs, Functions, Graph, GraphError, Input, InputDefault, MaterialGraph,
    Signature, Type, Typed, check::domain_outputs, ops,
};

// ---- what flows on the wires -----------------------------------------------------------

/// A value on a wire: `None` when its source failed (and said why).
#[derive(Debug, Clone, Default)]
pub struct Expr(pub Option<Value>);

/// A typed value: what it is (`arg`), and the swizzle or light field read
/// from it (`path`).
#[derive(Debug, Clone)]
pub struct Value {
    pub ty: Type,
    pub arg: Arg,
    pub path: Vec<String>,
}

/// What a value is.
#[derive(Debug, Clone)]
pub enum Arg {
    /// A node's result.
    Node(Arc<NodeTerm>),
    /// A material's parameter (or, checking a function alone, its input).
    Param(String),
    /// A stage input (`uv`, `lights`).
    Stage(String),
    /// The light of the `for_each` with this key.
    Item(String),
    /// The value so far of the `for_each` with this key.
    Acc(String),
    /// A number written in the graph.
    Constant(Constant),
}

/// A node, as lowering sees it: an expanded graph's node, its inputs
/// resolved.
#[derive(Debug)]
pub struct NodeTerm {
    /// Scoped, as the expansion keyed it: `lit/base_color`, `sum/next`.
    pub key: String,
    /// A built-in op (`value` for a function's input or output), or
    /// [`WGSL_CALL`].
    pub op: String,
    /// The function a [`WGSL_CALL`] calls; its inputs are all given, in
    /// the function's order.
    pub wgsl: Option<Arc<FunctionGraph>>,
    /// Its one output's type.
    pub ty: Type,
    pub inputs: Vec<(String, Value)>,
    /// The `for_each` bodies it's in, by key, outermost first.
    pub scope: Vec<String>,
    /// A `for_each`'s body's result (its `acc` output).
    pub body_acc: Option<Value>,
    /// A material's call left this input to the function's default: a
    /// slot (M18).
    pub left_to_default: bool,
}

/// The op of a call of a function written in WGSL: not expanded, one
/// instruction.
pub(crate) const WGSL_CALL: &str = "wgsl call";

impl NodeTerm {
    pub fn input(&self, name: &str) -> Option<&Value> {
        self.inputs.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

/// A graph's outputs, as the output block hands them to compiling.
/// What a free output (a texture's, a mesh's, a brush set's) must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreeWant {
    Number,
    Mesh,
    Brushes,
    Prefab,
}

#[derive(Debug, Clone, Default)]
pub struct Outputs(pub Vec<(String, Option<Value>)>);

/// Where an error goes among the others: the checker's walk (`.0`), then
/// its order at that place (`.1`).
pub type Sort = (u32, u32);

// ---- the plan: what to build -----------------------------------------------------------

/// How calls are built.
pub(crate) enum Calls<'a> {
    /// One block per call, typed by the function's signature.
    Signatures(&'a dyn Functions),
    /// A composite of the function's blocks.
    Graphs(&'a dyn FunctionGraphs),
}

/// What's being built: its sources and outputs differ.
pub(crate) enum Subject<'a> {
    Material(&'a MaterialGraph),
    Function(&'a FunctionGraph),
}

/// One leaf block to build.
struct LeafPlan {
    /// Errors and [`Typed`] name it by this; terms carry it.
    key: String,
    label: String,
    /// Unique among its siblings.
    block_key: String,
    kind: LeafKind,
    inputs: Vec<InPlan>,
    outputs: Vec<String>,
    scope: Vec<String>,
    left_to_default: bool,
    /// Recorded in [`Typed`] (a node of the graph checked, not inside a
    /// call).
    record: bool,
}

/// One input: where it reads, and how.
struct InPlan {
    name: String,
    /// The leaf and output it reads; `None`: nothing to read (reported).
    from: Option<(usize, String)>,
    /// A swizzle or light field, applied to what it reads.
    path: Vec<String>,
    /// The reference as written (`tint.xyzw`), for errors.
    text: String,
    /// It names a node with several outputs, but not one of them: the
    /// error, if that node works.
    ambiguous: Option<String>,
    site: Sort,
    /// Reads the same as another input that reports (a `for_each`'s
    /// head): no errors of its own.
    quiet: bool,
    /// What errors about it name (`output` for a graph's outputs).
    err_node: String,
    /// Where [`Typed`] records its type.
    record: Option<(String, String)>,
}

enum LeafKind {
    /// A built-in op; `ok`: no structural errors.
    Op { op: &'static ops::Op, ok: bool, site: Sort },
    /// A node that failed while building (unknown op, missing function):
    /// gives nothing.
    Failed,
    /// A call, checked against its function's signature.
    Call { signature: Signature, ok: bool, site: Sort },
    /// A call of a function written in WGSL, inside its call's group: what
    /// it reads are the call's inputs, checked, each a `Value`.
    Wgsl(Arc<FunctionGraph>),
    /// A function's input or output inside a call: its value, passed on
    /// as a `value` node.
    Value,
    Constant(Constant),
    /// A parameter, or a function's input checked alone.
    Name(String, Type),
    /// A stage input; `node`: inside a function, as a node of its own.
    Stage(String, Type, bool),
    ForEachHead { site: Sort, over_missing: bool, init_missing: bool, has_body: bool },
    ForEachTail { site: Sort, wired: bool },
    Output(OutputPlan),
}

enum OutputPlan {
    Material { domain: super::Domain, final_site: Sort, has_opacity: bool },
    Function { outputs: Vec<(String, Type)> },
    /// Any outputs, numeric (a function wrapped for the texture baker).
    Free {
        final_site: Sort,
        /// What its outputs must be: a number (a texture's), a mesh or a
        /// brush set, a prefab.
        want: FreeWant,
    },
}

/// A composite to build: a call's, a body's, or the root.
struct GroupPlan {
    label: String,
    block_key: String,
    doc: &'static str,
    members: Vec<Member>,
}

enum Member {
    Leaf(usize),
    Group(usize),
}

/// A node, once visited: the leaf of each output (a call's outputs are
/// different leaves inside it).
#[derive(Clone)]
struct NodeRef {
    outputs: Vec<(String, usize, String)>,
    /// Its outputs are named (a call's), so references pick one.
    named: bool,
}

#[derive(Clone)]
enum State {
    Visiting,
    Done(Option<NodeRef>),
}

/// What a name is.
enum Found {
    /// A leaf's output: a local, parameter or stage input.
    Value(usize, String),
    Node(Option<NodeRef>),
    Missing,
}

/// A scope being walked: its graph, its key prefix, its `item` and `acc`
/// (a body's: the head leaf), and the one around it.
struct Scope<'s> {
    graph: &'s Graph,
    prefix: String,
    group: usize,
    head: Option<usize>,
    parent: Option<&'s Scope<'s>>,
    /// The `for_each` keys it's inside.
    bodies: Vec<String>,
    state: RefCell<HashMap<String, State>>,
}

/// What a graph's own names (parameters, a function's inputs) and stage
/// inputs resolve to: one per graph, or per call.
struct Root {
    names: Vec<(String, Type)>,
    names_are: &'static str,
    /// The leaves made for them, by name.
    name_leaves: HashMap<String, usize>,
    /// A call's inputs: their value leaves.
    inputs: HashMap<String, usize>,
    stage_leaves: HashMap<String, usize>,
    /// Inside a call: its group, its key prefix (stage inputs are nodes).
    call: Option<(usize, String)>,
    /// The `for_each` bodies the call is in: its nodes are in them too.
    bodies: Vec<String>,
    /// Nodes of the checked graph are recorded in [`Typed`].
    record: bool,
    from_function: bool,
}

pub(crate) struct Plan {
    leaves: Vec<Option<LeafPlan>>,
    groups: Vec<Option<GroupPlan>>,
    errors: Vec<(Sort, GraphError)>,
    seq: u32,
    output: Option<usize>,
}

impl Plan {
    fn site(&mut self) -> Sort {
        self.seq += 1;
        (self.seq, 0)
    }

    fn error(&mut self, site: Sort, error: GraphError) {
        self.errors.push((site, error));
    }

    fn group(&mut self, parent: Option<usize>, label: &str, block_key: &str, doc: &'static str) -> usize {
        self.groups.push(Some(GroupPlan {
            label: label.to_owned(),
            block_key: block_key.to_owned(),
            doc,
            members: Vec::new(),
        }));
        let index = self.groups.len() - 1;
        if let Some(parent) = parent {
            self.groups[parent].as_mut().expect("open").members.push(Member::Group(index));
        }
        index
    }

    #[allow(clippy::too_many_arguments)]
    fn leaf(
        &mut self,
        group: usize,
        key: &str,
        label: &str,
        block_key: &str,
        kind: LeafKind,
        inputs: Vec<InPlan>,
        outputs: &[&str],
        scope: &[String],
    ) -> usize {
        self.leaves.push(Some(LeafPlan {
            key: key.to_owned(),
            label: label.to_owned(),
            block_key: block_key.to_owned(),
            kind,
            inputs,
            outputs: outputs.iter().map(|s| (*s).to_owned()).collect(),
            scope: scope.to_vec(),
            left_to_default: false,
            record: false,
        }));
        let index = self.leaves.len() - 1;
        self.groups[group].as_mut().expect("open").members.push(Member::Leaf(index));
        index
    }

    fn leaf_mut(&mut self, index: usize) -> &mut LeafPlan {
        self.leaves[index].as_mut().expect("planned")
    }
}

/// Plan the blocks of `subject`.
pub(crate) fn plan(subject: &Subject<'_>, calls: &Calls<'_>) -> Plan {
    let mut plan = Plan { leaves: Vec::new(), groups: Vec::new(), errors: Vec::new(), seq: 0, output: None };
    let (graph, names, names_are, label) = match subject {
        Subject::Material(m) => {
            (&m.graph, m.parameters.iter().map(|p| (p.name.clone(), p.ty)).collect(), "parameter", "material")
        }
        Subject::Function(f) => {
            (&f.graph, f.inputs.iter().map(|i| (i.name.clone(), i.ty)).collect(), "input", "function")
        }
    };
    let root_group = plan.group(None, label, "", ROOT_DOC);
    let mut root = Root {
        names,
        names_are,
        name_leaves: HashMap::new(),
        inputs: HashMap::new(),
        stage_leaves: HashMap::new(),
        call: None,
        bodies: Vec::new(),
        record: true,
        from_function: false,
    };
    let scope = Scope {
        graph,
        prefix: String::new(),
        group: root_group,
        head: None,
        parent: None,
        bodies: Vec::new(),
        state: RefCell::default(),
    };
    let mut walk = Walk { plan: &mut plan, calls };
    walk.graph(&mut root, &scope);
    walk.outputs(&mut root, &scope, subject);
    plan
}

const ROOT_DOC: &str = "A material's (or function's) graph as blocks: one per node, linked as its references \
                        read. Stepped once, it checks the graph and builds what compiling it needs.";
const CALL_DOC: &str = "A function call: the function's own nodes, its inputs given by the call (or left to their \
                        defaults), its outputs read by the caller.";
/// A `for_each`'s tail block's label: with a space, which no node's id
/// has, so the blocks' paths name nodes without clashing (`light/next` is
/// node `next` in `light`'s body).
const TAIL_LABEL: &str = "next run";

const BODY_DOC: &str = "A `for_each`: its body, run once for each light, each run getting the light (`item`) and \
                        the value so far (`acc`), and giving the next.";

struct Walk<'p, 'c> {
    plan: &'p mut Plan,
    calls: &'p Calls<'c>,
}

impl Walk<'_, '_> {
    /// Every node of `scope`'s graph, in file order (as the checker did).
    fn graph(&mut self, root: &mut Root, scope: &Scope<'_>) {
        for node in &scope.graph.nodes {
            if !node.inline && root.names.iter().any(|(n, _)| *n == node.id) && root.call.is_none() {
                let site = self.plan.site();
                let key = format!("{}{}", scope.prefix, node.id);
                self.plan.error(site, GraphError::node(&key, format!("`{}` is also a {}: rename one", node.id, root.names_are)));
            }
            if scope.head.is_some() && (node.id == "item" || node.id == "acc") {
                let site = self.plan.site();
                let key = format!("{}{}", scope.prefix, node.id);
                self.plan.error(site, GraphError::node(&key, format!("`{}` is the body's own name: rename the node", node.id)));
            }
            self.node(root, scope, &node.id);
        }
    }

    /// Node `id` of `scope`, planned the first time it's met.
    fn node(&mut self, root: &mut Root, scope: &Scope<'_>, id: &str) -> Option<NodeRef> {
        let key = format!("{}{}", scope.prefix, id);
        let state = scope.state.borrow().get(id).cloned();
        match state {
            Some(State::Visiting) => {
                let site = self.plan.site();
                self.plan.error(site, GraphError::node(&key, "is part of a cycle: it depends on itself"));
                return None;
            }
            Some(State::Done(done)) => return done,
            None => {}
        }
        scope.state.borrow_mut().insert(id.to_owned(), State::Visiting);
        let node = scope.graph.node(id).expect("a node of this graph");
        let done = self.plan_node(root, scope, node, &key);
        scope.state.borrow_mut().insert(id.to_owned(), State::Done(done.clone()));
        done
    }

    fn plan_node(&mut self, root: &mut Root, scope: &Scope<'_>, node: &super::Node, key: &str) -> Option<NodeRef> {
        // Its inputs first: what they read is planned (and its errors
        // placed) before them.
        let mut inputs = Vec::new();
        for (name, input) in &node.inputs {
            inputs.push(self.input(root, scope, input, key, name, Some((key.to_owned(), name.clone()))));
        }
        let given = |name: &str| node.input(name).is_some();

        if node.op == "for_each" {
            return self.for_each(root, scope, node, key, inputs);
        }
        let site = self.plan.site();
        if node.body.is_some() {
            self.plan.error(site, GraphError::at(key, "body", "only a `for_each` has a body"));
        }
        let failed = |walk: &mut Self, inputs: Vec<InPlan>| {
            let leaf = walk.plan.leaf(scope.group, key, &node.id, &node.id, LeafKind::Failed, inputs, &["out"], &scope.bodies);
            Some(NodeRef { outputs: vec![(super::OUT.to_owned(), leaf, "out".to_owned())], named: false })
        };

        if node.calls_function() {
            let signature = match self.calls {
                Calls::Signatures(f) => f.signature(&node.op),
                Calls::Graphs(f) => f.signature(&node.op),
            };
            let signature = match signature {
                Ok(s) => s,
                Err(message) => {
                    self.plan.error((site.0, 1), GraphError::node(key, format!("`{}`: {message}", node.op)));
                    failed(self, inputs);
                    return None;
                }
            };
            let mut ok = true;
            let takes = signature.inputs.iter().map(|(n, ..)| n.as_str()).collect::<Vec<_>>().join(", ");
            for (name, _) in &node.inputs {
                if !signature.inputs.iter().any(|(n, ..)| n == name) {
                    self.plan.error(
                        (site.0, 2),
                        GraphError::at(key, name, format!("`{}` has no input `{name}` (it takes {takes})", node.op)),
                    );
                    ok = false;
                }
            }
            for (i, (name, want, has_default)) in signature.inputs.iter().enumerate() {
                if !given(name) && !has_default {
                    self.plan.error((site.0, 3 + i as u32), GraphError::at(key, name, format!("missing: a {want}")));
                    ok = false;
                }
            }
            if let (Calls::Graphs(functions), true) = (self.calls, ok) {
                let functions: &dyn FunctionGraphs = *functions;
                return self.call(root, scope, node, key, inputs, functions);
            }
            let outputs: Vec<&str> = signature.outputs.iter().map(|(n, _)| n.as_str()).collect();
            let leaf = self.plan.leaf(
                scope.group,
                key,
                &node.id,
                &node.id,
                LeafKind::Call { signature: signature.clone(), ok, site },
                inputs,
                &outputs,
                &scope.bodies,
            );
            self.plan.leaf_mut(leaf).record = root.record;
            return Some(NodeRef {
                outputs: signature.outputs.iter().map(|(n, _)| (n.clone(), leaf, n.clone())).collect(),
                named: true,
            });
        }

        let Some(op) = ops::builtin(&node.op) else {
            self.plan.error(
                (site.0, 1),
                GraphError::node(
                    key,
                    format!("no op `{}` (a built-in op, or a function's path: `functions/{}`)", node.op, node.op),
                ),
            );
            failed(self, inputs);
            return None;
        };
        let mut ok = true;
        for (name, _) in &node.inputs {
            if !op.inputs.contains(&name.as_str()) {
                let takes = if op.inputs.is_empty() { "nothing".to_owned() } else { op.inputs.join(", ") };
                self.plan.error(
                    (site.0, 2),
                    GraphError::at(key, name, format!("`{}` has no input `{name}` (it takes {takes})", op.name)),
                );
                ok = false;
            }
        }
        for name in op.inputs {
            if !given(name) && op.default_of(name).is_none() {
                self.plan.error(
                    (site.0, 3),
                    GraphError::at(key, name, format!("missing (`{}` takes {})", op.name, op.inputs.join(", "))),
                );
                ok = false;
            }
        }
        let leaf = self.plan.leaf(
            scope.group,
            key,
            &node.id,
            &node.id,
            LeafKind::Op { op, ok, site: (site.0, 4) },
            inputs,
            &["out"],
            &scope.bodies,
        );
        let record = root.record;
        let leaf_plan = self.plan.leaf_mut(leaf);
        leaf_plan.record = record;
        leaf_plan.left_to_default = node.left_to_default;
        Some(NodeRef { outputs: vec![(super::OUT.to_owned(), leaf, "out".to_owned())], named: false })
    }

    fn for_each(
        &mut self,
        root: &mut Root,
        scope: &Scope<'_>,
        node: &super::Node,
        key: &str,
        inputs: Vec<InPlan>,
    ) -> Option<NodeRef> {
        let site = self.plan.site();
        for (name, _) in &node.inputs {
            if name != "over" && name != "init" {
                self.plan.error(site, GraphError::at(key, name, "`for_each` takes over and init, and a body"));
            }
        }
        let over_missing = node.input("over").is_none();
        let init_missing = node.input("init").is_none();
        let group = self.plan.group(Some(scope.group), &node.id, &node.id, BODY_DOC);
        let head_inputs: Vec<InPlan> = inputs.iter().filter(|i| i.name == "over" || i.name == "init").map(copy_input).collect();
        let head = self.plan.leaf(
            group,
            key,
            "for each",
            "#head",
            LeafKind::ForEachHead { site, over_missing, init_missing, has_body: node.body.is_some() },
            head_inputs,
            &["item", "acc"],
            &scope.bodies,
        );
        let mut tail_inputs: Vec<InPlan> = inputs;
        let Some(body) = &node.body else {
            let site = self.plan.site();
            self.plan.leaf(group, key, TAIL_LABEL, "#tail", LeafKind::ForEachTail { site, wired: false }, tail_inputs, &["out"], &scope.bodies);
            return None;
        };
        let bodies: Vec<String> = scope.bodies.iter().cloned().chain([key.to_owned()]).collect();
        let inner = Scope {
            graph: body,
            prefix: format!("{key}/"),
            group,
            head: Some(head),
            parent: Some(scope),
            bodies,
            state: RefCell::default(),
        };
        self.graph(root, &inner);
        let tail_site = self.plan.site();
        let mut wired = false;
        for (i, (name, input)) in body.output.iter().enumerate() {
            if name != "acc" {
                self.plan.error(
                    (tail_site.0, i as u32),
                    GraphError::at(key, name, "a body's only output is `acc`: the value the next item gets"),
                );
                continue;
            }
            wired = true;
            let mut next = self.input(root, &inner, input, key, "acc", Some((key.to_owned(), "acc".to_owned())));
            next.site = (tail_site.0, i as u32);
            next.name = "next".to_owned();
            tail_inputs.push(next);
        }
        if !wired {
            self.plan.error((tail_site.0, body.output.len() as u32), GraphError::at(key, "acc", "the body's `[output]` needs `acc`"));
        }
        let tail = self.plan.leaf(
            group,
            key,
            TAIL_LABEL,
            "#tail",
            LeafKind::ForEachTail { site: (tail_site.0, body.output.len() as u32 + 1), wired },
            tail_inputs,
            &["out"],
            &scope.bodies,
        );
        self.plan.leaf_mut(tail).record = root.record;
        Some(NodeRef { outputs: vec![(super::OUT.to_owned(), tail, "out".to_owned())], named: false })
    }

    /// A call as a composite of its function's blocks (compiling).
    fn call(
        &mut self,
        root: &mut Root,
        scope: &Scope<'_>,
        node: &super::Node,
        key: &str,
        inputs: Vec<InPlan>,
        functions: &dyn FunctionGraphs,
    ) -> Option<NodeRef> {
        let function = match functions.function(&node.op) {
            Ok(f) => f,
            Err(message) => {
                let site = self.plan.site();
                self.plan.error(site, GraphError::node(key, format!("`{}`: {message}", node.op)));
                return None;
            }
        };
        let group = self.plan.group(Some(scope.group), &node.id, &node.id, CALL_DOC);
        let prefix = format!("{key}/");
        let from_function = root.from_function || root.call.is_some();
        let mut inner_root = Root {
            names: function.inputs.iter().map(|i| (i.name.clone(), i.ty)).collect(),
            names_are: "input",
            name_leaves: HashMap::new(),
            inputs: HashMap::new(),
            stage_leaves: HashMap::new(),
            call: Some((group, prefix.clone())),
            bodies: scope.bodies.clone(),
            record: false,
            from_function,
        };
        let bodies = scope.bodies.clone();
        let mut given: HashMap<&str, InPlan> = HashMap::new();
        for plan in inputs {
            let name = node.inputs.iter().find(|(n, _)| *n == plan.name).map(|(n, _)| n.as_str()).unwrap_or_default();
            given.insert(name, plan);
        }
        for input in &function.inputs {
            let id = format!("{prefix}{}", input.name);
            let (x, left_to_default) = match (given.remove(input.name.as_str()), &input.default) {
                (Some(mut plan), _) => {
                    plan.name = "x".to_owned();
                    plan.record = None;
                    (plan, false)
                }
                (None, Some(InputDefault::Value(value))) => {
                    let constant = self.constant(group, *value, &bodies);
                    (linked("x", constant, "out", key), !from_function)
                }
                (None, Some(InputDefault::Stage(stage))) => {
                    let ty = ops::stage_input(stage).unwrap_or(Type::F32);
                    let stage_key = format!("{id}.default");
                    let leaf = self.plan.leaf(
                        group,
                        &stage_key,
                        &format!("{}.default", input.name),
                        &format!("{}.default", input.name),
                        LeafKind::Stage(stage.clone(), ty, true),
                        Vec::new(),
                        &["out"],
                        &bodies,
                    );
                    (linked("x", leaf, "out", key), false)
                }
                (None, None) => continue,
            };
            let leaf = self.plan.leaf(group, &id, &input.name, &input.name, LeafKind::Value, vec![x], &["out"], &bodies);
            self.plan.leaf_mut(leaf).left_to_default = left_to_default;
            inner_root.inputs.insert(input.name.clone(), leaf);
        }
        let inner = Scope {
            graph: &function.graph,
            prefix: prefix.clone(),
            group,
            head: None,
            parent: None,
            bodies: bodies.clone(),
            state: RefCell::default(),
        };
        self.graph(&mut inner_root, &inner);
        let mut outputs = Vec::new();
        if function.wgsl.is_some() {
            let given = function.inputs.iter().filter_map(|i| {
                let mut input = linked(&i.name, *inner_root.inputs.get(&i.name)?, "out", key);
                input.quiet = true;
                Some(input)
            });
            let given = given.collect();
            let names: Vec<&str> = function.outputs.iter().map(|(n, _)| n.as_str()).collect();
            // `#`: no input of the function's is called that.
            let leaf = self.plan.leaf(
                group,
                &format!("{key}/#wgsl"),
                "wgsl",
                "#wgsl",
                LeafKind::Wgsl(Arc::new((*function).clone())),
                given,
                &names,
                &bodies,
            );
            outputs.extend(names.iter().map(|name| ((*name).to_owned(), leaf, (*name).to_owned())));
        }
        for (name, input) in &function.graph.output {
            let x = self.input(&mut inner_root, &inner, input, key, name, None);
            let mut x = x;
            x.name = "x".to_owned();
            let leaf = self.plan.leaf(
                group,
                &format!("{key}.{name}"),
                &format!("out.{name}"),
                &format!("#out.{name}"),
                LeafKind::Value,
                vec![x],
                &["out"],
                &bodies,
            );
            outputs.push((name.clone(), leaf, "out".to_owned()));
        }
        Some(NodeRef { outputs, named: true })
    }

    /// A constant's block (one per use).
    fn constant(&mut self, group: usize, value: Constant, scope: &[String]) -> usize {
        let n = self.plan.leaves.len();
        self.plan.leaf(
            group,
            &format!("#{n}"),
            &constant_text(&value),
            &format!("#const{n}"),
            LeafKind::Constant(value),
            Vec::new(),
            &["out"],
            scope,
        )
    }

    /// Plan an input of node `node` (or of the output, `output`): what it
    /// reads, planned first.
    fn input(
        &mut self,
        root: &mut Root,
        scope: &Scope<'_>,
        input: &Input,
        node: &str,
        name: &str,
        record: Option<(String, String)>,
    ) -> InPlan {
        let record = record.map(|(n, i)| if n == "output" { (format!("{}output", scope.prefix), i) } else { (n, i) });
        match input {
            Input::Constant(c) => {
                let leaf = self.constant(scope.group, *c, &scope.bodies);
                let site = self.plan.site();
                InPlan {
                    name: name.to_owned(),
                    from: Some((leaf, "out".to_owned())),
                    path: Vec::new(),
                    text: String::new(),
                    ambiguous: None,
                    site,
                    quiet: false,
                    err_node: node.to_owned(),
                    record,
                }
            }
            Input::Ref(r) => {
                let found = self.find(root, scope, &r.base);
                let site = self.plan.site();
                let mut plan = InPlan {
                    name: name.to_owned(),
                    from: None,
                    path: r.path.clone(),
                    text: r.to_string(),
                    ambiguous: None,
                    site,
                    quiet: false,
                    err_node: node.to_owned(),
                    record,
                };
                match found {
                    Found::Value(leaf, port) => plan.from = Some((leaf, port)),
                    Found::Node(None) => {}
                    Found::Node(Some(node_ref)) => {
                        let named = r.path.first().and_then(|p| node_ref.outputs.iter().find(|(n, ..)| n == p));
                        match (named, node_ref.outputs.as_slice()) {
                            (Some((_, leaf, port)), _) => {
                                plan.from = Some((*leaf, port.clone()));
                                plan.path.remove(0);
                            }
                            (None, [(_, leaf, port)]) => plan.from = Some((*leaf, port.clone())),
                            (None, all) => {
                                let names: Vec<String> =
                                    all.iter().map(|(n, ..)| format!("`{}.{n}`", r.base)).collect();
                                plan.ambiguous =
                                    Some(format!("`{}` has several outputs: name one ({})", r.base, names.join(", ")));
                                plan.from = all.first().map(|(_, leaf, port)| (*leaf, port.clone()));
                            }
                        }
                        let _ = node_ref.named;
                    }
                    Found::Missing => {
                        self.plan.error(
                            site,
                            GraphError::at(
                                node,
                                name,
                                format!("`{}` isn't a node, {} or stage input here", r.base, root.names_are),
                            ),
                        );
                    }
                }
                plan
            }
        }
    }

    /// What `name` is in `scope`: a body's own names, then its nodes, then
    /// the scope around it; then parameters (or inputs); then stage inputs.
    fn find(&mut self, root: &mut Root, scope: &Scope<'_>, name: &str) -> Found {
        let mut at = Some(scope);
        while let Some(s) = at {
            if let Some(head) = s.head
                && (name == "item" || name == "acc")
            {
                return Found::Value(head, name.to_owned());
            }
            if s.graph.node(name).is_some() {
                return Found::Node(self.node(root, s, name));
            }
            at = s.parent;
        }
        if let Some(&leaf) = root.inputs.get(name) {
            return Found::Value(leaf, "out".to_owned());
        }
        if let Some((_, ty)) = root.names.iter().find(|(n, _)| n == name).cloned() {
            if root.call.is_some() {
                return Found::Node(None); // an input left out, refused by checking
            }
            let leaf = match root.name_leaves.get(name) {
                Some(&leaf) => leaf,
                None => {
                    let leaf = self.plan.leaf(
                        root_group(scope),
                        name,
                        name,
                        &format!("#name.{name}"),
                        LeafKind::Name(name.to_owned(), ty),
                        Vec::new(),
                        &["out"],
                        &[],
                    );
                    root.name_leaves.insert(name.to_owned(), leaf);
                    leaf
                }
            };
            return Found::Value(leaf, "out".to_owned());
        }
        let Some(ty) = ops::stage_input(name) else { return Found::Missing };
        let leaf = match root.stage_leaves.get(name) {
            Some(&leaf) => leaf,
            None => {
                let (group, key, node) = match &root.call {
                    Some((group, prefix)) => (*group, format!("{prefix}{name}"), true),
                    None => (root_group(scope), name.to_owned(), false),
                };
                let bodies = root.bodies.clone();
                let leaf = self.plan.leaf(
                    group,
                    &key,
                    name,
                    &format!("#stage.{name}"),
                    LeafKind::Stage(name.to_owned(), ty, node),
                    Vec::new(),
                    &["out"],
                    &bodies,
                );
                root.stage_leaves.insert(name.to_owned(), leaf);
                leaf
            }
        };
        Found::Value(leaf, "out".to_owned())
    }

    /// The graph's outputs, checked by the output block.
    fn outputs(&mut self, root: &mut Root, scope: &Scope<'_>, subject: &Subject<'_>) {
        let mut inputs = Vec::new();
        let kind = match subject {
            Subject::Material(material) => {
                // A texture graph's outputs are its textures, a mesh
                // graph's its mesh: any names.
                let free = material.domain.has_free_outputs();
                let allowed = domain_outputs(material.domain);
                let list = allowed.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ");
                for (name, input) in &material.graph.output {
                    let site = self.plan.site();
                    if !free && !allowed.iter().any(|(n, _)| n == name) {
                        self.plan.error(
                            site,
                            GraphError::at("output", name, format!("a {} material's outputs are {list}", material.domain.name())),
                        );
                        continue;
                    }
                    inputs.push(self.input(root, scope, input, "output", name, Some(("output".to_owned(), name.clone()))));
                }
                let final_site = self.plan.site();
                let has = |n: &str| material.graph.output.iter().any(|(o, _)| o == n);
                if free && material.graph.output.is_empty() {
                    self.plan.error(final_site, GraphError::file("no `[output]`: the textures it makes (`albedo = \"...\"`)"));
                } else if !has("color") && !free {
                    self.plan.error(final_site, GraphError::at("output", "color", "no `color`: what the material draws"));
                }
                if free {
                    let want = if material.domain.is_geometry() {
                        FreeWant::Mesh
                    } else if material.domain.is_brushes() {
                        FreeWant::Brushes
                    } else if material.domain.is_prefab() {
                        FreeWant::Prefab
                    } else {
                        FreeWant::Number
                    };
                    OutputPlan::Free { final_site, want }
                } else {
                    OutputPlan::Material { domain: material.domain, final_site, has_opacity: has("opacity") }
                }
            }
            Subject::Function(function) => {
                for (name, input) in &function.graph.output {
                    if !function.outputs.iter().any(|(n, _)| n == name) {
                        continue;
                    }
                    inputs.push(self.input(root, scope, input, "output", name, Some(("output".to_owned(), name.clone()))));
                }
                OutputPlan::Function { outputs: function.outputs.clone() }
            }
        };
        let leaf = self.plan.leaf(scope.group, "output", "output", "#output", LeafKind::Output(kind), inputs, &[], &[]);
        self.plan.output = Some(leaf);
    }
}

/// The root's group (parameters and stage inputs live there).
fn root_group(scope: &Scope<'_>) -> usize {
    let mut at = scope;
    while let Some(parent) = at.parent {
        at = parent;
    }
    at.group
}

fn copy_input(i: &InPlan) -> InPlan {
    InPlan {
        name: i.name.clone(),
        from: i.from.clone(),
        path: i.path.clone(),
        text: i.text.clone(),
        ambiguous: i.ambiguous.clone(),
        site: i.site,
        quiet: true,
        err_node: i.err_node.clone(),
        record: None,
    }
}

fn linked(name: &str, leaf: usize, port: &str, err_node: &str) -> InPlan {
    InPlan {
        name: name.to_owned(),
        from: Some((leaf, port.to_owned())),
        path: Vec::new(),
        text: String::new(),
        ambiguous: None,
        site: (0, 0),
        quiet: false,
        err_node: err_node.to_owned(),
        record: None,
    }
}

fn constant_text(c: &Constant) -> String {
    let floats = c.floats();
    match c.ty() {
        Type::Bool => (floats.first().copied().unwrap_or_default() != 0.0).to_string(),
        _ if floats.len() == 1 => format!("{}", floats[0]),
        _ => format!("[{}]", floats.iter().map(|f| f.to_string()).collect::<Vec<_>>().join(", ")),
    }
}

// ---- the blocks ---------------------------------------------------------------------

/// What a block found, read back after the step.
#[derive(Default)]
struct Report {
    errors: Vec<(Sort, GraphError)>,
    outputs: Option<Vec<(String, Type)>>,
    inputs: Vec<((String, String), Type)>,
}

/// A material node (or a function's input or output, a parameter, a
/// constant, a stage input, the graph's outputs) as a block.
pub struct NodeBlock {
    leaf: LeafPlan,
    ins: Vec<In<Expr>>,
    outs: Vec<Out<Expr>>,
    outputs_port: Option<Out<Outputs>>,
    report: Report,
}

impl Ports for NodeBlock {
    fn register_ports(&mut self, r: &mut Registrar<'_>) {
        for input in &self.leaf.inputs {
            let handle = if input.from.is_some() { r.input(Spec::from(input.name.as_str()), Expr::default()) } else { In::default() };
            self.ins.push(handle);
        }
        // Keyed apart from the inputs: a function may have an input and an
        // output of one name (`remap`'s `x`).
        for name in &self.leaf.outputs {
            self.outs.push(r.output(Spec::new(Key::named(&format!("out:{name}")), name.clone()), Expr::default()));
        }
        if matches!(self.leaf.kind, LeafKind::Output(_)) {
            self.outputs_port = Some(r.output("outputs", Outputs::default()));
        }
    }

    fn doc(&self) -> &'static str {
        match &self.leaf.kind {
            LeafKind::Op { op, .. } => op.doc,
            LeafKind::Failed => "A node that couldn't be built (see its error): it gives nothing.",
            LeafKind::Call { .. } => "A function call, checked against the function's inputs and outputs.",
            LeafKind::Wgsl(_) => "A function written in WGSL, called: the shader has its code as its file does.",
            LeafKind::Value => "A function's input (what the call gives, or its default) or output, passed on.",
            LeafKind::Constant(_) => "A number written in the graph: code in the shader, not a slot (M9).",
            LeafKind::Name(..) => "A parameter: a value the material's users set, a slot of the shared shader.",
            LeafKind::Stage(..) => "A stage input: a value the pass gives every vertex or pixel (`uv`, `time`).",
            LeafKind::ForEachHead { .. } => "The start of a `for_each`: the list to run over, and the first value.",
            LeafKind::ForEachTail { .. } => "The end of a `for_each`: the body's result, the value the next run gets.",
            LeafKind::Output(_) => "The graph's outputs, checked against what its domain (or signature) takes.",
        }
    }
}

#[okami_block::block]
impl Block for NodeBlock {
    fn process(&mut self, io: &Io) {
        let mut report = Report::default();
        let mut got: Vec<Option<Value>> = Vec::new();
        for (plan, &port) in self.leaf.inputs.iter().zip(&self.ins) {
            let value = if plan.from.is_some() { io.read(port).0.clone() } else { None };
            let value = value.and_then(|v| resolve_path(v, plan, &mut report));
            if let (Some(v), Some(record)) = (&value, &plan.record) {
                report.inputs.push((record.clone(), v.ty));
            }
            got.push(value);
        }
        let outputs = self.evaluate(&got, &mut report);
        for (i, port) in self.outs.iter().enumerate() {
            let value = outputs.as_ref().and_then(|o| o.get(i).cloned().flatten());
            *io.write(*port) = Expr(value);
        }
        if let (Some(port), LeafKind::Output(_)) = (self.outputs_port, &self.leaf.kind) {
            let list = self.leaf.inputs.iter().zip(&got).map(|(p, v)| (p.name.clone(), v.clone())).collect();
            *io.write(port) = Outputs(list);
        }
        if self.leaf.record
            && let Some(outs) = &outputs
            && outs.iter().all(Option::is_some)
            && !outs.is_empty()
        {
            report.outputs = Some(
                self.leaf.outputs.iter().zip(outs).map(|(n, v)| (n.clone(), v.as_ref().expect("all").ty)).collect(),
            );
        }
        self.report = report;
    }
}

/// `value` with `plan`'s path applied (a light's field, a swizzle), or
/// `None` with the error.
fn resolve_path(mut value: Value, plan: &InPlan, report: &mut Report) -> Option<Value> {
    let fail = |report: &mut Report, message: String| {
        if !plan.quiet {
            report.errors.push((plan.site, GraphError::at(&plan.err_node, &plan.name_for_errors(), message)));
        }
        None
    };
    if let Some(message) = &plan.ambiguous {
        return fail(report, message.clone());
    }
    let mut swizzled = false;
    for part in &plan.path {
        if swizzled {
            return fail(report, format!("`{}`: nothing after a swizzle", plan.text));
        }
        value.ty = match value.ty {
            Type::Light => match ops::light_field(part) {
                Some(field) => field,
                None => {
                    return fail(report, format!("a light has color, intensity, position, direction, range, not `{part}`"));
                }
            },
            ty => match super::check::swizzle(ty, part) {
                Ok(t) => {
                    swizzled = true;
                    t
                }
                Err(message) => return fail(report, format!("`{}`: {message}", plan.text)),
            },
        };
        value.path.push(part.clone());
    }
    Some(value)
}

impl InPlan {
    /// The input errors name: a body's result is its `for_each`'s `acc`.
    fn name_for_errors(&self) -> String {
        if self.name == "next" { "acc".to_owned() } else { self.name.clone() }
    }
}

impl NodeBlock {
    fn new(leaf: LeafPlan) -> Self {
        Self { leaf, ins: Vec::new(), outs: Vec::new(), outputs_port: None, report: Report::default() }
    }

    /// The input named `name`, if it got a value.
    fn given<'v>(&self, got: &'v [Option<Value>], name: &str) -> Option<&'v Value> {
        self.leaf.inputs.iter().zip(got).find(|(p, _)| p.name == name).and_then(|(_, v)| v.as_ref())
    }

    fn term(&self, op: &str, ty: Type, inputs: Vec<(String, Value)>, body_acc: Option<Value>) -> Value {
        Value {
            ty,
            arg: Arg::Node(Arc::new(NodeTerm {
                key: self.leaf.key.clone(),
                op: op.to_owned(),
                ty,
                inputs,
                scope: self.leaf.scope.clone(),
                body_acc,
                left_to_default: self.leaf.left_to_default,
                wgsl: match &self.leaf.kind {
                    LeafKind::Wgsl(function) => Some(function.clone()),
                    _ => None,
                },
            })),
            path: Vec::new(),
        }
    }

    /// This node's outputs (in `leaf.outputs` order), from what it got.
    fn evaluate(&self, got: &[Option<Value>], report: &mut Report) -> Option<Vec<Option<Value>>> {
        let key = self.leaf.key.as_str();
        let complete = got.iter().all(Option::is_some);
        let all: Vec<(String, Value)> = self
            .leaf
            .inputs
            .iter()
            .zip(got)
            .filter_map(|(p, v)| Some((p.name.clone(), v.clone()?)))
            .collect();
        let value = |ty: Type, arg: Arg| Value { ty, arg, path: Vec::new() };
        match &self.leaf.kind {
            LeafKind::Failed => None,
            LeafKind::Constant(c) => Some(vec![Some(value(c.ty(), Arg::Constant(*c)))]),
            LeafKind::Name(name, ty) => Some(vec![Some(value(*ty, Arg::Param(name.clone())))]),
            LeafKind::Stage(name, ty, false) => Some(vec![Some(value(*ty, Arg::Stage(name.clone())))]),
            LeafKind::Stage(name, ty, true) => Some(vec![Some(self.term(name, *ty, Vec::new(), None))]),
            LeafKind::Wgsl(function) => {
                if !complete {
                    return None;
                }
                let call = self.term(WGSL_CALL, function.outputs.first()?.1, all, None);
                // Of a struct, each output is a field.
                let fields = function.wgsl.as_ref()?.returns_struct;
                let output = |(name, ty): &(String, Type)| {
                    let path = if fields { vec![name.clone()] } else { Vec::new() };
                    Some(Value { ty: *ty, arg: call.arg.clone(), path })
                };
                Some(function.outputs.iter().map(output).collect())
            }
            LeafKind::Value => {
                let x = got.first()?.clone()?;
                Some(vec![Some(self.term("value", x.ty, vec![("x".to_owned(), x)], None))])
            }
            LeafKind::Op { op, ok, site } => {
                if !ok || !complete {
                    return None;
                }
                // An input left out has its default: a number.
                let ordered: Vec<Type> = op
                    .inputs
                    .iter()
                    .map(|n| self.given(got, n).map(|v| v.ty).or(op.default_of(n).map(|_| Type::F32)))
                    .collect::<Option<_>>()?;
                match op.type_of(&ordered) {
                    Ok(ty) => Some(vec![Some(self.term(op.name, ty, all, None))]),
                    Err((input, message)) => {
                        report.errors.push((*site, GraphError { node: Some(key.to_owned()), input: input.map(str::to_owned), message }));
                        None
                    }
                }
            }
            LeafKind::Call { signature, ok, site } => {
                let mut ok = *ok && complete;
                for (i, (name, want, _)) in signature.inputs.iter().enumerate() {
                    if let Some(v) = self.given(got, name)
                        && !v.ty.fits(*want)
                    {
                        report.errors.push(((site.0, 3 + i as u32), GraphError::at(key, name, format!("a {want}, not {}", v.ty))));
                        ok = false;
                    }
                }
                ok.then(|| signature.outputs.iter().map(|(_, ty)| Some(value(*ty, Arg::Param(String::new())))).collect())
            }
            LeafKind::ForEachHead { site, over_missing, init_missing, has_body } => {
                let over = self.given(got, "over").map(|v| v.ty);
                let init = self.given(got, "init").map(|v| v.ty);
                match over {
                    Some(Type::Lights) | None => {}
                    Some(other) => report.errors.push(((site.0, 1), GraphError::at(key, "over", format!("a list (`lights`), not {other}")))),
                }
                if over.is_none() && *over_missing {
                    report.errors.push(((site.0, 1), GraphError::at(key, "over", "missing: the list to run over (`lights`)")));
                }
                let acc = match init {
                    Some(ty) if ty.is_numeric() || ty == Type::Bool => Some(ty),
                    Some(other) => {
                        report.errors.push(((site.0, 2), GraphError::at(key, "init", format!("a number, vector or bool, not {other}"))));
                        None
                    }
                    None => {
                        if *init_missing {
                            report.errors.push(((site.0, 2), GraphError::at(key, "init", "missing: the value before the first item")));
                        }
                        None
                    }
                };
                if !has_body {
                    report.errors.push(((site.0, 3), GraphError::at(key, "body", "missing: the nodes run for each item")));
                }
                let acc = acc?;
                Some(vec![Some(value(Type::Light, Arg::Item(key.to_owned()))), Some(value(acc, Arg::Acc(key.to_owned())))])
            }
            LeafKind::ForEachTail { site, wired } => {
                let site = self.leaf.inputs.iter().find(|p| p.name == "next").map_or(*site, |p| p.site);
                let over = self.given(got, "over").map(|v| v.ty);
                let init = self.given(got, "init");
                let over_ok = over == Some(Type::Lights);
                let acc = init.map(|v| v.ty).filter(|ty| ty.is_numeric() || *ty == Type::Bool);
                let next = self.given(got, "next");
                let next_ok = match (next, acc) {
                    (Some(n), Some(acc)) if !n.ty.fits(acc) => {
                        report.errors.push((site, GraphError::at(key, "acc", format!("a {acc} (as init), not {}", n.ty))));
                        false
                    }
                    (Some(_), Some(_)) => true,
                    _ => false,
                };
                let inputs_ok = self.leaf.inputs.iter().zip(got).all(|(p, v)| p.name == "next" || v.is_some());
                if !(over_ok && next_ok && *wired && inputs_ok) {
                    return None;
                }
                let acc = acc?;
                let inputs: Vec<(String, Value)> = all.iter().filter(|(n, _)| n != "next").cloned().collect();
                Some(vec![Some(self.term("for_each", acc, inputs, next.cloned()))])
            }
            LeafKind::Output(OutputPlan::Material { final_site, has_opacity, domain }) => {
                let allowed = domain_outputs(*domain);
                let mut color = None;
                for (plan, v) in self.leaf.inputs.iter().zip(got) {
                    let Some(v) = v else { continue };
                    let types = allowed.iter().find(|(n, _)| *n == plan.name).map(|(_, t)| *t).unwrap_or_default();
                    if !types.iter().any(|t| v.ty.fits(*t)) {
                        let want = types.iter().map(|t| t.name()).collect::<Vec<_>>().join(" or ");
                        report.errors.push((plan.site, GraphError::at("output", &plan.name, format!("a {want}, not {}", v.ty))));
                    }
                    if plan.name == "color" {
                        color = Some(v.ty);
                    }
                }
                if color == Some(Type::Vec4) && *has_opacity {
                    report.errors.push((
                        *final_site,
                        GraphError::at(
                            "output",
                            "opacity",
                            "`color` is a vec4, whose alpha is the opacity: leave `opacity` out, or make `color` a vec3",
                        ),
                    ));
                }
                Some(Vec::new())
            }
            LeafKind::Output(OutputPlan::Free { final_site, want }) => {
                for (plan, v) in self.leaf.inputs.iter().zip(got) {
                    let Some(v) = v else { continue };
                    let message = match want {
                        FreeWant::Mesh if v.ty != Type::Mesh => {
                            format!("a mesh (a primitive: {}; or along lines: {}), not {}", ops::MESH_PRIMITIVES.join(", "), ops::MESHES_ALONG.join(", "), v.ty)
                        }
                        FreeWant::Brushes if v.ty != Type::Brushes => format!("a brush set (a `brush_set` node), not a {}", v.ty),
                        FreeWant::Prefab if v.ty != Type::Prefab => {
                            format!("a prefab ({}), not a {}", ops::PREFAB_OPS.join(", "), v.ty)
                        }
                        FreeWant::Number if !v.ty.is_numeric() => format!("a number or vector, not {}", v.ty),
                        _ => continue,
                    };
                    report.errors.push((*final_site, GraphError::at("output", &plan.name, message)));
                }
                Some(Vec::new())
            }
            LeafKind::Output(OutputPlan::Function { outputs }) => {
                for (plan, v) in self.leaf.inputs.iter().zip(got) {
                    let Some(v) = v else { continue };
                    if let Some((_, want)) = outputs.iter().find(|(n, _)| *n == plan.name)
                        && !v.ty.fits(*want)
                    {
                        report.errors.push((plan.site, GraphError::at("output", &plan.name, format!("a {want}, not {}", v.ty))));
                    }
                }
                Some(Vec::new())
            }
        }
    }
}

/// A link to make: a leaf's output (by name) to a leaf's input (by index).
type Link = ((usize, String), (usize, usize));

/// A composite: the root, a call, or a `for_each`'s body.
pub struct GraphBlock {
    plan: Option<GroupPlan>,
    /// Its leaves and their blocks, filled in once built.
    leaf_plans: Vec<(usize, LeafPlan)>,
    groups_in: Vec<GraphBlock>,
    doc: &'static str,
    leaves: Vec<(usize, Child<NodeBlock>)>,
    groups: Vec<Child<GraphBlock>>,
    compile: Option<CompileBlock>,
    compile_child: Option<Child<CompileBlock>>,
    /// The root links every input to what it reads.
    links: Option<Vec<Link>>,
    output_leaf: Option<usize>,
}

impl Ports for GraphBlock {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        self.doc
    }
}

#[okami_block::block]
impl Block for GraphBlock {
    fn register(&mut self, r: &mut Registrar<'_>) {
        let Some(plan) = self.plan.take() else { return };
        let mut leaf_plans: HashMap<usize, LeafPlan> = std::mem::take(&mut self.leaf_plans).into_iter().collect();
        let mut groups = std::mem::take(&mut self.groups_in).into_iter();
        for member in plan.members {
            match member {
                Member::Leaf(index) => {
                    let leaf = leaf_plans.remove(&index).expect("this group's");
                    let spec = Spec::new(Key::named(&leaf.block_key), leaf.label.clone());
                    let child = r.child(spec, NodeBlock::new(leaf));
                    self.leaves.push((index, child));
                }
                Member::Group(_) => {
                    let group = groups.next().expect("this group's");
                    let (key, label) = group.key_and_label();
                    let child = r.child(Spec::new(Key::named(&key), label), group);
                    self.groups.push(child);
                }
            }
        }
        if let Some(compile) = self.compile.take() {
            self.compile_child = Some(r.child(Spec::new(Key::named("#compile"), "compile"), compile));
        }
    }

    fn link(&mut self, l: &mut Linker<'_>) -> Result<(), LinkError> {
        let Some(links) = self.links.take() else { return Ok(()) };
        let mut handles: HashMap<usize, Child<NodeBlock>> = HashMap::new();
        gather(l, &self.leaves, &self.groups, &mut handles);
        for ((from, port), (to, input)) in links {
            let (Some(&from), Some(&to)) = (handles.get(&from), handles.get(&to)) else { continue };
            let Some(output) = l[from].leaf.outputs.iter().position(|o| *o == port).map(|i| l[from].outs[i]) else {
                continue;
            };
            let input = l[to].ins[input];
            l.connect(output, input)?;
        }
        if let (Some(compile), Some(output)) = (self.compile_child, self.output_leaf.and_then(|o| handles.get(&o)))
            && let Some(outputs) = l[*output].outputs_port
        {
            let input = l[compile].outputs;
            l.connect(outputs, input)?;
        }
        Ok(())
    }
}

/// Every leaf's block handle, by plan index, down through the composites.
fn gather(l: &Linker<'_>, leaves: &[(usize, Child<NodeBlock>)], groups: &[Child<GraphBlock>], out: &mut HashMap<usize, Child<NodeBlock>>) {
    for (index, child) in leaves {
        out.insert(*index, *child);
    }
    for group in groups {
        let block = &l[*group];
        gather(l, &block.leaves, &block.groups, out);
    }
}

impl GraphBlock {
    fn key_and_label(&self) -> (String, String) {
        let plan = self.plan.as_ref().expect("not built yet");
        (plan.block_key.clone(), plan.label.clone())
    }
}

/// Lowers the graph's outputs: the whole-graph part of compiling.
pub struct CompileBlock {
    material: MaterialGraph,
    outputs: In<Outputs>,
    result: Option<Result<super::CompiledMaterial, Vec<GraphError>>>,
}

impl Ports for CompileBlock {
    fn register_ports(&mut self, r: &mut Registrar<'_>) {
        self.outputs = r.input("outputs", Outputs::default());
    }

    fn doc(&self) -> &'static str {
        "Compiles the material: places each node in the vertex or fragment stage (and inside the branch or loop \
         that needs it), numbers the slots and lowers it all in a canonical order, so two materials computing \
         the same thing share a shader, then writes the WGSL."
    }
}

#[okami_block::block]
impl Block for CompileBlock {
    fn process(&mut self, io: &Io) {
        let outputs = io.read(self.outputs).0.clone();
        self.result = Some(super::compile::lower(&self.material, &outputs));
    }
}

// ---- running a plan -------------------------------------------------------------------

/// The blocks of a plan, as a workstream (built, not yet stepped).
pub(crate) fn build(mut plan: Plan, compile: Option<&MaterialGraph>) -> Result<(Workstream, Vec<(Sort, GraphError)>), String> {
    let mut links = Vec::new();
    for (to, leaf) in plan.leaves.iter().enumerate() {
        let Some(leaf) = leaf else { continue };
        for (i, input) in leaf.inputs.iter().enumerate() {
            if let Some((from, port)) = &input.from {
                links.push(((*from, port.clone()), (to, i)));
            }
        }
    }
    let mut leaves: Vec<Option<LeafPlan>> = std::mem::take(&mut plan.leaves);
    let mut groups: Vec<Option<GroupPlan>> = std::mem::take(&mut plan.groups);
    let mut root = assemble(0, &mut groups, &mut leaves);
    root.links = Some(links);
    root.output_leaf = plan.output;
    root.compile = compile.map(|m| CompileBlock { material: m.clone(), outputs: In::default(), result: None });
    let ws = Workstream::build(root).map_err(|err| err.to_string())?;
    Ok((ws, plan.errors))
}

fn assemble(index: usize, groups: &mut [Option<GroupPlan>], leaves: &mut [Option<LeafPlan>]) -> GraphBlock {
    let plan = groups[index].take().expect("each group once");
    let mut leaf_plans = Vec::new();
    let mut inner = Vec::new();
    for member in &plan.members {
        match member {
            Member::Leaf(i) => leaf_plans.push((*i, leaves[*i].take().expect("each leaf once"))),
            Member::Group(g) => inner.push(assemble(*g, groups, leaves)),
        }
    }
    GraphBlock {
        doc: plan.doc,
        plan: Some(plan),
        leaf_plans,
        groups_in: inner,
        leaves: Vec::new(),
        groups: Vec::new(),
        compile: None,
        compile_child: None,
        links: None,
        output_leaf: None,
    }
}

/// What stepping a graph's blocks found.
pub(crate) struct Ran {
    pub typed: Typed,
    pub errors: Vec<GraphError>,
    pub compiled: Option<Result<super::CompiledMaterial, Vec<GraphError>>>,
    /// Every block's key path, as built (tests).
    #[allow(dead_code)]
    pub keys: Vec<String>,
}

/// Build `plan`'s blocks, step them once, and read what they found.
pub(crate) fn run(plan: Plan, compile: Option<&MaterialGraph>) -> Ran {
    let (mut ws, mut errors) = match build(plan, compile) {
        Ok(built) => built,
        Err(message) => {
            return Ran {
                typed: Typed::default(),
                errors: vec![GraphError::file(format!("couldn't build the graph's blocks: {message}"))],
                compiled: None,
                keys: Vec::new(),
            };
        }
    };
    ws.step();
    let mut typed = Typed::default();
    let mut keys = Vec::new();
    let root = ws.root::<GraphBlock>().expect("the root");
    let mut compiled = None;
    if let Some(child) = root.compile_child {
        compiled = ws.get(child).and_then(|c| c.result.clone());
    }
    collect(&ws, &root.leaves, &root.groups, &mut typed, &mut errors, &mut keys);
    errors.sort_by_key(|(sort, _)| *sort);
    Ran { typed, errors: errors.into_iter().map(|(_, e)| e).collect(), compiled, keys }
}

fn collect(
    ws: &Workstream,
    leaves: &[(usize, Child<NodeBlock>)],
    groups: &[Child<GraphBlock>],
    typed: &mut Typed,
    errors: &mut Vec<(Sort, GraphError)>,
    keys: &mut Vec<String>,
) {
    for (_, child) in leaves {
        let Some(block) = ws.get(*child) else { continue };
        keys.push(block.leaf.key.clone());
        errors.extend(block.report.errors.iter().cloned());
        if let Some(outputs) = &block.report.outputs {
            typed.nodes.insert(block.leaf.key.clone(), outputs.clone());
        }
        for (at, ty) in &block.report.inputs {
            typed.inputs.insert(at.clone(), *ty);
        }
    }
    for group in groups {
        let Some(block) = ws.get(*group) else { continue };
        collect(ws, &block.leaves, &block.groups, typed, errors, keys);
    }
}

/// `material`'s graph as the blocks compiling it builds, built and stepped
/// once, so each block holds what it found: for the inspector, which shows
/// these blocks (docs/design/material-blocks.md §3). A call is a composite
/// of its function's blocks and the compile block comes last, as when
/// compiling; when the graph doesn't check, each call is one block typed
/// by its function's signature and there's no compile block, as when
/// checking, so a broken graph still has its blocks.
pub fn material_blocks(material: &MaterialGraph, functions: &dyn FunctionGraphs) -> Result<Workstream, String> {
    let checks = super::check_material(material, functions).is_ok();
    let calls = if checks { Calls::Graphs(functions) } else { Calls::Signatures(functions) };
    let (mut ws, _) = build(plan(&Subject::Material(material), &calls), checks.then_some(material))?;
    ws.step();
    Ok(ws)
}

/// As [`material_blocks`], for a function on its own: its inputs are
/// sources, its outputs the last block.
pub fn function_blocks(function: &FunctionGraph, functions: &dyn FunctionGraphs) -> Result<Workstream, String> {
    let checks = super::check_function(function, functions).is_ok();
    let calls = if checks { Calls::Graphs(functions) } else { Calls::Signatures(functions) };
    let (mut ws, _) = build(plan(&Subject::Function(function), &calls), None)?;
    ws.step();
    Ok(ws)
}

/// The scoped keys of the blocks compiling `material` would build, in
/// order (for tests: a call's composite keys its nodes as the expansion
/// did).
pub fn compile_keys(material: &MaterialGraph, functions: &dyn FunctionGraphs) -> Vec<String> {
    let plan = plan(&Subject::Material(material), &Calls::Graphs(functions));
    run(plan, None).keys
}
