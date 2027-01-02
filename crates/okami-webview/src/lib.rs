//! # okami-webview
//!
//! The UIs that run in the VS Code extension's webviews, compiled to
//! WebAssembly. Build it with `cargo xtask webview`.
//!
//! ```text
//!   okami ──TCP──▶ extension.js ──postMessage──▶ webview JS ──receive(json)──▶ Inspector (this crate)
//!                      ▲                                                          │
//!                      └────────────── post(json) (e.g. request_snapshot) ◀───────┘
//! ```
//!
//! Five apps, picked by the page (`OkamiView.start(canvas, post, app)`):
//!
//! - `graph`: the [`Inspector`], a running engine's compute graph (and
//!   its message handling). It reports which block is selected
//!   (`selected { block }`), for the Properties view.
//! - `content`: the [`ContentBrowser`], a content folder's assets.
//! - `properties`: the [`PropertiesApp`] in VS Code's Properties view:
//!   the selected block's details, or the content browser's settings.
//! - `material`: the [`MaterialInspector`], one material's graph,
//!   bindings, shader and errors (docs/design/materials.md §9).
//! - `timeline`: the [`TimelineApp`], the active scene editor's animation
//!   tracks in the bottom panel (docs/design/timeline.md §5).
//! - `machines`: the [`MachinesApp`], its state machines, beside the
//!   Timeline (docs/design/state-machines.md §6).
//! - `behaviours`: the [`BehavioursApp`], its behaviours' graphs, beside
//!   them (docs/design/behaviours.md).
//!
//! They're ordinary egui code, the same on every target, so they're
//! tested natively. The `web` module (WebAssembly only) wraps one in an
//! eframe web app and exposes it to JavaScript as `OkamiView`.

pub mod assets;
pub mod behaviour_form;
pub mod behaviours;
pub mod brush_sets;
mod code_text;
pub mod content;
pub mod entity;
mod graph_bar;
pub mod history;
pub mod inside;
pub mod inspect;
pub mod layers;
pub mod live_preview;
pub mod machine_form;
pub mod machines;
pub mod material;
pub mod preview;
pub mod project_settings;
mod settings_ui;
pub mod audio_settings;
pub mod properties;
pub mod render_layers;
pub mod tileset;
mod effect;
mod effect_tracks;
pub mod timeline;
pub mod tree;
pub mod tree_form;
pub mod tree_text;
#[cfg(target_arch = "wasm32")]
mod web;

pub use tree::AnimationTreeApp;
pub use behaviours::BehavioursApp;
pub use content::ContentBrowser;
pub use material::MaterialInspector;
pub use properties::PropertiesApp;
pub use machines::MachinesApp;
pub use timeline::TimelineApp;

use okami_protocol::{EngineGraph, HostMessage};
use okami_ui::GraphView;
use serde::{Deserialize, Serialize};

/// Two clicks up to 0.5 s apart are a double-click, as Windows and macOS have
/// it by default; egui's own limit, 0.3 s, misses unhurried ones.
pub fn use_system_double_click(ctx: &egui::Context) {
    ctx.options_mut(|options| options.input_options.max_double_click_delay = 0.5);
}

/// What the web wrapper needs of an app: messages in, messages out, a UI.
pub trait WebApp {
    /// One JSON message from the extension.
    fn receive(&mut self, json: &str);
    /// JSON messages for the extension since the last call.
    fn take_outgoing(&mut self) -> Vec<String>;
    fn ui(&mut self, ui: &mut egui::Ui);
    /// Where things can be dropped (rect in points → folder), from the
    /// last frame. Most specific first.
    fn drop_zones(&self) -> Vec<(egui::Rect, String)> {
        Vec::new()
    }
    /// A drag from outside is at this point (`None`: it left or dropped).
    fn set_drag_hover(&mut self, _pos: Option<egui::Pos2>) {}
    /// Where a drag out of the view can start (rect in points → the file
    /// dragged and its kind), from the last frame: the content browser's
    /// file tiles.
    fn drag_sources(&self) -> Vec<(egui::Rect, String, String)> {
        Vec::new()
    }
}

impl WebApp for Inspector {
    fn receive(&mut self, json: &str) {
        Inspector::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        Inspector::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        Inspector::ui(self, ui);
    }
}

impl WebApp for ContentBrowser {
    fn receive(&mut self, json: &str) {
        ContentBrowser::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        ContentBrowser::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        ContentBrowser::ui(self, ui);
    }
    fn drop_zones(&self) -> Vec<(egui::Rect, String)> {
        ContentBrowser::drop_zones(self)
    }
    fn set_drag_hover(&mut self, pos: Option<egui::Pos2>) {
        ContentBrowser::set_drag_hover(self, pos);
    }
    fn drag_sources(&self) -> Vec<(egui::Rect, String, String)> {
        ContentBrowser::drag_sources(self)
    }
}

impl WebApp for MaterialInspector {
    fn receive(&mut self, json: &str) {
        MaterialInspector::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        MaterialInspector::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        MaterialInspector::ui(self, ui);
    }
}

impl WebApp for TimelineApp {
    fn receive(&mut self, json: &str) {
        TimelineApp::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        TimelineApp::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        TimelineApp::ui(self, ui);
    }
}

impl WebApp for MachinesApp {
    fn receive(&mut self, json: &str) {
        MachinesApp::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        MachinesApp::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        MachinesApp::ui(self, ui);
    }
}

impl WebApp for AnimationTreeApp {
    fn receive(&mut self, json: &str) {
        AnimationTreeApp::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        AnimationTreeApp::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        AnimationTreeApp::ui(self, ui);
    }
}

impl WebApp for BehavioursApp {
    fn receive(&mut self, json: &str) {
        BehavioursApp::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        BehavioursApp::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        BehavioursApp::ui(self, ui);
    }
}

impl WebApp for PropertiesApp {
    fn receive(&mut self, json: &str) {
        PropertiesApp::receive(self, json);
    }
    fn take_outgoing(&mut self) -> Vec<String> {
        PropertiesApp::take_outgoing(self)
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        PropertiesApp::ui(self, ui);
    }
    fn drop_zones(&self) -> Vec<(egui::Rect, String)> {
        PropertiesApp::drop_zones(self)
    }
    fn set_drag_hover(&mut self, pos: Option<egui::Pos2>) {
        PropertiesApp::set_drag_hover(self, pos);
    }
}

/// Whether a key event the page gets is VS Code's too: a shortcut (Ctrl,
/// or Cmd on a Mac, held). eframe stops every key at the canvas by
/// default, and VS Code sees a webview's keys only by a listener on its
/// page, so its keybindings (Ctrl+Z, Ctrl+S in the material inspector,
/// Ctrl+P, …) never fired over a view. The rest stays the view's.
pub fn host_shortcut(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Key { modifiers, .. } if modifiers.ctrl || modifiers.command || modifiers.mac_cmd)
}

/// The app called `name` (`"graph"`, `"content"`, `"scenes"` (the content
/// browser showing only scenes), `"properties"`,
/// `"material"` or `"timeline"`; anything else: the graph).
pub fn app(name: &str) -> Box<dyn WebApp> {
    match name {
        "content" => Box::new(ContentBrowser::new()),
        "scenes" => Box::new(ContentBrowser::scenes()),
        "properties" => Box::new(PropertiesApp::new()),
        "material" => Box::new(MaterialInspector::new()),
        "timeline" => Box::new(TimelineApp::new()),
        "machines" => Box::new(MachinesApp::new()),
        "behaviours" => Box::new(BehavioursApp::new()),
        "animation_tree" => Box::new(AnimationTreeApp::new()),
        _ => Box::new(Inspector::new()),
    }
}

/// What the extension posts to the webview: the client's own messages
/// (`hello`, `snapshot`), forwarded unchanged, plus a few of its own.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ViewMessage {
    Hello {
        app: String,
        pid: u32,
    },
    Snapshot {
        engine: EngineGraph,
    },
    /// The okami process went away (the last graph stays on screen).
    Disconnected,
    /// Select a block (clicked in VS Code's sidebar tree).
    Select {
        block: String,
    },
    /// Open a workstream's lane and bring it into view (clicked in VS
    /// Code's sidebar tree). Lanes start open.
    ShowWorkstream {
        id: u32,
    },
    #[serde(other)]
    Unknown,
}

/// The graph view's UI and its state.
#[derive(Default)]
pub struct Inspector {
    view: GraphView,
    /// The selection last reported to the extension.
    reported: Option<String>,
    /// (app, pid) from `hello`.
    peer: Option<(String, u32)>,
    connected: bool,
    /// JSON messages for the extension (forwarded to okami when they're
    /// protocol messages).
    outgoing: Vec<String>,
    error: Option<String>,
}

impl Inspector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Handle one message from the extension. Bad input is shown, never
    /// fatal.
    pub fn receive(&mut self, json: &str) {
        match serde_json::from_str::<ViewMessage>(json) {
            Ok(ViewMessage::Hello { app, pid }) => {
                self.peer = Some((app, pid));
                self.connected = true;
            }
            Ok(ViewMessage::Snapshot { engine }) => {
                self.connected = true;
                self.error = None;
                self.view.set_graph(engine);
            }
            Ok(ViewMessage::Disconnected) => self.connected = false,
            Ok(ViewMessage::Select { block }) => self.view.select(&block),
            Ok(ViewMessage::ShowWorkstream { id }) => self.view.show_workstream(id),
            Ok(ViewMessage::Unknown) => {}
            Err(err) => self.error = Some(format!("couldn't read a message: {err}")),
        }
    }

    /// Messages for the extension since the last call.
    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outgoing)
    }

    pub fn view(&self) -> &GraphView {
        &self.view
    }

    fn request_snapshot(&mut self) {
        // Serialising a unit variant can't fail.
        if let Ok(json) = serde_json::to_string(&HostMessage::RequestSnapshot) {
            self.outgoing.push(json);
        }
    }

    /// Tell the extension when the selected block changed (the Properties
    /// view shows its details).
    /// Also when the user double-clicked a block (`picked`: the extension
    /// then opens the Properties view).
    fn report_selection(&mut self) {
        let selected = self.view.selected().map(str::to_owned);
        let picked = self.view.double_clicked();
        if selected != self.reported || picked {
            if let Ok(json) = serde_json::to_string(&Selected { block: selected.clone(), picked }) {
                self.outgoing.push(json);
            }
            self.reported = selected;
        }
    }

    /// The whole UI: toolbar, then the graph. (The selected block's
    /// details are in VS Code's Properties view.)
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                match &self.peer {
                    Some((app, pid)) => ui.strong(format!("{app} · pid {pid}")),
                    None => ui.strong("okami"),
                };
                if !self.connected && self.peer.is_some() {
                    ui.colored_label(ui.visuals().warn_fg_color, "disconnected: showing the last snapshot");
                }
                if let Some(graph) = self.view.graph() {
                    let blocks: usize = graph.workstreams.iter().map(|w| w.blocks.len()).sum();
                    ui.separator();
                    ui.label(format!(
                        "{} workstream(s) · {blocks} blocks · revision {}",
                        graph.workstreams.len(),
                        graph.revision
                    ));
                }
                if let Some(err) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, err);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Refresh").on_hover_text("Ask okami for a fresh snapshot").clicked() {
                        self.request_snapshot();
                    }
                    if ui.button("Fit").on_hover_text("Show the whole graph").clicked() {
                        self.view.fit();
                    }
                    if ui.button("Contract all").on_hover_text("Every block with others in it as one box").clicked() {
                        self.view.set_all_blocks_open(false);
                    }
                    if ui.button("Expand all").on_hover_text("Show the blocks in every block").clicked() {
                        self.view.set_all_blocks_open(true);
                    }
                });
            });
        });
        // No margin, but the panel's fill: on the web the canvas behind
        // clears to black.
        let fill = egui::Frame::NONE.fill(ui.visuals().panel_fill);
        egui::CentralPanel::default().frame(fill).show(ui, |ui| self.view.show(ui));
        self.report_selection();
    }
}

/// The graph view → extension: the selected block changed.
#[derive(Serialize)]
#[serde(tag = "type", rename = "selected")]
struct Selected {
    block: Option<String>,
    /// The user clicked it (not selected from elsewhere, e.g. the sidebar).
    picked: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_reach_vs_code_other_keys_stay() {
        let key = |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        assert!(host_shortcut(&key(egui::Key::Z, egui::Modifiers::COMMAND)), "Ctrl+Z (Cmd+Z)");
        assert!(host_shortcut(&key(egui::Key::Z, egui::Modifiers::CTRL | egui::Modifiers::SHIFT)), "Ctrl+Shift+Z");
        assert!(host_shortcut(&key(egui::Key::S, egui::Modifiers::MAC_CMD)), "Cmd+S");
        assert!(!host_shortcut(&key(egui::Key::Z, egui::Modifiers::NONE)), "typing z");
        assert!(!host_shortcut(&key(egui::Key::ArrowLeft, egui::Modifiers::SHIFT)));
        assert!(!host_shortcut(&egui::Event::Text("z".into())));
    }

    const SNAPSHOT: &str = r#"{"type":"snapshot","engine":{"revision":3,"mail_links":[],"workstreams":[
        {"id":0,"label":"audio","realtime":true,"root":"r","links":[],"mail_links":[],"blocks":[
          {"id":"r","label":"","path":"","type_name":"x::Root","parent":null,"children":["g"],"order":0,"interfaces":[]},
          {"id":"g","label":"gain","path":"gain","type_name":"x::Gain","parent":"r","children":[],"order":1,
           "interfaces":[{"id":"g:01","label":"level","path":"gain/level","kind":"in","type_name":"f32",
                          "merge":"single","exposed":true,"knob":true}]}]}]}}"#;

    #[test]
    fn handles_messages() {
        let mut inspector = Inspector::new();
        inspector.receive(r#"{"type":"hello","protocol":1,"app":"okami","pid":42}"#);
        assert_eq!(inspector.peer, Some(("okami".into(), 42)));
        inspector.receive(SNAPSHOT);
        assert_eq!(inspector.view().graph().unwrap().revision, 3);
        inspector.receive(r#"{"type":"select","block":"g"}"#);
        assert_eq!(inspector.view().selected(), Some("g"));
        inspector.receive(r#"{"type":"show_workstream","id":0}"#);
        assert!(inspector.view().is_expanded(0));
        inspector.receive(r#"{"type":"disconnected"}"#);
        assert!(!inspector.connected);
        // Unknown messages are ignored; broken ones are reported, not fatal.
        inspector.receive(r#"{"type":"something_new"}"#);
        assert!(inspector.error.is_none());
        inspector.receive("{");
        assert!(inspector.error.is_some());
        assert_eq!(inspector.view().graph().unwrap().revision, 3);
    }

    #[test]
    fn refresh_asks_okami() {
        let mut inspector = Inspector::new();
        inspector.request_snapshot();
        assert_eq!(inspector.take_outgoing(), [r#"{"type":"request_snapshot"}"#]);
        assert!(inspector.take_outgoing().is_empty());
    }

    /// The UI runs headless without panicking, with and without a graph.
    #[test]
    fn draws() {
        let ctx = egui::Context::default();
        let mut inspector = Inspector::new();
        for message in [None, Some(SNAPSHOT), Some(r#"{"type":"select","block":"g"}"#)] {
            if let Some(message) = message {
                inspector.receive(message);
            }
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| inspector.ui(ui));
            // No renderer here to upload the font atlas to.
            output.textures_delta.clear();
        }
        // The selection was reported once, when it changed.
        let reports: Vec<String> = inspector.take_outgoing().into_iter().filter(|m| m.contains("selected")).collect();
        assert_eq!(reports, [r#"{"type":"selected","block":"g","picked":false}"#]);
    }
}
