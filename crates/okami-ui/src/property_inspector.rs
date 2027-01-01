//! [`PropertyInspector`]: edit a set of named values described by
//! [`PropertySchema`]s, where each value is either *inherited* (from
//! defaults or a layer above) or *set here*.
//!
//! It's built for layered settings like okami's content TOML files
//! (importer defaults → `textures.toml` → `sub/textures.toml` →
//! `a.png.toml`), but knows nothing about files: give it each property's
//! inherited value and where it comes from, plus the value this layer sets
//! (if any), and it returns the [`PropertyChange`]s the user made.
//!
//! ```ignore
//! let rows = vec![Property { schema: &mips, inherited: PropertyValue::Bool(true),
//!                            inherited_from: "default".into(), own: None }];
//! for change in PropertyInspector::new("texture").show(ui, &rows) {
//!     match change { PropertyChange::Set { name, value } => ..., PropertyChange::Reset { name } => ... }
//! }
//! ```
//!
//! Each row: a **modify** toggle (pencil), the name, and an editor chosen
//! by [`PropertyEditor`] (switch, slider, drag value, text box, menu).
//! Properties are read-only until modified: the editor shows the inherited
//! value, greyed out. Turning modify on sets the property here to the value
//! it inherits ([`PropertyChange::Set`]); turning it off stops setting it
//! here ([`PropertyChange::Reset`]); so "modified" and "set in this layer"
//! are the same thing. Hovering the name shows its doc and the inherited
//! value. Changes are reported every frame they happen (a dragged slider
//! reports each step): callers that write files should wait for a pause.

use egui::{Response, RichText, Sense, Ui, Vec2, vec2};
use okami_protocol::content::{PropertyEditor, PropertySchema, PropertyValue};

use crate::icons;

/// One row of the inspector.
#[derive(Debug, Clone)]
pub struct Property<'a> {
    pub schema: &'a PropertySchema,
    /// The value without this layer: the default or a layer above's.
    pub inherited: PropertyValue,
    /// Where `inherited` comes from, for the tooltip: `"default"`,
    /// `"textures.toml"`.
    pub inherited_from: String,
    /// The value this layer sets, if it sets one.
    pub own: Option<PropertyValue>,
}

/// What the user did to a property.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyChange {
    /// Set it here (to this value).
    Set { name: String, value: PropertyValue },
    /// Stop setting it here: inherit it again.
    Reset { name: String },
}

/// The inspector: see the [module docs](self).
pub struct PropertyInspector {
    id_salt: egui::Id,
    label_width: Option<f32>,
}

impl PropertyInspector {
    /// `id_salt` tells several inspectors on one screen apart.
    pub fn new(id_salt: impl std::hash::Hash + std::fmt::Debug) -> Self {
        Self { id_salt: egui::Id::unique(("okami-property-inspector", id_salt)), label_width: None }
    }

    /// How wide the names' column is, to line up with what's around it.
    /// (Unless it's said, a share of what there is.)
    pub fn label_width(mut self, width: f32) -> Self {
        self.label_width = Some(width);
        self
    }

    /// Draw `properties`; returns what the user changed this frame.
    pub fn show(&self, ui: &mut Ui, properties: &[Property<'_>]) -> Vec<PropertyChange> {
        icons::install(ui.ctx());
        let mut changes = Vec::new();
        let label_width = self.label_width.unwrap_or((ui.available_width() * 0.38).clamp(80.0, 180.0));
        ui.push_id(self.id_salt, |ui| {
            for property in properties {
                ui.push_id(&property.schema.name, |ui| {
                    if let Some(change) = row(ui, property, label_width) {
                        changes.push(change);
                    }
                });
                ui.add_space(2.0);
            }
        });
        changes
    }
}

/// `max_size` → `Max size`.
pub fn humanize(name: &str) -> String {
    let words = name.replace(['_', '-'], " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A type's name in words: `MeshDraw` → `Mesh Draw`, `Collider2D` →
/// `Collider 2D`, `HTTPServer` → `HTTP Server`.
pub fn spaced(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut words = String::with_capacity(name.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        let before = i.checked_sub(1).map(|i| chars[i]);
        // A capital that starts a word: `S` in `HTTPServer`, not `D` in `2D`.
        let starts = c.is_uppercase() && chars.get(i + 1).is_some_and(|next| next.is_lowercase());
        let split = before.is_some_and(|before| {
            (before.is_lowercase() && (c.is_uppercase() || c.is_numeric())) || (starts && (before.is_uppercase() || before.is_numeric()))
        });
        if split {
            words.push(' ');
        }
        words.push(c);
    }
    words
}

fn row(ui: &mut Ui, property: &Property<'_>, label_width: f32) -> Option<PropertyChange> {
    let schema = property.schema;
    let set_here = property.own.is_some();
    let multiline = matches!(schema.editor, PropertyEditor::Text { multiline: true });
    let mut change = None;

    // Modify toggle and name, in a column of fixed width so editors line up.
    let head = |ui: &mut Ui, change: &mut Option<PropertyChange>| {
        ui.allocate_ui_with_layout(
            vec2(label_width, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(label_width);
                if modify_button(ui, property) {
                    *change = Some(modify(property, !set_here));
                }
                let name = RichText::new(schema.label.clone().unwrap_or_else(|| humanize(&schema.name)));
                let name = if set_here { name.strong() } else { name.weak() };
                let response = ui.add(egui::Label::new(name).truncate());
                response.on_hover_ui(|ui| tooltip(ui, property));
            },
        );
    };
    // The editor, usable only while modified.
    let body = |ui: &mut Ui, change: &mut Option<PropertyChange>| {
        if let Some(value) = ui.add_enabled_ui(set_here, |ui| editor(ui, property)).inner {
            *change = Some(PropertyChange::Set { name: schema.name.clone(), value });
        }
    };

    if multiline {
        // The box under the name, at full width.
        ui.horizontal(|ui| head(ui, &mut change));
        body(ui, &mut change);
    } else {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            head(ui, &mut change);
            body(ui, &mut change);
        });
    }
    change
}

/// What turning modify on (`true`) or off does to `property`: on sets it
/// here to the value it inherits, so nothing changes until it's edited; off
/// stops setting it here.
pub fn modify(property: &Property<'_>, on: bool) -> PropertyChange {
    let name = property.schema.name.clone();
    if on { PropertyChange::Set { name, value: property.inherited.clone() } } else { PropertyChange::Reset { name } }
}

/// The modify toggle (a pencil, lit while modified); true when clicked.
fn modify_button(ui: &mut Ui, property: &Property<'_>) -> bool {
    let on = property.own.is_some();
    let hover = if on {
        format!("Stop modifying: inherit {} from {} (removes it from this file)", property.inherited.display(), property.inherited_from)
    } else {
        "Modify: set it in this file".to_owned()
    };
    modify_toggle(ui, on, &hover)
}

/// The pencil by which a value that's inherited is set here instead (`on`:
/// it is), for a page with controls of its own; true when clicked.
pub fn modify_toggle(ui: &mut Ui, on: bool, hover: &str) -> bool {
    let icon = RichText::new(icons::EDIT.to_string());
    let icon = if on { icon.color(ui.visuals().selection.stroke.color) } else { icon.weak() };
    let size = Vec2::splat(ui.spacing().interact_size.y);
    ui.add(egui::Button::selectable(on, icon).min_size(size)).on_hover_text(hover).clicked()
}

fn tooltip(ui: &mut Ui, property: &Property<'_>) {
    let schema = property.schema;
    ui.set_max_width(320.0);
    ui.label(RichText::new(&schema.name).monospace().strong());
    if !schema.doc.is_empty() {
        ui.label(&schema.doc);
    }
    ui.separator();
    match &property.own {
        Some(own) => {
            ui.label(format!("Set here: {}", own.display()));
            ui.weak(format!("Otherwise {} (from {})", property.inherited.display(), property.inherited_from));
        }
        None => {
            ui.label(format!("Inherited: {} (from {})", property.inherited.display(), property.inherited_from));
        }
    }
    if property.inherited != schema.default {
        ui.weak(format!("Default: {}", schema.default.display()));
    }
}

/// The editor for one value; the new value if the user changed it.
fn editor(ui: &mut Ui, property: &Property<'_>) -> Option<PropertyValue> {
    let current = property.own.as_ref().unwrap_or(&property.inherited);
    match &property.schema.editor {
        PropertyEditor::Bool => {
            let Some(mut on) = as_bool(current) else { return mismatch(ui, current) };
            toggle(ui, &mut on).changed().then_some(PropertyValue::Bool(on))
        }
        PropertyEditor::Int { min, max } => {
            let Some(mut value) = as_int(current) else { return mismatch(ui, current) };
            let response = match (min, max) {
                (Some(min), Some(max)) => {
                    let wide = *max > 1000 && *max > min.saturating_mul(100);
                    let mut number = value as f64;
                    let look = NumberLook { ratios: wide, digits: 0, unit: "" };
                    let changed = number_slider(ui, &mut number, *min as f64..=*max as f64, look).changed;
                    return changed.then_some(PropertyValue::Int(number as i64));
                }
                _ => {
                    let range = min.unwrap_or(i64::MIN)..=max.unwrap_or(i64::MAX);
                    ui.add(egui::DragValue::new(&mut value).range(range).speed(0.25))
                }
            };
            response.changed().then_some(PropertyValue::Int(value))
        }
        PropertyEditor::Float { min, max } => {
            let Some(mut value) = as_float(current) else { return mismatch(ui, current) };
            let response = match (min, max) {
                (Some(min), Some(max)) => {
                    // Enough of them that a small range has steps.
                    let digits = (3.0 - (max - min).abs().max(1e-6).log10().ceil()).clamp(2.0, 6.0) as usize;
                    let changed = number_slider(ui, &mut value, *min..=*max, NumberLook { ratios: false, digits, unit: "" }).changed;
                    return changed.then_some(PropertyValue::Float(value));
                }
                _ => {
                    let range = min.unwrap_or(f64::NEG_INFINITY)..=max.unwrap_or(f64::INFINITY);
                    ui.add(egui::DragValue::new(&mut value).range(range).speed(0.05))
                }
            };
            response.changed().then_some(PropertyValue::Float(value))
        }
        PropertyEditor::Text { multiline } => {
            let PropertyValue::Text(text) = current else { return mismatch(ui, current) };
            let mut text = text.clone();
            let edit = if *multiline {
                egui::TextEdit::multiline(&mut text).desired_rows(3).desired_width(f32::INFINITY)
            } else {
                egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY)
            };
            ui.add(edit).changed().then_some(PropertyValue::Text(text))
        }
        PropertyEditor::Choice { options } => {
            // Another value of the right type (a hand-edited file) is shown
            // as it is, until one of the options is picked.
            let same_type = |option: &PropertyValue| std::mem::discriminant(option) == std::mem::discriminant(current);
            if !options.iter().any(same_type) {
                return mismatch(ui, current);
            }
            let text = |value: &PropertyValue| match value {
                PropertyValue::Text(text) => text.clone(),
                other => other.display(),
            };
            let mut picked = None;
            let width = ui.available_width();
            egui::ComboBox::from_id_salt("choice").width(width).selected_text(text(current)).show_ui(ui, |ui| {
                for option in options {
                    if ui.selectable_label(option == current, text(option)).clicked() && option != current {
                        picked = Some(option.clone());
                    }
                }
            });
            picked
        }
    }
}

/// A value of the wrong type (a hand-edited file): shown, not editable.
/// Turning modify off removes it.
fn mismatch(ui: &mut Ui, value: &PropertyValue) -> Option<PropertyValue> {
    let warn = ui.visuals().warn_fg_color;
    ui.colored_label(warn, format!("{} {}", icons::WARNING, value.display()))
        .on_hover_text("This value has the wrong type for this setting. Stop modifying it to remove it, or fix the file.");
    None
}

fn as_bool(value: &PropertyValue) -> Option<bool> {
    match value {
        PropertyValue::Bool(b) => Some(*b),
        _ => None,
    }
}

fn as_int(value: &PropertyValue) -> Option<i64> {
    match value {
        PropertyValue::Int(i) => Some(*i),
        _ => None,
    }
}

/// Floats accept whole numbers too (`glyph_px = 48` in a file).
fn as_float(value: &PropertyValue) -> Option<f64> {
    match value {
        PropertyValue::Float(f) => Some(*f),
        PropertyValue::Int(i) => Some(*i as f64),
        _ => None,
    }
}

/// How a [`number_slider`] goes and shows its number.
#[derive(Debug, Clone, Copy)]
pub struct NumberLook {
    /// It's felt by its ratios, as a frequency is: as far from 10 to 100 as from 100 to 1000.
    pub ratios: bool,
    /// The most digits after the point; 0: whole numbers.
    pub digits: usize,
    /// Written after it: `" dB"`.
    pub unit: &'static str,
}

/// What a [`number_slider`] was done to.
#[derive(Debug, Clone, Copy)]
pub struct NumberMoved {
    pub changed: bool,
    /// It's being dragged or typed in, and may change yet.
    pub held: bool,
}

/// A slider up to the right edge but for the number itself, in a box to drag
/// or type in, as wide for every one: so a column of them lines up.
pub fn number_slider(ui: &mut Ui, value: &mut f64, range: std::ops::RangeInclusive<f64>, look: NumberLook) -> NumberMoved {
    /// How wide the number's box is.
    const NUMBER: f32 = 76.0;
    let NumberLook { ratios, digits, unit } = look;
    let (low, high) = (*range.start(), *range.end());
    ui.spacing_mut().slider_width = (ui.available_width() - NUMBER - ui.spacing().item_spacing.x).max(40.0);
    // (A value the file has outside the range stays until it's edited: drawing it changes nothing.)
    let slider = egui::Slider::new(value, range.clone()).logarithmic(ratios).show_value(false).trailing_fill(true);
    let slider = ui.add(slider.clamping(egui::SliderClamping::Edits));
    let speed = if ratios { value.abs().max(low) * 0.01 } else { (high - low) * 0.005 };
    let typed = egui::DragValue::new(value).range(range).clamp_existing_to_range(false).speed(speed).max_decimals(digits).suffix(unit).update_while_editing(false);
    let typed = ui.add_sized([NUMBER, ui.spacing().interact_size.y], typed);
    let changed = slider.changed() || typed.changed();
    if changed {
        // As it's shown.
        let shown = 10f64.powi(digits as i32);
        *value = (*value * shown).round() / shown;
    }
    NumberMoved { changed, held: slider.dragged() || typed.dragged() || typed.has_focus() }
}

/// An on/off switch (after egui's demo toggle).
fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let size = ui.spacing().interact_size.y * vec2(1.8, 0.9);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *on, ""));
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
        let visuals = ui.style().interact_selectable(&response, *on);
        let rect = rect.expand(visuals.expansion);
        let radius = 0.5 * rect.height();
        ui.painter().rect(rect, radius, visuals.bg_fill, visuals.bg_stroke, egui::StrokeKind::Inside);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        ui.painter().circle(egui::pos2(x, rect.center().y), 0.75 * radius, visuals.fg_stroke.color, visuals.fg_stroke);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(name: &str, default: PropertyValue, editor: PropertyEditor) -> PropertySchema {
        PropertySchema { name: name.into(), label: None, doc: "A setting.".into(), default, editor }
    }

    /// Modify on copies the inherited value in; off removes it.
    #[test]
    fn modify_sets_the_inherited_value_or_removes() {
        let s = schema("max_size", PropertyValue::Int(0), PropertyEditor::Int { min: None, max: None });
        let p = Property { schema: &s, inherited: PropertyValue::Int(2048), inherited_from: "textures.toml".into(), own: None };
        assert_eq!(modify(&p, true), PropertyChange::Set { name: "max_size".into(), value: PropertyValue::Int(2048) });
        assert_eq!(modify(&p, false), PropertyChange::Reset { name: "max_size".into() });
    }

    #[test]
    fn names() {
        assert_eq!(humanize("max_size"), "Max size");
        assert_eq!(humanize("srgb"), "Srgb");
        assert_eq!(humanize(""), "");
        let names = ["Transform", "MeshDraw", "Collider2D", "Scene2D", "PlayedBy", "PointBvh", "HTTPServer", "Level2Door", "Two Words", "door", "ÉtatÉté", ""];
        let words = ["Transform", "Mesh Draw", "Collider 2D", "Scene 2D", "Played By", "Point Bvh", "HTTP Server", "Level 2 Door", "Two Words", "door", "État Été", ""];
        assert_eq!(names.map(spaced), words);
    }

    /// Every editor draws, set or inherited, with matching and mismatched
    /// values, without panicking; nothing changes without input.
    #[test]
    fn draws_every_editor() {
        let schemas = [
            schema("on", PropertyValue::Bool(true), PropertyEditor::Bool),
            schema("count", PropertyValue::Int(3), PropertyEditor::Int { min: Some(0), max: Some(16384) }),
            schema("free", PropertyValue::Int(3), PropertyEditor::Int { min: None, max: None }),
            schema("scale", PropertyValue::Float(1.0), PropertyEditor::Float { min: Some(0.0), max: Some(2.0) }),
            schema("chars", PropertyValue::Text("abc".into()), PropertyEditor::Text { multiline: true }),
            schema("mode", PropertyValue::Text("a".into()), PropertyEditor::Choice { options: ["a", "b"].map(|o| PropertyValue::Text(o.into())).into() }),
            schema("size", PropertyValue::Int(1024), PropertyEditor::Choice { options: [512, 1024].map(PropertyValue::Int).into() }),
            schema("odd_size", PropertyValue::Int(700), PropertyEditor::Choice { options: [512, 1024].map(PropertyValue::Int).into() }),
        ];
        let mut rows: Vec<Property<'_>> = schemas
            .iter()
            .map(|s| Property { schema: s, inherited: s.default.clone(), inherited_from: "default".into(), own: None })
            .collect();
        rows[0].own = Some(PropertyValue::Bool(false));
        rows[3].own = Some(PropertyValue::Int(2)); // a whole number for a float: fine
        rows[1].own = Some(PropertyValue::Text("oops".into())); // wrong type: shown, not edited
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let changes = PropertyInspector::new("test").show(ui, &rows);
                assert!(changes.is_empty(), "{changes:?}");
            });
            output.textures_delta.clear();
        }
    }
}
