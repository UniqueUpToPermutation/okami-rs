//! The Properties view's form for what's selected in the Animation Tree
//! editor ([`crate::tree`]): a node, a state, a transition, a parameter, or
//! the tree itself. Each change is a [`TreeEdit`], which that editor makes.

use std::collections::BTreeMap;

use egui::{Align, DragValue, Layout, RichText, TextEdit, Ui, vec2};
use okami_animation::{
    Value,
    machine::ANY,
    tree::{
        AmountTable, FeetTable, Measured, MoreTable, NodeTable, ParameterTable, PartTable, StrideTable, TestTable, TreeTransitionTable,
        WithinTable,
    },
    tree_edit::TreeEdit,
};
use okami_ui::icons;

use crate::{
    settings_ui::{Form, Header, card, header, icon_button, name, section},
    tree::{TreeItem, TreeSelection, kind_of, starts_as},
};

/// The form, over the item the editor last sent.
pub struct TreeForm {
    item: TreeItem,
    /// What's being typed or dragged, until it's let go: whose field, and as it is.
    typed: Option<(String, String)>,
    dragged: Option<(String, f64)>,
    /// What a long list is narrowed by.
    filter: String,
    edits: Vec<TreeEdit>,
}

/// What a parameter's like: what can go by it.
#[derive(Clone, Copy, PartialEq)]
enum Like {
    Number,
    Pair,
    /// Anything.
    Any,
}

impl TreeForm {
    pub fn new(item: TreeItem) -> Self {
        Self { item, typed: None, dragged: None, filter: String::new(), edits: Vec::new() }
    }

    /// The item again (the text changed), or another.
    pub fn set_item(&mut self, item: TreeItem) {
        if item.selected != self.item.selected || item.path != self.item.path {
            (self.typed, self.dragged) = (None, None);
        }
        self.item = item;
    }

    pub fn take_edits(&mut self) -> Vec<TreeEdit> {
        std::mem::take(&mut self.edits)
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let file = self.item.file.clone();
        match self.item.selected.clone() {
            TreeSelection::Tree => self.tree(ui),
            TreeSelection::Node { node } => {
                if let Some(table) = file.nodes.get(&node) {
                    self.node(ui, &node, table.clone());
                }
            }
            TreeSelection::State { node, state } => {
                if let Some(NodeTable::States { initial, states, .. }) = file.nodes.get(&node)
                    && let Some(part) = states.get(&state)
                {
                    self.state(ui, &node, &state, part.clone(), *initial == state);
                }
            }
            TreeSelection::Transition { node, index } => {
                if let Some(NodeTable::States { states, transitions, .. }) = file.nodes.get(&node)
                    && let Some(t) = transitions.get(index)
                {
                    self.transition(ui, &node, index, t.clone(), states.keys().cloned().collect());
                }
            }
            TreeSelection::Parameter { parameter } => {
                if let Some(table) = file.parameters.get(&parameter) {
                    self.parameter(ui, &parameter, table.clone());
                }
            }
        }
    }

    fn header(&self, ui: &mut Ui, icon: char, title: &str, about: &str) {
        header(ui, &Header { icon: Some(icon), title, about: about.to_owned(), info: None, when: None });
        ui.add_space(8.0);
    }

    /// A text field: what it's become once it's left.
    fn text(&mut self, ui: &mut Ui, id: &str, now: &str) -> Option<String> {
        let mut text = self.typed.as_ref().filter(|(of, _)| of == id).map_or(now.to_owned(), |(_, text)| text.clone());
        let field = ui.add(TextEdit::singleline(&mut text).desired_width(f32::INFINITY));
        if field.changed() {
            self.typed = Some((id.to_owned(), text));
        }
        if !field.lost_focus() {
            return None;
        }
        let (_, text) = self.typed.take_if(|(of, _)| of == id)?;
        let text = text.trim().to_owned();
        (!text.is_empty() && text != now).then_some(text)
    }

    /// A number to drag or type: what it's become once it's let go.
    fn number(&mut self, ui: &mut Ui, id: &str, now: f32, range: std::ops::RangeInclusive<f64>, suffix: &str) -> Option<f32> {
        let now = (f64::from(now) * 1000.0).round() / 1000.0;
        let mut value = self.dragged.as_ref().filter(|(of, _)| of == id).map_or(now, |(_, value)| *value);
        let speed = (value.abs() * 0.01).clamp(0.01, 1.0);
        let drag = DragValue::new(&mut value).range(range).clamp_existing_to_range(false).speed(speed).max_decimals(2).suffix(suffix).update_while_editing(false);
        let drag = ui.add_sized([64.0, ui.spacing().interact_size.y], drag);
        if drag.changed() {
            self.dragged = Some((id.to_owned(), value));
        }
        if drag.dragged() || drag.has_focus() {
            return None;
        }
        let (_, value) = self.dragged.take_if(|(of, _)| of == id)?;
        (value != now).then_some(value as f32)
    }

    fn numbers(&mut self, ui: &mut Ui, id: &str, now: &Value) -> Option<Value> {
        let mut all = now.as_slice().to_vec();
        let mut changed = false;
        for (axis, x) in all.iter_mut().enumerate() {
            if let Some(to) = self.number(ui, &format!("{id} {axis}"), *x, -10000.0..=10000.0, "") {
                (*x, changed) = (to, true);
            }
        }
        changed.then(|| if let [x] = all[..] { Some(Value::number(x)) } else { Value::vector(&all) }).flatten()
    }

    /// One of `choices`: another picked. Many of them have a field to narrow them by.
    fn pick(&mut self, ui: &mut Ui, id: &str, current: &str, choices: &[(Option<char>, String)]) -> Option<String> {
        let mut picked = None;
        let width = ui.available_width();
        let shown = okami_ui::drop_down(id).selected_text(current).width(width).show_ui(ui, |ui| {
            if choices.len() > 12 {
                ui.add(TextEdit::singleline(&mut self.filter).hint_text("Find").desired_width(width - 16.0)).request_focus();
            }
            let wanted = self.filter.to_lowercase();
            for (icon, choice) in choices.iter().filter(|(_, c)| c.to_lowercase().contains(&wanted)) {
                let text = icon.map_or(choice.clone(), |icon| format!("{icon} {choice}"));
                if ui.selectable_label(choice == current, text).clicked() && choice != current {
                    picked = Some(choice.clone());
                    ui.close();
                }
            }
        });
        if shown.inner.is_none() && shown.response.clicked() || picked.is_some() {
            self.filter.clear();
        }
        picked
    }

    fn plain(choices: impl IntoIterator<Item = String>) -> Vec<(Option<char>, String)> {
        choices.into_iter().map(|c| (None, c)).collect()
    }

    fn joint(&mut self, ui: &mut Ui, id: &str, current: &str) -> Option<String> {
        if self.item.model.joints.is_empty() {
            return self.text(ui, id, current);
        }
        let joints = Self::plain(self.item.model.joints.clone());
        self.pick(ui, id, current, &joints)
    }

    fn by(&mut self, ui: &mut Ui, id: &str, current: &str, like: Like) -> Option<String> {
        let fits = |p: &ParameterTable| {
            let value = starts_as(p);
            match like {
                Like::Any => true,
                Like::Number => value.is_number(),
                Like::Pair => value.as_slice().len() == 2,
            }
        };
        let names = self.item.file.parameters.iter().filter(|(_, p)| fits(p)).map(|(name, _)| name.clone());
        let names = Self::plain(names);
        self.pick(ui, id, current, &names)
    }

    fn some_node(&mut self, ui: &mut Ui, id: &str, current: &str, but: &str) -> Option<String> {
        let nodes: Vec<_> = self.item.file.nodes.iter().filter(|(n, _)| *n != but).map(|(n, t)| (Some(kind_of(t).1), n.clone())).collect();
        self.pick(ui, id, current, &nodes)
    }

    fn clip(&mut self, ui: &mut Ui, id: &str, current: &str) -> Option<String> {
        if self.item.model.clips.is_empty() {
            return self.text(ui, id, current);
        }
        let clips = Self::plain(self.item.model.clips.iter().map(|c| c.name.clone()));
        self.pick(ui, id, current, &clips)
    }

    /// What a part plays: a node, or a clip. Whether it changed.
    fn plays(&mut self, ui: &mut Ui, id: &str, part: &mut PartTable, but: &str) -> bool {
        let nodes: Vec<_> = self.item.file.nodes.iter().filter(|(n, _)| *n != but).map(|(n, t)| (Some(kind_of(t).1), n.clone())).collect();
        let clip = icons::by_name("play-circle");
        let clips = self.item.model.clips.iter().map(|c| (clip, c.name.clone()));
        let all: Vec<_> = nodes.iter().cloned().chain(clips).collect();
        let current = crate::tree::plays(part).to_owned();
        let Some(picked) = self.pick(ui, id, &current, &all) else { return false };
        if nodes.iter().any(|(_, n)| *n == picked) {
            *part = PartTable { node: Some(picked), at: part.at, ..Default::default() };
        } else {
            (part.node, part.clip) = (None, Some(picked));
        }
        true
    }

    /// How a clip is played: whether that changed.
    fn played(&mut self, ui: &mut Ui, form: Form, id: &str, speed: &mut Option<f32>, looping: &mut Option<bool>, moves: Option<&mut Option<[f32; 2]>>) -> bool {
        let mut changed = false;
        form.row(ui, 0.0, |ui| name(ui, "Speed", "", false), |ui| {
            if let Some(to) = self.number(ui, &format!("{id} speed"), speed.unwrap_or(1.0), -10.0..=10.0, "×") {
                (*speed, changed) = ((to != 1.0).then_some(to), true);
            }
            let mut on = looping.unwrap_or(true);
            if ui.checkbox(&mut on, "Loops").changed() {
                (*looping, changed) = ((!on).then_some(false), true);
            }
        });
        if let Some(moves) = moves {
            let tip = "How fast the ground goes by under its feet, to the right and ahead, in m/s: its steps are then matched with the other clips'";
            form.row(ui, 0.0, |ui| name(ui, "Walks", tip, false), |ui| {
                let mut on = moves.is_some();
                if ui.checkbox(&mut on, "").changed() {
                    (*moves, changed) = (on.then_some([0.0, 1.0]), true);
                }
                if let Some(now) = *moves
                    && let Some(value) = Value::vector(&now)
                    && let Some(to) = self.numbers(ui, &format!("{id} moves"), &value)
                    && let &[x, y] = to.as_slice()
                {
                    (*moves, changed) = (Some([x, y]), true);
                }
            });
        }
        changed
    }

    fn weight(&mut self, ui: &mut Ui, form: Form, weight: &mut AmountTable) -> bool {
        const FIXED: &str = "A number";
        let mut changed = false;
        form.row(ui, 0.0, |ui| name(ui, "How much", "Of it there is: a number, or as a parameter says", false), |ui| {
            let current = match weight {
                AmountTable::Number(_) => FIXED.to_owned(),
                AmountTable::Parameter(by) => by.clone(),
            };
            let numbers = self.item.file.parameters.iter().filter(|(_, p)| starts_as(p).is_number()).map(|(n, _)| n.clone());
            let all = Self::plain([FIXED.to_owned()].into_iter().chain(numbers));
            if let Some(picked) = self.pick(ui, "weight", &current, &all) {
                *weight = if picked == FIXED { AmountTable::Number(1.0) } else { AmountTable::Parameter(picked) };
                changed = true;
            }
        });
        if let AmountTable::Number(x) = weight {
            form.row(ui, 1.0, |ui| name(ui, "Number", "0 to 1", false), |ui| {
                if let Some(to) = self.number(ui, "weight number", *x, 0.0..=1.0, "") {
                    (*x, changed) = (to, true);
                }
            });
        }
        changed
    }

    /// A list of joints, one a row.
    fn joints(&mut self, ui: &mut Ui, title: &str, about: &str, joints: &mut Vec<String>) -> bool {
        let mut changed = false;
        let add = section(ui, title, Some(about), |ui| icon_button(ui, icons::ADD, None).on_hover_text("Another joint").clicked());
        if add {
            let all = &self.item.model.joints;
            joints.push(all.iter().find(|j| !joints.contains(j)).cloned().unwrap_or_else(|| "joint".into()));
            changed = true;
        }
        card(ui, |ui| {
            let mut gone = None;
            for (i, joint) in joints.iter_mut().enumerate() {
                let removed = with_remove(ui, |ui| {
                    if let Some(to) = self.joint(ui, &format!("{title} {i}"), joint) {
                        (*joint, changed) = (to, true);
                    }
                });
                if removed {
                    gone = Some(i);
                }
            }
            if let Some(i) = gone {
                joints.remove(i);
                changed = true;
            }
        });
        changed
    }

    /// What has to hold, a row each. Whether it changed.
    fn conditions(&mut self, ui: &mut Ui, title: &str, about: &str, when: &mut BTreeMap<String, TestTable>) -> bool {
        let mut changed = false;
        let fresh = |p: &ParameterTable| match starts_as(p).as_bool() {
            Some(_) => TestTable::Is(true),
            None => TestTable::Within(WithinTable { above: Some(0.5), below: None }),
        };
        let left = self.item.file.parameters.iter().find(|(name, _)| !when.contains_key(*name)).map(|(name, p)| (name.clone(), fresh(p)));
        let add = section(ui, title, Some(about), |ui| {
            ui.add_enabled_ui(left.is_some(), |ui| icon_button(ui, icons::ADD, None).on_hover_text("Another condition").clicked()).inner
        });
        if let (true, Some((name, test))) = (add, left) {
            when.insert(name, test);
            changed = true;
        }
        for (parameter, test) in when.clone() {
            card(ui, |ui| {
                let removed = with_remove(ui, |ui| {
                    if let Some(to) = self.by(ui, &format!("{title} {parameter}"), &parameter, Like::Any)
                        && !when.contains_key(&to)
                    {
                        when.remove(&parameter);
                        when.insert(to.clone(), fresh(&self.item.file.parameters[&to]));
                        changed = true;
                    }
                });
                if removed {
                    when.remove(&parameter);
                    changed = true;
                }
                ui.horizontal(|ui| match test {
                    TestTable::Is(on) => {
                        for (is, text) in [(true, "Yes"), (false, "No")] {
                            if ui.selectable_label(on == is, text).clicked() && on != is {
                                when.insert(parameter.clone(), TestTable::Is(is));
                                changed = true;
                            }
                        }
                    }
                    TestTable::Within(mut within) => {
                        let mut edited = false;
                        for (text, limit) in [("Above", &mut within.above), ("Below", &mut within.below)] {
                            let mut on = limit.is_some();
                            if ui.checkbox(&mut on, text).changed() {
                                (*limit, edited) = (on.then_some(0.5), true);
                            }
                            if let Some(x) = limit
                                && let Some(to) = self.number(ui, &format!("{title} {parameter} {text}"), *x, -10000.0..=10000.0, "")
                            {
                                (*x, edited) = (to, true);
                            }
                        }
                        // (One with no limit at all always holds: it isn't one.)
                        if edited && (within.above.is_some() || within.below.is_some()) {
                            when.insert(parameter.clone(), TestTable::Within(within));
                            changed = true;
                        }
                    }
                });
            });
            ui.add_space(2.0);
        }
        changed
    }

    fn tree(&mut self, ui: &mut Ui) {
        let file = self.item.file.clone();
        let path = self.item.path.clone();
        let title = path.rsplit('/').next().unwrap_or_default();
        self.header(ui, icons::by_name("person").unwrap_or(icons::SYMBOL_STRUCTURE), title.strip_suffix(".animation.toml").unwrap_or(title), &path);
        let form = Form::new(ui);
        let (mut clips, mut stride, mut feet) = (file.clips.clone(), file.stride.clone(), file.feet.clone());
        let mut changed = false;
        card(ui, |ui| {
            let tip = "The .glb file its clips are in, in the content folder";
            form.row(ui, 0.0, |ui| name(ui, "Model", tip, false), |ui| {
                if let Some(to) = self.text(ui, "clips", clips.as_deref().unwrap_or_default()) {
                    (clips, changed) = (Some(to), true);
                }
            });
            form.row(ui, 0.0, |ui| name(ui, "Output", "The node that's shown", false), |ui| {
                if let Some(node) = self.some_node(ui, "root", &file.root, "") {
                    self.edits.push(TreeEdit::SetRoot { node });
                }
            });
        });
        let joints = &self.item.model.joints;
        let guess = |sides: [&str; 2]| {
            sides.map(|like| joints.iter().find(|j| j.to_lowercase().contains(like)).or(joints.first()).cloned().unwrap_or_else(|| like.to_owned()))
        };
        let (feet_guess, toes_guess) = (guess(["foot_l", "foot_r"]), guess(["ball_l", "ball_r"]));

        let mut on = stride.is_some();
        let switched = section(ui, "Matched steps", Some("Clips that walk are all at the same point of their step, as fast as the character goes"), |ui| ui.checkbox(&mut on, "").changed());
        if switched {
            let pair = file.parameters.iter().find(|(_, p)| starts_as(p).as_slice().len() == 2).map(|(name, _)| name.clone());
            stride = on.then(|| StrideTable { by: pair.unwrap_or_default(), feet: feet_guess.clone() });
            changed = true;
        }
        if let Some(stride) = &mut stride {
            card(ui, |ui| {
                form.row(ui, 0.0, |ui| name(ui, "Velocity", "The parameter that's how fast it goes: to its right, and ahead", false), |ui| {
                    if let Some(to) = self.by(ui, "stride by", &stride.by, Like::Pair) {
                        (stride.by, changed) = (to, true);
                    }
                });
                for (side, foot) in ["Left foot", "Right foot"].into_iter().zip(&mut stride.feet) {
                    form.row(ui, 0.0, |ui| name(ui, side, "", false), |ui| {
                        if let Some(to) = self.joint(ui, &format!("stride {side}"), foot) {
                            (*foot, changed) = (to, true);
                        }
                    });
                }
            });
        }

        let mut on = feet.is_some();
        let switched = section(ui, "Feet on the ground", Some("Put down, they stay where they are, on slopes and stairs too"), |ui| ui.checkbox(&mut on, "").changed());
        if switched {
            feet = on.then(|| FeetTable { joints: feet_guess, toes: toes_guess, when: BTreeMap::new() });
            changed = true;
        }
        if let Some(feet) = &mut feet {
            card(ui, |ui| {
                let rows = ["Left ankle", "Right ankle", "Left toes", "Right toes"];
                for (side, joint) in rows.into_iter().zip(feet.joints.iter_mut().chain(&mut feet.toes)) {
                    form.row(ui, 0.0, |ui| name(ui, side, "", false), |ui| {
                        if let Some(to) = self.joint(ui, &format!("feet {side}"), joint) {
                            (*joint, changed) = (to, true);
                        }
                    });
                }
            });
            changed |= self.conditions(ui, "Only while", "Not in the air, say", &mut feet.when);
        }
        if changed {
            self.edits.push(TreeEdit::SetTree { clips, stride, feet });
        }
    }

    fn node(&mut self, ui: &mut Ui, node: &str, mut table: NodeTable) {
        let (kind, icon) = kind_of(&table);
        self.header(ui, icon, node, kind);
        let form = Form::new(ui);
        let mut changed = false;
        card(ui, |ui| {
            form.row(ui, 0.0, |ui| name(ui, "Name", "", false), |ui| {
                if let Some(to) = self.text(ui, "name", node) {
                    self.edits.push(TreeEdit::RenameNode { node: node.to_owned(), to });
                }
            });
            match &mut table {
                NodeTable::Clip { clip, speed, looping, moves } => {
                    form.row(ui, 0.0, |ui| name(ui, "Clip", "", false), |ui| {
                        if let Some(to) = self.clip(ui, "clip", clip) {
                            (*clip, changed) = (to, true);
                        }
                    });
                    changed |= self.played(ui, form, "clip", speed, looping, Some(moves));
                }
                NodeTable::Blend { by, .. } | NodeTable::Blend2d { by, .. } => {
                    let like = if kind == "blend" { Like::Number } else { Like::Pair };
                    form.row(ui, 0.0, |ui| name(ui, "By", "The parameter that says where between its points it is", false), |ui| {
                        if let Some(to) = self.by(ui, "by", by, like) {
                            (*by, changed) = (to, true);
                        }
                    });
                }
                NodeTable::States { initial, states, .. } => {
                    form.row(ui, 0.0, |ui| name(ui, "Starts in", "", false), |ui| {
                        let states = Self::plain(states.keys().cloned());
                        if let Some(to) = self.pick(ui, "initial", initial, &states) {
                            self.edits.push(TreeEdit::SetInitial { node: node.to_owned(), state: to });
                        }
                    });
                }
                NodeTable::Layer { base, over, weight, .. } => {
                    for (what, tip, part) in [("Base", "What's under it", base), ("Over", "What's laid over the base", over)] {
                        form.row(ui, 0.0, |ui| name(ui, what, tip, false), |ui| {
                            if let Some(to) = self.some_node(ui, what, part, node) {
                                (*part, changed) = (to, true);
                            }
                        });
                    }
                    changed |= self.weight(ui, form, weight);
                }
                NodeTable::Look { base, by, weight, .. } => {
                    form.row(ui, 0.0, |ui| name(ui, "Base", "What's turned", false), |ui| {
                        if let Some(to) = self.some_node(ui, "base", base, node) {
                            (*base, changed) = (to, true);
                        }
                    });
                    form.row(ui, 0.0, |ui| name(ui, "By", "How far to its right it looks, in degrees", false), |ui| {
                        if let Some(to) = self.by(ui, "by", by, Like::Number) {
                            (*by, changed) = (to, true);
                        }
                    });
                    changed |= self.weight(ui, form, weight);
                }
            }
        });
        let strides = self.item.file.stride.as_ref().map(|s| s.by.clone());
        match &mut table {
            NodeTable::Blend { points, .. } => changed |= self.points(ui, form, node, points, strides.is_some()),
            // (By the character's velocity, where a point is says how fast its clip walks.)
            NodeTable::Blend2d { by, points } => changed |= self.points(ui, form, node, points, strides.is_some_and(|s| s != *by)),
            NodeTable::Layer { joints, .. } => changed |= self.joints(ui, "Joints", "These, and all that hang from them", joints),
            NodeTable::Look { joints, .. } => changed |= self.joints(ui, "Joints", "Each turned by as much, from the lowest up", joints),
            _ => {}
        }
        if changed {
            self.edits.push(TreeEdit::SetNode { node: node.to_owned(), table });
        }
        if node != self.item.file.root {
            self.delete(ui, "Delete node", TreeEdit::DeleteNode { node: node.to_owned() });
        }
    }

    fn points(&mut self, ui: &mut Ui, form: Form, node: &str, points: &mut Vec<PartTable>, walks: bool) -> bool {
        let mut changed = false;
        let add = section(ui, "Points", Some("What plays alone where; between them, they're blended"), |ui| {
            icon_button(ui, icons::ADD, None).on_hover_text("Another point").clicked()
        });
        if add && let Some(last) = points.last().cloned() {
            let at = last.at.and_then(|at| {
                let mut at = at.as_slice().to_vec();
                *at.last_mut()? += 1.0;
                if let [x] = at[..] { Some(Value::number(x)) } else { Value::vector(&at) }
            });
            points.push(PartTable { at, ..last });
            changed = true;
        }
        let mut gone = None;
        let last = points.len() == 1;
        for (i, point) in points.iter_mut().enumerate() {
            let id = format!("{node} point {i}");
            card(ui, |ui| {
                if with_remove(ui, |ui| changed |= self.plays(ui, &id, point, node)) && !last {
                    gone = Some(i);
                }
                form.row(ui, 0.0, |ui| name(ui, "At", "Where the parameter has to be for only this", false), |ui| {
                    if let Some(at) = point.at
                        && let Some(to) = self.numbers(ui, &format!("{id} at"), &at)
                    {
                        (point.at, changed) = (Some(to), true);
                    }
                });
                if point.clip.is_some() {
                    let PartTable { speed, looping, moves, .. } = point;
                    changed |= self.played(ui, form, &id, speed, looping, walks.then_some(moves));
                }
            });
            ui.add_space(2.0);
        }
        if let Some(i) = gone {
            points.remove(i);
            changed = true;
        }
        changed
    }

    fn state(&mut self, ui: &mut Ui, node: &str, state: &str, mut part: PartTable, initial: bool) {
        self.header(ui, icons::by_name("circle-large").unwrap_or(icons::CIRCLE_FILLED), state, &format!("state of {node}"));
        let form = Form::new(ui);
        let mut changed = false;
        card(ui, |ui| {
            form.row(ui, 0.0, |ui| name(ui, "Name", "", false), |ui| {
                if let Some(to) = self.text(ui, "name", state) {
                    self.edits.push(TreeEdit::RenameState { node: node.to_owned(), state: state.to_owned(), to });
                }
            });
            form.row(ui, 0.0, |ui| name(ui, "Plays", "A node, or a clip", false), |ui| changed |= self.plays(ui, "plays", &mut part, node));
            if part.clip.is_some() {
                let strides = self.item.file.stride.is_some();
                let PartTable { speed, looping, moves, .. } = &mut part;
                changed |= self.played(ui, form, "state", speed, looping, strides.then_some(moves));
            }
            form.row(ui, 0.0, |ui| name(ui, "Starts here", "", false), |ui| {
                let mut on = initial;
                if ui.add_enabled(!initial, egui::Checkbox::new(&mut on, "")).changed() {
                    self.edits.push(TreeEdit::SetInitial { node: node.to_owned(), state: state.to_owned() });
                }
            });
        });
        if changed {
            self.edits.push(TreeEdit::SetState { node: node.to_owned(), state: state.to_owned(), part });
        }
        if !initial {
            self.delete(ui, "Delete state", TreeEdit::DeleteState { node: node.to_owned(), state: state.to_owned() });
        }
    }

    fn transition(&mut self, ui: &mut Ui, node: &str, index: usize, mut t: TreeTransitionTable, states: Vec<String>) {
        const ANYWHERE: &str = "Any state";
        let from = if t.from == ANY { ANYWHERE } else { &t.from }.to_owned();
        self.header(ui, icons::ARROW_SWAP, &format!("{from} to {}", t.to), &format!("transition of {node}"));
        let form = Form::new(ui);
        let mut changed = false;
        card(ui, |ui| {
            form.row(ui, 0.0, |ui| name(ui, "From", "", false), |ui| {
                let all = Self::plain([ANYWHERE.to_owned()].into_iter().chain(states.iter().cloned()));
                if let Some(to) = self.pick(ui, "from", &from, &all) {
                    (t.from, changed) = (if to == ANYWHERE { ANY.to_owned() } else { to }, true);
                }
            });
            form.row(ui, 0.0, |ui| name(ui, "To", "", false), |ui| {
                if let Some(to) = self.pick(ui, "to", &t.to, &Self::plain(states.iter().cloned())) {
                    (t.to, changed) = (to, true);
                }
            });
            form.row(ui, 0.0, |ui| name(ui, "Blends over", "", false), |ui| {
                if let Some(to) = self.number(ui, "duration", t.duration, 0.0..=60.0, " s") {
                    (t.duration, changed) = (to, true);
                }
            });
            let tip = "Once the state's clip ends: one that doesn't loop";
            form.row(ui, 0.0, |ui| name(ui, "At its end", tip, false), |ui| {
                changed |= ui.add_enabled(t.from != ANY || t.on_finish, egui::Checkbox::new(&mut t.on_finish, "")).changed();
            });
        });
        changed |= self.conditions(ui, "When", "All of them", &mut t.when);
        if changed {
            self.edits.push(TreeEdit::SetTransition { node: node.to_owned(), index, table: t });
        }
        self.delete(ui, "Delete transition", TreeEdit::DeleteTransition { node: node.to_owned(), index });
    }

    fn parameter(&mut self, ui: &mut Ui, parameter: &str, table: ParameterTable) {
        self.header(ui, icons::SYMBOL_PARAMETER, parameter, "parameter");
        let form = Form::new(ui);
        let value = starts_as(&table);
        let more = match table {
            ParameterTable::Value(value) => MoreTable { value: Some(value), from: None, smooth: 0.0 },
            ParameterTable::More(more) => more,
        };
        let mut new = more.clone();
        card(ui, |ui| {
            form.row(ui, 0.0, |ui| name(ui, "Name", "", false), |ui| {
                if let Some(to) = self.text(ui, "name", parameter) {
                    self.edits.push(TreeEdit::RenameParameter { parameter: parameter.to_owned(), to });
                }
            });
            const SOURCES: [(&str, Option<Measured>); 4] = [
                ("The game", None),
                ("Its velocity", Some(Measured::Velocity)),
                ("Its speed", Some(Measured::Speed)),
                ("Its turning", Some(Measured::Turning)),
            ];
            let tip = "The game (`TreeValues`), or measured from how the character moves: m/s to its right and ahead, m/s, or degrees a second to its right";
            form.row(ui, 0.0, |ui| name(ui, "Set by", tip, false), |ui| {
                let now = SOURCES.iter().find(|s| s.1 == more.from).map_or("", |s| s.0);
                if let Some(to) = self.pick(ui, "from", now, &Self::plain(SOURCES.map(|s| s.0.to_owned()))) {
                    new.from = SOURCES.iter().find(|s| s.0 == to).and_then(|s| s.1);
                    new.value = new.from.is_none().then_some(value);
                }
            });
            if more.from.is_none() {
                const KINDS: [&str; 3] = ["Number", "Pair of numbers", "Yes or no"];
                let now = if value.as_bool().is_some() { 2 } else { value.as_slice().len() - 1 };
                form.row(ui, 0.0, |ui| name(ui, "Kind", "", false), |ui| {
                    if let Some(to) = self.pick(ui, "kind", KINDS[now.min(2)], &Self::plain(KINDS.map(str::to_owned))) {
                        new.value = match KINDS.iter().position(|k| *k == to) {
                            Some(0) => Some(Value::number(0.0)),
                            Some(1) => Value::vector(&[0.0, 0.0]),
                            _ => Some(Value::bool(false)),
                        };
                    }
                });
                form.row(ui, 0.0, |ui| name(ui, "Starts as", "", false), |ui| match value.as_bool() {
                    Some(mut on) => {
                        if ui.checkbox(&mut on, "").changed() {
                            new.value = Some(Value::bool(on));
                        }
                    }
                    None => {
                        if let Some(to) = self.numbers(ui, "value", &value) {
                            new.value = Some(to);
                        }
                    }
                });
            }
            if value.as_bool().is_none() {
                form.row(ui, 0.0, |ui| name(ui, "Smoothed", "How long it takes to go most of the way to what it's set to", false), |ui| {
                    if let Some(to) = self.number(ui, "smooth", more.smooth, 0.0..=60.0, " s") {
                        new.smooth = to;
                    }
                });
            }
        });
        if new != more {
            let table = match new {
                MoreTable { value: Some(value), from: None, smooth: 0.0 } => ParameterTable::Value(value),
                more => ParameterTable::More(more),
            };
            self.edits.push(TreeEdit::SetParameter { parameter: parameter.to_owned(), table });
        }
        let uses = self.item.file.uses(parameter);
        if uses.is_empty() {
            self.delete(ui, "Delete parameter", TreeEdit::DeleteParameter { parameter: parameter.to_owned() });
        } else {
            ui.add_space(12.0);
            ui.label(format!("Used by {}", uses.join(", ").replace('`', "")));
        }
    }

    fn delete(&mut self, ui: &mut Ui, text: &str, edit: TreeEdit) {
        ui.add_space(16.0);
        if ui.button(RichText::new(format!("{} {text}", icons::TRASH))).clicked() {
            self.edits.push(edit);
        }
    }
}

/// A row with a × at its right: whether it was clicked.
fn with_remove(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) -> bool {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        let removed = icon_button(ui, icons::CLOSE, None).on_hover_text("Remove").clicked();
        ui.with_layout(Layout::left_to_right(Align::Center), contents);
        removed
    })
    .inner
}
