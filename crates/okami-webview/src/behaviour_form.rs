//! The Properties view's form for the node selected in the Behaviours view
//! (docs/design/behaviours.md): its name, what it does, and each pin: a
//! name pin's name (the scene's animations and machines chosen from tiles,
//! [`assets::part_field`]; a signal, an enum's word, a tag, an entity… from a drop-down), a value pin's constant or where it's wired from (✕ unwires
//! it). Each change is a [`BehaviourEdit`], made in the scene's text by the
//! Behaviours view.

use std::collections::HashMap;

use egui::{RichText, Ui};

use crate::{
    assets,
    behaviours::{BehaviourEdit, BehaviourItem, ItemPin},
    inside::PartKind,
};

/// The variable section's fields (not pin names: those have no spaces).
const VARIABLE: &str = "variable name";
const START: &str = "starting value";
const COMMENT: &str = "comment text";

pub struct BehaviourForm {
    item: BehaviourItem,
    /// What's being typed, by field (`name`, or a pin's name).
    typed: HashMap<String, String>,
    edits: Vec<BehaviourEdit>,
}

impl BehaviourForm {
    pub fn new(item: BehaviourItem) -> Self {
        let mut form = Self { item, typed: HashMap::new(), edits: Vec::new() };
        form.typed_from_item();
        form
    }

    fn typed_from_item(&mut self) {
        self.typed.clear();
        self.typed.insert(COMMENT.into(), self.item.comment.clone());
        if let Some(variable) = &self.item.variable {
            self.typed.insert(VARIABLE.into(), variable.name.clone());
            self.typed.insert(START.into(), variable.value.clone());
        }
        for pin in &self.item.pins {
            self.typed.insert(pin.name.clone(), pin.value.clone());
        }
    }

    /// The item again (the text changed): another node's typing goes.
    pub fn set_item(&mut self, item: BehaviourItem) {
        let same = item.behaviour == self.item.behaviour && item.node == self.item.node;
        let old = std::mem::replace(&mut self.item, item);
        if !same {
            self.typed_from_item();
            return;
        }
        // Fields whose value changed in the file take it; the rest keep what's typed.
        if old.comment != self.item.comment {
            self.typed.insert(COMMENT.into(), self.item.comment.clone());
        }
        if let Some(variable) = &self.item.variable {
            let before = old.variable.as_ref();
            if before.is_none_or(|v| v.name != variable.name) {
                self.typed.insert(VARIABLE.into(), variable.name.clone());
            }
            if before.is_none_or(|v| v.value != variable.value) {
                self.typed.insert(START.into(), variable.value.clone());
            }
        }
        for pin in &self.item.pins {
            if old.pins.iter().find(|p| p.name == pin.name).is_none_or(|p| p.value != pin.value) {
                self.typed.insert(pin.name.clone(), pin.value.clone());
            }
        }
    }

    pub fn take_edits(&mut self) -> Vec<BehaviourEdit> {
        std::mem::take(&mut self.edits)
    }

    fn set(&mut self, pin: &str, value: String) {
        let (behaviour, node) = (self.item.behaviour.clone(), self.item.node.clone());
        self.edits.push(BehaviourEdit::SetPin { behaviour, node, pin: pin.to_owned(), value });
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let item = self.item.clone();
        ui.heading(&item.title);
        ui.weak(format!("{} · in {}", item.op, item.behaviour));
        ui.weak(&item.doc);
        ui.add_space(6.0);
        // A note on the node (nodes have no names to show; this says why it's there).
        let typed = self.typed.entry(COMMENT.into()).or_default();
        let field = ui.add(egui::TextEdit::multiline(typed).hint_text("A comment, shown over the node").desired_rows(2).desired_width(f32::INFINITY));
        if field.lost_focus() && typed.trim() != item.comment {
            self.edits.push(BehaviourEdit::SetComment { behaviour: item.behaviour.clone(), node: item.node.clone(), text: typed.trim().to_owned() });
        }
        ui.add_space(6.0);
        egui::Grid::new("okami-behaviour-node").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            // A variable's node: the variable itself (there's no other list).
            if let Some(variable) = &item.variable {
                ui.label("Variable");
                ui.horizontal(|ui| {
                    let typed = self.typed.entry(VARIABLE.into()).or_default();
                    let field = ui.add(egui::TextEdit::singleline(typed).desired_width(160.0)).on_hover_text("Renamed: every node of it too");
                    if field.lost_focus() {
                        let to = typed.trim().to_owned();
                        if !to.is_empty() && to != variable.name {
                            self.edits.push(BehaviourEdit::RenameVariable { behaviour: item.behaviour.clone(), from: variable.name.clone(), to });
                        } else {
                            *typed = variable.name.clone();
                        }
                    }
                    // This node another variable's instead.
                    let others: Vec<String> = item.variables.iter().filter(|v| **v != variable.name).cloned().collect();
                    if !others.is_empty() {
                        ui.menu_button(okami_ui::icons::CHEVRON_DOWN.to_string(), |ui| {
                            for name in others {
                                if ui.button(&name).clicked() {
                                    self.set("var", name);
                                    ui.close();
                                }
                            }
                        })
                        .response
                        .on_hover_text("Make this node another variable's");
                    }
                });
                ui.end_row();
                ui.label("Starting value");
                let typed = self.typed.entry(START.into()).or_default();
                let field = ui.add(egui::TextEdit::singleline(typed).hint_text("0, true, [0, 1, 0], \"text\"").desired_width(160.0));
                if field.lost_focus() && typed.trim() != variable.value && !typed.trim().is_empty() {
                    self.edits.push(BehaviourEdit::SetVariable {
                        behaviour: item.behaviour.clone(),
                        name: variable.name.clone(),
                        value: typed.trim().to_owned(),
                    });
                }
                ui.end_row();
            }
            for pin in item.pins.iter().filter(|p| !(item.variable.is_some() && p.name == "var")) {
                let label = if pin.optional { format!("{} (optional)", pin.name) } else { pin.name.clone() };
                ui.label(label);
                ui.horizontal(|ui| {
                    if let Some(source) = &pin.wired {
                        ui.label(RichText::new(format!("← {source}")).monospace());
                        if ui.small_button(okami_ui::icons::CLOSE.to_string()).on_hover_text("Unwire it").clicked() {
                            self.set(&pin.name, String::new());
                        }
                        return;
                    }
                    // The scene's animations and machines: chosen like assets.
                    let part = match pin.name.as_str() {
                        "animation" if pin.text => Some((PartKind::Animation, &item.animations)),
                        "machine" if pin.text => Some((PartKind::Machine, &item.machines)),
                        _ => None,
                    };
                    if let Some((kind, names)) = part {
                        let value = (!pin.value.is_empty()).then_some(pin.value.as_str());
                        let none = pin.optional.then_some("none");
                        if let Some(chosen) = assets::part_field(ui, (&item.node, &pin.name), kind, value, names, none) {
                            let chosen = chosen.unwrap_or_default();
                            self.typed.insert(pin.name.clone(), chosen.clone());
                            self.set(&pin.name, chosen);
                        }
                        return;
                    }
                    // One of a list: a signal, an enum's word, a tag…
                    if pin.text && !pin.options.is_empty() {
                        if let Some(chosen) = choose(ui, (&item.node, &pin.name), pin) {
                            self.typed.insert(pin.name.clone(), chosen.clone());
                            self.set(&pin.name, chosen);
                        }
                        return;
                    }
                    let typed = self.typed.entry(pin.name.clone()).or_default();
                    let hint = if pin.text { "a name" } else { "2, [0, 1, 0], true, self, a variable" };
                    let field = ui.add(egui::TextEdit::singleline(typed).hint_text(hint).desired_width(160.0));
                    let submitted = field.lost_focus();
                    let value = typed.trim().to_owned();
                    if submitted && value != pin.value {
                        self.set(&pin.name, value);
                    }
                });
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        if ui.button(format!("{} Delete node", okami_ui::icons::TRASH)).clicked() {
            self.edits.push(BehaviourEdit::DeleteNode { behaviour: item.behaviour.clone(), node: item.node.clone() });
        }
    }
}

/// A drop-down of what `pin` can be, each with what it's for; what it is
/// now in red if it isn't one of them. The one picked (empty: left out).
fn choose(ui: &mut Ui, id: impl egui::AsIdSalt, pin: &ItemPin) -> Option<String> {
    let current = pin.options.iter().find(|o| o.name == pin.value);
    let shown = match current {
        Some(option) => RichText::new(&option.name),
        None if pin.value.is_empty() => RichText::new("none").weak(),
        None => RichText::new(&pin.value).color(ui.visuals().error_fg_color),
    };
    let mut picked = None;
    let combo = okami_ui::drop_down(id).selected_text(shown).width(160.0).show_ui(ui, |ui| {
        if pin.optional && ui.selectable_label(pin.value.is_empty(), "none").clicked() && !pin.value.is_empty() {
            picked = Some(String::new());
        }
        for option in &pin.options {
            let mut row = ui.selectable_label(option.name == pin.value, &option.name);
            if !option.doc.is_empty() {
                row = row.on_hover_text(&option.doc);
            }
            if row.clicked() && option.name != pin.value {
                picked = Some(option.name.clone());
            }
        }
    });
    match current {
        Some(option) if !option.doc.is_empty() => {
            combo.response.on_hover_text(&option.doc);
        }
        None if !pin.value.is_empty() => {
            combo.response.on_hover_text(format!("There's no {} called {}", pin.name, pin.value));
        }
        _ => {}
    }
    picked
}
