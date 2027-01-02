//! The **Timeline** view (docs/design/timeline.md §5): VS Code's bottom
//! panel, in a tab of its own. It shows one animation of the active scene
//! editor's `.scene.toml` at a time (its `[[animation]]`s, picked in the
//! bar; a file's tracks without one are in `main`): its tracks a row each,
//! under their component's and their entity's, which a click closes and opens,
//! their keys as marks on a time ruler (a circle:
//! `bezier`, a diamond: `linear`, a square: `constant`), and the playhead.
//!
//! - The bar: play, the playhead; pick an animation, add one (＋); loop, snapping to
//!   frames (on by default; Shift inverts it while dragging), fit. Behind its
//!   gear, what's seldom changed: the animation's name, its length (auto: its last
//!   key), whether it plays by itself, the scene's frame rate (`[timeline] fps`),
//!   and deleting it, with its tracks.
//! - Each name has beside it what it is at the playhead: a number, or a colour's swatch.
//! - Drag on the ruler to scrub; ▶ plays (round again at the length if the
//!   animation loops, else stopping there), Space too; ←/→ a frame.
//! - Click a key to select it (its time, value and interpolation in the
//!   bar, edited there); drag it in time; Delete removes it. Double-click a
//!   row to key its value there.
//! - Drag a number's key up or down to change its value: a drag goes the way it
//!   began, in time or value; Alt, both. The lane's scale stays as it was until it's
//!   let go, and past its edge the value goes on (not out of a field's range).
//! - Drag a box from anywhere in the lanes to select every key in it, on any
//!   track; Ctrl/Cmd adds to those selected, and Ctrl/Cmd-click takes one in
//!   or out. Several are dragged, and deleted, together: one edit to undo.
//! - A number shows its curve, in a taller row with its keys on it, over the
//!   range its field is marked with (`ComponentRegistry::set_range`) or what
//!   it goes through in the animation; so does a vector with a range, a line
//!   per number. A colour shows its gradient. Other fields show how each key
//!   goes on to the next.
//! - **Sounds** ([`sounds`]): each a block with its waveform, on lanes over the tracks.
//!   ＋ Sound puts one at the playhead; click one for its file, time, volume, pan,
//!   speed and bus in the bar; drag it in time or to another lane; Delete.
//!   They're heard as it plays and as the playhead is dragged.
//! - An entity with a `Camera` has a film camera at the right of its name: a
//!   click puts the scene editor's view through it, where the playhead has it,
//!   and moving the view then keys it there; another click takes the view back.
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
//! extension ──scene { file, text, time, animation, marks,
//!           │   entity_icons, component_icons, cameras, looking } · waveforms { clips }
//!           │   · audio { config, listing } · clear──▶ Timeline
//!           ◀──time { seconds, animation, playing } · track_edits { edits } · key { edit }
//!              · sound_edits { edits } · animation_edit { edit } · fps { fps }
//!              · look_through { entity, on } · undo · redo──
//! ```
//!
//! **A particle effect's tracks** too (docs/design/particles.md, *Tracks*),
//! inside its inspector ([`crate::material`], which gives them with
//! `show_effect`): over a particle's life, 0% to 100%, so there's nothing to
//! play and no animation to pick, and tracks are added from those its
//! functions take. Those edits are made here, in the file's text
//! (`effect_tracks`), and become changes of the inspector's (`take_edits`).
//!
//! Changes show at once in the view's copy where they're dragged; the
//! extension sends the text again once it has them.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use okami_animation::{Animation, Clip, DEFAULT_FPS, Interpolation, Key, MAIN, Part, Sample, SoundCue, TimelineSettings, Track, Tracks, Value as TrackValue, clip_named, degrees_near,
    edit::{AnimationEdit, ClipEdit, KeyEdit, SoundEdit, TrackEdit, TrackEditKind},
};
use okami_protocol::{material::InspectedTrack, scene::{FieldMark, FieldMarks, Waveform}};
use okami_ui::{humanize, icons, spaced};
use serde::{Deserialize, Serialize};

mod poses;
mod sounds;

use crate::assets::Listing;
use crate::effect_tracks;
use crate::entity::{FieldType, icon_of};
use crate::history::{self, HistoryRequest};
use crate::settings_ui::icon_button;

/// A row's height, the ruler's too.
const ROW: f32 = 24.0;
/// The height of a row showing a curve.
const CURVE_ROW: f32 = 52.0;
/// The names column's width, until dragged.
const NAMES: f32 = 230.0;
/// How much further in a component's name is than its entity's, and its fields' than its.
const INDENT: f32 = 14.0;
/// Where a name's icon is (its middle), and the name: after what closes it.
const ICON: f32 = 27.0;
const NAME: f32 = 38.0;
/// How wide a camera's look-through button is.
const LOOK: f32 = 22.0;
/// How much of the names column what a track is at the playhead may take.
const NOW: f32 = 58.0;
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
        /// Which components' fields are colours or have a range.
        #[serde(default)]
        marks: FieldMarks,
        /// The entities' icons, by name, as in the scene tree, and the
        /// components' (Codicons' names).
        #[serde(default)]
        entity_icons: BTreeMap<String, String>,
        #[serde(default)]
        component_icons: BTreeMap<String, String>,
        /// The entities with a `Camera`, by name, and the one the scene
        /// editor's view is put through, if any.
        #[serde(default)]
        cameras: BTreeSet<String>,
        #[serde(default)]
        looking: Option<String>,
        /// The entities clips are for.
        #[serde(default)]
        characters: Vec<poses::Character>,
    },
    /// How the scene's sounds look, by path: all those known.
    Waveforms { clips: BTreeMap<String, Waveform> },
    /// What sounds can be picked and where they can be sent:
    /// `config/audio.toml`'s text, and the content folder's sound files.
    Audio {
        #[serde(default)]
        config: String,
        #[serde(default)]
        listing: Listing,
    },
    /// The project's glTF files with animations, and those.
    Clips { files: Vec<poses::ClipFile> },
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
    /// editor draws that animation there, and keys into it). `playing`: by
    /// itself (its sounds play on); else dragged there.
    Time {
        seconds: f32,
        animation: String,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        playing: bool,
    },
    /// Made in this order, as one step to undo.
    TrackEdits { edits: Vec<TrackEdit> },
    Key { edit: KeyEdit },
    /// Likewise, sounds.
    SoundEdits { edits: Vec<SoundEdit> },
    /// Likewise, characters' clips.
    ClipEdits { edits: Vec<ClipEdit> },
    AnimationEdit { edit: AnimationEdit },
    /// The scene's frame rate (`[timeline] fps`).
    Fps { fps: f32 },
    /// See through this camera in the scene editor, and key it by moving the
    /// view; or no more (`on: false`).
    LookThrough { entity: String, on: bool },
}

/// The particle effect shown.
#[derive(Debug, Clone)]
struct Effect {
    output: String,
    /// Its file's text, the changes made here in it.
    text: String,
    /// What its functions take.
    tracks: Vec<InspectedTrack>,
    /// The changes made here, not taken yet: the text before and after.
    edits: Vec<(String, String)>,
}

/// An effect's ruler counts hundredths of a life.
const HUNDREDTHS: f32 = 100.0;

/// One `[[track]]` of the file.
#[derive(Debug, Clone)]
struct Row {
    animation: String,
    entity: String,
    field: String,
    /// The track, or why it can't be used (shown on its row).
    track: Result<Track, String>,
}

impl Row {
    fn name(&self) -> TrackName {
        (self.animation.clone(), self.entity.clone(), self.field.clone())
    }
}

/// What the view reads of a scene's text (the State Machines view and
/// Properties too).
#[derive(Debug, Clone)]
pub(crate) struct Read {
    rows: Vec<Row>,
    sounds: Vec<sounds::SoundRow>,
    poses: Vec<poses::PoseRow>,
    /// Every animation with its rows, sounds and clips (indices) and length.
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
    let sounds = sounds::read(&table)?;
    let poses = poses::read(&table)?;
    let tracks = Tracks { timeline, animations, tracks: Vec::new(), ..Tracks::default() };
    tracks.check()?;
    // As `Tracks::clips`, but over every row (a broken track's animation
    // still listed), the lengths from the rows that read.
    let mut clips: Vec<Clip> =
        tracks.animations.iter().map(|a| Clip::new(a.clone())).collect();
    for (i, row) in rows.iter().enumerate() {
        clip_named(&mut clips, &row.animation).tracks.push(i);
    }
    for (i, sound) in sounds.iter().enumerate() {
        clip_named(&mut clips, &sound.animation).sounds.push(i);
    }
    for (i, pose) in poses.iter().enumerate() {
        clip_named(&mut clips, &pose.animation).poses.push(i);
    }
    for clip in &mut clips {
        let keyed = clip.tracks.iter().filter_map(|&i| rows[i].track.as_ref().ok()).map(Track::end);
        let started = clip.sounds.iter().filter_map(|&i| Some(sounds[i].cue.as_ref().ok()?.time));
        let posed = clip.poses.iter().filter_map(|&i| Some(poses[i].cue.as_ref().ok()?.end()));
        let end = keyed.chain(started).chain(posed).fold(0.0, f32::max);
        clip.length = clip.animation.length.unwrap_or(end);
    }
    Ok(Read { rows, sounds, poses, clips, fps: tracks.fps() })
}

/// Track `track`'s value at `time`, as its animation (of `clips`) plays it.
fn value_at(clips: &[Clip], track: &Track, time: f32) -> Option<Sample> {
    match clips.iter().find(|c| c.animation.name == track.animation) {
        Some(clip) => clip.value_at(track, time),
        None => track.sample(time, None),
    }
}

/// Track `track`'s parts at `time`, as its animation (of `clips`) plays it
/// and as keys write them (a rotation in degrees near the nearest rotation
/// key's), each with the field it keys (`Light.intensity`;
/// `Transform.translation`).
fn keyable(clips: &[Clip], track: &Track, time: f32) -> Vec<(Part, String, TrackValue)> {
    let Some(sample) = value_at(clips, track, time) else { return Vec::new() };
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

impl Read {
    /// What the tracks of `entity` in `animation` make its fields at `time`
    /// (`Light.intensity`, `Transform.translation`). On a key, that key's
    /// values as written: at a loop's end it plays its start, but an edit
    /// there goes to the key at the end.
    pub(crate) fn values_at(&self, animation: &str, entity: &str, time: f32) -> Vec<(String, TrackValue)> {
        let tracks = self.rows.iter().filter(|r| r.animation == animation && r.entity == entity).filter_map(|r| r.track.as_ref().ok());
        tracks
            .flat_map(|track| {
                let key = track.keys.iter().find(|k| (k.time - time).abs() < 1e-3);
                keyable(&self.clips, track, time)
                    .into_iter()
                    .map(move |(part, field, value)| (field, key.and_then(|k| k.part(part)).unwrap_or(value)))
            })
            .collect()
    }
}

/// An entity in the rows, or (with its name) one of its components.
type Group = (String, Option<String>);

/// One line of the rows.
#[derive(Debug, Clone, PartialEq)]
enum Line {
    /// An entity's or a component's, over its tracks (rows).
    Group { group: Group, tracks: Vec<usize> },
    Track(usize),
    /// One of the lanes of an entity's clips, and how many they are.
    Clips { entity: String, lane: u32, lanes: u32 },
}

/// The component a track's field is of, and the field; none: the component
/// is all one track (a `Transform`).
fn parts_of(field: &str) -> (&str, Option<&str>) {
    field.split_once('.').map_or((field, None), |(component, field)| (component, Some(field)))
}

/// What a track's lane shows its values as.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Graph {
    /// A line per number, from `min` at the lane's bottom to `max` at its top
    /// (the same: it never changes, a line in the middle).
    Curve { min: f32, max: f32 },
    /// Its colours, over time.
    Gradient,
}

/// How `track`, one of `clip`'s, is shown; `None`: only its keys. A field
/// marked with a range, over exactly that; any other number, over what it
/// goes through in the animation. A colour is one marked, or called one (as
/// in Properties).
fn graph(track: &Track, clip: Option<&Clip>, marks: &FieldMarks) -> Option<Graph> {
    let first = track.keys.first()?.value?;
    if first.as_bool().is_some() {
        return None;
    }
    let (component, field) = track.field.split_once('.')?;
    let mark = marks.get(component).and_then(|fields| fields.get(field));
    if let Some((min, max)) = range_of(track, marks) {
        return Some(Graph::Curve { min, max });
    }
    if first.is_number() {
        // Between two keys it's never outside them, so its ends are at keys,
        // or where the animation is cut off.
        let length = clip.map_or(track.end(), |c| c.length);
        let at_ends = [0.0, length].map(|t| track.sample(t, clip.and_then(Clip::cycle)).and_then(|s| s.value()));
        let keys = track.keys.iter().filter(|k| k.time <= length).map(|k| k.value);
        let numbers = keys.chain(at_ends).flatten().map(|v| v.as_slice()[0]).filter(|v| v.is_finite());
        let (min, max) = numbers.fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), v| (low.min(v), high.max(v)));
        return (min <= max).then_some(Graph::Curve { min, max });
    }
    ((mark.is_some() || crate::entity::is_color(field)) && first.len() >= 3).then_some(Graph::Gradient)
}

/// The least and most `track`'s field is marked to be.
fn range_of(track: &Track, marks: &FieldMarks) -> Option<(f32, f32)> {
    let (component, field) = track.field.split_once('.')?;
    match marks.get(component)?.get(field)? {
        &FieldMark::Range { min, max } => Some((min, max)),
        _ => None,
    }
}

/// The least `track`'s numbers can be set to: 0 for an effect's `size` (the
/// renderer draws a particle of less as one of none).
fn least_of(track: &Track) -> f32 {
    if track.field == "life.size" { 0.0 } else { f32::MIN }
}

/// What a lane showing `min` to `max` is dragged over: one that never
/// changes has its value in the middle, with as much room as it's big.
fn drag_scale(min: f32, max: f32) -> (f32, f32) {
    if min < max {
        return (min, max);
    }
    let half = if min == 0.0 { 0.5 } else { min.abs() / 2.0 };
    (min - half, min + half)
}

/// What `track`'s field holds, by its keys: as Properties tells it.
fn field_type(track: &Track, marks: &FieldMarks) -> FieldType {
    let Some(value) = track.keys.first().and_then(|k| k.value) else { return FieldType::Other };
    if value.as_bool().is_some() {
        return FieldType::Bool;
    }
    if value.is_number() {
        return FieldType::Number;
    }
    let (component, field) = parts_of(&track.field);
    let field = field.unwrap_or_default();
    let marked = marks.get(component).and_then(|fields| fields.get(field)) == Some(&FieldMark::Color);
    FieldType::of_numbers(value.len(), marked || crate::entity::is_color(field))
}

/// Where a key at `time` moved by `by` is: on a frame, if it's by one (one
/// moved a whole number of frames stays on them, whatever the adding rounds).
fn moved_time(time: f32, by: f32, fps: f32) -> f32 {
    let time = (time + by).max(0.0);
    let frame = snap(time, fps, true);
    if (frame - time).abs() < 1e-3 { frame } else { snap(time, fps, false) }
}

/// `track` with `keys` moved, each to its time: one that lands on another
/// takes its place, as letting go of them will.
fn moved(track: &Track, keys: &[(usize, f32)]) -> Track {
    let mut track = track.clone();
    let goes = |k: usize| keys.iter().find(|(key, _)| *key == k).map(|(_, time)| *time);
    let (mut moving, mut staying) = (Vec::new(), Vec::new());
    for (k, key) in track.keys.iter().enumerate() {
        match goes(k) {
            Some(time) => moving.push(Key { time, ..*key }),
            None => staying.push(*key),
        }
    }
    staying.retain(|k| moving.iter().all(|m| (k.time - m.time).abs() > 1e-4));
    staying.extend(moving);
    staying.sort_by(|a, b| a.time.total_cmp(&b.time));
    track.keys = staying;
    track
}

/// `kind` of a particle effect's track, its keys `keys`. One moved onto another takes its place: it's
/// put last ([`effect_tracks::edit`]).
fn edit_keys(keys: &mut Vec<Key>, kind: TrackEditKind) {
    match kind {
        TrackEditKind::DeleteTrack => keys.clear(),
        TrackEditKind::DeleteKeys { keys: gone } => {
            let mut at = 0..;
            keys.retain(|_| !at.next().is_some_and(|k| gone.contains(&k)));
        }
        TrackEditKind::SetKey { key, time, value, interpolation, .. } if key < keys.len() => {
            let mut key = keys.remove(key);
            key.time = time.unwrap_or(key.time).clamp(0.0, 1.0);
            key.value = value.or(key.value);
            key.interpolation = interpolation.unwrap_or(key.interpolation);
            keys.push(key);
        }
        TrackEditKind::MoveKeys { keys: moves } => {
            let goes = |k: usize| moves.iter().find(|(key, _)| *key == k).map(|(_, time)| time.clamp(0.0, 1.0));
            let (mut staying, mut moving) = (Vec::new(), Vec::new());
            for (k, key) in keys.drain(..).enumerate() {
                match goes(k) {
                    Some(time) => moving.push(Key { time, ..key }),
                    None => staying.push(key),
                }
            }
            *keys = staying;
            keys.append(&mut moving);
        }
        _ => {}
    }
}

/// The selected key's diamond: yellow, in every theme.
const SELECTED_KEY: Color32 = Color32::from_rgb(255, 204, 0);

/// A colour's numbers (linear) as the screen shows them.
fn screen_color(value: TrackValue) -> Color32 {
    let channel = |i: usize| value.as_slice().get(i).map_or(1.0, |v| v.clamp(0.0, 1.0));
    egui::Rgba::from_rgba_unmultiplied(channel(0), channel(1), channel(2), channel(3)).into()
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
    /// `life`: a particle's, in hundredths.
    fn label(self, n: i64, life: bool) -> String {
        match self {
            _ if life => format!("{}%", trim(self.time(n, HUNDREDTHS) * HUNDREDTHS)),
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
    /// Where the ruler's numbers are over `area`.
    fn grid(&self, area: Rect, fps: f32) -> Vec<f32> {
        let gap = self.step(fps).time(1, fps);
        let first = (self.start / gap).ceil().max(0.0) as i64;
        let last = (self.time(area, area.right()) / gap).floor() as i64;
        (first..=last).map(|n| self.x(area, n as f32 * gap)).collect()
    }
}

/// The selected keys being dragged, by one of them (`key` of `track`), and
/// how far.
#[derive(Debug, Clone, Copy)]
struct KeyDrag {
    track: usize,
    key: usize,
    /// It began upwards or downwards: numbers' values change, not times.
    upright: bool,
    by: f32,
    raise: Raise,
}

/// How much is added to dragged keys' numbers.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Raise {
    by: f32,
    /// Rounded to this many decimals: about a pixel's worth.
    digits: i32,
}

impl Raise {
    /// `by`, so that a key at `value` lands on a round number, a pixel being `pixel`.
    fn new(value: f32, by: f32, pixel: f32) -> Self {
        let digits = (-pixel.log10()).ceil().clamp(-6.0, 6.0) as i32;
        let by = rounded(value + by, digits) - value;
        // (A key or a range too large for a pixel's worth to mean anything: it stays.)
        Self { by: if by.is_finite() { by } else { 0.0 }, digits }
    }

    /// `value`, a dragged key's, raised (a number; any other as it is).
    fn of(self, value: TrackValue) -> TrackValue {
        if self.by == 0.0 || !value.is_number() {
            return value;
        }
        // (Two more: another's own decimals, not what adding them rounds.)
        // (And 0, not -0.)
        TrackValue::number(rounded(value.as_slice()[0] + self.by, self.digits + 2) + 0.0)
    }
}

/// `x` to `digits` decimals (fewer than 0: to tens, hundreds...).
fn rounded(x: f32, digits: i32) -> f32 {
    let scale = 10f64.powi(digits);
    ((f64::from(x) * scale).round() / scale) as f32
}

/// A box being dragged over the lanes: the corner it began at (seconds, and
/// from the top of the rows, so it holds as they scroll), and the keys
/// selected already, when it adds to them.
#[derive(Debug, Clone)]
struct KeyBox {
    time: f32,
    y: f32,
    base: Keys,
    /// It began on the sounds' lanes: it takes sounds (these, when it adds
    /// to those selected already), not keys.
    sounds: Option<BTreeSet<usize>>,
    /// Likewise, on a sound's volume or pan: their keys.
    sound_keys: Option<sounds::SoundKeys>,
}

/// Keys, each its track (a row) and its place on it.
type Keys = BTreeSet<(usize, usize)>;

/// A track by what it animates (`animation`, `entity`, `field`): its row
/// moves when others come and go.
type TrackName = (String, String, String);

/// The Timeline view.
pub struct TimelineApp {
    /// The scene's file name, and its tracks' rows (none: no scene editor).
    file: Option<String>,
    /// It's a particle effect's file, not a scene.
    effect: Option<Effect>,
    rows: Vec<Row>,
    sounds: sounds::Sounds,
    /// Characters' clips.
    poses: poses::Poses,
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
    /// Whether there's one time everything is at: the playhead, and what
    /// moves it, plays or keys at it. An effect has none: each particle is at its own.
    playhead: bool,
    /// Keys and the playhead snap to frames (Shift: the other way).
    snap: bool,
    /// The selected track (a row).
    track: Option<usize>,
    /// The selected keys, all of tracks shown. One alone: `track` is its.
    keys: Keys,
    drag: Option<KeyDrag>,
    boxed: Option<KeyBox>,
    /// Where each key was drawn this frame (what a box takes).
    centers: Vec<((usize, usize), Pos2)>,
    /// The entities and components closed: their tracks aren't shown.
    closed: HashSet<Group>,
    /// Values being typed or dragged in the bars (sent once let go).
    value_edit: Option<(Part, Vec<f32>)>,
    name_edit: Option<String>,
    length_edit: Option<f32>,
    fps_edit: Option<f32>,
    names_width: f32,
    window: Window,
    /// Fit the window to the animation next frame (a new file or animation).
    fit: bool,
    /// The toolbar's width, and the most height it has needed at that.
    bar: (f32, f32),
    /// Which fields are colours or have a range (the helper's; none yet: empty).
    marks: FieldMarks,
    /// The entities' icons, and the components'.
    entity_icons: BTreeMap<String, String>,
    component_icons: BTreeMap<String, String>,
    /// The cameras, and the one the scene editor's view is put through.
    cameras: BTreeSet<String>,
    looking: Option<String>,
    outgoing: Vec<String>,
}

impl Default for TimelineApp {
    fn default() -> Self {
        Self {
            file: None,
            effect: None,
            rows: Vec::new(),
            sounds: sounds::Sounds::default(),
            poses: poses::Poses::default(),
            clips: Vec::new(),
            fps: DEFAULT_FPS,
            error: None,
            animation: MAIN.to_owned(),
            time: 0.0,
            playing: false,
            playhead: true,
            snap: true,
            track: None,
            keys: Keys::new(),
            drag: None,
            boxed: None,
            centers: Vec::new(),
            closed: HashSet::new(),
            value_edit: None,
            name_edit: None,
            length_edit: None,
            fps_edit: None,
            names_width: NAMES,
            window: Window { start: 0.0, px_per_s: 100.0 },
            fit: true,
            bar: (0.0, 0.0),
            marks: FieldMarks::new(),
            entity_icons: BTreeMap::new(),
            component_icons: BTreeMap::new(),
            cameras: BTreeSet::new(),
            looking: None,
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
            TimelineMessage::Scene { file, text, time, animation, marks, entity_icons, component_icons, cameras, looking, characters } => {
                self.marks = marks;
                self.entity_icons = entity_icons;
                self.component_icons = component_icons;
                (self.cameras, self.looking) = (cameras, looking);
                let new_file = self.file.as_ref() != Some(&file);
                if new_file {
                    self.new_file();
                }
                self.poses.characters = characters;
                if !self.playing && time.is_finite() {
                    self.time = time.max(0.0);
                }
                self.file = Some(file);
                let selection = self.selection();
                match read(&text) {
                    Ok(read) => {
                        self.rows = read.rows;
                        self.sounds.set_rows(read.sounds);
                        self.poses.set_rows(read.poses);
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
                self.settle_selection(selection);
            }
            TimelineMessage::Waveforms { clips } => self.sounds.set_looks(&clips),
            TimelineMessage::Audio { config, listing } => self.sounds.set_project(&config, listing),
            TimelineMessage::Clips { files } => self.poses.set_files(files),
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

    /// What's selected and closed was another file's.
    fn new_file(&mut self) {
        self.track = None;
        self.keys.clear();
        self.sounds.new_file();
        self.poses.new_file();
        self.drag = None;
        self.boxed = None;
        self.closed.clear();
        self.playing = false;
        self.fit = true;
    }

    /// Show the tracks of particle effect `output` (`embers.particles`) of
    /// `file`, whose text is `text`; `tracks`: those its functions take.
    pub(crate) fn show_effect(&mut self, file: &str, output: &str, text: &str, tracks: &[InspectedTrack]) {
        let same = self.file.as_deref() == Some(file);
        match &mut self.effect {
            Some(effect) if same && effect.output == output => {
                if effect.tracks != tracks {
                    effect.tracks = tracks.to_vec();
                }
                if effect.text == text {
                    return;
                }
                effect.text = text.to_owned();
            }
            _ => {
                self.new_file();
                self.time = 0.0;
                self.playhead = false;
                self.file = Some(file.to_owned());
                self.animation = MAIN.to_owned();
                self.marks = FieldMarks::new();
                self.fps = HUNDREDTHS;
                self.effect = Some(Effect { output: output.to_owned(), text: text.to_owned(), tracks: tracks.to_vec(), edits: Vec::new() });
            }
        }
        self.read_effect();
    }

    /// The changes made to the effect's text since the last call: it before
    /// and after each, one step to undo.
    pub(crate) fn take_edits(&mut self) -> Vec<(String, String)> {
        self.outgoing.clear();
        self.effect.as_mut().map(|e| std::mem::take(&mut e.edits)).unwrap_or_default()
    }

    /// The rows, from the effect's text.
    fn read_effect(&mut self) {
        let selection = self.selection();
        let Some(effect) = &self.effect else { return };
        match effect_tracks::read(&effect.text, &effect.output) {
            Ok(tracks) => {
                let row = |(name, track)| Row { animation: MAIN.to_owned(), entity: effect.output.clone(), field: format!("life.{name}"), track };
                self.rows = tracks.into_iter().map(row).collect();
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
        let life = Animation { length: Some(1.0), ..Animation::new(MAIN) };
        self.clips = vec![Clip { tracks: (0..self.rows.len()).collect(), length: 1.0, ..Clip::new(life) }];
        self.settle_selection(selection);
    }

    /// Change the keys of the effect's track `name`, in its file's text.
    fn change_effect(&mut self, name: &str, change: impl FnOnce(&mut Vec<Key>)) {
        let Some(effect) = &self.effect else { return };
        self.rewrite_effect(effect_tracks::edit(&effect.text, &effect.output, name, change));
    }

    /// The effect's text is `after` now: one step to undo.
    fn rewrite_effect(&mut self, after: Result<String, String>) {
        let Some(effect) = &mut self.effect else { return };
        match after {
            Ok(after) if after == effect.text => {}
            Ok(after) => {
                let before = std::mem::replace(&mut effect.text, after.clone());
                effect.edits.push((before, after));
                self.read_effect();
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// Each of `kinds` on the effect's track it names, together.
    fn edit_effect(&mut self, kinds: Vec<(String, TrackEditKind)>) {
        let Some(effect) = &self.effect else { return };
        let after = kinds.into_iter().try_fold(effect.text.clone(), |text, (name, kind)| {
            effect_tracks::edit(&text, &effect.output, &name, |keys| edit_keys(keys, kind))
        });
        self.rewrite_effect(after);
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
        self.keys.clear();
        self.name_edit = None;
        self.length_edit = None;
        self.fit = true;
        self.deselect_cues();
        self.tell_time();
    }

    /// Say where the playhead is, and whether it plays.
    fn tell_time(&mut self) {
        let time = TimelineRequest::Time { seconds: self.time, animation: self.animation.clone(), playing: self.playing };
        self.post(&time);
    }

    /// The selected track, and the selected keys by their times: what they
    /// are in the text that comes next.
    fn selection(&self) -> (Option<TrackName>, Vec<(TrackName, f32)>) {
        let name = |track: usize| self.rows.get(track).map(Row::name);
        let time = |(track, key): (usize, usize)| Some(self.rows.get(track)?.track.as_ref().ok()?.keys.get(key)?.time);
        (self.track.and_then(name), self.keys.iter().filter_map(|&at| Some((name(at.0)?, time(at)?))).collect())
    }

    /// `selection` found in the rows as they are now (of the animation shown).
    fn settle_selection(&mut self, (track, keys): (Option<TrackName>, Vec<(TrackName, f32)>)) {
        let row = |name: &TrackName| self.rows.iter().position(|r| r.animation == self.animation && r.name() == *name);
        let track = track.and_then(|name| row(&name));
        let found = keys.iter().filter_map(|(name, time)| {
            let track = row(name)?;
            let keys = &self.rows[track].track.as_ref().ok()?.keys;
            Some((track, keys.iter().position(|k| (k.time - time).abs() < 1e-3)?))
        });
        let found: Keys = found.collect();
        self.track = track;
        if !found.is_empty() {
            self.select(found);
        } else {
            self.keys.clear();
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
        if self.playhead && seconds != self.time {
            self.time = seconds;
            self.tell_time();
        }
    }

    /// Ask for `kind` on track `track`.
    fn edit(&mut self, track: usize, kind: TrackEditKind) {
        self.edit_all(vec![(track, kind)]);
    }

    /// Ask for each of `kinds` on its track, as one step to undo.
    fn edit_all(&mut self, mut kinds: Vec<(usize, TrackEditKind)>) {
        if self.effect.is_some() {
            let name = |track: usize| Some(parts_of(&self.rows.get(track)?.field).1.unwrap_or_default().to_owned());
            let kinds = kinds.into_iter().filter_map(|(track, kind)| Some((name(track)?, kind))).collect();
            self.edit_effect(kinds);
            return;
        }
        // The last track first: one that goes (its last key deleted) moves
        // only those after it.
        kinds.sort_by_key(|(track, _)| std::cmp::Reverse(*track));
        let edits: Vec<TrackEdit> = kinds
            .into_iter()
            .filter_map(|(track, kind)| {
                let row = self.rows.get(track)?;
                Some(TrackEdit { kind, track, entity: row.entity.clone(), field: row.field.clone() })
            })
            .collect();
        if !edits.is_empty() {
            self.post(&TimelineRequest::TrackEdits { edits });
        }
    }

    /// Select `keys` (their track too, if it's one), and nothing else.
    fn select(&mut self, keys: Keys) {
        let mut tracks: Vec<usize> = keys.iter().map(|&(track, _)| track).collect();
        tracks.dedup();
        self.track = if let [track] = tracks[..] { Some(track) } else { None };
        if keys != self.keys {
            self.value_edit = None;
        }
        if !keys.is_empty() {
            self.deselect_cues();
        }
        self.keys = keys;
    }

    /// The selected key, when it's the only one: its track, and itself.
    fn only_key(&self) -> Option<(usize, usize)> {
        self.keys.first().copied().filter(|_| self.keys.len() == 1)
    }

    /// The selected keys of each track that has some.
    fn keys_by_track(&self) -> BTreeMap<usize, BTreeSet<usize>> {
        let mut tracks: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for &(track, key) in &self.keys {
            tracks.entry(track).or_default().insert(key);
        }
        tracks
    }

    fn delete_keys(&mut self) {
        let kinds = self.keys_by_track().into_iter().map(|(track, keys)| (track, TrackEditKind::DeleteKeys { keys: keys.into_iter().collect() }));
        self.edit_all(kinds.collect());
        self.keys.clear();
    }

    /// The selected keys moved by `by` and their numbers raised by `raise`, let
    /// go: asked for, and so in the view's copy (still selected) until the
    /// text comes back.
    fn move_keys(&mut self, by: f32, raise: Raise) {
        let (mut kinds, mut selected) = (Vec::new(), Keys::new());
        for (track, keys) in self.keys_by_track() {
            let fps = self.fps;
            let Some(Ok(t)) = self.rows.get_mut(track).map(|r| r.track.as_mut()) else { continue };
            // Their values first, while each is where it was.
            for &k in keys.iter().filter(|_| raise.by != 0.0) {
                if let Some(key) = t.keys.get_mut(k)
                    && let Some(value) = key.value.filter(TrackValue::is_number)
                {
                    let value = raise.of(value);
                    key.value = Some(value);
                    kinds.push((track, TrackEditKind::SetKey { key: k, time: None, value: Some(value), part: None, interpolation: None }));
                }
            }
            if by == 0.0 {
                selected.extend(keys.into_iter().map(|k| (track, k)));
                continue;
            }
            let keys: Vec<(usize, f32)> = keys.into_iter().filter_map(|k| Some((k, moved_time(t.keys.get(k)?.time, by, fps)))).collect();
            *t = moved(t, &keys);
            selected.extend(keys.iter().filter_map(|&(_, time)| Some((track, t.keys.iter().position(|k| k.time == time)?))));
            kinds.push((track, TrackEditKind::MoveKeys { keys }));
        }
        self.edit_all(kinds);
        self.select(selected);
    }

    fn edit_animation(&mut self, edit: AnimationEdit) {
        self.post(&TimelineRequest::AnimationEdit { edit });
    }

    /// [`keyable`] of `track` at `time`.
    fn keyable_at(&self, track: &Track, time: f32) -> Vec<(Part, String, TrackValue)> {
        keyable(&self.clips, track, time)
    }

    /// Key track `track`'s own value at `time` (a key where there was
    /// none). A `Transform`'s: one part is asked for, and the helper
    /// keys the whole Transform with it, as one edit.
    fn key_at(&mut self, track: usize, time: f32) {
        let Some(row) = self.rows.get(track) else { return };
        let Ok(t) = &row.track else { return };
        let Some((_, field, value)) = self.keyable_at(t, time).into_iter().next() else { return };
        if self.effect.is_some() {
            let name = parts_of(&field).1.unwrap_or_default().to_owned();
            let before = t.keys.iter().rev().find(|k| k.time <= time).or(t.keys.first());
            let key = Key::new(time.clamp(0.0, 1.0), value, before.map_or(Interpolation::default(), |k| k.interpolation));
            self.change_effect(&name, |keys| keys.push(key));
            let keys = self.rows.get(track).and_then(|r| r.track.as_ref().ok()).map(|t| &t.keys);
            if let Some(at) = keys.and_then(|keys| keys.iter().position(|k| (k.time - key.time).abs() < 1e-3)) {
                self.select(Keys::from([(track, at)]));
            }
            return;
        }
        let request = TimelineRequest::Key { edit: KeyEdit { animation: row.animation.clone(), entity: row.entity.clone(), field, time, value } };
        self.post(&request);
    }

    /// `t` on the frame grid when snapping (`invert`: Shift held), else to
    /// the millisecond.
    fn snap(&self, t: f32, invert: bool) -> f32 {
        snap(t, self.fps, self.snap != invert).min(self.latest())
    }

    /// The latest a key can be: an effect's, at the end of a life.
    fn latest(&self) -> f32 {
        if self.effect.is_some() { 1.0 } else { f32::MAX }
    }

    /// A time as the bars' fields write it.
    fn unit(&self) -> &'static str {
        if self.effect.is_some() { "" } else { " s" }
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
        egui::CentralPanel::default().show(ui, |ui| self.contents(ui));
    }

    /// All of it, filling `ui` (an effect's in its inspector).
    pub(crate) fn contents(&mut self, ui: &mut Ui) {
        if self.file.is_none() {
            ui.weak("Open a scene (a .scene.toml) to see its animations.");
            return;
        }
        self.begin_clips();
        self.play(ui);
        self.keys_pressed(ui);
        match self.effect.is_some() {
            true => self.effect_bar(ui),
            false => self.animation_bar(ui),
        }
        self.toolbar(ui);
        ui.add_space(2.0);
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().warn_fg_color, format!("{} {error}", icons::WARNING));
        }
        if self.effect.is_some() && self.rows.is_empty() {
            ui.weak("No tracks yet: add one the effect's functions take.");
            return;
        }
        if !self.rows.iter().any(|r| r.animation == self.animation) && !self.sounds.any(&self.animation) && !self.poses.any(&self.animation) {
            ui.weak(format!(
                "No tracks in `{}`. Select an entity and press the diamond beside a value in the Properties view to key it at the playhead, or add a sound there.",
                self.animation
            ));
            return;
        }
        self.tracks(ui);
    }

    /// Play or pause; played at the end of one that doesn't loop: again
    /// from the start.
    fn toggle_play(&mut self) {
        if !self.playhead {
            return;
        }
        if !self.playing && let Some(clip) = self.clip()
            && !clip.animation.looping
            && self.time >= self.end()
        {
            self.set_time(0.0);
        }
        self.playing = !self.playing;
        self.tell_time();
    }

    /// Where playing one that doesn't loop stops: at its length, or once the
    /// sounds it started are over.
    fn end(&self) -> f32 {
        self.length().max(self.sounds.end(&self.animation, self.length()))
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
        let end = if looping { length } else { self.end() };
        if t >= end {
            if looping && length > 0.0 {
                t = t.rem_euclid(length);
            } else {
                t = end;
                self.playing = false;
            }
        }
        self.time = t;
        self.tell_time();
        ui.ctx().request_repaint();
    }

    /// Space: play/pause; Delete: the selected keys; Home: to the start;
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
        if delete {
            self.delete_keys();
            self.delete_sounds();
            self.delete_clips();
        }
    }

    /// The effect: its name, tracks to add, snapping.
    fn effect_bar(&mut self, ui: &mut Ui) {
        let Some(effect) = &self.effect else { return };
        let taken = |name: &str| self.rows.iter().any(|r| parts_of(&r.field).1 == Some(name));
        let offered: Vec<InspectedTrack> = effect.tracks.iter().filter(|t| !taken(&t.name)).cloned().collect();
        let output = effect.output.clone();
        ui.horizontal(|ui| {
            ui.label(RichText::new(output).strong());
            ui.weak("over a particle's life");
            ui.separator();
            let mut added = None;
            ui.add_enabled_ui(!offered.is_empty(), |ui| {
                let menu = ui.menu_button(format!("{} Track", icons::ADD), |ui| {
                    for track in &offered {
                        if ui.button(format!("{}  ·  {}", track.name, track.ty)).clicked() {
                            added = Some(track.clone());
                            ui.close();
                        }
                    }
                });
                menu.response.on_hover_text("Key one of the tracks its functions take").on_disabled_hover_text(
                    "Every track its functions take is here. A function takes one as an input (`size: TrackF32`) and samples it: \
                     `okami_track_f32(size, okami_life(p))`",
                );
            });
            if let Some(track) = added {
                self.change_effect(&track.name, |keys| *keys = track.keys);
                self.track = self.rows.iter().position(|r| parts_of(&r.field).1 == Some(track.name.as_str()));
                self.keys.clear();
            }
            ui.separator();
            let tip = "Snap keys to hundredths of a life. Shift while dragging: the other way";
            self.snap ^= toggle_icon(ui, icon("magnet", '⌗'), self.snap, tip);
            self.fit_button(ui);
        });
    }

    /// The animation: picked, added, renamed, deleted; its length, loop and
    /// autoplay. The scene's frame rate and snapping.
    fn animation_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            self.playhead_controls(ui);
            ui.separator();
            let mut picked = None;
            okami_ui::drop_down("animation").selected_text(RichText::new(&self.animation).strong()).show_ui(ui, |ui| {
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
            if icon_button(ui, icons::ADD, None).on_hover_text("A new animation").clicked() {
                let taken = |name: &str| self.clips.iter().any(|c| c.animation.name == name) || name == self.animation;
                let name = (1..).map(|n| if n == 1 { "animation".to_owned() } else { format!("animation {n}") }).find(|n| !taken(n));
                if let Some(name) = name {
                    self.edit_animation(AnimationEdit::Add { name: name.clone() });
                    self.pick(name);
                }
            }
            let gear = icon_button(ui, icon("gear", '⚙'), None).on_hover_text("This animation: its name, length, whether it plays by itself, and the frame rate; delete it");
            let shown = egui::Popup::menu(&gear).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.settings(ui));
            if shown.is_none() {
                self.rename(); // typed, and closed
            }
            ui.separator();
            if let Some(clip) = self.clip().cloned() {
                let looping = clip.animation.looping;
                let tip = if looping { "Loops at its length: click to play once" } else { "Plays once: click to loop at its length" };
                if toggle_icon(ui, icon("sync", '↻'), looping, tip) {
                    self.edit_animation(AnimationEdit::Set { name: clip.animation.name, length: None, looping: Some(!looping), autoplay: None });
                }
            }
            let tip = format!("Snap keys and the playhead to frames (1/{} s). Shift while dragging: the other way", trim(self.fps));
            self.snap ^= toggle_icon(ui, icon("magnet", '⌗'), self.snap, &tip);
            self.fit_button(ui);
            ui.separator();
            let add = ui
                .add_enabled(self.selected_track().is_some(), egui::Button::new(format!("{} Key", icons::ADD)))
                .on_hover_text("Key the selected track's value at the playhead")
                .on_disabled_hover_text("Select a track (its row) to key it");
            if add.clicked()
                && let Some(track) = self.track
            {
                self.key_at(track, self.time);
            }
            self.add_sound_button(ui);
            self.add_clip_button(ui);
        });
    }

    fn fit_button(&mut self, ui: &mut Ui) {
        self.fit |= icon_button(ui, icon("screen-full", '⛶'), None).on_hover_text("Fit the animation in view").clicked();
    }

    /// The name typed, if it's another and nobody else's.
    fn rename(&mut self) {
        let Some(to) = self.name_edit.take() else { return };
        let to = to.trim().to_owned();
        if !to.is_empty() && to != self.animation && !self.clips.iter().any(|c| c.animation.name == to) {
            let name = std::mem::replace(&mut self.animation, to.clone());
            self.edit_animation(AnimationEdit::Rename { name, to });
            self.tell_time();
        }
    }

    /// What's seldom changed, behind the gear.
    fn settings(&mut self, ui: &mut Ui) {
        let clip = self.clip().cloned();
        egui::Grid::new("animation settings").num_columns(2).spacing(vec2(16.0, 6.0)).show(ui, |ui| {
            if let Some(clip) = &clip {
                ui.label("Name");
                let mut name = self.name_edit.clone().unwrap_or_else(|| self.animation.clone());
                let field = ui.add(egui::TextEdit::singleline(&mut name).desired_width(150.0));
                let field = field.on_hover_text("Rename the animation (its tracks and sounds follow)");
                if field.changed() {
                    self.name_edit = Some(name);
                }
                if field.lost_focus() {
                    self.rename();
                }
                ui.end_row();
                self.clip_settings(ui, clip);
            }
            ui.label("Frame rate");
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
            ui.end_row();
        });
        if clip.is_some() {
            ui.separator();
            let delete = ui.button(format!("{} Delete animation", icons::TRASH));
            if delete.on_hover_text("With its tracks and sounds").clicked() {
                self.name_edit = None;
                self.edit_animation(AnimationEdit::Delete { name: self.animation.clone() });
                ui.close();
            }
        }
    }

    /// The animation's length (auto: its last key or sound), and autoplay.
    fn clip_settings(&mut self, ui: &mut Ui, clip: &Clip) {
        let name = clip.animation.name.clone();
        let set = |length, looping, autoplay| AnimationEdit::Set { name: name.clone(), length, looping, autoplay };
        let mut auto = clip.animation.length.is_none();
        ui.label("Length");
        ui.horizontal(|ui| {
            if ui.checkbox(&mut auto, "Auto").on_hover_text("Its length: when its last key is, or its last sound starts").changed() {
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
        });
        ui.end_row();
        ui.label("Plays by itself");
        let mut autoplay = clip.animation.autoplay;
        if ui.checkbox(&mut autoplay, "").on_hover_text("On: when the scene starts; off: when the game says").changed() {
            self.edit_animation(set(None, None, Some(autoplay)));
        }
        ui.end_row();
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        // A whole Transform's key is wide: on to a second line when it must.
        let width = ui.available_width();
        let bar = ui.horizontal_wrapped(|ui| {
            if !self.poses.selected.is_empty() {
                return self.clip_bar(ui);
            }
            match (self.sounds.keys.is_empty(), self.sounds.selected.is_empty()) {
                (false, _) => self.sound_key_bar(ui),
                (true, false) => self.sound_bar(ui),
                (true, true) => self.key_bar(ui),
            }
        });
        // It keeps the height it once needed: what's selected must not move
        // the lanes, or a double-click's second click lands beside the first.
        let height = bar.response.rect.height();
        if self.bar.0 != width {
            self.bar = (width, 0.0);
        }
        self.bar.1 = self.bar.1.max(height);
        if self.bar.1 > height {
            ui.add_space(self.bar.1 - height);
        }
    }

    /// To the start, play or pause, the time.
    fn playhead_controls(&mut self, ui: &mut Ui) {
        let start = icon("debug-reverse-continue", '⏮');
        if icon_button(ui, start, None).on_hover_text("To the start (Home)").clicked() {
            self.set_time(0.0);
        }
        let (glyph, tip) =
            if self.playing { (icon("debug-pause", '⏸'), "Pause (Space)") } else { (icon("play", '▶'), "Play (Space)") };
        if icon_button(ui, glyph, None).on_hover_text(tip).clicked() {
            self.toggle_play();
        }
        let mut t = self.time;
        let drag = egui::DragValue::new(&mut t).speed(0.01).range(0.0..=f32::MAX).max_decimals(3).suffix(" s");
        if steady(ui, "00.000 s", drag).on_hover_text("The playhead").changed() {
            self.set_time(t);
        }
        let frame = egui::Label::new(RichText::new(format!("frame {}", (self.time * self.fps).round() as i64)).weak());
        steady(ui, "frame 0000", frame).on_hover_text("←/→: a frame back or on");
    }

    /// The selected key: its time, value and interpolation, edited; delete.
    fn key_bar(&mut self, ui: &mut Ui) {
        let Some((track, k)) = self.only_key() else {
            if self.keys.is_empty() {
                ui.weak("Double-click a lane to add a key. Click a key to edit it, or drag a box round several.");
                return;
            }
            ui.label(RichText::new(format!("{} keys selected", self.keys.len())).strong());
            if ui.button(icons::TRASH.to_string()).on_hover_text("Delete these keys (Delete)").clicked() {
                self.delete_keys();
            }
            return;
        };
        let Some(shown) = self.rows.get(track).and_then(|r| r.track.as_ref().ok()) else { return };
        let Some(key) = shown.keys.get(k).copied() else { return };
        let field = &self.rows[track].field;
        // As its row is called, under what its component is.
        let (component, part) = parts_of(field);
        if let Some(part) = part {
            if self.effect.is_none() {
                ui.weak(spaced(component));
            }
            ui.label(RichText::new(humanize(crate::entity::unit_of(part).0)).strong());
        } else {
            ui.label(RichText::new(spaced(component)).strong());
        }
        let mut time = key.time;
        let response =
            steady(ui, "00.000 s", egui::DragValue::new(&mut time).speed(0.01).range(0.0..=self.latest()).max_decimals(3).suffix(self.unit()));
        if response.changed() {
            self.set_key_local(track, k, |key| key.time = time);
        }
        if (response.changed() && !response.dragged()) || response.drag_stopped() {
            let time = self.selected_track().and_then(|t| t.keys.get(k)).map_or(time, |key| key.time);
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
                // (One the file has below it is shown as it is.)
                let drag = egui::DragValue::new(v).speed(speed).max_decimals(4).range(least_of(&t)..=f32::MAX).clamp_existing_to_range(false);
                let response = steady(ui, "-000.000", drag);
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
        ui.add_enabled_ui(!switch, |ui| okami_ui::drop_down("interpolation").selected_text(if switch { Interpolation::Constant } else { key.interpolation }.word()).show_ui(ui, |ui| {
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
            self.delete_keys();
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
        let scrub = ui.interact(ruler, ui.make_persistent_id("ruler"), if self.playhead { Sense::click_and_drag() } else { Sense::hover() });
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

        let lines = self.lines();
        let lanes_top = ui.cursor().top();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Behind the rows, the gaps between them and the room below.
            let view = ui.clip_rect();
            let lanes = Rect::from_min_max(pos2(lanes_left, view.top()), pos2(lanes_left + lanes_width, view.bottom()));
            self.draw_grid(ui.painter(), lanes, ui.visuals());
            // Under the rows: their keys and lanes take their own clicks.
            let ground = ui.interact(lanes, ui.make_persistent_id("lanes"), Sense::click_and_drag());
            let top = ui.min_rect().top();
            self.centers.clear();
            self.sound_rows(ui, width, lanes_left, lanes_width);
            let rows = self.rows.clone();
            for line in &lines {
                match line {
                    Line::Group { group, tracks } => self.group_row(ui, group, tracks, width, lanes_left, lanes_width),
                    Line::Clips { entity, lane, lanes } => self.clip_lane(ui, entity, (*lane, *lanes), width, lanes_left, lanes_width),
                    Line::Track(i) => self.row(ui, *i, &rows[*i], width, lanes_left, lanes_width),
                }
            }
            self.box_select(ui, &ground, lanes, top);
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
        if self.playhead && (ruler.left()..=ruler.right()).contains(&x) {
            let color = ui.visuals().selection.stroke.color;
            let painter = ui.painter_at(Rect::from_min_max(ruler.min, pos2(ruler.right(), bottom)));
            let (top, tip) = (ruler.top() + 3.0, ruler.top() + 15.0);
            painter.vline(x, tip..=bottom, Stroke::new(1.0, color));
            // Its handle: a tab, pointed below.
            let tab = vec![pos2(x - 5.0, top), pos2(x + 5.0, top), pos2(x + 5.0, tip - 5.0), pos2(x, tip), pos2(x - 5.0, tip - 5.0)];
            painter.add(Shape::convex_polygon(tab, color, Stroke::NONE));
        }
    }

    /// A drag from `ground` (the lanes, behind the rows, whose first is at
    /// `top`): a box, the keys in it selected. A click there: none.
    fn box_select(&mut self, ui: &Ui, ground: &egui::Response, lanes: Rect, top: f32) {
        let adding = ui.input(|i| i.modifiers.command);
        if ground.clicked() && !adding {
            self.keys.clear();
            self.deselect_cues();
        }
        // From where it was pressed: the drag is told some pixels later.
        if ground.drag_started()
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            let base = if adding { self.keys.clone() } else { Keys::new() };
            let sound_keys = self.sounds.on_part(at).then(|| if adding { self.sounds.keys.clone() } else { Default::default() });
            let sounds = (at.y < self.sounds.bottom).then(|| if adding { self.sounds.selected.clone() } else { BTreeSet::new() });
            self.boxed = Some(KeyBox { time: self.window.time(lanes, at.x), y: at.y - top, base, sounds, sound_keys });
        }
        let Some(boxed) = &self.boxed else { return };
        if let Some(at) = ground.interact_pointer_pos() {
            let area = Rect::from_two_pos(pos2(self.window.x(lanes, boxed.time), top + boxed.y), at);
            if let Some(base) = &boxed.sound_keys {
                let keys = base.iter().copied().chain(self.sounds.keys_in(area)).collect();
                self.select_sound_keys(keys);
            } else if let Some(base) = &boxed.sounds {
                let within = self.sounds.blocks.iter().filter(|(_, block)| area.intersects(*block)).map(|(i, _)| *i);
                let sounds = base.iter().copied().chain(within).collect();
                self.keys.clear();
                self.select_sounds(sounds);
            } else {
                let mut keys = boxed.base.clone();
                keys.extend(self.centers.iter().filter(|(_, center)| area.contains(*center)).map(|(key, _)| *key));
                self.deselect_cues();
                self.select(keys);
            }
            let color = ui.visuals().selection.stroke.color;
            ui.painter_at(lanes).rect(area, 0.0, color.gamma_multiply(0.12), Stroke::new(1.0, color), egui::StrokeKind::Inside);
        }
        if !ground.dragged() {
            self.boxed = None;
        }
    }

    /// The lines of the animation shown: each entity, its components, their
    /// tracks, in the order the file first names them; those in a closed one
    /// left out.
    fn lines(&self) -> Vec<Line> {
        let shown: Vec<usize> = (0..self.rows.len()).filter(|&i| self.rows[i].animation == self.animation).collect();
        if self.effect.is_some() {
            return shown.into_iter().map(Line::Track).collect();
        }
        let component = |i: usize| parts_of(&self.rows[i].field).0;
        let mut lines = Vec::new();
        let mut entities: Vec<&str> = Vec::new();
        let posed = self.poses.rows.iter().filter(|r| r.animation == self.animation).map(|r| r.entity.as_str());
        for entity in shown.iter().map(|&i| self.rows[i].entity.as_str()).chain(posed) {
            if entities.contains(&entity) {
                continue;
            }
            entities.push(entity);
            let its: Vec<usize> = shown.iter().copied().filter(|&t| self.rows[t].entity == entity).collect();
            let group = (entity.to_owned(), None);
            let closed = self.closed.contains(&group);
            lines.push(Line::Group { group, tracks: its.clone() });
            if closed {
                continue;
            }
            let lanes = self.poses.lanes(&self.animation, entity);
            lines.extend((0..lanes).map(|lane| Line::Clips { entity: entity.to_owned(), lane, lanes }));
            let mut components: Vec<&str> = Vec::new();
            for &t in &its {
                let name = component(t);
                if components.contains(&name) {
                    continue;
                }
                components.push(name);
                let (fields, whole): (Vec<usize>, Vec<usize>) =
                    its.iter().copied().filter(|&t| component(t) == name).partition(|&t| parts_of(&self.rows[t].field).1.is_some());
                // One that's all one track is a line of its own.
                lines.extend(whole.into_iter().map(Line::Track));
                if fields.is_empty() {
                    continue;
                }
                let group = (entity.to_owned(), Some(name.to_owned()));
                let closed = self.closed.contains(&group);
                lines.push(Line::Group { group, tracks: fields.clone() });
                if !closed {
                    lines.extend(fields.into_iter().map(Line::Track));
                }
            }
        }
        lines
    }

    /// Close `group`, or open it. A track that's then not shown isn't
    /// selected either (Delete would take a key nobody sees).
    fn toggle(&mut self, group: &Group) {
        if !self.closed.remove(group) {
            self.closed.insert(group.clone());
        }
        if let Some(track) = self.track
            && !self.lines().contains(&Line::Track(track))
        {
            self.track = None;
        }
        if self.closed.contains(group) {
            self.poses.selected.clear();
        }
        let lines = self.lines();
        self.keys.retain(|&(track, _)| lines.contains(&Line::Track(track)));
    }

    /// An entity's or a component's line: a click closes or opens it.
    /// Closed, its lane shows when its tracks have keys.
    fn group_row(&mut self, ui: &mut Ui, group: &Group, tracks: &[usize], width: f32, lanes_left: f32, lanes_width: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
        let names = Rect::from_min_max(rect.min, pos2(lanes_left - 4.0, rect.bottom()));
        let response = ui.interact(names, ui.make_persistent_id(("group", group)), Sense::click());
        let closed = self.closed.contains(group);
        let visuals = ui.visuals().clone();
        let (entity, component) = group;
        let (name, glyph, left, color) = match component {
            Some(component) => (spaced(component), icon_of(&self.component_icons, component), rect.left() + INDENT, visuals.text_color()),
            None => {
                let name = if entity.is_empty() { "(no entity)" } else { entity.as_str() };
                (name.to_owned(), icon_of(&self.entity_icons, entity), rect.left(), visuals.strong_text_color())
            }
        };
        let color = if response.hovered() { visuals.strong_text_color() } else { color };
        if component.is_none() {
            heading_band(ui, rect);
        }
        let painter = ui.painter_at(names);
        let y = rect.center().y;
        let chevron = if closed { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
        painter.text(pos2(left + 10.0, y), Align2::CENTER_CENTER, chevron, FontId::proportional(12.0), visuals.weak_text_color());
        painter.text(pos2(left + ICON, y), Align2::CENTER_CENTER, glyph, FontId::proportional(14.0), color);
        painter.text(pos2(left + NAME, y), Align2::LEFT_CENTER, name, FontId::proportional(13.0), color);
        if closed {
            let lane = Rect::from_min_max(pos2(lanes_left, rect.top()), pos2(lanes_left + lanes_width, rect.bottom()));
            let painter = ui.painter_at(lane);
            self.shade_past_end(&painter, lane, &visuals);
            let keys = tracks.iter().filter_map(|&t| self.rows[t].track.as_ref().ok()).flat_map(|t| t.keys.iter().map(|k| k.time));
            let mut times: Vec<f32> = keys.collect();
            if component.is_none() {
                times.extend(self.poses.starts(&self.animation, entity));
            }
            times.sort_by(f32::total_cmp);
            times.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
            for time in times {
                mark(&painter, pos2(self.window.x(lane, time), y), visuals.weak_text_color(), visuals.extreme_bg_color);
            }
        }
        let counted = |n: usize, what: &str| (n > 0).then(|| format!("{n} {what}{}", if n == 1 { "" } else { "s" }));
        let clips = if component.is_none() { self.poses.count(&self.animation, entity) } else { 0 };
        let count = [counted(tracks.len(), "track"), counted(clips, "clip")].into_iter().flatten().collect::<Vec<_>>().join(", ");
        if response.on_hover_text(format!("{count}: click to {}", if closed { "open" } else { "close" })).clicked() {
            self.toggle(group);
        }
        if component.is_none() && self.cameras.contains(entity) {
            self.look_button(ui, names, entity);
        }
    }

    /// The film camera at the right of a camera's line: puts the scene
    /// editor's view through it, or takes it back.
    fn look_button(&mut self, ui: &mut Ui, names: Rect, entity: &str) {
        let on = self.looking.as_deref() == Some(entity);
        let center = pos2(names.right() - LOOK / 2.0 - 2.0, names.center().y);
        let rect = Rect::from_center_size(center, vec2(LOOK, ROW - 4.0));
        // (Made after the line's, so a click here is its.)
        let response = ui.interact(rect, ui.make_persistent_id(("look", entity)), Sense::click());
        let visuals = ui.visuals();
        // Over a long name: its own background.
        let (fill, color) = match (on, response.hovered()) {
            (true, _) => (visuals.selection.bg_fill, visuals.selection.stroke.color),
            (false, true) => (visuals.widgets.hovered.weak_bg_fill, visuals.strong_text_color()),
            (false, false) => (Color32::TRANSPARENT, visuals.weak_text_color()),
        };
        let painter = ui.painter_at(names);
        painter.rect_filled(rect, 3.0, fill);
        painter.text(center, Align2::CENTER_CENTER, icon("device-camera-video", '◉'), FontId::proportional(14.0), color);
        let tip = match on {
            true => "The scene editor's view is through this camera: moving the view moves it, a key where the playhead is. Click to go back to the editor's own view",
            false => "See through this camera in the scene editor, where the playhead has it; moving the view then moves it, a key where the playhead is",
        };
        if response.on_hover_text(tip).clicked() {
            // Shown at once; the editor says it, too.
            self.looking = (!on).then(|| entity.to_owned());
            self.post(&TimelineRequest::LookThrough { entity: entity.to_owned(), on: !on });
        }
    }

    /// A lane's ground: a faint shade of its own, a little apart from the
    /// next, and the grid, in any theme.
    fn draw_lane(&self, painter: &egui::Painter, area: Rect, visuals: &egui::Visuals) {
        let shade = Rect::from_min_max(area.min, pos2(area.right(), area.bottom() - 1.0));
        painter.rect_filled(shade, 0.0, visuals.text_color().gamma_multiply(0.045));
        self.draw_grid(painter, area, visuals);
    }

    fn draw_grid(&self, painter: &egui::Painter, area: Rect, visuals: &egui::Visuals) {
        let stroke = Stroke::new(1.0, visuals.text_color().gamma_multiply(0.08));
        for x in self.window.grid(area, self.fps) {
            painter.vline(x, area.y_range(), stroke);
        }
    }

    /// Past the animation's length, in a lane or the ruler: shaded, its end
    /// a line.
    fn shade_past_end(&self, painter: &egui::Painter, area: Rect, visuals: &egui::Visuals) {
        let x = self.window.x(area, self.length());
        if x < area.right() {
            let past = Rect::from_min_max(pos2(x.max(area.left()), area.top()), area.max);
            painter.rect_filled(past, 0.0, visuals.panel_fill.gamma_multiply(0.6));
            painter.vline(x, area.y_range(), Stroke::new(1.0, visuals.text_color().gamma_multiply(0.35)));
        }
    }

    fn draw_ruler(&self, ui: &Ui, ruler: Rect) {
        let painter = ui.painter_at(ruler);
        let visuals = ui.visuals();
        let to = self.window.time(ruler, ruler.right());
        // Frames, when there's room to see them.
        let frame = 1.0 / self.fps;
        if frame * self.window.px_per_s >= 8.0 {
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
            painter.line_segment([pos2(x, ruler.bottom() - 6.0), pos2(x, ruler.bottom())], Stroke::new(1.0, visuals.weak_text_color()));
            painter.text(
                pos2(x + 4.0, ruler.center().y - 2.0),
                Align2::LEFT_CENTER,
                step.label(n, self.effect.is_some()),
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
        let graph = row.track.as_ref().ok().and_then(|t| graph(t, self.clip(), &self.marks));
        let height = if matches!(graph, Some(Graph::Curve { .. })) { CURVE_ROW } else { ROW };
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let names = Rect::from_min_max(rect.min, pos2(lanes_left, rect.bottom()));
        let lane = Rect::from_min_max(pos2(lanes_left, rect.top()), pos2(lanes_left + lanes_width, rect.bottom()));
        let selected = self.track == Some(i);
        let visuals = ui.visuals().clone();
        if selected {
            ui.painter().rect_filled(rect, 0.0, visuals.selection.bg_fill.gamma_multiply(0.25));
        }

        // The name: click selects the track; right-click, its menu.
        let pick = ui.interact(names, ui.make_persistent_id(("track", i)), Sense::click());
        if pick.clicked() || pick.secondary_clicked() {
            self.track = Some(i);
            self.keys.clear();
            self.deselect_cues();
        }
        self.track_menu(&pick, i, None);
        let error = row.track.as_ref().err().cloned();
        // What it is at the playhead: a number, or a colour's swatch.
        let unit = crate::entity::unit_of(parts_of(&row.field).1.unwrap_or_default()).1;
        let now = row.track.as_ref().ok().filter(|_| self.playhead).and_then(|track| value_at(&self.clips, track, self.time)?.value());
        let now = now.filter(|v| v.is_number() || matches!(graph, Some(Graph::Gradient)));
        if let Some(value) = now {
            let (painter, right) = (ui.painter_at(names), names.right() - 8.0);
            if value.is_number() {
                let text = format!("{}{unit}", trim((value.as_slice()[0] * 100.0).round() / 100.0));
                painter.text(pos2(right, names.center().y), Align2::RIGHT_CENTER, text, FontId::proportional(11.0), visuals.weak_text_color());
            } else {
                let swatch = Rect::from_center_size(pos2(right - 9.0, names.center().y), vec2(18.0, 10.0));
                painter.rect_filled(swatch, 3.0, screen_color(value));
            }
        }
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(names.min + vec2(4.0, 0.0), names.max - vec2(if now.is_some() { NOW } else { 4.0 }, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        // (Text that can be selected would take the row's clicks.)
        child.style_mut().interaction.selectable_labels = false;
        child.scope(|ui| {
            // Under its component; one that's all one track, beside the others' names.
            let (_, field) = parts_of(&row.field);
            let name = field.map_or_else(|| spaced(&row.field), |field| humanize(crate::entity::unit_of(field).0));
            let indent = match field {
                _ if self.effect.is_some() => 0.0,
                Some(_) => 2.0 * INDENT,
                None => INDENT,
            };
            ui.add_space(NAME - 4.0 + indent);
            // Its icon: what's wrong, a component's own, else the field's type's.
            let (glyph, size, color) = match &row.track {
                Err(_) => (icons::WARNING, 14.0, visuals.warn_fg_color),
                Ok(_) if field.is_none() => (icon_of(&self.component_icons, &row.field), 14.0, visuals.text_color()),
                Ok(track) => (field_type(track, &self.marks).icon(), 13.0, visuals.weak_text_color().gamma_multiply(0.8)),
            };
            let at = pos2(names.left() + indent + ICON, names.center().y);
            ui.painter().text(at, Align2::CENTER_CENTER, glyph, FontId::proportional(size), color);
            let label = if let Some(error) = &error {
                ui.add(egui::Label::new(RichText::new(name).color(visuals.warn_fg_color)).truncate())
                    .on_hover_text(error)
            } else if let Some(track) = row.track.as_ref().ok().filter(|t| t.is_pose()) {
                // A Transform: one row, the parts it keys after its name.
                let parts: Vec<&str> = track.parts().map(part_label).collect();
                let mut text = egui::text::LayoutJob::default();
                text.append(&name, 0.0, egui::TextFormat { color: visuals.text_color(), ..Default::default() });
                text.append(&format!("  {}", parts.join(" · ")), 0.0, egui::TextFormat {
                    color: visuals.weak_text_color(),
                    font_id: FontId::proportional(11.0),
                    ..Default::default()
                });
                ui.add(egui::Label::new(text).truncate())
            } else {
                ui.add(egui::Label::new(name).truncate())
            };
            if self.playhead
                && let Ok(track) = &row.track
                && let Some(value) = value_at(&self.clips, track, self.time)
            {
                label.on_hover_text(format!("{} at the playhead", sample_text(&value)));
            }
        });

        // The lane.
        let painter = ui.painter_at(lane);
        self.draw_lane(&painter, lane, &visuals);
        let Ok(track) = &row.track else {
            if let Some(error) = &error {
                painter.text(lane.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, error, FontId::proportional(11.0), visuals.warn_fg_color);
            }
            return;
        };
        // Values dragged: one that never changed gets a scale to move over.
        let raising = self.drag.is_some_and(|d| d.upright || d.raise.by != 0.0) && self.keys.iter().any(|(t, _)| *t == i);
        let graph = match graph {
            Some(Graph::Curve { min, max }) if raising => {
                let (min, max) = drag_scale(min, max);
                Some(Graph::Curve { min, max })
            }
            graph => graph,
        };
        if let Some(graph) = graph {
            // As it will be, while a key is dragged.
            let dragged = self.drag.map(|drag| {
                let mut raised = track.clone();
                let on = |k: usize| self.keys.contains(&(i, k));
                for (_, key) in raised.keys.iter_mut().enumerate().filter(|(k, _)| on(*k)) {
                    key.value = key.value.map(|v| drag.raise.of(v));
                }
                if drag.by == 0.0 {
                    return raised;
                }
                let keys = track.keys.iter().enumerate().filter(|(k, _)| on(*k));
                moved(&raised, &keys.map(|(k, key)| (k, moved_time(key.time, drag.by, self.fps))).collect::<Vec<_>>())
            });
            self.draw_graph(&painter, lane, dragged.as_ref().unwrap_or(track), graph, &visuals);
        }
        self.shade_past_end(&painter, lane, &visuals);
        let mid = lane.center().y;
        // Double-click: a key of the track's own value there.
        let background = ui.interact(lane, ui.make_persistent_id(("lane", i)), Sense::click());
        if background.clicked() || background.secondary_clicked() {
            self.track = Some(i);
            self.keys.clear();
            self.deselect_cues();
        }
        self.track_menu(&background, i, None);
        if background.double_clicked()
            && let Some(at) = background.interact_pointer_pos()
        {
            let shift = ui.input(|i| i.modifiers.shift);
            let t = self.snap(self.window.time(lane, at.x), shift).max(0.0);
            self.key_at(i, t);
        }
        // From the first key to the last, a soft bar; in it, how each goes on to the next: a thin line (linear), a bar
        // (constant: held); smooth, nothing.
        // (A curve or a gradient shows that itself.)
        if let (None, Some(first), Some(last)) = (graph, track.keys.first(), track.keys.last()) {
            let span = Rect::from_x_y_ranges(self.window.x(lane, first.time)..=self.window.x(lane, last.time), mid - 6.0..=mid + 6.0);
            painter.rect_filled(span, 6.0, visuals.hyperlink_color.gamma_multiply(0.16));
        }
        for (a, b) in track.keys.iter().zip(track.keys.iter().skip(1)).filter(|_| graph.is_none()) {
            let (xa, xb) = (self.window.x(lane, a.time), self.window.x(lane, b.time));
            let color = visuals.hyperlink_color;
            let switch = a.value.is_some_and(|v| v.as_bool().is_some());
            match if switch { Interpolation::Constant } else { a.interpolation } {
                Interpolation::Linear => {
                    painter.line_segment([pos2(xa, mid), pos2(xb, mid)], Stroke::new(1.0, color.gamma_multiply(0.7)));
                }
                Interpolation::Constant => {
                    let bar = Rect::from_min_max(pos2(xa, mid - 3.0), pos2(xb, mid + 3.0));
                    // (A switch that's off: faint.)
                    let off = a.value.and_then(|v| v.as_bool()) == Some(false);
                    painter.rect_filled(bar, 2.0, color.gamma_multiply(if off { 0.12 } else { 0.45 }));
                }
                Interpolation::Bezier => {}
            }
        }
        for (k, key) in track.keys.iter().enumerate() {
            let on = self.keys.contains(&(i, k));
            let drag = self.drag.filter(|_| on);
            let time = drag.filter(|d| d.by != 0.0).map_or(key.time, |d| moved_time(key.time, d.by, self.fps));
            let value = key.value.map(|v| drag.map_or(v, |d| d.raise.of(v)));
            // On its curve, if there's one (of several, in the middle).
            let y = match (graph, value) {
                (Some(Graph::Curve { min, max }), Some(value)) if value.is_number() => curve_y(lane, value.as_slice()[0], min, max),
                _ => mid,
            };
            let center = pos2(self.window.x(lane, time), y);
            self.centers.push(((i, k), center));
            let hit = Rect::from_center_size(center, Vec2::splat(MARK * 2.0 + 4.0));
            let response = ui.interact(hit, ui.make_persistent_id(("key", i, k)), Sense::click_and_drag());
            let adding = ui.input(|input| input.modifiers.command);
            if response.clicked() && adding {
                let mut keys = self.keys.clone();
                if !keys.remove(&(i, k)) {
                    keys.insert((i, k));
                }
                self.select(keys);
            } else if response.clicked() || ((response.secondary_clicked() || response.drag_started()) && !on) {
                // (One of those selected takes the rest with it.)
                let mut keys = if adding { self.keys.clone() } else { Keys::new() };
                keys.insert((i, k));
                self.select(keys);
            }
            self.track_menu(&response, i, Some(k));
            if response.dragged()
                && let Some(at) = response.interact_pointer_pos()
            {
                let (shift, both, from) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt, i.pointer.press_origin()));
                let went = at - from.unwrap_or(at);
                // A number on its curve: the way it began.
                let scale = match (graph, key.value.filter(TrackValue::is_number)) {
                    (Some(Graph::Curve { min, max }), Some(value)) => Some((drag_scale(min, max), value.as_slice()[0])),
                    _ => None,
                };
                let upright = scale.is_some()
                    && self.drag.filter(|d| (d.track, d.key) == (i, k)).map_or(went.y.abs() > went.x.abs(), |d| d.upright);
                let raise = scale.filter(|_| upright || both).map_or(Raise::default(), |((min, max), value)| {
                    let pixel = (max - min) / curve_height(lane);
                    let (least, most) = self.raise_limits();
                    // (Clamped again: rounding may have gone past.)
                    let mut raise = Raise::new(value, (-went.y * pixel).clamp(least, most), pixel);
                    raise.by = raise.by.clamp(least, most);
                    raise
                });
                let t = self.snap(self.window.time(lane, at.x), shift).max(0.0);
                // Each as far as the one dragged; none before the start, or after the end of a life.
                let times = self.keys.iter().filter_map(|&(t, k)| Some(self.rows.get(t)?.track.as_ref().ok()?.keys.get(k)?.time));
                let (first, last) = times.fold((key.time, key.time), |(first, last), t| (first.min(t), last.max(t)));
                let by = (t - key.time).min(self.latest() - last).max(-first);
                let by = if upright && !both { 0.0 } else { by };
                self.drag = Some(KeyDrag { track: i, key: k, upright, by, raise });
            }
            if response.drag_stopped()
                && let Some(drag) = self.drag.take_if(|d| (d.track, d.key) == (i, k))
                && (drag.by != 0.0 || drag.raise.by != 0.0)
            {
                self.move_keys(drag.by, drag.raise);
            }
            let when = match self.effect.is_some() {
                true => format!("{}% of its life", trim(time * HUNDREDTHS)),
                false => format!("{} (frame {})", seconds(time), trim(time * self.fps)),
            };
            let response = response.on_hover_text(format!(
                "{when} · {} · {}",
                key.interpolation.word(),
                key_text(key)
            ));
            let fill = if on { SELECTED_KEY } else if response.hovered() { visuals.strong_text_color() } else { visuals.text_color().lerp_to_gamma(visuals.strong_text_color(), 0.5) };
            // Yellow on a light theme's white needs the dark edge.
            let edge = if on { Color32::from_gray(40) } else { visuals.extreme_bg_color };
            mark(&painter, center, fill, edge);
            // What it's dragged to, beside it (it may be past the lane's edge).
            if let Some(value) = value.filter(|_| drag.is_some_and(|d| (d.track, d.key) == (i, k) && (d.upright || d.raise.by != 0.0))) {
                let text = painter.layout_no_wrap(value_text(value), FontId::proportional(11.0), visuals.strong_text_color());
                let right = center.x + MARK + 6.0;
                let x = if right + text.size().x > lane.right() { center.x - MARK - 6.0 - text.size().x } else { right };
                let y = (center.y - text.size().y / 2.0).clamp(lane.top(), lane.bottom() - text.size().y);
                let at = pos2(x, y);
                painter.rect_filled(Rect::from_min_size(at, text.size()).expand(2.0), 2.0, visuals.window_fill);
                painter.galley(at, text, visuals.strong_text_color());
            }
        }
    }

    /// How far the selected numbers can go together, down and up, none past
    /// what its field is marked to be.
    fn raise_limits(&self) -> (f32, f32) {
        let mut limits = (f32::MIN, f32::MAX);
        for &(track, key) in &self.keys {
            let Some(Ok(t)) = self.rows.get(track).map(|r| r.track.as_ref()) else { continue };
            let value = t.keys.get(key).and_then(|k| k.value).filter(TrackValue::is_number);
            if let Some(value) = value {
                let (min, max) = range_of(t, &self.marks).unwrap_or((least_of(t), f32::MAX));
                let value = value.as_slice()[0];
                // (One that's outside already may stay there.)
                limits = (limits.0.max((min - value).min(0.0)), limits.1.min((max - value).max(0.0)));
            }
        }
        limits
    }

    /// The menu a right-click on `response` opens: delete track `i`, or first
    /// its key `key`, if that's what was clicked.
    fn track_menu(&mut self, response: &egui::Response, i: usize, key: Option<usize>) {
        response.context_menu(|ui| {
            // (The click that opened it selected the key, if it wasn't.)
            let several = self.keys.len();
            let what = if several > 1 { format!("{several} keys") } else { "key".to_owned() };
            if key.is_some_and(|k| self.keys.contains(&(i, k)))
                && ui.button(format!("{} Delete {what}", icons::TRASH)).clicked()
            {
                self.delete_keys();
                ui.close();
            }
            if ui.button(format!("{} Delete track", icons::TRASH)).clicked() {
                self.edit(i, TrackEditKind::DeleteTrack);
                ui.close();
            }
        });
    }

    /// `track`'s values over `lane`, from the animation's start on, as they
    /// play (`Track::sample`): past its last key, the last's.
    fn draw_graph(&self, painter: &egui::Painter, lane: Rect, track: &Track, graph: Graph, visuals: &egui::Visuals) {
        let left = lane.left().max(self.window.x(lane, 0.0));
        if left >= lane.right() {
            return;
        }
        // Every other pixel, and at each key just before it and on it: a
        // constant one's value jumps at the next.
        let mut times: Vec<f32> = (0..=((lane.right() - left) / 2.0).ceil() as usize)
            .map(|n| self.window.time(lane, (left + n as f32 * 2.0).min(lane.right())).max(0.0))
            .collect();
        let (from, to) = (times[0], times[times.len() - 1]);
        let before = 0.01 / self.window.px_per_s;
        times.extend(track.keys.iter().flat_map(|k| [k.time - before, k.time]).filter(|t| (from..=to).contains(t)));
        times.sort_by(f32::total_cmp);
        let cycle = self.clip().and_then(Clip::cycle);
        let samples: Vec<(f32, TrackValue)> = times
            .into_iter()
            .filter_map(|t| Some((self.window.x(lane, t), track.sample(t, cycle)?.value()?)))
            .collect();
        match graph {
            Graph::Curve { min, max } => {
                let numbers = samples.first().map_or(0, |(_, v)| v.len());
                let line = |n: usize| -> Vec<Pos2> { samples.iter().map(|(x, v)| pos2(*x, curve_y(lane, v.as_slice()[n], min, max))).collect() };
                // One number: filled under it. Several: x, y, z and w, each its own colour.
                if numbers == 1 {
                    let color = visuals.hyperlink_color;
                    let points = line(0);
                    let mut fill = egui::Mesh::default();
                    strip(&mut fill, points.iter().map(|p| (p.x, p.y, lane.bottom() - 1.0, [color.gamma_multiply(0.32), color.gamma_multiply(0.04)])));
                    painter.add(fill);
                    painter.add(Shape::line(points, Stroke::new(1.75, color)));
                } else {
                    for n in 0..numbers {
                        painter.add(Shape::line(line(n), Stroke::new(1.5, NUMBERS[n % NUMBERS.len()])));
                    }
                }
                // Its ends, at the right: fitted, the animation leaves room there.
                let ends = [(max, lane.top() + 1.0, Align2::RIGHT_TOP), (min, lane.bottom() - 1.0, Align2::RIGHT_BOTTOM)];
                for (value, y, align) in ends.into_iter().take(if min < max { 2 } else { 1 }) {
                    painter.text(pos2(lane.right() - 4.0, y), align, trim(value), FontId::proportional(9.0), visuals.weak_text_color());
                }
            }
            Graph::Gradient => {
                let area = Rect::from_min_max(pos2(left, lane.top() + 4.0), pos2(lane.right(), lane.bottom() - 5.0));
                // See-through: over a checkerboard.
                if track.keys.iter().filter_map(|k| k.value).any(|v| v.as_slice().get(3).is_some_and(|a| *a < 1.0)) {
                    checkerboard(painter, area);
                }
                let mut mesh = egui::Mesh::default();
                strip(&mut mesh, samples.iter().map(|(x, v)| (*x, area.top(), area.bottom(), [screen_color(*v); 2])));
                painter.add(mesh);
            }
        }
    }
}

/// The colours of a curve's numbers, when it has several: x, y, z, w.
const NUMBERS: [Color32; 4] =
    [Color32::from_rgb(0xE5, 0x5B, 0x5B), Color32::from_rgb(0x5F, 0xB8, 0x5F), Color32::from_rgb(0x5B, 0x8D, 0xEF), Color32::from_rgb(0xB8, 0xA0, 0x60)];

/// Where `value` is in a curve's lane, with room for a key's whole mark at
/// either end; at the edge if it's outside.
fn curve_y(lane: Rect, value: f32, min: f32, max: f32) -> f32 {
    if min >= max {
        return lane.center().y;
    }
    let room = (lane.height() - curve_height(lane)) / 2.0;
    egui::remap_clamp(value, min..=max, (lane.bottom() - room)..=(lane.top() + room))
}

/// How far its least and most are apart there.
fn curve_height(lane: Rect) -> f32 {
    lane.height() - 2.0 * (MARK + 2.0)
}

/// Upright columns (x, top, bottom, the colours of those two), blended each into the next.
fn strip(mesh: &mut egui::Mesh, columns: impl Iterator<Item = (f32, f32, f32, [Color32; 2])>) {
    for (n, (x, top, bottom, [above, below])) in columns.enumerate() {
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(pos2(x, top), above);
        mesh.colored_vertex(pos2(x, bottom), below);
        if n > 0 {
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
}

/// Behind what's see-through: light and dark squares.
fn checkerboard(painter: &egui::Painter, area: Rect) {
    let side = area.height() / 3.0;
    painter.rect_filled(area, 0.0, Color32::from_gray(150));
    for column in 0..(area.width() / side).ceil() as usize {
        for row in (column % 2..3).step_by(2) {
            let square = Rect::from_min_size(area.min + vec2(column as f32 * side, row as f32 * side), Vec2::splat(side));
            painter.rect_filled(square.intersect(area), 0.0, Color32::from_gray(95));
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

/// Behind an entity's line, or the sounds': what's under it is its.
fn heading_band(ui: &Ui, rect: Rect) {
    let band = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 1.0));
    ui.painter().rect_filled(band, 4.0, ui.visuals().text_color().gamma_multiply(0.09));
}

/// An icon that's on or off: lit when it's on.
fn toggle_icon(ui: &mut Ui, glyph: char, on: bool, tip: &str) -> bool {
    let visuals = ui.visuals();
    let (fill, color) = if on { (visuals.selection.bg_fill, visuals.selection.stroke.color) } else { (Color32::TRANSPARENT, visuals.weak_text_color()) };
    let button = egui::Button::new(RichText::new(glyph.to_string()).color(color)).fill(fill).stroke(Stroke::NONE);
    ui.add(button).on_hover_text(tip).clicked()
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
                r#"{"type":"track_edits","edits":[{"kind":"set_key","key":1,"time":1.5,"track":0,"entity":"cube","field":"Transform"}]}"#,
                r#"{"type":"track_edits","edits":[{"kind":"set_key","key":1,"value":[0.0,45.0,0.0],"part":"rotation_degrees","track":0,"entity":"cube","field":"Transform"}]}"#,
                // A Transform keyed: one part, as it is there; the helper adds the rest.
                r#"{"type":"key","edit":{"animation":"bounce","entity":"cube","field":"Transform.translation","time":1.0,"value":[0.0,0.5,0.0]}}"#,
                r#"{"type":"time","seconds":0.25,"animation":"bounce"}"#,
                r#"{"type":"animation_edit","edit":{"kind":"set","name":"bounce","length":null,"loop":false}}"#,
                r#"{"type":"animation_edit","edit":{"kind":"rename","name":"bounce","to":"hop"}}"#,
                r#"{"type":"fps","fps":30.0}"#,
            ]
        );
    }

    /// A name typed in the gear's menu counts if it's closed by a click elsewhere.
    #[test]
    fn a_name_typed_is_kept_as_the_menu_closes() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.0));
        let was = app.animation.clone();
        app.name_edit = Some(" entrance ".into());
        frame(&mut app, egui::RawInput::default());
        assert_eq!((app.animation.as_str(), &app.name_edit), ("entrance", &None));
        let sent = app.take_outgoing();
        assert!(sent.iter().any(|m| m.contains("rename") && m.contains(&was) && m.contains("entrance")), "{sent:?}");
    }

    /// A key moved is selected again once the text comes back with it.
    #[test]
    fn a_moved_key_stays_selected() {
        let mut app = TimelineApp::new();
        app.receive(&scene(SCENE, 0.0));
        app.pick("bounce".into());
        app.select(Keys::from([(0, 0)]));
        app.move_keys(3.0, Raise::default());
        let moved = SCENE.replace("{ time = 0, translation = [0, 0, 0] },\n  { time = 2, translation = [0, 1, 0], rotation_degrees = [0, 90, 0], interpolation = \"linear\" },",
            "{ time = 2, translation = [0, 1, 0], rotation_degrees = [0, 90, 0], interpolation = \"linear\" },\n  { time = 3, translation = [0, 0, 0] },");
        app.receive(&scene(&moved, 0.0));
        assert_eq!((app.track, app.only_key()), (Some(0), Some((0, 1))));
        // Another animation: its track isn't selectable here.
        app.pick("main".into());
        assert_eq!((app.track, app.only_key()), (None, None));
        app.track = Some(0);
        app.receive(&scene(&moved, 0.0));
        assert_eq!(app.track, None);
    }

    /// A box dragged over the lanes selects the keys in it on every track;
    /// one of them dragged takes the rest along; Delete deletes them all.
    #[test]
    fn a_box_selects_keys_that_move_and_go_together() {
        const TWO: &str = r#"
[timeline]
fps = 10
[[track]]
entity = "a"
field = "Light.intensity"
keys = [{ time = 0, value = 1 }, { time = 0.5, value = 2 }, { time = 1, value = 3 }]
[[track]]
entity = "a"
field = "Light.radius"
keys = [{ time = 0.5, value = 1 }, { time = 1, value = 2 }]
"#;
        let mut app = TimelineApp::new();
        app.receive(&scene(TWO, 0.0));
        let ctx = egui::Context::default();
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 400.0)));
        let now = std::cell::Cell::new(0.0);
        let step = |app: &mut TimelineApp, modifiers: egui::Modifiers, events: Vec<egui::Event>| {
            // (Far enough apart that two clicks aren't a double-click.)
            now.set(now.get() + 0.2);
            let events = [vec![egui::Event::ModifiersChanged(modifiers)], events].concat();
            let input = egui::RawInput { events, screen_rect, time: Some(now.get()), ..Default::default() };
            ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
        };
        let (none, command) = (egui::Modifiers::NONE, egui::Modifiers::COMMAND);
        let button = |pos, pressed, modifiers| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
        let drag = |app: &mut TimelineApp, modifiers, from: Pos2, to: Pos2| {
            step(app, modifiers, vec![egui::Event::PointerMoved(from)]);
            step(app, modifiers, vec![button(from, true, modifiers)]);
            step(app, modifiers, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            step(app, modifiers, vec![egui::Event::PointerMoved(to)]);
            step(app, modifiers, vec![button(to, false, modifiers)]);
            step(app, modifiers, Vec::new());
        };
        step(&mut app, none, Vec::new());
        step(&mut app, none, Vec::new());
        let at = |app: &TimelineApp, key| app.centers.iter().find(|(k, _)| *k == key).expect("drawn").1;

        // From beside a key on the first lane to below the last row.
        // (On a curve, the last key of the first is at its lane's top.)
        let (from, to) = (pos2(at(&app, (0, 1)).x - 20.0, at(&app, (0, 2)).y - 2.0), at(&app, (1, 1)) + vec2(20.0, 60.0));
        drag(&mut app, none, from, to);
        let four = Keys::from([(0, 1), (0, 2), (1, 0), (1, 1)]);
        assert_eq!(app.keys, four);
        // From below the rows, back up to the middle keys: those alone.
        let below = at(&app, (1, 0)) + vec2(-20.0, 80.0);
        let above = at(&app, (0, 1)) + vec2(20.0, -10.0);
        drag(&mut app, none, below, above);
        assert_eq!(app.keys, Keys::from([(0, 1), (1, 0)]));
        // With Ctrl/Cmd, added to; clicked with it, one taken out and put back.
        let (from, to) = (at(&app, (0, 2)) + vec2(-20.0, -2.0), at(&app, (1, 1)) + vec2(20.0, 60.0));
        drag(&mut app, command, from, to);
        assert_eq!(app.keys, four);
        let first = at(&app, (0, 1));
        drag(&mut app, command, first, first);
        assert_eq!(app.keys.len(), 3);
        drag(&mut app, command, first, first);
        assert_eq!(app.keys, four);
        assert_eq!(app.take_outgoing(), Vec::<String>::new(), "selecting changes nothing");

        // One dragged two frames on: all four, each on its frame.
        let to = first + vec2(0.2 * app.window.px_per_s, 0.0);
        drag(&mut app, none, first, to);
        assert_eq!(
            app.take_outgoing(),
            [r#"{"type":"track_edits","edits":[{"kind":"move_keys","keys":[[0,0.7],[1,1.2]],"track":1,"entity":"a","field":"Light.radius"},{"kind":"move_keys","keys":[[1,0.7],[2,1.2]],"track":0,"entity":"a","field":"Light.intensity"}]}"#]
        );
        assert_eq!(app.keys, four);
        // The text comes back: the same are selected.
        app.receive(&scene(&TWO.replace("time = 0.5", "time = 0.7").replace("time = 1,", "time = 1.2,"), 0.0));
        assert_eq!(app.keys, four);
        // Far before the start: the first stops there, the rest keep their distance.
        let first = at(&app, (0, 1));
        let to = first - vec2(1.5 * app.window.px_per_s, 0.0);
        drag(&mut app, none, first, to);
        assert!(app.take_outgoing()[0].contains(r#""keys":[[0,0.0],[1,0.5]]"#));
        assert_eq!(app.keys, Keys::from([(0, 0), (0, 1), (1, 0), (1, 1)]), "it took the place of the one there");

        let delete = egui::Event::Key { key: egui::Key::Delete, physical_key: None, pressed: true, repeat: false, modifiers: none };
        step(&mut app, none, vec![delete]);
        assert_eq!(
            app.take_outgoing(),
            [r#"{"type":"track_edits","edits":[{"kind":"delete_keys","keys":[0,1],"track":1,"entity":"a","field":"Light.radius"},{"kind":"delete_keys","keys":[0,1],"track":0,"entity":"a","field":"Light.intensity"}]}"#]
        );
        assert!(app.keys.is_empty());
        // A click beside the keys selects none; one on a key, it alone.
        app.receive(&scene(TWO, 0.0));
        app.select(four);
        step(&mut app, none, Vec::new());
        let key = at(&app, (1, 0));
        drag(&mut app, none, key, key);
        assert_eq!(app.only_key(), Some((1, 0)));
        drag(&mut app, none, key + vec2(30.0, 0.0), key + vec2(30.0, 0.0));
        assert!(app.keys.is_empty());
        assert_eq!(app.take_outgoing(), Vec::<String>::new());
    }

    /// A number's key dragged up or down changes its value, not its time; along, its time; with Alt both.
    #[test]
    fn a_numbers_key_is_dragged_up_and_down() {
        const THREE: &str = r#"
[timeline]
fps = 10
[[track]]
entity = "a"
field = "Light.intensity"
keys = [{ time = 0, value = 1 }, { time = 0.5, value = 2 }, { time = 1, value = 3 }]
[[track]]
entity = "a"
field = "Light.radius"
keys = [{ time = 0.5, value = 4 }]
[[track]]
entity = "a"
field = "SpriteDraw.fade"
keys = [{ time = 0.5, value = 0.5 }, { time = 1, value = 0.75 }]
"#;
        let message = |text: &str| {
            let marks = serde_json::json!({ "SpriteDraw": { "fade": { "kind": "range", "min": 0, "max": 1 } } });
            serde_json::json!({ "type": "scene", "file": "a.scene.toml", "text": text, "time": 0.0, "marks": marks }).to_string()
        };
        let mut app = TimelineApp::new();
        app.receive(&message(THREE));
        let ctx = egui::Context::default();
        let now = std::cell::Cell::new(0.0);
        let step = |app: &mut TimelineApp, modifiers: egui::Modifiers, events: Vec<egui::Event>| {
            now.set(now.get() + 0.2);
            let events = [vec![egui::Event::ModifiersChanged(modifiers)], events].concat();
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 400.0)));
            let input = egui::RawInput { events, screen_rect, time: Some(now.get()), ..Default::default() };
            ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
        };
        let none = egui::Modifiers::NONE;
        // The key dragged by each of `by` in turn, from where it was: what's asked, on one line a kind.
        let drag = |app: &mut TimelineApp, modifiers, key, by: &[Vec2]| -> Vec<serde_json::Value> {
            app.receive(&message(THREE));
            if !app.keys.contains(&key) {
                app.keys.clear();
            }
            step(app, none, vec![]);
            step(app, none, vec![]);
            let from = app.centers.iter().find(|(k, _)| *k == key).expect("drawn").1;
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
            step(app, modifiers, vec![egui::Event::PointerMoved(from)]);
            step(app, modifiers, vec![button(from, true)]);
            for &by in by {
                step(app, modifiers, vec![egui::Event::PointerMoved(from + by)]);
            }
            step(app, modifiers, vec![button(from + by[by.len() - 1], false)]);
            step(app, none, vec![]);
            let sent = app.take_outgoing();
            assert!(sent.len() <= 1, "one step to undo: {sent:?}");
            sent.first().map_or(vec![], |s| serde_json::from_str::<serde_json::Value>(s).unwrap()["edits"].as_array().unwrap().clone())
        };
        let height = CURVE_ROW - 2.0 * (MARK + 2.0);
        let close = |edit: &serde_json::Value, value: f64| {
            assert_eq!(edit["kind"], "set_key", "{edit}");
            assert!(edit.get("time").is_none(), "{edit}");
            assert!((edit["value"].as_f64().unwrap() - value).abs() < 0.08, "{edit}: {value}");
        };
        // Up half the lane, though it strays along: 1 of the 2 it shows.
        let up = drag(&mut app, none, (0, 1), &[vec2(0.0, -10.0), vec2(40.0, -height / 2.0)]);
        assert_eq!(up.len(), 1);
        close(&up[0], 3.0);
        assert_eq!(app.only_key(), Some((0, 1)));
        // Past the lane's top it goes on.
        close(&drag(&mut app, none, (0, 1), &[vec2(0.0, -10.0), vec2(0.0, -height * 2.0)])[0], 6.0);
        // Along first: its time, though it strays up.
        let frames = 0.2 * app.window.px_per_s;
        let along = drag(&mut app, none, (0, 1), &[vec2(10.0, 0.0), vec2(frames, -30.0)]);
        assert_eq!((along.len(), &along[0]["kind"]), (1, &serde_json::json!("move_keys")));
        // Alt: both, the value first.
        let both = drag(&mut app, egui::Modifiers::ALT, (0, 1), &[vec2(10.0, 0.0), vec2(frames, -height / 2.0)]);
        close(&both[0], 3.0);
        assert_eq!((both.len(), &both[1]["keys"]), (2, &serde_json::json!([[1, 0.7]])));
        // One alone, that never changes: from the middle to the top, half as much again.
        close(&drag(&mut app, none, (1, 0), &[vec2(0.0, -10.0), vec2(0.0, -height / 2.0)])[0], 6.0);
        // Two together, as far as the first to reach the field's range.
        app.select(Keys::from([(2, 0), (2, 1)]));
        let two = drag(&mut app, none, (2, 0), &[vec2(0.0, -10.0), vec2(0.0, -height * 3.0)]);
        assert_eq!((two.len(), two[0]["value"].as_f64(), two[1]["value"].as_f64()), (2, Some(0.75), Some(1.0)));
        // There and back: nothing asked.
        assert!(drag(&mut app, none, (0, 1), &[vec2(0.0, -20.0), vec2(0.0, 0.0)]).is_empty());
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

    /// The grid is at the ruler's numbers, those in sight, at any zoom.
    #[test]
    fn the_grid_lines_up_with_the_rulers_numbers() {
        let area = Rect::from_min_max(pos2(200.0, 0.0), pos2(1000.0, 90.0));
        let grid = |start, px_per_s| Window { start, px_per_s }.grid(area, 10.0);
        // A number every second, 200 px apart; 0 is 50 px in.
        assert_eq!(grid(-0.25, 200.0), [250.0, 450.0, 650.0, 850.0]);
        assert_eq!(grid(0.75, 200.0), [250.0, 450.0, 650.0, 850.0]);
        // Zoomed in: a number every 5 frames (10 a second), 128 px.
        assert_eq!(grid(0.0, 256.0)[..3], [200.0, 328.0, 456.0]);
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
        assert_eq!((Step::Frames(12).label(3, false), Step::Frames(12).time(3, 24.0)), ("36f".into(), 1.5));
        assert_eq!(Step::Seconds(2.0).label(3, false), "6s");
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

    fn track(field: &str, keys: &str) -> Track {
        let text = format!("entity = \"e\"\nfield = \"{field}\"\nkeys = [{keys}]\n");
        toml::from_str(&text).unwrap()
    }

    /// What's marked decides how a track is shown.
    #[test]
    fn ranges_are_curves_and_colours_gradients() {
        let marks: FieldMarks = serde_json::from_value(serde_json::json!({
            "Light": { "intensity": { "kind": "range", "min": 0, "max": 10 } },
            "Lamp": { "glow": { "kind": "color" }, "on": { "kind": "range", "min": 0, "max": 1 } },
        }))
        .unwrap();
        let shown = |field: &str, a: &str, b: &str| graph(&track(field, &format!("{{ time = 0, value = {a} }}, {{ time = 1, value = {b} }}")), None, &marks);
        assert_eq!(shown("Light.intensity", "1", "4"), Some(Graph::Curve { min: 0.0, max: 10.0 }));
        assert_eq!(shown("Light.intensity", "-1", "25"), Some(Graph::Curve { min: 0.0, max: 10.0 }), "its range, whatever its keys");
        assert_eq!(shown("Light.range", "4", "1"), Some(Graph::Curve { min: 1.0, max: 4.0 }), "not marked: what it goes through");
        assert_eq!(shown("Light.range", "4", "4"), Some(Graph::Curve { min: 4.0, max: 4.0 }), "always the same");
        assert_eq!(shown("KinematicBody.velocity", "[1, 0, 0]", "[4, 0, 0]"), None, "a vector with no range");
        // Cut off halfway, it only goes through half.
        let mut animation = Animation::new("a");
        animation.length = Some(1.0);
        let clip = Clip { tracks: vec![0], length: 1.0, ..Clip::new(animation) };
        let half = track("Light.range", "{ time = 0, value = 0, interpolation = \"linear\" }, { time = 2, value = 8 }");
        assert_eq!(graph(&half, Some(&clip), &marks), Some(Graph::Curve { min: 0.0, max: 4.0 }));
        assert_eq!(shown("Lamp.on", "true", "false"), None, "true or false");
        assert_eq!(shown("Lamp.glow", "[1, 0, 0, 1]", "[0, 0, 1, 1]"), Some(Graph::Gradient));
        assert_eq!(shown("Sprite.tint_color", "[1, 0, 0]", "[0, 0, 1]"), Some(Graph::Gradient), "by its name, as Properties'");
        assert_eq!(shown("Lamp.glow", "[1, 0]", "[0, 0]"), None, "no colour");
        assert_eq!(graph(&toml::from_str("entity = \"e\"\nfield = \"Transform\"\nkeys = [{ time = 0, scale = 1 }]").unwrap(), None, &marks), None);
        // The ends of a range are inside the lane; linear light is drawn as the screen's.
        let lane = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, CURVE_ROW));
        assert_eq!((curve_y(lane, 0.0, 0.0, 10.0), curve_y(lane, 10.0, 0.0, 10.0)), (CURVE_ROW - MARK - 2.0, MARK + 2.0));
        assert_eq!((curve_y(lane, 99.0, 0.0, 10.0), curve_y(lane, 4.0, 4.0, 4.0)), (MARK + 2.0, CURVE_ROW / 2.0));
        assert_eq!(screen_color(TrackValue::vector(&[0.5, 0.0, 2.0]).unwrap()), Color32::from_rgb(188, 0, 255));
    }

    /// A key dragged past others, or onto one, still makes a track that plays.
    #[test]
    fn a_dragged_keys_curve_is_as_it_will_be() {
        let t = track("Light.intensity", "{ time = 0, value = 0 }, { time = 1, value = 5 }, { time = 2, value = 2 }");
        let times = |t: &Track| t.keys.iter().map(|k| (k.time, k.value.unwrap().as_slice()[0])).collect::<Vec<_>>();
        assert_eq!(times(&moved(&t, &[(0, 1.5)])), [(1.0, 5.0), (1.5, 0.0), (2.0, 2.0)]);
        assert_eq!(times(&moved(&t, &[(1, 2.0)])), [(0.0, 0.0), (2.0, 5.0)], "onto another: replaced");
        assert!(moved(&t, &[(1, 2.0)]).check().is_ok());
    }

    /// Drawn at any zoom and place, changing nothing.
    #[test]
    fn draws_curves_and_gradients() {
        let text = "[[track]]\nentity = \"e\"\nfield = \"Light.intensity\"\nkeys = [{ time = 0.5, value = 1, interpolation = \"constant\" }, { time = 1, value = 5 }]\n\
                    [[track]]\nentity = \"e\"\nfield = \"MeshDraw.color\"\nkeys = [{ time = 0, value = [1, 0, 0, 0.2] }]\n";
        let marks = serde_json::json!({ "Light": { "intensity": { "kind": "range", "min": 0, "max": 10 } } });
        let mut app = TimelineApp::new();
        app.receive(&serde_json::json!({ "type": "scene", "file": "a.scene.toml", "text": text, "marks": marks }).to_string());
        for (start, px_per_s) in [(-0.1, 100.0), (0.7, 4000.0), (50.0, 4.0), (-1000.0, 4.0)] {
            frame(&mut app, egui::RawInput::default());
            app.window = Window { start, px_per_s };
            frame(&mut app, egui::RawInput::default());
        }
        assert!(app.take_outgoing().iter().all(|m| !m.contains("edit")), "drawing changes nothing");
    }

    /// Each entity and component has its icon, drawn beside its name.
    #[test]
    fn entities_and_components_have_icons() {
        let mut app = TimelineApp::new();
        let text = "[[track]]\nentity = \"lamp\"\nfield = \"Light.intensity\"\nkeys = [{ time = 0, value = 1 }]\n\
                    [[track]]\nentity = \"lamp\"\nfield = \"Transform\"\nkeys = [{ time = 0, scale = 1 }]\n";
        let icons = (serde_json::json!({ "lamp": "lightbulb" }), serde_json::json!({ "Transform": "move" }));
        app.receive(&serde_json::json!({ "type": "scene", "file": "a", "text": text, "entity_icons": icons.0, "component_icons": icons.1 }).to_string());
        let ctx = egui::Context::default();
        let mut drawn = String::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui));
            output.textures_delta.clear();
            drawn.clear();
            for shape in &output.shapes {
                if let Shape::Text(text) = &shape.shape {
                    drawn.push_str(text.galley.text());
                }
            }
        }
        for (icon, name) in [("lightbulb", "lamp"), ("symbol-misc", "Light"), ("move", "Transform")] {
            let icon = okami_ui::icons::by_name(icon).unwrap();
            assert!(drawn.contains(icon) && drawn.contains(name), "{name}: {drawn:?}");
        }
    }

    /// A camera's line has a button that puts the scene editor's view through
    /// it, and takes it back; clicking it doesn't close the line.
    #[test]
    fn a_camera_is_looked_through_from_its_line() {
        let track = |entity: &str| format!("[[track]]\nentity = \"{entity}\"\nfield = \"Transform\"\nkeys = [{{ time = 0, scale = 1 }}]\n");
        let text = track("lamp") + &track("eye");
        let mut app = TimelineApp::new();
        let scene = |looking: Option<&str>| {
            serde_json::json!({ "type": "scene", "file": "a", "text": text, "cameras": ["eye"], "looking": looking }).to_string()
        };
        app.receive(&scene(None));
        let film = icon("device-camera-video", '◉').to_string();
        // Where the film cameras are.
        let buttons = |app: &mut TimelineApp, input: egui::RawInput, ctx: &egui::Context| {
            let mut output = ctx.run_ui(input, |ui| app.ui(ui));
            output.textures_delta.clear();
            let text = output.shapes.iter().filter_map(|s| if let Shape::Text(t) = &s.shape { Some(t) } else { None });
            text.filter(|t| t.galley.text() == film).map(|t| t.visual_bounding_rect().center()).collect::<Vec<_>>()
        };
        let ctx = egui::Context::default();
        buttons(&mut app, egui::RawInput::default(), &ctx);
        let found = buttons(&mut app, egui::RawInput::default(), &ctx);
        let [at] = found[..] else { panic!("one camera: {found:?}") };
        let click = |app: &mut TimelineApp| {
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
                let events = vec![egui::Event::PointerMoved(at), button];
                buttons(app, egui::RawInput { events, ..Default::default() }, &ctx);
            }
            app.take_outgoing().into_iter().filter(|m| m.contains("look_through")).collect::<Vec<_>>()
        };
        let lines = app.lines();
        assert_eq!(click(&mut app), [r#"{"type":"look_through","entity":"eye","on":true}"#]);
        app.receive(&scene(Some("eye")));
        assert_eq!(click(&mut app), [r#"{"type":"look_through","entity":"eye","on":false}"#]);
        assert_eq!(app.lines(), lines, "nothing closed");
    }

    /// Entities and components close and open; what's hidden isn't selected.
    #[test]
    fn entities_and_components_close() {
        let track = |entity: &str, field: &str, value: &str| {
            format!("[[track]]\nentity = \"{entity}\"\nfield = \"{field}\"\nkeys = [{{ time = 0, {value} }}]\n")
        };
        let text = [
            track("lamp", "Light.intensity", "value = 1"),
            track("sign", "MeshDraw.color", "value = [1, 1, 1, 1]"),
            track("lamp", "Transform", "scale = 1"),
            track("lamp", "Light.range", "value = 1"),
        ]
        .concat();
        let mut app = TimelineApp::new();
        app.receive(&scene(&text, 0.0));
        let group = |entity: &str, component: Option<&str>| (entity.to_owned(), component.map(str::to_owned));
        let line = |entity, component, tracks: &[usize]| Line::Group { group: group(entity, component), tracks: tracks.to_vec() };
        let sign = [line("sign", None, &[1]), line("sign", Some("MeshDraw"), &[1]), Line::Track(1)];
        let lamp = [line("lamp", None, &[0, 2, 3]), line("lamp", Some("Light"), &[0, 3])];
        assert_eq!(app.lines(), [&lamp[..], &[Line::Track(0), Line::Track(3), Line::Track(2)], &sign].concat());

        app.select(Keys::from([(3, 0)]));
        app.toggle(&group("sign", None));
        assert_eq!((app.track, app.only_key()), (Some(3), Some((3, 0))), "still shown");
        app.toggle(&group("lamp", Some("Light")));
        assert_eq!((app.track, app.only_key()), (None, None), "hidden");
        assert_eq!(app.lines(), [&lamp[..], &[Line::Track(2)], &sign[..1]].concat());
        frame(&mut app, egui::RawInput::default());
        app.receive(&scene(&text, 1.0));
        assert_eq!(app.lines().len(), 4, "an edit opens nothing");
        app.toggle(&group("lamp", None));
        assert_eq!(app.lines(), [lamp[0].clone(), sign[0].clone()]);
        app.toggle(&group("lamp", None));
        assert_eq!(app.lines().len(), 4, "as it was inside");
    }

    /// A track's field has the icon of what its keys hold.
    #[test]
    fn a_tracks_field_has_its_type() {
        let mut app = TimelineApp::new();
        let tracks = [("Light.intensity", "1"), ("Light.color", "[1, 1, 1]"), ("Lamp.glow", "[1, 1, 1, 1]"), ("Lamp.at", "[1, 1, 1]"), ("Lamp.on", "true")];
        let text: String = tracks.map(|(field, v)| format!("[[track]]\nentity = \"a\"\nfield = \"{field}\"\nkeys = [{{ time = 0, value = {v} }}]\n")).concat();
        app.receive(&scene(&text, 0.0));
        let marks = FieldMarks::from([("Lamp".to_owned(), [("glow".to_owned(), FieldMark::Color)].into())]);
        let types: Vec<FieldType> = app.rows.iter().map(|r| field_type(r.track.as_ref().unwrap(), &marks)).collect();
        assert_eq!(types, [FieldType::Number, FieldType::Color, FieldType::Color, FieldType::Vector, FieldType::Bool]);
    }

    /// A right-click on a track's name opens a menu that deletes it.
    #[test]
    fn a_right_click_deletes_a_track() {
        let mut app = TimelineApp::new();
        app.receive(&scene("[[track]]\nentity = \"a\"\nfield = \"Light.intensity\"\nkeys = [{ time = 0, value = 1 }]\n", 0.0));
        let ctx = egui::Context::default();
        let mut time = 0.0;
        // Where `text` is drawn, after a click of `button` at `at`.
        let mut click = |app: &mut TimelineApp, at: Option<(Pos2, egui::PointerButton)>, text: &str| {
            let mut found = None;
            let press = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
            let events = at.map_or([vec![], vec![], vec![]], |(pos, button)| {
                [vec![egui::Event::PointerMoved(pos)], vec![press(pos, button, true)], vec![press(pos, button, false)]]
            });
            for events in events.into_iter().chain([vec![], vec![]]) {
                time += 0.05;
                let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 400.0)));
                let mut output = ctx.run_ui(egui::RawInput { events, screen_rect, time: Some(time), ..Default::default() }, |ui| app.ui(ui));
                output.textures_delta.clear();
                found = output.shapes.iter().find_map(|shape| match &shape.shape {
                    Shape::Text(t) if t.galley.text().ends_with(text) => Some(t.pos + t.galley.size() / 2.0),
                    _ => None,
                });
            }
            found
        };
        let name = click(&mut app, None, "Intensity").expect("the track's name");
        assert_eq!(click(&mut app, None, "Delete track"), None);
        let delete = click(&mut app, Some((name, egui::PointerButton::Secondary)), "Delete track").expect("the menu");
        assert_eq!(app.track, Some(0));
        app.outgoing.clear();
        click(&mut app, Some((delete, egui::PointerButton::Primary)), "Delete track");
        assert!(app.outgoing.iter().any(|m| m.contains("delete_track")), "{:?}", app.outgoing);
    }

    const EMBERS: &str = "[generators.embers.outputs.particles]\nop = \"particles\"\n\n[generators.embers.outputs.particles.tracks]\nsize = [{ time = 0, value = 0 }, { time = 0.5, value = 2 }]\n";

    fn show(app: &mut TimelineApp, text: &str) {
        let key = |time, value: &[f32]| Key::new(time, TrackValue::vector(value).unwrap(), Interpolation::default());
        let color = vec![key(0.0, &[1.0; 4]), key(1.0, &[1.0, 1.0, 1.0, 0.0])];
        let track = |name: &str, ty: &str, keys| InspectedTrack { name: name.into(), ty: ty.into(), keys };
        app.show_effect("embers.particles.toml", "embers.particles", text, &[track("size", "f32", vec![]), track("color", "vec4", color)]);
    }

    /// The last change made to the effect's text: its text after.
    fn edited(app: &mut TimelineApp) -> String {
        app.take_edits().pop().expect("an edit").1
    }

    #[test]
    fn an_effects_tracks_are_edited_in_its_text() {
        let mut app = TimelineApp::new();
        show(&mut app, EMBERS);
        assert_eq!((app.lines(), app.length(), app.time), (vec![Line::Track(0)], 1.0, 0.0));

        // There's no playhead: nothing moves it.
        app.set_time(0.5);
        app.toggle_play();
        assert_eq!((app.time, app.playing), (0.0, false));
        app.key_at(0, 1.0);
        let one = edited(&mut app);
        assert!(one.contains("{ time = 1.0, value = 2.0 }"), "{one}");
        assert_eq!(app.keys, Keys::from([(0, 2)]), "the new key is selected");
        app.edit(0, TrackEditKind::SetKey { key: 1, time: Some(0.25), value: Some(TrackValue::number(3.0)), part: None, interpolation: Some(Interpolation::Linear) });
        let two = edited(&mut app);
        assert!(two.contains("{ time = 0.25, value = 3.0, interpolation = \"linear\" }"), "{two}");

        // The inspector has what was made here; then an undo.
        show(&mut app, &two);
        assert_eq!(app.rows[0].track.as_ref().unwrap().keys[1].time, 0.25);
        show(&mut app, &one);
        assert_eq!(app.rows[0].track.as_ref().unwrap().keys[1].time, 0.5);

        app.edit(0, TrackEditKind::DeleteTrack);
        assert!(!edited(&mut app).contains("tracks"));
    }

    /// Several of an effect's keys, on two tracks, moved and deleted: one change to its text each time.
    #[test]
    fn an_effects_keys_are_moved_and_deleted_together() {
        let mut app = TimelineApp::new();
        show(&mut app, EMBERS);
        app.change_effect("speed", |keys| keys.extend([0.25, 0.75].map(|t| Key::new(t, TrackValue::number(t), Interpolation::Linear))));
        app.take_edits();
        let times = |app: &TimelineApp, row: usize| -> Vec<f32> {
            app.rows[row].track.as_ref().unwrap().keys.iter().map(|k| k.time).collect()
        };
        app.select(Keys::from([(0, 1), (1, 0)]));
        app.move_keys(0.25, Raise::default());
        assert_eq!(app.effect.as_ref().unwrap().edits.len(), 1, "one step to undo");
        // Those moved are still selected.
        assert_eq!((times(&app, 0), times(&app, 1)), (vec![0.0, 0.75], vec![0.5, 0.75]));
        assert_eq!(app.keys, Keys::from([(0, 1), (1, 0)]));
        let moved = edited(&mut app);
        show(&mut app, &moved);
        assert_eq!(app.keys, Keys::from([(0, 1), (1, 0)]), "after the text came back");
        // Raised and moved at once: the numbers go up, the rest stay as they are.
        let values = |app: &TimelineApp, row: usize| -> Vec<Option<TrackValue>> {
            app.rows[row].track.as_ref().unwrap().keys.iter().map(|k| k.value).collect()
        };
        let before = [values(&app, 0), values(&app, 1)];
        app.move_keys(0.125, Raise { by: 0.5, digits: 2 });
        let moved = edited(&mut app);
        show(&mut app, &moved);
        assert_eq!((times(&app, 0), times(&app, 1)), (vec![0.0, 0.875], vec![0.625, 0.75]));
        for (row, key) in [(0, 1), (1, 0)] {
            let mut raised = before[row].clone();
            raised[key] = raised[key].map(|v| if v.is_number() { TrackValue::number(v.as_slice()[0] + 0.5) } else { v });
            assert_eq!(values(&app, row), raised);
        }
        app.delete_keys();
        assert_eq!((app.take_edits().len(), times(&app, 0), times(&app, 1)), (1, vec![0.0], vec![0.75]));
        assert!(app.keys.is_empty());
    }

    /// Two quick clicks on a lane, as a person makes them: a key there, on a curve and on a gradient.
    #[test]
    fn a_double_click_makes_a_key() {
        let mut app = TimelineApp::new();
        show(&mut app, EMBERS);
        app.change_effect("color", |keys| *keys = vec![Key::new(0.0, TrackValue::vector(&[1.0; 4]).unwrap(), Interpolation::Linear)]);
        app.take_edits();
        let ctx = egui::Context::default();
        crate::use_system_double_click(&ctx);
        let now = std::cell::Cell::new(0.0);
        // (0.4 s from one click to the next: slower than egui allows by itself.)
        let step = |app: &mut TimelineApp, events: Vec<egui::Event>| {
            now.set(now.get() + 0.1);
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 400.0)));
            let input = egui::RawInput { events, screen_rect, time: Some(now.get()), ..Default::default() };
            ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for (row, wobble) in [(0, 0.0), (1, 0.0), (0, 2.0), (1, 2.0)] {
            step(&mut app, vec![]);
            step(&mut app, vec![]);
            let count = app.rows[row].track.as_ref().unwrap().keys.len();
            let first = app.centers.iter().find(|(k, _)| *k == (row, 0)).unwrap().1;
            let at = first + vec2((0.7 + wobble / 10.0) * app.window.px_per_s, 0.0);
            now.set(now.get() + 1.0);
            step(&mut app, vec![egui::Event::PointerMoved(at)]);
            for n in 0..2 {
                let at = at + vec2(wobble * n as f32, 0.0);
                step(&mut app, vec![egui::Event::PointerMoved(at), button(at, true)]);
                step(&mut app, vec![]);
                step(&mut app, vec![button(at, false)]);
                step(&mut app, vec![]);
            }
            assert_eq!(app.rows[row].track.as_ref().unwrap().keys.len(), count + 1, "row {row}, {wobble}");
            assert_eq!(app.take_edits().len(), 1);
        }
    }

    /// A particle's size stops at 0: dragged down, or typed.
    #[test]
    fn an_effects_size_is_never_below_0() {
        let mut app = TimelineApp::new();
        show(&mut app, EMBERS);
        app.select(Keys::from([(0, 1)]));
        assert_eq!(app.raise_limits().0, -2.0, "down to 0, and no further");
        let ctx = egui::Context::default();
        let now = std::cell::Cell::new(0.0);
        let step = |app: &mut TimelineApp, events: Vec<egui::Event>| {
            now.set(now.get() + 0.6);
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 400.0)));
            let input = egui::RawInput { events, screen_rect, time: Some(now.get()), ..Default::default() };
            ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        step(&mut app, vec![]);
        step(&mut app, vec![]);
        let from = app.centers.iter().find(|(k, _)| *k == (0, 1)).unwrap().1;
        step(&mut app, vec![egui::Event::PointerMoved(from), button(from, true)]);
        for down in [10.0, 300.0] {
            step(&mut app, vec![egui::Event::PointerMoved(from + vec2(0.0, down))]);
        }
        step(&mut app, vec![button(from + vec2(0.0, 300.0), false)]);
        step(&mut app, vec![]);
        assert!(edited(&mut app).contains("{ time = 0.5, value = 0.0 }"));
        // Any other track may go below.
        app.change_effect("speed", |keys| keys.push(Key::new(0.0, TrackValue::number(1.0), Interpolation::Linear)));
        let speed = app.rows.iter().position(|r| r.field == "life.speed").unwrap();
        app.select(Keys::from([(speed, 0)]));
        assert!(app.raise_limits().0 < -1e6);
    }

    #[test]
    fn an_effect_is_drawn_with_colours_as_gradients() {
        let mut app = TimelineApp::new();
        show(&mut app, EMBERS);
        frame(&mut app, egui::RawInput::default());
        app.change_effect("color", |keys| keys.push(Key::new(0.0, TrackValue::vector(&[1.0, 0.5, 0.0, 1.0]).unwrap(), Interpolation::Linear)));
        let track = app.rows[1].track.as_ref().unwrap();
        assert_eq!(graph(track, app.clip(), &app.marks), Some(Graph::Gradient));
        assert_eq!(graph(app.rows[0].track.as_ref().unwrap(), app.clip(), &app.marks), Some(Graph::Curve { min: 0.0, max: 2.0 }));
        frame(&mut app, egui::RawInput::default());
        assert_eq!(Step::Frames(20).label(2, true), "40%");
    }
}
