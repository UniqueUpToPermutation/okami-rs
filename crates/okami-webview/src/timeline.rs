//! The **Timeline** view (docs/design/timeline.md §5): VS Code's bottom
//! panel, in a tab of its own. It shows one animation of the active scene
//! editor's `.scene.toml` at a time (its `[[animation]]`s, picked in the
//! bar; a file's tracks without one are in `main`): its tracks a row each,
//! grouped by entity, their keys as marks on a time ruler (a circle:
//! `bezier`, a diamond: `linear`, a square: `constant`), and the playhead.
//!
//! - The animation bar: pick, add (＋), rename (its name's field), delete
//!   (with its tracks); its length (auto: its last key), loop, autoplay; the
//!   scene's frame rate (`[timeline] fps`) and snapping to its frames (on
//!   by default; Shift inverts it while dragging).
//! - Drag on the ruler to scrub; ▶ plays (round again at the length if the
//!   animation loops, else stopping there), Space too; ←/→ a frame.
//! - Click a key to select it (its time, value and interpolation in the
//!   bar, edited there); drag it in time; Delete removes it. Double-click a
//!   row to key its value there.
//! - The names column's edge drags to widen it. Ctrl+scroll zooms,
//!   Shift+scroll pans; ⛶ fits the animation.
//!
//! The view only reads the text (with `toml` and okami-animation, which
//! also samples values); `text` is the scene's own tracks and
//! animations); every change is asked of the extension by kind, which passes
//! it on to the scene editor's helper (okami-editor `scene::animations`: the
//! same code keys from Properties and the gizmo, into this animation):
//!
//! ```text
//! extension ──scene { file, text, time, animation } · clear──▶ Timeline
//!           ◀──time { seconds, animation } · track_edit { edit } · key { edit }
//!              · animation_edit { edit } · fps { fps } · undo · redo──
//! ```
//!
//! Changes show at once in the view's copy where they're dragged; the
//! extension sends the text again once it has them.

use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use okami_animation::{Animation, Clip, DEFAULT_FPS, Interpolation, Key, MAIN, Part, Sample, TimelineSettings, Track, Tracks, Value as TrackValue, degrees_near,
    edit::{AnimationEdit, KeyEdit, TrackEdit, TrackEditKind},
};
use okami_ui::icons;
use serde::{Deserialize, Serialize};

use crate::history::{self, HistoryRequest};

/// A row's height, the ruler's too.
const ROW: f32 = 22.0;
/// The names column's width, until dragged.
const NAMES: f32 = 230.0;
/// A key's mark: its half size.
const MARK: f32 = 5.0;

/// What the extension posts.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TimelineMessage {
    /// The active scene editor's file (its name), its text, its playhead
    /// and the animation it's in.
    Scene {
        file: String,
        text: String,
        #[serde(default)]
        time: f32,
        #[serde(default)]
        animation: Option<String>,
    },
    /// No scene editor is open.
    Clear,
    /// Show this animation (the content browser asked).
    Show { name: String },
    #[serde(other)]
    Unknown,
}

/// What the view asks of the extension.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TimelineRequest {
    /// The playhead moved, or another animation was picked (the scene
    /// editor draws that animation there, and keys into it).
    Time { seconds: f32, animation: String },
    TrackEdit { edit: TrackEdit },
    Key { edit: KeyEdit },
    AnimationEdit { edit: AnimationEdit },
    /// The scene's frame rate (`[timeline] fps`).
    Fps { fps: f32 },
}

/// One `[[track]]` of the file.
#[derive(Debug, Clone)]
struct Row {
    animation: String,
    entity: String,
    field: String,
    /// The track, or why it can't be used (shown on its row).
    track: Result<Track, String>,
}

/// What the view reads of a scene's text (the State Machines view too).
pub(crate) struct Read {
    rows: Vec<Row>,
    /// Every animation with its rows (indices) and length.
    pub(crate) clips: Vec<Clip>,
    fps: f32,
}

/// The tracks and animations of `text`, rows in file order. Err: the text
/// isn't TOML (being typed), or its animations don't check: the last rows
/// stay.
pub(crate) fn read(text: &str) -> Result<Read, String> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_owned())?;
    let rows = match table.get("track") {
        None => Vec::new(),
        Some(toml::Value::Array(items)) => items
            .iter()
            .map(|item| {
                let text = |key| item.get(key).and_then(toml::Value::as_str).map(str::to_owned);
                let track = item.clone().try_into::<Track>().map_err(|e| e.message().to_owned());
                let track = track.and_then(|t| t.check().map(|()| t));
                Row {
                    animation: text("animation").unwrap_or_else(|| MAIN.to_owned()),
                    entity: text("entity").unwrap_or_default(),
                    field: text("field").unwrap_or_default(),
                    track,
                }
            })
            .collect(),
        Some(_) => return Err("`track` is [[track]] tables".into()),
    };
    let animations = match table.get("animation") {
        None => Vec::new(),
        Some(value) => value.clone().try_into::<Vec<Animation>>().map_err(|e| format!("[[animation]]: {}", e.message()))?,
    };
    let timeline = match table.get("timeline") {
        None => None,
        Some(value) => Some(value.clone().try_into::<TimelineSettings>().map_err(|e| format!("[timeline]: {}", e.message()))?),
    };
    let tracks = Tracks { timeline, animations, tracks: Vec::new() };
    tracks.check()?;
    // As `Tracks::clips`, but over every row (a broken track's animation
    // still listed), the lengths from the rows that read.
    let mut clips: Vec<Clip> =
        tracks.animations.iter().map(|a| Clip { animation: a.clone(), tracks: Vec::new(), length: 0.0 }).collect();
    for (i, row) in rows.iter().enumerate() {
        match clips.iter_mut().find(|c| c.animation.name == row.animation) {
            Some(clip) => clip.tracks.push(i),
            None => clips.push(Clip { animation: Animation::new(row.animation.clone()), tracks: vec![i], length: 0.0 }),
        }
    }
    for clip in &mut clips {
        let end = clip.tracks.iter().filter_map(|&i| rows[i].track.as_ref().ok()).map(Track::end).fold(0.0, f32::max);
        clip.length = clip.animation.length.unwrap_or(end);
    }
    Ok(Read { rows, clips, fps: tracks.fps() })
}

/// The gap between the ruler's numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Seconds(f32),
    Frames(i64),
}

impl Step {
    /// The `n`th number: its time.
    fn time(self, n: i64, fps: f32) -> f32 {
        match self {
            Step::Seconds(s) => n as f32 * s,
            Step::Frames(frames) => (n * frames) as f32 / fps,
        }
    }
    fn label(self, n: i64) -> String {
        match self {
            Step::Seconds(s) => seconds(n as f32 * s),
            Step::Frames(frames) => format!("{}f", n * frames),
        }
    }
}

/// The view's time window: the time at its left edge, and its zoom.
#[derive(Debug, Clone, Copy)]
struct Window {
    start: f32,
    px_per_s: f32,
}

impl Window {
    fn x(&self, lanes: Rect, t: f32) -> f32 {
        lanes.left() + (t - self.start) * self.px_per_s
    }
    fn time(&self, lanes: Rect, x: f32) -> f32 {
        self.start + (x - lanes.left()) / self.px_per_s
    }
    /// What the ruler counts at this zoom, each number with room: frames
    /// (`fps` a second) once a second is `FRAMES_FROM` wide, a number of
    /// them that whole seconds fall on; else seconds.
    fn step(&self, fps: f32) -> Step {
        /// Pixels a second: room for four numbers in it.
        const FRAMES_FROM: f32 = 224.0;
        let fits = |seconds: f32| seconds * self.px_per_s >= 56.0;
        let second = fps.round() as i64;
        let whole = (fps - second as f32).abs() < 1e-3;
        // (23.976 fps: no frame is on a second, so any handy number.)
        let handy = |n: &i64| if whole { second % n == 0 } else { [1, 2, 5, 10, 20].contains(n) };
        let frames = (1..second).filter(handy).find(|&n| fits(n as f32 / fps));
        if let Some(frames) = frames.filter(|_| self.px_per_s >= FRAMES_FROM) {
            return Step::Frames(frames);
        }
        Step::Seconds([1.0, 2.0, 5.0, 10.0, 30.0, 60.0].into_iter().find(|&s| fits(s)).unwrap_or(120.0))
    }
    /// The vertical stripes over `area`: the second half of every gap
    /// between the ruler's numbers.
    fn bands(&self, area: Rect, fps: f32) -> Vec<Rect> {
        let half = self.step(fps).time(1, fps) / 2.0;
        let first = (self.start / half).floor().max(0.0) as i64;
        let last = (self.time(area, area.right()) / half).ceil() as i64;
        (first..last)
            .filter(|n| n % 2 == 1)
            .map(|n| {
                let x = |n: i64| self.x(area, n as f32 * half).clamp(area.left(), area.right());
                Rect::from_min_max(pos2(x(n), area.top()), pos2(x(n + 1), area.bottom()))
            })
            .collect()
    }
}

/// A key being dragged: where it is now.
#[derive(Debug, Clone, Copy)]
struct KeyDrag {
    track: usize,
    key: usize,
    time: f32,
}

/// The Timeline view.
pub struct TimelineApp {
    /// The scene's file name, and its tracks' rows (none: no scene editor).
    file: Option<String>,
    rows: Vec<Row>,
    /// The scene's animations, each with its rows and length.
    clips: Vec<Clip>,
    /// The scene's frame rate: what keys and the playhead snap to.
    fps: f32,
    /// The text isn't TOML just now (the rows are the last that were).
    error: Option<String>,
    /// The animation shown (one that only tracks name, or none yet).
    animation: String,
    time: f32,
    playing: bool,
    /// Keys and the playhead snap to frames (Shift: the other way).
    snap: bool,
    /// The selected track (a row) and key.
    track: Option<usize>,
    key: Option<usize>,
    /// After a move: the key to select once the text comes back (its time).
    reselect: Option<(usize, f32)>,
    drag: Option<KeyDrag>,
    /// Values being typed or dragged in the bars (sent once let go).
    value_edit: Option<(Part, Vec<f32>)>,
    name_edit: Option<String>,
    length_edit: Option<f32>,
    fps_edit: Option<f32>,
    names_width: f32,
    window: Window,
    /// Fit the window to the animation next frame (a new file or animation).
    fit: bool,
    outgoing: Vec<String>,
}

impl Default for TimelineApp {
    fn default() -> Self {
        Self {
            file: None,
            rows: Vec::new(),
            clips: Vec::new(),
            fps: DEFAULT_FPS,
            error: None,
            animation: MAIN.to_owned(),
            time: 0.0,
            playing: false,
            snap: true,
            track: None,
            key: None,
            reselect: None,
            drag: None,
            value_edit: None,
            name_edit: None,
            length_edit: None,
            fps_edit: None,
            names_width: NAMES,
            window: Window { start: 0.0, px_per_s: 100.0 },
            fit: true,
            outgoing: Vec::new(),
        }
    }
}

impl TimelineApp {
    pub fn new() -> Self {
        Self::default()
    }

    /// One message from the extension. Bad input is ignored.
    pub fn receive(&mut self, json: &str) {
        let Ok(message) = serde_json::from_str::<TimelineMessage>(json) else { return };
        match message {
            TimelineMessage::Scene { file, text, time, animation } => {
                let new_file = self.file.as_ref() != Some(&file);
                if new_file {
                    self.track = None;
                    self.key = None;
                    self.reselect = None;
                    self.playing = false;
                    self.fit = true;
                }
                if !self.playing && time.is_finite() {
                    self.time = time.max(0.0);
                }
                self.file = Some(file);
                match read(&text) {
                    Ok(read) => {
                        self.rows = read.rows;
                        self.clips = read.clips;
                        self.fps = read.fps;
                        self.error = None;
                    }
                    Err(error) => self.error = Some(error),
                }
                // The editor's animation for a scene just shown; after that
                // the view's (it's the one that picks), unless it's gone.
                if new_file && let Some(name) = animation {
                    self.animation = name;
                }
                if !self.clips.is_empty() && self.clip().is_none() {
                    let name = self.clips[0].animation.name.clone();
                    self.pick(name);
                }
                self.settle_selection();
            }
            TimelineMessage::Clear => {
                *self = Self { window: self.window, names_width: self.names_width, snap: self.snap, ..Self::default() }
            }
            TimelineMessage::Show { name } => {
                if self.animation != name && self.clips.iter().any(|c| c.animation.name == name) {
                    self.pick(name);
                }
            }
            TimelineMessage::Unknown => {}
        }
    }

    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outgoing)
    }

    fn post(&mut self, request: &TimelineRequest) {
        if let Ok(json) = serde_json::to_string(request) {
            self.outgoing.push(json);
        }
    }

    /// The animation shown, as it plays.
    fn clip(&self) -> Option<&Clip> {
        self.clips.iter().find(|c| c.animation.name == self.animation)
    }

    /// Show animation `name` from its start.
    fn pick(&mut self, name: String) {
        self.animation = name;
        self.time = 0.0;
        self.playing = false;
        self.track = None;
        self.key = None;
        self.name_edit = None;
        self.length_edit = None;
        self.fit = true;
        self.post(&TimelineRequest::Time { seconds: 0.0, animation: self.animation.clone() });
    }

    /// The selection still pointing at a track (of the animation shown) and
    /// key the rows have (a moved key found again by its time).
    fn settle_selection(&mut self) {
        if let Some((track, time)) = self.reselect.take()
            && let Some(Ok(t)) = self.rows.get(track).map(|r| r.track.as_ref())
        {
            self.track = Some(track);
            self.key = t.keys.iter().position(|k| (k.time - time).abs() < 1e-3);
        }
        if self.track.is_some_and(|t| self.rows.get(t).is_none_or(|r| r.animation != self.animation)) {
            self.track = None;
        }
        let keys = self.selected_track().map_or(0, |t| t.keys.len());
        if self.key.is_some_and(|k| k >= keys) {
            self.key = None;
        }
        self.value_edit = None;
        self.length_edit = None;
        self.fps_edit = None;
    }

    fn selected_track(&self) -> Option<&Track> {
        self.rows.get(self.track?)?.track.as_ref().ok()
    }

    fn set_time(&mut self, seconds: f32) {
        let seconds = seconds.max(0.0);
        if seconds != self.time {
            self.time = seconds;
            self.post(&TimelineRequest::Time { seconds, animation: self.animation.clone() });
        }
    }

    /// Ask for `kind` on track `track`.
    fn edit(&mut self, track: usize, kind: TrackEditKind) {
        let Some(row) = self.rows.get(track) else { return };
        let edit = TrackEdit { kind, track, entity: row.entity.clone(), field: row.field.clone() };
        self.post(&TimelineRequest::TrackEdit { edit });
    }

    fn edit_animation(&mut self, edit: AnimationEdit) {
        self.post(&TimelineRequest::AnimationEdit { edit });
    }

    /// Track `track`'s value at `time`, as its animation plays it.
    fn value_at(&self, track: &Track, time: f32) -> Option<Sample> {
        match self.clips.iter().find(|c| c.animation.name == track.animation) {
            Some(clip) => clip.value_at(track, time),
            None => track.sample(time, None),
        }
    }

    /// Track `track`'s parts at `time` as keys write them (a rotation in
    /// degrees near the nearest rotation key's), each with the field it
    /// keys (`Light.intensity`; `Transform.translation`).
    fn keyable_at(&self, track: &Track, time: f32) -> Vec<(Part, String, TrackValue)> {
        let Some(sample) = self.value_at(track, time) else { return Vec::new() };
        match sample {
            Sample::Value(value) => vec![(Part::Value, track.field.clone(), value)],
            Sample::Pose(pose) => {
                let field = |part: Part| format!("{}.{}", track.field, part.word());
                let three = |v: [f32; 3]| TrackValue::vector(&v).expect("3 numbers");
                let mut out = Vec::new();
                if let Some(t) = pose.translation {
                    out.push((Part::Translation, field(Part::Translation), three(t.to_array())));
                }
                if let Some(q) = pose.rotation {
                    let nearest = track
                        .keys
                        .iter()
                        .filter_map(|k| k.rotation_degrees.map(|d| (k.time, d)))
                        .min_by(|a, b| (a.0 - time).abs().total_cmp(&(b.0 - time).abs()))
                        .map_or([0.0; 3], |(_, d)| d);
                    out.push((Part::Rotation, field(Part::Rotation), three(degrees_near(q, nearest))));
                }
                if let Some(s) = pose.scale {
                    out.push((Part::Scale, field(Part::Scale), s));
                }
                out
            }
        }
    }

    /// Key track `track`'s own value at `time` (a key where there was
    /// none). A `Transform`'s: one part is asked for, and the helper
    /// keys the whole Transform with it, as one edit.
    fn key_at(&mut self, track: usize, time: f32) {
        let Some(row) = self.rows.get(track) else { return };
        let Ok(t) = &row.track else { return };
        let Some((_, field, value)) = self.keyable_at(t, time).into_iter().next() else { return };
        let request = TimelineRequest::Key { edit: KeyEdit { animation: row.animation.clone(), entity: row.entity.clone(), field, time, value } };
        self.post(&request);
    }

    /// `t` on the frame grid when snapping (`invert`: Shift held), else to
    /// the millisecond.
    fn snap(&self, t: f32, invert: bool) -> f32 {
        snap(t, self.fps, self.snap != invert)
    }

    /// The animation's length (seconds; none or 0: at least 1 shown).
    fn length(&self) -> f32 {
        self.clip().map_or(0.0, |c| c.length)
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        match history::shortcuts(ui.ctx()) {
            (true, _) => self.outgoing.push(json(&HistoryRequest::Undo)),
            (_, true) => self.outgoing.push(json(&HistoryRequest::Redo)),
            _ => {}
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if self.file.is_none() {
                ui.weak("Open a scene (a .scene.toml) to see its animations.");
                return;
            }
            self.play(ui);
            self.keys_pressed(ui);
            self.animation_bar(ui);
            self.toolbar(ui);
            ui.separator();
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().warn_fg_color, format!("{} {error}", icons::WARNING));
            }
            if !self.rows.iter().any(|r| r.animation == self.animation) {
                ui.weak(format!(
                    "No tracks in `{}`. Select an entity and press the diamond beside a value in the Properties view to key it at the playhead.",
                    self.animation
                ));
                return;
            }
            self.tracks(ui);
        });
    }

    /// Play or pause; played at the end of one that doesn't loop: again
    /// from the start.
    fn toggle_play(&mut self) {
        if !self.playing && let Some(clip) = self.clip()
            && !clip.animation.looping
            && self.time >= clip.length
        {
            self.set_time(0.0);
        }
        self.playing = !self.playing;
    }

    /// Playing: the playhead moves on; at the length, round to the start
    /// (looping) or stopped there.
    fn play(&mut self, ui: &Ui) {
        if !self.playing {
            return;
        }
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let (length, looping) = self.clip().map_or((0.0, false), |c| (c.length, c.animation.looping));
        let mut t = self.time + dt;
        if t >= length {
            if looping && length > 0.0 {
                t = t.rem_euclid(length);
            } else {
                t = length;
                self.playing = false;
            }
        }
        self.set_time(t);
        ui.ctx().request_repaint();
    }

    /// Space: play/pause; Delete: the selected key; Home: to the start;
    /// ←/→: a frame back or on.
    fn keys_pressed(&mut self, ui: &Ui) {
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (space, delete, home, left, right) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                i.key_pressed(egui::Key::Home),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
            )
        });
        if space {
            self.toggle_play();
        }
        if home {
            self.set_time(0.0);
        }
        if left || right {
            let frame = (self.time * self.fps).round() + if right { 1.0 } else { -1.0 };
            self.set_time(frame / self.fps);
        }
        if delete && let (Some(track), Some(key)) = (self.track, self.key) {
            self.edit(track, TrackEditKind::DeleteKey { key });
            self.key = None;
        }
    }

    /// The animation: picked, added, renamed, deleted; its length, loop and
    /// autoplay. The scene's frame rate and snapping.
    fn animation_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let mut picked = None;
            egui::ComboBox::from_id_salt("animation").selected_text(RichText::new(&self.animation).strong()).show_ui(ui, |ui| {
                for clip in &self.clips {
                    let name = &clip.animation.name;
                    let text = format!("{name}  ·  {}{}", seconds(clip.length), if clip.animation.looping { " ↻" } else { "" });
                    if ui.selectable_label(*name == self.animation, text).clicked() && *name != self.animation {
                        picked = Some(name.clone());
                    }
                }
            });
            if let Some(name) = picked {
                self.pick(name);
            }
            if ui.button(icons::ADD.to_string()).on_hover_text("A new animation").clicked() {
                let taken = |name: &str| self.clips.iter().any(|c| c.animation.name == name) || name == self.animation;
                let name = (1..).map(|n| if n == 1 { "animation".to_owned() } else { format!("animation {n}") }).find(|n| !taken(n));
                if let Some(name) = name {
                    self.edit_animation(AnimationEdit::Add { name: name.clone() });
                    self.pick(name);
                }
            }
            let exists = self.clip().is_some();
            // Its name, typed: renamed once the field is left.
            let mut name = self.name_edit.clone().unwrap_or_else(|| self.animation.clone());
            let field = ui.add_enabled(exists, egui::TextEdit::singleline(&mut name).desired_width(110.0));
            let field = field.on_hover_text("Rename the animation (its tracks follow)");
            if field.changed() {
                self.name_edit = Some(name);
            }
            if field.lost_focus()
                && let Some(to) = self.name_edit.take()
            {
                let to = to.trim().to_owned();
                if !to.is_empty() && to != self.animation && !self.clips.iter().any(|c| c.animation.name == to) {
                    let name = std::mem::replace(&mut self.animation, to.clone());
                    self.edit_animation(AnimationEdit::Rename { name, to });
                    self.post(&TimelineRequest::Time { seconds: self.time, animation: self.animation.clone() });
                }
            }
            let delete = ui.add_enabled(exists, egui::Button::new(icons::TRASH.to_string()));
            if delete.on_hover_text("Delete the animation and its tracks").clicked() {
                let name = self.animation.clone();
                self.edit_animation(AnimationEdit::Delete { name });
            }
            ui.separator();
            if let Some(clip) = self.clip().cloned() {
                self.clip_settings(ui, &clip);
                ui.separator();
            }
            let mut fps = self.fps_edit.unwrap_or(self.fps);
            let drag = egui::DragValue::new(&mut fps).speed(0.1).range(1.0..=1000.0).max_decimals(3).suffix(" fps");
            let response = ui.add(drag).on_hover_text("The scene's frame rate: what keys and the playhead snap to");
            if response.changed() {
                self.fps_edit = Some(fps);
            }
            if ((response.changed() && !response.dragged()) || response.drag_stopped())
                && let Some(fps) = self.fps_edit.take()
                && fps != self.fps
            {
                self.fps = fps;
                self.post(&TimelineRequest::Fps { fps });
            }
            let tip = format!("Snap keys and the playhead to frames (1/{} s). Shift while dragging: the other way", trim(self.fps));
            ui.toggle_value(&mut self.snap, format!("{} Snap", icon("magnet", '⌗'))).on_hover_text(tip);
        });
    }

    /// The animation's length (auto: its last key), loop, autoplay.
    fn clip_settings(&mut self, ui: &mut Ui, clip: &Clip) {
        let name = clip.animation.name.clone();
        let set = |length, looping, autoplay| AnimationEdit::Set { name: name.clone(), length, looping, autoplay };
        let mut auto = clip.animation.length.is_none();
        if ui.checkbox(&mut auto, "Auto").on_hover_text("Its length: its last key's time").changed() {
            let length = if auto { None } else { Some(clip.length.max(1.0 / self.fps)) };
            self.edit_animation(set(Some(length), None, None));
        }
        // In its range, so a 0 shown isn't clamped into a change.
        let mut length = self.length_edit.unwrap_or(clip.length).max(0.001);
        let drag = egui::DragValue::new(&mut length).speed(0.01).range(0.001..=f32::MAX).max_decimals(3).suffix(" s");
        let response = ui.add_enabled(!auto, drag).on_hover_text("Its length: where it ends, or starts again");
        if response.changed() && !auto {
            self.length_edit = Some(self.snap(length, false).max(1.0 / 1000.0));
        }
        if !auto
            && ((response.changed() && !response.dragged()) || response.drag_stopped())
            && let Some(length) = self.length_edit.take()
        {
            self.edit_animation(set(Some(Some(length)), None, None));
        }
        let looping = clip.animation.looping;
        let glyph = RichText::new(format!("{} Loop", icon("sync", '↻')));
        let glyph = if looping { glyph.color(ui.visuals().selection.stroke.color) } else { glyph };
        let tip = if looping { "Loops at its length: click to play once" } else { "Plays once: click to loop at its length" };
        if ui.add(egui::Button::new(glyph).selected(looping)).on_hover_text(tip).clicked() {
            self.edit_animation(set(None, Some(!looping), None));
        }
        let mut autoplay = clip.animation.autoplay;
        if ui.checkbox(&mut autoplay, "Autoplay").on_hover_text("Plays when the scene starts; off: when the game says").changed() {
            self.edit_animation(set(None, None, Some(autoplay)));
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        // A whole Transform's key is wide: on to a second line when it must.
        ui.horizontal_wrapped(|ui| {
            let start = icon("debug-reverse-continue", '⏮');
            if ui.button(start.to_string()).on_hover_text("To the start (Home)").clicked() {
                self.set_time(0.0);
            }
            let (glyph, tip) =
                if self.playing { (icon("debug-pause", '⏸'), "Pause (Space)") } else { (icon("play", '▶'), "Play (Space)") };
            if ui.button(glyph.to_string()).on_hover_text(tip).clicked() {
                self.toggle_play();
            }
            let mut t = self.time;
            let drag = egui::DragValue::new(&mut t).speed(0.01).range(0.0..=f32::MAX).max_decimals(3).suffix(" s");
            if steady(ui, "00.000 s", drag).on_hover_text("The playhead").changed() {
                self.set_time(t);
            }
            let frame = egui::Label::new(RichText::new(format!("frame {}", (self.time * self.fps).round() as i64)).weak());
            steady(ui, "frame 0000", frame).on_hover_text("←/→: a frame back or on");
            if ui.button(icon("screen-full", '⛶').to_string()).on_hover_text("Fit the animation in view").clicked() {
                self.fit = true;
            }
            let add = ui
                .add_enabled(self.selected_track().is_some(), egui::Button::new(format!("{} Key", icons::ADD)))
                .on_hover_text("Key the selected track's value at the playhead")
                .on_disabled_hover_text("Select a track (its row) to key it");
            if add.clicked()
                && let Some(track) = self.track
            {
                self.key_at(track, self.time);
            }
            ui.separator();
            self.key_bar(ui);
        });
    }


    /// The selected key: its time, value and interpolation, edited; delete.
    fn key_bar(&mut self, ui: &mut Ui) {
        let (Some(track), Some(k)) = (self.track, self.key) else {
            ui.weak("Click a key to edit it.");
            return;
        };
        let Some(key) = self.selected_track().and_then(|t| t.keys.get(k)).copied() else { return };
        ui.label(RichText::new(&self.rows[track].field).strong());
        let mut time = key.time;
        let response =
            steady(ui, "00.000 s", egui::DragValue::new(&mut time).speed(0.01).range(0.0..=f32::MAX).max_decimals(3).suffix(" s"));
        if response.changed() {
            self.set_key_local(track, k, |key| key.time = time);
        }
        if (response.changed() && !response.dragged()) || response.drag_stopped() {
            let time = self.selected_track().and_then(|t| t.keys.get(k)).map_or(time, |key| key.time);
            self.reselect = Some((track, time));
            self.edit(track, TrackEditKind::SetKey { key: k, time: Some(time), value: None, part: None, interpolation: None });
        }
        let Some(t) = self.selected_track().cloned() else { return };
        for part in Part::ALL {
            let label = part_label(part);
            let Some(value) = key.part(part) else { continue };
            if !label.is_empty() {
                ui.label(label);
            }
            if let Some(mut on) = value.as_bool() {
                let word = value_text(value);
                if ui.checkbox(&mut on, word).changed() {
                    let value = TrackValue::bool(on);
                    self.set_key_local(track, k, |key| {
                        key.set_part(part, Some(value));
                    });
                    self.edit(track, TrackEditKind::SetKey { key: k, time: None, value: Some(value), part: None, interpolation: None });
                }
                continue;
            }
            let mut values = match &self.value_edit {
                Some((p, values)) if *p == part => values.clone(),
                _ => value.as_slice().to_vec(),
            };
            let (mut changed, mut done) = (false, false);
            for v in &mut values {
                let speed = if part == Part::Rotation { 0.5 } else { 0.01 };
                let response = steady(ui, "-000.000", egui::DragValue::new(v).speed(speed).max_decimals(4));
                changed |= response.changed();
                done |= (response.changed() && !response.dragged()) || response.drag_stopped();
            }
            if changed {
                self.value_edit = Some((part, values.clone()));
                if let Some(value) = TrackValue::from_slice(&values) {
                    self.set_key_local(track, k, |key| {
                        key.set_part(part, Some(value));
                    });
                }
            }
            if done {
                self.value_edit = None;
                if let Some(value) = TrackValue::from_slice(&values) {
                    let kind = match part {
                        Part::Value => TrackEditKind::SetKey { key: k, time: None, value: Some(value), part: None, interpolation: None },
                        _ => TrackEditKind::SetKey { key: k, time: None, value: Some(value), part: Some(part), interpolation: None },
                    };
                    self.edit(track, kind);
                }
            }
        }
        // Keys made here hold the whole Transform; one written by hand may not.
        if t.is_pose() && key.parts().count() < 3 {
            let whole = ui.button(format!("{} Whole Transform", icons::ADD));
            if whole.on_hover_text("Key the rest of the Transform here too, as it is at this time").clicked() {
                self.key_at(track, key.time);
            }
        }
        // True or false only holds: nothing to choose.
        let switch = key.value.is_some_and(|v| v.as_bool().is_some());
        let mut picked = None;
        ui.add_enabled_ui(!switch, |ui| egui::ComboBox::from_id_salt("interpolation").selected_text(if switch { Interpolation::Constant } else { key.interpolation }.word()).show_ui(ui, |ui| {
            for way in Interpolation::ALL {
                if ui.selectable_label(way == key.interpolation, way.word()).clicked() && way != key.interpolation {
                    picked = Some(way);
                }
            }
        }));
        if let Some(way) = picked {
            self.set_key_local(track, k, |key| key.interpolation = way);
            self.edit(track, TrackEditKind::SetKey { key: k, time: None, value: None, part: None, interpolation: Some(way) });
        }
        if ui.button(icons::TRASH.to_string()).on_hover_text("Delete this key (Delete)").clicked() {
            self.edit(track, TrackEditKind::DeleteKey { key: k });
            self.key = None;
        }
    }

    /// Change the view's copy of a key (shown before the text comes back).
    fn set_key_local(&mut self, track: usize, key: usize, change: impl FnOnce(&mut okami_animation::Key)) {
        if let Some(Ok(t)) = self.rows.get_mut(track).map(|r| r.track.as_mut())
            && let Some(key) = t.keys.get_mut(key)
        {
            change(key);
        }
    }

    /// The ruler, then a row per track of the animation (grouped by
    /// entity), the playhead over them; the names column's edge drags.
    fn tracks(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        self.names_width = self.names_width.clamp(100.0, (width - 80.0).max(100.0));
        let names = self.names_width;
        let lanes_left = ui.max_rect().left() + names;
        let lanes_width = (width - names).max(40.0);
        if self.fit {
            self.fit = false;
            let end = self.length().max(1.0);
            let px_per_s = ((lanes_width - 64.0) / end).max(1.0);
            // A little room left of 0, so a key there shows whole.
            self.window = Window { start: -12.0 / px_per_s, px_per_s };
        }
        // The ruler.
        let (ruler, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
        let ruler = Rect::from_min_max(pos2(lanes_left, ruler.top()), pos2(lanes_left + lanes_width, ruler.bottom()));
        let scrub = ui.interact(ruler, ui.make_persistent_id("ruler"), Sense::click_and_drag());
        if (scrub.clicked() || scrub.dragged())
            && let Some(at) = scrub.interact_pointer_pos()
        {
            let shift = ui.input(|i| i.modifiers.shift);
            let t = self.snap(self.window.time(ruler, at.x), shift);
            self.set_time(t);
        }
        // First, so the ruler and the rows are drawn by the same window.
        self.zoom_and_pan(ui, ruler);
        self.draw_ruler(ui, ruler);

        // The animation's rows, entities in the order the file first names them.
        let mut order: Vec<usize> = (0..self.rows.len()).filter(|&i| self.rows[i].animation == self.animation).collect();
        let first = |entity: &str| self.rows.iter().position(|r| r.entity == entity).unwrap_or(0);
        order.sort_by_key(|&i| first(&self.rows[i].entity));

        let lanes_top = ui.cursor().top();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Behind the rows, the gaps between them and the room below.
            let view = ui.clip_rect();
            let lanes = Rect::from_min_max(pos2(lanes_left, view.top()), pos2(lanes_left + lanes_width, view.bottom()));
            self.draw_bands(ui.painter(), lanes, ui.visuals());
            let mut last_entity: Option<&str> = None;
            let rows = self.rows.clone();
            for &i in &order {
                let row = &rows[i];
                if last_entity != Some(row.entity.as_str()) {
                    last_entity = Some(row.entity.as_str());
                    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
                    let name = if row.entity.is_empty() { "(no entity)" } else { row.entity.as_str() };
                    let painter = ui.painter_at(Rect::from_min_max(rect.min, pos2(lanes_left - 4.0, rect.bottom())));
                    painter.text(
                        pos2(rect.left() + 4.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        name,
                        FontId::proportional(13.0),
                        ui.visuals().strong_text_color(),
                    );
                }
                self.row(ui, i, row, width, lanes_left, lanes_width);
            }
        });
        let bottom = ui.max_rect().bottom().max(lanes_top);
        // The names column's edge: drag to widen or narrow it.
        let edge = Rect::from_min_max(pos2(lanes_left - 3.0, ruler.top()), pos2(lanes_left + 3.0, bottom));
        let drag = ui.interact(edge, ui.make_persistent_id("names edge"), Sense::drag());
        if drag.hovered() || drag.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if drag.dragged() {
            self.names_width += drag.drag_delta().x;
        }
        let stroke = if drag.hovered() || drag.dragged() {
            Stroke::new(2.0, ui.visuals().selection.stroke.color)
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        ui.painter().line_segment([pos2(lanes_left, ruler.top()), pos2(lanes_left, bottom)], stroke);
        // The playhead, over the ruler and every row.
        let x = self.window.x(ruler, self.time);
        if (ruler.left()..=ruler.right()).contains(&x) {
            let color = ui.visuals().selection.stroke.color;
            let painter = ui.painter_at(Rect::from_min_max(ruler.min, pos2(ruler.right(), bottom)));
            painter.line_segment([pos2(x, ruler.top()), pos2(x, bottom)], Stroke::new(1.5, color));
            painter.add(Shape::convex_polygon(
                vec![pos2(x - 5.0, ruler.top()), pos2(x + 5.0, ruler.top()), pos2(x, ruler.top() + 7.0)],
                color,
                Stroke::NONE,
            ));
        }
    }

    /// The stripes behind the keys (`Window::bands`), faint in any theme.
    fn draw_bands(&self, painter: &egui::Painter, area: Rect, visuals: &egui::Visuals) {
        let color = visuals.text_color().gamma_multiply(0.06);
        for band in self.window.bands(area, self.fps) {
            painter.rect_filled(band, 0.0, color);
        }
    }

    /// Past the animation's length, in a lane or the ruler: shaded, its end
    /// a line.
    fn shade_past_end(&self, painter: &egui::Painter, area: Rect, visuals: &egui::Visuals) {
        let x = self.window.x(area, self.length());
        if x < area.right() {
            let past = Rect::from_min_max(pos2(x.max(area.left()), area.top()), area.max);
            painter.rect_filled(past, 0.0, Color32::from_black_alpha(if visuals.dark_mode { 70 } else { 30 }));
            painter.line_segment([pos2(x, area.top()), pos2(x, area.bottom())], Stroke::new(1.0, visuals.weak_text_color()));
        }
    }

    fn draw_ruler(&self, ui: &Ui, ruler: Rect) {
        let painter = ui.painter_at(ruler);
        let visuals = ui.visuals();
        painter.rect_filled(ruler, 0.0, visuals.faint_bg_color);
        let to = self.window.time(ruler, ruler.right());
        // Frames, when there's room to see them.
        let frame = 1.0 / self.fps;
        if frame * self.window.px_per_s >= 6.0 {
            let first = (self.window.start / frame).floor().max(0.0) as i64;
            let last = (to / frame).ceil() as i64;
            for n in first..=last {
                let x = self.window.x(ruler, n as f32 * frame);
                painter.line_segment([pos2(x, ruler.bottom() - 3.0), pos2(x, ruler.bottom())], visuals.widgets.noninteractive.bg_stroke);
            }
        }
        let step = self.window.step(self.fps);
        let gap = step.time(1, self.fps);
        let first = (self.window.start / gap).floor() as i64;
        let last = (to / gap).ceil() as i64;
        for n in first.max(0)..=last {
            let x = self.window.x(ruler, step.time(n, self.fps));
            painter.line_segment([pos2(x, ruler.bottom() - 6.0), pos2(x, ruler.bottom())], visuals.widgets.noninteractive.fg_stroke);
            painter.text(
                pos2(x + 3.0, ruler.center().y - 2.0),
                Align2::LEFT_CENTER,
                step.label(n),
                FontId::proportional(11.0),
                visuals.weak_text_color(),
            );
        }
        self.shade_past_end(&painter, ruler, visuals);
        if let Some(clip) = self.clip().filter(|c| c.animation.looping) {
            let x = self.window.x(ruler, clip.length);
            painter.text(pos2(x - 4.0, ruler.center().y - 2.0), Align2::RIGHT_CENTER, icon("sync", '↻'), FontId::proportional(11.0), visuals.text_color());
        }
    }

    /// Over the ruler or the rows: Ctrl+scroll (or a pinch) zooms about the
    /// pointer, Shift+scroll (or a sideways swipe) pans.
    fn zoom_and_pan(&mut self, ui: &Ui, ruler: Rect) {
        let area = Rect::from_min_max(ruler.min, pos2(ruler.right(), ui.max_rect().bottom()));
        let Some(pointer) = ui.input(|i| i.pointer.hover_pos()).filter(|p| area.contains(*p)) else { return };
        let (zoom, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
        if zoom != 1.0 {
            let at = self.window.time(ruler, pointer.x);
            self.window.px_per_s = (self.window.px_per_s * zoom).clamp(4.0, 4000.0);
            self.window.start = at - (pointer.x - ruler.left()) / self.window.px_per_s;
        }
        if scroll.x != 0.0 {
            self.window.start -= scroll.x / self.window.px_per_s;
        }
        // Not before the start, but a little room left of it.
        self.window.start = self.window.start.max(-12.0 / self.window.px_per_s);
    }

    /// Track `i`'s row: its name and delete button, then its lane of keys.
    fn row(&mut self, ui: &mut Ui, i: usize, row: &Row, width: f32, lanes_left: f32, lanes_width: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
        let names = Rect::from_min_max(rect.min, pos2(lanes_left, rect.bottom()));
        let lane = Rect::from_min_max(pos2(lanes_left, rect.top()), pos2(lanes_left + lanes_width, rect.bottom()));
        let selected = self.track == Some(i);
        let visuals = ui.visuals().clone();
        if selected {
            ui.painter().rect_filled(rect, 0.0, visuals.selection.bg_fill.gamma_multiply(0.35));
        }

        // The name: click selects the track.
        let pick = ui.interact(names, ui.make_persistent_id(("track", i)), Sense::click());
        if pick.clicked() {
            self.track = Some(i);
            self.key = None;
        }
        let error = row.track.as_ref().err().cloned();
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(names.shrink2(vec2(4.0, 0.0)))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        if child.small_button(icons::TRASH.to_string()).on_hover_text("Delete this track").clicked() {
            self.edit(i, TrackEditKind::DeleteTrack);
        }
        child.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add_space(12.0);
            let label = if let Some(error) = &error {
                ui.add(egui::Label::new(RichText::new(format!("{} {}", icons::WARNING, row.field)).color(visuals.warn_fg_color)).truncate())
                    .on_hover_text(error)
            } else if let Some(track) = row.track.as_ref().ok().filter(|t| t.is_pose()) {
                // A Transform: one row, the parts it keys after its name.
                let parts: Vec<&str> = track.parts().map(part_label).collect();
                let mut text = egui::text::LayoutJob::default();
                text.append(&row.field, 0.0, egui::TextFormat { color: visuals.text_color(), ..Default::default() });
                text.append(&format!("  {}", parts.join(" · ")), 0.0, egui::TextFormat {
                    color: visuals.weak_text_color(),
                    font_id: FontId::proportional(11.0),
                    ..Default::default()
                });
                ui.add(egui::Label::new(text).truncate())
            } else {
                ui.add(egui::Label::new(&row.field).truncate())
            };
            if let Ok(track) = &row.track
                && let Some(value) = self.value_at(track, self.time)
            {
                label.on_hover_text(format!("{} at the playhead", sample_text(&value)));
            }
        });

        // The lane.
        let painter = ui.painter_at(lane);
        painter.rect_filled(lane, 0.0, visuals.extreme_bg_color.gamma_multiply(if i.is_multiple_of(2) { 1.0 } else { 0.8 }));
        self.draw_bands(&painter, lane, &visuals);
        let Ok(track) = &row.track else {
            if let Some(error) = &error {
                painter.text(lane.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, error, FontId::proportional(11.0), visuals.warn_fg_color);
            }
            return;
        };
        self.shade_past_end(&painter, lane, &visuals);
        let mid = lane.center().y;
        // Double-click: a key of the track's own value there.
        let background = ui.interact(lane, ui.make_persistent_id(("lane", i)), Sense::click());
        if background.clicked() {
            self.track = Some(i);
            self.key = None;
        }
        if background.double_clicked()
            && let Some(at) = background.interact_pointer_pos()
        {
            let shift = ui.input(|i| i.modifiers.shift);
            let t = self.snap(self.window.time(lane, at.x), shift).max(0.0);
            self.key_at(i, t);
        }
        // How each key goes on to the next: a thin line (linear), a bar
        // (constant: held); smooth, nothing.
        for (a, b) in track.keys.iter().zip(track.keys.iter().skip(1)) {
            let (xa, xb) = (self.window.x(lane, a.time), self.window.x(lane, b.time));
            let color = visuals.weak_text_color();
            let switch = a.value.is_some_and(|v| v.as_bool().is_some());
            match if switch { Interpolation::Constant } else { a.interpolation } {
                Interpolation::Linear => {
                    painter.line_segment([pos2(xa, mid), pos2(xb, mid)], Stroke::new(1.0, color.gamma_multiply(0.7)));
                }
                Interpolation::Constant => {
                    let bar = Rect::from_min_max(pos2(xa, mid - 3.0), pos2(xb, mid + 3.0));
                    painter.rect_filled(bar, 1.0, color.gamma_multiply(0.35));
                }
                Interpolation::Bezier => {}
            }
        }
        for (k, key) in track.keys.iter().enumerate() {
            let dragging = self.drag.filter(|d| d.track == i && d.key == k);
            let time = dragging.map_or(key.time, |d| d.time);
            let center = pos2(self.window.x(lane, time), mid);
            let hit = Rect::from_center_size(center, Vec2::splat(MARK * 2.0 + 4.0));
            let response = ui.interact(hit, ui.make_persistent_id(("key", i, k)), Sense::click_and_drag());
            if response.clicked() || response.drag_started() {
                self.track = Some(i);
                self.key = Some(k);
                self.value_edit = None;
            }
            if response.dragged()
                && let Some(at) = response.interact_pointer_pos()
            {
                let shift = ui.input(|i| i.modifiers.shift);
                let t = self.snap(self.window.time(lane, at.x), shift).max(0.0);
                self.drag = Some(KeyDrag { track: i, key: k, time: t });
            }
            if response.drag_stopped()
                && let Some(drag) = self.drag.take()
                && drag.time != key.time
            {
                self.set_key_local(i, k, |key| key.time = drag.time);
                self.reselect = Some((i, drag.time));
                self.edit(i, TrackEditKind::SetKey { key: k, time: Some(drag.time), value: None, part: None, interpolation: None });
            }
            let response = response.on_hover_text(format!(
                "{} (frame {}) · {} · {}",
                seconds(time),
                trim(time * self.fps),
                key.interpolation.word(),
                key_text(key)
            ));
            let on = selected && self.key == Some(k);
            let fill = if on { visuals.selection.stroke.color } else if response.hovered() { visuals.strong_text_color() } else { visuals.text_color() };
            mark(&painter, center, fill, visuals.extreme_bg_color);
        }
    }
}

/// The codicon `name`, else `fallback`.
/// Adds `widget` at a fixed width, that of `widest` in the body font plus
/// a button's padding, so a number whose digits change (the playhead
/// while playing, a value while dragging) doesn't move what follows it.
/// Text inside is centred; wider text still shows, overflowing.
fn steady(ui: &mut Ui, widest: &str, widget: impl egui::Widget) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = ui.painter().layout_no_wrap(widest.to_owned(), font, Color32::WHITE).size().x;
    let size = vec2(text + 2.0 * ui.spacing().button_padding.x, ui.spacing().interact_size.y);
    ui.add_sized(size, widget)
}

fn icon(name: &str, fallback: char) -> char {
    icons::by_name(name).unwrap_or(fallback)
}

/// A key's mark: a diamond (its interpolation is drawn on the lane after it).
fn mark(painter: &egui::Painter, c: Pos2, fill: Color32, outline: Color32) {
    let r = MARK + 1.0;
    let points = vec![c + vec2(0.0, -r), c + vec2(r, 0.0), c + vec2(0.0, r), c + vec2(-r, 0.0)];
    painter.add(Shape::convex_polygon(points, fill, Stroke::new(1.0, outline)));
}

/// What the key bar calls a part (a field's value: nothing).
fn part_label(part: Part) -> &'static str {
    match part {
        Part::Value => "",
        Part::Translation => "Move",
        Part::Rotation => "Turn °",
        Part::Scale => "Scale",
    }
}

/// A key's value or parts, for a tooltip: `2.5`, `Move [0, 1, 0] · Turn ° [0, 90, 0]`.
fn key_text(key: &Key) -> String {
    key.parts()
        .filter_map(|part| {
            let value = value_text(key.part(part)?);
            Some(if part == Part::Value { value } else { format!("{} {value}", part_label(part)) })
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A track's value at a time, for a tooltip (a rotation in degrees).
fn sample_text(sample: &Sample) -> String {
    match sample {
        Sample::Value(v) => value_text(*v),
        Sample::Pose(pose) => {
            let mut parts = Vec::new();
            if let Some(t) = pose.translation {
                parts.push(format!("Move {}", values_text(&t.to_array())));
            }
            if let Some(q) = pose.rotation {
                parts.push(format!("Turn ° {}", values_text(&okami_animation::degrees(q))));
            }
            if let Some(s) = pose.scale {
                parts.push(format!("Scale {}", values_text(s.as_slice())));
            }
            parts.join(" · ")
        }
    }
}

/// `t` on the grid of `fps` frames a second (`frames`), else to the
/// millisecond.
fn snap(t: f32, fps: f32, frames: bool) -> f32 {
    if frames && fps > 0.0 { (t * fps).round() / fps } else { (t * 1000.0).round() / 1000.0 }
}

/// `1.5s`, `0.25s`.
fn seconds(t: f32) -> String {
    format!("{}s", trim(t))
}

fn trim(x: f32) -> String {
    let s = format!("{:.3}", x);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// A field's value: `2.5`, `[0, 1, 0]`, `on`.
fn value_text(value: TrackValue) -> String {
    match value.as_bool() {
        Some(on) => if on { "on" } else { "off" }.into(),
        None => values_text(value.as_slice()),
    }
}

/// `2.5`, `[0, 1.5, 0]`.
fn values_text(values: &[f32]) -> String {
    match values {
        [x] => trim(*x),
        _ => format!("[{}]", values.iter().map(|x| trim(*x)).collect::<Vec<_>>().join(", ")),
    }
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r#"
[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]

[timeline]
fps = 10

[[animation]]
name = "bounce"
length = 4
loop = true

[[track]]
animation = "bounce"
entity = "cube"
field = "Transform"
keys = [
  { time = 0, translation = [0, 0, 0] },
  { time = 2, translation = [0, 1, 0], rotation_degrees = [0, 90, 0], interpolation = "linear" },
]

[[track]]
entity = "lamp"
field = "Light.intensity"
keys = [{ time = 1, value = 3 }, { time = 0.5, value = 1 }]
"#;

    fn scene(text: &str, time: f32) -> String {
        serde_json::json!({ "type": "scene", "file": "main.scene.toml", "text": text, "time": time }).to_string()
    }

    fn frame(app: &mut TimelineApp, input: egui::RawInput) {
        let ctx = egui::Context::default();
        for raw in [egui::RawInput::default(), input] {
            ctx.run_ui(raw, |ui| app.ui(ui)).textures_delta.clear();
        }
    }

    /// Rows in file order; animations declared, then those only tracks
    /// name; a track that doesn't check shows why; a text that isn't TOML
    /// keeps the last rows.
    #[test]
    fn reads_tracks_and_animations_and_keeps_them_through_bad_text() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.5));
        assert_eq!(app.rows.len(), 2);
        assert_eq!(app.rows[0].track.as_ref().unwrap().keys.len(), 2);
        assert!(app.rows[1].track.as_ref().unwrap_err().contains("time order"), "{:?}", app.rows[1].track);
        assert_eq!(app.clips.iter().map(|c| (c.animation.name.as_str(), c.length)).collect::<Vec<_>>(), [("bounce", 4.0), ("main", 0.0)]);
        assert_eq!(app.fps, 10.0);
        assert_eq!((app.animation.as_str(), app.time), ("main", 0.5), "the editor's (main, by default)");
        assert!(app.take_outgoing().is_empty());
        // None of the file's: the first, from its start, said to the editor.
        let named = serde_json::json!({ "type": "scene", "file": "b.scene.toml", "text": SCENE, "time": 1.0, "animation": "gone" });
        app.receive(&named.to_string());
        assert_eq!((app.animation.as_str(), app.time), ("bounce", 0.0));
        assert_eq!(app.take_outgoing(), [r#"{"type":"time","seconds":0.0,"animation":"bounce"}"#]);
        app.receive(&scene("[[track]\n", 0.0));
        assert_eq!(app.rows.len(), 2, "the last rows stay");
        assert!(app.error.is_some());
        app.receive(&scene("[[animation]]\nname = \"a\"\n[[animation]]\nname = \"a\"\n", 0.0));
        assert!(app.error.as_ref().is_some_and(|e| e.contains("two animations")), "{:?}", app.error);
        frame(&mut app, egui::RawInput::default());
        assert!(app.take_outgoing().is_empty(), "drawing asks for nothing");
        app.receive(r#"{"type":"clear"}"#);
        assert!(app.file.is_none() && app.rows.is_empty());
        frame(&mut app, egui::RawInput::default());
    }

    /// A scene just shown: the editor's animation, if the file has it.
    #[test]
    fn follows_the_editors_animation_when_shown() {
        let mut app = TimelineApp::new();
        let message = serde_json::json!({ "type": "scene", "file": "a.scene.toml", "text": SCENE, "time": 1.5, "animation": "main" });
        app.receive(&message.to_string());
        assert_eq!((app.animation.as_str(), app.time), ("main", 1.5));
        assert!(app.take_outgoing().is_empty());
        // Renamed away (by the text): the first there is, said to the editor.
        app.receive(&serde_json::json!({ "type": "scene", "file": "a.scene.toml", "text": SCENE.replace("entity = \"lamp\"", "animation = \"glow\"\nentity = \"lamp\"") }).to_string());
        assert_eq!(app.animation, "bounce");
    }

    /// Edits go out by kind, naming the track or animation they were made on.
    #[test]
    fn edits_name_what_they_change() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.0));
        app.pick("bounce".into());
        app.take_outgoing();
        app.edit(0, TrackEditKind::SetKey { key: 1, time: Some(1.5), value: None, part: None, interpolation: None });
        app.edit(0, TrackEditKind::SetKey { key: 1, time: None, value: TrackValue::vector(&[0.0, 45.0, 0.0]), part: Some(Part::Rotation), interpolation: None });
        app.key_at(0, 1.0);
        app.set_time(0.25);
        app.edit_animation(AnimationEdit::Set { name: "bounce".into(), length: Some(None), looping: Some(false), autoplay: None });
        app.edit_animation(AnimationEdit::Rename { name: "bounce".into(), to: "hop".into() });
        app.post(&TimelineRequest::Fps { fps: 30.0 });
        assert_eq!(
            app.take_outgoing(),
            [
                r#"{"type":"track_edit","edit":{"kind":"set_key","key":1,"time":1.5,"track":0,"entity":"cube","field":"Transform"}}"#,
                r#"{"type":"track_edit","edit":{"kind":"set_key","key":1,"value":[0.0,45.0,0.0],"part":"rotation_degrees","track":0,"entity":"cube","field":"Transform"}}"#,
                // A Transform keyed: one part, as it is there; the helper adds the rest.
                r#"{"type":"key","edit":{"animation":"bounce","entity":"cube","field":"Transform.translation","time":1.0,"value":[0.0,0.5,0.0]}}"#,
                r#"{"type":"time","seconds":0.25,"animation":"bounce"}"#,
                r#"{"type":"animation_edit","edit":{"kind":"set","name":"bounce","length":null,"loop":false}}"#,
                r#"{"type":"animation_edit","edit":{"kind":"rename","name":"bounce","to":"hop"}}"#,
                r#"{"type":"fps","fps":30.0}"#,
            ]
        );
    }

    /// A key moved is selected again once the text comes back with it.
    #[test]
    fn a_moved_key_stays_selected() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.0));
        app.pick("bounce".into());
        app.track = Some(0);
        app.key = Some(0);
        app.reselect = Some((0, 3.0));
        let moved = SCENE.replace("{ time = 0, translation = [0, 0, 0] },\n  { time = 2, translation = [0, 1, 0], rotation_degrees = [0, 90, 0], interpolation = \"linear\" },",
            "{ time = 2, translation = [0, 1, 0], rotation_degrees = [0, 90, 0], interpolation = \"linear\" },\n  { time = 3, translation = [0, 0, 0] },");
        app.receive(&scene(&moved, 0.0));
        assert_eq!((app.track, app.key), (Some(0), Some(1)));
        // Another animation: its track isn't selectable here.
        app.pick("main".into());
        assert_eq!((app.track, app.key), (None, None));
        app.track = Some(0);
        app.receive(&scene(&moved, 0.0));
        assert_eq!(app.track, None);
    }

    /// Playing moves the playhead and says so, round at the length of one
    /// that loops; one that doesn't stops at its end.
    #[test]
    fn plays_and_loops_or_stops() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.0));
        app.pick("bounce".into());
        app.time = 3.99;
        let space = |pressed| egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        frame(&mut app, egui::RawInput { events: vec![space(true), space(false)], ..Default::default() });
        assert!(app.playing);
        let ctx = egui::Context::default();
        let run = |app: &mut TimelineApp| {
            for _ in 0..3 {
                ctx.run_ui(egui::RawInput { predicted_dt: 1.0 / 30.0, ..Default::default() }, |ui| app.ui(ui)).textures_delta.clear();
            }
        };
        run(&mut app);
        let out = app.take_outgoing();
        assert!(out.iter().all(|m| m.starts_with(r#"{"type":"time""#)), "{out:?}");
        assert!(app.playing && app.time < 1.0, "round at its length: {}", app.time);
        // Once, then stopped at the end.
        let once = SCENE.replace("loop = true", "");
        app.receive(&scene(&once, 0.0));
        app.time = 3.95;
        app.playing = true;
        run(&mut app);
        assert_eq!((app.playing, app.time), (false, 4.0), "at its length, past its last key");
        app.toggle_play();
        assert_eq!((app.playing, app.time), (true, 0.0), "played at its end: from the start");
    }

    /// The stripes are the second half of each gap between the ruler's
    /// numbers, cut at the lanes' edges, at any zoom.
    #[test]
    fn stripes_line_up_with_the_rulers_numbers() {
        let area = Rect::from_min_max(pos2(200.0, 0.0), pos2(1000.0, 90.0));
        let lefts = |start, px_per_s| -> Vec<(f32, f32)> {
            Window { start, px_per_s }.bands(area, 10.0).iter().map(|b| (b.left(), b.right())).collect()
        };
        // A number every second, 200 px apart; 0 is 50 px in.
        assert_eq!(lefts(-0.25, 200.0)[..], [(350.0, 450.0), (550.0, 650.0), (750.0, 850.0), (950.0, 1000.0)]);
        // Panned to 0.75 s: starts inside a stripe (0.5 to 1).
        assert_eq!(lefts(0.75, 200.0)[..2], [(200.0, 250.0), (350.0, 450.0)]);
        // Zoomed out: still a second, 100 px.
        assert_eq!(lefts(0.0, 100.0)[..2], [(250.0, 300.0), (350.0, 400.0)]);
        // Zoomed in: a number every 5 frames (10 a second), 128 px.
        assert_eq!(lefts(0.0, 256.0)[..2], [(264.0, 328.0), (392.0, 456.0)]);
    }

    /// Zoomed in until a second is wide, the ruler counts frames, and
    /// whole seconds are always on one of its numbers.
    #[test]
    fn the_ruler_counts_frames_zoomed_in() {
        let step = |px_per_s, fps| Window { start: 0.0, px_per_s }.step(fps);
        assert_eq!([step(4.0, 24.0), step(30.0, 24.0), step(223.0, 24.0)], [Step::Seconds(30.0), Step::Seconds(2.0), Step::Seconds(1.0)]);
        assert_eq!([step(224.0, 24.0), step(400.0, 24.0), step(4000.0, 24.0)], [Step::Frames(6), Step::Frames(4), Step::Frames(1)]);
        assert_eq!([step(224.0, 30.0), step(300.0, 30.0)], [Step::Frames(10), Step::Frames(6)]);
        // Not a whole number of frames a second; a frame a second.
        assert_eq!([step(240.0, 23.976), step(4000.0, 1.0)], [Step::Frames(10), Step::Seconds(1.0)]);
        assert_eq!((Step::Frames(12).label(3), Step::Frames(12).time(3, 24.0)), ("36f".into(), 1.5));
        assert_eq!(Step::Seconds(2.0).label(3), "6s");
    }

    #[test]
    fn formats_and_snaps() {
        assert_eq!(values_text(&[0.0, 1.5, -2.0]), "[0, 1.5, -2]");
        assert_eq!(seconds(0.25), "0.25s");
        assert_eq!(snap(0.123, 24.0, true), 3.0 / 24.0);
        assert_eq!(snap(0.123, 10.0, true), 0.1);
        assert_eq!(snap(0.1234, 24.0, false), 0.123);
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.0));
        assert_eq!(app.length(), 0.0, "main: the lamp's track doesn't read");
        assert_eq!(app.snap(0.26, false), 0.3, "on by default, to the scene's 10 fps");
        assert_eq!(app.snap(0.26, true), 0.26, "Shift: free");
    }

    /// The content browser asks for an animation: it's shown from its
    /// start (and the editor told); one the scene hasn't changes nothing.
    #[test]
    fn show_picks_an_animation() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.5));
        app.take_outgoing();
        app.receive(&serde_json::json!({ "type": "show", "name": "bounce" }).to_string());
        assert_eq!((app.animation.as_str(), app.time), ("bounce", 0.0));
        assert!(app.take_outgoing().iter().any(|m| m.contains(r#""animation":"bounce""#)));
        app.receive(&serde_json::json!({ "type": "show", "name": "nothing" }).to_string());
        assert_eq!(app.animation, "bounce");
    }
}
