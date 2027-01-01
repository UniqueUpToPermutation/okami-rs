//! The Timeline's sounds (a scene's `[[sound]]`s, docs/design/timeline.md §9):
//! each a block on a lane, from when it starts to when it's over, with its
//! waveform; the bar of the one selected; adding, moving and deleting them.
//!
//! What a sound looks like, and how long it is, the helper says once it has
//! loaded (`waveforms`). The project's buses and sound files come from the
//! extension (`audio { config, listing }`).

use base64::Engine as _;
use okami_animation::{BUS, FASTEST, SLOWEST, edit::SoundEdit};
use okami_protocol::scene::Waveform;

use super::*;
use crate::{
    assets::{AssetPicker, Listing},
    content::{asset_name, file_name},
    preview::Previews,
};

/// A lane's height, showing waveforms.
const LANE: f32 = 40.0;
/// How long a sound that hasn't loaded is drawn, in seconds.
const UNKNOWN: f32 = 0.5;
/// A volume as low as this is silence.
const SILENT: f32 = -60.0;

/// One `[[sound]]` of the file: its animation, and the sound, or why it can't be used.
#[derive(Debug, Clone)]
pub(super) struct SoundRow {
    pub(super) animation: String,
    pub(super) cue: Result<SoundCue, String>,
}

/// A scene's sounds as the view has them.
#[derive(Default)]
pub(super) struct Sounds {
    pub(super) rows: Vec<SoundRow>,
    pub(super) selected: BTreeSet<usize>,
    drag: Option<SoundDrag>,
    closed: bool,
    /// Where each was drawn this frame (what a box takes), and where the
    /// lanes end: a box begun above there takes sounds, below it keys.
    pub(super) blocks: Vec<(usize, Rect)>,
    pub(super) bottom: f32,
    looks: BTreeMap<String, Look>,
    /// The project's buses, and its content folder's sound files.
    buses: Vec<String>,
    listing: Listing,
    previews: Previews,
}

/// The selected sounds being dragged, by one of them.
#[derive(Debug, Clone, Copy)]
struct SoundDrag {
    sound: usize,
    by: f32,
    lanes: i64,
}

/// How a sound looks.
struct Look {
    seconds: f32,
    /// The lowest and highest it gets in each of as many equal parts.
    peaks: Vec<[f32; 2]>,
}

impl Look {
    fn read(waveform: &Waveform) -> Option<Self> {
        let bytes = base64::engine::general_purpose::STANDARD.decode(&waveform.peaks).ok()?;
        let peak = |byte: u8| f32::from(byte as i8) / 127.0;
        let peaks = bytes.as_chunks::<2>().0.iter().map(|&[low, high]| [peak(low), peak(high)]).collect();
        (waveform.seconds.is_finite() && waveform.seconds > 0.0).then_some(Self { seconds: waveform.seconds, peaks })
    }

    /// The lowest and highest it gets from `from` to `to` (seconds into it).
    fn peak(&self, from: f32, to: f32) -> Option<[f32; 2]> {
        let at = |t: f32| t / self.seconds * self.peaks.len() as f32;
        if to < 0.0 || from >= self.seconds || self.peaks.is_empty() {
            return None;
        }
        let first = (at(from).max(0.0) as usize).min(self.peaks.len() - 1);
        let last = (at(to).ceil() as usize).clamp(first + 1, self.peaks.len());
        let all = self.peaks[first..last].iter();
        Some(all.fold([f32::MAX, f32::MIN], |[low, high], peak| [low.min(peak[0]), high.max(peak[1])]))
    }
}

/// The `[[sound]]`s of `table`, in file order.
pub(super) fn read(table: &toml::Table) -> Result<Vec<SoundRow>, String> {
    let items = match table.get("sound") {
        None => return Ok(Vec::new()),
        Some(toml::Value::Array(items)) => items,
        Some(_) => return Err("`sound` is [[sound]] tables".into()),
    };
    let row = |item: &toml::Value| {
        let cue = item.clone().try_into::<SoundCue>().map_err(|e| e.message().to_owned());
        let animation = item.get("animation").and_then(toml::Value::as_str).unwrap_or(MAIN);
        SoundRow { animation: animation.to_owned(), cue: cue.and_then(|cue| cue.check().map(|()| cue)) }
    };
    Ok(items.iter().map(row).collect())
}

impl Sounds {
    /// What another file had selected is forgotten; what sounds look like too.
    pub(super) fn new_file(&mut self) {
        let Self { buses, listing, .. } = std::mem::take(self);
        *self = Self { buses, listing, ..Self::default() };
    }

    /// The scene's sounds are `rows` now: those selected found among them.
    pub(super) fn set_rows(&mut self, rows: Vec<SoundRow>) {
        let old = std::mem::replace(&mut self.rows, rows);
        let chosen = std::mem::take(&mut self.selected);
        let same = |a: &SoundRow, b: &SoundRow| match (&a.cue, &b.cue) {
            (Ok(a), Ok(b)) => a.animation == b.animation && a.clip == b.clip && a.lane == b.lane && (a.time - b.time).abs() < 1e-3,
            _ => false,
        };
        for row in chosen.into_iter().filter_map(|i| old.get(i)) {
            let found = (0..self.rows.len()).find(|i| !self.selected.contains(i) && same(row, &self.rows[*i]));
            self.selected.extend(found);
        }
        self.drag = None;
    }

    pub(super) fn set_looks(&mut self, clips: &BTreeMap<String, Waveform>) {
        self.looks = clips.iter().filter_map(|(path, waveform)| Some((path.clone(), Look::read(waveform)?))).collect();
    }

    /// `config`: config/audio.toml's text.
    pub(super) fn set_project(&mut self, config: &str, listing: Listing) {
        self.buses = crate::audio_settings::bus_names(config);
        self.listing = listing;
    }

    /// How long `cue` is heard, in seconds (`None`: not loaded).
    fn length(&self, cue: &SoundCue) -> Option<f32> {
        Some(self.looks.get(&cue.clip)?.seconds / cue.speed)
    }

    /// The usable sounds of `animation`, each with its place in the file.
    fn of<'a>(&'a self, animation: &'a str) -> impl Iterator<Item = (usize, &'a SoundCue)> {
        let rows = self.rows.iter().enumerate();
        rows.filter(move |(_, row)| row.animation == animation).filter_map(|(i, row)| Some((i, row.cue.as_ref().ok()?)))
    }

    /// When the last of `animation`'s sounds is over, of those it gets to by `length`.
    pub(super) fn end(&self, animation: &str, length: f32) -> f32 {
        let started = self.of(animation).filter(|(_, cue)| cue.time <= length);
        started.map(|(_, cue)| cue.time + self.length(cue).unwrap_or(0.0)).fold(0.0, f32::max)
    }

    pub(super) fn any(&self, animation: &str) -> bool {
        self.rows.iter().any(|row| row.animation == animation)
    }

    /// The first lane with room at `time`, for a sound of unknown length.
    fn free_lane(&self, animation: &str, time: f32) -> u32 {
        let taken = |lane: u32| {
            let mut there = self.of(animation).filter(|(_, cue)| cue.lane == lane);
            there.any(|(_, cue)| cue.time < time + 1.0 && time < cue.time + self.length(cue).unwrap_or(UNKNOWN))
        };
        (0..).find(|&lane| !taken(lane)).unwrap_or(0)
    }

    /// A button that opens the project's sounds to pick one of (`current`,
    /// the one there is): the one picked.
    fn pick(&mut self, ui: &mut Ui, button: egui::Button<'_>, tip: &str, current: &str) -> Option<String> {
        let response = ui.add(button).on_hover_text(tip);
        let id = egui::Popup::default_response_id(&response);
        let was_open = egui::Popup::is_id_open(ui.ctx(), id);
        let mut chosen = None;
        egui::Popup::from_toggle_button_response(&response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).width(300.0).show(|ui| {
            let mut picker: AssetPicker = ui.data_mut(|d| d.get_temp(id)).unwrap_or_default();
            if !was_open && !current.is_empty() {
                // Opened: where the one there is is.
                picker = AssetPicker { folder: current.rsplit_once('/').map_or("", |(folder, _)| folder).to_owned(), filter: String::new() };
            }
            // (Sounds have no previews to ask for.)
            chosen = picker.ui(ui, &self.listing, "sound", current, "", &mut self.previews, &mut Vec::new());
            ui.data_mut(|d| d.insert_temp(id, picker));
        });
        if chosen.is_some() {
            egui::Popup::close_id(ui.ctx(), id);
        }
        chosen
    }
}

impl TimelineApp {
    /// A button that adds a sound at the playhead.
    pub(super) fn add_sound_button(&mut self, ui: &mut Ui) {
        let button = egui::Button::new(format!("{} Sound", icons::ADD));
        if let Some(clip) = self.sounds.pick(ui, button, "Add a sound at the playhead: the animation starts it there", "") {
            self.add_sound(clip);
        }
    }

    pub(super) fn add_sound(&mut self, clip: String) {
        let time = self.snap(self.time, false);
        let sound = SoundCue { lane: self.sounds.free_lane(&self.animation, time), ..SoundCue::new(self.animation.clone(), time, clip) };
        self.sounds.rows.push(SoundRow { animation: self.animation.clone(), cue: Ok(sound.clone()) });
        self.select_sounds(BTreeSet::from([self.sounds.rows.len() - 1]));
        self.post(&TimelineRequest::SoundEdits { edits: vec![SoundEdit::Add { sound }] });
    }

    /// Select `sounds`, and no keys.
    pub(super) fn select_sounds(&mut self, sounds: BTreeSet<usize>) {
        if !sounds.is_empty() {
            self.keys.clear();
            self.track = None;
            self.value_edit = None;
        }
        self.sounds.selected = sounds;
    }

    pub(super) fn delete_sounds(&mut self) {
        // The last first: the others keep their places.
        let gone = std::mem::take(&mut self.sounds.selected);
        let edits: Vec<SoundEdit> = gone
            .into_iter()
            .rev()
            .filter_map(|index| Some(SoundEdit::Delete { index, clip: self.sounds.rows.get(index)?.cue.as_ref().ok()?.clip.clone() }))
            .collect();
        if !edits.is_empty() {
            self.post(&TimelineRequest::SoundEdits { edits });
        }
    }

    /// Change each of `sounds` in the view's copy, and (`done`) ask for it, as one step to undo.
    fn change_sounds(&mut self, sounds: &BTreeSet<usize>, done: bool, change: impl Fn(&mut SoundCue)) {
        let mut edits = Vec::new();
        for &index in sounds {
            let Some(Ok(cue)) = self.sounds.rows.get_mut(index).map(|row| row.cue.as_mut()) else { continue };
            let clip = cue.clip.clone();
            change(cue);
            edits.push(SoundEdit::Set { index, clip, sound: cue.clone() });
        }
        if done && !edits.is_empty() {
            self.post(&TimelineRequest::SoundEdits { edits });
        }
    }

    /// The selected sound: its file, time, bus, volume, pan and speed, edited; delete.
    pub(super) fn sound_bar(&mut self, ui: &mut Ui) {
        let selected = self.sounds.selected.clone();
        // (Not while a box is dragged: the bar may take a second line, and the
        // lanes would move under the pointer.)
        let only = selected.first().filter(|_| selected.len() == 1 && self.boxed.is_none());
        let cue = only.and_then(|&i| self.sounds.rows.get(i)?.cue.as_ref().ok()).cloned();
        let Some(cue) = cue else {
            ui.label(RichText::new(match selected.len() {
                1 => "1 sound selected".to_owned(),
                n => format!("{n} sounds selected"),
            }).strong());
            if ui.button(icons::TRASH.to_string()).on_hover_text("Delete these sounds (Delete)").clicked() {
                self.delete_sounds();
            }
            return;
        };
        let file = egui::Button::new(RichText::new(file_name(&cue.clip)).strong());
        if let Some(clip) = self.sounds.pick(ui, file, &format!("{}: click to choose another", cue.clip), &cue.clip)
            && clip != cue.clip
        {
            self.change_sounds(&selected, true, |cue| cue.clip.clone_from(&clip));
            return;
        }
        ui.label("Bus");
        let known = self.sounds.buses.is_empty() || self.sounds.buses.contains(&cue.bus);
        let name = if known { RichText::new(&cue.bus) } else { RichText::new(format!("{} {}", icons::WARNING, cue.bus)).color(ui.visuals().warn_fg_color) };
        let mut picked = None;
        let buses = egui::ComboBox::from_id_salt("sound bus").selected_text(name).show_ui(ui, |ui| {
            let master = [BUS.to_owned()];
            for bus in if self.sounds.buses.is_empty() { &master[..] } else { &self.sounds.buses } {
                if ui.selectable_label(*bus == cue.bus, bus).clicked() && *bus != cue.bus {
                    picked = Some(bus.clone());
                }
            }
        });
        let tip = if known { "Where it's sent: a bus of the project's Audio Settings" } else { "The project has no such bus: it's heard on `master`" };
        buses.response.on_hover_text(tip);
        if let Some(bus) = picked {
            self.change_sounds(&selected, true, |cue| cue.bus.clone_from(&bus));
            return;
        }
        // A number of it: changed as it's dragged, asked for once let go.
        let number = |app: &mut Self, ui: &mut Ui, label: &str, tip: &str, drag: (f32, f32, std::ops::RangeInclusive<f32>, &str), set: fn(&mut SoundCue, f32)| {
            if !label.is_empty() {
                ui.label(label);
            }
            let (mut x, speed, range, suffix) = drag;
            let widget = egui::DragValue::new(&mut x).speed(speed).range(range).clamp_existing_to_range(false).max_decimals(3).suffix(suffix);
            let response = steady(ui, "-00.000 dB", widget).on_hover_text(tip);
            let done = (response.changed() && !response.dragged()) || response.drag_stopped();
            if response.changed() || done {
                app.change_sounds(&selected, done, |cue| set(cue, x));
            }
        };
        number(self, ui, "", "When it starts", (cue.time, 0.01, 0.0..=f32::MAX, " s"), |cue, x| cue.time = x);
        number(self, ui, "Volume", "0: as recorded; -6: about half as loud; -60: silent", (cue.volume_db, 0.1, SILENT..=24.0, " dB"), |cue, x| {
            cue.volume_db = x;
        });
        number(self, ui, "Pan", "-1: only the left side; 0: as recorded; 1: only the right", (cue.pan, 0.01, -1.0..=1.0, ""), |cue, x| cue.pan = x);
        number(self, ui, "Speed", "1: as recorded; 2: twice as fast, an octave higher", (cue.speed, 0.01, SLOWEST..=FASTEST, "×"), |cue, x| {
            cue.speed = x;
        });
        if ui.button(icons::TRASH.to_string()).on_hover_text("Delete this sound (Delete)").clicked() {
            self.delete_sounds();
        }
    }

    /// The sounds' rows, over the tracks': a line that closes and opens them,
    /// then a row a lane, and an empty one to drag onto.
    pub(super) fn sound_rows(&mut self, ui: &mut Ui, width: f32, lanes_left: f32, lanes_width: f32) {
        self.sounds.blocks.clear();
        self.sounds.bottom = f32::MIN;
        if !self.sounds.any(&self.animation) {
            return;
        }
        self.sounds_line(ui, width, lanes_left, lanes_width);
        if self.sounds.closed {
            return;
        }
        let animation = self.animation.clone();
        let cues: Vec<(usize, SoundCue)> = self.sounds.of(&animation).map(|(i, cue)| (i, cue.clone())).collect();
        // (A file's number may be any: no more rows than there are sounds, and some.)
        let most = cues.len() as u32 + 8;
        let last = cues.iter().map(|(_, cue)| cue.lane).max().map_or(0, |lane| lane.min(most) + 1);
        let visuals = ui.visuals().clone();
        let mut lanes = Vec::new();
        for lane in 0..=last {
            let (rect, _) = ui.allocate_exact_size(vec2(width, if lane == last { ROW } else { LANE }), Sense::hover());
            let area = Rect::from_min_max(pos2(lanes_left, rect.top()), pos2(lanes_left + lanes_width, rect.bottom()));
            let painter = ui.painter_at(area);
            painter.rect_filled(area, 0.0, visuals.extreme_bg_color.gamma_multiply(if lane.is_multiple_of(2) { 1.0 } else { 0.8 }));
            self.draw_bands(&painter, area, &visuals);
            self.shade_past_end(&painter, area, &visuals);
            if lane < last {
                let at = pos2(rect.left() + NAME, rect.center().y);
                ui.painter().text(at, Align2::LEFT_CENTER, format!("Lane {}", lane + 1), FontId::proportional(12.0), visuals.weak_text_color());
            }
            lanes.push(area);
        }
        let all = Rect::from_min_max(lanes[0].min, lanes[lanes.len() - 1].max);
        self.sounds.bottom = all.bottom();
        for (i, cue) in &cues {
            self.sound_block(ui, *i, cue, &lanes, last, &visuals);
        }
    }

    /// The line over the lanes; closed, its lane shows when sounds start.
    fn sounds_line(&mut self, ui: &mut Ui, width: f32, lanes_left: f32, lanes_width: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
        let names = Rect::from_min_max(rect.min, pos2(lanes_left - 4.0, rect.bottom()));
        let response = ui.interact(names, ui.make_persistent_id("sounds"), Sense::click());
        let visuals = ui.visuals().clone();
        let closed = self.sounds.closed;
        let painter = ui.painter_at(names);
        let (left, y, color) = (rect.left(), rect.center().y, visuals.strong_text_color());
        let chevron = if closed { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
        painter.text(pos2(left + 10.0, y), Align2::CENTER_CENTER, chevron, FontId::proportional(12.0), visuals.weak_text_color());
        painter.text(pos2(left + ICON, y), Align2::CENTER_CENTER, icon("unmute", '♪'), FontId::proportional(14.0), color);
        painter.text(pos2(left + NAME, y), Align2::LEFT_CENTER, "Sounds", FontId::proportional(13.0), color);
        let lane = Rect::from_min_max(pos2(lanes_left, rect.top()), pos2(lanes_left + lanes_width, rect.bottom()));
        let painter = ui.painter_at(lane);
        // One that can't be read has no time to be drawn at.
        let wrong: Vec<&String> = self.sounds.rows.iter().filter(|r| r.animation == self.animation).filter_map(|r| r.cue.as_ref().err()).collect();
        if let Some(error) = wrong.first() {
            let text = format!("{} {} of its sounds can't be used: {error}", icons::WARNING, wrong.len());
            painter.text(lane.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(11.0), visuals.warn_fg_color);
        }
        if closed {
            self.shade_past_end(&painter, lane, &visuals);
            for (_, cue) in self.sounds.of(&self.animation) {
                mark(&painter, pos2(self.window.x(lane, cue.time), y), visuals.weak_text_color(), visuals.extreme_bg_color);
            }
        }
        if response.on_hover_text(if closed { "Click to open" } else { "Click to close" }).clicked() {
            self.sounds.closed = !closed;
            // (Delete would take one nobody sees.)
            self.sounds.selected.clear();
        }
    }

    /// Sound `i` on its lane of `lanes` (`last`: the empty one), and dragged to another.
    fn sound_block(&mut self, ui: &mut Ui, i: usize, cue: &SoundCue, lanes: &[Rect], last: u32, visuals: &egui::Visuals) {
        let on = self.sounds.selected.contains(&i);
        let drag = self.sounds.drag.filter(|_| on);
        let time = drag.map_or(cue.time, |d| moved_time(cue.time, d.by, self.fps));
        let lane = drag.map_or(cue.lane, |d| (i64::from(cue.lane) + d.lanes).clamp(0, i64::from(last)) as u32).min(last);
        let area = lanes[lane as usize];
        let length = self.sounds.length(cue);
        let x = self.window.x(area, time);
        let right = x.max(self.window.x(area, time + length.unwrap_or(UNKNOWN))).max(x + 4.0);
        let block = Rect::from_min_max(pos2(x, area.top() + 2.0), pos2(right, area.bottom() - 2.0));
        self.sounds.blocks.push((i, block));
        let shown = block.intersect(area);
        if !shown.is_positive() && drag.is_none() {
            return;
        }
        let response = ui.interact(shown, ui.make_persistent_id(("sound", i)), Sense::click_and_drag());
        let adding = ui.input(|input| input.modifiers.command);
        if response.clicked() && adding {
            let mut sounds = self.sounds.selected.clone();
            if !sounds.remove(&i) {
                sounds.insert(i);
            }
            self.select_sounds(sounds);
        } else if response.clicked() || ((response.secondary_clicked() || response.drag_started()) && !on) {
            // (One of those selected takes the rest with it.)
            let mut sounds = if adding { self.sounds.selected.clone() } else { BTreeSet::new() };
            sounds.insert(i);
            self.select_sounds(sounds);
        }
        response.context_menu(|ui| {
            let what = match self.sounds.selected.len() {
                n if n > 1 => format!("{n} sounds"),
                _ => "sound".to_owned(),
            };
            if ui.button(format!("{} Delete {what}", icons::TRASH)).clicked() {
                self.delete_sounds();
                ui.close();
            }
        });
        if response.dragged()
            && let Some(at) = response.interact_pointer_pos()
        {
            let (shift, from) = ui.input(|i| (i.modifiers.shift, i.pointer.press_origin()));
            let went = at - from.unwrap_or(at);
            let to = self.snap(cue.time + went.x / self.window.px_per_s, shift);
            let chosen = |sounds: &Sounds| sounds.selected.iter().filter_map(|&s| sounds.rows.get(s)?.cue.as_ref().ok()).map(|c| (c.time, c.lane)).collect::<Vec<_>>();
            let chosen = chosen(&self.sounds);
            // None before the start, or above the first lane.
            let first = chosen.iter().map(|(time, _)| *time).fold(cue.time, f32::min);
            let top = chosen.iter().map(|(_, lane)| *lane).fold(cue.lane, u32::min);
            let under = lanes.iter().position(|area| at.y < area.bottom()).unwrap_or(lanes.len() - 1);
            let by = SoundDrag { sound: i, by: (to - cue.time).max(-first), lanes: (under as i64 - i64::from(cue.lane)).max(-i64::from(top)) };
            self.sounds.drag = Some(by);
        }
        if response.drag_stopped()
            && let Some(drag) = self.sounds.drag.take_if(|d| d.sound == i)
            && (drag.by != 0.0 || drag.lanes != 0)
        {
            let fps = self.fps;
            let selected = self.sounds.selected.clone();
            self.change_sounds(&selected, true, |cue| {
                if drag.by != 0.0 {
                    cue.time = moved_time(cue.time, drag.by, fps);
                }
                cue.lane = (i64::from(cue.lane) + drag.lanes).clamp(0, i64::from(u32::MAX)) as u32;
            });
        }

        let painter = ui.painter_at(area);
        let color = visuals.hyperlink_color;
        let fill = color.gamma_multiply(if on { 0.35 } else { 0.2 });
        let edge = if on { Stroke::new(1.5, SELECTED_KEY) } else { Stroke::new(1.0, color.gamma_multiply(if response.hovered() { 1.0 } else { 0.6 })) };
        painter.rect(block, 3.0, fill, edge, egui::StrokeKind::Inside);
        if let Some(look) = self.sounds.looks.get(&cue.clip) {
            self.draw_waveform(&painter, block.shrink2(vec2(0.0, 2.0)), area, (time, cue), look, color);
        }
        // Its name, at its start, or where that's in sight.
        let inside = ui.painter_at(shown.shrink2(vec2(4.0, 0.0)));
        let name = asset_name(file_name(&cue.clip));
        let text = painter.layout_no_wrap(name.to_owned(), FontId::proportional(11.0), visuals.strong_text_color());
        let at = pos2(shown.left() + 5.0, block.top() + 1.0);
        inside.rect_filled(Rect::from_min_size(at, text.size()).expand2(vec2(2.0, 0.0)), 2.0, visuals.extreme_bg_color.gamma_multiply(0.6));
        inside.galley(at, text, visuals.strong_text_color());

        let mut tip = format!("{}\n{} (frame {})", cue.clip, seconds(time), trim(time * self.fps));
        match length {
            Some(length) => tip += &format!(" · {} long · {}", seconds(length), cue.bus),
            None => tip += " · not loaded (yet)",
        }
        response.on_hover_text(tip);
    }

    /// `cue`'s waveform in `block` (starting at `time`), as loud as it's
    /// played, as far as `area` shows it.
    fn draw_waveform(&self, painter: &egui::Painter, block: Rect, area: Rect, (time, cue): (f32, &SoundCue), look: &Look, color: Color32) {
        let loud = if cue.volume_db <= SILENT { 0.0 } else { 10f32.powf(cue.volume_db / 20.0) };
        let (from, to) = (block.left().max(area.left()), block.right().min(area.right()));
        let (middle, half) = (block.center().y, block.height() / 2.0);
        // A column a pixel, whatever the zoom.
        let columns = (0..(to - from).max(0.0) as usize).filter_map(|n| {
            let x = from + n as f32;
            let into = |x: f32| (self.window.time(area, x) - time) * cue.speed;
            let [low, high] = look.peak(into(x), into(x + 1.0))?;
            let y = |peak: f32| middle - (peak * loud).clamp(-1.0, 1.0) * half;
            // (Silence is a thin line.)
            Some((x, y(high) - 0.5, y(low) + 0.5, color))
        });
        let mut mesh = egui::Mesh::default();
        strip(&mut mesh, columns);
        painter.add(mesh);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r#"
[timeline]
fps = 10
[[animation]]
name = "open"
[[sound]]
animation = "open"
time = 0.5
clip = "sounds/creak.ogg"
speed = 2
[[sound]]
animation = "open"
time = 1
clip = "sounds/thud.ogg"
bus = "effects"
lane = 1
[[sound]]
time = 1
clip = "a.wav"
pan = 3
"#;

    fn app(text: &str) -> TimelineApp {
        let mut app = TimelineApp::new();
        show(&mut app, text);
        // Creak: 2 s, silent then loud; thud isn't loaded.
        let peaks = base64::engine::general_purpose::STANDARD.encode([0u8, 0, 129, 127]);
        app.receive(&serde_json::json!({ "type": "waveforms", "clips": { "sounds/creak.ogg": { "seconds": 2, "peaks": peaks } } }).to_string());
        let listing = serde_json::json!({ "root": "", "dirs": ["sounds"], "files": [{ "path": "sounds/creak.ogg", "size": 1, "mtime": 1 }] });
        app.receive(&serde_json::json!({ "type": "audio", "config": "[buses.effects]\n", "listing": listing }).to_string());
        app
    }

    fn show(app: &mut TimelineApp, text: &str) {
        app.receive(&serde_json::json!({ "type": "scene", "file": "a.scene.toml", "text": text, "animation": "open" }).to_string());
    }

    #[test]
    fn sounds_are_read_and_looks_known() {
        let app = app(SCENE);
        assert_eq!(app.clips.iter().map(|c| (c.animation.name.as_str(), c.length, c.sounds.len())).collect::<Vec<_>>(), [("open", 1.0, 2), ("main", 0.0, 1)]);
        assert!(app.sounds.rows[2].cue.as_ref().unwrap_err().contains("pan"));
        assert_eq!(app.sounds.buses, ["effects", "master"]);
        assert_eq!(app.sounds.listing.files.len(), 1);
        // 2 s at twice the speed from 0.5: over after the last starts.
        assert_eq!(app.end(), 1.5);
        let look = &app.sounds.looks["sounds/creak.ogg"];
        assert_eq!((look.peak(0.0, 0.5), look.peak(0.9, 1.1), look.peak(2.0, 3.0)), (Some([0.0, 0.0]), Some([-1.0, 1.0]), None));
        // Where there's room: under both, or after the first.
        assert_eq!((app.sounds.free_lane("open", 0.9), app.sounds.free_lane("open", 1.6)), (2, 0));
    }

    #[test]
    fn edits_name_the_sounds_they_change() {
        let mut app = app(SCENE);
        app.time = 1.6;
        app.add_sound("sounds/creak.ogg".into());
        assert_eq!(app.sounds.selected, BTreeSet::from([3]), "the new one");
        show(&mut app, &format!("{SCENE}[[sound]]\nanimation = \"open\"\ntime = 1.6\nclip = \"sounds/creak.ogg\"\n"));
        assert_eq!(app.sounds.selected, BTreeSet::from([3]), "still, once it's in the scene");
        app.change_sounds(&BTreeSet::from([1]), true, |cue| cue.pan = -0.5);
        app.select_sounds(BTreeSet::from([0, 1]));
        app.delete_sounds();
        assert_eq!(
            app.take_outgoing(),
            [
                r#"{"type":"sound_edits","edits":[{"kind":"add","sound":{"animation":"open","time":1.6,"clip":"sounds/creak.ogg"}}]}"#,
                r#"{"type":"sound_edits","edits":[{"kind":"set","index":1,"clip":"sounds/thud.ogg","sound":{"animation":"open","time":1.0,"clip":"sounds/thud.ogg","bus":"effects","pan":-0.5,"lane":1}}]}"#,
                r#"{"type":"sound_edits","edits":[{"kind":"delete","index":1,"clip":"sounds/thud.ogg"},{"kind":"delete","index":0,"clip":"sounds/creak.ogg"}]}"#,
            ]
        );
    }

    /// Said as it plays, until its sounds are over, and that it stops.
    #[test]
    fn playing_is_said_to_play() {
        let mut app = app(SCENE);
        app.time = 1.45;
        app.toggle_play();
        let ctx = egui::Context::default();
        for n in 0..8 {
            let input = egui::RawInput { time: Some(f64::from(n) * 0.02), ..Default::default() };
            ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
        }
        let said = app.take_outgoing();
        assert_eq!(said[0], r#"{"type":"time","seconds":1.45,"animation":"open","playing":true}"#);
        assert_eq!(said.last().unwrap(), r#"{"type":"time","seconds":1.5,"animation":"open"}"#);
        assert!(!app.playing && said.len() > 2, "{said:?}");
    }

    /// A box begun on the lanes takes sounds; one dragged takes the rest
    /// along, in time and to other lanes.
    #[test]
    fn sounds_are_selected_and_dragged() {
        let mut app = app(SCENE);
        let ctx = egui::Context::default();
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 400.0)));
        let now = std::cell::Cell::new(0.0);
        let step = |app: &mut TimelineApp, events: Vec<egui::Event>| {
            now.set(now.get() + 0.2);
            let input = egui::RawInput { events, screen_rect, time: Some(now.get()), ..Default::default() };
            ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let drag = |app: &mut TimelineApp, from: Pos2, to: Pos2| {
            step(app, vec![egui::Event::PointerMoved(from)]);
            step(app, vec![button(from, true)]);
            step(app, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            step(app, vec![egui::Event::PointerMoved(to)]);
            step(app, vec![button(to, false)]);
            step(app, Vec::new());
        };
        step(&mut app, Vec::new());
        step(&mut app, Vec::new());
        let block = |app: &TimelineApp, i| app.sounds.blocks.iter().find(|(s, _)| *s == i).expect("drawn").1;
        let (creak, thud) = (block(&app, 0), block(&app, 1));
        assert!(creak.width() > 0.9 * app.window.px_per_s && thud.top() > creak.bottom(), "{creak:?} {thud:?}");
        drag(&mut app, pos2(creak.left() - 10.0, creak.top() + 1.0), pos2(thud.left() + 2.0, thud.top() + 10.0));
        assert_eq!(app.sounds.selected, BTreeSet::from([0, 1]));
        assert!(app.take_outgoing().is_empty(), "selecting changes nothing");

        let from = creak.left_center() + vec2(10.0, 0.0);
        let second = app.window.px_per_s;
        drag(&mut app, from, from + vec2(0.3 * second, thud.center().y - creak.center().y));
        let at = |app: &TimelineApp| app.sounds.rows.iter().filter_map(|r| r.cue.as_ref().ok()).map(|c| (c.time, c.lane)).collect::<Vec<_>>();
        assert_eq!(at(&app), [(0.8, 1), (1.3, 2)]);
        assert_eq!(app.take_outgoing().len(), 1, "one step to undo");
        // A click takes one alone; it's dragged no further than the start.
        let click = block(&app, 0).left_center() + vec2(10.0, 0.0);
        drag(&mut app, click, click);
        assert_eq!(app.sounds.selected, BTreeSet::from([0]));
        let click = block(&app, 0).left_center() + vec2(10.0, 0.0);
        drag(&mut app, click, click - vec2(3.0 * second, 500.0));
        assert_eq!(at(&app), [(0.0, 0), (1.3, 2)]);
    }

    /// Its bar is drawn with one selected, its bus known or not.
    #[test]
    fn a_selected_sound_has_its_bar() {
        let mut app = app(&SCENE.replace("effects", "nowhere"));
        for selected in [BTreeSet::from([0]), BTreeSet::from([1]), BTreeSet::from([0, 1])] {
            app.select_sounds(selected);
            let ctx = egui::Context::default();
            (0..3).for_each(|_| ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui)).textures_delta.clear());
        }
        assert!(app.take_outgoing().is_empty(), "drawing asks for nothing");
    }
}
