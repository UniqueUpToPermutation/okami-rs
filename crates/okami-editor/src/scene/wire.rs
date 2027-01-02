//! The scene as messages say it (`okami_protocol::scene`): its values as
//! TOML text, its entities by [`SceneId`].

use std::collections::BTreeMap;

use okami_protocol::scene::{ComponentText, EditChange, SceneEntity, SceneParts};
use toml::{Table, Value};

use super::{Authored, Change, NewEntity, SceneDiff, SceneId, SceneModel, csg, file, unique_name};

fn table(text: &str) -> Result<Table, String> {
    text.parse().map_err(|err: toml::de::Error| err.message().to_owned())
}

/// What `changes` ask of the scene (a message: a value that isn't TOML).
pub fn changes(changes: &[EditChange]) -> Result<Vec<Change>, String> {
    changes.iter().map(change).collect()
}

fn change(change: &EditChange) -> Result<Change, String> {
    let named = |component: &str, err: String| format!("{component}: {err}");
    Ok(match change {
        EditChange::Set { entity, component, value } => {
            let value = table(value).map_err(|err| named(component, err))?;
            Change::Set { entity: SceneId(*entity), component: component.clone(), value, at: None }
        }
        EditChange::SetField { entity, component, path, value } => {
            let value = value.as_ref().map(|text| table(&format!("value = {text}"))).transpose().map_err(|err| named(component, err))?;
            let value = value.and_then(|mut table| table.remove("value"));
            Change::SetField { entity: SceneId(*entity), component: component.clone(), path: path.clone(), value }
        }
        EditChange::Remove { entity, component } => Change::Remove { entity: SceneId(*entity), component: component.clone() },
        EditChange::RemovePoint { entity, point } => Change::RemovePoint { entity: SceneId(*entity), point: *point },
        EditChange::Spawn { id, name, parent, components, before } => {
            let components = components.iter().map(|c| Ok((c.name.clone(), table(&c.text).map_err(|err| named(&c.name, err))?)));
            let entity = Authored { name: name.clone(), parent: parent.map(SceneId), components: components.collect::<Result<_, String>>()? };
            Change::Spawn(NewEntity { id: id.map(SceneId), entity, before: before.map(SceneId) })
        }
        EditChange::Despawn { entity } => Change::Despawn(SceneId(*entity)),
        EditChange::Rename { entity, name } => Change::Rename { entity: SceneId(*entity), name: name.clone() },
        EditChange::Reparent { entity, parent } => Change::Reparent { entity: SceneId(*entity), parent: parent.map(SceneId) },
        EditChange::Key { edit } => Change::Key(edit.clone()),
        EditChange::Track { edit } => Change::Track(edit.clone()),
        EditChange::Animation { edit } => Change::Animation(edit.clone()),
        EditChange::Sound { edit } => Change::Sound(edit.clone()),
        EditChange::Clip { edit } => Change::Clip(edit.clone()),
        EditChange::Fps { fps } => Change::Fps(*fps),
        EditChange::Machine { edit } => Change::Machine(edit.clone()),
        EditChange::SetPart { part, value } => {
            let value = value.as_ref().map(|text| table(text)).transpose().map_err(|err| named(part, err))?;
            Change::SetPart { part: part.clone(), value: value.and_then(|mut table| table.remove(part)) }
        }
    })
}

/// The entities `ids` of `scene`, and the text of each part in `parts`
/// (`None`: it has none now).
pub fn said<'a>(
    scene: &SceneModel,
    ids: impl IntoIterator<Item = &'a SceneId>,
    parts: impl IntoIterator<Item = &'a String>,
) -> (Vec<SceneEntity>, SceneParts) {
    let entity = |id: &SceneId| {
        let entity = scene.entities.get(id)?;
        let components = entity.components.iter().map(|(name, value)| ComponentText { name: name.clone(), text: lines(value) });
        Some(SceneEntity { id: id.0, name: entity.name.clone(), parent: entity.parent.map(|p| p.0), components: components.collect() })
    };
    let part = |part: &String| {
        let text = scene.parts.get(part).map(|value| file::part_text(part, value));
        (part.clone(), text)
    };
    (ids.into_iter().filter_map(entity).collect(), parts.into_iter().map(part).collect::<BTreeMap<_, _>>())
}

/// The entities a change to `diff` is told of: new, or with anything of theirs changed.
pub fn changed(diff: &SceneDiff) -> std::collections::BTreeSet<SceneId> {
    diff.spawned.iter().chain(diff.components.keys()).chain(&diff.heads).copied().collect()
}

/// `value`'s keys, a line each, tables inline.
fn lines(value: &Table) -> String {
    let lines: Vec<String> = value.iter().map(|(key, value)| format!("{} = {}", key_text(key), inline(value))).collect();
    lines.join("\n")
}

/// `value` on one line (`toml` writes a text with line ends over several).
fn inline(value: &Value) -> String {
    match value {
        Value::String(text) if text.contains('\n') => {
            let escaped = text.chars().map(|c| match c {
                '"' => "\\\"".to_owned(),
                '\\' => "\\\\".to_owned(),
                '\n' => "\\n".to_owned(),
                c if c.is_control() => format!("\\u{:04X}", c as u32),
                c => c.to_string(),
            });
            format!("\"{}\"", escaped.collect::<String>())
        }
        Value::Array(items) => format!("[{}]", items.iter().map(inline).collect::<Vec<_>>().join(", ")),
        Value::Table(table) if table.is_empty() => "{}".into(),
        Value::Table(table) => {
            let keys: Vec<String> = table.iter().map(|(key, value)| format!("{} = {}", key_text(key), inline(value))).collect();
            format!("{{ {} }}", keys.join(", "))
        }
        value => value.to_string(),
    }
}

/// `key`, in quotes if it needs them.
fn key_text(key: &str) -> String {
    let bare = !key.is_empty() && key.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'));
    if bare { key.to_owned() } else { Value::String(key.to_owned()).to_string() }
}

/// `ids` and everything under them, as the text of a scene (for the clipboard).
pub fn copy(scene: &SceneModel, ids: &[SceneId]) -> Result<String, String> {
    let taken: Vec<SceneId> = scene.order.iter().copied().filter(|&e| ids.iter().any(|&id| scene.under(id).contains(&e))).collect();
    let entities = taken.iter().filter_map(|id| Some((*id, scene.entities.get(id)?.clone()))).map(|(id, mut entity)| {
        entity.parent = entity.parent.filter(|p| taken.contains(p));
        (id, entity)
    });
    let copied = SceneModel { entities: entities.collect(), order: taken.clone(), ..SceneModel::default() };
    // A piece copied without its object: its brushes, whose numbers are the
    // object's palette's, in a comment.
    let brushes = taken.iter().enumerate().filter(|(_, id)| copied.entities[*id].parent.is_none());
    let brushes = brushes.filter_map(|(place, &id)| Some(format!("{BRUSHES}{place}: {}\n", inline(&Value::Table(csg::brushes(scene, id)?)))));
    Ok(brushes.collect::<String>() + &file::write("", &[], &copied)?)
}

/// Starts the comment with the brushes of a copied piece: its place in the
/// text, then them, by number.
const BRUSHES: &str = "# brushes of ";

/// The brushes of the copied pieces in `text`, by place.
fn copied_brushes(text: &str) -> impl Iterator<Item = (usize, Table)> + '_ {
    text.lines().map_while(|line| line.strip_prefix(BRUSHES)).filter_map(|line| {
        let (place, brushes) = line.split_once(": ")?;
        Some((place.parse().ok()?, table(&format!("brushes = {brushes}")).ok()?.remove("brushes")?.as_table()?.clone()))
    })
}

/// The changes that add what `text` has (a [`copy`], or any `[[entity]]`
/// tables) to `scene`, its top entities under `parent`; each renamed if its name is taken.
pub fn paste(scene: &SceneModel, text: &str, parent: Option<SceneId>) -> Result<Vec<Change>, String> {
    let clip = file::read(text).ok().filter(|clip| !clip.order.is_empty() && clip.parts.is_empty());
    let clip = clip.ok_or("The clipboard doesn't hold entities: copy one in a scene editor or the Scene panel first.")?;
    let id = |id: SceneId| SceneId(scene.next + id.0);
    let mut names: Vec<String> = Vec::new();
    let mut spawns = Vec::new();
    let mut parents = Vec::new();
    for &from in &clip.order {
        let mut entity = clip.get(from)?.clone();
        if let Some(name) = entity.name.take() {
            let name = unique_name(&name, |n| scene.named(n).is_some() || names.iter().any(|m| m == n));
            names.push(name.clone());
            entity.name = Some(name);
        }
        // Parents may be listed after their children: put under them once all are there.
        match entity.parent.take() {
            Some(above) => parents.push(Change::Reparent { entity: id(from), parent: Some(id(above)) }),
            None => entity.parent = parent,
        }
        spawns.push(Change::Spawn(NewEntity { id: Some(id(from)), entity, before: None }));
    }
    spawns.append(&mut parents);
    let brushes = copied_brushes(text).filter_map(|(place, brushes)| Some((id(*clip.order.get(place)?), brushes)));
    csg::with_brushes(scene, spawns, brushes.collect())
}
