//! The VS Code **Properties** view: one view for whichever okami tab was
//! active last. For a content browser, its inspector ([`crate::inspect`]):
//! the selected file's or folder's settings, edited here and applied there.
//! For a compute graph, the selected block's details
//! ([`okami_ui::GraphView::show_details`], on a copy of the graph). For a
//! scene editor, the selected entity's components ([`crate::entity`]),
//! edited here and written into the scene file there. For a material
//! inspector, its **live preview** (owner, 2026-12-07: "move the preview
//! window into the properties panel"): a [`LivePreview`] square, the frames
//! of the process the extension runs for it, showing the output the
//! inspector shows (a material, a texture, a mesh) or, while one is
//! selected, the selected node; the selected block's details under it.
//!
//! ```text
//! extension → view   inspect { model, source }       (a content browser's inspector; `source`
//!                                                     names that browser)
//!                    block { engine, block?, live?, preview? }  (a graph and its selected
//!                                                     block; `live`: a material inspector's,
//!                                                     with a live preview; `preview { node?,
//!                                                     output? }`: its selected node, shown)
//!                    preview { event }               (from its preview process: `starting`,
//!                                                     `loaded`, `frame`, `error`, `stopped`)
//!                    entity { model?, source }       (a scene editor's selected entity;
//!                                                     `source` names that editor)
//!                    assets { listing }              (its content folder: root, dirs, files;
//!                                                     for asset fields and their pickers)
//!                    machine { item? }               (the State Machines view's selected state
//!                                                     or transition)
//!                    behaviour { item? }             (the Behaviours view's selected node)
//!                    settings { title, sections, text, source }  (a project's live settings:
//!                                                     the helper's `SettingsSection`s and
//!                                                     config/engine.toml's text; `source` names
//!                                                     the project)
//! page → view        asset_drop { zone, path, root } (a file from a content browser dropped
//!                                                     on an asset field: media/main.js)
//!                    clear                           (nothing to show)
//!                    bytes { path, mtime, data?, error? }   (answers `read`, for the preview)
//!                    error { message }               (e.g. the browser was closed)
//! view → extension   inspect_change { change, source }  ·  read { path }  ·  describe
//!                    entity_change { entity, change, source }  (for the scene editor `source`)
//!                    machine_edit { edit }           (for the State Machines view followed)
//!                    behaviour_edit { edit }         (for the Behaviours view followed)
//!                    settings_edit { base, text, source }  (config/engine.toml's text before and
//!                                                     after, for the project `source`)
//!                    open { path }                   (an asset's open button: a file of the
//!                                                     source's content folder, or a generator's
//!                                                     output, `file#gen.out`)
//!                    undo  ·  redo
//!                    preview { command }  ·  preview_start   (for the preview process: a
//!                                                     frame shown, the camera, what to show;
//!                                                     start it again)
//!                    select { block }                (the other end of a link was clicked in a
//!                                                     block's details: select that block in the
//!                                                     graph this view follows)
//!                    open_type { name }              (a type's name was clicked: open its source;
//!                                                     `name` is its full path)
//!                    open_behaviour { name, source } (a behaviour graph's open button: show it
//!                                                     in the Behaviours tab)
//! ```
//!
//! **Undo/Redo** (Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z or Ctrl+Y; no buttons) is the
//! history shared by all of okami's panels ([`crate::history`]): a settings
//! change made here is recorded by the content browser that writes it.

use egui::{FontId, RichText, Ui, vec2};
use okami_protocol::EngineGraph;
use okami_ui::{GraphView, PropertyInspector, icons};
use serde::{Deserialize, Serialize};

use crate::{
    assets::Listing,
    live_preview::{LivePreview, PreviewCommand, PreviewEvent, Showing},
    behaviour_form::BehaviourForm,
    behaviours::{BehaviourEdit, BehaviourItem},
    machine_form::MachineForm,
    machines::{MachineEdit, MachineItem},
    material::NodePreview,
    project_settings::{ConfigEdit, SettingsView},
    entity::{AssetsAt, EntityChange, EntityModel, EntityView, OpenBehaviour},
    history::{self, HistoryRequest},
    inspect::{InspectChange, InspectModel, Section},
    preview::{Preview, Previews},
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PropertiesMessage {
    Inspect {
        model: InspectModel,
        /// The content browser it's from (the extension's name for it).
        #[serde(default)]
        source: String,
    },
    Block {
        engine: EngineGraph,
        #[serde(default)]
        block: Option<String>,
        /// A material inspector's, which has a live preview.
        #[serde(default)]
        live: bool,
        #[serde(default)]
        preview: Option<NodePreview>,
        /// The selected node, when it's a `tileset`: its tile grid
        /// ([`crate::tileset`]), with the game's brush types.
        #[serde(default)]
        tileset: Option<crate::tileset::TilesetModel>,
    },
    /// From the live preview's process.
    Preview {
        event: PreviewEvent,
    },
    Entity {
        #[serde(default)]
        model: Option<EntityModel>,
        /// The scene editor it's from (the extension's name for it).
        #[serde(default)]
        source: String,
    },
    /// What's selected in the State Machines view (`None`: nothing).
    Machine {
        #[serde(default)]
        item: Option<MachineItem>,
    },
    /// What's selected in the Behaviours view (`None`: nothing).
    Behaviour {
        #[serde(default)]
        item: Option<BehaviourItem>,
    },
    /// A project's live settings ([`crate::project_settings`]).
    Settings {
        title: String,
        #[serde(default)]
        sections: Vec<okami_protocol::scene::SettingsSection>,
        text: String,
        /// The project (the extension's name for it).
        #[serde(default)]
        source: String,
        /// Said when there are no `sections` yet: they're being read, or
        /// why they couldn't be.
        #[serde(default)]
        note: Option<String>,
    },
    /// The content folder of the scene editor, or the project's settings, followed.
    Assets {
        listing: Listing,
    },
    /// A file dragged from a content browser (whose folder is `root`) was
    /// dropped on the asset field `zone`.
    AssetDrop {
        zone: String,
        path: String,
        #[serde(default)]
        root: String,
    },
    Clear,
    Error {
        message: String,
    },

    Bytes {
        path: String,
        mtime: f64,
        #[serde(default)]
        data: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PropertiesRequest {
    /// For the content browser `source`.
    InspectChange { change: InspectChange, source: String },
    /// For the scene editor `source`: a change to its entity `entity`.
    EntityChange { entity: usize, change: EntityChange, source: String },
    /// For the State Machines view followed: a change to the scene's machines.
    MachineEdit { edit: MachineEdit },
    /// For the Behaviours view followed: a change to a behaviour's node.
    BehaviourEdit { edit: BehaviourEdit },
    /// For the project `source`: `config/engine.toml`'s new text.
    /// `base`: the text it was made from.
    SettingsEdit { base: String, text: String, source: String },
    Read { path: String },
    /// Open an asset of the followed source's content folder: a file, or a
    /// generator's output (`file#gen.out`).
    Open { path: String },
    /// Ask for the importers' settings again (after an error).
    Describe,
    /// Select `block` in the graph this view follows (a link's other end
    /// was clicked).
    Select { block: String },
    /// For the material inspector followed: a `tileset` node's tile changed.
    TileEdit { edit: crate::tileset::TileEdit },
    /// For the live preview's process.
    Preview { command: PreviewCommand },
    /// Start the live preview again (it stopped).
    PreviewStart,
    /// Open the source of the type `name` (a full path, as Rust's
    /// `type_name` gives it: `okami_visual::scene::RenderSceneGlobals`): its name
    /// was clicked; or a behaviour in Rust's open button.
    OpenType { name: String },
    /// For the scene editor `source`: show its scene's behaviour graph `name` in
    /// the Behaviours tab.
    OpenBehaviour { name: String, source: String },
}

/// The live preview's largest side (points).
const PREVIEW_SIDE: f32 = 320.0;

enum Shown {
    Nothing,
    /// A content browser's inspector, and that browser's name.
    Content(InspectModel, String),
    /// A details-only copy of the graph, its selection following the graph tab's.
    Block(Box<GraphView>),
    /// A scene editor's selected entity, and that editor's name.
    Entity(Box<EntityView>, String),
    /// The State Machines view's selected state or transition.
    Machine(Box<MachineForm>),
    /// The Behaviours view's selected node.
    Behaviour(Box<BehaviourForm>),
    /// A project's live settings, and that project's name.
    Settings(Box<SettingsView>, String),
}

/// The Properties view's app: see the [module docs](self).
pub struct PropertiesApp {
    shown: Shown,
    /// The content folder asset fields show and pick from.
    assets: Option<Listing>,
    previews: Previews,
    /// The followed material inspector's live preview, over its block's
    /// details (`live`: there is one), and the selected node it shows
    /// (`previewing`).
    live: bool,
    previewing: Option<NodePreview>,
    preview: LivePreview,
    /// The followed inspector's selected `tileset` node's tile grid.
    tileset: Option<crate::tileset::TilesetForm>,
    outgoing: Vec<String>,
    error: Option<String>,
}

impl Default for PropertiesApp {
    fn default() -> Self {
        Self {
            shown: Shown::Nothing,
            assets: None,
            previews: Previews::default(),
            live: false,
            previewing: None,
            preview: LivePreview::default(),
            tileset: None,
            outgoing: Vec::new(),
            error: None,
        }
    }
}

impl PropertiesApp {
    pub fn new() -> Self {
        Self::default()
    }

    /// Handle one message from the extension. Bad input is shown, never
    /// fatal.
    pub fn receive(&mut self, json: &str) {
        match serde_json::from_str::<PropertiesMessage>(json) {
            Ok(PropertiesMessage::Inspect { model, source }) => {
                self.shown = Shown::Content(model, source);
                self.live = false;
            }
            Ok(PropertiesMessage::Block { engine, block, live, preview, tileset }) => {
                self.tileset = match (tileset, self.tileset.take()) {
                    (Some(model), Some(mut form)) => {
                        form.set_model(model);
                        Some(form)
                    }
                    (Some(model), None) => Some(crate::tileset::TilesetForm::new(model)),
                    (None, _) => None,
                };
                if live && !self.preview.is_on() {
                    self.preview.turn_on();
                }
                self.preview.pin(preview.as_ref().map(|p| match &p.node {
                    Some(node) => Showing::Node(node.clone()),
                    None => Showing::All,
                }));
                self.live = live;
                self.previewing = preview;
                // Keep the view (and its layout) when it's the same graph's
                // new snapshot or selection.
                if !matches!(self.shown, Shown::Block(_)) {
                    self.shown = Shown::Block(Box::default());
                }
                if let Shown::Block(view) = &mut self.shown {
                    view.set_graph(engine);
                    view.set_selected(block.as_deref());
                }
            }
            Ok(PropertiesMessage::Entity { model, source }) => match &mut self.shown {
                // The same editor's entity again: what's being typed stays.
                Shown::Entity(view, shown) if *shown == source => view.set_model(model),
                _ => self.shown = Shown::Entity(Box::new(EntityView::new(model)), source),
            },
            Ok(PropertiesMessage::Settings { title, sections, text, source, note }) => {
                self.live = false;
                match &mut self.shown {
                    Shown::Settings(view, shown) if *shown == source => view.set(title, sections, text, note),
                    _ => self.shown = Shown::Settings(Box::new(SettingsView::new(title, sections, text, note)), source),
                }
            }
            Ok(PropertiesMessage::Assets { listing }) => {
                if self.assets.as_ref().is_none_or(|a| a.root != listing.root) {
                    // Another folder: the same path is another file.
                    self.previews = Previews::default();
                }
                let mut listing = listing;
                listing.index_outputs();
                self.assets = Some(listing);
            }
            Ok(PropertiesMessage::AssetDrop { zone, path, root }) => {
                let here = self.assets.as_ref().map(|a| a.root.as_str());
                let result = match &mut self.shown {
                    Shown::Entity(view, _) if here == Some(root.as_str()) => match &self.assets {
                        Some(listing) => view.drop_asset(&zone, &path, listing),
                        None => Ok(()),
                    },
                    Shown::Entity(..) => Err(format!("{path} is in another content folder than this scene's")),
                    _ => Ok(()),
                };
                self.error = result.err();
            }
            Ok(PropertiesMessage::Preview { event }) => self.preview.receive(event),
            Ok(PropertiesMessage::Behaviour { item }) => {
                self.live = false;
                match (item, &mut self.shown) {
                    (Some(item), Shown::Behaviour(form)) => form.set_item(item),
                    (Some(item), _) => self.shown = Shown::Behaviour(Box::new(BehaviourForm::new(item))),
                    (None, _) => self.shown = Shown::Nothing,
                }
            }
            Ok(PropertiesMessage::Machine { item }) => {
                self.live = false;
                match (item, &mut self.shown) {
                    (Some(item), Shown::Machine(form)) => form.set_item(item),
                    (Some(item), _) => self.shown = Shown::Machine(Box::new(MachineForm::new(item))),
                    (None, _) => self.shown = Shown::Nothing,
                }
            }
            Ok(PropertiesMessage::Clear) => {
                self.shown = Shown::Nothing;
                self.live = false;
            }
            Ok(PropertiesMessage::Error { message }) => {
                if let Shown::Settings(view, _) = &mut self.shown {
                    view.refused();
                }
                self.error = Some(message);
            }
            Ok(PropertiesMessage::Bytes { path, mtime, data, error }) => self.previews.receive(path, mtime, data, error),
            Ok(PropertiesMessage::Unknown) => {}
            Err(err) => self.error = Some(format!("couldn't read a message: {err}")),
        }
    }

    pub fn take_outgoing(&mut self) -> Vec<String> {
        for command in self.preview.take_commands() {
            self.post(&PropertiesRequest::Preview { command });
        }
        std::mem::take(&mut self.outgoing)
    }

    /// Where a dragged file can drop (an entity's asset fields).
    pub fn drop_zones(&self) -> Vec<(egui::Rect, String)> {
        match &self.shown {
            Shown::Entity(view, _) => view.drop_zones().to_vec(),
            _ => Vec::new(),
        }
    }

    pub fn set_drag_hover(&mut self, pos: Option<egui::Pos2>) {
        if let Shown::Entity(view, _) = &mut self.shown {
            view.set_drag_hover(pos);
        }
    }

    fn post(&mut self, request: &PropertiesRequest) {
        match serde_json::to_string(request) {
            Ok(json) => self.outgoing.push(json),
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    fn post_history(&mut self, request: HistoryRequest) {
        if let Ok(json) = serde_json::to_string(&request) {
            self.outgoing.push(json);
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        self.preview.begin_update();
        self.previews.decode_one(ui.ctx());
        match history::shortcuts(ui.ctx()) {
            (true, _) => self.post_history(HistoryRequest::Undo),
            (_, true) => self.post_history(HistoryRequest::Redo),
            _ => {}
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(err) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
            let (mut jump, mut open_type, mut reads, mut start_again) = (None, None, Vec::new(), false);
            let mut open = None;
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match &mut self.shown {
                Shown::Nothing => {
                    ui.weak("Select a file or folder in an okami content browser, a block in a compute graph, or an entity in a scene.");
                }
                Shown::Block(view) => {
                    if let Some(form) = &mut self.tileset {
                        // A brush set has no preview: its tiles are it.
                        if let Some(path) = form.texture().map(str::to_owned)
                            && self.previews.request_once(&path)
                        {
                            reads.push(path);
                        }
                        form.ui(ui, &self.previews);
                        ui.add_space(8.0);
                    } else if self.live {
                        // No title: the inspector's header says what's shown.
                        // As wide as the tab, up to a size that leaves room for the details.
                        self.preview.set_side(ui.available_width().min(PREVIEW_SIDE));
                        start_again = self.preview.ui(ui, PREVIEW_SIDE);
                        ui.add_space(8.0);
                    }
                    // A tileset's tiles stand alone until a block is selected.
                    if self.tileset.is_none() || view.selected().is_some() {
                        view.show_details(ui);
                    }
                    jump = view.take_jump();
                    open_type = view.take_open_type();
                }
                Shown::Content(..) => self.content(ui),
                Shown::Machine(form) => form.ui(ui),
                Shown::Behaviour(form) => form.ui(ui),
                Shown::Settings(view, _) => {
                    let mut assets =
                        AssetsAt { listing: self.assets.as_ref(), previews: &mut self.previews, reads: Vec::new(), open: None };
                    view.ui(ui, &mut assets);
                    (reads, open) = (assets.reads, assets.open);
                }
                Shown::Entity(view, _) => {
                    let mut assets =
                        AssetsAt { listing: self.assets.as_ref(), previews: &mut self.previews, reads: Vec::new(), open: None };
                    view.ui(ui, &mut assets);
                    (reads, open) = (assets.reads, assets.open);
                }
            });
            if let Some(path) = open {
                self.post(&PropertiesRequest::Open { path });
            }
            for path in reads {
                self.post(&PropertiesRequest::Read { path });
            }
            if let Shown::Entity(view, source) = &mut self.shown
                && let Some((entity, changes)) = view.take_changes()
            {
                let source = source.clone();
                for change in changes {
                    self.post(&PropertiesRequest::EntityChange { entity, change, source: source.clone() });
                }
            }
            if let Shown::Entity(view, source) = &mut self.shown
                && let Some(behaviour) = view.take_open()
            {
                let source = source.clone();
                self.post(&match behaviour {
                    OpenBehaviour::Rust(name) => PropertiesRequest::OpenType { name },
                    OpenBehaviour::Graph(name) => PropertiesRequest::OpenBehaviour { name, source },
                });
            }
            if let Shown::Machine(form) = &mut self.shown {
                for edit in form.take_edits() {
                    self.post(&PropertiesRequest::MachineEdit { edit });
                }
            }
            if let Some(form) = &mut self.tileset {
                for edit in form.take_edits() {
                    self.post(&PropertiesRequest::TileEdit { edit });
                }
            }
            if let Shown::Behaviour(form) = &mut self.shown {
                for edit in form.take_edits() {
                    self.post(&PropertiesRequest::BehaviourEdit { edit });
                }
            }
            if let Shown::Settings(view, source) = &mut self.shown {
                let source = source.clone();
                for ConfigEdit { base, text } in view.take_edits() {
                    self.error = None; // the last one's; this one says its own
                    self.post(&PropertiesRequest::SettingsEdit { base, text, source: source.clone() });
                }
            }
            if let Some(block) = jump {
                self.post(&PropertiesRequest::Select { block });
            }
            if let Some(name) = open_type {
                self.post(&PropertiesRequest::OpenType { name });
            }
            if start_again {
                self.preview.turn_on();
                self.post(&PropertiesRequest::PreviewStart);
            }
        });
    }

    fn content(&mut self, ui: &mut Ui) {
        let Shown::Content(model, source) = &self.shown else { return };
        let (model, source) = (model.clone(), source.clone());
        if !model.sections.is_empty() {
            ui.weak(format!("Click {} to modify a value.", icons::EDIT));
            ui.add_space(4.0);
        }
        if let Some(preview) = &model.preview {
            if self.previews.request(&preview.path, preview.mtime) {
                self.post(&PropertiesRequest::Read { path: preview.path.clone() });
            }
            match self.previews.get(&preview.path) {
                Some(Preview::Image { texture, size }) => {
                    let fit = vec2(size[0] as f32, size[1] as f32);
                    let scale = (ui.available_width() / fit.x).min(200.0 / fit.y).min(1.0);
                    let id = texture.id();
                    ui.vertical_centered(|ui| ui.image((id, fit * scale)));
                }
                Some(Preview::Font { family }) => {
                    let family = family.clone();
                    ui.label(RichText::new("Aa Bb Cc 123").font(FontId::new(32.0, family.clone())));
                    ui.label(RichText::new("The quick brown fox jumps over the lazy dog ♯♭").font(FontId::new(15.0, family)));
                }
                Some(Preview::Failed(err)) => {
                    ui.colored_label(ui.visuals().warn_fg_color, format!("{} No preview: {err}", icons::WARNING));
                }
                _ => {}
            }
            ui.add_space(4.0);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&model.title).heading());
            if let Some(path) = &model.open
                && ui.add(egui::Button::new(icons::LINK_EXTERNAL.to_string()).frame(false)).on_hover_text("Open the file (as double-clicking its tile does)").clicked()
            {
                self.post(&PropertiesRequest::Open { path: path.clone() });
            }
        });
        if !model.facts.is_empty() {
            ui.weak(model.facts.join(" · "));
        }
        ui.separator();
        if let Some(notice) = &model.notice {
            if notice.busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak(&notice.text);
                });
            } else if notice.error {
                ui.colored_label(ui.visuals().error_fg_color, &notice.text);
                if ui.button(format!("{} Try again", icons::REFRESH)).clicked() {
                    self.post(&PropertiesRequest::Describe);
                }
            } else {
                ui.weak(&notice.text);
            }
        }
        for section in &model.sections {
            match &section.heading {
                Some(heading) => {
                    egui::CollapsingHeader::new(RichText::new(heading).strong())
                        .id_salt(("section", &section.kind))
                        .default_open(true)
                        .show(ui, |ui| self.section(ui, section, &source));
                }
                None => self.section(ui, section, &source),
            }
        }
    }

    fn section(&mut self, ui: &mut Ui, section: &Section, source: &str) {
        for warning in &section.warnings {
            ui.colored_label(ui.visuals().warn_fg_color, format!("{} {warning}", icons::WARNING));
        }
        if let Some(err) = &section.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
            return;
        }
        let rows: Vec<_> = section.rows.iter().map(|r| r.property()).collect();
        for change in PropertyInspector::new((&section.kind, &section.file)).show(ui, &rows) {
            let change = InspectChange::new(section, &change);
            self.post(&PropertiesRequest::InspectChange { change, source: source.to_owned() });
        }
        if !section.unknown.is_empty() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("{} Unknown settings in the file (the build will fail): {}", icons::WARNING, section.unknown.join(", ")),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = r#"{"type":"inspect","source":"b1","model":{"title":"logo.png","facts":["texture"],
        "preview":{"path":"ui/logo.png","mtime":1.0},
        "sections":[{"kind":"texture","target":"ui/logo.png","file":"ui/logo.png.toml",
          "rows":[{"schema":{"name":"mips","default":true,"editor":"bool"},"inherited":false,"inherited_from":"ui/textures.toml"}]}]}}"#;

    fn frame(ctx: &egui::Context, app: &mut PropertiesApp) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui));
        out.textures_delta.clear();
    }

    #[test]
    fn shows_content_and_asks_for_the_preview_once() {
        let ctx = egui::Context::default();
        let mut app = PropertiesApp::new();
        frame(&ctx, &mut app);
        app.receive(MODEL);
        frame(&ctx, &mut app);
        frame(&ctx, &mut app);
        assert_eq!(app.take_outgoing(), [r#"{"type":"read","path":"ui/logo.png"}"#]);
        app.receive(r#"{"type":"clear"}"#);
        frame(&ctx, &mut app);
        assert!(matches!(app.shown, Shown::Nothing));
    }

    /// A project's live settings: shown, the same project's again kept.
    #[test]
    fn shows_a_projects_settings() {
        let ctx = egui::Context::default();
        let mut app = PropertiesApp::new();
        let message = r#"{"type":"settings","title":"lights","source":"/p","text":"[modules.render.shadows]\ncascades = 2\n",
            "sections":[{"module":"render","path":["shadows"],"title":"Shadows",
              "properties":[{"name":"cascades","default":4,"editor":"int","min":1,"max":4}]}]}"#;
        app.receive(message);
        frame(&ctx, &mut app);
        assert!(app.error.is_none(), "{:?}", app.error);
        assert!(matches!(&app.shown, Shown::Settings(_, source) if source == "/p"));
        assert!(app.take_outgoing().is_empty(), "nothing edited");
    }

    /// Undo/Redo ask the extension; its old history labels are ignored.
    #[test]
    fn undo_asks_the_extension() {
        let ctx = egui::Context::default();
        let mut app = PropertiesApp::new();
        app.receive(MODEL);
        app.receive(r#"{"type":"history","undo":"renaming logo.png"}"#);
        assert!(app.error.is_none());
        app.post_history(HistoryRequest::Undo);
        let out = app.take_outgoing();
        assert_eq!(out, [r#"{"type":"undo"}"#]);
        frame(&ctx, &mut app);
    }

    #[test]
    fn a_material_inspectors_preview_shows_the_selected_node() {
        let ctx = egui::Context::default();
        let mut app = PropertiesApp::new();
        let block = |more: &str| {
            format!(
                r#"{{"type":"block","block":"g",{more}"engine":{{"revision":3,"mail_links":[],"workstreams":[
                {{"id":0,"label":"compile","realtime":false,"root":"r","links":[],"mail_links":[],"blocks":[
                  {{"id":"r","label":"","path":"","type_name":"x::Root","parent":null,"children":["g"],"order":0,"interfaces":[]}},
                  {{"id":"g","label":"base","path":"base","type_name":"x::Op","parent":"r","children":[],"order":1,"interfaces":[]}}]}}]}}}}"#
            )
        };
        // An inspector, nothing selected: its preview, the whole material.
        app.receive(&block(r#""live":true,"#));
        assert!(app.live && app.preview.is_on(), "waiting for its frames");
        assert_eq!(app.preview.shown(), &Showing::All);
        // A frame: shown, then acknowledged (the process draws the next).
        let image = image::RgbImage::from_pixel(8, 8, image::Rgb([200, 40, 40]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .unwrap();
        use base64::Engine as _;
        let jpeg = base64::engine::general_purpose::STANDARD.encode(bytes);
        app.receive(r#"{"type":"preview","event":{"type":"loaded","domain":"mesh"}}"#);
        app.receive(&format!(r#"{{"type":"preview","event":{{"type":"frame","width":8,"height":8,"jpeg":"{jpeg}"}}}}"#));
        frame(&ctx, &mut app);
        assert_eq!(app.take_outgoing(), [r#"{"type":"preview","command":{"type":"frame"}}"#]);
        // A node selected: shown instead; deselected: the whole again.
        app.receive(&block(r#""live":true,"preview":{"node":"base"},"#));
        assert_eq!(app.take_outgoing(), [r#"{"type":"preview","command":{"type":"show","node":"base"}}"#]);
        app.receive(&block(r#""live":true,"#));
        assert_eq!(app.take_outgoing(), [r#"{"type":"preview","command":{"type":"show"}}"#]);
        // A compute graph's block: no preview.
        app.receive(&block(""));
        assert!(!app.live);
        frame(&ctx, &mut app);
        assert!(app.take_outgoing().is_empty());
    }

    #[test]
    fn shows_a_blocks_details() {
        let ctx = egui::Context::default();
        let mut app = PropertiesApp::new();
        let snapshot = r#"{"type":"block","block":"g","engine":{"revision":3,"mail_links":[],"workstreams":[
            {"id":0,"label":"audio","realtime":true,"root":"r","links":[],"mail_links":[],"blocks":[
              {"id":"r","label":"","path":"","type_name":"x::Root","parent":null,"children":["g"],"order":0,"interfaces":[]},
              {"id":"g","label":"gain","path":"gain","type_name":"x::Gain","parent":"r","children":[],"order":1,"interfaces":[]}]}]}}"#;
        app.receive(snapshot);
        frame(&ctx, &mut app);
        let Shown::Block(view) = &app.shown else { panic!("not showing a block") };
        assert_eq!(view.selected(), Some("g"));
        app.receive("{");
        assert!(app.error.is_some());
    }

    /// Clicking a link's other end (its bold box) goes to that block: the
    /// details show it, and the graph this view follows is asked to select it.
    #[test]
    fn clicking_a_links_other_end_selects_its_block() {
        let ctx = egui::Context::default();
        let mut app = PropertiesApp::new();
        let iface = |id: &str, label: &str, path: &str, kind: &str| {
            format!(r#"{{"id":"{id}","label":"{label}","path":"{path}","kind":"{kind}","type_name":"f32","merge":"single","exposed":true,"knob":false}}"#)
        };
        let snapshot = format!(
            r#"{{"type":"block","block":"g","engine":{{"revision":3,"mail_links":[],"workstreams":[
            {{"id":0,"label":"audio","realtime":true,"root":"r","links":[{{"from":"o.out","to":"g.in"}}],"mail_links":[],"blocks":[
              {{"id":"r","label":"","path":"","type_name":"x::Root","parent":null,"children":["o","g"],"order":0,"interfaces":[]}},
              {{"id":"o","label":"osc","path":"osc","type_name":"x::Osc","parent":"r","children":[],"order":1,"interfaces":[{}]}},
              {{"id":"g","label":"gain","path":"gain","type_name":"x::Gain","parent":"r","children":[],"order":2,"interfaces":[{}]}}]}}]}}}}"#,
            iface("o.out", "out", "osc/out", "out"),
            iface("g.in", "in", "gain/in", "in"),
        );
        app.receive(&snapshot);

        // Where the other end's bold box ("out", under gain's input) is drawn.
        let run = |app: &mut PropertiesApp, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| app.ui(ui));
            out.textures_delta.clear();
            out.shapes
        };
        let shapes = run(&mut app, Vec::new());
        let target = shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "out" => Some(text.visual_bounding_rect().center()),
                _ => None,
            })
            .expect("the link's other end is shown");

        let press = |pressed| egui::Event::PointerButton {
            pos: target,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        run(&mut app, vec![egui::Event::PointerMoved(target), press(true)]);
        run(&mut app, vec![press(false)]);

        assert_eq!(app.take_outgoing(), [r#"{"type":"select","block":"o"}"#]);
        let Shown::Block(view) = &app.shown else { panic!("not showing a block") };
        assert_eq!(view.selected(), Some("o"));
    }

    /// An interface whose type is opened shows its links first, then the
    /// type's fields: the links' arrow never runs through the fields.
    #[test]
    fn links_come_before_an_opened_type() {
        let ctx = egui::Context::default();
        let mut app = PropertiesApp::new();
        let snapshot = r#"{"type":"block","block":"o","engine":{"revision":3,"mail_links":[],"workstreams":[
            {"id":0,"label":"audio","realtime":true,"root":"r","links":[{"from":"o.out","to":"g.in"}],"mail_links":[],"blocks":[
              {"id":"r","label":"","path":"","type_name":"x::Root","parent":null,"children":["o","g"],"order":0,"interfaces":[]},
              {"id":"o","label":"osc","path":"osc","type_name":"x::Osc","parent":"r","children":[],"order":1,"interfaces":[
                {"id":"o.out","label":"out","path":"osc/out","kind":"out","type_name":"x::Note","merge":"single","exposed":true,"knob":false,
                 "schema":{"name":"Note","kind":"struct","fields":[{"name":"pitch","type":{"name":"u8","kind":"value"}}]}}]},
              {"id":"g","label":"gain","path":"gain","type_name":"x::Gain","parent":"r","children":[],"order":2,"interfaces":[
                {"id":"g.in","label":"level","path":"gain/level","kind":"in","type_name":"x::Note","merge":"single","exposed":true,"knob":false}]}]}]}}"#;
        app.receive(snapshot);
        let run = |app: &mut PropertiesApp, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| app.ui(ui));
            out.textures_delta.clear();
            out.shapes
        };
        // Where a text is laid out (its middle).
        let find = |shapes: &[egui::epaint::ClippedShape], wanted: &dyn Fn(&str) -> bool| {
            shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if wanted(text.galley.text()) => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
        };

        // Open the output's type by clicking its line.
        let shapes = run(&mut app, Vec::new());
        let line = find(&shapes, &|t| t.ends_with(" out")).expect("the output's line");
        assert!(find(&shapes, &|t| t.starts_with("pitch")).is_none(), "starts closed");
        let press = |pressed| egui::Event::PointerButton {
            pos: line,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        run(&mut app, vec![egui::Event::PointerMoved(line), press(true)]);
        run(&mut app, vec![press(false)]);
        let mut shapes = Vec::new();
        for _ in 0..30 {
            shapes = run(&mut app, Vec::new()); // let the opening animation finish
        }

        let link = find(&shapes, &|t| t == "level").expect("the link's other end");
        let field = find(&shapes, &|t| t.starts_with("pitch")).expect("the opened type's field");
        assert!(link.y < field.y, "the link ({link:?}) should come before the fields ({field:?})");

        // Clicking the type's name asks the extension to open its source.
        app.take_outgoing();
        let name = find(&shapes, &|t| t == "Note").expect("the output's type");
        let press = |pressed| egui::Event::PointerButton {
            pos: name,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        run(&mut app, vec![egui::Event::PointerMoved(name), press(true)]);
        run(&mut app, vec![press(false)]);
        assert_eq!(app.take_outgoing(), [r#"{"type":"open_type","name":"x::Note"}"#]);
    }

    /// The open button of a behaviour in Rust asks for its code, a graph's for the
    /// Behaviours tab.
    #[test]
    fn an_entitys_behaviours_open() {
        let ctx = egui::Context::default();
        let mut app = PropertiesApp::new();
        app.receive(
            r#"{"type":"entity","source":"scene:a","model":{"entity":0,
                "components":[{"name":"Card","fields":[]},{"name":"Behaviour","fields":[]}],
                "rust_behaviours":[{"name":"Card","type_name":"menu::cards::Card"}],
                "behaviours":[{"name":"glow"}],"runs":[{"graph":"glow"},{"graph":"gone"}]}}"#,
        );
        let run = |app: &mut PropertiesApp, events: Vec<egui::Event>| {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(420.0, 600.0)));
            let mut output = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| app.ui(ui));
            output.textures_delta.clear();
            let buttons = output.shapes.iter().filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == icons::LINK_EXTERNAL.to_string() => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            });
            buttons.collect::<Vec<_>>()
        };
        let mut buttons = Vec::new();
        for _ in 0..30 {
            buttons = run(&mut app, Vec::new()); // the sections' opening
        }
        assert_eq!(buttons.len(), 2, "the scene has no `gone`");
        buttons.sort_by(|a, b| a.y.total_cmp(&b.y));
        app.take_outgoing();
        let asked = [
            r#"{"type":"open_type","name":"menu::cards::Card"}"#,
            r#"{"type":"open_behaviour","name":"glow","source":"scene:a"}"#,
        ];
        for (pos, asked) in buttons.into_iter().zip(asked) {
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            run(&mut app, vec![egui::Event::PointerMoved(pos), press(true)]);
            run(&mut app, vec![press(false)]);
            assert_eq!(app.take_outgoing(), [asked]);
        }
    }

    #[test]
    fn a_selected_tileset_shows_its_tiles_over_its_picture() {
        let ctx = egui::Context::default();
        let mut app = PropertiesApp::new();
        let block = r#"{"type":"block","block":null,"live":false,"engine":{"revision":1,"mail_links":[],"workstreams":[]},
            "tileset":{"node":"sheet","texture":"icons/platformer.png","columns":4,"rows":2,
                       "tiles":{"0":{"name":"ground","type":"collider","properties":{}}},
                       "types":[{"name":"collider","grid":"pixels","properties":{"layers":1}}]}}"#;
        app.receive(block);
        assert!(app.tileset.is_some(), "{:?}", app.error);
        frame(&ctx, &mut app);
        assert_eq!(app.take_outgoing(), [r#"{"type":"read","path":"icons/platformer.png"}"#], "its picture, once");
        app.receive(block);
        frame(&ctx, &mut app);
        assert!(app.take_outgoing().is_empty());
        // The picture comes, with the file's time: kept, not asked again.
        let image = image::RgbaImage::from_pixel(8, 4, image::Rgba([200, 40, 40, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD.encode(bytes);
        app.receive(&format!(r#"{{"type":"bytes","path":"icons/platformer.png","mtime":1734567890123.5,"data":"{png}"}}"#));
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        assert!(app.take_outgoing().is_empty(), "asked for once");
        assert!(matches!(app.previews.get("icons/platformer.png"), Some(Preview::Image { .. })), "shown");
        // Another node: no tiles.
        app.receive(r#"{"type":"block","block":null,"engine":{"revision":1,"mail_links":[],"workstreams":[]}}"#);
        assert!(app.tileset.is_none());
    }

}
