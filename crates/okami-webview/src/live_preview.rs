//! The inspector's **live preview**: frames of a generator's output (a
//! material, a texture, a mesh) drawn by the real renderer, from the
//! project's helper, which the extension runs for its scene tabs too
//! (crates/okami-preview). The engine
//! can't run in the webview (the webview draws with WebGL2; the renderer
//! needs wgpu's native backends, and threads), so it draws offscreen there
//! and streams JPEG frames. The inspector ([`crate::material`]) shows them in
//! a square pinned to its top-right corner ([`LivePreview::window`]), turns
//! the camera, shows the selected node instead, and sends the parameter
//! values edited in Bindings (the preview's only: nothing is written to the
//! file); which output is its header's to pick (the extension tells the
//! process).
//!
//! The extension forwards the process's events as `preview { event }`
//! (plus its own `starting` and `stopped`), and the commands as
//! `preview { command }`. A frame is acknowledged (`frame`) once shown:
//! the process draws the next only then, so a slow or hidden view isn't
//! flooded.

use crate::entity::{axis_edge, color_row, number_box};
use std::collections::BTreeMap;

use base64::Engine as _;
use egui::{RichText, TextureHandle, Ui, emath::GuiRounding as _};
use okami_protocol::material::{InspectedParameter, SEEN_RANGE};
use serde::{Deserialize, Serialize};

/// What the extension says about the preview process.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PreviewEvent {
    /// The process was started (the first time, cargo builds it first).
    Starting,
    /// The file was (re)built: `output` shown (`rock.albedo`), drawn as
    /// `domain` (`mesh`, `sky`, `texture`, ...); every output it makes.
    Loaded {
        domain: String,
        #[serde(default)]
        output: String,
        #[serde(default)]
        outputs: Vec<PreviewOutput>,
    },
    /// A frame: `jpeg`, base64.
    Frame { width: u32, height: u32, jpeg: String },
    /// Something went wrong (the last good material is still drawn).
    Error { message: String },
    /// Baking or compiling started: a spinner until `done`, `loaded` or
    /// `error`.
    Working,
    /// What `working` began is shown.
    Done,
    /// The process ended: `message` if it failed (cargo's error).
    Stopped {
        #[serde(default)]
        message: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

/// One of the file's outputs, as the process lists them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct PreviewOutput {
    pub name: String,
    /// `texture`, `material` or `mesh`.
    pub kind: String,
}

/// What this side asks of the preview process.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PreviewCommand {
    /// The last frame was shown: send the next.
    Frame,
    /// Draw with parameter `name` set to `value` (1 to 4 numbers).
    Set { name: String, value: Vec<f32> },
    /// Back to the file's value: `name`'s, or every one.
    Reset {
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Turn the camera (radians: around the vertical, up).
    Orbit { yaw: f32, pitch: f32 },
    /// The camera back where it started.
    Home,
    /// Draw frames of this many pixels a side: the window's.
    Size { side: u32 },
    /// An animation tree's character, as it's posed there.
    Pose { state: okami_animation::tree::TreeState },
    /// What to show: output `output` (none: the one shown), and in it node
    /// `node`'s value (a material drawn with it as its colour; a texture's
    /// node's textures); no node: the output.
    Show {
        #[serde(skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Off,
    Starting,
    Running,
    Stopped(Option<String>),
}

/// What the preview shows of the output.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Showing {
    /// The output itself.
    #[default]
    All,
    /// The node selected in the graph, computed then: a material drawn
    /// with its value as its colour, or a texture's node baked on its own
    /// ([`LivePreview::pin`]).
    Node(String),
}

/// Radians the camera turns per point dragged.
const TURN: f32 = 0.01;
/// The window's side until it's resized, and at least (points).
const SIDE: f32 = 280.0;
/// A particle effect's.
const EFFECT_SIDE: f32 = 480.0;
const MIN_SIDE: f32 = 120.0;
/// Between the window and the edges of what it's pinned in (points).
const MARGIN: f32 = 12.0;
/// The side of the corner that resizes it (points).
const GRIP: f32 = 18.0;
/// How round its corners are (points).
const ROUND: u8 = 8;

/// The window's id: a view has one preview.
pub(crate) fn window_id() -> egui::Id {
    egui::Id::unique("live-preview")
}

/// What's wrong, over the bottom of the frame, on a dark band.
fn overlay(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        egui::Frame::new().fill(egui::Color32::from_black_alpha(190)).inner_margin(6).corner_radius(4).show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
    });
}

/// The live preview's state: see the [module docs](self).
pub struct LivePreview {
    status: Status,
    /// Whether the window is shown (its button in the inspector's header).
    open: bool,
    /// The window's side (points), as it was last resized; until then, `usual`.
    side: Option<f32>,
    /// What it is until it's resized ([`Self::usual_side`]).
    usual: f32,
    /// The most there was room for.
    most: f32,
    /// While its corner is dragged: how much longer the side is than the
    /// pointer says (it isn't grabbed at its very corner).
    grab: f32,
    /// The window's side in pixels, as the process was last told.
    sized: Option<u32>,
    /// Frames replaced before they were shown, still to be acknowledged.
    unseen: usize,
    /// The last frame's bytes, not yet decoded (decoding needs the UI's
    /// context).
    jpeg: Option<Vec<u8>>,
    texture: Option<TextureHandle>,
    error: Option<String>,
    /// Parameter values set in Bindings, by name.
    values: BTreeMap<String, Vec<f32>>,
    /// The output shown (as the process last said); what of it's shown;
    /// and what the process was last told to show.
    output: String,
    showing: Showing,
    /// What's shown instead, while a node is selected ([`Self::pin`]).
    pinned: Option<Showing>,
    /// The process is baking or compiling (`working` … `done`): a
    /// spinner over the frame.
    working: bool,
    told: (Option<String>, Option<String>),
    commands: Vec<PreviewCommand>,
}

impl Default for LivePreview {
    fn default() -> Self {
        Self {
            status: Status::Off,
            open: true,
            side: None,
            usual: SIDE,
            most: f32::INFINITY,
            grab: 0.0,
            sized: None,
            unseen: 0,
            jpeg: None,
            texture: None,
            error: None,
            values: BTreeMap::new(),
            output: String::new(),
            showing: Showing::All,
            pinned: None,
            working: false,
            told: (None, None),
            commands: Vec::new(),
        }
    }
}

impl LivePreview {
    /// Whether the window is shown, to change (hidden, no frame is
    /// acknowledged, so the process waits).
    pub fn open_mut(&mut self) -> &mut bool {
        &mut self.open
    }

    /// How much of the top-right corner the window covers, its margins
    /// included (points; zero: hidden, or none).
    pub fn covers(&self) -> f32 {
        if self.is_on() && self.open { self.side().min(self.most) + 2.0 * MARGIN } else { 0.0 }
    }

    /// The window's side, room or not.
    fn side(&self) -> f32 {
        self.side.unwrap_or(self.usual)
    }

    /// The window's side until it's resized: an effect's is bigger (its
    /// particles are small).
    pub fn usual_side(&mut self, effect: bool) {
        self.usual = if effect { EFFECT_SIDE } else { SIDE };
    }

    /// Whether there's a preview (the extension started one, running or
    /// not): a function has none.
    pub fn is_on(&self) -> bool {
        self.status != Status::Off
    }

    pub fn receive(&mut self, event: PreviewEvent) {
        match event {
            PreviewEvent::Starting => {
                self.status = Status::Starting;
                self.error = None;
                self.working = false;
                // A new process knows nothing: the values set so far.
                for (name, value) in &self.values {
                    self.commands.push(PreviewCommand::Set { name: name.clone(), value: value.clone() });
                }
                self.told = (None, None);
                self.sized = None;
                self.tell();
            }
            PreviewEvent::Loaded { output, .. } => {
                self.status = Status::Running;
                self.error = None;
                self.working = false;
                self.output = output;
                self.tell();
            }
            PreviewEvent::Frame { jpeg, .. } => match base64::engine::general_purpose::STANDARD.decode(jpeg) {
                Ok(bytes) => {
                    // Two frames between two updates: the first is never
                    // shown, but it was sent, so it's acknowledged with the
                    // second (the process keeps two in flight). Not before:
                    // while the window isn't drawn, the process waits.
                    if self.jpeg.replace(bytes).is_some() {
                        self.unseen += 1;
                    }
                }
                Err(err) => {
                    self.error = Some(format!("a frame that isn't base64: {err}"));
                    self.commands.push(PreviewCommand::Frame);
                }
            },
            PreviewEvent::Error { message } => {
                self.error = Some(message);
                self.working = false;
            }
            PreviewEvent::Working => self.working = true,
            PreviewEvent::Done => {
                self.working = false;
                self.error = None;
            }
            PreviewEvent::Stopped { message } if self.status != Status::Off => {
                self.status = Status::Stopped(message);
                self.working = false;
            }
            PreviewEvent::Stopped { .. } | PreviewEvent::Unknown => {}
        }
    }

    /// Show `showing`: the output, or a node of it.
    pub fn show(&mut self, showing: Showing) {
        self.showing = showing;
        self.tell();
    }

    /// Show `pinned` instead (the node selected in the graph, or its
    /// output), until unpinned (`None`: what was shown again).
    pub fn pin(&mut self, pinned: Option<Showing>) {
        if self.pinned != pinned {
            self.pinned = pinned;
            self.tell();
        }
    }

    /// What's shown: the pinned node, or what was asked.
    pub fn shown(&self) -> &Showing {
        self.pinned.as_ref().unwrap_or(&self.showing)
    }

    /// The process told what to show, if that changed.
    fn tell(&mut self) {
        let wanted = match self.shown() {
            Showing::All => (None, None),
            Showing::Node(node) => (None, Some(node.clone())),
        };
        if wanted != self.told {
            self.told = wanted.clone();
            let (output, node) = wanted;
            self.commands.push(PreviewCommand::Show { output, node });
        }
    }

    /// The commands to send since the last call.
    pub fn take_commands(&mut self) -> Vec<PreviewCommand> {
        std::mem::take(&mut self.commands)
    }

    /// Pose the character shown, if anyone looks.
    pub fn pose(&mut self, state: &okami_animation::tree::TreeState) {
        if self.open && self.status == Status::Running {
            self.commands.push(PreviewCommand::Pose { state: state.clone() });
        }
    }

    /// The value set for parameter `name`, if one is.
    pub fn value(&self, name: &str) -> Option<&[f32]> {
        self.values.get(name).map(Vec::as_slice)
    }

    pub fn set(&mut self, name: &str, value: Vec<f32>) {
        self.values.insert(name.to_owned(), value.clone());
        self.commands.push(PreviewCommand::Set { name: name.to_owned(), value });
    }

    /// Back to the file's value: `name`'s, or (`None`) every one.
    pub fn reset(&mut self, name: Option<&str>) {
        match name {
            Some(name) => {
                self.values.remove(name);
            }
            None => self.values.retain(|name, _| is_range(name)),
        }
        self.commands.push(PreviewCommand::Reset { name: name.map(str::to_owned) });
        if name.is_none() {
            // (Not a parameter's: kept.)
            let kept = self.values.iter().map(|(name, value)| PreviewCommand::Set { name: name.clone(), value: value.clone() });
            self.commands.extend(kept);
        }
    }

    pub fn has_values(&self) -> bool {
        self.values.keys().any(|name| !is_range(name))
    }

    /// The material changed: values for parameters it no longer has (or
    /// of another type now) are dropped.
    pub fn keep_parameters(&mut self, parameters: &[InspectedParameter]) {
        let gone: Vec<String> = self
            .values
            .iter()
            .filter(|(name, value)| {
                !is_range(name) && !parameters.iter().any(|p| p.name == **name && editable(&p.ty) == Some(value.len()))
            })
            .map(|(name, _)| name.clone())
            .collect();
        for name in gone {
            self.reset(Some(&name));
        }
    }

    /// The preview as a window over `within`, pinned to its top-right
    /// corner and resized by its bottom-left one, square, never larger than
    /// `within`. Nothing if there's no preview or it's hidden. Returns
    /// whether "Start again" was clicked.
    pub fn window(&mut self, ctx: &egui::Context, within: egui::Rect) -> bool {
        if !self.is_on() || !self.open {
            return false;
        }
        let most = (within.size().min_elem() - 2.0 * MARGIN).max(1.0);
        // (Shown smaller in a small tab, and as it was once there's room.)
        self.most = most;
        let side = self.side().clamp(MIN_SIDE.min(most), most);
        let pinned = within.right_top() + egui::vec2(-MARGIN, MARGIN);
        // On whole pixels, and frames drawn at just that many: a pixel of
        // the frame is a pixel of the screen.
        let scale = ctx.pixels_per_point();
        let rect = egui::Rect::from_two_pos(pinned, pinned + egui::vec2(-side, side)).round_to_pixels(scale);
        let pixels = (rect.width() * scale).round() as u32;
        if self.sized != Some(pixels) {
            self.sized = Some(pixels);
            self.commands.push(PreviewCommand::Size { side: pixels });
        }
        egui::Area::new(window_id())
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .constrain(false)
            .show(ctx, |ui| {
                let shadow = egui::Shadow { offset: [0, 3], blur: 14, spread: 0, color: egui::Color32::from_black_alpha(70) };
                let border = ui.visuals().widgets.noninteractive.bg_stroke;
                ui.painter().add(shadow.as_shape(rect, ROUND));
                let again = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| self.ui(ui)).inner;
                ui.painter().rect_stroke(rect, ROUND, border, egui::StrokeKind::Outside);
                self.grip(ui, rect, most);
                again
            })
            .inner
    }

    /// The window's bottom-left corner, dragged to resize it.
    fn grip(&mut self, ui: &mut Ui, rect: egui::Rect, most: f32) {
        let corner = rect.left_bottom();
        let grip = egui::Rect::from_two_pos(corner, corner + egui::vec2(GRIP, -GRIP));
        let response = ui
            .interact(grip, ui.scope_id().with("grip"), egui::Sense::drag())
            .on_hover_and_drag_cursor(egui::CursorIcon::ResizeNeSw);
        if let Some(pointer) = response.interact_pointer_pos() {
            // Square: the mean of what the pointer says of each side.
            let says = (rect.right() - pointer.x + pointer.y - rect.top()) / 2.0;
            if response.drag_started() {
                self.grab = rect.width() - says;
            }
            if response.dragged() {
                self.side = Some((says + self.grab).clamp(MIN_SIDE.min(most), most));
            }
        }
        // Two lines across the corner while the pointer's on the window, on
        // dark ones: seen on any picture.
        if !response.dragged() && !ui.rect_contains_pointer(rect) {
            return;
        }
        let strong = response.hovered() || response.dragged();
        let line = egui::Color32::from_white_alpha(if strong { 255 } else { 170 });
        for (width, color) in [(3.0, egui::Color32::from_black_alpha(140)), (1.25, line)] {
            for at in [6.0, 11.0] {
                let ends = [corner + egui::vec2(3.0, -at - 2.0), corner + egui::vec2(at + 2.0, -3.0)];
                ui.painter().line_segment(ends, (width, color));
            }
        }
    }

    /// The preview: one square, as wide as the space it's in, the frame in
    /// it and what's wrong over it
    /// (no title: the inspector's header names the output). Returns
    /// whether "Start again" was clicked.
    pub fn ui(&mut self, ui: &mut Ui) -> bool {
        self.decode(ui.ctx());
        let side = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click_and_drag());
        match &self.texture {
            Some(texture) => {
                egui::Image::new(egui::load::SizedTexture::new(texture.id(), rect.size()))
                    .corner_radius(ROUND)
                    .paint_at(ui, rect);
            }
            None => {
                ui.painter().rect_filled(rect, ROUND, ui.visuals().extreme_bg_color);
            }
        }
        let drag = response.drag_delta();
        if drag != egui::Vec2::ZERO {
            self.commands.push(PreviewCommand::Orbit { yaw: -drag.x * TURN, pitch: drag.y * TURN });
        }
        if response.double_clicked() {
            self.commands.push(PreviewCommand::Home);
        }

        // What's wrong, over the frame.
        let mut again = false;
        let inner = egui::UiBuilder::new().max_rect(rect.shrink(6.0));
        // A child that takes no room: the square stays the window's size,
        // whatever's said (clipped to it).
        let mut over = ui.new_child(inner);
        over.set_clip_rect(rect.intersect(ui.clip_rect()));
        match &self.status {
            Status::Starting if self.texture.is_none() => {
                over.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 2.0 - 24.0);
                    ui.spinner();
                    let text = RichText::new("Starting (the first time builds it: minutes)…").weak();
                    ui.add(egui::Label::new(text).wrap());
                });
            }
            // Computing (a node, values, a changed file): a spinner over
            // the last frame, dimmed (owner, 2026-12-07: "a spinning
            // loading circle while it is computing something").
            Status::Starting | Status::Running if self.working => {
                ui.painter().rect_filled(rect, ROUND, egui::Color32::from_black_alpha(90));
                over.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 2.0 - 16.0);
                    ui.add(egui::Spinner::new().size(32.0).color(egui::Color32::WHITE));
                });
            }
            Status::Stopped(message) => {
                overlay(&mut over, |ui| {
                    ui.colored_label(ui.visuals().warn_fg_color, "The preview stopped.");
                    if let Some(message) = message {
                        ui.add(egui::Label::new(RichText::new(message).monospace().small()).wrap());
                    }
                    again = ui.button("Start again").clicked();
                });
            }
            _ => {
                if let Some(error) = &self.error {
                    overlay(&mut over, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(error).color(ui.visuals().error_fg_color).small()).wrap(),
                        );
                    });
                }
            }
        }

        again
    }

    /// The last frame received, into the texture; acknowledged (the
    /// process draws the next).
    fn decode(&mut self, ctx: &egui::Context) {
        let Some(bytes) = self.jpeg.take() else { return };
        match image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) {
            Ok(frame) => {
                let rgb = frame.to_rgb8();
                let pixels = egui::ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw());
                match &mut self.texture {
                    Some(texture) => texture.set(pixels, egui::TextureOptions::LINEAR),
                    None => {
                        self.texture = Some(ctx.load_texture("material-preview", pixels, egui::TextureOptions::LINEAR))
                    }
                }
            }
            Err(err) => self.error = Some(format!("a frame that isn't a JPEG: {err}")),
        }
        for _ in 0..=std::mem::take(&mut self.unseen) {
            self.commands.push(PreviewCommand::Frame);
        }
    }
}

/// Whether `name` is a side of the range a variable is seen over, not a
/// parameter's.
fn is_range(name: &str) -> bool {
    SEEN_RANGE.contains(&name)
}

/// How many numbers a parameter of type `ty` takes, if it can be edited
/// (a texture can't).
pub fn editable(ty: &str) -> Option<usize> {
    match ty {
        "f32" => Some(1),
        "vec2" => Some(2),
        "vec3" => Some(3),
        "vec4" => Some(4),
        _ => None,
    }
}

/// An editor for a parameter's value, as wide as there's room: a swatch for a
/// colour (linear, as materials take them), else a box for each number.
/// Whether it changed.
pub fn value_editor(ui: &mut Ui, value: &mut [f32], color: bool) -> bool {
    if color && value.len() >= 3 {
        let mut wide: Vec<f64> = value.iter().map(|v| f64::from(*v)).collect();
        let changed = color_row(ui, &mut wide);
        if changed {
            value.iter_mut().zip(wide).for_each(|(v, w)| *v = w as f32);
        }
        return changed;
    }
    let (mut changed, count) = (false, value.len());
    ui.horizontal(|ui| {
        for (i, x) in value.iter_mut().enumerate() {
            let shown = number_box(ui, egui::DragValue::new(x).speed(0.01).max_decimals(3), count - i);
            changed |= shown.changed();
            if (2..=3).contains(&count) {
                axis_edge(ui, &shown, i);
            }
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg() -> String {
        let image = image::RgbImage::from_pixel(8, 8, image::Rgb([200, 40, 40]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn event(json: &str) -> PreviewEvent {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn the_output_shown_or_a_node_of_it() {
        let ctx = egui::Context::default();
        let mut live = LivePreview::default();
        live.receive(PreviewEvent::Starting);
        live.take_commands();
        live.receive(event(
            r#"{"type":"loaded","domain":"texture","output":"rock.albedo","outputs":[{"name":"rock.albedo","kind":"texture"},{"name":"rock.mesh","kind":"mesh"}]}"#,
        ));
        assert_eq!(live.output, "rock.albedo");
        let show = |output: Option<&str>, node: Option<&str>| PreviewCommand::Show {
            output: output.map(str::to_owned),
            node: node.map(str::to_owned),
        };
        assert_eq!(serde_json::to_string(&show(None, None)).unwrap(), r#"{"type":"show"}"#, "the output");
        // A node previewed, then another, then the output again.
        live.show(Showing::Node("cells".into()));
        live.show(Showing::Node("cells".into()));
        live.show(Showing::Node("grain".into()));
        live.show(Showing::All);
        assert_eq!(live.take_commands(), [show(None, Some("cells")), show(None, Some("grain")), show(None, None)]);
        // A new process is told again.
        live.show(Showing::Node("cells".into()));
        live.take_commands();
        live.receive(PreviewEvent::Starting);
        assert_eq!(live.take_commands(), [show(None, Some("cells"))]);
        // Drawn (and asks nothing by itself).
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            live.ui(ui);
        });
        out.textures_delta.clear();
        assert!(live.take_commands().is_empty());
    }

    /// A spinner while the process computes: from `working` to `done`,
    /// `loaded` or `error`.
    #[test]
    fn computing_shows_a_spinner() {
        let ctx = egui::Context::default();
        let mut live = LivePreview::default();
        live.receive(PreviewEvent::Starting);
        live.take_commands();
        live.receive(event(r#"{"type":"loaded","domain":"texture"}"#));
        for (said, working) in [("working", true), ("done", false), ("working", true)] {
            live.receive(event(&format!(r#"{{"type":"{said}"}}"#)));
            assert_eq!(live.working, working, "after {said}");
        }
        // Drawn with it (and asks nothing by itself).
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            live.ui(ui);
        });
        out.textures_delta.clear();
        live.receive(event(r#"{"type":"error","message":"no node `x`"}"#));
        assert!(!live.working, "an error ends it too");
        live.receive(event(r#"{"type":"working"}"#));
        live.receive(event(r#"{"type":"loaded","domain":"texture"}"#));
        assert!(!live.working, "so does a reload");
    }

    #[test]
    fn a_frame_is_shown_then_acknowledged() {
        let ctx = egui::Context::default();
        let mut live = LivePreview::default();
        live.receive(PreviewEvent::Starting);
        live.take_commands();
        live.receive(event(r#"{"type":"loaded","domain":"mesh"}"#));
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        assert!(live.take_commands().is_empty(), "not shown yet");
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            live.ui(ui);
        });
        out.textures_delta.clear();
        assert_eq!(live.texture.as_ref().map(|t| t.size()), Some([8, 8]));
        assert_eq!(live.take_commands(), [PreviewCommand::Frame]);
        assert_eq!(live.status, Status::Running);

        // A broken frame: said, and acknowledged all the same.
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: "AAAA".into() });
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            live.ui(ui);
        });
        out.textures_delta.clear();
        assert!(live.error.is_some());
        assert_eq!(live.take_commands(), [PreviewCommand::Frame]);
    }

    #[test]
    fn a_frame_replaced_unseen_is_acknowledged_once_the_window_is_drawn() {
        let ctx = egui::Context::default();
        let mut live = LivePreview::default();
        live.receive(PreviewEvent::Starting);
        live.take_commands();
        let update = |live: &mut LivePreview| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                live.window(ui.ctx(), ui.max_rect());
            });
            out.textures_delta.clear();
        };
        update(&mut live);
        live.take_commands();
        // Two between updates: both acknowledged once the second is shown.
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        assert!(live.take_commands().is_empty());
        update(&mut live);
        assert_eq!(live.take_commands(), [PreviewCommand::Frame, PreviewCommand::Frame]);
        // Hidden: nothing, so the process waits; shown again, it goes on
        // with as many in flight as before.
        *live.open_mut() = false;
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        live.receive(PreviewEvent::Frame { width: 8, height: 8, jpeg: jpeg() });
        update(&mut live);
        assert!(live.take_commands().is_empty());
        *live.open_mut() = true;
        update(&mut live);
        assert_eq!(live.take_commands(), [PreviewCommand::Frame, PreviewCommand::Frame]);
    }

    /// Pinned top right, resized by its bottom-left corner, square, within
    /// what it's in; a drag anywhere else on it turns the camera.
    #[test]
    fn the_window_is_pinned_top_right_and_resized_from_its_corner() {
        use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0));
        let mut live = LivePreview::default();
        live.receive(PreviewEvent::Starting);
        live.receive(event(r#"{"type":"loaded","domain":"mesh"}"#));
        let update = |live: &mut LivePreview, screen: Rect, events: Vec<Event>| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                live.window(ui.ctx(), screen);
            });
            out.textures_delta.clear();
            ctx.memory(|m| m.area_rect(window_id())).unwrap()
        };
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let drag = |live: &mut LivePreview, from: Pos2, to: Pos2| {
            update(live, screen, vec![Event::PointerMoved(from)]);
            update(live, screen, vec![button(from, true)]);
            for k in 1..=10 {
                update(live, screen, vec![Event::PointerMoved(from + (to - from) * (k as f32 / 10.0))]);
            }
            update(live, screen, vec![button(to, false)]);
            update(live, screen, vec![])
        };
        let square = |side: f32| Rect::from_min_size(pos2(900.0 - MARGIN - side, MARGIN), vec2(side, side));
        update(&mut live, screen, vec![]);
        assert_eq!(update(&mut live, screen, vec![]), square(SIDE));
        let size = |side: f32| PreviewCommand::Size { side: side as u32 };
        assert_eq!(live.take_commands(), [size(SIDE)], "frames of its size, told once");

        let corner = |side: f32| square(side).left_bottom() + vec2(5.0, -5.0);
        assert_eq!(drag(&mut live, corner(SIDE), corner(SIDE) + vec2(-100.0, 100.0)), square(SIDE + 100.0));
        let sent = live.take_commands();
        assert_eq!(sent.last(), Some(&size(SIDE + 100.0)));
        assert!(sent.iter().all(|c| matches!(c, PreviewCommand::Size { .. })), "resizing doesn't turn the camera: {sent:?}");
        // No larger than there's room for, no smaller than can be used.
        let most = 600.0 - 2.0 * MARGIN;
        assert_eq!(drag(&mut live, corner(SIDE + 100.0), pos2(0.0, 600.0)), square(most));
        assert_eq!(drag(&mut live, corner(most), pos2(890.0, 5.0)), square(MIN_SIDE));
        live.take_commands();

        let middle = square(MIN_SIDE).center();
        assert_eq!(drag(&mut live, middle, middle + vec2(30.0, 0.0)), square(MIN_SIDE));
        let sent = live.take_commands();
        assert!(matches!(sent[..], [PreviewCommand::Orbit { .. }, ..]), "{sent:?}");
        // A small tab: smaller still, and as it was in a large one again.
        live.side = Some(400.0);
        let small = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 300.0));
        assert_eq!(update(&mut live, small, vec![]).width(), 200.0 - 2.0 * MARGIN);
        live.take_commands();
        // Physical pixels (a Retina screen's two a point); a new process is told again.
        ctx.set_pixels_per_point(2.0);
        update(&mut live, screen, vec![]);
        update(&mut live, screen, vec![]);
        assert_eq!(live.take_commands().last(), Some(&size(800.0)));
        live.receive(PreviewEvent::Starting);
        update(&mut live, screen, vec![]);
        assert_eq!(live.take_commands(), [size(800.0)]);
        ctx.set_pixels_per_point(1.0);
        update(&mut live, screen, vec![]);
        assert_eq!(update(&mut live, screen, vec![]), square(400.0));
    }

    #[test]
    fn the_preview_is_a_square_across_the_width_whatever_it_says() {
        let ctx = egui::Context::default();
        let mut live = LivePreview::default();
        let stopped = Status::Stopped(Some("error: ".repeat(40)));
        for (status, space) in [(Status::Starting, 120.0), (stopped.clone(), 120.0), (stopped, 900.0)] {
            live.status = status;
            live.error = Some("a long error ".repeat(20));
            let (mut size, mut width) = (egui::Vec2::ZERO, 0.0);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_max_width(space);
                ui.vertical(|ui| {
                    width = ui.available_width();
                    live.ui(ui);
                    size = ui.min_rect().size();
                });
            });
            out.textures_delta.clear();
            assert_eq!(width, space);
            assert_eq!(size, egui::vec2(width, width), "{:?}", live.status);
        }
    }

    #[test]
    fn values_are_sent_again_to_a_new_process_and_dropped_with_their_parameter() {
        let mut live = LivePreview::default();
        live.receive(PreviewEvent::Starting);
        live.take_commands();
        live.set("tint", vec![0.0, 1.0, 0.0]);
        live.set("rough", vec![0.5]);
        assert_eq!(live.take_commands().len(), 2);

        live.receive(event(r#"{"type":"stopped","message":"error: could not compile"}"#));
        assert_eq!(live.status, Status::Stopped(Some("error: could not compile".into())));
        live.receive(event(r#"{"type":"starting"}"#));
        let sent = live.take_commands();
        assert!(sent.contains(&PreviewCommand::Set { name: "tint".into(), value: vec![0.0, 1.0, 0.0] }));
        assert_eq!(sent.len(), 2);

        // `rough` is a vec2 now, `tint` gone.
        let rough: InspectedParameter =
            serde_json::from_str(r#"{"name":"rough","ty":"vec2","default":"[0.0, 0.0]","per":"material"}"#).unwrap();
        live.keep_parameters(&[rough]);
        assert!(!live.has_values());
        assert_eq!(live.take_commands().len(), 2);
        assert_eq!(serde_json::to_string(&PreviewCommand::Reset { name: None }).unwrap(), r#"{"type":"reset"}"#);
    }
}
