//! okami's one graph renderer, [`GraphCanvas`], and what it draws with.
//! The workstream viewer ([`GraphView`]) and the material graph
//! ([`MaterialGraphView`]) are configurations of it: each hands it its
//! nodes (where they are, how many pins), its wires, and a
//! [`CanvasViewer`] that says what goes in each node (its header, each
//! pin's row, a body), how it looks, and what is drawn around them (a
//! workstream's lane and phase bands; an expanded function's frame).
//!
//! The canvas does the rest, the same for both: pan and zoom (an
//! `egui::Scene`), the node boxes, laying out a node's rows and placing its
//! pins on its edges, the pins, the wires between them, sharp text at any
//! zoom ([`CanvasText`]), clicking, dragging (nodes the view lets move) and
//! context menus.
//!
//! [`GraphView`]: crate::GraphView
//! [`MaterialGraphView`]: crate::MaterialGraphView

use std::collections::{HashMap, HashSet};

use egui::{
    Align, Align2, Color32, FontId, Layout, Pos2, Rect, Sense, Shape, Stroke, Ui, UiBuilder, Vec2,
    emath::{GuiRounding as _, TSTransform},
    epaint::{CubicBezierShape, Hsva, TextShape},
    pos2, vec2,
};

/// A node's title.
pub const TITLE_SIZE: f32 = 14.0;
/// What's said beside a node's title (what it does, its stage), smaller.
pub const SUBTITLE_SIZE: f32 = 11.0;
/// A pin's name.
pub const PIN_LABEL_SIZE: f32 = 12.0;
/// A pin's radius.
pub const PIN_RADIUS: f32 = 4.5;
/// A node's corners.
pub const NODE_ROUNDING: f32 = 5.0;
/// Space inside a node's edges.
pub const PAD: f32 = 8.0;

/// From a pin's centre (on the node's edge) to its label; also how far a
/// node's title is indented, so the title and the pin labels line up.
pub const NODE_INSET: f32 = 10.0;
/// From a node's top to its title's line, and from that line to the
/// heading's bottom: the title is in the heading's middle.
pub const TITLE_TOP: f32 = 4.0;
/// The line a node's title is in.
pub const TITLE_HEIGHT: f32 = 18.0;
/// From the heading's bottom to the first pin row.
const HEADING_GAP: f32 = 4.0;
/// From a node's top to its first pin row: its heading is a little taller
/// than a row, whatever it says.
pub const HEADER_HEIGHT: f32 = 2.0 * TITLE_TOP + TITLE_HEIGHT + HEADING_GAP;
/// A pin row's height.
pub const ROW_HEIGHT: f32 = 18.0;


/// A node's header, all on one line: its icon and title, and after it,
/// smaller and dimmer, a subtitle (`spin` *play*; the material graph:
/// `mul` *per pixel*), or none.
pub struct NodeHeader<'a> {
    pub icon: char,
    pub title: &'a str,
    pub subtitle: &'a str,
}

/// Between an icon and the title, and the title and its subtitle.
const ICON_GAP: f32 = 5.0;
const SUBTITLE_GAP: f32 = 7.0;

impl NodeHeader<'_> {
    /// How wide the title is, with its icon.
    fn title_width(&self, painter: &egui::Painter) -> f32 {
        TITLE_SIZE + ICON_GAP + text_width(painter, self.title, TITLE_SIZE)
    }

    /// Its size at zoom 1: one line.
    pub fn size(&self, painter: &egui::Painter) -> Vec2 {
        let subtitle = if self.subtitle.is_empty() { 0.0 } else { SUBTITLE_GAP + text_width(painter, self.subtitle, SUBTITLE_SIZE) };
        vec2(self.title_width(painter) + subtitle, TITLE_HEIGHT)
    }

    /// Draw it in `rect` (of its [`size`](Self::size)).
    pub fn draw(&self, ui: &Ui, words: &CanvasText, rect: Rect) {
        let strong = ui.visuals().strong_text_color();
        // Down by half a point: what's seen of the letters is then in the
        // middle (their line has more room under them than over them).
        let at = rect.left_center() + vec2(0.0, 0.5);
        // The icon in a square of its own, so titles start alike whatever it
        // is; its edge, not the room around it, above the pins' labels.
        words.text(at + vec2(TITLE_SIZE / 2.0 - 1.0, 0.0), Align2::CENTER_CENTER, self.icon, FontId::proportional(TITLE_SIZE), strong);
        words.text(at + vec2(TITLE_SIZE + ICON_GAP, 0.0), Align2::LEFT_CENTER, self.title, FontId::proportional(TITLE_SIZE), strong);
        if !self.subtitle.is_empty() {
            // Down a little, so both stand on the same line.
            let at = at + vec2(self.title_width(ui.painter()) + SUBTITLE_GAP, (TITLE_SIZE - SUBTITLE_SIZE) * 0.345);
            words.text(at, Align2::LEFT_CENTER, self.subtitle, FontId::proportional(SUBTITLE_SIZE), strong.gamma_multiply(0.65));
        }
    }
}

fn text_width(painter: &egui::Painter, text: &str, size: f32) -> f32 {
    painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), Color32::WHITE).size().x
}

/// How opaque a greyed-out wire is (it touches no selected node).
pub const DIMMED_WIRE: f32 = 0.22;
/// How opaque a greyed-out pin is (no coloured wire is on it).
pub const DIMMED_PIN: f32 = 0.35;
/// How much thicker a wire that stands out is drawn.
pub const LIT_WIRE: f32 = 1.4;
/// How opaque a wire is that neither stands out nor is greyed out: the
/// nodes come first.
pub const QUIET_WIRE: f32 = 0.6;

/// `color` greyed out, `opacity` of it left: the weak text colour, faint
/// (a colour already transparent stays so).
pub fn dimmed(color: Color32, visuals: &egui::Visuals, opacity: f32) -> Color32 {
    if color.a() == 0 {
        return color;
    }
    visuals.weak_text_color().gamma_multiply(opacity)
}

/// `color` with no transparency (a wire on the selection, though its colour
/// is the half-transparent weak text colour).
pub fn opaque(color: Color32) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgb(r, g, b)
}

impl PinLook {
    /// Greyed out (no coloured wire is on it), its shape kept.
    pub fn dimmed(&self, visuals: &egui::Visuals) -> Self {
        Self {
            fill: dimmed(self.fill, visuals, DIMMED_PIN),
            stroke: Stroke::new(self.stroke.width, dimmed(self.stroke.color, visuals, DIMMED_PIN)),
            ..self.clone()
        }
    }
}

/// With nodes selected, the pins a wire that isn't greyed out ends on, as
/// (node, output?, pin); `None` with nothing selected (no pin greyed).
pub fn lit_pins(wires: &[CanvasWire], nodes: &[CanvasNode]) -> Option<HashSet<(usize, bool, usize)>> {
    if !nodes.iter().any(|n| n.selected) {
        return None;
    }
    let mut lit = HashSet::new();
    for wire in wires.iter().filter(|w| !greyed_out(w, nodes)) {
        if let End::Pin { node, pin } = wire.from {
            lit.insert((node, true, pin));
        }
        if let End::Pin { node, pin } = wire.to {
            lit.insert((node, false, pin));
        }
    }
    Some(lit)
}

/// Whether `wire` is greyed out: some of `nodes` are selected, neither of
/// its ends is on one, and the view doesn't say it stands out.
pub fn greyed_out(wire: &CanvasWire, nodes: &[CanvasNode]) -> bool {
    let on_selected = |end: &End| matches!(end, End::Pin { node, .. } if nodes.get(*node).is_some_and(|n| n.selected));
    !wire.lit && nodes.iter().any(|n| n.selected) && !on_selected(&wire.from) && !on_selected(&wire.to)
}

/// How `wire` is drawn, `stroke` its own: standing out on a selected node,
/// on the one under the pointer (`hovered`) or if the view says so; greyed
/// out if something else is selected; else quiet.
fn wire_stroke(wire: &CanvasWire, nodes: &[CanvasNode], hovered: Option<usize>, stroke: Stroke, visuals: &egui::Visuals) -> Stroke {
    let on = |end: &End| matches!(end, End::Pin { node, .. } if hovered == Some(*node) || nodes.get(*node).is_some_and(|n| n.selected));
    if wire.lit || on(&wire.from) || on(&wire.to) {
        Stroke::new(stroke.width * LIT_WIRE, opaque(stroke.color))
    } else if greyed_out(wire, nodes) {
        Stroke::new(stroke.width, dimmed(stroke.color, visuals, DIMMED_WIRE))
    } else {
        Stroke::new(stroke.width, stroke.color.gamma_multiply(QUIET_WIRE))
    }
}

/// `share` of the way from the window's colour to the text's: shades that
/// stand off the background in a dark theme and in a light one. Opaque
/// (wires pass behind nodes).
fn shade(visuals: &egui::Visuals, share: f32) -> Color32 {
    visuals.window_fill.lerp_to_gamma(opaque(visuals.text_color()), share)
}

/// A node's box.
pub fn node_fill(visuals: &egui::Visuals) -> Color32 {
    shade(visuals, 0.12)
}

/// A node's heading, in its kind's colour if it has one.
pub fn heading_fill(visuals: &egui::Visuals, tint: Option<Color32>) -> Color32 {
    match tint {
        Some(tint) => node_fill(visuals).lerp_to_gamma(tint, 0.38),
        None => shade(visuals, 0.24),
    }
}

/// A node's outline: faint (its box stands off the background by itself);
/// `hovered` brighter, `selected` in the selection colour.
pub fn node_stroke(visuals: &egui::Visuals, selected: bool, hovered: bool) -> Stroke {
    if selected {
        Stroke::new(2.5, visuals.selection.stroke.color)
    } else if hovered {
        Stroke::new(1.0, shade(visuals, 0.7))
    } else {
        Stroke::new(1.0, shade(visuals, 0.28))
    }
}

/// Text on the zoomable canvas, sharp at any zoom, and scaling with it as
/// smoothly as the boxes around it do.
///
/// `egui::Scene` zooms by scaling the finished shapes of its layer, text
/// included: glyphs rasterised for zoom 1 get stretched (blurry zoomed in).
/// So the canvas's text isn't drawn there, but on a layer of its own, with
/// no transform, right above the scene's. Everything a node shows goes
/// through here; an egui widget with text in it (`ui.label`) would blur.
///
/// Each piece is laid out at one of a ladder of sizes ([`raster_px`]: a
/// size per zoom would fill the font atlas), at least as big as it's shown,
/// and shrunk to *exactly* its size at this zoom, at exactly its place (not
/// snapped to whole pixels). So stepping from one size to the next only
/// swaps the glyphs' pictures: nothing moves or changes width.
pub struct CanvasText {
    painter: egui::Painter,
    /// Scene → screen (this frame's: the scene sets it before drawing).
    to_global: TSTransform,
}

/// The size (in pixels) to rasterise text at that is shown `shown` pixels
/// big: the next step up of a ladder, four to a doubling. Never smaller
/// than shown (blurry), nor much bigger: shrunk a lot, small text gets thin
/// and uneven.
fn raster_px(shown: f32) -> f32 {
    ((shown.log2() * 4.0).ceil() / 4.0).exp2()
}

impl CanvasText {
    /// For the scene whose content `scene` draws; `outer` is the layer the
    /// scene was shown in (the scene's layer is its sublayer; this one
    /// becomes the next, so it's drawn after it).
    pub fn new(scene: &Ui, outer: egui::LayerId) -> Self {
        let to_global = scene.ctx().layer_transform_to_global(scene.layer_id()).unwrap_or_default();
        let ctx = scene.ctx();
        let layer = egui::LayerId::new(outer.order, scene.layer_id().id.with("okami-graph-text"));
        ctx.set_sublayer(outer, layer);
        let painter = egui::Painter::new(ctx.clone(), layer, to_global * scene.clip_rect());
        Self { painter, to_global }
    }

    /// Like `Painter::text`, in scene coordinates.
    pub fn text(&self, pos: Pos2, align: Align2, text: impl ToString, font: FontId, color: Color32) {
        let pixels_per_point = self.painter.pixels_per_point();
        let shown = font.size * self.to_global.scaling * pixels_per_point;
        if !(shown.is_finite() && shown > 0.0) {
            return;
        }
        let raster = raster_px(shown);
        let font = FontId::new(raster / pixels_per_point, font.family);
        let galley = self.painter.layout_no_wrap(text.to_string(), font, color);
        let mut shape = TextShape::new(Pos2::ZERO, galley, color);
        shape.transform(TSTransform::from_scaling(shown / raster));
        let exact = align.anchor_size(self.to_global * pos, shape.galley.size()).min;
        // egui snaps a text's `pos` to whole pixels, which would make it
        // jitter against its box while zooming: the rest goes in its rows.
        shape.pos = exact.round_to_pixels(pixels_per_point);
        let rest = exact - shape.pos;
        for row in &mut std::sync::Arc::make_mut(&mut shape.galley).rows {
            row.pos += rest;
        }
        self.painter.add(shape);
    }

    /// Room for `text` in `ui` (laid out at zoom 1, as the scene measures),
    /// drawn sharp; the rect it took.
    pub fn label(&self, ui: &mut Ui, text: &str, font: FontId, color: Color32) -> egui::Response {
        let size = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), color).size();
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        // Anchored at the end it's laid out from (next to a pin, in a row
        // laid out from the node's edge).
        if ui.layout().prefer_right_to_left() {
            self.text(rect.right_center(), Align2::RIGHT_CENTER, text, font, color);
        } else {
            self.text(rect.left_center(), Align2::LEFT_CENTER, text, font, color);
        }
        response
    }

    /// Like [`Self::label`], wrapped to `width`.
    pub fn wrapped(&self, ui: &mut Ui, text: &str, font: FontId, color: Color32, width: f32) -> egui::Response {
        // Wrapped at zoom 1 only, so its lines break alike at every zoom.
        let galley = ui.painter().layout(text.to_owned(), font.clone(), color, width);
        let (rect, response) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
        for row in &galley.rows {
            self.text(rect.min + row.pos.to_vec2(), Align2::LEFT_TOP, row.text(), font.clone(), color);
        }
        response
    }

    /// Like `Ui::selectable_label`, drawn sharp.
    pub fn selectable(&self, ui: &mut Ui, selected: bool, text: &str, font: FontId, color: Option<Color32>) -> egui::Response {
        let size = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE).size();
        let mut size = size + 2.0 * ui.spacing().button_padding;
        size.y = size.y.max(ui.spacing().interact_size.y);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, text));
        let look = ui.style().interact_selectable(&response, selected);
        if selected || response.hovered() || response.has_focus() {
            ui.painter().rect(rect, look.corner_radius, look.weak_bg_fill, look.bg_stroke, egui::StrokeKind::Inside);
        }
        self.text(rect.center(), Align2::CENTER_CENTER, text, font, color.unwrap_or(look.text_color()));
        response
    }
}

/// A wire from an output (`from`, leaving rightwards) to an input (`to`).
pub fn draw_curve(painter: &egui::Painter, from: Pos2, to: Pos2, stroke: Stroke, dashed: bool) {
    painter.extend(curve(from, to, stroke, dashed));
}

/// A wire's shapes: from an output (`from`, leaving rightwards) to an
/// input (`to`).
fn curve(from: Pos2, to: Pos2, stroke: Stroke, dashed: bool) -> Vec<Shape> {
    let control = if to.x < from.x {
        // Backwards (a state machine's transition back, say): a loop below
        // both ends, else it would run along the wires going forwards.
        let back = from.x - to.x;
        let out = (back * 0.2).clamp(30.0, 80.0);
        let sag = (back * 0.15).clamp(50.0, 90.0) + (to.y - from.y).abs() * 0.5;
        [from + vec2(out, sag), to + vec2(-out, sag)]
    } else {
        let dx = ((to.x - from.x) * 0.5).max(40.0);
        [from + vec2(dx, 0.0), to - vec2(dx, 0.0)]
    };
    let curve = CubicBezierShape::from_points_stroke([from, control[0], control[1], to], false, Color32::TRANSPARENT, stroke);
    if dashed { Shape::dashed_line(&curve.flatten(Some(0.5)), stroke, 6.0, 4.0) } else { vec![curve.into()] }
}

/// A polyline, solid or dashed.
pub fn line(painter: &egui::Painter, points: &[Pos2], stroke: Stroke, dashed: bool) {
    if dashed {
        painter.extend(Shape::dashed_line(points, stroke, 4.0, 3.0));
    } else {
        painter.add(Shape::line(points.to_vec(), stroke));
    }
}

/// A stable colour per Rust type name, so links carrying the same type
/// look alike (the workstream viewer's; the material graph's types have
/// colours of their own, `material_graph::type_color`).
pub fn type_color(type_name: &str) -> Color32 {
    // FNV-1a: stable across runs and platforms.
    let hash = type_name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    Hsva::new((hash % 360) as f32 / 360.0, 0.55, 0.9, 1.0).into()
}

/// A square of `size` around `center`.
pub fn square(center: Pos2, size: f32) -> Rect {
    Rect::from_center_size(center, Vec2::splat(size))
}

// ---- the canvas ---------------------------------------------------------------------

/// One node, as the view hands it to [`GraphCanvas::show`]: where it is and
/// how many pins it has. What's in it is the [`CanvasViewer`]'s.
#[derive(Debug, Clone, PartialEq)]
pub struct CanvasNode {
    /// Stable across frames (and rebuilds of the same graph): the canvas
    /// keeps the node's measured size by it.
    pub id: egui::Id,
    /// Its top left, in graph space. Dragging changes it (if `movable`).
    pub pos: Pos2,
    pub inputs: usize,
    pub outputs: usize,
    /// At least this big (a view that lays its nodes out by fixed sizes).
    pub min_size: Vec2,
    /// It can be dragged.
    pub movable: bool,
    /// Drawn selected by the view; dragging a selected node drags every
    /// selected one.
    pub selected: bool,
}

impl CanvasNode {
    pub fn new(id: egui::Id, pos: Pos2, inputs: usize, outputs: usize) -> Self {
        Self { id, pos, inputs, outputs, min_size: Vec2::ZERO, movable: false, selected: false }
    }
}

/// Where a wire ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum End {
    /// A node's pin, by index: an output where the wire starts, an input
    /// where it ends.
    Pin { node: usize, pin: usize },
    /// A point in graph space (a closed lane's title bar).
    At(Pos2),
}

/// A wire, from an output to an input.
#[derive(Debug, Clone, PartialEq)]
pub struct CanvasWire {
    pub from: End,
    pub to: End,
    /// `None`: its output pin's colour, [`WIRE_WIDTH`] wide.
    pub stroke: Option<Stroke>,
    pub dashed: bool,
    /// It stands out, whatever is selected (a transition being taken).
    pub lit: bool,
}

impl CanvasWire {
    /// From node `from`'s output to node `to`'s input, in the output's colour.
    pub fn pins(from: (usize, usize), to: (usize, usize)) -> Self {
        Self {
            from: End::Pin { node: from.0, pin: from.1 },
            to: End::Pin { node: to.0, pin: to.1 },
            stroke: None,
            dashed: false,
            lit: false,
        }
    }
}

/// A wire's width when the view doesn't say.
pub const WIRE_WIDTH: f32 = 1.8;

/// A node's box: its colours, its corners, and the room inside its edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeFrame {
    pub fill: Color32,
    /// Behind its header, across the box ([`heading_fill`]); none for a
    /// node that's all one.
    pub heading: Option<Color32>,
    pub stroke: Stroke,
    /// Corners; at least half the node's height makes it round.
    pub rounding: f32,
    /// Inside the left and right edges (where a pin's label starts).
    pub side: f32,
    /// Above the header (negative: the rows start above the box, as a
    /// circle smaller than its rows has them).
    pub top: f32,
    pub bottom: f32,
    /// Between the header (when it has anything) and the first row
    /// (the heading's bottom, [`Self::top`] below the header, is in it).
    pub header_gap: f32,
}

impl NodeFrame {
    /// The usual box: a solid card with a heading, [`NODE_INSET`] at the sides,
    /// [`TITLE_TOP`] above, so a [`NodeHeader`] puts the first row at
    /// [`HEADER_HEIGHT`].
    pub fn standard(visuals: &egui::Visuals, stroke: Stroke) -> Self {
        Self {
            fill: node_fill(visuals),
            heading: Some(heading_fill(visuals, None)),
            stroke,
            rounding: NODE_ROUNDING,
            side: NODE_INSET,
            top: TITLE_TOP,
            bottom: 6.0,
            header_gap: TITLE_TOP + HEADING_GAP,
        }
    }
}

/// A pin's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinShape {
    Circle,
    Square,
    Triangle,
}

/// How a pin looks (and its hover text).
#[derive(Debug, Clone, PartialEq)]
pub struct PinLook {
    pub shape: PinShape,
    pub fill: Color32,
    pub stroke: Stroke,
    /// Shown when hovering the pin; empty for none.
    pub tip: String,
}

impl PinLook {
    /// Filled with `color`, no outline.
    pub fn filled(shape: PinShape, color: Color32) -> Self {
        Self { shape, fill: color, stroke: Stroke::NONE, tip: String::new() }
    }

    /// An outline in `color` (an input nothing feeds: a knob, a default).
    pub fn hollow(shape: PinShape, color: Color32) -> Self {
        Self { shape, fill: Color32::TRANSPARENT, stroke: Stroke::new(1.5, color), tip: String::new() }
    }

    pub fn with_tip(mut self, tip: impl Into<String>) -> Self {
        self.tip = tip.into();
        self
    }

    /// The colour its wires take (when the wire doesn't say).
    fn color(&self) -> Color32 {
        if self.fill == Color32::TRANSPARENT { self.stroke.color } else { self.fill }
    }

    fn paint(&self, painter: &egui::Painter, at: Pos2) {
        let r = PIN_RADIUS;
        match self.shape {
            PinShape::Circle => {
                painter.circle(at, r, self.fill, self.stroke);
            }
            PinShape::Square => {
                painter.rect(square(at, 2.0 * r), 1.0, self.fill, self.stroke, egui::StrokeKind::Middle);
            }
            PinShape::Triangle => {
                let points = vec![at + vec2(-r, -r), at + vec2(r, 0.0), at + vec2(-r, r)];
                painter.add(Shape::convex_polygon(points, self.fill, self.stroke));
            }
        }
    }
}

/// Whether a node is selected or hovered, for its look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NodeState {
    pub selected: bool,
    pub hovered: bool,
}

/// What a view says about its nodes, as the canvas draws them. Nodes are
/// named by their index in the slice given to [`GraphCanvas::show`].
///
/// A node is laid out top-down: its header, then one row per pin pair
/// (input `i` on the left, output `i` on the right), then its body. Each
/// part is drawn by the viewer into a `Ui` placed there (with
/// [`CanvasText`] for sharp text); the canvas sizes the box around what
/// they took, and puts the pins on its edges, in their rows' middles.
pub trait CanvasViewer {
    /// Its box.
    fn frame(&mut self, node: usize, state: NodeState, visuals: &egui::Visuals) -> NodeFrame;

    /// Its header (laid out top-down; take no room for none).
    fn header(&mut self, _node: usize, _ui: &mut Ui, _words: &CanvasText) {}

    /// Input `input`'s row (laid out from the left edge rightwards) and its
    /// pin's look; `wired`: a wire ends there.
    fn input(&mut self, node: usize, input: usize, wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook;

    /// Output `output`'s row (laid out from the right edge leftwards) and
    /// its pin's look.
    fn output(&mut self, node: usize, output: usize, wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook;

    /// Under its rows (laid out top-down).
    fn body(&mut self, _node: usize, _ui: &mut Ui, _words: &CanvasText) {}

    /// After the node is drawn, its box known (graph space): what goes over
    /// or around it (a name above it, a symbol in its middle).
    fn decorate(&mut self, _node: usize, _rect: Rect, _ui: &mut Ui, _words: &CanvasText) {}

    /// Under everything (wires and nodes): lanes, bands, frames. Clickable
    /// (what it senses is under the nodes).
    fn background(&mut self, _ui: &mut Ui, _words: &CanvasText) {}

    /// Over everything (wires and nodes): labels on wires.
    fn foreground(&mut self, _ui: &mut Ui, _words: &CanvasText) {}

    /// Whether resting the pointer on node `node` (beside its pins) shows a
    /// tooltip.
    fn has_tip(&mut self, _node: usize) -> bool {
        false
    }

    /// Node `node`'s tooltip.
    fn tip(&mut self, _node: usize, _ui: &mut Ui) {}

    /// Whether right-clicking node `node` opens a menu.
    fn has_node_menu(&mut self, _node: usize) -> bool {
        false
    }

    /// Node `node`'s context menu; `at` is its top left.
    fn node_menu(&mut self, _node: usize, _at: Pos2, _ui: &mut Ui) {}

    /// Whether right-clicking the background opens a menu.
    fn has_graph_menu(&mut self) -> bool {
        false
    }

    /// The background's context menu; `at` is where it was opened (graph space).
    fn graph_menu(&mut self, _at: Pos2, _ui: &mut Ui) {}
}

/// What happened in a [`GraphCanvas::show`].
#[derive(Debug, Clone, Default)]
pub struct CanvasResponse {
    /// The node clicked (also an already selected one), and whether shift
    /// (or the command key) was held: add to the selection.
    pub clicked: Option<(usize, bool)>,
    /// The node double-clicked (it's also [`clicked`](Self::clicked)):
    /// the views open the Properties view on it.
    pub double_clicked: Option<usize>,
    /// The background was clicked (not a node): select nothing.
    pub background_clicked: bool,
    /// Nodes were dragged this frame.
    pub dragged: bool,
    /// Each node's box as drawn (graph space), by index.
    pub rects: Vec<Rect>,
    /// Graph space → screen, this frame.
    pub to_global: TSTransform,
    /// A selection rectangle was let go ([`GraphCanvas::with_drag_select`]):
    /// the nodes it touches, by index, and how to apply them.
    pub selected: Option<(Vec<usize>, SelectMode)>,
    /// A wire was dragged from a pin and let go on a pin of the other side
    /// ([`GraphCanvas::with_wiring`]): the output, then the input, whichever
    /// end it started from. The view decides whether it can be.
    pub wired: Option<(PinRef, PinRef)>,
}

/// A pin, by node and index among that node's inputs or outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinRef {
    pub node: usize,
    pub pin: usize,
    pub output: bool,
}

/// How a selection rectangle changes the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectMode {
    /// It becomes the selection.
    Replace,
    /// Shift held: added to it.
    Add,
    /// The command key held (ctrl elsewhere): taken from it.
    Remove,
}

/// The canvas's own state, kept between frames: the view (pan and zoom),
/// and each node's size as last drawn.
pub struct GraphCanvas {
    salt: egui::Id,
    /// What's shown (graph space); `Rect::ZERO` until the first frame.
    view: Rect,
    /// Fit the nodes on the next frame (once they're drawn).
    fit: bool,
    zoom: egui::Rangef,
    /// Each node's size as last laid out (by its id): rows are laid out
    /// from both edges, so the width must be known before drawing, and the
    /// node is clicked and dragged by its box, registered before its
    /// content (so buttons in it get their clicks).
    sizes: HashMap<egui::Id, Vec2>,
    /// The nodes' boxes as last drawn: what *fit* shows.
    bounds: Option<Rect>,
    /// Where the background's menu was opened (graph space).
    menu_at: Pos2,
    /// Dragging the background draws a selection rectangle (the right or
    /// middle button pans); otherwise it pans.
    drag_select: bool,
    /// Where the selection rectangle being drawn started (graph space).
    selecting: Option<Pos2>,
    /// Pins can be dragged to each other ([`Self::with_wiring`]).
    wiring: bool,
    /// The pin a wire is being dragged from.
    dragging_wire: Option<PinRef>,
}

impl GraphCanvas {
    /// A canvas; `salt` keeps its widgets' ids apart from another's.
    pub fn new(salt: impl std::hash::Hash + std::fmt::Debug) -> Self {
        Self {
            salt: egui::Id::unique(salt),
            view: Rect::ZERO,
            fit: false,
            zoom: egui::Rangef::new(0.1, 4.0),
            sizes: HashMap::new(),
            bounds: None,
            menu_at: Pos2::ZERO,
            drag_select: false,
            selecting: None,
            wiring: false,
            dragging_wire: None,
        }
    }

    /// Dragging from a pin draws a wire; let go on a pin of the other side
    /// (an output to an input, or back), it's reported as
    /// [`CanvasResponse::wired`].
    pub fn with_wiring(mut self) -> Self {
        self.wiring = true;
        self
    }

    /// Dragging the background (left button) draws a selection rectangle,
    /// reported as [`CanvasResponse::selected`]; the right or middle button
    /// pans instead (as does scrolling, always).
    pub fn with_drag_select(mut self) -> Self {
        self.drag_select = true;
        self
    }

    /// The zoom it may go between.
    pub fn with_zoom(mut self, min: f32, max: f32) -> Self {
        self.zoom = egui::Rangef::new(min, max);
        self
    }

    /// What's shown (graph space).
    pub fn view_rect(&self) -> Rect {
        self.view
    }

    /// Show `rect` (graph space) from the next frame.
    pub fn set_view_rect(&mut self, rect: Rect) {
        self.view = rect;
        self.fit = false;
    }

    /// Show all of `bounds` (graph space) from the next frame, in a canvas
    /// of `size`, clear of a square `covered` wide over its top-right corner
    /// (both in points): beside it or below it, whichever is larger.
    pub fn fit_clear_of(&mut self, bounds: Rect, size: Vec2, covered: f32) {
        // (Never more than half: something's left to fit it in.)
        let covered = covered.clamp(0.0, size.min_elem().max(0.0) / 2.0);
        let zoom = |room: Vec2| (room / bounds.size()).min_elem().clamp(self.zoom.min, self.zoom.max);
        let (beside, below) = (size - vec2(covered, 0.0), size - vec2(0.0, covered));
        let (room, corner) = if zoom(beside) >= zoom(below) { (beside, Vec2::ZERO) } else { (below, vec2(0.0, covered)) };
        let zoom = zoom(room);
        // `bounds` centred in that room; the view, all the canvas.
        let min = bounds.center() - (corner + room / 2.0) / zoom;
        self.set_view_rect(Rect::from_min_size(min, size / zoom));
    }

    /// Show every node (and some room around) once they're drawn.
    pub fn fit(&mut self) {
        self.fit = true;
    }

    /// Forget the nodes' sizes (another graph).
    pub fn forget(&mut self) {
        self.sizes.clear();
        self.bounds = None;
    }

    /// Draw `nodes` (dragging moves them) and `wires`, filling the space
    /// left in `ui`; `viewer` says what's in them.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        nodes: &mut [CanvasNode],
        wires: &[CanvasWire],
        viewer: &mut dyn CanvasViewer,
    ) -> CanvasResponse {
        crate::icons::install(ui.ctx());
        if self.fit
            && let Some(bounds) = self.bounds
        {
            self.view = bounds.expand(40.0);
            self.fit = false;
        }
        let mut out = CanvasResponse { rects: vec![Rect::NOTHING; nodes.len()], ..Default::default() };
        let mut wired_in: Vec<Vec<bool>> = nodes.iter().map(|n| vec![false; n.inputs]).collect();
        let mut wired_out: Vec<Vec<bool>> = nodes.iter().map(|n| vec![false; n.outputs]).collect();
        for wire in wires {
            if let End::Pin { node, pin } = wire.from
                && let Some(w) = wired_out.get_mut(node).and_then(|n| n.get_mut(pin))
            {
                *w = true;
            }
            if let End::Pin { node, pin } = wire.to
                && let Some(w) = wired_in.get_mut(node).and_then(|n| n.get_mut(pin))
            {
                *w = true;
            }
        }
        let outer = ui.layer_id();
        let salt = self.salt;
        let sizes = &mut self.sizes;
        let mut moves: Vec<(usize, Vec2)> = Vec::new();
        let mut menu_at = self.menu_at;
        let mut selecting = self.selecting;
        let drag_select = self.drag_select;
        let wiring = self.wiring;
        let mut dragging_wire = self.dragging_wire;
        let mut scene = egui::Scene::new().zoom_range(self.zoom);
        if drag_select {
            scene = scene.drag_pan_buttons(egui::containers::DragPanButtons::SECONDARY | egui::containers::DragPanButtons::MIDDLE);
        }
        let shown = scene.show(ui, &mut self.view, |ui| {
            out.to_global = ui.ctx().layer_transform_to_global(ui.layer_id()).unwrap_or_default();
            let words = CanvasText::new(ui, outer);
            let painter = ui.painter().clone();
            let visuals = ui.visuals().clone();

            viewer.background(ui, &words);
            let wire_slot = painter.add(Shape::Noop);
            // With a selection, the pins no coloured wire is on are greyed.
            let lit = lit_pins(wires, nodes);
            let mut hovered = None;
            // Each node's pins (graph space) and looks, for the wires.
            let mut pins: Vec<(Vec<Pos2>, Vec<PinLook>)> = Vec::with_capacity(nodes.len());
            for (i, node) in nodes.iter().enumerate() {
                let size = sizes.get(&node.id).copied().unwrap_or(Vec2::ZERO).max(node.min_size);
                let width = size.x;
                let id = salt.with(node.id);
                // The box as last drawn (its height may change below).
                let sense = if node.movable { Sense::click_and_drag() } else { Sense::click() };
                let response = ui.interact(Rect::from_min_size(node.pos, size), id, sense);
                if response.contains_pointer() {
                    hovered = Some(i); // (also on its buttons and pins)
                }
                let state = NodeState { selected: node.selected, hovered: response.hovered() };
                let frame = viewer.frame(i, state, &visuals);
                let backdrop = painter.add(Shape::Noop);

                let left = node.pos.x + frame.side;
                let right = node.pos.x + width - frame.side;
                let mut y = node.pos.y + frame.top;
                let mut content = 0.0f32;
                let child = |ui: &mut Ui, rect: Rect, layout: Layout| {
                    ui.new_child(UiBuilder::new().max_rect(rect).layout(layout))
                };
                let far = 4000.0;
                let mut header = child(ui, Rect::from_min_size(pos2(left, y), vec2(far, far)), Layout::top_down(Align::Min));
                viewer.header(i, &mut header, &words);
                let taken = header.min_rect();
                content = content.max(taken.width());
                let mut heading = None;
                if taken.height() > 0.0 {
                    // As much room under the title as over it.
                    heading = frame.heading.map(|fill| (fill, y + taken.height() + frame.top));
                    y += taken.height() + frame.header_gap;
                }
                let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
                let mut looks = Vec::new();
                let mut out_looks = Vec::new();
                for row in 0..node.inputs.max(node.outputs) {
                    let row_rect = |x0: f32, x1: f32| Rect::from_min_max(pos2(x0, y), pos2(x1, y + ROW_HEIGHT));
                    let mut height = ROW_HEIGHT;
                    let mut taken = 0.0;
                    if row < node.inputs {
                        let mut ui = child(ui, row_rect(left, left + far), Layout::left_to_right(Align::Center));
                        looks.push(viewer.input(i, row, wired_in[i][row], &mut ui, &words));
                        height = height.max(ui.min_rect().height());
                        taken += ui.min_rect().width();
                    }
                    if row < node.outputs {
                        let mut ui = child(ui, row_rect(right - far, right), Layout::right_to_left(Align::Center));
                        out_looks.push(viewer.output(i, row, wired_out[i][row], &mut ui, &words));
                        height = height.max(ui.min_rect().height());
                        taken += ui.min_rect().width();
                    }
                    if row < node.inputs && row < node.outputs {
                        taken += 2.0 * PAD;
                    }
                    content = content.max(taken);
                    let middle = y + ROW_HEIGHT / 2.0;
                    if row < node.inputs {
                        inputs.push(pos2(node.pos.x, middle));
                    }
                    if row < node.outputs {
                        outputs.push(pos2(node.pos.x + width, middle));
                    }
                    y += height;
                }
                let mut body = child(ui, Rect::from_min_size(pos2(left, y), vec2(far, far)), Layout::top_down(Align::Min));
                viewer.body(i, &mut body, &words);
                if body.min_rect().height() > 0.0 {
                    y += body.min_rect().height();
                    content = content.max(body.min_rect().width());
                }
                let height = (y + frame.bottom - node.pos.y).max(node.min_size.y);
                let needed = (content + 2.0 * frame.side).max(node.min_size.x);
                // Laid out by the wrong width: again, by this one. Within
                // half a point it's kept, so it doesn't creep by fractions.
                let width = if (needed - width).abs() > 0.5 {
                    ui.ctx().request_discard("a graph node's width changed");
                    needed
                } else {
                    width
                };
                sizes.insert(node.id, vec2(width, height));
                let rect = Rect::from_min_size(node.pos, vec2(width, height));
                let rounding = frame.rounding.min(height / 2.0);
                let mut backdrop_shapes = vec![Shape::rect_filled(rect, rounding, frame.fill)];
                if let Some((fill, bottom)) = heading {
                    // To its bottom if there's nothing under it: then it's round there too.
                    let whole = node.inputs.max(node.outputs) == 0 && body.min_rect().height() <= 0.0;
                    let bottom = if whole { rect.bottom() } else { bottom };
                    let top = egui::CornerRadius::from(rounding);
                    let corners = if whole { top } else { egui::CornerRadius { sw: 0, se: 0, ..top } };
                    backdrop_shapes.push(Shape::rect_filled(Rect::from_min_max(rect.min, pos2(rect.right(), bottom)), corners, fill));
                }
                backdrop_shapes.push(Shape::rect_stroke(rect, rounding, frame.stroke, egui::StrokeKind::Inside));
                painter.set(backdrop, Shape::Vec(backdrop_shapes));
                let sides = inputs.iter().zip(&looks).enumerate().map(|(k, p)| (false, k, p));
                for (output, k, (at, look)) in sides.chain(outputs.iter().zip(&out_looks).enumerate().map(|(k, p)| (true, k, p))) {
                    match &lit {
                        Some(lit) if !lit.contains(&(i, output, k)) => look.dimmed(&visuals).paint(&painter, *at),
                        _ => look.paint(&painter, *at),
                    }
                    if wiring {
                        // Registered after the node's box: a press here drags a wire, not the node.
                        let pin = ui.interact(square(*at, 2.0 * PIN_RADIUS + 6.0), id.with(("pin", output, k)), Sense::drag());
                        if pin.drag_started_by(egui::PointerButton::Primary) {
                            dragging_wire = Some(PinRef { node: i, pin: k, output });
                        }
                        if !look.tip.is_empty() {
                            pin.on_hover_text(&look.tip);
                        }
                    } else if !look.tip.is_empty() {
                        ui.interact(square(*at, 2.0 * PIN_RADIUS + 4.0), id.with(at.y as i32).with(at.x as i32), Sense::hover())
                            .on_hover_text(&look.tip);
                    }
                }
                viewer.decorate(i, rect, ui, &words);
                // A pin's own tooltip is instead of the node's, not over it.
                let on_pin = || {
                    let at = response.hover_pos();
                    inputs.iter().chain(&outputs).any(|&pin| at.is_some_and(|at| square(pin, 2.0 * PIN_RADIUS + 6.0).contains(at)))
                };
                if viewer.has_tip(i) && !on_pin() {
                    response.clone().on_hover_ui(|ui| viewer.tip(i, ui));
                }
                if viewer.has_node_menu(i) {
                    response.context_menu(|ui| viewer.node_menu(i, node.pos, ui));
                }
                if response.clicked() {
                    let shift = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                    out.clicked = Some((i, shift));
                }
                if response.double_clicked() {
                    out.double_clicked = Some(i);
                }
                if node.movable && response.dragged() {
                    let delta = response.drag_delta();
                    if node.selected {
                        moves.extend(nodes.iter().enumerate().filter(|(_, n)| n.selected && n.movable).map(|(k, _)| (k, delta)));
                    } else {
                        moves.push((i, delta));
                    }
                }
                out.rects[i] = rect;
                pins.push((outputs, out_looks));
                pins.last_mut().expect("pushed").0.extend(inputs);
                pins.last_mut().expect("pushed").1.extend(looks);
            }

            // The wires, under the nodes (in the slot kept for them).
            let end = |end: End, input: bool| -> Option<(Pos2, Option<Color32>)> {
                match end {
                    End::At(at) => Some((at, None)),
                    End::Pin { node, pin } => {
                        let (at, looks) = pins.get(node)?;
                        let outputs = nodes[node].outputs;
                        let k = if input { outputs + pin } else { pin };
                        if input && pin >= nodes[node].inputs || !input && pin >= outputs {
                            return None;
                        }
                        Some((*at.get(k)?, looks.get(k).map(PinLook::color)))
                    }
                }
            };
            let mut shapes = Vec::new();
            // Those on the selection, or under the pointer, stand out, over the rest.
            let mut over = Vec::new();
            for wire in wires {
                let (Some((from, color)), Some((to, _))) = (end(wire.from, false), end(wire.to, true)) else { continue };
                let own = wire
                    .stroke
                    .unwrap_or_else(|| Stroke::new(WIRE_WIDTH, color.unwrap_or(visuals.weak_text_color())));
                let stroke = wire_stroke(wire, nodes, hovered, own, &visuals);
                let into = if stroke.width > own.width { &mut over } else { &mut shapes };
                into.extend(curve(from, to, stroke, wire.dashed));
            }
            shapes.append(&mut over);
            // The wire being dragged, from its pin to the pointer; let go on a
            // pin of the other side, it's reported.
            if let Some(from) = dragging_wire {
                let from_global = out.to_global.inverse();
                let pointer = ui.input(|i| i.pointer.interact_pos()).map(|p| from_global * p);
                let start = end(End::Pin { node: from.node, pin: from.pin }, !from.output);
                if let (Some((start, color)), Some(pointer)) = (start, pointer) {
                    let stroke = Stroke::new(WIRE_WIDTH, color.unwrap_or(visuals.weak_text_color()));
                    let (a, b) = if from.output { (start, pointer) } else { (pointer, start) };
                    shapes.extend(curve(a, b, stroke, true));
                }
                if !ui.input(|i| i.pointer.primary_down()) {
                    let near = |pointer: Pos2| {
                        let mut best: Option<(f32, PinRef)> = None;
                        for (node, (at, _)) in pins.iter().enumerate() {
                            let outputs = nodes[node].outputs;
                            for (k, p) in at.iter().enumerate() {
                                let output = k < outputs;
                                let pin = if output { k } else { k - outputs };
                                let d = p.distance(pointer);
                                if output != from.output && d <= 2.0 * PIN_RADIUS + 6.0 && best.is_none_or(|(b, _)| d < b) {
                                    best = Some((d, PinRef { node, pin, output }));
                                }
                            }
                        }
                        best.map(|(_, pin)| pin)
                    };
                    if let Some(to) = pointer.and_then(near) {
                        out.wired = Some(if from.output { (from, to) } else { (to, from) });
                    }
                    dragging_wire = None;
                }
            }
            painter.set(wire_slot, Shape::Vec(shapes));
            viewer.foreground(ui, &words);

            let background = ui.response();
            if drag_select {
                let from_global = out.to_global.inverse();
                let pointer = ui.input(|i| i.pointer.interact_pos()).map(|p| from_global * p);
                if background.drag_started_by(egui::PointerButton::Primary) {
                    // From where the button went down, not where the drag
                    // was recognised (a few pixels on).
                    selecting = ui.input(|i| i.pointer.press_origin()).map(|p| from_global * p);
                }
                if let (Some(start), Some(now)) = (selecting, pointer) {
                    let rect = Rect::from_two_pos(start, now);
                    let color = visuals.selection.stroke.color;
                    painter.rect(rect, 2.0, color.gamma_multiply(0.12), Stroke::new(1.0, color), egui::StrokeKind::Inside);
                    if !ui.input(|i| i.pointer.primary_down()) {
                        let touched = out.rects.iter().enumerate().filter(|(_, r)| r.intersects(rect)).map(|(k, _)| k);
                        let modifiers = ui.input(|i| i.modifiers);
                        let mode = if modifiers.shift {
                            SelectMode::Add
                        } else if modifiers.command {
                            SelectMode::Remove
                        } else {
                            SelectMode::Replace
                        };
                        out.selected = Some((touched.collect(), mode));
                        selecting = None;
                    }
                } else if !ui.input(|i| i.pointer.primary_down()) {
                    selecting = None;
                }
            }
            if background.secondary_clicked()
                && let Some(at) = background.interact_pointer_pos()
            {
                menu_at = at;
            }
            if viewer.has_graph_menu() {
                background.context_menu(|ui| viewer.graph_menu(menu_at, ui));
            }
        });
        self.menu_at = menu_at;
        self.selecting = selecting;
        self.dragging_wire = dragging_wire;
        out.background_clicked = shown.response.clicked() && out.clicked.is_none();
        for (node, delta) in moves {
            nodes[node].pos += delta;
            out.dragged = true;
        }
        self.bounds = out.rects.iter().copied().filter(|r| r.is_positive()).reduce(|a, b| a.union(b));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fitted graph is wholly seen, beside what covers the canvas's
    /// top-right corner (a tall one) or below it (a wide one).
    #[test]
    fn fitting_keeps_clear_of_a_covered_corner() {
        let size = vec2(1000.0, 600.0);
        for (graph, covered) in [(vec2(300.0, 900.0), 300.0), (vec2(2000.0, 300.0), 300.0), (vec2(500.0, 500.0), 0.0)] {
            let bounds = Rect::from_min_size(pos2(70.0, -40.0), graph);
            let mut canvas = GraphCanvas::new("fit");
            canvas.fit_clear_of(bounds, size, covered);
            let view = canvas.view_rect();
            let zoom = size.x / view.width();
            assert!((size.y / view.height() - zoom).abs() < 1e-3, "the canvas's shape");
            let drawn = Rect::from_min_size(((bounds.min - view.min) * zoom).to_pos2(), graph * zoom);
            assert!(Rect::from_min_size(Pos2::ZERO, size).expand(0.1).contains_rect(drawn), "{drawn:?}");
            let corner = Rect::from_min_size(pos2(size.x - covered, 0.0), vec2(covered, covered));
            assert!(!corner.shrink(0.1).intersects(drawn), "{drawn:?} under {corner:?}");
        }
    }

    /// Two pins a side, each row's label `label` wide; no header. (Text
    /// isn't measured in a headless test: glyphs have no width yet.)
    struct Labels {
        label: f32,
    }

    impl CanvasViewer for Labels {
        fn frame(&mut self, _node: usize, state: NodeState, visuals: &egui::Visuals) -> NodeFrame {
            NodeFrame::standard(visuals, node_stroke(visuals, state.selected, state.hovered))
        }

        fn input(&mut self, _: usize, _: usize, _: bool, ui: &mut Ui, _: &CanvasText) -> PinLook {
            ui.allocate_exact_size(vec2(self.label, 12.0), Sense::hover());
            PinLook::filled(PinShape::Circle, Color32::RED)
        }

        fn output(&mut self, _: usize, _: usize, _: bool, ui: &mut Ui, _: &CanvasText) -> PinLook {
            ui.allocate_exact_size(vec2(self.label, 12.0), Sense::hover());
            PinLook::filled(PinShape::Square, Color32::BLUE)
        }
    }

    fn run(ctx: &egui::Context, canvas: &mut GraphCanvas, nodes: &mut [CanvasNode], viewer: &mut Labels, events: Vec<egui::Event>) -> CanvasResponse {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut response = CanvasResponse::default();
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                response = canvas.show(ui, nodes, &[CanvasWire::pins((0, 0), (1, 1))], viewer);
            });
        });
        output.textures_delta.clear();
        response
    }

    #[test]
    fn rows_pins_and_room_for_what_they_hold() {
        let ctx = egui::Context::default();
        let mut canvas = GraphCanvas::new("test");
        canvas.set_view_rect(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let mut nodes = vec![
            CanvasNode { min_size: vec2(60.0, 0.0), ..CanvasNode::new(egui::Id::unique("a"), pos2(10.0, 10.0), 2, 2) },
            CanvasNode { movable: true, ..CanvasNode::new(egui::Id::unique("b"), pos2(300.0, 10.0), 2, 2) },
        ];
        let mut viewer = Labels { label: 80.0 };
        let mut rects = Vec::new();
        for _ in 0..3 {
            rects = run(&ctx, &mut canvas, &mut nodes, &mut viewer, Vec::new()).rects;
        }
        // No header: two rows from the top margin, then the bottom one.
        assert_eq!(rects[0].height(), TITLE_TOP + 2.0 * ROW_HEIGHT + 6.0);
        // Wider than asked: room for both labels side by side.
        assert_eq!(rects[0].width(), 2.0 * 80.0 + 2.0 * PAD + 2.0 * NODE_INSET, "{rects:?}");
        assert_eq!(rects[0].width(), rects[1].width());

        // Dragging the movable node moves it; the other stays.
        let grab = rects[1].center();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![egui::Event::PointerMoved(grab)]);
        run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![button(grab, true)]);
        for k in 1..=5 {
            run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![egui::Event::PointerMoved(grab + vec2(0.0, 10.0 * k as f32))]);
        }
        run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![button(grab + vec2(0.0, 50.0), false)]);
        assert_eq!(nodes[0].pos, pos2(10.0, 10.0));
        assert!(nodes[1].pos.y > 30.0, "{:?}", nodes[1].pos);
    }

    #[test]
    fn a_wire_dragged_from_a_pin_to_another_is_reported() {
        let ctx = egui::Context::default();
        let mut canvas = GraphCanvas::new("wiring").with_wiring();
        canvas.set_view_rect(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let mut nodes = vec![
            CanvasNode::new(egui::Id::unique("a"), pos2(10.0, 10.0), 2, 2),
            CanvasNode { movable: true, ..CanvasNode::new(egui::Id::unique("b"), pos2(300.0, 10.0), 2, 2) },
        ];
        let mut viewer = Labels { label: 40.0 };
        let mut rects = Vec::new();
        for _ in 0..3 {
            rects = run(&ctx, &mut canvas, &mut nodes, &mut viewer, Vec::new()).rects;
        }
        let row = |rect: Rect, k: f32| rect.min.y + TITLE_TOP + ROW_HEIGHT * (k + 0.5);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // From b's second input back to a's first output: reported output first.
        let from = pos2(rects[1].min.x, row(rects[1], 1.0));
        let to = pos2(rects[0].max.x, row(rects[0], 0.0));
        run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![egui::Event::PointerMoved(from)]);
        run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![button(from, true)]);
        let mut wired = None;
        for k in 1..=5 {
            let at = from + (to - from) * (k as f32 / 5.0);
            wired = wired.or(run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![egui::Event::PointerMoved(at)]).wired);
        }
        wired = wired.or(run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![button(to, false)]).wired);
        wired = wired.or(run(&ctx, &mut canvas, &mut nodes, &mut viewer, Vec::new()).wired);
        assert_eq!(
            wired,
            Some((PinRef { node: 0, pin: 0, output: true }, PinRef { node: 1, pin: 1, output: false })),
        );
        assert_eq!(nodes[1].pos, pos2(300.0, 10.0), "pressing a pin doesn't drag its node");
    }

    #[test]
    fn wires_not_touching_the_selection_are_greyed_out() {
        let mut nodes: Vec<CanvasNode> = (0..3).map(|i| CanvasNode::new(egui::Id::NULL.with(i), Pos2::ZERO, 1, 1)).collect();
        let ab = CanvasWire::pins((0, 0), (1, 0));
        let bc = CanvasWire::pins((1, 0), (2, 0));
        let lane = CanvasWire { from: End::At(Pos2::ZERO), to: End::Pin { node: 2, pin: 0 }, stroke: None, dashed: false, lit: false };
        assert!(!greyed_out(&ab, &nodes) && !greyed_out(&lane, &nodes), "nothing selected: none");
        nodes[0].selected = true;
        assert!(!greyed_out(&ab, &nodes), "from the selected node");
        assert!(greyed_out(&bc, &nodes) && greyed_out(&lane, &nodes));
        nodes[2].selected = true;
        assert!(!greyed_out(&bc, &nodes), "into another selected one");
        let grey = dimmed(Color32::from_rgb(255, 0, 0), &egui::Visuals::dark(), DIMMED_WIRE);
        assert!(grey.a() < 80, "faint: {grey:?}");
        let weak = egui::Visuals::light().weak_text_color();
        assert_eq!(opaque(weak).a(), 255, "a selected wire isn't see-through");
        assert_eq!(opaque(Color32::RED), Color32::RED);
        assert_eq!(dimmed(Color32::TRANSPARENT, &egui::Visuals::dark(), DIMMED_PIN), Color32::TRANSPARENT, "a hollow pin's fill");
        // The pins on the wire into the selected node are lit; the rest not.
        nodes[2].selected = false;
        let lit = lit_pins(&[ab.clone(), bc.clone()], &nodes).expect("something selected");
        assert_eq!(lit, HashSet::from([(0, true, 0), (1, false, 0)]));
        nodes[0].selected = false;
        assert!(lit_pins(&[ab, bc], &nodes).is_none(), "nothing selected: no pin greyed");
    }

    #[test]
    fn wires_under_the_pointer_or_said_to_stand_out() {
        let mut nodes: Vec<CanvasNode> = (0..3).map(|i| CanvasNode::new(egui::Id::NULL.with(i), Pos2::ZERO, 1, 1)).collect();
        let visuals = egui::Visuals::dark();
        let own = Stroke::new(2.0, Color32::RED);
        let (ab, bc) = (CanvasWire::pins((0, 0), (1, 0)), CanvasWire::pins((1, 0), (2, 0)));
        let look = |wire: &CanvasWire, nodes: &[CanvasNode], hovered| wire_stroke(wire, nodes, hovered, own, &visuals);
        let standing_out = Stroke::new(2.0 * LIT_WIRE, Color32::RED);
        assert_eq!(look(&ab, &nodes, None), Stroke::new(2.0, Color32::RED.gamma_multiply(QUIET_WIRE)));
        assert_eq!(look(&ab, &nodes, Some(0)), standing_out, "on the node under the pointer");
        assert_eq!(look(&bc, &nodes, Some(0)).width, 2.0, "on another");
        nodes[0].selected = true;
        assert_eq!(look(&ab, &nodes, None), standing_out);
        assert_eq!(look(&bc, &nodes, None).color, dimmed(Color32::RED, &visuals, DIMMED_WIRE));
        assert_eq!(look(&bc, &nodes, Some(2)), standing_out, "looked at, though something else is selected");
        assert_eq!(look(&CanvasWire { lit: true, ..bc }, &nodes, None), standing_out);
    }

    #[test]
    fn a_node_double_clicked_is_reported_once_a_click_is_not() {
        let ctx = egui::Context::default();
        let mut canvas = GraphCanvas::new("double");
        canvas.set_view_rect(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let mut nodes = vec![
            CanvasNode::new(egui::Id::unique("a"), pos2(10.0, 10.0), 2, 2),
            CanvasNode::new(egui::Id::unique("b"), pos2(300.0, 10.0), 2, 2),
        ];
        let mut viewer = Labels { label: 40.0 };
        let mut rects = Vec::new();
        for _ in 0..3 {
            rects = run(&ctx, &mut canvas, &mut nodes, &mut viewer, Vec::new()).rects;
        }
        let at = pos2(rects[1].center().x, rects[1].min.y + TITLE_TOP * 0.5);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![egui::Event::PointerMoved(at)]);
        run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![button(true)]);
        let first = run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![button(false)]);
        assert_eq!(first.clicked, Some((1, false)));
        assert_eq!(first.double_clicked, None, "one click isn't a double-click");
        run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![button(true)]);
        let second = run(&ctx, &mut canvas, &mut nodes, &mut viewer, vec![button(false)]);
        assert_eq!(second.double_clicked, Some(1));
    }

    /// All of the zoom range in small steps: text's size and place follow
    /// the zoom exactly, with no jump where the size it's laid out at
    /// changes, and its glyphs are never stretched.
    #[test]
    fn text_scales_smoothly_and_is_never_stretched() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let at = pos2(30.0, 20.0);
        for size in [SUBTITLE_SIZE, TITLE_SIZE, 19.0] {
            let mut laid_out = HashSet::new();
            let mut zoom = 0.1f32;
            while zoom < 4.0 {
                let to_global = TSTransform::new(vec2(3.3, 7.7), zoom);
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    let words = CanvasText { painter: ui.painter().clone(), to_global };
                    words.text(at, Align2::LEFT_TOP, "Volume · per pixel", FontId::proportional(size), Color32::WHITE);
                });
                output.textures_delta.clear();
                let text = output.shapes.iter().find_map(|c| if let Shape::Text(text) = &c.shape { Some(text) } else { None }).unwrap();
                let font = text.galley.job.sections[0].format.font_id.size;
                laid_out.insert(font.to_bits());
                assert!(font >= size * zoom * 0.999, "laid out at {font}, shown at {}", size * zoom);
                let row = &text.galley.rows[0];
                let off = text.pos + row.pos.to_vec2() - to_global * at;
                assert!(off.length() < 0.01, "zoom {zoom}: {off:?} off its place");
                // The font's own height, to within its rounding to a pixel
                // of the bigger size it's laid out at.
                let natural = row.size.y / (size * zoom);
                assert!((natural - 1.2).abs() < 0.12 + 0.5 / font, "zoom {zoom}: {natural} of its size tall");
                zoom *= 1.01;
            }
            assert!(laid_out.len() < 24, "{} sizes in the font atlas", laid_out.len());
        }
    }
}
