//! The Properties view's form for what's selected in the State Machines
//! view (docs/design/state-machines.md §6): a state (its name, initial,
//! the animations it plays) or a transition (from, to, what fires it, its
//! blend, its own animation). Each change is a [`MachineEdit`], made in
//! the scene's text by the extension.

use egui::Ui;

use okami_animation::edit::MachineEdit;

use crate::{
    assets,
    inside::PartKind,
    machines::MachineItem,
};

/// The form, over the item the State Machines view last sent.
pub struct MachineForm {
    item: MachineItem,
    /// A state's name and a transition's trigger, as being typed.
    name: String,
    trigger: String,
    edits: Vec<MachineEdit>,
}

/// Which item: a state by name, a transition by index (what's typed stays
/// while the same one is shown again).
fn identity(item: &MachineItem) -> (String, String) {
    match item {
        MachineItem::State { machine, name, .. } => (machine.clone(), format!("state {name}")),
        MachineItem::Transition { machine, index, .. } => (machine.clone(), format!("transition {index}")),
    }
}

impl MachineForm {
    pub fn new(item: MachineItem) -> Self {
        let mut form = Self { item: item.clone(), name: String::new(), trigger: String::new(), edits: Vec::new() };
        form.typed_from(&item);
        form
    }

    fn typed_from(&mut self, item: &MachineItem) {
        match item {
            MachineItem::State { name, .. } => self.name = name.clone(),
            MachineItem::Transition { trigger, .. } => self.trigger = trigger.clone().unwrap_or_default(),
        }
    }

    /// The item again (the text changed): what's typed into another item's
    /// fields goes.
    pub fn set_item(&mut self, item: MachineItem) {
        if identity(&item) != identity(&self.item) {
            self.typed_from(&item);
        }
        self.item = item;
    }

    pub fn take_edits(&mut self) -> Vec<MachineEdit> {
        std::mem::take(&mut self.edits)
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        match self.item.clone() {
            MachineItem::State { machine, name, initial, animations, all_animations } => {
                ui.heading(format!("State · {machine}"));
                ui.add_space(4.0);
                egui::Grid::new("okami-machine-state").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Name");
                    let field = ui.text_edit_singleline(&mut self.name);
                    if field.lost_focus() {
                        let to = self.name.trim().to_owned();
                        if !to.is_empty() && to != name {
                            self.edits.push(MachineEdit::RenameState { machine: machine.clone(), name: name.clone(), to });
                        } else {
                            self.name = name.clone();
                        }
                    }
                    ui.end_row();
                    ui.label("Initial");
                    let mut on = initial;
                    let toggle = ui.add_enabled(!initial, egui::Checkbox::new(&mut on, "starts here"));
                    if toggle.clicked() && on {
                        self.edits.push(MachineEdit::SetInitial { machine: machine.clone(), state: name.clone() });
                    }
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.label("Plays");
                if all_animations.is_empty() {
                    ui.weak("The scene has no animations yet: make one in the Timeline.");
                }
                // Each a field (chosen like an asset, ✕ removes it), then one to add another.
                let mut list = animations.clone();
                let mut changed = false;
                let free = |list: &[String], keep: Option<&str>| -> Vec<String> {
                    all_animations.iter().filter(|a| Some(a.as_str()) == keep || !list.contains(a)).cloned().collect()
                };
                for (i, current) in animations.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let names = free(&list, Some(current));
                        let width = (ui.available_width() - 30.0).max(120.0);
                        ui.allocate_ui(egui::vec2(width, 30.0), |ui| {
                            if let Some(Some(chosen)) = assets::part_field(ui, ("state-animation", i), PartKind::Animation, Some(current), &names, None) {
                                list[i] = chosen;
                                changed = true;
                            }
                        });
                        if ui.small_button(okami_ui::icons::CLOSE.to_string()).on_hover_text("Stop playing it here").clicked() {
                            list.retain(|a| a != current);
                            changed = true;
                        }
                    });
                }
                let addable = free(&list, None);
                if !addable.is_empty()
                    && let Some(Some(chosen)) = assets::part_field(ui, "state-animation-add", PartKind::Animation, None, &addable, Some("add an animation…"))
                {
                    list.push(chosen);
                    changed = true;
                }
                if changed {
                    self.edits.push(MachineEdit::SetAnimations { machine: machine.clone(), name: name.clone(), animations: list });
                }
                ui.add_space(8.0);
                if ui.button(format!("{} Delete state", okami_ui::icons::TRASH)).on_hover_text("Its transitions go too").clicked() {
                    self.edits.push(MachineEdit::DeleteState { machine: machine.clone(), name: name.clone() });
                }
            }
            MachineItem::Transition { machine, index, from, to, trigger, on_finish, duration, animation, states, all_animations } => {
                ui.heading(format!("Transition · {machine}"));
                ui.add_space(4.0);
                let set = |edits: &mut Vec<MachineEdit>, change: &dyn Fn(&mut MachineEdit)| {
                    let mut edit = MachineEdit::SetTransition {
                        machine: machine.clone(),
                        index,
                        from: None,
                        to: None,
                        trigger: None,
                        on_finish: None,
                        duration: None,
                        animation: None,
                    };
                    change(&mut edit);
                    edits.push(edit);
                };
                egui::Grid::new("okami-machine-transition").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("From");
                    let mut froms = vec!["*".to_owned()];
                    froms.extend(states.iter().cloned());
                    if let Some(picked) = pick(ui, "okami-transition-from", &from, &froms, |s| if s == "*" { "any state".into() } else { s.into() }) {
                        set(&mut self.edits, &|e| if let MachineEdit::SetTransition { from, .. } = e { *from = Some(picked.clone()) });
                    }
                    ui.end_row();
                    ui.label("To");
                    if let Some(picked) = pick(ui, "okami-transition-to", &to, &states, |s| s.into()) {
                        set(&mut self.edits, &|e| if let MachineEdit::SetTransition { to, .. } = e { *to = Some(picked.clone()) });
                    }
                    ui.end_row();
                    ui.label("When");
                    ui.vertical(|ui| {
                        let mut finishing = on_finish;
                        let can_finish = from != "*";
                        if ui.add_enabled(can_finish, egui::Checkbox::new(&mut finishing, "its state's animations end")).changed() {
                            set(&mut self.edits, &|e| if let MachineEdit::SetTransition { on_finish, .. } = e { *on_finish = Some(finishing) });
                        }
                        if !finishing {
                            ui.horizontal(|ui| {
                                ui.label("trigger");
                                let field = ui.text_edit_singleline(&mut self.trigger);
                                if field.lost_focus() {
                                    let typed = self.trigger.trim().to_owned();
                                    if !typed.is_empty() && Some(&typed) != trigger.as_ref() {
                                        set(&mut self.edits, &|e| if let MachineEdit::SetTransition { trigger, .. } = e { *trigger = Some(typed.clone()) });
                                    } else {
                                        self.trigger = trigger.clone().unwrap_or_default();
                                    }
                                }
                            });
                        }
                    });
                    ui.end_row();
                    ui.label("Blend");
                    let mut seconds = duration;
                    let drag = ui.add(egui::DragValue::new(&mut seconds).range(0.0..=60.0).speed(0.01).suffix(" s"));
                    // Written when let go (or typed), one edit a change.
                    if (drag.drag_stopped() || (drag.changed() && !drag.dragged())) && seconds != duration {
                        set(&mut self.edits, &|e| if let MachineEdit::SetTransition { duration, .. } = e { *duration = Some(seconds) });
                    }
                    ui.end_row();
                    ui.label("Plays");
                    let none = Some("nothing (a blend)");
                    if let Some(value) = assets::part_field(ui, ("transition-animation", index), PartKind::Animation, animation.as_deref(), &all_animations, none) {
                        set(&mut self.edits, &|e| if let MachineEdit::SetTransition { animation, .. } = e { *animation = Some(value.clone()) });
                    }
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.weak(if animation.is_some() {
                    "Its animation fades in over the blend, plays to its end, then the target state starts."
                } else {
                    "The state's animations fade into the target's over the blend (0: a cut)."
                });
                ui.add_space(8.0);
                if ui.button(format!("{} Delete transition", okami_ui::icons::TRASH)).clicked() {
                    self.edits.push(MachineEdit::DeleteTransition { machine: machine.clone(), index });
                }
            }
        }
    }
}

/// A drop-down of `choices` (shown by `label`) at `current`: the one
/// picked, if it changed.
fn pick(ui: &mut Ui, id: &str, current: &str, choices: &[String], label: impl Fn(&str) -> String) -> Option<String> {
    let mut picked = None;
    egui::ComboBox::from_id_salt(id).selected_text(label(current)).show_ui(ui, |ui| {
        for choice in choices {
            if ui.selectable_label(choice == current, label(choice)).clicked() && choice != current {
                picked = Some(choice.clone());
            }
        }
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_item_again_keeps_what_is_typed() {
        let item = |name: &str| MachineItem::State {
            machine: "door".into(),
            name: name.into(),
            initial: false,
            animations: vec![],
            all_animations: vec!["shut".into()],
        };
        let mut form = MachineForm::new(item("closed"));
        form.name = "clos".into();
        form.set_item(item("closed"));
        assert_eq!(form.name, "clos");
        form.set_item(item("open"));
        assert_eq!(form.name, "open", "another state: its own name");
    }
}
