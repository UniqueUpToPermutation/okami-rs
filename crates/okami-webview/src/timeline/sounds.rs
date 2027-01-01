//! The Timeline's sounds (a scene's `[[sound]]`s, docs/design/timeline.md §9):
//! each a block on a lane, from when it starts to when it's over, with its
//! waveform; the bar of the one selected; adding, moving and deleting them.
//!
//! What a sound looks like, and how long it is, the helper says once it has
//! loaded (`waveforms`). The project's buses and sound files come from the
//! extension (`audio { config, listing }`).

use base64::Engine as _;
use okami_animation::{BUS, FASTEST, SLOWEST, SoundPart, edit::SoundEdit};
use okami_protocol::scene::Waveform;

use super::*;
use crate::{
    assets::{AssetPicker, Listing},
    content::{asset_name, file_name},
    preview::Previews,
};

/// A lane's height, showing waveforms.
const LANE: f32 = 40.0;
/// The loudest a volume can be set to here, and how far up its lane goes
/// while nothing is louder.
const LOUDEST: f32 = 24.0;
const LOUD: f32 = 12.0;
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
    /// The lanes opened to show their sounds' volume and pan.
    open: BTreeSet<u32>,
    /// The selected keys of those. (Sounds and keys aren't selected at once.)
    pub(super) keys: SoundKeys,
    pub(super) key_drag: Option<SoundKeyDrag>,
    /// Where those keys, and the lanes of volumes and pans, were drawn this frame.
    points: Vec<(SoundKey, Pos2)>,
    parts: Vec<Rect>,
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

/// A key of a sound's volume or pan: the sound, which, and its place among them.
pub(super) type SoundKey = (usize, SoundPart, usize);
pub(super) type SoundKeys = BTreeSet<SoundKey>;

/// The selected keys of sounds being dragged, by `key`: in time or
/// (`upright`) in value; with Alt, both.
#[derive(Debug, Clone, Copy)]
pub(super) struct SoundKeyDrag {
    key: SoundKey,
    upright: bool,
    by: f32,
    raise: Raise,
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
        self.key_drag = None;
        for (i, part, k) in std::mem::take(&mut self.keys) {
            let time = |row: &SoundRow, k: usize| Some(row.cue.as_ref().ok()?.keys(part).get(k)?.time);
            let Some(row) = old.get(i) else { continue };
            let Some(now) = self.rows.iter().position(|r| same(row, r)) else { continue };
            if let (Some(a), Some(b)) = (time(row, k), time(&self.rows[now], k))
                && (a - b).abs() < 1e-3
            {
                self.keys.insert((now, part, k));
            }
        }
    }

    /// No sound selected, nor a key of one.
    pub(super) fn deselect(&mut self) {
        self.selected.clear();
        self.keys.clear();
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
        self.sounds.keys.clear();
        self.sounds.selected = sounds;
    }

    /// The selected sounds, or the selected keys of their volumes and pans.
    pub(super) fn delete_sounds(&mut self) {
        if !self.sounds.keys.is_empty() {
            return self.delete_sound_keys();
        }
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
        self.change_each(sounds, done, |_, cue| change(cue));
    }

    /// Likewise, `change` told which it is.
    fn change_each(&mut self, sounds: &BTreeSet<usize>, done: bool, change: impl Fn(usize, &mut SoundCue)) {
        let mut edits = Vec::new();
        for &index in sounds {
            let Some(Ok(cue)) = self.sounds.rows.get_mut(index).map(|row| row.cue.as_mut()) else { continue };
            let clip = cue.clip.clone();
            change(index, cue);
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
        // One with keys is no single number: its keys are shown instead.
        if !self.keyed_button(ui, &cue, SoundPart::Volume) {
            number(self, ui, "Volume", "0: as recorded; -6: about half as loud; -60: silent", (cue.volume_db, 0.1, SILENT..=LOUDEST, " dB"), |cue, x| {
                cue.volume_db = x;
            });
        }
        if !self.keyed_button(ui, &cue, SoundPart::Pan) {
            number(self, ui, "Pan", "-1: only the left side; 0: as recorded; 1: only the right", (cue.pan, 0.01, -1.0..=1.0, ""), |cue, x| cue.pan = x);
        }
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
        self.sounds.points.clear();
        self.sounds.parts.clear();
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
                let here: Vec<(usize, &SoundCue)> = cues.iter().filter(|(_, cue)| cue.lane.min(last) == lane).map(|(i, cue)| (*i, cue)).collect();
                self.lane_name(ui, Rect::from_min_max(rect.min, pos2(lanes_left - 4.0, rect.bottom())), lane, &here, &visuals);
                if self.sounds.open.contains(&lane) {
                    for part in SoundPart::ALL {
                        let (rect, _) = ui.allocate_exact_size(vec2(width, CURVE_ROW), Sense::hover());
                        self.part_row(ui, rect, (lanes_left, lanes_width), part, &here, &visuals);
                    }
                }
            }
            lanes.push(area);
        }
        self.sounds.bottom = lanes[lanes.len() - 1].bottom();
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
            self.sounds.deselect();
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
            // (The one above, over a lane's volume and pan.)
            let under = lanes.iter().rposition(|area| at.y >= area.top()).unwrap_or(0);
            let by = SoundDrag { sound: i, by: (to - cue.time).max(-first), lanes: (under as i64 - i64::from(cue.lane)).max(-i64::from(top)) };
            self.sounds.drag = Some(by);
        }
        if response.drag_stopped()
            && let Some(drag) = self.sounds.drag.take_if(|d| d.sound == i)
            && (drag.by != 0.0 || drag.lanes != 0)
        {
            let fps = self.fps;
            let selected = self.sounds.selected.clone();
            // Its volume and pan shown stay so.
            let opened = self.sounds.open.contains(&cue.lane);
            self.sounds.open.extend(opened.then_some(lane));
            self.change_sounds(&selected, true, |cue| {
                if drag.by != 0.0 {
                    cue.time = moved_time(cue.time, drag.by, fps);
                }
                cue.lane = (i64::from(cue.lane) + drag.lanes).clamp(0, i64::from(u32::MAX)) as u32;
            });
        }

        // Opened and closed by its chevron, or a double-click.
        let chevron = Rect::from_min_size(pos2(shown.left(), block.top()), vec2(18.0, 16.0)).intersect(shown);
        let opens = ui.interact(chevron, ui.make_persistent_id(("sound parts", i)), Sense::click());
        if (opens.clicked() || response.double_clicked()) && lane < last {
            self.toggle_lane(lane);
        }

        let painter = ui.painter_at(area);
        let color = visuals.hyperlink_color;
        let fill = color.gamma_multiply(if on { 0.35 } else { 0.2 });
        let edge = if on { Stroke::new(1.5, SELECTED_KEY) } else { Stroke::new(1.0, color.gamma_multiply(if response.hovered() { 1.0 } else { 0.6 })) };
        painter.rect(block, 3.0, fill, edge, egui::StrokeKind::Inside);
        if let Some(look) = self.sounds.looks.get(&cue.clip) {
            let heard = self.as_dragged(i, cue);
            self.draw_waveform(&painter, block.shrink2(vec2(0.0, 2.0)), area, (time, &heard), look, color);
        }
        // Its name, at its start, or where that's in sight.
        let inside = ui.painter_at(shown.shrink2(vec2(4.0, 0.0)));
        let name = asset_name(file_name(&cue.clip));
        let text = painter.layout_no_wrap(name.to_owned(), FontId::proportional(11.0), visuals.strong_text_color());
        let at = pos2(shown.left() + 18.0, block.top() + 1.0);
        let behind = Rect::from_min_max(pos2(shown.left(), at.y), at + text.size() + vec2(2.0, 0.0));
        inside.rect_filled(behind, 2.0, visuals.extreme_bg_color.gamma_multiply(0.6));
        let glyph = if self.sounds.open.contains(&lane) { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT };
        let lit = if opens.hovered() { visuals.strong_text_color() } else { visuals.text_color() };
        inside.text(chevron.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(11.0), lit);
        opens.on_hover_text("Its volume and pan");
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
        let gain = |db: f32| if db <= SILENT { 0.0 } else { 10f32.powf(db / 20.0) };
        let (curves, steady) = (cue.curves(), gain(cue.volume_db));
        let (from, to) = (block.left().max(area.left()), block.right().min(area.right()));
        let (middle, half) = (block.center().y, block.height() / 2.0);
        // A column a pixel, whatever the zoom.
        let columns = (0..(to - from).max(0.0) as usize).filter_map(|n| {
            let x = from + n as f32;
            let into = |x: f32| (self.window.time(area, x) - time) * cue.speed;
            let [low, high] = look.peak(into(x), into(x + 1.0))?;
            let keyed = curves.as_ref().and_then(|curves| curves.volume_db(self.window.time(area, x) - time));
            let loud = keyed.map_or(steady, gain);
            let y = |peak: f32| middle - (peak * loud).clamp(-1.0, 1.0) * half;
            // (Silence is a thin line.)
            Some((x, y(high) - 0.5, y(low) + 0.5, color))
        });
        let mut mesh = egui::Mesh::default();
        strip(&mut mesh, columns);
        painter.add(mesh);
    }
}

/// What a sound's volume or pan is called, and its value written.
fn part_name(part: SoundPart) -> &'static str {
    match part {
        SoundPart::Volume => "Volume",
        SoundPart::Pan => "Pan",
    }
}

fn part_text(part: SoundPart, value: f32) -> String {
    match part {
        SoundPart::Volume => format!("{} dB", trim(rounded(value, 1))),
        SoundPart::Pan => match rounded(value, 2) {
            0.0 => "0 (middle)".into(),
            x if x < 0.0 => format!("{} (left)", trim(x)),
            x => format!("{} (right)", trim(x)),
        },
    }
}

/// The least and most it can be set to.
fn part_range(part: SoundPart) -> (f32, f32) {
    match part {
        SoundPart::Volume => (SILENT, LOUDEST),
        SoundPart::Pan => (-1.0, 1.0),
    }
}

/// `cue` with `chosen` of its keys moved by `by` seconds and raised, as `drag` has them.
fn drag_keys(cue: &mut SoundCue, chosen: &[(SoundPart, usize)], drag: &SoundKeyDrag, fps: f32) {
    for part in SoundPart::ALL {
        let (least, most) = part_range(part);
        let Some(mut track) = cue.track(part) else { continue };
        let mut times = Vec::new();
        for &(_, k) in chosen.iter().filter(|(p, _)| *p == part) {
            let Some(key) = track.keys.get_mut(k) else { continue };
            key.value = key.value.map(|v| TrackValue::number(drag.raise.of(v).as_slice()[0].clamp(least, most)));
            if drag.by != 0.0 {
                times.push((k, key_time(cue.time, key.time, drag.by, fps)));
            }
        }
        *cue.keys_mut(part) = moved(&track, &times).keys;
    }
}

/// Where a key `time` into a sound that starts at `start` is, moved by `by`:
/// on the animation's frames, in the decimals the file has.
fn key_time(start: f32, time: f32, by: f32, fps: f32) -> f32 {
    rounded((moved_time(start + time, by, fps) - start).max(0.0), 4)
}

impl Sounds {
    /// Whether `at` is on a volume's or pan's lane.
    pub(super) fn on_part(&self, at: Pos2) -> bool {
        self.parts.iter().any(|lane| lane.y_range().contains(at.y))
    }

    /// Those keys drawn in `area`.
    pub(super) fn keys_in(&self, area: Rect) -> impl Iterator<Item = SoundKey> {
        self.points.iter().filter(move |(_, at)| area.contains(*at)).map(|(key, _)| *key)
    }

    /// The sounds with a selected key.
    fn with_keys(&self) -> BTreeSet<usize> {
        self.keys.iter().map(|&(i, ..)| i).collect()
    }

    fn cue(&self, i: usize) -> Option<&SoundCue> {
        self.rows.get(i)?.cue.as_ref().ok()
    }

    fn key(&self, (i, part, k): SoundKey) -> Option<Key> {
        self.cue(i)?.keys(part).get(k).copied()
    }
}

/// Sounds' volumes and pans: lanes under a sound's own, with keys.
impl TimelineApp {
    /// Select `keys` of sounds, and nothing else.
    pub(super) fn select_sound_keys(&mut self, keys: SoundKeys) {
        self.select_sounds(BTreeSet::new());
        if !keys.is_empty() {
            self.keys.clear();
            self.track = None;
            self.value_edit = None;
        }
        self.sounds.keys = keys;
    }

    fn toggle_lane(&mut self, lane: u32) {
        if !self.sounds.open.remove(&lane) {
            self.sounds.open.insert(lane);
        }
        // (Delete would take one nobody sees.)
        self.sounds.keys.clear();
    }

    /// In the bar, when `part` of `cue` has keys: a button that shows them.
    fn keyed_button(&mut self, ui: &mut Ui, cue: &SoundCue, part: SoundPart) -> bool {
        let count = cue.keys(part).len();
        if count > 0 {
            ui.label(part_name(part));
            let text = if count == 1 { "1 key".to_owned() } else { format!("{count} keys") };
            if ui.button(text).on_hover_text("Show them, under the sound").clicked() {
                self.sounds.open.insert(cue.lane);
            }
        }
        count > 0
    }

    /// Lane `lane`'s name, what's on it: a click opens and closes its sounds' volume and pan.
    fn lane_name(&mut self, ui: &Ui, names: Rect, lane: u32, here: &[(usize, &SoundCue)], visuals: &egui::Visuals) {
        let mut text: Vec<&str> = Vec::new();
        for (_, cue) in here {
            let name = asset_name(file_name(&cue.clip));
            if !text.contains(&name) {
                text.push(name);
            }
        }
        let painter = ui.painter_at(names);
        let (left, y) = (names.left(), names.center().y);
        if text.is_empty() {
            painter.text(pos2(left + NAME, y), Align2::LEFT_CENTER, format!("Lane {}", lane + 1), FontId::proportional(12.0), visuals.weak_text_color());
            return;
        }
        let open = self.sounds.open.contains(&lane);
        let chevron = if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT };
        painter.text(pos2(left + ICON, y), Align2::CENTER_CENTER, chevron, FontId::proportional(12.0), visuals.weak_text_color());
        painter.text(pos2(left + NAME, y), Align2::LEFT_CENTER, text.join(", "), FontId::proportional(13.0), visuals.text_color());
        let response = ui.interact(names, ui.make_persistent_id(("sound lane", lane)), Sense::click());
        if response.on_hover_text(if open { "Click to hide volume and pan" } else { "Click for volume and pan" }).clicked() {
            self.toggle_lane(lane);
        }
    }

    /// The volume or pan of the sounds `here`, on the lane below theirs.
    fn part_row(&mut self, ui: &mut Ui, rect: Rect, (lanes_left, lanes_width): (f32, f32), part: SoundPart, here: &[(usize, &SoundCue)], visuals: &egui::Visuals) {
        let names = Rect::from_min_max(rect.min, pos2(lanes_left - 4.0, rect.bottom()));
        let area = Rect::from_min_max(pos2(lanes_left, rect.top()), pos2(lanes_left + lanes_width, rect.bottom()));
        self.sounds.parts.push(area);
        let left = names.left() + NAME + INDENT;
        ui.painter_at(names).text(pos2(left, rect.center().y), Align2::LEFT_CENTER, part_name(part), FontId::proportional(13.0), visuals.text_color());
        // What it is at the playhead.
        let under = here.iter().find(|(_, cue)| (cue.time..cue.time + self.sounds.length(cue).unwrap_or(0.0)).contains(&self.time));
        if let Some((i, cue)) = under.filter(|_| self.playhead) {
            let now = part_text(part, self.as_dragged(*i, cue).at(part, self.time - cue.time));
            ui.painter_at(names).text(pos2(names.right() - 4.0, rect.center().y), Align2::RIGHT_CENTER, now, FontId::proportional(11.0), visuals.weak_text_color());
        }

        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, visuals.extreme_bg_color.gamma_multiply(0.6));
        self.draw_bands(&painter, area, visuals);
        self.shade_past_end(&painter, area, visuals);
        let (min, max) = match part {
            SoundPart::Volume => (SILENT, if here.iter().any(|(_, cue)| loudest(cue) > LOUD) { LOUDEST } else { LOUD }),
            SoundPart::Pan => (-1.0, 1.0),
        };
        for &(i, cue) in here {
            self.part_of(ui, area, (min, max), (i, part), cue, visuals);
        }
        let (top, bottom) = match part {
            SoundPart::Volume => (format!("{} dB", trim(max)), trim(min)),
            SoundPart::Pan => ("right".into(), "left".into()),
        };
        for (text, y, align) in [(top, area.top() + 1.0, Align2::RIGHT_TOP), (bottom, area.bottom() - 1.0, Align2::RIGHT_BOTTOM)] {
            painter.text(pos2(area.right() - 4.0, y), align, text, FontId::proportional(9.0), visuals.weak_text_color());
        }
    }

    /// `part` of sound `i`, from `min` to `max`, over `area` as far as the sound goes: a double-click keys it there.
    fn part_of(&mut self, ui: &mut Ui, area: Rect, (min, max): (f32, f32), (i, part): (usize, SoundPart), cue: &SoundCue, visuals: &egui::Visuals) {
        let drag = self.sounds.drag.filter(|_| self.sounds.selected.contains(&i));
        let start = drag.map_or(cue.time, |d| moved_time(cue.time, d.by, self.fps));
        let length = self.sounds.length(cue);
        let right = self.window.x(area, start + length.unwrap_or(UNKNOWN)).max(self.window.x(area, start) + 4.0);
        let whole = Rect::from_x_y_ranges(self.window.x(area, start)..=right, area.y_range());
        let shown = whole.intersect(area);
        if !shown.is_positive() {
            return;
        }
        let response = ui.interact(shown, ui.make_persistent_id(("sound part", i, part)), Sense::click());
        if response.double_clicked()
            && let Some(at) = response.interact_pointer_pos()
        {
            let shift = ui.input(|i| i.modifiers.shift);
            let time = self.snap(self.window.time(area, at.x), shift) - cue.time;
            self.key_sound(i, part, time.clamp(0.0, length.unwrap_or(f32::MAX)));
        } else if response.clicked() {
            self.select_sound_keys(SoundKeys::new());
        }
        response.context_menu(|ui| {
            let keys = !cue.keys(part).is_empty();
            if ui.add_enabled(keys, egui::Button::new(format!("{} Delete its keys", icons::TRASH))).clicked() {
                self.sounds.keys.clear();
                self.change_sounds(&BTreeSet::from([i]), true, |cue| cue.keys_mut(part).clear());
                ui.close();
            }
        });

        let painter = ui.painter_at(shown);
        let color = visuals.hyperlink_color;
        painter.rect_filled(shown, 0.0, color.gamma_multiply(0.08));
        // As it's recorded: where it's neither louder nor quieter, nor to a side.
        let zero = curve_y(area, 0.0, min, max);
        painter.hline(shown.x_range(), zero, Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.4)));
        let heard = self.as_dragged(i, cue);
        let track = heard.track(part);
        let value = |t: f32| match &track {
            Some(track) => track.sample(t.max(0.0), None).and_then(|s| s.value()).map_or(0.0, |v| v.as_slice()[0]),
            None => heard.at(part, t),
        };
        // Every other pixel, and at each key just before it and on it, where a constant one jumps.
        let into = |x: f32| self.window.time(area, x) - start;
        let mut times: Vec<f32> = (0..=(shown.width() / 2.0).ceil() as usize).map(|n| into((shown.left() + n as f32 * 2.0).min(shown.right()))).collect();
        let before = 0.01 / self.window.px_per_s;
        let on_keys = heard.keys(part).iter().flat_map(|k| [k.time - before, k.time]);
        times.extend(on_keys.filter(|t| (into(shown.left())..=into(shown.right())).contains(t)));
        times.sort_by(f32::total_cmp);
        let line: Vec<Pos2> = times.into_iter().map(|t| pos2(self.window.x(area, start + t), curve_y(area, value(t), min, max))).collect();
        // Filled to the bottom, a pan to the middle.
        let floor = if part == SoundPart::Pan { zero } else { area.bottom() };
        let mut fill = egui::Mesh::default();
        strip(&mut fill, line.iter().map(|p| (p.x, p.y.min(floor), p.y.max(floor), color.gamma_multiply(0.18))));
        painter.add(fill);
        // (Without keys it's fainter: one number, the bar's.)
        painter.add(Shape::line(line, Stroke::new(1.5, if track.is_some() { color } else { color.gamma_multiply(0.6) })));
        if response.hovered() && track.is_none() {
            response.on_hover_text(format!("{}: double-click to add a key", part_text(part, heard.at(part, 0.0))));
        }
        for k in 0..cue.keys(part).len() {
            self.sound_key(ui, area, (min, max), (i, part, k), (start, cue), visuals);
        }
    }

    /// Key `key` of a sound that's drawn from `start`, on its curve.
    fn sound_key(&mut self, ui: &mut Ui, area: Rect, (min, max): (f32, f32), key: SoundKey, (start, cue): (f32, &SoundCue), visuals: &egui::Visuals) {
        let (_, part, k) = key;
        let it = cue.keys(part)[k];
        let value = it.value.map_or(0.0, |v| v.as_slice()[0]);
        let on = self.sounds.keys.contains(&key);
        let drag = self.sounds.key_drag.filter(|_| on);
        let (least, most) = part_range(part);
        let shown = drag.map_or(value, |d| d.raise.of(TrackValue::number(value)).as_slice()[0].clamp(least, most));
        let time = drag.filter(|d| d.by != 0.0).map_or(it.time, |d| key_time(cue.time, it.time, d.by, self.fps));
        let center = pos2(self.window.x(area, start + time), curve_y(area, shown, min, max));
        self.sounds.points.push((key, center));
        let hit = Rect::from_center_size(center, Vec2::splat(MARK * 2.0 + 4.0)).intersect(area);
        if !hit.is_positive() && drag.is_none() {
            return;
        }
        let response = ui.interact(hit, ui.make_persistent_id(("sound key", key)), Sense::click_and_drag());
        let adding = ui.input(|input| input.modifiers.command);
        if response.clicked() && adding {
            let mut keys = self.sounds.keys.clone();
            if !keys.remove(&key) {
                keys.insert(key);
            }
            self.select_sound_keys(keys);
        } else if response.clicked() || ((response.secondary_clicked() || response.drag_started()) && !on) {
            // (One of those selected takes the rest with it.)
            let mut keys = if adding { self.sounds.keys.clone() } else { SoundKeys::new() };
            keys.insert(key);
            self.select_sound_keys(keys);
        }
        response.context_menu(|ui| {
            let what = if self.sounds.keys.len() > 1 { format!("{} keys", self.sounds.keys.len()) } else { "key".to_owned() };
            if ui.button(format!("{} Delete {what}", icons::TRASH)).clicked() {
                self.delete_sound_keys();
                ui.close();
            }
        });
        if response.dragged()
            && let Some(at) = response.interact_pointer_pos()
        {
            let (shift, both, from) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt, i.pointer.press_origin()));
            let went = at - from.unwrap_or(at);
            // The way it began.
            let upright = self.sounds.key_drag.filter(|d| d.key == key).map_or(went.y.abs() > went.x.abs(), |d| d.upright);
            let pixel = (max - min) / curve_height(area);
            let raise = if upright || both { Raise::new(value, (-went.y * pixel).clamp(least - value, most - value), pixel) } else { Raise::default() };
            // Each as far as the one dragged; none before its sound starts, nor after it ends.
            let (mut first, mut last) = (f32::MIN, f32::MAX);
            for &(i, part, k) in &self.sounds.keys {
                let (Some(cue), Some(other)) = (self.sounds.cue(i), self.sounds.key((i, part, k))) else { continue };
                first = first.max(-other.time);
                last = last.min(self.sounds.length(cue).map_or(f32::MAX, |length| (length - other.time).max(0.0)));
            }
            let to = self.snap(cue.time + it.time + went.x / self.window.px_per_s, shift);
            let by = if upright && !both { 0.0 } else { (to - cue.time - it.time).clamp(first.min(last), last) };
            self.sounds.key_drag = Some(SoundKeyDrag { key, upright, by, raise });
        }
        if response.drag_stopped()
            && let Some(drag) = self.sounds.key_drag.take_if(|d| d.key == key)
            && (drag.by != 0.0 || drag.raise.by != 0.0)
        {
            self.move_sound_keys(&drag);
        }
        let response = response.on_hover_text(format!("{} into it · {} · {}", seconds(time), it.interpolation.word(), part_text(part, shown)));
        let fill = if on { SELECTED_KEY } else if response.hovered() { visuals.strong_text_color() } else { visuals.text_color() };
        let edge = if on { Color32::from_gray(40) } else { visuals.extreme_bg_color };
        let painter = ui.painter_at(area);
        mark(&painter, center, fill, edge);
        // What it's dragged to, beside it.
        if drag.is_some_and(|d| d.key == key) {
            let text = painter.layout_no_wrap(part_text(part, shown), FontId::proportional(11.0), visuals.strong_text_color());
            let right = center.x + MARK + 6.0;
            let x = if right + text.size().x > area.right() { center.x - MARK - 6.0 - text.size().x } else { right };
            let at = pos2(x, (center.y - text.size().y / 2.0).clamp(area.top(), area.bottom() - text.size().y));
            painter.rect_filled(Rect::from_min_size(at, text.size()).expand(2.0), 2.0, visuals.window_fill);
            painter.galley(at, text, visuals.strong_text_color());
        }
    }

    /// Sound `i` as it will be, while its keys are dragged.
    fn as_dragged(&self, i: usize, cue: &SoundCue) -> SoundCue {
        let mut cue = cue.clone();
        if let Some(drag) = &self.sounds.key_drag {
            drag_keys(&mut cue, &self.chosen_of(i), drag, self.fps);
        }
        cue
    }

    fn chosen_of(&self, i: usize) -> Vec<(SoundPart, usize)> {
        self.sounds.keys.iter().filter(|(sound, ..)| *sound == i).map(|&(_, part, k)| (part, k)).collect()
    }

    /// The selected keys as `drag` has them, let go (still selected).
    fn move_sound_keys(&mut self, drag: &SoundKeyDrag) {
        let fps = self.fps;
        let all: BTreeMap<usize, Vec<(SoundPart, usize)>> = self.sounds.with_keys().into_iter().map(|i| (i, self.chosen_of(i))).collect();
        let times: Vec<(usize, SoundPart, f32)> = self.sounds.keys.iter().filter_map(|&(i, part, k)| {
            let time = self.sounds.key((i, part, k))?.time;
            Some((i, part, if drag.by != 0.0 { key_time(self.sounds.cue(i)?.time, time, drag.by, fps) } else { time }))
        }).collect();
        self.change_each(&self.sounds.with_keys(), true, |i, cue| drag_keys(cue, &all[&i], drag, fps));
        let found = times.into_iter().filter_map(|(i, part, time)| {
            let k = self.sounds.cue(i)?.keys(part).iter().position(|key| (key.time - time).abs() < 1e-4)?;
            Some((i, part, k))
        });
        self.sounds.keys = found.collect();
    }

    /// A key of sound `i`'s `part`, `time` into it, as it is there; selected.
    fn key_sound(&mut self, i: usize, part: SoundPart, time: f32) {
        let time = rounded(time, 4);
        let Some(cue) = self.sounds.cue(i) else { return };
        let keys = cue.keys(part);
        if let Some(k) = keys.iter().position(|key| (key.time - time).abs() < 1e-3) {
            return self.select_sound_keys(SoundKeys::from([(i, part, k)]));
        }
        let at = keys.partition_point(|key| key.time < time);
        // It goes on as the one before it did.
        let way = at.checked_sub(1).map_or_else(Default::default, |k| keys[k].interpolation);
        let key = Key::new(time, TrackValue::number(rounded(cue.at(part, time), 3)), way);
        self.change_sounds(&BTreeSet::from([i]), true, |cue| cue.keys_mut(part).insert(at, key));
        self.select_sound_keys(SoundKeys::from([(i, part, at)]));
    }

    fn delete_sound_keys(&mut self) {
        let gone = std::mem::take(&mut self.sounds.keys);
        let sounds = gone.iter().map(|&(i, ..)| i).collect();
        self.change_each(&sounds, true, |i, cue| {
            for part in SoundPart::ALL {
                let mut at = 0..;
                cue.keys_mut(part).retain(|_| !at.next().is_some_and(|k| gone.contains(&(i, part, k))));
            }
        });
    }

    /// The selected key of a sound: its time, value and interpolation, edited; delete.
    pub(super) fn sound_key_bar(&mut self, ui: &mut Ui) {
        let only = self.sounds.keys.first().copied().filter(|_| self.sounds.keys.len() == 1 && self.boxed.is_none());
        let found = only.and_then(|key| Some((key, self.sounds.key(key)?, self.sounds.cue(key.0)?.clone())));
        let Some(((i, part, k), key, cue)) = found else {
            ui.label(RichText::new(match self.sounds.keys.len() {
                1 => "1 key selected".to_owned(),
                n => format!("{n} keys selected"),
            }).strong());
            if ui.button(icons::TRASH.to_string()).on_hover_text("Delete these keys (Delete)").clicked() {
                self.delete_sound_keys();
            }
            return;
        };
        ui.label(RichText::new(format!("{} · {}", asset_name(file_name(&cue.clip)), part_name(part))).strong());
        let sound = BTreeSet::from([i]);
        // Between its neighbours: which key it is stays the same.
        let keys = cue.keys(part);
        let after = k.checked_sub(1).map_or(0.0, |k| keys[k].time + 0.001);
        let end = self.sounds.length(&cue).unwrap_or(f32::MAX);
        let until = keys.get(k + 1).map_or(end, |next| next.time - 0.001).max(after);
        let mut time = key.time;
        let widget = egui::DragValue::new(&mut time).speed(0.01).range(after..=until).clamp_existing_to_range(false).max_decimals(3).suffix(" s");
        let response = steady(ui, "-00.000 s", widget).on_hover_text("When, from the sound's own start");
        let done = (response.changed() && !response.dragged()) || response.drag_stopped();
        if response.changed() || done {
            self.change_sounds(&sound, done, |cue| cue.keys_mut(part)[k].time = time);
        }
        let (least, most) = part_range(part);
        let (speed, suffix, tip) = match part {
            SoundPart::Volume => (0.1, " dB", "0: as recorded; -6: about half as loud; -60: silent"),
            SoundPart::Pan => (0.01, "", "-1: only the left side; 0: as recorded; 1: only the right"),
        };
        let mut value = key.value.map_or(0.0, |v| v.as_slice()[0]);
        let widget = egui::DragValue::new(&mut value).speed(speed).range(least..=most).clamp_existing_to_range(false).max_decimals(3).suffix(suffix);
        let response = steady(ui, "-00.000 dB", widget).on_hover_text(tip);
        let done = (response.changed() && !response.dragged()) || response.drag_stopped();
        if response.changed() || done {
            self.change_sounds(&sound, done, |cue| cue.keys_mut(part)[k].value = Some(TrackValue::number(value)));
        }
        let mut picked = None;
        egui::ComboBox::from_id_salt("sound key interpolation").selected_text(key.interpolation.word()).show_ui(ui, |ui| {
            for way in Interpolation::ALL {
                if ui.selectable_label(way == key.interpolation, way.word()).clicked() && way != key.interpolation {
                    picked = Some(way);
                }
            }
        });
        if let Some(way) = picked {
            self.change_sounds(&sound, true, |cue| cue.keys_mut(part)[k].interpolation = way);
        }
        if ui.button(icons::TRASH.to_string()).on_hover_text("Delete this key (Delete)").clicked() {
            self.delete_sound_keys();
        }
    }
}

/// The loudest `cue` is set to be.
fn loudest(cue: &SoundCue) -> f32 {
    let keys = cue.volume_keys.iter().filter_map(|key| key.value).map(|v| v.as_slice()[0]);
    keys.reduce(f32::max).unwrap_or(cue.volume_db)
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

    /// Opened, a sound shows its volume and pan, with keys: made by a
    /// double-click, dragged, boxed and deleted.
    #[test]
    fn volume_and_pan_have_keys() {
        let mut app = app(&SCENE.replacen("name = \"open\"", "name = \"open\"\nlength = 2", 1));
        let ctx = egui::Context::default();
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 500.0)));
        let now = std::cell::Cell::new(0.0);
        let step = |app: &mut TimelineApp, wait: f64, events: Vec<egui::Event>| {
            now.set(now.get() + wait);
            let input = egui::RawInput { events, screen_rect, time: Some(now.get()), ..Default::default() };
            ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let drag = |app: &mut TimelineApp, from: Pos2, to: Pos2| {
            step(app, 1.0, vec![egui::Event::PointerMoved(from)]);
            step(app, 0.2, vec![button(from, true)]);
            step(app, 0.2, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            step(app, 0.2, vec![egui::Event::PointerMoved(to)]);
            step(app, 0.2, vec![button(to, false)]);
            step(app, 0.2, Vec::new());
        };
        let double = |app: &mut TimelineApp, at: Pos2| {
            step(app, 1.0, vec![egui::Event::PointerMoved(at)]);
            for pressed in [true, false, true, false] {
                step(app, 0.05, vec![button(at, pressed)]);
            }
            step(app, 1.0, Vec::new());
        };
        let keys = |app: &TimelineApp, part| {
            let keys = app.sounds.cue(0).unwrap().keys(part).iter();
            keys.map(|k| (k.time, k.value.unwrap().as_slice()[0])).collect::<Vec<_>>()
        };
        let point = |app: &TimelineApp, key| app.sounds.points.iter().find(|(k, _)| *k == key).expect("drawn").1;
        (0..2).for_each(|_| step(&mut app, 0.2, Vec::new()));
        assert!(app.sounds.parts.is_empty());
        // Its chevron.
        let block = app.sounds.blocks[0].1;
        let chevron = block.left_top() + vec2(8.0, 8.0);
        drag(&mut app, chevron, chevron);
        let [volume, pan] = app.sounds.parts[..] else { panic!("{:?}", app.sounds.parts) };
        assert!(volume.top() > block.bottom() && pan.top() > volume.top());

        // From 0.5 s, for a second. A key is made where the value is, then goes where it's put.
        let second = app.window.px_per_s;
        double(&mut app, pos2(block.left() + 0.2 * second, volume.center().y));
        double(&mut app, pos2(block.left() + 0.8 * second, volume.center().y));
        assert_eq!(keys(&app, SoundPart::Volume), [(0.2, 0.0), (0.8, 0.0)]);
        assert_eq!(app.sounds.keys, SoundKeys::from([(0, SoundPart::Volume, 1)]), "the new one");
        app.take_outgoing();
        let at = point(&app, (0, SoundPart::Volume, 0));
        drag(&mut app, at, at + vec2(3.0, 500.0));
        assert_eq!(keys(&app, SoundPart::Volume), [(0.2, -60.0), (0.8, 0.0)], "up and down, its time stays");
        let at = point(&app, (0, SoundPart::Volume, 1));
        drag(&mut app, at, at + vec2(5.0 * second, 3.0));
        assert_eq!(keys(&app, SoundPart::Volume), [(0.2, -60.0), (1.0, 0.0)], "no later than the sound is over");
        let said = app.take_outgoing();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].contains(r#""volume_keys":[{"time":0.2,"value":-60.0},{"time":0.8,"value":0.0}]"#), "{said:?}");

        double(&mut app, pos2(block.left() + 0.5 * second, pan.center().y));
        let at = point(&app, (0, SoundPart::Pan, 0));
        drag(&mut app, at, at - vec2(0.0, 500.0));
        assert_eq!(keys(&app, SoundPart::Pan), [(0.5, 1.0)]);

        // A box from one over the other, all moved together; still selected once the scene has them.
        drag(&mut app, pos2(block.left() - 10.0, volume.top() + 2.0), pos2(volume.right() - 2.0, pan.bottom() - 2.0));
        assert_eq!(app.sounds.keys.len(), 3);
        let at = point(&app, (0, SoundPart::Pan, 0));
        drag(&mut app, at, at - vec2(0.2 * second, 0.0));
        assert_eq!((keys(&app, SoundPart::Volume), keys(&app, SoundPart::Pan)), (vec![(0.0, -60.0), (0.8, 0.0)], vec![(0.3, 1.0)]));
        let cue = app.sounds.cue(0).unwrap().clone();
        let mut rows = app.sounds.rows.clone();
        rows[0].cue = Ok(cue);
        app.sounds.set_rows(rows);
        assert_eq!(app.sounds.keys.len(), 3);
        (0..3).for_each(|_| step(&mut app, 0.2, Vec::new()));
        app.take_outgoing();
        let delete = egui::Event::Key { key: egui::Key::Delete, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        step(&mut app, 0.2, vec![delete]);
        assert!(app.sounds.cue(0).is_some_and(|cue| cue.curves().is_none()), "the keys, not the sound");
        assert_eq!(app.take_outgoing().len(), 1);
    }

    /// What's selected changes the toolbar; in a narrow view too, the lanes stay where they are.
    #[test]
    fn selecting_moves_no_lanes_back_and_forth() {
        let mut app = app(SCENE);
        let ctx = egui::Context::default();
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(620.0, 500.0)));
        let top = |app: &mut TimelineApp, selected: &[usize]| {
            app.select_sounds(selected.iter().copied().collect());
            (0..3).for_each(|_| ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| app.ui(ui)).textures_delta.clear());
            app.sounds.blocks[0].1.top()
        };
        let tops = [top(&mut app, &[0]), top(&mut app, &[]), top(&mut app, &[0, 1]), top(&mut app, &[0])];
        assert_eq!(tops, [tops[0]; 4]);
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
