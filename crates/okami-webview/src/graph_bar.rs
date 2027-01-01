//! The bar over a scene's graphs, one shown at a time (the State Machines and
//! Behaviours views), like the Timeline's: which is shown, a + for another, and
//! behind a gear what's seldom changed, its name and deleting it.

use egui::{Align, Key, Label, Layout, Popup, PopupCloseBehavior, RichText, TextEdit, Ui, vec2};
use okami_ui::icons;

use crate::settings_ui::icon_button;

/// What was asked for in the bar.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum BarAction {
    /// Show this one.
    Pick(String),
    Add,
    /// The one shown, to a name that isn't taken.
    Rename(String),
    /// The one shown.
    Delete,
}

/// What a view calls its graphs.
pub(crate) struct Kind {
    /// "state machine".
    pub name: &'static str,
    /// What goes with one deleted.
    pub delete: &'static str,
}

/// The graph shown, picked from `names`; + and the gear. `typed`: its name as
/// being typed, kept by the view.
pub(crate) fn graph_bar(ui: &mut Ui, kind: &Kind, shown: Option<&str>, names: &[String], typed: &mut Option<String>) -> Option<BarAction> {
    let mut action = None;
    let text = match shown {
        Some(name) => RichText::new(name).strong(),
        None => RichText::new(format!("No {}", kind.name)).weak(),
    };
    okami_ui::drop_down(kind.name).selected_text(text).show_ui(ui, |ui| {
        for name in names {
            if ui.selectable_label(shown == Some(name), name).clicked() && shown != Some(name) {
                action = Some(BarAction::Pick(name.clone()));
            }
        }
    });
    if icon_button(ui, icons::ADD, None).on_hover_text(format!("A new {}", kind.name)).clicked() {
        action = Some(BarAction::Add);
    }
    let Some(shown) = shown else { return action };
    let gear = icon_button(ui, icons::by_name("gear").unwrap_or('⚙'), None).on_hover_text(format!("This {}: rename or delete it", kind.name));
    let menu = Popup::menu(&gear).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label("Name");
            let mut name = typed.clone().unwrap_or_else(|| shown.to_owned());
            let field = ui.add(TextEdit::singleline(&mut name).desired_width(150.0));
            if field.changed() {
                *typed = Some(name);
            }
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                ui.close();
            }
        });
        ui.separator();
        if ui.button(format!("{} Delete {}", icons::TRASH, kind.name)).on_hover_text(kind.delete).clicked() {
            *typed = None;
            action = Some(BarAction::Delete);
            ui.close();
        }
    });
    // Typed, and closed (by Enter, or a click elsewhere): it counts.
    if menu.is_none()
        && let Some(to) = typed.take()
    {
        let to = to.trim();
        if !to.is_empty() && !names.iter().any(|n| n == to) {
            action = action.or(Some(BarAction::Rename(to.to_owned())));
        }
    }
    action
}

/// At the bar's right: fit the graph in view (`true`: clicked), and how it's
/// used, in a tooltip.
pub(crate) fn graph_bar_end(ui: &mut Ui, how: &[(&str, &str)]) -> bool {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let fit = icon_button(ui, icons::by_name("screen-full").unwrap_or('⛶'), None).on_hover_text("Fit the graph in view").clicked();
        ui.add(Label::new(RichText::new(icons::INFO).weak()).selectable(false)).on_hover_ui(|ui| {
            egui::Grid::new("how").num_columns(2).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
                for (does, what) in how {
                    ui.label(RichText::new(*does).strong());
                    ui.label(*what);
                    ui.end_row();
                }
            });
        });
        fit
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name typed counts as the gear's menu closes, if nobody else has it.
    #[test]
    fn a_name_typed_is_taken_as_the_menu_closes() {
        let ctx = egui::Context::default();
        let names = ["door".to_owned(), "gate".to_owned()];
        let kind = Kind { name: "state machine", delete: "" };
        for (typed, expected) in [
            (None, None),
            (Some(" hatch "), Some(BarAction::Rename("hatch".into()))),
            (Some("gate"), None),
            (Some("door"), None),
            (Some("  "), None),
        ] {
            let mut typed = typed.map(str::to_owned);
            let mut action = None;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                action = action.take().or(graph_bar(ui, &kind, Some("door"), &names, &mut typed));
            });
            output.textures_delta.clear();
            assert_eq!((action, typed), (expected, None));
        }
    }
}
