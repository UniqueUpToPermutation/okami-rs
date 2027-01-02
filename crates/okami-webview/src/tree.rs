//! The **Animation Tree** editor (docs/design/third-person.md §6): a custom
//! editor for `*.animation.toml`. The tree's nodes are on the graph canvas the
//! other graph views use, what's blended into what from left to right, and the
//! tree runs here as it would on a character ([`Tree::advance`]), so each node
//! shows how much of it plays now. At the left are the tree's parameters, to
//! try it with; at the top right the character, posed by the project's helper
//! as the tree here says ([`LivePreview::pose`]).
//!
//! - A node that blends draws its points: drag in it to go anywhere between
//!   them. A node of states opens on a double-click: a graph of its own, its
//!   states and transitions.
//! - Dragging from a node's output to another's input makes it a part of that.
//! - What's selected has its settings in the Properties view, which sends
//!   its edits here: this view alone changes the text ([`crate::tree_text`]).
//!
//! ```text
//! extension ──tree { file, text } · text { text } · models { models }
//!             · tree_edit { edit } · preview { event }──▶ Animation Tree
//!           ◀──edit { before, after } · select { item } · show_properties
//!              · preview_command { command }· preview_start──
//! ```

use std::collections::{BTreeMap, HashMap};

use egui::{Align2, Color32, FontId, Label, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2};
use okami_animation::{
    Value,
    machine::ANY,
    tree::{
        AmountTable, Measured, Node, NodeTable, ParameterTable, PartTable, TestTable, Tree, TreeFile, TreeState, TreeTransitionTable,
        state_place,
    },
    tree_edit::TreeEdit,
};
use okami_ui::{
    NumberLook,
    canvas::{
        CanvasNode, CanvasText, CanvasViewer, CanvasWire, GraphCanvas, NODE_INSET, NodeFrame, NodeHeader, NodeState, PIN_LABEL_SIZE,
        PinLook, PinRef, PinShape, ROW_HEIGHT, SUBTITLE_SIZE, heading_fill, node_stroke,
    },
    icons,
};
use serde::{Deserialize, Serialize};

use crate::{
    graph_bar::graph_bar_end,
    live_preview::{LivePreview, PreviewCommand, PreviewEvent},
    settings_ui::{self, icon_button},
    tree_text,
};

/// Between a node and what it's made of, when the file doesn't say where they are.
const STEP: Vec2 = vec2(300.0, 40.0);
/// The same of states.
const STATE_STEP: Vec2 = vec2(310.0, 130.0);
/// The longest step the tree takes (a stalled frame doesn't jump).
const LONGEST_STEP: f32 = 0.1;
/// How wide the nodes' contents are.
const WIDTH: f32 = 176.0;
/// Less than this of a node isn't seen.
const SEEN: f32 = 0.005;
/// What plays.
const PLAYING: Color32 = Color32::from_rgb(120, 200, 120);
/// Where it starts, and what comes out.
const START: Color32 = Color32::from_rgb(80, 130, 210);

/// What the extension read from a glTF file the tree plays clips of.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelInfo {
    pub clips: Vec<ClipInfo>,
    pub joints: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipInfo {
    pub name: String,
    pub seconds: f32,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum TreeMessage {
    Tree { file: String, text: String },
    /// Changed elsewhere (the text editor, an undo).
    Text { text: String },
    /// By the files' paths, as the tree names them.
    Models { models: HashMap<String, ModelInfo> },
    /// From the Properties view.
    TreeEdit { edit: TreeEdit },
    Preview { event: PreviewEvent },
    #[serde(other)]
    Unknown,
}

/// What's selected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TreeSelection {
    /// Nothing in it: what's said of all of it.
    Tree,
    Node { node: String },
    State { node: String, state: String },
    Transition { node: String, index: usize },
    Parameter { parameter: String },
}

/// What the Properties view shows, and all it needs for that.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TreeItem {
    pub path: String,
    pub selected: TreeSelection,
    pub file: TreeFile,
    /// Those of the tree's `clips` file.
    pub model: ModelInfo,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum TreeRequest<'a> {
    /// The file's text, as edited here.
    Edit { before: &'a str, after: &'a str },
    Select { item: Box<TreeItem> },
    ShowProperties,
    PreviewCommand { command: PreviewCommand },
    PreviewStart,
}

/// The Animation Tree editor.
pub struct AnimationTreeApp {
    path: String,
    text: String,
    /// The file as last read: kept while its text doesn't read.
    file: Option<TreeFile>,
    /// The tree as it plays; `Err`: why it doesn't.
    tree: Result<Tree, String>,
    models: HashMap<String, ModelInfo>,
    /// What the parameters were set to here, to try the tree.
    tried: BTreeMap<String, Value>,
    state: TreeState,
    playing: bool,
    /// The node whose states are shown; `None`: the tree.
    inside: Option<String>,
    canvas: GraphCanvas,
    /// Each node's place, and as the file has it (to tell what was moved).
    places: Vec<Pos2>,
    settled: Vec<Pos2>,
    selected: TreeSelection,
    last_select: Option<String>,
    live: LivePreview,
    fit: Option<u8>,
    /// Why the last edit wasn't made.
    refused: Option<String>,
    /// A new parameter's name, as being typed.
    typed: String,
    outgoing: Vec<String>,
}

impl Default for AnimationTreeApp {
    fn default() -> Self {
        Self::new()
    }
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// A name none of `taken` is, from `base`.
fn unique<'a>(taken: impl Iterator<Item = &'a String> + Clone, base: &str) -> String {
    let name = |i: usize| if i == 1 { base.to_owned() } else { format!("{base}_{i}") };
    (1..).map(name).find(|n| !taken.clone().any(|t| t == n)).unwrap_or_default()
}

/// A parameter as it starts.
pub(crate) fn starts_as(table: &ParameterTable) -> Value {
    match table {
        ParameterTable::Value(value) => *value,
        ParameterTable::More(more) => more.value.unwrap_or(match more.from {
            Some(Measured::Velocity) => Value::vector(&[0.0, 0.0]).unwrap_or(Value::number(0.0)),
            _ => Value::number(0.0),
        }),
    }
}

/// What kind of node it is, and its icon.
pub(crate) fn kind_of(table: &NodeTable) -> (&'static str, char) {
    let (kind, icon) = match table {
        NodeTable::Clip { .. } => ("clip", "play-circle"),
        NodeTable::Blend { .. } => ("blend", "graph-line"),
        NodeTable::Blend2d { .. } => ("blend 2D", "graph-scatter"),
        NodeTable::States { .. } => ("states", "type-hierarchy-sub"),
        NodeTable::Layer { .. } => ("layer", "layers"),
        NodeTable::Look { .. } => ("look", "eye"),
    };
    (kind, icons::by_name(icon).unwrap_or(icons::CIRCLE_FILLED))
}

/// What a part plays, in a word.
pub(crate) fn plays(part: &PartTable) -> &str {
    part.node.as_deref().or(part.clip.as_deref()).unwrap_or("nothing")
}

/// What a transition waits for, in words.
pub(crate) fn waits_for(t: &TreeTransitionTable) -> String {
    let mut all: Vec<String> = t
        .when
        .iter()
        .map(|(name, test)| match test {
            TestTable::Is(true) => name.clone(),
            TestTable::Is(false) => format!("not {name}"),
            TestTable::Within(w) => match (w.above, w.below) {
                (Some(a), Some(b)) => format!("{a} < {name} < {b}"),
                (Some(a), None) => format!("{name} > {a}"),
                (None, Some(b)) => format!("{name} < {b}"),
                (None, None) => name.clone(),
            },
        })
        .collect();
    if t.on_finish {
        all.push("finished".into());
    }
    if all.is_empty() { "never".into() } else { all.join(", ") }
}

/// An input pin of a node: which part of it a wire goes to.
#[derive(Debug, Clone, PartialEq)]
enum Part {
    /// A blend's point.
    Point(usize),
    State(String),
    Base,
    Over,
    /// Another point, or state.
    New,
}

/// The parts of a node that are nodes, each with that node, and last where
/// another can be wired in.
fn inputs(table: &NodeTable) -> Vec<(Part, Option<&str>)> {
    match table {
        NodeTable::Clip { .. } => Vec::new(),
        NodeTable::Blend { points, .. } | NodeTable::Blend2d { points, .. } => {
            let nodes = points.iter().enumerate().filter_map(|(i, p)| Some((Part::Point(i), Some(p.node.as_deref()?))));
            nodes.chain([(Part::New, None)]).collect()
        }
        NodeTable::States { states, .. } => {
            let nodes = states.iter().filter_map(|(name, p)| Some((Part::State(name.clone()), Some(p.node.as_deref()?))));
            nodes.chain([(Part::New, None)]).collect()
        }
        NodeTable::Layer { base, over, .. } => vec![(Part::Base, Some(base)), (Part::Over, Some(over))],
        NodeTable::Look { base, .. } => vec![(Part::Base, Some(base))],
    }
}

/// How many nodes each is from the one shown; those it's not made of, 0.
fn depths(file: &TreeFile) -> BTreeMap<&str, usize> {
    let mut depths: BTreeMap<&str, usize> = file.nodes.keys().map(|n| (n.as_str(), 0)).collect();
    // (A tree that goes round ends too.)
    for _ in 0..file.nodes.len() {
        let mut moved = false;
        for (name, table) in &file.nodes {
            let next = depths[name.as_str()] + 1;
            for (_, part) in inputs(table) {
                if let Some(depth) = part.and_then(|p| depths.get_mut(p))
                    && *depth < next
                    && next < file.nodes.len()
                {
                    *depth = next;
                    moved = true;
                }
            }
        }
        if !moved {
            break;
        }
    }
    depths
}

/// How many transitions each state is from `initial`, those that can be got to.
fn steps<'a>(initial: &'a str, transitions: &'a [TreeTransitionTable]) -> BTreeMap<&'a str, usize> {
    let mut steps = BTreeMap::from([(initial, 0)]);
    let mut now = vec![initial];
    for step in 1.. {
        let from = |t: &&TreeTransitionTable| t.from == ANY || now.contains(&t.from.as_str());
        let mut next: Vec<&str> = transitions.iter().filter(from).map(|t| t.to.as_str()).collect();
        next.retain(|to| !steps.contains_key(to));
        steps.extend(next.iter().map(|to| (*to, step)));
        if next.is_empty() {
            break;
        }
        now = next;
    }
    steps
}

/// About how tall a node is drawn.
fn height(table: &NodeTable) -> f32 {
    let rows = inputs(table).len() as f32 * ROW_HEIGHT;
    rows + match table {
        NodeTable::Clip { .. } => 60.0,
        NodeTable::Blend { .. } => 130.0,
        NodeTable::Blend2d { .. } => 290.0,
        NodeTable::States { states, .. } => 50.0 + states.len() as f32 * 20.0,
        _ => 70.0,
    }
}

impl AnimationTreeApp {
    pub fn new() -> Self {
        Self {
            path: String::new(),
            text: String::new(),
            file: None,
            tree: Err(String::new()),
            models: HashMap::new(),
            tried: BTreeMap::new(),
            state: TreeState::default(),
            playing: true,
            inside: None,
            canvas: GraphCanvas::new("okami-animation-tree").with_wiring(),
            places: Vec::new(),
            settled: Vec::new(),
            selected: TreeSelection::Tree,
            last_select: None,
            live: LivePreview::default(),
            fit: Some(2),
            refused: None,
            typed: String::new(),
            outgoing: Vec::new(),
        }
    }

    pub fn receive(&mut self, json: &str) {
        match serde_json::from_str::<TreeMessage>(json) {
            Ok(TreeMessage::Tree { file, text }) => {
                self.path = file;
                self.read(text);
            }
            Ok(TreeMessage::Text { text }) => {
                if text != self.text {
                    self.read(text);
                }
            }
            Ok(TreeMessage::Models { models }) => {
                self.models = models;
                self.send_select();
            }
            Ok(TreeMessage::TreeEdit { edit }) => self.edit(&[edit]),
            Ok(TreeMessage::Preview { event }) => self.live.receive(event),
            Ok(TreeMessage::Unknown) => {}
            Err(e) => self.refused = Some(format!("couldn't read a message: {e}")),
        }
    }

    pub fn take_outgoing(&mut self) -> Vec<String> {
        for command in self.live.take_commands() {
            self.outgoing.push(json(&TreeRequest::PreviewCommand { command }));
        }
        std::mem::take(&mut self.outgoing)
    }

    /// The file is this now.
    fn read(&mut self, text: String) {
        match tree_text::read(&text) {
            Ok(file) => {
                self.tree = file.build();
                self.file = Some(file);
            }
            Err(why) => self.tree = Err(why),
        }
        self.text = text;
        self.keep_up();
    }

    /// What's shown and selected, in the file as it is now.
    fn keep_up(&mut self) {
        let Some(file) = &self.file else { return };
        let states = |node: &str| matches!(file.nodes.get(node), Some(NodeTable::States { .. }));
        if self.inside.as_deref().is_some_and(|node| !states(node)) {
            self.inside = None;
            self.fit = Some(2);
        }
        let there = match &self.selected {
            TreeSelection::Tree => true,
            TreeSelection::Node { node } => file.nodes.contains_key(node),
            TreeSelection::State { node, state } => matches!(file.nodes.get(node), Some(NodeTable::States { states, .. }) if states.contains_key(state)),
            TreeSelection::Transition { node, index } => {
                matches!(file.nodes.get(node), Some(NodeTable::States { transitions, .. }) if *index < transitions.len())
            }
            TreeSelection::Parameter { parameter } => file.parameters.contains_key(parameter),
        };
        if !there {
            self.selected = TreeSelection::Tree;
        }
        self.tried.retain(|name, value| file.parameters.get(name).is_some_and(|p| starts_as(p).same_shape(value)));
        if let Ok(tree) = &self.tree
            && !tree.fits(&self.state)
        {
            self.state = tree.start(&self.values(tree));
        }
        self.lay_out();
        self.send_select();
    }

    /// The parameters as tried.
    fn values(&self, tree: &Tree) -> Vec<Value> {
        tree.parameters.iter().map(|p| self.tried.get(&p.name).copied().unwrap_or(p.value)).collect()
    }

    /// Make `edits`, as one: written into the text, comments kept.
    fn edit(&mut self, edits: &[TreeEdit]) {
        let after = edits.iter().try_fold(self.text.clone(), |text, edit| tree_text::edited(&text, edit));
        match after {
            Ok(after) if after != self.text => {
                // What it renames stays selected.
                for edit in edits {
                    self.follow(edit);
                }
                let before = std::mem::take(&mut self.text);
                self.outgoing.push(json(&TreeRequest::Edit { before: &before, after: &after }));
                self.refused = None;
                self.read(after);
            }
            Ok(_) => {}
            Err(why) => self.refused = Some(why),
        }
    }

    fn follow(&mut self, edit: &TreeEdit) {
        let swap = |name: &mut String, from: &str, to: &str| {
            if name == from {
                *name = to.to_owned();
            }
        };
        match edit {
            TreeEdit::RenameNode { node: from, to } => {
                if let Some(inside) = &mut self.inside {
                    swap(inside, from, to);
                }
                match &mut self.selected {
                    TreeSelection::Node { node } | TreeSelection::State { node, .. } | TreeSelection::Transition { node, .. } => swap(node, from, to),
                    _ => {}
                }
            }
            TreeEdit::RenameState { node, state: from, to } => {
                if let TreeSelection::State { node: of, state } = &mut self.selected
                    && of == node
                {
                    swap(state, from, to);
                }
            }
            TreeEdit::RenameParameter { parameter: from, to } => {
                if let Some(value) = self.tried.remove(from) {
                    self.tried.insert(to.clone(), value);
                }
                if let TreeSelection::Parameter { parameter } = &mut self.selected {
                    swap(parameter, from, to);
                }
            }
            TreeEdit::DeleteTransition { .. } => self.selected = TreeSelection::Tree,
            _ => {}
        }
    }

    fn select(&mut self, selected: TreeSelection) {
        self.selected = selected;
        self.send_select();
    }

    /// Tell Properties what's selected, when that (or what's said of it) changed.
    fn send_select(&mut self) {
        let Some(file) = &self.file else { return };
        let model = file.clips.as_ref().and_then(|path| self.models.get(path)).cloned().unwrap_or_default();
        let item = TreeItem { path: self.path.clone(), selected: self.selected.clone(), file: file.clone(), model };
        let text = json(&TreeRequest::Select { item: Box::new(item) });
        if self.last_select.as_ref() != Some(&text) {
            self.last_select = Some(text.clone());
            self.outgoing.push(text);
        }
    }

    /// How long clip `clip` of the tree is, in seconds.
    fn length(models: &HashMap<String, ModelInfo>, tree: &Tree, clip: usize) -> f32 {
        let found = tree.clips.get(clip).and_then(|clip| {
            let (file, name) = clip.path.split_once("#anim.")?;
            models.get(file)?.clips.iter().find(|c| c.name == name)
        });
        found.map_or(1.0, |c| c.seconds.max(0.01))
    }

    fn advance(&mut self, dt: f32) {
        let Ok(tree) = &self.tree else { return };
        let values = self.values(tree);
        tree.advance(&mut self.state, dt.clamp(0.0, LONGEST_STEP), &values, |clip| Self::length(&self.models, tree, clip));
    }

    fn restart(&mut self) {
        if let Ok(tree) = &self.tree {
            self.state = tree.start(&self.values(tree));
        }
    }

    /// The names of what the graph shows, in its order: the tree's nodes, or
    /// a node's states and, if anything goes from any, [`ANY`].
    fn shown(&self) -> Vec<String> {
        let Some(file) = &self.file else { return Vec::new() };
        match self.inside.as_ref().and_then(|node| file.nodes.get(node)) {
            Some(NodeTable::States { states, transitions, .. }) => {
                let any = transitions.iter().any(|t| t.from == ANY).then(|| ANY.to_owned());
                states.keys().cloned().chain(any).collect()
            }
            _ => file.nodes.keys().cloned().collect(),
        }
    }

    /// What the file calls the place of `name` in the graph shown.
    fn place_name(&self, name: &str) -> String {
        self.inside.as_ref().map_or(name.to_owned(), |node| state_place(node, name))
    }

    /// Each node's place: the file's, else by what it's a part of.
    fn lay_out(&mut self) {
        let Some(file) = &self.file else { return };
        let given = |name: &str| file.layout.get(&self.place_name(name)).map(|[x, y]| pos2(*x, *y));
        let names = self.shown();
        let places: Vec<Pos2> = if self.inside.is_some() {
            // By how many transitions it takes to get there, from where it starts.
            let steps = match self.inside.as_ref().and_then(|node| file.nodes.get(node)) {
                Some(NodeTable::States { initial, transitions, .. }) => steps(initial, transitions),
                _ => BTreeMap::new(),
            };
            let last = steps.values().copied().max().unwrap_or(0) + 1;
            let mut down = vec![0.0; last + 1];
            let place = |name: &String| {
                let step = if name == ANY { 0 } else { steps.get(name.as_str()).copied().unwrap_or(last) };
                given(name).unwrap_or_else(|| {
                    let at = pos2(step as f32 * STATE_STEP.x, down[step]);
                    down[step] += STATE_STEP.y;
                    at
                })
            };
            names.iter().rev().map(place).collect::<Vec<_>>().into_iter().rev().collect()
        } else {
            let depths = depths(file);
            let deepest = depths.values().copied().max().unwrap_or(0);
            let mut down = vec![0.0; deepest + 1];
            names
                .iter()
                .map(|name| {
                    let depth = depths[name.as_str()];
                    given(name).unwrap_or_else(|| {
                        let at = pos2((deepest - depth) as f32 * STEP.x, down[depth]);
                        down[depth] += height(&file.nodes[name]) + STEP.y;
                        at
                    })
                })
                .collect()
        };
        self.settled = places.clone();
        self.places = places;
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        if self.playing && self.tree.is_ok() {
            self.advance(ui.input(|i| i.stable_dt));
            ui.ctx().request_repaint();
        }
        self.live.pose(&self.state);
        if self.file.is_some() {
            let frame = egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(12, 8));
            egui::Panel::left("tree-parameters").frame(frame).default_size(264.0).min_size(200.0).resizable(true).show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.parameters(ui));
            });
        }
        let mut graph = Rect::NOTHING;
        egui::CentralPanel::default().show(ui, |ui| {
            if self.file.is_some() {
                self.bar(ui);
            }
            if let Some(why) = self.tree.as_ref().err().or(self.refused.as_ref()).filter(|why| !why.is_empty()) {
                ui.colored_label(Color32::from_rgb(230, 110, 90), format!("{} {why}", icons::WARNING));
            }
            if self.file.is_some() {
                ui.separator();
                graph = ui.available_rect_before_wrap();
                self.graph(ui);
            }
        });
        if graph.is_positive() && self.live.window(ui.ctx(), graph) {
            self.outgoing.push(json(&TreeRequest::PreviewStart));
        }
        self.send_select();
    }

    /// Select `name` as a place's named: a node, or a node's state
    /// (`node/state`); `node/3`: that transition; else a parameter.
    pub fn select_named(&mut self, name: &str) {
        let Some(file) = &self.file else { return };
        self.selected = match name.split_once('/') {
            Some((node, index)) if index.parse::<usize>().is_ok() => TreeSelection::Transition { node: node.into(), index: index.parse().unwrap_or(0) },
            Some((node, state)) => TreeSelection::State { node: node.into(), state: state.into() },
            None if file.nodes.contains_key(name) => TreeSelection::Node { node: name.into() },
            None if name.is_empty() => TreeSelection::Tree,
            None => TreeSelection::Parameter { parameter: name.into() },
        };
        self.keep_up();
    }

    /// Show the states of `node`.
    pub fn show_states(&mut self, node: &str) {
        self.open(Some(node.to_owned()));
        self.keep_up();
    }

    /// Try the tree with parameter `name` at `value`.
    pub fn try_value(&mut self, name: &str, value: Value) {
        self.tried.insert(name.to_owned(), value);
        self.keep_up();
    }

    fn open(&mut self, node: Option<String>) {
        self.inside = node;
        self.fit = Some(2);
        self.lay_out();
    }

    fn bar(&mut self, ui: &mut Ui) {
        let name = self.path.rsplit('/').next().unwrap_or_default();
        let name = name.strip_suffix(".animation.toml").unwrap_or(name).to_owned();
        ui.horizontal(|ui| {
            match self.inside.clone() {
                None => {
                    ui.label(RichText::new(name).strong());
                }
                Some(node) => {
                    if ui.add(egui::Button::new(name).frame_when_inactive(false)).on_hover_text("Back to the tree").clicked() {
                        self.open(None);
                    }
                    ui.label(RichText::new(icons::CHEVRON_RIGHT).weak());
                    ui.label(RichText::new(node).strong());
                }
            }
            let add = icon_button(ui, icons::ADD, None).on_hover_text(if self.inside.is_some() { "Add a state" } else { "Add a node" });
            let at = self.canvas.view_rect().center();
            let mut action = None;
            if self.inside.is_some() {
                if add.clicked() {
                    action = Some(Action::AddState(at));
                }
            } else {
                egui::Popup::menu(&add).show(|ui| action = add_menu(ui, at));
            }
            if let Some(action) = action {
                self.act(action);
            }
            ui.separator();
            let (icon, tip) = if self.playing { ("debug-pause", "Pause") } else { ("play", "Play") };
            if icon_button(ui, icons::by_name(icon).unwrap_or(icons::PLAY), None).on_hover_text(tip).clicked() {
                self.playing = !self.playing;
            }
            if icon_button(ui, icons::by_name("debug-restart").unwrap_or(icons::REFRESH), None).on_hover_text("Start again").clicked() {
                self.restart();
            }
            let fit = graph_bar_end(
                ui,
                &[
                    ("Drag in a blend", "go anywhere between its clips"),
                    ("Double-click states", "open them"),
                    ("Drag from a pin", "make a node a part of another"),
                    ("Right-click", "add, show or delete a node"),
                    ("Scroll, or drag", "move the view"),
                ],
            );
            if fit {
                self.fit = Some(0);
            }
            if self.live.is_on() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(52.0);
                    let open = self.live.open_mut();
                    let (icon, tip) = if *open { ("eye", "Hide the character") } else { ("eye-closed", "Show the character") };
                    if icon_button(ui, icons::by_name(icon).unwrap_or('●'), None).on_hover_text(tip).clicked() {
                        *open = !*open;
                    }
                });
            }
        });
    }

    /// How far each way parameter `name` is worth trying: as far as the
    /// blends' points and the transitions' limits go, and a little more.
    fn range(file: &TreeFile, name: &str, axis: usize) -> f64 {
        let mut most: f32 = 0.0;
        for table in file.nodes.values() {
            match table {
                NodeTable::Blend { by, points } | NodeTable::Blend2d { by, points } if by == name => {
                    let along = points.iter().filter_map(|p| p.at.as_ref()?.as_slice().get(axis));
                    most = along.fold(most, |most, x| most.max(x.abs()));
                }
                NodeTable::States { transitions, .. } => {
                    for test in transitions.iter().filter_map(|t| t.when.get(name)) {
                        if let TestTable::Within(w) = test {
                            most = [w.above, w.below].into_iter().flatten().fold(most, |most, x| most.max(x.abs() * 1.5));
                        }
                    }
                }
                NodeTable::Look { by, .. } if by == name => most = most.max(90.0),
                NodeTable::Layer { weight: AmountTable::Parameter(by), .. } if by == name => most = most.max(1.0),
                _ => {}
            }
        }
        if most == 0.0 { 1.0 } else if most <= 1.0 { f64::from(most) } else { f64::from(most).ceil() }
    }

    /// The parameters, to try the tree with.
    fn parameters(&mut self, ui: &mut Ui) {
        let Some(file) = self.file.clone() else { return };
        let tip = "A new number the game sets, or that's measured from how the character moves";
        let added = settings_ui::section(ui, "Parameters", None, |ui| {
            let typed = &mut self.typed;
            let added = settings_ui::add_named(ui, tip, "Name", typed, |name| {
                file.parameters.contains_key(name).then(|| "There's one already".to_owned()).or_else(|| name.is_empty().then(|| "A name first".to_owned()))
            });
            if icon_button(ui, icons::DISCARD, None).on_hover_text("All as they start").clicked() {
                self.tried.clear();
            }
            added
        });
        if let Some(parameter) = added {
            self.edit(&[TreeEdit::SetParameter { parameter: parameter.clone(), table: ParameterTable::Value(Value::number(0.0)) }]);
            self.select(TreeSelection::Parameter { parameter });
        }
        for (name, table) in &file.parameters {
            let chosen = self.selected == TreeSelection::Parameter { parameter: name.clone() };
            let measured = matches!(table, ParameterTable::More(more) if more.from == Some(Measured::Velocity));
            let mut value = self.tried.get(name).copied().unwrap_or_else(|| starts_as(table));
            let before = value;
            let mut picked = false;
            let heading = |ui: &mut Ui| {
                let color = if chosen { okami_ui::accent(ui.visuals()).0 } else { ui.visuals().strong_text_color() };
                let text = RichText::new(name).color(color);
                ui.add(Label::new(text).truncate().sense(Sense::click())).on_hover_text("Its settings, in Properties").clicked()
            };
            let card = settings_ui::clickable_card(ui, name, |ui| {
                if let Some(mut on) = value.as_bool() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut on, "");
                        picked |= heading(ui);
                    });
                    value = Value::bool(on);
                    return;
                }
                picked |= heading(ui);
                let mut all: Vec<f32> = value.as_slice().to_vec();
                let pair = all.len() == 2;
                for (axis, x) in all.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        if pair {
                            let words = if measured { ["Right", "Ahead"] } else { ["X", "Y"] };
                            let (rect, _) = ui.allocate_exact_size(vec2(40.0, ui.spacing().interact_size.y), Sense::hover());
                            let font = egui::TextStyle::Body.resolve(ui.style());
                            ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, words[axis], font, ui.visuals().text_color());
                        }
                        let most = Self::range(&file, name, axis);
                        // (A weight has no less than none.)
                        let least = if file.nodes.values().any(|n| matches!(n, NodeTable::Layer { weight: AmountTable::Parameter(by), .. } if by == name)) { 0.0 } else { -most };
                        let mut number = f64::from(*x);
                        let digits = if most > 20.0 { 0 } else { 2 };
                        okami_ui::number_slider(ui, &mut number, least..=most, NumberLook { ratios: false, digits, unit: "" });
                        *x = number as f32;
                    });
                }
                value = if pair { Value::vector(&all).unwrap_or(value) } else { Value::number(all[0]) };
            });
            if value != before {
                self.tried.insert(name.clone(), value);
            }
            if picked || card.response.clicked() {
                self.select(TreeSelection::Parameter { parameter: name.clone() });
            }
            if card.response.double_clicked() {
                self.outgoing.push(json(&TreeRequest::ShowProperties));
            }
            card.response.context_menu(|ui| {
                if ui.button(format!("{} Delete", icons::TRASH)).clicked() {
                    self.edit(&[TreeEdit::DeleteParameter { parameter: name.clone() }]);
                    ui.close();
                }
            });
            ui.add_space(4.0);
        }
    }

    fn graph(&mut self, ui: &mut Ui) {
        let Some(file) = self.file.clone() else { return };
        let names = self.shown();
        if self.places.len() != names.len() {
            self.lay_out();
        }
        let tree = self.tree.as_ref().ok();
        let weights = tree.map(|t| t.weights(&self.state)).unwrap_or_default();
        let share = |name: &str| file.nodes.keys().position(|n| n == name).and_then(|i| weights.get(i)).copied().unwrap_or(0.0).min(1.0);
        let inside = self.inside.as_ref().and_then(|node| match file.nodes.get(node) {
            Some(NodeTable::States { initial, states, transitions }) => Some((node, initial, states, transitions)),
            _ => None,
        });
        let quiet = ui.visuals().weak_text_color();
        let wire = |from, to, share: f32| {
            let stroke = Stroke::new(1.6 + 1.6 * share, if share > SEEN { mix(quiet, PLAYING, 0.35 + 0.65 * share) } else { quiet });
            CanvasWire { stroke: Some(stroke), lit: share > SEEN, ..CanvasWire::pins(from, to) }
        };
        let mut wires = Vec::new();
        let mut shares = Vec::new();
        let mut pins: Vec<(Vec<Part>, usize)> = Vec::new();
        let mut leaving: Vec<Vec<usize>> = Vec::new();
        if let Some((node, _, states, transitions)) = inside {
            shares = names.iter().map(|name| state_share(tree, &file, &self.state, node, states.keys().position(|s| s == name))).collect();
            for (n, name) in names.iter().enumerate() {
                let out: Vec<usize> = (0..transitions.len()).filter(|i| transitions[*i].from == *name).collect();
                for (pin, i) in out.iter().enumerate() {
                    if let Some(to) = names.iter().position(|s| *s == transitions[*i].to) {
                        let chosen = self.selected == TreeSelection::Transition { node: node.clone(), index: *i };
                        let mut wire = CanvasWire::pins((n, pin), (to, 0));
                        if chosen {
                            (wire.stroke, wire.lit) = (Some(Stroke::new(2.0, ui.visuals().selection.stroke.color)), true);
                        }
                        wires.push(wire);
                    }
                }
                pins.push((if name == ANY { Vec::new() } else { vec![Part::State(name.clone())] }, out.len()));
                leaving.push(out);
            }
        } else {
            for (n, name) in names.iter().enumerate() {
                let parts = inputs(&file.nodes[name]);
                for (pin, (part, from)) in parts.iter().enumerate() {
                    let Some(from) = from.and_then(|from| names.iter().position(|n| n == from)) else { continue };
                    let its = part_share(tree, &file, &self.state, name, part) * share(name);
                    wires.push(wire((from, 0), (n, pin), its));
                }
                pins.push((parts.into_iter().map(|p| p.0).collect(), 1));
                shares.push(share(name));
            }
        }
        let chosen = |name: &str| match (&self.selected, inside) {
            (TreeSelection::Node { node }, None) => node == name,
            (TreeSelection::State { node, state }, Some((of, ..))) => node == of && state == name,
            _ => false,
        };
        let mut nodes: Vec<CanvasNode> = names
            .iter()
            .enumerate()
            .map(|(n, name)| CanvasNode {
                selected: chosen(name),
                movable: true,
                min_size: vec2(150.0, 0.0),
                ..CanvasNode::new(egui::Id::unique(("okami-tree", &self.inside, name)), self.places[n], pins[n].0.len(), pins[n].1)
            })
            .collect();
        let size = ui.available_size();
        let mut viewer = Viewer {
            file: &file,
            tree,
            state: &self.state,
            tried: &self.tried,
            names: &names,
            shares: &shares,
            pins: &pins,
            leaving: &leaving,
            inside: inside.map(|(node, initial, ..)| (node.as_str(), initial.as_str())),
            selected: &self.selected,
            actions: Vec::new(),
        };
        let response = self.canvas.show(ui, &mut nodes, &wires, &mut viewer);
        let actions = viewer.actions;
        // (Fitted once its nodes have been drawn, so their sizes are known.)
        if let Some(left) = self.fit {
            self.fit = left.checked_sub(1);
            if left == 0 {
                let all = response.rects.iter().fold(Rect::NOTHING, |all, r| all.union(*r));
                if all.is_positive() {
                    let covered = if self.live.is_on() { self.live.covers() } else { 0.0 };
                    self.canvas.fit_clear_of(all.expand(36.0), size, covered);
                }
            }
            ui.ctx().request_repaint();
        }
        for (place, node) in self.places.iter_mut().zip(&nodes) {
            *place = node.pos;
        }
        if let Some((n, _)) = response.clicked
            && names[n] != ANY
        {
            let name = names[n].clone();
            self.select(match &self.inside {
                None => TreeSelection::Node { node: name },
                Some(node) => TreeSelection::State { node: node.clone(), state: name },
            });
        } else if response.background_clicked {
            self.select(TreeSelection::Tree);
        }
        if let Some((from, to)) = response.wired {
            self.wire(&names, &pins, from, to);
        }
        for action in actions {
            self.act(action);
        }
        if let Some(n) = response.double_clicked {
            if self.inside.is_none() && matches!(file.nodes[&names[n]], NodeTable::States { .. }) {
                self.open(Some(names[n].clone()));
            } else {
                self.outgoing.push(json(&TreeRequest::ShowProperties));
            }
            return;
        }
        self.report_moves(ui, &names);
    }

    /// Node `from` made the part of another that `to` is the pin of.
    fn wire(&mut self, names: &[String], pins: &[(Vec<Part>, usize)], from: PinRef, to: PinRef) {
        let (Some(file), None) = (&self.file, &self.inside) else { return };
        let (from, name) = (names[from.node].clone(), names[to.node].clone());
        let mut table = file.nodes[&name].clone();
        let whole = PartTable { node: Some(from.clone()), ..Default::default() };
        match (&mut table, &pins[to.node].0[to.pin]) {
            (NodeTable::Blend { points, .. } | NodeTable::Blend2d { points, .. }, Part::Point(i)) => points[*i].node = Some(from),
            (NodeTable::Blend { points, .. }, Part::New) => {
                let furthest = points.iter().filter_map(|p| Some(p.at?.as_slice()[0])).fold(f32::NEG_INFINITY, f32::max);
                let at = if furthest.is_finite() { furthest + 1.0 } else { 0.0 };
                points.push(PartTable { at: Some(Value::number(at)), ..whole });
            }
            (NodeTable::Blend2d { points, .. }, Part::New) => {
                let furthest = points.iter().filter_map(|p| p.at?.as_slice().get(1).copied()).fold(-1.0, f32::max);
                points.push(PartTable { at: Value::vector(&[0.0, furthest + 1.0]), ..whole });
            }
            (NodeTable::States { states, .. }, Part::State(state)) => {
                states.insert(state.clone(), whole);
            }
            (NodeTable::States { states, .. }, Part::New) => {
                let state = unique(states.keys(), &from);
                states.insert(state, whole);
            }
            (NodeTable::Layer { base, .. } | NodeTable::Look { base, .. }, Part::Base) => *base = from,
            (NodeTable::Layer { over, .. }, Part::Over) => *over = from,
            _ => return,
        }
        // What would go round isn't made: it'd stop playing.
        let edit = TreeEdit::SetNode { node: name, table };
        let mut after = file.clone();
        if let (Ok(()), true, Err(why)) = (after.apply(&edit), self.tree.is_ok(), after.build()) {
            self.refused = Some(why);
            return;
        }
        self.edit(&[edit]);
    }

    fn act(&mut self, action: Action) {
        let Some(file) = self.file.clone() else { return };
        match action {
            Action::Try(name, value) => {
                self.tried.insert(name, value);
            }
            Action::Select(selected) => self.select(selected),
            Action::Open(node) => self.open(Some(node)),
            Action::Edit(edit) => self.edit(&[edit]),
            Action::AddNode(kind, at) => {
                let (node, edits) = new_node(&file, self.models.get(file.clips.as_deref().unwrap_or_default()), kind, at);
                self.edit(&edits);
                self.select(TreeSelection::Node { node });
            }
            Action::AddState(at) => {
                let Some(node) = self.inside.clone() else { return };
                let Some(NodeTable::States { states, .. }) = file.nodes.get(&node) else { return };
                let state = unique(states.keys(), "state");
                let clip = some_clip(&file, self.models.get(file.clips.as_deref().unwrap_or_default()));
                let place = (state_place(&node, &state), [at.x.round(), at.y.round()]);
                let part = PartTable { clip: Some(clip), ..Default::default() };
                self.edit(&[TreeEdit::SetState { node: node.clone(), state: state.clone(), part }, TreeEdit::Places { places: vec![place] }]);
                self.select(TreeSelection::State { node, state });
            }
            Action::AddTransition { node, from, to } => {
                let Some(NodeTable::States { transitions, .. }) = file.nodes.get(&node) else { return };
                let index = transitions.len();
                // It waits for the first thing there is to wait for.
                let mut edits = Vec::new();
                let flag = file.parameters.iter().find(|(_, p)| starts_as(p).as_bool().is_some()).map(|(name, _)| name.clone());
                let flag = flag.unwrap_or_else(|| {
                    let parameter = unique(file.parameters.keys(), "ready");
                    edits.push(TreeEdit::SetParameter { parameter: parameter.clone(), table: ParameterTable::Value(Value::bool(false)) });
                    parameter
                });
                let when = BTreeMap::from([(flag, TestTable::Is(true))]);
                let table = TreeTransitionTable { from, to, when, on_finish: false, duration: 0.2 };
                edits.push(TreeEdit::SetTransition { node: node.clone(), index, table });
                self.edit(&edits);
                self.select(TreeSelection::Transition { node, index });
            }
        }
    }

    /// Nodes let go of somewhere new: their places written.
    fn report_moves(&mut self, ui: &Ui, names: &[String]) {
        if ui.input(|i| i.pointer.any_down()) || self.places.len() != names.len() || self.settled.len() != names.len() {
            return;
        }
        let moved = names.iter().enumerate().filter(|(n, _)| self.settled[*n].distance(self.places[*n]) > 0.5);
        let places: Vec<_> = moved.map(|(n, name)| (self.place_name(name), [self.places[n].x.round(), self.places[n].y.round()])).collect();
        if !places.is_empty() {
            // (All of them: those the file doesn't place would move as others do.)
            let all = names.iter().enumerate().map(|(n, name)| (self.place_name(name), [self.places[n].x.round(), self.places[n].y.round()]));
            self.edit(&[TreeEdit::Places { places: all.collect() }]);
        }
    }
}

/// `b`'s share `t` over `a`.
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

/// How much of node `node` its part `part` is now.
fn part_share(tree: Option<&Tree>, file: &TreeFile, state: &TreeState, node: &str, part: &Part) -> f32 {
    let (Some(tree), Some(at)) = (tree, file.nodes.keys().position(|n| n == node)) else { return 0.0 };
    match (part, tree.nodes.get(at), file.nodes.get(node)) {
        (Part::Base, ..) => 1.0,
        (Part::Over, Some(Node::Layer { weight, .. }), _) => tree.amount(*weight, state),
        (Part::Point(i), ..) => point_shares(tree, file, state, node).get(*i).copied().unwrap_or(0.0),
        (Part::State(name), _, Some(NodeTable::States { states, .. })) => {
            state_share(Some(tree), file, state, node, states.keys().position(|s| s == name))
        }
        _ => 0.0,
    }
}

/// How much of blend `node` each of its points is now.
fn point_shares(tree: &Tree, file: &TreeFile, state: &TreeState, node: &str) -> Vec<f32> {
    let Some(at) = file.nodes.keys().position(|n| n == node) else { return Vec::new() };
    let points = file.nodes[node].parts();
    let mut out = vec![0.0; points.len()];
    match &tree.nodes[at] {
        Node::Plane { by, plane, .. } => {
            let value = state.values.get(*by).map(|v| v.as_slice().to_vec()).unwrap_or_default();
            if let [x, y] = value[..] {
                for (point, its) in plane.shares([x, y].into()) {
                    out[point] += its;
                }
            }
        }
        Node::Line { points: line, .. } => {
            for (part, its) in tree.shares(at, state) {
                let along = line.iter().find(|(_, n)| *n == part).map(|(along, _)| *along);
                if let Some(i) = points.iter().position(|p| p.at.map(|v| v.as_slice()[0]) == along) {
                    out[i] += its;
                }
            }
        }
        _ => {}
    }
    out
}

/// How much of a node of states its state `of` is now.
fn state_share(tree: Option<&Tree>, file: &TreeFile, state: &TreeState, node: &str, of: Option<usize>) -> f32 {
    let (Some(tree), Some(at), Some(of)) = (tree, file.nodes.keys().position(|n| n == node), of) else { return 0.0 };
    let Some(Node::States(machine)) = tree.nodes.get(at) else { return 0.0 };
    let (mut left, mut share) = (1.0, 0.0);
    for active in state.active.iter().rev().filter(|a| a.machine == *machine) {
        let its = left * active.covers();
        left -= its;
        if active.state == of {
            share += its;
        }
    }
    share
}

/// A clip to begin with: the model's first, or one the tree plays.
fn some_clip(file: &TreeFile, model: Option<&ModelInfo>) -> String {
    let used = || {
        file.nodes.values().find_map(|n| match n {
            NodeTable::Clip { clip, .. } => Some(clip.clone()),
            _ => n.parts().iter().find_map(|p| p.clip.clone()),
        })
    };
    model.and_then(|m| m.clips.first()).map(|c| c.name.clone()).or_else(used).unwrap_or_else(|| "Clip".into())
}

/// The kinds of nodes there are: each what it's called, its `op`, and what it does.
const KINDS: [(&str, &str, &str); 6] = [
    ("Clip", "play-circle", "One of the model's animations"),
    ("Blend", "graph-line", "Between clips along a line, by a number"),
    ("Blend 2D", "graph-scatter", "Between clips on a plane, by a pair of numbers: how fast, and which way"),
    ("States", "type-hierarchy-sub", "One at a time, going from one to another: on the ground, in the air"),
    ("Layer", "layers", "One over another on some of the joints: waving while it walks"),
    ("Look", "eye", "The head and back turned to look somewhere"),
];

fn add_menu(ui: &mut Ui, at: Pos2) -> Option<Action> {
    let mut action = None;
    for (name, icon, about) in KINDS {
        let icon = icons::by_name(icon).unwrap_or(icons::ADD);
        if ui.button(format!("{icon} {name}")).on_hover_text(about).clicked() {
            action = Some(Action::AddNode(name, at));
            ui.close();
        }
    }
    action
}

/// A new node of `kind` at `at`, playable from the start, and the edits making it.
fn new_node(file: &TreeFile, model: Option<&ModelInfo>, kind: &str, at: Pos2) -> (String, Vec<TreeEdit>) {
    let clip = some_clip(file, model);
    let mut edits = Vec::new();
    // A parameter like `like`, the file's or a new one.
    let mut parameter = |like: Value, name: &str| {
        let found = file.parameters.iter().find(|(_, p)| starts_as(p).same_shape(&like)).map(|(name, _)| name.clone());
        found.unwrap_or_else(|| {
            let parameter = unique(file.parameters.keys(), name);
            edits.push(TreeEdit::SetParameter { parameter: parameter.clone(), table: ParameterTable::Value(like) });
            parameter
        })
    };
    let point = |at: Option<Value>| PartTable { clip: Some(clip.clone()), at, ..Default::default() };
    let joint = |like: &str| {
        let joints = model.map(|m| m.joints.as_slice()).unwrap_or_default();
        joints.iter().find(|j| j.to_lowercase().contains(like)).or(joints.first()).cloned().unwrap_or_else(|| like.to_owned())
    };
    let table = match kind {
        "Blend" => NodeTable::Blend {
            by: parameter(Value::number(0.0), "amount"),
            points: [0.0, 1.0].map(|x| point(Some(Value::number(x)))).to_vec(),
        },
        "Blend 2D" => NodeTable::Blend2d {
            by: parameter(Value::vector(&[0.0, 0.0]).unwrap_or(Value::number(0.0)), "direction"),
            points: [[0.0, 0.0], [0.0, 1.0], [1.0, 0.0], [-1.0, 0.0]].map(|at| point(Value::vector(&at))).to_vec(),
        },
        "States" => NodeTable::States { initial: "start".into(), states: BTreeMap::from([("start".into(), point(None))]), transitions: Vec::new() },
        "Layer" => NodeTable::Layer { base: file.root.clone(), over: file.root.clone(), joints: vec![joint("spine")], weight: AmountTable::Number(1.0) },
        "Look" => NodeTable::Look {
            base: file.root.clone(),
            joints: vec![joint("head")],
            by: parameter(Value::number(0.0), "look"),
            weight: AmountTable::Number(1.0),
        },
        _ => NodeTable::Clip { clip: clip.clone(), speed: None, looping: None, moves: None },
    };
    let node = unique(file.nodes.keys(), &kind.to_lowercase().replace(' ', "_"));
    edits.push(TreeEdit::SetNode { node: node.clone(), table });
    edits.push(TreeEdit::Places { places: vec![(node.clone(), [at.x.round(), at.y.round()])] });
    (node, edits)
}

/// What the graph asked for.
enum Action {
    Try(String, Value),
    Select(TreeSelection),
    Open(String),
    Edit(TreeEdit),
    /// Of this kind ([`KINDS`]).
    AddNode(&'static str, Pos2),
    AddState(Pos2),
    AddTransition { node: String, from: String, to: String },
}

/// The canvas's view of the tree, or of a node's states.
struct Viewer<'a> {
    file: &'a TreeFile,
    tree: Option<&'a Tree>,
    state: &'a TreeState,
    tried: &'a BTreeMap<String, Value>,
    names: &'a [String],
    /// How much of each plays now.
    shares: &'a [f32],
    /// Each node's inputs, and how many outputs it has.
    pins: &'a [(Vec<Part>, usize)],
    /// Inside a node of states: the transitions each has, by index.
    leaving: &'a [Vec<usize>],
    /// That node, and the state it starts in.
    inside: Option<(&'a str, &'a str)>,
    selected: &'a TreeSelection,
    actions: Vec<Action>,
}

impl Viewer<'_> {
    fn table(&self, node: usize) -> Option<&NodeTable> {
        self.file.nodes.get(&self.names[node]).filter(|_| self.inside.is_none())
    }

    fn states(&self) -> Option<(&BTreeMap<String, PartTable>, &[TreeTransitionTable])> {
        match self.file.nodes.get(self.inside?.0) {
            Some(NodeTable::States { states, transitions, .. }) => Some((states, transitions)),
            _ => None,
        }
    }

    /// A row of a node: what it is, and a bar of how much of it plays now.
    fn share_row(&self, ui: &mut Ui, words: &CanvasText, text: &str, share: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, 17.0), Sense::hover());
        let seen = share > SEEN;
        let color = if seen { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
        words.text(rect.left_center(), Align2::LEFT_CENTER, text, FontId::proportional(PIN_LABEL_SIZE), color);
        if text.is_empty() {
            return;
        }
        let bar = Rect::from_min_max(pos2(rect.right() - 40.0, rect.center().y - 2.5), pos2(rect.right(), rect.center().y + 2.5));
        ui.painter().rect_filled(bar, 2.5, ui.visuals().text_color().gamma_multiply(0.14));
        if seen {
            let filled = bar.with_max_x(bar.left() + bar.width() * share.min(1.0));
            ui.painter().rect_filled(filled, 2.5, PLAYING);
        }
    }

    /// A blend's points, up to three that play now below them: the first of
    /// each length of list there's ever room for, so the node keeps its size.
    fn live_rows(&self, ui: &mut Ui, words: &CanvasText, points: &[PartTable], shares: &[f32], rows: usize) {
        let mut playing: Vec<usize> = (0..points.len()).filter(|i| shares.get(*i).is_some_and(|s| *s > SEEN)).collect();
        playing.sort_by(|a, b| shares[*b].total_cmp(&shares[*a]));
        for row in 0..rows {
            match playing.get(row) {
                Some(i) => self.share_row(ui, words, plays(&points[*i]), shares[*i]),
                None => self.share_row(ui, words, "", 0.0),
            }
        }
    }

    /// Where parameter `by` is going and where it is, smoothed.
    fn at(&self, by: &str) -> Option<(Value, Value)> {
        let index = self.file.parameters.keys().position(|p| p == by)?;
        let wanted = self.tried.get(by).copied().unwrap_or_else(|| starts_as(&self.file.parameters[by]));
        Some((wanted, self.state.values.get(index).copied().unwrap_or(wanted)))
    }

    /// A blend's points on a line or a plane, and where between them it is: dragged there.
    fn field(&mut self, ui: &mut Ui, by: &str, points: &[PartTable], shares: &[f32], plane: bool) {
        let places: Vec<Vec2> = points
            .iter()
            .map(|p| match p.at.as_ref().map(|v| v.as_slice()) {
                Some(&[x, y]) => vec2(x, y),
                Some(&[x]) => vec2(x, 0.0),
                _ => Vec2::ZERO,
            })
            .collect();
        let (low, high) = places.iter().fold((Vec2::ZERO, Vec2::ZERO), |(low, high), p| (low.min(*p), high.max(*p)));
        let span = (high - low).max(Vec2::splat(1e-3));
        let tall = if plane { (WIDTH * span.y / span.x).clamp(110.0, 190.0) } else { 34.0 };
        let (rect, response) = ui.allocate_exact_size(vec2(WIDTH, tall), Sense::click_and_drag());
        let response = response.on_hover_cursor(egui::CursorIcon::Crosshair);
        let room = rect.shrink(12.0);
        // (One scale both ways: a plane of speeds isn't stretched.)
        let scale = if plane { (room.width() / span.x).min(room.height() / span.y) } else { room.width() / span.x };
        let middle = (low + high) / 2.0;
        let to = |p: Vec2| rect.center() + vec2((p.x - middle.x) * scale, if plane { -(p.y - middle.y) * scale } else { 0.0 });
        let painter = ui.painter();
        let text = ui.visuals().text_color();
        painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
        let grid = Stroke::new(1.0, text.gamma_multiply(0.16));
        let zero = to(Vec2::ZERO);
        painter.line_segment([pos2(rect.left() + 4.0, zero.y), pos2(rect.right() - 4.0, zero.y)], grid);
        if plane {
            painter.line_segment([pos2(zero.x, rect.top() + 4.0), pos2(zero.x, rect.bottom() - 4.0)], grid);
            let made = self.file.nodes.iter().position(|(_, t)| matches!(t, NodeTable::Blend2d { points: p, .. } if std::ptr::eq(p.as_slice(), points)));
            if let (Some(tree), Some(at)) = (self.tree, made)
                && let Some(Node::Plane { plane, .. }) = tree.nodes.get(at)
            {
                for t in plane.triangles() {
                    for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                        painter.line_segment([to(places[a]), to(places[b])], Stroke::new(1.0, text.gamma_multiply(0.10)));
                    }
                }
            }
        }
        let pointer = response.hover_pos();
        let mut pointed = None;
        for (i, place) in places.iter().enumerate() {
            let (at, share) = (to(*place), shares.get(i).copied().unwrap_or(0.0));
            if share > SEEN {
                painter.circle_filled(at, 4.0 + 5.0 * share, PLAYING.gamma_multiply(0.35));
            }
            painter.circle_filled(at, 3.5, if share > SEEN { PLAYING } else { text.gamma_multiply(0.7) });
            if pointer.is_some_and(|p| p.distance(at) < 7.0) {
                pointed = Some(i);
            }
        }
        if let Some((wanted, now)) = self.at(by) {
            let place = |v: &Value| match v.as_slice() {
                [x, y] => to(vec2(*x, *y)),
                [x, ..] => to(vec2(*x, 0.0)),
                _ => zero,
            };
            let keep = |p: Pos2| p.clamp(rect.min + Vec2::splat(4.0), rect.max - Vec2::splat(4.0));
            let strong = ui.visuals().strong_text_color();
            painter.circle_stroke(keep(place(&wanted)), 6.5, Stroke::new(1.5, strong));
            painter.circle_filled(keep(place(&now)), 2.5, strong);
        }
        if response.dragged() || response.is_pointer_button_down_on() || response.clicked() {
            if let Some(p) = response.interact_pointer_pos() {
                let moved = (p - rect.center()) / scale;
                let at = vec2(middle.x + moved.x, middle.y - moved.y).clamp(low, high);
                let value = if plane { Value::vector(&[at.x, at.y]) } else { Some(Value::number(at.x)) };
                if let Some(value) = value {
                    self.actions.push(Action::Try(by.to_owned(), value));
                }
            }
        } else if let Some(i) = pointed {
            response.on_hover_text(format!("{} at {}", plays(&points[i]), points[i].at.map(|v| written(&v)).unwrap_or_default()));
        }
    }

    /// States a transition from `from` can go to.
    fn targets(&mut self, from: &str, ui: &mut Ui) {
        let Some((node, _)) = self.inside else { return };
        let to: Vec<String> = self.names.iter().filter(|n| *n != ANY && *n != from).cloned().collect();
        okami_ui::submenu(ui, format!("{} Go to", icons::by_name("arrow-right").unwrap_or('→')), |ui| {
            for to in to {
                if ui.button(&to).clicked() {
                    self.actions.push(Action::AddTransition { node: node.to_owned(), from: from.to_owned(), to });
                    ui.close();
                }
            }
        });
    }
}

/// Joints, in a line of a node.
fn few(joints: &[String]) -> String {
    match joints {
        [first, .., last] if joints.len() > 2 => format!("{first} to {last}"),
        _ => joints.join(", "),
    }
}

/// A value, as a person writes it.
pub(crate) fn written(value: &Value) -> String {
    if let Some(on) = value.as_bool() {
        return on.to_string();
    }
    value.as_slice().iter().map(|x| format!("{}", (x * 100.0).round() / 100.0)).collect::<Vec<_>>().join(", ")
}

impl CanvasViewer for Viewer<'_> {
    fn frame(&mut self, node: usize, state: NodeState, visuals: &egui::Visuals) -> NodeFrame {
        let mut frame = NodeFrame::standard(visuals, node_stroke(visuals, state.selected, state.hovered));
        let share = self.shares[node];
        if share > SEEN {
            let base = heading_fill(visuals, None);
            frame.heading = Some(mix(base, heading_fill(visuals, Some(PLAYING)), 0.3 + 0.7 * share));
            if !state.selected {
                frame.stroke = Stroke::new(1.0 + share, mix(frame.stroke.color, PLAYING, 0.3 + 0.7 * share));
            }
        } else if self.names[node] == ANY {
            frame.heading = None;
        }
        frame
    }

    fn header(&mut self, node: usize, ui: &mut Ui, words: &CanvasText) {
        let name = &self.names[node];
        let (title, kind, icon) = match self.table(node) {
            Some(table) => {
                let (kind, icon) = kind_of(table);
                (name.as_str(), kind, icon)
            }
            None if name == ANY => ("Any state", "", icons::ARROW_SWAP),
            None if self.shares[node] > SEEN => (name.as_str(), "", icons::PLAY),
            None => (name.as_str(), "", icons::by_name("circle-large").unwrap_or(icons::CIRCLE_FILLED)),
        };
        let header = NodeHeader { icon, title, subtitle: kind };
        let (rect, _) = ui.allocate_exact_size(header.size(ui.painter()), Sense::hover());
        header.draw(ui, words, rect);
    }

    fn body(&mut self, node: usize, ui: &mut Ui, words: &CanvasText) {
        ui.spacing_mut().item_spacing.y = 3.0;
        let plain = |ui: &mut Ui, text: &str| {
            words.label(ui, text, FontId::proportional(PIN_LABEL_SIZE), ui.visuals().text_color());
        };
        let file = self.file;
        if let Some((states, _)) = self.states() {
            if let Some(part) = states.get(&self.names[node]) {
                plain(ui, &format!("Plays {}", plays(part)));
            }
            return;
        }
        let name = self.names[node].as_str();
        match &file.nodes[name] {
            NodeTable::Clip { clip, .. } => plain(ui, clip),
            NodeTable::Blend { by, points } | NodeTable::Blend2d { by, points } => {
                let plane = matches!(file.nodes[name], NodeTable::Blend2d { .. });
                let shares = self.tree.map(|t| point_shares(t, file, self.state, name)).unwrap_or_default();
                plain(ui, &format!("By {by}"));
                self.field(ui, by, points, &shares, plane);
                self.live_rows(ui, words, points, &shares, if plane { 3 } else { 2 });
            }
            NodeTable::States { states, .. } => {
                for (i, state) in states.keys().enumerate() {
                    self.share_row(ui, words, state, state_share(self.tree, file, self.state, name, Some(i)));
                }
            }
            NodeTable::Layer { joints, weight, .. } => {
                plain(ui, &format!("On {}", few(joints)));
                let much = match weight {
                    AmountTable::Number(x) => format!("{:.0}%", x * 100.0),
                    AmountTable::Parameter(by) => format!("As much as {by}"),
                };
                plain(ui, &much);
            }
            NodeTable::Look { joints, by, .. } => {
                plain(ui, &format!("By {by}"));
                plain(ui, &format!("With {}", few(joints)));
            }
        }
    }

    /// What comes out of the tree, or where the states start: a tab on top of it.
    fn decorate(&mut self, node: usize, rect: Rect, ui: &mut Ui, words: &CanvasText) {
        let (is, text) = match self.inside {
            Some((_, initial)) => (initial, "Start"),
            None => (self.file.root.as_str(), "Output"),
        };
        if self.names[node] != is {
            return;
        }
        let tab = Rect::from_min_size(rect.left_top() + vec2(NODE_INSET, -17.0), vec2(50.0, 17.0));
        ui.painter().rect_filled(tab, egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }, START);
        words.text(tab.center(), Align2::CENTER_CENTER, text, FontId::proportional(SUBTITLE_SIZE), Color32::WHITE);
    }

    fn input(&mut self, node: usize, input: usize, _wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook {
        let part = &self.pins[node].0[input];
        let color = ui.visuals().weak_text_color();
        if self.inside.is_some() {
            ui.allocate_exact_size(vec2(10.0, ROW_HEIGHT), Sense::hover());
            return PinLook::filled(PinShape::Circle, color).with_tip("Entered");
        }
        let text = match (part, self.table(node)) {
            (Part::Point(i), Some(NodeTable::Blend { points, .. } | NodeTable::Blend2d { points, .. })) => plays(&points[*i]).to_owned(),
            (Part::State(state), _) => state.clone(),
            (Part::Base, _) => "base".into(),
            (Part::Over, _) => "over".into(),
            _ => String::new(),
        };
        if *part == Part::New {
            ui.allocate_exact_size(vec2(10.0, ROW_HEIGHT), Sense::hover());
            return PinLook::hollow(PinShape::Circle, color).with_tip("Drag a node here to add it");
        }
        words.label(ui, &text, FontId::proportional(PIN_LABEL_SIZE), ui.visuals().text_color());
        PinLook::filled(PinShape::Circle, color)
    }

    fn output(&mut self, node: usize, output: usize, _wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook {
        let Some((of, _)) = self.inside else {
            ui.allocate_exact_size(vec2(10.0, ROW_HEIGHT), Sense::hover());
            let share = self.shares[node];
            let color = mix(ui.visuals().weak_text_color(), PLAYING, if share > SEEN { 0.3 + 0.7 * share } else { 0.0 });
            return PinLook::filled(PinShape::Circle, color);
        };
        let index = self.leaving[node][output];
        let Some((_, transitions)) = self.states() else { return PinLook::hollow(PinShape::Triangle, Color32::GRAY) };
        let t = &transitions[index];
        let this = TreeSelection::Transition { node: of.to_owned(), index };
        let font = FontId::proportional(PIN_LABEL_SIZE);
        let mut text = waits_for(t);
        if t.duration > 0.0 {
            text.push_str(&format!("  ·  {} s", t.duration));
        }
        let label = words.selectable(ui, *self.selected == this, &text, font, None);
        if label.on_hover_text(format!("To {}", t.to)).clicked() {
            self.actions.push(Action::Select(this));
        }
        PinLook::filled(PinShape::Triangle, ui.visuals().text_color())
    }

    fn has_graph_menu(&mut self) -> bool {
        true
    }

    fn graph_menu(&mut self, at: Pos2, ui: &mut Ui) {
        if self.inside.is_none() {
            self.actions.extend(add_menu(ui, at));
            return;
        }
        if ui.button(format!("{} Add state", icons::ADD)).clicked() {
            self.actions.push(Action::AddState(at));
            ui.close();
        }
        okami_ui::submenu(ui, "From any state", |ui| self.targets(ANY, ui));
    }

    fn has_node_menu(&mut self, _node: usize) -> bool {
        true
    }

    fn node_menu(&mut self, node: usize, _at: Pos2, ui: &mut Ui) {
        let name = self.names[node].clone();
        let mut edit = None;
        match self.inside {
            Some((of, initial)) => {
                let of = of.to_owned();
                self.targets(&name, ui);
                if name != ANY && name != initial {
                    if ui.button(format!("{} Start here", icons::PLAY)).clicked() {
                        edit = Some(TreeEdit::SetInitial { node: of.clone(), state: name.clone() });
                    }
                    if ui.button(format!("{} Delete", icons::TRASH)).clicked() {
                        edit = Some(TreeEdit::DeleteState { node: of.clone(), state: name });
                    }
                }
                let leaving = self.leaving[node].clone();
                if let (Some((_, transitions)), false) = (self.states(), leaving.is_empty()) {
                    okami_ui::submenu(ui, format!("{} Delete transition", icons::TRASH), |ui| {
                        for index in leaving {
                            if ui.button(format!("{} to {}", waits_for(&transitions[index]), transitions[index].to)).clicked() {
                                edit = Some(TreeEdit::DeleteTransition { node: of.clone(), index });
                            }
                        }
                    });
                }
            }
            None => {
                if matches!(self.file.nodes[&name], NodeTable::States { .. }) && ui.button(format!("{} Open", icons::FOLDER_OPENED)).clicked() {
                    self.actions.push(Action::Open(name.clone()));
                    ui.close();
                }
                if name != self.file.root {
                    if ui.button(format!("{} Make it the output", icons::SIGN_OUT)).clicked() {
                        edit = Some(TreeEdit::SetRoot { node: name.clone() });
                    }
                    if ui.button(format!("{} Delete", icons::TRASH)).clicked() {
                        edit = Some(TreeEdit::DeleteNode { node: name });
                    }
                }
            }
        }
        if let Some(edit) = edit {
            self.actions.push(Action::Edit(edit));
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const FILE: &str = include_str!("../../okami-examples/projects/third_person/content/person.animation.toml");

    fn app() -> AnimationTreeApp {
        let mut app = AnimationTreeApp::new();
        app.receive(&json!({ "type": "tree", "file": "person.animation.toml", "text": FILE }).to_string());
        assert_eq!(app.tree.as_ref().err(), None);
        sent(&mut app);
        app
    }

    fn sent(app: &mut AnimationTreeApp) -> Vec<serde_json::Value> {
        app.take_outgoing().iter().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    fn of<'a>(sent: &'a [serde_json::Value], kind: &str) -> Vec<&'a serde_json::Value> {
        sent.iter().filter(|m| m["type"] == kind).collect()
    }

    fn frame(app: &mut AnimationTreeApp, ctx: &egui::Context) {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| app.ui(ui));
        output.textures_delta.clear();
    }

    #[test]
    fn an_edit_from_properties_changes_the_text_and_keeps_whats_selected() {
        let mut app = app();
        app.select_named("ahead");
        sent(&mut app);
        let edit = TreeEdit::RenameNode { node: "ahead".into(), to: "forwards".into() };
        app.receive(&json!({ "type": "tree_edit", "edit": edit }).to_string());
        let sent = sent(&mut app);
        let [edit] = of(&sent, "edit")[..] else { panic!("{sent:?}") };
        assert_eq!(edit["before"], FILE);
        assert!(edit["after"].as_str().unwrap().contains("[nodes.forwards]"));
        let item = &of(&sent, "select").last().unwrap()["item"];
        assert_eq!(item["selected"], json!({ "kind": "node", "node": "forwards" }));
        // Undone in the extension: its text comes back, and what's gone isn't selected.
        app.receive(&json!({ "type": "text", "text": FILE }).to_string());
        assert_eq!((app.text.as_str(), &app.selected), (FILE, &TreeSelection::Tree));
    }

    #[test]
    fn a_new_node_of_every_kind_plays() {
        for kind in ["clip", "blend", "blend_2d", "states", "layer", "look"] {
            let mut app = app();
            let (name, edits) = new_node(app.file.as_ref().unwrap(), None, kind, pos2(10.0, 20.0));
            app.edit(&edits);
            app.edit(&[TreeEdit::SetRoot { node: name.clone() }]);
            assert_eq!((app.tree.as_ref().err(), &app.refused), (None, &None), "{kind}");
            assert_eq!(app.file.as_ref().unwrap().layout[&name], [10.0, 20.0]);
        }
    }

    #[test]
    fn a_wire_that_goes_round_isnt_made() {
        let mut app = app();
        let file = app.file.clone().unwrap();
        let names: Vec<String> = file.nodes.keys().cloned().collect();
        let pins: Vec<(Vec<Part>, usize)> = file.nodes.values().map(|t| (inputs(t).into_iter().map(|(part, _)| part).collect(), 1)).collect();
        let node = |name: &str| names.iter().position(|n| n == name).unwrap();
        let new = |name: &str| PinRef { node: node(name), pin: pins[node(name)].0.len() - 1, output: false };
        app.wire(&names, &pins, PinRef { node: node("move"), pin: 0, output: true }, new("ahead"));
        assert!(app.refused.is_some() && app.text == FILE, "`ahead` is a part of `move`");
        app.refused = None;
        app.wire(&names, &pins, PinRef { node: node("ahead"), pin: 0, output: true }, new("move"));
        assert_eq!((app.tree.as_ref().err(), &app.refused), (None, &None));
        assert_ne!(app.text, FILE);
    }

    #[test]
    fn a_text_that_doesnt_read_says_why_and_shows_what_was_there() {
        let mut app = app();
        app.receive(&json!({ "type": "text", "text": "root = " }).to_string());
        assert!(app.tree.is_err() && app.file.is_some());
        let ctx = egui::Context::default();
        frame(&mut app, &ctx);
        app.receive(&json!({ "type": "text", "text": FILE }).to_string());
        frame(&mut app, &ctx);
        assert_eq!(app.tree.as_ref().err(), None);
    }

    #[test]
    fn the_character_is_posed_as_the_tree_plays() {
        let mut app = app();
        app.receive(&json!({ "type": "preview", "event": { "type": "loaded", "domain": "mesh" } }).to_string());
        let ctx = egui::Context::default();
        for _ in 0..30 {
            frame(&mut app, &ctx);
        }
        app.try_value("velocity", Value::vector(&[0.0, 5.7]).unwrap());
        sent(&mut app);
        for _ in 0..30 {
            frame(&mut app, &ctx);
        }
        let sent = sent(&mut app);
        let poses: Vec<_> = of(&sent, "preview_command").into_iter().filter(|m| m["command"]["type"] == "pose").collect();
        let (first, last) = (&poses.first().unwrap()["command"]["state"], &poses.last().unwrap()["command"]["state"]);
        assert!(last["time"].as_f64() > first["time"].as_f64());
        let sent: TreeState = serde_json::from_value(last.clone()).unwrap();
        assert!(app.tree.as_ref().unwrap().fits(&sent));
        assert!(sent.values.iter().any(|v| matches!(v.as_slice(), [_, ahead] if *ahead > 1.0)), "it's getting there: {sent:?}");
    }
}
