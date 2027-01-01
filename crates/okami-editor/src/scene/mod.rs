//! The scene being edited, as data (docs/design/scene-session.md): what its
//! file would say, apart from what the world shows of it (an animated
//! `Transform` is where the playhead put it).
//!
//! - [`SceneModel`]: the entities as written ([`Authored`]) and the rest of
//!   the file (its tracks, machines, behaviours, generators).
//! - [`Change`]: everything an edit can do. [`SceneModel::apply`] does a
//!   list of them, all or none, and gives what undoes them: changes too.
//! - [`SceneDiff`]: what differs between two states of it; what the world
//!   and VS Code are brought up to date by.
//! - [`EditHistory`]: those, step by step, for undo and redo.
//! - [`animations`], [`machines`]: what an edit of those makes of the
//!   scene's own tables.
//! - [`tools`]: what the gizmo and the other tools did, as changes.
//! - [`points`]: what's placed on a terrain.
//! - [`csg`]: pieces of CSG objects moved between them.
//! - [`wire`]: as the messages to and from VS Code have it.
//! - [`file`]: read from a file, and written back into it with its
//!   comments and layout kept.

mod animations;
pub mod csg;
pub mod file;
mod history;
mod machines;
mod model;
pub mod points;
pub mod tools;
pub mod wire;

pub use history::EditHistory;
pub use model::{Authored, Change, NewEntity, SceneDiff, SceneId, SceneModel, unique_name};

use toml::{Table, Value};

/// A length, angle or factor as a person would write it: to four places,
/// whole numbers without any.
fn number(x: f32) -> Value {
    let x = (f64::from(x) * 1e4).round() / 1e4;
    if x.fract() == 0.0 && x.abs() < 1e9 { Value::Integer(x as i64) } else { Value::Float(x) }
}

/// `table`'s text at `key`.
fn text_of<'a>(table: &'a Value, key: &str) -> Option<&'a str> {
    table.get(key).and_then(Value::as_str)
}

/// The scene's `[[part]]` tables; none yet: an empty list.
fn list_mut<'a>(parts: &'a mut Table, part: &str) -> Result<&'a mut Vec<Value>, String> {
    let list = parts.entry(part).or_insert_with(|| Value::Array(Vec::new()));
    list.as_array_mut().ok_or_else(|| format!("`{part}` isn't [[{part}]] tables"))
}

fn set_or_remove(table: &mut Table, key: &str, value: Option<Value>) {
    match value {
        Some(value) => _ = table.insert(key.into(), value),
        None => _ = table.remove(key),
    }
}

/// A name for something new.
fn good_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.trim() != name { Err("a name can't be empty, or start or end with a space".into()) } else { Ok(()) }
}
