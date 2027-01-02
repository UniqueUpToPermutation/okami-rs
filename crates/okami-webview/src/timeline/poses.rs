//! The Timeline's clips (a scene's `[[clip]]`s, docs/design/third-person.md §4):
//! recorded movements laid over what a character does by itself. Each is a
//! block on a lane under its character's line, as high as it shows: it's
//! dragged, trimmed at its ends, and faded by the handles on its top edge; the
//! bar of the one selected; adding and deleting them.
//!
//! What clips there are, how long each is and the joints of its skeleton come
//! from the extension (`clips`), which reads them in the project's glTF files.

use okami_animation::{ClipCue, FASTEST, SLOWEST, edit::ClipEdit};

use super::*;
use crate::content::file_name;

/// A lane's height.
pub(super) const LANE: f32 = 32.0;
const COLOR: Color32 = Color32::from_rgb(0xB3, 0x8C, 0xF0);
/// How near an end of a block, or a fade's handle, the pointer takes that.
const GRIP: f32 = 6.0;
/// The shortest one is trimmed to, in seconds.
const SHORTEST: f32 = 0.05;

/// One `[[clip]]` of the file: its animation and character, and the clip, or why it can't be used.
#[derive(Debug, Clone)]
pub(super) struct PoseRow {
    pub(super) animation: String,
    pub(super) entity: String,
    pub(super) cue: Result<ClipCue, String>,
}

/// An entity whose animation tree or clips pose it, and what it's under, nearest first.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Character {
    pub name: String,
    #[serde(default)]
    pub above: Vec<String>,
}

/// A glTF file's clips.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ClipFile {
    /// In the content folder.
    pub path: String,
    pub clips: Vec<ClipInfo>,
    /// Its skeleton's, by name.
    #[serde(default)]
    pub joints: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ClipInfo {
    pub name: String,
    pub seconds: f32,
}

/// What of a block is held.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Grip {
    Whole,
    Start,
    End,
    FadeIn,
    FadeOut,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Drag {
    pose: usize,
    grip: Grip,
    by: f32,
    lanes: i64,
}

/// A scene's clips as the view has them.
#[derive(Default)]
pub(super) struct Poses {
    pub(super) rows: Vec<PoseRow>,
    pub(super) selected: BTreeSet<usize>,
    drag: Option<Drag>,
    /// As it was when this frame began: what's drawn.
    shown: Option<Drag>,
    pub(super) characters: Vec<Character>,
    files: Vec<ClipFile>,
    /// What's typed to find a clip, and whose the next is.
    filter: String,
    whose: Option<String>,
}

/// The `[[clip]]`s of `table`, in file order.
pub(super) fn read(table: &toml::Table) -> Result<Vec<PoseRow>, String> {
    let items = match table.get("clip") {
        None => return Ok(Vec::new()),
        Some(toml::Value::Array(items)) => items,
        Some(_) => return Err("`clip` is [[clip]] tables".into()),
    };
    let row = |item: &toml::Value| {
        let text = |key| item.get(key).and_then(toml::Value::as_str).map(str::to_owned);
        let cue = item.clone().try_into::<ClipCue>().map_err(|e| e.message().to_owned());
        PoseRow {
            animation: text("animation").unwrap_or_else(|| MAIN.to_owned()),
            entity: text("entity").unwrap_or_default(),
            cue: cue.and_then(|cue| cue.check().map(|()| cue)),
        }
    };
    Ok(items.iter().map(row).collect())
}

/// A clip's path as its file's and its name: `models/person.glb`, `Wave`.
fn parts(clip: &str) -> (&str, &str) {
    clip.split_once("#anim.").unwrap_or((clip, clip))
}

/// What a clip is called: its name, `_` for spaces.
fn title(clip: &str) -> String {
    parts(clip).1.replace('_', " ")
}

impl Poses {
    pub(super) fn new_file(&mut self) {
        let Self { files, .. } = std::mem::take(self);
        *self = Self { files, ..Self::default() };
    }

    pub(super) fn set_files(&mut self, files: Vec<ClipFile>) {
        self.files = files;
    }

    /// The scene's clips are `rows` now: those selected found among them.
    pub(super) fn set_rows(&mut self, rows: Vec<PoseRow>) {
        let old = std::mem::replace(&mut self.rows, rows);
        let chosen = std::mem::take(&mut self.selected);
        let same = |a: &PoseRow, b: &PoseRow| match (&a.cue, &b.cue) {
            (Ok(a), Ok(b)) => a.animation == b.animation && a.entity == b.entity && a.clip == b.clip && (a.time - b.time).abs() < 1e-3,
            _ => false,
        };
        for row in chosen.into_iter().filter_map(|i| old.get(i)) {
            let found = (0..self.rows.len()).find(|i| !self.selected.contains(i) && same(row, &self.rows[*i]));
            self.selected.extend(found);
        }
        self.drag = None;
    }

    fn cue(&self, i: usize) -> Option<&ClipCue> {
        self.rows.get(i)?.cue.as_ref().ok()
    }

    /// The clips of `entity` in `animation`, each with its place in the file.
    fn of<'a>(&'a self, animation: &'a str, entity: &'a str) -> impl Iterator<Item = (usize, &'a PoseRow)> {
        self.rows.iter().enumerate().filter(move |(_, row)| row.animation == animation && row.entity == entity)
    }

    pub(super) fn count(&self, animation: &str, entity: &str) -> usize {
        self.of(animation, entity).count()
    }

    pub(super) fn any(&self, animation: &str) -> bool {
        self.rows.iter().any(|row| row.animation == animation)
    }

    /// How many lanes `entity`'s clips take: while one is dragged, another to drag it onto.
    pub(super) fn lanes(&self, animation: &str, entity: &str) -> u32 {
        // (A file's number may be any: no more rows than there are clips, and some.)
        let most = self.count(animation, entity) as u32 + 8;
        let Some(last) = self.of(animation, entity).map(|(_, row)| row.cue.as_ref().map_or(0, |cue| cue.lane.min(most))).max() else { return 0 };
        let dragged = self.shown.is_some_and(|d| d.grip == Grip::Whole && self.rows.get(d.pose).is_some_and(|row| row.entity == entity));
        last + 1 + u32::from(dragged)
    }

    /// When `entity`'s clips start.
    pub(super) fn starts<'a>(&'a self, animation: &'a str, entity: &'a str) -> impl Iterator<Item = f32> + 'a {
        self.of(animation, entity).filter_map(|(_, row)| Some(row.cue.as_ref().ok()?.time))
    }

    /// How long the recorded movement at `clip` is (`None`: there's no such clip, or its file wasn't read).
    fn seconds(&self, clip: &str) -> Option<f32> {
        let (path, name) = parts(clip);
        let file = self.files.iter().find(|f| f.path == path)?;
        Some(file.clips.iter().find(|c| c.name == name)?.seconds)
    }

    /// The first lane with room from `time` on for `length`.
    fn free_lane(&self, animation: &str, entity: &str, time: f32, length: f32) -> u32 {
        let taken = |lane: u32| {
            let mut there = self.of(animation, entity).filter_map(|(_, row)| row.cue.as_ref().ok()).filter(|cue| cue.lane == lane);
            there.any(|cue| cue.time < time + length && time < cue.end())
        };
        (0..).find(|&lane| !taken(lane)).unwrap_or(0)
    }

    /// The clips of every file, to pick one of: the one picked, and its seconds.
    fn list(&mut self, ui: &mut Ui, current: &str) -> Option<(String, f32)> {
        let search = ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Find a clip").desired_width(f32::INFINITY));
        if !search.has_focus() && ui.memory(|m| m.focused().is_none()) {
            search.request_focus();
        }
        let words = self.filter.to_lowercase();
        let found = |clip: &ClipInfo| words.split_whitespace().all(|word| clip.name.to_lowercase().contains(word));
        let mut chosen = None;
        egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
            for file in &self.files {
                let clips: Vec<&ClipInfo> = file.clips.iter().filter(|c| found(c)).collect();
                if !clips.is_empty() && self.files.len() > 1 {
                    ui.add_space(4.0);
                    ui.label(RichText::new(file_name(&file.path)).strong());
                }
                for clip in clips {
                    let path = format!("{}#anim.{}", file.path, clip.name);
                    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
                    let visuals = ui.style().interact_selectable(&response, path == current);
                    if response.hovered() || path == current {
                        ui.painter().rect_filled(rect, 4.0, visuals.weak_bg_fill);
                    }
                    let (left, right) = (rect.left_center() + vec2(6.0, 0.0), rect.right_center() - vec2(6.0, 0.0));
                    ui.painter().text(left, Align2::LEFT_CENTER, clip.name.replace('_', " "), FontId::proportional(13.0), visuals.text_color());
                    ui.painter().text(right, Align2::RIGHT_CENTER, seconds(rounded(clip.seconds, 2)), FontId::proportional(12.0), ui.visuals().weak_text_color());
                    if response.clicked() {
                        chosen = Some((path, clip.seconds));
                    }
                }
            }
            if self.files.is_empty() {
                ui.label("The project has no glTF files with animations.");
            }
        });
        chosen
    }
}

impl TimelineApp {
    /// No sound or clip selected, nor a key of one.
    pub(super) fn deselect_cues(&mut self) {
        self.sounds.deselect();
        self.poses.selected.clear();
    }

    /// Which entity a clip for `character` goes on: one that has something in this animation already, itself
    /// or what it's under, else itself.
    fn goes_on(&self, character: &Character) -> String {
        let has = |name: &&String| {
            self.rows.iter().any(|r| r.animation == self.animation && r.entity == **name) || self.poses.count(&self.animation, name) > 0
        };
        std::iter::once(&character.name).chain(&character.above).find(has).unwrap_or(&character.name).clone()
    }

    /// A button that adds a clip at the playhead; in a scene with characters.
    pub(super) fn add_clip_button(&mut self, ui: &mut Ui) {
        if self.poses.characters.is_empty() {
            return;
        }
        let response = ui.button(format!("{} Clip", icons::ADD)).on_hover_text("Add a recorded movement at the playhead, over what the character does by itself");
        let id = egui::Popup::default_response_id(&response);
        let mut add = None;
        egui::Popup::from_toggle_button_response(&response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).width(260.0).show(|ui| {
            let names: Vec<String> = self.poses.characters.iter().map(|c| c.name.clone()).collect();
            let whose = self.poses.whose.clone().filter(|name| names.contains(name)).unwrap_or_else(|| names[0].clone());
            if names.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    for name in &names {
                        if ui.selectable_label(*name == whose, name).clicked() {
                            self.poses.whose = Some(name.clone());
                        }
                    }
                });
            }
            add = self.poses.list(ui, "").map(|picked| (whose, picked));
        });
        if let Some((whose, (clip, seconds))) = add {
            egui::Popup::close_id(ui.ctx(), id);
            self.add_clip(&whose, clip, seconds);
        }
    }

    pub(super) fn add_clip(&mut self, character: &str, clip: String, seconds: f32) {
        let Some(character) = self.poses.characters.iter().find(|c| c.name == character) else { return };
        let entity = self.goes_on(character);
        let time = self.snap(self.time, false);
        let length = rounded(seconds, 3).max(SHORTEST);
        let cue = ClipCue {
            lane: self.poses.free_lane(&self.animation, &entity, time, length),
            // (As files name those made to.)
            looping: clip.to_lowercase().ends_with("loop"),
            ..ClipCue::new(self.animation.clone(), entity.clone(), clip, time, length)
        };
        self.poses.rows.push(PoseRow { animation: self.animation.clone(), entity: entity.clone(), cue: Ok(cue.clone()) });
        self.closed.remove(&(entity, None));
        self.select_clips(BTreeSet::from([self.poses.rows.len() - 1]));
        self.post(&TimelineRequest::ClipEdits { edits: vec![ClipEdit::Add { cue }] });
    }

    /// Select `clips`, and nothing else.
    pub(super) fn select_clips(&mut self, clips: BTreeSet<usize>) {
        if !clips.is_empty() {
            self.keys.clear();
            self.track = None;
            self.value_edit = None;
            self.sounds.deselect();
        }
        self.poses.selected = clips;
    }

    pub(super) fn delete_clips(&mut self) {
        // The last first: the others keep their places.
        let gone = std::mem::take(&mut self.poses.selected);
        let edits: Vec<ClipEdit> =
            gone.into_iter().rev().filter_map(|index| Some(ClipEdit::Delete { index, clip: self.poses.cue(index)?.clip.clone() })).collect();
        if !edits.is_empty() {
            self.post(&TimelineRequest::ClipEdits { edits });
        }
    }

    /// Change each of `clips` in the view's copy, and (`done`) ask for it, as one step to undo.
    fn change_clips(&mut self, clips: &BTreeSet<usize>, done: bool, change: impl Fn(&mut ClipCue)) {
        let mut edits = Vec::new();
        for &index in clips {
            let Some(Ok(cue)) = self.poses.rows.get_mut(index).map(|row| row.cue.as_mut()) else { continue };
            let clip = cue.clip.clone();
            change(cue);
            edits.push(ClipEdit::Set { index, clip, cue: cue.clone() });
        }
        if done && !edits.is_empty() {
            self.post(&TimelineRequest::ClipEdits { edits });
        }
    }

    /// The selected clip: which, when, how fast, its fades and joints, edited; delete.
    pub(super) fn clip_bar(&mut self, ui: &mut Ui) {
        let selected = self.poses.selected.clone();
        let only = selected.first().filter(|_| selected.len() == 1).and_then(|&i| self.poses.cue(i)).cloned();
        let Some(cue) = only else {
            ui.label(RichText::new(format!("{} clips selected", selected.len())).strong());
            if ui.button(icons::TRASH.to_string()).on_hover_text("Delete these clips (Delete)").clicked() {
                self.delete_clips();
            }
            return;
        };
        let button = ui.button(RichText::new(title(&cue.clip)).strong()).on_hover_text(format!("{}: click to choose another", cue.clip));
        let id = egui::Popup::default_response_id(&button);
        let mut picked = None;
        egui::Popup::from_toggle_button_response(&button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(260.0)
            .show(|ui| picked = self.poses.list(ui, &cue.clip));
        if let Some((clip, _)) = picked {
            egui::Popup::close_id(ui.ctx(), id);
            self.change_clips(&selected, true, |cue| cue.clip.clone_from(&clip));
            return;
        }
        // A number of it: changed as it's dragged, asked for once let go.
        let number = |app: &mut Self, ui: &mut Ui, label: &str, tip: &str, drag: (f32, std::ops::RangeInclusive<f32>, &str), set: fn(&mut ClipCue, f32)| {
            if !label.is_empty() {
                ui.label(label);
            }
            let (mut x, range, suffix) = drag;
            let widget = egui::DragValue::new(&mut x).speed(0.01).range(range).clamp_existing_to_range(false).max_decimals(3).suffix(suffix);
            let response = steady(ui, "00.000 s", widget).on_hover_text(tip);
            let done = (response.changed() && !response.dragged()) || response.drag_stopped();
            if response.changed() || done {
                app.change_clips(&selected, done, |cue| set(cue, x));
            }
        };
        let any = 0.0..=f32::MAX;
        number(self, ui, "", "When it starts", (cue.time, any.clone(), " s"), |cue, x| cue.time = x);
        number(self, ui, "Length", "How long it shows, its fades too", (cue.length, SHORTEST..=f32::MAX, " s"), |cue, x| cue.length = x);
        number(self, ui, "From", "How far into the clip it begins", (cue.start, any.clone(), " s"), |cue, x| cue.start = x);
        number(self, ui, "Speed", "1: as recorded; 2: twice as fast", (cue.speed, SLOWEST..=FASTEST, "×"), |cue, x| cue.speed = x);
        number(self, ui, "Fade in", "How long it takes to come, over what the character does by itself", (cue.fade_in, any.clone(), " s"), |cue, x| cue.fade_in = x);
        number(self, ui, "out", "How long it takes to go", (cue.fade_out, any, " s"), |cue, x| cue.fade_out = x);
        if toggle_icon(ui, icon("sync", '↻'), cue.looping, "Over and over, when it's shorter than its length here; else it stays as it ends") {
            self.change_clips(&selected, true, |cue| cue.looping = !cue.looping);
        }
        self.joints_button(ui, &selected, &cue);
        if ui.button(icons::TRASH.to_string()).on_hover_text("Delete this clip (Delete)").clicked() {
            self.delete_clips();
        }
    }

    /// What of the body it moves: all, or a joint and what hangs from it.
    fn joints_button(&mut self, ui: &mut Ui, selected: &BTreeSet<usize>, cue: &ClipCue) {
        let shown = match &cue.joints[..] {
            [] => "Whole body".to_owned(),
            [one] => one.clone(),
            [one, more @ ..] => format!("{one} +{}", more.len()),
        };
        let joints = self.poses.files.iter().find(|f| f.path == parts(&cue.clip).0).map(|f| f.joints.clone()).unwrap_or_default();
        let mut picked = None;
        let menu = okami_ui::drop_down("clip joints").selected_text(shown).show_ui(ui, |ui| {
            if ui.selectable_label(cue.joints.is_empty(), "Whole body").clicked() {
                picked = Some(Vec::new());
            }
            for joint in &joints {
                if ui.selectable_label(cue.joints.contains(joint), joint).clicked() {
                    picked = Some(vec![joint.clone()]);
                }
            }
        });
        menu.response.on_hover_text("What it moves: the whole body, or only a joint and what hangs from it; the rest does what it would");
        if let Some(joints) = picked {
            self.change_clips(selected, true, |cue| cue.joints.clone_from(&joints));
        }
    }

    /// What's drawn this frame is as its drag was when the frame began.
    pub(super) fn begin_clips(&mut self) {
        self.poses.shown = self.poses.drag;
    }

    /// Lane `lane` of `lanes` of `entity`'s clips.
    pub(super) fn clip_lane(&mut self, ui: &mut Ui, entity: &str, (lane, lanes): (u32, u32), width: f32, lanes_left: f32, lanes_width: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(width, LANE), Sense::hover());
        let names = Rect::from_min_max(rect.min, pos2(lanes_left - 4.0, rect.bottom()));
        let area = Rect::from_min_max(pos2(lanes_left, rect.top()), pos2(lanes_left + lanes_width, rect.bottom()));
        let visuals = ui.visuals().clone();
        let painter = ui.painter_at(area);
        self.draw_lane(&painter, area, &visuals);
        self.shade_past_end(&painter, area, &visuals);
        let animation = self.animation.clone();
        let mine: Vec<(usize, PoseRow)> = self.poses.of(&animation, entity).map(|(i, row)| (i, row.clone())).collect();
        if lane == 0 {
            let painter = ui.painter_at(names);
            let (left, y) = (rect.left() + INDENT, rect.center().y);
            painter.text(pos2(left + ICON, y), Align2::CENTER_CENTER, icon("person", '☺'), FontId::proportional(14.0), visuals.text_color());
            painter.text(pos2(left + NAME, y), Align2::LEFT_CENTER, "Clips", FontId::proportional(13.0), visuals.text_color());
            // One that can't be read has no time to be drawn at.
            let wrong: Vec<&String> = mine.iter().filter_map(|(_, row)| row.cue.as_ref().err()).collect();
            if let Some(error) = wrong.first() {
                let text = format!("{} {} of its clips can't be used: {error}", icons::WARNING, wrong.len());
                ui.painter_at(area).text(area.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(13.0), visuals.warn_fg_color);
            }
        }
        for (i, row) in &mine {
            let Ok(cue) = &row.cue else { continue };
            let shown = self.as_held(*i, cue);
            if shown.lane.min(lanes - 1) == lane {
                self.clip_block(ui, *i, cue, &shown, area, lanes);
            }
        }
    }

    /// Clip `i` as it will be once let go.
    fn as_held(&self, i: usize, cue: &ClipCue) -> ClipCue {
        match self.poses.shown {
            Some(drag) if drag.pose == i || (drag.grip == Grip::Whole && self.poses.selected.contains(&i)) => held_cue(cue, &drag, self.fps),
            _ => cue.clone(),
        }
    }

    /// Clip `i`, drawn on its lane as `shown`, and held.
    fn clip_block(&mut self, ui: &mut Ui, i: usize, cue: &ClipCue, shown: &ClipCue, area: Rect, lanes: u32) {
        let visuals = ui.visuals().clone();
        let on = self.poses.selected.contains(&i);
        let (x, right) = (self.window.x(area, shown.time), self.window.x(area, shown.end()));
        let block = Rect::from_min_max(pos2(x, area.top() + 2.0), pos2(right.max(x + 4.0), area.bottom() - 3.0));
        // The ends and the handles are taken a little beside them, too.
        let within = block.expand2(vec2(GRIP, 0.0)).intersect(area);
        if !within.is_positive() && self.poses.shown.is_none() {
            return;
        }
        let response = ui.interact(within, ui.make_persistent_id(("clip", i)), Sense::click_and_drag());
        let handle = |at: f32| pos2(self.window.x(area, at), block.top() + 3.0);
        let (fade_in, fade_out) = (handle(shown.time + shown.fade_in.min(shown.length)), handle(shown.end() - shown.fade_out.min(shown.length)));
        let grip = |at: Pos2| {
            let near = |h: Pos2| at.distance(h) < GRIP + 1.0;
            match () {
                () if on && near(fade_in) => Grip::FadeIn,
                () if on && near(fade_out) => Grip::FadeOut,
                // (Half of a short one still moves it.)
                () if at.x < block.left() + GRIP.min(block.width() / 4.0) => Grip::Start,
                () if at.x > block.right() - GRIP.min(block.width() / 4.0) => Grip::End,
                () => Grip::Whole,
            }
        };
        let held = self.poses.drag.filter(|d| d.pose == i).map(|d| d.grip);
        if let Some(grip) = held.or_else(|| response.hover_pos().map(grip)) {
            ui.ctx().set_cursor_icon(match grip {
                Grip::Start | Grip::End => egui::CursorIcon::ResizeHorizontal,
                Grip::FadeIn | Grip::FadeOut => egui::CursorIcon::PointingHand,
                Grip::Whole => egui::CursorIcon::Default,
            });
        }
        // Taken where it was pressed: a drag is told some pixels later.
        let grip = ui.input(|input| input.pointer.press_origin()).map_or(Grip::Whole, grip);
        let adding = ui.input(|input| input.modifiers.command);
        if response.clicked() && adding {
            let mut clips = self.poses.selected.clone();
            if !clips.remove(&i) {
                clips.insert(i);
            }
            self.select_clips(clips);
        } else if response.clicked() || ((response.secondary_clicked() || response.drag_started()) && !on) {
            let mut clips = if adding { self.poses.selected.clone() } else { BTreeSet::new() };
            clips.insert(i);
            self.select_clips(clips);
        }
        response.context_menu(|ui| {
            let what = if self.poses.selected.len() > 1 { format!("{} clips", self.poses.selected.len()) } else { "clip".into() };
            if ui.button(format!("{} Delete {what}", icons::TRASH)).clicked() {
                self.delete_clips();
                ui.close();
            }
        });
        if response.dragged()
            && let Some(at) = response.interact_pointer_pos()
        {
            let (shift, from) = ui.input(|i| (i.modifiers.shift, i.pointer.press_origin()));
            let went = at - from.unwrap_or(at);
            let grip = held.unwrap_or(grip);
            // What's snapped is the edge that moves; a fade is as long as it's made.
            let edge = match grip {
                Grip::Whole | Grip::Start => cue.time,
                Grip::End => cue.end(),
                Grip::FadeIn => cue.time + cue.fade_in.min(cue.length),
                Grip::FadeOut => cue.end() - cue.fade_out.min(cue.length),
            };
            let by = self.snap(edge + went.x / self.window.px_per_s, shift) - edge;
            let mut drag = Drag { pose: i, grip, by, lanes: 0 };
            if grip == Grip::Whole {
                // None before the start, or above the first lane.
                let chosen: Vec<(f32, u32)> = self.poses.selected.iter().filter_map(|&c| self.poses.cue(c)).map(|c| (c.time, c.lane)).collect();
                let first = chosen.iter().map(|(time, _)| *time).fold(cue.time, f32::min);
                let top = chosen.iter().map(|(_, lane)| *lane).fold(cue.lane, u32::min);
                let down = (went.y / (LANE + ui.spacing().item_spacing.y)).round() as i64;
                drag.by = by.max(-first);
                drag.lanes = down.clamp(-i64::from(top), (i64::from(lanes) - 1 - i64::from(cue.lane)).max(0));
            }
            self.poses.drag = Some(drag);
        }
        if response.drag_stopped()
            && let Some(drag) = self.poses.drag.take_if(|d| d.pose == i)
            && (drag.by != 0.0 || drag.lanes != 0)
        {
            let fps = self.fps;
            let clips = if drag.grip == Grip::Whole { self.poses.selected.clone() } else { BTreeSet::from([i]) };
            self.change_clips(&clips, true, |cue| *cue = held_cue(cue, &drag, fps));
        }

        let painter = ui.painter_at(area);
        let missing = !self.poses.files.is_empty() && self.poses.seconds(&shown.clip).is_none();
        let color = if missing { visuals.warn_fg_color } else { COLOR };
        // As high as it shows, over a faint ground.
        painter.rect_filled(block, 4.0, color.gamma_multiply(0.1));
        let fill = color.gamma_multiply(if on { 0.5 } else { 0.35 });
        let columns = (0..=(block.width() / 2.0).ceil().min(4000.0) as usize).map(|n| {
            let x = (block.left() + 2.0 * n as f32).min(block.right());
            let t = self.window.time(area, x).clamp(shown.time, shown.end() - 1e-4);
            (x, block.bottom() - block.height() * shown.weight_at(t), block.bottom(), [fill; 2])
        });
        let mut mesh = egui::Mesh::default();
        strip(&mut mesh, columns);
        painter.add(mesh);
        // Where it begins again, or, not looping, where it's over and stays.
        if let Some(seconds) = self.poses.seconds(&shown.clip).filter(|s| *s > 0.0) {
            let ends = (1..).map(|n| (seconds * n as f32 - shown.start) / shown.speed).filter(|t| *t > 1e-3).take_while(|t| *t < shown.length - 1e-3);
            for t in ends.take(if shown.looping { 200 } else { 1 }) {
                painter.vline(self.window.x(area, shown.time + t), block.y_range(), Stroke::new(1.0, color.gamma_multiply(0.7)));
            }
        }
        let edge = if on { Stroke::new(1.5, SELECTED_KEY) } else { Stroke::new(1.0, color.gamma_multiply(if response.hovered() { 1.0 } else { 0.6 })) };
        painter.rect_stroke(block, 4.0, edge, egui::StrokeKind::Inside);
        // Its name, at its start, or where that's in sight.
        let inside = block.intersect(area).shrink2(vec2(4.0, 0.0));
        let name = if missing { format!("{} {}", icons::WARNING, title(&shown.clip)) } else { title(&shown.clip) };
        let past = (fade_in.x - block.left()).clamp(0.0, 24.0);
        let at = pos2((block.left() + past + 6.0).max(inside.left() + 4.0), block.center().y);
        ui.painter_at(inside).text(at, Align2::LEFT_CENTER, name, FontId::proportional(13.0), visuals.strong_text_color());
        if on {
            for at in [fade_in, fade_out] {
                painter.circle(at, 4.0, SELECTED_KEY, Stroke::new(1.0, visuals.extreme_bg_color));
            }
        }
        if self.poses.drag.is_none() {
            let body = if shown.joints.is_empty() { String::new() } else { format!(" · {}", shown.joints.join(", ")) };
            let gone = if missing { "\nThere's no such clip in the project" } else { "" };
            response.on_hover_text(format!("{}\n{} to {}{body}{gone}", shown.clip, seconds(shown.time), seconds(shown.end())));
        }
    }
}

/// `cue` with what `drag` holds of it moved.
fn held_cue(cue: &ClipCue, drag: &Drag, fps: f32) -> ClipCue {
    let mut cue = cue.clone();
    let round = |t: f32| rounded(t, 3);
    match drag.grip {
        Grip::Whole => {
            cue.time = moved_time(cue.time, drag.by, fps);
            cue.lane = (i64::from(cue.lane) + drag.lanes).clamp(0, i64::from(u32::MAX)) as u32;
        }
        Grip::Start => {
            // What it shows at any time stays: it begins further into the clip, if there's that much of it.
            let least = (-cue.time).max(-cue.start / cue.speed);
            let by = drag.by.clamp(least.min(0.0), (cue.length - SHORTEST).max(0.0));
            (cue.time, cue.length, cue.start) = (round(cue.time + by), round(cue.length - by), round(cue.start + by * cue.speed));
        }
        Grip::End => cue.length = round((cue.length + drag.by).max(SHORTEST)),
        Grip::FadeIn => cue.fade_in = round((cue.fade_in.min(cue.length) + drag.by).clamp(0.0, cue.length)),
        Grip::FadeOut => cue.fade_out = round((cue.fade_out.min(cue.length) - drag.by).clamp(0.0, cue.length)),
    }
    cue
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r#"
[timeline]
fps = 10
[[animation]]
name = "open"
[[track]]
animation = "open"
entity = "player"
field = "Transform"
keys = [{ time = 0, translation = [0, 0, 0] }]
[[clip]]
animation = "open"
entity = "player"
clip = "p.glb#anim.Wave"
time = 1
length = 2
start = 0.5
speed = 2
[[clip]]
animation = "open"
entity = "player"
clip = "p.glb#anim.Nod_Loop"
time = 2
length = 1
lane = 1
[[clip]]
entity = "other"
clip = "p.glb#anim.Wave"
time = 0
length = 0
"#;

    fn show(app: &mut TimelineApp, text: &str) {
        let characters = serde_json::json!([{ "name": "person", "above": ["player"] }, { "name": "other" }]);
        app.receive(&serde_json::json!({ "type": "scene", "file": "a.scene.toml", "text": text, "animation": "open", "characters": characters }).to_string());
    }

    fn app() -> TimelineApp {
        let mut app = TimelineApp::new();
        let clips = serde_json::json!([{ "name": "Wave", "seconds": 1.5 }, { "name": "Nod_Loop", "seconds": 0.8 }]);
        app.receive(&serde_json::json!({ "type": "clips", "files": [{ "path": "p.glb", "clips": clips, "joints": ["hips", "chest"] }] }).to_string());
        show(&mut app, SCENE);
        app
    }

    #[track_caller]
    fn posted(app: &mut TimelineApp) -> serde_json::Value {
        let all = std::mem::take(&mut app.outgoing);
        serde_json::from_str(all.last().expect("something is asked for")).unwrap()
    }

    #[test]
    fn clips_are_read_each_lane_a_line_of_its_character() {
        let app = app();
        assert_eq!(app.clips.iter().map(|c| (c.animation.name.as_str(), c.length, c.poses.len())).collect::<Vec<_>>(), [("open", 3.0, 2), ("main", 0.0, 1)]);
        assert!(app.poses.rows[2].cue.as_ref().unwrap_err().contains("length"));
        let lane = |lane| Line::Clips { entity: "player".into(), lane, lanes: 2 };
        assert_eq!(app.lines(), [Line::Group { group: ("player".into(), None), tracks: vec![0] }, lane(0), lane(1), Line::Track(0)]);
        assert_eq!((app.poses.seconds("p.glb#anim.Wave"), app.poses.seconds("p.glb#anim.Gone")), (Some(1.5), None));
    }

    #[test]
    fn one_added_goes_on_what_is_animated_already_where_there_is_room() {
        let mut app = app();
        app.time = 1.52;
        app.add_clip("person", "p.glb#anim.Nod_Loop".into(), 0.8);
        let edits = posted(&mut app);
        let cue = &edits["edits"][0]["cue"];
        assert_eq!((&cue["entity"], &cue["lane"], &cue["looping"]), (&"player".into(), &2.into(), &true.into()), "{edits}");
        assert_eq!(app.poses.selected, BTreeSet::from([2 + 1]));
        app.add_clip("other", "p.glb#anim.Wave".into(), 1.5);
        assert_eq!(posted(&mut app)["edits"][0]["cue"]["entity"], "other");

        app.select_clips(BTreeSet::from([0, 1]));
        app.delete_clips();
        let edits = posted(&mut app);
        assert_eq!((&edits["edits"][0]["index"], &edits["edits"][1]["index"]), (&1.into(), &0.into()), "the last first: {edits}");
    }

    #[test]
    fn what_is_held_of_it_moves() {
        let app = app();
        let cue = app.poses.cue(0).unwrap();
        let with = |grip, by| held_cue(cue, &Drag { pose: 0, grip, by, lanes: 1 }, 10.0);
        let moved = with(Grip::Whole, 0.5);
        assert_eq!((moved.time, moved.length, moved.lane), (1.5, 2.0, 1));
        // Trimmed, what shows at a time stays the same...
        let later = with(Grip::Start, 0.5);
        assert_eq!((later.time, later.length, later.start), (1.5, 1.5, 1.5));
        assert_eq!(later.into_clip(2.0), cue.into_clip(2.0));
        // ...so not to before the clip's own start.
        let earlier = with(Grip::Start, -1.0);
        assert_eq!((earlier.time, earlier.length, earlier.start), (0.75, 2.25, 0.0));
        assert_eq!(with(Grip::End, -5.0).length, SHORTEST);
        assert_eq!((with(Grip::FadeIn, 0.3).fade_in, with(Grip::FadeOut, 0.3).fade_out, with(Grip::FadeOut, -0.3).fade_out), (0.5, 0.0, 0.5));
    }

    #[test]
    fn those_selected_are_found_again() {
        let mut app = app();
        app.select_clips(BTreeSet::from([1]));
        let text = SCENE.replacen("[[clip]]", "[[clip]]\nanimation = \"open\"\nentity = \"other\"\nclip = \"p.glb#anim.Wave\"\ntime = 0\nlength = 1\n[[clip]]", 1);
        show(&mut app, &text);
        assert_eq!(app.poses.selected, BTreeSet::from([2]));
    }
}
