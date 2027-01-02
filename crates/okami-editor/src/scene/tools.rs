//! What the editor's tools did (the gizmo, the painting and CSG tools), as
//! [`Change`]s of the scene.

use okami_animation::{Part, TRANSFORM, Value as KeyValue, edit::KeyEdit};
use okami_protocol::scene::{ComponentText, SceneEvent};
use toml::{Table, Value};

use super::{Change, SceneId, SceneModel, animations, number};

/// The playhead: the animation shown (`None`: every one) and where.
#[derive(Debug, Clone, Default)]
pub struct At {
    pub animation: Option<String>,
    pub time: f32,
}

fn vector(v: &[f32; 3]) -> Value {
    Value::Array(v.iter().copied().map(number).collect())
}

fn scale(v: &[f32; 3]) -> Value {
    let [x, y, z] = v.map(number);
    if x == y && y == z { x } else { Value::Array(vec![x, y, z]) }
}

/// The numbers in `value` as a person would write them: each as short as
/// still says the same `f32`; positions to a millionth, whole ones as
/// integers. (Any coarser, a slanted face of four corners or more would be
/// bent when read again, and split by the next edit.)
pub(super) fn tidy(value: &mut Value, positions: bool) {
    match value {
        Value::Float(x) => {
            let short: f64 = (*x as f32).to_string().parse().unwrap_or(*x);
            let rounded = (short * 1e6).round() / 1e6;
            match positions {
                false => *x = short,
                true if rounded.fract() == 0.0 && rounded.abs() < 1e9 => *value = Value::Integer(rounded as i64),
                true => *x = rounded,
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| tidy(item, positions)),
        Value::Table(table) => table.iter_mut().for_each(|(_, item)| tidy(item, positions)),
        _ => {}
    }
}

fn field(entity: SceneId, component: &str, path: &[&str], value: Value) -> Change {
    Change::SetField { entity, component: component.into(), path: path.iter().map(|&p| p.to_owned()).collect(), value: Some(value) }
}

/// What a tool's event changes of the file's own entities: the values it
/// set, which the world has already. (Not of an entity a brush made, nor
/// what's keyed: [`keys`].)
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
        SceneEvent::Reshaped { entity, components, .. } => {
            let set = |text: &ComponentText| {
                let mut value = text.text.parse::<Table>().ok()?;
                value.iter_mut().for_each(|(key, value)| tidy(value, key == "positions"));
                Some(Change::Set { entity: SceneId(*entity as u32), component: text.name.clone(), value, at: None })
            };
            components.iter().filter_map(set).collect()
        }
        SceneEvent::VoxelsPainted { grid, component, palette, cells, .. } => {
            let id = SceneId(*grid as u32);
            let palette = format!("palette = {palette}").parse::<Table>().ok().and_then(|mut t| t.remove("palette"));
            let mut changes = vec![field(id, component, &["cells"], Value::String(cells.clone()))];
            changes.extend(palette.map(|palette| field(id, "BrushSets", &["palette"], palette)));
            changes
        }
        _ => Vec::new(),
    }
}

/// The overrides a stroke left nothing to override: gone with it.
pub fn gone(scene: &SceneModel, event: &SceneEvent) -> Vec<Change> {
    if let SceneEvent::Reshaped { entity, components, .. } = event {
        let points = components.iter().find(|c| c.name == "Points").and_then(|c| toml::from_str(&c.text).ok());
        return points.map(|points| super::points::orphans(scene, SceneId(*entity as u32), &points)).unwrap_or_default();
    }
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

/// An entity whose `Transform` is animated, moved: what the drag changed
/// keyed where the playhead is. `None`: it isn't animated.
///
/// The camera looked through ([`SceneEvent::Moved`]'s `look`) is keyed in the
/// animation shown (every one: the first) whether or not it's animated there.
pub fn keys(scene: &SceneModel, event: &SceneEvent, at: &At) -> Option<Vec<Change>> {
    let SceneEvent::Moved { entity, made: None, translation, rotation_degrees, scale, look, .. } = event else { return None };
    let name = scene.get(SceneId(*entity as u32)).ok()?.name.as_deref()?;
    let shown = || look.map(|_| at.animation.clone().unwrap_or_else(|| animations::first(scene)));
    let animation = animations::moving(scene, at.animation.as_deref(), name).or_else(shown)?;
    let parts = [(Part::Translation, translation), (Part::Rotation, rotation_degrees), (Part::Scale, scale)];
    let keyed = parts.into_iter().filter_map(|(part, value)| Some((part, KeyValue::vector(value.as_ref()?)?)));
    let key = |(part, value): (Part, KeyValue)| {
        let (animation, field) = (animation.clone(), format!("{TRANSFORM}.{}", part.word()));
        Change::Key(KeyEdit { animation, entity: name.to_owned(), field, time: at.time, value })
    };
    Some(keyed.map(key).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_written_short_but_near_enough() {
        let mut value = "positions = [[0.33333334, 1.0, 0.1], [-2.0, 1000.1, 0.25]]".parse::<Table>().unwrap();
        value.iter_mut().for_each(|(_, value)| tidy(value, true));
        assert_eq!(value.to_string().trim(), "positions = [[0.333333, 1, 0.1], [-2, 1000.1, 0.25]]");
    }
}
