//! Edits of an animation tree's file, as data: what the Animation Tree editor
//! and its settings in Properties ask for, made to a [`TreeFile`]. The text
//! the file is written as, comments and all, is the editor's to keep
//! (okami-webview `tree_text`).

use serde::{Deserialize, Serialize};

use crate::{
    machine::ANY,
    tree::{AmountTable, FeetTable, NodeTable, ParameterTable, PartTable, StrideTable, TestTable, TreeFile, TreeTransitionTable, state_place},
};

/// An edit of a tree. What has settings of its own is set whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TreeEdit {
    /// What's said of the whole tree.
    SetTree { clips: Option<String>, stride: Option<StrideTable>, feet: Option<FeetTable> },
    /// The node shown.
    SetRoot { node: String },
    /// A new node, or `node` as it's to be.
    SetNode { node: String, table: NodeTable },
    RenameNode { node: String, to: String },
    DeleteNode { node: String },
    SetParameter { parameter: String, table: ParameterTable },
    RenameParameter { parameter: String, to: String },
    DeleteParameter { parameter: String },
    SetState { node: String, state: String, part: PartTable },
    RenameState { node: String, state: String, to: String },
    DeleteState { node: String, state: String },
    SetInitial { node: String, state: String },
    /// `index`: one more than the last, for a new one.
    SetTransition { node: String, index: usize, table: TreeTransitionTable },
    DeleteTransition { node: String, index: usize },
    /// Where nodes (and states) are in the graph, as [`TreeFile::layout`] names them.
    Places { places: Vec<(String, [f32; 2])> },
}

/// A name an edit gives: what a file can write without quotes.
fn named(name: &str) -> Result<(), String> {
    let good = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if good { Ok(()) } else { Err(format!("`{name}`: letters, digits, _ and - only")) }
}

fn swap(name: &mut String, from: &str, to: &str) {
    if name == from {
        *name = to.to_owned();
    }
}

impl TreeFile {
    /// The edit made, or why it can't be (and then nothing's changed).
    /// The tree may not [`build`](Self::build) after it: a graph being made is
    /// seldom whole.
    pub fn apply(&mut self, edit: &TreeEdit) -> Result<(), String> {
        let missing = |what: &str, name: &str| format!("no {what} is named `{name}`");
        match edit {
            TreeEdit::SetTree { clips, stride, feet } => {
                (self.clips, self.stride, self.feet) = (clips.clone(), stride.clone(), feet.clone());
            }
            TreeEdit::SetRoot { node } => {
                self.nodes.get(node).ok_or_else(|| missing("node", node))?;
                self.root = node.clone();
            }
            TreeEdit::SetNode { node, table } => {
                named(node)?;
                self.nodes.insert(node.clone(), table.clone());
            }
            TreeEdit::RenameNode { node, to } => {
                named(to)?;
                if self.nodes.contains_key(to) {
                    return Err(format!("there's a node `{to}` already"));
                }
                let table = self.nodes.remove(node).ok_or_else(|| missing("node", node))?;
                self.nodes.insert(to.clone(), table);
                swap(&mut self.root, node, to);
                self.nodes.values_mut().for_each(|n| n.named_nodes(&mut |name| swap(name, node, to)));
                self.replace_places(|place| match place.split_once('/') {
                    Some((its, state)) if its == node => state_place(to, state),
                    None if place == *node => to.clone(),
                    _ => place,
                });
            }
            TreeEdit::DeleteNode { node } => {
                if self.root == *node {
                    return Err(format!("`{node}` is the one shown: show another first"));
                }
                self.nodes.remove(node).ok_or_else(|| missing("node", node))?;
                self.nodes.values_mut().for_each(|n| n.forget_node(node));
                self.layout.retain(|place, _| place.split('/').next() != Some(node));
            }
            TreeEdit::SetParameter { parameter, table } => {
                named(parameter)?;
                self.parameters.insert(parameter.clone(), table.clone());
            }
            TreeEdit::RenameParameter { parameter, to } => {
                named(to)?;
                if self.parameters.contains_key(to) {
                    return Err(format!("there's a parameter `{to}` already"));
                }
                let table = self.parameters.remove(parameter).ok_or_else(|| missing("parameter", parameter))?;
                self.parameters.insert(to.clone(), table);
                self.rename_uses(parameter, to);
            }
            TreeEdit::DeleteParameter { parameter } => {
                let uses = self.uses(parameter);
                if !uses.is_empty() {
                    return Err(format!("`{parameter}` is used by {}", uses.join(", ")));
                }
                self.parameters.remove(parameter).ok_or_else(|| missing("parameter", parameter))?;
            }
            TreeEdit::SetState { node, state, part } => {
                named(state)?;
                self.machine(node)?.1.insert(state.clone(), part.clone());
            }
            TreeEdit::RenameState { node, state, to } => {
                named(to)?;
                let (initial, states, transitions) = self.machine(node)?;
                if states.contains_key(to) {
                    return Err(format!("there's a state `{to}` already"));
                }
                let part = states.remove(state).ok_or_else(|| missing("state", state))?;
                states.insert(to.clone(), part);
                swap(initial, state, to);
                for t in transitions {
                    swap(&mut t.from, state, to);
                    swap(&mut t.to, state, to);
                }
                let (from, to) = (state_place(node, state), state_place(node, to));
                self.replace_places(|place| if place == from { to.clone() } else { place });
            }
            TreeEdit::DeleteState { node, state } => {
                let (initial, states, transitions) = self.machine(node)?;
                if initial == state {
                    return Err(format!("`{state}` is where it starts: start in another first"));
                }
                states.remove(state).ok_or_else(|| missing("state", state))?;
                transitions.retain(|t| t.from != *state && t.to != *state);
                self.layout.remove(&state_place(node, state));
            }
            TreeEdit::SetInitial { node, state } => {
                let (initial, states, _) = self.machine(node)?;
                states.get(state).ok_or_else(|| missing("state", state))?;
                *initial = state.clone();
            }
            TreeEdit::SetTransition { node, index, table } => {
                let (_, states, transitions) = self.machine(node)?;
                if let Some(name) = [&table.from, &table.to].into_iter().find(|n| !states.contains_key(*n) && **n != *ANY) {
                    return Err(missing("state", name));
                }
                match *index {
                    i if i < transitions.len() => transitions[i] = table.clone(),
                    i if i == transitions.len() => transitions.push(table.clone()),
                    _ => return Err("that transition is gone".into()),
                }
            }
            TreeEdit::DeleteTransition { node, index } => {
                let (_, _, transitions) = self.machine(node)?;
                if *index >= transitions.len() {
                    return Err("that transition is gone".into());
                }
                transitions.remove(*index);
            }
            TreeEdit::Places { places } => self.layout.extend(places.iter().cloned()),
        }
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    fn machine(&mut self, node: &str) -> Result<(&mut String, &mut std::collections::BTreeMap<String, PartTable>, &mut Vec<TreeTransitionTable>), String> {
        match self.nodes.get_mut(node) {
            Some(NodeTable::States { initial, states, transitions }) => Ok((initial, states, transitions)),
            _ => Err(format!("no node with states is named `{node}`")),
        }
    }

    fn replace_places(&mut self, renamed: impl Fn(String) -> String) {
        self.layout = std::mem::take(&mut self.layout).into_iter().map(|(place, at)| (renamed(place), at)).collect();
    }

    /// Who goes by parameter `parameter`: nodes by name, `[stride]`, `[feet]`.
    pub fn uses(&self, parameter: &str) -> Vec<String> {
        let mut file = self.clone();
        let mut uses = Vec::new();
        for (name, node) in &mut file.nodes {
            let mut found = false;
            node.named_parameters(&mut |p| found |= p == parameter);
            if found || node.tests().any(|when| when.contains_key(parameter)) {
                uses.push(format!("`{name}`"));
            }
        }
        if file.stride.is_some_and(|s| s.by == parameter) {
            uses.push("[stride]".into());
        }
        if file.feet.is_some_and(|f| f.when.contains_key(parameter)) {
            uses.push("[feet]".into());
        }
        uses
    }

    fn rename_uses(&mut self, from: &str, to: &str) {
        let tested = |when: &mut std::collections::BTreeMap<String, TestTable>| {
            if let Some(test) = when.remove(from) {
                when.insert(to.to_owned(), test);
            }
        };
        for node in self.nodes.values_mut() {
            node.named_parameters(&mut |p| swap(p, from, to));
            if let NodeTable::States { transitions, .. } = node {
                transitions.iter_mut().for_each(|t| tested(&mut t.when));
            }
        }
        if let Some(stride) = &mut self.stride {
            swap(&mut stride.by, from, to);
        }
        if let Some(feet) = &mut self.feet {
            tested(&mut feet.when);
        }
    }
}

impl NodeTable {
    /// Its parts that may be nodes: a blend's points, or states.
    pub fn parts(&self) -> Vec<&PartTable> {
        match self {
            Self::Blend { points, .. } | Self::Blend2d { points, .. } => points.iter().collect(),
            Self::States { states, .. } => states.values().collect(),
            _ => Vec::new(),
        }
    }

    /// Each node it names, to change.
    fn named_nodes(&mut self, each: &mut impl FnMut(&mut String)) {
        match self {
            Self::Clip { .. } => {}
            Self::Blend { points, .. } | Self::Blend2d { points, .. } => points.iter_mut().filter_map(|p| p.node.as_mut()).for_each(each),
            Self::States { states, .. } => states.values_mut().filter_map(|p| p.node.as_mut()).for_each(each),
            Self::Layer { base, over, .. } => {
                each(base);
                each(over);
            }
            Self::Look { base, .. } => each(base),
        }
    }

    /// Node `node` is gone: a blend's points of it too. (A state, or what a
    /// layer's made of, is left without: the graph says so.)
    fn forget_node(&mut self, node: &str) {
        if let Self::Blend { points, .. } | Self::Blend2d { points, .. } = self {
            points.retain(|p| p.node.as_deref() != Some(node));
        }
    }

    /// Each parameter it goes by (not those its transitions test), to change.
    fn named_parameters(&mut self, each: &mut impl FnMut(&mut String)) {
        let weighs = |weight: &mut AmountTable, each: &mut dyn FnMut(&mut String)| {
            if let AmountTable::Parameter(p) = weight {
                each(p);
            }
        };
        match self {
            Self::Clip { .. } | Self::States { .. } => {}
            Self::Blend { by, .. } | Self::Blend2d { by, .. } => each(by),
            Self::Layer { weight, .. } => weighs(weight, each),
            Self::Look { by, weight, .. } => {
                each(by);
                weighs(weight, each);
            }
        }
    }

    fn tests(&self) -> impl Iterator<Item = &std::collections::BTreeMap<String, TestTable>> {
        let transitions: &[TreeTransitionTable] = match self {
            Self::States { transitions, .. } => transitions,
            _ => &[],
        };
        transitions.iter().map(|t| &t.when)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
clips = "person.glb"
root = "body"
[stride]
by = "velocity"
feet = ["l", "r"]
[feet]
joints = ["l", "r"]
toes = ["tl", "tr"]
when = { grounded = true }
[parameters]
velocity = { from = "velocity" }
grounded = true
aim = 0
[nodes.ahead]
op = "clip"
clip = "Run"
moves = [0, 5]
[nodes.move]
op = "blend_2d"
by = "velocity"
points = [{ clip = "Idle", at = [0, 0] }, { clip = "Walk", at = [0, 1] }, { node = "ahead", at = [0, 5] }, { clip = "Right", at = [3, 0] }]
[nodes.feet]
op = "states"
initial = "move"
states = { move = { node = "move" }, fall = { clip = "Fall" } }
transitions = [{ from = "move", to = "fall", when = { grounded = false } }, { from = "fall", to = "move", when = { grounded = true } }]
[nodes.body]
op = "look"
base = "feet"
joints = ["head"]
by = "aim"
[layout]
move = [1, 2]
"feet/fall" = [3, 4]
"#;

    fn file() -> TreeFile {
        toml::from_str(FILE).unwrap()
    }

    /// Whatever's renamed, who names it follows: the tree is the same but for the names.
    #[test]
    fn renaming_keeps_the_tree_whole() {
        let mut file = file();
        for edit in [
            TreeEdit::RenameNode { node: "move".into(), to: "go".into() },
            TreeEdit::RenameNode { node: "feet".into(), to: "legs".into() },
            TreeEdit::RenameNode { node: "body".into(), to: "all".into() },
            TreeEdit::RenameState { node: "legs".into(), state: "fall".into(), to: "drop".into() },
            TreeEdit::RenameState { node: "legs".into(), state: "move".into(), to: "go".into() },
            TreeEdit::RenameParameter { parameter: "velocity".into(), to: "speed".into() },
            TreeEdit::RenameParameter { parameter: "grounded".into(), to: "stands".into() },
            TreeEdit::RenameParameter { parameter: "aim".into(), to: "looks".into() },
        ] {
            file.apply(&edit).unwrap();
            file.build().unwrap_or_else(|why| panic!("{edit:?}: {why}"));
        }
        assert_eq!(file.root, "all");
        assert_eq!(file.layout.keys().collect::<Vec<_>>(), ["go", "legs/drop"]);
        let taken = TreeEdit::RenameNode { node: "go".into(), to: "all".into() };
        assert!(file.apply(&taken).unwrap_err().contains("already"));
        assert!(file.apply(&TreeEdit::RenameNode { node: "go".into(), to: "a b".into() }).is_err());
    }

    #[test]
    fn what_is_deleted_takes_what_hung_on_it() {
        let mut file = file();
        file.apply(&TreeEdit::DeleteNode { node: "ahead".into() }).unwrap();
        assert_eq!(file.nodes["move"].parts().len(), 3, "its point in the blend too");
        file.apply(&TreeEdit::DeleteState { node: "feet".into(), state: "fall".into() }).unwrap();
        file.build().unwrap();
        assert!(!file.layout.contains_key("feet/fall"));
        for refused in [
            TreeEdit::DeleteNode { node: "body".into() },
            TreeEdit::DeleteState { node: "feet".into(), state: "move".into() },
            TreeEdit::DeleteParameter { parameter: "aim".into() },
        ] {
            let before = file.clone();
            assert!(file.apply(&refused).is_err(), "{refused:?}");
            assert_eq!(file, before);
        }
        assert_eq!(file.uses("velocity"), ["`move`", "[stride]"]);
        assert_eq!(file.uses("grounded"), ["[feet]"], "the transitions that waited for it went");
    }
}
