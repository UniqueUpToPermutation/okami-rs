//! A [`SceneModel`] read from its file, and written back into it.
//!
//! Writing changes only the values that differ from the file's, in the
//! file's text (`toml_edit`): comments, order and layout stay, without
//! anything of them kept while the scene is open.

use std::collections::BTreeMap;

use toml::{Table, Value};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, TableLike};

use super::{Authored, SceneId, SceneModel};

/// The scene `text` says. Its entities' ids are their places in it.
pub fn read(text: &str) -> Result<SceneModel, String> {
    let mut parts: Table = text.parse().map_err(|err: toml::de::Error| err.to_string())?;
    // `toml` sorts a table's keys; the components' order is asked of the text.
    let document: DocumentMut = text.parse().map_err(|err: toml_edit::TomlError| err.to_string())?;
    let tables = match parts.remove("entity") {
        None => Vec::new(),
        Some(Value::Array(tables)) => tables,
        Some(_) => return Err("`entity` isn't a list of tables".into()),
    };
    let mut scene = SceneModel { parts, ..Default::default() };
    let mut parents: Vec<(SceneId, String)> = Vec::new();
    for (i, table) in tables.into_iter().enumerate() {
        let at = |what: &str| format!("entity {}: {what}", i + 1);
        let id = SceneId(u32::try_from(i).map_err(|_| "too many entities".to_owned())?);
        let Value::Table(mut table) = table else { return Err(at("isn't a table")) };
        let mut entity = Authored::default();
        match table.remove("name") {
            None => {}
            Some(Value::String(name)) if scene.named(&name).is_none() => entity.name = Some(name),
            Some(Value::String(name)) => return Err(at(&format!("the name `{name}` is taken"))),
            Some(_) => return Err(at("`name` isn't text")),
        }
        match table.remove("parent") {
            None => {}
            Some(Value::String(parent)) => parents.push((id, parent)),
            Some(_) => return Err(at("`parent` isn't an entity's name")),
        }
        for name in entity_keys(&document, i) {
            match table.remove(&name) {
                Some(Value::Table(component)) => entity.components.push((name, component)),
                Some(_) => return Err(at(&format!("`{name}` isn't a table"))),
                None => {}
            }
        }
        scene.entities.insert(id, entity);
        scene.order.push(id);
        scene.next = id.0 + 1;
    }
    for (id, name) in parents {
        let parent = scene.named(&name).ok_or_else(|| format!("entity {}: there's no entity `{name}` to be under", id.0 + 1))?;
        if scene.under(id).contains(&parent) {
            return Err(format!("entity {}: under itself", id.0 + 1));
        }
        if let Some(entity) = scene.entities.get_mut(&id) {
            entity.parent = Some(parent);
        }
    }
    Ok(scene)
}

/// The keys of the document's entity `i`, in its order.
fn entity_keys(document: &DocumentMut, i: usize) -> Vec<String> {
    let table: Option<&dyn TableLike> = match document.get("entity") {
        Some(Item::ArrayOfTables(tables)) => tables.get(i).map(|t| t as &dyn TableLike),
        Some(Item::Value(toml_edit::Value::Array(tables))) => tables.get(i).and_then(|t| t.as_inline_table()).map(|t| t as &dyn TableLike),
        _ => None,
    };
    table.into_iter().flat_map(|t| t.iter()).map(|(key, _)| key.to_owned()).collect()
}

/// `scene` written into `text`, a file whose entities are `ids`, in order
/// (those it had when it was read, or last written), its line endings
/// kept. An empty text: a new file.
pub fn write(text: &str, ids: &[SceneId], scene: &SceneModel) -> Result<String, String> {
    let mut document: DocumentMut = text.parse().map_err(|err: toml_edit::TomlError| err.to_string())?;
    let mut old: Table = text.parse().map_err(|err: toml::de::Error| err.to_string())?;
    let old_entities = match old.remove("entity") {
        Some(Value::Array(tables)) => tables,
        _ => Vec::new(),
    };
    if old_entities.len() != ids.len() {
        return Err("the file's entities aren't those it had: it changed on disk".into());
    }

    let entities = scene.order.iter().map(|id| Ok((*id, scene.entity_table(scene.get(*id)?)))).collect::<Result<Vec<_>, String>>()?;
    let unchanged = entities.len() == ids.len() && entities.iter().zip(ids.iter().zip(&old_entities)).all(|((id, new), (was, old))| id == was && old.as_table() == Some(new));
    if !unchanged {
        let mut theirs: BTreeMap<SceneId, (toml_edit::Table, &Value)> = BTreeMap::new();
        let tables: Vec<toml_edit::Table> = match document.get_mut("entity").map(std::mem::take) {
            Some(Item::ArrayOfTables(tables)) => tables.into_iter().collect(),
            Some(Item::Value(toml_edit::Value::Array(tables))) => {
                tables.into_iter().filter_map(|t| Item::Value(t).into_table().ok()).collect()
            }
            _ => Vec::new(),
        };
        for ((id, table), old) in ids.iter().zip(tables).zip(&old_entities) {
            theirs.insert(*id, (table, old));
        }
        let mut written: Vec<toml_edit::Table> = Vec::new();
        for (id, new) in &entities {
            let mut table = match theirs.remove(id) {
                Some((mut table, Value::Table(old))) => {
                    sync(&mut table, old, new, 1)?;
                    table
                }
                _ => {
                    let mut table = toml_edit::Table::new();
                    // `name` and `parent` first, then the components as added.
                    for key in ["name", "parent"] {
                        if let Some(value) = new.get(key) {
                            table.insert(key, Item::Value(edit_value(value)?));
                        }
                    }
                    for (name, component) in &scene.get(*id)?.components {
                        table.insert(name, Item::Table(header(component, 0)?));
                    }
                    table
                }
            };
            // A component is right under what's above it, as people write them.
            for (_, component) in table.iter_mut() {
                if let Some(added) = component.as_table_mut().filter(|c| c.decor().prefix().is_none()) {
                    added.decor_mut().set_prefix("");
                }
            }
            written.push(table);
        }
        // Tables are written by their places in the file. One added goes
        // right before the next that has one (or else after the last).
        let mut next = None;
        for table in written.iter_mut().rev() {
            match table.position() {
                Some(at) => next = Some(at),
                None => table.set_position(next),
            }
        }
        // In place of those that were: at the end, its key would come after
        // the file's other tables.
        match written.is_empty() {
            true => _ = document.remove("entity"),
            false => document["entity"] = Item::ArrayOfTables(written.into_iter().collect()),
        }
    }
    for part in old.keys().chain(scene.parts.keys().filter(|part| !old.contains_key(*part))) {
        let only = |table: &Table| table.get(part).map(|value| (part.clone(), value.clone())).into_iter().collect::<Table>();
        sync(document.as_table_mut(), &only(&old), &only(&scene.parts), part_depth(part))?;
    }
    let written = document.to_string();
    // `toml_edit` writes `\n` whatever it read, and git gives Windows CRLF.
    Ok(match text.contains("\r\n") {
        true => written.replace("\r\n", "\n").replace('\n', "\r\n"),
        false => written,
    })
}

/// How far down a scene's own table `part` has headers: `[[track]]`,
/// `[behaviours.open.nodes]`, `[generators.rock.outputs.material]`.
fn part_depth(part: &str) -> usize {
    match part {
        "behaviours" => 3,
        "generators" => 4,
        _ => 2,
    }
}

/// `part` of a scene, alone, as a file has it.
pub fn part_text(part: &str, value: &Value) -> String {
    let mut document = DocumentMut::new();
    match new_item(value, part_depth(part)) {
        Ok(item) => _ = document.insert(part, item),
        Err(_) => return Table::from_iter([(part.to_owned(), value.clone())]).to_string(),
    }
    document.to_string()
}

/// Make `table`, which says `old`, say `new`. Tables added down to `depth`
/// get headers (`[entity.Transform]`), those below are written inline.
fn sync(table: &mut dyn TableLike, old: &Table, new: &Table, depth: usize) -> Result<(), String> {
    for key in old.keys().filter(|key| !new.contains_key(*key)) {
        table.remove(key);
    }
    for (key, value) in new {
        match (old.get(key), table.get_mut(key)) {
            (Some(was), _) if was == value => {}
            (Some(was), Some(item)) => sync_item(item, was, value, depth)?,
            _ => {
                table.insert(key, new_item(value, depth)?);
            }
        }
    }
    Ok(())
}

fn sync_item(item: &mut Item, old: &Value, new: &Value, depth: usize) -> Result<(), String> {
    match (old, new) {
        (Value::Table(old), Value::Table(new)) if item.is_table_like() => {
            if let Some(table) = item.as_table_like_mut() {
                return sync(table, old, new, depth.saturating_sub(1));
            }
        }
        (Value::Array(old), Value::Array(new)) => match item {
            Item::ArrayOfTables(tables) if !new.is_empty() && new.iter().all(Value::is_table) => {
                let was: Vec<toml_edit::Table> = std::mem::take(tables).into_iter().collect();
                for (from, value) in align(old, new) {
                    let Value::Table(value) = value else { continue };
                    let table = match from.and_then(|i| Some((was.get(i)?.clone(), old.get(i)?.as_table()?))) {
                        Some((mut table, old)) => {
                            sync(&mut table, old, value, 0)?;
                            table
                        }
                        None => header(value, 0)?,
                    };
                    tables.push(table);
                }
                return Ok(());
            }
            Item::Value(toml_edit::Value::Array(array)) => return sync_array(array, old, new),
            _ => {}
        },
        _ => {}
    }
    // Another value altogether: the space and comment beside it stay.
    let mut written = new_item(new, depth)?;
    if let (Some(was), Some(now)) = (item.as_value(), written.as_value_mut()) {
        *now.decor_mut() = was.decor().clone();
    }
    *item = written;
    Ok(())
}

fn sync_array(array: &mut Array, old: &[Value], new: &[Value]) -> Result<(), String> {
    let was: Vec<toml_edit::Value> = array.iter().cloned().collect();
    array.clear();
    for (from, value) in align(old, new) {
        let written = match from.and_then(|i| Some((was.get(i)?.clone(), old.get(i)?))) {
            Some((kept, old)) if old == value => kept,
            Some((kept, old)) => {
                let mut item = Item::Value(kept);
                sync_item(&mut item, old, value, 0)?;
                item.into_value().map_err(|_| "a list holds values".to_owned())?
            }
            // An item more is laid out as those there are (a line each, say).
            None => {
                let mut written = edit_value(value)?;
                match was.last() {
                    Some(last) if was.len() > 1 => *written.decor_mut() = last.decor().clone(),
                    _ if !array.is_empty() => written.decor_mut().set_prefix(" "),
                    _ => {}
                }
                written
            }
        };
        array.push_formatted(written);
    }
    Ok(())
}

/// Which of `old`'s each of `new`'s was: those alike at both ends, and
/// between them, in turn.
fn align<'a>(old: &[Value], new: &'a [Value]) -> Vec<(Option<usize>, &'a Value)> {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let place = |i: usize| match i {
        i if i >= new.len() - end => Some(i + old.len() - new.len()),
        // As many between as there were: each changed. Else items came or
        // went: one there was is itself, wherever.
        i if i < start || old.len() == new.len() => Some(i),
        i => (start..old.len() - end).find(|&o| old[o] == new[i]),
    };
    new.iter().enumerate().map(|(i, value)| (place(i), value)).collect()
}

fn new_item(value: &Value, depth: usize) -> Result<Item, String> {
    Ok(match value {
        Value::Table(table) if depth > 0 => Item::Table(header(table, depth - 1)?),
        Value::Array(items) if depth > 1 && !items.is_empty() && items.iter().all(Value::is_table) => {
            let mut tables = ArrayOfTables::new();
            for table in items.iter().filter_map(Value::as_table) {
                let mut table = header(table, 0)?;
                table.decor_mut().set_prefix("\n");
                tables.push(table);
            }
            Item::ArrayOfTables(tables)
        }
        value => Item::Value(edit_value(value)?),
    })
}

/// `table` under a header of its own; its tables too, down to `depth`.
fn header(table: &Table, depth: usize) -> Result<toml_edit::Table, String> {
    let mut written = toml_edit::Table::new();
    for (key, value) in table {
        written.insert(key, new_item(value, depth)?);
    }
    // Holding only tables, it needs no header.
    written.set_implicit(!table.is_empty() && depth > 0 && table.values().all(Value::is_table));
    Ok(written)
}

/// `value` as `toml_edit` has it, inline.
fn edit_value(value: &Value) -> Result<toml_edit::Value, String> {
    Ok(match value {
        Value::String(text) => text.as_str().into(),
        Value::Integer(n) => (*n).into(),
        Value::Float(x) => (*x).into(),
        Value::Boolean(on) => (*on).into(),
        Value::Datetime(at) => at.to_string().parse().map_err(|err: toml_edit::TomlError| err.to_string())?,
        Value::Array(items) => {
            let mut array = Array::new();
            for item in items {
                array.push(edit_value(item)?);
            }
            array.into()
        }
        Value::Table(table) => {
            let mut inline = toml_edit::InlineTable::new();
            for (key, value) in table {
                inline.insert(key, edit_value(value)?);
            }
            inline.into()
        }
    })
}
