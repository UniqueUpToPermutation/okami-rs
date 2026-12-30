//! A field of collision layers (`okami_sim::CollisionLayers`): one line
//! showing the layers chosen, opening the project's layers as checkboxes.
//! Shared by Properties' components and the tile grid's brush properties.
//!
//! In a file the value is a list of the project's layer names, or `"all"`;
//! a `mask` left out is its collider's layers' row of the project's matrix
//! (`[modules.sim.collision_layers]`), and choosing "From the matrix" takes
//! it out again (a `null` value).

use std::collections::BTreeMap;

use egui::{RichText, Ui};
use okami_ui::icons;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The project's layers, as the helper says them (`CollisionLayersInfo`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LayerOptions {
    pub names: Vec<String>,
    /// For each name, the layers it hits.
    #[serde(default)]
    pub hits: BTreeMap<String, Vec<String>>,
}

impl LayerOptions {
    /// What a collider on `layers` (a file's value: a list, `"all"`, or
    /// none: every layer) hits by the matrix.
    pub fn row(&self, layers: Option<&Value>) -> Vec<String> {
        let on = chosen(layers, &self.names);
        let hit: Vec<&String> = on.iter().flat_map(|l| self.hits.get(l).into_iter().flatten()).collect();
        self.names.iter().filter(|n| hit.contains(n)).cloned().collect()
    }
}

/// The field of layers a mask field goes with (`mask`: `layers`; a `Csg`'s
/// `collision_mask`: `collision_layers`); `None`: `key` isn't a mask.
pub fn layers_of_mask(key: &str) -> Option<String> {
    let before = key.strip_suffix("mask").filter(|b| b.is_empty() || b.ends_with('_'))?;
    Some(format!("{before}layers"))
}

/// The names `value` chooses: every one for `"all"` or none written.
fn chosen(value: Option<&Value>, names: &[String]) -> Vec<String> {
    match value {
        None | Some(Value::Null) => names.to_vec(),
        Some(Value::String(s)) if s == "all" => names.to_vec(),
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(items)) => items.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        Some(_) => Vec::new(),
    }
}

/// How a field's value is shown when closed.
fn summary(value: Option<&Value>, names: &[String]) -> String {
    match value {
        Some(Value::String(s)) if s == "all" => "Every layer".to_owned(),
        Some(Value::Array(items)) if items.is_empty() => "No layer".to_owned(),
        None | Some(Value::Null) => "Every layer".to_owned(),
        Some(_) => {
            let on = chosen(value, names);
            if !names.is_empty() && names.iter().all(|n| on.contains(n)) && on.len() == names.len() {
                "Every layer".to_owned()
            } else {
                on.join(", ")
            }
        }
    }
}

/// The editor of a field of layers holding `value` (`None`: the file leaves
/// it out). `matrix`: for a mask, what the matrix gives it when left out
/// (offered as "From the matrix", which writes `null`). The new value, if
/// changed.
pub fn layers_field(ui: &mut Ui, value: Option<&Value>, options: &LayerOptions, matrix: Option<&[String]>) -> Option<Value> {
    let names = &options.names;
    let left_out = matches!(value, None | Some(Value::Null));
    let shown = match (left_out, matrix) {
        (true, Some(row)) => RichText::new(format!("From the matrix: {}", if row.is_empty() { "nothing".to_owned() } else { row.join(", ") })).weak(),
        _ => {
            let unknown: Vec<String> = chosen(value, names).into_iter().filter(|n| !names.contains(n)).collect();
            if unknown.is_empty() {
                RichText::new(summary(value, names))
            } else {
                RichText::new(format!("{} {}", icons::WARNING, summary(value, names))).color(ui.visuals().warn_fg_color)
            }
        }
    };
    let mut picked = None;
    let combo = egui::ComboBox::from_id_salt("layers")
        .selected_text(shown)
        .width(ui.available_width().min(240.0))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    combo.show_ui(ui, |ui| {
        if names.is_empty() {
            ui.weak("The project has no collision layers: add them in Project Settings (Collision Layers).");
            return;
        }
        // Left out: the boxes show what it is, the matrix's or every layer.
        let current = match (left_out, matrix) {
            (true, Some(row)) => row.to_vec(),
            _ => chosen(value, names),
        };
        ui.horizontal(|ui| {
            if ui.small_button("All").clicked() {
                picked = Some(Value::String("all".into()));
            }
            if ui.small_button("None").clicked() {
                picked = Some(Value::Array(Vec::new()));
            }
            if matrix.is_some() && !left_out && ui.small_button("From the matrix").on_hover_text("Take it out of the file: what the project's collision matrix says").clicked() {
                picked = Some(Value::Null);
            }
        });
        ui.separator();
        for name in names {
            let mut on = current.contains(name);
            if ui.checkbox(&mut on, name).changed() {
                let next: Vec<Value> =
                    names.iter().filter(|n| if *n == name { on } else { current.contains(n) }).map(|n| Value::String(n.clone())).collect();
                picked = Some(Value::Array(next));
            }
        }
        // Names the project doesn't have: shown to take out.
        for name in current.iter().filter(|n| !names.contains(n)) {
            let mut on = true;
            let label = RichText::new(format!("{} {name}", icons::WARNING)).color(ui.visuals().warn_fg_color);
            if ui.checkbox(&mut on, label).on_hover_text("Not one of the project's layers").changed() {
                let next = current.iter().filter(|n| *n != name).map(|n| Value::String(n.clone())).collect();
                picked = Some(Value::Array(next));
            }
        }
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> LayerOptions {
        LayerOptions {
            names: vec!["crate".into(), "level".into(), "player".into()],
            hits: BTreeMap::from([
                ("crate".into(), vec!["level".into(), "player".into()]),
                ("level".into(), vec!["crate".into(), "player".into()]),
                ("player".into(), vec!["crate".into(), "level".into()]),
            ]),
        }
    }

    #[test]
    fn a_left_out_mask_is_its_layers_row_of_the_matrix() {
        let o = options();
        assert_eq!(o.row(Some(&serde_json::json!(["player"]))), ["crate", "level"]);
        assert_eq!(o.row(Some(&serde_json::json!(["crate", "player"]))), ["crate", "level", "player"]);
        assert_eq!(o.row(None), ["crate", "level", "player"], "every layer: every row");
    }

    #[test]
    fn a_mask_goes_with_the_layers_of_its_name() {
        assert_eq!(layers_of_mask("mask").as_deref(), Some("layers"));
        assert_eq!(layers_of_mask("collision_mask").as_deref(), Some("collision_layers"));
        assert_eq!((layers_of_mask("layers"), layers_of_mask("unmask")), (None, None));
    }

    #[test]
    fn values_are_summed_up() {
        let names = options().names;
        assert_eq!(summary(Some(&serde_json::json!("all")), &names), "Every layer");
        assert_eq!(summary(Some(&serde_json::json!([])), &names), "No layer");
        assert_eq!(summary(Some(&serde_json::json!(["level", "player"])), &names), "level, player");
        assert_eq!(summary(Some(&serde_json::json!(["crate", "level", "player"])), &names), "Every layer");
    }
}
