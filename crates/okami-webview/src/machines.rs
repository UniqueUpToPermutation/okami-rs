//! The **State Machines** view (docs/design/state-machines.md §6): VS
//! Code's bottom panel, in a tab of its own beside the Timeline. It shows
//! one state machine of the active scene editor's `.scene.toml` at a time
//! on the graph canvas the other graph views use
//! ([`okami_ui::canvas::GraphCanvas`]): a node per state (★ when initial,
//! its animations under its name), an output row per transition leaving
//! it (its trigger, or *on finish*; its blend; its own animation) wired to
//! its target; a node *any state* for the transitions from any.
//!
//! - The bar: pick a machine, add (＋), rename (its name's field), delete;
//!   **Preview**: ▶ plays the machine from its initial state in the scene
//!   editor's viewport (this view runs it, `MachinePlayer`, and sends what
//!   to show each frame: `layers`); a button per trigger, live when the
//!   current state answers it; ■ stops (the playhead again).
//! - The graph: drag states (their `place`); the background's menu adds a
//!   state; a state's menu makes it initial, adds a transition from it, or
//!   deletes it. Clicking a state or a transition's row selects it, its
//!   settings in the Properties view (`select { item }`). While previewing,
//!   the current state and the running transition are lit; double-clicking
//!   a state enters it.
//!
//! The view only reads the text; every change is asked of the extension by
//! kind, which makes it in the text (tools/okami-vscode/sceneText.js
//! `editMachine`), one edit of the scene editor's document:
//!
//! ```text
//! extension ──scene { file, text, time, animation } · clear──▶ State Machines
//!           ◀──machine_edit { edit } · layers { layers } · time { seconds, animation }
//!              · select { item? } · undo · redo──
//! ```

use egui::{Color32, Pos2, Sense, Stroke, Ui, pos2, vec2};
use okami_animation::{Clip, Machine, MachinePlayer, Machines, machine::{ANY, TransitionTable}};
use okami_protocol::scene::ShownLayer;
use okami_ui::{
    canvas::{
        CanvasNode, CanvasText, CanvasViewer, CanvasWire, GraphCanvas, NodeFrame, NodeHeader, NodeState, PinLook,
        PinShape, ROW_HEIGHT, node_stroke,
    },
    icons,
};
use serde::{Deserialize, Serialize};

use crate::history::{self, HistoryRequest};

/// Where a new state goes when it has no `place`: one after another.
const STEP: f32 = 240.0;
/// The longest step a preview takes (a stalled frame doesn't jump).
const LONGEST_STEP: f32 = 0.1;

/// What the extension posts (the Timeline's messages).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MachinesMessage {
    Scene {
        file: String,
        text: String,
        #[serde(default)]
        time: f32,
        #[serde(default)]
        animation: Option<String>,
    },
    Clear,
    /// Show this machine (the content browser asked).
    Show { name: String },
    #[serde(other)]
    Unknown,
}

/// A change to the scene's machines, as sceneText.js's `editMachine` takes
/// it. A transition is its index among its machine's, in file order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MachineEdit {
    AddMachine { name: String },
    /// Its table, and its states' and transitions' `machine`.
    RenameMachine { name: String, to: String },
    /// With its states and transitions.
    DeleteMachine { name: String },
    SetInitial { machine: String, state: String },
    AddState { machine: String, name: String, place: [f32; 2] },
    /// Its table, and the transitions' and the machine's names for it.
    RenameState { machine: String, name: String, to: String },
    /// With its transitions.
    DeleteState { machine: String, name: String },
    SetAnimations { machine: String, name: String, animations: Vec<String> },
    /// States moved: each name's place.
    Places { machine: String, places: Vec<(String, [f32; 2])> },
    AddTransition { machine: String, from: String, to: String, trigger: String },
    /// What's given changes (`trigger: null`, `animation: null`: none;
    /// a trigger takes `on_finish` away, and the other way).
    SetTransition {
        machine: String,
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_finish: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration: Option<f32>,
        // `Some(None)`: none (null); absent: unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
        animation: Option<Option<String>>,
    },
    DeleteTransition { machine: String, index: usize },
}

/// `Option<Option<T>>` as absent / `null` / a value.
mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, T: Serialize>(value: &Option<Option<T>>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(inner) => inner.serialize(s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

/// The selected state or transition, for the Properties view: everything
/// its settings need.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MachineItem {
    State {
        machine: String,
        name: String,
        initial: bool,
        animations: Vec<String>,
        /// The scene's animations, to pick from.
        all_animations: Vec<String>,
    },
    Transition {
        machine: String,
        index: usize,
        from: String,
        to: String,
        trigger: Option<String>,
        on_finish: bool,
        duration: f32,
        animation: Option<String>,
        /// The machine's states, to pick from.
        states: Vec<String>,
        all_animations: Vec<String>,
    },
}

/// What the view asks of the extension.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MachinesRequest {
    MachineEdit { edit: MachineEdit },
    /// Show these in the scene editor (a preview's frame).
    Layers { layers: Vec<ShownLayer> },
    /// Show the playhead again (the preview stopped).
    Time { seconds: f32, animation: String },
    Select { item: Option<MachineItem> },
    /// A state was double-clicked: open the Properties view on it.
    ShowProperties,
}

/// What's selected in the shown machine.
#[derive(Debug, Clone, PartialEq)]
enum Selection {
    State(String),
    /// An index among the machine's transitions.
    Transition(usize),
}

/// A preview under way: the machine (by name) and where it is.
#[derive(Debug, Clone)]
struct Preview {
    machine: String,
    player: MachinePlayer,
}

/// The State Machines view.
pub struct MachinesApp {
    file: Option<String>,
    tables: Machines,
    clips: Vec<Clip>,
    /// The machines as they play (`Err`: why the file's don't: shown, no
    /// preview).
    built: Result<Vec<Machine>, String>,
    /// The machine shown, by name.
    shown: Option<String>,
    /// Its name as being typed.
    name_edit: String,
    canvas: GraphCanvas,
    /// Each node's place (the shown machine's states, then *any state*).
    places: Vec<Pos2>,
    /// The places as the file has them, to tell what was moved.
    settled: Vec<Pos2>,
    selected: Option<Selection>,
    preview: Option<Preview>,
    /// The scene editor's playhead, shown again when a preview stops.
    playhead: (f32, Option<String>),
    /// The last `select` sent (sent again only when it changes).
    last_select: Option<String>,
    fit_pending: bool,
    outgoing: Vec<String>,
}

impl Default for MachinesApp {
    fn default() -> Self {
        Self::new()
    }
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

impl MachinesApp {
    pub fn new() -> Self {
        Self {
            file: None,
            tables: Machines::default(),
            clips: Vec::new(),
            built: Ok(Vec::new()),
            shown: None,
            name_edit: String::new(),
            canvas: GraphCanvas::new("okami-machines"),
            places: Vec::new(),
            settled: Vec::new(),
            selected: None,
            preview: None,
            playhead: (0.0, None),
            last_select: None,
            fit_pending: true,
            outgoing: Vec::new(),
        }
    }

    pub fn receive(&mut self, json: &str) {
        match serde_json::from_str::<MachinesMessage>(json) {
            Ok(MachinesMessage::Scene { file, text, time, animation }) => {
                if self.file.as_deref() != Some(file.as_str()) {
                    self.fit_pending = true;
                    self.selected = None;
                    self.stop_preview();
                }
                self.file = Some(file);
                self.playhead = (time, animation);
                self.read(&text);
            }
            Ok(MachinesMessage::Show { name }) => self.pick(name),
            Ok(MachinesMessage::Clear) => {
                self.stop_preview();
                *self = Self { outgoing: std::mem::take(&mut self.outgoing), ..Self::new() };
                self.send_select();
            }
            _ => {}
        }
    }

    /// Show machine `name` (if the scene has it).
    fn pick(&mut self, name: String) {
        if self.shown.as_ref() == Some(&name) || !self.machine_names().contains(&name) {
            return;
        }
        self.stop_preview();
        self.shown = Some(name.clone());
        self.name_edit = name;
        self.selected = None;
        self.fit_pending = true;
        self.lay_out();
        self.send_select();
    }

    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outgoing)
    }

    fn ask(&mut self, request: MachinesRequest) {
        self.outgoing.push(json(&request));
    }

    fn edit(&mut self, edit: MachineEdit) {
        self.ask(MachinesRequest::MachineEdit { edit });
    }

    /// The scene's machines and animations from its text (what doesn't read
    /// is shown, the last machines kept).
    fn read(&mut self, text: &str) {
        let table: toml::Table = match text.parse() {
            Ok(table) => table,
            Err(e) => {
                self.built = Err(toml::de::Error::message(&e).to_owned());
                return;
            }
        };
        let mut head = toml::Table::new();
        for key in ["machine", "state", "transition"] {
            if let Some(value) = table.get(key) {
                head.insert(key.to_owned(), value.clone());
            }
        }
        match toml::Value::Table(head).try_into::<Machines>() {
            Ok(tables) => self.tables = tables,
            Err(e) => {
                self.built = Err(e.message().to_owned());
                return;
            }
        }
        self.clips = crate::timeline::read(text).map(|r| r.clips).unwrap_or_default();
        self.built = self.tables.build(&self.clips);
        let names = self.machine_names();
        if self.shown.as_ref().is_none_or(|s| !names.contains(s)) {
            self.shown = names.first().cloned();
            self.fit_pending = true;
        }
        self.name_edit = self.shown.clone().unwrap_or_default();
        self.lay_out();
        // A preview of a machine that changed: on from the same state, if
        // it's still there.
        if let Some(preview) = &self.preview {
            let state = self.player_state_name();
            match self.machine(&preview.machine) {
                Some(machine) => {
                    let mut player = MachinePlayer::new(machine);
                    if let Some(at) = state.and_then(|s| machine.states.iter().position(|x| x.name == s)) {
                        player.enter(machine, at);
                    }
                    self.preview.as_mut().expect("checked").player = player;
                }
                None => self.stop_preview(),
            }
        }
        self.send_select();
    }

    fn machine_names(&self) -> Vec<String> {
        self.tables.machines.iter().map(|m| m.name.clone()).collect()
    }

    /// The built machine called `name` (none while the file's don't check).
    fn machine(&self, name: &str) -> Option<&Machine> {
        self.built.as_ref().ok()?.iter().find(|m| m.name == name)
    }

    /// The shown machine's state names, in file order.
    fn states(&self) -> Vec<String> {
        let Some(shown) = &self.shown else { return Vec::new() };
        self.tables.states.iter().filter(|s| &s.machine == shown).map(|s| s.name.clone()).collect()
    }

    /// The shown machine's transitions, in file order.
    fn transitions(&self) -> Vec<&TransitionTable> {
        let Some(shown) = &self.shown else { return Vec::new() };
        self.tables.transitions.iter().filter(|t| &t.machine == shown).collect()
    }

    fn initial(&self) -> Option<String> {
        let shown = self.shown.as_ref()?;
        let table = self.tables.machines.iter().find(|m| &m.name == shown)?;
        table.initial.clone().or_else(|| self.states().first().cloned())
    }

    /// Whether the shown machine has transitions from any state (then a
    /// node holds them).
    fn has_any(&self) -> bool {
        self.transitions().iter().any(|t| t.from == ANY)
    }

    /// Each node's place: the file's, else one after another; *any state*
    /// left of them all.
    fn lay_out(&mut self) {
        let Some(shown) = self.shown.clone() else {
            self.places.clear();
            self.settled.clear();
            return;
        };
        let mut places: Vec<Pos2> = self
            .tables
            .states
            .iter()
            .filter(|s| s.machine == shown)
            .enumerate()
            .map(|(i, s)| s.place.map_or(pos2(i as f32 * STEP, 0.0), |[x, y]| pos2(x, y)))
            .collect();
        if self.has_any() {
            let left = places.iter().map(|p| p.x).fold(0.0, f32::min);
            let any = self.places.get(places.len()).copied().unwrap_or(pos2(left - STEP, -120.0));
            places.push(any);
        }
        self.settled = places.clone();
        self.places = places;
    }

    /// The name of the state the preview is in.
    fn player_state_name(&self) -> Option<String> {
        let preview = self.preview.as_ref()?;
        let machine = self.machine(&preview.machine)?;
        Some(machine.states.get(preview.player.state)?.name.clone())
    }

    fn start_preview(&mut self) {
        let Some(shown) = self.shown.clone() else { return };
        let Some(machine) = self.machine(&shown) else { return };
        if machine.states.is_empty() {
            return;
        }
        let player = MachinePlayer::new(machine);
        self.preview = Some(Preview { machine: shown, player });
    }

    /// Stop a preview: the scene editor shows its playhead again.
    fn stop_preview(&mut self) {
        if self.preview.take().is_some() {
            let (seconds, animation) = self.playhead.clone();
            self.ask(MachinesRequest::Time { seconds, animation: animation.unwrap_or_else(|| okami_animation::MAIN.to_owned()) });
        }
    }

    /// A preview's frame: on by `dt`, and what to show sent.
    fn step_preview(&mut self, dt: f32) {
        let Some(preview) = &self.preview else { return };
        let Some(machine) = self.machine(&preview.machine).cloned() else { return };
        let preview = self.preview.as_mut().expect("checked");
        preview.player.advance(&machine, dt.clamp(0.0, LONGEST_STEP));
        let layers = preview
            .player
            .layers(&machine)
            .into_iter()
            .filter_map(|l| {
                let name = self.clips.get(l.clip)?.animation.name.clone();
                Some(ShownLayer { animation: name, time: l.time, weight: l.weight })
            })
            .collect();
        self.ask(MachinesRequest::Layers { layers });
    }

    /// The preview takes transition `i` (its row's ▶).
    fn take(&mut self, i: usize) {
        let Some(preview) = &self.preview else { return };
        let Some(machine) = self.machine(&preview.machine).cloned() else { return };
        self.preview.as_mut().expect("checked").player.take(&machine, i);
    }

    /// The selection as Properties shows it.
    fn item(&self) -> Option<MachineItem> {
        let machine = self.shown.clone()?;
        let all_animations: Vec<String> = self.clips.iter().map(|c| c.animation.name.clone()).collect();
        match self.selected.as_ref()? {
            Selection::State(name) => {
                let table = self.tables.states.iter().find(|s| s.machine == machine && &s.name == name)?;
                Some(MachineItem::State {
                    initial: self.initial().as_ref() == Some(name),
                    name: name.clone(),
                    animations: table.animations.clone(),
                    all_animations,
                    machine,
                })
            }
            Selection::Transition(index) => {
                let t = (*self.transitions().get(*index)?).clone();
                Some(MachineItem::Transition {
                    index: *index,
                    from: t.from,
                    to: t.to,
                    trigger: t.trigger,
                    on_finish: t.on_finish,
                    duration: t.duration,
                    animation: t.animation,
                    states: self.states(),
                    all_animations,
                    machine,
                })
            }
        }
    }

    /// Tell Properties what's selected, when that changed.
    fn send_select(&mut self) {
        let request = MachinesRequest::Select { item: self.item() };
        let text = json(&request);
        if self.last_select.as_ref() != Some(&text) {
            self.last_select = Some(text.clone());
            self.outgoing.push(text);
        }
    }

    /// A name not yet taken, from `base`.
    fn unique(taken: &[String], base: &str) -> String {
        (1..).map(|i| if i == 1 { base.to_owned() } else { format!("{base} {i}") }).find(|n| !taken.contains(n)).expect("endless")
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        match history::shortcuts(ui.ctx()) {
            (true, _) => self.outgoing.push(json(&HistoryRequest::Undo)),
            (_, true) => self.outgoing.push(json(&HistoryRequest::Redo)),
            _ => {}
        }
        if self.preview.is_some() {
            let dt = ui.input(|i| i.stable_dt);
            self.step_preview(dt);
            ui.ctx().request_repaint();
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if self.file.is_none() {
                ui.weak("Open a scene (a .scene.toml) to edit its state machines.");
                return;
            }
            self.bar(ui);
            if let Err(error) = &self.built {
                ui.colored_label(Color32::from_rgb(230, 110, 90), format!("{} {error}", icons::WARNING));
            }
            ui.separator();
            if self.shown.is_none() {
                ui.weak("This scene has no state machines: ＋ adds one.");
                return;
            }
            self.graph(ui);
        });
        self.send_select();
    }

    fn bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let names = self.machine_names();
            let mut picked = None;
            egui::ComboBox::from_id_salt("okami-machine")
                .selected_text(self.shown.clone().unwrap_or_else(|| "No machine".into()))
                .show_ui(ui, |ui| {
                    for name in &names {
                        if ui.selectable_label(self.shown.as_ref() == Some(name), name).clicked() {
                            picked = Some(name.clone());
                        }
                    }
                });
            if let Some(name) = picked {
                self.pick(name);
            }
            if ui.button(icons::ADD.to_string()).on_hover_text("Add a state machine").clicked() {
                let name = Self::unique(&names, "machine");
                self.shown = Some(name.clone());
                self.edit(MachineEdit::AddMachine { name });
            }
            if let Some(shown) = self.shown.clone() {
                let field = ui.add(egui::TextEdit::singleline(&mut self.name_edit).desired_width(120.0)).on_hover_text("Its name");
                if field.lost_focus() && self.name_edit.trim() != shown && !self.name_edit.trim().is_empty() {
                    let to = self.name_edit.trim().to_owned();
                    if !names.contains(&to) {
                        self.shown = Some(to.clone());
                        self.edit(MachineEdit::RenameMachine { name: shown.clone(), to });
                    } else {
                        self.name_edit = shown.clone();
                    }
                }
                if ui.button(icons::TRASH.to_string()).on_hover_text("Delete this machine, its states and transitions").clicked() {
                    self.stop_preview();
                    self.edit(MachineEdit::DeleteMachine { name: shown });
                }
                ui.separator();
                self.preview_bar(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⛶").on_hover_text("Show the whole machine").clicked() {
                        self.fit_pending = true;
                    }
                });
            }
        });
    }

    fn preview_bar(&mut self, ui: &mut Ui) {
        let Some(shown) = self.shown.clone() else { return };
        let playable = self.machine(&shown).is_some_and(|m| !m.states.is_empty());
        match self.preview.clone() {
            None => {
                let start = ui.add_enabled(playable, egui::Button::new("▶ Preview"));
                if start.on_hover_text("Play the machine from its initial state in the scene editor").clicked() {
                    self.start_preview();
                }
            }
            Some(preview) => {
                if ui.button("■").on_hover_text("Stop: the scene editor shows the Timeline's playhead again").clicked() {
                    self.stop_preview();
                    return;
                }
                if ui.button("⟲").on_hover_text("From the initial state again").clicked() {
                    self.start_preview();
                }
                let Some(machine) = self.machine(&preview.machine).cloned() else { return };
                let player = preview.player;
                let state = &machine.states[player.state].name;
                let status = match (player.running, player.progress(&machine)) {
                    (Some(r), Some(p)) => {
                        format!("{state} → {} {:.0}%", machine.states[machine.transitions[r.transition].to].name, p * 100.0)
                    }
                    _ => format!("{state} · {:.1} s", player.time),
                };
                // As wide as it can get (the longest names, three digits), so
                // what's after it doesn't move as it counts.
                let longest = machine.states.iter().map(|s| s.name.as_str()).max_by_key(|n| n.chars().count()).unwrap_or("");
                let font = egui::TextStyle::Body.resolve(ui.style());
                let color = ui.visuals().strong_text_color();
                let widest = [format!("{longest} → {longest} 100%"), format!("{longest} · 000.0 s")]
                    .map(|t| ui.painter().layout_no_wrap(t, font.clone(), color).size().x)
                    .into_iter()
                    .fold(0.0, f32::max);
                let (rect, _) = ui.allocate_exact_size(vec2(widest, ui.spacing().interact_size.y), Sense::hover());
                ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, status, font, color);
                ui.weak("▶ on a transition takes it");
            }
        }
    }

    fn graph(&mut self, ui: &mut Ui) {
        let Some(shown) = self.shown.clone() else { return };
        let states = self.states();
        let transitions: Vec<TransitionTable> = self.transitions().into_iter().cloned().collect();
        let any = self.has_any();
        if self.places.len() != states.len() + usize::from(any) {
            self.lay_out();
        }
        if self.fit_pending && !self.places.is_empty() {
            let mut bounds = egui::Rect::NOTHING;
            for p in &self.places {
                bounds = bounds.union(egui::Rect::from_min_size(*p, vec2(180.0, 90.0)));
            }
            self.canvas.set_view_rect(bounds.expand(40.0));
            self.fit_pending = false;
        }
        // Each node's outgoing transitions (indices), and where each goes.
        let node_of = |name: &str| if name == ANY { any.then_some(states.len()) } else { states.iter().position(|s| s == name) };
        let mut leaving: Vec<Vec<usize>> = vec![Vec::new(); states.len() + usize::from(any)];
        for (i, t) in transitions.iter().enumerate() {
            if let Some(n) = node_of(&t.from) {
                leaving[n].push(i);
            }
        }
        let preview = self.preview.as_ref().filter(|p| p.machine == shown).map(|p| p.player);
        let built = self.machine(&shown).cloned();
        let current = preview.zip(built.as_ref()).map(|(p, m)| m.states[p.state].name.clone());
        // A built transition's index is the table's among its machine's (both in file order).
        let running = preview.and_then(|p| p.running).map(|r| r.transition);
        // While previewing, each transition the preview could take now (its ▶ live).
        let live: Option<Vec<bool>> = preview.zip(built.as_ref()).map(|(p, m)| {
            (0..transitions.len()).map(|i| i < m.transitions.len() && { p }.take(m, i)).collect()
        });

        let mut nodes: Vec<CanvasNode> = (0..leaving.len())
            .map(|n| {
                let name = states.get(n).map_or(ANY, String::as_str);
                let selected = self.selected == Some(Selection::State(name.to_owned()));
                CanvasNode {
                    selected,
                    min_size: vec2(150.0, 0.0),
                    ..CanvasNode::new(
                        egui::Id::unique(("okami-machine-state", &shown, name)),
                        self.places[n],
                        usize::from(n < states.len()),
                        leaving[n].len(),
                    )
                }
            })
            .collect();
        let accent = Color32::from_rgb(120, 200, 120);
        let mut wires = Vec::new();
        for (n, out) in leaving.iter().enumerate() {
            for (k, &i) in out.iter().enumerate() {
                let Some(to) = node_of(&transitions[i].to).filter(|&to| to < states.len()) else { continue };
                let mut wire = CanvasWire::pins((n, k), (to, 0));
                if running == Some(i) {
                    wire.stroke = Some(Stroke::new(3.0, accent));
                } else if self.selected == Some(Selection::Transition(i)) {
                    wire.stroke = Some(Stroke::new(2.5, ui.visuals().selection.stroke.color));
                }
                wires.push(wire);
            }
        }
        let initial = self.initial();
        let animations_of = |name: &str| {
            self.tables.states.iter().find(|s| s.machine == shown && s.name == name).map(|s| s.animations.join(", ")).unwrap_or_default()
        };
        let mut viewer = Viewer {
            states: &states,
            subtitles: states.iter().map(|s| animations_of(s)).collect(),
            transitions: &transitions,
            leaving: &leaving,
            initial: initial.as_deref(),
            current: current.as_deref(),
            running,
            live: live.as_deref(),
            selected: self.selected.clone(),
            places: &self.places,
            accent,
            actions: Vec::new(),
        };
        let response = self.canvas.show(ui, &mut nodes, &wires, &mut viewer);
        let actions = std::mem::take(&mut viewer.actions);
        for (place, node) in self.places.iter_mut().zip(&nodes) {
            *place = node.pos;
        }
        match response.clicked {
            Some((n, _)) => {
                let name = states.get(n).cloned().unwrap_or_else(|| ANY.to_owned());
                let double = ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary));
                if double && n < states.len() {
                    self.enter(n);
                }
                if name != ANY {
                    self.selected = Some(Selection::State(name));
                    if response.double_clicked.is_some() {
                        self.send_select();
                        self.outgoing.push(json(&MachinesRequest::ShowProperties));
                    }
                }
            }
            None if response.background_clicked => self.selected = None,
            None => {}
        }
        for action in actions {
            self.act(action, &shown, &states);
        }
        self.report_moves(ui, &shown, &states);
    }

    /// Enter state `n` of the preview.
    fn enter(&mut self, n: usize) {
        let Some(preview) = &self.preview else { return };
        let Some(machine) = self.machine(&preview.machine).cloned() else { return };
        self.preview.as_mut().expect("checked").player.enter(&machine, n);
    }

    fn act(&mut self, action: Action, machine: &str, states: &[String]) {
        let machine = machine.to_owned();
        match action {
            Action::Select(selection) => self.selected = Some(selection),
            Action::Take(i) => self.take(i),
            Action::AddState(at) => {
                let name = Self::unique(states, "state");
                self.selected = Some(Selection::State(name.clone()));
                self.edit(MachineEdit::AddState { machine, name, place: [at.x.round(), at.y.round()] });
            }
            Action::SetInitial(state) => self.edit(MachineEdit::SetInitial { machine, state }),
            Action::AddTransition { from, to } => {
                let taken: Vec<String> = self.tables.triggers(&machine).into_iter().map(str::to_owned).collect();
                let trigger = Self::unique(&taken, &format!("to {to}"));
                self.selected = Some(Selection::Transition(self.transitions().len()));
                self.edit(MachineEdit::AddTransition { machine, from, to, trigger });
            }
            Action::DeleteState(name) => {
                self.selected = None;
                self.edit(MachineEdit::DeleteState { machine, name });
            }
            Action::DeleteTransition(index) => {
                self.selected = None;
                self.edit(MachineEdit::DeleteTransition { machine, index });
            }
        }
    }

    /// States let go of somewhere new: their places written.
    fn report_moves(&mut self, ui: &Ui, machine: &str, states: &[String]) {
        if ui.input(|i| i.pointer.any_down()) {
            return;
        }
        let moved: Vec<(String, [f32; 2])> = states
            .iter()
            .enumerate()
            .filter(|&(n, _)| self.settled.get(n).is_none_or(|was| was.distance(self.places[n]) > 0.5))
            .map(|(n, name)| (name.clone(), [self.places[n].x.round(), self.places[n].y.round()]))
            .collect();
        // *Any state* isn't in the file: its place is only kept here.
        if let (Some(any), true) = (self.places.get(states.len()).copied(), self.settled.len() > states.len()) {
            self.settled[states.len()] = any;
        }
        if moved.is_empty() {
            return;
        }
        for (n, _) in states.iter().enumerate() {
            if let Some(settled) = self.settled.get_mut(n) {
                *settled = self.places[n];
            }
        }
        self.edit(MachineEdit::Places { machine: machine.to_owned(), places: moved });
    }
}

/// What the graph asked for.
enum Action {
    Select(Selection),
    AddState(Pos2),
    SetInitial(String),
    AddTransition { from: String, to: String },
    DeleteState(String),
    DeleteTransition(usize),
    /// The preview takes this transition (its row's ▶).
    Take(usize),
}

/// The room a transition's ▶ takes in its row, previewing or not.
const TAKE_WIDTH: f32 = 22.0;

/// The canvas's view of a machine: states, their transitions' rows.
struct Viewer<'a> {
    states: &'a [String],
    subtitles: Vec<String>,
    transitions: &'a [TransitionTable],
    /// Each node's transitions (indices into `transitions`).
    leaving: &'a [Vec<usize>],
    initial: Option<&'a str>,
    /// The preview's state, and its running transition.
    current: Option<&'a str>,
    running: Option<usize>,
    /// While previewing: which transitions it could take now.
    live: Option<&'a [bool]>,
    selected: Option<Selection>,
    places: &'a [Pos2],
    accent: Color32,
    actions: Vec<Action>,
}

impl Viewer<'_> {
    fn name(&self, node: usize) -> &str {
        self.states.get(node).map_or(ANY, String::as_str)
    }

    /// A transition's row: its trigger (or *on finish*), blend and animation.
    fn label(&self, i: usize) -> String {
        let t = &self.transitions[i];
        let mut text = match (&t.trigger, t.on_finish) {
            (Some(trigger), _) => format!("⚡ {trigger}"),
            (None, true) => "on finish".to_owned(),
            (None, false) => "?".to_owned(),
        };
        if t.duration > 0.0 {
            text.push_str(&format!("  ·  {:.2} s", t.duration));
        }
        if let Some(animation) = &t.animation {
            text.push_str(&format!("  ▸ {animation}"));
        }
        // (A running one is lit, its progress in the bar: a percentage
        // here would widen its node as it counts.)
        text
    }

    /// A submenu of states a transition from `from` can go to.
    fn targets_menu(&mut self, from: &str, ui: &mut Ui) {
        ui.menu_button("Add transition to", |ui| {
            for to in self.states {
                if ui.button(to).clicked() {
                    self.actions.push(Action::AddTransition { from: from.to_owned(), to: to.clone() });
                    ui.close();
                }
            }
        });
    }
}

impl CanvasViewer for Viewer<'_> {
    fn frame(&mut self, node: usize, state: NodeState, visuals: &egui::Visuals) -> NodeFrame {
        let mut stroke = node_stroke(visuals, state.selected, state.hovered);
        if self.current == Some(self.name(node)) {
            stroke = Stroke::new(3.0, self.accent);
        }
        let mut frame = NodeFrame::standard(visuals, stroke);
        if node >= self.states.len() {
            // A shade off, opaque: wires pass behind nodes.
            frame.fill = frame.fill.lerp_to_gamma(visuals.text_color(), 0.03);
        }
        frame
    }

    fn header(&mut self, node: usize, ui: &mut Ui, words: &CanvasText) {
        let name = self.name(node);
        let title = match (node < self.states.len(), self.initial == Some(name)) {
            (false, _) => "any state".to_owned(),
            (true, true) => format!("★ {name}"),
            (true, false) => name.to_owned(),
        };
        let subtitle = match self.subtitles.get(node) {
            Some(s) if !s.is_empty() => s.clone(),
            Some(_) => "no animations".to_owned(),
            None => "transitions from every state".to_owned(),
        };
        let header = NodeHeader { icon: icons::CIRCLE_FILLED, title: &title, subtitle: &subtitle };
        let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
        let (rect, _) = ui.allocate_exact_size(header.size(ui.painter()), Sense::hover());
        header.draw(words, rect.min, text, weak);
    }

    fn input(&mut self, _node: usize, _input: usize, _wired: bool, ui: &mut Ui, _words: &CanvasText) -> PinLook {
        ui.allocate_exact_size(vec2(10.0, ROW_HEIGHT), Sense::hover());
        PinLook::filled(PinShape::Circle, ui.visuals().weak_text_color()).with_tip("Entered")
    }

    fn output(&mut self, node: usize, output: usize, _wired: bool, ui: &mut Ui, words: &CanvasText) -> PinLook {
        let i = self.leaving[node][output];
        let selected = self.selected == Some(Selection::Transition(i));
        let text = self.label(i);
        let running = (self.running == Some(i)).then_some(self.accent);
        let font = egui::TextStyle::Body.resolve(ui.style());
        let to = &self.transitions[i].to;
        let accent = self.accent;
        let live = self.live.map(|live| live.get(i).copied().unwrap_or(false));
        let (label, take) = ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = words.selectable(ui, selected, &text, font.clone(), running);
                // Its ▶, left of it: the room kept when not previewing, so
                // a node doesn't widen as a preview starts.
                // Drawn here, not a Button: exactly this size either way.
                let sense = if live == Some(true) { Sense::click() } else { Sense::hover() };
                let (rect, take) = ui.allocate_exact_size(vec2(TAKE_WIDTH, ui.spacing().interact_size.y), sense);
                let take = live.map(|live| {
                    if live && take.hovered() {
                        ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
                    }
                    let color = if live { accent } else { ui.visuals().weak_text_color().gamma_multiply(0.5) };
                    words.text(rect.center(), egui::Align2::CENTER_CENTER, "▶", font, color);
                    if live { take.on_hover_text(format!("Take it now: to `{to}`")) } else { take.on_hover_text("Not from the state the preview is in") }
                });
                (label, take)
            })
            .inner;
        if label.on_hover_text(format!("To `{to}`: click to edit it in Properties")).clicked() {
            self.actions.push(Action::Select(Selection::Transition(i)));
        }
        if take.is_some_and(|t| t.clicked()) {
            self.actions.push(Action::Take(i));
        }
        let color = if self.running == Some(i) { self.accent } else { ui.visuals().text_color() };
        PinLook::filled(PinShape::Triangle, color)
    }

    fn has_graph_menu(&mut self) -> bool {
        true
    }

    fn graph_menu(&mut self, at: Pos2, ui: &mut Ui) {
        if ui.button(format!("{} Add state", icons::ADD)).clicked() {
            self.actions.push(Action::AddState(at));
            ui.close();
        }
        if !self.states.is_empty() {
            self.targets_menu(ANY, ui);
        }
    }

    fn has_node_menu(&mut self, _node: usize) -> bool {
        true
    }

    fn node_menu(&mut self, node: usize, _at: Pos2, ui: &mut Ui) {
        let name = self.name(node).to_owned();
        if node < self.states.len() {
            if self.initial != Some(name.as_str()) && ui.button("★ Make initial").clicked() {
                self.actions.push(Action::SetInitial(name.clone()));
                ui.close();
            }
            self.targets_menu(&name, ui);
            if ui.button(format!("{} Delete state", icons::TRASH)).clicked() {
                self.actions.push(Action::DeleteState(name));
                ui.close();
            }
        } else {
            self.targets_menu(ANY, ui);
        }
        let leaving = self.leaving[node].clone();
        if !leaving.is_empty() {
            ui.menu_button("Delete transition", |ui| {
                for i in leaving {
                    if ui.button(format!("{}  →  {}", self.label(i), self.transitions[i].to)).clicked() {
                        self.actions.push(Action::DeleteTransition(i));
                        ui.close();
                    }
                }
            });
        }
        let _ = self.places;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r#"
[[animation]]
name = "shut"
loop = true
length = 1

[[animation]]
name = "ajar"
loop = true
length = 1

[[machine]]
name = "door"
initial = "closed"

[[state]]
machine = "door"
name = "closed"
animations = ["shut"]
place = [10.0, 20.0]

[[state]]
machine = "door"
name = "open"
animations = ["ajar"]

[[transition]]
machine = "door"
from = "closed"
to = "open"
trigger = "open"
duration = 1.0
"#;

    fn scene(app: &mut MachinesApp, text: &str) {
        let message = serde_json::json!({ "type": "scene", "file": "a.scene.toml", "text": text, "time": 2.0, "animation": "shut" });
        app.receive(&message.to_string());
    }

    fn run(app: &mut MachinesApp, ctx: &egui::Context) {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui));
        output.textures_delta.clear();
    }

    fn requests(app: &mut MachinesApp) -> Vec<serde_json::Value> {
        app.take_outgoing().iter().map(|j| serde_json::from_str(j).unwrap()).collect()
    }

    #[test]
    fn reads_the_machines_and_lays_out_their_states() {
        let mut app = MachinesApp::new();
        scene(&mut app, SCENE);
        assert_eq!(app.shown.as_deref(), Some("door"));
        assert_eq!(app.states(), ["closed", "open"]);
        assert_eq!(app.places, [pos2(10.0, 20.0), pos2(STEP, 0.0)], "the file's place, else one after another");
        assert!(app.built.is_ok());
        let ctx = egui::Context::default();
        run(&mut app, &ctx);
        assert!(requests(&mut app).iter().any(|r| r["type"] == "select" && r["item"].is_null()), "nothing selected");
    }

    #[test]
    fn a_preview_sends_layers_and_fires_triggers() {
        let mut app = MachinesApp::new();
        scene(&mut app, SCENE);
        app.start_preview();
        app.step_preview(0.05);
        let sent = requests(&mut app);
        let layers = &sent.last().unwrap()["layers"];
        assert_eq!(layers[0]["animation"], "shut");
        assert_eq!(layers[0]["weight"], 1.0);
        app.take(0); // closed → open, on `open`
        app.step_preview(0.05);
        let layers = requests(&mut app).last().unwrap()["layers"].clone();
        let names: Vec<_> = layers.as_array().unwrap().iter().map(|l| l["animation"].as_str().unwrap().to_owned()).collect();
        assert_eq!(names, ["shut", "ajar"], "blending: the state fading out, the next fading in");
        app.stop_preview();
        let back = requests(&mut app);
        assert_eq!(back[0]["type"], "time");
        assert_eq!(back[0]["seconds"], 2.0, "the playhead again");
    }

    #[test]
    fn selections_go_to_properties_and_edits_to_the_extension() {
        let mut app = MachinesApp::new();
        scene(&mut app, SCENE);
        app.selected = Some(Selection::Transition(0));
        let Some(MachineItem::Transition { from, to, trigger, duration, states, .. }) = app.item() else { panic!() };
        assert_eq!((from.as_str(), to.as_str(), trigger.as_deref(), duration), ("closed", "open", Some("open"), 1.0));
        assert_eq!(states, ["closed", "open"]);
        app.act(Action::AddTransition { from: "open".into(), to: "closed".into() }, "door", &app.states());
        let sent = requests(&mut app);
        let added = sent.iter().find(|r| r["type"] == "machine_edit").expect("an edit");
        assert_eq!(added["edit"]["kind"], "add_transition");
        assert_eq!(added["edit"]["trigger"], "to closed");
        let edit = MachineEdit::SetTransition {
            machine: "door".into(),
            index: 0,
            from: None,
            to: None,
            trigger: None,
            on_finish: None,
            duration: None,
            animation: Some(None),
        };
        assert_eq!(json(&edit), r#"{"kind":"set_transition","machine":"door","index":0,"animation":null}"#);
    }

    #[test]
    fn a_machine_that_doesnt_check_is_shown_with_why() {
        let mut app = MachinesApp::new();
        scene(&mut app, &SCENE.replace("animations = [\"ajar\"]", "animations = [\"wide\"]"));
        assert!(app.built.as_ref().unwrap_err().contains("`wide`"));
        assert_eq!(app.states(), ["closed", "open"], "still drawn");
        app.start_preview();
        assert!(app.preview.is_none(), "no preview");
    }

    #[test]
    fn show_picks_a_machine() {
        let mut app = MachinesApp::new();
        let two = format!("{SCENE}\n[[machine]]\nname = \"lift\"\n");
        scene(&mut app, &two);
        assert_eq!(app.shown.as_deref(), Some("door"));
        app.receive(&serde_json::json!({ "type": "show", "name": "lift" }).to_string());
        assert_eq!(app.shown.as_deref(), Some("lift"));
        app.receive(&serde_json::json!({ "type": "show", "name": "nothing" }).to_string());
        assert_eq!(app.shown.as_deref(), Some("lift"));
    }

    /// Zoomed in, nothing the graph shows is a stretched (blurry) egui
    /// widget: no text is taller than the size it was laid out at.
    #[test]
    fn no_text_is_stretched_zoomed_in() {
        let mut app = MachinesApp::new();
        scene(&mut app, SCENE);
        let ctx = egui::Context::default();
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0)));
        let mut output = egui::FullOutput::default();
        for _ in 0..3 {
            app.canvas.set_view_rect(egui::Rect::from_min_size(Pos2::ZERO, vec2(400.0, 260.0)));
            output = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| app.ui(ui));
            output.textures_delta.clear();
        }
        let mut texts = Vec::new();
        for shape in &output.shapes {
            let egui::Shape::Text(text) = &shape.shape else { continue };
            let Some(section) = text.galley.job.sections.first() else { continue };
            for row in &text.galley.rows {
                assert!(row.size.y < 1.7 * section.format.font_id.size, "stretched: {:?}", text.galley.text());
            }
            texts.push(text.galley.text().to_owned());
        }
        assert!(texts.iter().any(|t| t.contains("open")), "{texts:?}");
    }
}
