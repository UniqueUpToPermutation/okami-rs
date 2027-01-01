//! What the VS Code **Properties** view shows for a scene editor
//! (docs/design/scene-editor.md): the selected entity, its name and its
//! components, each value with an editor: a drop-down when the helper
//! gave the words it takes (an enum's, [`Field::choices`]), else chosen
//! by its value: a switch, a number, a row of numbers (a
//! colour swatch too for a `color`), a text box, and for text naming a
//! file in the content folder an asset field (a tile like the content
//! browser's; clicked, a mini content browser to pick another of the same
//! kind; a drop target for files dragged from the content browser,
//! [`EntityView::drop_asset`]). Values the editors can't
//! hold (an inline table, a list of names) are shown as written, edited in
//! the text. The scene editor reads the model from the file's text and
//! writes the changes back into it.
//!
//! A value an animation track can hold (a number, or 1–4 of them) has a
//! key button before its name (docs/design/timeline.md §5): a diamond,
//! filled when a track animates the field (`Field::animated`), shown on
//! hovering the row when none does. It keys the
//! value at the Timeline's playhead ([`EntityChange::Key`]); an animated
//! field's edits are keyed there too, by the scene editor.
//!
//! ```text
//! scene editor ──entity { model?, source }──▶ extension ──▶ Properties
//!              ◀──entity_change { entity, change, source }── extension ◀──
//! ```
//!
//! A change is applied to the view's own copy at once (a dragged number
//! follows the pointer); the scene editor sends the model again once the
//! text has it.

use std::collections::BTreeMap;

use egui::{Color32, Pos2, Rect, RichText, Ui};
use okami_ui::{humanize, icons, spaced};

use crate::{
    assets::{self, AssetRef, Listing},
    audio_settings, content,
    inside::PartKind,
    preview::Previews,
    settings_ui::{self, Form, Hovered},
};
use okami_protocol::scene::RustBehaviour;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A scene editor's selected entity, as its file has it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct EntityModel {
    /// The scene file's name (shown).
    #[serde(default)]
    pub file: String,
    /// Its path in the content folder: what its own outputs (`#gen.out`)
    /// are outputs of.
    #[serde(default)]
    pub scene: String,
    /// Its place in the file (the index of its `[[entity]]`).
    pub entity: usize,
    #[serde(default)]
    pub name: Option<String>,
    /// Its icon in the scene tree: a Codicon's name.
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub components: Vec<ComponentModel>,
    /// Every component name the project's program knows (for *Add
    /// component*; empty until its helper has said).
    #[serde(default)]
    pub available: Vec<String>,
    /// The components' icons, those given one: Codicon names.
    #[serde(default)]
    pub component_icons: BTreeMap<String, String>,
    /// The helper couldn't load the scene as it is (shown above).
    #[serde(default)]
    pub error: Option<String>,
    /// The scene's behaviours (what an entity may run) and their
    /// variables, from its text as edited.
    #[serde(default)]
    pub behaviours: Vec<BehaviourInfo>,
    /// The game's behaviours in Rust, each one of `available`: offered with
    /// the scene's, and added as the component it is.
    #[serde(default)]
    pub rust_behaviours: Vec<RustBehaviour>,
    /// The behaviours it runs (its `[entity.Behaviour]`); none when it has
    /// no such table, or it isn't readable (only its text is shown then).
    #[serde(default)]
    pub runs: Option<Vec<RunModel>>,
    /// The scene is playing (the scene editor's ▶): nothing is edited
    /// until it stops.
    #[serde(default)]
    pub playing: bool,
    /// The Timeline's playhead, when a track may animate it: animated
    /// fields show their value there, not the file's.
    #[serde(default)]
    pub playhead: Option<PlayheadModel>,
}

/// Where the Timeline is, and the scene's tracks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayheadModel {
    /// Seconds.
    pub time: f32,
    pub animation: String,
    /// The scene's `[timeline]`, `[[animation]]` and `[[track]]` tables.
    pub text: String,
}

/// One of the scene's behaviours: its name and its variables (each one's
/// starting value, which an entity running it may set its own of).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviourInfo {
    pub name: String,
    #[serde(default)]
    pub variables: Vec<VariableInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariableInfo {
    pub key: String,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub text: String,
}

/// A behaviour an entity runs: its graph's name and the variables it
/// starts with its own values of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunModel {
    pub graph: String,
    #[serde(default)]
    pub values: serde_json::Map<String, Value>,
}

/// One component: its table's values, in the file's order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentModel {
    pub name: String,
    #[serde(default)]
    pub fields: Vec<Field>,
    /// What to say when it has no `fields` to show ("8 points, ..."); empty:
    /// it has nothing to set, so nothing's under its name.
    #[serde(default)]
    pub note: Option<String>,
}

impl ComponentModel {
    /// Whether there's nothing under its name, not even something to say.
    fn bare(&self) -> bool {
        self.fields.is_empty() && self.note.as_deref() == Some("")
    }
}

/// One value of a component.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub key: String,
    /// The value, when it's one the editors hold (a bool, number, string,
    /// or list of them); absent: only the text editor edits it.
    #[serde(default)]
    pub value: Option<Value>,
    /// As written in the file.
    #[serde(default)]
    pub text: String,
    /// Marked a colour (`ComponentRegistry::set_color`): a swatch, whatever its name.
    #[serde(default)]
    pub color: bool,
    /// What it's normally between (`ComponentRegistry::set_range`): a slider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[f64; 2]>,
    /// The words it may take (an enum's, from the helper): a drop-down.
    #[serde(default)]
    pub choices: Vec<String>,
    /// The icons of those that have one (the project's audio buses).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub choice_icons: BTreeMap<String, String>,
    /// A track animates it (its edits are keyed at the playhead).
    #[serde(default)]
    pub animated: bool,
    /// The file doesn't write it: `value` is the component's default
    /// (shown dimmed; editing it writes it).
    #[serde(default)]
    pub default: bool,
    /// Left out, it's another's (a particle effect's, for its emitter):
    /// once written, a button goes back to that (a `null` value).
    #[serde(default)]
    pub inherited: bool,
    /// Its name as shown, if not its key's (`values.end_color`: End Color).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// What's wrong with it (a setting the effect doesn't have).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// A field of collision layers: the project's, to choose from (the
    /// extension adds them, from the helper's `layer_fields`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<crate::layers::LayerOptions>,
    /// A field of brush sets: what there is to add (the extension adds it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brush_sets: Option<crate::brush_sets::SetOptions>,
    /// Empty, but it can name an asset of this kind (a sprite's `texture`
    /// while it has a `material`, and the other way round): a field to
    /// choose one, which takes the other's place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
}

impl Field {
    /// Whether a track can animate it: a number, a list of 1–4, or true or
    /// false. (Not one of another's: there's no value of its own to move.)
    pub fn animatable(&self) -> bool {
        if self.inherited {
            return false;
        }
        match &self.value {
            Some(Value::Number(_) | Value::Bool(_)) => true,
            Some(Value::Array(items)) => (1..=4).contains(&items.len()) && items.iter().all(Value::is_number),
            _ => false,
        }
    }
}

/// What a component's field holds, by the look of its value: the icon
/// beside its name, here and in the Timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldType {
    Number,
    Bool,
    Text,
    Color,
    /// 2 to 4 numbers.
    Vector,
    /// One of some words.
    Choice,
    /// A file, or a generator's output.
    Asset,
    Layers,
    List,
    /// A table, or what can't be told.
    Other,
}

impl FieldType {
    /// `field`'s; `asset`: its text names one (which takes the listing to tell).
    fn of(field: &Field, asset: bool) -> Self {
        if field.layers.is_some() {
            return Self::Layers;
        }
        if !field.choices.is_empty() {
            return Self::Choice;
        }
        match &field.value {
            Some(Value::Bool(_)) => Self::Bool,
            Some(Value::Number(_)) => Self::Number,
            Some(Value::String(_)) if asset => Self::Asset,
            Some(Value::String(_)) => Self::Text,
            Some(Value::Array(items)) if items.iter().all(Value::is_number) => Self::of_numbers(items.len(), field.color || is_color(&field.key)),
            Some(Value::Array(_)) => Self::List,
            _ if field.text.trim_start().starts_with('[') => Self::List,
            _ => Self::Other,
        }
    }

    /// `count` numbers', in a list; `color`: they're marked or called one.
    pub(crate) fn of_numbers(count: usize, color: bool) -> Self {
        match count {
            3 | 4 if color => Self::Color,
            2..=4 => Self::Vector,
            _ => Self::List,
        }
    }

    /// Its icon (a Codicon's name), and what it's called.
    fn look(self) -> (&'static str, &'static str) {
        match self {
            Self::Number => ("symbol-numeric", "Number"),
            Self::Bool => ("symbol-boolean", "True or false"),
            Self::Text => ("symbol-string", "Text"),
            Self::Color => ("symbol-color", "Colour"),
            Self::Vector => ("symbol-array", "Vector"),
            Self::Choice => ("symbol-enum", "Choice"),
            Self::Asset => ("symbol-file", "Asset"),
            Self::Layers => ("layers", "Collision layers"),
            Self::List => ("list-unordered", "List"),
            Self::Other => ("symbol-field", "Value"),
        }
    }

    pub(crate) fn icon(self) -> char {
        icons::by_name(self.look().0).unwrap_or(PLAIN_ICON)
    }
}

/// A field's icon before its name, as wide whatever it is; hovered, its type.
fn type_icon(ui: &mut Ui, kind: FieldType) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(TYPE_ICON, ui.spacing().interact_size.y), egui::Sense::hover());
    let font = egui::FontId::proportional(12.0);
    let color = ui.visuals().weak_text_color().gamma_multiply(0.6);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, kind.icon(), font, color);
    response.on_hover_text(kind.look().1);
}

/// What the user changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntityChange {
    /// `key` of `component` is now `value`.
    Set { component: String, key: String, value: Value },
    Rename { name: String },
    /// An empty table for `component` (its values then come from the text,
    /// or the helper says what's missing).
    AddComponent { component: String },
    RemoveComponent { component: String },
    /// `value` keyed at the playhead on `component`'s `key` (its track, or
    /// a new one).
    Key { component: String, key: String, value: Value },
    /// The behaviours it runs are now `runs` (its `[entity.Behaviour]`).
    Behaviours { runs: Vec<RunModel> },
}

/// A behaviour whose open button was clicked.
#[derive(Debug, Clone, PartialEq)]
pub enum OpenBehaviour {
    /// One of the scene's graphs, by name: for the Behaviours tab.
    Graph(String),
    /// One in Rust: its struct's full path.
    Rust(String),
}

/// The entity view: a model, and what the user changed since it was last
/// asked ([`take_changes`](Self::take_changes)).
#[derive(Debug, Default)]
pub struct EntityView {
    model: Option<EntityModel>,
    /// The name being typed (renamed on Enter or leaving the box).
    name: Option<String>,
    changes: Vec<EntityChange>,
    open: Option<OpenBehaviour>,
    /// The asset fields as last drawn (where a dragged file can drop), by
    /// [`zone`] key.
    zones: Vec<(Rect, String)>,
    /// The scene's tracks, read ([`EntityModel::playhead`]).
    tracks: Option<crate::timeline::Read>,
    /// Where a drag from outside is (highlights the field under it).
    drag_hover: Option<Pos2>,
}

/// What the view needs to show assets: the content folder's listing (none
/// yet: asset paths are text boxes), the previews, and the files whose
/// bytes to ask for (filled while drawing).
pub struct AssetsAt<'a> {
    pub listing: Option<&'a Listing>,
    pub previews: &'a mut Previews,
    pub reads: Vec<String>,
    /// The asset whose open button was clicked ([`AssetRef::path`]).
    pub open: Option<String>,
}

/// A drop zone's key: the component and the key of the field.
fn zone(component: &str, key: &str) -> String {
    format!("{component}\u{1f}{key}")
}

impl EntityView {
    pub fn new(model: Option<EntityModel>) -> Self {
        let mut view = Self::default();
        view.set_model(model);
        view
    }

    /// The playhead moved: the animated fields show their values there.
    pub fn set_time(&mut self, time: f32) {
        if let Some(playhead) = self.model.as_mut().and_then(|m| m.playhead.as_mut()) {
            playhead.time = time;
            self.sample();
        }
    }

    /// Each animated field's value at the playhead, in place of the file's:
    /// it's what's drawn, what an edit there changes and what its button keys.
    fn sample(&mut self) {
        let (Some(model), Some(tracks)) = (&mut self.model, &self.tracks) else { return };
        let (Some(playhead), Some(name)) = (&model.playhead, &model.name) else { return };
        for (path, value) in tracks.values_at(&playhead.animation, name, playhead.time) {
            let Some((component, key)) = path.split_once('.') else { continue };
            let fields = model.components.iter_mut().filter(|c| c.name == component).flat_map(|c| &mut c.fields);
            for field in fields.filter(|f| f.key == key && f.animated) {
                field.value = Some(json_of(&value));
                field.default = false;
            }
        }
    }

    pub fn model(&self) -> Option<&EntityModel> {
        self.model.as_ref()
    }

    /// The model again (the text changed): what's being typed is kept if
    /// it's the same entity.
    pub fn set_model(&mut self, model: Option<EntityModel>) {
        let same = matches!((&self.model, &model), (Some(a), Some(b)) if a.entity == b.entity);
        if !same {
            self.name = None;
        }
        // (Tracks that don't read: the file's values.)
        self.tracks = model.as_ref().and_then(|m| crate::timeline::read(&m.playhead.as_ref()?.text).ok());
        self.model = model;
        self.sample();
    }

    /// Where asset fields can take a dropped file (rect → zone key).
    pub fn drop_zones(&self) -> &[(Rect, String)] {
        &self.zones
    }

    pub fn set_drag_hover(&mut self, pos: Option<Pos2>) {
        self.drag_hover = pos;
    }

    /// `path` (in the content folder `listing`: a file, or `file#gen.out`
    /// from inside a scene or library) was dropped on the asset field
    /// `zone`: set it, if it's the same kind of asset (this scene's own
    /// output written `#gen.out`).
    pub fn drop_asset(&mut self, zone_key: &str, path: &str, listing: &Listing) -> Result<(), String> {
        let Some((component, key)) = zone_key.split_once('\u{1f}') else { return Err("not an asset field".into()) };
        let scene = self.model.as_ref().map(|m| m.scene.clone()).unwrap_or_default();
        let field = self
            .model
            .as_ref()
            .and_then(|m| m.components.iter().find(|c| c.name == component))
            .and_then(|c| c.fields.iter().find(|f| f.key == key));
        let current = field.and_then(|f| f.value.as_ref()).and_then(Value::as_str).unwrap_or_default();
        let empty = field.and_then(|f| f.asset.clone()).filter(|_| current.is_empty());
        let kind = |value: &str| AssetRef::of(value, listing, &scene).map(|a| a.kind(listing)).unwrap_or_default();
        let (want, got) = (empty.unwrap_or_else(|| kind(current)), kind(path));
        if want != got {
            return Err(format!("{key} takes a {want}, and {path} is a {}", if got.is_empty() { "file" } else { &got }));
        }
        let value = match path.split_once('#') {
            Some((file, name)) if file == scene => format!("#{name}"),
            _ => path.to_owned(),
        };
        let value = Value::String(value);
        self.change(EntityChange::Set { component: component.to_owned(), key: key.to_owned(), value });
        Ok(())
    }

    /// The changes made since last asked, and the entity they're for.
    pub fn take_changes(&mut self) -> Option<(usize, Vec<EntityChange>)> {
        let entity = self.model.as_ref()?.entity;
        (!self.changes.is_empty()).then(|| (entity, std::mem::take(&mut self.changes)))
    }

    /// The behaviour to open, once.
    pub fn take_open(&mut self) -> Option<OpenBehaviour> {
        self.open.take()
    }

    /// Record `change`, applied to the view's copy at once.
    fn change(&mut self, change: EntityChange) {
        if let (Some(model), EntityChange::Set { component, key, value }) = (&mut self.model, &change)
            && let Some(field) = model
                .components
                .iter_mut()
                .find(|c| &c.name == component)
                .and_then(|c| c.fields.iter_mut().find(|f| &f.key == key))
        {
            field.value = Some(value.clone());
        }
        // A value dragged: only its latest matters.
        if let (EntityChange::Set { component, key, .. }, Some(EntityChange::Set { component: c, key: k, .. })) =
            (&change, self.changes.last())
            && (component, key) == (c, k)
        {
            self.changes.pop();
        }
        self.changes.push(change);
    }

    pub fn ui(&mut self, ui: &mut Ui, assets: &mut AssetsAt<'_>) {
        self.zones.clear();
        let Some(model) = self.model.clone() else {
            ui.weak("Select an entity in the Scene panel.");
            return;
        };
        if let Some(error) = &model.error {
            ui.colored_label(ui.visuals().error_fg_color, format!("{} {error}", icons::WARNING));
            ui.add_space(4.0);
        }
        if model.playing {
            ui.weak(format!("{} Playing: stop it (■ in the scene editor) to edit.", icons::INFO));
            ui.add_space(4.0);
            ui.add_enabled_ui(false, |ui| self.fields(ui, &model, assets));
            return;
        }
        self.fields(ui, &model, assets);
    }

    fn fields(&mut self, ui: &mut Ui, model: &EntityModel, assets: &mut AssetsAt<'_>) {
        let model = model.clone();
        let form = Form::share(ui, NAMES);
        self.title(ui, &model);
        ui.add_space(4.0);
        if model.components.is_empty() {
            ui.weak("No components.");
        }
        for component in &model.components {
            self.component(ui, form, component, assets);
            ui.add_space(4.0);
        }
        ui.add_space(2.0);
        // The two side by side; one alone, the whole line.
        let (behaviours, components) = (behaviours_offered(&model), components_offered(&model));
        let both = !behaviours.is_empty() && !components.is_empty();
        let gap = 6.0;
        let width = if both { (ui.available_width() - gap) / 2.0 } else { ui.available_width() };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            self.add_behaviour(ui, &model, &behaviours, width);
            self.add_component(ui, &model, &components, width);
        });
    }

    /// The entity's icon and name. A
    /// title until it's pointed at (an outline) or clicked (a text box).
    fn title(&mut self, ui: &mut Ui, model: &EntityModel) {
        const PADDING: i8 = 4;
        const OUTLINE: f32 = 1.0;
        let id = ui.make_persistent_id("entity-name");
        let (stroke, fill) = if ui.memory(|m| m.has_focus(id)) {
            (ui.visuals().selection.stroke.color, ui.visuals().extreme_bg_color)
        } else if ui.is_enabled() && ui.ctx().read_response(id).is_some_and(|last| last.hovered()) {
            (ui.visuals().widgets.noninteractive.bg_stroke.color, Color32::TRANSPARENT)
        } else {
            (Color32::TRANSPARENT, Color32::TRANSPARENT)
        };
        // An outline is there always, seen or not: nothing moves.
        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(PADDING, 3)).corner_radius(3).stroke(egui::Stroke::new(OUTLINE, stroke)).fill(fill);
        let saved = model.name.clone().unwrap_or_default();
        let mut text = self.name.clone().unwrap_or_else(|| saved.clone());
        let font = egui::FontId::proportional(18.0);
        let edit = egui::TextEdit::singleline(&mut text)
            .id(id)
            .font(font.clone())
            .text_color(ui.visuals().strong_text_color())
            .frame(frame)
            .hint_text("(no name)")
            .desired_width(f32::INFINITY);
        let icon = model.icon.as_deref().and_then(icons::by_name).unwrap_or(PLAIN_ICON);
        let size = egui::vec2(ui.available_width(), 30.0);
        let row = ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let gap = ui.spacing().item_spacing.x;
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(2.0);
            let color = ui.visuals().text_color();
            let layout = |ui: &Ui, text: String, font| ui.painter().layout_no_wrap(text, font, color);
            let icon = layout(ui, icon.to_string(), egui::TextStyle::Body.resolve(ui.style()));
            let (place, _) = ui.allocate_exact_size(icon.size(), egui::Sense::hover());
            ui.add_space((gap - f32::from(PADDING) - OUTLINE).max(0.0)); // the name itself a gap away
            let name = edit.show(ui);
            // The icon stands on the line the name's letters do: by what's drawn
            // of it, a glyph's box having room under it. (Any letter's
            // baseline: the name may be empty.)
            let letter = layout(ui, "x".to_owned(), font);
            let baseline = name.galley_pos.y + letter.rows.first().and_then(|r| r.glyphs.first()).map_or(0.0, |g| g.pos.y);
            ui.painter().galley(egui::pos2(place.left(), baseline - icon.mesh_bounds.bottom()), icon, color);
            name.response.response
        });
        let response = row.inner.on_hover_text("The entity's name (children name their parent by it)");
        if response.changed() || response.has_focus() {
            self.name = Some(text.clone());
        }
        if response.lost_focus() {
            self.name = None;
            let name = text.trim();
            if !name.is_empty() && name != saved {
                self.change(EntityChange::Rename { name: name.to_owned() });
            }
        }
    }

    /// A component's name, its icon before it.
    fn component_header(&mut self, ui: &mut Ui, component: &ComponentModel) {
        let rust = self.model.as_ref().and_then(|m| m.rust_behaviours.iter().find(|b| b.name == component.name).cloned());
        if let Some(rust) = &rust {
            let (glyph, color) = assets::part_glyph(PartKind::Behaviour);
            ui.label(RichText::new(glyph.to_string()).color(color)).on_hover_text("A behaviour, written in Rust");
            ui.label(RichText::new(spaced(&component.name)).strong()).on_hover_text(if rust.doc.is_empty() { &rust.name } else { &rust.doc });
            if !rust.type_name.is_empty() {
                let (at, _) = ui.allocate_exact_size(egui::Vec2::splat(assets::OPEN_BUTTON), egui::Sense::hover());
                if assets::open_button(ui, at, ui.scope_id().with("open-code"), "Open its code") {
                    self.open = Some(OpenBehaviour::Rust(rust.type_name.clone()));
                }
            }
        } else {
            let icon = self.model.as_ref().map_or(PLAIN_ICON, |m| component_icon(m, &component.name));
            ui.label(icon.to_string());
            // A CSG face's section has the face's own name, as it is.
            let name = if component.name.starts_with(FACE_SECTION) { component.name.clone() } else { spaced(&component.name) };
            let label = ui.label(RichText::new(&name).strong());
            if name != component.name {
                label.on_hover_text(RichText::new(&component.name).monospace()); // as files write it
            }
        }
    }

    /// A component's card: its name, and, unless it's closed, its fields.
    /// Right-clicked, it can be deleted.
    fn component(&mut self, ui: &mut Ui, form: Form, component: &ComponentModel, assets: &mut AssetsAt<'_>) {
        let scene = self.model.as_ref().map(|m| m.scene.clone()).unwrap_or_default();
        // Nothing to open: its name alone, where the others' are.
        let bare = component.bare() && component.name != "Behaviour";
        let id = ui.make_persistent_id(("component", &component.name));
        let mut open = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
        let mut delete = false;
        let card = settings_ui::clickable_card(ui, ("card", &component.name), |ui| {
            let header = Hovered::next(ui, "header").row;
            if header.clicked() && !bare {
                open.toggle(ui);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if bare {
                    ui.add_space(settings_ui::CHEVRON + 6.0);
                } else {
                    settings_ui::chevron(ui, open.is_open());
                }
                self.component_header(ui, component);
                if !bare && !open.is_open() {
                    let runs = self.model.as_ref().and_then(|m| m.runs.as_deref()).filter(|_| component.name == "Behaviour");
                    Summary::of(component, runs.unwrap_or_default(), assets.listing, &scene).show(ui);
                }
            });
            header.context_menu(|ui| delete |= delete_button(ui));
            if bare {
                return;
            }
            open.show_body_unindented(ui, |ui| {
                // The behaviours it runs: a section of its own (when the table reads).
                let runs = self.model.as_ref().and_then(|m| m.runs.clone());
                if component.name == "Behaviour"
                    && let Some(runs) = runs
                {
                    self.behaviours(ui, form, &runs);
                    return;
                }
                if component.fields.is_empty() {
                    let unknown = "Nothing set in the file, and its defaults aren't known.";
                    ui.weak(component.note.as_deref().unwrap_or(unknown));
                }
                for field in &component.fields {
                    self.field(ui, form, component, field, &scene, assets);
                }
            });
        });
        card.response.context_menu(|ui| delete |= delete_button(ui));
        if delete {
            self.change(EntityChange::RemoveComponent { component: component.name.clone() });
        }
    }

    /// A field's row.
    fn field(&mut self, ui: &mut Ui, form: Form, component: &ComponentModel, field: &Field, scene: &str, assets: &mut AssetsAt<'_>) {
        // A value naming an asset (a file, or a generator's output) is a tile
        // opening the picker, never text.
        let asset = match (&field.value, assets.listing) {
            (Some(Value::String(value)), Some(listing)) if AssetRef::of(value, listing, scene).is_some() || field.asset.is_some() => {
                Some((value.clone(), listing))
            }
            _ => None,
        };
        let tips = NameTips {
            reset: "Back to the effect's own value",
            default: if field.asset.is_some() {
                "Not set. Choosing one takes the other's place: a sprite has a texture or a material."
            } else if field.inherited {
                "The effect's own value. Editing it gives this emitter its own."
            } else {
                "Not in the file: the default. Editing it writes it there."
            },
        };
        let height = if asset.is_some() { assets::ASSET_FIELD } else { ui.spacing().interact_size.y };
        let kind = FieldType::of(field, asset.is_some());
        let mut clicked = false;
        let hovered = row_hovered(ui, height);
        let name = |ui: &mut Ui| clicked = field_name(ui, field, kind, hovered, &tips);
        form.tall(ui, 0.0, height, name, |ui| {
            ui.push_id(&field.key, |ui| self.field_control(ui, component, field, asset, scene, assets));
        });
        if clicked {
            let (component, key) = (component.name.clone(), field.key.clone());
            if field.inherited {
                self.change(EntityChange::Set { component, key, value: Value::Null });
            } else if let Some(value) = field.value.clone() {
                self.change(EntityChange::Key { component, key, value });
            }
        }
    }

    /// What edits a field's value.
    fn field_control(
        &mut self,
        ui: &mut Ui,
        component: &ComponentModel,
        field: &Field,
        asset: Option<(String, &Listing)>,
        scene: &str,
        assets: &mut AssetsAt<'_>,
    ) {
        // An entity's behaviour: one of the scene's, chosen from tiles.
        if component.name == "Behaviour" && field.key == "graph" {
            let value = match &field.value {
                Some(Value::String(v)) if !v.is_empty() => Some(v.as_str()),
                _ => None,
            };
            let names: Vec<String> = self.model.as_ref().map_or(Vec::new(), |m| m.behaviours.iter().map(|b| b.name.clone()).collect());
            if let Some(Some(chosen)) = assets::part_field(ui, "behaviour-graph", PartKind::Behaviour, value, &names, None) {
                let (component, key) = (component.name.clone(), field.key.clone());
                self.change(EntityChange::Set { component, key, value: Value::String(chosen) });
            }
            return;
        }
        // Brush sets: a row each, to add and take away.
        if let Some(options) = &field.brush_sets {
            if let Some(value) = crate::brush_sets::sets_field(ui, field.value.as_ref(), options, assets.listing) {
                let (component, key) = (component.name.clone(), field.key.clone());
                self.change(EntityChange::Set { component, key, value });
            }
            return;
        }
        // Collision layers: the project's, as checkboxes. A
        // mask left out is its layers' row of the matrix.
        if let Some(options) = &field.layers {
            let value = if field.default { None } else { field.value.as_ref() };
            let matrix = crate::layers::layers_of_mask(&field.key).map(|key| {
                let layers = component.fields.iter().find(|f| f.key == key && !f.default);
                options.row(layers.and_then(|f| f.value.as_ref()))
            });
            if let Some(value) = crate::layers::layers_field(ui, value, options, matrix.as_deref()) {
                let (component, key) = (component.name.clone(), field.key.clone());
                self.change(EntityChange::Set { component, key, value });
            }
            return;
        }
        let changed = if let Some((value, listing)) = asset {
            let shown = assets::asset_field(
                ui,
                &value,
                field.asset.as_deref().filter(|_| value.is_empty()),
                scene,
                listing,
                assets.previews,
                &mut assets.reads,
                self.drag_hover,
            );
            self.zones.push((shown.response.rect, zone(&component.name, &field.key)));
            assets.open = assets.open.take().or(shown.open);
            shown.chosen.map(Value::String)
        } else {
            editor(ui, &component.name, field)
        };
        if let Some(value) = changed {
            let (component, key) = (component.name.clone(), field.key.clone());
            self.change(EntityChange::Set { component, key, value });
        }
    }

    /// The behaviours the entity runs, in order, each a block: its graph
    /// (chosen from the scene's), right-clicked to stop running it, and its variables:
    /// the graph's starting values dimmed, the entity's own where it has
    /// them (↺ goes back to the graph's).
    fn behaviours(&mut self, ui: &mut Ui, form: Form, runs: &[RunModel]) {
        let info = self.model.as_ref().map_or(Vec::new(), |m| m.behaviours.clone());
        let names: Vec<String> = info.iter().map(|b| b.name.clone()).collect();
        let mut next: Option<Vec<RunModel>> = None;
        for (i, run) in runs.iter().enumerate() {
            ui.push_id(("run", i), |ui| {
                {
                    let tip = Some("Open its graph in the Behaviours tab");
                    let shown = assets::part_field_opening(ui, ("run", i), PartKind::Behaviour, Some(&run.graph), &names, None, tip);
                    shown.response.context_menu(|ui| {
                        if delete_button(ui) {
                            let mut list = runs.to_vec();
                            list.remove(i);
                            next = Some(list);
                        }
                    });
                    if shown.open {
                        self.open = Some(OpenBehaviour::Graph(run.graph.clone()));
                    }
                    let chosen = shown.chosen;
                    if let Some(Some(graph)) = chosen {
                        // Its own values the new graph has too stay.
                        let keep = info.iter().find(|b| b.name == graph).map_or(Vec::new(), |b| b.variables.clone());
                        let values = run.values.iter().filter(|(k, _)| keep.iter().any(|v| &v.key == *k)).map(|(k, v)| (k.clone(), v.clone())).collect();
                        let mut list = runs.to_vec();
                        list[i] = RunModel { graph, values };
                        next = Some(list);
                    }
                }
                let Some(graph) = info.iter().find(|b| b.name == run.graph) else { return };
                if graph.variables.is_empty() {
                    return; // the next one right under it
                }
                {
                    for variable in &graph.variables {
                        let own = run.values.get(&variable.key);
                        let field = Field {
                            key: variable.key.clone(),
                            value: own.cloned().or_else(|| variable.value.clone()),
                            // A number is written like the graph's (2.0, not 2).
                            text: own.filter(|v| !v.is_number()).map_or_else(|| variable.text.clone(), |v| v.to_string()),
                            color: false,
                            range: None,
                            choices: Vec::new(),
                            choice_icons: BTreeMap::new(),
                            animated: false,
                            default: own.is_none(),
                            inherited: true,
                            label: None,
                            warning: None,
                            layers: None,
                            brush_sets: None,
                            asset: None,
                        };
                        let reset = format!("Back to the behaviour's {}", variable.text);
                        let tips = NameTips { reset: &reset, default: "The behaviour's starting value. Editing it gives this entity its own." };
                        let mut clicked = false;
                        let name = |ui: &mut Ui| clicked = field_name(ui, &field, FieldType::of(&field, false), false, &tips);
                        let value = form.row(ui, 0.0, name, |ui| ui.push_id(&variable.key, |ui| editor(ui, "Behaviour", &field)).inner);
                        if clicked {
                            let mut list = runs.to_vec();
                            list[i].values.remove(&variable.key);
                            next = Some(list);
                        } else if let Some(value) = value {
                            let mut list = runs.to_vec();
                            list[i].values.insert(variable.key.clone(), value);
                            next = Some(list);
                        }
                    }
                }
                if i + 1 < runs.len() {
                    ui.add_space(6.0);
                }
            });
        }
        if runs.is_empty() {
            ui.weak("It runs no behaviours yet.");
        }
        if let Some(runs) = next {
            self.run(runs);
        }
    }

    /// It runs `runs` from now on: shown at once, before the text comes back.
    fn run(&mut self, runs: Vec<RunModel>) {
        if let Some(model) = &mut self.model {
            model.runs = Some(runs.clone());
        }
        self.change(EntityChange::Behaviours { runs });
    }

    /// A button to give it another behaviour: one of the scene's graphs, or of
    /// the game's in Rust. Whoever adds one needn't know that the first are run by
    /// its `Behaviour`, and the others components of their own.
    fn add_behaviour(&mut self, ui: &mut Ui, model: &EntityModel, offered: &[Offered], width: f32) {
        if offered.is_empty() {
            return;
        }
        if let Some(chosen) = assets::behaviour_field(ui, "add-behaviour", offered, width) {
            self.give(model, &offered[chosen]);
        }
    }

    fn give(&mut self, model: &EntityModel, behaviour: &Offered) {
        if behaviour.rust {
            self.change(EntityChange::AddComponent { component: behaviour.name.clone() });
        } else {
            let mut runs = model.runs.clone().unwrap_or_default();
            runs.push(RunModel { graph: behaviour.name.clone(), values: serde_json::Map::new() });
            self.run(runs);
        }
    }

    fn add_component(&mut self, ui: &mut Ui, model: &EntityModel, offered: &[String], width: f32) {
        if offered.is_empty() {
            return;
        }
        let response = assets::add_button(ui, icons::ADD, "Add component", width);
        let mut picked = None;
        egui::Popup::menu(&response).show(|ui| {
            ui.set_width(width.max(240.0));
            egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                for name in offered {
                    if ui.selectable_label(false, format!("{}  {}", component_icon(model, name), spaced(name))).clicked() {
                        picked = Some(name.clone());
                    }
                }
            });
        });
        if let Some(component) = picked {
            self.change(EntityChange::AddComponent { component });
        }
    }
}

/// What the section of a CSG face is called, before the face's name.
const FACE_SECTION: &str = "Face: ";

/// The icon of a component without one of its own (`symbol-misc`).
pub(crate) const PLAIN_ICON: char = '\u{EB63}';

/// The icon beside the component `name`: its own, else a plain one. The
/// section of a CSG face (`Face: top`) has the faces', a graph's runs a behaviour's.
fn component_icon(model: &EntityModel, name: &str) -> char {
    if name == "Behaviour" {
        return assets::part_glyph(PartKind::Behaviour).0;
    }
    let name = if name.starts_with(FACE_SECTION) { "FaceTopology" } else { name };
    icon_of(&model.component_icons, name)
}

/// The icon `named` gives `name` (a Codicon's name), else a plain one.
pub(crate) fn icon_of(named: &BTreeMap<String, String>, name: &str) -> char {
    named.get(name).and_then(|icon| icons::by_name(icon)).unwrap_or(PLAIN_ICON)
}

/// The components `model`'s entity can be given: those it doesn't have, but behaviours, which have a
/// button of their own.
fn components_offered(model: &EntityModel) -> Vec<String> {
    let present = |name: &str| model.components.iter().any(|c| c.name == name);
    let behaviour = |name: &str| name == "Behaviour" || model.rust_behaviours.iter().any(|b| b.name == name);
    model.available.iter().filter(|name| !present(name) && !behaviour(name)).cloned().collect()
}

/// A behaviour an entity can be given.
#[derive(Debug, Clone, PartialEq)]
pub struct Offered {
    pub name: String,
    /// Written in Rust; else a graph of the scene's.
    pub rust: bool,
    /// What it does, or where it is.
    pub tip: String,
}

/// The behaviours `model`'s entity can be given: the scene's graphs (again, too: each run has its own
/// values), then the game's in Rust that it doesn't have (an entity has one of each component).
fn behaviours_offered(model: &EntityModel) -> Vec<Offered> {
    let has = |name: &str| model.components.iter().any(|c| c.name == name);
    // (A `Behaviour` only the text shows can't be added to.)
    let readable = model.runs.is_some() || !has("Behaviour");
    let graphs = model.behaviours.iter().filter(|_| readable);
    let graphs = graphs.map(|b| Offered { name: b.name.clone(), rust: false, tip: "A graph of this scene's (the Behaviours tab)".into() });
    let rust = model.rust_behaviours.iter().filter(|b| !has(&b.name));
    let rust = rust.map(|b| Offered { name: b.name.clone(), rust: true, tip: if b.doc.is_empty() { "Written in Rust".into() } else { b.doc.clone() } });
    graphs.chain(rust).collect()
}

/// The names' share of the width.
const NAMES: f32 = 0.42;

/// What a right-click on what can be deleted offers; whether it was picked.
fn delete_button(ui: &mut Ui) -> bool {
    ui.button(format!("{} Delete", icons::TRASH)).clicked()
}

/// Whether the pointer's on the row about to be drawn.
fn row_hovered(ui: &Ui, height: f32) -> bool {
    ui.rect_contains_pointer(Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), height)))
}

/// What hovering a field's name says.
struct NameTips<'a> {
    /// Of the button that goes back to what it inherits.
    reset: &'a str,
    /// Of a value that isn't the file's own.
    default: &'a str,
}

/// A field's name: before it, its type, and a button to key it (on the row
/// `hovered`, or while it's animated) or to go back to what it inherits;
/// whether that was clicked.
fn field_name(ui: &mut Ui, field: &Field, kind: FieldType, hovered: bool, tips: &NameTips<'_>) -> bool {
    ui.spacing_mut().item_spacing.x = 4.0;
    ui.spacing_mut().button_padding = egui::Vec2::ZERO;
    let size = egui::Vec2::splat(KEY_BUTTON);
    let clicked = if field.animatable() {
        let tip = if field.animated {
            "Animated: its value at the playhead. Click to key it there (edits are keyed there too)"
        } else {
            "Key this value at the playhead (a new animation track)"
        };
        key_button(ui, field.animated, hovered).on_hover_text(tip).clicked()
    } else if field.inherited && !field.default {
        ui.add_sized(size, egui::Button::new("↺").frame(false)).on_hover_text(tips.reset).clicked()
    } else {
        ui.allocate_exact_size(size, egui::Sense::hover());
        false
    };
    type_icon(ui, kind);
    let name = humanize(field.label.as_deref().unwrap_or(unit_of(&field.key).0));
    let text = match (&field.warning, field.default) {
        (Some(_), _) => RichText::new(format!("{} {name}", icons::WARNING)).color(ui.visuals().warn_fg_color),
        (None, true) => RichText::new(&name).weak(),
        (None, false) => RichText::new(&name),
    };
    // (Cut short in a narrow view: the whole of it is in what it says.)
    ui.add(egui::Label::new(text).truncate().show_tooltip_when_elided(false)).on_hover_ui(|ui| {
        ui.label(&name);
        ui.label(RichText::new(&field.key).monospace().weak());
        if let Some(warning) = &field.warning {
            ui.label(warning);
        } else if field.default {
            ui.label(tips.default);
        }
    });
    clicked
}

/// The key button's size.
const KEY_BUTTON: f32 = 12.0;
/// How wide a field's type icon is.
const TYPE_ICON: f32 = 16.0;

/// A diamond: filled when the field is animated; when not, an outline while its row is `hovered`.
fn key_button(ui: &mut Ui, animated: bool, hovered: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(KEY_BUTTON), egui::Sense::click());
    if !animated && !hovered {
        return response; // (its place is kept)
    }
    let visuals = ui.visuals();
    let color = if animated {
        visuals.selection.stroke.color
    } else if response.hovered() {
        visuals.strong_text_color()
    } else {
        visuals.weak_text_color()
    };
    let (c, r) = (rect.center(), KEY_BUTTON / 2.0 - 1.0);
    let points = vec![c + egui::vec2(0.0, -r), c + egui::vec2(r, 0.0), c + egui::vec2(0.0, r), c + egui::vec2(-r, 0.0)];
    let fill = if animated { color } else { egui::Color32::TRANSPARENT };
    ui.painter().add(egui::Shape::convex_polygon(points, fill, egui::Stroke::new(1.2, color)));
    response
}

/// A drop-down of `field`'s words; one not in the list (a typo, or a word
/// the helper doesn't know) is shown as written, marked.
/// One of `field`'s choices, as it's shown.
fn choice_label(component: &str, field: &Field, word: &str) -> String {
    if (component, field.key.as_str()) == ("Sound", "bus") {
        // By the name it has in the project's settings, as it's written there.
        return audio_settings::bus_label(word, field.choice_icons.get(word).map(String::as_str));
    }
    // An `EditorIcon`'s: the icon itself before its name.
    let glyph = icons::by_name(word).filter(|_| field.key == "icon");
    glyph.map_or_else(|| humanize(word), |g| format!("{g} {}", humanize(word)))
}

/// What a closed component says of itself, beside its name: of what the file
/// writes, its colours, its words and assets, and its first number (or vector: a
/// `Transform`'s place).
#[derive(Debug, Default, PartialEq)]
struct Summary {
    colors: Vec<egui::Color32>,
    text: String,
    /// Something's wrong in it.
    warning: bool,
}

impl Summary {
    fn of(component: &ComponentModel, runs: &[RunModel], listing: Option<&Listing>, scene: &str) -> Self {
        let mut summary = Self::default();
        let mut parts: Vec<String> = runs.iter().map(|run| run.graph.clone()).collect();
        let mut measured = false;
        for field in component.fields.iter().filter(|f| !f.default) {
            summary.warning |= field.warning.is_some();
            let unit = unit_of(&field.key).1;
            match &field.value {
                Some(Value::String(word)) if word.is_empty() => {}
                Some(Value::String(word)) if !field.choices.is_empty() => {
                    summary.warning |= !field.choices.contains(word);
                    parts.push(choice_label(&component.name, field, word));
                }
                Some(Value::String(text)) => match listing.and_then(|l| Some((l, AssetRef::of(text, l, scene)?))) {
                    Some((listing, asset)) => {
                        summary.warning |= !asset.exists(listing);
                        parts.push(match &asset {
                            AssetRef::File(path) => content::display_name(content::file_name(path)).to_owned(),
                            AssetRef::Output { name, .. } => name.clone(),
                        });
                    }
                    None => parts.push(text.lines().next().unwrap_or_default().to_owned()),
                },
                // (One: of several, nothing would say which is which.)
                Some(Value::Number(n)) if !measured => {
                    measured = true;
                    parts.push(short(n.as_f64().unwrap_or(0.0)) + unit);
                }
                Some(Value::Array(items)) if (2..=4).contains(&items.len()) && items.iter().all(Value::is_number) => {
                    let numbers: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
                    if items.len() > 2 && (field.color || is_color(&field.key)) {
                        let [r, g, b] = [0, 1, 2].map(|i| numbers[i].clamp(0.0, 1.0) as f32);
                        summary.colors.push(egui::Rgba::from_rgb(r, g, b).into());
                    } else if !measured {
                        measured = true;
                        parts.push(numbers.iter().map(|n| short(*n) + unit).collect::<Vec<_>>().join(", "));
                    }
                }
                _ => {}
            }
        }
        summary.text = parts.join(" · ");
        summary
    }

    /// At the right of the line, cut short if there's no room.
    fn show(&self, ui: &mut Ui) {
        const SWATCH: egui::Vec2 = egui::vec2(18.0, 10.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if self.warning {
                ui.label(RichText::new(icons::WARNING).color(ui.visuals().warn_fg_color));
            }
            let swatches = self.colors.len() as f32 * (SWATCH.x + ui.spacing().item_spacing.x);
            if !self.text.is_empty() {
                let room = (ui.available_width() - swatches).max(0.0);
                ui.scope(|ui| {
                    ui.set_max_width(room);
                    ui.add(egui::Label::new(RichText::new(&self.text).weak()).truncate());
                });
            }
            for color in self.colors.iter().rev() {
                let (rect, _) = ui.allocate_exact_size(SWATCH, egui::Sense::hover());
                ui.painter().rect_filled(rect, 3.0, *color);
            }
        });
    }
}

/// `n` with two digits after the point at most: 12, 0.5.
fn short(n: f64) -> String {
    let n = (n * 100.0).round() / 100.0;
    (n + 0.0).to_string() // (-0 is 0)
}

fn choice(ui: &mut Ui, component: &str, field: &Field) -> Option<Value> {
    let current = field.value.as_ref().and_then(Value::as_str);
    let known = current.is_some_and(|word| field.choices.iter().any(|c| c == word));
    let label = |word: &str| choice_label(component, field, word);
    let shown = match current {
        Some(word) if known => RichText::new(label(word)),
        // Not chosen yet (a `Layer` just added): no mistake.
        Some("") => RichText::new("Choose\u{2026}").weak(),
        Some(word) => RichText::new(format!("{} {word}", icons::WARNING)).color(ui.visuals().warn_fg_color),
        None => RichText::new(&field.text).weak(),
    };
    let mut picked = None;
    okami_ui::drop_down("choice").selected_text(shown).width(ui.available_width()).show_ui(ui, |ui| {
        for word in &field.choices {
            if ui.selectable_label(current == Some(word.as_str()), label(word)).clicked() && current != Some(word.as_str()) {
                picked = Some(Value::String(word.clone()));
            }
        }
    });
    picked
}

/// The editor for `field`'s value; the new value if the user changed it.
fn editor(ui: &mut Ui, component: &str, field: &Field) -> Option<Value> {
    if !field.choices.is_empty() {
        return choice(ui, component, field);
    }
    let unit = unit_of(&field.key).1;
    match &field.value {
        Some(Value::Bool(on)) => {
            let mut on = *on;
            ui.checkbox(&mut on, "").changed().then_some(Value::Bool(on))
        }
        Some(Value::Number(n)) if field.range.is_some() => {
            let [low, high] = field.range?;
            // Written whole, it may be a whole number's field, which reads
            // no other; but not one with next to none in its range.
            let whole = n.is_i64() && !written_as_float(&field.text) && high - low > 2.0;
            let digits = if whole { 0 } else if high - low > 10.0 { 2 } else { 3 };
            let mut v = n.as_f64().unwrap_or(0.0);
            let look = okami_ui::NumberLook { ratios: false, digits, unit };
            let moved = okami_ui::number_slider(ui, &mut v, low..=high, look);
            moved.changed.then(|| if whole { Value::from(v as i64) } else { number(v) })
        }
        Some(Value::Number(n)) if n.is_i64() && !written_as_float(&field.text) => {
            let mut v = n.as_i64().unwrap_or(0);
            number_box(ui, egui::DragValue::new(&mut v).speed(0.25).suffix(unit), 1).changed().then(|| Value::from(v))
        }
        Some(Value::Number(n)) => {
            let mut v = n.as_f64().unwrap_or(0.0);
            number_box(ui, float_drag(&mut v, unit), 1).changed().then(|| number(v))
        }
        Some(Value::String(text)) => {
            let mut text = text.clone();
            let edit = egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY);
            ui.add(edit).changed().then_some(Value::String(text))
        }
        Some(Value::Array(items)) if (1..=4).contains(&items.len()) && items.iter().all(Value::is_number) => {
            let mut values: Vec<f64> = items.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect();
            let mut changed = false;
            let count = values.len();
            if (field.color || is_color(&field.key)) && count >= 3 {
                changed = color_row(ui, &mut values);
                return changed.then(|| Value::Array(values.into_iter().map(number).collect()));
            }
            ui.horizontal(|ui| {
                for (i, v) in values.iter_mut().enumerate() {
                    let mut drag = float_drag(v, unit);
                    if let Some([low, high]) = field.range {
                        drag = drag.range(low..=high).clamp_existing_to_range(false);
                    }
                    let shown = number_box(ui, drag, count - i);
                    changed |= shown.changed();
                    if (2..=3).contains(&count) {
                        axis_edge(ui, &shown, i);
                    }
                }
            });
            changed.then(|| Value::Array(values.into_iter().map(number).collect()))
        }
        _ => {
            // Only the text editor edits it.
            ui.label(RichText::new(&field.text).monospace().weak()).on_hover_text("Edit this value in the text editor");
            None
        }
    }
}

/// `drag`, as wide as each of the `left` that are still to share the line.
pub(crate) fn number_box(ui: &mut Ui, drag: egui::DragValue<'_>, left: usize) -> egui::Response {
    let gaps = ui.spacing().item_spacing.x * (left - 1) as f32;
    let width = ((ui.available_width() - gaps) / left as f32).max(24.0);
    ui.add_sized([width, ui.spacing().interact_size.y], drag)
}

fn float_drag<'a>(value: &'a mut f64, unit: &str) -> egui::DragValue<'a> {
    // (A hundredth of a degree a point would take all day.)
    let speed = if unit == DEGREES { 0.5 } else { 0.01 };
    egui::DragValue::new(value).speed(speed).max_decimals(4).suffix(unit)
}

const DEGREES: &str = "°";

/// `key` without the unit it ends with, and that unit as it's written after a
/// number: `rotation_degrees` is a rotation, in °.
pub(crate) fn unit_of(key: &str) -> (&str, &'static str) {
    const UNITS: [(&str, &str); 4] = [("_degrees", DEGREES), ("_db", " dB"), ("_hz", " Hz"), ("_seconds", " s")];
    let found = UNITS.iter().find_map(|(end, unit)| Some((key.strip_suffix(end).filter(|name| !name.is_empty())?, *unit)));
    found.unwrap_or((key, ""))
}

/// A line down the left edge of `shown`, a vector's box: red for x, green for
/// y, blue for z, as the gizmo's arrows are (okami-editor's `gizmo.rs`).
pub(crate) fn axis_edge(ui: &Ui, shown: &egui::Response, axis: usize) {
    const COLORS: [egui::Color32; 3] =
        [egui::Color32::from_rgb(230, 70, 70), egui::Color32::from_rgb(100, 205, 85), egui::Color32::from_rgb(80, 130, 245)];
    let edge = egui::Rect::from_min_size(shown.rect.min, egui::vec2(3.0, shown.rect.height()));
    let round = ui.visuals().widgets.inactive.corner_radius;
    let round = egui::CornerRadius { ne: 0, se: 0, ..round };
    ui.painter().rect_filled(edge, round, COLORS[axis]);
}

/// A float as JSON (a whole one stays a float: `1.0`).
fn number(v: f64) -> Value {
    serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number)
}

/// A track's value as JSON, its numbers as short as they're written (0.1,
/// not the 0.10000000149 an `f32` widens to).
fn json_of(value: &okami_animation::Value) -> Value {
    if let Some(on) = value.as_bool() {
        return Value::Bool(on);
    }
    let short = |x: &f32| number(x.to_string().parse().unwrap_or(f64::from(*x)));
    if value.is_number() { short(&value.as_slice()[0]) } else { Value::Array(value.as_slice().iter().map(short).collect()) }
}

/// `1.0`, `2e3`: a float in the file, though whole.
fn written_as_float(text: &str) -> bool {
    text.contains(['.', 'e', 'E'])
}

/// `color`, `base_colour`, `tint_color`.
pub(crate) fn is_color(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.contains("color") || key.contains("colour")
}

/// A colour as one swatch as wide as the column; its numbers are in the picker,
/// as files write them (linear, 0 to 1) until the person has it otherwise.
pub(crate) fn color_row(ui: &mut Ui, values: &mut [f64]) -> bool {
    let told = egui::Id::unique("linear-colours");
    if ui.data(|d| d.get_temp::<bool>(told)).is_none() {
        ui.data_mut(|d| d.insert_temp(told, true));
        ui.ctx().all_styles_mut(|style| style.visuals.numeric_color_space = egui::style::NumericColorSpace::Linear);
    }
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.x = ui.available_width();
        color_button(ui, values)
    })
    .inner
}

/// A swatch opening a colour picker, for the first 3 (or 4: alpha) values
/// (0..1, as the numbers beside it).
fn color_button(ui: &mut Ui, values: &mut [f64]) -> bool {
    let channel = |i: usize| values.get(i).map_or(1.0, |v| v.clamp(0.0, 1.0) as f32);
    let mut rgba = [channel(0), channel(1), channel(2), channel(3)];
    let before = rgba;
    let response = if values.len() >= 4 {
        // As hue, saturation and value, not multiplied by its alpha: what
        // fades out (a particle's end colour) is a colour still. The last
        // one picked is kept while the value is its: a grey has no hue.
        let [r, g, b, a] = rgba;
        let id = ui.next_auto_id().with("picked");
        let picked = ui.data(|d| d.get_temp::<([f32; 4], egui::ecolor::Hsva)>(id));
        let same = |old: &[f32; 4]| old.iter().zip(&rgba).all(|(x, y)| (x - y).abs() < 1e-3);
        let mut color =
            picked.filter(|(old, _)| same(old)).map_or_else(|| egui::ecolor::Hsva::from_rgba_unmultiplied(r, g, b, a), |(_, hsva)| hsva);
        let response = egui::color_picker::color_edit_button_hsva(ui, &mut color, egui::color_picker::Alpha::OnlyBlend);
        if response.changed() {
            rgba = color.to_rgba_unmultiplied();
            ui.data_mut(|d| d.insert_temp(id, (rgba, color)));
        }
        response
    } else {
        let mut rgb = [rgba[0], rgba[1], rgba[2]];
        let response = egui::color_picker::color_edit_button_rgb(ui, &mut rgb);
        rgba[..3].copy_from_slice(&rgb);
        response
    };
    // An open picker turns the colour into its own terms and back each frame,
    // and says it changed when only that rounded it: a colour animated under
    // it would be keyed every frame. (A step of 1 in 255 is at least 3e-4.)
    let picked = rgba.iter().zip(&before).any(|(a, b)| (a - b).abs() > 1e-4);
    if !response.changed() || !picked {
        return false;
    }
    for (i, v) in values.iter_mut().enumerate().take(4) {
        // Round off the picker's float noise (the file says `0.5`, not `0.50000006`).
        *v = (f64::from(rgba[i]) * 10_000.0).round() / 10_000.0;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = r#"{"file":"main.scene.toml","entity":1,"name":"cube","parent":"ring",
        "components":[{"name":"Transform","fields":[{"key":"translation","value":[1,2,3],"text":"[1, 2, 3]"},
                                                    {"key":"scale","value":2,"text":"2"}]},
                      {"name":"MeshDraw","fields":[{"key":"mesh","value":"meshes/cube.mesh.toml","text":"\"meshes/cube.mesh.toml\""},
                                                   {"key":"color","value":[1,0,0,1],"text":"[1, 0, 0, 1]"},
                                                   {"key":"shadow","value":true,"text":"true"},
                                                   {"key":"extra","text":"{ a = 1 }"}]}],
        "available":["Camera","MeshDraw","Orbit","Transform"]}"#;

    fn model() -> EntityModel {
        serde_json::from_str(MODEL).unwrap()
    }

    fn listing() -> Listing {
        serde_json::from_str(
            r#"{"root":"/p/content","dirs":["meshes","textures"],"files":[
                {"path":"meshes/cube.mesh.toml"},{"path":"meshes/ball.mesh.toml"},{"path":"textures/logo.png"}]}"#,
        )
        .unwrap()
    }

    fn draw(view: &mut EntityView, listing: Option<&Listing>) {
        let ctx = egui::Context::default();
        let mut previews = Previews::default();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                icons::install(ui.ctx());
                view.ui(ui, &mut AssetsAt { listing, previews: &mut previews, reads: Vec::new(), open: None });
            });
            output.textures_delta.clear();
        }
    }

    /// Every editor draws, and nothing changes without input; with the
    /// content folder's listing, the mesh is an asset field (a drop zone).
    #[test]
    fn draws_an_entity_and_changes_nothing_by_itself() {
        let mut view = EntityView::new(Some(model()));
        draw(&mut view, None);
        assert!(view.drop_zones().is_empty(), "no listing: text boxes");
        let listing = listing();
        draw(&mut view, Some(&listing));
        let zones: Vec<&str> = view.drop_zones().iter().map(|(_, z)| z.as_str()).collect();
        assert_eq!(zones, [zone("MeshDraw", "mesh").as_str()]);
        assert_eq!(view.take_changes(), None);
        draw(&mut EntityView::new(None), Some(&listing));
    }

    /// A file dropped on an asset field sets it, if it's the same kind.
    #[test]
    fn drops_set_assets_of_the_same_kind() {
        let mut view = EntityView::new(Some(model()));
        let mesh = zone("MeshDraw", "mesh");
        let listing = listing();
        assert!(view.drop_asset(&mesh, "textures/logo.png", &listing).unwrap_err().contains("takes a mesh"));
        view.drop_asset(&mesh, "meshes/ball.mesh.toml", &listing).unwrap();
        let value = Value::String("meshes/ball.mesh.toml".into());
        let set = EntityChange::Set { component: "MeshDraw".into(), key: "mesh".into(), value };
        assert_eq!(view.take_changes(), Some((1, vec![set])));
        // An empty one takes the kind it says it does.
        let mut empty = model();
        let field = &mut empty.components[1].fields[0];
        (field.value, field.asset) = (Some(Value::String(String::new())), Some("texture".into()));
        let mut view = EntityView::new(Some(empty));
        assert!(view.drop_asset(&mesh, "meshes/ball.mesh.toml", &listing).unwrap_err().contains("takes a texture"));
        view.drop_asset(&mesh, "textures/logo.png", &listing).unwrap();
        assert!(view.take_changes().is_some());
    }

    /// A set value shows at once; a value dragged sends only its latest.
    #[test]
    fn changes_apply_at_once_and_a_drag_sends_its_latest() {
        let mut view = EntityView::new(Some(model()));
        let set = |x: f64| EntityChange::Set { component: "Transform".into(), key: "scale".into(), value: number(x) };
        view.change(set(2.5));
        view.change(set(3.0));
        view.change(EntityChange::Rename { name: "box".into() });
        let field = &view.model().unwrap().components[0].fields[1];
        assert_eq!(field.value, Some(number(3.0)));
        assert_eq!(view.take_changes(), Some((1, vec![set(3.0), EntityChange::Rename { name: "box".into() }])));
        assert_eq!(view.take_changes(), None);
    }

    /// The owner's report: a key set and its colour changed, Properties went
    /// back to the file's red, and keying again wrote that.
    #[test]
    fn an_animated_field_shows_its_value_at_the_playhead() {
        let mut model = model();
        model.components[1].fields[1].animated = true;
        model.playhead = Some(PlayheadModel {
            time: 1.0,
            animation: "idle".into(),
            text: r#"
                [[animation]]
                name = "idle"
                length = 2
                loop = true
                [[track]]
                animation = "idle"
                entity = "cube"
                field = "MeshDraw.color"
                keys = [{ time = 0, value = [0, 0, 1, 1] }, { time = 1, value = [0.1, 1, 0, 1], interpolation = "linear" }, { time = 2, value = [0.5, 0, 0, 1] }]
            "#
            .into(),
        });
        let color = |view: &EntityView| view.model().unwrap().components[1].fields[1].value.clone().unwrap();
        let mut view = EntityView::new(Some(model.clone()));
        assert_eq!(color(&view), serde_json::json!([0.1, 1.0, 0.0, 1.0]), "the key's, not the file's red");
        view.set_time(1.5);
        let between = color(&view);
        assert!((between[0].as_f64().unwrap() - 0.3).abs() < 1e-4 && between[1] == 0.5, "{between}");
        view.set_time(2.0);
        assert_eq!(color(&view)[0], 0.5, "the key at a loop's end, though it plays the start there");
        // Another animation, without a track of it: the file's.
        model.playhead.as_mut().unwrap().animation = "roll".into();
        view.set_model(Some(model));
        assert_eq!(color(&view), serde_json::json!([1, 0, 0, 1]));
    }

    /// The owner's report: the Timeline played with the swatch's picker
    /// open, a key was made every frame.
    #[test]
    fn an_open_picker_over_an_animated_colour_changes_nothing() {
        for alpha in [true, false] {
            let ctx = egui::Context::default();
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 600.0)));
            let mut button = Rect::NOTHING;
            let mut run = |events: Vec<egui::Event>, values: &mut [f64]| {
                let mut changed = false;
                let input = egui::RawInput { events, screen_rect, ..Default::default() };
                ctx.run_ui(input, |ui| {
                    button = Rect::from_min_size(ui.next_widget_position(), ui.spacing().interact_size);
                    changed = color_button(ui, values);
                })
                .textures_delta
                .clear();
                (changed, button.center())
            };
            // (None of these goes through the picker's terms and back exactly.)
            let at = |t: f64| [0.85 - 0.79 * t, 0.08 + 0.141 * t, 0.06 + 0.79 * t, 1.0][..if alpha { 4 } else { 3 }].to_vec();
            let (_, pos) = run(Vec::new(), &mut at(0.0));
            let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            run(vec![egui::Event::PointerMoved(pos), press(pos, true)], &mut at(0.0));
            run(vec![press(pos, false)], &mut at(0.0));
            assert!(egui::Popup::is_any_open(&ctx), "the picker is open");
            for frame in 0..100 {
                let mut values = at(f64::from(frame) / 100.0);
                assert!(!run(Vec::new(), &mut values).0, "frame {frame}, alpha {alpha}: {values:?}");
            }
            // Picked in it: a change.
            let inside = pos + egui::vec2(60.0, 150.0);
            let mut values = at(0.5);
            run(vec![egui::Event::PointerMoved(inside)], &mut values);
            let pressed = run(vec![press(inside, true)], &mut values).0;
            assert!(pressed | run(Vec::new(), &mut values).0, "a click in the picker picks, alpha {alpha}");
        }
    }

    #[test]
    fn changes_read_as_json() {
        let set = EntityChange::Set { component: "Transform".into(), key: "scale".into(), value: number(1.0) };
        assert_eq!(
            serde_json::to_string(&set).unwrap(),
            r#"{"kind":"set","component":"Transform","key":"scale","value":1.0}"#
        );
        let add = EntityChange::AddComponent { component: "Orbit".into() };
        assert_eq!(serde_json::to_string(&add).unwrap(), r#"{"kind":"add_component","component":"Orbit"}"#);
        let key = EntityChange::Key { component: "Transform".into(), key: "scale".into(), value: number(2.0) };
        assert_eq!(serde_json::to_string(&key).unwrap(), r#"{"kind":"key","component":"Transform","key":"scale","value":2.0}"#);
        let fields = &model().components[1].fields;
        let animatable: Vec<bool> = fields.iter().map(Field::animatable).collect();
        assert_eq!(animatable, [false, true, true, false], "mesh, color, shadow, extra");
        assert!(written_as_float("1.0") && !written_as_float("2") && is_color("base_colour"));
    }

    /// A colour channel outside 0..1 in the file isn't changed by drawing
    /// it (only an edit brings it into range).
    #[test]
    fn colours_out_of_range_are_left_until_edited() {
        let mut model = model();
        model.components[1].fields[1].value = Some(serde_json::json!([2.0, 0.5, -1.0, 1.0]));
        let mut view = EntityView::new(Some(model));
        draw(&mut view, None);
        assert_eq!(view.take_changes(), None);
    }

    /// The scene's graphs and the game's behaviours in Rust are offered as one list; each is
    /// added as what it is.
    /// An emitter's fields as the extension gives them: its effect's settings,
    /// named by themselves, none keyed (they aren't its own to move), one it
    /// set given back by a `null`.
    #[test]
    fn an_effects_settings_are_inherited() {
        let model: EntityModel = serde_json::from_str(
            r#"{"entity":0,"components":[{"name":"ParticleEmitter","fields":[
                {"key":"rate","value":45,"text":"45.0","default":true,"inherited":true},
                {"key":"values.end_color","label":"end_color","value":[1,0.5,0,1],"text":"[1.0, 0.5, 0.0, 1.0]","inherited":true},
                {"key":"values.old","label":"old","value":1,"text":"1.0","inherited":true,"warning":"no such setting"}]}]}"#,
        )
        .unwrap();
        let fields = &model.components[0].fields;
        assert!(fields.iter().all(|f| !f.animatable()));
        assert!(is_color(&fields[1].key), "a swatch");
        let mut view = EntityView::new(Some(model));
        draw(&mut view, None);
        assert_eq!(view.take_changes(), None, "drawing changes nothing");
        view.change(EntityChange::Set { component: "ParticleEmitter".into(), key: "values.end_color".into(), value: Value::Null });
        draw(&mut view, None); // until the text comes back
        let (_, changes) = view.take_changes().unwrap();
        assert_eq!(
            serde_json::to_value(&changes[0]).unwrap(),
            serde_json::json!({ "kind": "set", "component": "ParticleEmitter", "key": "values.end_color", "value": null })
        );
    }

    #[test]
    fn behaviours_of_both_kinds_are_offered_and_given() {
        let mut model: EntityModel = serde_json::from_value(serde_json::json!({
            "entity": 3,
            "components": [{ "name": "Roller", "fields": [] }],
            "available": ["Transform", "Roller", "Door"],
            "behaviours": [{ "name": "lamp" }],
            "rust_behaviours": [{ "name": "Door", "doc": "Opens." }, { "name": "Roller" }],
        }))
        .unwrap();
        let offered = behaviours_offered(&model);
        let names: Vec<(&str, bool)> = offered.iter().map(|o| (o.name.as_str(), o.rust)).collect();
        assert_eq!(names, [("lamp", false), ("Door", true)], "it has a Roller");
        assert_eq!(offered[1].tip, "Opens.");
        assert_eq!(components_offered(&model), ["Transform"], "behaviours aren't among the components");
        let mut view = EntityView::new(Some(model.clone()));
        draw(&mut view, None);
        view.give(&model, &offered[1]);
        view.give(&model, &offered[0]);
        let run = |graph: &str| RunModel { graph: graph.into(), values: serde_json::Map::new() };
        let changes = vec![EntityChange::AddComponent { component: "Door".into() }, EntityChange::Behaviours { runs: vec![run("lamp")] }];
        assert_eq!(view.take_changes(), Some((3, changes)));
        // One that can't be read here is left alone.
        model.components.push(ComponentModel { name: "Behaviour".into(), fields: Vec::new(), note: None });
        assert_eq!(behaviours_offered(&model).len(), 1);
        model.runs = Some(vec![run("lamp")]);
        assert_eq!(behaviours_offered(&model).len(), 2, "the same graph again");
    }

    /// A field's icon is its type's, by its value; each type has one of its own.
    #[test]
    fn fields_have_their_types_icons() {
        let of = |json: serde_json::Value| FieldType::of(&serde_json::from_value(json).unwrap(), false);
        assert_eq!(of(serde_json::json!({ "key": "range", "value": 2.0 })), FieldType::Number);
        assert_eq!(of(serde_json::json!({ "key": "on", "value": true })), FieldType::Bool);
        assert_eq!(of(serde_json::json!({ "key": "at", "value": [0, 1, 2] })), FieldType::Vector);
        assert_eq!(of(serde_json::json!({ "key": "tint_color", "value": [0, 1, 2] })), FieldType::Color);
        assert_eq!(of(serde_json::json!({ "key": "glow", "value": [0, 1, 2, 1], "color": true })), FieldType::Color);
        assert_eq!(of(serde_json::json!({ "key": "color", "value": [0, 1] })), FieldType::Vector);
        assert_eq!(of(serde_json::json!({ "key": "cells", "value": [0, 1, 2, 3, 4] })), FieldType::List);
        assert_eq!(of(serde_json::json!({ "key": "tags", "value": ["a"] })), FieldType::List);
        assert_eq!(of(serde_json::json!({ "key": "sets", "text": "[{ a = 1 }]" })), FieldType::List);
        assert_eq!(of(serde_json::json!({ "key": "side", "value": "left", "choices": ["left", "right"] })), FieldType::Choice);
        assert_eq!(of(serde_json::json!({ "key": "params", "text": "{ a = 1 }" })), FieldType::Other);
        let mesh: Field = serde_json::from_value(serde_json::json!({ "key": "mesh", "value": "a.glb" })).unwrap();
        assert_eq!([false, true].map(|asset| FieldType::of(&mesh, asset)), [FieldType::Text, FieldType::Asset]);

        use FieldType::*;
        let all = [Number, Bool, Text, Color, Vector, Choice, Asset, Layers, List, Other];
        let mut drawn: Vec<char> = all.iter().map(|t| icons::by_name(t.look().0).expect("in the font")).collect();
        drawn.sort_unstable();
        drawn.dedup();
        assert_eq!(drawn.len(), all.len());
    }

    /// A component has its own icon; one with none, or with one the font
    /// lacks, a plain one.
    #[test]
    fn components_have_icons() {
        let model: EntityModel = serde_json::from_value(serde_json::json!({
            "entity": 0,
            "available": ["Camera", "Light", "Odd"],
            "component_icons": { "Light": "lightbulb", "FaceTopology": "triangle-up", "Odd": "no-such-icon" },
        }))
        .unwrap();
        let icon = |name| component_icon(&model, name);
        assert_eq!(Some(PLAIN_ICON), icons::by_name("symbol-misc"));
        assert_eq!(Some(icon("Light")), icons::by_name("lightbulb"));
        assert_eq!(Some(icon("Face: top")), icons::by_name("triangle-up"));
        assert_eq!(Some(icon("Behaviour")), icons::by_name("symbol-event"));
        assert_eq!((icon("Camera"), icon("Odd")), (PLAIN_ICON, PLAIN_ICON));
    }

    /// The behaviours it runs come with the model and draw as their own
    /// section; a change is the whole list again.
    #[test]
    fn behaviours_read_draw_and_change_as_a_list() {
        let model: EntityModel = serde_json::from_value(serde_json::json!({
            "entity": 0,
            "components": [{ "name": "Behaviour", "fields": [] }],
            "behaviours": [{ "name": "door", "variables": [{ "key": "speed", "value": 1.0, "text": "1.0" }] }],
            "runs": [{ "graph": "door", "values": { "speed": 2.5 } }],
        }))
        .unwrap();
        assert_eq!(model.runs.as_ref().unwrap()[0].values["speed"], serde_json::json!(2.5));
        let mut view = EntityView::new(Some(model));
        draw(&mut view, None);
        assert!(view.take_changes().is_none(), "drawing changes nothing");
        let change = EntityChange::Behaviours { runs: vec![RunModel { graph: "door".into(), values: serde_json::Map::new() }] };
        assert_eq!(
            serde_json::to_value(&change).unwrap(),
            serde_json::json!({ "kind": "behaviours", "runs": [{ "graph": "door", "values": {} }] })
        );
    }

    /// What `view` changed by a right-click at `at`, then a click on the menu's Delete.
    fn deleted(view: EntityView, at: Pos2) -> Vec<EntityChange> {
        let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        let (right, left) = (egui::PointerButton::Secondary, egui::PointerButton::Primary);
        // (The menu opens where it was clicked.)
        let item = at + egui::vec2(20.0, 16.0);
        let steps = vec![
            vec![],
            vec![egui::Event::PointerMoved(at)],
            vec![button(at, right, true)],
            vec![button(at, right, false)],
            vec![],
            vec![],
            vec![egui::Event::PointerMoved(item)],
            vec![button(item, left, true)],
            vec![button(item, left, false)],
            vec![],
        ];
        changed_by(view, steps)
    }

    /// What `view` changed as these events came, a frame each.
    fn changed_by(mut view: EntityView, steps: Vec<Vec<egui::Event>>) -> Vec<EntityChange> {
        let ctx = egui::Context::default();
        let (listing, mut previews) = (listing(), Previews::default());
        for events in steps {
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 800.0)));
            let mut output = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
                icons::install(ui.ctx());
                view.ui(ui, &mut AssetsAt { listing: Some(&listing), previews: &mut previews, reads: Vec::new(), open: None });
            });
            output.textures_delta.clear();
        }
        view.take_changes().map_or(Vec::new(), |(_, changes)| changes)
    }

    /// A component of one field, with a range.
    fn ranged(value: Value, text: &str, range: [f64; 2]) -> EntityView {
        let field = Field { key: "volume_db".into(), value: Some(value), text: text.into(), range: Some(range), ..Field::default() };
        let components = vec![ComponentModel { name: "Sound".into(), fields: vec![field], note: None }];
        EntityView::new(Some(EntityModel { components, ..EntityModel::default() }))
    }

    /// What clicking down the middle of a field's column (its slider) sets it to.
    fn slid(view: impl Fn() -> EntityView) -> Vec<Value> {
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let click = |at| vec![vec![], vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)], vec![]];
        let all = (40..200).step_by(6).flat_map(|y| changed_by(view(), click(egui::pos2(230.0, y as f32))));
        all.filter_map(|c| if let EntityChange::Set { value, .. } = c { Some(value) } else { None }).collect()
    }

    #[test]
    fn a_field_with_a_range_is_a_slider() {
        let set = slid(|| ranged(serde_json::json!(-6.0), "-6.0", [-60.0, 12.0]));
        assert!(!set.is_empty() && set.iter().all(|v| v.is_f64() && (-60.0..=12.0).contains(&v.as_f64().unwrap())), "{set:?}");
        // Written whole, it stays whole: it may be a whole number's field.
        let set = slid(|| ranged(serde_json::json!(2), "2", [0.0, 8.0]));
        assert!(!set.is_empty() && set.iter().all(Value::is_i64), "{set:?}");
        // (But 0 to 1 has nothing between its ends, whole.)
        let set = slid(|| ranged(serde_json::json!(1), "1", [0.0, 1.0]));
        assert!(!set.is_empty() && set.iter().all(Value::is_f64), "{set:?}");
    }

    #[test]
    fn a_value_outside_its_range_stays_until_its_edited() {
        for value in [-90.0, 40.0] {
            let view = ranged(serde_json::json!(value), &format!("{value:?}"), [-60.0, 12.0]);
            assert_eq!(changed_by(view, vec![vec![]; 4]), []);
        }
    }

    #[test]
    fn a_closed_component_says_what_it_is() {
        let field = |key: &str, value: Value| Field { key: key.into(), value: Some(value), ..Field::default() };
        let of = |name: &str, fields: Vec<Field>| {
            Summary::of(&ComponentModel { name: name.into(), fields, note: None }, &[], Some(&listing()), "main.scene.toml")
        };
        let kind = Field { choices: vec!["point".into(), "directional".into()], ..field("kind", "point".into()) };
        let color = Field { color: true, ..field("color", serde_json::json!([1.0, 0.0, 0.0])) };
        let shadows = Field { default: true, ..field("shadows", true.into()) };
        let light = of("Light", vec![kind.clone(), color, field("intensity", 12.0.into()), field("range", 8.0.into()), shadows]);
        assert_eq!(light, Summary { colors: vec![egui::Color32::RED], text: "Point · 12".into(), warning: false });
        assert!(of("Light", vec![Field { value: Some("pont".into()), ..kind }]).warning, "a mistake isn't folded away");
        let place = vec![field("translation", serde_json::json!([0.0, 2.504, -0.001])), field("scale", 2.0.into())];
        assert_eq!(of("Transform", place).text, "0, 2.5, 0");
        let cube = of("MeshDraw", vec![field("mesh", "meshes/cube.mesh.toml".into())]);
        assert_eq!(cube, Summary { text: "cube".into(), ..Summary::default() });
        assert!(of("MeshDraw", vec![field("mesh", "meshes/gone.mesh.toml".into())]).warning);
        assert_eq!(of("Sound", vec![field("volume_db", (-6.0).into())]).text, "-6 dB");
    }

    #[test]
    fn a_unit_is_told_by_the_end_of_a_name() {
        assert_eq!(unit_of("rotation_degrees"), ("rotation", "°"));
        assert_eq!(unit_of("volume_db"), ("volume", " dB"));
        assert_eq!(unit_of("color"), ("color", ""));
        assert_eq!(unit_of("_db"), ("_db", ""));
    }

    /// Anywhere on a component's card: its heading, or a field's name.
    #[test]
    fn a_component_is_deleted_by_a_right_click() {
        let all: Vec<_> = (40..260).step_by(12).flat_map(|y| deleted(EntityView::new(Some(model())), egui::pos2(60.0, y as f32))).collect();
        for component in ["Transform", "MeshDraw"] {
            let times = all.iter().filter(|c| **c == EntityChange::RemoveComponent { component: component.into() }).count();
            assert!(times >= 3, "{component}: {all:?}");
        }
        assert!(all.iter().all(|c| matches!(c, EntityChange::RemoveComponent { .. })), "{all:?}");
        // Not while the scene plays.
        let playing = EntityModel { playing: true, ..model() };
        assert!((40..260).step_by(12).all(|y| deleted(EntityView::new(Some(playing.clone())), egui::pos2(60.0, y as f32)).is_empty()));
    }

    /// A behaviour it runs, by its own field; the component, beside that.
    #[test]
    fn a_behaviour_is_deleted_by_a_right_click() {
        let run = |graph: &str| RunModel { graph: graph.into(), values: Default::default() };
        let info = |name: &str| BehaviourInfo { name: name.into(), variables: Vec::new() };
        let model = EntityModel {
            components: vec![ComponentModel { name: "Behaviour".into(), fields: Vec::new(), note: None }],
            behaviours: vec![info("spin"), info("glow")],
            runs: Some(vec![run("spin"), run("glow")]),
            ..EntityModel::default()
        };
        let all: Vec<_> = (40..180).step_by(8).flat_map(|y| deleted(EntityView::new(Some(model.clone())), egui::pos2(200.0, y as f32))).collect();
        for left in ["glow", "spin"] {
            assert!(all.contains(&EntityChange::Behaviours { runs: vec![run(left)] }), "{all:?}");
        }
        assert!(all.contains(&EntityChange::RemoveComponent { component: "Behaviour".into() }), "{all:?}");
    }
}
