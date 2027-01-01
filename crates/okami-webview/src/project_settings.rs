//! A project's settings in the Properties view, a page for each of its files:
//! **Project Settings** (`config/engine.toml`), **Renderer Settings**
//! (`config/render.toml`), **Audio Settings** (`config/audio.toml`:
//! [`audio_settings`](crate::audio_settings)), and any other module's
//! (`config/<kind>.toml`: what it described). A page is made from the file's
//! text, which the extension sends; an edit makes the file's new text here,
//! with `toml_edit` (its comments and layout kept), and posts it back for the
//! extension to write: one edit, one undo there.
//!
//! The settings that can change while the project runs (render's shadows, ...)
//! are described by the scene editor's helper (`SettingsSection`s: which file,
//! and where in it). The rest is read from the text alone: **Simulation** (the
//! sim module's `scene`, `server_tick_rate` and `max_players`, which a game
//! reads as it starts), **Collision Layers**, and **Render Layers**
//! ([`render_layers`](crate::render_layers)).
//!
//! A **profile** (`config/profiles/render/low.toml`, docs/design/profiles.md) is a page
//! too: the same settings, over the project's. Only what's set there is in its file.

use egui::{Align, Checkbox, Layout, RichText, Ui};
use okami_protocol::{content::{PropertySchema, PropertyValue}, scene::SettingsSection};
use okami_ui::{NumberLook, Property, PropertyChange, PropertyInspector, icons};
use serde::Deserialize;
use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

use crate::{
    assets::file_field,
    audio_settings::{self, AudioPage},
    entity::AssetsAt,
    render_layers::{self, MAX_RENDER_LAYERS, RenderLayerChange, RenderLayers},
    settings_ui::{self, Dragged, Form, Hovered},
};

/// The engine's `server_tick_rate`, for a project that says none.
const SERVER_TICK_RATE: f64 = 60.0;
/// Its `max_players`, and how many that may be.
const MAX_PLAYERS: i64 = 4;
const PLAYER_LIMITS: std::ops::RangeInclusive<i64> = 1..=32;
/// How tall a file's field is.
const FILE_FIELD: f32 = 40.0;
/// The most collision layers a project can have.
const MAX_COLLISION_LAYERS: usize = 32;

/// When an edit counts, for the pages' headers: a few words, and the whole of it.
const ON_RESTART: (&str, &str) = ("On restart", "Used the next time the game starts.");
const RENDER_WHEN: (&str, &str) = ("On restart", "Shown at once in the scene editor; a running game gets them when restarted.");
/// What a profile's page is.
const PROFILE_INFO: &str = "What this profile changes of the project's settings. `[profiles]` in config/engine.toml says which one the game starts with. Click a pencil to set a value here.";
const RENDER_PROFILE_INFO: &str = "What this profile changes of the project's settings, for the scenes that ask for it: with a RenderProfile component, on any entity. Click a pencil to set a value here.";

/// The files with a page (okami-engine's names for them).
pub(crate) const ENGINE_CONFIG: &str = "config/engine.toml";
const RENDER_CONFIG: &str = "config/render.toml";
const AUDIO_CONFIG: &str = "config/audio.toml";

/// An edit of a settings file: its text before, and after. Written only
/// while the file is still `base`, so an old copy never overwrites changes
/// made elsewhere (the extension's fileEdits.js).
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigEdit {
    pub base: String,
    pub text: String,
}

/// Which page it is, and what's known of what's in it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SettingsPage {
    /// What the view is headed with (the project's name).
    pub title: String,
    /// `Renderer Settings`.
    #[serde(default)]
    pub page: String,
    /// The file: `config/engine.toml`.
    #[serde(default = "engine_config")]
    pub file: String,
    /// What's been described, of any file.
    #[serde(default)]
    pub sections: Vec<SettingsSection>,
    /// It's a profile's, over these settings.
    #[serde(default)]
    pub profile: Option<ProfileOf>,
    /// Shown while there are no sections: they're being read, or why not.
    #[serde(default)]
    pub note: Option<String>,
}

/// What a profile's page is of.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ProfileOf {
    /// The profile's.
    pub name: String,
    /// The project's settings it goes over: `config/render.toml`, and its text.
    pub file: String,
    pub text: String,
}

/// A page's file when it says none.
fn engine_config() -> String {
    ENGINE_CONFIG.to_owned()
}

impl SettingsPage {
    /// The settings' own file: a profile's is the one it goes over.
    fn settings_file(&self) -> &str {
        self.profile.as_ref().map_or(&self.file, |of| &of.file)
    }
}

/// The project's live settings, as Properties shows them.
pub struct SettingsView {
    /// (Its sections are those of its file.)
    page: SettingsPage,
    /// For a profile: the settings it goes over.
    base: Option<DocumentMut>,
    /// The file as it is now.
    text: String,
    /// It doesn't read: shown, nothing editable.
    error: Option<String>,
    doc: DocumentMut,
    /// Made since last taken.
    edits: Vec<ConfigEdit>,
    /// What edits made the file, not heard back yet, oldest first.
    sent: Vec<String>,
    /// A collision layer's name being typed, to add.
    new_layer: String,
    /// A render layer's, likewise.
    new_render_layer: String,
    dragged: Dragged,
    audio: AudioPage,
}

impl SettingsView {
    pub fn new(page: SettingsPage, text: String) -> Self {
        let mut view = Self {
            page: SettingsPage::default(),
            base: None,
            text: String::new(),
            error: None,
            doc: DocumentMut::new(),
            edits: Vec::new(),
            sent: Vec::new(),
            new_layer: String::new(),
            new_render_layer: String::new(),
            dragged: Dragged::default(),
            audio: AudioPage::default(),
        };
        view.set_page(page);
        view.set_text(text);
        view
    }

    /// The same project's settings again (the file changed, or the schema
    /// came): what's typed in a field stays, being the inspector's.
    pub fn set(&mut self, page: SettingsPage, text: String) {
        self.set_page(page);
        // An edit made here, heard back while later ones (a drag's) are
        // still on their way: those stay, or the next would be made from an
        // old text, and refused.
        if text != self.text
            && let Some(heard) = self.sent.iter().position(|sent| *sent == text)
        {
            self.sent.drain(..=heard);
            return;
        }
        self.sent.clear();
        self.set_text(text);
    }

    /// An edit wasn't written: the file as it is comes next, and is taken.
    pub fn refused(&mut self) {
        self.sent.clear();
    }

    fn set_page(&mut self, mut page: SettingsPage) {
        let file = page.settings_file().to_owned();
        page.sections.retain(|s| s.file == file);
        // (One that doesn't read, half typed: the last that did.)
        self.base = page.profile.as_ref().map(|of| of.text.parse().ok().or(self.base.take()).unwrap_or_default());
        self.page = page;
    }

    fn set_text(&mut self, text: String) {
        match text.parse::<DocumentMut>() {
            Ok(doc) => {
                self.doc = doc;
                self.error = None;
            }
            Err(err) => self.error = Some(format!("{} doesn't read: {err}", self.page.file)),
        }
        self.text = text;
    }

    pub fn take_edits(&mut self) -> Vec<ConfigEdit> {
        std::mem::take(&mut self.edits)
    }

    pub fn ui(&mut self, ui: &mut Ui, assets: &mut AssetsAt<'_>) {
        let page = match (self.page.page.as_str(), self.page.settings_file()) {
            ("", RENDER_CONFIG) => "Renderer Settings",
            ("", AUDIO_CONFIG) => "Audio Settings",
            ("", _) => "Project Settings",
            (page, _) => page,
        };
        let SettingsPage { title, file, profile, .. } = &self.page;
        let (icon, when, info) = match self.page.settings_file() {
            ENGINE_CONFIG => ("settings-gear", ON_RESTART, PROFILE_INFO),
            RENDER_CONFIG => ("device-camera", RENDER_WHEN, RENDER_PROFILE_INFO),
            AUDIO_CONFIG => ("unmute", audio_settings::WHEN, audio_settings::PROFILE_INFO),
            _ => ("settings", ON_RESTART, PROFILE_INFO),
        };
        let about = match profile {
            Some(_) => format!("{title} · profile of {page} · {file}"),
            None => format!("{title} · {file}"),
        };
        settings_ui::header(ui, &settings_ui::Header {
            icon: icons::by_name(icon),
            title: profile.as_ref().map_or(page, |of| &of.name),
            about,
            info: profile.is_some().then_some(info),
            when: Some(when),
        });
        ui.add_space(4.0);
        if let Some(err) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
            return;
        }
        match self.page.settings_file() {
            RENDER_CONFIG => {
                // Read from the text: shown whether the helper has said the rest yet.
                // (Which there are, and their passes, is the project's alone.)
                if self.base.is_none() {
                    self.render_layers_ui(ui);
                }
                self.sections_ui(ui);
            }
            AUDIO_CONFIG => {
                if let Some(text) = self.audio.ui(ui, &self.doc, self.base.as_ref()) {
                    self.edited(text);
                }
            }
            ENGINE_CONFIG => {
                self.simulation_ui(ui, assets);
                self.collision_layers_ui(ui);
            }
            _ => self.sections_ui(ui),
        }
    }

    /// The settings the module described.
    fn sections_ui(&mut self, ui: &mut Ui) {
        if self.page.sections.is_empty() {
            let none = "Nothing in this file has been described (`Registry::configure`, where the module is registered): edit the file itself.";
            ui.weak(self.page.note.as_deref().unwrap_or(none));
            return;
        }
        let form = Form::new(ui);
        let mut changes = Vec::new();
        // (How corrections are eased is the project's alone: okami-visual's `RenderOptions`.)
        let renderers = self.page.settings_file() == RENDER_CONFIG;
        let projects_alone = |section: &SettingsSection| renderers && self.base.is_some() && section.path == ["corrections"];
        for (i, section) in self.page.sections.iter().enumerate().filter(|(_, s)| !projects_alone(s)) {
            settings_ui::section(ui, &section.title, None, |_| {});
            let table_name = format!("[{}]", section.path.join("."));
            let rows: Vec<Property<'_>> = section
                .properties
                .iter()
                .map(|schema| {
                    let (inherited, from) = match self.base.as_ref().and_then(|base| value_in(base, section, schema)) {
                        Some(value) => (value, "the project's settings"),
                        None => (schema.default.clone(), "the default"),
                    };
                    Property { schema, inherited, inherited_from: from.to_owned(), own: value_in(&self.doc, section, schema) }
                })
                .collect();
            let inspector = PropertyInspector::new(("settings", &table_name)).label_width(form.names(ui));
            changes.extend(inspector.show(ui, &rows).into_iter().map(|change| (i, change)));
        }
        for (i, change) in changes {
            let section = self.page.sections[i].clone();
            self.apply(&section, &change);
        }
    }

    /// How the game runs (`[modules.<sim>]`): the scene it starts with, and
    /// how fast its servers tick.
    fn simulation_ui(&mut self, ui: &mut Ui, assets: &mut AssetsAt<'_>) {
        let sim = Simulation::read(&self.doc);
        let mut change = None;
        let form = Form::new(ui);
        settings_ui::section(ui, "Simulation", None, |_| {});
        let row = Hovered::tall(ui, "default scene", FILE_FIELD);
        let mut cleared = false;
        let label = |ui: &mut Ui| {
            settings_ui::name(ui, "Default scene", "The scene the game starts with (`scene`). ▶ in the scene editor plays the scene that's open.", false);
            if !sim.scene.is_empty() {
                // (Not by the field: its right edge is the other controls'.)
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| cleared = row.remove(ui, "Start with no scene"));
            }
        };
        form.row(ui, 0.0, label, |ui| match assets.listing {
            Some(listing) => {
                let shown = file_field(ui, &sim.scene, "scene", listing, assets.previews, &mut assets.reads);
                assets.open = assets.open.take().or(shown.open);
                if let Some(scene) = shown.chosen {
                    change = Some(PropertyChange::Set { name: "scene".into(), value: PropertyValue::Text(scene) });
                }
            }
            // Its content folder isn't listed yet.
            None => {
                ui.monospace(if sim.scene.is_empty() { "None" } else { &sim.scene });
            }
        });
        if cleared {
            change = Some(PropertyChange::Reset { name: "scene".into() });
        }
        ui.add_space(4.0);
        let tip = "Ticks a second in multiplayer, unless a server says another (`server_tick_rate`). Played alone, the game steps once per frame drawn instead: less lag.";
        let rate = sim.server_tick_rate.unwrap_or(SERVER_TICK_RATE);
        let look = NumberLook { ratios: true, digits: 2, unit: " Hz" };
        let label = |ui: &mut Ui| settings_ui::name(ui, "Server tick rate", tip, false);
        if let Some(value) = form.row(ui, 0.0, label, |ui| self.dragged.number(ui, "rate", rate, 1.0..=1000.0, look)) {
            change = Some(PropertyChange::Set { name: "server_tick_rate".into(), value: PropertyValue::Float(value) });
        }
        ui.add_space(4.0);
        let tip = "How many can play together, whoever hosts too (`max_players`). Another who asks to join is told that it's full.";
        let limit = sim.max_players.unwrap_or(MAX_PLAYERS) as f64;
        let range = *PLAYER_LIMITS.start() as f64..=*PLAYER_LIMITS.end() as f64;
        let look = NumberLook { ratios: false, digits: 0, unit: "" };
        let label = |ui: &mut Ui| settings_ui::name(ui, "Maximum players", tip, false);
        if let Some(value) = form.row(ui, 0.0, label, |ui| self.dragged.number(ui, "players", limit, range, look)) {
            change = Some(PropertyChange::Set { name: "max_players".into(), value: PropertyValue::Int(value as i64) });
        }
        if let Some(change) = change {
            self.apply(&simulation(&self.doc), &change);
        }
    }

    /// The project's collision layers (`[modules.<sim>.collision_layers]`):
    /// which pairs hit, a triangle of checkboxes (a pair hits if either
    /// names the other), each layer removable, and one to add.
    fn collision_layers_ui(&mut self, ui: &mut Ui) {
        let matrix = LayerMatrix::read(&self.doc);
        let mut change = None;
        let form = Form::new(ui);
        let about = "Which layers hit which. A collider says which it's in (Collider and Collider2D's `layers`); one without a `mask` hits what its layers hit here.";
        settings_ui::section(ui, "Collision Layers", Some(about), |ui| {
            let problem = |name: &str| layer_name_problem(name, &matrix.names, MAX_COLLISION_LAYERS);
            if let Some(name) = settings_ui::add_named(ui, "Add a layer", "New layer", &mut self.new_layer, problem) {
                change = Some(LayerChange::Add(name));
            }
        });
        if matrix.names.is_empty() {
            ui.weak("No layers: every collider hits every other.");
        } else {
            // Columns from the last: each row's boxes end under its own name.
            let columns: Vec<(&str, &str)> = matrix.names.iter().rev().map(|name| (name.as_str(), "")).collect();
            settings_ui::card(ui, |ui| {
                settings_ui::Table::show(ui, "collision matrix", form, &columns, |ui, table| {
                    for (i, row) in matrix.names.iter().enumerate() {
                        let mut hit = None;
                        let mut removed = false;
                        let check = |ui: &mut Ui, column: usize| {
                            let j = matrix.names.len() - 1 - column;
                            if j < i {
                                return;
                            }
                            let column = &matrix.names[j];
                            let mut on = matrix.hits(row, column);
                            let tip = format!("`{row}` and `{column}` hit each other");
                            if ui.add(Checkbox::without_text(&mut on)).on_hover_text(tip).changed() {
                                hit = Some(LayerChange::Hit(row.clone(), column.clone(), on));
                            }
                        };
                        let tip = format!("Remove layer `{row}` (scene files naming it won't load until they don't)");
                        table.row(ui, row, |ui| settings_ui::name(ui, row, "", false), check, |ui, hovered| removed = hovered.remove(ui, &tip));
                        change = change.take().or(hit).or(removed.then(|| LayerChange::Remove(row.clone())));
                    }
                });
            });
        }
        if let Some(change) = change {
            let mut doc = self.doc.clone();
            edit_layers(&mut doc, &change);
            let text = doc.to_string();
            self.edited(text);
        }
    }

    /// The project's render layers (`layers`): which cast
    /// shadows, each but the first removable with its passes, and one to add,
    /// with passes that draw it over the others.
    fn render_layers_ui(&mut self, ui: &mut Ui) {
        let layers = RenderLayers::read(&self.doc);
        let mut change = None;
        let form = Form::new(ui);
        let about = "Each is drawn over those above it, whatever it's inside of (a weapon, a HUD). A `Layer` component puts an entity, and all under it, in one.\n\nWhat the passes do, and their order, is `passes` in config/render.toml. Close and reopen the project's scenes to see a layer added or removed.";
        settings_ui::section(ui, "Render Layers", Some(about), |ui| {
            let problem = |name: &str| layer_name_problem(name, &layers.names, MAX_RENDER_LAYERS);
            if let Some(name) = settings_ui::add_named(ui, "Add a layer, drawn over the others", "New layer", &mut self.new_render_layer, problem) {
                change = Some(RenderLayerChange::Add(name));
            }
        });
        let casts_tip = "Whether what's in it is in the shadow maps. Every layer gets shadows.";
        let after_tip = "Drawn after post-processing, in the screen's own colours: exposure and tone mapping don't touch it (a HUD). Its passes move past `post`.";
        let columns = [("Casts shadows", casts_tip), ("After post", after_tip)];
        settings_ui::card(ui, |ui| {
            settings_ui::Table::show(ui, "render layers", form, &columns, |ui, table| {
                for (i, name) in layers.names.iter().enumerate() {
                    let (mut checked, mut removed) = (None, false);
                    let label = |ui: &mut Ui| {
                        if !layers.drawn[i] {
                            let warning = RichText::new(icons::WARNING).color(ui.visuals().warn_fg_color);
                            ui.label(warning).on_hover_text("Not drawn: no pass in `passes` draws it");
                        }
                        settings_ui::name(ui, name, if i == 0 { "The first layer: what's in no other is in it" } else { "" }, false);
                    };
                    let check = |ui: &mut Ui, column: usize| {
                        if column == 0 {
                            let mut casts = layers.casts(name);
                            if ui.add(Checkbox::without_text(&mut casts)).on_hover_text(casts_tip).changed() {
                                checked = Some(RenderLayerChange::Casts(name.clone(), casts));
                            }
                        } else {
                            let mut after = layers.after_post[i];
                            let toggle = ui.add_enabled(i > 0 && layers.drawn[i], Checkbox::without_text(&mut after));
                            if toggle.on_hover_text(after_tip).on_disabled_hover_text(after_tip).changed() {
                                checked = Some(RenderLayerChange::AfterPost(name.clone(), after));
                            }
                        }
                    };
                    let tip = format!("Remove layer `{name}` and its passes (what's in it is drawn in the first)");
                    table.row(ui, name, label, check, |ui, hovered| removed = i > 0 && hovered.remove(ui, &tip));
                    change = change.take().or(checked).or(removed.then(|| RenderLayerChange::Remove(name.clone())));
                }
            });
        });
        if let Some(change) = change {
            let mut doc = self.doc.clone();
            render_layers::edit(&mut doc, &change);
            self.edited(doc.to_string());
        }
    }

    /// Writes `change` into the text, as one edit.
    fn apply(&mut self, section: &SettingsSection, change: &PropertyChange) {
        let mut doc = self.doc.clone();
        edit(&mut doc, section, change);
        self.edited(doc.to_string());
    }

    /// The file becomes `text`, if the extension finds it's still what it was here.
    fn edited(&mut self, text: String) {
        if text != self.text {
            let base = std::mem::replace(&mut self.text, text.clone());
            self.set_text(text.clone());
            self.sent.push(text.clone());
            self.edits.push(ConfigEdit { base, text });
        }
    }
}

/// The Simulation section's values, as the file has them.
#[derive(Debug, Default, PartialEq)]
struct Simulation {
    /// Empty: none.
    scene: String,
    /// `None`: the engine's.
    server_tick_rate: Option<f64>,
    max_players: Option<i64>,
}

impl Simulation {
    fn read(doc: &DocumentMut) -> Self {
        let Some(table) = section_table(doc, &simulation(doc)) else { return Self::default() };
        let number = |name: &str| table.get(name).and_then(|i| i.as_float().or_else(|| Some(i.as_integer()? as f64)));
        Self {
            scene: table.get("scene").and_then(Item::as_str).unwrap_or_default().to_owned(),
            server_tick_rate: number("server_tick_rate"),
            max_players: table.get("max_players").and_then(Item::as_integer),
        }
    }
}

/// The sim module's own table, as a section to edit.
fn simulation(doc: &DocumentMut) -> SettingsSection {
    SettingsSection { file: ENGINE_CONFIG.into(), path: vec!["modules".into(), sim_module(doc)], title: "Simulation".into(), properties: Vec::new() }
}

/// The collision matrix as the file has it.
#[derive(Debug, Default, PartialEq)]
struct LayerMatrix {
    /// In the file's order.
    names: Vec<String>,
    /// Each layer's `hits`.
    rows: Vec<Vec<String>>,
}

impl LayerMatrix {
    fn read(doc: &DocumentMut) -> Self {
        let Some(table) = layers_table(doc) else { return Self::default() };
        let mut matrix = Self::default();
        for (name, item) in table.iter() {
            let hits = item
                .get("hits")
                .and_then(Item::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            matrix.names.push(name.to_owned());
            matrix.rows.push(hits);
        }
        matrix
    }

    /// Whether `a` and `b` hit: either names the other.
    fn hits(&self, a: &str, b: &str) -> bool {
        let names = |x: &str, y: &str| self.names.iter().position(|n| n == x).is_some_and(|i| self.rows[i].iter().any(|h| h == y));
        names(a, b) || names(b, a)
    }
}

/// What the Collision Layers section changed.
#[derive(Debug, Clone, PartialEq)]
enum LayerChange {
    Add(String),
    Remove(String),
    /// The pair hits (`true`) or doesn't.
    Hit(String, String, bool),
}

/// Why `name` can't be a new layer, if it can't (as okami-sim reads them).
fn layer_name_problem(name: &str, names: &[String], most: usize) -> Option<String> {
    if name.is_empty() {
        Some("Type its name".into())
    } else if name == "all" || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Some("A layer is letters, digits, `_` and `-` (and not `all`)".into())
    } else if names.iter().any(|n| n == name) {
        Some(format!("There's a layer `{name}` already"))
    } else if names.len() >= most {
        Some(format!("A project has at most {most} layers"))
    } else {
        None
    }
}

/// The sim module's name in the config (`[modules.<name>]`): `sim`, unless
/// one says `kind = "sim"`.
fn sim_module(doc: &DocumentMut) -> String {
    let modules = doc.get("modules").and_then(Item::as_table);
    let named = modules.and_then(|m| {
        m.iter().find(|(_, item)| item.get("kind").and_then(Item::as_str) == Some("sim")).map(|(name, _)| name.to_owned())
    });
    named.unwrap_or_else(|| "sim".to_owned())
}

fn layers_table(doc: &DocumentMut) -> Option<&Table> {
    doc.get("modules")?.get(sim_module(doc))?.get("collision_layers")?.as_table()
}

/// `change` written into `[modules.<sim>.collision_layers]` (made if need
/// be): each layer `name = { hits = [...] }`.
fn edit_layers(doc: &mut DocumentMut, change: &LayerChange) {
    let module = sim_module(doc);
    let table = table_at(doc, &["modules", &module, "collision_layers"]);
    let hits_of = |table: &mut Table, name: &str| -> Vec<String> {
        table
            .get(name)
            .and_then(|i| i.get("hits"))
            .and_then(Item::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default()
    };
    let set_hits = |table: &mut Table, name: &str, hits: Vec<String>| {
        let mut row = toml_edit::InlineTable::new();
        if !hits.is_empty() {
            row.insert("hits", Value::Array(hits.iter().map(|h| Value::from(h.as_str())).collect()));
        }
        match table.get_mut(name).and_then(Item::as_value_mut) {
            Some(old) => {
                let decor = old.decor().clone();
                *old = Value::InlineTable(row);
                *old.decor_mut() = decor;
            }
            None => {
                table.insert(name, Item::Value(Value::InlineTable(row)));
            }
        }
    };
    match change {
        LayerChange::Add(name) => {
            if table.get(name).is_none() {
                set_hits(table, name, Vec::new());
            }
        }
        LayerChange::Remove(name) => {
            table.remove(name);
            let others: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
            for other in others {
                let hits = hits_of(table, &other);
                if hits.iter().any(|h| h == name) {
                    set_hits(table, &other, hits.into_iter().filter(|h| h != name).collect());
                }
            }
        }
        LayerChange::Hit(a, b, on) => {
            let (mut first, mut second) = (hits_of(table, a), hits_of(table, b));
            if *on {
                if !first.contains(b) && !second.contains(a) {
                    first.push(b.clone());
                    set_hits(table, a, first);
                }
            } else {
                if first.contains(b) {
                    set_hits(table, a, first.into_iter().filter(|h| h != b).collect());
                }
                if a != b && second.contains(a) {
                    second.retain(|h| h != a);
                    set_hits(table, b, second);
                }
            }
        }
    }
}

fn section_table<'a>(doc: &'a DocumentMut, section: &SettingsSection) -> Option<&'a dyn TableLike> {
    let mut table: &dyn TableLike = doc.as_table();
    for key in &section.path {
        table = table.get(key)?.as_table_like()?;
    }
    Some(table)
}

/// What `doc` sets `schema`'s property in `section` to, if it does.
fn value_in(doc: &DocumentMut, section: &SettingsSection, schema: &PropertySchema) -> Option<PropertyValue> {
    let value = read_value(section_table(doc, section)?.get(&schema.name)?)?;
    Some(like(&schema.default, value))
}

/// A TOML value as a property's (a whole number in a float's place is read
/// as one: `distance = 40`).
fn read_value(item: &Item) -> Option<PropertyValue> {
    match item.as_value()? {
        Value::Boolean(b) => Some(PropertyValue::Bool(*b.value())),
        Value::Integer(i) => Some(PropertyValue::Int(*i.value())),
        Value::Float(f) => Some(PropertyValue::Float(*f.value())),
        Value::String(s) => Some(PropertyValue::Text(s.value().clone())),
        _ => None,
    }
}

/// `value` as the type of `default`, where TOML wrote it otherwise (`40`
/// for a float): the inspector edits a property as its default's type.
fn like(default: &PropertyValue, value: PropertyValue) -> PropertyValue {
    match (default, value) {
        (PropertyValue::Float(_), PropertyValue::Int(i)) => PropertyValue::Float(i as f64),
        (_, value) => value,
    }
}

/// Sets (or, reset, removes) the change's key in the section's table,
/// making the tables on the way as headers of their own
/// (`[modules.sim]`, not `modules = { ... }`).
fn edit(doc: &mut DocumentMut, section: &SettingsSection, change: &PropertyChange) {
    let path = &section.path;
    match change {
        PropertyChange::Set { name, value } => {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            let table = table_at(doc, &path);
            let value = match value {
                PropertyValue::Bool(b) => Value::from(*b),
                PropertyValue::Int(i) => Value::from(*i),
                PropertyValue::Float(f) => Value::from(*f),
                PropertyValue::Text(s) => Value::from(s.as_str()),
            };
            match table.get_mut(name).and_then(Item::as_value_mut) {
                // Its comment and spacing stay.
                Some(old) => {
                    let decor = old.decor().clone();
                    *old = value;
                    *old.decor_mut() = decor;
                }
                None => {
                    table.insert(name, Item::Value(value));
                }
            }
        }
        PropertyChange::Reset { name } => {
            remove(doc.as_table_mut(), path, name);
        }
    }
}

/// The table at `path`, those on the way made if need be; its own header shown.
pub(crate) fn table_at<'a>(doc: &'a mut DocumentMut, path: &[&str]) -> &'a mut Table {
    let mut table = doc.as_table_mut();
    for key in path {
        let item = table.entry(key).or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        if !item.is_table() {
            // `shadows = { ... }` gets a header; a value where a table belongs
            // (`shadows = 3`) is replaced.
            *item = Item::Table(std::mem::take(item).into_table().unwrap_or_default());
        }
        table = item.as_table_mut().expect("made a table above");
    }
    // The last table holds values: shown as a header of its own.
    table.set_implicit(false);
    table
}

/// Removes `name` from the table at `path`, and then any table on the way
/// it leaves empty (an empty `[shadows]` isn't left
/// behind). Returns whether `table` itself is empty now.
pub(crate) fn remove(table: &mut dyn TableLike, path: &[String], name: &str) -> bool {
    match path.split_first() {
        None => {
            table.remove(name);
        }
        Some((key, rest)) => {
            let Some(inner) = table.get_mut(key).and_then(Item::as_table_like_mut) else { return false };
            if remove(inner, rest, name) {
                table.remove(key);
            }
        }
    }
    table.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_protocol::content::PropertyEditor;

    fn shadows() -> SettingsSection {
        let schema = |name: &str, default| PropertySchema {
            name: name.to_owned(),
            label: None,
            doc: String::new(),
            default,
            editor: PropertyEditor::Float { min: None, max: None },
        };
        SettingsSection {
            file: RENDER_CONFIG.to_owned(),
            path: vec!["shadows".to_owned()],
            title: "Shadows".to_owned(),
            properties: vec![schema("distance", PropertyValue::Float(30.0)), schema("cascades", PropertyValue::Int(4))],
        }
    }

    fn page() -> SettingsPage {
        SettingsPage { file: RENDER_CONFIG.into(), sections: vec![shadows()], ..SettingsPage::default() }
    }

    fn set(text: &str, name: &str, value: PropertyValue) -> String {
        let mut doc: DocumentMut = text.parse().unwrap();
        edit(&mut doc, &shadows(), &PropertyChange::Set { name: name.to_owned(), value });
        doc.to_string()
    }

    /// A drag's edits are heard back one by one while it goes on.
    #[test]
    fn hearing_an_older_edit_back_keeps_the_newer_ones() {
        let config = |distance: u32| format!("[shadows]\ndistance = {distance}\n");
        let mut view = SettingsView::new(page(), config(1));
        let drag = |view: &mut SettingsView, to: u32| {
            view.apply(&shadows(), &PropertyChange::Set { name: "distance".into(), value: PropertyValue::Int(to.into()) });
            view.take_edits().remove(0)
        };
        let hear = |view: &mut SettingsView, distance: u32| view.set(page(), config(distance));
        drag(&mut view, 2);
        drag(&mut view, 3);
        hear(&mut view, 2);
        assert_eq!(drag(&mut view, 4), ConfigEdit { base: config(3), text: config(4) });
        hear(&mut view, 4);
        // Undone, or changed elsewhere: taken.
        hear(&mut view, 3);
        assert_eq!(view.text, config(3));
        // Refused: the file as it is is taken, one of these edits or not.
        drag(&mut view, 5);
        drag(&mut view, 6);
        view.refused();
        hear(&mut view, 5);
        assert_eq!(view.text, config(5));
    }

    #[test]
    fn a_missing_table_is_made_under_the_others() {
        let text = "vsync = true\n";
        assert_eq!(
            set(text, "distance", PropertyValue::Float(40.0)),
            "vsync = true\n\n[shadows]\ndistance = 40.0\n"
        );
        // No render table at all: only the one that holds values is shown.
        assert_eq!(set("[engine]\n", "cascades", PropertyValue::Int(2)), "[engine]\n\n[shadows]\ncascades = 2\n");
    }

    #[test]
    fn a_value_is_replaced_in_place_and_its_comment_kept() {
        let text = "[shadows]\ndistance = 30.0 # how far\ncascades = 4\n";
        assert_eq!(
            set(text, "distance", PropertyValue::Float(12.5)),
            "[shadows]\ndistance = 12.5 # how far\ncascades = 4\n"
        );
        let mut doc: DocumentMut = text.parse().unwrap();
        edit(&mut doc, &shadows(), &PropertyChange::Reset { name: "cascades".to_owned() });
        assert_eq!(doc.to_string(), "[shadows]\ndistance = 30.0 # how far\n");
    }

    #[test]
    fn resetting_the_last_value_removes_the_tables_it_leaves_empty() {
        let reset = |text: &str| {
            let mut doc: DocumentMut = text.parse().unwrap();
            edit(&mut doc, &shadows(), &PropertyChange::Reset { name: "distance".to_owned() });
            doc.to_string()
        };
        assert_eq!(reset("[engine]\nmodules = []\n\n[shadows]\ndistance = 40.0\n"), "[engine]\nmodules = []\n");
        // A table with something else in it stays.
        assert_eq!(
            reset("vsync = true\n\n[shadows]\ndistance = 40.0\n"),
            "vsync = true\n"
        );
    }

    #[test]
    fn values_are_read_from_the_text_and_an_edit_posts_the_new_text() {
        let text = "[shadows]\ndistance = 40\n";
        let view = SettingsView::new(page(), text.into());
        let table = section_table(&view.doc, &view.page.sections[0]).unwrap();
        assert_eq!(table.get("distance").and_then(read_value), Some(PropertyValue::Int(40)));
        assert_eq!(table.get("cascades").and_then(read_value), None);

        let mut view = view;
        view.apply(&shadows(), &PropertyChange::Set { name: "cascades".into(), value: PropertyValue::Int(2) });
        let after = "[shadows]\ndistance = 40\ncascades = 2\n";
        assert_eq!(view.take_edits(), [ConfigEdit { base: text.into(), text: after.into() }]);
        // The next is made from that one.
        view.apply(&shadows(), &PropertyChange::Set { name: "cascades".into(), value: PropertyValue::Int(3) });
        assert_eq!(view.take_edits()[0].base, after);
        view.apply(&shadows(), &PropertyChange::Set { name: "cascades".into(), value: PropertyValue::Int(2) });
        view.take_edits();
        // The same value again changes nothing: no edit.
        view.apply(&shadows(), &PropertyChange::Set { name: "cascades".into(), value: PropertyValue::Int(2) });
        assert!(view.take_edits().is_empty());
    }

    #[test]
    fn the_default_scene_and_the_tick_are_the_sim_modules() {
        let change = |text: &str, change: PropertyChange| {
            let mut doc: DocumentMut = text.parse().unwrap();
            let section = simulation(&doc);
            edit(&mut doc, &section, &change);
            doc.to_string()
        };
        let set = |name: &str, value| PropertyChange::Set { name: name.into(), value };
        let read = |text: &str| Simulation::read(&text.parse().unwrap());
        let text = "[modules.game]\nkind = \"sim\"\nscene = \"scenes/a.scene.toml\" # first\nmax_dt = 0.05\n";
        assert_eq!(read(text), Simulation { scene: "scenes/a.scene.toml".into(), ..Default::default() });
        let text = change(text, set("scene", PropertyValue::Text("scenes/b.scene.toml".into())));
        let text = change(&text, set("server_tick_rate", PropertyValue::Float(30.0)));
        assert_eq!(text, "[modules.game]\nkind = \"sim\"\nscene = \"scenes/b.scene.toml\" # first\nmax_dt = 0.05\nserver_tick_rate = 30.0\n");
        assert_eq!(read(&text).server_tick_rate, Some(30.0));
        // The engine's again, and no scene: gone from the file.
        let text = change(&text, PropertyChange::Reset { name: "server_tick_rate".into() });
        let text = change(&text, PropertyChange::Reset { name: "scene".into() });
        assert_eq!(text, "[modules.game]\nkind = \"sim\"\nmax_dt = 0.05\n");
        // Written by hand as a whole number.
        assert_eq!(read("[modules.sim]\nserver_tick_rate = 30\n").server_tick_rate, Some(30.0));
        assert_eq!(read(""), Simulation::default());
        let text = change("[modules.sim]\nmax_players = 4 # with the host\n", set("max_players", PropertyValue::Int(8)));
        assert_eq!(text, "[modules.sim]\nmax_players = 8 # with the host\n");
        assert_eq!(read(&text).max_players, Some(8));
    }

    #[test]
    fn collision_layers_are_added_hit_and_removed_in_the_sim_modules_table() {
        let change = |text: &str, change: LayerChange| {
            let mut doc: DocumentMut = text.parse().unwrap();
            edit_layers(&mut doc, &change);
            doc.to_string()
        };
        let text = "[modules.sim]\ndeltas = 2\n";
        let one = change(text, LayerChange::Add("level".into()));
        assert_eq!(one, "[modules.sim]\ndeltas = 2\n\n[modules.sim.collision_layers]\nlevel = {}\n");
        let two = change(&one, LayerChange::Add("player".into()));
        let hit = change(&two, LayerChange::Hit("player".into(), "level".into(), true));
        assert!(hit.contains("player = { hits = [\"level\"] }"), "{hit}");
        let matrix = LayerMatrix::read(&hit.parse().unwrap());
        assert_eq!(matrix.names, ["level", "player"]);
        assert!(matrix.hits("level", "player") && matrix.hits("player", "level"), "both ways");
        assert!(!matrix.hits("level", "level"));
        // Already hitting (the other names it): nothing new written.
        assert_eq!(change(&hit, LayerChange::Hit("level".into(), "player".into(), true)), hit);
        // Off from either side: out of both rows.
        let off = change(&hit, LayerChange::Hit("level".into(), "player".into(), false));
        assert!(!LayerMatrix::read(&off.parse().unwrap()).hits("level", "player"), "{off}");
        // A layer removed leaves the others' rows.
        let gone = change(&hit, LayerChange::Remove("level".into()));
        assert_eq!(LayerMatrix::read(&gone.parse().unwrap()), LayerMatrix { names: vec!["player".into()], rows: vec![vec![]] });
        // The sim module under another name.
        let named = change("[modules.game]\nkind = \"sim\"\n", LayerChange::Add("level".into()));
        assert!(named.contains("[modules.game.collision_layers]"), "{named}");
        assert!(layer_name_problem("all", &[], 32).is_some());
        assert!(layer_name_problem("level", &["level".into()], 32).is_some());
        assert!(layer_name_problem("crate-2", &[], 32).is_none());
        assert!(layer_name_problem("two", &["one".into()], 1).is_some());
    }

    /// What a profile's page sets is over the project's; only that is in its file.
    #[test]
    fn a_profiles_page_shows_the_projects_values_under_its_own() {
        let of = |text: &str| ProfileOf { name: "low".into(), file: RENDER_CONFIG.into(), text: text.into() };
        let page = |base: &str| SettingsPage { file: "config/profiles/render/low.toml".into(), profile: Some(of(base)), ..page() };
        let mut view = SettingsView::new(page("[shadows]\ndistance = 60\n"), "[shadows]\ncascades = 2\n".into());
        let value = |doc: &DocumentMut, i: usize| value_in(doc, &shadows(), &shadows().properties[i]);
        let base = view.base.clone().unwrap();
        assert_eq!((value(&base, 0), value(&base, 1)), (Some(PropertyValue::Float(60.0)), None));
        assert_eq!((value(&view.doc, 0), value(&view.doc, 1)), (None, Some(PropertyValue::Int(2))));
        assert_eq!(view.page.sections.len(), 1, "described for the file it's over");
        view.apply(&shadows(), &PropertyChange::Reset { name: "cascades".into() });
        assert_eq!(view.take_edits()[0].text, "", "a profile that changes nothing");
        // Half typed: the last that read.
        view.set(page("[shadows"), String::new());
        assert_eq!(view.base.as_ref().unwrap().to_string(), base.to_string());
    }

    #[test]
    fn a_text_that_doesnt_read_is_shown_not_edited() {
        let view = SettingsView::new(page(), "[modules\n".into());
        assert!(view.error.is_some());
    }

    /// What clicking anywhere on `text`'s page makes of it (each click on a page of its own).
    fn clicked(file: &str, text: &str) -> std::collections::BTreeSet<String> {
        let mut made = std::collections::BTreeSet::new();
        for at in (60..320).step_by(9).flat_map(|y| (140..400).step_by(9).map(move |x| egui::pos2(x as f32, y as f32))) {
            let ctx = egui::Context::default();
            icons::install(&ctx);
            let mut view = SettingsView::new(SettingsPage { file: file.into(), ..SettingsPage::default() }, text.into());
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![], vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]] {
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0)));
                let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
                    let (listing, mut previews) = (Default::default(), Default::default());
                    view.ui(ui, &mut AssetsAt { listing: Some(&listing), previews: &mut previews, reads: Vec::new(), open: None });
                });
                out.textures_delta.clear();
            }
            made.extend(view.take_edits().into_iter().map(|edit| edit.text));
        }
        made
    }

    /// Each box of the collision table is its own pair's, and each row's × its layer's.
    #[test]
    fn the_collision_table_edits_what_its_pointed_at() {
        let text = "[modules.sim.collision_layers]\na = {}\nb = {}\n";
        let made = clicked(ENGINE_CONFIG, text);
        let hit = |a: &str, b: &str| LayerChange::Hit(a.into(), b.into(), true);
        for change in [hit("a", "b"), hit("a", "a"), hit("b", "b"), LayerChange::Remove("a".into()), LayerChange::Remove("b".into())] {
            let mut doc: DocumentMut = text.parse().unwrap();
            edit_layers(&mut doc, &change);
            assert!(made.contains(&doc.to_string()), "{change:?}: {made:#?}");
        }
    }

    /// So are the render layers', whose first can't be removed.
    #[test]
    fn the_render_layers_table_edits_what_its_pointed_at() {
        let text = "layers = [\"scene\", \"hud\"]\npasses = [{ type = \"color\" }, { type = \"color\", layer = \"hud\" }, { type = \"post\" }]\n";
        let made = clicked(RENDER_CONFIG, text);
        let after = |change: &RenderLayerChange| {
            let mut doc: DocumentMut = text.parse().unwrap();
            render_layers::edit(&mut doc, change);
            doc.to_string()
        };
        let casts = |name: &str| RenderLayerChange::Casts(name.into(), !RenderLayers::read(&text.parse().unwrap()).casts(name));
        for change in [casts("scene"), casts("hud"), RenderLayerChange::AfterPost("hud".into(), true), RenderLayerChange::Remove("hud".into())] {
            assert!(made.contains(&after(&change)), "{change:?}: {made:#?}");
        }
        assert!(!made.contains(&after(&RenderLayerChange::Remove("scene".into()))));
    }
}
