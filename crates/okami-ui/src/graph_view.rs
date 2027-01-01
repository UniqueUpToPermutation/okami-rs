//! [`GraphView`]: draws an engine's compute graph (an
//! [`EngineGraph`](okami_protocol::EngineGraph)) read-only, for inspection.
//!
//! Used by the VS Code extension's webview (`okami-webview`, compiled to
//! WebAssembly), and usable in the app itself. It only needs the wire
//! types, never the engine, which is what lets it run in a browser.
//!
//! Layout: one horizontal **lane per workstream**, stacked. Lanes start
//! **collapsed** to their title bar; clicking the title (or
//! [`GraphView::show_workstream`]) opens one. In an open lane, the block
//! tree is drawn nested: a block with children is a **frame** around them,
//! or, contracted (its chevron), one box standing for all of them, with a
//! pin for what links them to blocks outside it (alike ones as one pin,
//! `events ×6`). Until opened or closed, the outermost are open and those
//! inside them contracted.
//! Within its parent, a block's **column** is its depth along port links (a
//! block sits right of everything it reads), and within a column blocks
//! follow execution order. A workstream with **phases** is drawn as three
//! bands, Begin, Parallel and End, left to right, each holding its phase's
//! blocks (the parent holding a phase's blocks is the band itself).
//! Port links are solid curves; mailbox links are dashed, and those the
//! engine made between workstreams are drawn in the accent colour (to a
//! collapsed lane's title bar when its end is hidden).

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use egui::{
    Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui,
    pos2, vec2,
};
use okami_protocol::{BlockNode, EngineGraph, FieldSchema, InterfaceNode, TypeSchema, WorkstreamGraph};

use crate::canvas::{
    CanvasNode, CanvasText, CanvasViewer, CanvasWire, End as WireEnd, GraphCanvas, HEADER_HEIGHT, NodeFrame, NodeHeader, NodeState,
    PAD, PIN_LABEL_SIZE, PinLook, PinShape, ROW_HEIGHT, line, node_stroke, type_color,
};

// Layout metrics, in scene units (pixels at zoom 1).
/// Only a title: no line under it, as other graphs' nodes have.
const HEADER: f32 = HEADER_HEIGHT;
const ROW: f32 = ROW_HEIGHT;
const CHAR: f32 = 7.2;
const MIN_WIDTH: f32 = 150.0;
const COLUMN_GAP: f32 = 90.0;
const NODE_GAP: f32 = 24.0;
const LANE_TITLE: f32 = 30.0;
const LANE_GAP: f32 = 50.0;
const BAND_TITLE: f32 = 22.0;
/// An open parent's title bar, and the room around its children.
const GROUP_TITLE: f32 = 26.0;
const GROUP_PAD: f32 = 14.0;
/// What to click to open or contract a parent.
const CHEVRON: f32 = 20.0;
const COLLAPSED_WIDTH: f32 = 420.0;
/// A block's tooltip: its description.
const TIP_WIDTH: f32 = 420.0;

/// A read-only view of an engine's compute graph, with pan (drag), zoom
/// (scroll or pinch) and selection (click a block; anywhere else: none).
///
/// ```ignore
/// view.set_graph(graph);                 // whenever a new snapshot arrives
/// egui::Panel::right("details").show(ui, |ui| view.show_details(ui));
/// egui::CentralPanel::default().show(ui, |ui| view.show(ui));
/// ```
pub struct GraphView {
    graph: Option<EngineGraph>,
    layout: GraphLayout,
    canvas: GraphCanvas,
    /// Block ID.
    selected: Option<String>,
    /// Fit the whole graph on the next frame.
    fit: bool,
    /// How much of the top-right corner is covered ([`Self::keep_clear`]).
    covered: f32,
    /// A block was double-clicked in the last `show`.
    double_clicked: bool,
    /// A block to go to, asked for in the details (see `take_jump`).
    jump: Option<String>,
    /// A type whose source was asked for in the details (see `take_open_type`).
    open_type: Option<String>,
    folds: Folds,
}

/// What's open and what isn't.
#[derive(Debug, Clone, Default)]
struct Folds {
    /// Workstreams (by ID) the user closed; the rest are open.
    closed: HashSet<u32>,
    /// Blocks with children the user opened (`true`) or contracted; the
    /// rest are open if no parent drawn as a frame is around them.
    blocks: HashMap<String, bool>,
}

impl Folds {
    fn is_open(&self, block: &BlockNode, depth: usize) -> bool {
        self.blocks.get(&block.id).copied().unwrap_or(depth == 0)
    }
}

impl Default for GraphView {
    fn default() -> Self {
        // `Rect::ZERO` is invalid as a scene rect: the first frame resets it.
        Self {
            graph: None,
            layout: GraphLayout::default(),
            canvas: GraphCanvas::new("okami-graph"),
            selected: None,
            fit: false,
            covered: 0.0,
            double_clicked: false,
            jump: None,
            open_type: None,
            folds: Folds::default(),
        }
    }
}

impl GraphView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Show `graph` (a new snapshot). Selection and view position are kept
    /// where they still make sense; the first graph is fitted to the view.
    pub fn set_graph(&mut self, graph: EngineGraph) {
        self.fit |= self.graph.is_none();
        self.layout = GraphLayout::new(&graph, &self.folds);
        if let Some(id) = &self.selected
            && !graph.workstreams.iter().any(|w| w.blocks.iter().any(|b| &b.id == id))
        {
            self.selected = None;
        }
        self.graph = Some(graph);
    }

    /// Forget the graph (e.g. the app disconnected).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn graph(&self) -> Option<&EngineGraph> {
        self.graph.as_ref()
    }

    /// The selected block's ID.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Whether workstream `id` is shown open.
    pub fn is_expanded(&self, id: u32) -> bool {
        !self.folds.closed.contains(&id)
    }

    /// Open or close workstream `id`'s lane.
    pub fn set_expanded(&mut self, id: u32, expanded: bool) {
        let changed = if expanded { self.folds.closed.remove(&id) } else { self.folds.closed.insert(id) };
        if changed {
            self.lay_out();
        }
    }

    fn lay_out(&mut self) {
        if let Some(graph) = &self.graph {
            self.layout = GraphLayout::new(graph, &self.folds);
        }
    }

    /// Whether `block`, one with children, is drawn open (a frame around
    /// them). `false` too for one inside a contracted parent or closed lane.
    pub fn is_block_open(&self, block: &str) -> bool {
        self.layout.groups.iter().any(|g| g.block == block)
    }

    /// Open `block` (one with children) into a frame around them, or
    /// contract it to one box.
    pub fn set_block_open(&mut self, block: &str, open: bool) {
        self.folds.blocks.insert(block.to_owned(), open);
        self.lay_out();
    }

    /// Open, or contract, every block with children.
    pub fn set_all_blocks_open(&mut self, open: bool) {
        let Some(graph) = &self.graph else { return };
        let parents = graph.workstreams.iter().flat_map(|w| &w.blocks).filter(|b| !b.children.is_empty());
        self.folds.blocks = parents.map(|b| (b.id.clone(), open)).collect();
        self.lay_out();
    }

    /// Open workstream `id` and bring its lane into view (e.g. clicked in
    /// VS Code's Workstreams view).
    pub fn show_workstream(&mut self, id: u32) {
        self.set_expanded(id, true);
        if let Some(lane) = self.layout.lanes.iter().find(|l| l.workstream == id) {
            self.canvas.set_view_rect(lane.rect.expand(40.0));
            self.fit = false;
        }
    }

    /// Select a block by ID and bring it into view (opening its workstream,
    /// and the parents it's in).
    pub fn select(&mut self, block: &str) {
        let Some(graph) = &self.graph else { return };
        if let Some(ws) = graph.workstreams.iter().find(|w| w.blocks.iter().any(|b| b.id == block)) {
            self.folds.closed.remove(&ws.id);
            let parent = |id: &str| ws.blocks.iter().find(|b| b.id == id)?.parent.clone();
            let mut at = parent(block);
            while let Some(id) = at {
                at = parent(&id);
                self.folds.blocks.insert(id, true);
            }
            self.lay_out();
        }
        self.selected = Some(block.to_owned());
        let node = self.layout.nodes.iter().find(|n| n.block == block).map(|n| n.rect);
        // An open parent: its title, whatever the frame's size.
        let group = || self.layout.groups.iter().find(|g| g.block == block).map(|g| g.header);
        if let Some(rect) = node.or_else(group) {
            // Same zoom, centred on the block.
            let view = self.canvas.view_rect();
            let size = if view.is_positive() { view.size() } else { rect.size() * 3.0 };
            self.canvas.set_view_rect(Rect::from_center_size(rect.center(), size));
        }
    }

    /// Set the selection without moving the view (e.g. a details-only
    /// view following another view's selection). `None`: nothing selected.
    pub fn set_selected(&mut self, block: Option<&str>) {
        self.selected = block.map(str::to_owned);
    }

    /// Something `covered` points wide and high is drawn over the view's
    /// top-right corner: fitting the graph keeps clear of it.
    pub fn keep_clear(&mut self, covered: f32) {
        self.covered = covered;
    }

    /// Fit the whole graph on the next frame.
    pub fn fit(&mut self) {
        self.fit = true;
    }

    /// The graph itself: fills the available space.
    pub fn show(&mut self, ui: &mut Ui) {
        crate::icons::install(ui.ctx());
        let Some(graph) = &self.graph else {
            ui.centered_and_justified(|ui| ui.weak("Waiting for okami…"));
            return;
        };
        if self.fit && self.layout.bounds.is_positive() {
            self.canvas.fit_clear_of(self.layout.bounds.expand(40.0), ui.available_size(), self.covered);
            self.fit = false;
        }
        let blocks: HashMap<&str, &BlockNode> =
            graph.workstreams.iter().flat_map(|w| &w.blocks).map(|b| (b.id.as_str(), b)).collect();
        let interfaces: HashMap<&str, &InterfaceNode> =
            blocks.values().flat_map(|b| &b.interfaces).map(|i| (i.id.as_str(), i)).collect();
        let layout = &self.layout;
        let selected = self.selected.as_deref();
        // The boxes, and where each interface's pin is: (node, input?, index).
        let mut ends: HashMap<&str, (usize, bool, usize)> = HashMap::new();
        let mut nodes = Vec::with_capacity(layout.nodes.len());
        let mut drawn = Vec::with_capacity(layout.nodes.len());
        for node in &layout.nodes {
            let Some(block) = blocks.get(node.block.as_str()) else { continue };
            let k = nodes.len();
            let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
            for pin in &node.pins {
                let of: Vec<&InterfaceNode> = pin.interfaces.iter().filter_map(|i| interfaces.get(i.as_str()).copied()).collect();
                if of.is_empty() {
                    continue;
                }
                let side = if pin.input { &mut inputs } else { &mut outputs };
                for interface in &of {
                    ends.insert(&interface.id, (k, pin.input, side.len()));
                }
                side.push(of);
            }
            let mut canvas_node =
                CanvasNode::new(egui::Id::unique(("okami-graph-block", node.contains, &node.block)), node.rect.min, inputs.len(), outputs.len());
            canvas_node.min_size = node.rect.size();
            canvas_node.selected = selected == Some(node.block.as_str());
            nodes.push(canvas_node);
            drawn.push(DrawnBlock { block, contains: node.contains, inputs, outputs });
        }
        let weak = ui.visuals().weak_text_color();
        let wires: Vec<CanvasWire> = layout
            .edges
            .iter()
            .map(|edge| {
                let touches = |id: &Option<String>| id.as_deref().is_some_and(|b| Some(b) == selected);
                let highlight = touches(&edge.from_block) || touches(&edge.to_block);
                let color = match edge.kind {
                    EdgeKind::Port => type_color(&edge.type_name),
                    EdgeKind::Mail => weak,
                    EdgeKind::Engine => ui.visuals().selection.stroke.color,
                };
                let end = |id: Option<&str>, at: Pos2, input: bool| match id.and_then(|id| ends.get(id)) {
                    Some(&(node, side, pin)) if side == input => WireEnd::Pin { node, pin },
                    _ => WireEnd::At(at),
                };
                CanvasWire {
                    from: end(Some(&edge.from_id), edge.from, false),
                    to: end(edge.to_id.as_deref(), edge.to, true),
                    stroke: Some(Stroke::new(if highlight { 3.0 } else { 1.6 }, color)),
                    dashed: edge.kind != EdgeKind::Port,
                    lit: false,
                }
            })
            .collect();
        let mut viewer = BlockViewer { layout, by_id: &blocks, blocks: &drawn, selected, toggled: None, opened: None, picked: None };
        let response = self.canvas.show(ui, &mut nodes, &wires, &mut viewer);
        let (toggled, opened, picked) = (viewer.toggled, viewer.opened, viewer.picked);
        let clicked = response.clicked.map(|(k, _)| drawn[k].block.id.clone());
        self.double_clicked = response.double_clicked.is_some() || picked.as_ref().is_some_and(|(_, double)| *double);
        let clicked = clicked.or(picked.map(|(block, _)| block));
        if let Some(block) = clicked {
            self.selected = Some(block);
        } else if response.background_clicked {
            self.selected = None;
        }
        if let Some((id, expanded)) = toggled {
            self.set_expanded(id, expanded);
        }
        if let Some((block, open)) = opened {
            self.set_block_open(&block, open);
        }
    }

    /// Whether a block was double-clicked in the last [`show`](Self::show):
    /// the user asked for its details (the Properties view).
    pub fn double_clicked(&self) -> bool {
        self.double_clicked
    }

    /// The selected block: its type, what it does, its interfaces and their
    /// links.
    pub fn show_details(&mut self, ui: &mut Ui) {
        crate::icons::install(ui.ctx());
        let Some(graph) = &self.graph else { return };
        let Some(id) = self.selected.as_deref() else {
            ui.weak("Click a block to see its details.");
            return;
        };
        let Some((ws, block)) = graph.workstreams.iter().find_map(|w| Some((w, w.blocks.iter().find(|b| b.id == id)?)))
        else {
            return;
        };
        ui.heading(format!("{} {}", block_icon(block, Some(ws)), title(block)));
        egui::Grid::new("block").num_columns(2).striped(true).show(ui, |ui| {
            ui.weak("type");
            if type_link(ui, egui::RichText::new(&block.type_name), &block.type_name, false) {
                self.open_type = source_type(&block.type_name, false);
            }
            ui.end_row();
        });
        // What it does: its type's doc comment.
        if !block.doc.is_empty() {
            ui.add_space(8.0);
            ui.strong("Description");
            ui.add_space(2.0);
            crate::doc_text::show(ui, &block.doc);
            ui.separator();
        }
        // Every interface's place, across every workstream: links may end
        // in another one.
        let names: HashMap<&str, End<'_>> = graph
            .workstreams
            .iter()
            .flat_map(|w| w.blocks.iter().map(move |b| (w, b)))
            .flat_map(|(w, b)| b.interfaces.iter().map(move |i| (w, b, i)))
            .map(|(w, b, i)| {
                let end = End { workstream: &w.label, path: &i.path, block: &b.id, block_path: &b.path };
                (i.id.as_str(), end)
            })
            .collect();
        let own = |id: &str| block.interfaces.iter().any(|i| i.id == id);
        // Each link under the block's own end of it: an output (or outbox)
        // lists where it goes, an input (or inbox) where it comes from. A
        // link from the block to itself shows under both ends.
        let mut ends: Ends<'_> = HashMap::new();
        let all = ws
            .links
            .iter()
            .map(|l| (EdgeKind::Port, l.from.as_str(), Some(l.to.as_str())))
            .chain(ws.mail_links.iter().map(|l| (EdgeKind::Mail, l.from.as_str(), Some(l.to.as_str()))))
            .chain(graph.mail_links.iter().map(|l| (EdgeKind::Engine, l.from.as_str(), l.to.as_deref())));
        for (kind, from, to) in all {
            if own(from) {
                ends.entry(from).or_default().push((kind, to));
            }
            if let Some(to) = to.filter(|to| own(to)) {
                ends.entry(to).or_default().push((kind, Some(from)));
            }
        }
        let links = Links {
            ends: &ends,
            names: &names,
            workstream: &ws.label,
            jump: RefCell::new(None),
            open_type: RefCell::new(None),
        };

        let (inputs, outputs): (Vec<&InterfaceNode>, Vec<&InterfaceNode>) =
            block.interfaces.iter().partition(|i| is_input(&i.kind));
        interface_table(ui, "Input", &inputs, &links);
        interface_table(ui, "Output", &outputs, &links);
        if !block.children.is_empty() {
            ui.add_space(8.0);
            ui.strong("Blocks");
            for child in block.children.iter().filter_map(|id| ws.blocks.iter().find(|b| &b.id == id)) {
                let text = egui::RichText::new(format!("{} {}", block_icon(child, None), title(child)));
                let row = ui.add(egui::Label::new(text).sense(Sense::click()));
                if row.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Go to it").clicked() {
                    *links.jump.borrow_mut() = Some(child.id.clone());
                }
            }
        }

        // A type was clicked: its source, for whoever shows this to open.
        if let Some(name) = links.open_type.into_inner() {
            self.open_type = Some(name);
        }
        // The other end of a link was clicked: go to its block.
        if let Some(block) = links.jump.into_inner() {
            self.select(&block);
            self.jump = Some(block);
        }
    }

    /// A type whose definition the user asked to see (clicked its name in
    /// the details), once: its full path (`okami_visual::scene::RenderSceneGlobals`),
    /// for the host to find in the source (VS Code: the extension does).
    pub fn take_open_type(&mut self) -> Option<String> {
        self.open_type.take()
    }

    /// A block the user asked to go to from the details (clicked the other
    /// end of a link), once. This view has already selected it; a
    /// details-only copy (VS Code's Properties view) passes it on to the
    /// graph it follows.
    pub fn take_jump(&mut self) -> Option<String> {
        self.jump.take()
    }
}

/// Where an interface is, for showing a link's other end.
#[derive(Clone, Copy)]
struct End<'a> {
    workstream: &'a str,
    /// The interface's path in its workstream (`patch/synth/out`).
    path: &'a str,
    /// Its block's ID and path.
    block: &'a str,
    block_path: &'a str,
}

/// The links at each of the selected block's interfaces (by its ID): the
/// kind, and the other end (`None`: a listener outside any block).
type Ends<'a> = HashMap<&'a str, Vec<(EdgeKind, Option<&'a str>)>>;

/// What the details need to show links under their interfaces.
struct Links<'a> {
    ends: &'a Ends<'a>,
    /// Every interface's place, by ID.
    names: &'a HashMap<&'a str, End<'a>>,
    /// The selected block's workstream (left out of the other end's place
    /// when it's the same).
    workstream: &'a str,
    /// The block to go to, if a link's other end was clicked.
    jump: RefCell<Option<String>>,
    /// The type whose source to open, if one was clicked.
    open_type: RefCell<Option<String>>,
}

/// A block's interfaces of one direction (nothing if none). One row each;
/// a type that says what it's made of (`Describe`) opens into its fields.
fn interface_table(ui: &mut Ui, heading: &str, interfaces: &[&InterfaceNode], links: &Links<'_>) {
    if interfaces.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.strong(heading);
    for i in interfaces {
        let mut flags: Vec<String> = Vec::new();
        if i.knob {
            flags.push("knob".into());
        }
        if i.merge != "single" {
            flags.push(i.merge.clone());
        }
        if !i.exposed {
            flags.push("private".into());
        }
        if let Some(tag) = &i.provides {
            flags.push(format!("provides {tag}"));
        }
        if let Some(tag) = &i.requests {
            flags.push(format!("requests {tag}"));
        }
        let mut text = egui::text::LayoutJob::default();
        let style = ui.style();
        let strong = egui::TextFormat::simple(egui::TextStyle::Body.resolve(style), ui.visuals().text_color());
        let (label, label_parts) = fold_params(&i.label);
        let (type_name, _) = fold_params(&short_type(&i.type_name));
        text.append(&format!("{} {}", kind_symbol(&i.kind), label), 0.0, strong);
        // What a folded type (`Query`, `DatabaseDelta`) is made of: shown on
        // request. Full paths, so each can be opened.
        let parts = fold_params(&i.type_name).1.or(label_parts);
        let parts_id = ui.make_persistent_id(("type-parts", &i.id));
        let mut parts_open = parts.is_some() && ui.data(|d| d.get_temp::<bool>(parts_id)).unwrap_or(false);
        // After the line's text: the type (click: its source), the button
        // that opens its parts, then the flags.
        let mut after_text = |ui: &mut Ui| {
            ui.add_space(4.0);
            if type_link(ui, egui::RichText::new(&type_name).weak(), &i.type_name, true) {
                *links.open_type.borrow_mut() = source_type(&i.type_name, false);
            }
            if parts.is_some() {
                let icon = if parts_open { crate::icons::CHEVRON_DOWN } else { crate::icons::CHEVRON_RIGHT };
                let button = egui::Button::new(egui::RichText::new(icon.to_string()).weak()).frame(false);
                let hint = if parts_open { "Hide the types it's made of" } else { "Show the types it's made of" };
                if ui.add(button).on_hover_text(hint).clicked() {
                    parts_open = !parts_open;
                    ui.data_mut(|d| d.insert_temp(parts_id, parts_open));
                }
            }
            if !flags.is_empty() {
                ui.label(egui::RichText::new(flags.join(", ")).weak());
            }
        };
        let ends = links.ends.get(i.id.as_str());
        // Under the line: the type's parts if open, then the links (whose
        // arrow passes left of the parts, which are indented past it).
        let under_line = |ui: &mut Ui, row: Rect, text_left: f32, open: bool| {
            if let Some(parts) = parts.as_deref().filter(|_| open) {
                type_parts_rows(ui, parts, text_left - ui.min_rect().left() + 22.0, &links.open_type);
            }
            if let Some(ends) = ends {
                link_rows(ui, row, text_left, kind_symbol(&i.kind), is_input(&i.kind), &i.type_name, ends, links);
            }
        };
        match i.schema.as_ref().filter(|s| has_parts(s)) {
            // A type with parts opens into them. Drawn by hand (not a
            // `CollapsingHeader`) so the order is: the interface's line, its
            // links, *then* the opened type: the links' arrow stays short
            // and never runs through the fields.
            Some(schema) => {
                let id = ui.make_persistent_id(("schema", &i.id));
                let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
                let header = ui.horizontal(|ui| {
                    let spacing = ui.spacing().item_spacing;
                    ui.spacing_mut().item_spacing.x = 0.0; // the button takes the whole indent
                    state.show_toggle_button(ui, egui::collapsing_header::paint_default_icon);
                    ui.spacing_mut().item_spacing = spacing;
                    // The line itself opens and closes it too, like a header.
                    let label = ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_text(interface_tooltip(i));
                    if label.clicked() {
                        state.toggle(ui);
                    }
                    after_text(ui);
                    label.rect.left()
                });
                under_line(ui, header.response.rect, header.inner, parts_open);
                state.show_body_indented(&header.response, ui, |ui| schema_tree(ui, schema, &i.id));
            }
            None => {
                let row = ui.horizontal(|ui| {
                    // Line up with the headers' text, past their arrow.
                    ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
                    let left = ui.label(text).on_hover_text(interface_tooltip(i)).rect.left();
                    after_text(ui);
                    left
                });
                under_line(ui, row.response.rect, row.inner, parts_open);
            }
        }
    }
}

/// A folded type's parts (`Query<(A, Option<B>)>` → `A`, `Option<B>`), one
/// per row, `indent` in from the panel's left. Clicking one asks for the
/// source of the type it's about (`B` for `Option<B>` or `With<B>`).
fn type_parts_rows(ui: &mut Ui, parts: &[String], indent: f32, open_type: &RefCell<Option<String>>) {
    for part in parts {
        ui.horizontal(|ui| {
            ui.add_space(indent.max(0.0));
            if type_link(ui, egui::RichText::new(short_type(part)).weak(), part, true) {
                *open_type.borrow_mut() = source_type(part, true);
            }
        });
    }
}

/// A type's name that opens its source when clicked (`true`), if it has
/// one to open (see [`source_type`]; `parts`: look past ECS filters too).
fn type_link(ui: &mut Ui, text: egui::RichText, full: &str, parts: bool) -> bool {
    let Some(target) = source_type(full, parts) else {
        ui.label(text);
        return false;
    };
    let response = ui.add(egui::Label::new(text).sense(Sense::click()));
    let response = if response.hovered() {
        // Underlined while hovered, like a link.
        ui.painter().hline(response.rect.x_range(), response.rect.bottom(), Stroke::new(1.0, ui.visuals().weak_text_color()));
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Go to {target}"))
    } else {
        response
    };
    response.clicked()
}

/// Crates whose types are never opened: the standard library's. Their
/// source isn't in the workspace, and they're mostly wrappers (`Option`,
/// `Arc`, `Box`, `Vec`, `Mutex`) around the type that matters.
const STD_CRATES: [&str; 3] = ["core", "alloc", "std"];

/// ECS filters looked past when a part of a folded type is clicked:
/// `With<B>` is about `B`.
const FILTERS: [&str; 2] = ["With", "Without"];

/// ECS wrappers always looked past: the asset section's, whose one
/// parameter is what matters (`Assets<PrefabBackend>` opens `PrefabBackend`).
const WRAPPERS: [&str; 2] = ["Assets", "AssetStore"];

/// The type to open for a full type name: the outermost one with a path
/// that isn't the standard library's (`a::Query<(b::X,)>` → `a::Query`;
/// `core::option::Option<alloc::sync::Arc<dyn b::Window>>` → `b::Window`).
/// With `skip_filters`, ECS filters are looked past too (`With<b::X>` →
/// `b::X`). The asset section's wrappers are always looked past
/// (`Assets<b::X>` → `b::X`, see [`WRAPPERS`]). `None` if nothing is left
/// to open (`f32`, `core::option::Option<f32>`, `alloc::string::String`).
pub fn source_type(type_name: &str, skip_filters: bool) -> Option<String> {
    let looked_past = |word: &str| {
        let name = word.rsplit("::").next().unwrap_or(word);
        WRAPPERS.contains(&name) || (skip_filters && FILTERS.contains(&name))
    };
    type_name
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .filter(|word| word.contains("::"))
        .filter(|word| !STD_CRATES.contains(&word.split("::").next().unwrap_or(word)))
        .find(|word| !looked_past(word))
        .map(str::to_owned)
}

/// An interface's links, one row each under its line: only the other end,
/// joined to the interface's **icon** by a drawn arrow. Into an input, it
/// goes **up** from each source into the icon; out of an output, it comes
/// **down** from the icon to each target. Solid for ports,
/// dashed for mail (as in the graph).
#[allow(clippy::too_many_arguments)]
fn link_rows(
    ui: &mut Ui,
    row: Rect,
    text_left: f32,
    icon: char,
    input: bool,
    type_name: &str,
    ends: &[(EdgeKind, Option<&str>)],
    links: &Links<'_>,
) {
    // The icon is the first thing in the row's text (which starts at
    // `text_left`, past the open/close arrow's column). The trunk hangs
    // from the icon's middle, starting just under it; the branches reach
    // past it to where the other end is written.
    let body = egui::TextStyle::Body.resolve(ui.style());
    let glyph = ui.painter().layout_no_wrap(icon.to_string(), body, Color32::WHITE).size();
    let trunk = text_left + glyph.x * 0.5;
    let top = row.center().y + glyph.y * 0.5 - 1.0;
    let gutter = trunk - row.left() + 16.0;
    let mut drawn = Vec::new();
    for &(kind, other) in ends {
        let rect = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let (rect, response) =
                    ui.allocate_exact_size(vec2(gutter, ui.spacing().interact_size.y), Sense::hover());
                response.on_hover_text(match kind {
                    EdgeKind::Port => "port link: same step, sets the order",
                    EdgeKind::Mail => "mailbox link: delivered next step",
                    EdgeKind::Engine => "mailbox link between workstreams",
                });
                match other {
                    Some(id) => other_end(ui, links.names.get(id).copied(), links.workstream, &links.jump),
                    None => {
                        ui.label(egui::RichText::new("host listener").italics().weak());
                    }
                }
                rect
            })
            .inner;
        let color = match kind {
            EdgeKind::Port => type_color(type_name),
            EdgeKind::Mail => ui.visuals().weak_text_color(),
            EdgeKind::Engine => ui.visuals().selection.stroke.color,
        };
        drawn.push((rect, color, kind != EdgeKind::Port));
    }
    // Farthest first, so the nearest link's colour is on top where they share the trunk.
    let painter = ui.painter();
    for &(rect, color, dashed) in drawn.iter().rev() {
        let stroke = Stroke::new(2.0, color);
        let (y, end) = (rect.center().y, rect.right() - 2.0);
        if input {
            // From the source, left along the branch, up the trunk, into the line.
            let tip = pos2(trunk, top);
            line(painter, &[pos2(end, y), pos2(trunk, y), tip + vec2(0.0, 7.0)], stroke, dashed);
            painter.add(Shape::convex_polygon(
                vec![tip, tip + vec2(-5.0, 9.0), tip + vec2(5.0, 9.0)],
                color,
                Stroke::NONE,
            ));
        } else {
            // From the line, down the trunk, right along the branch, into the target.
            let tip = pos2(end, y);
            line(painter, &[pos2(trunk, top), pos2(trunk, y), tip - vec2(7.0, 0.0)], stroke, dashed);
            painter.add(Shape::convex_polygon(
                vec![tip, tip + vec2(-9.0, -5.0), tip + vec2(-9.0, 5.0)],
                color,
                Stroke::NONE,
            ));
        }
    }
}

/// Whether a type has anything to open: fields, variants, list items.
fn has_parts(schema: &TypeSchema) -> bool {
    match schema.kind.as_str() {
        "struct" => !schema.fields.is_empty(),
        "enum" => !schema.variants.is_empty(),
        "list" => schema.item.is_some(),
        _ => false,
    }
}

/// A type's parts, as rows that open into their own parts. `path` keeps
/// each row's open/closed state apart.
fn schema_tree(ui: &mut Ui, schema: &TypeSchema, path: &str) {
    match schema.kind.as_str() {
        "struct" => {
            for field in &schema.fields {
                field_row(ui, field, path);
            }
        }
        "list" => {
            if let Some(item) = &schema.item {
                let each = FieldSchema { name: "each".into(), ty: (**item).clone() };
                field_row(ui, &each, path);
            }
        }
        "enum" => {
            // All unit variants (a key, a button): one wrapped line.
            if schema.variants.iter().all(|v| v.fields.is_empty()) {
                ui.label(egui::RichText::new(format!("one of ({})", schema.variants.len())).weak());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for v in &schema.variants {
                        ui.label(egui::RichText::new(&v.name).monospace().small());
                    }
                });
                return;
            }
            for v in &schema.variants {
                let path = format!("{path}/{}", v.name);
                match v.fields.as_slice() {
                    [] => {
                        leaf_row(ui, egui::RichText::new(&v.name).italics());
                    }
                    // `Key(KeyEvent)`: open straight into the one field's type.
                    [only] if only.name == "0" => {
                        let text = format!("{}({})", v.name, short_type(&only.ty.name));
                        if has_parts(&only.ty) {
                            egui::CollapsingHeader::new(egui::RichText::new(text).italics())
                                .id_salt(&path)
                                .show(ui, |ui| schema_tree(ui, &only.ty, &path));
                        } else {
                            leaf_row(ui, egui::RichText::new(text).italics());
                        }
                    }
                    fields => {
                        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
                        let text = format!("{} {{ {} }}", v.name, names.join(", "));
                        egui::CollapsingHeader::new(egui::RichText::new(text).italics()).id_salt(&path).show(ui, |ui| {
                            for field in fields {
                                field_row(ui, field, &path);
                            }
                        });
                    }
                }
            }
        }
        _ => {}
    }
}

/// `name: Type`, opening into the type's parts if it has any.
fn field_row(ui: &mut Ui, field: &FieldSchema, path: &str) {
    let mut text = egui::text::LayoutJob::default();
    let font = egui::TextStyle::Body.resolve(ui.style());
    text.append(&field.name, 0.0, egui::TextFormat::simple(font.clone(), ui.visuals().text_color()));
    let type_name = short_type(&field.ty.name);
    let type_text = if field.ty.kind == "unknown" { format!("{type_name} ?") } else { type_name };
    text.append(&type_text, 8.0, egui::TextFormat::simple(font, ui.visuals().weak_text_color()));
    if has_parts(&field.ty) {
        let path = format!("{path}/{}", field.name);
        egui::CollapsingHeader::new(text).id_salt(&path).show(ui, |ui| schema_tree(ui, &field.ty, &path));
    } else {
        let response = leaf_row(ui, text);
        if field.ty.kind == "unknown" {
            response.on_hover_text(format!("{}
not described (no `Describe`)", field.ty.name));
        }
    }
}

/// A row with nothing to open, lined up with the headers' text.
fn leaf_row(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.horizontal(|ui| {
        ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
        ui.label(text)
    })
    .inner
}

/// A boxed word: the interface (`pin`) stands out, the places around it
/// don't. A pin can be clicked (see [`other_end`]).
fn chip(ui: &mut Ui, text: egui::RichText, pin: bool) -> egui::Response {
    let visuals = ui.visuals();
    let fill = if pin { visuals.widgets.inactive.weak_bg_fill } else { visuals.faint_bg_color };
    let response = egui::Frame::new()
        .fill(fill)
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| ui.label(text))
        .response;
    if pin { response.interact(Sense::click()) } else { response }
}

/// The other end of a link, as boxes: where it is (`block › port`), led by
/// its workstream only when that isn't the selected block's (`here`).
/// Clicking the port (the bold box) asks to go to its block (`jump`).
fn other_end(ui: &mut Ui, end: Option<End<'_>>, here: &str, jump: &RefCell<Option<String>>) {
    let Some(end) = end else {
        ui.weak("?");
        return;
    };
    let place = (end.workstream != here).then_some(end.workstream);
    let segments: Vec<&str> = place.into_iter().chain(end.path.split('/').filter(|s| !s.is_empty())).collect();
    let last = segments.len().saturating_sub(1);
    for (n, segment) in segments.iter().enumerate() {
        if n > 0 {
            ui.weak("›");
        }
        let text = egui::RichText::new(fold_params(segment).0);
        if n < last {
            chip(ui, text, false);
            continue;
        }
        let block = if end.block_path.is_empty() { "the workstream's root" } else { end.block_path };
        let response = chip(ui, text.strong(), true)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("Go to {block}"));
        if response.clicked() {
            *jump.borrow_mut() = Some(end.block.to_owned());
        }
    }
}

/// A block's pin and the row it labels: a mailbox's square, a knob's
/// ring, a port's dot in its type's colour. Of a contracted block, one for
/// all the interfaces alike in it.
fn pin_row(ui: &mut Ui, words: &CanvasText, of: &[&InterfaceNode]) -> PinLook {
    let interface = of[0];
    let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let label = pin_label(&interface.label, of.len());
    words.label(ui, &label, FontId::proportional(PIN_LABEL_SIZE), if interface.knob { weak } else { text });
    let color = if interface.knob { weak } else { type_color(&interface.type_name) };
    let look = if interface.kind == "inbox" || interface.kind == "outbox" {
        PinLook::filled(PinShape::Square, color)
    } else if interface.knob {
        PinLook::hollow(PinShape::Circle, color)
    } else {
        PinLook::filled(PinShape::Circle, color)
    };
    let mut tip = interface_tooltip(interface);
    if of.len() > 1 {
        let paths: Vec<&str> = of.iter().map(|i| i.path.as_str()).collect();
        tip = format!("{} of these:\n{}\n\n{tip}", of.len(), paths.join("\n"));
    }
    look.with_tip(tip)
}

/// `events`, or `events ×6` where a pin stands for several.
fn pin_label(label: &str, count: usize) -> String {
    let label = fold_params(label).0;
    if count > 1 { format!("{label} ×{count}") } else { label }
}

/// A drawn block and its interfaces, inputs and outputs in row order.
struct DrawnBlock<'a> {
    block: &'a BlockNode,
    /// Contracted: how many blocks it stands for (0: only itself).
    contains: usize,
    /// Each pin's interfaces: several where a contracted block has alike ones.
    inputs: Vec<Vec<&'a InterfaceNode>>,
    outputs: Vec<Vec<&'a InterfaceNode>>,
}

/// The workstream viewer's configuration of the canvas.
struct BlockViewer<'a> {
    layout: &'a GraphLayout,
    by_id: &'a HashMap<&'a str, &'a BlockNode>,
    blocks: &'a [DrawnBlock<'a>],
    selected: Option<&'a str>,
    /// A lane whose title was clicked: open or close it.
    toggled: Option<(u32, bool)>,
    /// A block whose chevron was clicked: open or contract it.
    opened: Option<(String, bool)>,
    /// An open parent whose title was clicked, and whether twice.
    picked: Option<(String, bool)>,
}

impl CanvasViewer for BlockViewer<'_> {
    fn frame(&mut self, _node: usize, state: NodeState, visuals: &egui::Visuals) -> NodeFrame {
        NodeFrame { bottom: PAD, ..NodeFrame::standard(visuals, node_stroke(visuals, state.selected, state.hovered)) }
    }

    fn header(&mut self, node: usize, ui: &mut Ui, words: &CanvasText) {
        let block = self.blocks[node].block;
        let contains = self.blocks[node].contains;
        let (mut icon, mut title) = (block_icon(block, None), title(block));
        if contains > 0 {
            title = parent_title(block, contains);
            icon = crate::icons::CHEVRON_RIGHT;
        }
        let header = NodeHeader { icon, title: &title, subtitle: "" };
        let (rect, _) = ui.allocate_exact_size(header.size(ui.painter()), Sense::hover());
        if contains > 0 && chevron(ui, Rect::from_min_size(rect.min, vec2(CHEVRON, CHEVRON)), &block.id, "Show the blocks in it") {
            self.opened = Some((block.id.clone(), true));
        }
        header.draw(ui, words, rect);
    }

    fn input(&mut self, node: usize, input: usize, _wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook {
        pin_row(ui, words, &self.blocks[node].inputs[input])
    }

    fn output(&mut self, node: usize, output: usize, _wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook {
        pin_row(ui, words, &self.blocks[node].outputs[output])
    }

    fn has_tip(&mut self, node: usize) -> bool {
        !self.blocks[node].block.doc.is_empty()
    }

    /// What the block does, or how that begins: all of it is in the details.
    fn tip(&mut self, node: usize, ui: &mut Ui) {
        ui.set_max_width(TIP_WIDTH);
        if crate::doc_text::show_opening(ui, &self.blocks[node].block.doc) {
            ui.weak("Double-click for the rest.");
        }
    }

    /// The lanes (a title bar to click) and their phase bands.
    fn background(&mut self, ui: &mut Ui, words: &CanvasText) {
        let painter = ui.painter().clone();
        let visuals = ui.visuals().clone();
        let (text, weak) = (visuals.text_color(), visuals.weak_text_color());
        for lane in &self.layout.lanes {
            let header = ui
                .interact(lane.header, egui::Id::unique(("okami-graph-lane", lane.workstream)), Sense::click())
                .on_hover_text(if lane.expanded { "Click to close" } else { "Click to open" });
            if header.clicked() {
                self.toggled = Some((lane.workstream, !lane.expanded));
            }
            let fill = if header.hovered() { visuals.widgets.hovered.weak_bg_fill } else { visuals.faint_bg_color };
            painter.rect_filled(lane.rect, 6.0, visuals.faint_bg_color);
            painter.rect_filled(lane.header, 6.0, fill);
            let chevron = if lane.expanded { crate::icons::CHEVRON_DOWN } else { crate::icons::CHEVRON_RIGHT };
            words.text(
                lane.header.left_center() + vec2(PAD, 0.0),
                Align2::LEFT_CENTER,
                format!("{chevron} {}", lane.title),
                FontId::proportional(15.0),
                text,
            );
            for band in &lane.bands {
                painter.rect(
                    band.rect,
                    4.0,
                    Color32::TRANSPARENT,
                    Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color),
                    egui::StrokeKind::Inside,
                );
                words.text(band.rect.left_top() + vec2(PAD, 4.0), Align2::LEFT_TOP, band.title, FontId::proportional(12.0), weak);
            }
        }
        // The open parents, outermost first: a frame, and a title to click
        // (the chevron contracts it, the rest selects it).
        for group in &self.layout.groups {
            let Some(block) = self.by_id.get(group.block.as_str()) else { continue };
            let id = egui::Id::unique(("okami-graph-group", &group.block));
            let mut bar = ui.interact(group.header, id, Sense::click());
            if !block.doc.is_empty() {
                bar = bar.on_hover_ui(|ui| {
                    ui.set_max_width(TIP_WIDTH);
                    if crate::doc_text::show_opening(ui, &block.doc) {
                        ui.weak("Double-click for the rest.");
                    }
                });
            }
            if bar.clicked() {
                self.picked = Some((group.block.clone(), bar.double_clicked()));
            }
            let stroke = node_stroke(&visuals, self.selected == Some(group.block.as_str()), bar.hovered());
            painter.rect(group.rect, 6.0, visuals.faint_bg_color, stroke, egui::StrokeKind::Inside);
            let at = Rect::from_min_size(group.header.min + vec2(PAD * 0.5, (GROUP_TITLE - CHEVRON) / 2.0), vec2(CHEVRON, CHEVRON));
            if chevron(ui, at, &group.block, "Contract it to one box") {
                self.opened = Some((group.block.clone(), false));
            }
            words.text(
                pos2(group.header.left() + PAD, group.header.center().y),
                Align2::LEFT_CENTER,
                format!("{} {}", crate::icons::CHEVRON_DOWN, group.title),
                FontId::proportional(13.0),
                text,
            );
        }
    }

    /// The open parents' title bars, over the wires that cross them (their
    /// text is above all this), and `host` at the end of a link to a
    /// listener outside the engine.
    fn foreground(&mut self, ui: &mut Ui, words: &CanvasText) {
        for group in &self.layout.groups {
            ui.painter().rect_filled(group.header.shrink(2.0), 4.0, ui.visuals().window_fill);
        }
        let weak = ui.visuals().weak_text_color();
        for edge in self.layout.edges.iter().filter(|e| e.listener) {
            words.text(edge.to, Align2::LEFT_CENTER, " host", FontId::proportional(11.0), weak);
        }
    }
}

/// The place to click to open or contract `block` (its chevron is drawn
/// with the title's text). Whether it was.
fn chevron(ui: &Ui, rect: Rect, block: &str, hint: &str) -> bool {
    let response = ui.interact(rect, egui::Id::unique(("okami-graph-chevron", block)), Sense::click());
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(hint).clicked()
}

fn interface_tooltip(i: &InterfaceNode) -> String {
    let mut tip = format!("{} ({})\n{}\nmerge: {}", i.path, i.kind, i.type_name, i.merge);
    if i.knob {
        tip.push_str("\nunconnected input: a knob");
    }
    if !i.exposed {
        tip.push_str("\nprivate (not exposed by the root)");
    }
    tip.push_str(&format!("\nid: {}", i.id));
    tip
}

/// An interface kind's icon (VS Code's: see [`crate::icons`]).
fn kind_symbol(kind: &str) -> char {
    use crate::icons::*;
    match kind {
        "in" => SIGN_IN,
        "out" => SIGN_OUT,
        "inbox" => MAIL,
        "outbox" => SEND,
        _ => '?',
    }
}

/// A block's icon, as VS Code's sidebar shows it: a workstream (its root:
/// the workstream's own icon), a composite, or a leaf.
fn block_icon(block: &BlockNode, ws: Option<&WorkstreamGraph>) -> char {
    use crate::icons::*;
    if block.parent.is_none() {
        ws.map_or(SERVER_PROCESS, |ws| workstream(ws.icon.as_deref(), ws.realtime))
    } else if !block.children.is_empty() {
        SYMBOL_NAMESPACE
    } else {
        SYMBOL_CLASS
    }
}

/// A block's display name: its label (a root's is its workstream's), or,
/// from engines that don't name roots, its type.
fn title(block: &BlockNode) -> String {
    if block.label.is_empty() { format!("{} (root)", short_type(&block.type_name)) } else { block.label.clone() }
}

/// `okami_audio::blocks::Gain` → `Gain`; `a::Events<b::KeyEvent>` →
/// `Events<KeyEvent>`: every path shortened to its last segment.
pub fn short_type(type_name: &str) -> String {
    let mut out = String::with_capacity(type_name.len());
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut String| {
        out.push_str(token.rsplit("::").next().unwrap_or(token));
        token.clear();
    };
    for c in type_name.chars() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            token.push(c);
        } else {
            flush(&mut token, &mut out);
            out.push(c);
        }
    }
    flush(&mut token, &mut out);
    out
}

/// Generic types shown without their parameters: an ECS query's, delta's
/// or store's components make a name too long to read. The details list
/// the parameters on request.
const FOLDED: [&str; 3] = ["Query", "DatabaseDelta", "Store"];

/// `text` (a type name, shortened, or a label) with the parameters of every
/// [`FOLDED`] type left out, and the parameters of the first one, split:
/// `Query<(A, Option<B>)>` → (`Query`, [`A`, `Option<B>`]);
/// `Option<DatabaseDelta<(A, B)>>` → (`Option<DatabaseDelta>`, [`A`, `B`]). A single
/// tuple parameter is split into its elements. Anything else is unchanged.
pub fn fold_params(text: &str) -> (String, Option<Vec<String>>) {
    let chars: Vec<char> = text.chars().collect();
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == ':';
    let (mut out, mut parts) = (String::with_capacity(text.len()), None);
    let mut at = 0;
    while at < chars.len() {
        if !is_word(chars[at]) {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let start = at;
        while at < chars.len() && is_word(chars[at]) {
            at += 1;
        }
        let word: String = chars[start..at].iter().collect();
        out.push_str(&word);
        let name = word.rsplit("::").next().unwrap_or(&word);
        if !FOLDED.contains(&name) || chars.get(at) != Some(&'<') {
            continue;
        }
        // The matching `>` (`->`, in a `fn` type, isn't one).
        let mut depth = 0usize;
        let close = (at..chars.len()).find(|&j| {
            match chars[j] {
                '<' => depth += 1,
                '>' if j == 0 || chars[j - 1] != '-' => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        let Some(close) = close else { continue }; // unbalanced: leave it as it is
        let inner: String = chars[at + 1..close].iter().collect();
        parts.get_or_insert_with(|| {
            let mut items = split_top_level(&inner);
            if let [only] = items.as_slice()
                && let Some(tuple) = only.strip_prefix('(').and_then(|t| t.strip_suffix(')'))
            {
                items = split_top_level(tuple);
            }
            items
        });
        at = close + 1;
    }
    (out, parts)
}

/// `a, B<c, d>, (e, f)` → `a`, `B<c, d>`, `(e, f)`: split at commas outside
/// any brackets, trimmed.
fn split_top_level(text: &str) -> Vec<String> {
    let (mut items, mut item, mut depth, mut previous) = (Vec::new(), String::new(), 0i32, ' ');
    for c in text.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' if previous != '-' => depth -= 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                items.push(std::mem::take(&mut item).trim().to_owned());
                previous = c;
                continue;
            }
            _ => {}
        }
        item.push(c);
        previous = c;
    }
    items.push(item.trim().to_owned());
    items.retain(|i| !i.is_empty());
    items
}

// ---- layout (pure: no egui context needed, so it's unit-tested) ---------------------

#[derive(Debug)]
struct GraphLayout {
    lanes: Vec<LaneBox>,
    /// The open parents, each before those inside it.
    groups: Vec<GroupBox>,
    nodes: Vec<NodeBox>,
    edges: Vec<EdgeLine>,
    bounds: Rect,
}

impl Default for GraphLayout {
    fn default() -> Self {
        Self { lanes: Vec::new(), groups: Vec::new(), nodes: Vec::new(), edges: Vec::new(), bounds: Rect::NOTHING }
    }
}

#[derive(Debug)]
struct LaneBox {
    workstream: u32,
    title: String,
    rect: Rect,
    /// The title bar: click to open or close.
    header: Rect,
    expanded: bool,
    /// Begin, Parallel and End, in an open workstream with phases.
    bands: Vec<BandBox>,
}

#[derive(Debug)]
struct BandBox {
    title: &'static str,
    rect: Rect,
}

/// An open parent: a frame around its children.
#[derive(Debug)]
struct GroupBox {
    block: String,
    /// Its icon, name, type and how many blocks are in it.
    title: String,
    rect: Rect,
    /// The title bar.
    header: Rect,
}

#[derive(Debug)]
struct NodeBox {
    block: String,
    /// Contracted: how many blocks it stands for (0: only itself).
    contains: usize,
    /// Its column in its parent.
    #[cfg_attr(not(test), allow(dead_code))] // checked by the tests
    column: usize,
    rect: Rect,
    pins: Vec<PinBox>,
}

#[derive(Debug)]
struct PinBox {
    /// Several on a contracted block, where it has alike ones.
    interfaces: Vec<String>,
    input: bool,
    pos: Pos2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum EdgeKind {
    Port,
    Mail,
    Engine,
}

#[derive(Debug)]
struct EdgeLine {
    /// The interfaces it links (`to`: none for a listener outside the engine).
    from_id: String,
    to_id: Option<String>,
    from: Pos2,
    to: Pos2,
    kind: EdgeKind,
    type_name: String,
    from_block: Option<String>,
    to_block: Option<String>,
    /// Ends at a listener outside the engine (no inbox to point at).
    listener: bool,
}

fn is_input(kind: &str) -> bool {
    kind == "in" || kind == "inbox"
}

/// The phases, in order, as the protocol names them, and their band titles.
const PHASES: [(&str, &str); 3] = [("begin", "Begin"), ("parallel", "Parallel"), ("end", "End")];

impl GraphLayout {
    fn new(graph: &EngineGraph, folds: &Folds) -> Self {
        let mut layout = GraphLayout::default();
        // Interface ID → (block ID, input?, type).
        let mut owner: HashMap<&str, (&str, &InterfaceNode)> = HashMap::new();
        for block in graph.workstreams.iter().flat_map(|w| &w.blocks) {
            for i in &block.interfaces {
                owner.insert(&i.id, (&block.id, i));
            }
        }
        // The interfaces linked to another workstream, or to a listener.
        let outside: HashSet<&str> =
            graph.mail_links.iter().flat_map(|l| [Some(l.from.as_str()), l.to.as_deref()]).flatten().collect();
        // Where links end whose interface is in a collapsed lane: its title
        // bar (inputs on the left, outputs on the right).
        let mut anchors: HashMap<&str, Pos2> = HashMap::new();

        let mut top = 0.0;
        for ws in &graph.workstreams {
            let open = !folds.closed.contains(&ws.id);
            let phased = ws.blocks.iter().any(|b| b.phase.is_some());
            let icon = crate::icons::workstream(ws.icon.as_deref(), ws.realtime);
            let realtime = if ws.realtime { " · real-time" } else { "" };
            let phases = if phased { " · begin → parallel → end" } else { "" };
            let lane_title = format!("{icon} {}{realtime} · {} blocks{phases}", ws.label, ws.blocks.len());
            let lane_top = top;

            if !open {
                let width = COLLAPSED_WIDTH.max(lane_title.chars().count() as f32 * CHAR + 6.0 * PAD);
                let rect = Rect::from_min_size(pos2(0.0, lane_top), vec2(width, LANE_TITLE + PAD));
                for block in &ws.blocks {
                    for i in &block.interfaces {
                        let pos = if is_input(&i.kind) { rect.left_center() } else { rect.right_center() };
                        anchors.insert(&i.id, pos);
                    }
                }
                layout.lanes.push(LaneBox {
                    workstream: ws.id,
                    title: lane_title,
                    rect,
                    header: rect,
                    expanded: false,
                    bands: Vec::new(),
                });
                top = rect.bottom() + LANE_GAP;
                continue;
            }

            let tree = Tree::new(ws, &owner, &outside, folds);
            // What's drawn side by side: the workstream's blocks, or with
            // phases a band each. A parent holding a phase's blocks is the
            // band itself. (An empty phase still gets a narrow one, so Begin
            // and End always show.)
            let root = tree.block(&ws.root).or_else(|| ws.blocks.iter().find(|b| b.parent.is_none()));
            let mut sections: Vec<(Option<&'static str>, Vec<Piece<'_>>)> = Vec::new();
            if let Some(root) = root {
                let own = (!root.interfaces.is_empty()).then_some(Piece::Own(root));
                let children = || tree.children(root);
                if phased {
                    let unphased = children().filter(|b| !PHASES.iter().any(|(p, _)| b.phase.as_deref() == Some(*p)));
                    let first: Vec<_> = own.into_iter().chain(unphased.map(Piece::Tree)).collect();
                    if !first.is_empty() {
                        sections.push((None, first));
                    }
                    for (phase, name) in PHASES {
                        let mut pieces = Vec::new();
                        for block in children().filter(|b| b.phase.as_deref() == Some(phase)) {
                            if block.children.is_empty() {
                                pieces.push(Piece::Tree(block));
                            } else {
                                pieces.extend((!block.interfaces.is_empty()).then_some(Piece::Own(block)));
                                pieces.extend(tree.children(block).map(Piece::Tree));
                            }
                        }
                        sections.push((Some(name), pieces));
                    }
                } else {
                    sections.push((None, own.into_iter().chain(children().map(Piece::Tree)).collect()));
                }
            }

            let blocks_top = lane_top + LANE_TITLE + PAD + if phased { BAND_TITLE } else { 0.0 };
            let mut x = PAD * 2.0;
            let mut lane_bottom = lane_top + LANE_TITLE + 40.0;
            let mut bands = Vec::new();
            for (band, pieces) in sections {
                let arranged = tree.arrange(pieces, 0);
                let width = if band.is_some() { arranged.size.x.max(60.0) } else { arranged.size.x };
                let bottom = blocks_top + arranged.size.y + NODE_GAP;
                lane_bottom = lane_bottom.max(bottom);
                arranged.place(pos2(x, blocks_top), &mut layout);
                bands.extend(band.map(|title| (title, x, x + width)));
                x += width + COLUMN_GAP;
            }
            let bands = bands
                .into_iter()
                .map(|(title, left, right)| BandBox {
                    title,
                    rect: Rect::from_min_max(
                        pos2(left - PAD * 1.5, lane_top + LANE_TITLE),
                        pos2(right + PAD * 1.5, lane_bottom - PAD),
                    ),
                })
                .collect();
            let right = x.max(MIN_WIDTH + 4.0 * PAD) - COLUMN_GAP + 2.0 * PAD;
            let rect = Rect::from_min_max(pos2(0.0, lane_top), pos2(right.max(COLLAPSED_WIDTH), lane_bottom));
            layout.lanes.push(LaneBox {
                workstream: ws.id,
                title: lane_title,
                header: Rect::from_min_size(rect.min, vec2(rect.width(), LANE_TITLE)),
                rect,
                expanded: true,
                bands,
            });
            top = lane_bottom + LANE_GAP;
        }

        let pins: HashMap<&str, (Pos2, &str)> = layout
            .nodes
            .iter()
            .flat_map(|n| n.pins.iter().map(move |p| (p, n.block.as_str())))
            .flat_map(|(p, block)| p.interfaces.iter().map(move |i| (i.as_str(), (p.pos, block))))
            .collect();
        let contracted: HashSet<&str> = layout.nodes.iter().filter(|n| n.contains > 0).map(|n| n.block.as_str()).collect();
        // Links between the same two pins are drawn once.
        let mut drawn = HashSet::new();
        let place = |p: Pos2| (p.x.to_bits(), p.y.to_bits());
        let mut edge = |from: &str, to: Option<&str>, kind: EdgeKind| {
            // An end in an open lane is its pin; in a closed one, the lane's
            // title bar. A link with both ends in the same closed lane
            // isn't drawn.
            let start = pins.get(from).map(|&(p, b)| (p, Some(b))).or_else(|| Some((*anchors.get(from)?, None)));
            let Some((start, from_block)) = start else { return };
            let end = to.and_then(|to| pins.get(to).map(|&(p, b)| (p, Some(b))).or_else(|| Some((*anchors.get(to)?, None))));
            // To a block inside a contracted one, from inside it.
            if to.is_some() && end.is_none() {
                return;
            }
            if from_block.is_some_and(|b| contracted.contains(b) && end.is_some_and(|(_, to)| to == Some(b))) {
                return;
            }
            if from_block.is_none() && end.is_some_and(|(p, b)| b.is_none() && p.y == start.y) {
                return;
            }
            if from_block.is_none() && to.is_none() {
                return; // a listener on a closed lane
            }
            if !drawn.insert((place(start), end.map(|(p, _)| place(p)), kind)) {
                return;
            }
            let type_name = owner.get(from).map(|(_, i)| i.type_name.clone()).unwrap_or_default();
            layout.edges.push(EdgeLine {
                from_id: from.to_owned(),
                to_id: to.map(str::to_owned),
                from: start,
                to: end.map_or(start + vec2(60.0, 0.0), |(p, _)| p),
                kind,
                type_name,
                from_block: from_block.map(str::to_owned),
                to_block: end.and_then(|(_, b)| b.map(str::to_owned)),
                listener: to.is_none(),
            });
        };
        for ws in &graph.workstreams {
            for l in &ws.links {
                edge(&l.from, Some(&l.to), EdgeKind::Port);
            }
            for l in &ws.mail_links {
                edge(&l.from, Some(&l.to), EdgeKind::Mail);
            }
        }
        for l in &graph.mail_links {
            edge(&l.from, l.to.as_deref(), EdgeKind::Engine);
        }

        layout.bounds = layout.lanes.iter().map(|l| l.rect).reduce(|a, b| a.union(b)).unwrap_or(Rect::NOTHING);
        layout
    }
}

/// One workstream's block tree, as it's folded, being laid out.
struct Tree<'a> {
    blocks: HashMap<&'a str, &'a BlockNode>,
    /// Links by the blocks at their ends: ports.
    links: Vec<(&'a str, &'a str)>,
    /// Links by the interfaces at their ends, each with its block: ports and mail.
    ends: Vec<[(&'a str, &'a str); 2]>,
    /// Interfaces linked outside the workstream.
    outside: &'a HashSet<&'a str>,
    folds: &'a Folds,
}

/// A thing to place in a parent.
#[derive(Clone, Copy)]
enum Piece<'a> {
    /// A block, with what's in it.
    Tree(&'a BlockNode),
    /// A parent's own interfaces: a box beside its children.
    Own(&'a BlockNode),
}

/// A piece laid out: its size, and what to draw from its top left.
struct Laid<'a> {
    size: egui::Vec2,
    kind: LaidKind<'a>,
}

enum LaidKind<'a> {
    Node { block: &'a BlockNode, contains: usize, inputs: Vec<Vec<&'a InterfaceNode>>, outputs: Vec<Vec<&'a InterfaceNode>> },
    Group { block: &'a BlockNode, contains: usize, inside: Arranged<'a> },
}

/// Pieces in columns: each with its place and column.
struct Arranged<'a> {
    size: egui::Vec2,
    pieces: Vec<(egui::Vec2, usize, Laid<'a>)>,
}

impl<'a> Tree<'a> {
    fn new(
        ws: &'a WorkstreamGraph,
        owner: &HashMap<&'a str, (&'a str, &'a InterfaceNode)>,
        outside: &'a HashSet<&'a str>,
        folds: &'a Folds,
    ) -> Self {
        let block = |interface: &str| owner.get(interface).map(|&(block, _)| block);
        let links = ws.links.iter().filter_map(|l| Some((block(&l.from)?, block(&l.to)?))).collect();
        let ends = (ws.links.iter().chain(&ws.mail_links))
            .filter_map(|l| Some([(l.from.as_str(), block(&l.from)?), (l.to.as_str(), block(&l.to)?)]))
            .collect();
        Self { blocks: ws.blocks.iter().map(|b| (b.id.as_str(), b)).collect(), links, ends, outside, folds }
    }

    fn block(&self, id: &str) -> Option<&'a BlockNode> {
        self.blocks.get(id).copied()
    }

    fn children(&self, block: &'a BlockNode) -> impl Iterator<Item = &'a BlockNode> + '_ {
        block.children.iter().filter_map(|id| self.block(id))
    }

    /// `block` and everything in it.
    fn within(&self, block: &'a BlockNode) -> Vec<&'a BlockNode> {
        let mut all = vec![block];
        let mut at = 0;
        while let Some(&next) = all.get(at) {
            all.extend(self.children(next));
            at += 1;
        }
        all
    }

    /// `pieces` in columns by their depth along the links between them;
    /// `depth`: how many frames they're in.
    fn arrange(&self, pieces: Vec<Piece<'a>>, depth: usize) -> Arranged<'a> {
        // Which piece each block is in, and when each piece first runs.
        let mut piece_of: HashMap<&str, usize> = HashMap::new();
        let mut order = Vec::with_capacity(pieces.len());
        for (k, piece) in pieces.iter().enumerate() {
            let blocks = match *piece {
                Piece::Own(block) => vec![block],
                Piece::Tree(block) => self.within(block),
            };
            piece_of.extend(blocks.iter().map(|b| (b.id.as_str(), k)));
            // (One without interfaces, a parent or a linking block, does no work.)
            let runs = blocks.iter().filter(|b| !b.interfaces.is_empty()).map(|b| b.order).min();
            order.push(runs.unwrap_or(blocks[0].order));
        }
        let mut before: Vec<HashSet<usize>> = vec![HashSet::new(); pieces.len()];
        for (from, to) in &self.links {
            if let (Some(&from), Some(&to)) = (piece_of.get(from), piece_of.get(to))
                && from != to
            {
                before[to].insert(from);
            }
        }
        // Each after all it reads, in execution order where that leaves a
        // choice. Two parents can each read from the other (a kind's
        // passes run at different times): then the first to run goes first,
        // and the links back to it run leftwards.
        let mut left: Vec<usize> = (0..pieces.len()).collect();
        left.sort_by_key(|&k| order[k]);
        let mut column: Vec<Option<usize>> = vec![None; pieces.len()];
        let mut sequence = Vec::with_capacity(pieces.len());
        while !left.is_empty() {
            let ready = left.iter().position(|&k| before[k].iter().all(|&b| column[b].is_some())).unwrap_or(0);
            let k = left.remove(ready);
            column[k] = Some(before[k].iter().filter_map(|&b| column[b]).max().map_or(0, |c| c + 1));
            sequence.push(k);
        }
        sequence.sort_by_key(|&k| order[k]);

        let columns = column.iter().flatten().max().map_or(0, |c| c + 1);
        let laid: Vec<(usize, Laid<'a>)> =
            sequence.into_iter().map(|k| (column[k].unwrap_or(0), self.lay_out(pieces[k], depth))).collect();
        // Boxes in a column are as wide as the widest box; a frame has its own width.
        let (mut box_width, mut width) = (vec![0.0f32; columns], vec![0.0f32; columns]);
        for (c, piece) in &laid {
            width[*c] = width[*c].max(piece.size.x);
            if matches!(piece.kind, LaidKind::Node { .. }) {
                box_width[*c] = box_width[*c].max(piece.size.x);
            }
        }
        let mut left = Vec::with_capacity(columns);
        let mut x = 0.0;
        for w in &width {
            left.push(x);
            x += w + COLUMN_GAP;
        }
        let mut y = vec![0.0f32; columns];
        let mut out = Arranged { size: vec2((x - COLUMN_GAP).max(0.0), 0.0), pieces: Vec::with_capacity(laid.len()) };
        for (c, mut piece) in laid {
            if matches!(piece.kind, LaidKind::Node { .. }) {
                piece.size.x = box_width[c];
            }
            let at = vec2(left[c], y[c]);
            out.size.y = out.size.y.max(at.y + piece.size.y);
            y[c] += piece.size.y + NODE_GAP;
            out.pieces.push((at, c, piece));
        }
        out
    }

    fn lay_out(&self, piece: Piece<'a>, depth: usize) -> Laid<'a> {
        let block = match piece {
            Piece::Tree(block) if !block.children.is_empty() => block,
            Piece::Tree(block) | Piece::Own(block) => {
                let pins = |input| block.interfaces.iter().filter(|i| is_input(&i.kind) == input).map(|i| vec![i]).collect();
                return Self::node(block, 0, pins(true), pins(false));
            }
        };
        let within = self.within(block);
        let contains = within.len() - 1;
        if self.folds.is_open(block, depth) {
            let own = (!block.interfaces.is_empty()).then_some(Piece::Own(block));
            let inside = self.arrange(own.into_iter().chain(self.children(block).map(Piece::Tree)).collect(), depth + 1);
            let title = parent_title(block, contains).chars().count() as f32 * CHAR + 2.0 * CHEVRON;
            let size = vec2(inside.size.x.max(title) + 2.0 * GROUP_PAD, inside.size.y + GROUP_TITLE + 2.0 * GROUP_PAD);
            return Laid { size, kind: LaidKind::Group { block, contains, inside } };
        }
        // Contracted: a pin for each kind of thing linked to a block outside it.
        let inside: HashSet<&str> = within.iter().map(|b| b.id.as_str()).collect();
        let mut linked: HashSet<&str> = HashSet::new();
        for [(from, from_block), (to, to_block)] in &self.ends {
            if inside.contains(from_block) != inside.contains(to_block) {
                linked.extend([from, to]);
            }
        }
        let mut within = within;
        within.sort_by_key(|b| b.order);
        let (mut inputs, mut outputs): (Vec<Vec<&InterfaceNode>>, Vec<Vec<&InterfaceNode>>) = (Vec::new(), Vec::new());
        for i in within.iter().flat_map(|b| &b.interfaces) {
            if !linked.contains(i.id.as_str()) && !self.outside.contains(i.id.as_str()) {
                continue;
            }
            let side = if is_input(&i.kind) { &mut inputs } else { &mut outputs };
            let alike = |of: &&mut Vec<&InterfaceNode>| (&of[0].kind, &of[0].label, &of[0].type_name) == (&i.kind, &i.label, &i.type_name);
            match side.iter_mut().find(alike) {
                Some(of) => of.push(i),
                None => side.push(vec![i]),
            }
        }
        Self::node(block, contains, inputs, outputs)
    }

    /// A box, as wide as its text needs.
    fn node(block: &'a BlockNode, contains: usize, inputs: Vec<Vec<&'a InterfaceNode>>, outputs: Vec<Vec<&'a InterfaceNode>>) -> Laid<'a> {
        let longest = |pins: &[Vec<&InterfaceNode>]| {
            pins.iter().map(|of| pin_label(&of[0].label, of.len()).chars().count()).max().unwrap_or(0)
        };
        let pins = (longest(&inputs) + longest(&outputs)) as f32 * CHAR + 50.0;
        let title = if contains > 0 { parent_title(block, contains) } else { title(block) };
        // Its icon, or a contracted one's chevron.
        let header = (title.chars().count() + 2) as f32 * CHAR + 2.0 * PAD;
        let rows = inputs.len().max(outputs.len()) as f32;
        let size = vec2(pins.max(header).max(MIN_WIDTH), HEADER + rows * ROW + PAD);
        Laid { size, kind: LaidKind::Node { block, contains, inputs, outputs } }
    }
}

/// A parent's title, open or contracted, without its chevron.
fn parent_title(block: &BlockNode, contains: usize) -> String {
    format!("{} {} · {contains} blocks", block_icon(block, None), title(block))
}

impl Arranged<'_> {
    /// Add them to `layout`, their top left at `at`.
    fn place(self, at: Pos2, layout: &mut GraphLayout) {
        for (offset, column, piece) in self.pieces {
            let rect = Rect::from_min_size(at + offset, piece.size);
            match piece.kind {
                LaidKind::Node { block, contains, inputs, outputs } => {
                    let pin = |(row, of): (usize, &Vec<&InterfaceNode>), input: bool| PinBox {
                        interfaces: of.iter().map(|i| i.id.clone()).collect(),
                        input,
                        pos: pos2(
                            if input { rect.left() } else { rect.right() },
                            rect.top() + HEADER + (row as f32 + 0.5) * ROW,
                        ),
                    };
                    let mut pins: Vec<PinBox> = inputs.iter().enumerate().map(|p| pin(p, true)).collect();
                    pins.extend(outputs.iter().enumerate().map(|p| pin(p, false)));
                    layout.nodes.push(NodeBox { block: block.id.clone(), contains, column, rect, pins });
                }
                LaidKind::Group { block, contains, inside } => {
                    layout.groups.push(GroupBox {
                        block: block.id.clone(),
                        title: parent_title(block, contains),
                        rect,
                        header: Rect::from_min_size(rect.min, vec2(rect.width(), GROUP_TITLE)),
                    });
                    inside.place(rect.min + vec2(GROUP_PAD, GROUP_TITLE + GROUP_PAD), layout);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use okami_protocol::{EngineMailLink, Link, WorkstreamGraph};

    use super::*;

    fn interface(id: &str, kind: &str) -> InterfaceNode {
        InterfaceNode {
            id: id.into(),
            label: id.into(),
            path: id.into(),
            kind: kind.into(),
            type_name: "f32".into(),
            merge: "single".into(),
            exposed: true,
            knob: false,
            schema: None,
            provides: None,
            requests: None,
        }
    }

    fn block(id: &str, parent: Option<&str>, order: usize, interfaces: Vec<InterfaceNode>) -> BlockNode {
        BlockNode {
            id: id.into(),
            label: id.into(),
            path: id.into(),
            type_name: format!("crate::{id}"),
            parent: parent.map(Into::into),
            children: Vec::new(),
            order,
            interfaces,
            phase: None,
            doc: String::new(),
        }
    }

    /// root → (a → b), plus a second workstream `c` mailed from b.
    fn graph() -> EngineGraph {
        let mut root = block("root", None, 0, Vec::new());
        root.children = vec!["a".into(), "b".into()];
        let a = block("a", Some("root"), 1, vec![interface("a.out", "out")]);
        let b = block("b", Some("root"), 2, vec![interface("b.in", "in"), interface("b.level", "outbox")]);
        let c = block("c", None, 0, vec![interface("c.level", "inbox")]);
        let lane = |id, label: &str, blocks, links| WorkstreamGraph {
            id,
            label: label.into(),
            icon: None,
            realtime: false,
            root: "root".into(),
            blocks,
            links,
            mail_links: Vec::new(),
        };
        EngineGraph {
            revision: 1,
            workstreams: vec![
                lane(0, "audio", vec![root, a, b], vec![Link { from: "a.out".into(), to: "b.in".into(), by_tag: false }]),
                lane(1, "render", vec![c], Vec::new()),
            ],
            mail_links: vec![
                EngineMailLink { from: "b.level".into(), to: Some("c.level".into()), by_tag: false },
                EngineMailLink { from: "b.level".into(), to: None, by_tag: false },
            ],
            unresolved_tags: Vec::new(),
        }
    }

    fn all(graph: &EngineGraph) -> HashSet<u32> {
        graph.workstreams.iter().map(|w| w.id).collect()
    }

    fn closed(lanes: HashSet<u32>) -> Folds {
        Folds { closed: lanes, ..Default::default() }
    }

    /// Zoomed in, the canvas's text is laid out at its zoomed size (sharp),
    /// not laid out at zoom 1 and stretched by the scene's transform.
    #[test]
    fn canvas_text_is_laid_out_at_the_zoomed_size() {
        let graph = graph();
        let mut view = GraphView::new();
        view.set_graph(graph.clone());
        // An 800×600 view of a 400×300 part of the scene: zoom 2.
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        view.canvas.set_view_rect(Rect::from_center_size(view.layout.bounds.center(), vec2(400.0, 300.0)));
        view.fit = false;

        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| view.show(ui));
        });
        output.textures_delta.clear();

        let sizes: Vec<f32> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(text) => text.galley.job.sections.first().map(|s| s.format.font_id.size),
                _ => None,
            })
            .collect();
        assert!(!sizes.is_empty(), "the canvas drew no text");
        // The smallest canvas text is 11 pt: doubled, 22.
        assert!(sizes.iter().all(|&size| size >= 22.0), "text laid out at zoom 1: {sizes:?}");
    }

    /// Zoomed far out, no text disappears: tiny text is shrunk with the
    /// scene instead of laid out at a pixel or two.
    #[test]
    fn zoomed_far_out_every_text_is_still_drawn() {
        let graph = graph();
        let count_texts = |zoom: f32| {
            let mut view = GraphView::new();
            view.set_graph(graph.clone());
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
            view.canvas.set_view_rect(Rect::from_center_size(view.layout.bounds.center(), screen.size() / zoom));
            view.fit = false;
            let ctx = egui::Context::default();
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| view.show(ui));
            });
            output.textures_delta.clear();
            output.shapes.iter().filter(|c| matches!(c.shape, Shape::Text(_))).count()
        };
        let normal = count_texts(1.0);
        assert!(normal > 0);
        assert_eq!(count_texts(0.15), normal, "text went missing zoomed out");
    }

    #[test]
    fn layout_columns_lanes_and_edges() {
        let graph = graph();
        let layout = GraphLayout::new(&graph, &Folds::default());
        let node = |id: &str| layout.nodes.iter().find(|n| n.block == id).unwrap();
        // The pure composite root isn't a box; the root of `render` is (it
        // has interfaces).
        assert_eq!(layout.nodes.len(), 3);
        assert!(layout.nodes.iter().all(|n| n.block != "root"));
        assert_eq!((node("a").column, node("b").column), (0, 1));
        assert!(node("a").rect.right() < node("b").rect.left());
        assert_eq!(layout.lanes.len(), 2);
        assert!(layout.lanes[0].rect.bottom() < layout.lanes[1].rect.top());
        assert!(layout.lanes[1].rect.contains_rect(node("c").rect));

        let kinds: Vec<EdgeKind> = layout.edges.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, [EdgeKind::Port, EdgeKind::Engine, EdgeKind::Engine]);
        // The port link runs from a's output pin (right edge) to b's input (left edge).
        let port = &layout.edges[0];
        assert_eq!((port.from.x, port.to.x), (node("a").rect.right(), node("b").rect.left()));
        assert!(layout.edges[2].listener);
        assert!(layout.bounds.contains_rect(node("c").rect));
    }

    /// The pointer resting on a block shows its description, long ones cut
    /// short; on a pin, only the pin's.
    #[test]
    fn resting_on_a_block_shows_its_description() {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
        let mut view = GraphView::new();
        let mut graph = graph();
        let long = "And more. ".repeat(80);
        for (block, doc) in graph.workstreams[0].blocks.iter_mut().zip(["", "Makes a sound.", &format!("Takes it.\n\n{long}")]) {
            block.doc = doc.into();
        }
        view.set_graph(graph);
        view.canvas.set_view_rect(Rect::from_min_size(pos2(-100.0, -100.0), vec2(1000.0, 800.0)));
        view.fit = false;
        let mut time = 0.0;
        let mut texts = |view: &mut GraphView, at: Pos2| {
            let mut texts = String::new();
            for _ in 0..12 {
                time += 0.1;
                let events = vec![egui::Event::PointerMoved(at)];
                let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0)));
                let input = egui::RawInput { events, screen_rect, time: Some(time), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| view.show(ui));
                out.textures_delta.clear();
                let drawn = out.shapes.iter().filter_map(|s| match &s.shape {
                    Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                });
                texts = drawn.collect::<Vec<_>>().join("\n");
            }
            texts
        };
        let on_screen = vec2(100.0, 100.0);
        let node = |view: &GraphView, id: &str| view.layout.nodes.iter().find(|n| n.block == id).unwrap().rect;
        let title = |rect: Rect| pos2(rect.center().x, rect.top() + 8.0) + on_screen;
        let (a, b) = (node(&view, "a"), node(&view, "b"));
        let shown = texts(&mut view, title(a));
        assert!(shown.contains("Makes a sound.") && !shown.contains("Double-click"), "{shown}");
        let shown = texts(&mut view, title(b));
        assert!(shown.contains("Takes it.") && !shown.contains("And more.") && shown.contains("Double-click"), "{shown}");
        let shown = texts(&mut view, pos2(900.0, 780.0));
        assert!(!shown.contains("Takes it."), "beside every block: {shown}");
    }

    /// A click on a block selects it, one beside every block selects none;
    /// one on a lane's title only opens or closes it.
    #[test]
    fn clicking_beside_the_blocks_selects_none() {
        let ctx = egui::Context::default();
        let mut view = GraphView::new();
        view.set_graph(graph());
        assert!(view.is_expanded(0) && view.is_expanded(1), "lanes start open");
        view.canvas.set_view_rect(Rect::from_min_size(pos2(-100.0, -100.0), vec2(1000.0, 800.0)));
        view.fit = false;
        let (block, lane, header) = (view.layout.nodes[0].rect, view.layout.lanes[0].rect, view.layout.lanes[0].header);
        let click = |view: &mut GraphView, at: Pos2| {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for events in [vec![], vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
                // As big as the view's rect, and so at zoom 1.
                let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0)));
                let mut out = ctx.run_ui(egui::RawInput { events, screen_rect, ..Default::default() }, |ui| view.show(ui));
                out.textures_delta.clear();
            }
        };
        let on_screen = vec2(100.0, 100.0);
        let title = pos2(block.center().x, block.top() + 8.0) + on_screen;
        click(&mut view, title);
        assert_eq!(view.selected(), Some("a"));
        // In the lane, under the block.
        let beside = pos2(block.center().x, (block.bottom() + lane.bottom()) / 2.0) + on_screen;
        click(&mut view, beside);
        assert_eq!(view.selected(), None, "inside the lane");
        click(&mut view, title);
        click(&mut view, pos2(500.0, 790.0));
        assert_eq!(view.selected(), None, "outside every lane");
        click(&mut view, title);
        click(&mut view, header.center() + on_screen);
        assert!(!view.is_expanded(0) && view.selected() == Some("a"));
    }

    #[test]
    fn a_closed_lanes_links_end_at_its_title() {
        let layout = GraphLayout::new(&graph(), &closed(all(&graph())));
        // No boxes, just two title bars.
        assert!(layout.nodes.is_empty());
        assert_eq!(layout.lanes.len(), 2);
        assert!(layout.lanes.iter().all(|l| !l.expanded && l.header == l.rect));
        // The in-lane port link isn't drawn; the engine's mail link runs
        // between the two title bars (the listener has nowhere to go).
        assert_eq!(layout.edges.len(), 1);
        let edge = &layout.edges[0];
        assert_eq!(edge.kind, EdgeKind::Engine);
        assert_eq!(edge.from, layout.lanes[0].rect.right_center());
        assert_eq!(edge.to, layout.lanes[1].rect.left_center());

        // Opening one: its blocks appear, the mail link starts at b's pin.
        let layout = GraphLayout::new(&graph(), &closed(HashSet::from([1])));
        assert_eq!(layout.nodes.len(), 2);
        assert!(layout.edges.iter().any(|e| e.kind == EdgeKind::Engine && e.from_block.as_deref() == Some("b")));
    }

    /// root → (src → group (x → y, mid (z)) → sink): `group`'s x and z both
    /// read src, y goes to sink.
    fn nested() -> EngineGraph {
        let tree = [("root", None, vec!["src", "group", "sink"]), ("group", Some("root"), vec!["x", "y", "mid"]), ("mid", Some("group"), vec!["z"])];
        let leaf = |id: &str, parent: &str, order, pins: &[&str]| {
            let pin = |p: &&str| {
                let mut i = interface(&format!("{id}.{p}"), if p.starts_with("in") { "in" } else { "out" });
                i.label = p.to_string();
                i
            };
            block(id, Some(parent), order, pins.iter().map(pin).collect())
        };
        let mut blocks: Vec<BlockNode> = tree
            .into_iter()
            .map(|(id, parent, children)| {
                let mut b = block(id, parent, 0, Vec::new());
                b.children = children.into_iter().map(Into::into).collect();
                b
            })
            .collect();
        blocks.extend([
            leaf("src", "root", 1, &["out"]),
            leaf("x", "group", 2, &["in", "out"]),
            leaf("y", "group", 3, &["in", "out"]),
            leaf("z", "mid", 4, &["in"]),
            leaf("sink", "root", 5, &["in"]),
        ]);
        let link = |from: &str, to: &str| Link { from: from.into(), to: to.into(), by_tag: true };
        let mut graph = graph();
        graph.mail_links.clear();
        graph.workstreams.truncate(1);
        graph.workstreams[0].blocks = blocks;
        graph.workstreams[0].links =
            vec![link("src.out", "x.in"), link("src.out", "z.in"), link("x.out", "y.in"), link("y.out", "sink.in")];
        graph
    }

    fn names(layout: &GraphLayout) -> Vec<&str> {
        let mut names: Vec<&str> = layout.nodes.iter().map(|n| n.block.as_str()).collect();
        names.sort();
        names
    }

    /// An open parent is a frame around its children, in its parent's
    /// columns; a parent inside it starts contracted.
    #[test]
    fn parents_are_frames_around_their_children() {
        let layout = GraphLayout::new(&nested(), &Folds::default());
        assert_eq!(names(&layout), ["mid", "sink", "src", "x", "y"]);
        let node = |id: &str| layout.nodes.iter().find(|n| n.block == id).unwrap();
        let [group] = layout.groups.as_slice() else { panic!("{:?}", layout.groups) };
        assert_eq!(group.block, "group");
        for inside in ["x", "y", "mid"] {
            assert!(group.rect.contains_rect(node(inside).rect), "{inside}");
            assert!(!group.header.intersects(node(inside).rect), "{inside}");
        }
        assert!(node("src").rect.right() < group.rect.left() && group.rect.right() < node("sink").rect.left());
        assert_eq!((node("x").column, node("y").column, node("mid").contains), (0, 1, 1));
        // Boxes never overlap.
        for (i, a) in layout.nodes.iter().enumerate() {
            assert!(layout.nodes[i + 1..].iter().all(|b| !a.rect.intersects(b.rect)));
        }
    }

    /// A contracted parent is one box: a pin for what's linked outside it,
    /// one for alike ones; links inside it, and the same link twice, aren't drawn.
    #[test]
    fn a_contracted_parent_is_one_box() {
        let folds = Folds { blocks: HashMap::from([("group".into(), false)]), ..Default::default() };
        let layout = GraphLayout::new(&nested(), &folds);
        assert_eq!(names(&layout), ["group", "sink", "src"]);
        assert!(layout.groups.is_empty());
        let group = layout.nodes.iter().find(|n| n.block == "group").unwrap();
        assert_eq!((group.contains, group.column), (4, 1));
        let pins: Vec<_> = group.pins.iter().map(|p| (p.input, p.interfaces.join(" "))).collect();
        assert_eq!(pins, [(true, "x.in z.in".to_owned()), (false, "y.out".to_owned())]);
        let edges: Vec<_> =
            layout.edges.iter().map(|e| (e.from_block.as_deref().unwrap(), e.to_block.as_deref().unwrap())).collect();
        assert_eq!(edges, [("src", "group"), ("group", "sink")]);
    }

    /// Two parents that read from each other are still laid out side by side.
    #[test]
    fn parents_that_read_from_each_other_are_laid_out() {
        let mut graph = nested();
        let ws = &mut graph.workstreams[0];
        ws.links.push(Link { from: "sink.out".into(), to: "z.in".into(), by_tag: true });
        ws.blocks.iter_mut().find(|b| b.id == "sink").unwrap().interfaces.push(interface("sink.out", "out"));
        let layout = GraphLayout::new(&graph, &Folds::default());
        assert_eq!(names(&layout), ["mid", "sink", "src", "x", "y"]);
        assert!(layout.edges.iter().any(|e| e.from.x > e.to.x), "one link runs back");
    }

    /// The chevrons open and contract; a frame's title selects its block;
    /// going to a hidden block opens what it's in.
    #[test]
    fn blocks_open_and_contract_by_their_chevrons() {
        let ctx = egui::Context::default();
        let mut view = GraphView::new();
        view.set_graph(nested());
        let origin = pos2(-50.0, -50.0);
        let size = vec2(2000.0, 1000.0);
        view.canvas.set_view_rect(Rect::from_min_size(origin, size));
        view.fit = false;
        let click = |view: &mut GraphView, at: Pos2| {
            let pos = at - origin.to_vec2();
            let button =
                |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            for events in [vec![], vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)]] {
                let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, size));
                let mut out = ctx.run_ui(egui::RawInput { events, screen_rect, ..Default::default() }, |ui| view.show(ui));
                out.textures_delta.clear();
            }
        };
        let header = view.layout.groups[0].header;
        click(&mut view, header.center());
        assert_eq!(view.selected(), Some("group"), "its title selects it");
        assert!(view.is_block_open("group"));
        click(&mut view, header.left_center() + vec2(PAD * 0.5 + CHEVRON / 2.0, 0.0));
        assert!(!view.is_block_open("group"));
        assert_eq!(names(&view.layout), ["group", "sink", "src"]);
        // A new snapshot keeps it so.
        view.set_graph(nested());
        assert!(!view.is_block_open("group"));
        let node = view.layout.nodes.iter().find(|n| n.block == "group").unwrap().rect;
        click(&mut view, node.min + vec2(crate::canvas::NODE_INSET + 6.0, crate::canvas::TITLE_TOP + 6.0));
        assert!(view.is_block_open("group") && !view.is_block_open("mid"));

        view.set_all_blocks_open(false);
        assert_eq!(names(&view.layout), ["group", "sink", "src"]);
        view.select("z");
        assert!(view.is_block_open("group") && view.is_block_open("mid"), "gone to: what it's in opens");
        assert!(view.layout.nodes.iter().any(|n| n.block == "z"));
    }

    /// One workstream with phases: begin (a leaf), work (x → y), end (a leaf).
    fn phased() -> EngineGraph {
        let mut root = block("root", None, 0, Vec::new());
        root.children = vec!["begin".into(), "parallel".into(), "end".into()];
        let phase = |mut b: BlockNode, p: &str| {
            b.phase = Some(p.into());
            b
        };
        let begin = phase(block("begin", Some("root"), 1, vec![interface("begin.tick", "out")]), "begin");
        let mut work = phase(block("parallel", Some("root"), 2, Vec::new()), "parallel");
        work.children = vec!["x".into(), "y".into()];
        let x = phase(block("x", Some("parallel"), 3, vec![interface("x.in", "in"), interface("x.out", "out")]), "parallel");
        let y = phase(block("y", Some("parallel"), 4, vec![interface("y.in", "in")]), "parallel");
        let end = phase(block("end", Some("root"), 5, Vec::new()), "end");
        let link = |from: &str, to: &str| Link { from: from.into(), to: to.into(), by_tag: true };
        EngineGraph {
            revision: 1,
            workstreams: vec![WorkstreamGraph {
                id: 7,
                label: "render".into(),
                icon: Some("device-camera-video".into()),
                realtime: false,
                root: "root".into(),
                blocks: vec![root, begin, work, x, y, end],
                links: vec![link("begin.tick", "x.in"), link("x.out", "y.in")],
                mail_links: Vec::new(),
            }],
            mail_links: Vec::new(),
            unresolved_tags: Vec::new(),
        }
    }

    #[test]
    fn phases_are_bands_begin_work_end() {
        let layout = GraphLayout::new(&phased(), &Folds::default());
        let lane = &layout.lanes[0];
        let titles: Vec<&str> = lane.bands.iter().map(|b| b.title).collect();
        assert_eq!(titles, ["Begin", "Parallel", "End"]);
        let node = |id: &str| layout.nodes.iter().find(|n| n.block == id).unwrap();
        // Each phase's blocks sit inside its band, bands left to right.
        assert!(lane.bands[0].rect.contains_rect(node("begin").rect));
        assert!(lane.bands[1].rect.contains_rect(node("x").rect));
        assert!(lane.bands[1].rect.contains_rect(node("y").rect));
        assert!(lane.bands[2].rect.contains_rect(node("end").rect));
        assert!(lane.bands[0].rect.right() < lane.bands[1].rect.left());
        assert!(lane.bands[1].rect.right() < lane.bands[2].rect.left());
        assert!(lane.rect.contains_rect(lane.bands[2].rect));
        assert!(lane.title.contains("begin → parallel → end"));
    }

    #[test]
    fn short_type_names() {
        assert_eq!(short_type("okami_audio::blocks::effects::Gain"), "Gain");
        assert_eq!(short_type("okami_block::Events<okami_core::input::KeyEvent>"), "Events<KeyEvent>");
        assert_eq!(short_type("f32"), "f32");
        assert_eq!(short_type("(f32, alloc::vec::Vec<u8>)"), "(f32, Vec<u8>)");
    }

    #[test]
    fn queries_and_deltas_are_shown_without_their_parameters() {
        let parts = |items: &[&str]| Some(items.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            fold_params("Query<(RenderSceneGlobals, Option<MaterialValues>)>"),
            ("Query".to_owned(), parts(&["RenderSceneGlobals", "Option<MaterialValues>"]))
        );
        assert_eq!(
            fold_params(&short_type("core::option::Option<okami_ecs::delta::DatabaseDelta<(a::Transform, b::Pose)>>")),
            ("Option<DatabaseDelta>".to_owned(), parts(&["Transform", "Pose"]))
        );
        assert_eq!(fold_params("Query<(Position,)>"), ("Query".to_owned(), parts(&["Position"])));
        assert_eq!(fold_params("Store<RenderSceneGlobals>"), ("Store".to_owned(), parts(&["RenderSceneGlobals"])));
        assert_eq!(fold_params("Events<KeyEvent>"), ("Events<KeyEvent>".to_owned(), None), "others keep theirs");
        assert_eq!(fold_params("QueryView<A>"), ("QueryView<A>".to_owned(), None), "whole words only");
        assert_eq!(fold_params("Query<(fn() -> A, B)>").1, parts(&["fn() -> A", "B"]));
        assert_eq!(fold_params("Query<(A, B"), ("Query<(A, B".to_owned(), None), "unbalanced: unchanged");
    }

    #[test]
    fn a_clicked_type_opens_its_outermost_path_or_past_wrappers() {
        let query = "okami_ecs::query::Query<(okami_visual::scene::RenderSceneGlobals, core::option::Option<x::Values>)>";
        assert_eq!(source_type(query, false).as_deref(), Some("okami_ecs::query::Query"));
        assert_eq!(source_type("core::option::Option<x::Values>", true).as_deref(), Some("x::Values"));
        assert_eq!(source_type("okami_ecs::query::With<x::Frozen>", true).as_deref(), Some("x::Frozen"));
        // The asset section's wrappers: what they hold, on the line too.
        let assets = "okami_ecs::query::Assets<okami_ecs::scene::PrefabBackend>";
        assert_eq!(source_type(assets, false).as_deref(), Some("okami_ecs::scene::PrefabBackend"));
        let store = "okami_ecs::store::AssetStore<x::Backend>";
        assert_eq!(source_type(store, false).as_deref(), Some("x::Backend"));
        assert_eq!(source_type("f32", false), None, "a primitive has no source here");
        assert_eq!(source_type("(f32, bool)", false), None);
        // The standard library's wrappers are looked past, `dyn` too.
        assert_eq!(source_type("core::option::Option<x::Values>", false).as_deref(), Some("x::Values"));
        let window = "core::option::Option<alloc::sync::Arc<dyn okami_engine::window::NativeWindow>>";
        assert_eq!(source_type(window, false).as_deref(), Some("okami_engine::window::NativeWindow"));
        assert_eq!(source_type("alloc::vec::Vec<alloc::boxed::Box<x::Node>>", false).as_deref(), Some("x::Node"));
        // Nothing left to open: not a link.
        assert_eq!(source_type("core::option::Option<f32>", false), None);
        assert_eq!(source_type("alloc::string::String", false), None);
    }
}
