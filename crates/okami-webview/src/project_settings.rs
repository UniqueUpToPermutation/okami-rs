//! A project's settings in the Properties view, a page for each of its files:
//! **Project Settings** (`config/engine.toml`), **Renderer Settings**
//! (`config/render.toml`) and **Audio Settings** (`config/audio.toml`:
//! [`audio_settings`](crate::audio_settings)). A page is made from the file's
//! text, which the extension sends; an edit makes the file's new text here,
//! with `toml_edit` (its comments and layout kept), and posts it back for the
//! extension to write: one edit, one undo there.
//!
//! The settings that can change while the project runs (render's shadows, ...)
//! are described by the scene editor's helper (`SettingsSection`s: which file,
//! and where in it). The rest is read from the text alone: **Simulation** (the
//! sim module's `scene`, `server_tick_rate` and `max_players`, which a game
//! reads as it starts), **Collision Layers**, and **Render Layers**
//! ([`render_layers`](crate::render_layers)). Below the renderer's, **Render
//! Profiles** (docs/design/render-profiles.md): its sections again for each,
//! over the project's values.

use egui::{RichText, Ui};
use okami_protocol::{content::{PropertySchema, PropertyValue}, scene::SettingsSection};
use okami_ui::{Property, PropertyChange, PropertyInspector, icons};
use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

use crate::{
    assets::file_field,
    audio_settings::AudioPage,
    entity::AssetsAt,
    render_layers::{self, MAX_RENDER_LAYERS, RenderLayerChange, RenderLayers},
};

/// The engine's `server_tick_rate`, for a project that says none.
const SERVER_TICK_RATE: f64 = 60.0;
/// Its `max_players`, and how many that may be.
const MAX_PLAYERS: i64 = 4;
const PLAYER_LIMITS: std::ops::RangeInclusive<i64> = 1..=32;
/// The most collision layers a project can have.
const MAX_COLLISION_LAYERS: usize = 32;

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

/// The project's live settings, as Properties shows them.
pub struct SettingsView {
    /// What the view is headed with (the project's name).
    title: String,
    /// Which file's page it is: `config/engine.toml`.
    file: String,
    /// Those of that file.
    sections: Vec<SettingsSection>,
    /// The file as it is now.
    text: String,
    /// It doesn't read: shown, nothing editable.
    error: Option<String>,
    /// Shown while there are no sections: they're being read, or why not.
    note: Option<String>,
    doc: DocumentMut,
    /// Made since last taken.
    edits: Vec<ConfigEdit>,
    /// What edits made the file, not heard back yet, oldest first.
    sent: Vec<String>,
    /// A collision layer's name being typed, to add.
    new_layer: String,
    /// A render layer's, likewise.
    new_render_layer: String,
    /// A render profile's, likewise.
    new_profile: String,
    /// The tick rate being typed or dragged, until it's let go.
    rate: Option<f64>,
    /// The player limit, likewise.
    players: Option<i64>,
    audio: AudioPage,
}

impl SettingsView {
    pub fn new(title: String, file: String, sections: Vec<SettingsSection>, text: String, note: Option<String>) -> Self {
        let mut view = Self {
            title,
            sections: sections.into_iter().filter(|s| s.file == file).collect(),
            file,
            text: String::new(),
            error: None,
            note,
            doc: DocumentMut::new(),
            edits: Vec::new(),
            sent: Vec::new(),
            new_layer: String::new(),
            new_render_layer: String::new(),
            new_profile: String::new(),
            rate: None,
            players: None,
            audio: AudioPage::default(),
        };
        view.set_text(text);
        view
    }

    /// The same project's settings again (the file changed, or the schema
    /// came): what's typed in a field stays, being the inspector's.
    pub fn set(&mut self, title: String, sections: Vec<SettingsSection>, text: String, note: Option<String>) {
        self.title = title;
        self.sections = sections.into_iter().filter(|s| s.file == self.file).collect();
        self.note = note;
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

    fn set_text(&mut self, text: String) {
        match text.parse::<DocumentMut>() {
            Ok(doc) => {
                self.doc = doc;
                self.error = None;
            }
            Err(err) => self.error = Some(format!("{} doesn't read: {err}", self.file)),
        }
        self.text = text;
    }

    pub fn take_edits(&mut self) -> Vec<ConfigEdit> {
        std::mem::take(&mut self.edits)
    }

    pub fn ui(&mut self, ui: &mut Ui, assets: &mut AssetsAt<'_>) {
        ui.label(RichText::new(&self.title).heading());
        let page = match self.file.as_str() {
            RENDER_CONFIG => "Renderer settings",
            AUDIO_CONFIG => "Audio settings",
            _ => "Project settings",
        };
        ui.weak(format!("{page}: {}", self.file));
        ui.separator();
        if let Some(err) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
            return;
        }
        match self.file.as_str() {
            RENDER_CONFIG => {
                // Read from the text: shown whether the helper has said the rest yet.
                self.render_layers_ui(ui);
                self.sections_ui(ui);
            }
            AUDIO_CONFIG => {
                if let Some(text) = self.audio.ui(ui, &self.doc) {
                    self.edited(text);
                }
            }
            _ => {
                self.simulation_ui(ui, assets);
                self.collision_layers_ui(ui);
            }
        }
    }

    /// The live settings, as the helper described them.
    fn sections_ui(&mut self, ui: &mut Ui) {
        if self.sections.is_empty() {
            ui.weak(self.note.as_deref().unwrap_or("This project's settings haven't been read yet."));
            return;
        }
        ui.weak(format!("Click {} to modify a value. Shown at once in the scene editor; a running game gets them when restarted.", icons::EDIT));
        ui.add_space(4.0);
        let mut changes = Vec::new();
        for (i, section) in self.sections.iter().enumerate() {
            egui::CollapsingHeader::new(RichText::new(&section.title).strong())
                .id_salt(("settings", i))
                .default_open(true)
                .show(ui, |ui| {
                    let table_name = format!("[{}]", section.path.join("."));
                    let table = section_table(&self.doc, section);
                    let rows: Vec<Property<'_>> = section
                        .properties
                        .iter()
                        .map(|schema| Property {
                            schema,
                            inherited: schema.default.clone(),
                            inherited_from: "the engine's default".to_owned(),
                            own: table.and_then(|t| t.get(&schema.name)).and_then(read_value).map(|v| like(&schema.default, v)),
                        })
                        .collect();
                    for change in PropertyInspector::new(("settings", &table_name)).show(ui, &rows) {
                        changes.push((i, change));
                    }
                });
        }
        for (i, change) in changes {
            let section = self.sections[i].clone();
            self.apply(&section, &change);
        }
        self.profiles_ui(ui);
    }

    /// The project's render profiles (`[profiles]`): each
    /// removable, with the settings it changes, and one to add.
    fn profiles_ui(&mut self, ui: &mut Ui) {
        let names = profiles(&self.doc);
        let (mut change, mut set) = (None, Vec::new());
        egui::CollapsingHeader::new(RichText::new("Render Profiles").strong()).id_salt("render profiles").default_open(true).show(ui, |ui| {
            ui.weak("Each changes some of the settings above, for the scenes that ask for it: with a `RenderProfile` component, on any entity.");
            for name in &names {
                ui.horizontal(|ui| {
                    let remove = ui.small_button(icons::CLOSE.to_string());
                    if remove.on_hover_text(format!("Remove profile `{name}` (scenes asking for it get the project's settings)")).clicked() {
                        change = Some(ProfileChange::Remove(name.clone()));
                    }
                    ui.label(RichText::new(name).strong());
                });
                ui.indent(("profile", name), |ui| {
                    // (How corrections are eased is the project's alone: okami-visual's `RenderOptions`.)
                    let sections = self.sections.iter().enumerate().filter(|(_, s)| s.path != ["corrections"]);
                    for (i, section) in sections {
                        ui.label(&section.title);
                        let (project, its) = (section_table(&self.doc, section), profile_section(section, name));
                        let own = section_table(&self.doc, &its);
                        let value = |table: Option<&dyn TableLike>, schema: &PropertySchema| {
                            table.and_then(|t| t.get(&schema.name)).and_then(read_value).map(|v| like(&schema.default, v))
                        };
                        let rows: Vec<Property<'_>> = section
                            .properties
                            .iter()
                            .map(|schema| Property {
                                schema,
                                inherited: value(project, schema).unwrap_or_else(|| schema.default.clone()),
                                inherited_from: "the project's settings".to_owned(),
                                own: value(own, schema),
                            })
                            .collect();
                        for change in PropertyInspector::new(("profile", name, i)).show(ui, &rows) {
                            set.push((name.clone(), its.clone(), change));
                        }
                    }
                });
            }
            ui.horizontal(|ui| {
                let field = ui.add(egui::TextEdit::singleline(&mut self.new_profile).hint_text("new profile").desired_width(140.0));
                let name = self.new_profile.trim().to_owned();
                let problem = profile_name_problem(&name, &names);
                let good = problem.is_none();
                let add = ui.add_enabled(good, egui::Button::new("Add")).on_disabled_hover_text(problem.unwrap_or_default());
                if add.clicked() || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && good) {
                    self.new_profile.clear();
                    change = Some(ProfileChange::Add(name));
                }
            });
        });
        for (name, section, property) in set {
            let mut doc = self.doc.clone();
            edit(&mut doc, &section, &property);
            // Its last setting taken away: it's still a profile.
            edit_profiles(&mut doc, &ProfileChange::Add(name));
            self.edited(doc.to_string());
        }
        if let Some(change) = change {
            let mut doc = self.doc.clone();
            edit_profiles(&mut doc, &change);
            self.edited(doc.to_string());
        }
    }

    /// How the game runs (`[modules.<sim>]`): the scene it starts with, and
    /// how fast its servers tick.
    fn simulation_ui(&mut self, ui: &mut Ui, assets: &mut AssetsAt<'_>) {
        let sim = Simulation::read(&self.doc);
        let mut change = None;
        egui::CollapsingHeader::new(RichText::new("Simulation").strong()).id_salt("simulation").default_open(true).show(ui, |ui| {
            ui.weak("Used the next time the game starts.");
            ui.horizontal(|ui| {
                ui.label("Default scene").on_hover_text("The scene the game starts with (`scene`). ▶ in the scene editor plays the scene that's open.");
                let clear = egui::Button::new(icons::CLOSE.to_string()).small();
                if !sim.scene.is_empty() && ui.add(clear).on_hover_text("Start with no scene").clicked() {
                    change = Some(PropertyChange::Reset { name: "scene".into() });
                }
            });
            match assets.listing {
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
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let tip = "Ticks a second in multiplayer, unless a server says another (`server_tick_rate`). Played alone, the game steps once per frame drawn instead: less lag.";
                ui.label("Server tick rate").on_hover_text(tip);
                let rate = sim.server_tick_rate.unwrap_or(SERVER_TICK_RATE);
                let mut value = self.rate.unwrap_or(rate);
                let drag = egui::DragValue::new(&mut value).range(1.0..=1000.0).speed(0.5).max_decimals(3).suffix(" Hz");
                let drag = ui.add(drag.update_while_editing(false)).on_hover_text(tip);
                if drag.changed() {
                    self.rate = Some(value);
                }
                // One edit (and one undo) once it's let go, not one a pixel.
                if !drag.dragged() && !drag.has_focus()
                    && let Some(value) = self.rate.take()
                    && value != rate
                {
                    change = Some(PropertyChange::Set { name: "server_tick_rate".into(), value: PropertyValue::Float(value) });
                }
            });
            ui.horizontal(|ui| {
                let tip = "How many can play together, whoever hosts too (`max_players`). Another who asks to join is told that it's full.";
                ui.label("Maximum players").on_hover_text(tip);
                let limit = sim.max_players.unwrap_or(MAX_PLAYERS);
                let mut value = self.players.unwrap_or(limit);
                let drag = egui::DragValue::new(&mut value).range(PLAYER_LIMITS).speed(0.05);
                let drag = ui.add(drag.update_while_editing(false)).on_hover_text(tip);
                if drag.changed() {
                    self.players = Some(value);
                }
                if !drag.dragged() && !drag.has_focus()
                    && let Some(value) = self.players.take()
                    && value != limit
                {
                    change = Some(PropertyChange::Set { name: "max_players".into(), value: PropertyValue::Int(value) });
                }
            });
        });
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
        egui::CollapsingHeader::new(RichText::new("Collision Layers").strong()).id_salt("collision layers").default_open(true).show(ui, |ui| {
            if matrix.names.is_empty() {
                ui.weak("No layers: every collider hits every other. Add one to give colliders layers (Collider and Collider2D's `layers`).");
            } else {
                ui.weak("Which layers hit which. A collider without a `mask` hits what its layers hit here.");
                egui::ScrollArea::horizontal().id_salt("collision matrix").show(ui, |ui| {
                    egui::Grid::new("collision matrix grid").spacing([6.0, 4.0]).show(ui, |ui| {
                        ui.label("");
                        // Columns from the last: each row's boxes end under its own name.
                        for name in matrix.names.iter().rev() {
                            ui.label(RichText::new(name).small());
                        }
                        ui.end_row();
                        for (i, row) in matrix.names.iter().enumerate() {
                            ui.horizontal(|ui| {
                                if ui.small_button(icons::CLOSE.to_string()).on_hover_text(format!("Remove layer `{row}` (scene files naming it won't load until they don't)")).clicked() {
                                    change = Some(LayerChange::Remove(row.clone()));
                                }
                                ui.label(row);
                            });
                            for (j, column) in matrix.names.iter().enumerate().rev() {
                                if j < i {
                                    ui.label("");
                                    continue;
                                }
                                let mut on = matrix.hits(row, column);
                                let tip = format!("`{row}` and `{column}` hit each other");
                                if ui.checkbox(&mut on, "").on_hover_text(tip).changed() {
                                    change = Some(LayerChange::Hit(row.clone(), column.clone(), on));
                                }
                            }
                            ui.end_row();
                        }
                    });
                });
            }
            if let Some(name) = add_layer_ui(ui, &mut self.new_layer, &matrix.names, MAX_COLLISION_LAYERS) {
                change = Some(LayerChange::Add(name));
            }
        });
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
        egui::CollapsingHeader::new(RichText::new("Render Layers").strong()).id_salt("render layers").default_open(true).show(ui, |ui| {
            ui.weak("Each is drawn over those above it, whatever it's inside of (a weapon, a HUD). A `Layer` component puts an entity, and all under it, in one.");
            ui.weak("What the passes do, and their order, is `passes` in config/render.toml. Close and reopen the project's scenes to see a layer added or removed.");
            egui::Grid::new("render layers grid").spacing([12.0, 4.0]).show(ui, |ui| {
                for (i, name) in layers.names.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let remove = ui.add_enabled(i > 0, egui::Button::new(icons::CLOSE.to_string()).small());
                        let remove = remove.on_disabled_hover_text("The first layer: what's in no other is in it");
                        if remove.on_hover_text(format!("Remove layer `{name}` and its passes (what's in it is drawn in the first)")).clicked() {
                            change = Some(RenderLayerChange::Remove(name.clone()));
                        }
                        ui.label(name);
                    });
                    let mut casts = layers.casts(name);
                    if ui.checkbox(&mut casts, "casts shadows").on_hover_text("Whether what's in it is in the shadow maps. Every layer gets shadows.").changed() {
                        change = Some(RenderLayerChange::Casts(name.clone(), casts));
                    }
                    let mut after = layers.after_post[i];
                    let tip = "Drawn after post-processing, in the screen's own colours: exposure and tone mapping don't touch it (a HUD). Its passes move past `post`.";
                    let toggle = ui.add_enabled(i > 0 && layers.drawn[i], egui::Checkbox::new(&mut after, "after post"));
                    if toggle.on_hover_text(tip).on_disabled_hover_text(tip).changed() {
                        change = Some(RenderLayerChange::AfterPost(name.clone(), after));
                    }
                    if !layers.drawn[i] {
                        let warning = RichText::new(format!("{} not drawn", icons::WARNING)).color(ui.visuals().warn_fg_color);
                        ui.label(warning).on_hover_text("No pass in `passes` draws it");
                    }
                    ui.end_row();
                }
            });
            if let Some(name) = add_layer_ui(ui, &mut self.new_render_layer, &layers.names, MAX_RENDER_LAYERS) {
                change = Some(RenderLayerChange::Add(name));
            }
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

/// What the Render Profiles section changed, but for a profile's settings.
#[derive(Debug, Clone, PartialEq)]
enum ProfileChange {
    /// (There already: as it is.)
    Add(String),
    Remove(String),
}

/// The names of the project's render profiles, in the file's order.
fn profiles(doc: &DocumentMut) -> Vec<String> {
    let profiles = doc.get("profiles").and_then(Item::as_table_like);
    profiles.into_iter().flat_map(|p| p.iter()).map(|(name, _)| name.to_owned()).collect()
}

/// `section`, a profile's own: `[profiles.<name>.shadows]`.
fn profile_section(section: &SettingsSection, name: &str) -> SettingsSection {
    let path = ["profiles".to_owned(), name.to_owned()].into_iter().chain(section.path.iter().cloned()).collect();
    SettingsSection { path, ..section.clone() }
}

fn edit_profiles(doc: &mut DocumentMut, change: &ProfileChange) {
    match change {
        ProfileChange::Add(name) => {
            if !profiles(doc).contains(name) {
                table_at(doc, &["profiles", name]);
            }
        }
        ProfileChange::Remove(name) => {
            remove(doc.as_table_mut(), &["profiles".into()], name);
        }
    }
}

/// Why `name` can't be a new profile, if it can't.
fn profile_name_problem(name: &str, names: &[String]) -> Option<String> {
    if name.is_empty() {
        Some("Type its name".into())
    } else if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Some("A profile is letters, digits, `_` and `-`".into())
    } else if names.iter().any(|n| n == name) {
        Some(format!("There's a profile `{name}` already"))
    } else {
        None
    }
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

/// A field to type a new layer's name in (`typed`), beside those there are;
/// the name once it's added.
fn add_layer_ui(ui: &mut Ui, typed: &mut String, names: &[String], most: usize) -> Option<String> {
    ui.horizontal(|ui| {
        let field = ui.add(egui::TextEdit::singleline(typed).hint_text("new layer").desired_width(140.0));
        let name = typed.trim().to_owned();
        let problem = layer_name_problem(&name, names, most);
        let good = problem.is_none();
        let add = ui.add_enabled(good, egui::Button::new("Add")).on_disabled_hover_text(problem.unwrap_or_default());
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && good;
        (add.clicked() || entered).then(|| {
            typed.clear();
            name
        })
    })
    .inner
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

    fn set(text: &str, name: &str, value: PropertyValue) -> String {
        let mut doc: DocumentMut = text.parse().unwrap();
        edit(&mut doc, &shadows(), &PropertyChange::Set { name: name.to_owned(), value });
        doc.to_string()
    }

    /// A drag's edits are heard back one by one while it goes on.
    #[test]
    fn hearing_an_older_edit_back_keeps_the_newer_ones() {
        let config = |distance: u32| format!("[shadows]\ndistance = {distance}\n");
        let mut view = SettingsView::new(String::new(), RENDER_CONFIG.into(), vec![shadows()], config(1), None);
        let drag = |view: &mut SettingsView, to: u32| {
            view.apply(&shadows(), &PropertyChange::Set { name: "distance".into(), value: PropertyValue::Int(to.into()) });
            view.take_edits().remove(0)
        };
        let hear = |view: &mut SettingsView, distance: u32| view.set(String::new(), vec![shadows()], config(distance), None);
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
        let view = SettingsView::new("lights".into(), RENDER_CONFIG.into(), vec![shadows()], text.into(), None);
        let table = section_table(&view.doc, &view.sections[0]).unwrap();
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

    #[test]
    fn a_profile_is_added_set_and_removed_and_stays_when_it_changes_nothing() {
        let change = |text: &str, change: ProfileChange| {
            let mut doc: DocumentMut = text.parse().unwrap();
            edit_profiles(&mut doc, &change);
            doc.to_string()
        };
        let named = |text: &str| profiles(&text.parse().unwrap());
        let text = "vsync = true\n";
        let added = change(text, ProfileChange::Add("low".into()));
        assert_eq!(added, "vsync = true\n\n[profiles.low]\n");
        assert_eq!(named(&added), ["low"]);

        let section = profile_section(&shadows(), "low");
        let mut doc: DocumentMut = added.parse().unwrap();
        edit(&mut doc, &section, &PropertyChange::Set { name: "cascades".into(), value: PropertyValue::Int(2) });
        assert!(doc.to_string().ends_with("[profiles.low.shadows]\ncascades = 2\n"), "{doc}");
        edit(&mut doc, &section, &PropertyChange::Reset { name: "cascades".into() });
        edit_profiles(&mut doc, &ProfileChange::Add("low".into()));
        assert_eq!(profiles(&doc), ["low"], "{doc}");
        assert_eq!(change(&doc.to_string(), ProfileChange::Remove("low".into())), text);

        // Written by hand on one line: read, and what's in it kept.
        let inline = "[profiles]\nlow = { shadows = { distance = 9 } }\n";
        let section = profile_section(&shadows(), "low");
        let mut doc: DocumentMut = inline.parse().unwrap();
        edit(&mut doc, &section, &PropertyChange::Set { name: "cascades".into(), value: PropertyValue::Int(2) });
        let table = section_table(&doc, &section).unwrap();
        assert_eq!((table.get("distance").and_then(Item::as_integer), table.get("cascades").and_then(Item::as_integer)), (Some(9), Some(2)), "{doc}");
        assert!(profile_name_problem("low", &["low".into()]).is_some() && profile_name_problem("a.b", &[]).is_some());
    }

    #[test]
    fn a_text_that_doesnt_read_is_shown_not_edited() {
        let view = SettingsView::new("x".into(), RENDER_CONFIG.into(), vec![shadows()], "[modules\n".into(), None);
        assert!(view.error.is_some());
    }
}
