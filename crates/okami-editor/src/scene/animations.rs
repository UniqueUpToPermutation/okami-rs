//! Keys, tracks and animations edited (`[[track]]`, `[[animation]]`,
//! `[timeline]`), as the Timeline, Properties and the gizmo ask.

use okami_animation::{
    ClipCue, Interpolation, MAIN, Part, SoundCue, TRANSFORM, Track, Value as KeyValue, degrees,
    edit::{AnimationEdit, ClipEdit, KeyEdit, SoundEdit, TrackEdit, TrackEditKind},
    near_degrees,
};
use toml::{Table, Value};

use super::{SceneModel, good_name, list_mut, machines, number, set_or_remove, text_of};

/// Two keys this close (seconds) are at one time.
const SAME_TIME: f64 = 1e-4;

/// A key's value as a file writes it.
fn written(value: &KeyValue) -> Value {
    match (value.as_bool(), value.as_slice()) {
        (Some(on), _) => Value::Boolean(on),
        (None, [x]) => number(*x),
        (None, all) => Value::Array(all.iter().copied().map(number).collect()),
    }
}

fn read(value: &Value) -> Option<KeyValue> {
    value.clone().try_into().ok()
}

/// `value` as a value `like` could be beside: a number spread over a
/// vector, a vector of equal ones a number. `None`: it can't be.
fn fit(value: &KeyValue, like: &KeyValue) -> Option<KeyValue> {
    if value.same_shape(like) {
        return Some(*value);
    }
    if value.as_bool().is_some() || like.as_bool().is_some() {
        return None;
    }
    match value.as_slice() {
        [x] => KeyValue::vector(&vec![*x; like.len()]),
        [x, rest @ ..] if like.is_number() && rest.iter().all(|y| y == x) => Some(KeyValue::number(*x)),
        _ => None,
    }
}

fn animation_of(track: &Value) -> &str {
    text_of(track, "animation").unwrap_or(MAIN)
}

fn time_of(key: &Value) -> f64 {
    key.get("time").and_then(|t| t.as_float().or_else(|| t.as_integer().map(|i| i as f64))).unwrap_or(0.0)
}

fn part_of(key: &Value, part: Part) -> Option<KeyValue> {
    key.get(part.word()).and_then(read)
}

/// The keys of `track`, if they're keys this can edit.
fn keys_of(track: &Value) -> Result<Vec<Value>, String> {
    let unreadable = |err: toml::de::Error| format!("its keys aren't readable: {}", err.message());
    track.clone().try_into::<Track>().map_err(unreadable)?;
    Ok(track.get("keys").and_then(Value::as_array).cloned().unwrap_or_default())
}

fn check_time(time: f32) -> Result<Value, String> {
    if time.is_finite() && time >= 0.0 { Ok(number(time)) } else { Err("a key's time is 0 seconds or later".into()) }
}

/// `part` can be `value`.
fn check_part(part: Part, value: &KeyValue) -> Result<(), String> {
    let good = match part {
        Part::Value => true,
        Part::Scale => value.is_number() || value.len() == 3,
        Part::Translation | Part::Rotation => value.len() == 3,
    };
    if good { Ok(()) } else { Err(format!("a key's {} isn't {} numbers", part.word(), value.len())) }
}

/// Track `at`'s keys are `keys`: in time order, of two at one time the later
/// in the list. None: the track goes.
fn write_keys(tracks: &mut Vec<Value>, at: usize, keys: Vec<Value>) {
    let mut sorted: Vec<Value> = Vec::new();
    for key in keys {
        sorted.retain(|k| (time_of(k) - time_of(&key)).abs() >= SAME_TIME);
        sorted.push(key);
    }
    sorted.sort_by(|a, b| time_of(a).total_cmp(&time_of(b)));
    match (sorted.is_empty(), tracks[at].as_table_mut()) {
        (false, Some(track)) => _ = track.insert("keys".into(), Value::Array(sorted)),
        _ => _ = tracks.remove(at),
    }
}

/// The key of `keys` at `time`, made if there's none.
fn key_at(keys: &mut Vec<Value>, time: &Value) -> usize {
    let new = Value::Table(Table::from_iter([("time".to_owned(), time.clone())]));
    let now = time_of(&new);
    keys.iter().position(|k| (time_of(k) - now).abs() < SAME_TIME).unwrap_or_else(|| {
        keys.push(new);
        keys.len() - 1
    })
}

fn put(key: &mut Value, part: Part, value: &KeyValue) {
    if let Some(key) = key.as_table_mut() {
        key.insert(part.word().into(), written(value));
    }
}

/// The track of `entity`'s `field` in `animation`.
pub(super) fn track_at(parts: &Table, animation: Option<&str>, entity: &str, field: &str) -> Option<usize> {
    let tracks = parts.get("track")?.as_array()?;
    tracks.iter().position(|t| {
        animation.is_none_or(|a| animation_of(t) == a) && text_of(t, "entity") == Some(entity) && text_of(t, "field") == Some(field)
    })
}

/// The animation of the first track of `entity`'s `Transform` (in
/// `animation`, if one's said): what a drag of the gizmo keys into.
pub fn moving(scene: &SceneModel, animation: Option<&str>, entity: &str) -> Option<String> {
    let at = track_at(&scene.parts, animation, entity, TRANSFORM)?;
    Some(animation_of(&scene.parts["track"][at]).to_owned())
}

/// The scene's first animation, by name ([`MAIN`](okami_animation::MAIN): it has none yet).
pub fn first(scene: &SceneModel) -> String {
    let name = || scene.parts.get("animation")?.as_array()?.first()?.get("name")?.as_str();
    name().unwrap_or(okami_animation::MAIN).to_owned()
}

/// Key a value ([`KeyEdit`]). A number on a track of vectors is spread, and
/// the other way. On a `Transform`'s track, the key has all of it: the parts
/// it hadn't as they are then (as the track plays them, else the entity's
/// own); a rotation written near its neighbour's degrees.
pub fn key(scene: &SceneModel, parts: &mut Table, edit: &KeyEdit) -> Result<(), String> {
    let KeyEdit { animation, entity, field, value, .. } = edit;
    if animation.is_empty() || entity.is_empty() {
        return Err("a key is of an animation and an entity with a name".into());
    }
    let time = check_time(edit.time)?;
    let named = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
    let (component, part) = field.split_once('.').filter(|(c, f)| named(c) && named(f)).ok_or_else(|| format!("`{field}` isn't a component's field"))?;
    let pose = match component == TRANSFORM {
        true => Some(Part::POSE.into_iter().find(|p| p.word() == part).ok_or_else(|| format!("{TRANSFORM}'s `{part}` isn't keyed"))?),
        false => None,
    };
    check_part(pose.unwrap_or(Part::Value), value)?;
    let field = if pose.is_some() { TRANSFORM } else { field };

    let at = track_at(parts, Some(animation), entity, field);
    let (track, mut keys) = match at {
        Some(at) => {
            let track = &parts["track"][at];
            (Some(track.clone()), keys_of(track).map_err(|err| format!("{entity}'s {field}: {err}"))?)
        }
        None => (None, Vec::new()),
    };
    match pose {
        None => key_value(&mut keys, &time, value)?,
        Some(part) => key_pose(scene, parts, edit, (part, value), track, &mut keys, &time),
    }
    let tracks = list_mut(parts, "track")?;
    let at = at.unwrap_or_else(|| {
        let mut track = Table::from_iter([("entity".to_owned(), Value::from(entity.as_str())), ("field".to_owned(), Value::from(field))]);
        if animation != MAIN {
            track.insert("animation".into(), Value::from(animation.as_str()));
        }
        tracks.push(Value::Table(track));
        tracks.len() - 1
    });
    write_keys(tracks, at, keys);
    Ok(())
}

fn key_value(keys: &mut Vec<Value>, time: &Value, value: &KeyValue) -> Result<(), String> {
    let mut value = *value;
    if let Some(like) = keys.first().and_then(|k| part_of(k, Part::Value)) {
        match fit(&value, &like) {
            Some(fitted) => value = fitted,
            // The track takes the new value's shape, if its keys can.
            None => {
                for key in keys.iter_mut() {
                    let refit = part_of(key, Part::Value).and_then(|v| fit(&v, &value)).ok_or("the track's keys are values of another kind")?;
                    put(key, Part::Value, &refit);
                }
            }
        }
    }
    let at = key_at(keys, time);
    put(&mut keys[at], Part::Value, &value);
    Ok(())
}

fn key_pose(scene: &SceneModel, parts: &Table, edit: &KeyEdit, (part, value): (Part, &KeyValue), track: Option<Value>, keys: &mut Vec<Value>, time: &Value) {
    let played = keys.clone();
    let at = key_at(keys, time);
    let now = time_of(&keys[at]);
    let pose = track.and_then(|t| t.try_into::<Track>().ok()).and_then(|t| t.sample(now as f32, cycle(parts, &edit.animation))?.pose()).unwrap_or_default();
    for p in Part::POSE {
        let had = part_of(&keys[at], p).is_some();
        let mut v = match p {
            p if p == part => Some(*value),
            _ if had => continue,
            Part::Translation => pose.translation.and_then(|t| KeyValue::vector(&t.to_array())),
            Part::Rotation => pose.rotation.and_then(|r| KeyValue::vector(&degrees(r))),
            _ => pose.scale,
        };
        v = v.or_else(|| own_part(scene, &edit.entity, p));
        let Some(mut v) = v else { continue };
        let having: Vec<&Value> = played.iter().filter(|k| part_of(k, p).is_some()).collect();
        if p == Part::Rotation {
            let nearest = having.iter().min_by(|a, b| (time_of(a) - now).abs().total_cmp(&(time_of(b) - now).abs()));
            let three = |v: &KeyValue| <[f32; 3]>::try_from(v.as_slice()).ok();
            if let Some((d, reference)) = three(&v).zip(nearest.and_then(|k| three(&part_of(k, p)?))) {
                v = KeyValue::vector(&near_degrees(d, reference)).unwrap_or(v);
            }
        }
        if p == Part::Scale {
            v = fit(&v, &KeyValue::number(1.0)).unwrap_or(v);
            // The scales take one shape: what they have, else one an axis for all.
            if let Some(like) = having.first().and_then(|k| part_of(k, p)) {
                match fit(&v, &like) {
                    Some(fitted) => v = fitted,
                    None => {
                        for key in keys.iter_mut() {
                            if let Some(refit) = part_of(key, p).and_then(|s| fit(&s, &v)) {
                                put(key, p, &refit);
                            }
                        }
                    }
                }
            }
        }
        put(&mut keys[at], p, &v);
    }
}

/// Part `part` of the `Transform` of the scene's entity named `name`
/// (what it leaves out: the identity's). `None`: it isn't the scene's own
/// (a prefab's, a brush's), so it isn't known here.
fn own_part(scene: &SceneModel, name: &str, part: Part) -> Option<KeyValue> {
    let entity = scene.entities.get(&scene.named(name)?)?;
    let transform = entity.component(TRANSFORM);
    let has = |key: &str| transform.and_then(|t| t.get(key));
    if let (Part::Rotation, Some(quaternion)) = (part, has("rotation")) {
        let [x, y, z, w] = <[f32; 4]>::try_from(read(quaternion)?.as_slice()).ok()?;
        return KeyValue::vector(&degrees(glam::Quat::from_xyzw(x, y, z, w).normalize()));
    }
    match (has(part.word()), part) {
        (Some(value), _) => read(value).filter(|v| check_part(part, v).is_ok()),
        (None, Part::Scale) => Some(KeyValue::number(1.0)),
        (None, _) => KeyValue::vector(&[0.0; 3]),
    }
}

/// How long `animation`'s loop is; `None`: it doesn't loop.
fn cycle(parts: &Table, animation: &str) -> Option<f32> {
    let list = parts.get("animation")?.as_array()?;
    let own = list.iter().find(|a| text_of(a, "name") == Some(animation))?;
    if own.get("loop").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let tracks = parts.get("track").and_then(Value::as_array).into_iter().flatten().filter(|t| animation_of(t) == animation);
    let end = tracks.filter_map(|t| t.get("keys")?.as_array()).flatten().map(time_of).fold(0.0, f64::max);
    let length = own.get("length").and_then(read).map_or(end as f32, |l| l.as_slice()[0]);
    (length > 0.0).then_some(length)
}

/// Edit a track ([`TrackEdit`]).
pub fn track(parts: &mut Table, edit: &TrackEdit) -> Result<(), String> {
    let tracks = list_mut(parts, "track")?;
    let at = edit.track;
    let same = |t: &&Value| text_of(t, "entity") == Some(&edit.entity) && text_of(t, "field") == Some(&edit.field);
    let track = tracks.get(at).filter(same).ok_or("the tracks changed meanwhile")?;
    if edit.kind == TrackEditKind::DeleteTrack {
        tracks.remove(at);
        return Ok(());
    }
    let mut keys = keys_of(track)?;
    let has = |keys: &[Value], key: usize| if key < keys.len() { Ok(()) } else { Err("the keys changed meanwhile".to_owned()) };
    match &edit.kind {
        TrackEditKind::DeleteTrack => {}
        TrackEditKind::MoveKeys { keys: to } => {
            // Taken out first, so that none lands on another before that has
            // moved too; then last, to take the place of any there.
            let mut moving = Vec::new();
            for &(at, time) in to {
                has(&keys, at)?;
                let mut key = keys[at].clone();
                if let Some(table) = key.as_table_mut() {
                    table.insert("time".into(), check_time(time)?);
                }
                moving.push(key);
            }
            let mut at = 0..;
            keys.retain(|_| at.next().is_some_and(|at| to.iter().all(|(k, _)| *k != at)));
            keys.append(&mut moving);
        }
        TrackEditKind::DeleteKeys { keys: gone } => {
            gone.iter().try_for_each(|&key| has(&keys, key))?;
            let mut at = 0..;
            keys.retain(|_| at.next().is_some_and(|at| !gone.contains(&at)));
        }
        TrackEditKind::SetKey { key: at, time, value, part, interpolation } => {
            has(&keys, *at)?;
            // Moved onto another key, it takes that one's place: it's last.
            let mut key = keys.remove(*at);
            if let Some(value) = value {
                let part = part.unwrap_or(Part::Value);
                if (part == Part::Value) == (edit.field == TRANSFORM) {
                    return Err(format!("{} has no `{}`", edit.field, part.word()));
                }
                check_part(part, value)?;
                let value = match (part, part_of(&key, part)) {
                    (Part::Value, Some(like)) => fit(value, &like).ok_or("the track's keys are values of another kind")?,
                    _ => *value,
                };
                put(&mut key, part, &value);
            }
            if let Some(table) = key.as_table_mut() {
                if let Some(time) = time {
                    table.insert("time".into(), check_time(*time)?);
                }
                if let Some(way) = interpolation {
                    set_or_remove(table, "interpolation", (*way != Interpolation::default()).then(|| Value::from(way.word())));
                }
            }
            keys.push(key);
        }
    }
    write_keys(tracks, at, keys);
    Ok(())
}

/// Edit an animation ([`AnimationEdit`]).
pub fn animation(parts: &mut Table, edit: &AnimationEdit) -> Result<(), String> {
    let (AnimationEdit::Add { name } | AnimationEdit::Set { name, .. } | AnimationEdit::Rename { name, .. } | AnimationEdit::Delete { name }) = edit;
    let declared = |parts: &Table, name: &str| {
        let list = parts.get("animation").and_then(Value::as_array)?;
        list.iter().position(|a| text_of(a, "name") == Some(name))
    };
    let in_it = |parts: &Table, part: &str, name: &str| parts.get(part).and_then(Value::as_array).is_some_and(|t| t.iter().any(|t| animation_of(t) == name));
    let there = |parts: &Table, name: &str| declared(parts, name).is_some() || in_it(parts, "track", name) || in_it(parts, "sound", name) || in_it(parts, "clip", name);
    let new = |name: &str| Value::Table(Table::from_iter([("name".to_owned(), Value::from(name))]));
    let taken = |name: &str| Err(format!("there's an animation `{name}` already"));
    if !matches!(edit, AnimationEdit::Add { .. }) && !there(parts, name) {
        return Err(format!("there's no animation `{name}`"));
    }
    match edit {
        AnimationEdit::Add { name } => {
            good_name(name)?;
            if there(parts, name) {
                return taken(name);
            }
            list_mut(parts, "animation")?.push(new(name));
        }
        AnimationEdit::Set { name, length, looping, autoplay } => {
            if length.flatten().is_some_and(|l| !(l.is_finite() && l > 0.0)) {
                return Err("an animation's length is more than 0 seconds".into());
            }
            let at = declared(parts, name);
            let list = list_mut(parts, "animation")?;
            // One only tracks, sounds or clips name is declared, to be set.
            let at = at.unwrap_or_else(|| {
                list.push(new(name));
                list.len() - 1
            });
            let own = list[at].as_table_mut().ok_or("[[animation]] is tables")?;
            if let Some(length) = length {
                set_or_remove(own, "length", length.map(number));
            }
            if let Some(looping) = looping {
                set_or_remove(own, "loop", looping.then_some(Value::Boolean(true)));
            }
            if let Some(autoplay) = autoplay {
                set_or_remove(own, "autoplay", (!autoplay).then_some(Value::Boolean(false)));
            }
        }
        AnimationEdit::Rename { name, to } => {
            good_name(to)?;
            if there(parts, to) {
                return taken(to);
            }
            if let Some(at) = declared(parts, name) {
                list_mut(parts, "animation")?[at]["name"] = Value::from(to.as_str());
            }
            for part in ["track", "sound", "clip"] {
                for own in list_mut(parts, part)?.iter_mut().filter(|t| animation_of(t) == name) {
                    if let Some(own) = own.as_table_mut() {
                        set_or_remove(own, "animation", (to != MAIN).then(|| Value::from(to.as_str())));
                    }
                }
            }
            machines::rename_animation(parts, name, Some(to));
        }
        AnimationEdit::Delete { name } => {
            list_mut(parts, "animation")?.retain(|a| text_of(a, "name") != Some(name));
            list_mut(parts, "track")?.retain(|t| animation_of(t) != name);
            list_mut(parts, "sound")?.retain(|t| animation_of(t) != name);
            list_mut(parts, "clip")?.retain(|t| animation_of(t) != name);
            machines::rename_animation(parts, name, None);
        }
    }
    Ok(())
}

/// Add, change or take away a sound of an animation ([`SoundEdit`]).
pub fn sound(parts: &mut Table, edit: &SoundEdit) -> Result<(), String> {
    let sounds = list_mut(parts, "sound")?;
    let there = |sounds: &[Value], index: usize, clip: &str| {
        let same = sounds.get(index).is_some_and(|s| text_of(s, "clip") == Some(clip));
        if same { Ok(()) } else { Err("the sounds changed meanwhile".to_owned()) }
    };
    match edit {
        SoundEdit::Add { sound } => sounds.push(sound_table(sound)?),
        SoundEdit::Set { index, clip, sound } => {
            there(sounds, *index, clip)?;
            sounds[*index] = sound_table(sound)?;
        }
        SoundEdit::Delete { index, clip } => {
            there(sounds, *index, clip)?;
            sounds.remove(*index);
        }
    }
    Ok(())
}

/// `cue` as a file has it: what it leaves at its default isn't written,
/// its numbers as short as they're meant.
fn sound_table(cue: &SoundCue) -> Result<Value, String> {
    good_name(&cue.animation)?;
    cue.check()?;
    let mut value = Value::try_from(cue).map_err(|err| err.to_string())?;
    shorten(&mut value);
    Ok(value)
}

pub fn clip(parts: &mut Table, edit: &ClipEdit) -> Result<(), String> {
    let clips = list_mut(parts, "clip")?;
    let there = |clips: &[Value], index: usize, clip: &str| {
        let same = clips.get(index).is_some_and(|c| text_of(c, "clip") == Some(clip));
        if same { Ok(()) } else { Err("the clips changed meanwhile".to_owned()) }
    };
    match edit {
        ClipEdit::Add { cue } => clips.push(clip_table(cue)?),
        ClipEdit::Set { index, clip, cue } => {
            there(clips, *index, clip)?;
            clips[*index] = clip_table(cue)?;
        }
        ClipEdit::Delete { index, clip } => {
            there(clips, *index, clip)?;
            clips.remove(*index);
        }
    }
    Ok(())
}

/// Likewise, a clip.
fn clip_table(cue: &ClipCue) -> Result<Value, String> {
    good_name(&cue.animation)?;
    cue.check()?;
    let mut value = Value::try_from(cue).map_err(|err| err.to_string())?;
    shorten(&mut value);
    Ok(value)
}

/// Every number in `value` as short as it's meant.
fn shorten(value: &mut Value) {
    match value {
        Value::Float(f) => *value = number(*f as f32),
        Value::Array(items) => items.iter_mut().for_each(shorten),
        Value::Table(table) => table.iter_mut().for_each(|(_, value)| shorten(value)),
        _ => {}
    }
}

pub fn fps(parts: &mut Table, fps: f32) -> Result<(), String> {
    if !(fps.is_finite() && fps > 0.0) {
        return Err("a frame rate is more than 0".into());
    }
    let timeline = parts.entry("timeline").or_insert_with(|| Value::Table(Table::new()));
    timeline.as_table_mut().ok_or("`timeline` isn't a table")?.insert("fps".into(), number(fps));
    Ok(())
}
