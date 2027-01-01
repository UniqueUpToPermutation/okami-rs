//! The **Behaviours** view (docs/design/behaviours.md §7 step 2): VS
//! Code's bottom panel, a tab beside the Timeline and State Machines. It
//! shows one of the active scene editor's behaviours
//! (`[behaviours.<name>]`) at a time on the graph canvas the other graph
//! views use ([`okami_ui::canvas::GraphCanvas`]), Blueprint-like:
//!
//! - **A node per node** of the file; one written inline in another's pin
//!   (`if = { op = "not", x = "open" }`) is a node of its own, to the left
//!   of its owner, wired to that pin (named `owner.pin`).
//! - **Exec pins** (triangles): an action's input, an event's or action's
//!   `then` (a branch's `else` too); a `then` naming several actions has
//!   several wires, numbered in the order they run.
//! - **Data pins** (circles): a value's inputs and outputs. An input not
//!   wired shows what it is: a constant, a variable, `self`, `parent`.
//!   Names (a signal, a component, an animation) are listed under the pins.
//!
//! Selecting: click a node (shift or Cmd/Ctrl adds or takes one), or drag
//! the background for a rectangle (shift adds to the selection, Cmd/Ctrl
//! takes from it); the right or middle button pans. What's selected is
//! dragged and deleted together.
//!
//! Editing: drag nodes (their places, `[behaviours.<name>.places]`); drag
//! from a pin to another to wire them (an exec output to an action, a
//! value to a data input; a node written inline is given a name first);
//! the background's menu adds a node (by group), a node's menu deletes it
//! (as Delete or Cmd/Ctrl+Backspace does the selected ones) or unwires its
//! `then`. The bar picks, adds, renames and deletes a
//! behaviour and edits its variables. The selected node's pins are edited
//! in the Properties view ([`crate::behaviour_form`]), whose changes come
//! back here as [`BehaviourEdit`]s (`apply`).
//!
//! It's told the scene's own tables (`text`: its behaviours, animations,
//! machines) and its entities (their numbers, names and `Behaviour`s).
//! Every change is made here, to those as one TOML document, and sent as the
//! changes of the scene it comes to (docs/design/scene-session.md), with the
//! `revision` it was made from: the extension passes them on to the scene
//! editor's helper only if the scene is still that one.
//!
//! ```text
//! extension ──scene { file, revision, text, entities } · clear · apply { edit }──▶ Behaviours
//!           ◀──edit { revision, changes } · select { item? } · undo · redo──
//! ```

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use egui::{FontId, Color32, Pos2, RichText, Sense, Stroke, Ui, pos2, vec2};
use okami_behaviour::{
    Choice, Graph, TRANSFORM_FIELDS,
    catalogue::{self, NodeKind, OpInfo, PinInfo, PinKind},
};
use okami_ui::{
    canvas::{
        CanvasNode, CanvasText, CanvasViewer, CanvasWire, GraphCanvas, NodeFrame, NodeHeader, NodeState, PinLook,
        PIN_LABEL_SIZE, PinRef, PinShape, ROW_HEIGHT, SelectMode, node_stroke,
    },
    icons,
};
use okami_protocol::scene::{BehaviourBlock, BehaviourChoice, BehaviourPin, EditChange};
use serde::{Deserialize, Serialize};

use crate::history::{self, HistoryRequest};

/// Exec wires and pins: plain, but clear of the background either way.
fn exec_color(visuals: &egui::Visuals) -> Color32 {
    if visuals.dark_mode { Color32::from_gray(200) } else { Color32::from_gray(125) }
}

/// Value wires and pins.
fn data_color(visuals: &egui::Visuals) -> Color32 {
    if visuals.dark_mode { Color32::from_rgb(150, 200, 230) } else { Color32::from_rgb(70, 145, 205) }
}

/// Columns and rows a node with no place is laid out by; the room an
/// inline node takes left of its owner, and under the one before.
const COLUMN: f32 = 260.0;
const ROW: f32 = 140.0;
const INLINE_WIDTH: f32 = 200.0;
const INLINE_ROW: f32 = 115.0;
/// How far below its owner's top an inline node starts: under the exec wire
/// coming into the owner (its first row), so the wire never runs across it.
const INLINE_DROP: f32 = 68.0;

/// What the extension posts.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BehavioursMessage {
    Scene {
        file: String,
        /// Which scene this is, of those the extension has shown.
        #[serde(default)]
        revision: u64,
        /// The scene's own tables.
        text: String,
        #[serde(default)]
        entities: Vec<SceneEntity>,
    },
    Clear,
    /// What the game has, once the scene editor's helper is up: its own
    /// blocks, and the names pins choose from.
    Blocks {
        blocks: Vec<BehaviourBlock>,
        #[serde(flatten)]
        names: GameNames,
    },
    /// A change from the Properties view's form.
    Apply { edit: BehaviourEdit },
    /// Show this behaviour (the content browser asked).
    Show { name: String },
    #[serde(other)]
    Unknown,
}

/// An entity of the scene, as far as behaviours go.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneEntity {
    id: u32,
    #[serde(default)]
    name: Option<String>,
    /// Its `Behaviour`'s lines; none: it runs none.
    #[serde(default)]
    behaviour: Option<String>,
}

/// The scene's own tables and its entities as one document, to be edited.
fn laid_out(text: &str, entities: &[SceneEntity]) -> String {
    let mut out = format!("{}\n", text.trim_end());
    for SceneEntity { name, behaviour, .. } in entities {
        out.push_str("\n[[entity]]\n");
        if let Some(name) = name {
            out.push_str(&format!("name = {}\n", toml::Value::from(name.as_str())));
        }
        if let Some(behaviour) = behaviour {
            out.push_str(&format!("[entity.Behaviour]\n{}\n", behaviour.trim_end()));
        }
    }
    out
}

/// The names the game and its project have, for name pins.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct GameNames {
    /// The project's tags.
    #[serde(default)]
    tags: Vec<String>,
    /// The game's signals; `None`: it isn't up, or too old to say.
    #[serde(default)]
    signals: Option<Vec<BehaviourChoice>>,
    /// The words of the enums it defines for the engine's nodes, by what they're for; `None`, likewise.
    #[serde(default)]
    game_enums: Option<BTreeMap<String, Vec<BehaviourChoice>>>,
    /// Each component's fields.
    #[serde(default)]
    fields: BTreeMap<String, Vec<String>>,
}

/// What the view asks of the extension.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BehavioursRequest {
    /// Edit the scene, if it's still the one of `revision`.
    Edit { revision: u64, changes: Vec<EditChange> },
    /// The selected node, for the Properties view (none: nothing).
    Select { item: Option<Box<BehaviourItem>> },
    /// A node was double-clicked: open the Properties view on it.
    ShowProperties,
}

/// A change the Properties view's form asks for. `node` is a node's path:
/// its name, or `owner.pin` for one written inline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BehaviourEdit {
    /// A pin's value: a name for a name pin; for a data pin, TOML (`2`,
    /// `[0, 1, 0]`, `true`) or a name (`self`, a variable, `tick.time`).
    /// Empty: an optional pin left out, another back to its default.
    SetPin { behaviour: String, node: String, pin: String, value: String },
    RenameNode { behaviour: String, node: String, to: String },
    DeleteNode { behaviour: String, node: String },
    /// A variable renamed: its nodes, its starting value, entities' values.
    RenameVariable { behaviour: String, from: String, to: String },
    /// A variable's starting value (TOML: `0`, `true`, `[0, 1, 0]`).
    SetVariable { behaviour: String, name: String, value: String },
    /// A node's comment; empty: none.
    SetComment { behaviour: String, node: String, text: String },
}

/// The variable a selected `get_var`/`set_var` node reads or sets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemVariable {
    pub name: String,
    /// Its starting value as the file has it; empty: none yet.
    pub value: String,
}

/// The selected node, as the Properties view's form shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviourItem {
    pub behaviour: String,
    /// Its path (`check`, or `check.if` written inline).
    pub node: String,
    pub op: String,
    pub doc: String,
    /// Written inline in another node's pin (it can't be renamed).
    pub inline: bool,
    pub pins: Vec<ItemPin>,
    /// The behaviour's variables, the scene's animations.
    pub variables: Vec<String>,
    pub animations: Vec<String>,
    /// The scene's state machines (for a `fire` node's `machine`).
    #[serde(default)]
    pub machines: Vec<String>,
    /// A variable's node: the variable (named and given its starting value
    /// in Properties; there's no other list of them).
    #[serde(default)]
    pub variable: Option<ItemVariable>,
    /// What the view titles it (its signal, animation, variable…).
    #[serde(default)]
    pub title: String,
    /// The author's note on it; empty: none.
    #[serde(default)]
    pub comment: String,
}

/// One pin of the selected node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemPin {
    pub name: String,
    /// A name pin (not a value).
    pub text: bool,
    pub optional: bool,
    /// As the file has it (TOML for a value; the name for a name pin);
    /// empty if left out.
    pub value: String,
    /// A name pin's: what it can be, if that's known.
    #[serde(default)]
    pub options: Vec<BehaviourChoice>,
    /// Fed by another node: its path and output (`tick.time`).
    pub wired: Option<String>,
}

/// One node as shown.
#[derive(Debug, Clone)]
struct Node {
    /// Its name, or `owner.pin` (written inline).
    path: String,
    op: String,
    info: Option<&'static OpInfo>,
    table: toml::Table,
}

impl Node {
    fn inline(&self) -> bool {
        self.path.contains('.')
    }

    fn kind(&self) -> NodeKind {
        self.info.map_or(NodeKind::Action, |i| i.kind)
    }

    /// Its exec input (actions have one).
    fn exec_in(&self) -> bool {
        self.kind() == NodeKind::Action
    }

    /// Its value inputs, as rows.
    fn data_inputs(&self) -> Vec<&'static str> {
        self.info.map_or(Vec::new(), |i| i.inputs.iter().filter(|p| p.kind == PinKind::Data).map(|p| p.name).collect())
    }

    /// Its title, what it does (the subtitle), and the name pins the title
    /// shows: a node has no name of its own to show; it's what it does to
    /// what (the signal, the animation, the variable).
    fn title(&self) -> (String, String, Vec<&'static str>) {
        let text = |pin: &str| self.table.get(pin).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("?").to_owned();
        let op = self.op.as_str();
        match op {
            _ if self.info.is_none() => (format!("{op} ?"), "no such node".into(), vec![]),
            "on" => (text("signal"), "received".into(), vec!["signal"]),
            "on_tick" => ("tick".into(), "every step".into(), vec![]),
            "on_start" => ("start".into(), "on its first step".into(), vec![]),
            "send" => (text("signal"), "send".into(), vec!["signal"]),
            "play" | "stop" => (text("animation"), op.into(), vec!["animation"]),
            "fire" => (text("trigger"), format!("fire · {}", text("machine")), vec!["trigger", "machine"]),
            "in_state" => (text("state"), format!("in state · {}", text("machine")), vec!["state", "machine"]),
            "set" | "get" => (format!("{}.{}", text("component"), text("field")), op.into(), vec!["component", "field"]),
            "get_var" | "set_var" => (text("var"), (if op == "set_var" { "set" } else { "get" }).into(), vec!["var"]),
            "entity" => (text("name"), op.into(), vec!["name"]),
            "child" => (text("tag"), "child tagged".into(), vec!["tag"]),
            "on_click" => ("click".into(), format!("{} button", text("button")), vec!["button"]),
            "on_key" => (text("key"), "key pressed".into(), vec!["key"]),
            "text" => (format!("“{}”", self.table.get("text").and_then(|v| v.as_str()).unwrap_or_default()), op.into(), vec!["text"]),
            "on_text" => ("text typed".into(), "what's typed".into(), vec![]),
            "on_collision" => ("collision".into(), "begins to touch".into(), vec![]),
            "on_mouse_move" => ("mouse move".into(), "what it points at".into(), vec![]),
            // Its `then` is when it's over.
            _ if self.info.is_some_and(|i| i.waits) => (op.into(), "takes time, then goes on".into(), vec![]),
            _ => (self.info.map_or(op, |i| i.label()).into(), String::new(), vec![]),
        }
    }

    /// A variable's get or set node.
    fn is_variable(&self) -> bool {
        matches!(self.op.as_str(), "get_var" | "set_var")
    }

    /// The author's note on it (`comment = "..."`), if any.
    fn comment(&self) -> Option<&str> {
        self.table.get("comment").and_then(|c| c.as_str()).filter(|c| !c.trim().is_empty())
    }

    fn text_pins(&self) -> Vec<&'static str> {
        self.info.map_or(Vec::new(), |i| i.inputs.iter().filter(|p| p.kind.is_name()).map(|p| p.name).collect())
    }

    fn exec_outputs(&self) -> &'static [&'static str] {
        self.info.map_or(&[], |i| i.exec_outputs)
    }

    fn data_outputs(&self) -> &'static [&'static str] {
        self.info.map_or(&[], |i| i.outputs)
    }

    fn inputs(&self) -> usize {
        usize::from(self.exec_in()) + self.data_inputs().len()
    }

    fn outputs(&self) -> usize {
        self.exec_outputs().len() + self.data_outputs().len()
    }

    /// The actions its exec output `pin` names.
    fn targets(&self, pin: &str) -> Vec<String> {
        match self.table.get(pin) {
            Some(toml::Value::String(s)) => vec![s.clone()],
            Some(toml::Value::Array(list)) => list.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        }
    }
}

/// A behaviour as the file has it.
#[derive(Debug, Clone, Default)]
struct Shown {
    nodes: Vec<Node>,
    places: HashMap<String, [f32; 2]>,
    variables: Vec<(String, String)>,
    /// Why it doesn't read (shown in the bar).
    error: Option<String>,
}

/// What the scene has besides its behaviours.
#[derive(Debug, Clone, Default)]
struct SceneNames {
    entities: Vec<String>,
    animations: Vec<String>,
    machines: Vec<String>,
    /// Each transition's machine and trigger.
    triggers: Vec<(String, String)>,
    /// Each state's machine and name.
    states: Vec<(String, String)>,
}

pub struct BehavioursApp {
    file: Option<String>,
    /// The scene as the document edits are made to ([`laid_out`]), and its
    /// entities' numbers, in the document's order.
    text: String,
    ids: Vec<u32>,
    revision: u64,
    /// The scene's behaviours, by name, as the file has them.
    behaviours: Vec<(String, toml::Table)>,
    scene: SceneNames,
    /// Why the scene's text doesn't read.
    error: Option<String>,
    /// The behaviour shown, by name.
    shown_name: Option<String>,
    shown: Shown,
    name_edit: String,
    canvas: GraphCanvas,
    places: Vec<Pos2>,
    settled: Vec<Pos2>,
    /// The selected nodes' paths. One alone is shown in Properties.
    selected: BTreeSet<String>,
    last_select: Option<String>,
    fit_pending: bool,
    /// The game said which blocks it has: a node none does is a mistake.
    game_known: bool,
    names: GameNames,
    outgoing: Vec<String>,
}

impl Default for BehavioursApp {
    fn default() -> Self {
        Self::new()
    }
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// `base` the first name not in `taken`: `base`, `base_2`, ... A name that
/// means something in a pin (a new `parent` node's) gets `_node` after it:
/// the engine refuses a node called just that.
fn unique(taken: &[String], base: &str) -> String {
    let base = if okami_behaviour::RESERVED.contains(&base) { format!("{base}_node") } else { base.to_owned() };
    (1..).map(|i| if i == 1 { base.clone() } else { format!("{base}_{i}") }).find(|n| !taken.contains(n)).expect("endless")
}

/// A value as a file writes it, on one line.
fn show(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) => s.clone(),
        toml::Value::Float(f) => {
            let s = format!("{f}");
            if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") { s } else { format!("{s}.0") }
        }
        toml::Value::Array(list) => format!("[{}]", list.iter().map(show).collect::<Vec<_>>().join(", ")),
        toml::Value::Table(_) => "{ … }".to_owned(),
        other => other.to_string(),
    }
}

impl BehavioursApp {
    pub fn new() -> Self {
        Self {
            file: None,
            text: String::new(),
            ids: Vec::new(),
            revision: 0,
            behaviours: Vec::new(),
            scene: SceneNames::default(),
            error: None,
            shown_name: None,
            shown: Shown::default(),
            name_edit: String::new(),
            canvas: GraphCanvas::new("okami-behaviours").with_wiring().with_drag_select(),
            places: Vec::new(),
            settled: Vec::new(),
            selected: BTreeSet::new(),
            last_select: None,
            fit_pending: true,
            game_known: false,
            names: GameNames::default(),
            outgoing: Vec::new(),
        }
    }

    pub fn receive(&mut self, json: &str) {
        match serde_json::from_str::<BehavioursMessage>(json) {
            Ok(BehavioursMessage::Scene { file, revision, text, entities }) => {
                if self.file.as_deref() != Some(file.as_str()) {
                    self.fit_pending = true;
                    self.selected.clear();
                    self.shown_name = None;
                }
                self.file = Some(file);
                self.revision = revision;
                self.ids = entities.iter().map(|e| e.id).collect();
                self.read(laid_out(&text, &entities));
            }
            Ok(BehavioursMessage::Clear) => {
                let (outgoing, names) = (std::mem::take(&mut self.outgoing), std::mem::take(&mut self.names));
                *self = Self { outgoing, names, game_known: self.game_known, ..Self::new() };
                self.send_select();
            }
            Ok(BehavioursMessage::Blocks { blocks, names }) => {
                self.names = names;
                for block in &blocks {
                    register(block);
                }
                self.game_known = true;
                if let Some(text) = self.file.is_some().then(|| self.text.clone()) {
                    self.read(text);
                }
            }
            Ok(BehavioursMessage::Apply { edit }) => self.apply(edit),
            Ok(BehavioursMessage::Show { name }) => self.pick(name),
            _ => {}
        }
    }

    /// Show behaviour `name` (if the scene has it).
    fn pick(&mut self, name: String) {
        if self.shown_name.as_ref() == Some(&name) || !self.names().contains(&name) {
            return;
        }
        self.shown_name = Some(name.clone());
        self.name_edit = name.clone();
        self.selected.clear();
        self.fit_pending = true;
        self.shown = self.build(&name);
        self.lay_out();
        self.send_select();
    }

    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outgoing)
    }

    /// The scene's behaviours from its document.
    fn read(&mut self, text: String) {
        self.text = text;
        let table: toml::Table = match self.text.parse() {
            Ok(table) => table,
            Err(e) => {
                self.error = Some(toml::de::Error::message(&e).to_owned());
                return;
            }
        };
        self.error = None;
        self.behaviours = match table.get("behaviours") {
            Some(toml::Value::Table(list)) => {
                list.iter().filter_map(|(name, v)| Some((name.clone(), v.as_table()?.clone()))).collect()
            }
            _ => Vec::new(),
        };
        let entity_names = table.get("entity").and_then(|e| e.as_array()).map_or(Vec::new(), |list| {
            list.iter().filter_map(|e| e.get("name")?.as_str().map(str::to_owned)).collect()
        });
        let animations = crate::timeline::read(&self.text).map(|r| r.clips.iter().map(|c| c.animation.name.clone()).collect());
        let machines = table.get("machine").and_then(|m| m.as_array()).map_or(Vec::new(), |list| {
            list.iter().filter_map(|m| m.get("name")?.as_str().map(str::to_owned)).collect()
        });
        // Of every `[[tables]]`, its machine and its `key`.
        let of_machines = |tables: &str, key: &str| -> Vec<(String, String)> {
            let name = |t: &toml::Value, key: &str| Some(t.get(key)?.as_str()?.to_owned());
            let list = table.get(tables).and_then(|t| t.as_array());
            list.into_iter().flatten().filter_map(|t| Some((name(t, "machine")?, name(t, key)?))).collect()
        };
        let (triggers, states) = (of_machines("transition", "trigger"), of_machines("state", "name"));
        self.scene = SceneNames { entities: entity_names, animations: animations.unwrap_or_default(), machines, triggers, states };
        let names = self.names();
        if self.shown_name.as_ref().is_none_or(|s| !names.contains(s)) {
            self.shown_name = names.first().cloned();
            self.fit_pending = true;
            self.selected.clear();
        }
        self.name_edit = self.shown_name.clone().unwrap_or_default();
        self.shown = self.shown_name.as_ref().map(|n| self.build(n)).unwrap_or_default();
        let nodes = &self.shown.nodes;
        self.selected.retain(|s| nodes.iter().any(|n| &n.path == s));
        self.lay_out();
        self.last_select = None; // its pins may have changed
        self.send_select();
    }

    fn names(&self) -> Vec<String> {
        self.behaviours.iter().map(|(n, _)| n.clone()).collect()
    }

    /// Behaviour `name`'s nodes (inline ones too), places and variables.
    fn build(&self, name: &str) -> Shown {
        let Some((_, table)) = self.behaviours.iter().find(|(n, _)| n == name) else { return Shown::default() };
        // A node nothing does: wrong only once the game's blocks are known.
        let error = match Graph::read_open(table) {
            Err(err) => Some(err),
            Ok(graph) => (graph.unknown().first().filter(|_| self.game_known))
                .map(|(node, op)| format!("node `{node}`: no node does `{op}`"))
                .or_else(|| {
                    let signals = self.names.signals.as_ref()?;
                    graph.check_signals(&signals.iter().map(|s| s.name.as_str()).collect::<Vec<_>>()).err()
                })
                .or_else(|| {
                    let enums = self.names.game_enums.as_ref()?.iter();
                    let known: Vec<_> = enums.flat_map(|(what, all)| all.iter().map(move |w| (what.as_str(), w.name.as_str()))).collect();
                    graph.check_game_enums(&known).err()
                }),
        };
        let mut shown = Shown { error, ..Shown::default() };
        if let Some(toml::Value::Table(variables)) = table.get("variables") {
            shown.variables = variables.iter().map(|(n, v)| (n.clone(), show(v))).collect();
        }
        // A variable node is its variable, listed in [variables] or not
        // (then with no starting value yet).
        if let Some(toml::Value::Table(nodes)) = table.get("nodes") {
            for name in named_variables(nodes) {
                if !shown.variables.iter().any(|(n, _)| *n == name) {
                    shown.variables.push((name, String::new()));
                }
            }
        }
        let variables: Vec<&str> = shown.variables.iter().map(|(n, _)| n.as_str()).collect();
        let mut nodes_out = Vec::new();
        if let Some(toml::Value::Table(nodes)) = table.get("nodes") {
            for (node, value) in nodes {
                if let toml::Value::Table(t) = value {
                    add_node(&mut nodes_out, node.clone(), t, &variables);
                }
            }
        }
        shown.nodes = nodes_out;
        if let Some(toml::Value::Table(places)) = table.get("places") {
            for (node, value) in places {
                let at: Option<Vec<f32>> = value.as_array().map(|a| {
                    a.iter().filter_map(|v| v.as_float().map(|f| f as f32).or(v.as_integer().map(|i| i as f32))).collect()
                });
                if let Some(&[x, y]) = at.as_deref() {
                    shown.places.insert(node.clone(), [x, y]);
                }
            }
        }
        shown
    }

    /// Each node's place: the file's, or laid out: a column per step of
    /// exec wires from the events (left), each column's nodes one under
    /// another; a node's inline ones in room left of it, below the exec wire
    /// coming in (`INLINE_DROP`), stacked, deeper ones further left.
    fn lay_out(&mut self) {
        let nodes = &self.shown.nodes;
        let index: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, n)| (n.path.as_str(), i)).collect();
        let mut column = vec![0usize; nodes.len()];
        // Exec depth, but for the wires leading back (a loop through a
        // block that takes time); capped anyway.
        let back = back_wires(nodes, &index);
        for _ in 0..nodes.len().min(32) {
            for (i, node) in nodes.iter().enumerate() {
                for pin in node.exec_outputs() {
                    for target in node.targets(pin) {
                        if let Some(&t) = index.get(target.as_str())
                            && !back.contains(&(i, t))
                        {
                            column[t] = column[t].max(column[i] + 1);
                        }
                    }
                }
            }
        }
        // Each named node's inline ones (in order) and how deep they go.
        let root = |path: &str| path.split('.').next().unwrap_or(path).to_owned();
        let mut inline: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, node) in nodes.iter().enumerate().filter(|(_, n)| n.inline()) {
            inline.entry(root(&node.path)).or_default().push(i);
        }
        let depth = |i: usize| nodes[i].path.matches('.').count();
        let inner = |i: usize| inline.get(&nodes[i].path).map_or(0, |list| list.iter().map(|&k| depth(k)).max().unwrap_or(0));
        // A named value node (no exec wires) sits as if written inside the
        // pin first reading it: left of that action, one deeper than the pin.
        let pure = |i: usize| !nodes[i].inline() && !nodes[i].exec_in() && nodes[i].exec_outputs().is_empty();
        let mut readers: Vec<Option<usize>> = vec![None; nodes.len()];
        for (c, node) in nodes.iter().enumerate() {
            for pin in node.data_inputs() {
                if let Some(toml::Value::String(s)) = node.table.get(pin)
                    && let Some(&p) = index.get(s.split('.').next().unwrap_or(s))
                    && pure(p)
                    && p != index[root(&node.path).as_str()]
                {
                    readers[p].get_or_insert(c);
                }
            }
        }
        // (anchor: the exec node it sits by, how deep left of it); a chain of
        // them resolved a link a pass.
        let mut anchor: Vec<Option<(usize, usize)>> = vec![None; nodes.len()];
        for _ in 0..nodes.len().min(16) {
            for p in 0..nodes.len() {
                let Some(c) = readers[p] else { continue };
                let r = index[root(&nodes[c].path).as_str()];
                anchor[p] = if pure(r) { anchor[r].map(|(a, d)| (a, d + depth(c) + 1)) } else { Some((r, depth(c) + 1)) };
            }
        }
        for (p, at) in anchor.iter().enumerate() {
            if let Some((a, _)) = *at {
                column[p] = column[a];
            }
        }
        let columns = column.iter().copied().max().map_or(0, |c| c + 1);
        let mut deepest = vec![0usize; columns];
        for i in (0..nodes.len()).filter(|&i| !nodes[i].inline()) {
            let d = anchor[i].map_or(0, |(_, d)| d) + inner(i);
            deepest[column[i]] = deepest[column[i]].max(d);
        }
        // Rows each exec node's value nodes take below it.
        let rows_of = |i: usize| inline.get(&nodes[i].path).map_or(0, Vec::len);
        let mut rows: Vec<usize> = (0..nodes.len()).map(rows_of).collect();
        for (p, at) in anchor.iter().enumerate() {
            if let Some((a, _)) = *at {
                rows[a] += 1 + rows_of(p);
            }
        }
        let mut x = Vec::with_capacity(columns);
        let mut at = 0.0;
        for d in &deepest {
            at += *d as f32 * INLINE_WIDTH;
            x.push(at);
            at += COLUMN;
        }
        let mut places: Vec<Option<Pos2>> = nodes.iter().map(|n| self.shown.places.get(&n.path).map(|&[x, y]| pos2(x, y))).collect();
        // In the order they run: each event, then what it runs, its first
        // wire's (`1`) before its second's, depth first, so a chain reads
        // along one row and a fan-out's rows go down in order.
        let mut order = Vec::new();
        let mut from: Vec<Option<usize>> = vec![None; nodes.len()];
        let mut seen = vec![false; nodes.len()];
        fn visit(
            i: usize,
            nodes: &[Node],
            index: &HashMap<&str, usize>,
            seen: &mut [bool],
            from: &mut [Option<usize>],
            order: &mut Vec<usize>,
        ) {
            if std::mem::replace(&mut seen[i], true) {
                return;
            }
            order.push(i);
            for pin in nodes[i].exec_outputs() {
                for target in nodes[i].targets(pin) {
                    if let Some(&t) = index.get(target.as_str())
                        && !seen[t]
                    {
                        from[t].get_or_insert(i);
                        visit(t, nodes, index, seen, from, order);
                    }
                }
            }
        }
        let heads: Vec<usize> = (0..nodes.len()).filter(|&i| !nodes[i].inline() && column[i] == 0).collect();
        for i in heads.into_iter().chain(0..nodes.len()) {
            if !nodes[i].inline() && anchor[i].is_none() {
                visit(i, nodes, &index, &mut seen, &mut from, &mut order);
            }
        }
        // Each in its column, no higher than what runs it (so a chain is
        // level), under what's already there.
        let mut cursor = vec![0.0f32; columns];
        for i in order {
            let c = column[i];
            let stacked = if rows[i] == 0 { 0.0 } else { INLINE_DROP + rows[i] as f32 * INLINE_ROW };
            if places[i].is_none() {
                let level = from[i].and_then(|f| places[f]).map_or(0.0, |p| p.y);
                places[i] = Some(pos2(x[c], cursor[c].max(level)));
            }
            if let Some(p) = places[i] {
                cursor[c] = cursor[c].max(p.y + ROW.max(stacked));
            }
        }
        // Named value nodes under their action's own inline ones, in order.
        let mut next: Vec<usize> = (0..nodes.len()).map(rows_of).collect();
        for p in 0..nodes.len() {
            let Some((a, d)) = anchor[p] else { continue };
            if places[p].is_none()
                && let Some(base) = places[a]
            {
                places[p] = Some(base + vec2(-(d as f32) * INLINE_WIDTH, INLINE_DROP + next[a] as f32 * INLINE_ROW));
            }
            next[a] += 1 + rows_of(p);
        }
        // Inline ones from their named node's place (an owner's own place may be the file's).
        for (owner, list) in &inline {
            let Some(base) = index.get(owner.as_str()).and_then(|&o| places[o]) else { continue };
            for (k, &i) in list.iter().enumerate() {
                if places[i].is_none() {
                    places[i] = Some(base + vec2(-(depth(i) as f32) * INLINE_WIDTH, INLINE_DROP + k as f32 * INLINE_ROW));
                }
            }
        }
        self.places = places.into_iter().map(|p| p.unwrap_or(Pos2::ZERO)).collect();
        self.settled = self.places.clone();
    }

    /// What a name pin can be: the game's signals, an enum's words, and
    /// what the scene and the project have for the engine's nodes. Empty:
    /// nobody knows.
    fn options(&self, node: &Node, pin: &PinInfo) -> Vec<BehaviourChoice> {
        let names = |list: &mut dyn Iterator<Item = &String>| {
            let mut out: Vec<BehaviourChoice> = Vec::new();
            for name in list {
                if !out.iter().any(|c| c.name == *name) {
                    out.push(BehaviourChoice { name: name.clone(), doc: String::new() });
                }
            }
            out
        };
        let said = |pin: &str| node.table.get(pin).and_then(|v| v.as_str()).unwrap_or("");
        match (pin.kind, node.op.as_str(), pin.name) {
            (PinKind::Signal, ..) => self.names.signals.clone().unwrap_or_default(),
            (PinKind::GameEnum(what), ..) => self.names.game_enums.iter().filter_map(|e| e.get(what)).flatten().cloned().collect(),
            (PinKind::Enum(choices), ..) => {
                choices.iter().map(|c| BehaviourChoice { name: c.name.into(), doc: c.doc.into() }).collect()
            }
            (PinKind::Text, "child", "tag") => names(&mut self.names.tags.iter()),
            (PinKind::Text, "entity", "name") => names(&mut self.scene.entities.iter()),
            (PinKind::Text, "fire", "trigger") => {
                let machine = said("machine");
                names(&mut self.scene.triggers.iter().filter(|(m, _)| m == machine).map(|(_, t)| t))
            }
            (PinKind::Text, "in_state", "state") => {
                let machine = said("machine");
                names(&mut self.scene.states.iter().filter(|(m, _)| m == machine).map(|(_, s)| s))
            }
            (PinKind::Text, "set", "component") => names(&mut self.names.fields.keys()),
            (PinKind::Text, "set", "field") => match said("component") {
                "Transform" => names(&mut TRANSFORM_FIELDS.map(str::to_owned).iter()),
                component => names(&mut self.names.fields.get(component).into_iter().flatten()),
            },
            _ => Vec::new(),
        }
    }

    fn item(&self) -> Option<BehaviourItem> {
        let behaviour = self.shown_name.clone()?;
        let mut selected = self.selected.iter();
        let (Some(path), None) = (selected.next(), selected.next()) else { return None };
        let node = self.shown.nodes.iter().find(|n| &n.path == path)?;
        let info = node.info?;
        let pins = info
            .inputs
            .iter()
            .map(|pin| {
                let value = node.table.get(pin.name);
                let wired = match value {
                    Some(toml::Value::Table(_)) => Some(format!("{}.{}", node.path, pin.name)),
                    Some(toml::Value::String(s)) if pin.kind == PinKind::Data && self.is_source(s) => Some(s.clone()),
                    // A variable read by name: from its get node.
                    Some(toml::Value::String(s)) if pin.kind == PinKind::Data && self.is_variable(s) => {
                        Some(format!("{}.{}", node.path, pin.name))
                    }
                    _ => None,
                };
                ItemPin {
                    name: pin.name.to_owned(),
                    text: pin.kind.is_name(),
                    optional: pin.optional,
                    options: self.options(node, pin),
                    value: value.map(show).unwrap_or_default(),
                    wired,
                }
            })
            .collect();
        Some(BehaviourItem {
            behaviour,
            node: node.path.clone(),
            op: node.op.clone(),
            doc: info.doc.to_owned(),
            inline: node.inline(),
            pins,
            variables: self.shown.variables.iter().map(|(n, _)| n.clone()).collect(),
            animations: self.scene.animations.clone(),
            machines: self.scene.machines.clone(),
            title: node.title().0,
            comment: node.comment().unwrap_or_default().to_owned(),
            variable: matches!(node.op.as_str(), "get_var" | "set_var")
                .then(|| node.table.get("var").and_then(|v| v.as_str()))
                .flatten()
                .map(|name| ItemVariable {
                    name: name.to_owned(),
                    value: self.shown.variables.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()).unwrap_or_default(),
                }),
        })
    }

    /// Whether `s` names another node's output (a wire), not a variable or
    /// `self`.
    fn is_variable(&self, s: &str) -> bool {
        self.shown.variables.iter().any(|(n, _)| n == s)
    }

    fn is_source(&self, s: &str) -> bool {
        let node = s.split_once('.').map_or(s, |(n, _)| n);
        self.shown.nodes.iter().any(|n| !n.inline() && n.path == node)
    }

    fn send_select(&mut self) {
        let item = self.item();
        let key = item.as_ref().map(json);
        if key != self.last_select {
            self.last_select = key;
            self.outgoing.push(json(&BehavioursRequest::Select { item: item.map(Box::new) }));
        }
    }

    // ---- edits -------------------------------------------------------------------

    /// Make `change` in the document, and ask for what it changes of the scene.
    fn change(&mut self, change: impl FnOnce(&mut toml_edit::DocumentMut) -> Option<()>) {
        let Ok(mut doc) = self.text.parse::<toml_edit::DocumentMut>() else { return };
        if change(&mut doc).is_none() {
            return;
        }
        let changes = self.changes(&doc);
        if !changes.is_empty() {
            self.outgoing.push(json(&BehavioursRequest::Edit { revision: self.revision, changes }));
        }
    }

    /// What makes the scene what `doc`, an edit of its document, says.
    fn changes(&self, doc: &toml_edit::DocumentMut) -> Vec<EditChange> {
        let plain = |text: &str| text.parse::<toml::Table>().unwrap_or_default();
        let (was, now) = (plain(&self.text), plain(&doc.to_string()));
        let mut changes = Vec::new();
        if was.get("behaviours") != now.get("behaviours") {
            let part = "behaviours";
            let list = doc.get(part).filter(|list| list.as_table_like().is_none_or(|list| !list.is_empty()));
            let value = list.map(|list| {
                let mut only = toml_edit::DocumentMut::new();
                only.insert(part, list.clone());
                only.to_string()
            });
            changes.push(EditChange::SetPart { part: part.into(), value });
        }
        let runs = |table: &toml::Table, place: usize| table.get("entity")?.get(place)?.get("Behaviour").cloned();
        for (place, &entity) in self.ids.iter().enumerate() {
            if runs(&was, place) == runs(&now, place) {
                continue;
            }
            let component = "Behaviour".to_owned();
            let own = doc.get("entity").and_then(|e| e.as_array_of_tables()?.get(place)?.get("Behaviour")?.as_table());
            changes.push(match own {
                Some(own) => EditChange::Set { entity, component, value: toml_edit::DocumentMut::from(own.clone()).to_string() },
                None => EditChange::Remove { entity, component },
            });
        }
        changes
    }

    pub fn apply(&mut self, edit: BehaviourEdit) {
        match edit {
            BehaviourEdit::SetPin { behaviour, node, pin, value } => {
                let text_pin = self.shown.nodes.iter().find(|n| n.path == node).and_then(|n| n.info).and_then(|i| {
                    i.inputs.iter().find(|p| p.name == pin).map(|p| (p.kind.is_name(), p.optional))
                });
                let Some((text_pin, optional)) = text_pin else { return };
                let value = value.trim().to_owned();
                self.change(|doc| {
                    let table = node_mut(doc, &behaviour, &node)?;
                    if value.is_empty() {
                        if optional {
                            table.remove(&pin);
                        } else {
                            table.insert(&pin, toml_edit::Item::Value(default_value(&pin)));
                        }
                        return Some(());
                    }
                    let parsed = if text_pin { toml_edit::Value::from(value.as_str()) } else { parse_value(&value) };
                    table.insert(&pin, toml_edit::Item::Value(parsed));
                    // A variable no node names any more goes.
                    prune_variables(doc, &behaviour);
                    Some(())
                });
            }
            BehaviourEdit::RenameNode { behaviour, node, to } => {
                let to = to.trim().to_owned();
                let taken: Vec<String> = self.shown.nodes.iter().map(|n| n.path.clone()).collect();
                let reserved = okami_behaviour::RESERVED.contains(&to.as_str());
                let variable = self.shown.variables.iter().any(|(n, _)| *n == to);
                if to.is_empty() || to.contains('.') || reserved || variable || taken.contains(&to) || node.contains('.') {
                    return;
                }
                if self.selected.remove(&node) {
                    self.selected.insert(to.clone());
                }
                self.change(|doc| rename_node(doc, &behaviour, &node, &to));
            }
            BehaviourEdit::DeleteNode { behaviour, node } => {
                self.delete_nodes(&behaviour, &BTreeSet::from([node]));
            }
            BehaviourEdit::RenameVariable { behaviour, from, to } => {
                let to = to.trim().to_owned();
                let reserved = okami_behaviour::RESERVED.contains(&to.as_str());
                let taken = self.shown.variables.iter().any(|(n, _)| *n == to) || self.shown.nodes.iter().any(|n| n.path == to);
                if to.is_empty() || to.contains('.') || reserved || taken {
                    return;
                }
                self.change(|doc| rename_variable(doc, &behaviour, &from, &to));
            }
            BehaviourEdit::SetComment { behaviour, node, text } => {
                let text = text.trim().to_owned();
                self.change(|doc| {
                    let table = node_mut(doc, &behaviour, &node)?;
                    if text.is_empty() {
                        table.remove("comment");
                    } else {
                        table.insert("comment", toml_edit::value(text.as_str()));
                    }
                    Some(())
                });
            }
            BehaviourEdit::SetVariable { behaviour, name, value } => {
                if Some(&behaviour) == self.shown_name.as_ref() {
                    self.set_variable(&name, Some(value.trim()));
                }
            }
        }
    }

    fn add_behaviour(&mut self) {
        let name = unique(&self.names(), "behaviour");
        self.shown_name = Some(name.clone());
        self.change(|doc| {
            let list = implicit(doc.as_table_mut(), "behaviours")?;
            let mut behaviour = toml_edit::Table::new();
            behaviour.insert("nodes", toml_edit::Item::Table(toml_edit::Table::new()));
            list.insert(&name, toml_edit::Item::Table(behaviour));
            Some(())
        });
    }

    fn rename_behaviour(&mut self, name: &str, to: &str) {
        self.shown_name = Some(to.to_owned());
        self.change(|doc| {
            let list = doc.get_mut("behaviours")?.as_table_like_mut()?;
            let item = list.remove(name)?;
            list.insert(to, item);
            for entity in entities_mut(doc) {
                each_run(entity, |run| {
                    if run.get("graph").and_then(|g| g.as_str()) == Some(name) {
                        run.insert("graph", toml_edit::value(to));
                    }
                    true
                });
            }
            Some(())
        });
    }

    /// The behaviour, and the `Behaviour` of every entity running it.
    fn delete_behaviour(&mut self, name: &str) {
        self.shown_name = None;
        self.change(|doc| {
            doc.get_mut("behaviours")?.as_table_like_mut()?.remove(name);
            for entity in entities_mut(doc) {
                each_run(entity, |run| run.get("graph").and_then(|g| g.as_str()) != Some(name));
            }
            Some(())
        });
    }

    fn add_node(&mut self, op: &'static OpInfo, at: Pos2) {
        self.add_node_with(op, at, None);
    }

    /// A `get_var` (`set: false`) or `set_var` node of variable `var`,
    /// named after it.
    fn add_variable_node(&mut self, var: &str, set: bool, at: Pos2) {
        let op = catalogue::op(if set { "set_var" } else { "get_var" });
        if let Some(op) = op {
            self.add_node_with(op, at, Some(var));
        }
    }

    /// A new variable (`var`, `var2`…, starting at 0) and a node reading it.
    fn new_variable(&mut self, at: Pos2) {
        let taken: Vec<String> = self.shown.variables.iter().map(|(n, _)| n.clone()).chain(self.shown.nodes.iter().map(|n| n.path.clone())).collect();
        let name = unique(&taken, "var");
        if let Some(op) = catalogue::op("get_var") {
            self.add_node_defining(op, at, Some(&name), true);
        }
    }

    fn add_node_with(&mut self, op: &'static OpInfo, at: Pos2, var: Option<&str>) {
        self.add_node_defining(op, at, var, false);
    }

    /// A node; with `define`, its variable `var` too (starting at 0), in
    /// the same change.
    fn add_node_defining(&mut self, op: &'static OpInfo, at: Pos2, var: Option<&str>, define: bool) {
        let Some(behaviour) = self.shown_name.clone() else { return };
        let taken: Vec<String> = self.shown.nodes.iter().map(|n| n.path.clone()).chain(self.shown.variables.iter().map(|(n, _)| n.clone())).collect();
        let name = match var {
            Some(var) => unique(&taken, &format!("{}_{var}", if op.op == "set_var" { "set" } else { "get" })),
            None => unique(&taken, op.op),
        };
        self.selected = BTreeSet::from([name.clone()]);
        // One there is, where it's known: a signal, a tag.
        let first = |kind: PinKind, pin: &str| match (kind, op.op, pin) {
            (PinKind::Signal, ..) => self.names.signals.iter().flatten().next().map(|s| s.name.clone()),
            (PinKind::Text, "child", "tag") => self.names.tags.first().cloned(),
            _ => None,
        };
        let first: HashMap<&str, String> = op.inputs.iter().filter_map(|p| Some((p.name, first(p.kind, p.name)?))).collect();
        self.change(|doc| {
            let b = doc.get_mut("behaviours")?.get_mut(&behaviour)?.as_table_like_mut()?;
            if b.get("nodes").is_none() {
                b.insert("nodes", toml_edit::Item::Table(toml_edit::Table::new()));
            }
            let mut table = toml_edit::InlineTable::new();
            table.insert("op", op.op.into());
            let new = op.new_table();
            for pin in op.inputs {
                if let Some(name) = first.get(pin.name) {
                    table.insert(pin.name, name.as_str().into());
                } else if let Some(value) = new.get(pin.name) {
                    table.insert(pin.name, to_edit(value));
                }
            }
            if let Some(var) = var {
                table.insert("var", var.into());
                if define {
                    if b.get("variables").is_none() {
                        b.insert("variables", toml_edit::Item::Table(toml_edit::Table::new()));
                    }
                    b.get_mut("variables")?.as_table_like_mut()?.insert(var, toml_edit::value(0.0));
                }
            }
            b.get_mut("nodes")?.as_table_like_mut()?.insert(&name, toml_edit::Item::Value(table.into()));
            set_place(b, &name, at);
            Some(())
        });
    }

    fn set_variable(&mut self, name: &str, value: Option<&str>) {
        let Some(behaviour) = self.shown_name.clone() else { return };
        self.change(|doc| {
            let b = doc.get_mut("behaviours")?.get_mut(&behaviour)?.as_table_like_mut()?;
            match value {
                Some(value) => {
                    if b.get("variables").is_none() {
                        b.insert("variables", toml_edit::Item::Table(toml_edit::Table::new()));
                    }
                    let parsed = parse_value(value);
                    // A variable is a constant: a name isn't one. Text is, in
                    // quotes, or plainly meant: a path, or it was text.
                    let was = b.get("variables").and_then(|v| v.get(name)).is_some_and(|v| v.is_str());
                    if parsed.as_str().is_some_and(|s| !(was || value.starts_with('"') || okami_behaviour::is_path(s))) {
                        return None;
                    }
                    let kind = value_kind(&parsed);
                    b.get_mut("variables")?.as_table_like_mut()?.insert(name, toml_edit::Item::Value(parsed));
                    // Entities' own values of another kind would no longer load.
                    for entity in entities_mut(doc) {
                        each_run(entity, |run| {
                            if run.get("graph").and_then(|g| g.as_str()) == Some(behaviour.as_str())
                                && run.get(name).and_then(|v| v.as_value()).is_some_and(|v| value_kind(v) != kind)
                            {
                                run.remove(name);
                                run.fmt();
                            }
                            true
                        });
                    }
                }
                None => {
                    b.get_mut("variables")?.as_table_like_mut()?.remove(name);
                    // Entities' own values of it go too.
                    for entity in entities_mut(doc) {
                        each_run(entity, |run| {
                            if run.get("graph").and_then(|g| g.as_str()) == Some(behaviour.as_str()) {
                                run.remove(name);
                                run.fmt();
                            }
                            true
                        });
                    }
                }
            }
            Some(())
        });
    }

    /// A wire dragged from `from` (an output) to `to` (an input).
    fn wire(&mut self, from: PinRef, to: PinRef) {
        let Some(behaviour) = self.shown_name.clone() else { return };
        let (Some(source), Some(target)) = (self.shown.nodes.get(from.node).cloned(), self.shown.nodes.get(to.node).cloned()) else {
            return;
        };
        let exec_outs = source.exec_outputs();
        let target_exec = target.exec_in();
        if from.pin < exec_outs.len() {
            // Exec: onto an action's exec input.
            if !(target_exec && to.pin == 0) || target.inline() || target.path == source.path {
                return;
            }
            let pin = exec_outs[from.pin];
            self.change(|doc| {
                let table = node_mut(doc, &behaviour, &source.path)?;
                let mut targets = source.targets(pin);
                if targets.contains(&target.path) {
                    return None;
                }
                targets.push(target.path.clone());
                table.insert(pin, toml_edit::Item::Value(names_value(&targets)));
                Some(())
            });
            return;
        }
        // Data: onto a value input.
        let output = source.data_outputs()[from.pin - exec_outs.len()];
        let Some(input) = to.pin.checked_sub(usize::from(target_exec)).and_then(|k| target.data_inputs().get(k).copied()) else {
            return;
        };
        if target.path == source.path {
            return;
        }
        // A node written inline has no name to wire from: it's given one.
        let (name, hoist) = if source.inline() {
            let taken: Vec<String> = self.shown.nodes.iter().map(|n| n.path.clone()).collect();
            (unique(&taken, &source.path.replace('.', "_")), true)
        } else {
            (source.path.clone(), false)
        };
        let reference = match source.info {
            Some(info) if info.named_outputs() => format!("{name}.{output}"),
            _ => name.clone(),
        };
        let at = self.places.get(from.node).copied().unwrap_or_default();
        self.change(|doc| {
            if hoist {
                let (owner, pin) = source.path.rsplit_once('.')?;
                let owner = node_mut(doc, &behaviour, owner)?;
                let value = match owner.get(pin)?.as_value()?.clone() {
                    // A variable read by name: its get node, written out.
                    toml_edit::Value::String(var) => get_var(var.value()),
                    value => value,
                };
                owner.insert(pin, toml_edit::Item::Value(name.as_str().into()));
                let b = doc.get_mut("behaviours")?.get_mut(&behaviour)?.as_table_like_mut()?;
                b.get_mut("nodes")?.as_table_like_mut()?.insert(&name, toml_edit::Item::Value(value));
                set_place(b, &name, at);
            }
            node_mut(doc, &behaviour, &target.path)?.insert(input, toml_edit::Item::Value(reference.as_str().into()));
            Some(())
        });
    }

    /// Node `node`'s exec output `pin` wired to nothing.
    fn unwire(&mut self, node: &str, pin: &str) {
        let Some(behaviour) = self.shown_name.clone() else { return };
        self.change(|doc| {
            node_mut(doc, &behaviour, node)?.remove(pin);
            Some(())
        });
    }

    fn report_moves(&mut self, ui: &Ui) {
        if !ui.input(|i| i.pointer.any_down()) {
            self.save_moves();
        }
    }

    /// Writes the places of what was dragged since the last time, and of
    /// every node the file has no place for yet: those are laid out, and
    /// laying out again without the moved one would shift them.
    fn save_moves(&mut self) {
        let moved = |i: usize| self.settled.get(i).is_none_or(|was| was.distance(self.places[i]) > 0.5);
        if !(0..self.places.len().min(self.shown.nodes.len())).any(moved) {
            return;
        }
        let places: Vec<(String, Pos2)> = self
            .shown
            .nodes
            .iter()
            .enumerate()
            .filter(|&(i, n)| moved(i) || !self.shown.places.contains_key(&n.path))
            .map(|(i, n)| (n.path.clone(), self.places[i]))
            .collect();
        self.settled = self.places.clone();
        let moved = places;
        let Some(behaviour) = self.shown_name.clone() else { return };
        self.change(|doc| {
            let b = doc.get_mut("behaviours")?.get_mut(&behaviour)?.as_table_like_mut()?;
            for (node, at) in &moved {
                set_place(b, node, *at);
            }
            Some(())
        });
    }

    // ---- drawing -----------------------------------------------------------------

    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        match history::shortcuts(ui.ctx()) {
            (true, _) => self.outgoing.push(json(&HistoryRequest::Undo)),
            (_, true) => self.outgoing.push(json(&HistoryRequest::Redo)),
            _ => {}
        }
        self.delete_key(ui.ctx());
        egui::CentralPanel::default().show(ui, |ui| {
            if self.file.is_none() {
                ui.weak("Open a scene (a .scene.toml) to edit its behaviours.");
                return;
            }
            self.bar(ui);
            let warning = |ui: &mut Ui, text: &str| ui.colored_label(Color32::from_rgb(230, 110, 90), format!("{} {text}", icons::WARNING));
            if let Some(error) = &self.error {
                warning(ui, error);
            } else if let Some(error) = &self.shown.error {
                warning(ui, error);
            }
            ui.separator();
            if self.shown_name.is_none() {
                ui.weak("This scene has no behaviours: ＋ adds one. An entity runs one with [entity.Behaviour] graph = \"<name>\".");
                return;
            }
            self.graph(ui);
        });
        self.send_select();
    }

    /// Delete, or Cmd/Ctrl+Backspace (a Mac's delete key is Backspace): the
    /// selected nodes go, as from their menu. Not while typing in a box, or
    /// with a menu open.
    fn delete_key(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() || egui::Popup::is_any_open(ctx) {
            return;
        }
        let pressed = ctx.input(|i| i.key_pressed(egui::Key::Delete) || (i.modifiers.command && i.key_pressed(egui::Key::Backspace)));
        if pressed
            && !self.selected.is_empty()
            && let Some(behaviour) = self.shown_name.clone()
        {
            self.delete_nodes(&behaviour, &self.selected.clone());
        }
    }

    /// All of `nodes` gone, in one change (one undo step).
    fn delete_nodes(&mut self, behaviour: &str, nodes: &BTreeSet<String>) {
        self.selected.clear();
        // One written inside another that goes, goes with it.
        let inside = |node: &str| node.match_indices('.').any(|(dot, _)| nodes.contains(&node[..dot]));
        // Inline ones first: their owner, if it stays, gets a default back.
        let (inline, named): (Vec<&String>, Vec<&String>) = nodes.iter().filter(|n| !inside(n)).partition(|n| n.contains('.'));
        self.change(|doc| {
            // One that isn't there doesn't keep the others.
            let gone = inline.into_iter().chain(named).filter(|node| delete_node(doc, behaviour, node).is_some()).count();
            prune_variables(doc, behaviour);
            (gone > 0).then_some(())
        });
    }

    fn bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let names = self.names();
            let mut picked = None;
            egui::ComboBox::from_id_salt("okami-behaviour")
                .selected_text(self.shown_name.clone().unwrap_or_else(|| "No behaviour".into()))
                .show_ui(ui, |ui| {
                    for name in &names {
                        if ui.selectable_label(self.shown_name.as_ref() == Some(name), name).clicked() {
                            picked = Some(name.clone());
                        }
                    }
                });
            if let Some(name) = picked {
                self.pick(name);
            }
            if ui.button(icons::ADD.to_string()).on_hover_text("Add a behaviour").clicked() {
                self.add_behaviour();
            }
            let Some(shown) = self.shown_name.clone() else { return };
            let field = ui.add(egui::TextEdit::singleline(&mut self.name_edit).desired_width(120.0)).on_hover_text("Its name");
            if field.lost_focus() {
                let to = self.name_edit.trim().to_owned();
                if !to.is_empty() && to != shown && !names.contains(&to) {
                    self.rename_behaviour(&shown, &to);
                } else {
                    self.name_edit = shown.clone();
                }
            }
            let delete = ui.button(icons::TRASH.to_string()).on_hover_text("Delete this behaviour (entities running it stop)");
            if delete.clicked() {
                self.delete_behaviour(&shown);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⛶").on_hover_text("Show the whole behaviour").clicked() {
                    self.fit_pending = true;
                }
                ui.weak("Right-click: add a node · drag a pin: wire · drag: select · right-drag: pan");
            });
        });
    }

    fn graph(&mut self, ui: &mut Ui) {
        if self.places.len() != self.shown.nodes.len() {
            self.lay_out();
        }
        if self.fit_pending && !self.places.is_empty() {
            let mut bounds = egui::Rect::NOTHING;
            for p in &self.places {
                bounds = bounds.union(egui::Rect::from_min_size(*p, vec2(200.0, 110.0)));
            }
            self.canvas.set_view_rect(bounds.expand(40.0));
            self.fit_pending = false;
        }
        let nodes = &self.shown.nodes;
        let index: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, n)| (n.path.as_str(), i)).collect();
        let mut canvas_nodes: Vec<CanvasNode> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| CanvasNode {
                movable: true,
                selected: self.selected.contains(&n.path),
                min_size: vec2(140.0, 0.0),
                ..CanvasNode::new(egui::Id::unique(("okami-behaviour-node", &self.shown_name, &n.path)), self.places[i], n.inputs(), n.outputs())
            })
            .collect();
        let exec_color = exec_color(ui.visuals());
        let mut wires = Vec::new();
        // Where to number a `then`'s wires (more than one: the order they run).
        let mut numbers: Vec<(usize, usize, usize)> = Vec::new();
        for (i, node) in nodes.iter().enumerate() {
            for (k, pin) in node.exec_outputs().iter().enumerate() {
                let targets = node.targets(pin);
                for (order, target) in targets.iter().enumerate() {
                    if let Some(&t) = index.get(target.as_str())
                        && nodes[t].exec_in()
                    {
                        let mut wire = CanvasWire::pins((i, k), (t, 0));
                        wire.stroke = Some(Stroke::new(2.2, exec_color));
                        wires.push(wire);
                        if targets.len() > 1 {
                            numbers.push((t, order + 1, i));
                        }
                    }
                }
            }
            let first_data_row = usize::from(node.exec_in());
            for (k, pin) in node.data_inputs().iter().enumerate() {
                let inline = || index.get(format!("{}.{pin}", node.path).as_str()).map(|&s| (s, 0));
                let source = match node.table.get(*pin) {
                    Some(toml::Value::Table(_)) => inline(),
                    // A variable read by name: its get node (made for it).
                    Some(toml::Value::String(s)) if self.shown.variables.iter().any(|(n, _)| n == s) => inline(),
                    Some(toml::Value::String(s)) if self.is_source(s) => {
                        let (name, out) = s.split_once('.').map_or((s.as_str(), None), |(n, o)| (n, Some(o)));
                        index.get(name).and_then(|&s| {
                            let outs = nodes[s].data_outputs();
                            let at = match out {
                                Some(out) => outs.iter().position(|o| *o == out)?,
                                None => 0,
                            };
                            Some((s, nodes[s].exec_outputs().len() + at))
                        })
                    }
                    _ => None,
                };
                if let Some((s, out)) = source {
                    wires.push(CanvasWire::pins((s, out), (i, first_data_row + k)));
                }
            }
        }
        let variables: Vec<String> = self.shown.variables.iter().map(|(n, _)| n.clone()).collect();
        let mut viewer = Viewer { nodes, selected: &self.selected, variables: &variables, numbers: &numbers, actions: Vec::new() };
        let response = self.canvas.show(ui, &mut canvas_nodes, &wires, &mut viewer);
        let actions = std::mem::take(&mut viewer.actions);
        for (place, node) in self.places.iter_mut().zip(&canvas_nodes) {
            *place = node.pos;
        }
        match response.clicked {
            Some((n, add)) => {
                if let Some(path) = self.shown.nodes.get(n).map(|n| n.path.clone()) {
                    if !add {
                        self.selected = BTreeSet::from([path]);
                    } else if !self.selected.remove(&path) {
                        self.selected.insert(path);
                    }
                    if response.double_clicked.is_some() {
                        self.send_select();
                        self.outgoing.push(json(&BehavioursRequest::ShowProperties));
                    }
                }
            }
            None if response.background_clicked => self.selected.clear(),
            None => {}
        }
        if let Some((touched, mode)) = response.selected {
            let paths = touched.into_iter().filter_map(|n| self.shown.nodes.get(n)).map(|n| n.path.clone());
            match mode {
                SelectMode::Replace => self.selected = paths.collect(),
                SelectMode::Add => self.selected.extend(paths),
                SelectMode::Remove => paths.for_each(|path| {
                    self.selected.remove(&path);
                }),
            }
        }
        if let Some((from, to)) = response.wired {
            self.wire(from, to);
        }
        for action in actions {
            match action {
                Action::Add(op, at) => self.add_node(op, at),
                Action::Variable(var, set, at) => self.add_variable_node(&var, set, at),
                Action::NewVariable(at) => self.new_variable(at),
                Action::Delete(node) => {
                    if let Some(behaviour) = self.shown_name.clone() {
                        // One of those selected: all of them.
                        let nodes = if self.selected.contains(&node) { self.selected.clone() } else { BTreeSet::from([node]) };
                        self.delete_nodes(&behaviour, &nodes);
                    }
                }
                Action::Unwire(node, pin) => self.unwire(&node, pin),
            }
        }
        self.report_moves(ui);
    }
}

/// What the graph asked for.
enum Action {
    Add(&'static OpInfo, Pos2),
    /// A variable's get (`false`) or set (`true`) node.
    Variable(String, bool, Pos2),
    /// A new variable and a node reading it.
    NewVariable(Pos2),
    Delete(String),
    Unwire(String, &'static str),
}

struct Viewer<'a> {
    nodes: &'a [Node],
    selected: &'a BTreeSet<String>,
    /// The behaviour's variables' names.
    variables: &'a [String],
    /// (node, its place in a `then`, the node whose `then` it is).
    numbers: &'a [(usize, usize, usize)],
    actions: Vec<Action>,
}

/// An event's colour, an action's, a value's.
/// A node's colour (the strip over it): events red, actions blue, values
/// green; a variable's nodes, getting or setting, purple.
fn tint(node: &Node) -> Color32 {
    match node.kind() {
        _ if node.is_variable() => Color32::from_rgb(160, 100, 200),
        NodeKind::Event => Color32::from_rgb(200, 80, 80),
        NodeKind::Action => Color32::from_rgb(80, 130, 210),
        NodeKind::Pure => Color32::from_rgb(90, 170, 110),
    }
}

/// A node's icon: what it does (send, play, stop, change state…), else
/// its kind's.
fn icon(node: &Node) -> char {
    match node.op.as_str() {
        _ if node.is_variable() => icons::SYMBOL_VARIABLE,
        "send" => icons::SEND,
        "play" => icons::PLAY,
        "stop" => icons::STOP,
        "fire" => icons::ARROW_SWAP,
        "set" => icons::EDIT,
        _ => match node.kind() {
            NodeKind::Event => icons::PULSE,
            NodeKind::Action => icons::SYMBOL_METHOD,
            NodeKind::Pure => icons::SYMBOL_CONSTANT,
        },
    }
}

impl CanvasViewer for Viewer<'_> {
    fn frame(&mut self, node: usize, state: NodeState, visuals: &egui::Visuals) -> NodeFrame {
        let mut frame = NodeFrame::standard(visuals, node_stroke(visuals, state.selected, state.hovered));
        if self.nodes[node].inline() {
            // A shade off the usual box, opaque: wires pass behind nodes
            // (`faint_bg_color` is see-through).
            frame.fill = frame.fill.lerp_to_gamma(visuals.text_color(), 0.03);
        }
        frame
    }

    fn header(&mut self, node: usize, ui: &mut Ui, words: &CanvasText) {
        let n = &self.nodes[node];
        let (title, subtitle, _) = n.title();
        let header = NodeHeader { icon: icon(n), title: &title, subtitle: &subtitle };
        let (rect, _) = ui.allocate_exact_size(header.size(ui.painter()), Sense::hover());
        header.draw(words, rect.min, ui.visuals().text_color(), ui.visuals().weak_text_color());
    }

    fn input(&mut self, node: usize, input: usize, wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook {
        let n = &self.nodes[node];
        let weak = ui.visuals().weak_text_color();
        if n.exec_in() && input == 0 {
            ui.allocate_exact_size(vec2(10.0, ROW_HEIGHT), Sense::hover());
            return PinLook::filled(PinShape::Triangle, exec_color(ui.visuals())).with_tip("Runs when an exec wire reaches it");
        }
        let pin = n.data_inputs()[input - usize::from(n.exec_in())];
        let shown = match n.table.get(pin) {
            _ if wired => String::new(),
            Some(toml::Value::Table(_)) => String::new(),
            Some(value) => format!(" = {}", show(value)),
            None => " (self)".to_owned(),
        };
        words.label(ui, &format!("{pin}{shown}"), FontId::proportional(PIN_LABEL_SIZE), ui.visuals().text_color());
        let color = data_color(ui.visuals());
        if wired { PinLook::filled(PinShape::Circle, color) } else { PinLook::hollow(PinShape::Circle, weak) }
    }

    fn output(&mut self, node: usize, output: usize, _wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook {
        let n = &self.nodes[node];
        let exec = n.exec_outputs();
        if output < exec.len() {
            words.label(ui, exec[output], FontId::proportional(PIN_LABEL_SIZE), ui.visuals().text_color());
            return PinLook::filled(PinShape::Triangle, exec_color(ui.visuals())).with_tip("Drag to an action: it runs next");
        }
        words.label(ui, n.data_outputs()[output - exec.len()], FontId::proportional(PIN_LABEL_SIZE), ui.visuals().text_color());
        PinLook::filled(PinShape::Circle, data_color(ui.visuals())).with_tip("Drag to a value input")
    }

    fn body(&mut self, node: usize, ui: &mut Ui, words: &CanvasText) {
        let n = &self.nodes[node];
        // Those its title shows aren't listed again.
        let (_, _, shown) = n.title();
        for pin in n.text_pins().into_iter().filter(|p| !shown.contains(p)) {
            let value = n.table.get(pin).map(show).unwrap_or_default();
            words.label(ui, &format!("{pin}: {value}"), FontId::proportional(PIN_LABEL_SIZE), ui.visuals().weak_text_color());
        }
    }

    fn decorate(&mut self, node: usize, rect: egui::Rect, ui: &mut Ui, words: &CanvasText) {
        // Its kind's colour, a strip across its top.
        let strip = egui::Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, 3.0));
        ui.painter().rect_filled(strip, egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, tint(&self.nodes[node]));
        // A `then`'s order, over its right corner (one label per owner).
        let orders: Vec<String> = self
            .numbers
            .iter()
            .filter(|(t, ..)| *t == node)
            .map(|&(_, order, owner)| if self.numbers.iter().filter(|(t, ..)| *t == node).count() > 1 { format!("{order} · {}", self.nodes[owner].title().0) } else { order.to_string() })
            .collect();
        let font = egui::FontId::proportional(11.0);
        if !orders.is_empty() {
            words.text(rect.right_top() + vec2(-4.0, -8.0), egui::Align2::RIGHT_BOTTOM, orders.join(", "), font.clone(), ui.visuals().weak_text_color());
        }
        // Its comment, over its left corner (in full in Properties).
        if let Some(comment) = self.nodes[node].comment() {
            let line = comment.lines().next().unwrap_or_default();
            let short: String = if line.chars().count() > 48 || comment.lines().count() > 1 {
                format!("{}…", line.chars().take(47).collect::<String>())
            } else {
                line.to_owned()
            };
            let color = ui.visuals().text_color();
            words.text(rect.left_top() + vec2(4.0, -8.0), egui::Align2::LEFT_BOTTOM, format!("{} {short}", icons::COMMENT), font, color);
        }
    }

    fn has_graph_menu(&mut self) -> bool {
        true
    }

    fn graph_menu(&mut self, at: Pos2, ui: &mut Ui) {
        let mut groups: Vec<&str> = Vec::new();
        let all = catalogue::all();
        for op in &all {
            if !groups.contains(&op.group) {
                groups.push(op.group);
            }
        }
        for group in groups {
            if group == "Variables" {
                // Each variable's get and set nodes.
                ui.menu_button(group, |ui| {
                    if ui.button(format!("{} New variable", icons::ADD)).on_hover_text("A node reading a new variable (name it and give it a starting value in Properties)").clicked() {
                        self.actions.push(Action::NewVariable(at));
                        ui.close();
                    }
                    for var in self.variables {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(var).monospace());
                            if ui.button("Get").on_hover_text(format!("A node reading {var}")).clicked() {
                                self.actions.push(Action::Variable(var.clone(), false, at));
                                ui.close();
                            }
                            if ui.button("Set").on_hover_text(format!("An action setting {var}")).clicked() {
                                self.actions.push(Action::Variable(var.clone(), true, at));
                                ui.close();
                            }
                        });
                    }
                });
                continue;
            }
            ui.menu_button(group, |ui| {
                for op in all.iter().copied().filter(|o| o.group == group && o.op != "set_var") {
                    if ui.button(op.label()).on_hover_text(op.doc).clicked() {
                        self.actions.push(Action::Add(op, at));
                        ui.close();
                    }
                }
            });
        }
    }

    fn has_node_menu(&mut self, _node: usize) -> bool {
        true
    }

    fn node_menu(&mut self, node: usize, _at: Pos2, ui: &mut Ui) {
        let n = &self.nodes[node];
        for pin in n.exec_outputs() {
            if !n.targets(pin).is_empty() && ui.button(format!("Unwire `{pin}`")).clicked() {
                self.actions.push(Action::Unwire(n.path.clone(), pin));
                ui.close();
            }
        }
        let delete = match self.selected.len() {
            count if count > 1 && self.selected.contains(&n.path) => format!("{} Delete {count} nodes", icons::TRASH),
            _ => format!("{} Delete", icons::TRASH),
        };
        if ui.button(delete).clicked() {
            self.actions.push(Action::Delete(n.path.clone()));
            ui.close();
        }
    }
}

// ---- the text ----------------------------------------------------------------------

/// The exec wires leading back to a node they come from (from, to), events
/// followed first.
fn back_wires(nodes: &[Node], index: &HashMap<&str, usize>) -> HashSet<(usize, usize)> {
    /// `open`: the nodes on the way here.
    fn visit(i: usize, nodes: &[Node], index: &HashMap<&str, usize>, open: &mut Vec<usize>, seen: &mut [bool], back: &mut HashSet<(usize, usize)>) {
        if std::mem::replace(&mut seen[i], true) {
            return;
        }
        open.push(i);
        for target in nodes[i].exec_outputs().iter().flat_map(|pin| nodes[i].targets(pin)) {
            let Some(&t) = index.get(target.as_str()) else { continue };
            if open.contains(&t) {
                back.insert((i, t));
            } else {
                visit(t, nodes, index, open, seen, back);
            }
        }
        open.pop();
    }
    let (mut seen, mut back) = (vec![false; nodes.len()], HashSet::new());
    let events = (0..nodes.len()).filter(|&i| nodes[i].kind() == NodeKind::Event);
    for i in events.chain(0..nodes.len()) {
        visit(i, nodes, index, &mut Vec::new(), &mut seen, &mut back);
    }
    back
}

/// `path`'s node with its inline ones after it, into `out`.
/// A variable read by name (`b = "place"`) is shown as a get node there,
/// as if written `b = { op = "get_var", var = "place" }`.
fn add_node(out: &mut Vec<Node>, path: String, table: &toml::Table, variables: &[&str]) {
    let op = table.get("op").and_then(|o| o.as_str()).unwrap_or("?").to_owned();
    let info = catalogue::op(&op);
    out.push(Node { path: path.clone(), op, info, table: table.clone() });
    if let Some(info) = info {
        for pin in info.inputs.iter().filter(|p| p.kind == PinKind::Data) {
            match table.get(pin.name) {
                Some(toml::Value::Table(inner)) => add_node(out, format!("{path}.{}", pin.name), inner, variables),
                Some(toml::Value::String(s)) if variables.contains(&s.as_str()) => {
                    let mut get = toml::Table::new();
                    get.insert("op".into(), "get_var".into());
                    get.insert("var".into(), s.clone().into());
                    add_node(out, format!("{path}.{}", pin.name), &get, variables);
                }
                _ => {}
            }
        }
    }
}

/// The table at `key` of `parent`, made (implicit, so it has no header of
/// its own) if there's none.
fn implicit<'a>(parent: &'a mut toml_edit::Table, key: &str) -> Option<&'a mut toml_edit::Table> {
    if parent.get(key).is_none() {
        let mut table = toml_edit::Table::new();
        table.set_implicit(true);
        parent.insert(key, toml_edit::Item::Table(table));
    }
    parent.get_mut(key)?.as_table_mut()
}

/// Node `path` of behaviour `behaviour`: a named one, or one inline in
/// another's pin (`check.if`).
fn node_mut<'a>(doc: &'a mut toml_edit::DocumentMut, behaviour: &str, path: &str) -> Option<&'a mut dyn toml_edit::TableLike> {
    let mut parts = path.split('.');
    let first = parts.next()?;
    let mut table = doc.get_mut("behaviours")?.get_mut(behaviour)?.get_mut("nodes")?.get_mut(first)?.as_table_like_mut()?;
    for pin in parts {
        // A variable read by name is shown as a get node: written out as
        // one to be edited.
        if let Some(toml_edit::Value::String(var)) = table.get(pin).and_then(|i| i.as_value()) {
            let var = var.value().clone();
            table.insert(pin, toml_edit::Item::Value(get_var(&var)));
        }
        table = table.get_mut(pin)?.as_table_like_mut()?;
    }
    Some(table)
}

/// `{ op = "get_var", var = "<var>" }`.
fn get_var(var: &str) -> toml_edit::Value {
    let mut table = toml_edit::InlineTable::new();
    table.insert("op", "get_var".into());
    table.insert("var", var.into());
    table.into()
}

/// The scene's `[[entity]]` tables.
fn entities_mut(doc: &mut toml_edit::DocumentMut) -> Vec<&mut toml_edit::Table> {
    match doc.get_mut("entity").and_then(|e| e.as_array_of_tables_mut()) {
        Some(list) => list.iter_mut().collect(),
        None => Vec::new(),
    }
}

/// Each behaviour an entity runs (an item of its `[entity.Behaviour]`'s
/// `run` list, or the table itself for one written alone), given to `keep`
/// to change; one it returns false for goes (the table alone: the whole
/// `Behaviour`).
fn each_run(entity: &mut toml_edit::Table, mut keep: impl FnMut(&mut dyn toml_edit::TableLike) -> bool) {
    let Some(behaviour) = entity.get_mut("Behaviour").and_then(|b| b.as_table_like_mut()) else { return };
    if let Some(list) = behaviour.get_mut("run").and_then(|r| r.as_array_mut()) {
        let mut kept = Vec::new();
        for item in list.iter_mut() {
            kept.push(item.as_inline_table_mut().is_none_or(|t| keep(t)));
        }
        // The first item's spacing (on its own line, or right after `[`) stays the first's.
        let first = list.get(0).and_then(|v| v.decor().prefix().cloned());
        let mut at = 0;
        list.retain(|_| {
            at += 1;
            kept[at - 1]
        });
        if let (Some(prefix), Some(item)) = (first, list.get_mut(0)) {
            item.decor_mut().set_prefix(prefix);
        }
        return;
    }
    if behaviour.get("graph").is_some() && !keep(behaviour) {
        entity.remove("Behaviour");
    }
}

/// What kind of constant a variable's value is: an entity's own value must
/// be of its variable's.
fn value_kind(value: &toml_edit::Value) -> String {
    match value {
        toml_edit::Value::Integer(_) | toml_edit::Value::Float(_) => "number".into(),
        toml_edit::Value::Array(items) => format!("{} numbers", items.len()),
        other => other.type_name().into(),
    }
}

/// Node `node`'s place, in the behaviour's `places` table (made if there's none).
fn set_place(behaviour: &mut dyn toml_edit::TableLike, node: &str, at: Pos2) {
    if behaviour.get("places").is_none() {
        behaviour.insert("places", toml_edit::Item::Table(toml_edit::Table::new()));
    }
    if let Some(places) = behaviour.get_mut("places").and_then(|p| p.as_table_like_mut()) {
        let xy: toml_edit::Array = [at.x.round() as i64, at.y.round() as i64].into_iter().collect();
        places.insert(node, toml_edit::value(xy));
    }
}

/// A value typed in a form: TOML if it reads as a constant, otherwise a name.
fn parse_value(text: &str) -> toml_edit::Value {
    match format!("v = {text}").parse::<toml_edit::DocumentMut>() {
        Ok(doc) => match doc.get("v").and_then(|v| v.as_value()) {
            Some(value) => {
                let mut value = value.clone();
                value.decor_mut().clear();
                value
            }
            None => text.into(),
        },
        Err(_) => text.into(),
    }
}

fn same_kind(kind: PinKind, pin: &BehaviourPin) -> bool {
    match kind {
        PinKind::Data => !pin.text,
        PinKind::Signal => pin.signal,
        PinKind::GameEnum(what) => pin.game_enum == what,
        PinKind::Text => pin.text && !pin.signal && pin.game_enum.is_empty() && pin.choices.is_empty(),
        PinKind::Enum(choices) => {
            pin.text && choices.iter().map(|c| (c.name, c.doc)).eq(pin.choices.iter().map(|c| (c.name.as_str(), c.doc.as_str())))
        }
    }
}

/// Give the catalogue a game's block. A description lives as long as the
/// view: one that says nothing new isn't kept again.
fn register(block: &BehaviourBlock) {
    let same = |i: &&OpInfo| {
        i.doc == block.doc
            && (i.kind == NodeKind::Action) == block.action
            && i.waits == block.waits
            && i.outputs.iter().eq(block.outputs.iter())
            && i.inputs.len() == block.inputs.len()
            && i.inputs.iter().zip(&block.inputs).all(|(a, b)| {
                a.name == b.name && a.optional == b.optional && same_kind(a.kind, b)
            })
    };
    if catalogue::op(&block.op).as_ref().is_some_and(same) {
        return;
    }
    let keep = |s: &str| -> &'static str { Box::leak(s.to_owned().into_boxed_str()) };
    let pin = |p: &BehaviourPin| PinInfo {
        name: keep(&p.name),
        kind: match p {
            BehaviourPin { text: false, .. } => PinKind::Data,
            BehaviourPin { signal: true, .. } => PinKind::Signal,
            BehaviourPin { game_enum, .. } if !game_enum.is_empty() => PinKind::GameEnum(keep(game_enum)),
            BehaviourPin { choices, .. } if choices.is_empty() => PinKind::Text,
            BehaviourPin { choices, .. } => {
                PinKind::Enum(Box::leak(choices.iter().map(|c| Choice { name: keep(&c.name), doc: keep(&c.doc) }).collect()))
            }
        },
        optional: p.optional,
    };
    let inputs: &'static [PinInfo] = Box::leak(block.inputs.iter().map(pin).collect());
    let (op, doc) = (keep(&block.op), keep(&block.doc));
    let info = if block.action {
        OpInfo { waits: block.waits, ..OpInfo::action(op, inputs, doc) }
    } else {
        OpInfo::pure(op, inputs, Box::leak(block.outputs.iter().map(|o| keep(o)).collect()), doc)
    };
    // Refused (the engine's name): the game's start says so.
    let _ = catalogue::register(Box::leak(Box::new(info)));
}

/// A data pin's default (a node's input with nothing in it).
fn default_value(pin: &str) -> toml_edit::Value {
    match pin {
        "to" => "self".into(),
        "if" => true.into(),
        _ => 0.into(),
    }
}

/// A `then`'s value: one name, or a list.
fn names_value(names: &[String]) -> toml_edit::Value {
    match names {
        [one] => one.as_str().into(),
        many => many.iter().map(String::as_str).collect::<toml_edit::Array>().into(),
    }
}

fn to_edit(value: &toml::Value) -> toml_edit::Value {
    match value {
        toml::Value::String(s) => s.as_str().into(),
        toml::Value::Integer(i) => (*i).into(),
        toml::Value::Float(f) => (*f).into(),
        toml::Value::Boolean(b) => (*b).into(),
        toml::Value::Array(list) => list.iter().map(to_edit).collect::<toml_edit::Array>().into(),
        toml::Value::Table(t) => {
            let mut inline = toml_edit::InlineTable::new();
            for (k, v) in t {
                inline.insert(k, to_edit(v));
            }
            inline.into()
        }
        toml::Value::Datetime(d) => d.to_string().as_str().into(),
    }
}

/// Every reference to node `name` in the behaviour's nodes rewritten by
/// `map` (`None`: the reference goes: a `then` loses it, a pin gets its
/// default).
fn rewrite_references(nodes: &mut dyn toml_edit::TableLike, name: &str, map: &dyn Fn(&str) -> Option<String>) {
    fn visit(table: &mut dyn toml_edit::TableLike, name: &str, map: &dyn Fn(&str) -> Option<String>) {
        let keys: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
        for key in keys {
            if key == "op" {
                continue;
            }
            let Some(item) = table.get_mut(&key) else { continue };
            if let Some(inner) = item.as_table_like_mut() {
                visit(inner, name, map);
                continue;
            }
            let Some(value) = item.as_value_mut() else { continue };
            let exec = key == "then" || key == "else";
            match value {
                toml_edit::Value::String(s) => {
                    let s = s.value().clone();
                    let refers = s == name || s.strip_prefix(name).is_some_and(|r| r.starts_with('.'));
                    if !refers {
                        continue;
                    }
                    match map(&s) {
                        Some(to) => *value = to.as_str().into(),
                        None if exec => {
                            table.remove(&key);
                        }
                        None => *value = default_value(&key),
                    }
                }
                toml_edit::Value::Array(list) if exec => {
                    let kept: Vec<String> =
                        list.iter().filter_map(|v| v.as_str()).filter_map(|s| if s == name { map(s) } else { Some(s.to_owned()) }).collect();
                    if kept.is_empty() {
                        table.remove(&key);
                    } else {
                        *value = names_value(&kept);
                    }
                }
                _ => {}
            }
        }
    }
    let keys: Vec<String> = nodes.iter().map(|(k, _)| k.to_owned()).collect();
    for key in keys {
        if let Some(node) = nodes.get_mut(&key).and_then(|n| n.as_table_like_mut()) {
            visit(node, name, map);
        }
    }
}

fn rename_node(doc: &mut toml_edit::DocumentMut, behaviour: &str, node: &str, to: &str) -> Option<()> {
    let b = doc.get_mut("behaviours")?.get_mut(behaviour)?.as_table_like_mut()?;
    let nodes = b.get_mut("nodes")?.as_table_like_mut()?;
    let item = nodes.remove(node)?;
    nodes.insert(to, item);
    rewrite_references(nodes, node, &|s| Some(format!("{to}{}", &s[node.len()..])));
    if let Some(places) = b.get_mut("places").and_then(|p| p.as_table_like_mut()) {
        let moved: Vec<(String, toml_edit::Item)> = places
            .iter()
            .filter(|(k, _)| *k == node || k.strip_prefix(node).is_some_and(|r| r.starts_with('.')))
            .map(|(k, v)| (k.to_owned(), v.clone()))
            .collect();
        for (k, v) in moved {
            places.remove(&k);
            places.insert(&format!("{to}{}", &k[node.len()..]), v);
        }
    }
    Some(())
}

/// The variables a behaviour's nodes name (`get_var`/`set_var`'s `var`),
/// inline ones too, in the order met.
fn named_variables(nodes: &toml::Table) -> Vec<String> {
    fn visit(value: &toml::Value, out: &mut Vec<String>) {
        match value {
            toml::Value::Table(t) => {
                if matches!(t.get("op").and_then(|o| o.as_str()), Some("get_var" | "set_var"))
                    && let Some(var) = t.get("var").and_then(|v| v.as_str())
                    && !out.iter().any(|o| o == var)
                {
                    out.push(var.to_owned());
                }
                t.values().for_each(|v| visit(v, out));
            }
            toml::Value::Array(list) => list.iter().for_each(|v| visit(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    nodes.values().for_each(|v| visit(v, &mut out));
    out
}

/// Every string in a behaviour's nodes (what might name a variable: a
/// node's `var`, or a value pin reading one by name).
fn strings_in(item: &toml_edit::Item, out: &mut Vec<String>) {
    fn value(v: &toml_edit::Value, out: &mut Vec<String>) {
        match v {
            toml_edit::Value::String(s) => out.push(s.value().clone()),
            toml_edit::Value::Array(list) => list.iter().for_each(|v| value(v, out)),
            toml_edit::Value::InlineTable(t) => t.iter().for_each(|(_, v)| value(v, out)),
            _ => {}
        }
    }
    match item {
        toml_edit::Item::Value(v) => value(v, out),
        toml_edit::Item::Table(t) => t.iter().for_each(|(_, i)| strings_in(i, out)),
        toml_edit::Item::ArrayOfTables(a) => a.iter().for_each(|t| t.iter().for_each(|(_, i)| strings_in(i, out))),
        toml_edit::Item::None => {}
    }
}

/// A variable is its nodes: one no node names any more leaves the file,
/// and entities' own values of it with it.
fn prune_variables(doc: &mut toml_edit::DocumentMut, behaviour: &str) -> Option<()> {
    let b = doc.get_mut("behaviours")?.get_mut(behaviour)?.as_table_like_mut()?;
    let mut named = Vec::new();
    if let Some(nodes) = b.get("nodes") {
        strings_in(nodes, &mut named);
    }
    let gone: Vec<String> = b
        .get("variables")
        .and_then(|v| v.as_table_like())
        .map(|v| v.iter().map(|(k, _)| k.to_owned()).filter(|k| !named.contains(k)).collect())
        .unwrap_or_default();
    if gone.is_empty() {
        return Some(());
    }
    if let Some(variables) = b.get_mut("variables").and_then(|v| v.as_table_like_mut()) {
        for name in &gone {
            variables.remove(name);
        }
    }
    for entity in entities_mut(doc) {
        each_run(entity, |run| {
            if run.get("graph").and_then(|g| g.as_str()) == Some(behaviour) {
                for name in &gone {
                    if run.remove(name).is_some() {
                        run.fmt();
                    }
                }
            }
            true
        });
    }
    Some(())
}

/// Variable `from` renamed `to`: its starting value, every node naming it
/// (a `var`, or a value pin reading it), entities' own values of it.
fn rename_variable(doc: &mut toml_edit::DocumentMut, behaviour: &str, from: &str, to: &str) -> Option<()> {
    /// In a node's table (and those inline in it): `var`, and value pins
    /// naming it (not names of other things: an animation called the same).
    fn node(table: &mut dyn toml_edit::TableLike, from: &str, to: &str) {
        let info = table.get("op").and_then(|o| o.as_str()).and_then(catalogue::op);
        let keys: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
        for key in keys {
            let data = key == "var" || info.is_some_and(|i| i.inputs.iter().any(|p| p.name == key && p.kind == PinKind::Data));
            let Some(item) = table.get_mut(&key) else { continue };
            if let Some(inner) = item.as_table_like_mut() {
                node(inner, from, to);
            } else if data
                && let Some(value) = item.as_value_mut()
                && value.as_str() == Some(from)
            {
                *value = to.into();
            }
        }
    }
    let b = doc.get_mut("behaviours")?.get_mut(behaviour)?.as_table_like_mut()?;
    if let Some(variables) = b.get_mut("variables").and_then(|v| v.as_table_like_mut())
        && let Some(start) = variables.remove(from)
    {
        variables.insert(to, start);
    }
    if let Some(nodes) = b.get_mut("nodes").and_then(|n| n.as_table_like_mut()) {
        let names: Vec<String> = nodes.iter().map(|(k, _)| k.to_owned()).collect();
        for name in names {
            if let Some(table) = nodes.get_mut(&name).and_then(|t| t.as_table_like_mut()) {
                node(table, from, to);
            }
        }
    }
    for entity in entities_mut(doc) {
        each_run(entity, |run| {
            if run.get("graph").and_then(|g| g.as_str()) == Some(behaviour)
                && let Some(value) = run.remove(from)
            {
                run.insert(to, value);
                run.fmt();
            }
            true
        });
    }
    Some(())
}

fn delete_node(doc: &mut toml_edit::DocumentMut, behaviour: &str, node: &str) -> Option<()> {
    match node.rsplit_once('.') {
        // Inline: its owner's pin back to its default (or left out).
        Some((owner, pin)) => {
            let table = node_mut(doc, behaviour, owner)?;
            let op = table.get("op").and_then(|o| o.as_str()).unwrap_or("").to_owned();
            if catalogue::op(&op).is_some_and(|i| i.inputs.iter().any(|p| p.name == pin && p.optional)) {
                table.remove(pin);
            } else {
                table.insert(pin, toml_edit::Item::Value(default_value(pin)));
            }
        }
        None => {
            let b = doc.get_mut("behaviours")?.get_mut(behaviour)?.as_table_like_mut()?;
            let nodes = b.get_mut("nodes")?.as_table_like_mut()?;
            nodes.remove(node)?;
            rewrite_references(nodes, node, &|_| None);
            if let Some(places) = b.get_mut("places").and_then(|p| p.as_table_like_mut()) {
                let gone: Vec<String> = places
                    .iter()
                    .map(|(k, _)| k.to_owned())
                    .filter(|k| k == node || k.strip_prefix(node).is_some_and(|r| r.starts_with('.')))
                    .collect();
                for k in gone {
                    places.remove(&k);
                }
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r#"# A door.
[[entity]]
name = "door"
[entity.Behaviour]
graph = "door"

[behaviours.door]
# Opens when asked.

[behaviours.door.variables]
open = false

[behaviours.door.nodes]
asked = { op = "on", signal = "open", then = "check" }
check = { op = "branch", if = { op = "not", x = "open" }, then = ["mark", "reply"] }
mark  = { op = "set_var", var = "open", value = true }
reply = { op = "send", signal = "opened", to = "asked.from" }
"#;

    /// The extension's `scene` message for the scene `text`.
    fn scene(text: &str) -> String {
        let mut doc: toml_edit::DocumentMut = text.parse().unwrap();
        let entities = doc.remove("entity").and_then(|e| e.into_array_of_tables().ok()).unwrap_or_default();
        let entity = |(id, e): (usize, &toml_edit::Table)| SceneEntity {
            id: id as u32,
            name: e.get("name").and_then(|n| n.as_str()).map(str::to_owned),
            behaviour: e.get("Behaviour").and_then(|b| b.as_table()).map(|b| toml_edit::DocumentMut::from(b.clone()).to_string()),
        };
        let entities: Vec<SceneEntity> = entities.iter().enumerate().map(entity).collect();
        serde_json::json!({ "type": "scene", "file": "main.scene.toml", "revision": 7, "text": doc.to_string(), "entities": entities }).to_string()
    }

    fn app() -> BehavioursApp {
        let mut app = BehavioursApp::new();
        app.receive(&scene(SCENE));
        app.take_outgoing();
        app
    }

    /// The scene once the changes the app asked for (the last) are made, as
    /// the helper makes them; told to the app, as the extension does.
    fn written(app: &mut BehavioursApp) -> String {
        let out = app.take_outgoing();
        let edit = out.iter().rev().filter_map(|m| serde_json::from_str::<serde_json::Value>(m).ok()).find(|v| v["type"] == "edit");
        let mut edit = edit.unwrap_or_else(|| panic!("an edit: {out:?}"));
        assert_eq!(edit["revision"], 7);
        let changes: Vec<EditChange> = serde_json::from_value(edit["changes"].take()).unwrap();
        let mut doc: toml_edit::DocumentMut = app.text.parse().unwrap();
        for change in changes {
            match change {
                EditChange::SetPart { part, value } => {
                    doc.remove(&part);
                    if let Some(value) = value {
                        let mut own: toml_edit::DocumentMut = value.parse().unwrap();
                        doc.insert(&part, own.remove(&part).unwrap());
                    }
                }
                EditChange::Set { entity, component, value } => {
                    let own: toml_edit::DocumentMut = value.parse().unwrap();
                    entities_mut(&mut doc)[entity as usize].insert(&component, toml_edit::Item::Table(own.as_table().clone()));
                }
                EditChange::Remove { entity, component } => _ = entities_mut(&mut doc)[entity as usize].remove(&component),
                other => panic!("{other:?}"),
            }
        }
        let text = doc.to_string();
        app.receive(&scene(&text));
        app.take_outgoing();
        text
    }

    fn node_index(app: &BehavioursApp, path: &str) -> usize {
        app.shown.nodes.iter().position(|n| n.path == path).unwrap()
    }

    #[test]
    fn reads_nodes_inline_ones_and_lays_them_out() {
        let app = app();
        let paths: Vec<&str> = app.shown.nodes.iter().map(|n| n.path.as_str()).collect();
        // `x = "open"` reads a variable: a get node of its own.
        assert_eq!(paths, ["asked", "check", "check.if", "check.if.x", "mark", "reply"]);
        assert!(app.shown.error.is_none(), "{:?}", app.shown.error);
        // Events left, each action a column right of what runs it; inline left of its owner.
        let x = |p: &str| app.places[node_index(&app, p)].x;
        assert!(x("asked") < x("check") && x("check") < x("mark") && x("mark") == x("reply"));
        assert!(x("check.if") < x("check"));
        assert!(x("check.if.x") < x("check.if"));
    }

    #[test]
    fn fan_outs_go_down_in_order_chains_are_level_and_values_sit_below() {
        let text = r#"
[behaviours.ball.nodes]
beat  = { op = "on", signal = "beat", then = ["start", "end"] }
mine  = { op = "equals", a = "beat.value", b = 3 }
end   = { op = "branch", if = "mine", then = "halt" }
start = { op = "branch", if = { op = "equals", a = "beat.value", b = 0 }, then = "play" }
play  = { op = "play", animation = "spin" }
halt  = { op = "stop", animation = "spin" }
"#;
        let mut app = BehavioursApp::new();
        app.receive(&scene(text));
        let at = |p: &str| app.places[node_index(&app, p)];
        // The first wire's row above the second's, whatever the file's order.
        assert!(at("start").y < at("end").y);
        // A chain along one row.
        assert_eq!(at("play").y, at("start").y);
        assert_eq!(at("halt").y, at("end").y);
        // Value nodes left of their action, below the exec wire coming in.
        assert!(at("start.if").x < at("start").x && at("start.if").y >= at("start").y + INLINE_DROP);
        // A named one too, by the action reading it, not under the event.
        assert!(at("mine").x < at("end").x && at("mine").x > at("beat").x);
        assert!(at("mine").y >= at("end").y + INLINE_DROP);
    }

    /// Maths and logic are titled as they're written, in letters the view's
    /// font has.
    #[test]
    fn maths_nodes_say_what_they_compute() {
        let mut app = app();
        app.add_node(catalogue::op("gt").unwrap(), pos2(0.0, 0.0));
        let text = written(&mut app);
        assert!(text.contains(r#"gt = { op = "gt""#), "the file's word is the same: {text}");
        assert_eq!(app.shown.nodes.iter().find(|n| n.path == "gt").unwrap().title().0, "a > b");
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::TextStyle::Button.resolve(ui.style());
            for op in catalogue::OPS {
                assert!(ui.fonts_mut(|f| f.has_glyphs(&font, op.label())), "{}: {}", op.op, op.label());
            }
        });
        out.textures_delta.clear();
    }

    /// Delete or Cmd/Ctrl+Backspace: the node clicked, alone; nothing with
    /// none selected, with Backspace alone, or while typing.
    #[test]
    fn delete_removes_the_selected_node() {
        use egui::{Event, Key, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let frame = |app: &mut BehavioursApp, events: Vec<Event>| {
            let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0)));
            let mut out = ctx.run_ui(egui::RawInput { events, screen_rect, ..Default::default() }, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        // The keys held are said apart from the key pressed, as on the page.
        let key = |key, modifiers| {
            vec![Event::ModifiersChanged(modifiers), Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]
        };
        let asks = |app: &mut BehavioursApp| app.take_outgoing().iter().any(|m| m.contains(r#""type":"text""#));
        for (press, modifiers) in [(Key::Delete, Modifiers::NONE), (Key::Backspace, Modifiers::COMMAND)] {
            let mut app = app();
            (0..3).for_each(|_| frame(&mut app, vec![]));
            app.take_outgoing();
            frame(&mut app, key(press, modifiers));
            assert!(!asks(&mut app), "none selected");
            // Click `mark`.
            let mark = app.shown.nodes.iter().position(|n| n.path == "mark").unwrap();
            // The view is put around it: it's in the middle, below the bar.
            let view = egui::Rect::from_center_size(app.places[mark] + vec2(60.0, 25.0), vec2(1200.0, 760.0));
            app.canvas.set_view_rect(view);
            frame(&mut app, vec![]);
            let at = Pos2::new(600.0, 415.0);
            frame(&mut app, vec![Event::PointerMoved(at)]);
            for pressed in [true, false] {
                frame(&mut app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
            }
            assert_eq!(app.selected, BTreeSet::from(["mark".to_owned()]));
            app.take_outgoing();
            frame(&mut app, key(Key::Backspace, Modifiers::NONE));
            assert!(!asks(&mut app), "Backspace alone");
            let typing = egui::Id::unique("a text box");
            ctx.memory_mut(|m| m.request_focus(typing));
            frame(&mut app, key(press, modifiers));
            assert!(!asks(&mut app), "typing");
            ctx.memory_mut(|m| m.surrender_focus(typing));
            frame(&mut app, key(press, modifiers));
            let text = written(&mut app);
            assert!(!text.contains("mark  =") && text.contains("reply ="), "{text}");
            assert!(app.selected.is_empty());
        }
    }

    /// The background dragged: what the rectangle touches is selected, then
    /// dragged and deleted together, each one change.
    #[test]
    fn a_rectangle_selects_nodes_to_move_and_delete() {
        use egui::{Event, Key, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let frame = |app: &mut BehavioursApp, events: Vec<Event>| {
            let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0)));
            let mut out = ctx.run_ui(egui::RawInput { events, screen_rect, ..Default::default() }, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        let drag = |app: &mut BehavioursApp, from: Pos2, to: Pos2| {
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            let steps = [
                Event::PointerMoved(from),
                button(from, true),
                Event::PointerMoved(from.lerp(to, 0.5)),
                Event::PointerMoved(to),
                button(to, false),
            ];
            steps.into_iter().for_each(|event| frame(app, vec![event]));
        };
        let mut app = app();
        // Their places, far apart but for `mark` and `reply`.
        let mut text = SCENE.to_owned();
        text += "\n[behaviours.door.places]\nasked = [-900, 0]\ncheck = [-500, 0]\n\"check.if\" = [-700, 300]\n\"check.if.x\" = [-900, 300]\nmark = [0, 0]\nreply = [0, 200]\n";
        app.receive(&scene(&text));
        frame(&mut app, vec![]);
        app.canvas.set_view_rect(egui::Rect::from_min_size(Pos2::new(-200.0, -200.0), vec2(1200.0, 760.0)));
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        app.take_outgoing();

        drag(&mut app, Pos2::new(100.0, 100.0), Pos2::new(600.0, 600.0));
        assert_eq!(app.selected, BTreeSet::from(["mark".to_owned(), "reply".to_owned()]));
        assert!(app.item().is_none(), "Properties shows one node, not two");

        // `mark`, dragged 100 right: `reply` too, and no other.
        let place = |app: &BehavioursApp, node: &str| app.places[node_index(app, node)];
        let at = Pos2::new(230.0, 250.0);
        drag(&mut app, at, at + vec2(100.0, 0.0));
        let moved = place(&app, "mark").x;
        assert!(moved > 50.0, "{moved}");
        assert_eq!((place(&app, "reply").x, place(&app, "check").x), (moved, -500.0));
        let text = written(&mut app);
        assert!(text.contains("check = [-500, 0]"), "{text}");
        assert_eq!(app.selected.len(), 2, "still selected");

        frame(&mut app, vec![Event::Key { key: Key::Delete, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        let text = written(&mut app);
        assert!(!text.contains("mark") && !text.contains("reply"), "{text}");
        assert!(text.contains("asked =") && text.contains("check ="), "{text}");
        assert!(app.selected.is_empty());

        // Nodes written one in the other, and their owner's other pins.
        app.delete_nodes("door", &BTreeSet::from(["check.if".to_owned(), "check.if.x".to_owned()]));
        assert!(written(&mut app).contains("if = true"));
    }

    /// A `parent` node isn't called `parent`: in a pin that's the entity's
    /// parent, and the scene wouldn't read.
    #[test]
    fn a_new_node_gets_a_name_the_engine_takes() {
        let mut app = app();
        let parent = catalogue::op("parent").unwrap();
        app.add_node(parent, pos2(0.0, 0.0));
        written(&mut app); // the file has it: the next one is named beside it
        app.add_node(parent, pos2(0.0, 0.0));
        let text = written(&mut app);
        assert!(text.contains(r#"parent_node = { op = "parent""#) && text.contains("parent_node_2 = "), "{text}");
        let scene: toml::Table = toml::from_str(&text).unwrap();
        okami_behaviour::Graph::read(scene["behaviours"]["door"].as_table().unwrap()).unwrap();
    }

    /// Variables are their nodes: made with one, renamed everywhere, gone
    /// with the last; no list of them besides.
    #[test]
    fn a_variable_is_its_nodes() {
        let mut app = app();
        // New: a variable starting at 0 and a node reading it, one change.
        app.new_variable(pos2(0.0, 0.0));
        let text = written(&mut app);
        assert!(text.contains("var = 0.0"), "{text}");
        assert!(text.contains(r#"op = "get_var", var = "var""#), "{text}");
        app.receive(&scene(&text));
        let item = app.item().unwrap();
        assert_eq!(item.variable.as_ref().map(|v| (v.name.as_str(), v.value.as_str())), Some(("var", "0.0")));
        assert_eq!(item.title, "var");

        // Renamed: its starting value, every node of it, an entity's own value;
        // not an animation that happens to share the name.
        let text = text.replace("graph = \"door\"", "run = [{ graph = \"door\", open = true }]");
        let text = text.replace("reply = {", "spin = { op = \"play\", animation = \"open\" }\nreply = {");
        app.receive(&scene(&text));
        app.apply(BehaviourEdit::RenameVariable { behaviour: "door".into(), from: "open".into(), to: "shut".into() });
        let renamed = written(&mut app);
        assert!(renamed.contains("shut = false") && !renamed.contains("open = false"), "{renamed}");
        assert!(renamed.contains(r#"x = "shut""#) && renamed.contains(r#"var = "shut""#), "{renamed}");
        assert!(renamed.contains("shut = true"), "the entity's own value: {renamed}");
        assert!(renamed.contains(r#"animation = "open""#), "{renamed}");

        // The last node of `var` deleted: the variable goes with it.
        app.receive(&scene(&renamed));
        app.apply(BehaviourEdit::DeleteNode { behaviour: "door".into(), node: "get_var".into() });
        let pruned = written(&mut app);
        assert!(!pruned.contains("var = 0.0"), "{pruned}");
        assert!(pruned.contains("shut = false"), "one still named stays: {pruned}");
    }

    /// A variable no `[variables]` lists, only its nodes: listed, no value yet.
    #[test]
    fn a_variable_named_only_by_its_nodes_is_listed() {
        let text = "[behaviours.b.nodes]\nt = { op = \"on_tick\", then = \"s\" }\ns = { op = \"set_var\", var = \"n\", value = 1 }\n";
        let mut app = BehavioursApp::new();
        app.receive(&scene(text));
        assert!(app.shown.error.is_none(), "{:?}", app.shown.error);
        assert_eq!(app.shown.variables, [("n".to_owned(), String::new())]);
    }

    /// Nodes are titled by what they do, not a name; a comment is theirs.
    #[test]
    fn nodes_are_titled_by_what_they_do_and_take_comments() {
        let mut app = app();
        let title = |app: &BehavioursApp, p: &str| app.shown.nodes[node_index(app, p)].title().0;
        assert_eq!(title(&app, "asked"), "open", "the signal it gets");
        assert_eq!(title(&app, "mark"), "open", "the variable it sets");
        assert_eq!(title(&app, "reply"), "opened", "the signal it sends");
        assert_eq!(title(&app, "check"), "branch");
        app.apply(BehaviourEdit::SetComment { behaviour: "door".into(), node: "check".into(), text: "only once".into() });
        let text = written(&mut app);
        assert!(text.contains(r#"comment = "only once""#), "{text}");
        app.receive(&scene(&text));
        assert!(app.shown.error.is_none(), "the reader allows it: {:?}", app.shown.error);
        assert_eq!(app.shown.nodes[node_index(&app, "check")].comment(), Some("only once"));
    }

    #[test]
    fn moving_one_node_leaves_the_others_where_they_were() {
        let mut app = app();
        let before = app.places.clone();
        // mark sits above reply in their column; dragged away, reply mustn't move up.
        let mark = node_index(&app, "mark");
        app.places[mark] += vec2(40.0, 300.0);
        app.save_moves();
        let text = written(&mut app);
        assert!(text.contains("[behaviours.door.places]"), "{text}");
        for (i, n) in app.shown.nodes.iter().enumerate() {
            let want = if i == mark { before[i] + vec2(40.0, 300.0) } else { before[i] };
            assert!(app.places[i].distance(want) < 1.0, "{} at {:?}, was {:?}", n.path, app.places[i], want);
        }
        // Nothing moved since: nothing written.
        app.save_moves();
        assert!(app.take_outgoing().is_empty());
    }

    #[test]
    fn wiring_adds_to_then_and_names_an_inline_node_first() {
        let mut app = app();
        // asked's `then` (output 0) → reply's exec input (input 0): appended.
        let pin = |node, pin, output| PinRef { node, pin, output };
        app.wire(pin(node_index(&app, "asked"), 0, true), pin(node_index(&app, "reply"), 0, false));
        let text = written(&mut app);
        assert!(text.contains(r#"asked = { op = "on", signal = "open", then = ["check", "reply"] }"#), "{text}");

        // The inline `not`'s value → reply's `value` (input 2: exec, `to`, `value`): hoisted.
        let not = node_index(&app, "check.if");
        let reply = node_index(&app, "reply");
        app.wire(pin(not, 0, true), pin(reply, 2, false));
        let text = written(&mut app);
        assert!(text.contains(r#"if = "check_if""#), "{text}");
        assert!(text.contains(r#"check_if = { op = "not", x = "open" }"#), "{text}");
        assert!(text.contains(r#"value = "check_if""#), "{text}");
        assert!(text.contains("[behaviours.door.places]"), "{text}");
        // It reads.
        let table: toml::Table = text.parse().unwrap();
        Graph::read(table["behaviours"]["door"].as_table().unwrap()).unwrap();
    }

    /// A game's block: a node with no pins and no complaint until the game
    /// says what it is, then one with its pins, wired by its outputs' names.
    #[test]
    fn a_games_blocks_come_with_the_game() {
        let mut app = BehavioursApp::new();
        let text = "[behaviours.go.nodes]\nt = { op = \"on_tick\", then = \"hop\" }\nway = { op = \"test_way\", to = 1 }\nhop = { op = \"test_hop\", to = 0, signal = \"x\" }\n";
        app.receive(&scene(text));
        assert_eq!(app.shown.error, None);
        assert!(app.shown.nodes.iter().any(|n| n.path == "way" && n.info.is_none()));
        let way = serde_json::json!({ "op": "test_way", "inputs": [{ "name": "to" }], "outputs": ["found", "next"], "doc": "A way." });
        app.receive(&serde_json::json!({ "type": "blocks", "blocks": [way] }).to_string());
        assert!(app.shown.error.as_deref().is_some_and(|e| e.contains("no node does `test_hop`")), "{:?}", app.shown.error);
        let hop = serde_json::json!({ "op": "test_hop", "action": true, "doc": "Hop.",
            "inputs": [{ "name": "to" }, { "name": "signal", "text": true }] });
        app.receive(&serde_json::json!({ "type": "blocks", "blocks": [way, hop] }).to_string());
        assert_eq!(app.shown.error, None);
        let at = |path: &str| app.shown.nodes.iter().position(|n| n.path == path).unwrap();
        let (way, hop) = (at("way"), at("hop"));
        // Its second output, onto the action's first value (row 1, under the exec pin).
        app.take_outgoing();
        app.wire(PinRef { node: way, pin: 1, output: true }, PinRef { node: hop, pin: 1, output: false });
        let text = written(&mut app);
        assert!(text.contains("to = \"way.next\""), "{text}");
    }

    /// A loop through a block that takes time reads, and is laid out along
    /// its way there, the wire back left out.
    #[test]
    fn a_loop_through_a_block_that_takes_time() {
        let mut app = BehavioursApp::new();
        let text = "[behaviours.go.nodes]\na = { op = \"on\", signal = \"go\", then = \"walk\" }\n\
            walk = { op = \"test_wait\", then = \"check\" }\n\
            check = { op = \"branch\", if = true, then = \"walk\", else = \"done\" }\ndone = { op = \"sequence\" }\n";
        let scene = scene(text);
        app.receive(&scene);
        assert_eq!(app.shown.error, None, "nor before the game says what it is");
        let wait = serde_json::json!({ "op": "test_wait", "action": true, "waits": true });
        app.receive(&serde_json::json!({ "type": "blocks", "blocks": [wait] }).to_string());
        assert_eq!(app.shown.error, None);
        let x: Vec<f32> = ["a", "walk", "check", "done"].iter().map(|n| app.places[node_index(&app, n)].x).collect();
        assert_eq!(x, [0.0, COLUMN, 2.0 * COLUMN, 3.0 * COLUMN]);
    }

    /// The game's signals and enums, defined in Rust: one it hasn't is
    /// said, and the form offers those it has.
    #[test]
    fn name_pins_offer_what_there_is() {
        let mut app = BehavioursApp::new();
        let text = "[[state]]\nmachine = \"m\"\nname = \"a\"\n[[state]]\nmachine = \"other\"\nname = \"c\"\n[[transition]]\nmachine = \"m\"\nfrom = \"a\"\nto = \"b\"\ntrigger = \"roll\"\n\
            [behaviours.go.nodes]\nasked = { op = \"on\", signal = \"mvoe\", then = [\"turn\", \"fire\", \"set\"] }\n\
            turn = { op = \"test_choose\", way = \"left\", signal = \"done\" }\n\
            fire = { op = \"fire\", machine = \"m\", trigger = \"roll\" }\n\
            set = { op = \"set\", component = \"Standing\", field = \"on\", value = 1 }\n\
            state = { op = \"in_state\", machine = \"m\", state = \"a\" }\n\
            way = { op = \"find_path\", graph = \"self\", from = 0, to = 0, costs = \"dry\" }\n";
        app.receive(&scene(text));
        assert_eq!(app.shown.error, None, "the game isn't up: nobody knows its signals");
        app.receive(
            &serde_json::json!({ "type": "blocks", "tags": ["player"],
                "signals": [{ "name": "move", "doc": "Go there." }, { "name": "done" }],
                "game_enums": { "costs": [{ "name": "dry" }, { "name": "open" }] },
                "fields": { "Standing": ["on"], "Transform": [] },
                "blocks": [{ "op": "test_choose", "action": true, "inputs": [
                    { "name": "way", "text": true, "choices": [{ "name": "left" }, { "name": "right" }] },
                    { "name": "signal", "text": true, "signal": true }] }] })
            .to_string(),
        );
        assert_eq!(app.shown.error.as_deref(), Some("node `asked`: there's no signal `mvoe`: the game's are move, done"));
        let options = |app: &mut BehavioursApp, node: &str, pin: &str| -> Vec<String> {
            app.selected = BTreeSet::from([node.into()]);
            let pins = app.item().unwrap().pins;
            pins.into_iter().find(|p| p.name == pin).unwrap().options.into_iter().map(|c| c.name).collect()
        };
        assert_eq!(options(&mut app, "asked", "signal"), ["move", "done"]);
        assert_eq!(options(&mut app, "turn", "way"), ["left", "right"]);
        assert_eq!(options(&mut app, "turn", "signal"), ["move", "done"]);
        assert_eq!(options(&mut app, "fire", "trigger"), ["roll"]);
        assert_eq!(options(&mut app, "state", "state"), ["a"], "its machine's");
        assert_eq!(options(&mut app, "set", "component"), ["Standing", "Transform"]);
        assert_eq!(options(&mut app, "set", "field"), ["on"]);
        assert_eq!(options(&mut app, "way", "costs"), ["dry", "open"]);
        assert_eq!(options(&mut app, "way", "algorithm"), ["a_star", "dijkstra"]);

        // A new node has one there is.
        app.take_outgoing();
        app.add_node_with(catalogue::op("on").unwrap(), Pos2::ZERO, None);
        assert!(written(&mut app).contains(r#"on = { op = "on", signal = "move" }"#), "{}", app.text);
    }

    /// A variable read by name is a get node, wired in; written out as one
    /// when it's wired elsewhere or edited; get and set nodes are added
    /// for a variable.
    #[test]
    fn variables_are_nodes() {
        let mut app = app();
        let get = node_index(&app, "check.if.x");
        assert_eq!(app.shown.nodes[get].op, "get_var");
        let item = |app: &mut BehavioursApp, node: &str| {
            app.selected = BTreeSet::from([node.into()]);
            app.item().unwrap()
        };
        let not = item(&mut app, "check.if");
        assert_eq!(not.pins[0].wired.as_deref(), Some("check.if.x"), "the `not`'s x is wired from it");

        // Its var edited in Properties: the read written as a get node.
        app.apply(BehaviourEdit::SetPin { behaviour: "door".into(), node: "check.if.x".into(), pin: "var".into(), value: "open".into() });
        let text = written(&mut app);
        assert!(text.contains(r#"x = { op = "get_var", var = "open" }"#), "{text}");
        assert_eq!(app.shown.nodes[node_index(&app, "check.if.x")].op, "get_var");

        // Wired to reply's value: named, as a get node.
        let pin = |node, pin, output| PinRef { node, pin, output };
        let (get, reply) = (node_index(&app, "check.if.x"), node_index(&app, "reply"));
        app.wire(pin(get, 0, true), pin(reply, 2, false));
        let text = written(&mut app);
        assert!(text.contains(r#"check_if_x = { op = "get_var", var = "open" }"#), "{text}");
        assert!(text.contains(r#"value = "check_if_x""#), "{text}");

        // Get and set nodes added for it, named after it.
        app.add_variable_node("open", false, pos2(0.0, 0.0));
        let text = written(&mut app);
        assert!(text.contains(r#"get_open = { op = "get_var", var = "open" }"#), "{text}");
        app.add_variable_node("open", true, pos2(0.0, 0.0));
        let text = written(&mut app);
        assert!(text.contains(r#"set_open = { op = "set_var", var = "open", value = 0 }"#), "{text}");
        let table: toml::Table = text.parse().unwrap();
        Graph::read(table["behaviours"]["door"].as_table().unwrap()).unwrap();
    }

    #[test]
    fn adding_renaming_and_deleting_nodes() {
        let mut app = app();
        app.add_node(catalogue::op("play").unwrap(), pos2(10.0, 20.0));
        let text = written(&mut app);
        assert!(text.contains(r#"play = { op = "play", animation = "animation" }"#), "{text}");
        assert!(text.contains("play = [10, 20]"), "{text}");

        app.apply(BehaviourEdit::RenameNode { behaviour: "door".into(), node: "asked".into(), to: "knock".into() });
        let text = written(&mut app);
        assert!(text.contains(r#"knock = { op = "on""#) && text.contains(r#"to = "knock.from""#), "{text}");

        app.apply(BehaviourEdit::DeleteNode { behaviour: "door".into(), node: "mark".into() });
        let text = written(&mut app);
        assert!(!text.contains("mark ="), "{text}");
        assert!(text.contains(r#"then = "reply""#), "the `then` loses it: {text}");

        app.apply(BehaviourEdit::DeleteNode { behaviour: "door".into(), node: "check.if".into() });
        let text = written(&mut app);
        assert!(text.contains("if = true"), "an inline one: its pin back to a default: {text}");
    }

    #[test]
    fn pins_are_set_from_the_form() {
        let mut app = app();
        let set = |app: &mut BehavioursApp, node: &str, pin: &str, value: &str| {
            app.apply(BehaviourEdit::SetPin { behaviour: "door".into(), node: node.into(), pin: pin.into(), value: value.into() });
            written(app)
        };
        assert!(set(&mut app, "reply", "value", "[0, 1, 0]").contains("value = [0, 1, 0]"));
        assert!(set(&mut app, "reply", "to", "parent").contains(r#"to = "parent""#));
        assert!(set(&mut app, "reply", "signal", "done").contains(r#"signal = "done""#));
        // An optional pin emptied is left out.
        let text = set(&mut app, "reply", "value", "");
        assert!(!text.contains("reply = { op = \"send\", signal = \"opened\", to = \"asked.from\", value"), "{text}");
    }

    #[test]
    fn behaviours_are_added_renamed_and_deleted_with_their_entities() {
        let mut app = app();
        app.rename_behaviour("door", "gate");
        let text = written(&mut app);
        assert!(text.contains("[behaviours.gate.nodes]") && text.contains(r#"graph = "gate""#), "{text}");
        app.delete_behaviour("gate");
        let text = written(&mut app);
        assert!(!text.contains("behaviours.gate") && !text.contains("[entity.Behaviour]"), "{text}");
        app.add_behaviour();
        let text = written(&mut app);
        assert!(text.contains("[behaviours.behaviour.nodes]"), "{text}");
    }

    /// Entities running several behaviours (a `run` list) follow too, and
    /// their own values of a variable go with it.
    #[test]
    fn run_lists_follow_renames_deletes_and_variables() {
        let mut app = BehavioursApp::new();
        let text = SCENE.replace(
            "[entity.Behaviour]\ngraph = \"door\"",
            "[entity.Behaviour]\nrun = [{ graph = \"door\", open = true }, { graph = \"lamp\" }]",
        ) + "\n[behaviours.lamp.nodes]\n";
        app.receive(&scene(&text));
        app.take_outgoing();
        app.rename_behaviour("door", "gate");
        let text = written(&mut app);
        assert!(text.contains(r#"run = [{ graph = "gate", open = true }, { graph = "lamp" }]"#), "{text}");
        // Its default becomes a number: the entity's `true` no longer fits, and goes.
        app.set_variable("open", Some("0"));
        let text = written(&mut app);
        assert!(text.contains(r#"run = [{ graph = "gate" }, { graph = "lamp" }]"#), "{text}");
        app.delete_behaviour("gate");
        let text = written(&mut app);
        assert!(text.contains(r#"run = [{ graph = "lamp" }]"#), "{text}");
    }

    #[test]
    fn the_selection_goes_to_properties() {
        let mut app = app();
        app.selected = BTreeSet::from(["reply".into()]);
        app.send_select();
        let out = app.take_outgoing();
        let v: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(v["type"], "select");
        assert_eq!(v["item"]["op"], "send");
        let pins = v["item"]["pins"].as_array().unwrap();
        let to = pins.iter().find(|p| p["name"] == "to").unwrap();
        assert_eq!(to["wired"], "asked.from");
        assert_eq!(v["item"]["variables"], serde_json::json!(["open"]));
        // An `entity` node's name: one of the scene's.
        let info = catalogue::op("entity").unwrap();
        let node = Node { path: "e".into(), op: "entity".into(), info: Some(info), table: toml::Table::new() };
        let names: Vec<String> = app.options(&node, &info.inputs[0]).into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["door"]);
    }

    #[test]
    fn show_picks_a_behaviour_and_the_scenes_machines_reach_the_form() {
        let mut app = BehavioursApp::new();
        let text = format!("{SCENE}\n[behaviours.lamp.nodes]\ngo = {{ op = \"on_tick\" }}\n[[machine]]\nname = \"show\"\n");
        app.receive(&scene(&text));
        assert_eq!(app.shown_name.as_deref(), Some("door"));
        app.receive(&serde_json::json!({ "type": "show", "name": "lamp" }).to_string());
        assert_eq!(app.shown_name.as_deref(), Some("lamp"));
        assert_eq!(app.scene.machines, ["show"]);
        app.receive(&serde_json::json!({ "type": "show", "name": "nothing" }).to_string());
        assert_eq!(app.shown_name.as_deref(), Some("lamp"));
    }

    /// Zoomed in, nothing the graph shows is a stretched (blurry) egui
    /// widget: no text is taller than the size it was laid out at.
    #[test]
    fn no_text_is_stretched_zoomed_in() {
        let mut app = app();
        let ctx = egui::Context::default();
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0)));
        let mut output = egui::FullOutput::default();
        for _ in 0..3 {
            app.canvas.set_view_rect(egui::Rect::from_min_size(Pos2::ZERO, vec2(400.0, 260.0)));
            output = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| app.ui(ui));
            output.textures_delta.clear();
        }
        let mut texts = Vec::new();
        for shape in &output.shapes {
            let egui::Shape::Text(text) = &shape.shape else { continue };
            let Some(section) = text.galley.job.sections.first() else { continue };
            for row in &text.galley.rows {
                assert!(row.size.y < 1.7 * section.format.font_id.size, "stretched: {:?}", text.galley.text());
            }
            texts.push(text.galley.text().to_owned());
        }
        assert!(texts.iter().any(|t| t.contains("then")), "{texts:?}");
    }
}
