//! [`MaterialGraphView`]: a material's (or a material function's) graph,
//! from an [`InspectedGraph`] (`okami_protocol::material`), drawn on okami's
//! graph canvas ([`crate::canvas`]) in its material configuration (its
//! [`CanvasViewer`]). Nodes can be moved (their places are saved to the
//! file), selected (click; shift-click adds) and commented; wiring is later
//! work.
//!
//! Its nodes are the workstream viewer's ([`GraphView`](crate::GraphView)):
//! the same canvas, box, header and pin labels. On top, the
//! node's icon and op (`mul`, `glow`); under it, its name and the stage it
//! runs in (`base · per pixel`). What it adds is about values:
//!
//! - **Every pin shows its type**: an icon (dots for `f32`..`vec4`, a
//!   toggle for `bool`, a picture for `texture`, a struct for a light, a
//!   list for `lights`), and the pin and its wires in the type's colour.
//! - **Everything a value comes from is a node**, so every input is a wire:
//!   a constant gets a **constant node** of its own (a colour swatch for a
//!   `vec3`/`vec4`), a parameter one node however many inputs read it (its
//!   default shown: a swatch, or **the texture itself**), and a stage input
//!   (`uv`, `time`) one node too. A swizzle (`.rgb`) is written on the
//!   input it feeds.
//! - **A node has as many outputs as it has** (a function's each).
//! - **A function's node expands in place** (its **›**): its graph's nodes
//!   take its place in a frame titled with it, wired straight through (what
//!   fed the call's inputs feeds the nodes reading them; the nodes making
//!   its outputs feed what read the call's). Functions inside expand too.
//!   The frame's title collapses it again, or opens the function's graph
//!   on its own ([`GraphEvent::Open`], as a `for_each`'s body opens).
//! - An input left to a function's default has no wire; its default is
//!   written beside it (expanded: a `default` node).
//! - A node with an error is outlined in red, and so is the input the
//!   error names.

use std::collections::{HashMap, HashSet};

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use okami_protocol::material::{
    InspectedComment, InspectedFunction, InspectedGraph, InspectedNode, InspectedPort, InspectedValue, InspectionError,
    PortSource,
};

use crate::{
    canvas::{
        CanvasNode, CanvasText, CanvasViewer, CanvasWire, GraphCanvas, HEADER_HEIGHT, NODE_INSET, NodeFrame, NodeHeader,
        NodeState, PIN_LABEL_SIZE, PinLook, PinShape, SelectMode, ROW_HEIGHT, SUBTITLE_SIZE, TITLE_SIZE,
        node_stroke, square,
    },
    icons,
};

/// What a parameter node shows: a material's parameter, a function's
/// input, or in a compiled stage a slot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParamInfo {
    /// What sources name it (`tint`, `s0`, `texture0`).
    pub name: String,
    pub ty: String,
    /// The node's title: `parameter` (when empty), `instance parameter`,
    /// `input`, `slot`.
    pub kind: String,
    /// After the name, under the title (`← tint`).
    pub note: String,
    /// The name shown over its node, when not `name`: a slot's parameter
    /// (`tint` for `s0`, which the tooltip still says).
    pub label: String,
    /// Its default (or this material's value), when it's a value.
    pub value: Option<InspectedValue>,
    /// Its texture, a path in the content folder, when it's a texture.
    pub texture: Option<String>,
}

/// What the view needs besides the graph.
#[derive(Default)]
pub struct GraphContext<'a> {
    /// The parameters (or inputs, or slots) the graph's sources name.
    pub parameters: &'a [ParamInfo],
    /// Problems naming this graph's nodes (`output` for its outputs).
    pub errors: &'a [InspectionError],
    /// A node to outline (an error's, clicked in a list).
    pub marked: Option<&'a str>,
    /// The functions the graph calls, with their graphs: a call to one
    /// can be expanded.
    pub functions: &'a [InspectedFunction],
    /// The nodes' ids are the compiler's numbers (`v3`, a compiled stage's),
    /// not names: shown only in tooltips.
    pub numbered: bool,
    /// The graph is saved somewhere (the file's own, a body's, a
    /// function's): comments can be added, edited and removed (right-click),
    /// as [`GraphEvent::SetComment`] / [`GraphEvent::RemoveComment`].
    pub editable: bool,
    /// Where this graph's blocks are among the compile workstream's
    /// (docs/design/material-blocks.md §3): `Some("")` for the file's own
    /// graph, `Some("light/")` for node `light`'s body; `None` when it has
    /// none (a compiled stage, a function opened from a material). A
    /// selected node's block is then [`MaterialGraphView::selected_block`].
    pub blocks: Option<&'a str>,
    /// Each of the graph's outputs is a node of its own (a texture graph's:
    /// each output a texture, whatever its name), not one `output` node
    /// with a pin per output (a material's fixed set). Its block is the
    /// bake's `output <name>`.
    pub split_outputs: bool,
    /// Its nodes can be previewed: the one selected is
    /// [`MaterialGraphView::selected_preview`] (inside an expanded
    /// function too).
    pub previews: bool,
}

/// The label okami-asset gives a `for_each`'s tail block, where a body's
/// `acc` goes (its outputs node's block).
const FOR_EACH_TAIL: &str = "next run";
/// The label of a `for_each`'s head block, where a body's `item` and `acc`
/// come from.
const FOR_EACH_HEAD: &str = "for each";

/// Where textures come from: the app reads them (a webview through its
/// extension) and decodes them.
pub trait Textures {
    /// `path`'s texture and its size in pixels, once there; asking starts
    /// the reading.
    fn texture(&mut self, path: &str) -> Option<(egui::TextureId, Vec2)>;
}

/// No textures (tests, or before any are read).
pub struct NoTextures;

impl Textures for NoTextures {
    fn texture(&mut self, _path: &str) -> Option<(egui::TextureId, Vec2)> {
        None
    }
}

/// What the user asked for in the last [`MaterialGraphView::show`].
#[derive(Debug, Clone, PartialEq)]
pub enum GraphEvent {
    /// Open node `node` (of the graph given) on its own: its function's
    /// graph, or its body.
    Open { node: String },
    /// The user moved nodes (and let go): where every node shown that
    /// the file's `[layout]` can name is now, by that name (see
    /// [`InspectedGraph::layout`]), rounded to whole units. Only for the
    /// graph given (not inside an expanded function).
    Moved { layout: Vec<(String, [f32; 2])> },
    /// Add or change comment `id`: on the box the layout names `node`
    /// (`base`, `tint`), or free at `at` (where it was put).
    SetComment { id: String, text: String, node: Option<String>, at: Option<[f32; 2]> },
    /// Remove comment `id`.
    RemoveComment { id: String },
}

/// What the preview shows of a node selected
/// ([`MaterialGraphView::selected_preview`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Previewed {
    /// A node: its value, computed then. Inside an expanded function, its
    /// path through the calls (`lit/scaled`: node `scaled` of the function
    /// node `lit` calls).
    Node(String),
    /// A texture graph's output alone (its node of its own).
    Output(String),
}

// ---- the nodes the view draws (pure: built and laid out without egui) -------------

/// One pin.
#[derive(Debug, Clone, Default, PartialEq)]
struct PinView {
    /// Empty for a source's one output (its type is written instead).
    name: String,
    /// `"vec3"`; empty when unknown.
    ty: String,
    /// Written after the name, dimmed: a swizzle (`.rgb`), or the default
    /// of an input left out.
    note: String,
    /// The hover text.
    tip: String,
    /// An error about this input.
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    /// An op or a function call.
    Op {
        /// Its id in its graph.
        id: String,
        /// A function call whose graph is known: it can expand.
        expandable: bool,
        /// A node of the graph given (not inside an expanded function) that
        /// has a graph of its own (a function's, a body): it can open.
        openable: bool,
        /// What opens is code, not a graph.
        code: bool,
    },
    Constant {
        value: InspectedValue,
    },
    Parameter(ParamInfo),
    /// A stage input, a body's `item`/`acc`, a node around a body.
    Input,
    /// An expanded function's input left to its default.
    Default,
    /// Part of a value: a swizzle (`rgb`) or a light's field (`intensity`).
    Swizzle,
    /// The graph's outputs.
    Outputs,
    /// A note (`[comments]`): on the box the file names `on` (drawn above
    /// it, moving with it), or free.
    Comment {
        id: String,
        on: Option<String>,
    },
}

/// A node of the view.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewNode {
    /// Stable across updates of the same graph: positions are kept by it.
    key: String,
    icon: char,
    /// What it is (`mul`, `glow`, `constant`, `parameter`).
    title: String,
    /// Under the title, inside the box: where it runs (`per pixel`), a
    /// parameter's note, a default's value.
    subtitle: String,
    /// Its name in the file (`base`, `tint`), drawn above the box, big;
    /// empty for what has none (inline nodes, constants, swizzles) and
    /// for stage inputs and the outputs, whose title says it.
    name: String,
    /// The title's hover text.
    tip: String,
    kind: Kind,
    inputs: Vec<PinView>,
    outputs: Vec<PinView>,
    errors: Vec<String>,
    marked: bool,
    /// From the file's `[layout]`.
    position: Option<Pos2>,
    /// The graph it's in: 0 the one given, others expanded functions'.
    scope: usize,
    /// Drawn small: no icon, no pin labels or type icons (a primitive op,
    /// a constant, a swizzle).
    compact: bool,
    /// The name its place is saved under in the file's `[layout]`; `None`
    /// for what the file can't name (inside an expanded function, a
    /// default).
    save: Option<String>,
    /// The path of the block compiling it, in the inspection's blocks
    /// ([`GraphContext::blocks`]); `None` for what has no block of its own
    /// (a constant, a swizzle, a comment) or when the graph has no blocks.
    block: Option<String>,
}

/// A wire: (node, output) → (node, input), by index.
type Wire = ((usize, usize), (usize, usize));

/// An expanded function: the frame around its nodes.
#[derive(Debug, Clone, PartialEq)]
struct Group {
    /// The call's node key (what's expanded).
    key: String,
    /// `glow`.
    title: String,
    /// The call's id (`lit`).
    subtitle: String,
    /// The function's graph's scope.
    scope: usize,
    /// The scope the call is in.
    parent: usize,
    /// The call's id when it's in the graph given (it can open there).
    open: Option<String>,
}

/// What [`build`] makes.
#[derive(Debug, Default)]
struct Built {
    nodes: Vec<ViewNode>,
    wires: Vec<Wire>,
    groups: Vec<Group>,
    /// Per scope: the group it's the inside of (`None` for scope 0).
    scope_group: Vec<Option<usize>>,
}

impl Built {
    /// What stands for node `node` among scope `s`'s members: itself, or
    /// the expanded function (a member of `s`) it's inside of.
    fn member_in(&self, s: usize, node: usize) -> Option<Member> {
        let mut scope = self.nodes[node].scope;
        if scope == s {
            return Some(Member::Node(node));
        }
        loop {
            let g = self.scope_group[scope]?;
            if self.groups[g].parent == s {
                return Some(Member::Group(g));
            }
            scope = self.groups[g].parent;
        }
    }
}

/// Whether `name` (a comment's `node`) names this box: its saved name, or,
/// for a parameter or input (drawn once per reader, saved as
/// `tint@base.a`), the name it copies: the first copy then has it.
fn names(node: &ViewNode, name: &str) -> bool {
    node.save.as_deref().is_some_and(|save| save == name || save.strip_prefix(name).is_some_and(|r| r.starts_with('@')))
}

/// The reader's input in layout names: `base.b`, `output.color`.
fn reader_name(consumer: &str, port: &InspectedPort) -> String {
    format!("{}.{}", consumer.strip_prefix("node:").unwrap_or("output"), port.name)
}

/// The swizzle or field path after a source, as written (`.rgb`).
fn path_note(path: &[String]) -> String {
    path.iter().map(|p| format!(".{p}")).collect()
}

/// A value as written: `0.5`, `[1.0, 0.5, 0.0]`, `true`.
fn value_text(value: &InspectedValue) -> String {
    let number = |v: f32| {
        let text = format!("{v:.3}");
        let text = text.trim_end_matches('0');
        if text.ends_with('.') { format!("{text}0") } else { text.to_owned() }
    };
    match (value.ty.as_str(), value.values.as_slice()) {
        ("bool", [v]) => (if *v != 0.0 { "true" } else { "false" }).to_owned(),
        (_, [v]) => number(*v),
        (_, values) => format!("[{}]", values.iter().map(|v| number(*v)).collect::<Vec<_>>().join(", ")),
    }
}

/// A value shown as a colour: a `vec3`/`vec4` (its numbers linear,
/// clamped), or an `f32` from 0 to 1 (that grey).
fn swatch(value: &InspectedValue) -> Option<Color32> {
    match value.values.as_slice() {
        [v] if value.ty == "f32" && (0.0..=1.0).contains(v) => Some(egui::Rgba::from_gray(*v).into()),
        [r, g, b] | [r, g, b, _] if value.ty == "vec3" || value.ty == "vec4" => {
            let c = |v: f32| v.clamp(0.0, 1.0);
            Some(egui::Rgba::from_rgb(c(*r), c(*g), c(*b)).into())
        }
        _ => None,
    }
}

/// A swizzle as titled: by colour channel (`rgb`, `r`), so that `x` isn't
/// read as a multiplication; a field (`intensity`) as written.
fn swizzle_title(part: &str) -> String {
    let channels = !part.is_empty() && part.len() <= 4 && part.chars().all(|c| "xyzw".contains(c));
    if !channels {
        return part.to_owned();
    }
    part.chars()
        .map(|c| match c {
            'x' => 'r',
            'y' => 'g',
            'z' => 'b',
            _ => 'a',
        })
        .collect()
}

/// Whether a compact op's title is a symbol (`×`, `≤`: drawn big, in a
/// circle) rather than a name (`cos`: drawn with the op icon).
fn is_symbol(title: &str) -> bool {
    !title.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Whether an op names a function (a path) rather than a built-in op.
fn is_function(op: &str) -> bool {
    op.contains('/') || op.contains(':')
}

/// An op as titled: a function by its name (`engine:functions/lambert` →
/// `lambert`).
fn short_op(op: &str) -> String {
    op.rsplit(['/', ':']).next().unwrap_or(op).to_owned()
}

/// A built-in op drawn small, by its symbol or name with no labels:
/// arithmetic, comparisons, and math of one or two inputs that reads
/// plainly without them. The rest (`clamp`, `mix`, `sample`, `vec3`, ...)
/// keep their input names.
fn compact_title(op: &str) -> Option<String> {
    let symbol = match op {
        "add" => "+",
        "sub" => "−",
        "mul" => "×",
        "div" => "÷",
        "lt" => "<",
        "le" => "≤",
        "gt" => ">",
        "ge" => "≥",
        "eq" => "=",
        "ne" => "≠",
        "neg" | "and" | "or" | "not" | "min" | "max" | "pow" | "abs" | "sign" | "floor" | "ceil" | "round"
        | "fract" | "sqrt" | "exp" | "exp2" | "log" | "log2" | "sin" | "cos" | "tan" | "saturate" | "normalize"
        | "dot" | "distance" | "length" | "cross" => op,
        _ => return None,
    };
    Some(symbol.to_owned())
}

/// The Codicon of a stage input, by what it is (`watch` for `time`,
/// `device-camera` for `camera_position`), by name in the font's table.
fn stage_icon_name(name: &str) -> &'static str {
    match name {
        "uv" => "symbol-ruler",
        "screen_uv" => "screen-full",
        "position" | "world_position" => "location",
        "normal" | "world_normal" => "arrow-up",
        "world_tangent" => "arrow-right",
        "world_bitangent" => "move",
        "view_dir" => "eye",
        "camera_position" => "device-camera",
        "vertex_color" => "symbol-color",
        "time" => "watch",
        "delta_time" => "history",
        "lights" => "lightbulb",
        "sky_dir" => "telescope",
        "front_facing" => "mirror",
        n if n.starts_with("text_") || n.starts_with("glyph_") => "text-size",
        "item" | "acc" => "symbol-variable",
        // A varying, or what else a stage gives.
        _ => "symbol-field",
    }
}

/// A stage input's icon ([`stage_icon_name`]; `sign-in` if the font
/// lacks it).
fn stage_icon(name: &str) -> char {
    icons::by_name(stage_icon_name(name)).unwrap_or(icons::SIGN_IN)
}

/// Where a node runs, as its subtitle says it.
fn stage_name(stages: &[String]) -> Option<&'static str> {
    let vertex = stages.iter().any(|s| s == "vertex");
    let fragment = stages.iter().any(|s| s == "fragment");
    match (vertex, fragment) {
        (true, true) => Some("per vertex and pixel"),
        (true, false) => Some("per vertex"),
        (false, true) => Some("per pixel"),
        (false, false) => None,
    }
}

/// A source's one output: no name (its type is written instead).
fn source_pin(ty: &str, tip: String) -> Vec<PinView> {
    vec![PinView { ty: ty.to_owned(), tip, ..PinView::default() }]
}

/// A node's inputs as the view shows them: its own, and for a node with a
/// body (a `for_each`) one more per node around it that the body reads
/// (`normal`, read by the lights' `diffuse`), wired from it, so a node
/// only a body reads doesn't look unused.
fn ports_of(graph: &InspectedGraph, node: &InspectedNode) -> Vec<InspectedPort> {
    let mut ports = node.inputs.clone();
    let Some(body) = &node.body else { return ports };
    let mut read: Vec<(String, Vec<String>, String)> = Vec::new();
    outer_reads(body, &mut read);
    for (id, path, ty) in read {
        let Some(around) = graph.node(&id) else { continue };
        if ports.iter().any(|p| p.name == id) {
            continue;
        }
        // `lit.y.rgb`: output `y`, then `.rgb`; `normal`: its first output.
        let (output, path) = match path.split_first() {
            Some((first, rest)) if around.outputs.iter().any(|o| o.name == *first) => (first.clone(), rest.to_vec()),
            _ => (around.outputs.first().map_or_else(|| "out".to_owned(), |o| o.name.clone()), path),
        };
        let ty = if path.is_empty() {
            around.outputs.iter().find(|o| o.name == output).map_or(ty, |o| o.ty.clone())
        } else {
            ty
        };
        ports.push(InspectedPort {
            name: id.clone(),
            ty,
            source: format!("{id}, read by the body"),
            from: Some(PortSource::Node { node: id, output, path: Vec::new() }),
        });
    }
    ports
}

/// The nodes around `body` that it reads (`Outer` sources; a nested
/// body's too, unless it's a node of `body`): id, path, type; each once.
fn outer_reads(body: &InspectedGraph, out: &mut Vec<(String, Vec<String>, String)>) {
    let ports = body.nodes.iter().flat_map(|n| &n.inputs).chain(&body.outputs);
    for port in ports {
        if let Some(PortSource::Outer { node, path }) = &port.from
            && !out.iter().any(|(id, _, _)| id == node)
        {
            out.push((node.clone(), path.clone(), port.ty.clone()));
        }
    }
    for nested in body.nodes.iter().filter_map(|n| n.body.as_deref()) {
        let mut inner = Vec::new();
        outer_reads(nested, &mut inner);
        for read in inner {
            if body.node(&read.0).is_none() && !out.iter().any(|(id, _, _)| *id == read.0) {
                out.push(read);
            }
        }
    }
}

/// One graph being built: the given one, or an expanded function's.
struct Scope<'a> {
    /// Before its nodes' ids in their keys (`lit/` inside call `lit`).
    prefix: String,
    graph: &'a InspectedGraph,
    /// The call it's the inside of, and the scope that call is in.
    call: Option<(usize, &'a InspectedNode)>,
}

struct Builder<'a, 'c> {
    cx: &'c GraphContext<'a>,
    expanded: &'c HashSet<String>,
    scopes: Vec<Scope<'a>>,
    out: Built,
    by_key: HashMap<String, usize>,
}

/// The view's nodes, wires and frames for `graph`, with the function
/// calls (node keys) in `expanded` expanded.
fn build<'a>(graph: &'a InspectedGraph, cx: &GraphContext<'a>, expanded: &HashSet<String>) -> Built {
    let mut b = Builder { cx, expanded, scopes: Vec::new(), out: Built::default(), by_key: HashMap::new() };
    b.scopes.push(Scope { prefix: String::new(), graph, call: None });
    b.out.scope_group.push(None);
    b.add_nodes(0);
    for s in 0..b.scopes.len() {
        b.add_wires(s);
    }
    b.add_comments();
    b.out
}

impl<'a> Builder<'a, '_> {
    fn function_graph(&self, path: &str) -> Option<&'a InspectedGraph> {
        // One written in code has no nodes to show in its place.
        self.cx.functions.iter().find(|f| f.path == path && f.code.is_none())?.graph.as_ref()
    }

    fn errors_of(&self, id: &str) -> Vec<&'a InspectionError> {
        self.cx.errors.iter().filter(|e| e.node.as_deref() == Some(id)).collect()
    }

    /// Pins for `ports`, of node `id` (errors only name the given graph's).
    fn pins(&self, id: &str, ports: &[InspectedPort], root: bool) -> Vec<PinView> {
        let errors = if root { self.errors_of(id) } else { Vec::new() };
        ports
            .iter()
            .map(|p| {
                // A default, for an input left out (a swizzle is a node).
                let note = if p.from.is_none() { p.source.clone() } else { String::new() };
                let ty = if p.ty.is_empty() { "?" } else { &p.ty };
                PinView {
                    name: p.name.clone(),
                    ty: p.ty.clone(),
                    note,
                    tip: format!("{}: {ty}\n← {}", p.name, p.source),
                    error: errors.iter().find(|e| e.input.as_deref() == Some(&p.name)).map(|e| e.message.clone()),
                }
            })
            .collect()
    }

    fn push(&mut self, mut node: ViewNode) -> usize {
        if node.position.is_none()
            && let Some(name) = &node.save
        {
            let layout = &self.scopes[0].graph.layout;
            let place = |name: &str| layout.iter().find(|(id, _)| id == name).map(|(_, [x, y])| pos2(*x, *y));
            node.position = place(name).or_else(|| {
                // Saved before parameters were drawn once per reader
                // (`tint`, not `tint@base.a`): the first copy's place.
                let (copied, _) = name.split_once('@')?;
                let first = !self.out.nodes.iter().any(|n| names(n, copied));
                first.then(|| place(copied)).flatten()
            });
        }
        self.by_key.insert(node.key.clone(), self.out.nodes.len());
        self.out.nodes.push(node);
        self.out.nodes.len() - 1
    }

    /// A source node, made once per key.
    /// The block at `path` under the graph's ([`GraphContext::blocks`]).
    fn block_at(&self, path: &str) -> Option<String> {
        self.cx.blocks.map(|p| format!("{p}{path}"))
    }

    fn source(&mut self, key: String, make: impl FnOnce(String) -> ViewNode) -> usize {
        match self.by_key.get(&key) {
            Some(&at) => at,
            None => self.push(make(key)),
        }
    }

    /// Scope `s`'s nodes (expanding what's expanded), and in scope 0 the
    /// outputs.
    fn add_nodes(&mut self, s: usize) {
        let graph = self.scopes[s].graph;
        let prefix = self.scopes[s].prefix.clone();
        let root = s == 0;
        for node in &graph.nodes {
            let key = format!("node:{prefix}{}", node.id);
            let function = is_function(&node.op);
            // An op of the engine's that's a Rust function: its code opens.
            let coded = !function && self.cx.functions.iter().any(|f| f.path == node.op && f.code.is_some());
            let inner = if function { self.function_graph(&node.op) } else { None };
            if let Some(inner) = inner
                && self.expanded.contains(&key)
            {
                let scope = self.scopes.len();
                let group = self.out.groups.len();
                self.out.groups.push(Group {
                    key,
                    title: short_op(&node.op),
                    subtitle: node.id.clone(),
                    scope,
                    parent: s,
                    open: root.then(|| node.id.clone()),
                });
                self.scopes.push(Scope {
                    prefix: format!("{prefix}{}/", node.id),
                    graph: inner,
                    call: Some((s, node)),
                });
                self.out.scope_group.push(Some(group));
                self.add_nodes(scope);
                continue;
            }
            let errors = if root { self.errors_of(&node.id) } else { Vec::new() };
            // Written inline (`slope.a.x`): no name of its own, so none is
            // shown (the tooltip says where it is, for errors naming it).
            let inline = node.id.contains('.');
            let compact = if function || node.body.is_some() { None } else { compact_title(&node.op) };
            let name = (!inline && !self.cx.numbered).then_some(node.id.as_str());
            let stage = stage_name(&node.stages);
            // The name goes above the box; inside, under the op, only the
            // stage (a small op shows neither: its tooltip says the stage).
            let subtitle = match (compact.is_some(), stage) {
                (false, Some(stage)) => stage.to_owned(),
                _ => String::new(),
            };
            let mut tip = match (function, node.doc.is_empty()) {
                (true, _) => format!("function {}", node.op),
                (false, false) => format!("{}: {}", node.op, node.doc),
                (false, true) => node.op.clone(),
            };
            if compact.is_some() {
                for input in &node.inputs {
                    tip.push_str(&format!("\n{} ← {}", input.name, input.source));
                }
            }
            if let Some(stage) = stage
                && compact.is_some()
            {
                tip.push_str(&format!("\nruns {stage}"));
            }
            if inline {
                tip.push_str(&format!("\n(written inline: {})", node.id));
            } else if self.cx.numbered {
                tip.push_str(&format!("\n(value {})", node.id));
            }
            let node = ViewNode {
                key,
                icon: if function || node.body.is_some() { icons::SYMBOL_NAMESPACE } else { icons::SYMBOL_METHOD },
                name: name.unwrap_or_default().to_owned(),
                title: compact.clone().unwrap_or_else(|| short_op(&node.op)),
                subtitle,
                tip,
                compact: compact.is_some(),
                kind: Kind::Op {
                    id: node.id.clone(),
                    expandable: inner.is_some(),
                    openable: root && (function || coded || node.body.is_some()),
                    code: coded || self.cx.functions.iter().any(|f| f.path == node.op && f.code.is_some()),
                },
                inputs: self.pins(&node.id, &ports_of(graph, node), root),
                outputs: node
                    .outputs
                    .iter()
                    .map(|o| PinView {
                        name: o.name.clone(),
                        ty: o.ty.clone(),
                        tip: format!("{}: {}", o.name, if o.ty.is_empty() { "?" } else { &o.ty }),
                        ..PinView::default()
                    })
                    .collect(),
                errors: errors.iter().filter(|e| e.input.is_none()).map(|e| e.message.clone()).collect(),
                marked: root && self.cx.marked == Some(node.id.as_str()),
                position: if root { node.position.map(|[x, y]| pos2(x, y)) } else { None },
                scope: s,
                save: root.then(|| node.id.clone()),
                block: self.block_at(&format!("{prefix}{}", node.id)),
            };
            self.push(node);
        }
        if root && self.cx.split_outputs {
            let errors = self.errors_of("output");
            for port in &graph.outputs {
                let name = &port.name;
                let node = ViewNode {
                    key: format!("outputs:{name}"),
                    icon: icons::SIGN_OUT,
                    name: name.clone(),
                    title: "output".to_owned(),
                    subtitle: String::new(),
                    tip: format!("Output `{name}`: a texture the graph makes"),
                    kind: Kind::Outputs,
                    inputs: self.pins("output", std::slice::from_ref(port), true),
                    outputs: Vec::new(),
                    errors: errors.iter().filter(|e| e.input.is_none()).map(|e| e.message.clone()).collect(),
                    marked: self.cx.marked == Some("output"),
                    position: None,
                    scope: 0,
                    compact: false,
                    save: Some(format!("output:{name}")),
                    block: self.block_at(&format!("output {name}")),
                };
                self.push(node);
            }
        } else if root {
            let errors = self.errors_of("output");
            let node = ViewNode {
                key: "outputs".to_owned(),
                icon: icons::SIGN_OUT,
                name: String::new(),
                title: "output".to_owned(),
                subtitle: String::new(),
                tip: "What the graph makes".to_owned(),
                kind: Kind::Outputs,
                inputs: self.pins("output", &graph.outputs, true),
                outputs: Vec::new(),
                errors: errors.iter().filter(|e| e.input.is_none()).map(|e| e.message.clone()).collect(),
                marked: self.cx.marked == Some("output"),
                position: None,
                scope: 0,
                compact: false,
                save: Some("output".to_owned()),
                block: self.cx.blocks.map(|p| if p.is_empty() { "output".to_owned() } else { format!("{p}{FOR_EACH_TAIL}") }),
            };
            self.push(node);
        }
    }

    /// The graph's comments: on a box the file names (when shown; else
    /// free), or free.
    fn add_comments(&mut self) {
        for comment in &self.scopes[0].graph.comments {
            let on = comment.node.clone().filter(|name| self.out.nodes.iter().any(|n| names(n, name)));
            let tip = match &on {
                Some(name) => format!("A comment on {name}. Right-click to edit, detach or delete."),
                None => "A comment. Right-click to edit or delete; drag to move.".to_owned(),
            };
            let node = ViewNode {
                key: format!("comment:{}", comment.id),
                icon: icons::COMMENT,
                name: String::new(),
                title: comment.text.clone(),
                subtitle: String::new(),
                tip,
                save: on.is_none().then(|| format!("#{}", comment.id)),
                block: None,
                kind: Kind::Comment { id: comment.id.clone(), on },
                inputs: Vec::new(),
                outputs: Vec::new(),
                errors: Vec::new(),
                marked: false,
                position: None,
                scope: 0,
                compact: false,
            };
            self.push(node);
        }
    }

    /// The wires into scope `s`'s nodes (and, in scope 0, the outputs).
    fn add_wires(&mut self, s: usize) {
        let graph = self.scopes[s].graph;
        let prefix = self.scopes[s].prefix.clone();
        let consumers = graph
            .nodes
            .iter()
            .map(|n| (format!("node:{prefix}{}", n.id), ports_of(graph, n)))
            .chain((s == 0 && !self.cx.split_outputs).then(|| ("outputs".to_owned(), graph.outputs.clone())))
            .chain(
                (s == 0 && self.cx.split_outputs)
                    .then(|| graph.outputs.iter().map(|p| (format!("outputs:{}", p.name), vec![p.clone()])))
                    .into_iter()
                    .flatten(),
            );
        for (key, ports) in consumers {
            // An expanded call has no node: its inside reads its inputs.
            let Some(&to) = self.by_key.get(&key) else { continue };
            for (input, port) in ports.iter().enumerate() {
                let Some(from) = &port.from else { continue };
                if let Some(source) = self.resolve(s, from, port, &key) {
                    self.out.wires.push((source, (to, input)));
                }
            }
        }
    }

    /// The node and output that `from` (read by input `port` of node
    /// `consumer`, in scope `s`) is wired from, made if it's a source; a
    /// path after it (`.rgb`, `.intensity`) is a swizzle node in between,
    /// one per source and path.
    fn resolve(&mut self, s: usize, from: &PortSource, port: &InspectedPort, consumer: &str) -> Option<(usize, usize)> {
        let base = self.resolve_base(s, from, port, consumer)?;
        let path = match from {
            PortSource::Node { path, .. }
            | PortSource::Parameter { path, .. }
            | PortSource::Stage { path, .. }
            | PortSource::Outer { path, .. } => path,
            PortSource::Constant { .. } => return Some(base),
        };
        if path.is_empty() {
            return Some(base);
        }
        let (source, output) = (&self.out.nodes[base.0], base.1);
        let part = path.join(".");
        let key = format!("swizzle:{}#{output}.{part}", source.key);
        let (scope, in_ty) = (source.scope, source.outputs[output].ty.clone());
        // `texel.rgb`; of a node with more outputs, `lit.diffuse.rgb`.
        let save = source.save.as_ref().map(|name| match source.outputs.len() {
            1 => format!("{name}.{part}"),
            _ => format!("{name}.{}.{part}", source.outputs[output].name),
        });
        let at = self.source(key, |key| ViewNode {
            key,
            icon: icons::SYMBOL_METHOD,
            name: String::new(),
            title: swizzle_title(&part),
            subtitle: String::new(),
            tip: format!("{}: part of a value ({})", path_note(path), port.source),
            kind: Kind::Swizzle,
            inputs: vec![PinView { ty: in_ty, ..PinView::default() }],
            outputs: source_pin(&port.ty, format!("{part}: {}", port.ty)),
            errors: Vec::new(),
            marked: false,
            position: None,
            scope,
            compact: true,
            save,
            block: None,
        });
        if !self.out.wires.contains(&(base, (at, 0))) {
            self.out.wires.push((base, (at, 0)));
        }
        Some((at, 0))
    }

    fn resolve_base(
        &mut self,
        s: usize,
        from: &PortSource,
        port: &InspectedPort,
        consumer: &str,
    ) -> Option<(usize, usize)> {
        let base_ty = |path: &[String]| if path.is_empty() { port.ty.clone() } else { String::new() };
        match from {
            PortSource::Node { node, output, .. } => {
                let key = format!("node:{}{node}", self.scopes[s].prefix);
                if let Some(&at) = self.by_key.get(&key) {
                    let out = self.out.nodes[at].outputs.iter().position(|o| o.name == *output)?;
                    return Some((at, out));
                }
                // An expanded call: what makes its output inside.
                let g = self.out.groups.iter().position(|g| g.key == key)?;
                let inner = self.out.groups[g].scope;
                let made = self.scopes[inner].graph.outputs.iter().find(|p| p.name == *output)?;
                self.resolve(inner, made.from.as_ref()?, made, &format!("{key}/output"))
            }
            PortSource::Constant { value } => {
                // `base.b`, `output.color`.
                let save = (s == 0).then(|| reader_name(consumer, port));
                let at = self.source(format!("const:{consumer}.{}", port.name), |key| ViewNode {
                    key,
                    icon: icons::SYMBOL_CONSTANT,
                    name: String::new(),
                    title: value_text(value),
                    subtitle: String::new(),
                    tip: format!("constant {}: {}", value_text(value), value.ty),
                    kind: Kind::Constant { value: value.clone() },
                    inputs: Vec::new(),
                    outputs: source_pin(&value.ty, format!("{}: {}", value_text(value), value.ty)),
                    errors: Vec::new(),
                    marked: false,
                    position: None,
                    scope: s,
                    compact: true,
                    save,
                    block: None,
                });
                Some((at, 0))
            }
            PortSource::Parameter { name, path } => {
                if let Some((outer, call)) = self.scopes[s].call {
                    // An expanded function's input: what the call gets.
                    let given = call.inputs.iter().find(|p| p.name == *name)?;
                    let call_key = format!("node:{}{}", self.scopes[outer].prefix, call.id);
                    return match &given.from {
                        Some(from) => self.resolve(outer, from, given, &call_key),
                        None => {
                            let default = given.source.trim_start_matches("default ").to_owned();
                            let at = self.source(format!("default:{call_key}.{name}"), |key| ViewNode {
                                key,
                                icon: icons::SYMBOL_CONSTANT,
                                name: String::new(),
                                title: "default".to_owned(),
                                subtitle: format!("{name} = {default}"),
                                tip: format!("{}'s input {name}, left to its default", call.id),
                                kind: Kind::Default,
                                inputs: Vec::new(),
                                outputs: source_pin(&given.ty, format!("{name}: {}", given.ty)),
                                errors: Vec::new(),
                                marked: false,
                                position: None,
                                scope: outer,
                                compact: false,
                                save: None,
                                block: None,
                            });
                            Some((at, 0))
                        }
                    };
                }
                let info = self.cx.parameters.iter().find(|p| p.name == *name).cloned().unwrap_or_else(|| ParamInfo {
                    name: name.clone(),
                    ty: base_ty(path),
                    ..ParamInfo::default()
                });
                // A function's input (`bumps`) is one line, as a stage
                // input (owner, 2026-12-04): icon, name, type icon; its
                // default in the tooltip. A material's parameter is a box.
                let input = info.kind == "input";
                let shown = if info.label.is_empty() { info.name.clone() } else { info.label.clone() };
                let mut tip = format!("{shown}: {}", info.ty);
                if !info.label.is_empty() {
                    tip.push_str(&format!("\n(the shader's {})", info.name));
                }
                if input {
                    tip = format!("input {tip}");
                    if let Some(value) = &info.value {
                        tip.push_str(&format!("\ndefault {}", value_text(value)));
                    }
                }
                // One per reader (owner, 2026-12-04: "inputs appear multiple
                // times … like trees"), saved as `tint@base.a`.
                let reader = reader_name(consumer, port);
                let at = self.source(format!("param:{name}@{consumer}.{}", port.name), |key| ViewNode {
                    key,
                    icon: if input { icons::SIGN_IN } else { icons::SYMBOL_PARAMETER },
                    name: if input { String::new() } else { shown.clone() },
                    title: match (input, info.kind.is_empty()) {
                        (true, _) => info.name.clone(),
                        (false, true) => "parameter".to_owned(),
                        (false, false) => info.kind.clone(),
                    },
                    subtitle: if input { String::new() } else { info.note.clone() },
                    tip,
                    outputs: source_pin(&info.ty, format!("{shown}: {}", info.ty)),
                    kind: Kind::Parameter(info),
                    inputs: Vec::new(),
                    errors: Vec::new(),
                    marked: false,
                    position: None,
                    scope: 0,
                    compact: input,
                    save: Some(format!("{name}@{reader}")),
                    block: self.cx.blocks.map(|_| name.clone()),
                });
                Some((at, 0))
            }
            PortSource::Stage { name, path, .. } | PortSource::Outer { node: name, path } => {
                let outer = matches!(from, PortSource::Outer { .. });
                let what = match (outer, name.as_str()) {
                    (true, _) => "around the body",
                    (false, "item") => "for_each item",
                    (false, "acc") => "for_each so far",
                    (false, n) if n.starts_with("var") => "varying",
                    _ => "stage input",
                };
                // Its own type: given (a stage input's), or the reader's when
                // it reads the whole (not `uv.x`).
                let ty = match from {
                    PortSource::Stage { ty, .. } if !ty.is_empty() => ty.clone(),
                    _ => base_ty(path),
                };
                let reader = reader_name(consumer, port);
                // A body's item and acc come from its head; a node around
                // it is in the graph it's in; a stage input is the file's.
                let input_block = match (outer, name.as_str()) {
                    _ if s != 0 => None,
                    (true, _) => self.cx.blocks.map(|p| {
                        let around = p.trim_end_matches('/').rsplit_once('/').map_or("", |(a, _)| a);
                        if around.is_empty() { name.clone() } else { format!("{around}/{name}") }
                    }),
                    (false, "item" | "acc") if self.cx.blocks.is_some_and(|p| !p.is_empty()) => self.block_at(FOR_EACH_HEAD),
                    (false, _) => self.cx.blocks.map(|_| name.clone()),
                };
                let at = self.source(format!("input:{name}@{consumer}.{}", port.name), |key| ViewNode {
                    key,
                    // Around a body: an input of it, as a function's.
                    icon: if outer { icons::SIGN_IN } else { stage_icon(name) },
                    name: String::new(),
                    title: name.clone(),
                    subtitle: String::new(),
                    tip: format!("{name}: {what}"),
                    kind: Kind::Input,
                    inputs: Vec::new(),
                    outputs: source_pin(&ty, name.clone()),
                    errors: Vec::new(),
                    marked: false,
                    position: None,
                    scope: 0,
                    compact: true,
                    save: Some(format!("{name}@{reader}")),
                    block: input_block,
                });
                // Learn the type from a reference without a path.
                let pin = &mut self.out.nodes[at].outputs[0];
                if pin.ty.is_empty() && !ty.is_empty() {
                    pin.ty = ty.clone();
                    pin.tip = format!("{name}: {ty}");
                }
                Some((at, 0))
            }
        }
    }
}

// ---- layout -------------------------------------------------------------------------

/// A thing laid out in a scope: a node, or an expanded function (a box).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Member {
    Node(usize),
    Group(usize),
}

const COLUMN_GAP: f32 = 70.0;
/// A compact node's content inset at the sides (no labels by its pins).
const COMPACT_INSET: f32 = 8.0;
const GAP: f32 = 20.0;
/// Inside an expanded function's frame, around its nodes.
const GROUP_PAD: f32 = 14.0;
/// An expanded function's frame's title strip.
const GROUP_HEADER: f32 = 30.0;

/// Rough width of text at a font size (the canvas measures nodes only when it
/// draws them; laying out needs sizes before).
fn text_width(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * size * 0.55
}

/// A node's name's size, over its box (bigger than the subtitle it was).
const NAME_SIZE: f32 = TITLE_SIZE + 2.0;

/// Room a node's name takes over its box, for laying out.
fn name_room(node: &ViewNode) -> f32 {
    if node.name.is_empty() { 0.0 } else { NAME_SIZE + 6.0 }
}

fn is_comment(node: &ViewNode) -> bool {
    matches!(node.kind, Kind::Comment { .. })
}

/// What previewing `node` shows: an op (inside an expanded function, as
/// that call computes it: `lit/scaled`, its key's path), or a split
/// output; `None` for anything else.
fn preview_of(node: &ViewNode) -> Option<Previewed> {
    match &node.kind {
        Kind::Op { .. } => node.key.strip_prefix("node:").map(|path| Previewed::Node(path.to_owned())),
        Kind::Outputs => node.key.strip_prefix("outputs:").map(|output| Previewed::Output(output.to_owned())),
        _ => None,
    }
}

/// How wide a comment's text wraps.
const COMMENT_WIDTH: f32 = 220.0;
/// Between a comment and the box it's on (above its name).
const COMMENT_GAP: f32 = 6.0;

/// Where a comment on box `target` (with a name over it or not) goes: just
/// above, its size `size`; one wider than the box ends where it does (a
/// box sits at the right of its column, which is as wide as its comments).
fn above(target: Rect, size: Vec2, named: bool) -> Pos2 {
    let x = target.min.x.min(target.max.x - size.x);
    pos2(x, target.min.y - size.y - COMMENT_GAP - if named { NAME_SIZE + 6.0 } else { 0.0 })
}

/// Comments, after the rest is laid out: on a box, above it; free, where
/// `[layout]` puts it, else under everything, one after another.
fn place_comments(built: &Built, size_of: &[Vec2], positions: &mut [Pos2]) {
    let bottom = (0..built.nodes.len())
        .filter(|&k| !is_comment(&built.nodes[k]))
        .map(|k| positions[k].y + size_of[k].y)
        .fold(0.0f32, f32::max);
    let mut next = pos2(0.0, bottom + 2.0 * GAP);
    let mut stacked: HashMap<usize, f32> = HashMap::new();
    for (k, node) in built.nodes.iter().enumerate() {
        let Kind::Comment { on, .. } = &node.kind else { continue };
        let size = size_of[k];
        positions[k] = match (on, node.position) {
            (Some(name), _) => match comment_target(built, name) {
                // A box's comments stack up from it, the first lowest
                // (the room `layout` left above it).
                Some(t) => {
                    let under = stacked.entry(t).or_default();
                    let target = &built.nodes[t];
                    let own = size_of[t] - vec2(0.0, name_room(target));
                    let at = above(Rect::from_min_size(positions[t], own), size, !target.name.is_empty())
                        - vec2(0.0, *under);
                    *under += size.y + COMMENT_GAP;
                    at
                }
                None => next,
            },
            (None, Some(at)) => at,
            (None, None) => {
                let at = next;
                next.y += size.y + GAP;
                at
            }
        };
    }
}

/// The box comment `name` (its `node`) is on, if shown.
fn comment_target(built: &Built, name: &str) -> Option<usize> {
    built.nodes.iter().position(|n| !is_comment(n) && names(n, name))
}

/// What a box takes beyond itself, for laying out: above it, its name and
/// the comments on it (stacked); its comments' width.
fn room_above(built: &Built, size_of: &[Vec2]) -> Vec<(f32, f32)> {
    let mut room: Vec<(f32, f32)> = built.nodes.iter().map(|n| (name_room(n), 0.0)).collect();
    for (k, node) in built.nodes.iter().enumerate() {
        if let Kind::Comment { on: Some(name), .. } = &node.kind
            && let Some(t) = comment_target(built, name)
        {
            let size = size_of[k];
            room[t].0 += size.y + COMMENT_GAP;
            room[t].1 = room[t].1.max(size.x);
        }
    }
    room
}

/// Where things in a column go, in order, each `heights[k]` tall (gap
/// included), as near where each wants to be (`wanted[k]`, its top) as
/// they can be without overlapping: the least squared distance from it, by
/// pooling neighbours that push into each other (isotonic regression). A
/// crowd spreads around where it wants to be, rather than everything
/// after the first pushed down.
fn settle(wanted: &[f32], heights: &[f32]) -> Vec<f32> {
    // With `start[k]` the height of everything above k, k's top less it
    // must not go down the column: fit that, pooling blocks out of order.
    let start: Vec<f32> = heights.iter().scan(0.0, |at, h| Some(std::mem::replace(at, *at + h))).collect();
    let mut blocks: Vec<(f32, usize)> = Vec::new(); // (sum, count)
    for (w, s) in wanted.iter().zip(&start) {
        blocks.push((w - s, 1));
        while let [.., (a, n), (b, m)] = blocks[..]
            && a / n as f32 > b / m as f32
        {
            blocks.pop();
            *blocks.last_mut().unwrap() = (a + b, n + m);
        }
    }
    let shift = blocks.iter().flat_map(|&(sum, count)| std::iter::repeat_n(sum / count as f32, count));
    shift.zip(&start).map(|(z, s)| z + s).collect()
}

/// Roughly how far below the top of a node's box its pin `row` (of
/// `count` inputs or outputs) is, the node `size` (its name's room in):
/// a box's rows under its header, a compact node's spread over it.
fn pin_offset(node: &ViewNode, size: Vec2, row: usize, count: usize) -> f32 {
    let height = size.y - name_room(node);
    if node.compact {
        height * (row as f32 + 0.5) / count.max(1) as f32
    } else {
        (HEADER_HEIGHT + (row as f32 + 0.5) * (ROW_HEIGHT + 3.0)).min(height)
    }
}

/// Rough size of a node before the canvas measures it.
fn estimated_size(node: &ViewNode) -> Vec2 {
    if is_comment(node) {
        let width = text_width(&node.title, PIN_LABEL_SIZE).min(COMMENT_WIDTH);
        let lines = (text_width(&node.title, PIN_LABEL_SIZE) / COMMENT_WIDTH).ceil().max(1.0)
            + node.title.matches('\n').count() as f32;
        return vec2(width + ICON + 6.0 + 2.0 * NODE_INSET, lines * (PIN_LABEL_SIZE + 4.0) + 12.0);
    }
    if node.compact {
        let rows = node.inputs.len().max(node.outputs.len()).max(1) as f32;
        let header = match &node.kind {
            Kind::Constant { value } if swatch(value).is_some() => vec2(36.0 + ICON + 4.0, 20.0),
            Kind::Parameter(_) | Kind::Input => vec2(text_width(&node.title, PIN_LABEL_SIZE) + 2.0 * ICON + 17.0, 20.0),
            Kind::Constant { .. } | Kind::Swizzle => vec2(text_width(&node.title, PIN_LABEL_SIZE) + ICON + 12.0, 20.0),
            // A symbol: a circle.
            _ if is_symbol(&node.title) => {
                let d = circle_diameter(node);
                return vec2(d, d + name_room(node));
            }
            // A primitive op: its icon and name in the middle, its own
            // name above.
            _ => vec2(text_width(&node.title, TITLE_SIZE) + ICON + 18.0, name_room(node)),
        };
        return vec2(header.x.max(24.0) + 2.0 * COMPACT_INSET, header.y + rows * (ROW_HEIGHT + 3.0) + 8.0);
    }
    let title = NodeHeader { icon: node.icon, title: &node.title, subtitle: &node.subtitle }.text();
    let header = text_width(&title, TITLE_SIZE) + TITLE_SIZE * 1.5;
    let buttons = if matches!(node.kind, Kind::Op { .. }) { 40.0 } else { 0.0 };
    let rows = node.inputs.len().max(node.outputs.len()).max(1);
    let pin = |p: Option<&PinView>| {
        p.map_or(0.0, |p| {
            let name = if p.name.is_empty() { &p.ty } else { &p.name };
            text_width(&format!("{name} {}", p.note), PIN_LABEL_SIZE) + 20.0
        })
    };
    let row = (0..rows).map(|k| pin(node.inputs.get(k)) + pin(node.outputs.get(k)) + 24.0).fold(0.0, f32::max);
    let (body_w, body_h) = match &node.kind {
        Kind::Parameter(p) if p.texture.is_some() => (80.0, 96.0),
        Kind::Parameter(ParamInfo { value: Some(v), .. }) | Kind::Constant { value: v } => {
            (44.0 + text_width(&value_text(v), SUBTITLE_SIZE), 24.0)
        }
        _ => (0.0, 0.0),
    };
    let w = (header + buttons).max(row).max(body_w).max(text_width(&node.name, NAME_SIZE)) + 2.0 * NODE_INSET;
    vec2(w, HEADER_HEIGHT + rows as f32 * (ROW_HEIGHT + 3.0) + body_h + 8.0 + name_room(node))
}

/// How one scope is laid out: each member's place in it, and its size.
#[derive(Debug, Default, Clone)]
struct Arranged {
    places: Vec<(Member, Vec2)>,
    size: Vec2,
}

/// [`layout_sized`] by estimated sizes (the view uses drawn ones).
#[cfg(test)]
fn layout(built: &Built) -> Vec<Pos2> {
    let sizes: Vec<Vec2> = built.nodes.iter().map(estimated_size).collect();
    layout_sized(built, &sizes)
}

/// Where each node goes. Each graph (the one given, each expanded
/// function's) is laid out backwards from its end: the outputs in the last
/// column, every member one column left of the leftmost member reading it
/// (so as far right as it can go: what's late in the graph sits near the
/// end), and in its column level with the members it feeds. A member
/// nothing reads stays where its depth puts it beside the outputs, or ends
/// a graph without them (an expanded function's inside). An expanded
/// function is one box in its graph, laid out inside the same way.
/// `[layout]` positions win (in the graph given).
///
/// Each node is `size_of` it (its name's room in): estimated, or as drawn
/// once it has been ([`MaterialGraphView::measured`]).
fn layout_sized(built: &Built, size_of: &[Vec2]) -> Vec<Pos2> {
    let scopes = built.scope_group.len();
    let mut arranged = vec![Arranged::default(); scopes];
    let room = room_above(built, size_of);
    // An expanded function's scope comes after the scope it's in.
    for s in (0..scopes).rev() {
        let members: Vec<Member> = (0..built.nodes.len())
            .filter(|&k| built.nodes[k].scope == s && !is_comment(&built.nodes[k]))
            .map(Member::Node)
            .chain((0..built.groups.len()).filter(|&g| built.groups[g].parent == s).map(Member::Group))
            .collect();
        let index: HashMap<Member, usize> = members.iter().enumerate().map(|(k, m)| (*m, k)).collect();
        // A node's band: its name and comments over the box, so nothing
        // laid out lands on them (its estimated size has its name's room).
        let size = |m: Member| match m {
            Member::Node(k) => {
                let (above, wide) = room[k];
                let own = size_of[k];
                vec2(own.x.max(wide), own.y + above - name_room(&built.nodes[k]))
            }
            Member::Group(g) => arranged[built.groups[g].scope].size + vec2(2.0 * GROUP_PAD, GROUP_HEADER + GROUP_PAD),
        };
        let edges: Vec<(usize, usize)> = built
            .wires
            .iter()
            .filter_map(|&((a, _), (b, _))| {
                let (a, b) = (built.member_in(s, a)?, built.member_in(s, b)?);
                (a != b).then(|| (index[&a], index[&b]))
            })
            .collect();
        let n = members.len();
        // Depth: one more than the deepest member it reads (graphs are
        // acyclic; a broken one stops after n rounds).
        let mut depth = vec![0usize; n];
        for _ in 0..n {
            let mut changed = false;
            for &(a, b) in &edges {
                if depth[b] < depth[a] + 1 {
                    depth[b] = depth[a] + 1;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        // The outputs (one node, or a texture graph's one per output) last.
        let is_out = |k: usize| matches!(members[k], Member::Node(i) if built.nodes[i].kind == Kind::Outputs);
        let any_out = (0..n).any(is_out);
        let last = (0..n).filter(|&k| !is_out(k)).map(|k| depth[k] + usize::from(any_out)).max();
        let last = last.unwrap_or(0);
        let readers: Vec<Vec<usize>> =
            (0..n).map(|k| edges.iter().filter(|e| e.0 == k && e.1 != k).map(|e| e.1).collect()).collect();
        // Backwards: deepest first, so a member's readers have their
        // columns before it does.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&k| std::cmp::Reverse(depth[k]));
        let mut column = vec![0usize; n];
        for &k in &order {
            column[k] = if is_out(k) {
                last
            } else if let Some(first) = readers[k].iter().map(|&r| column[r]).min() {
                first.saturating_sub(1)
            } else if any_out {
                depth[k]
            } else {
                last
            };
        }
        let columns = last + 1;
        let sizes: Vec<Vec2> = members.iter().map(|m| size(*m)).collect();
        let mut width = vec![0.0f32; columns];
        for k in 0..n {
            width[column[k]] = width[column[k]].max(sizes[k].x);
        }
        let x: Vec<f32> = width.iter().scan(0.0, |at, w| Some(std::mem::replace(at, *at + w + COLUMN_GAP))).collect();
        // Each wire here, by member, with how far down its band each end's
        // pin is (an expanded function's: its middle).
        let pin = |m: Member, node: usize, row: usize, output: bool| match m {
            Member::Node(i) if i == node => {
                let view = &built.nodes[i];
                let count = if output { view.outputs.len() } else { view.inputs.len() };
                room[i].0 + pin_offset(view, size_of[i], row, count)
            }
            _ => sizes[index[&m]].y / 2.0,
        };
        let links: Vec<(usize, f32, usize, f32)> = built
            .wires
            .iter()
            .filter_map(|&((a, output), (b, input))| {
                let (ma, mb) = (built.member_in(s, a)?, built.member_in(s, b)?);
                (ma != mb).then(|| (index[&ma], pin(ma, a, output, true), index[&mb], pin(mb, b, input, false)))
            })
            .collect();
        // Rows, from the last column back. A column in the order its wires
        // land (the pins they go to, in the columns already placed), so
        // two feeding one node don't cross; each member with its output
        // level with them, below the one above it; members feeding nothing
        // placed go under, in order.
        let mut y = vec![0.0f32; n];
        for c in (0..columns).rev() {
            // Where its wires land, and where it'd be for them to run flat.
            let wanted = |k: usize| {
                let placed: Vec<(f32, f32)> = links
                    .iter()
                    .filter(|l| l.0 == k && column[l.2] > c)
                    .map(|&(_, from, to, at)| (y[to] + at, from))
                    .collect();
                let mean = |f: fn(&(f32, f32)) -> f32| placed.iter().map(f).sum::<f32>() / placed.len() as f32;
                (!placed.is_empty()).then(|| (mean(|p| p.0), mean(|p| p.0) - mean(|p| p.1)))
            };
            let mut here: Vec<(usize, Option<(f32, f32)>)> =
                (0..n).filter(|&k| column[k] == c).map(|k| (k, wanted(k))).collect();
            here.sort_by(|a, b| match (a.1, b.1) {
                (Some(p), Some(q)) => p.0.total_cmp(&q.0).then(a.0.cmp(&b.0)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.0.cmp(&b.0),
            });
            // Then neighbours swapped while that crosses fewer wires: an
            // average puts a node feeding several readers in between them.
            let lands = |k: usize| -> Vec<f32> {
                links.iter().filter(|l| l.0 == k && column[l.2] > c).map(|&(_, _, to, at)| y[to] + at).collect()
            };
            let crossed = |upper: &[f32], lower: &[f32]| {
                upper.iter().map(|u| lower.iter().filter(|l| *l < u).count()).sum::<usize>()
            };
            let landing: HashMap<usize, Vec<f32>> = here.iter().map(|&(k, _)| (k, lands(k))).collect();
            for _ in 0..here.len() {
                let mut swapped = false;
                for j in 1..here.len() {
                    let (u, l) = (&landing[&here[j - 1].0], &landing[&here[j].0]);
                    if crossed(l, u) < crossed(u, l) {
                        here.swap(j - 1, j);
                        swapped = true;
                    }
                }
                if !swapped {
                    break;
                }
            }
            // Each as near where it wants to be as the others let it (up
            // as well as down); those that want nowhere under them.
            let placed: Vec<(usize, f32)> = here.iter().filter_map(|&(k, w)| Some((k, w?.1))).collect();
            let heights: Vec<f32> = placed.iter().map(|&(k, _)| sizes[k].y + GAP).collect();
            let wanted: Vec<f32> = placed.iter().map(|&(_, w)| w).collect();
            let mut below = f32::MIN;
            for (&(k, _), at) in placed.iter().zip(settle(&wanted, &heights)) {
                y[k] = at;
                below = at + sizes[k].y + GAP;
            }
            below = below.max(0.0);
            for &(k, _) in here.iter().filter(|(_, w)| w.is_none()) {
                y[k] = below;
                below += sizes[k].y + GAP;
            }
        }
        // From the top (a column may have moved up past it).
        let top = y.iter().copied().fold(f32::INFINITY, f32::min);
        if top.is_finite() {
            y.iter_mut().for_each(|y| *y -= top);
        }
        let mut total = Vec2::ZERO;
        let places = (0..n)
            .map(|k| {
                // The box under its band's name and comments.
                let over = match members[k] {
                    Member::Node(i) => room[i].0,
                    Member::Group(_) => 0.0,
                };
                // Its box against the right of its column, next to what it
                // feeds (its comments, maybe wider, end there too).
                let wide = match members[k] {
                    Member::Node(i) => size_of[i].x,
                    Member::Group(_) => sizes[k].x,
                };
                let right = x[column[k]] + width[column[k]] - wide;
                let mut at = vec2(right, y[k] + over);
                if let Member::Node(i) = members[k]
                    && let Some(p) = built.nodes[i].position
                {
                    at = p.to_vec2();
                }
                total = total.max(at + sizes[k] - vec2(0.0, over));
                (members[k], at)
            })
            .collect();
        arranged[s] = Arranged { places, size: total };
    }
    let mut positions = vec![Pos2::ZERO; built.nodes.len()];
    let mut stack = vec![(0usize, Vec2::ZERO)];
    while let Some((s, origin)) = stack.pop() {
        for &(member, at) in &arranged[s].places {
            match member {
                Member::Node(k) => positions[k] = (origin + at).to_pos2(),
                Member::Group(g) => {
                    stack.push((built.groups[g].scope, origin + at + vec2(GROUP_PAD, GROUP_HEADER)));
                }
            }
        }
    }
    place_comments(built, size_of, &mut positions);
    positions
}

// ---- types: colours and icons --------------------------------------------------------

/// A graph type's colour (pins, wires, icons).
pub fn type_color(ty: &str) -> Color32 {
    match ty {
        "f32" => Color32::from_rgb(132, 204, 92),
        "vec2" => Color32::from_rgb(88, 200, 178),
        "vec3" => Color32::from_rgb(236, 200, 72),
        "vec4" => Color32::from_rgb(224, 124, 204),
        "bool" => Color32::from_rgb(226, 88, 88),
        "texture" => Color32::from_rgb(96, 152, 240),
        "light" | "lights" => Color32::from_rgb(210, 160, 110),
        "mesh" => Color32::from_rgb(168, 140, 236),
        "prefab" => Color32::from_rgb(232, 148, 84),
        "lines" => Color32::from_rgb(104, 204, 228),
        _ => Color32::from_gray(140),
    }
}

/// A graph type's pin (no outline, as the workstream viewer's).
fn type_pin(ty: &str) -> PinLook {
    let shape = match ty {
        "texture" | "light" | "lights" | "mesh" | "prefab" => PinShape::Square,
        "bool" => PinShape::Triangle,
        _ => PinShape::Circle,
    };
    PinLook::filled(shape, type_color(ty))
}

/// Size of a type icon.
const ICON: f32 = 12.0;

/// A type's icon, in `rect`: dots for the widths of `f32`..`vec4`, a toggle
/// for `bool`, Codicons for the rest (a picture for a texture, a struct for
/// a light, a list for `lights`, a box for a mesh, a class for a prefab, a line for lines, `?` unknown).
fn draw_type_icon(ui: &Ui, words: &CanvasText, rect: Rect, ty: &str) {
    let painter = ui.painter();
    let color = type_color(ty);
    let c = rect.center();
    let dot = |at: Pos2, r: f32| painter.circle_filled(at, r, color);
    match ty {
        "f32" => {
            dot(c, 3.2);
        }
        "vec2" => {
            dot(c - vec2(2.8, 0.0), 2.3);
            dot(c + vec2(2.8, 0.0), 2.3);
        }
        "vec3" => {
            dot(c + vec2(0.0, -2.6), 2.1);
            dot(c + vec2(-2.8, 2.2), 2.1);
            dot(c + vec2(2.8, 2.2), 2.1);
        }
        "vec4" => {
            for (dx, dy) in [(-2.6, -2.6), (2.6, -2.6), (-2.6, 2.6), (2.6, 2.6)] {
                painter.rect_filled(square(c + vec2(dx, dy), 3.6), 0.8, color);
            }
        }
        "bool" => {
            let track = Rect::from_center_size(c, vec2(11.0, 6.5));
            painter.rect_stroke(track, 3.25, Stroke::new(1.2, color), egui::StrokeKind::Inside);
            dot(c + vec2(2.4, 0.0), 2.0);
        }
        _ => {
            let glyph = match ty {
                "texture" => icons::FILE_MEDIA,
                "light" => icons::SYMBOL_STRUCTURE,
                "lights" => icons::SYMBOL_ARRAY,
                "mesh" => icons::PACKAGE,
                "prefab" => icons::SYMBOL_CLASS,
                "lines" => icons::PULSE,
                _ => '?',
            };
            words.text(c, Align2::CENTER_CENTER, glyph, FontId::proportional(ICON), color);
        }
    }
}

/// A type's icon as a widget, outside the graph (a table's type column):
/// the graph's icon and colour, the type and what it is on hover.
pub fn type_icon(ui: &mut Ui, ty: &str) -> egui::Response {
    icons::install(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(ICON + 2.0), Sense::hover());
    draw_type_icon(ui, &CanvasText::new(ui, ui.layer_id()), rect, ty);
    response.on_hover_text(format!("{}: {}", if ty.is_empty() { "?" } else { ty }, type_doc(ty)))
}

/// What a type icon means, for its tooltip.
fn type_doc(ty: &str) -> &'static str {
    match ty {
        "f32" => "a number",
        "vec2" | "vec3" | "vec4" => "a vector",
        "bool" => "true or false",
        "texture" => "a texture (sampled with `sample`)",
        "light" => "a struct: one light (color, position, direction, intensity, range)",
        "lights" => "the scene's lights (a `for_each` runs over them)",
        "mesh" => "a mesh (a primitive's: what a mesh output makes)",
        "prefab" => "entities, as a scene has them",
        "lines" => "points and lines drawn in a scene (a `lines` node's)",
        _ => "type unknown (the graph doesn't check here)",
    }
}

// ---- the widget ----------------------------------------------------------------------

/// What [`MaterialGraphView::set_graph`] was given, kept to build again
/// when a function is expanded or collapsed.
struct Source {
    graph: InspectedGraph,
    parameters: Vec<ParamInfo>,
    errors: Vec<InspectionError>,
    marked: Option<String>,
    functions: Vec<InspectedFunction>,
    numbered: bool,
    editable: bool,
    blocks: Option<String>,
    split_outputs: bool,
    previews: bool,
}

/// The material graph: see the [module docs](self).
pub struct MaterialGraphView {
    canvas: GraphCanvas,
    /// The nodes built last, where each is (top left, graph space), and
    /// the wires between them.
    nodes: Vec<ViewNode>,
    places: Vec<Pos2>,
    wires: Vec<Wire>,
    source: Option<Source>,
    /// Which graph is shown (the app's name for it): the same graph again
    /// keeps where its nodes were moved and what's expanded; another starts
    /// afresh.
    shown: Option<String>,
    /// Expanded function calls, by node key.
    expanded: HashSet<String>,
    /// Selected nodes, by key.
    selected: HashSet<String>,
    /// Where the last layout put each node (by key): a node elsewhere was
    /// moved by the user, and stays where they put it.
    auto: HashMap<String, Pos2>,
    /// Each node's size as drawn (by key; its name's room in), for laying
    /// out by what's really there rather than estimates: a box's text
    /// (a parameter's value in monospace) is wider than counting guesses.
    measured: HashMap<String, Vec2>,
    /// Whether the nodes built last have been laid out again by their
    /// drawn sizes ([`Self::lay_out_as_drawn`]).
    as_drawn: bool,
    /// The graph is new to the view: once laid out as drawn, show it all.
    fresh: bool,
    /// Show every node on the next frame they've all been drawn in.
    fit_pending: bool,
    /// How much of the top-right corner is covered ([`Self::keep_clear`]).
    covered: f32,
    /// The room the graph was last fitted in (the view's size, and what of
    /// it is covered), until the person looks elsewhere: it's fitted again
    /// when that changes.
    fitted_in: Option<(Vec2, f32)>,
    /// Where each node the file's `[layout]` can name was when last built
    /// or reported moved (by key): one elsewhere, with the pointer let go,
    /// is a move to report ([`GraphEvent::Moved`]).
    settled: HashMap<String, Pos2>,
    /// Each comment on a box and that box (node indices), which it's kept
    /// above.
    attached: Vec<(usize, usize)>,
    /// The comment being written or edited, in a window.
    editing: Option<CommentEditor>,
    groups: Vec<Group>,
    /// Per group, the nodes inside it (nested ones too).
    group_nodes: Vec<Vec<usize>>,
    /// Each node's box as last drawn (graph space), by index: the frames go
    /// around them.
    rects: HashMap<usize, Rect>,
    /// A node was double-clicked in the last `show`.
    double_clicked: bool,
    /// Graph space → screen, as last drawn.
    to_global: egui::emath::TSTransform,
    events: Vec<GraphEvent>,
}

impl Default for MaterialGraphView {
    fn default() -> Self {
        Self {
            canvas: GraphCanvas::new("okami-material-graph").with_zoom(0.1, 3.0).with_drag_select(),
            nodes: Vec::new(),
            places: Vec::new(),
            wires: Vec::new(),
            source: None,
            shown: None,
            expanded: HashSet::new(),
            selected: HashSet::new(),
            auto: HashMap::new(),
            measured: HashMap::new(),
            as_drawn: false,
            fresh: false,
            fit_pending: false,
            covered: 0.0,
            fitted_in: None,
            settled: HashMap::new(),
            attached: Vec::new(),
            editing: None,
            groups: Vec::new(),
            group_nodes: Vec::new(),
            rects: HashMap::new(),
            double_clicked: false,
            to_global: egui::emath::TSTransform::IDENTITY,
            events: Vec::new(),
        }
    }
}

impl MaterialGraphView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Show `graph`, named `identity` by the app (the same name: the same
    /// graph, updated; its nodes stay where they were moved, what was
    /// expanded stays expanded).
    pub fn set_graph(&mut self, identity: &str, graph: &InspectedGraph, cx: &GraphContext<'_>) {
        if self.shown.as_deref() != Some(identity) {
            self.expanded.clear();
            self.selected.clear();
            self.auto.clear();
            self.measured.clear();
            self.fresh = true;
            self.nodes.clear();
            self.places.clear();
            self.canvas.forget();
            self.fit();
        }
        self.shown = Some(identity.to_owned());
        self.source = Some(Source {
            graph: graph.clone(),
            parameters: cx.parameters.to_vec(),
            errors: cx.errors.to_vec(),
            marked: cx.marked.map(str::to_owned),
            functions: cx.functions.to_vec(),
            numbered: cx.numbered,
            editable: cx.editable,
            blocks: cx.blocks.map(str::to_owned),
            split_outputs: cx.split_outputs,
            previews: cx.previews,
        });
        self.rebuild();
    }

    /// The nodes built again from the source (and laid out), but what the
    /// user moved stays where they put it.
    fn built(&self) -> Option<Built> {
        let source = self.source.as_ref()?;
        let cx = GraphContext {
            parameters: &source.parameters,
            errors: &source.errors,
            marked: source.marked.as_deref(),
            functions: &source.functions,
            numbered: source.numbered,
            editable: source.editable,
            blocks: source.blocks.as_deref(),
            split_outputs: source.split_outputs,
            previews: source.previews,
        };
        Some(build(&source.graph, &cx, &self.expanded))
    }

    /// Build the nodes again from the source, keeping moved nodes.
    fn rebuild(&mut self) {
        let Some(built) = self.built() else { return };
        let auto = layout_sized(&built, &self.sizes_of(&built));
        let moved: HashMap<&str, Pos2> = self
            .nodes
            .iter()
            .zip(&self.places)
            .filter(|(n, at)| self.auto.get(&n.key).is_none_or(|was| was.distance(**at) > 0.5))
            .map(|(n, at)| (n.key.as_str(), *at))
            .collect();
        let places: Vec<Pos2> =
            built.nodes.iter().zip(&auto).map(|(node, at)| moved.get(node.key.as_str()).copied().unwrap_or(*at)).collect();
        self.auto = built.nodes.iter().zip(&auto).map(|(n, at)| (n.key.clone(), *at)).collect();
        self.attached = built
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(k, node)| {
                let Kind::Comment { on: Some(name), .. } = &node.kind else { return None };
                let target = built.nodes.iter().position(|n| names(n, name))?;
                Some((k, target))
            })
            .collect();
        self.group_nodes = (0..built.groups.len())
            .map(|g| {
                (0..built.nodes.len())
                    .filter(|&k| built.member_in(built.groups[g].parent, k) == Some(Member::Group(g)))
                    .collect()
            })
            .collect();
        self.selected.retain(|key| built.nodes.iter().any(|n| &n.key == key));
        self.groups = built.groups;
        self.wires = built.wires;
        self.nodes = built.nodes;
        self.places = places;
        self.rects.clear();
        self.as_drawn = false;
        self.settled = self.saved_places().map(|(key, _, at)| (key.to_owned(), at)).collect();
    }

    /// Each built node's size: as drawn, or else estimated.
    fn sizes_of(&self, built: &Built) -> Vec<Vec2> {
        built.nodes.iter().map(|n| self.measured.get(&n.key).copied().unwrap_or_else(|| estimated_size(n))).collect()
    }

    /// Once the nodes built last have been drawn: their sizes as drawn, and
    /// if those aren't what they were laid out by, laid out again, moving
    /// only what's still where the layout put it (not what was dragged or
    /// placed by `[layout]`, which the layout keeps anyway). Not reported
    /// as moves. A graph new to the view is then shown whole.
    fn lay_out_as_drawn(&mut self, ctx: &egui::Context) {
        if self.as_drawn || self.rects.is_empty() {
            return;
        }
        self.as_drawn = true;
        let mut changed = false;
        for (&k, rect) in &self.rects {
            let Some(node) = self.nodes.get(k) else { continue };
            let size = if is_comment(node) { rect.size() } else { rect.size() + vec2(0.0, name_room(node)) };
            let was = self.measured.insert(node.key.clone(), size);
            changed |= was.is_none_or(|was| (was - size).length() > 0.5);
        }
        if !changed {
            return;
        }
        let Some(built) = self.built() else { return };
        let places = layout_sized(&built, &self.sizes_of(&built));
        for (node, at) in built.nodes.iter().zip(places) {
            let Some(k) = self.nodes.iter().position(|n| n.key == node.key) else { continue };
            let untouched = self.auto.get(&node.key).is_some_and(|was| was.distance(self.places[k]) <= 0.5);
            if untouched {
                self.places[k] = at;
                if self.settled.contains_key(&node.key) {
                    self.settled.insert(node.key.clone(), at);
                }
            }
            if untouched || !self.auto.contains_key(&node.key) {
                self.auto.insert(node.key.clone(), at);
            }
        }
        if std::mem::take(&mut self.fresh) {
            self.fit();
        }
        ctx.request_repaint();
    }

    /// Each node the file's `[layout]` can name: its key, that name, and
    /// where it is.
    fn saved_places(&self) -> impl Iterator<Item = (&str, &str, Pos2)> {
        self.nodes.iter().zip(&self.places).filter_map(|(n, at)| Some((n.key.as_str(), n.save.as_deref()?, *at)))
    }

    /// Report moved nodes once the pointer is let go.
    fn report_moves(&mut self, ui: &Ui) {
        if ui.input(|i| i.pointer.any_down()) {
            return;
        }
        let moved =
            self.saved_places().any(|(key, _, at)| self.settled.get(key).is_none_or(|was| was.distance(at) > 0.5));
        if !moved {
            return;
        }
        let mut layout: Vec<(String, [f32; 2])> =
            self.saved_places().map(|(_, name, at)| (name.to_owned(), [at.x.round(), at.y.round()])).collect();
        layout.sort_by(|a, b| a.0.cmp(&b.0));
        self.settled = self.saved_places().map(|(key, _, at)| (key.to_owned(), at)).collect();
        self.events.push(GraphEvent::Moved { layout });
    }

    /// Forget the graph.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Something `covered` points wide and high is drawn over the view's
    /// top-right corner: fitting the graph keeps clear of it.
    pub fn keep_clear(&mut self, covered: f32) {
        self.covered = covered;
    }

    /// Show the whole graph again (once it's drawn).
    pub fn fit(&mut self) {
        self.fit_pending = true;
    }

    /// Forget every place (the file's `[layout]` and moves alike) and lay
    /// the graph out again, then show it all. Saving that is the app's (it
    /// clears the file's `[layout]`): nothing is reported moved.
    pub fn reset_layout(&mut self) {
        // Every place the file gave, at once: its `[layout]` and each
        // node's own (else those nodes stay put until the file, saved
        // without them, is inspected again, and move then).
        if let Some(source) = &mut self.source {
            source.graph.layout.clear();
            for node in &mut source.graph.nodes {
                node.position = None;
            }
        }
        self.nodes.clear();
        self.places.clear();
        self.auto.clear();
        self.rebuild();
        self.fit();
    }

    /// Where node `id` of the graph shown (its id in the file) was last
    /// drawn, on screen.
    pub fn node_rect(&self, id: &str) -> Option<Rect> {
        let key = format!("node:{id}");
        let k = self.nodes.iter().position(|n| n.key == key)?;
        Some(self.to_global * *self.rects.get(&k)?)
    }

    /// Forget where boxes were moved here: the next graph given (or now)
    /// places every box where its file's `[layout]` says, or lays it out.
    /// For when the file's places changed under the view (an undo).
    pub fn forget_moves(&mut self) {
        self.nodes.clear();
        self.places.clear();
        self.rebuild();
    }

    /// Expand or collapse function call `key` (a node key).
    fn toggle(&mut self, key: &str) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_owned());
        }
        self.rebuild();
    }

    /// Each expanded function's frame, from where its nodes were last drawn
    /// (an inner frame inside its outer one).
    fn group_rects(&self) -> Vec<Option<Rect>> {
        let mut rects: Vec<Option<Rect>> = vec![None; self.groups.len()];
        // Inner groups come after the group they're in.
        for g in (0..self.groups.len()).rev() {
            let nodes = self.group_nodes[g].iter().filter_map(|k| self.rects.get(k).copied());
            let inner = (0..self.groups.len())
                .filter(|&h| self.groups[h].parent == self.groups[g].scope)
                .filter_map(|h| rects[h]);
            let Some(union) = nodes.chain(inner).reduce(|a, b| a.union(b)) else { continue };
            rects[g] = Some(Rect::from_min_max(
                union.min - vec2(GROUP_PAD, GROUP_HEADER),
                union.max + vec2(GROUP_PAD, GROUP_PAD),
            ));
        }
        rects
    }

    /// Everything drawn last (nodes, their names and comments, frames).
    fn bounds(&self) -> Option<Rect> {
        let nodes = self.rects.iter().map(|(&k, r)| {
            let name = self.nodes.get(k).map_or(0.0, name_room);
            Rect::from_min_max(r.min - vec2(0.0, name), r.max)
        });
        nodes.chain(self.group_rects().into_iter().flatten()).reduce(|a, b| a.union(b))
    }

    /// Draw it; `textures` gives parameter nodes their pictures.
    pub fn show(&mut self, ui: &mut Ui, textures: &mut dyn Textures) {
        icons::install(ui.ctx());
        let room = (ui.available_size(), self.covered);
        self.fit_pending |= self.fitted_in.is_some_and(|fitted| fitted != room);
        if self.fit_pending
            && self.rects.len() == self.nodes.len()
            && let Some(bounds) = self.bounds()
        {
            self.canvas.fit_clear_of(bounds.expand(40.0), room.0, room.1);
            self.fit_pending = false;
            self.fitted_in = Some(room);
        }
        self.keep_comments_on_their_boxes();
        let group_rects = self.group_rects();
        let editable = self.source.as_ref().is_some_and(|s| s.editable);
        let mut nodes: Vec<CanvasNode> = self
            .nodes
            .iter()
            .zip(&self.places)
            .map(|(node, at)| CanvasNode {
                movable: !self.attached.iter().any(|(comment, _)| self.nodes[*comment].key == node.key),
                selected: self.selected.contains(&node.key),
                ..CanvasNode::new(
                    egui::Id::unique(("okami-material-node", &node.key)),
                    *at,
                    node.inputs.len(),
                    node.outputs.len(),
                )
            })
            .collect();
        let wires: Vec<CanvasWire> = self.wires.iter().map(|&(from, to)| CanvasWire::pins(from, to)).collect();
        let mut viewer = Viewer {
            nodes: &self.nodes,
            places: &self.places,
            editable,
            requests: Vec::new(),
            textures,
            events: &mut self.events,
            toggles: Vec::new(),
            groups: &self.groups,
            group_rects: &group_rects,
        };
        let before = self.canvas.view_rect();
        let response = self.canvas.show(ui, &mut nodes, &wires, &mut viewer);
        let view = self.canvas.view_rect();
        if (view.min - before.min).length().max((view.max - before.max).length()) > before.width() * 1e-3 {
            self.fitted_in = None; // moved, or zoomed
        }
        let toggles = std::mem::take(&mut viewer.toggles);
        let requests = std::mem::take(&mut viewer.requests);
        for (place, node) in self.places.iter_mut().zip(&nodes) {
            *place = node.pos;
        }
        self.rects = response.rects.iter().copied().enumerate().filter(|(_, r)| r.is_positive()).collect();
        self.to_global = response.to_global;
        self.double_clicked = response.double_clicked.is_some();
        match response.clicked {
            Some((k, add)) => {
                let key = self.nodes[k].key.clone();
                if !add {
                    self.selected.clear();
                    self.selected.insert(key);
                } else if !self.selected.remove(&key) {
                    self.selected.insert(key);
                }
            }
            None if response.background_clicked => self.selected.clear(),
            None => {}
        }
        if let Some((touched, mode)) = response.selected {
            let keys = touched.into_iter().filter_map(|k| self.nodes.get(k)).map(|n| n.key.clone());
            match mode {
                SelectMode::Replace => self.selected = keys.collect(),
                SelectMode::Add => self.selected.extend(keys),
                SelectMode::Remove => keys.for_each(|key| {
                    self.selected.remove(&key);
                }),
            }
        }
        for request in requests {
            self.comment_request(request);
        }
        self.comment_window(ui);
        self.lay_out_as_drawn(ui.ctx());
        self.report_moves(ui);
        for key in toggles {
            self.toggle(&key);
        }
    }

    /// Each comment on a box just above it (and its name), from where
    /// both were last drawn: it moves with the box.
    fn keep_comments_on_their_boxes(&mut self) {
        // A box's comments stack up from it, the first lowest.
        let mut stacked: HashMap<usize, f32> = HashMap::new();
        for &(comment, target) in &self.attached {
            let (Some(c), Some(t)) = (self.rects.get(&comment), self.rects.get(&target)) else { continue };
            // The box where it is now (moved since it was drawn).
            let t = Rect::from_min_size(self.places[target], t.size());
            let named = !self.nodes[target].name.is_empty();
            let under = stacked.entry(target).or_default();
            let at = above(t, c.size(), named) - vec2(0.0, *under);
            *under += c.height() + COMMENT_GAP;
            self.places[comment] = at;
        }
    }

    fn comment_request(&mut self, request: CommentRequest) {
        let comment = |view: &Self, id: &str| view.source.as_ref()?.graph.comments.iter().find(|c| c.id == id).cloned();
        match request {
            CommentRequest::New { node, at } => {
                self.editing = Some(CommentEditor { id: None, text: String::new(), node, at: Some(at) });
            }
            CommentRequest::Edit { id } => {
                if let Some(c) = comment(self, &id) {
                    let at = self.comment_place(&id);
                    self.editing = Some(CommentEditor { id: Some(id), text: c.text, node: c.node, at });
                }
            }
            CommentRequest::Detach { id } => {
                if let Some(c) = comment(self, &id) {
                    let at = self.comment_place(&id);
                    self.set_comment(id, c.text, None, at);
                }
            }
            CommentRequest::Delete { id } => {
                if let Some(source) = &mut self.source {
                    source.graph.comments.retain(|c| c.id != id);
                    source.graph.layout.retain(|(name, _)| *name != format!("#{id}"));
                }
                self.rebuild();
                self.events.push(GraphEvent::RemoveComment { id });
            }
        }
    }

    /// Where comment `id` is now (top left).
    fn comment_place(&self, id: &str) -> Option<Pos2> {
        let key = format!("comment:{id}");
        self.nodes.iter().position(|n| n.key == key).map(|k| self.places[k])
    }

    /// Change (or add) a comment here at once, and report it to be saved.
    fn set_comment(&mut self, id: String, text: String, node: Option<String>, at: Option<Pos2>) {
        let at = if node.is_some() { None } else { at.map(|p| [p.x.round(), p.y.round()]) };
        if let Some(source) = &mut self.source {
            let comment = InspectedComment { id: id.clone(), text: text.clone(), node: node.clone() };
            match source.graph.comments.iter_mut().find(|c| c.id == id) {
                Some(old) => *old = comment,
                None => source.graph.comments.push(comment),
            }
            let name = format!("#{id}");
            source.graph.layout.retain(|(n, _)| *n != name);
            if let Some(at) = at {
                source.graph.layout.push((name, at));
            }
        }
        self.rebuild();
        self.events.push(GraphEvent::SetComment { id, text, node, at });
    }

    /// The comment being written, in a window over the graph.
    fn comment_window(&mut self, ui: &Ui) {
        let Some(editing) = &mut self.editing else { return };
        let (mut save, mut cancel) = (false, false);
        let title = match (&editing.id, &editing.node) {
            (None, Some(node)) => format!("A comment on {node}"),
            (None, None) => "A comment".to_owned(),
            (Some(id), _) => format!("Comment {id}"),
        };
        egui::Window::new(title)
            .id(egui::Id::unique("okami-material-comment"))
            .collapsible(false)
            .resizable(true)
            .default_width(320.0)
            .show(ui.ctx(), |ui| {
                let edit = ui.add(
                    egui::TextEdit::multiline(&mut editing.text)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .hint_text("What should someone reading this graph know?"),
                );
                if editing.text.is_empty() {
                    edit.request_focus();
                }
                ui.horizontal(|ui| {
                    save = ui.add_enabled(!editing.text.trim().is_empty(), egui::Button::new("Save")).clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if cancel {
            self.editing = None;
        } else if save {
            let editing = self.editing.take().expect("editing");
            let id = editing.id.unwrap_or_else(|| self.new_comment_id(&editing.text));
            self.set_comment(id, editing.text.trim().to_owned(), editing.node, editing.at);
        }
    }

    /// A readable id for a new comment, from its first words (`how_many_ridges`),
    /// unused in this graph.
    fn new_comment_id(&self, text: &str) -> String {
        let words: Vec<String> = text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .take(3)
            .map(str::to_ascii_lowercase)
            .collect();
        let mut base = words.join("_");
        if base.is_empty() || base.starts_with(|c: char| c.is_ascii_digit()) {
            base = format!("note_{base}").trim_end_matches('_').to_owned();
        }
        let taken = |id: &str| self.source.as_ref().is_some_and(|s| s.graph.comments.iter().any(|c| c.id == id));
        let mut id = base.clone();
        let mut n = 2;
        while taken(&id) {
            id = format!("{base}_{n}");
            n += 1;
        }
        id
    }

    /// Select node `id` of the graph shown (its id in the file), alone, as
    /// clicking it does; one that isn't drawn: nothing.
    pub fn select_node(&mut self, id: &str) {
        let key = format!("node:{id}");
        if self.nodes.iter().any(|n| n.key == key) {
            self.selected = HashSet::from([key]);
        }
    }

    /// What the preview shows of the one node selected, when one is and
    /// the graph's nodes can be previewed ([`GraphContext::previews`]).
    pub fn selected_preview(&self) -> Option<Previewed> {
        if !self.source.as_ref().is_some_and(|s| s.previews) {
            return None;
        }
        let mut selected = self.selected.iter();
        let (key, None) = (selected.next()?, selected.next()) else { return None };
        preview_of(self.nodes.iter().find(|n| n.key == *key)?)
    }

    /// Whether a node was double-clicked in the last `show`: the user asked
    /// for its details (the Properties view).
    pub fn double_clicked(&self) -> bool {
        self.double_clicked
    }

    /// The path of the block compiling the one node selected (in the
    /// workstream the inspection's blocks hold), when one is and it has a
    /// block ([`GraphContext::blocks`]).
    pub fn selected_block(&self) -> Option<&str> {
        let mut selected = self.selected.iter();
        let (key, None) = (selected.next()?, selected.next()) else { return None };
        self.nodes.iter().find(|n| n.key == *key)?.block.as_deref()
    }

    /// What the user asked for since the last call.
    pub fn take_events(&mut self) -> Vec<GraphEvent> {
        std::mem::take(&mut self.events)
    }

    #[cfg(test)]
    fn node(&self, key: &str) -> Option<(&ViewNode, Pos2)> {
        self.nodes.iter().position(|n| n.key == key).map(|k| (&self.nodes[k], self.places[k]))
    }
}

/// A comment being written (`id` `None`: a new one), in its window.
struct CommentEditor {
    id: Option<String>,
    text: String,
    /// The box it's on (its layout name), or free at `at`.
    node: Option<String>,
    at: Option<Pos2>,
}

/// What a context menu asked for.
enum CommentRequest {
    /// Write a new comment, on `node` or free at `at`.
    New {
        node: Option<String>,
        at: Pos2,
    },
    Edit {
        id: String,
    },
    Detach {
        id: String,
    },
    Delete {
        id: String,
    },
}

/// A node drawn as one line, on its output's row: a constant (its colour
/// or value), a stage input (its name), a swizzle (its part); each with its
/// type's icon.
fn one_line(node: &ViewNode) -> bool {
    node.compact && matches!(node.kind, Kind::Constant { .. } | Kind::Input | Kind::Swizzle | Kind::Parameter(_))
}

/// A primitive op's symbol (`×`, `≤`), big in its circle.
fn symbol_font() -> FontId {
    FontId::proportional(TITLE_SIZE + 5.0)
}

/// A primitive op's name (`cos`), next to its icon.
fn op_name_font() -> FontId {
    FontId::proportional(TITLE_SIZE)
}

/// How wide a symbol op's circle is: a little less than its pins' rows
/// (their pins still sit on its edge), and at least room for the symbol.
fn circle_diameter(node: &ViewNode) -> f32 {
    let rows = node.inputs.len().max(node.outputs.len()).max(1) as f32;
    (rows * ROW_HEIGHT - 6.0).max(26.0)
}

/// A symbol op's circle's inset at the sides.
const CIRCLE_INSET: f32 = 4.0;

/// `tip`, then each error on a line of its own.
fn with_errors(tip: &str, errors: &[String]) -> String {
    std::iter::once(tip)
        .chain(errors.iter().map(String::as_str))
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The material graph's configuration of the canvas: what's in its nodes,
/// each frame.
struct Viewer<'a> {
    nodes: &'a [ViewNode],
    places: &'a [Pos2],
    /// Comments can be added and changed ([`GraphContext::editable`]).
    editable: bool,
    /// What the context menus asked for, done once the frame's drawn.
    requests: Vec<CommentRequest>,
    textures: &'a mut dyn Textures,
    events: &'a mut Vec<GraphEvent>,
    /// Calls to expand or collapse (node keys), once the frame's drawn.
    toggles: Vec<String>,
    groups: &'a [Group],
    group_rects: &'a [Option<Rect>],
}

impl Viewer<'_> {
    /// A Codicon as a button, drawn sharp: whether it was clicked.
    fn icon_button(&self, ui: &mut Ui, words: &CanvasText, glyph: char, tip: &str) -> bool {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(TITLE_SIZE + 2.0), Sense::click());
        let color = if response.hovered() { ui.visuals().strong_text_color() } else { ui.visuals().weak_text_color() };
        words.text(rect.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(TITLE_SIZE), color);
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
    }

    /// A pin's row: its name next to the pin (as in the workstream viewer),
    /// then (inward) its note and its type's icon. A source's one output has
    /// no name: its type is written.
    fn pin_row(&self, ui: &mut Ui, words: &CanvasText, pin: &PinView, input: bool, wired: bool) {
        let text = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let error = ui.visuals().error_fg_color;
        let name_color = if pin.error.is_some() { error } else { text };
        // Inputs lay out from the pin rightwards, outputs from the pin
        // leftwards: either way, first is next to the pin.
        let row = ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let font = FontId::proportional(PIN_LABEL_SIZE);
            if pin.name.is_empty() {
                // A source's output: its type (unknown: the `?` icon says so).
                if !pin.ty.is_empty() {
                    words.label(ui, &pin.ty, font, weak);
                }
            } else {
                words.label(ui, &pin.name, font, name_color);
            }
            // A swizzle shows on the wire's input; a default, without one.
            if input && !pin.note.is_empty() && (wired || pin.note.starts_with("default") || pin.note == "missing") {
                let color = if pin.note == "missing" { error } else { weak };
                words.label(ui, &pin.note, FontId::proportional(SUBTITLE_SIZE), color);
            }
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(ICON), Sense::hover());
            draw_type_icon(ui, words, rect, &pin.ty);
            response.on_hover_text(format!("{}: {}", pin_ty(pin), type_doc(&pin.ty)));
        });
        let mut tip = pin.tip.clone();
        if let Some(err) = &pin.error {
            tip = format!("{tip}\n{err}");
        }
        if !tip.is_empty() {
            row.response.on_hover_text(tip);
        }
    }

    /// A compact node's pin: room for its hover text, nothing drawn.
    fn bare_pin(&self, ui: &mut Ui, pin: &PinView) {
        let (_, response) = ui.allocate_exact_size(vec2(4.0, ROW_HEIGHT - 4.0), Sense::hover());
        response.on_hover_text(with_errors(&pin.tip, pin.error.as_slice()));
    }

    /// A one-line node's content: its colour or value or name, then its
    /// type's icon (next to the pin: outputs lay out from the pin leftwards).
    fn one_line_row(&self, ui: &mut Ui, words: &CanvasText, view: &ViewNode, pin: &PinView) {
        let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
        // What it is first (a stage input's own icon, `watch` for `time`),
        // then its colour, value or name, then its type's icon.
        let kind_icon =
            matches!(view.kind, Kind::Constant { .. } | Kind::Parameter(_) | Kind::Input).then_some(view.icon);
        let row = ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            // Laid out from the pin leftwards: type icon, content, what it is.
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(ICON), Sense::hover());
            draw_type_icon(ui, words, rect, &pin.ty);
            match &view.kind {
                Kind::Constant { value } => match swatch(value) {
                    Some(color) => {
                        let (rect, _) = ui.allocate_exact_size(vec2(30.0, 14.0), Sense::hover());
                        ui.painter().rect(rect, 3.0, color, Stroke::new(1.0, weak), egui::StrokeKind::Inside);
                    }
                    None => {
                        words.label(ui, &view.title, FontId::monospace(PIN_LABEL_SIZE), text);
                    }
                },
                _ => {
                    words.label(ui, &view.title, FontId::proportional(PIN_LABEL_SIZE + 1.0), text);
                }
            }
            if let Some(icon) = kind_icon {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(ICON), Sense::hover());
                words.text(rect.center(), Align2::CENTER_CENTER, icon, FontId::proportional(ICON), weak);
            }
        });
        row.response.on_hover_text(format!("{}\n{}: {}", view.tip, pin_ty(pin), type_doc(&pin.ty)));
    }
}

fn pin_ty(pin: &PinView) -> &str {
    if pin.ty.is_empty() { "?" } else { &pin.ty }
}

impl CanvasViewer for Viewer<'_> {
    fn frame(&mut self, node: usize, state: NodeState, visuals: &egui::Visuals) -> NodeFrame {
        let node = &self.nodes[node];
        let stroke = if !node.errors.is_empty() || node.marked || node.inputs.iter().any(|p| p.error.is_some()) {
            Stroke::new(if state.selected { 3.0 } else { 2.0 }, Color32::from_rgb(230, 80, 80))
        } else {
            node_stroke(visuals, state.selected, false)
        };
        let frame = NodeFrame::standard(visuals, stroke);
        if is_comment(node) {
            // A note: tinted, a thin outline.
            let thin = Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.5));
            return NodeFrame {
                heading: None,
                fill: visuals.window_fill.lerp_to_gamma(Color32::from_rgb(232, 196, 92), 0.16),
                stroke: if state.selected { stroke } else { thin },
                top: 6.0,
                ..frame
            };
        }
        if node.compact && !one_line(node) && is_symbol(&node.title) {
            // A circle: as tall as wide, its pins' rows in the middle
            // (above and below it when it's shorter than its rows).
            let d = circle_diameter(node);
            let rows = node.inputs.len().max(node.outputs.len()).max(1) as f32;
            let top = ((d - rows * ROW_HEIGHT) / 2.0).floor();
            NodeFrame { rounding: f32::INFINITY, side: CIRCLE_INSET, top, bottom: top, header_gap: 0.0, ..frame }
        } else if node.compact {
            NodeFrame { side: COMPACT_INSET, top: 3.0, bottom: 3.0, header_gap: 0.0, ..frame }
        } else {
            frame
        }
    }

    fn header(&mut self, node: usize, ui: &mut Ui, words: &CanvasText) {
        let view = &self.nodes[node];
        let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
        if is_comment(view) {
            // Its icon, and its text wrapped.
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (rect, _) = ui.allocate_exact_size(vec2(ICON, PIN_LABEL_SIZE + 4.0), Sense::hover());
                words.text(rect.center(), Align2::CENTER_CENTER, icons::COMMENT, FontId::proportional(ICON), weak);
                let font = FontId::proportional(PIN_LABEL_SIZE + 1.0);
                words.wrapped(ui, &view.title, font, text, COMMENT_WIDTH).on_hover_text(&view.tip);
            });
            return;
        }
        if one_line(view) {
            // All on its output's row.
            return;
        }
        if view.compact {
            // A primitive op: only room for its symbol, drawn in the middle
            // of the box once its size is known (`decorate`), its name
            // above the box.
            let width = if is_symbol(&view.title) {
                circle_diameter(view) - 2.0 * CIRCLE_INSET
            } else {
                let name = ui.painter().layout_no_wrap(view.title.clone(), op_name_font(), Color32::WHITE).size().x;
                name + ICON + 18.0
            };
            ui.allocate_exact_size(vec2(width, 0.0), Sense::hover());
            return;
        }
        let header = NodeHeader { icon: view.icon, title: &view.title, subtitle: &view.subtitle };
        let size = header.size(ui.painter());
        let mut toggle = false;
        let mut open = None;
        ui.horizontal(|ui| {
            let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
            header.draw(ui, words, rect);
            let tip = with_errors(&view.tip, &view.errors);
            if !tip.is_empty() {
                response.on_hover_text(tip);
            }
            if let Kind::Op { id, expandable, openable, code } = &view.kind {
                if *expandable
                    && self.icon_button(ui, words, icons::CHEVRON_RIGHT, "Expand: show what's inside, in place")
                {
                    toggle = true;
                }
                let what = match (*code, *expandable) {
                    (true, _) => "Read its code",
                    (false, true) => "Open the function's graph on its own",
                    (false, false) => "Open its body",
                };
                if *openable && self.icon_button(ui, words, icons::LINK_EXTERNAL, what) {
                    open = Some(id.clone());
                }
            }
        });
        if toggle {
            self.toggles.push(view.key.clone());
        }
        if let Some(node) = open {
            self.events.push(GraphEvent::Open { node });
        }
    }

    fn input(&mut self, node: usize, input: usize, wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook {
        let view = &self.nodes[node];
        let pin = &view.inputs[input];
        if view.compact {
            self.bare_pin(ui, pin);
        } else {
            self.pin_row(ui, words, pin, true, wired);
        }
        let look = type_pin(&pin.ty);
        // Unwired (left to a default): hollow, as the workstream viewer's knobs.
        if wired { look } else { PinLook::hollow(look.shape, look.fill) }
    }

    fn output(&mut self, node: usize, output: usize, _wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook {
        let view = &self.nodes[node];
        let pin = &view.outputs[output];
        if one_line(view) {
            self.one_line_row(ui, words, view, pin);
        } else if view.compact {
            self.bare_pin(ui, pin);
        } else {
            self.pin_row(ui, words, pin, false, true);
        }
        type_pin(&pin.ty)
    }

    /// Only a parameter has a body: its default, a value or a texture.
    fn body(&mut self, node: usize, ui: &mut Ui, words: &CanvasText) {
        let view = &self.nodes[node];
        let Kind::Parameter(info) = &view.kind else { return };
        if one_line(view) {
            return;
        }
        let weak = ui.visuals().weak_text_color();
        ui.add_space(2.0);
        let swatch_box = |ui: &mut Ui, color: Color32| {
            let (rect, _) = ui.allocate_exact_size(vec2(36.0, 18.0), Sense::hover());
            ui.painter().rect(rect, 3.0, color, Stroke::new(1.0, weak), egui::StrokeKind::Inside);
        };
        if let Some(path) = &info.texture {
            match self.textures.texture(path) {
                Some((texture, size)) => {
                    let fit = (72.0 / size.x.max(size.y)).min(1.0);
                    ui.image((texture, size * fit));
                }
                None => {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
                    ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, weak), egui::StrokeKind::Inside);
                    words.text(rect.center(), Align2::CENTER_CENTER, icons::FILE_MEDIA, FontId::proportional(20.0), weak);
                }
            }
            words.label(ui, path, FontId::proportional(SUBTITLE_SIZE), weak);
        } else if let Some(value) = &info.value {
            ui.horizontal(|ui| {
                if let Some(color) = swatch(value) {
                    swatch_box(ui, color);
                }
                words.label(ui, &value_text(value), FontId::monospace(SUBTITLE_SIZE), weak);
            });
        } else if info.ty == "texture" {
            words.label(ui, "white (no texture)", FontId::proportional(SUBTITLE_SIZE), weak);
        }
    }

    fn decorate(&mut self, node: usize, rect: Rect, ui: &mut Ui, words: &CanvasText) {
        let view = &self.nodes[node];
        if !view.name.is_empty() {
            // Its name above the box, centred.
            let font = FontId::proportional(NAME_SIZE);
            words.text(rect.center_top() - vec2(0.0, 3.0), Align2::CENTER_BOTTOM, &view.name, font, ui.visuals().text_color());
        }
        if !view.compact || one_line(view) {
            return;
        }
        // A primitive op: its symbol in the middle.
        let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
        if is_symbol(&view.title) {
            words.text(rect.center(), Align2::CENTER_CENTER, &view.title, symbol_font(), text);
        } else {
            // The op icon and its name, together in the middle.
            let name = ui.painter().layout_no_wrap(view.title.clone(), op_name_font(), text).size().x;
            let left = rect.center().x - (ICON + 4.0 + name) / 2.0;
            let y = rect.center().y;
            let icon_font = FontId::proportional(ICON);
            words.text(pos2(left + ICON / 2.0, y), Align2::CENTER_CENTER, view.icon, icon_font, weak);
            words.text(pos2(left + ICON + 4.0, y), Align2::LEFT_CENTER, &view.title, op_name_font(), text);
        }
        let id = egui::Id::unique(("okami-material-node-tip", &view.key));
        ui.interact(rect.shrink(2.0), id, Sense::hover()).on_hover_text(with_errors(&view.tip, &view.errors));
    }

    /// The expanded functions' frames (outer first), their titles to click:
    /// the chevron collapses the call, the arrow opens its graph alone.
    fn background(&mut self, ui: &mut Ui, words: &CanvasText) {
        let painter = ui.painter().clone();
        let visuals = ui.visuals().clone();
        let (text, weak) = (visuals.text_color(), visuals.weak_text_color());
        for (group, rect) in self.groups.iter().zip(self.group_rects) {
            let Some(rect) = *rect else { continue };
            painter.rect(rect, 6.0, visuals.faint_bg_color, visuals.widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
            let strip = Rect::from_min_size(rect.min, vec2(rect.width(), GROUP_HEADER - 4.0));
            painter.rect_filled(strip, 6.0, visuals.widgets.noninteractive.weak_bg_fill);

            let width = |text: &str, size: f32| painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), text_color()).size().x;
            fn text_color() -> Color32 {
                Color32::WHITE
            }
            let title = format!("{} {} {}", icons::CHEVRON_DOWN, icons::SYMBOL_NAMESPACE, group.title);
            let at = strip.left_center() + vec2(GROUP_PAD * 0.6, 0.0);
            let title_rect = Rect::from_min_size(at - vec2(0.0, 9.0), vec2(width(&title, TITLE_SIZE), 18.0));
            let collapse = ui
                .interact(title_rect, egui::Id::unique(("okami-material-group", &group.key)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Collapse: show the call as one node");
            if collapse.clicked() {
                self.toggles.push(group.key.clone());
            }
            let color = if collapse.hovered() { visuals.strong_text_color() } else { text };
            words.text(at, Align2::LEFT_CENTER, &title, FontId::proportional(TITLE_SIZE), color);
            let mut x = title_rect.right() + 6.0;
            words.text(pos2(x, at.y), Align2::LEFT_CENTER, &group.subtitle, FontId::proportional(SUBTITLE_SIZE), weak);
            x += width(&group.subtitle, SUBTITLE_SIZE) + 6.0;
            if let Some(id) = &group.open {
                let icon = Rect::from_min_size(pos2(x, at.y - 9.0), vec2(TITLE_SIZE + 2.0, 18.0));
                let open = ui
                    .interact(icon, egui::Id::unique(("okami-material-group-open", &group.key)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Open the function's graph on its own");
                let color = if open.hovered() { visuals.strong_text_color() } else { weak };
                words.text(icon.center(), Align2::CENTER_CENTER, icons::LINK_EXTERNAL, FontId::proportional(TITLE_SIZE), color);
                if open.clicked() {
                    self.events.push(GraphEvent::Open { node: id.clone() });
                }
            }
        }
    }

    fn has_graph_menu(&mut self) -> bool {
        self.editable
    }

    fn graph_menu(&mut self, at: Pos2, ui: &mut Ui) {
        if ui.button(format!("{} Add comment", icons::COMMENT)).clicked() {
            self.requests.push(CommentRequest::New { node: None, at });
            ui.close();
        }
    }

    fn has_node_menu(&mut self, node: usize) -> bool {
        let node = &self.nodes[node];
        self.editable && (is_comment(node) || node.save.is_some())
    }

    fn node_menu(&mut self, node: usize, _at: Pos2, ui: &mut Ui) {
        let (view, pos) = (&self.nodes[node], self.places[node]);
        let mut request = None;
        if let Kind::Comment { id, on } = &view.kind {
            if ui.button("Edit…").clicked() {
                request = Some(CommentRequest::Edit { id: id.clone() });
            }
            if on.is_some() && ui.button("Detach from its box").clicked() {
                request = Some(CommentRequest::Detach { id: id.clone() });
            }
            if ui.button("Delete").clicked() {
                request = Some(CommentRequest::Delete { id: id.clone() });
            }
        } else if let Some(name) = &view.save
            && ui.button(format!("{} Add comment", icons::COMMENT)).clicked()
        {
            request = Some(CommentRequest::New { node: Some(name.clone()), at: pos });
        }
        if let Some(request) = request {
            self.requests.push(request);
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use okami_protocol::material::{InspectedNode, InspectedOutput};

    use super::*;

    fn port(name: &str, ty: &str, source: &str, from: Option<PortSource>) -> InspectedPort {
        InspectedPort { name: name.into(), ty: ty.into(), source: source.into(), from }
    }

    fn out(name: &str, ty: &str) -> InspectedOutput {
        InspectedOutput { name: name.into(), ty: ty.into() }
    }

    fn node(id: &str, op: &str, inputs: Vec<InspectedPort>, outputs: Vec<InspectedOutput>) -> InspectedNode {
        InspectedNode {
            id: id.into(),
            op: op.into(),
            inputs,
            outputs,
            stages: vec!["fragment".into()],
            ..Default::default()
        }
    }

    fn param(name: &str) -> Option<PortSource> {
        Some(PortSource::Parameter { name: name.into(), path: vec![] })
    }

    /// `lit = functions/glow(x: tint)` with outputs y and z; `base = mul(lit.y.rgb, [1.0, 0.5, 0.0])`;
    /// `color = base`, `opacity = uv.x`.
    fn graph() -> InspectedGraph {
        InspectedGraph {
            nodes: vec![
                node(
                    "lit",
                    "functions/glow",
                    vec![port("x", "vec3", "tint", param("tint")), port("k", "f32", "default 2.0", None)],
                    vec![out("y", "vec4"), out("z", "f32")],
                ),
                node(
                    "base",
                    "mul",
                    vec![
                        port(
                            "a",
                            "vec3",
                            "lit.y.rgb",
                            Some(PortSource::Node { node: "lit".into(), output: "y".into(), path: vec!["rgb".into()] }),
                        ),
                        port(
                            "b",
                            "vec3",
                            "[1.0, 0.5, 0.0]",
                            Some(PortSource::Constant {
                                value: InspectedValue { ty: "vec3".into(), values: vec![1.0, 0.5, 0.0] },
                            }),
                        ),
                    ],
                    vec![out("out", "vec3")],
                ),
            ],
            outputs: vec![
                port(
                    "color",
                    "vec3",
                    "base",
                    Some(PortSource::Node { node: "base".into(), output: "out".into(), path: vec![] }),
                ),
                port(
                    "opacity",
                    "f32",
                    "uv.x",
                    Some(PortSource::Stage { name: "uv".into(), path: vec!["x".into()], ty: "vec2".into() }),
                ),
            ],
            layout: Vec::new(),
            comments: Vec::new(),
        }
    }

    /// `functions/glow(x, k)`: `scaled = mul(x, k)`; `y = scaled`, `z = k`.
    fn functions() -> Vec<InspectedFunction> {
        let scaled = node(
            "scaled",
            "mul",
            vec![port("a", "vec3", "x", param("x")), port("b", "f32", "k", param("k"))],
            vec![out("out", "vec4")],
        );
        let output = |name: &str, from| port(name, "", "", from);
        vec![InspectedFunction {
            path: "functions/glow".into(),
            source: None,
            file: None,
            inputs: vec![("x".into(), "vec3".into()), ("k".into(), "f32".into())],
            outputs: vec![("y".into(), "vec4".into()), ("z".into(), "f32".into())],
            graph: Some(InspectedGraph {
                nodes: vec![scaled],
                outputs: vec![
                    output("y", Some(PortSource::Node { node: "scaled".into(), output: "out".into(), path: vec![] })),
                    output("z", param("k")),
                ],
                layout: Vec::new(),
                comments: Vec::new(),
            }),
            code: None,
            variables: Vec::new(),
            error: None,
        }]
    }

    fn params() -> Vec<ParamInfo> {
        vec![ParamInfo {
            name: "tint".into(),
            ty: "vec3".into(),
            value: Some(InspectedValue { ty: "vec3".into(), values: vec![0.2, 0.4, 0.8] }),
            ..Default::default()
        }]
    }

    /// The node with `key`; for a parameter or input (one per reader,
    /// `param:tint@node:lit.x`), its first copy.
    fn at(built: &Built, key: &str) -> usize {
        let copy = |k: &str| k.strip_prefix(key).is_some_and(|r| r.starts_with('@'));
        built.nodes.iter().position(|n| n.key == key || copy(&n.key)).unwrap_or_else(|| panic!("no {key}"))
    }

    #[test]
    fn a_texture_graphs_outputs_are_a_node_each() {
        let params = params();
        let cx = GraphContext { parameters: &params, blocks: Some("bake/"), split_outputs: true, ..Default::default() };
        let built = build(&graph(), &cx, &HashSet::new());
        let at = |key: &str| at(&built, key);
        assert!(!built.nodes.iter().any(|n| n.key == "outputs"), "no one node for them all");
        for (name, k) in [("color", at("outputs:color")), ("opacity", at("outputs:opacity"))] {
            let node = &built.nodes[k];
            assert_eq!((node.name.as_str(), node.inputs.len()), (name, 1));
            assert_eq!(node.save.as_deref(), Some(format!("output:{name}").as_str()), "placed on its own");
            assert_eq!(node.block.as_deref(), Some(format!("bake/output {name}").as_str()), "its bake block");
            assert!(built.wires.iter().any(|&(_, (to, input))| to == k && input == 0), "{name} is wired");
        }
        assert!(built.wires.contains(&((at("node:base"), 0), (at("outputs:color"), 0))));
    }

    /// What a selected node previews: an op (inside an expanded function,
    /// as that call computes it), and a split output alone; not a parameter.
    #[test]
    fn a_node_or_an_output_is_what_selecting_it_previews() {
        let (params, functions) = (params(), functions());
        let cx = GraphContext { parameters: &params, functions: &functions, split_outputs: true, ..Default::default() };
        let built = build(&graph(), &cx, &HashSet::from(["node:lit".to_owned()]));
        let of = |key: &str| preview_of(&built.nodes[at(&built, key)]);
        assert_eq!(of("node:base"), Some(Previewed::Node("base".into())));
        assert_eq!(of("outputs:color"), Some(Previewed::Output("color".into())));
        assert_eq!(of("param:tint"), None);
        assert_eq!(of("node:lit/scaled"), Some(Previewed::Node("lit/scaled".into())), "inside a function: as `lit` computes it");
    }

    #[test]
    fn every_source_is_a_node_and_every_input_a_wire() {
        let params = params();
        let built = build(&graph(), &GraphContext { parameters: &params, ..Default::default() }, &HashSet::new());
        let at = |key: &str| at(&built, key);
        let nodes = &built.nodes;
        // A primitive op: small, its symbol over its name; the rest: the op
        // on top, the name and stage under it.
        let base = &nodes[at("node:base")];
        assert_eq!((base.title.as_str(), base.name.as_str(), base.compact), ("×", "base", true));
        assert_eq!(base.subtitle, "", "a small op's stage is in its tooltip");
        let lit = &nodes[at("node:lit")];
        assert_eq!((lit.title.as_str(), lit.name.as_str(), lit.compact), ("glow", "lit", false));
        assert_eq!(lit.subtitle, "per pixel");
        assert_eq!(nodes[at("param:tint")].name, "tint");
        assert_eq!(nodes[at("input:uv")].name, "", "a stage input's title is its name");
        assert_eq!(nodes[at("outputs")].name, "");
        // A function's outputs, each a pin.
        assert_eq!(nodes[at("node:lit")].outputs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["y", "z"]);
        // The constant, the parameter and the stage input are nodes.
        let constant = &nodes[at("const:node:base.b")];
        assert_eq!((constant.title.as_str(), constant.compact), ("[1.0, 0.5, 0.0]", true));
        assert!(one_line(constant), "its colour and its type");
        assert_eq!(constant.outputs[0].ty, "vec3");
        assert!(matches!(nodes[at("param:tint")].kind, Kind::Parameter(ref p) if p.value.is_some()));
        assert!(one_line(&nodes[at("input:uv")]), "its name and its type");
        assert_eq!(nodes[at("input:uv")].title, "uv");
        assert_eq!(nodes[at("input:uv")].outputs[0].ty, "vec2", "its own type, though it's read as uv.x");
        // A swizzle is a small node: lit.y → rgb → base.a, uv → x → opacity.
        let rgb = at("swizzle:node:lit#0.rgb");
        assert_eq!((nodes[rgb].title.as_str(), nodes[rgb].inputs[0].ty.as_str()), ("rgb", "vec4"));
        assert_eq!(nodes[rgb].outputs[0].ty, "vec3");
        let x = at("swizzle:input:uv@outputs.opacity#0.x");
        // Wires: those, constant → base.b, tint → lit.x, base → color. The
        // default isn't one.
        let wires = &built.wires;
        assert!(wires.contains(&((at("node:lit"), 0), (rgb, 0))));
        assert!(wires.contains(&((rgb, 0), (at("node:base"), 0))));
        assert!(wires.contains(&((at("const:node:base.b"), 0), (at("node:base"), 1))));
        assert!(wires.contains(&((at("param:tint"), 0), (at("node:lit"), 0))));
        assert!(wires.contains(&((at("input:uv"), 0), (x, 0))));
        assert!(wires.contains(&((x, 0), (at("outputs"), 1))));
        assert_eq!(wires.len(), 7);
        assert_eq!(nodes[at("node:base")].inputs[0].note, "");
        assert_eq!(nodes[at("node:lit")].inputs[1].note, "default 2.0");
        // Without the function's graph, it can't expand.
        assert!(matches!(nodes[at("node:lit")].kind, Kind::Op { expandable: false, openable: true, .. }));
    }

    #[test]
    fn a_function_in_code_opens_but_doesnt_expand() {
        let mut functions = functions();
        functions[0].code = Some("fn glow() {}".into());
        let cx = GraphContext { functions: &functions, ..Default::default() };
        // Even if it was expanded while it was a graph.
        let built = build(&graph(), &cx, &HashSet::from(["node:lit".to_owned()]));
        let lit = &built.nodes[at(&built, "node:lit")];
        assert!(matches!(lit.kind, Kind::Op { expandable: false, openable: true, .. }));
    }

    #[test]
    fn a_built_in_op_opens_if_its_code_is_there() {
        let mut functions = functions();
        functions[0].path = "mul".into();
        functions[0].code = Some("fn mul() {}".into());
        let cx = GraphContext { functions: &functions, ..Default::default() };
        let built = build(&graph(), &cx, &HashSet::new());
        let base = &built.nodes[at(&built, "node:base")];
        assert!(matches!(base.kind, Kind::Op { expandable: false, openable: true, code: true, .. }));
        let built = build(&graph(), &GraphContext::default(), &HashSet::new());
        let base = &built.nodes[at(&built, "node:base")];
        assert!(matches!(base.kind, Kind::Op { openable: false, code: false, .. }));
    }

    #[test]
    fn an_expanded_function_is_wired_straight_through() {
        let functions = functions();
        let cx = GraphContext { functions: &functions, ..Default::default() };
        let collapsed = build(&graph(), &cx, &HashSet::new());
        assert!(matches!(collapsed.nodes[at(&collapsed, "node:lit")].kind, Kind::Op { expandable: true, .. }));

        let built = build(&graph(), &cx, &HashSet::from(["node:lit".to_owned()]));
        let at = |key: &str| at(&built, key);
        assert!(built.nodes.iter().all(|n| n.key != "node:lit"), "the call is its inside now");
        assert_eq!(built.groups.len(), 1);
        assert_eq!((built.groups[0].title.as_str(), built.groups[0].open.as_deref()), ("glow", Some("lit")));
        let scaled = at("node:lit/scaled");
        assert_eq!(built.nodes[scaled].scope, built.groups[0].scope);
        // x ← tint (what the call got); k ← its default, a node; scaled → y → base.a.
        assert!(built.wires.contains(&((at("param:tint"), 0), (scaled, 0))));
        let default = at("default:node:lit.k");
        assert_eq!(built.nodes[default].subtitle, "k = 2.0");
        assert!(built.wires.contains(&((default, 0), (scaled, 1))));
        let rgb = at("swizzle:node:lit/scaled#0.rgb");
        assert!(built.wires.contains(&((scaled, 0), (rgb, 0))), "lit.y.rgb: the inside's y, then rgb");
        assert!(built.wires.contains(&((rgb, 0), (at("node:base"), 0))));
        assert_eq!(built.member_in(0, scaled), Some(Member::Group(0)));

        // Laid out as a box: its nodes inside it, between what feeds it and what reads it.
        let place = layout(&built);
        assert!(place[at("param:tint")].x < place[scaled].x);
        assert!(place[scaled].x < place[at("node:base")].x);
    }

    #[test]
    fn each_node_knows_its_block_path() {
        let functions = functions();
        let params = [ParamInfo { name: "tint".into(), ty: "vec3".into(), ..ParamInfo::default() }];
        let cx = GraphContext { functions: &functions, parameters: &params, blocks: Some(""), ..Default::default() };
        let built = build(&graph(), &cx, &HashSet::from(["node:lit".to_owned()]));
        let block = |key: &str| built.nodes[at(&built, key)].block.clone();
        assert_eq!(block("node:base").as_deref(), Some("base"));
        assert_eq!(block("node:lit/scaled").as_deref(), Some("lit/scaled"), "inside the call's composite");
        assert_eq!(block("param:tint").as_deref(), Some("tint"));
        assert_eq!(block("input:uv").as_deref(), Some("uv"));
        assert_eq!(block("outputs").as_deref(), Some("output"));
        assert_eq!(block("const:node:base.b"), None, "a constant's block isn't named by the view");
        // Without blocks, none.
        let bare = build(&graph(), &GraphContext::default(), &HashSet::new());
        assert!(bare.nodes.iter().all(|n| n.block.is_none()));

        // In a body: its nodes under its for_each's, item and acc from the
        // head, what's around it in the graph around, acc into the tail.
        let outer = Some(PortSource::Outer { node: "normal".into(), path: vec![] });
        let item = Some(PortSource::Stage { name: "item".into(), path: vec![], ty: String::new() });
        let body = InspectedGraph {
            nodes: vec![node(
                "next",
                "dot",
                vec![port("a", "vec3", "normal", outer), port("b", "vec3", "item", item)],
                vec![out("out", "f32")],
            )],
            outputs: vec![port("acc", "f32", "next", Some(PortSource::Node { node: "next".into(), output: "out".into(), path: vec![] }))],
            layout: Vec::new(),
            comments: Vec::new(),
        };
        let cx = GraphContext { blocks: Some("light/"), ..Default::default() };
        let built = build(&body, &cx, &HashSet::new());
        let block = |key: &str| built.nodes[at(&built, key)].block.clone();
        assert_eq!(block("node:next").as_deref(), Some("light/next"));
        assert_eq!(block("input:normal@node:next.a").as_deref(), Some("normal"));
        assert_eq!(block("input:item@node:next.b").as_deref(), Some("light/for each"));
        assert_eq!(block("outputs").as_deref(), Some("light/next run"));
    }

    #[test]
    fn what_a_body_reads_around_it_is_wired_into_its_node() {
        let outer = |node: &str| Some(PortSource::Outer { node: node.into(), path: vec![] });
        let body = InspectedGraph {
            nodes: vec![node(
                "diffuse",
                "dot",
                vec![port("a", "vec3", "normal", outer("normal"))],
                vec![out("out", "f32")],
            )],
            outputs: vec![port("acc", "vec3", "diffuse", None)],
            layout: Vec::new(),
            comments: Vec::new(),
        };
        let graph = InspectedGraph {
            nodes: vec![
                node("normal", "normalize", vec![port("x", "vec3", "world_normal", None)], vec![out("out", "vec3")]),
                InspectedNode {
                    body: Some(Box::new(body)),
                    ..node("light", "for_each", vec![port("over", "lights", "lights", None)], vec![out("out", "vec3")])
                },
            ],
            outputs: vec![],
            layout: Vec::new(),
            comments: Vec::new(),
        };
        let built = build(&graph, &GraphContext::default(), &HashSet::new());
        let light = at(&built, "node:light");
        let names: Vec<&str> = built.nodes[light].inputs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["over", "normal"]);
        assert_eq!(built.nodes[light].inputs[1].ty, "vec3");
        assert!(built.wires.contains(&((at(&built, "node:normal"), 0), (light, 1))), "{:?}", built.wires);
    }

    #[test]
    fn sources_sit_left_of_what_reads_them_and_outputs_last() {
        let built = build(&graph(), &GraphContext::default(), &HashSet::new());
        let at = |key: &str| at(&built, key);
        let place = layout(&built);
        assert!(place[at("param:tint")].x < place[at("node:lit")].x);
        assert!(place[at("node:lit")].x < place[at("node:base")].x);
        let rgb = at("swizzle:node:lit#0.rgb");
        assert!(place[at("node:lit")].x < place[rgb].x && place[rgb].x < place[at("node:base")].x);
        // In one column, against its right (next to what they feed).
        let right = |k: usize| place[k].x + estimated_size(&built.nodes[k]).x;
        assert_eq!(right(at("const:node:base.b")), right(rgb), "just left of base");
        assert!(place[at("outputs")].x > place[at("node:base")].x);
    }

    #[test]
    fn laid_out_backwards_from_the_output() {
        let from = |node: &str| Some(PortSource::Node { node: node.into(), output: "out".into(), path: vec![] });
        let graph = InspectedGraph {
            nodes: vec![
                node("early", "normalize", vec![port("x", "vec3", "tint", param("tint"))], vec![out("out", "vec3")]),
                node("mid", "saturate", vec![port("x", "vec3", "early", from("early"))], vec![out("out", "vec3")]),
                node("late", "abs", vec![port("x", "vec3", "tint", param("tint"))], vec![out("out", "vec3")]),
            ],
            outputs: vec![port("color", "vec3", "mid", from("mid")), port("emissive", "vec3", "late", from("late"))],
            layout: Vec::new(),
            comments: Vec::new(),
        };
        let built = build(&graph, &GraphContext::default(), &HashSet::new());
        let at = |key: &str| at(&built, key);
        let place = layout(&built);
        // `late` reads only a parameter, but the output reads it: it sits
        // beside `mid`, just left of the output, not at the start.
        let right = |key: &str| place[at(key)].x + estimated_size(&built.nodes[at(key)]).x;
        assert_eq!(right("node:late"), right("node:mid"), "one column, against its right");
        assert!(place[at("node:early")].x < place[at("node:mid")].x);
        assert!(place[at("node:mid")].x < place[at("outputs")].x);
        // The parameter is left of the first member reading it.
        assert!(place[at("param:tint")].x < place[at("node:early")].x);
        // Its wire nearly flat: its output near `mid`'s input (it shares
        // its column with `tint`'s copy for `late`, so the two make room).
        let pin = |key: &str| {
            place[at(key)].y + pin_offset(&built.nodes[at(key)], estimated_size(&built.nodes[at(key)]), 0, 1)
        };
        assert!((pin("node:early") - pin("node:mid")).abs() < GAP, "{} {}", pin("node:early"), pin("node:mid"));
    }

    #[test]
    fn a_parameter_is_drawn_once_per_reader() {
        let graph = InspectedGraph {
            nodes: vec![
                node("a", "normalize", vec![port("x", "vec3", "tint", param("tint"))], vec![out("out", "vec3")]),
                node("b", "abs", vec![port("x", "vec3", "tint", param("tint"))], vec![out("out", "vec3")]),
            ],
            outputs: vec![port("color", "vec3", "tint", param("tint"))],
            layout: vec![("tint@b.x".into(), [7.0, 8.0])],
            comments: vec![InspectedComment { id: "why".into(), text: "why".into(), node: Some("tint".into()) }],
        };
        let built = build(&graph, &GraphContext::default(), &HashSet::new());
        let copies: Vec<usize> =
            (0..built.nodes.len()).filter(|&k| matches!(built.nodes[k].kind, Kind::Parameter(_))).collect();
        assert_eq!(copies.len(), 3, "a tree: one copy per input reading it");
        for (copy, reader) in copies.iter().zip(["node:a", "node:b", "outputs"]) {
            assert!(built.wires.iter().any(|&(f, (t, _))| f.0 == *copy && built.nodes[t].key == reader));
            assert_eq!(built.wires.iter().filter(|w| w.0.0 == *copy).count(), 1, "and only it");
        }
        let saves: Vec<_> = copies.iter().map(|&k| built.nodes[k].save.clone().unwrap()).collect();
        assert_eq!(saves, ["tint@a.x", "tint@b.x", "tint@output.color"]);
        assert_eq!(built.nodes[copies[1]].position, Some(pos2(7.0, 8.0)), "each copy keeps its own place");
        // Saved as one `tint` (before copies): the first copy goes there.
        let old = InspectedGraph { layout: vec![("tint".into(), [1.0, 2.0])], ..graph.clone() };
        let built_old = build(&old, &GraphContext::default(), &HashSet::new());
        let placed: Vec<_> = built_old.nodes.iter().filter_map(|n| n.position).collect();
        assert_eq!(placed, [pos2(1.0, 2.0)], "only the first");
        // A comment on `tint` goes on its first copy.
        let place = layout(&built);
        let comment = at(&built, "comment:why");
        assert!(matches!(built.nodes[comment].kind, Kind::Comment { on: Some(_), .. }));
        assert!(place[comment].y < place[copies[0]].y && (place[comment].x - place[copies[0]].x).abs() < 1.0);
    }

    #[test]
    fn forgetting_moves_puts_boxes_where_the_layout_says() {
        let placed = InspectedGraph { layout: vec![("base".into(), [900.0, 900.0])], ..graph() };
        let mut view = MaterialGraphView::new();
        view.set_graph("m", &placed, &GraphContext::default());
        let k = view.nodes.iter().position(|n| n.key == "node:base").unwrap();
        view.places[k] = pos2(-500.0, -500.0);
        // Given again, a moved box stays where it was put…
        view.set_graph("m", &placed, &GraphContext::default());
        assert_eq!(view.node("node:base").unwrap().1, pos2(-500.0, -500.0));
        // …unless the moves are forgotten (an undo): where `[layout]` says.
        view.forget_moves();
        view.set_graph("m", &placed, &GraphContext::default());
        assert_eq!(view.node("node:base").unwrap().1, pos2(900.0, 900.0));
    }

    #[test]
    fn resetting_the_layout_forgets_saved_and_moved_places() {
        // Places both ways an inspection gives them: in `[layout]`, and on
        // a node (`position`), which a reset must forget too, else that node
        // stays until the file is inspected again (it moved a second later).
        let mut placed = InspectedGraph { layout: vec![("base".into(), [900.0, 900.0])], ..graph() };
        placed.nodes.iter_mut().find(|n| n.id == "lit").unwrap().position = Some([700.0, 700.0]);
        let mut view = MaterialGraphView::new();
        view.set_graph("m", &placed, &GraphContext::default());
        let ctx = egui::Context::default();
        frame(&ctx, &mut view);
        assert_eq!(view.node("node:base").unwrap().1, pos2(900.0, 900.0));
        assert_eq!(view.node("node:lit").unwrap().1, pos2(700.0, 700.0));
        view.reset_layout();
        // Laid out as it would be from scratch, by the sizes as drawn.
        let built = build(&graph(), &GraphContext::default(), &HashSet::new());
        let fresh = layout_sized(&built, &view.sizes_of(&built));
        for key in ["node:base", "node:lit"] {
            assert_eq!(view.node(key).unwrap().1, fresh[at(&built, key)], "{key} laid out again");
        }
        frame(&ctx, &mut view);
        assert_eq!(view.take_events(), [], "not a move to save");
        // A new inspection of the same graph keeps it so.
        view.set_graph("m", &graph(), &GraphContext::default());
        assert_eq!(view.node("node:base").unwrap().1, fresh[at(&built, "node:base")]);
    }

    /// What's drawn where, as laid out: each box, the name over it, each
    /// comment; the pairs that overlap.
    fn overlaps(built: &Built, place: &[Pos2]) -> Vec<(String, String)> {
        let mut drawn: Vec<(String, Rect)> = Vec::new();
        for (k, node) in built.nodes.iter().enumerate() {
            let size = estimated_size(node);
            if is_comment(node) {
                drawn.push((node.key.clone(), Rect::from_min_size(place[k], size)));
                continue;
            }
            let room = name_room(node);
            let own = Rect::from_min_size(place[k], size - vec2(0.0, room));
            drawn.push((node.key.clone(), own));
            if room > 0.0 {
                let wide = text_width(&node.name, NAME_SIZE);
                let name = Rect::from_center_size(own.center_top() - vec2(0.0, room / 2.0), vec2(wide, room));
                drawn.push((format!("{} (name)", node.key), name));
            }
        }
        let mut found = Vec::new();
        for (a, (ka, ra)) in drawn.iter().enumerate() {
            for (kb, rb) in &drawn[a + 1..] {
                if ra.shrink(0.5).intersects(rb.shrink(0.5)) {
                    found.push((ka.clone(), kb.clone()));
                }
            }
        }
        found
    }

    #[test]
    fn nothing_laid_out_overlaps_names_and_comments_included() {
        let from = |node: &str| Some(PortSource::Node { node: node.into(), output: "out".into(), path: vec![] });
        let constant =
            |v: f32| Some(PortSource::Constant { value: InspectedValue { ty: "f32".into(), values: vec![v] } });
        let named = |id: &str, op: &str, inputs| node(id, op, inputs, vec![out("out", "f32")]);
        let two =
            |a: Option<PortSource>, b: Option<PortSource>| vec![port("a", "f32", "a", a), port("b", "f32", "b", b)];
        // Named nodes stacked in one column, each read by the next column,
        // and comments (one long, two on one box) above them.
        let graph = InspectedGraph {
            nodes: vec![
                named("bands", "add", two(constant(0.8), param("k"))),
                named("diffuse", "add", two(constant(0.2), param("k"))),
                named("rim", "pow", two(param("k"), constant(3.0))),
                named("lit", "mul", two(from("bands"), from("diffuse"))),
                named("glow", "mul", two(from("rim"), from("lit"))),
            ],
            outputs: vec![port("color", "f32", "glow", from("glow"))],
            layout: Vec::new(),
            comments: vec![
                InspectedComment {
                    id: "long".into(),
                    text: "A rim of the draw's colour where the surface turns away, much wider than the box".into(),
                    node: Some("diffuse".into()),
                },
                InspectedComment {
                    id: "one".into(),
                    text: "Stripes along the length.".into(),
                    node: Some("rim".into()),
                },
                InspectedComment { id: "two".into(), text: "And another.".into(), node: Some("rim".into()) },
                InspectedComment { id: "free".into(), text: "What it is.".into(), node: None },
            ],
        };
        let built = build(&graph, &GraphContext::default(), &HashSet::new());
        let place = layout(&built);
        assert_eq!(overlaps(&built, &place), Vec::<(String, String)>::new());
        // The two on `rim` stack, the first lowest, both above its name.
        let (one, two, rim) = (at(&built, "comment:one"), at(&built, "comment:two"), at(&built, "node:rim"));
        assert!(place[two].y < place[one].y && place[one].y < place[rim].y - name_room(&built.nodes[rim]));
    }

    /// Pairs of wires between the same two columns that swap
    /// order: crossings that a different order could avoid.
    fn crossings(built: &Built, place: &[Pos2]) -> Vec<(String, String)> {
        let pin = |node: usize, row: usize, output: bool| {
            let view = &built.nodes[node];
            let count = if output { view.outputs.len() } else { view.inputs.len() };
            place[node].y + pin_offset(view, estimated_size(view), row, count)
        };
        let wires: Vec<(f32, f32, f32, f32, String)> = built
            .wires
            .iter()
            .filter(|((a, _), (b, _))| built.nodes[*a].scope == 0 && built.nodes[*b].scope == 0)
            .map(|&((a, o), (b, i))| {
                let name = format!("{}->{}.{i}", built.nodes[a].key, built.nodes[b].key);
                // Columns by their right edge, which their members share.
                let right = |k: usize| place[k].x + estimated_size(&built.nodes[k]).x;
                (right(a), pin(a, o, true), right(b), pin(b, i, false), name)
            })
            .collect();
        let mut found = Vec::new();
        for (k, w) in wires.iter().enumerate() {
            for v in &wires[k + 1..] {
                let same = (w.0 - v.0).abs() < 1.0 && (w.2 - v.2).abs() < 1.0;
                if same && (w.1 - v.1) * (w.3 - v.3) < -1.0 {
                    found.push((w.4.clone(), v.4.clone()));
                }
            }
        }
        found
    }

    #[test]
    fn two_feeding_one_node_go_in_the_order_of_its_inputs() {
        // `lambert`'s end: `mul(a = base_color, b = light)`, `light` a tall
        // box (a `for_each`), `base_color` small; `light` comes first.
        let from = |node: &str| Some(PortSource::Node { node: node.into(), output: "out".into(), path: vec![] });
        let stage = |name: &str| Some(PortSource::Stage { name: name.into(), path: vec![], ty: "lights".into() });
        let init = Some(PortSource::Constant { value: InspectedValue { ty: "vec3".into(), values: vec![0.0; 3] } });
        let graph = InspectedGraph {
            nodes: vec![
                node(
                    "light",
                    "for_each",
                    vec![port("init", "vec3", "[0, 0, 0]", init), port("over", "lights", "lights", stage("lights"))],
                    vec![out("out", "vec3")],
                ),
                node(
                    "lit",
                    "mul",
                    vec![
                        port("a", "vec3", "base_color", param("base_color")),
                        port("b", "vec3", "light", from("light")),
                    ],
                    vec![out("out", "vec3")],
                ),
            ],
            outputs: vec![port("color", "vec3", "lit", from("lit"))],
            layout: Vec::new(),
            comments: Vec::new(),
        };
        let built = build(&graph, &GraphContext::default(), &HashSet::new());
        let place = layout(&built);
        assert_eq!(crossings(&built, &place), Vec::<(String, String)>::new());
        assert!(place[at(&built, "param:base_color")].y < place[at(&built, "node:light")].y);
        assert_eq!(overlaps(&built, &place), Vec::<(String, String)>::new());
    }

    #[test]
    fn a_crowded_column_spreads_around_where_it_wants_to_be() {
        // Room: all where they want.
        assert_eq!(settle(&[0.0, 100.0, 300.0], &[50.0, 50.0, 50.0]), [0.0, 100.0, 300.0]);
        // Three wanting one place: spread around it, not all pushed under.
        assert_eq!(settle(&[100.0, 100.0, 100.0], &[50.0, 50.0, 50.0]), [50.0, 100.0, 150.0]);
        // A tall one first doesn't push the rest away from where they want.
        let at = settle(&[0.0, 10.0, 200.0], &[300.0, 20.0, 20.0]);
        assert!(at[1] >= at[0] + 300.0 && at[2] >= at[1] + 20.0);
        assert!(at[0] < 0.0, "the tall one moves up some: {at:?}");
    }

    #[test]
    fn laid_out_again_by_the_sizes_drawn() {
        // The sky's middle: `horizon` and `zenith` into two `mix`es, a
        // comment on one. In the extension a parameter's box (its value in
        // monospace) draws far wider than estimated; the test fonts don't,
        // so it's drawn here wider still: 400.
        let value = |v: [f32; 3]| Some(InspectedValue { ty: "vec3".into(), values: v.to_vec() });
        let param =
            |name: &str, v| ParamInfo { name: name.into(), ty: "vec3".into(), value: value(v), ..Default::default() };
        let params = [param("horizon", [0.3, 0.45, 0.55]), param("zenith", [0.04, 0.08, 0.2])];
        let from = |node: &str| Some(PortSource::Node { node: node.into(), output: "out".into(), path: vec![] });
        let f32_in = |name: &str| {
            port(name, "f32", "t", Some(PortSource::Stage { name: "t".into(), path: vec![], ty: "f32".into() }))
        };
        let mix = |id: &str, b: &str| {
            node(
                id,
                "mix",
                vec![
                    port("a", "vec3", "horizon", super::tests::param("horizon")),
                    port("b", "vec3", b, super::tests::param(b)),
                    f32_in("t"),
                ],
                vec![out("out", "vec3")],
            )
        };
        let graph = InspectedGraph {
            nodes: vec![
                mix("below", "horizon"),
                mix("above", "zenith"),
                node(
                    "base",
                    "select",
                    vec![port("then", "vec3", "below", from("below")), port("else", "vec3", "above", from("above"))],
                    vec![out("out", "vec3")],
                ),
            ],
            outputs: vec![port("color", "vec3", "base", from("base"))],
            layout: Vec::new(),
            comments: vec![InspectedComment {
                id: "ground".into(),
                text: "Below the horizon: fading to a darker ground.".into(),
                node: Some("below".into()),
            }],
        };
        let cx = GraphContext { parameters: &params, ..Default::default() };
        let mut view = MaterialGraphView::new();
        view.set_graph("sky", &graph, &cx);
        let ctx = egui::Context::default();
        frame(&ctx, &mut view);
        let ids: Vec<(usize, bool)> =
            view.nodes.iter().enumerate().map(|(k, n)| (k, matches!(n.kind, Kind::Parameter(_)))).collect();
        let wide = |view: &mut MaterialGraphView| {
            for &(id, param) in &ids {
                if param {
                    let rect = view.rects[&id];
                    view.rects.insert(id, Rect::from_min_size(rect.min, vec2(400.0, rect.height())));
                }
            }
        };
        wide(&mut view);
        view.as_drawn = false;
        view.lay_out_as_drawn(&ctx);
        // Drawn again (still that wide): comments follow their boxes.
        for _ in 0..2 {
            frame(&ctx, &mut view);
            wide(&mut view);
        }
        // What's drawn: each box (as drawn), the name over it.
        let mut drawn: Vec<(String, Rect)> = Vec::new();
        for (id, node) in view.nodes.iter().enumerate() {
            let pos = view.places[id];
            let rect = Rect::from_min_size(pos, view.rects[&id].size());
            drawn.push((node.key.clone(), rect));
            if !node.name.is_empty() {
                let room = name_room(node);
                let name = Rect::from_center_size(rect.center_top() - vec2(0.0, room / 2.0), vec2(1.0, room));
                drawn.push((format!("{} (name)", node.key), name));
            }
        }
        let mut found = Vec::new();
        for (k, (a, ra)) in drawn.iter().enumerate() {
            for (b, rb) in &drawn[k + 1..] {
                if ra.shrink(0.5).intersects(rb.shrink(0.5)) {
                    found.push((a.clone(), b.clone()));
                }
            }
        }
        assert_eq!(found, Vec::<(String, String)>::new());
        frame(&ctx, &mut view);
        assert!(view.take_events().is_empty(), "laying out again isn't a move to save");
    }

    #[test]
    fn values_colours_and_types() {
        let v = |ty: &str, values: &[f32]| InspectedValue { ty: ty.into(), values: values.to_vec() };
        assert_eq!(value_text(&v("f32", &[0.5])), "0.5");
        assert_eq!(value_text(&v("f32", &[2.0])), "2.0");
        assert_eq!(value_text(&v("bool", &[1.0])), "true");
        assert_eq!(swatch(&v("vec3", &[1.0, 0.0, 0.0])), Some(Color32::from_rgb(255, 0, 0)));
        assert_eq!(swatch(&v("vec2", &[1.0, 0.0])), None);
        assert_eq!(swatch(&v("f32", &[0.5])), Some(egui::Rgba::from_gray(0.5).into()), "0..1: a grey");
        assert_eq!(swatch(&v("f32", &[2.5])), None, "outside 0..1: its number");
        assert_ne!(type_color("vec3"), type_color("f32"));
        assert_eq!(short_op("engine:functions/lambert"), "lambert");
    }

    #[test]
    fn errors_mark_nodes_and_inputs() {
        let errors = [
            InspectionError { node: Some("base".into()), input: Some("b".into()), message: "wrong".into() },
            InspectionError { node: Some("lit".into()), input: None, message: "broken".into() },
        ];
        let built = build(&graph(), &GraphContext { errors: &errors, ..Default::default() }, &HashSet::new());
        let base = &built.nodes[at(&built, "node:base")];
        assert_eq!(base.inputs[1].error.as_deref(), Some("wrong"));
        assert_eq!(built.nodes[at(&built, "node:lit")].errors, ["broken"]);
    }

    fn frame(ctx: &egui::Context, view: &mut MaterialGraphView) {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| view.show(ui, &mut NoTextures));
        output.textures_delta.clear();
    }

    #[test]
    fn draws_headless_and_keeps_moved_nodes() {
        let (params, functions) = (params(), functions());
        let cx = GraphContext { parameters: &params, functions: &functions, ..Default::default() };
        let mut view = MaterialGraphView::new();
        view.set_graph("m", &graph(), &cx);
        let ctx = egui::Context::default();
        frame(&ctx, &mut view);
        frame(&ctx, &mut view);
        // Move a node, update the same graph: it stays; another graph: laid out again.
        let k = view.nodes.iter().position(|n| n.key == "node:base").unwrap();
        view.places[k] = pos2(999.0, 999.0);
        view.set_graph("m", &graph(), &cx);
        assert_eq!(view.node("node:base").unwrap().1, pos2(999.0, 999.0));

        // Expanding keeps it too, and draws the frame.
        view.toggle("node:lit");
        assert!(view.node("node:lit/scaled").is_some());
        assert_eq!(view.node("node:base").unwrap().1, pos2(999.0, 999.0));
        frame(&ctx, &mut view);
        frame(&ctx, &mut view);
        assert!(view.group_rects()[0].is_some(), "the frame goes around what was drawn");
        view.set_graph("m", &graph(), &cx);
        assert!(view.node("node:lit/scaled").is_some(), "still expanded after an update");
        view.toggle("node:lit");
        assert!(view.node("node:lit").is_some());

        view.set_graph("other", &graph(), &cx);
        assert_ne!(view.node("node:base").unwrap().1, pos2(999.0, 999.0));
    }

    #[test]
    fn every_stage_input_has_an_icon_of_its_own() {
        let inputs = [
            "uv",
            "screen_uv",
            "position",
            "world_position",
            "normal",
            "world_normal",
            "world_tangent",
            "world_bitangent",
            "view_dir",
            "camera_position",
            "vertex_color",
            "time",
            "delta_time",
            "lights",
            "sky_dir",
            "front_facing",
            "text_coverage",
            "glyph_index",
            "item",
            "var0",
        ];
        for name in inputs {
            let icon = stage_icon_name(name);
            assert!(icons::by_name(icon).is_some(), "{name}: no icon named {icon:?}");
        }
        let params = params();
        let built = build(&graph(), &GraphContext { parameters: &params, ..Default::default() }, &HashSet::new());
        assert_eq!(built.nodes[at(&built, "input:uv")].icon, stage_icon("uv"));
        assert_ne!(stage_icon("uv"), icons::SIGN_IN);
    }

    #[test]
    fn compiled_numbers_and_slot_fields_stay_in_tooltips() {
        let slots = vec![ParamInfo {
            name: "tint".into(),
            label: "base_color".into(),
            kind: "slot".into(),
            ..params().remove(0)
        }];
        let built = build(
            &graph(),
            &GraphContext { parameters: &slots, numbered: true, ..Default::default() },
            &HashSet::new(),
        );
        let slot = &built.nodes[at(&built, "param:tint")];
        assert_eq!((slot.name.as_str(), slot.title.as_str()), ("base_color", "slot"));
        assert!(slot.tip.contains("(the shader's tint)"), "{}", slot.tip);
        let lit = &built.nodes[at(&built, "node:lit")];
        assert_eq!(lit.name, "", "a compiled value's number isn't a name");
        assert!(lit.tip.contains("(value lit)"), "{}", lit.tip);
        assert_eq!(compact_title("neg").as_deref(), Some("neg"), "by name, as dot and max");
        assert!(!is_symbol("neg"));
    }

    #[test]
    fn a_functions_input_is_one_line_a_materials_parameter_a_box() {
        let input = vec![ParamInfo { kind: "input".into(), ..params().remove(0) }];
        let built = build(&graph(), &GraphContext { parameters: &input, ..Default::default() }, &HashSet::new());
        let tint = &built.nodes[at(&built, "param:tint")];
        assert!(one_line(tint));
        assert_eq!((tint.title.as_str(), tint.name.as_str(), tint.icon), ("tint", "", icons::SIGN_IN));
        assert!(tint.tip.contains("default [0.2, 0.4, 0.8]"), "{}", tint.tip);

        let params = params();
        let built = build(&graph(), &GraphContext { parameters: &params, ..Default::default() }, &HashSet::new());
        let tint = &built.nodes[at(&built, "param:tint")];
        assert!(!one_line(tint));
        assert_eq!(tint.name, "tint");
    }

    #[test]
    fn comments_sit_on_their_box_or_float() {
        let comment = |id: &str, node: Option<&str>| InspectedComment {
            id: id.into(),
            text: format!("about {id}"),
            node: node.map(Into::into),
        };
        let graph = InspectedGraph {
            comments: vec![
                comment("why", Some("base")),
                comment("free", None),
                comment("placed", None),
                comment("lost", Some("gone")),
            ],
            layout: vec![("#placed".into(), [-50.0, -60.0])],
            ..graph()
        };
        let params = params();
        let built = build(&graph, &GraphContext { parameters: &params, ..Default::default() }, &HashSet::new());
        let why = &built.nodes[at(&built, "comment:why")];
        assert_eq!(why.kind, Kind::Comment { id: "why".into(), on: Some("base".into()) });
        assert_eq!(why.save, None, "it goes where its box goes");
        assert_eq!(built.nodes[at(&built, "comment:free")].save.as_deref(), Some("#free"));
        assert!(
            matches!(&built.nodes[at(&built, "comment:lost")].kind, Kind::Comment { on: None, .. }),
            "on a box not shown: free"
        );
        let placed = layout(&built);
        let (base, why_at) = (placed[at(&built, "node:base")], placed[at(&built, "comment:why")]);
        // Above it, starting where it does, or ending there if wider.
        let ends = |k: usize, at: Pos2| at.x + estimated_size(&built.nodes[k]).x;
        let (why, base_k) = (at(&built, "comment:why"), at(&built, "node:base"));
        let lined_up = why_at.x == base.x || (ends(why, why_at) - ends(base_k, base)).abs() < 0.5;
        assert!(why_at.y < base.y && lined_up, "above its box: {why_at:?} {base:?}");
        assert_eq!(placed[at(&built, "comment:placed")], pos2(-50.0, -60.0));
        let lowest =
            (0..built.nodes.len()).filter(|&k| !is_comment(&built.nodes[k])).map(|k| placed[k].y).fold(0.0, f32::max);
        assert!(placed[at(&built, "comment:free")].y > lowest, "unplaced: under the graph");
    }

    #[test]
    fn comments_are_added_changed_and_removed_here_and_reported() {
        let params = params();
        let cx = GraphContext { parameters: &params, editable: true, ..Default::default() };
        let mut view = MaterialGraphView::new();
        view.set_graph("m", &graph(), &cx);
        assert_eq!(view.new_comment_id("How many ridges, across u?"), "how_many_ridges");
        assert_eq!(view.new_comment_id("3 lights"), "note_3_lights");
        view.set_comment("how_many".into(), "Count".into(), Some("base".into()), Some(pos2(1.0, 2.0)));
        assert!(view.node("comment:how_many").is_some(), "shown at once");
        assert_eq!(view.new_comment_id("How many"), "how_many_2");
        view.comment_request(CommentRequest::Detach { id: "how_many".into() });
        view.comment_request(CommentRequest::Delete { id: "how_many".into() });
        assert!(view.node("comment:how_many").is_none());
        let events = view.take_events();
        assert_eq!(
            events[0],
            GraphEvent::SetComment { id: "how_many".into(), text: "Count".into(), node: Some("base".into()), at: None }
        );
        assert!(
            matches!(&events[1], GraphEvent::SetComment { node: None, at: Some(_), .. }),
            "detached: free where it was"
        );
        assert_eq!(events[2], GraphEvent::RemoveComment { id: "how_many".into() });

        // Drawn with the window open, and with a comment on a box.
        view.set_comment(
            "why".into(),
            "A long note that wraps over more than one line, as notes do".into(),
            Some("base".into()),
            None,
        );
        view.editing = Some(CommentEditor { id: None, text: String::new(), node: None, at: Some(pos2(0.0, 0.0)) });
        let ctx = egui::Context::default();
        frame(&ctx, &mut view);
        frame(&ctx, &mut view);
        assert!(view.editing.is_some(), "open until saved or cancelled");
        let (_, at) = view.node("comment:why").unwrap();
        let base = view.node("node:base").unwrap().1;
        assert!(at.y < base.y, "kept above its box: {at:?} {base:?}");
    }

    #[test]
    fn the_layout_names_and_places_what_the_file_can_name() {
        let params = params();
        let placed_graph = InspectedGraph {
            layout: vec![("base.b".into(), [-200.0, 300.0]), ("uv@output.opacity.x".into(), [5.0, 6.0])],
            ..graph()
        };
        let built = build(&placed_graph, &GraphContext { parameters: &params, ..Default::default() }, &HashSet::new());
        let save = |key: &str| built.nodes[at(&built, key)].save.clone();
        assert_eq!(save("node:base").as_deref(), Some("base"));
        assert_eq!(save("outputs").as_deref(), Some("output"));
        assert_eq!(save("const:node:base.b").as_deref(), Some("base.b"));
        assert_eq!(save("param:tint").as_deref(), Some("tint@lit.x"), "one per reader");
        assert_eq!(save("input:uv").as_deref(), Some("uv@output.opacity"));
        // A swizzle by its source and part; of a node with more outputs, by
        // the output too. Titled by colour channel (`x` is `r`).
        assert_eq!(save("swizzle:input:uv@outputs.opacity#0.x").as_deref(), Some("uv@output.opacity.x"));
        assert_eq!(built.nodes[at(&built, "swizzle:input:uv@outputs.opacity#0.x")].title, "r");
        assert_eq!(save("swizzle:node:lit#0.rgb").as_deref(), Some("lit.y.rgb"));
        // `[layout]` places them.
        let placed = layout(&built);
        assert_eq!(placed[at(&built, "const:node:base.b")], pos2(-200.0, 300.0));
        assert_eq!(placed[at(&built, "swizzle:input:uv@outputs.opacity#0.x")], pos2(5.0, 6.0));

        // Inside an expanded function, and its defaults: not the file's.
        let functions = functions();
        let cx = GraphContext { functions: &functions, ..Default::default() };
        let built = build(&graph(), &cx, &HashSet::from(["node:lit".to_owned()]));
        assert_eq!(built.nodes[at(&built, "node:lit/scaled")].save, None);
        assert_eq!(built.nodes[at(&built, "default:node:lit.k")].save, None);
    }

    #[test]
    fn a_node_dragged_with_the_mouse_is_reported_moved_once_let_go() {
        let params = params();
        let cx = GraphContext { parameters: &params, ..Default::default() };
        let mut view = MaterialGraphView::new();
        view.set_graph("m", &graph(), &cx);
        let ctx = egui::Context::default();
        let run = |view: &mut MaterialGraphView, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| view.show(ui, &mut NoTextures));
            output.textures_delta.clear();
        };
        for _ in 0..4 {
            run(&mut view, Vec::new());
        }
        view.take_events();
        let k = view.nodes.iter().position(|n| n.key == "node:base").unwrap();
        let before = view.places[k];
        // Its box's middle, on screen (clear of its title's buttons).
        let grab = view.to_global * view.rects[&k].center_bottom() - vec2(0.0, 4.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(&mut view, vec![egui::Event::PointerMoved(grab)]);
        run(&mut view, vec![button(grab, true)]);
        for step in 1..=5 {
            run(&mut view, vec![egui::Event::PointerMoved(grab + vec2(8.0 * step as f32, 0.0))]);
        }
        assert_eq!(view.take_events(), [], "not while held");
        run(&mut view, vec![button(grab + vec2(40.0, 0.0), false)]);
        run(&mut view, Vec::new());
        assert!(view.places[k].x > before.x + 10.0, "{before:?} → {:?}", view.places[k]);
        let events = view.take_events();
        assert!(matches!(events.as_slice(), [GraphEvent::Moved { .. }]), "{events:?}");
        // A click selects it; one on the background, nothing.
        let at = view.to_global * view.rects[&k].center_bottom() - vec2(0.0, 4.0);
        run(&mut view, vec![egui::Event::PointerMoved(at)]);
        run(&mut view, vec![button(at, true)]);
        run(&mut view, vec![button(at, false)]);
        assert_eq!(view.selected, HashSet::from(["node:base".to_owned()]));

        // Dragging the background draws a rectangle: what it touches is
        // selected (here, everything), and the view doesn't pan.
        let everything = view.rects.values().copied().reduce(|a, b| a.union(b)).unwrap();
        let (from, to) = (view.to_global * (everything.min - vec2(30.0, 30.0)), view.to_global * (everything.max + vec2(10.0, 10.0)));
        let view_before = view.canvas.view_rect();
        run(&mut view, vec![egui::Event::PointerMoved(from)]);
        run(&mut view, vec![button(from, true)]);
        for step in 1..=5 {
            run(&mut view, vec![egui::Event::PointerMoved(from + (to - from) * (step as f32 / 5.0))]);
        }
        run(&mut view, vec![button(to, false)]);
        assert_eq!(view.selected.len(), view.nodes.len());
        assert_eq!(view.canvas.view_rect(), view_before);
    }

    #[test]
    fn letting_go_of_moved_nodes_reports_where_everything_is() {
        let params = params();
        let cx = GraphContext { parameters: &params, ..Default::default() };
        let mut view = MaterialGraphView::new();
        view.set_graph("m", &graph(), &cx);
        let ctx = egui::Context::default();
        frame(&ctx, &mut view);
        assert_eq!(view.take_events(), [], "nothing moved yet");
        let k = view.nodes.iter().position(|n| n.key == "node:base").unwrap();
        view.places[k] = pos2(100.4, -20.6);
        frame(&ctx, &mut view);
        let events = view.take_events();
        let [GraphEvent::Moved { layout }] = events.as_slice() else { panic!("{events:?}") };
        assert!(layout.contains(&("base".to_owned(), [100.0, -21.0])));
        let names: Vec<&str> = layout.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["base", "base.b", "lit", "lit.y.rgb", "output", "tint@lit.x", "uv@output.opacity", "uv@output.opacity.x"]
        );
        frame(&ctx, &mut view);
        assert_eq!(view.take_events(), [], "once");
    }

    /// Zoomed in, nothing the graph shows, a wrapped comment included, is a
    /// stretched (blurry) egui widget: no text is taller than the size it
    /// was laid out at.
    #[test]
    fn no_text_is_stretched_zoomed_in() {
        let note = "a long note that wraps over a few lines, as it says rather a lot about the node";
        let comments = vec![InspectedComment { id: "why".into(), text: note.into(), node: None }];
        let mut view = MaterialGraphView::new();
        view.set_graph("m", &InspectedGraph { comments, ..graph() }, &GraphContext::default());
        let ctx = egui::Context::default();
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0)));
        let mut output = egui::FullOutput::default();
        for k in 0..6 {
            if k > 2 {
                view.canvas.set_view_rect(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 260.0)));
            }
            let input = egui::RawInput { screen_rect, ..Default::default() };
            output = ctx.run_ui(input, |ui| view.show(ui, &mut NoTextures));
            output.textures_delta.clear();
        }
        let mut words = String::new();
        for shape in &output.shapes {
            let egui::Shape::Text(text) = &shape.shape else { continue };
            let Some(section) = text.galley.job.sections.first() else { continue };
            for row in &text.galley.rows {
                assert!(row.size.y < 1.7 * section.format.font_id.size, "stretched: {:?}", text.galley.text());
            }
            words += text.galley.text();
        }
        assert!(words.contains("a long note"), "{words}");
    }

    /// A fitted graph is fitted again when its room changes (VS Code opens a
    /// view small), until the person looks elsewhere.
    #[test]
    fn a_graph_stays_fitted_until_its_moved() {
        let mut view = MaterialGraphView::new();
        view.set_graph("m", &graph(), &GraphContext::default());
        let ctx = egui::Context::default();
        let shown = |view: &mut MaterialGraphView, size: Vec2| {
            for _ in 0..6 {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| view.show(ui, &mut NoTextures));
                output.textures_delta.clear();
            }
            size.x / view.canvas.view_rect().width()
        };
        let small = shown(&mut view, vec2(300.0, 200.0));
        let large = shown(&mut view, vec2(1200.0, 800.0));
        assert!(large > 1.5 * small, "{small} → {large}");
        let again = shown(&mut view, vec2(300.0, 200.0));
        // (Text is a little wider or narrower, drawn at another size.)
        assert!((again / small - 1.0).abs() < 0.1, "{small} → {large} → {again}");

        // Looking at a part of it: that stays what's seen.
        view.fitted_in = None;
        let part = Rect::from_min_size(Pos2::ZERO, vec2(150.0, 100.0));
        view.canvas.set_view_rect(part);
        shown(&mut view, vec2(1200.0, 800.0));
        assert!((view.canvas.view_rect().center() - part.center()).length() < 1.0, "{:?}", view.canvas.view_rect());
    }
}
