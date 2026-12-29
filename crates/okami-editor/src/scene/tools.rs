//! What the editor's tools did (the gizmo, the painting and CSG tools), as
//! [`Change`]s of the scene.

use okami_protocol::scene::SceneEvent;
use toml::{Table, Value};

use super::{Change, SceneId, SceneModel};

/// Two keys this close (seconds) are at one time.
const SAME_TIME: f64 = 1e-4;

/// The playhead: the animation shown (`None`: every one) and where.
#[derive(Debug, Clone, Default)]
pub struct At {
    pub animation: Option<String>,
    pub time: f32,
}

/// A length, angle or factor as a person would write it: to four places,
/// whole numbers without any.
fn number(x: f32) -> Value {
    let x = (f64::from(x) * 1e4).round() / 1e4;
    if x.fract() == 0.0 && x.abs() < 1e9 { Value::Integer(x as i64) } else { Value::Float(x) }
}

fn vector(v: &[f32; 3]) -> Value {
    Value::Array(v.iter().copied().map(number).collect())
}

fn scale(v: &[f32; 3]) -> Value {
    let [x, y, z] = v.map(number);
    if x == y && y == z { x } else { Value::Array(vec![x, y, z]) }
}

fn field(entity: SceneId, component: &str, path: &[&str], value: Value) -> Change {
    Change::SetField { entity, component: component.into(), path: path.iter().map(|&p| p.to_owned()).collect(), value: Some(value) }
}

/// What a tool's event changes of the file's own entities: the values it
/// set, which the world has already. (Not of an entity a brush made, nor
/// what's keyed: [`key`].)
pub fn values(scene: &SceneModel, event: &SceneEvent) -> Vec<Change> {
    match event {
        SceneEvent::Moved { entity, made: None, .. } => {
            let id = SceneId(*entity as u32);
            let mut changes: Vec<Change> = pose(event).into_iter().map(|(part, value)| field(id, "Transform", &[part], value)).collect();
            // It replaces a quaternion.
            let quaternion = scene.get(id).ok().and_then(|e| e.component("Transform")).is_some_and(|t| t.contains_key("rotation"));
            if quaternion && matches!(event, SceneEvent::Moved { rotation_degrees: Some(_), .. }) {
                changes.push(Change::SetField { entity: id, component: "Transform".into(), path: vec!["rotation".into()], value: None });
            }
            changes
        }
        SceneEvent::Resized { entity, shape, size, translation, .. } => {
            let id = SceneId(*entity as u32);
            let shape = Table::from_iter([(shape.clone(), Value::Table(Table::from_iter([("size".to_owned(), vector(size))])))]);
            vec![field(id, "CsgShape", &["shape"], Value::Table(shape)), field(id, "Transform", &["translation"], vector(translation))]
        }
        SceneEvent::Reshaped { entity, vertices, faces, names, made, .. } => {
            let id = SceneId(*entity as u32);
            let loops = faces.iter().map(|f| Value::Array(f.iter().map(|&i| Value::Integer(i.into())).collect()));
            let mesh = Table::from_iter([
                ("vertices".to_owned(), Value::Array(vertices.iter().map(vector).collect())),
                ("faces".to_owned(), Value::Array(loops.collect())),
                ("names".to_owned(), Value::Array(names.iter().cloned().map(Value::String).collect())),
            ]);
            let mut changes = vec![field(id, "CsgShape", &["shape"], Value::Table(Table::from_iter([("mesh".to_owned(), Value::Table(mesh))])))];
            // Faces a bent one split into are finished as it was.
            let brushes = scene.get(id).ok().and_then(|e| e.component("CsgShape")?.get("faces")?.as_table());
            for [new, from] in made {
                if let Some(brush) = brushes.filter(|b| !b.contains_key(new)).and_then(|b| b.get(from)) {
                    changes.push(field(id, "CsgShape", &["faces", new], brush.clone()));
                }
            }
            changes
        }
        SceneEvent::VoxelsPainted { grid, component, palette, cells, .. } => {
            let id = SceneId(*grid as u32);
            let palette = format!("palette = {palette}").parse::<Table>().ok().and_then(|mut t| t.remove("palette"));
            let mut changes = vec![field(id, component, &["cells"], Value::String(cells.clone()))];
            changes.extend(palette.map(|palette| field(id, component, &["palette"], palette)));
            changes
        }
        _ => Vec::new(),
    }
}

/// The overrides a stroke left nothing to override: gone with it.
pub fn gone(scene: &SceneModel, event: &SceneEvent) -> Vec<Change> {
    let SceneEvent::VoxelsPainted { gone, grid, .. } = event else { return Vec::new() };
    let ids = gone.iter().filter(|&i| i != grid).map(|&i| SceneId(i as u32));
    ids.filter(|&id| scene.get(id).is_ok()).map(Change::Despawn).collect()
}

/// The parts of a `Transform` a [`SceneEvent::Moved`] says.
fn pose(event: &SceneEvent) -> Vec<(&'static str, Value)> {
    let SceneEvent::Moved { translation, rotation_degrees, scale: scaled, .. } = event else { return Vec::new() };
    let parts = [
        ("translation", translation.as_ref().map(vector)),
        ("rotation_degrees", rotation_degrees.as_ref().map(vector)),
        ("scale", scaled.as_ref().map(scale)),
    ];
    parts.into_iter().filter_map(|(part, value)| Some((part, value?))).collect()
}

/// An entity whose `Transform` is animated, moved: `track` with a key of
/// what the drag changed where the playhead is. `None`: it isn't animated.
/// `track`: the scene's tracks, or those an entity before it keyed.
pub fn key(scene: &SceneModel, track: Option<&Value>, event: &SceneEvent, at: &At) -> Option<Value> {
    let SceneEvent::Moved { entity, made: None, .. } = event else { return None };
    let name = scene.get(SceneId(*entity as u32)).ok()?.name.as_deref()?;
    let mut tracks = track.or_else(|| scene.parts.get("track"))?.clone();
    let text = |track: &Value, key: &str| track.get(key).and_then(Value::as_str).map(str::to_owned);
    let ours = tracks.as_array_mut()?.iter_mut().find(|t| {
        let animation = text(t, "animation").unwrap_or_else(|| "main".into());
        text(t, "entity").as_deref() == Some(name)
            && text(t, "field").as_deref() == Some("Transform")
            && at.animation.as_ref().is_none_or(|a| *a == animation)
    })?;
    let keys = ours.get_mut("keys")?.as_array_mut()?;
    let time = |key: &Value| key.get("time").and_then(|t| t.as_float().or_else(|| t.as_integer().map(|i| i as f64))).unwrap_or(0.0);
    let now = f64::from(at.time);
    let place = keys.iter().position(|k| (time(k) - now).abs() < SAME_TIME).unwrap_or_else(|| {
        let place = keys.iter().position(|k| time(k) > now).unwrap_or(keys.len());
        keys.insert(place, Value::Table(Table::from_iter([("time".to_owned(), number(at.time))])));
        place
    });
    let key = keys[place].as_table_mut()?;
    for (part, value) in pose(event) {
        // A track's scales are all numbers or all lists: this one as it was.
        let even = part == "scale" && matches!(key.get(part), Some(Value::Array(_))) && !value.is_array();
        key.insert(part.into(), if even { Value::Array(vec![value; 3]) } else { value });
    }
    Some(tracks)
}
