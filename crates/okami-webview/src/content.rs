//! The content browser: a project's `content/` folder as tiles with
//! previews, and a property inspector for the TOML settings that control
//! how each file is compiled.
//!
//! The webview can't read files, so the extension does (`contentPanel.js`)
//! and sends them here; edits go back as TOML text to write. Messages,
//! JSON both ways:
//!
//! ```text
//! extension → view   content { project, dirs, files: [{path, size, mtime, text?}] }   (text: .toml files only)
//!                    thumbnails { items: { <path>: { file, kind } } }   (the built folder's @thumbnails/index.json)
//!                    schema { schema }  ·  schema_error { message }  ·  status { message }
//!                    bytes { path, mtime, data?: base64, error? }                     (answers `read`)
//!                    imported { paths }  (a drop was copied in: the new top-level paths)
//!                    op_error { message }  ·  navigate { folder, select? }
//!                    tree_new_folder { parent, name }  ·  tree_rename { path, name }  ·  tree_delete { path }
//!                    (the Projects view's folder menu, done here so they can be undone)
//! view → extension   read { path }  ·  create_folder { path }  ·  open { path }  ·  reveal { path }
//!                    open_part { file, kind, name }   (open the scene, and the tab editing
//!                        its animation, machine or behaviour `name` on it)
//!                    inspect_material { path }   (open the inspector on a .gen.toml, a
//!                                                 .scene.toml or a .function.toml; `file#gen.out`:
//!                                                 that output)
//!                    import_dialog { target, folders }  ·  build  ·  describe
//!                    picked   (a tile or the background was clicked: the Properties view
//!                              follows this browser, if it's open)
//!                    show_properties   (*Properties…* in a menu: follow it and open the view)
//!                    write { path, text }  ·  delete { path }   (settings files; delete is permanent)
//!                    trash { paths, stash }  ·  stash { paths, stash }  ·  restore { paths, stash }
//!                    rename { pairs: [[from, to], ...] }        (see `history`)
//! page JS → extension  import { target, uris? | files? }   (drag and drop: media/main.js)
//! ```
//!
//! Undo/redo ([`crate::history`]) here covers new folders, drops, renames
//! and deletes; settings edits are undone in the Properties view, which
//! keeps its own history ([`crate::properties`]). Delete sends things to the OS trash, after
//! a copy into the panel's stash so undo can bring them back. Drops are
//! handled by the page's JavaScript (eframe's own drop handling can't read
//! folders): it asks [`ContentBrowser::drop_target`] where the pointer is,
//! reads the files and sends them to the extension, whose `imported`
//! answer is recorded here.
//!
//! **Scenes only** ([`ContentBrowser::scenes`], the app `"scenes"`: VS
//! Code's Scenes view): the same browser showing every scene of the
//! content folder (`.scene.toml`; prefabs, `.prefab.toml`, left out),
//! whatever folder it's in, as one list of tiles named by their stems: no folders, no importing, no going inside (a double-click
//! opens the scene); renaming and deleting as anywhere.
//!
//! **Thumbnails** (okami-preview's `okami-thumbnails`, drawn after each
//! build into the output folder): a tile without a preview of its own
//! (anything but pictures and fonts) shows its asset's, read as
//! `@thumbnails/<file>` (the extension reads those from the output
//! folder); a library's, its first output's.
//!
//! **Inside a scene or library** ([`crate::inside`]): the open folder
//! in the corner of its tile, while the pointer's on it (or *Go Inside* in its menu) goes in; double-clicking
//! it opens it in VS Code, as any file. Inside: its generators' outputs,
//! then a scene's animations, state machines and behaviours, then the
//! other assets it names, as tiles (what it has none of isn't shown); the breadcrumb (or Up) comes back out.
//! Double-clicking an output opens the inspector on it; an animation,
//! machine or behaviour, the scene and the tab that edits it, on it
//! (`open_part`); a named file is opened (a scene or library has the arrow
//! too).
//!
//! Settings are layered as the build layers them (`okami_content::plan`):
//! the importer's defaults, then the folder files (`textures.toml`) from
//! the top folder down, then the file's own (`a.png.toml`). The inspector
//! edits one layer: the selected file's own, or, with nothing selected, the
//! current folder's. Properties are read-only until their modify toggle
//! is on, and "modified" means "in this layer's TOML": turning it on writes
//! the key (creating the file if needed), turning it off removes it (and
//! the file, once no settings are left). Edits are written after a short
//! pause (so dragging a slider doesn't write every frame), with
//! `toml_edit`, which keeps the file's comments and layout.

use std::collections::{BTreeMap, BTreeSet};

use egui::{Rect, RichText, Sense, Ui, vec2};
use okami_protocol::content::{ContentKind, ContentSchema, PropertyValue};
use okami_ui::{PropertyChange, icons};
use serde::{Deserialize, Serialize};

use crate::{
    assets,
    history::{FileRequest, HistoryRequest},
    settings_ui::icon_button,
    inspect::{InspectChange, InspectModel, Notice, PreviewRef, Row, Section},
    inside::{PartKind, part_path},
    preview::{Preview, Previews, has_preview},
};

/// How to drop things in: VS Code opens files dropped on a webview unless
/// Shift is held. Only in the Import button's tooltip (the owner found it
/// too big in the menus).
const DROP_HINT: &str = "To drag files in, hold Shift as you drop (otherwise VS Code opens them), \
or drop them on a folder under the content folder in the Projects view.";

/// How long edits wait for a pause before they're written.
const WRITE_DELAY: f64 = 0.4;

// ---- messages -----------------------------------------------------------------------

/// What the extension sends.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentMessage {
    /// The whole content folder (sent on open and whenever it changes).
    Content {
        project: String,
        /// Every folder, relative and `/` separated (not the top one, `""`).
        #[serde(default)]
        dirs: Vec<String>,
        files: Vec<FileInfo>,
    },
    /// The importers (from `okami-content-builder --describe`).
    Schema { schema: ContentSchema },
    SchemaError { message: String },
    /// Something to show while waiting (e.g. "compiling the builder").
    Status { message: String },
    /// A file's bytes, for its preview.
    Bytes {
        path: String,
        mtime: f64,
        #[serde(default)]
        data: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    /// Things dropped into the browser were copied in, as these paths
    /// (top level: a dropped folder is one path).
    Imported { paths: Vec<String> },
    /// The thumbnails drawn, by asset path (sent on open and when they're
    /// drawn again).
    Thumbnails {
        #[serde(default)]
        items: BTreeMap<String, Thumbnail>,
    },

    /// Write waiting settings edits now and answer `flushed` (before an
    /// undo, so it doesn't race them).
    Flush,
    /// A file operation failed.
    OpError { message: String },
    /// The Properties view changed a setting.
    InspectChange { change: InspectChange },
    /// Show this folder, and select this file in it (clicked in the
    /// Projects view); or go inside this scene or library (`inside`: its
    /// scene editor opened or brought forward).
    Navigate {
        folder: String,
        #[serde(default)]
        select: Option<String>,
        #[serde(default)]
        inside: Option<String>,
    },
    /// From the Projects view's folder menu, done here so it can be undone:
    /// make folder `name` in `parent`, rename `path` to `name`, or delete `path`.
    TreeNewFolder { parent: String, name: String },
    TreeRename { path: String, name: String },
    TreeDelete { path: String },
    #[serde(other)]
    Unknown,
}

/// An asset's thumbnail: its file in `@thumbnails/`, the asset's kind.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Thumbnail {
    pub file: String,
    pub kind: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct FileInfo {
    pub path: String,
    #[serde(default)]
    pub size: u64,
    /// Modification time (ms since the epoch): previews are redone when it changes.
    #[serde(default)]
    pub mtime: f64,
    /// The text of a `.toml` file.
    #[serde(default)]
    pub text: Option<String>,
}

/// What the view asks of the extension.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentRequest {
    Read { path: String },
    /// Make a folder (its parent exists).
    CreateFolder { path: String },
    /// The user picked something (clicked a tile, or the background for
    /// the folder's settings): the Properties view, if it's open, shows it.
    Picked,
    /// *Properties…* in a tile's or the background's menu: the extension
    /// opens the Properties view on what's selected.
    ShowProperties,
    /// Pick files (or, with `folders`, folders) with VS Code's dialog and
    /// copy them into `target`; answered by `imported`.
    ImportDialog { target: String, folders: bool },
    /// Open the file in VS Code.
    Open { path: String },
    /// Open scene `file` and the tab that edits its part `name` of `kind`
    /// (`animation`, `machine`, `behaviour`: Timeline, State Machines,
    /// Behaviours) on it.
    OpenPart { file: String, kind: String, name: String },
    /// Show it in VS Code's explorer.
    Reveal { path: String },
    /// Open the inspector on a `.gen.toml`, `.scene.toml` or
    /// `.function.toml` file ([`crate::material`]); `file#gen.out`: on that
    /// output.
    InspectMaterial { path: String },
    Build,
    /// Ask for the schema again.
    Describe,
}

// ---- paths and layers (pure) ---------------------------------------------------------

/// `a/b/c.png` → `a/b`; `c.png` → `""`.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A file's name as the content views show it: without its extensions
/// (`maze.scene.toml` → `maze`); a name starting with a dot kept whole.
pub fn display_name(name: &str) -> &str {
    match name.get(1..).and_then(|rest| rest.find('.')) {
        Some(dot) => &name[..dot + 1],
        None => name,
    }
}

/// An asset's path (or file name) as Properties shows it: without the
/// `.<kind>.toml` of okami's own files, whose kind is shown beside it
/// (`scenes/lib.gen.toml` → `scenes/lib`). Other files (`logo.png`) keep
/// their extension.
pub fn asset_name(path: &str) -> &str {
    let file = path.len() - file_name(path).len();
    let Some((stem, "toml")) = path.rsplit_once('.') else { return path };
    match stem.rfind('.') {
        Some(dot) if dot > file => &path[..dot],
        _ => path,
    }
}

/// A generator's output `name` as the views show it beside its `kind`:
/// `character.mesh`, a mesh, is `character`; `rock.albedo`, a texture, all
/// of it (`albedo` says more than its kind does).
pub fn output_name<'n>(name: &'n str, kind: &str) -> &'n str {
    match name.rsplit_once('.') {
        Some((generator, output)) if output == kind && !generator.is_empty() => generator,
        _ => name,
    }
}

/// Whether `path` may hold generators: a library ([`is_library`]) or a scene
/// ([`is_scene`]), any case (their textures, materials and meshes; the
/// inspector shows each output).
pub fn is_generator(path: &str) -> bool {
    is_library(path) || is_scene(path)
}

/// The kinds of asset a generator makes, as its file's name says them.
const GENERATED: [&str; 5] = ["material", "mesh", "texture", "brushes", "particles"];

/// What a generator file's name says it makes: `player.mesh.toml` a `mesh`
/// (`rock.gen.toml`, several kinds: `None`).
pub fn generated_kind(path: &str) -> Option<&'static str> {
    let name = file_name(path).to_ascii_lowercase();
    let (stem, kind) = name.strip_suffix(".toml")?.rsplit_once('.')?;
    GENERATED.into_iter().find(|k| *k == kind && !stem.is_empty())
}

/// Whether `path` is a file of generators and nothing else (okami-asset's
/// `GeneratorFile::LIBRARIES`).
pub fn is_library(path: &str) -> bool {
    let name = file_name(path).to_ascii_lowercase();
    generated_kind(path).is_some() || name.strip_suffix(".gen.toml").is_some_and(|stem| !stem.is_empty())
}

/// Whether `path` is a scene file: `.scene.toml` or `.prefab.toml` (a
/// scene meant to be placed in others), any case. (okami-asset's
/// `SCENE_EXTENSIONS`; this crate builds for WebAssembly without it.)
pub fn is_scene(path: &str) -> bool {
    let name = file_name(path).to_ascii_lowercase();
    name.ends_with(".scene.toml") || name.ends_with(".prefab.toml")
}

/// Whether `path` is a material function (`.function.toml`, any case).
pub fn is_function(path: &str) -> bool {
    file_name(path).to_ascii_lowercase().ends_with(".function.toml")
}

pub fn extension(path: &str) -> Option<&str> {
    file_name(path).rsplit_once('.').map(|(_, ext)| ext)
}

/// `dir` + `name`, `/` separated.
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

/// `a/b` → `["", "a", "a/b"]`.
pub fn folders_down_to(dir: &str) -> Vec<&str> {
    let mut out = vec![""];
    for (i, c) in dir.char_indices() {
        if c == '/' {
            out.push(&dir[..i]);
        }
    }
    if !dir.is_empty() {
        out.push(dir);
    }
    out
}

/// A TOML file's top-level values. Tables and arrays are skipped (not
/// edited here).
pub fn parse_values(text: &str) -> Result<BTreeMap<String, PropertyValue>, String> {
    let doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    Ok(doc
        .iter()
        .filter_map(|(key, item)| {
            let value = match item.as_value()? {
                toml_edit::Value::Boolean(b) => PropertyValue::Bool(*b.value()),
                toml_edit::Value::Integer(i) => PropertyValue::Int(*i.value()),
                toml_edit::Value::Float(f) => PropertyValue::Float(*f.value()),
                toml_edit::Value::String(s) => PropertyValue::Text(s.value().clone()),
                _ => return None,
            };
            Some((key.to_owned(), value))
        })
        .collect())
}

/// `text` with `change` applied, keeping its comments and layout. `None`:
/// no settings are left in it, so the file can go (comments alone don't
/// keep it: a settings file with nothing set is just clutter).
pub fn edit_toml(text: &str, change: &PropertyChange) -> Result<Option<String>, String> {
    let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    match change {
        PropertyChange::Set { name, value } => {
            let mut new = match value {
                PropertyValue::Bool(b) => toml_edit::Value::from(*b),
                PropertyValue::Int(i) => toml_edit::Value::from(*i),
                // Sliders give values like 47.38291; four decimals is plenty.
                PropertyValue::Float(f) => toml_edit::Value::from((f * 1e4).round() / 1e4),
                PropertyValue::Text(s) => toml_edit::Value::from(s.as_str()),
            };
            match doc.get_mut(name).and_then(|item| item.as_value_mut()) {
                Some(old) => {
                    // Keep the comment after it (`max_size = 512  # for phones`).
                    *new.decor_mut() = old.decor().clone();
                    *old = new;
                }
                None => doc[name.as_str()] = toml_edit::Item::Value(new),
            }
        }
        PropertyChange::Reset { name } => {
            // Comments above a key belong to it in toml_edit; keep them
            // (on the next key, or at the end) rather than lose what the
            // user wrote.
            let comment = doc
                .as_table()
                .key(name)
                .and_then(|key| key.leaf_decor().prefix())
                .and_then(|raw| raw.as_str())
                .filter(|prefix| prefix.contains('#'))
                .map(str::to_owned);
            let next = doc.iter().map(|(k, _)| k.to_owned()).skip_while(|k| k != name).nth(1);
            doc.remove(name);
            if let Some(comment) = comment {
                match next.as_deref().and_then(|next| doc.as_table_mut().key_mut(next)) {
                    Some(mut key) => {
                        let rest = key.leaf_decor().prefix().and_then(|raw| raw.as_str()).unwrap_or("").to_owned();
                        key.leaf_decor_mut().set_prefix(format!("{comment}{rest}"));
                    }
                    None => {
                        let rest = doc.trailing().as_str().unwrap_or("").to_owned();
                        doc.set_trailing(format!("{comment}{rest}"));
                    }
                }
            }
        }
    }
    Ok(if doc.as_table().is_empty() { None } else { Some(doc.to_string()) })
}

/// Characters no folder name may have on some system okami runs on
/// (Windows is the strictest), so a project stays portable.
const BAD_NAME_CHARS: &[char] = &['/', '\\', '<', '>', ':', '"', '|', '?', '*'];

/// The path of a new folder `name` in `parent`, or why it can't be made.
/// `taken`: whether a path is already used (compared without case: on
/// Windows and macOS `Icons` and `icons` are the same folder).
pub fn new_folder_path(parent: &str, name: &str, taken: impl Fn(&str) -> bool) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name.".into());
    }
    if name.starts_with('.') {
        return Err("Names starting with a dot are hidden: the build skips them.".into());
    }
    if let Some(c) = name.chars().find(|c| BAD_NAME_CHARS.contains(c) || c.is_control()) {
        return Err(format!("A name can't contain {c:?}."));
    }
    if name.ends_with('.') {
        return Err("A name can't end with a dot.".into());
    }
    let path = join(parent, name);
    if taken(&path) {
        return Err(format!("{name} already exists here."));
    }
    Ok(path)
}

/// One kind's settings for one layer: what it inherits and what it sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    /// Per property: the value from above, and which file it comes from.
    pub inherited: BTreeMap<String, (PropertyValue, String)>,
    /// What the edited layer sets; `Err`: its file can't be read.
    pub own: Result<BTreeMap<String, PropertyValue>, String>,
    /// Files above that can't be read (skipped).
    pub warnings: Vec<String>,
}

// ---- the browser ---------------------------------------------------------------------

/// A settings file's edit waiting to be written.
struct Pending {
    /// The new text (`None`: delete the file).
    text: Option<String>,
    /// When it last changed.
    at: f64,
    /// The text before this run of edits, for undo.
    before: Option<String>,
}

/// The content browser: see the [module docs](self).
pub struct ContentBrowser {
    state: State,
}

struct State {
    project: String,
    dirs: BTreeSet<String>,
    files: BTreeMap<String, FileInfo>,
    loaded: bool,
    schema: Option<ContentSchema>,
    schema_error: Option<String>,
    status: Option<String>,
    /// The folder shown.
    folder: String,
    /// The file whose settings are edited; `None`: a folder's (see
    /// `settings_of`).
    selected: Option<String>,
    /// With nothing selected, the folder whose settings are edited, if not
    /// the one shown: a folder tile's *Properties…*. Cleared by anything
    /// else that picks what Properties shows.
    settings_of: Option<String>,
    /// The scene or library gone into (its outputs and what it names
    /// shown instead of the folder).
    inside: Option<String>,
    /// The output or named asset selected inside.
    inside_selected: Option<String>,
    /// Asset path → its thumbnail.
    thumbnails: BTreeMap<String, Thumbnail>,
    previews: Previews,
    /// The inspector last sent to the Properties view (JSON), so it's only
    /// sent when it changes.
    inspected: String,
    /// TOML edits not written yet, by path.
    pending: BTreeMap<String, Pending>,
    /// A file or folder being renamed: (path, new name so far, focus).
    renaming: Option<(String, String, bool)>,
    /// Where things can be dropped, from the last frame: folder tiles first,
    /// then the assets pane (→ the current folder).
    drop_zones: Vec<(Rect, String)>,
    /// The file tiles as of the last frame: where a drag out can start.
    /// Each file tile: its rect, path and kind (`mesh`, `material`, `scene`, …).
    drag_sources: Vec<(Rect, String, String)>,
    /// This frame's tiles of a scene's animations, machines and behaviours
    /// (not dragged anywhere): where each is, by its part path.
    part_tiles: Vec<(Rect, String)>,
    /// Where a drag is (from the page), for highlighting the target.
    drag_hover: Option<egui::Pos2>,
    now: f64,
    tile: f32,
    filter: String,
    /// A folder being named: (parent, name so far, focus the box next frame).
    new_folder: Option<(String, String, bool)>,
    outgoing: Vec<String>,
    error: Option<String>,
    /// Every scene (not prefab), wherever it is, instead of a folder at a time
    /// ([`ContentBrowser::scenes`]).
    scenes_only: bool,
}

impl Default for ContentBrowser {
    fn default() -> Self {
        Self {
            state: State {
                project: String::new(),
                dirs: BTreeSet::new(),
                files: BTreeMap::new(),
                loaded: false,
                schema: None,
                schema_error: None,
                status: None,
                folder: String::new(),
                selected: None,
                settings_of: None,
                inside: None,
                inside_selected: None,
                thumbnails: BTreeMap::new(),
                previews: Previews::default(),
                inspected: String::new(),
                pending: BTreeMap::new(),
                renaming: None,
                drop_zones: Vec::new(),
                drag_sources: Vec::new(),
                part_tiles: Vec::new(),
                drag_hover: None,
                now: 0.0,
                tile: 112.0,
                filter: String::new(),
                new_folder: None,
                outgoing: Vec::new(),
                error: None,
                scenes_only: false,
            },
        }
    }
}

impl ContentBrowser {
    pub fn new() -> Self {
        Self::default()
    }

    /// The browser showing only scenes (`.scene.toml`, not prefabs), every
    /// one in the content folder whatever folder it's in (the Scenes view).
    pub fn scenes() -> Self {
        let mut browser = Self::default();
        browser.state.scenes_only = true;
        browser
    }

    /// Handle one message from the extension. Bad input is shown, never
    /// fatal.
    pub fn receive(&mut self, json: &str) {
        let s = &mut self.state;
        match serde_json::from_str::<ContentMessage>(json) {
            Ok(ContentMessage::Content { project, dirs, files }) => {
                s.project = project;
                s.dirs = dirs.into_iter().collect();
                s.files = files.into_iter().map(|f| (f.path.clone(), f)).collect();
                s.loaded = true;
                // Where we were may be gone.
                while !s.folder.is_empty() && !s.dirs.contains(&s.folder) {
                    s.folder = parent(&s.folder).to_owned();
                }
                if s.selected.as_ref().is_some_and(|p| !s.files.contains_key(p)) {
                    s.selected = None;
                }
                if s.settings_of.as_ref().is_some_and(|d| !s.dirs.contains(d)) {
                    s.settings_of = None;
                }
                if s.inside.as_ref().is_some_and(|p| !s.files.contains_key(p)) {
                    s.inside = None;
                }
            }
            Ok(ContentMessage::Thumbnails { items }) => s.thumbnails = items,
            Ok(ContentMessage::Schema { schema }) => {
                s.schema = Some(schema);
                s.schema_error = None;
                s.status = None;
            }
            Ok(ContentMessage::SchemaError { message }) => {
                s.schema_error = Some(message);
                s.status = None;
            }
            Ok(ContentMessage::Status { message }) => s.status = Some(message),
            Ok(ContentMessage::Bytes { path, mtime, data, error }) => s.previews.receive(path, mtime, data, error),
            Ok(ContentMessage::InspectChange { change }) => s.inspect_change(&change),
            // Recorded by the extension; the listing shows them.
            Ok(ContentMessage::Imported { .. }) => {}
            Ok(ContentMessage::Flush) => {
                s.flush(s.now, true);
                s.post(&Flushed::Flushed);
            }
            Ok(ContentMessage::OpError { message }) => s.error = Some(message),
            Ok(ContentMessage::Navigate { folder, select, inside }) => {
                // A folder made outside the browser may be newer than the
                // last listing; the next one confirms it.
                if !folder.is_empty() {
                    s.dirs.insert(folder.clone());
                }
                match inside {
                    Some(file) => s.go_inside(&file),
                    None => {
                        s.open_folder(&folder);
                        s.selected = select;
                    }
                }
            }
            Ok(ContentMessage::TreeNewFolder { parent, name }) => {
                s.start_new_folder(&parent);
                if let Some((_, typed, _)) = &mut s.new_folder {
                    *typed = name;
                }
                if let Err(err) = s.create_folder() {
                    s.new_folder = None;
                    s.error = Some(err);
                }
            }
            Ok(ContentMessage::TreeRename { path, name }) => {
                s.start_rename(&path);
                if let Some((_, typed, _)) = &mut s.renaming {
                    *typed = name;
                }
                if let Err(err) = s.rename() {
                    s.renaming = None;
                    s.error = Some(err);
                }
            }
            Ok(ContentMessage::TreeDelete { path }) => s.delete(&path),
            Ok(ContentMessage::Unknown) => {}
            Err(err) => s.error = Some(format!("couldn't read a message: {err}")),
        }
    }

    /// Messages for the extension since the last call.
    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.state.outgoing)
    }

    /// What the Properties view should show now.
    pub fn inspect_model(&self) -> InspectModel {
        self.state.inspect_model()
    }

    /// The folder shown.
    pub fn folder(&self) -> &str {
        &self.state.folder
    }

    /// Show `dir` (and edit its settings).
    pub fn open_folder(&mut self, dir: &str) {
        self.state.open_folder(dir);
    }

    /// Go into the scene or library `path`: its generators' outputs and
    /// what it names (as the arrow in the corner of its tile does).
    pub fn go_inside(&mut self, path: &str) {
        self.state.go_inside(path);
    }

    /// Edit `path`'s settings; `None`: the folder's.
    pub fn select(&mut self, path: Option<&str>) {
        self.state.selected = path.map(str::to_owned);
        self.state.settings_of = None;
    }

    /// Show folder `dir`'s settings in the Properties view, staying in the
    /// folder shown (a folder tile's *Properties…*).
    pub fn folder_properties(&mut self, dir: &str) {
        self.state.folder_properties(dir);
    }

    /// Undo the last file operation (if any): the browser's history.
    pub fn undo(&mut self) {
        self.state.undo();
    }

    pub fn redo(&mut self) {
        self.state.redo();
    }


    /// Delete a file (with its own settings file) or folder: to the OS
    /// trash, undoably.
    pub fn delete(&mut self, path: &str) {
        self.state.delete(path);
    }

    /// Start renaming `path` (a file or folder).
    pub fn start_rename(&mut self, path: &str) {
        self.state.start_rename(path);
    }

    /// Rename what's being renamed to `name`. The error says why not.
    pub fn rename(&mut self, name: &str) -> Result<(), String> {
        if let Some((_, typed, _)) = &mut self.state.renaming {
            *typed = name.to_owned();
        }
        self.state.rename()
    }

    /// The folder (relative to the content folder) something dropped at
    /// `pos` (in points from the canvas's top left) should go into: the
    /// folder under it, else the folder shown. `None`: not over the
    /// browser's drop areas.
    pub fn drop_target(&self, pos: egui::Pos2) -> Option<String> {
        drop_target(&self.state.drop_zones, pos)
    }

    /// Where things can be dropped (for the page, which asks between frames).
    /// The file tiles as last drawn: where a drag out of the browser (to
    /// an asset field in the Properties view) starts.
    pub fn drag_sources(&self) -> Vec<(Rect, String, String)> {
        self.state.drag_sources.clone()
    }

    pub fn drop_zones(&self) -> Vec<(Rect, String)> {
        self.state.drop_zones.clone()
    }

    /// A drag is over the page at `pos` (`None`: it left or dropped).
    pub fn set_drag_hover(&mut self, pos: Option<egui::Pos2>) {
        self.state.drag_hover = pos;
    }

    /// Start naming a new folder in `parent` (shown when it's the current
    /// folder).
    pub fn start_new_folder(&mut self, parent: &str) {
        self.state.start_new_folder(parent);
    }

    /// Make the folder being named, called `name`. The error says why not.
    pub fn create_folder(&mut self, name: &str) -> Result<(), String> {
        if let Some((_, typed, _)) = &mut self.state.new_folder {
            *typed = name.to_owned();
        }
        self.state.create_folder()
    }

    /// The settings of `kind` for `path` (a file) or, with `None`, for the
    /// current folder.
    pub fn resolve(&self, kind: &ContentKind, path: Option<&str>) -> Resolved {
        self.state.resolve(kind, path)
    }

    /// Apply an inspector change to `kind`'s settings of `path` (or the
    /// folder's); written after a pause ([`flush`](Self::flush)).
    pub fn change(&mut self, kind: &ContentKind, path: Option<&str>, change: &PropertyChange) {
        self.state.change(kind, path, change);
    }

    /// Write edits that have waited [`WRITE_DELAY`] (all of them with
    /// `force`).
    pub fn flush(&mut self, now: f64, force: bool) {
        self.state.flush(now, force);
    }

    /// The whole UI: toolbar, then the assets. (Settings are edited in
    /// VS Code's Properties view: see [`crate::inspect`].)
    pub fn ui(&mut self, ui: &mut Ui) {
        icons::install(ui.ctx());
        self.state.now = ui.input(|i| i.time);
        self.state.previews.decode_one(ui.ctx());
        self.state.flush(self.state.now, false);
        if !self.state.pending.is_empty() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(WRITE_DELAY));
        }
        self.state.drop_zones.clear();
        self.state.drag_sources.clear();
        self.state.part_tiles.clear();
        self.state.shortcuts(ui.ctx());

        // One line on top (the folder's path, then the tools), then the tiles.
        // The project's name is in the view's title.
        egui::CentralPanel::default().show(ui, |ui| assets(ui, &mut self.state));
        self.state.send_inspect_model();
    }
}

impl State {
    fn post(&mut self, request: &impl Serialize) {
        match serde_json::to_string(request) {
            Ok(json) => self.outgoing.push(json),
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    fn open_folder(&mut self, dir: &str) {
        self.folder = dir.to_owned();
        self.selected = None;
        self.settings_of = None;
        self.inside = None;
        // Naming a folder somewhere else: give up on it.
        if self.new_folder.as_ref().is_some_and(|(parent, _, _)| parent != dir) {
            self.new_folder = None;
        }
    }

    fn start_new_folder(&mut self, parent: &str) {
        self.open_folder(parent);
        self.new_folder = Some((parent.to_owned(), String::new(), true));
    }

    /// Whether `path` is used by a folder or file (without case).
    fn taken(&self, path: &str) -> bool {
        let path = path.to_lowercase();
        self.dirs.iter().chain(self.files.keys()).any(|p| p.to_lowercase() == path)
    }

    /// The path the folder being named would get, or why it can't.
    fn new_folder_check(&self) -> Result<String, String> {
        let Some((parent, name, _)) = &self.new_folder else { return Err("Not naming a folder.".into()) };
        new_folder_path(parent, name, |p| self.taken(p))
    }

    fn create_folder(&mut self) -> Result<(), String> {
        let path = self.new_folder_check()?;
        self.new_folder = None;
        // Shown now; the extension's listing confirms it.
        self.dirs.insert(path.clone());
        self.post(&ContentRequest::CreateFolder { path });
        Ok(())
    }

    /// A file's text, with edits not yet written.
    fn text(&self, path: &str) -> Option<&str> {
        match self.pending.get(path) {
            Some(pending) => pending.text.as_deref(),
            None => self.files.get(path).and_then(|f| f.text.as_deref()),
        }
    }

    fn exists(&self, path: &str) -> bool {
        match self.pending.get(path) {
            Some(pending) => pending.text.is_some(),
            None => self.files.contains_key(path),
        }
    }

    /// The folder whose settings are edited when no file is selected: a
    /// folder tile's (*Properties…*), else the one shown.
    fn settings_folder(&self) -> &str {
        self.settings_of.as_deref().filter(|_| self.selected.is_none()).unwrap_or(&self.folder)
    }

    /// Show folder `dir`'s settings, staying where we are.
    fn folder_properties(&mut self, dir: &str) {
        self.selected = None;
        self.settings_of = (dir != self.folder).then(|| dir.to_owned());
    }

    /// The file a layer is stored in: the file's own, or the folder's.
    fn layer_file(&self, kind: &ContentKind, path: Option<&str>) -> String {
        match path {
            Some(path) => format!("{path}.toml"),
            None => join(self.settings_folder(), &kind.config),
        }
    }

    fn resolve(&self, kind: &ContentKind, path: Option<&str>) -> Resolved {
        let mut inherited: BTreeMap<String, (PropertyValue, String)> =
            kind.properties.iter().map(|p| (p.name.clone(), (p.default.clone(), "default".to_owned()))).collect();
        let mut warnings = Vec::new();
        // Folder files above the edited layer: down to the file's folder,
        // or to (not including) the current folder.
        let (dir, include_last) = match path {
            Some(path) => (parent(path), true),
            None => (self.settings_folder(), false),
        };
        let mut folders = folders_down_to(dir);
        if !include_last {
            folders.pop();
        }
        for folder in folders {
            let file = join(folder, &kind.config);
            let Some(text) = self.text(&file) else { continue };
            match parse_values(text) {
                Ok(values) => {
                    for (key, value) in values {
                        if let Some(slot) = inherited.get_mut(&key) {
                            *slot = (value, file.clone());
                        }
                    }
                }
                Err(err) => warnings.push(format!("{file}: {err} (skipped)")),
            }
        }
        let own_file = self.layer_file(kind, path);
        let own = match self.text(&own_file) {
            Some(text) => parse_values(text).map_err(|err| format!("{own_file}: {err}")),
            None => Ok(BTreeMap::new()),
        };
        Resolved { inherited, own, warnings }
    }

    fn change(&mut self, kind: &ContentKind, path: Option<&str>, change: &PropertyChange) {
        let file = self.layer_file(kind, path);
        self.change_file(file, change);
    }

    /// Apply `change` to the settings file `file` (written after a pause).
    fn change_file(&mut self, file: String, change: &PropertyChange) {
        let text = self.text(&file).unwrap_or("").to_owned();
        match edit_toml(&text, change) {
            Ok(new) => {
                let before = match self.pending.remove(&file) {
                    Some(pending) => pending.before,
                    None => self.files.get(&file).and_then(|f| f.text.clone()),
                };
                let existed = self.files.contains_key(&file);
                if new.is_none() && !existed {
                    // Never written: nothing to delete.
                } else {
                    self.pending.insert(file, Pending { text: new, at: self.now, before });
                }
            }
            Err(err) => self.error = Some(format!("{file}: {err}")),
        }
    }

    fn flush(&mut self, now: f64, force: bool) {
        let due: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, pending)| force || now - pending.at >= WRITE_DELAY)
            .map(|(path, _)| path.clone())
            .collect();
        for path in due {
            let Some(Pending { text, before, .. }) = self.pending.remove(&path) else { continue };
            if text == before {
                // Changed and changed back (modify on, then off): nothing to do.
                continue;
            }
            self.send(FileRequest::Settings { path, before, after: text });
        }
    }

    /// Ask the extension for `request`, and show its effect now (the next
    /// listing confirms it).
    fn send(&mut self, request: FileRequest) {
        self.apply_locally(&request);
        self.post(&request);
    }

    fn apply_locally(&mut self, request: &FileRequest) {
        match request {
            FileRequest::Settings { path, after: Some(text), .. } => {
                let mtime = self.files.get(path).map_or(0.0, |f| f.mtime);
                let info = FileInfo { path: path.clone(), size: text.len() as u64, mtime, text: Some(text.clone()) };
                self.files.insert(path.clone(), info);
            }
            FileRequest::Settings { path, after: None, .. } => {
                self.files.remove(path);
            }
            FileRequest::Trash { paths } => {
                for path in paths {
                    self.forget(path);
                }
            }
            FileRequest::Rename { pairs } => {
                for (from, to) in pairs {
                    self.move_locally(from, to);
                }
            }
        }
    }

    /// Drop `path` and everything under it from the view.
    fn forget(&mut self, path: &str) {
        let inside = |p: &String| p == path || p.starts_with(&format!("{path}/"));
        self.files.retain(|p, _| !inside(p));
        self.dirs.retain(|p| !inside(p));
        self.previews.retain(|p| !inside(&p.to_owned()));
        if self.selected.as_ref().is_some_and(inside) {
            self.selected = None;
        }
        if self.settings_of.as_ref().is_some_and(inside) {
            self.settings_of = None;
        }
        if inside(&self.folder) {
            self.folder = parent(path).to_owned();
        }
    }

    /// Move `from` (and everything under it) to `to` in the view.
    fn move_locally(&mut self, from: &str, to: &str) {
        let moved = |p: &str| -> Option<String> {
            if p == from {
                Some(to.to_owned())
            } else {
                p.strip_prefix(&format!("{from}/")).map(|rest| format!("{to}/{rest}"))
            }
        };
        self.files = std::mem::take(&mut self.files)
            .into_iter()
            .map(|(p, mut f)| match moved(&p) {
                Some(new) => {
                    f.path = new.clone();
                    (new, f)
                }
                None => (p, f),
            })
            .collect();
        self.dirs = std::mem::take(&mut self.dirs).into_iter().map(|p| moved(&p).unwrap_or(p)).collect();
        self.previews.retain(|p| moved(p).is_none());
        if let Some(new) = self.selected.as_deref().and_then(moved) {
            self.selected = Some(new);
        }
        if let Some(new) = self.settings_of.as_deref().and_then(moved) {
            self.settings_of = Some(new);
        }
        if let Some(new) = moved(&self.folder) {
            self.folder = new;
        }
    }

    /// Undo/redo the shared history (the extension does it, after asking
    /// every browser to flush; this one flushes now anyway).
    fn undo(&mut self) {
        self.flush(self.now, true);
        self.post(&HistoryRequest::Undo);
    }

    fn redo(&mut self) {
        self.flush(self.now, true);
        self.post(&HistoryRequest::Redo);
    }

    /// What deleting `path` removes: a file takes its own settings file along.
    fn with_settings(&self, path: &str) -> Vec<String> {
        let mut paths = vec![path.to_owned()];
        let own = format!("{path}.toml");
        if self.files.contains_key(path) && self.exists(&own) {
            paths.push(own);
        }
        paths
    }

    fn delete(&mut self, path: &str) {
        if path.is_empty() {
            return; // the content folder itself
        }
        self.flush(self.now, true);
        let paths = self.with_settings(path);
        self.send(FileRequest::Trash { paths });
    }

    fn start_rename(&mut self, path: &str) {
        if !path.is_empty() {
            self.renaming = Some((path.to_owned(), file_name(path).to_owned(), true));
        }
    }

    /// The pairs renaming would do, or why it can't.
    fn rename_check(&self) -> Result<Vec<(String, String)>, String> {
        let Some((path, name, _)) = &self.renaming else { return Err("Not renaming.".into()) };
        if name.trim() == file_name(path) {
            return Ok(Vec::new());
        }
        let own = format!("{path}.toml");
        let has_own = self.files.contains_key(path.as_str()) && self.exists(&own);
        // Taken, unless by itself (a change of case only).
        let taken = |p: &str| !p.eq_ignore_ascii_case(path) && self.taken(p);
        let to = new_folder_path(parent(path), name, taken)?;
        let mut pairs = vec![(path.clone(), to.clone())];
        if has_own {
            let to_own = format!("{to}.toml");
            if self.taken(&to_own) && !to_own.eq_ignore_ascii_case(&own) {
                return Err(format!("{} already exists here.", file_name(&to_own)));
            }
            pairs.push((own, to_own));
        }
        Ok(pairs)
    }

    fn rename(&mut self) -> Result<(), String> {
        let pairs = self.rename_check()?;
        self.renaming = None;
        if pairs.is_empty() {
            return Ok(());
        }
        self.flush(self.now, true);
        self.send(FileRequest::Rename { pairs });
        Ok(())
    }

    /// Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z or Ctrl+Y, Delete, F2: not while
    /// typing (text boxes have their own undo). Inside a scene or library
    /// Delete and F2 do nothing: what's shown there are its outputs and
    /// the assets it names, not files, and the file still selected is the
    /// scene itself (it went to the trash once).
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (undo, redo, delete, rename) = ctx.input(|i| {
            let z = i.modifiers.command && i.key_pressed(egui::Key::Z);
            (
                z && !i.modifiers.shift,
                (z && i.modifiers.shift) || (i.modifiers.ctrl && i.key_pressed(egui::Key::Y)),
                i.key_pressed(egui::Key::Delete) || (i.modifiers.command && i.key_pressed(egui::Key::Backspace)),
                i.key_pressed(egui::Key::F2),
            )
        });
        if undo {
            self.undo();
        } else if redo {
            self.redo();
        } else if let Some(selected) = self.selected.clone()
            && self.inside.is_none()
        {
            if delete {
                self.delete(&selected);
            } else if rename {
                self.start_rename(&selected);
            }
        }
    }

    /// The preview of `path`, asking for its bytes the first time (and
    /// when the file changed).
    fn preview(&mut self, path: &str) -> Option<&Preview> {
        let mtime = self.files.get(path).map_or(0.0, |f| f.mtime);
        if self.previews.request(path, mtime) {
            self.post(&ContentRequest::Read { path: path.to_owned() });
        }
        self.previews.get(path)
    }

    /// The thumbnail of asset `path` (a file, or `file#gen.out`), if one
    /// was drawn: its own, else (a library) its first output's.
    fn thumbnail(&mut self, path: &str) -> Option<Preview> {
        let file = match self.thumbnails.get(path) {
            Some(item) => item.file.clone(),
            None => {
                let prefix = format!("{path}#");
                self.thumbnails.range(prefix.clone()..).next().filter(|(p, _)| p.starts_with(&prefix))?.1.file.clone()
            }
        };
        let path = format!("@thumbnails/{file}");
        // Named by what it's drawn from: never changes, asked for once
        // (whatever mtime the answer has).
        if self.previews.get(&path).is_none() && self.previews.request(&path, 0.0) {
            self.post(&ContentRequest::Read { path: path.clone() });
        }
        self.previews.get(&path).cloned()
    }

    /// Whether library `path` makes more than one asset, as far as its
    /// thumbnails tell: then its path alone names none of them.
    fn makes_several(&self, path: &str) -> bool {
        let prefix = format!("{path}#");
        self.thumbnails.range(prefix.clone()..).take_while(|(p, _)| p.starts_with(&prefix)).nth(1).is_some()
    }

    /// Go into `path` (a scene or library).
    fn go_inside(&mut self, path: &str) {
        self.folder = parent(path).to_owned();
        self.selected = Some(path.to_owned());
        self.settings_of = None;
        self.inside = Some(path.to_owned());
        self.inside_selected = None;
    }

    /// Settings files are shown on their files' tiles, not as tiles.
    fn is_settings_file(&self, path: &str) -> bool {
        let Some(stem) = path.strip_suffix(".toml") else { return false };
        self.files.contains_key(stem) || self.schema.as_ref().is_some_and(|s| s.kind_for_config(file_name(path)).is_some())
    }

    fn kind_of(&self, path: &str) -> Option<&ContentKind> {
        self.schema.as_ref()?.kind_for_file(file_name(path))
    }

    /// What's in `dir`: its folders, then its files (settings files left
    /// out), filtered.
    fn entries(&self, dir: &str) -> (Vec<String>, Vec<String>) {
        if self.scenes_only {
            let filter = self.filter.to_lowercase();
            let files = (self.files.keys())
                .filter(|f| f.ends_with(".scene.toml") && (filter.is_empty() || f.to_lowercase().contains(&filter)))
                .cloned()
                .collect();
            return (Vec::new(), files);
        }
        assets::entries(&self.dirs, &self.files, dir, &self.filter, |f| !self.is_settings_file(f))
    }
}

/// The line on top: the folder's path at the left, the filter in the middle,
/// and at the right what's going on, +, the tiles' size and Build.
fn toolbar(ui: &mut Ui, s: &mut State) {
    let line = ui.available_rect_before_wrap().x_range();
    ui.horizontal(|ui| {
        let inside = s.inside.clone();
        if s.scenes_only && inside.is_none() {
            ui.label(RichText::new("Scenes").strong()).on_hover_text("every scene in the content folder (prefabs left out)");
        } else if let Some(folder) = assets::breadcrumb(ui, &s.folder.clone(), inside.is_some()) {
            s.open_folder(&folder);
        }
        if let Some(file) = &inside {
            ui.weak("›");
            ui.label(RichText::new(display_name(file_name(file))).strong())
                .on_hover_text(format!("Inside {file}: its generators' outputs and what it names"));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (blue, on_blue) = okami_ui::accent(ui.visuals());
            let build = ui.add(egui::Button::new(RichText::new("Build").color(on_blue)).fill(blue));
            if build.on_hover_text("Compile what changed (okami-content-builder)").clicked() {
                s.flush(s.now, true);
                s.post(&ContentRequest::Build);
            }
            let size = icon_button(ui, icons::by_name("settings").unwrap_or(icons::FILE_MEDIA), None).on_hover_text("How big the files are shown");
            egui::Popup::menu(&size).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label("Size");
                    ui.add(egui::Slider::new(&mut s.tile, 64.0..=192.0).show_value(false));
                    ui.add_space(8.0);
                });
            });
            if !s.scenes_only {
                ui.add_enabled_ui(s.loaded, |ui| add_menu(ui, s));
            }
            // State, small: an error (click to dismiss), work going on.
            if let Some(err) = s.error.clone()
                && icon_button(ui, icons::WARNING, Some(ui.visuals().error_fg_color))
                    .on_hover_text(format!("Error: {err}\n(click to dismiss)"))
                    .clicked()
            {
                s.error = None;
            }
            if let Some(status) = &s.status {
                ui.spinner().on_hover_text(format!("Working: {status}"));
            } else if !s.pending.is_empty() {
                ui.spinner().on_hover_text("Saving settings…");
            }
            // In the middle of the line, if what's at its sides leaves it there.
            let free = ui.available_rect_before_wrap().x_range().shrink(4.0);
            let width = free.span().clamp(40.0, FILTER);
            let left = (line.center() - width / 2.0).min(free.max - width).max(free.min);
            let place = Rect::from_min_size(egui::pos2(left, ui.max_rect().top()), vec2(width, ui.max_rect().height()));
            let search = RichText::new(icons::by_name("search").unwrap_or(icons::GO_TO_FILE)).weak();
            ui.put(place, egui::TextEdit::singleline(&mut s.filter).prefix(search).hint_text("Filter").desired_width(width));
        });
    });
}

/// How wide the filter is, where there's room.
const FILTER: f32 = 220.0;

/// The +: a new folder, or files from elsewhere.
fn add_menu(ui: &mut Ui, s: &mut State) {
    let add = icon_button(ui, icons::ADD, None).on_hover_text("A new folder, or import files");
    egui::Popup::menu(&add).show(|ui| {
        if ui.button(format!("{} New Folder", icons::NEW_FOLDER)).clicked() {
            let here = s.folder.clone();
            s.start_new_folder(&here);
        }
        ui.separator();
        // VS Code opens files dropped on a webview unless Shift is held,
        // so importing has a button (and the Projects view takes drops).
        for (label, folders) in [("Import Files…", false), ("Import Folders…", true)] {
            let label = format!("{} {label}", icons::IMPORT);
            if ui.button(label).on_hover_text(format!("Copy them in here.\n{DROP_HINT}")).clicked() {
                s.post(&ContentRequest::ImportDialog { target: s.folder.clone(), folders });
            }
        }
    });
}

fn assets(ui: &mut Ui, s: &mut State) {
    toolbar(ui, s);
    if s.new_folder.as_ref().is_some_and(|(parent, _, _)| *parent == s.folder) {
        new_folder_row(ui, s);
    }
    if s.renaming.is_some() {
        rename_row(ui, s);
    }
    ui.separator();

    if !s.loaded {
        ui.weak("Reading content/…");
        return;
    }
    if let Some(file) = s.inside.clone() {
        inside_view(ui, s, &file);
        return;
    }
    let (dirs, files) = s.entries(&s.folder.clone());
    // Dropping anywhere on the pane (not on a folder) puts things here.
    let pane = ui.available_rect_before_wrap();
    let folder_zone = (pane, s.folder.clone());
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        // Clicking the background (not a tile) edits the folder's settings.
        let background = ui.interact(ui.max_rect(), ui.scope_id().with("background"), Sense::click());
        if background.clicked() {
            s.selected = None;
            s.settings_of = None;
            s.post(&ContentRequest::Picked);
        }
        background.context_menu(|ui| {
            if !s.scenes_only && ui.button(format!("{} New Folder", icons::NEW_FOLDER)).clicked() {
                let here = s.folder.clone();
                s.start_new_folder(&here);
            }
            if ui.button("Properties…").on_hover_text("this folder's import settings").clicked() {
                s.selected = None;
                s.settings_of = None;
                s.post(&ContentRequest::Picked);
                s.post(&ContentRequest::ShowProperties);
            }
        });
        if dirs.is_empty() && files.is_empty() {
            if s.filter.is_empty() && s.scenes_only {
                ui.weak("No scenes in the content folder.");
            } else if s.filter.is_empty() {
                ui.weak("This folder is empty.");
            } else {
                ui.weak("Nothing matches the filter.");
            }
        }
        if !dirs.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                for dir in &dirs {
                    let response = assets::folder_row(ui, dir, s.drag_hover);
                    s.drop_zones.push((response.rect, dir.clone()));
                    if response.clicked() {
                        s.open_folder(dir);
                        s.post(&ContentRequest::Picked);
                    }
                    response.context_menu(|ui| {
                        if ui.button("Open").clicked() {
                            s.open_folder(dir);
                        }
                        item_menu(ui, s, dir);
                        ui.separator();
                        if ui.button("Properties…").on_hover_text("its import settings, for everything in it").clicked() {
                            s.folder_properties(dir);
                            s.post(&ContentRequest::Picked);
                            s.post(&ContentRequest::ShowProperties);
                        }
                    });
                }
            });
            ui.add_space(6.0);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for file in &files {
                let response = tile(ui, s, file);
                // The Scenes view lists scenes to open: no going inside.
                if !s.scenes_only && inside_button(ui, &response, file) {
                    s.go_inside(file);
                    s.post(&ContentRequest::Picked);
                } else if response.double_clicked() {
                    s.post(&ContentRequest::Open { path: file.clone() });
                } else if response.clicked() {
                    s.selected = Some(file.clone());
                    s.settings_of = None;
                    s.post(&ContentRequest::Picked);
                }
                response.context_menu(|ui| {
                    if is_generator(file)
                        && !s.scenes_only
                        && ui.button("Go Inside").on_hover_text("its generators' outputs and what it names").clicked()
                    {
                        s.go_inside(file);
                    }
                    if ui.button("Open").clicked() {
                        s.post(&ContentRequest::Open { path: file.clone() });
                    }
                    if ui.button("Reveal in Explorer").clicked() {
                        s.post(&ContentRequest::Reveal { path: file.clone() });
                    }
                    if is_generator(file) && ui.button("Inspect Generators").clicked() {
                        s.post(&ContentRequest::InspectMaterial { path: file.clone() });
                    }
                    if is_function(file) && ui.button("Inspect Function").clicked() {
                        s.post(&ContentRequest::InspectMaterial { path: file.clone() });
                    }
                    let own = format!("{file}.toml");
                    if s.exists(&own) && ui.button(format!("Open {}", file_name(&own))).clicked() {
                        s.post(&ContentRequest::Open { path: own });
                    }
                    item_menu(ui, s, file);
                    ui.separator();
                    if ui.button("Properties…").on_hover_text("its import settings").clicked() {
                        s.selected = Some(file.clone());
                        s.settings_of = None;
                        s.post(&ContentRequest::Picked);
                        s.post(&ContentRequest::ShowProperties);
                    }
                });
            }
        });
    });
    // A drop here (not on a folder tile): outline the pane.
    if s.drag_hover.is_some_and(|p| pane.contains(p) && drop_target(&s.drop_zones, p).is_none()) {
        let accent = okami_ui::accent(ui.visuals()).0;
        ui.painter().rect_stroke(pane.shrink(2.0), 6.0, egui::Stroke::new(2.0, accent), egui::StrokeKind::Inside);
    }
    // Last: folder tiles win over the pane.
    s.drop_zones.push(folder_zone);
}

/// Inside the scene or library `file` ([`crate::inside`]): its
/// generators' outputs, then the other assets it names, as tiles with
/// their thumbnails. Double-click: an output (or another file's) opens the
/// inspector on it; a named file opens (a scene's or library's corner button
/// goes inside it).
fn inside_view(ui: &mut Ui, s: &mut State, file: &str) {
    let Some(text) = s.text(file).map(str::to_owned) else {
        ui.weak("Reading it…");
        return;
    };
    let found = match crate::inside::inside(&text, |p| s.files.contains_key(p)) {
        Ok(found) => found,
        Err(err) => {
            ui.colored_label(ui.visuals().error_fg_color, format!("{} doesn't read as TOML: {err}", file_name(file)));
            return;
        }
    };
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let parts = if is_scene(file) { PartKind::ALL.to_vec() } else { Vec::new() };
        if found.outputs.is_empty() && found.references.is_empty() && parts.iter().all(|kind| found.parts(*kind).is_empty()) {
            ui.weak("Nothing in it makes or names an asset yet.");
        }
        if !found.outputs.is_empty() {
            heading(ui, "Generators", "What its generators make: double-click one to inspect it");
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for (part, kind) in &found.outputs {
                let path = format!("{file}#{part}");
                let response = inside_tile(ui, s, &path, kind.clone());
                if response.double_clicked() {
                    s.post(&ContentRequest::InspectMaterial { path: path.clone() });
                } else if response.clicked() {
                    s.inside_selected = Some(path.clone());
                }
                response.context_menu(|ui| {
                    if ui.button("Inspect").clicked() {
                        s.post(&ContentRequest::InspectMaterial { path: path.clone() });
                    }
                });
            }
        });
        for kind in parts {
            parts_section(ui, s, file, kind, found.parts(kind));
        }
        if !found.references.is_empty() {
            heading(ui, "Uses", "Other assets it names: files of the content folder, other files' outputs");
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for reference in &found.references {
                let (target, part) = okami_split(reference);
                let kind = match part {
                    // Without a thumbnail, as it's named (`tile.material`).
                    Some(part) => s.thumbnails.get(reference).map_or_else(
                        || {
                            let last = part.rsplit('.').next().unwrap_or_default();
                            let is_kind = GENERATED.contains(&last);
                            if is_kind { last } else { "output" }.to_owned()
                        },
                        |t| t.kind.clone(),
                    ),
                    None => match generated_kind(target) {
                        Some(kind) => kind.to_owned(),
                        None => s.kind_of(target).map_or_else(String::new, |k| k.kind.clone()),
                    },
                };
                let response = inside_tile(ui, s, reference, kind);
                let open = |s: &mut State| match part {
                    Some(_) => s.post(&ContentRequest::InspectMaterial { path: reference.clone() }),
                    None => s.post(&ContentRequest::Open { path: target.to_owned() }),
                };
                if part.is_none() && inside_button(ui, &response, target) {
                    s.go_inside(target);
                } else if response.double_clicked() {
                    open(s);
                } else if response.clicked() {
                    s.inside_selected = Some(reference.clone());
                }
                response.context_menu(|ui| {
                    if ui.button(if part.is_some() { "Inspect" } else { "Open" }).clicked() {
                        open(s);
                    }
                    if ui.button("Show in Its Folder").clicked() {
                        s.open_folder(parent(target));
                        s.selected = Some(target.to_owned());
                    }
                });
            }
        });
    });
}

/// A section's heading inside a scene or library.
fn heading(ui: &mut Ui, title: &str, about: &str) {
    ui.add_space(8.0);
    ui.strong(title).on_hover_text(about);
    ui.add_space(2.0);
}

/// A scene's animations, state machines or behaviours (`names`, of
/// `kind`; none: nothing), as rows: double-click (or *Open in …*) opens the scene and the
/// tab that edits it, on it.
fn parts_section(ui: &mut Ui, s: &mut State, file: &str, kind: PartKind, names: &[String]) {
    if names.is_empty() {
        return;
    }
    let title = match kind {
        PartKind::Animation => "Animations",
        PartKind::Machine => "State Machines",
        PartKind::Behaviour => "Behaviours",
    };
    heading(ui, title, &format!("Its {}s: double-click one to open it in the {} tab", kind.word(), kind.tab()));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        // As wide as a tile (at least enough for a name), only a row high: they have no picture.
        let width = s.tile.max(150.0);
        for name in names {
            let path = part_path(file, kind, name);
            let selected = s.inside_selected.as_deref() == Some(path.as_str());
            let response = assets::part_row(ui, &path, kind, name, selected, width);
            s.part_tiles.push((response.rect, path.clone()));
            let open = ContentRequest::OpenPart { file: file.to_owned(), kind: kind.key().to_owned(), name: name.clone() };
            if response.double_clicked() {
                s.post(&open);
            } else if response.clicked() {
                s.inside_selected = Some(path.clone());
            }
            response.context_menu(|ui| {
                if ui.button(format!("Open in {}", kind.tab())).clicked() {
                    s.post(&open);
                }
            });
        }
    });
}

/// `file#part` → (`file`, `part`); a plain path → (it, `None`).
fn okami_split(path: &str) -> (&str, Option<&str>) {
    match path.split_once('#') {
        Some((file, part)) => (file, Some(part)),
        None => (path, None),
    }
}

/// The open folder in the corner of a scene's or library's tile (`is_generator`):
/// whether it was clicked, to go inside (double-clicking the tile opens the
/// file instead).
fn inside_button(ui: &mut Ui, tile: &egui::Response, file: &str) -> bool {
    if !is_generator(file) {
        return false;
    }
    // An open folder: there are things in it, as in a folder.
    assets::corner_button(ui, tile.rect, file, icons::FOLDER_OPENED, "Look inside: what it holds and the assets it uses").clicked()
}

/// A tile inside a scene or library: an output (`file#gen.out`, named by
/// its part) or a file, with its thumbnail (or its own preview), a drag
/// source like any file (an asset field takes an output's path too).
fn inside_tile(ui: &mut Ui, s: &mut State, path: &str, kind: String) -> egui::Response {
    let (_, part) = okami_split(path);
    // By its name alone, as everywhere here: the kind is the icon beside it, the
    // whole path its tooltip.
    let label = part.map_or_else(|| display_name(file_name(path)), |part| output_name(part, &kind)).to_owned();
    let look = assets::TileLook {
        side: s.tile,
        kind,
        selected: s.inside_selected.as_deref() == Some(path),
        label: Some(label),
        ..assets::TileLook::default()
    };
    let preview = if part.is_none() && has_preview(path) { s.preview(path).cloned() } else { s.thumbnail(path) };
    let kind = look.kind.clone();
    let response = assets::tile(ui, path, &look, preview.as_ref());
    s.drag_sources.push((response.rect, path.to_owned(), kind));
    response
}

/// Rename and Delete, for a file's or folder's context menu.
fn item_menu(ui: &mut Ui, s: &mut State, path: &str) {
    ui.separator();
    if ui.button(format!("{} Rename…", icons::RENAME)).on_hover_text("F2").clicked() {
        s.start_rename(path);
    }
    let delete = ui.button(format!("{} Delete", icons::TRASH));
    if delete.on_hover_text("Move to the trash (Delete; Ctrl+Z brings it back)").clicked() {
        s.delete(path);
    }
}

/// Renaming: a name box, Rename and Cancel. Enter renames, Escape cancels.
fn rename_row(ui: &mut Ui, s: &mut State) {
    let check = s.rename_check();
    let Some((path, name, focus)) = &mut s.renaming else { return };
    let mut rename = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.label(format!("{} Rename {} to", icons::RENAME, file_name(path)));
        let edit = ui.add(egui::TextEdit::singleline(name).desired_width(200.0));
        if std::mem::take(focus) {
            edit.request_focus();
            // Select the name without its extension, as file managers do.
            let stem = name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len());
            let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(stem));
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit.id) {
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(), edit.id);
            }
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
        rename = ui.add_enabled(check.is_ok(), egui::Button::new("Rename")).clicked() || (enter && check.is_ok());
        cancel |= ui.button("Cancel").clicked();
        if let Err(why) = &check {
            ui.colored_label(ui.visuals().warn_fg_color, why);
        }
    });
    if rename {
        if let Err(err) = s.rename() {
            s.error = Some(err);
        }
    } else if cancel {
        s.renaming = None;
    }
}

/// The folder for a drop at `pos`: the first zone containing it (folder
/// tiles come before the pane).
pub fn drop_target(zones: &[(Rect, String)], pos: egui::Pos2) -> Option<String> {
    zones.iter().find(|(rect, _)| rect.contains(pos)).map(|(_, dir)| dir.clone())
}

/// Naming a new folder: a name box, Create and Cancel. Enter creates,
/// Escape cancels.
fn new_folder_row(ui: &mut Ui, s: &mut State) {
    let check = s.new_folder_check();
    let Some((_, name, focus)) = &mut s.new_folder else { return };
    let mut create = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.label(icons::NEW_FOLDER.to_string());
        let edit = ui.add(egui::TextEdit::singleline(name).hint_text("Folder name").desired_width(200.0));
        if std::mem::take(focus) {
            edit.request_focus();
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
        create = ui.add_enabled(check.is_ok(), egui::Button::new("Create")).clicked() || (enter && check.is_ok());
        cancel |= ui.button("Cancel").clicked();
        if let Err(why) = &check
            && !name.trim().is_empty()
        {
            ui.colored_label(ui.visuals().warn_fg_color, why);
        }
    });
    if create {
        if let Err(err) = s.create_folder() {
            s.error = Some(err);
        }
    } else if cancel {
        s.new_folder = None;
    }
}

/// One file ([`assets::tile`]): its preview asked for, selected, the dot for
/// its own settings. Recorded as a drag source (a drag out to the Properties
/// view sets an asset field).
fn tile(ui: &mut Ui, s: &mut State, path: &str) -> egui::Response {
    let kind = match generated_kind(path) {
        Some(kind) => kind.to_owned(),
        None => s.kind_of(path).map_or_else(String::new, |k| k.kind.clone()),
    };
    let look = assets::TileLook {
        side: s.tile,
        kind: kind.clone(),
        selected: s.selected.as_deref() == Some(path),
        has_settings: s.exists(&format!("{path}.toml")),
        // Without extensions: the icon beside it tells kinds apart.
        label: Some(display_name(file_name(path)).to_owned()),
    };
    let preview = if has_preview(path) { s.preview(path).cloned() } else { s.thumbnail(path) };
    let response = assets::tile(ui, path, &look, preview.as_ref());
    // (A file of several isn't an asset to set a field to.)
    let kind = if is_library(path) && s.makes_several(path) { "generator".to_owned() } else { kind };
    s.drag_sources.push((response.rect, path.to_owned(), kind));
    response
}

impl State {
    /// The Properties view's content: the selected file's settings, or
    /// (nothing selected) the folder's, a section per kind.
    fn inspect_model(&self) -> InspectModel {
        let folder = self.settings_folder();
        let folder_title = if folder.is_empty() { "content".to_owned() } else { format!("content/{folder}") };
        let Some(schema) = &self.schema else {
            let notice = match (&self.schema_error, &self.status) {
                (Some(err), _) => Notice { text: format!("Couldn't read the importers' settings:\n{err}"), error: true, busy: false },
                (None, Some(status)) => Notice { text: status.clone(), error: false, busy: true },
                (None, None) => Notice { text: "Waiting for the importers' settings…".into(), error: false, busy: true },
            };
            return InspectModel { title: folder_title, notice: Some(notice), ..Default::default() };
        };
        let Some(path) = &self.selected else {
            let sections = schema
                .kinds
                .iter()
                .map(|kind| self.section(kind, None, Some(okami_ui::humanize(&kind.kind))))
                .collect();
            return InspectModel { title: folder_title, sections, ..Default::default() };
        };

        let mut facts = Vec::new();
        let kind = schema.kind_for_file(file_name(path));
        if let Some(kind) = kind {
            facts.push(kind.kind.clone());
        }
        let file = self.files.get(path);
        if let Some(file) = file {
            facts.push(size_text(file.size));
        }
        if let Some(Preview::Image { size, .. }) = self.previews.get(path) {
            facts.push(format!("{}×{}", size[0], size[1]));
        }
        let preview = has_preview(path).then(|| PreviewRef { path: path.clone(), mtime: file.map_or(0.0, |f| f.mtime) });
        let mut model = InspectModel { title: file_name(path).to_owned(), open: Some(path.clone()), facts, preview, ..Default::default() };
        match kind {
            Some(kind) => model.sections.push(self.section(kind, Some(path), None)),
            None => {
                let ext = extension(path).unwrap_or("");
                model.notice = Some(Notice {
                    text: format!("No importer handles .{ext} files: the build leaves this file alone."),
                    error: false,
                    busy: false,
                });
            }
        }
        model
    }

    /// One kind's settings of `path` (or the folder shown).
    fn section(&self, kind: &ContentKind, path: Option<&str>, heading: Option<String>) -> Section {
        let file = self.layer_file(kind, path);
        let resolved = self.resolve(kind, path);
        let mut section = Section {
            kind: kind.kind.clone(),
            heading,
            target: path.map(str::to_owned),
            file: file.clone(),
            warnings: resolved.warnings,
            error: None,
            rows: Vec::new(),
            unknown: Vec::new(),
        };
        match resolved.own {
            Ok(own) => {
                section.rows = kind
                    .properties
                    .iter()
                    .map(|schema| {
                        let (inherited, from) = resolved
                            .inherited
                            .get(&schema.name)
                            .cloned()
                            .unwrap_or((schema.default.clone(), "default".into()));
                        Row { schema: schema.clone(), inherited, inherited_from: from, own: own.get(&schema.name).cloned() }
                    })
                    .collect();
                section.unknown =
                    own.keys().filter(|k| !kind.properties.iter().any(|p| &p.name == *k)).cloned().collect();
            }
            // Don't edit a file we can't read: writing would lose it.
            Err(err) => section.error = Some(format!("Can't read {err}")),
        }
        section
    }

    /// Send the Properties view's content if it changed.
    fn send_inspect_model(&mut self) {
        let model = self.inspect_model();
        let Ok(json) = serde_json::to_string(&model) else { return };
        if json != self.inspected {
            self.inspected = json;
            self.post(&InspectMessage::Inspect { model });
        }
    }

    /// A change made in the Properties view.
    /// It names the settings file it's for, so it applies there whatever
    /// is shown now (an undo in the Properties view may come later). The
    /// file's owner must still exist: a file's asset, or a folder.
    fn inspect_change(&mut self, change: &InspectChange) {
        let Some(kind) = self.schema.as_ref().and_then(|s| s.kinds.iter().find(|k| k.kind == change.kind)) else {
            return;
        };
        let file = &change.file;
        let owner_exists = if file_name(file) == kind.config {
            let dir = parent(file);
            dir.is_empty() || self.dirs.contains(dir)
        } else {
            file.strip_suffix(".toml").is_some_and(|asset| self.files.contains_key(asset))
        };
        if !owner_exists {
            self.error = Some(format!("Can't change {file}: what it configures isn't there any more."));
            return;
        }
        self.change_file(file.clone(), &change.property_change());
    }
}

/// Answers `flush`.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Flushed {
    Flushed,
}

/// The content browser's message to the Properties view (via the extension).
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum InspectMessage {
    Inspect { model: InspectModel },
}

fn size_text(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.1} KB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use okami_protocol::content::{PropertyEditor, PropertySchema};

    use super::*;

    fn texture_kind() -> ContentKind {
        let prop =
            |name: &str, default, editor| PropertySchema { name: name.into(), label: None, doc: String::new(), default, editor };
        ContentKind {
            kind: "texture".into(),
            config: "textures.toml".into(),
            extensions: vec!["png".into()],
            output: "ktx2".into(),
            properties: vec![
                prop("mips", PropertyValue::Bool(true), PropertyEditor::Bool),
                prop("max_size", PropertyValue::Int(0), PropertyEditor::Int { min: Some(0), max: Some(16384) }),
            ],
        }
    }

    fn browser() -> ContentBrowser {
        let mut b = ContentBrowser::new();
        let schema = ContentSchema { kinds: vec![texture_kind()] };
        b.receive(&serde_json::json!({ "type": "schema", "schema": schema }).to_string());
        b.receive(
            &serde_json::json!({
                "type": "content", "project": "demo", "dirs": ["ui", "ui/icons"],
                "files": [
                    { "path": "textures.toml", "text": "max_size = 2048\n" },
                    { "path": "ui/textures.toml", "text": "# small things\nmips = false\n" },
                    { "path": "ui/icons/play.png", "size": 10 },
                    { "path": "ui/icons/play.png.toml", "text": "max_size = 64  # tiny\n" },
                    { "path": "ui/logo.png", "size": 10 },
                    { "path": "README.md", "size": 3 },
                ]
            })
            .to_string(),
        );
        b
    }

    #[test]
    fn okamis_own_files_are_named_without_their_kind() {
        assert_eq!(asset_name("scenes/lib.gen.toml"), "scenes/lib");
        assert_eq!(asset_name("cube.mesh.toml"), "cube");
        assert_eq!(asset_name("a.b/rock.old.mesh.toml"), "a.b/rock.old");
        for whole in ["textures/logo.png", "a.b/textures.toml", "a/.mesh.toml", "maze", ""] {
            assert_eq!(asset_name(whole), whole);
        }
    }

    #[test]
    fn paths() {
        assert_eq!(folders_down_to("a/b"), ["", "a", "a/b"]);
        assert_eq!(folders_down_to(""), [""]);
        assert_eq!((parent("a/b.png"), parent("b.png")), ("a", ""));
        assert_eq!(join("", "x"), "x");
        assert_eq!(extension("a/b.c/d.PNG"), Some("PNG"));
        assert!(is_generator("scenes/Main.Gen.toml") && !is_generator("m/main.gen.toml.bak"));
        assert!(!is_generator("generators.toml"));
        assert_eq!(generated_kind("blocks/Player.Mesh.toml"), Some("mesh"));
        assert_eq!(generated_kind("tiles.brushes.toml"), Some("brushes"));
        assert_eq!(generated_kind("rock.gen.toml"), None);
        assert_eq!(generated_kind("mesh.toml"), None, "a folder's settings, if anything");
        assert!(is_generator("a.mesh.toml") && is_library("a.gen.toml") && !is_library("a.scene.toml"));
        assert!(is_generator("scenes/main.scene.toml"), "a scene holds generators too");
        assert!(is_function("functions/Rim.function.toml") && !is_function("functions.toml"));
    }

    #[test]
    fn layers_inherit_top_down() {
        let b = browser();
        let kind = texture_kind();
        // A file: defaults → textures.toml → ui/textures.toml, then its own.
        let r = b.resolve(&kind, Some("ui/icons/play.png"));
        assert_eq!(r.inherited["max_size"], (PropertyValue::Int(2048), "textures.toml".into()));
        assert_eq!(r.inherited["mips"], (PropertyValue::Bool(false), "ui/textures.toml".into()));
        assert_eq!(r.own.unwrap()["max_size"], PropertyValue::Int(64));
        // A folder edits its own file and inherits from above it.
        let mut b = b;
        b.open_folder("ui");
        let r = b.resolve(&kind, None);
        assert_eq!(r.inherited["mips"], (PropertyValue::Bool(true), "default".into()));
        assert_eq!(r.own.unwrap()["mips"], PropertyValue::Bool(false));
    }

    #[test]
    fn edits_keep_comments_and_wait_for_a_pause() {
        let mut b = browser();
        let kind = texture_kind();
        let set = |value| PropertyChange::Set { name: "max_size".into(), value: PropertyValue::Int(value) };
        b.change(&kind, Some("ui/icons/play.png"), &set(100));
        b.change(&kind, Some("ui/icons/play.png"), &set(128));
        b.flush(0.1, false);
        assert!(b.take_outgoing().is_empty(), "too soon");
        // The UI already shows the new value.
        assert_eq!(b.resolve(&kind, Some("ui/icons/play.png")).own.unwrap()["max_size"], PropertyValue::Int(128));
        b.flush(1.0, false);
        let out = b.take_outgoing();
        // One step for the run, with the text before it started.
        assert_eq!(
            out,
            [r##"{"type":"settings","path":"ui/icons/play.png.toml","before":"max_size = 64  # tiny\n","after":"max_size = 128  # tiny\n"}"##]
        );

        // A new file for a file without one.
        b.change(&kind, Some("ui/logo.png"), &PropertyChange::Set { name: "mips".into(), value: PropertyValue::Bool(false) });
        b.flush(0.0, true);
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"settings","path":"ui/logo.png.toml","before":null,"after":"mips = false\n"}"#]
        );

        // Turning off the last modified setting deletes the file, even
        // with a comment left in it.
        b.change(&kind, Some("ui/icons/play.png"), &PropertyChange::Reset { name: "max_size".into() });
        b.open_folder("ui");
        b.change(&kind, None, &PropertyChange::Reset { name: "mips".into() });
        b.flush(0.0, true);
        assert_eq!(
            b.take_outgoing(),
            [
                r##"{"type":"settings","path":"ui/icons/play.png.toml","before":"max_size = 128  # tiny\n","after":null}"##,
                r##"{"type":"settings","path":"ui/textures.toml","before":"# small things\nmips = false\n","after":null}"##,
            ]
        );

        // Modify on, then off before it was ever written: nothing to do.
        let p = okami_ui::Property {
            schema: &kind.properties[0],
            inherited: PropertyValue::Bool(true),
            inherited_from: "default".into(),
            own: None,
        };
        b.change(&kind, Some("ui/logo.png"), &okami_ui::modify(&p, true));
        b.change(&kind, Some("ui/logo.png"), &okami_ui::modify(&p, false));
        b.change(&kind, Some("README.md"), &okami_ui::modify(&p, true));
        b.change(&kind, Some("README.md"), &okami_ui::modify(&p, false));
        b.flush(0.0, true);
        // logo.png.toml was written above (mips = false); removing its only
        // key deletes it; README.md.toml never existed.
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"settings","path":"ui/logo.png.toml","before":"mips = false\n","after":null}"#]
        );
    }

    #[test]
    fn delete_rename_and_their_undo() {
        let mut b = browser();
        // A file goes with its settings file, to the trash.
        b.select(Some("ui/icons/play.png"));
        b.delete("ui/icons/play.png");
        assert_eq!(b.take_outgoing(), [r#"{"type":"trash","paths":["ui/icons/play.png","ui/icons/play.png.toml"]}"#]);
        assert!(!b.state.files.contains_key("ui/icons/play.png"));
        assert_eq!(b.state.selected, None);
        // Undo and redo are the extension's (the shared history).
        b.undo();
        b.redo();
        assert_eq!(b.take_outgoing(), [r#"{"type":"undo"}"#, r#"{"type":"redo"}"#]);

        // Renaming a file renames its settings file too; a folder moves
        // everything under it, and the view follows.
        let mut b = browser();
        b.start_rename("ui/icons/play.png");
        assert!(b.rename("logo.png").is_ok(), "another folder's logo.png doesn't clash");
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"rename","pairs":[["ui/icons/play.png","ui/icons/logo.png"],["ui/icons/play.png.toml","ui/icons/logo.png.toml"]]}"#]
        );
        b.start_rename("ui/icons/logo.png");
        assert!(b.rename("Logo.png").is_ok(), "a change of case is allowed");
        b.take_outgoing();
        b.open_folder("ui/icons");
        b.start_rename("ui");
        b.rename("art").unwrap();
        assert_eq!(b.folder(), "art/icons");
        assert!(b.state.files.contains_key("art/icons/Logo.png.toml"));
        b.start_rename("art/icons/Logo.png");
        assert!(b.rename("../x.png").is_err());
        b.take_outgoing();
        // The content folder itself can't go.
        b.delete("");
        assert!(b.take_outgoing().is_empty());
    }

    /// The extension keeps the history and asks before undoing: `flush`
    /// writes waiting edits and answers.
    #[test]
    fn shared_history() {
        let mut b = browser();
        let kind = texture_kind();
        b.change(&kind, Some("ui/logo.png"), &PropertyChange::Set { name: "mips".into(), value: PropertyValue::Bool(false) });
        b.receive(r#"{"type":"flush"}"#);
        let out = b.take_outgoing();
        assert!(out[0].starts_with(r#"{"type":"settings","path":"ui/logo.png.toml""#));
        assert_eq!(out[1], r#"{"type":"flushed"}"#);
        // New folders and drops are the extension's to record.
        b.start_new_folder("");
        b.create_folder("sprites").unwrap();
        assert_eq!(b.take_outgoing(), [r#"{"type":"create_folder","path":"sprites"}"#]);
        b.receive(r#"{"type":"op_error","message":"Couldn't undo: nope"}"#);
        assert_eq!(b.state.error.as_deref(), Some("Couldn't undo: nope"));
    }

    #[test]
    fn tree_operations() {
        let mut b = browser();
        b.receive(r#"{"type":"navigate","folder":"ui","select":"ui/logo.png"}"#);
        assert_eq!((b.folder(), b.state.selected.as_deref()), ("ui", Some("ui/logo.png")));
        b.receive(r#"{"type":"navigate","folder":"ui/icons"}"#);
        assert_eq!((b.folder(), b.state.selected.as_deref()), ("ui/icons", None));
        // A scene editor brought forward: inside its scene.
        b.receive(r#"{"type":"navigate","folder":"scenes","inside":"scenes/main.scene.toml"}"#);
        assert_eq!((b.folder(), b.state.inside.as_deref()), ("scenes", Some("scenes/main.scene.toml")));
        b.receive(r#"{"type":"navigate","folder":"ui/icons"}"#);
        assert_eq!((b.folder(), b.state.inside.as_deref()), ("ui/icons", None), "out again");
        // A file from the tree: renamed and deleted with its settings file.
        b.receive(r#"{"type":"tree_rename","path":"ui/icons/play.png","name":"go.png"}"#);
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"rename","pairs":[["ui/icons/play.png","ui/icons/go.png"],["ui/icons/play.png.toml","ui/icons/go.png.toml"]]}"#]
        );
        b.receive(r#"{"type":"tree_delete","path":"ui/icons/go.png"}"#);
        assert_eq!(
            b.take_outgoing(),
            [r#"{"type":"trash","paths":["ui/icons/go.png","ui/icons/go.png.toml"]}"#]
        );
        b.receive(r#"{"type":"tree_new_folder","parent":"ui","name":"sprites"}"#);
        assert_eq!(b.take_outgoing(), [r#"{"type":"create_folder","path":"ui/sprites"}"#]);
        b.receive(r#"{"type":"tree_rename","path":"ui/sprites","name":"art"}"#);
        assert_eq!(b.take_outgoing(), [r#"{"type":"rename","pairs":[["ui/sprites","ui/art"]]}"#]);
        b.receive(r#"{"type":"tree_delete","path":"ui/art"}"#);
        assert_eq!(b.take_outgoing(), [r#"{"type":"trash","paths":["ui/art"]}"#]);

        // A bad name is reported, not done.
        b.receive(r#"{"type":"tree_new_folder","parent":"ui","name":"icons"}"#);
        assert!(b.take_outgoing().is_empty());
        assert!(b.state.error.as_deref().unwrap().contains("already exists"));
    }

    /// What the Properties view gets, and its changes coming back.
    #[test]
    fn inspect_model_and_changes() {
        let mut b = browser();
        b.open_folder("ui");
        let model = b.inspect_model();
        assert_eq!(model.title, "content/ui");
        assert_eq!(model.sections.len(), 1, "a section per kind");
        let section = &model.sections[0];
        assert_eq!((section.target.as_deref(), section.file.as_str()), (None, "ui/textures.toml"));
        let mips = section.rows.iter().find(|r| r.schema.name == "mips").unwrap();
        assert_eq!(mips.own, Some(PropertyValue::Bool(false)));

        b.select(Some("ui/icons/play.png"));
        let model = b.inspect_model();
        assert_eq!(model.title, "play.png");
        assert_eq!(model.preview.as_ref().map(|p| p.path.as_str()), Some("ui/icons/play.png"));
        let size = model.sections[0].rows.iter().find(|r| r.schema.name == "max_size").unwrap();
        assert_eq!(size.own, Some(PropertyValue::Int(64)));

        let change = r#"{"type":"inspect_change","change":{"kind":"texture","file":"ui/icons/play.png.toml","name":"max_size","value":128}}"#;
        b.receive(change);
        b.flush(0.0, true);
        assert_eq!(
            b.take_outgoing(),
            [r##"{"type":"settings","path":"ui/icons/play.png.toml","before":"max_size = 64  # tiny\n","after":"max_size = 128  # tiny\n"}"##]
        );
        // A change for something that's gone is refused, not made.
        b.receive(r#"{"type":"inspect_change","change":{"kind":"texture","file":"ui/gone.png.toml","name":"mips","value":false}}"#);
        b.receive(r#"{"type":"inspect_change","change":{"kind":"texture","file":"nope/textures.toml","name":"mips","value":false}}"#);
        b.flush(0.0, true);
        assert!(b.take_outgoing().is_empty());
        assert!(b.state.error.as_deref().unwrap().contains("isn't there"));
        // A folder's change applies to that folder, whatever is shown.
        b.open_folder("");
        b.receive(r#"{"type":"inspect_change","change":{"kind":"texture","file":"ui/textures.toml","name":"mips","value":true}}"#);
        b.flush(0.0, true);
        assert_eq!(
            b.take_outgoing(),
            [r##"{"type":"settings","path":"ui/textures.toml","before":"# small things\nmips = false\n","after":"# small things\nmips = true\n"}"##]
        );
        // A folder tile's Properties…: its settings, staying where we are.
        b.folder_properties("ui");
        let model = b.inspect_model();
        assert_eq!(model.title, "content/ui");
        assert_eq!(model.sections[0].file, "ui/textures.toml");
        assert_eq!(b.state.folder, "", "still in the top folder");
        // Clicking a file, then the background: back to the folder shown.
        b.select(Some("ui/logo.png"));
        b.select(None);
        assert_eq!(b.inspect_model().title, "content");
        b.select(Some("README.md"));
        // A file no importer takes: a notice, no sections.
        b.select(Some("README.md"));
        let model = b.inspect_model();
        assert!(model.sections.is_empty() && model.notice.is_some());
        // Before the schema: waiting.
        assert!(ContentBrowser::new().inspect_model().notice.unwrap().busy);
    }

    #[test]
    fn drop_targets() {
        let zones = vec![
            (Rect::from_min_size(egui::pos2(10.0, 10.0), vec2(50.0, 50.0)), "ui/icons".to_owned()),
            (Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(500.0, 500.0)), "ui".to_owned()),
        ];
        assert_eq!(drop_target(&zones, egui::pos2(20.0, 20.0)).as_deref(), Some("ui/icons"));
        assert_eq!(drop_target(&zones, egui::pos2(200.0, 20.0)).as_deref(), Some("ui"));
        assert_eq!(drop_target(&zones, egui::pos2(900.0, 20.0)), None);
    }

    #[test]
    fn new_folders() {
        let taken = |p: &str| p.eq_ignore_ascii_case("ui/icons");
        assert_eq!(new_folder_path("ui", " sprites ", taken), Ok("ui/sprites".into()));
        assert_eq!(new_folder_path("", "ui2", taken), Ok("ui2".into()));
        for bad in ["", "  ", ".git", "a/b", "a\\b", "what?", "con:", "trailing.", "Icons"] {
            assert!(new_folder_path("ui", bad, taken).is_err(), "{bad:?}");
        }

        let mut b = browser();
        b.start_new_folder("ui");
        assert_eq!(b.folder(), "ui");
        assert!(b.create_folder("ICONS").is_err(), "taken, whatever the case");
        b.create_folder("sprites").unwrap();
        assert_eq!(b.take_outgoing(), [r#"{"type":"create_folder","path":"ui/sprites"}"#]);
        assert_eq!(b.state.entries("ui").0, ["ui/icons", "ui/sprites"]);
        // Going elsewhere drops a half-named folder.
        b.start_new_folder("ui");
        b.open_folder("");
        assert!(b.state.new_folder.is_none());
    }

    #[test]
    fn the_scenes_browser_lists_every_scene_wherever_it_is() {
        let mut b = ContentBrowser::scenes();
        let file = |path: &str| serde_json::json!({ "path": path, "size": 1, "mtime": 1.0 });
        b.receive(
            &serde_json::json!({ "type": "content", "project": "p", "dirs": ["scenes", "prefabs", "deep", "deep/er"], "files": [
                file("main.scene.toml"), file("scenes/level.scene.toml"), file("prefabs/door.prefab.toml"),
                file("deep/er/cave.scene.toml"), file("rock.png"), file("lib.gen.toml"), file("scenes/level.scene.toml.toml"),
            ] })
            .to_string(),
        );
        let (dirs, files) = b.state.entries("");
        assert!(dirs.is_empty());
        // Prefabs left out.
        assert_eq!(files, ["deep/er/cave.scene.toml", "main.scene.toml", "scenes/level.scene.toml"]);
        // The same in any folder; the filter matches the path.
        assert_eq!(b.state.entries("scenes").1.len(), 3);
        b.state.filter = "DEEP".into();
        assert_eq!(b.state.entries("").1, ["deep/er/cave.scene.toml"]);
        // The ordinary browser is unchanged.
        assert!(!ContentBrowser::new().state.scenes_only);
        assert_eq!(display_name("maze.scene.toml"), "maze");
        assert_eq!(display_name("wall.png"), "wall");
        assert_eq!(display_name(".hidden"), ".hidden");
        assert_eq!(display_name("README"), "README");
        // An output without its kind, if that's all its last part says.
        assert_eq!(output_name("character.mesh", "mesh"), "character");
        assert_eq!(output_name("rock.albedo", "texture"), "rock.albedo");
        assert_eq!(output_name("clay.skinned", "material"), "clay.skinned");
        assert_eq!(output_name("mesh.0.0", "mesh"), "mesh.0.0");
    }

    #[test]
    fn edit_toml_cases() {
        let set = |name: &str, value| PropertyChange::Set { name: name.into(), value };
        assert_eq!(edit_toml("", &set("x", PropertyValue::Float(47.382_91))).unwrap().unwrap(), "x = 47.3829\n");
        assert_eq!(edit_toml("x = 1\n", &PropertyChange::Reset { name: "x".into() }).unwrap(), None);
        assert!(edit_toml("x = ", &set("x", PropertyValue::Int(1))).is_err());
        // A comment above a removed key moves to the next key.
        let text = "a = 1\n# about b\nb = 2\nc = 3\n";
        assert_eq!(edit_toml(text, &PropertyChange::Reset { name: "b".into() }).unwrap().unwrap(), "a = 1\n# about b\nc = 3\n");
    }

    #[test]
    fn listing_hides_settings_files_and_filters() {
        let mut b = browser();
        let (dirs, files) = b.state.entries("");
        assert_eq!(dirs, ["ui"]);
        assert_eq!(files, ["README.md"]);
        let (_, files) = b.state.entries("ui/icons");
        assert_eq!(files, ["ui/icons/play.png"]);
        b.state.filter = "LOGO".into();
        assert_eq!(b.state.entries("ui").1, ["ui/logo.png"]);
    }

    #[test]
    fn previews_are_requested_once_and_decoded() {
        let mut b = browser();
        b.open_folder("ui/icons");
        let ctx = egui::Context::default();
        let frame = |b: &mut ContentBrowser| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| b.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut b);
        frame(&mut b);
        let reads: Vec<String> = b.take_outgoing().into_iter().filter(|m| m.contains(r#""read""#)).collect();
        assert_eq!(reads, [r#"{"type":"read","path":"ui/icons/play.png"}"#]);

        // A 4×2 PNG.
        let mut png = Vec::new();
        image::RgbaImage::new(4, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(&png);
        b.receive(&serde_json::json!({ "type": "bytes", "path": "ui/icons/play.png", "mtime": 0.0, "data": data }).to_string());
        frame(&mut b);
        assert!(matches!(*b.state.previews.get("ui/icons/play.png").unwrap(), Preview::Image { size: [4, 2], .. }));

        // Broken input is shown, not fatal: bad image, bad font, bad base64.
        b.receive(&serde_json::json!({ "type": "bytes", "path": "ui/logo.png", "mtime": 0.0, "data": "AAAA" }).to_string());
        b.receive(&serde_json::json!({ "type": "bytes", "path": "f.ttf", "mtime": 0.0, "data": "AAEAAAAA" }).to_string());
        b.receive(&serde_json::json!({ "type": "bytes", "path": "x.png", "mtime": 0.0, "data": "!" }).to_string());
        for _ in 0..3 {
            frame(&mut b);
        }
        assert!(matches!(*b.state.previews.get("ui/logo.png").unwrap(), Preview::Failed(_)));
        assert!(matches!(*b.state.previews.get("x.png").unwrap(), Preview::Failed(_)));
        b.receive("{");
        assert!(b.state.error.is_some());
    }

    /// The UI draws headless, before and after data, file and folder selected.
    #[test]
    fn draws() {
        let ctx = egui::Context::default();
        let mut b = ContentBrowser::new();
        let frame = |b: &mut ContentBrowser| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 700.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| b.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut b);
        let mut b = browser();
        frame(&mut b);
        b.select(Some("ui/icons/play.png"));
        frame(&mut b);
        b.select(Some("README.md"));
        frame(&mut b);
        b.start_new_folder("ui");
        frame(&mut b);
        b.start_rename("ui/logo.png");
        b.set_drag_hover(Some(egui::pos2(400.0, 200.0)));
        frame(&mut b);
        assert!(!b.drop_zones().is_empty(), "the pane and folder tiles are drop zones");
        b.open_folder("ui");
        frame(&mut b);
        assert!(b.take_outgoing().iter().any(|m| m.starts_with(r#"{"type":"inspect""#)));
    }

    /// A scene with generators, a library and a picture, and their
    /// thumbnails.
    fn with_scene() -> ContentBrowser {
        let mut b = ContentBrowser::new();
        let scene = "[[entity]]\n[entity.MeshDraw]\nmesh = \"#ball.mesh\"\nmaterial = \"lib.gen.toml#lit.material\"\n\
                     [generators.ball.outputs.mesh]\nvalue = { op = \"sphere\" }\n";
        let library = "[generators.lit.outputs.material]\nop = \"material\"\ndomain = \"mesh\"\n";
        b.receive(
            &serde_json::json!({ "type": "content", "project": "p", "dirs": ["scenes"], "files": [
                { "path": "scenes/main.scene.toml", "text": scene },
                { "path": "lib.gen.toml", "text": library },
                { "path": "a.png" },
            ]})
            .to_string(),
        );
        b.receive(
            &serde_json::json!({ "type": "thumbnails", "items": {
                "scenes/main.scene.toml": { "file": "s.png", "kind": "scene" },
                "scenes/main.scene.toml#ball.mesh": { "file": "m.png", "kind": "mesh" },
                "lib.gen.toml#lit.material": { "file": "l.png", "kind": "material" },
            }})
            .to_string(),
        );
        b
    }

    /// Dragged out, a file named by its kind is that asset, unless it
    /// makes several.
    #[test]
    fn a_generator_files_tile_drags_what_it_makes() {
        let mut b = ContentBrowser::new();
        let files = ["ball.mesh.toml", "rock.texture.toml"].map(|p| serde_json::json!({ "path": p }));
        b.receive(&serde_json::json!({ "type": "content", "project": "p", "dirs": [], "files": files }).to_string());
        b.receive(
            &serde_json::json!({ "type": "thumbnails", "items": {
                "ball.mesh.toml": { "file": "b.png", "kind": "mesh" },
                "ball.mesh.toml#ball.mesh": { "file": "b.png", "kind": "mesh" },
                "rock.texture.toml#rock.albedo": { "file": "a.png", "kind": "texture" },
                "rock.texture.toml#rock.normal": { "file": "n.png", "kind": "texture" },
            }})
            .to_string(),
        );
        let mut out = egui::Context::default().run_ui(egui::RawInput::default(), |ui| b.ui(ui));
        out.textures_delta.clear();
        let dragged: Vec<_> = b.drag_sources().into_iter().map(|(_, path, kind)| (path, kind)).collect();
        let want = [("ball.mesh.toml", "mesh"), ("rock.texture.toml", "generator")];
        assert_eq!(dragged, want.map(|(p, k)| (p.to_owned(), k.to_owned())));
        assert_eq!(reads(&mut b), ["@thumbnails/a.png", "@thumbnails/b.png"]);
    }

    fn reads(b: &mut ContentBrowser) -> Vec<String> {
        let mut reads: Vec<String> = b
            .take_outgoing()
            .into_iter()
            .filter_map(|m| serde_json::from_str::<serde_json::Value>(&m).ok())
            .filter(|m| m["type"] == "read")
            .map(|m| m["path"].as_str().unwrap().to_owned())
            .collect();
        reads.sort();
        reads
    }

    #[test]
    fn tiles_show_thumbnails_and_scenes_can_be_gone_into() {
        let ctx = egui::Context::default();
        let frame = |b: &mut ContentBrowser| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| b.ui(ui));
            out.textures_delta.clear();
        };
        let mut b = with_scene();
        frame(&mut b);
        // A picture is its own preview; a library shows its first output's.
        assert_eq!(reads(&mut b), ["@thumbnails/l.png", "a.png"]);
        b.open_folder("scenes");
        frame(&mut b);
        frame(&mut b);
        assert_eq!(reads(&mut b), ["@thumbnails/s.png"], "asked for once");
        // Answered with the file's own mtime: not asked for again.
        b.receive(&serde_json::json!({ "type": "bytes", "path": "@thumbnails/s.png", "mtime": 1234.0, "data": "AAAA" }).to_string());
        frame(&mut b);
        frame(&mut b);
        assert!(reads(&mut b).is_empty());

        // Inside: its output and what it names, each with its thumbnail.
        b.state.go_inside("scenes/main.scene.toml");
        frame(&mut b);
        assert_eq!(reads(&mut b), ["@thumbnails/m.png"], "the library's is asked for already");
        assert_eq!(b.state.inside.as_deref(), Some("scenes/main.scene.toml"));
        // Another folder (Back, the breadcrumb) comes out.
        b.open_folder("scenes");
        assert_eq!(b.state.inside, None);
        // Gone from the listing: out too.
        b.state.go_inside("scenes/main.scene.toml");
        b.receive(&serde_json::json!({ "type": "content", "project": "p", "dirs": ["scenes"], "files": [] }).to_string());
        assert_eq!(b.state.inside, None);
    }

    /// Delete, Cmd/Ctrl+Backspace and F2 inside a scene don't touch the
    /// scene (still the selected file); outside, Delete trashes it.
    #[test]
    fn delete_inside_a_scene_leaves_the_scene() {
        let ctx = egui::Context::default();
        let mut b = with_scene();
        let frame = |b: &mut ContentBrowser, key: egui::Key, modifiers: egui::Modifiers| {
            let press = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            let input = egui::RawInput { events: vec![press], ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| b.ui(ui));
            out.textures_delta.clear();
        };
        b.state.go_inside("scenes/main.scene.toml");
        b.take_outgoing();
        frame(&mut b, egui::Key::Delete, egui::Modifiers::NONE);
        frame(&mut b, egui::Key::Backspace, egui::Modifiers::COMMAND);
        frame(&mut b, egui::Key::F2, egui::Modifiers::NONE);
        let sent = b.take_outgoing();
        assert!(!sent.iter().any(|m| m.contains(r#""type":"trash""#)), "{sent:?}");
        assert!(b.state.files.contains_key("scenes/main.scene.toml"));
        assert_eq!(b.state.renaming, None);
        // Come out (the scene still selected): Delete trashes it.
        b.open_folder("scenes");
        b.select(Some("scenes/main.scene.toml"));
        frame(&mut b, egui::Key::Delete, egui::Modifiers::NONE);
        assert!(b.take_outgoing().iter().any(|m| m.contains(r#""type":"trash""#)));
    }

    /// A scene's tile: its corner button goes inside; double-clicking the
    /// tile opens it in VS Code (as any file).
    #[test]
    fn the_corner_goes_inside_double_click_opens() {
        let ctx = egui::Context::default();
        let mut b = ContentBrowser::new();
        b.receive(
            &serde_json::json!({ "type": "content", "project": "p", "dirs": [],
                "files": [{ "path": "main.scene.toml", "text": "[[entity]]\nname = \"a\"\n" }, { "path": "logo.png", "size": 3 }] })
            .to_string(),
        );
        let mut time = 0.0;
        let mut frame = |b: &mut ContentBrowser, events: Vec<egui::Event>| {
            time += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 700.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| b.ui(ui));
            out.textures_delta.clear();
        };
        let click = |at: egui::Pos2| {
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]]
        };
        let opened = |b: &mut ContentBrowser| -> Vec<String> {
            b.take_outgoing()
                .into_iter()
                .filter_map(|m| serde_json::from_str::<serde_json::Value>(&m).ok())
                .filter(|m| m["type"] == "open")
                .map(|m| m["path"].as_str().unwrap().to_owned())
                .collect()
        };
        frame(&mut b, vec![]);
        let tile = b.state.drag_sources.iter().find(|(_, p, _)| p == "main.scene.toml").map(|(r, _, _)| *r).unwrap();
        b.take_outgoing();

        // The open folder: bottom-right of the picture.
        let arrow = tile.right_bottom() - vec2(17.0, 45.0);
        for events in click(arrow) {
            frame(&mut b, events);
        }
        assert_eq!(b.state.inside.as_deref(), Some("main.scene.toml"), "the arrow goes inside");
        assert!(opened(&mut b).is_empty(), "and opens nothing");

        // Back out; double-click the tile (away from the arrow): opened, not gone into.
        b.open_folder("");
        frame(&mut b, vec![]);
        let middle = tile.center();
        let button = |pressed| egui::Event::PointerButton { pos: middle, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // A second on: the arrow's click and these would be a triple click.
        for _ in 0..60 {
            frame(&mut b, vec![]);
        }
        frame(&mut b, vec![egui::Event::PointerMoved(middle)]);
        frame(&mut b, vec![button(true), button(false)]);
        frame(&mut b, vec![button(true), button(false)]);
        assert_eq!(b.state.inside, None, "double-click doesn't go inside");
        assert_eq!(opened(&mut b), ["main.scene.toml"]);
    }

    /// Inside a scene: its animations, machines and behaviours as tiles;
    /// double-clicking one asks to open it in its tab.
    #[test]
    fn a_scenes_animations_machines_and_behaviours_open_in_their_tabs() {
        let ctx = egui::Context::default();
        let mut b = ContentBrowser::new();
        let text = "[[entity]]\nname = \"a\"\n[[animation]]\nname = \"spin\"\n[[machine]]\nname = \"show\"\n[behaviours.door.nodes]\n";
        b.receive(
            &serde_json::json!({ "type": "content", "project": "p", "dirs": [], "files": [{ "path": "main.scene.toml", "text": text }] })
                .to_string(),
        );
        b.state.go_inside("main.scene.toml");
        let mut time = 0.0;
        let mut frame = |b: &mut ContentBrowser, events: Vec<egui::Event>| {
            time += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 900.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| b.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut b, vec![]);
        let paths: Vec<&str> = b.state.part_tiles.iter().map(|(_, p)| p.as_str()).collect();
        assert_eq!(paths, ["main.scene.toml#animation:spin", "main.scene.toml#machine:show", "main.scene.toml#behaviour:door"]);
        let door = b.state.part_tiles[2].0.center();
        b.take_outgoing();
        let button = |pressed| egui::Event::PointerButton { pos: door, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut b, vec![egui::Event::PointerMoved(door)]);
        frame(&mut b, vec![button(true), button(false)]);
        frame(&mut b, vec![button(true), button(false)]);
        let asked: Vec<serde_json::Value> = b
            .take_outgoing()
            .into_iter()
            .filter_map(|m| serde_json::from_str::<serde_json::Value>(&m).ok())
            .filter(|m| m["type"] == "open_part")
            .collect();
        assert_eq!(asked, [serde_json::json!({ "type": "open_part", "file": "main.scene.toml", "kind": "behaviour", "name": "door" })]);
    }
}
