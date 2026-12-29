//! The scene being edited, as data (docs/design/scene-session.md): what its
//! file would say, apart from what the world shows of it (an animated
//! `Transform` is where the playhead put it).
//!
//! - [`SceneModel`]: the entities as written ([`Authored`]) and the rest of
//!   the file (its tracks, machines, behaviours, generators).
//! - [`Change`]: everything an edit can do. [`SceneModel::apply`] does a
//!   list of them, all or none, and gives what undoes them: changes too.
//! - [`EditHistory`]: those, step by step, for undo and redo.
//! - [`file`]: read from a file, and written back into it with its
//!   comments and layout kept.

pub mod file;
mod history;
mod model;

pub use history::EditHistory;
pub use model::{Applied, Authored, Change, NewEntity, SceneId, SceneModel};
