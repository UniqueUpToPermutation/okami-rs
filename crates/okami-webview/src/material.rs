//! The **inspector** (docs/design/materials.md §9,
//! docs/design/scene-generators.md): one output of a generator file (a
//! material, a texture or a mesh; its header picks which): the graph making
//! it, bindings, shader and errors, from an
//! [`okami_protocol::material::MaterialInspection`] the extension gets from
//! `okami-content-builder --inspect`. Read-only. It shows a function file
//! too (`function` set): its graph, inputs and outputs, and errors; no
//! shader, since a function compiles only inside a material.
//!
//! ```text
//! extension → view   inspection { inspection, text? }
//!                                                  (the material, again after each change;
//!                                                   `text`: the file's, to edit `[layout]`)
//!                    busy                          (inspecting it again)
//!                    error { message }             (inspecting failed: cargo's error)
//! view → extension   open { path }                 (inspect another material: a "shares
//!                                                   its shader" link was clicked)
//!                    open_file { path }            (show a material or function file
//!                                                   in the editor; content-relative)
//!                    open_source { file, line }    (show okami's own Rust or WGSL there)
//!                    (`open` takes a `.function.toml` too: "Inspect" on a
//!                    function's graph)
//!                    refresh                       (inspect it again now)
//!                    output { output }             (inspect and preview the generator
//!                                                   file's output `output` instead)
//!                    read { path }                 (a texture's bytes, for a parameter's
//!                                                   picture; answered by `bytes`)
//! extension → view   bytes { path, mtime, data?, error? }
//! view → extension   edit { path?, before, after } (the file's text, with `[layout]`
//!                                                   or `[comments]` changed: nodes were
//!                                                   moved, a comment written; made in the
//!                                                   editor's document only if it's still
//!                                                   `before`, not saved: Ctrl+S saves;
//!                                                   `path`: a function's file, content-
//!                                                   relative, instead of this one, its
//!                                                   text read first with `read`, which
//!                                                   gives a function file as edited)
//! extension → view   text { path?, text }          (a file's text changed, saved or not: an
//!                                                   edit, an undo; places and comments are
//!                                                   drawn from it)
//!                    unsaved { unsaved }           (whether a change made here is unsaved)
//! view → extension   log { message }               (a line for okami's output channel)
//! extension → view   undo, redo                    (Ctrl+Z, Ctrl+Shift+Z / Ctrl+Y: the
//!                                                   changes made here, taken back or made
//!                                                   again, as `edit`s)
//! view → extension   block { block? }              (the selected block's id in the
//!                                                   inspection's blocks, for the
//!                                                   Properties tab; none: nothing)
//! extension → view   select_block { block }        (go to that block: the Blocks tab)
//! extension → view   preview { event }             (from the preview's process: `starting`,
//!                                                   `loaded`, `frame`, `error`, `stopped`)
//! view → extension   preview { command }           (for it: a frame shown, the camera, what
//!                                                   to show, Bindings' `set { name, value }`,
//!                                                   `reset { name? }`)
//!                    preview_start                 (start it again)
//! ```
//!
//! **The preview** is a square pinned to the view's top-right corner,
//! resized by its bottom-left one ([`LivePreview::window`]), over every tab
//! (owner, 2026-12-28; from 2026-12-07 until then in the Properties tab):
//! the output drawn by the real renderer on a stand-in scene for its
//! domain, redrawn when the file (or a function) is saved, or the node
//! selected on the Graph tab (one of the file's own, or inside a function
//! opened from it). The extension runs its process for a generator's
//! output (not a function) while the inspector is open; its first
//! `starting` shows it, a button in the header hides it. The values of
//! Bindings' parameters can be changed here for the preview (not the file).
//!
//! **A particle effect** has no graph: two tabs of its own, *Parameters*
//! (its tracks under them) and *Particle function* (`effect.rs`).
//!
//! **The graph tab** is okami-ui's [`MaterialGraphView`] (on okami-ui's graph
//! canvas): every
//! pin with its type's icon and colour; every value's source a node of its
//! own (a constant with its colour swatch, a parameter with its default or
//! its texture, a stage input); a function's node with each of its
//! outputs. Nodes go in columns by depth, or where the file's `[layout]`
//! puts them, and can be dragged; letting go of a move in the file's own
//! graph writes where every node is into its `[layout]` (with `toml_edit`,
//! which keeps the rest of the file as written), in the editor's text:
//! saved with Ctrl+S, drawn from the text until then. A node's open button opens its
//! function's graph, a `for_each` its body; the path back is above the
//! graph. A toggle shows the compiled stages instead: canonical values,
//! which is why two materials share a shader.
//!
//! **The blocks** compiling the file (the inspection's compile
//! workstream): the whole workstream in the Blocks tab, as the workstream
//! viewer draws an engine's (docs/design/material-blocks.md §3). The
//! selected block (the selected node's, on the Graph tab, or the one
//! selected in Blocks) is shown in VS Code's **Properties** tab (owner:
//! "move the properties window out into the properties window in its own
//! vscode tab"): `block { block }` tells the extension, which shows its
//! details there; a link's other end clicked there comes back as
//! `select_block { block }`, selected in the Blocks tab.

use egui::{RichText, Ui};
use std::collections::HashMap;

use okami_protocol::material::{
    InspectedComment, InspectedFunction, InspectedGraph, InspectedNode, InspectedParameter, InspectedSlot, InspectedTexture,
    InspectedValue, InspectedVariable, InspectionError, MaterialInspection,
};
use okami_ui::{GraphContext, GraphEvent, GraphView, MaterialGraphView, ParamInfo, Previewed, Textures, icons};
use serde::{Deserialize, Serialize};

use crate::code_text;
use crate::content::{display_name, file_name, output_name};
use crate::effect::{Asked, EffectView, Role};
use crate::live_preview::{LivePreview, PreviewCommand, PreviewEvent, Showing, editable, value_editor};
use crate::preview::{Preview, Previews};
use crate::settings_ui::{self, Form};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MaterialMessage {
    Inspection {
        inspection: Box<MaterialInspection>,
        /// The file's text, as the editor has it.
        #[serde(default)]
        text: Option<String>,
    },
    Busy,
    Error {
        message: String,
    },
    /// A texture's bytes (answers `read`).
    Bytes {
        path: String,
        mtime: f64,
        #[serde(default)]
        data: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    /// A file's text as the editor now has it, saved or not (an undo, an
    /// edit elsewhere, or one of ours): the inspected file's (`path`
    /// `None`) or a function's (content-relative).
    Text {
        #[serde(default)]
        path: Option<String>,
        text: String,
    },
    /// From the live preview's process ([`LivePreview`]).
    Preview {
        event: PreviewEvent,
    },
    /// Whether what was changed here (in this file or a function's) is
    /// still unsaved (after a change, a save, an undo).
    Unsaved {
        unsaved: bool,
    },
    /// Ctrl+Z in the inspector: take back the last change made here.
    Undo,
    /// Ctrl+Shift+Z or Ctrl+Y: make the last change taken back again.
    Redo,
    /// The Properties tab asks to go to a block (a link's other end was
    /// clicked in its details): selected in the Blocks tab.
    SelectBlock {
        block: String,
    },
    /// The Properties tab changed a `tileset` node's tile (its tile grid):
    /// written into the node's `tiles` table, as an edit of the file.
    TileEdit {
        edit: crate::tileset::TileEdit,
    },
    /// Go to tile `tile` of the output's `tileset` node (the Brush
    /// Palette's double-click): the node selected on the Graph tab once
    /// it's drawn, the tile selected in its tile grid in Properties
    /// (`output`: once that output is the one inspected).
    SelectTile {
        tile: u32,
        #[serde(default)]
        output: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MaterialRequest {
    Open {
        path: String,
    },
    OpenFile {
        path: String,
    },
    /// Open a file of okami's own source at a line (from 1).
    OpenSource {
        file: String,
        line: u32,
    },
    Refresh,
    Read {
        path: String,
    },
    /// Replace the file's text `before` with `after`; `path`: another
    /// file (a function's, content-relative) instead of the inspected one.
    Edit {
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        before: String,
        after: String,
    },
    /// A line for the extension's log (okami's output channel): what the
    /// view did that's useful to know when something seems not to work.
    Log {
        message: String,
    },
    /// For the live preview's process.
    Preview {
        command: PreviewCommand,
    },
    /// Start the live preview again (it stopped).
    PreviewStart,
    /// Inspect (and preview) the file's output `output` instead
    /// (`rock.normal`), picked in the header.
    Output {
        output: String,
    },
    /// The selected block (its id in the inspection's blocks), shown in
    /// the Properties tab; `None`: nothing selected.
    Block {
        block: Option<String>,
        /// The selected node, when it's a `tileset`: its tile grid, shown
        /// (and edited) in the Properties tab.
        #[serde(skip_serializing_if = "Option::is_none")]
        tileset: Option<crate::tileset::TilesetModel>,
    },
    /// A node or block was double-clicked: open the Properties tab on it.
    ShowProperties,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Graph,
    /// The compile workstream's blocks, as the workstream viewer draws an
    /// engine's.
    Blocks,
    Bindings,
    Shader,
    Errors,
    /// A particle effect's functions ([`EffectView`]): with `Bindings`, the
    /// only ones it has.
    Function,
}

/// Which graph is shown: the authored one or a compiled stage (by index).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Authored,
    Compiled(usize),
}

/// A step into a graph from the one around it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Crumb {
    /// A function's graph (its path), opened from the node calling it
    /// (its id in the graph it's in: a node inside is previewed as that
    /// call computes it, `call/node`).
    Function(String, String),
    /// A node's body (its id).
    Body(String),
}

/// A variable picked in the code of the function stepped into.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PickedVariable {
    /// Where that function was opened from: it's picked there only.
    crumbs: Vec<Crumb>,
    id: String,
    /// Which time its place is reached, from 0.
    time: u32,
}

/// The material inspector's app: see the [module docs](self).
pub struct MaterialInspector {
    inspection: Option<MaterialInspection>,
    /// The file's text (to save `[layout]` into), as last received or
    /// edited.
    text: Option<String>,
    busy: bool,
    error: Option<String>,
    tab: Tab,
    mode: Mode,
    crumbs: Vec<Crumb>,
    /// A node to mark (an error's), in the material's own graph.
    marked: Option<String>,
    view: MaterialGraphView,
    /// The variable picked in a function's code, seen in the preview.
    variable: Option<PickedVariable>,
    /// It was double-clicked: Properties opened on it.
    variable_opened: bool,
    /// The inspection's blocks (its compile workstream): the Blocks tab,
    /// and the details of the block of the node selected in the graph.
    blocks: GraphView,
    /// What `view` was last given: the graph's name and the marked node.
    /// Another (or a new inspection, `stale`) gives it the graph again.
    shown: Option<(String, Option<String>)>,
    stale: bool,
    /// Parameters' textures.
    previews: Previews,
    outgoing: Vec<String>,
    /// Function files' texts (content-relative path → text), read to save
    /// moves in their graphs: their editor documents', kept current by
    /// `text` messages (changes made here included, unsaved); forgotten
    /// when another file is inspected.
    files: HashMap<String, String>,
    /// Moves to save into a function's file once its text has been read.
    pending: Vec<(String, FileChange)>,
    /// Changes made here (places, comments) not saved yet: they're in the
    /// editor's text, and saved with Ctrl+S.
    unsaved: bool,
    /// The changes made here, oldest first, for Ctrl+Z; and those taken
    /// back, for Ctrl+Shift+Z / Ctrl+Y (emptied by a new change).
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// A text field had the keyboard last frame (a comment being
    /// written): Ctrl+Z is its own then.
    typing: bool,
    /// The live preview, over the view's top-right corner, with
    /// Bindings' values for it.
    live: LivePreview,
    /// The block (and tileset) the Properties tab was last told of
    /// (`None`: not yet).
    told_block: Option<(Option<String>, Option<crate::tileset::TilesetModel>)>,
    /// A tile asked for (`SelectTile`) and the output it's in, until that
    /// output's tileset node is drawn.
    wanted_tile: Option<(u32, Option<String>)>,
    /// The tile the tile grid is to select (while its node stays selected).
    chosen_tile: Option<u32>,
    /// A node to select once the graph is drawn (`select_node`).
    wanted_node: Option<String>,
    /// A particle effect's tracks and functions, while one is inspected.
    effect: EffectView,
}

/// One change made to a file here: its text before and after.
#[derive(Debug, Clone, PartialEq)]
struct Change {
    /// `None`: the inspected file; else a function's, content-relative.
    file: Option<String>,
    before: String,
    after: String,
}

/// Where the graph shown saves its places: a file (`None` the one
/// inspected, or a function's, content-relative) and what names start with
/// in its `[layout]` (`light/` in node `light`'s body).
#[derive(Debug, Clone, PartialEq, Eq)]
struct LayoutTarget {
    file: Option<String>,
    prefix: String,
}

/// A change the graph view makes to a file.
#[derive(Debug, Clone, PartialEq)]
enum FileChange {
    /// `[layout]` entries, names in full.
    Layout(Vec<(String, [f32; 2])>),
    /// Comment `id` in `[comments]`; free, its place (`place` in `[layout]`)
    /// `at`, on a node none.
    SetComment {
        id: String,
        place: String,
        text: String,
        node: Option<String>,
        at: Option<[f32; 2]>,
    },
    RemoveComment {
        id: String,
        place: String,
    },
    /// Every place of the graph under `prefix` taken out of `[layout]`.
    ResetLayout {
        prefix: String,
    },
    /// A `tileset` node's tile, in its `tiles` table.
    Tile(crate::tileset::TileEdit),
    /// Which function a particle effect starts or moves its particles by.
    Function { role: Role, path: String },
}

impl FileChange {
    /// `text` changed, its places and comments where `tables` says.
    fn apply(&self, text: &str, tables: &Tables) -> Result<String, String> {
        match self {
            FileChange::Layout(layout) => with_layout(text, tables, layout),
            FileChange::SetComment { id, place, text: body, node, at } => {
                let text = with_comment(text, tables, id, Some((body, node.as_deref())))?;
                match at {
                    Some(at) => with_layout(&text, tables, &[(place.clone(), *at)]),
                    None => without_layout(&text, tables, place),
                }
            }
            FileChange::RemoveComment { id, place } => {
                without_layout(&with_comment(text, tables, id, None)?, tables, place)
            }
            FileChange::ResetLayout { prefix } => without_layout_under(text, tables, prefix),
            FileChange::Tile(edit) => match &tables.generator {
                Some(generator) => crate::tileset::with_tile(text, generator, edit),
                None => Err("a tileset is a generator's node".into()),
            },
            FileChange::Function { role, path } => {
                let generator = tables.generator.as_deref().unwrap_or_default();
                crate::effect_tracks::with_setting(text, &format!("{generator}.{}", tables.output), role.word(), path)
            }
        }
    }
}

/// Where a file keeps a graph's `layout` and `comments` tables: at its top
/// (a function file), or a generator's (`[generators.<name>.layout]`),
/// whose output `output` the graph draws as its `output` (saved as
/// `output.<output>`; its other outputs' entries aren't this graph's).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Tables {
    generator: Option<String>,
    output: String,
}

impl Tables {
    /// A name as the graph has it, as the file writes it.
    fn in_file(&self, name: &str) -> String {
        match (&self.generator, name) {
            (Some(_), "output") => format!("output.{}", self.output),
            _ => name.to_owned(),
        }
    }

    /// A name as the file writes it, as the graph has it; `None`: another
    /// output's (a bare `output` too: which output it means isn't said).
    fn in_graph(&self, name: &str) -> Option<String> {
        if self.generator.is_none() {
            return Some(name.to_owned());
        }
        if name == "output" {
            return None;
        }
        match name.strip_prefix("output.") {
            Some(rest) if rest == self.output || rest.starts_with(&format!("{}.", self.output)) => Some("output".to_owned()),
            Some(_) => None,
            None => Some(name.to_owned()),
        }
    }

    /// Table `name` (`layout`, `comments`) in `doc`, if it's there.
    fn get<'a>(&self, doc: &'a toml_edit::DocumentMut, name: &str) -> Option<&'a dyn toml_edit::TableLike> {
        match &self.generator {
            None => doc.get(name)?.as_table_like(),
            Some(generator) => doc.get("generators")?.get(generator)?.get(name)?.as_table_like(),
        }
    }

    /// Table `name` in `doc`, made (at the end) if it isn't there.
    fn get_mut<'a>(&self, doc: &'a mut toml_edit::DocumentMut, name: &str) -> Result<&'a mut toml_edit::Table, String> {
        let parent: &mut toml_edit::Table = match &self.generator {
            None => doc.as_table_mut(),
            Some(generator) => doc
                .get_mut("generators")
                .and_then(|g| g.as_table_mut())
                .and_then(|g| g.get_mut(generator))
                .and_then(|g| g.as_table_mut())
                .ok_or_else(|| format!("no `[generators.{generator}]` table"))?,
        };
        parent
            .entry(name)
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_mut()
            .ok_or_else(|| format!("`{name}` isn't a table"))
    }

    /// Table `name` in `doc` taken away, if it's empty.
    fn drop_if_empty(&self, doc: &mut toml_edit::DocumentMut, name: &str) {
        let parent = match &self.generator {
            None => Some(doc.as_table_mut()),
            Some(generator) => doc
                .get_mut("generators")
                .and_then(|g| g.as_table_mut())
                .and_then(|g| g.get_mut(generator))
                .and_then(|g| g.as_table_mut()),
        };
        if let Some(parent) = parent
            && parent.get(name).and_then(|t| t.as_table()).is_some_and(|t| t.is_empty())
        {
            parent.remove(name);
        }
    }
}

/// A function file's ending, after its path (`functions/glow`).
const FUNCTION_FILE: &str = ".function.toml";

impl Default for MaterialInspector {
    fn default() -> Self {
        Self {
            inspection: None,
            text: None,
            busy: false,
            error: None,
            tab: Tab::Graph,
            mode: Mode::Authored,
            crumbs: Vec::new(),
            marked: None,
            view: MaterialGraphView::new(),
            variable: None,
            variable_opened: false,
            blocks: GraphView::new(),
            shown: None,
            stale: true,
            previews: Previews::default(),
            outgoing: Vec::new(),
            files: HashMap::new(),
            pending: Vec::new(),
            unsaved: false,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            live: LivePreview::default(),
            told_block: None,
            wanted_tile: None,
            chosen_tile: None,
            wanted_node: None,
            effect: EffectView::default(),
        }
    }
}

impl MaterialInspector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Handle one message from the extension. Bad input is shown, never
    /// fatal.
    pub fn receive(&mut self, json: &str) {
        match serde_json::from_str::<MaterialMessage>(json) {
            Ok(MaterialMessage::Inspection { inspection, text }) => {
                let same_file = self.inspection.as_ref().is_some_and(|old| old.path == inspection.path);
                // Another output of the file is another graph.
                let same = same_file && self.inspection.as_ref().is_some_and(|old| old.output == inspection.output);
                if self.text != text && !self.undo.is_empty() {
                    // Not as last held here (changed where no `text` said):
                    // the history no longer applies.
                    self.post(&MaterialRequest::Log {
                        message: "undo/redo: the file was inspected with other text; the history is forgotten".into(),
                    });
                    self.undo.clear();
                    self.redo.clear();
                }
                self.text = text;
                if !same {
                    // Another file or output: start at its top, fitted.
                    self.mode = Mode::Authored;
                    self.crumbs.clear();
                    self.marked = None;
                }
                if !same_file {
                    self.files.clear();
                    self.undo.clear();
                    self.redo.clear();
                }
                self.show_blocks(inspection.blocks.clone(), same);
                let effect = inspection.effect.is_some();
                self.live.usual_side(effect);
                match (effect, self.tab) {
                    (true, Tab::Bindings | Tab::Function) => {}
                    (true, _) => self.tab = Tab::Bindings,
                    (false, Tab::Function) => self.tab = Tab::Graph,
                    (false, _) => {}
                }
                self.inspection = Some(*inspection);
                self.stale = true;
                self.keep_values();
                // Where we were may be gone (a node renamed): back out of
                // what no longer resolves.
                while !self.crumbs.is_empty() && self.graph().is_none() {
                    self.crumbs.pop();
                }
                if self.graph().is_none() {
                    self.mode = Mode::Authored;
                }
                self.busy = false;
                self.error = None;
            }
            Ok(MaterialMessage::Busy) => self.busy = true,
            Ok(MaterialMessage::Error { message }) => {
                self.busy = false;
                self.error = Some(message);
            }
            Ok(MaterialMessage::Bytes { path, data, error, .. }) if path.ends_with(FUNCTION_FILE) => {
                self.function_text(path, data, error)
            }
            Ok(MaterialMessage::Bytes { path, mtime, data, error }) => self.previews.receive(path, mtime, data, error),
            // Changed elsewhere (the text editor, its undo): drawn as it
            // is now, boxes where it puts them.
            Ok(MaterialMessage::Text { path: None, text }) => {
                if self.text.as_ref() != Some(&text) {
                    self.text = Some(text);
                    self.changed_under();
                }
            }
            Ok(MaterialMessage::Text { path: Some(path), text }) => {
                // Only a file read here (others are read when changed).
                if let Some(held) = self.files.get_mut(&path)
                    && *held != text
                {
                    *held = text;
                    self.changed_under();
                }
            }
            Ok(MaterialMessage::Preview { event }) => self.live.receive(event),
            Ok(MaterialMessage::Undo) => self.undo(),
            Ok(MaterialMessage::Redo) => self.redo(),
            Ok(MaterialMessage::SelectBlock { block }) => {
                self.tab = Tab::Blocks;
                self.blocks.select(&block);
            }
            Ok(MaterialMessage::TileEdit { edit }) => self.change_file(None, FileChange::Tile(edit)),
            Ok(MaterialMessage::SelectTile { tile, output }) => self.wanted_tile = Some((tile, output)),
            Ok(MaterialMessage::Unsaved { unsaved }) => self.unsaved = unsaved,
            Ok(MaterialMessage::Unknown) => {}
            Err(err) => self.error = Some(format!("couldn't read a message: {err}")),
        }
    }

    /// Give the Blocks view the inspection's blocks, the workstream open
    /// (there's only the one); another file's are fitted afresh.
    fn show_blocks(&mut self, blocks: Option<okami_protocol::EngineGraph>, same: bool) {
        let Some(blocks) = blocks else {
            self.blocks.clear();
            return;
        };
        if !same {
            self.blocks.clear();
        }
        self.blocks.set_graph(blocks);
    }

    /// The id of the block at `path` in the inspection's blocks.
    fn block_id(&self, path: &str) -> Option<String> {
        let graph = self.blocks.graph()?;
        let block = graph.workstreams.iter().flat_map(|w| &w.blocks).find(|b| b.path == path)?;
        Some(block.id.clone())
    }

    /// Where the graph shown's blocks are among the inspection's
    /// ([`GraphContext::blocks`]): the file's own graph and its bodies, as
    /// authored; not a compiled stage, nor a function opened from it (its
    /// blocks are each call's, one per call).
    fn blocks_prefix(&self) -> Option<String> {
        if self.mode != Mode::Authored || self.blocks.graph().is_none() {
            return None;
        }
        // A texture graph's node blocks are its bake's, a mesh graph's its
        // build's, in the Parallel phase (labelled `bake`, `build`).
        let mut prefix = match self.domain() {
            "texture" => "bake/".to_owned(),
            "geometry" => "build/".to_owned(),
            _ => String::new(),
        };
        for crumb in &self.crumbs {
            match crumb {
                Crumb::Body(id) => prefix.push_str(&format!("{id}/")),
                Crumb::Function(..) => return None,
            }
        }
        Some(prefix)
    }

    /// The file is a texture graph (domain `texture`).
    fn is_texture_graph(&self) -> bool {
        self.domain() == "texture"
    }

    /// The inspected graph's domain (`mesh`, `texture`, `geometry`: a mesh
    /// output's), or nothing.
    fn domain(&self) -> &str {
        self.inspection.as_ref().map_or("", |i| i.domain.as_str())
    }

    pub fn take_outgoing(&mut self) -> Vec<String> {
        self.post_preview_commands();
        std::mem::take(&mut self.outgoing)
    }

    /// The live preview's commands, in the order asked.
    fn post_preview_commands(&mut self) {
        for command in self.live.take_commands() {
            self.post(&MaterialRequest::Preview { command });
        }
    }

    /// The preview's values only for the parameters there still are.
    fn keep_values(&mut self) {
        let Some(inspection) = &self.inspection else { return };
        self.live.keep_parameters(&inspection.parameters);
    }

    fn post(&mut self, request: &MaterialRequest) {
        match serde_json::to_string(request) {
            Ok(json) => self.outgoing.push(json),
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    /// The graph shown: the mode's, then down the crumbs.
    fn graph(&self) -> Option<&InspectedGraph> {
        let inspection = self.inspection.as_ref()?;
        let mut graph = match self.mode {
            Mode::Authored => inspection.graph.as_ref()?,
            Mode::Compiled(stage) => &inspection.compiled.as_ref()?.stages.get(stage)?.1,
        };
        for crumb in &self.crumbs {
            graph = match crumb {
                Crumb::Function(path, _) => inspection.functions.iter().find(|f| f.path == *path)?.graph.as_ref()?,
                Crumb::Body(id) => graph.node(id)?.body.as_deref()?,
            };
        }
        Some(graph)
    }

    /// The code of the function stepped into, if it's written in WGSL or
    /// Rust: shown in place of a graph.
    fn code(&self) -> Option<&str> {
        self.coded()?.code.as_deref()
    }

    fn coded(&self) -> Option<&InspectedFunction> {
        let Some(Crumb::Function(path, _)) = self.crumbs.last() else { return None };
        self.inspection.as_ref()?.functions.iter().find(|f| f.path == *path && f.code.is_some())
    }

    /// The variables of the code shown that can be picked: a material's
    /// (a texture is baked by the compiled Rust), where the call it's
    /// opened from can be previewed.
    fn variables(&self) -> &[InspectedVariable] {
        let texture = self.inspection.as_ref().is_some_and(|i| i.domain == "texture");
        match self.coded() {
            Some(function) if !texture && self.preview_prefix().is_some() => &function.variables,
            _ => &[],
        }
    }

    /// The one picked, if it's (still) in the code shown.
    fn picked(&self) -> Option<(usize, &PickedVariable)> {
        let picked = self.variable.as_ref().filter(|p| p.crumbs == self.crumbs)?;
        Some((self.variables().iter().position(|v| v.id == picked.id)?, picked))
    }

    /// What's previewed while code is shown: the variable picked,
    /// else what the call makes.
    fn code_preview(&self) -> Option<Showing> {
        let prefix = self.preview_prefix()?;
        let node = match self.picked() {
            Some((i, PickedVariable { id, time, .. })) if self.variables()[i].repeats => format!("{prefix}{id}@{time}"),
            Some((_, picked)) => format!("{prefix}{}", picked.id),
            None => prefix.trim_end_matches('/').to_owned(),
        };
        Some(Showing::Node(node))
    }

    /// The code shown, its variables to click.
    fn code_view(&mut self, ui: &mut Ui) {
        let Some(code) = self.code().map(str::to_owned) else { return };
        let places: Vec<_> = self.variables().iter().map(|v| v.start..v.end).collect();
        let picked = self.picked().map(|(i, p)| (i, p.time));
        let mut time = picked.map_or(0, |(_, t)| t);
        ui.horizontal(|ui| match picked {
            // (A built-in op's Rust: nothing of it can be previewed.)
            None if self.coded().is_some_and(|f| !f.path.contains('/')) => {
                ui.weak("The engine's own Rust, compiled into okami.");
            }
            None if places.is_empty() => {
                ui.weak("Its variables can be seen where a material calls it.");
            }
            None => {
                ui.weak("Click a variable to see it in the preview.");
            }
            Some((i, _)) => {
                ui.label(RichText::new(code.get(places[i].clone()).unwrap_or_default()).monospace());
                if self.variables()[i].repeats {
                    ui.label("the");
                    nth_time(ui, &mut time);
                    ui.label("time it's reached.");
                }
                ui.weak("Magenta: not reached.");
            }
        });
        let clicked = egui::ScrollArea::both()
            .auto_shrink(false)
            .show(ui, |ui| code_text::code_to_pick(ui, &code, &places, picked.map(|(i, _)| i)))
            .inner;
        if let Some((i, response)) = clicked {
            self.variable_opened = response.double_clicked();
            if picked.map(|(at, _)| at) != Some(i) {
                time = 0;
            }
            let id = self.variables()[i].id.clone();
            self.variable = Some(PickedVariable { crumbs: self.crumbs.clone(), id, time });
        } else if let Some(variable) = self.variable.as_mut().filter(|_| picked.is_some()) {
            variable.time = time;
        }
    }

    /// Whether `op` is a built-in op whose Rust came with the inspection.
    fn reads_as_code(&self, op: &str) -> bool {
        self.inspection.as_ref().is_some_and(|i| i.functions.iter().any(|f| f.path == op && f.code.is_some()))
    }

    /// Step into `node`: its function's graph (or code) or its body.
    fn enter(&mut self, node: &InspectedNode) {
        let crumb = if node.body.is_some() {
            Crumb::Body(node.id.clone())
        } else if self.mode == Mode::Authored && (is_function(&node.op) || self.reads_as_code(&node.op)) {
            Crumb::Function(node.op.clone(), node.id.clone())
        } else {
            return;
        };
        self.crumbs.push(crumb);
        if self.graph().is_none() {
            // A function that didn't load: nothing to show.
            self.crumbs.pop();
        }
    }

    /// The errors about the graph shown (only the material's own graph's
    /// nodes are named by errors).
    fn errors_here(&self) -> &[InspectionError] {
        match (&self.inspection, self.mode, self.crumbs.is_empty()) {
            (Some(inspection), Mode::Authored, true) => &inspection.errors,
            _ => &[],
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        // A text field (a comment being written), not just any focus.
        self.typing = ui.ctx().text_edit_focused();
        egui::Panel::top("material-header").show(ui, |ui| self.header(ui));
        // What the preview is pinned in: below the header, and below the
        // Graph tab's own bar.
        let mut within = egui::Rect::NOTHING;
        egui::CentralPanel::default().show(ui, |ui| {
            within = ui.available_rect_before_wrap();
            if let Some(err) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
            if self.inspection.is_none() {
                if self.error.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak("Inspecting the material (the first time builds okami-content-builder)…");
                    });
                }
                return;
            }
            if self.inspection.as_ref().is_some_and(|i| i.effect.is_some()) {
                within = self.effect_ui(ui);
                return;
            }
            match self.tab {
                // (An effect's.)
                Tab::Function => {}
                Tab::Graph => within.min.y = self.graph_tab(ui),
                Tab::Blocks => self.blocks_tab(ui),
                Tab::Bindings => {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.bindings_tab(ui));
                }
                Tab::Shader if !self.is_function() => self.shader_tab(ui),
                Tab::Shader => self.bindings_tab(ui),
                Tab::Errors => {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.errors_tab(ui));
                }
            }
        });
        self.tell_block();
        if self.live.window(ui.ctx(), within) {
            self.post(&MaterialRequest::PreviewStart);
        }
    }

    /// A particle effect: its tab, what's wrong with it above. Returns what
    /// the preview is pinned in.
    fn effect_ui(&mut self, ui: &mut Ui) -> egui::Rect {
        let Some(inspection) = self.inspection.take() else { return egui::Rect::NOTHING };
        let mut edits = Vec::new();
        if self.tab == Tab::Bindings
            && let Some(text) = &self.text
        {
            self.effect.tracks.show_effect(&inspection.path, &inspection.output, text, &inspection.tracks);
            egui::Panel::bottom("effect-tracks").resizable(true).default_size(EFFECT_TRACKS).show(ui, |ui| {
                ui.add_space(4.0);
                self.effect.tracks.contents(ui);
            });
            edits = self.effect.tracks.take_edits();
        }
        let within = ui.available_rect_before_wrap();
        let mut asked = None;
        ui.scope(|ui| {
            // Beside the preview, not under it.
            ui.set_max_width((ui.available_width() - self.live.covers()).max(200.0));
            for error in &inspection.errors {
                ui.add(egui::Label::new(RichText::new(&error.message).color(ui.visuals().error_fg_color)).wrap());
            }
            if self.tab == Tab::Function {
                asked = self.effect.function_tab(ui, &inspection, self.text.as_deref(), &mut self.live, &mut self.previews);
            }
        });
        self.inspection = Some(inspection);
        if self.tab == Tab::Bindings {
            ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - self.live.covers()).max(200.0));
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.bindings_tab(ui));
            });
        }
        match asked {
            Some(Asked::Use { role, path }) => self.change_file(None, FileChange::Function { role, path }),
            Some(Asked::Open(path)) => self.post(&MaterialRequest::OpenFile { path }),
            None => {}
        }
        for (before, after) in edits {
            self.text = Some(after.clone());
            self.made(Change { file: None, before: before.clone(), after: after.clone() });
            self.post(&MaterialRequest::Edit { path: None, before, after });
        }
        within
    }

    /// What a node of the graph shown is previewed as, before its id: ``
    /// for the file's own graph, `lit/` inside the function node `lit`
    /// calls, opened (`lit/inner/` deeper); `None`: nothing here is
    /// previewed (a compiled stage, a body, a function file inspected on
    /// its own).
    fn preview_prefix(&self) -> Option<String> {
        if self.mode != Mode::Authored || self.is_function() {
            return None;
        }
        self.crumbs.iter().try_fold(String::new(), |prefix, crumb| match crumb {
            Crumb::Function(_, call) => Some(format!("{prefix}{call}/")),
            Crumb::Body(_) => None,
        })
    }

    /// The selected node previewed, and the Properties tab told of the
    /// selected block when it changed: the selected node's on the Graph tab, the one selected in Blocks there
    /// (on other tabs, what it last was).
    fn tell_block(&mut self) {
        if let Some(node) = self.wanted_node.take() {
            self.view.select_node(&node);
            if self.view.selected_block().is_none() && self.view.selected_preview().is_none() {
                self.wanted_node = Some(node); // not drawn yet
            }
        }
        let went = self.go_to_tile();
        let (block, preview, tileset) = match self.tab {
            // (The block: still the call's.)
            Tab::Graph if self.code().is_some() => {
                let block = self.view.selected_block().and_then(|path| self.block_id(path));
                (block, self.code_preview(), None)
            }
            Tab::Graph => {
                let block = self.view.selected_block().and_then(|path| self.block_id(path));
                self.blocks.set_selected(block.as_deref());
                let prefix = self.preview_prefix();
                let preview = self.view.selected_preview().zip(prefix).and_then(|(previewed, prefix)| match previewed {
                    // Inside an opened function: the path through the calls.
                    Previewed::Node(node) => Some(Showing::Node(format!("{prefix}{node}"))),
                    // The output's own box: the output.
                    Previewed::Output(_) if prefix.is_empty() => Some(Showing::All),
                    Previewed::Output(_) => None,
                });
                let tileset = match self.view.selected_preview() {
                    Some(Previewed::Node(node)) if self.preview_prefix().as_deref() == Some("") => self.tileset_model(&node),
                    _ => None,
                };
                // Another node selected: the tile asked for is done with.
                if tileset.is_none() {
                    self.chosen_tile = None;
                }
                (block, preview, tileset)
            }
            Tab::Blocks => (self.blocks.selected().map(str::to_owned), None, None),
            Tab::Function => (None, self.inspection.as_ref().and_then(|i| self.effect.showing(i)), None),
            Tab::Bindings if self.inspection.as_ref().is_some_and(|i| i.effect.is_some()) => (None, None, None),
            _ => return,
        };
        self.live.pin(preview);
        let now = (block, tileset);
        if self.told_block.as_ref() != Some(&now) {
            self.told_block = Some(now.clone());
            let (block, tileset) = now;
            self.post(&MaterialRequest::Block { block, tileset });
        }
        let opened = went
            || match self.tab {
                Tab::Graph if self.code().is_some() => std::mem::take(&mut self.variable_opened),
                Tab::Graph => self.view.double_clicked(),
                Tab::Blocks => self.blocks.double_clicked(),
                _ => false,
            };
        if opened {
            self.post(&MaterialRequest::ShowProperties);
        }
    }

    /// Select node `id` of the graph shown (its id in the file), as a click
    /// does, once it's drawn (for screenshots).
    pub fn select_node(&mut self, id: &str) {
        self.wanted_node = Some(id.to_owned());
    }

    /// The tile asked for (`SelectTile`), once the inspection shown has a
    /// `tileset` node drawn: that node selected on the Graph tab (outside
    /// any function), the tile to be selected in its grid. `true` when it
    /// went there (Properties shown).
    fn go_to_tile(&mut self) -> bool {
        let Some((tile, output)) = self.wanted_tile.clone() else { return false };
        let node = self
            .inspection
            .as_ref()
            .filter(|i| output.as_ref().is_none_or(|o| *o == i.output))
            .and_then(|i| i.graph.as_ref())
            .and_then(|g| g.nodes.iter().find(|n| n.op == "tileset"))
            .map(|n| n.id.clone());
        let Some(node) = node else { return false };
        self.tab = Tab::Graph;
        self.mode = Mode::Authored;
        self.crumbs.clear();
        self.view.select_node(&node);
        if !matches!(self.view.selected_preview(), Some(Previewed::Node(n)) if n == node) {
            return false; // not drawn yet
        }
        self.wanted_tile = None;
        self.chosen_tile = Some(tile);
        true
    }

    /// Node `node` of the inspected generator, if it's a `tileset`: what
    /// the Properties tab's tile grid shows (its picture when its texture
    /// is a picture: a parameter's default or a path; its tiles from the
    /// file's text).
    fn tileset_model(&self, node: &str) -> Option<crate::tileset::TilesetModel> {
        let inspection = self.inspection.as_ref()?;
        let found = inspection.graph.as_ref()?.nodes.iter().find(|n| n.id == node && n.op == "tileset")?;
        let input = |name: &str| found.inputs.iter().find(|i| i.name == name);
        let parameter = |name: &str| inspection.parameters.iter().find(|p| p.name == name);
        let number = |name: &str| -> u32 {
            let value = match input(name).and_then(|i| i.from.as_ref()) {
                Some(okami_protocol::material::PortSource::Constant { value }) => value.values.first().copied(),
                Some(okami_protocol::material::PortSource::Parameter { name, .. }) => {
                    parameter(name).and_then(|p| p.value.as_ref()).and_then(|v| v.values.first().copied())
                }
                _ => None,
            };
            value.map_or(1, |v| v.max(1.0) as u32)
        };
        let picture = |path: &str| crate::preview::has_preview(path).then(|| path.to_owned());
        let texture = input("texture").and_then(|i| match &i.from {
            Some(okami_protocol::material::PortSource::Parameter { name, .. }) => parameter(name).and_then(|p| picture(&p.default)),
            _ => picture(i.source.trim_matches('"')),
        });
        let generator = self.tables().generator?;
        let tiles = self.text.as_deref().map(|t| crate::tileset::tiles_in(t, &generator, node)).unwrap_or_default();
        Some(crate::tileset::TilesetModel {
            node: node.to_owned(),
            texture,
            columns: number("columns"),
            rows: number("rows"),
            tiles,
            types: Vec::new(),
            types_note: None,
            select: self.chosen_tile,
            collision_layers: Default::default(),
        })
    }

    /// Whether a function is shown (rather than a material).
    fn is_function(&self) -> bool {
        self.inspection.as_ref().is_some_and(|i| i.function.is_some())
    }

    /// Two lines: what's shown, and its tabs (with the Graph tab's tools at their
    /// right).
    fn header(&mut self, ui: &mut Ui) {
        let Some(inspection) = &self.inspection else { return };
        let path = inspection.path.clone();
        let (output, outputs) = (inspection.output.clone(), inspection.outputs.clone());
        let kind = outputs.iter().find(|o| o.name == output).map_or("", |o| o.kind.as_str()).to_owned();
        // Said in passing: the file, and what its output is.
        let about = match &inspection.function {
            Some(function) => vec![path.clone(), signature(function)],
            None => {
                // (A texture graph has no blend: it isn't drawn, it's baked. An effect's domain is its kind.)
                let mut about = vec![path.clone()];
                let facts = [&inspection.domain, &inspection.blend].into_iter();
                about.extend(facts.filter(|fact| !fact.is_empty() && **fact != kind).cloned());
                if inspection.double_sided {
                    about.push("double-sided".to_owned());
                }
                about
            }
        }
        .join(" · ");
        let errors = inspection.errors.len();
        let function = inspection.function.is_some();
        let effect = inspection.effect.is_some();
        let mut picked = None;
        icons::install(ui.ctx());
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            // A generator file: which of its outputs (any kind) is shown.
            let shown = |name: &str, kind: &str| format!("{} · {kind}", output_name(name, kind));
            match outputs.as_slice() {
                [] => {
                    ui.label(RichText::new(display_name(file_name(&path))).strong());
                }
                [only] => {
                    ui.label(RichText::new(shown(&only.name, &only.kind)).strong());
                }
                _ => {
                    okami_ui::drop_down("generator-output")
                        .selected_text(RichText::new(shown(&output, &kind)).strong())
                        .show_ui(ui, |ui| {
                            for o in &outputs {
                                if ui.selectable_label(o.name == output, shown(&o.name, &o.kind)).clicked() && o.name != output {
                                    picked = Some(o.name.clone());
                                }
                            }
                        })
                        .response
                        .on_hover_text(
                            "The output shown: the graph making it (only the nodes it reads), and in the \
                             preview a material on its stand-in scene, a texture on a card, a \
                             mesh in clay, an effect's particles rising",
                        );
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, "refresh", "Refresh: inspect the file again").clicked() {
                    // Textures too: they're read once otherwise.
                    self.previews.retain(|_| false);
                    self.post(&MaterialRequest::Refresh);
                }
                if icon_button(ui, "go-to-file", "Open the file in a text editor").clicked() {
                    self.post(&MaterialRequest::OpenFile { path: path.clone() });
                }
                if self.live.is_on() {
                    let open = self.live.open_mut();
                    let (name, tip) = if *open { ("eye", "Hide the preview") } else { ("eye-closed", "Show the preview") };
                    if icon_button(ui, name, tip).clicked() {
                        *open = !*open;
                    }
                }
                if self.busy {
                    ui.spinner();
                }
                if self.unsaved {
                    ui.weak("● Not saved").on_hover_text(
                        "Where the boxes are and the comments, as changed here: in the file's text, \
                         saved with Ctrl+S (Cmd+S)",
                    );
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&about).weak()).truncate()).on_hover_text(&about);
                });
            });
        });
        if let Some(output) = picked {
            self.busy = true;
            self.post(&MaterialRequest::Output { output });
        }
        // The tabs: an icon and its name (owner, 2026-12-30: "I like these
        // expanded tabs with words").
        let mut beside = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let mut tab = |ui: &mut Ui, to: Tab, name: &str, text: &str, color: Option<egui::Color32>, tip: &str| {
                if settings_ui::tab(ui, self.tab == to, icon(name), text, color).on_hover_text(tip).clicked() {
                    self.tab = to;
                }
            };
            if effect {
                tab(ui, Tab::Bindings, "symbol-parameter", "Parameters", None, "Its settings, and what's keyed over a particle's life");
                tab(ui, Tab::Function, "symbol-method", "Particle function", None, "The WGSL that runs for each particle");
                return;
            }
            tab(ui, Tab::Graph, "type-hierarchy-sub", "Graph", None, "The graph as written, or as compiled");
            let blocks = "The blocks making it, a block per node (a function call's and a for_each's holding \
                          their graphs' blocks), stepped once";
            tab(ui, Tab::Blocks, "extensions", "Blocks", None, blocks);
            if function {
                tab(ui, Tab::Bindings, "arrow-swap", "Inputs and outputs", None, "What it takes and gives");
            } else {
                tab(ui, Tab::Bindings, "symbol-parameter", "Bindings", None, "Its parameters, textures and slots");
                tab(ui, Tab::Shader, "code", "Shader", None, "The WGSL it compiles to");
            }
            if errors == 0 {
                tab(ui, Tab::Errors, "pass", "Errors", None, "None");
            } else {
                let red = ui.visuals().error_fg_color;
                tab(ui, Tab::Errors, "error", &format!("Errors ({errors})"), Some(red), "What's wrong with it");
            }
            ui.spacing_mut().item_spacing.x = 8.0;
            beside = ui.available_width() >= GRAPH_TOOLS;
            if beside && self.tab == Tab::Graph {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.graph_tools(ui));
            }
        });
        if !beside && !effect && self.tab == Tab::Graph {
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| self.graph_tools(ui),
                )
            });
        }
    }

    /// The compiled stages' names.
    fn stages(&self) -> Vec<String> {
        let compiled = self.inspection.as_ref().and_then(|i| i.compiled.as_ref());
        compiled.map(|c| c.stages.iter().map(|(stage, _)| stage.clone()).collect()).unwrap_or_default()
    }

    /// The Graph tab's tools, from the right: fit it in view, lay it out
    /// again, and which graph (as written, or a compiled stage's).
    fn graph_tools(&mut self, ui: &mut Ui) {
        // (Code: nothing to fit or lay out.)
        if self.code().is_none() {
            if icon_button(ui, "screen-full", "Fit: show the whole graph (or double-click the background)").clicked() {
                self.view.fit();
            }
            let tip = if self.layout_target().is_some() {
                "Reset layout: lay this graph out again, forgetting where its boxes were put \
                 (its places go from the file: saved with Ctrl+S, undone with Ctrl+Z \
                 in its text editor)"
            } else {
                "Reset layout: lay this graph out again, forgetting where its boxes were moved"
            };
            if icon_button(ui, "discard", tip).clicked() {
                self.reset_layout();
            }
        }
        // (Only what's compiled, a material, has stages to show.)
        let stages = self.stages();
        if stages.is_empty() {
            return;
        }
        let name = |mode: Mode| match mode {
            Mode::Authored => "As written".to_owned(),
            Mode::Compiled(k) => format!("Compiled · {}", stages.get(k).map_or("", String::as_str)),
        };
        let mut mode = self.mode;
        okami_ui::drop_down("graph-mode")
            .selected_text(name(mode))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut mode, Mode::Authored, name(Mode::Authored));
                for k in 0..stages.len() {
                    ui.selectable_value(&mut mode, Mode::Compiled(k), name(Mode::Compiled(k)));
                }
            })
            .response
            .on_hover_text("The graph as written, or a compiled stage's (what the shader computes, per vertex or pixel)");
        if mode != self.mode {
            self.mode = mode;
            self.crumbs.clear();
        }
    }

    /// Inside a function or a body: the way back out.
    fn crumb_bar(&mut self, ui: &mut Ui) {
        let Some(inspection) = self.inspection.as_ref().filter(|_| !self.crumbs.is_empty()) else { return };
        let root = match self.mode {
            Mode::Authored if inspection.function.is_some() => "function".to_owned(),
            // What the output is: a material, a texture, a mesh.
            Mode::Authored if !inspection.kind.is_empty() => inspection.kind.clone(),
            Mode::Authored => "material".to_owned(),
            Mode::Compiled(k) => self.stages().get(k).cloned().unwrap_or_default(),
        };
        let (is_code, mut crumbs) = (self.code().is_some(), self.crumbs.len());
        ui.horizontal(|ui| {
            if ui.link(root).clicked() {
                crumbs = 0;
            }
            for (k, crumb) in self.crumbs.iter().enumerate() {
                ui.weak("›");
                let name = match crumb {
                    Crumb::Function(path, _) => path.clone(),
                    Crumb::Body(id) => format!("{id} (body)"),
                };
                // (Where we are isn't a way to anywhere.)
                if k + 1 == self.crumbs.len() {
                    ui.strong(name);
                } else if ui.link(name).clicked() {
                    crumbs = k + 1;
                }
            }
            let Some(Crumb::Function(path, _)) = self.crumbs.last() else { return };
            let function = inspection.functions.iter().find(|f| f.path == *path);
            if let Some(source) = function.and_then(|f| f.source.as_ref()) {
                let hint = format!("Open okami's source: {}, line {}", source.file, source.line);
                if icon_button(ui, "go-to-file", &hint).clicked() {
                    let (file, line) = (source.file.clone(), source.line);
                    self.outgoing.push(request(&MaterialRequest::OpenSource { file, line }));
                }
            } else if is_function(path) && !path.contains(':') {
                let file = function.and_then(|f| f.file.clone());
                let file = file.unwrap_or_else(|| format!("{path}{FUNCTION_FILE}"));
                if !is_code && icon_button(ui, "inspect", "Open this function in an inspector of its own").clicked() {
                    self.outgoing.push(request(&MaterialRequest::Open { path: file.clone() }));
                }
                if icon_button(ui, "go-to-file", "Open the function's file in a text editor").clicked() {
                    self.outgoing.push(request(&MaterialRequest::OpenFile { path: file }));
                }
            }
        });
        self.crumbs.truncate(crumbs);
        ui.separator();
    }

    /// The Graph tab: the way back out of what was opened, then the graph
    /// (or a function's code). Returns where that starts, down the view.
    fn graph_tab(&mut self, ui: &mut Ui) -> f32 {
        if self.inspection.is_none() {
            return ui.cursor().top();
        }
        self.crumb_bar(ui);

        let top = ui.cursor().top();
        if self.code().is_some() {
            self.code_view(ui);
            return top;
        }
        let Some(mut graph) = self.graph().cloned() else {
            ui.weak("Nothing to draw: the file didn't parse (see Errors).");
            return top;
        };
        // A body's places are in its file's `[layout]` too, under its
        // node's id (`light/diffuse`).
        // As the file's text has them, saved or not (the inspection is
        // of the file as last saved), else as inspected.
        let target = self.layout_target();
        if let Some(target) = &target
            && let Some((layout, comments)) = self.places(target.file.as_deref())
        {
            graph.layout = layout_under(&layout, &target.prefix);
            // Its own comments (a body's are in the file's, by prefix).
            graph.comments = comments_under(&comments, &target.prefix);
            // Each node's place is by its name in `layout`, not as inspected.
            for node in &mut graph.nodes {
                node.position = None;
            }
        }
        let marked = if self.mode == Mode::Authored && self.crumbs.is_empty() { self.marked.clone() } else { None };
        // The view keeps its own nodes (where they were dragged): give it
        // the graph only when it changed.
        let shown = (self.identity(), marked);
        if self.stale || self.shown.as_ref() != Some(&shown) {
            let parameters = self.parameters();
            let errors = self.errors_here().to_vec();
            let functions = self.inspection.as_ref().map(|i| i.functions.clone()).unwrap_or_default();
            let blocks = self.blocks_prefix();
            let cx = GraphContext {
                parameters: &parameters,
                errors: &errors,
                marked: shown.1.as_deref(),
                functions: &functions,
                numbered: matches!(self.mode, Mode::Compiled(_)),
                editable: target.is_some(),
                blocks: blocks.as_deref(),
                // A texture graph's outputs are textures, any number, any
                // names: a node each.
                split_outputs: self.mode == Mode::Authored && self.crumbs.is_empty() && self.is_texture_graph(),
                // A material's nodes are previewed when selected, inside
                // its functions too (not in a body: one of its rounds).
                previews: self.preview_prefix().is_some(),
            };
            self.view.set_graph(&shown.0, &graph, &cx);
            self.shown = Some(shown);
            self.stale = false;
        }
        self.previews.decode_one(ui.ctx());
        if self.previews.busy() {
            ui.ctx().request_repaint();
        }
        let mut textures = PreviewTextures { previews: &mut self.previews, outgoing: &mut self.outgoing };
        let view = &mut self.view;
        view.keep_clear(self.live.covers());
        view.show(ui, &mut textures);
        for event in self.view.take_events() {
            match event {
                GraphEvent::Open { node } => {
                    if let Some(node) = graph.node(&node) {
                        self.enter(&node.clone());
                    }
                }
                GraphEvent::Moved { layout } => self.save_layout(&layout),
                event @ (GraphEvent::SetComment { .. } | GraphEvent::RemoveComment { .. }) => self.save_comment(event),
            }
        }
        top
    }

    /// The Blocks tab: the compile workstream (the selected block's
    /// details are in the Properties tab).
    fn blocks_tab(&mut self, ui: &mut Ui) {
        if self.blocks.graph().is_none() {
            ui.weak("No blocks: the file didn't parse, or its blocks couldn't be built (see Errors).");
            return;
        }
        self.blocks.keep_clear(self.live.covers());
        self.blocks.show(ui);
    }

    /// Save where the nodes are into their file's `[layout]`
    /// ([`Self::layout_target`]): the inspected file's, or a function's
    /// (read first, through the extension); not a compiled stage's.
    fn save_layout(&mut self, layout: &[(String, [f32; 2])]) {
        let Some(LayoutTarget { file, prefix }) = self.layout_target() else { return };
        let layout = layout.iter().map(|(name, at)| (format!("{prefix}{name}"), *at)).collect();
        self.change_file(file, FileChange::Layout(layout));
    }

    /// *Reset layout*: the graph shown laid out afresh, and its places
    /// taken out of its file (only its own: a body's stay).
    fn reset_layout(&mut self) {
        self.view.reset_layout();
        if let Some(LayoutTarget { file, prefix }) = self.layout_target() {
            self.change_file(file, FileChange::ResetLayout { prefix });
        }
    }

    /// Save a comment added, changed or removed in the graph shown, into
    /// its file's `[comments]` (and its place into `[layout]`), as moves
    /// are saved; in a body, its id (and the node it's on) after the body's
    /// node's (`light/why`).
    fn save_comment(&mut self, event: GraphEvent) {
        let Some(LayoutTarget { file, prefix }) = self.layout_target() else { return };
        let change = match event {
            GraphEvent::SetComment { id, text, node, at } => FileChange::SetComment {
                place: format!("{prefix}#{id}"),
                id: format!("{prefix}{id}"),
                text,
                node: node.map(|n| format!("{prefix}{n}")),
                at,
            },
            GraphEvent::RemoveComment { id } => {
                FileChange::RemoveComment { place: format!("{prefix}#{id}"), id: format!("{prefix}{id}") }
            }
            _ => return,
        };
        self.change_file(file, change);
    }

    /// Make `change` to `file` (`None`: the inspected one; else a function
    /// file, read first through the extension if it hasn't been).
    fn change_file(&mut self, file: Option<String>, change: FileChange) {
        let Some(path) = file else {
            let Some(before) = self.text.clone() else { return };
            let tables = self.tables();
            if let Some(after) = self.changed_or_error(&before, &change, &tables) {
                self.text = Some(after.clone());
                self.made(Change { file: None, before: before.clone(), after: after.clone() });
                self.post(&MaterialRequest::Edit { path: None, before, after });
            }
            return;
        };
        if self.files.contains_key(&path) {
            self.change_read(&path, &change);
            return;
        }
        // Read it, then change it (`function_text`).
        if !self.pending.iter().any(|(p, _)| *p == path) {
            self.post(&MaterialRequest::Read { path: path.clone() });
        }
        self.pending.push((path, change));
    }

    /// A change made here: kept for Ctrl+Z (a new one forgets what was
    /// undone), unsaved, drawn.
    fn made(&mut self, change: Change) {
        self.undo.push(change);
        self.redo.clear();
        self.unsaved = true;
        self.stale = true;
    }

    /// Ctrl+Z: the last change made here taken back (its file's text as it
    /// was before it), unless a text field is being typed in (its own undo).
    fn undo(&mut self) {
        if self.typing {
            return;
        }
        let Some(change) = self.undo.pop() else {
            self.post(&MaterialRequest::Log { message: "undo: nothing changed here to take back".into() });
            return;
        };
        if self.put_text(&change.file, &change.after, &change.before) {
            self.redo.push(change);
        }
    }

    /// Ctrl+Shift+Z / Ctrl+Y: the last change taken back made again.
    fn redo(&mut self) {
        if self.typing {
            return;
        }
        let Some(change) = self.redo.pop() else { return };
        if self.put_text(&change.file, &change.before, &change.after) {
            self.undo.push(change);
        }
    }

    /// Make `file`'s text `to`, if it's still `from` (as held here): an
    /// edit for the extension, and the boxes where `to` puts them. If it
    /// isn't (changed elsewhere since), the changes kept no longer apply:
    /// forgotten.
    fn put_text(&mut self, file: &Option<String>, from: &str, to: &str) -> bool {
        let held = match file {
            None => self.text.as_mut(),
            Some(path) => self.files.get_mut(path),
        };
        let Some(held) = held.filter(|held| held.as_str() == from) else {
            let file = file.as_deref().unwrap_or("the file");
            self.post(&MaterialRequest::Log {
                message: format!("undo/redo: {file} changed elsewhere since; the history is forgotten"),
            });
            self.undo.clear();
            self.redo.clear();
            return false;
        };
        *held = to.to_owned();
        self.post(&MaterialRequest::Edit { path: file.clone(), before: from.to_owned(), after: to.to_owned() });
        self.unsaved = true;
        self.changed_under();
        true
    }

    /// A file's places changed other than by moving boxes here: draw the
    /// graph again with every box where its text says (moves made here
    /// are in it, or were undone).
    fn changed_under(&mut self) {
        self.view.forget_moves();
        self.stale = true;
    }

    /// `before` with `change`, if that changes it; an error is shown.
    fn changed_or_error(&mut self, before: &str, change: &FileChange, tables: &Tables) -> Option<String> {
        match change.apply(before, tables) {
            Ok(after) => (after != before).then_some(after),
            Err(err) => {
                self.error = Some(format!("couldn't save the change: {err}"));
                None
            }
        }
    }

    /// Make `change` to function file `path`, read.
    fn change_read(&mut self, path: &str, change: &FileChange) {
        let Some(before) = self.files.get(path).cloned() else { return };
        if let Some(after) = self.changed_or_error(&before, change, &Tables::default()) {
            self.files.insert(path.to_owned(), after.clone());
            self.made(Change { file: Some(path.to_owned()), before: before.clone(), after: after.clone() });
            self.post(&MaterialRequest::Edit { path: Some(path.to_owned()), before, after });
        }
    }

    /// A function file's text, read for [`Self::change_file`]: the
    /// changes waiting for it are made now.
    fn function_text(&mut self, path: String, data: Option<String>, error: Option<String>) {
        use base64::Engine as _;
        let text = data
            .ok_or_else(|| error.unwrap_or_default())
            .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).map_err(|err| err.to_string()))
            .and_then(|bytes| String::from_utf8(bytes).map_err(|err| err.to_string()));
        let (waiting, rest): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.pending).into_iter().partition(|(p, _)| *p == path);
        self.pending = rest;
        match text {
            Ok(text) => {
                self.files.insert(path.clone(), text);
                for (_, change) in waiting {
                    self.change_read(&path, &change);
                }
            }
            Err(err) => self.error = Some(format!("couldn't read {path} to save the change: {err}")),
        }
    }

    /// Where the graph shown saves its places: the inspected file, or the
    /// last function stepped into (its file: `functions/glow.function.toml`),
    /// with `light/` before each name in node `light`'s body (`light/inner/`
    /// in a body in that). `None` in a compiled stage, or in an engine
    /// function (`engine:…`, not a file here).
    fn layout_target(&self) -> Option<LayoutTarget> {
        if self.mode != Mode::Authored || self.code().is_some() {
            return None;
        }
        let mut target = LayoutTarget { file: None, prefix: String::new() };
        for crumb in &self.crumbs {
            match crumb {
                Crumb::Body(id) => target.prefix.push_str(&format!("{id}/")),
                Crumb::Function(path, _) if path.contains(':') => return None,
                Crumb::Function(path, _) => {
                    target = LayoutTarget { file: Some(format!("{path}{FUNCTION_FILE}")), prefix: String::new() };
                }
            }
        }
        Some(target)
    }

    /// The whole graph of `file` (`None`: the inspected file's; else a
    /// function file, as [`Self::layout_target`] names it).
    /// The `[layout]` and `[comments]` of `file` (`None`: the inspected
    /// one; else a function's): from its text as edited, when there is one
    /// that reads; else as inspected.
    fn places(&self, file: Option<&str>) -> Option<Places> {
        let (text, tables) = match file {
            None => (self.text.as_deref(), self.tables()),
            Some(file) => (self.files.get(file).map(String::as_str), Tables::default()),
        };
        if let Some((layout, mut comments)) = text.and_then(|text| places_in(text, &tables)) {
            // A generator's comments on nodes only its other outputs read
            // aren't this graph's.
            if let (Some(_), Some(graph)) = (&tables.generator, self.file_graph(file)) {
                comments.retain(|c| {
                    let Some(node) = &c.node else { return true };
                    let top = node.split('/').next().unwrap_or(node);
                    top == "output" || graph.nodes.iter().any(|n| n.id == top)
                });
            }
            return Some((layout, comments));
        }
        let graph = self.file_graph(file)?;
        Some((graph.layout.clone(), graph.comments.clone()))
    }

    /// Where the inspected file keeps the graph's places: a generator
    /// file's output's generator's tables.
    fn tables(&self) -> Tables {
        match self.inspection.as_ref() {
            Some(i) if !i.output.is_empty() => Tables {
                generator: i.output.split_once('.').map(|(g, _)| g.to_owned()),
                output: i.output.split_once('.').map_or(String::new(), |(_, o)| o.to_owned()),
            },
            _ => Tables::default(),
        }
    }

    fn file_graph(&self, file: Option<&str>) -> Option<&InspectedGraph> {
        let inspection = self.inspection.as_ref()?;
        match file {
            None => inspection.graph.as_ref(),
            Some(file) => {
                let path = file.strip_suffix(FUNCTION_FILE)?;
                inspection.functions.iter().find(|f| f.path == path)?.graph.as_ref()
            }
        }
    }

    /// The name of the graph shown, for the view (the same name: the same
    /// graph, its nodes where they were left).
    fn identity(&self) -> String {
        let (path, output) = self.inspection.as_ref().map_or(("", ""), |i| (i.path.as_str(), i.output.as_str()));
        format!("{path}#{output} {:?} {:?}", self.mode, self.crumbs)
    }

    /// What the graph shown names as parameters: the material's (or the
    /// function's inputs), a called function's inputs inside it, or a
    /// compiled stage's slots.
    fn parameters(&self) -> Vec<ParamInfo> {
        let Some(inspection) = &self.inspection else { return Vec::new() };
        let Mode::Authored = self.mode else {
            let Some(compiled) = &inspection.compiled else { return Vec::new() };
            // As parameters, by their parameter's name (owner: `s0` "not
            // useful"); the field only in the tooltip.
            let values = compiled.slots.iter().map(|slot| ParamInfo {
                name: slot.field.clone(),
                label: slot_name(slot),
                ty: slot.ty.clone(),
                kind: if slot.field.starts_with('i') { "instance slot" } else { "slot" }.to_owned(),
                note: String::new(),
                value: parse_value(&slot.ty, &slot.value),
                texture: None,
            });
            let textures = compiled.textures.iter().map(|t| ParamInfo {
                name: t.field.clone(),
                label: t.parameter.clone(),
                ty: "texture".to_owned(),
                kind: "slot".to_owned(),
                note: String::new(),
                value: None,
                texture: t.default.clone(),
            });
            return values.chain(textures).collect();
        };
        let mut parameters: Vec<ParamInfo> = inspection.parameters.iter().map(param_info).collect();
        // A body sees its graph's parameters; a function's graph its inputs.
        for crumb in &self.crumbs {
            if let Crumb::Function(path, _) = crumb
                && let Some(function) = inspection.functions.iter().find(|f| f.path == *path)
            {
                parameters = function
                    .inputs
                    .iter()
                    .map(|(name, ty)| ParamInfo {
                        name: name.clone(),
                        ty: ty.clone(),
                        kind: "input".to_owned(),
                        ..ParamInfo::default()
                    })
                    .collect();
            }
        }
        parameters
    }

    fn bindings_tab(&mut self, ui: &mut Ui) {
        // Beside the preview, not under it.
        ui.set_max_width((ui.available_width() - self.live.covers()).clamp(200.0, PAGE));
        let Some(inspection) = &self.inspection else { return };
        if let Some(function) = &inspection.function {
            settings_ui::section(ui, "Inputs", None, |_| ());
            if inspection.parameters.is_empty() {
                ui.weak("None.");
            } else {
                settings_ui::card(ui, |ui| {
                    let form = Form::new(ui);
                    for p in &inspection.parameters {
                        form.row(ui, 0.0, |ui| typed(ui, &p.name, &p.ty, ""), |ui| match p.default.as_str() {
                            "" => ui.weak("required"),
                            default => ui.monospace(default).on_hover_text("What it is unless it's given"),
                        });
                    }
                });
            }
            settings_ui::section(ui, "Outputs", None, |_| ());
            settings_ui::card(ui, |ui| {
                for (name, ty) in &function.outputs {
                    ui.horizontal(|ui| typed(ui, name, ty, ""));
                }
            });
            return;
        }
        let effect = inspection.effect.is_some();
        let set = self.live.has_values();
        let about = "Changing a value changes the preview only; the file keeps its defaults.";
        let reset = settings_ui::section(ui, "Parameters", Some(about), |ui| set && ui.button("Reset").on_hover_text("Every value back to the file's").clicked());
        if reset {
            self.live.reset(None);
        }
        if inspection.parameters.is_empty() {
            ui.weak("None.");
        } else {
            settings_ui::card(ui, |ui| {
                let form = Form::new(ui);
                for p in &inspection.parameters {
                    let note = match (p.per.as_str(), p.sharp) {
                        ("instance", _) => "per instance",
                        (_, true) => "sharp pixels",
                        _ => "",
                    };
                    let default = p.value.as_ref().map(|v| v.values.clone()).filter(|v| editable(&p.ty) == Some(v.len()));
                    form.row(ui, 0.0, |ui| typed(ui, &p.name, &p.ty, note), |ui| {
                        let Some(default) = default else {
                            ui.add(egui::Label::new(RichText::new(if p.default.is_empty() { "(white)" } else { &p.default }).monospace()).truncate());
                            return;
                        };
                        let set = self.live.value(&p.name).map(<[f32]>::to_vec);
                        let mut value = set.clone().unwrap_or(default);
                        // (A material's vectors are colours, mostly; an effect's, places and speeds.)
                        let color = crate::entity::is_color(&p.name) || (!effect && p.ty != "vec2");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if set.is_some()
                                && icon_button(ui, "discard", &format!("Back to the file's {}", p.default)).clicked()
                            {
                                self.live.reset(Some(&p.name));
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                if value_editor(ui, &mut value, color) {
                                    self.live.set(&p.name, value);
                                }
                            });
                        });
                    });
                }
            });
        }
        if effect {
            return; // (its functions' WGSL is all there is)
        }
        let Some(compiled) = &inspection.compiled else {
            return;
        };
        let about = "What the shared shader reads from this material, by parameter (hover for its field).";
        settings_ui::section(ui, "Slots", Some(about), |_| ());
        if compiled.slots.is_empty() && compiled.textures.is_empty() {
            ui.weak("None.");
            return;
        }
        settings_ui::card(ui, |ui| {
            let form = Form::new(ui);
            let value = |ui: &mut Ui, text: &str| {
                ui.add(egui::Label::new(RichText::new(text).monospace()).truncate());
            };
            for slot in &compiled.slots {
                let per = if slot.field.starts_with('i') { ", per instance" } else { "" };
                let field = format!("the shader's {}{per}", slot.field);
                form.row(ui, 0.0, |ui| typed(ui, &slot_name(slot), &slot.ty, &field), |ui| value(ui, &slot.value));
            }
            for texture in &compiled.textures {
                let field = format!("the shader's {}", texture.field);
                let shown = texture.default.as_deref().unwrap_or("(white)");
                form.row(ui, 0.0, |ui| typed(ui, &texture.parameter, "texture", &field), |ui| value(ui, shown));
            }
        });
    }

    fn shader_tab(&mut self, ui: &mut Ui) {
        if self.domain() == "texture" {
            ui.weak(
                "A texture graph isn't a shader: it's baked on the CPU when the content builds, a texture at a \
                 time (each node a block making its texture: see Blocks), and saved as a texture (@textures/, \
                 shared by every graph that makes the same one). Its preview shows it.",
            );
            return;
        }
        if self.domain() == "geometry" {
            ui.weak(
                "A mesh graph isn't a shader: it's built once when the content builds (each node a block: numbers \
                 computed, primitives making their mesh; see Blocks), and saved as a mesh (@meshes/, shared by \
                 every output making the same one). Its preview shows it in clay.",
            );
            return;
        }
        let Some(compiled) = self.inspection.as_ref().and_then(|i| i.compiled.clone()) else {
            ui.weak("Not compiled (see Errors).");
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("@shaders/{}", compiled.key)).monospace().weak());
            settings_ui::info(
                ui,
                "The shader is shared by every material that computes the same thing, so its slots are \
                 numbered, not named. The comments are this material's names.",
            );
            if compiled.shared_with.is_empty() {
                ui.weak("Not shared").on_hover_text("No other material has this shader (as of the last build)");
            } else {
                ui.weak("Shared with");
                for path in &compiled.shared_with {
                    if ui.link(path).on_hover_text("Inspect it").clicked() {
                        self.post(&MaterialRequest::Open { path: path.clone() });
                    }
                }
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::CollapsingHeader::new("Canonical graph").show(ui, |ui| {
                ui.weak("What the shader's key is the hash of.");
                ui.add(egui::Label::new(RichText::new(&compiled.text).monospace()).selectable(true));
            });
            let text = annotate_wgsl(&compiled.wgsl, &compiled.slots, &compiled.textures);
            ui.add(code_text::code(ui, &text));
        });
    }

    fn errors_tab(&mut self, ui: &mut Ui) {
        let Some(inspection) = &self.inspection else { return };
        if inspection.errors.is_empty() {
            ui.weak("No errors.");
            return;
        }
        let mut show = None;
        ui.set_max_width((ui.available_width() - self.live.covers()).max(200.0));
        for error in &inspection.errors {
            settings_ui::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(ui.visuals().error_fg_color, icon("error").to_string());
                    ui.vertical(|ui| {
                        if let Some(node) = &error.node {
                            let at = match &error.input {
                                Some(input) => format!("{node}.{input}"),
                                None => node.clone(),
                            };
                            if ui.link(RichText::new(at).monospace()).on_hover_text("Show it in the graph").clicked() {
                                show = Some(node.clone());
                            }
                        }
                        ui.add(egui::Label::new(&error.message).wrap());
                    });
                });
            });
            ui.add_space(2.0);
        }
        if let Some(node) = show {
            self.tab = Tab::Graph;
            self.mode = Mode::Authored;
            self.crumbs.clear();
            self.marked = Some(node);
        }
    }
}

/// `(x: vec3, k: f32) → y: vec3`.
/// `text` (a generator or function file) with `layout`'s entries in its
/// `layout` table (where `tables` says; made at the end if there's none;
/// other entries kept), everything else as written.
fn with_layout(text: &str, tables: &Tables, layout: &[(String, [f32; 2])]) -> Result<String, String> {
    let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    let table = tables.get_mut(&mut doc, "layout")?;
    for (name, [x, y]) in layout {
        let name = tables.in_file(name);
        // A parameter's copy (`tint@base.a`) replaces where the parameter
        // was saved when it was drawn once (`tint`).
        if let Some((copied, _)) = name.split_once('@') {
            table.remove(copied);
        }
        let same = table.get(&name).and_then(|item| item.as_array()).is_some_and(|old| {
            let at: Vec<f64> = old.iter().filter_map(|v| v.as_float().or(v.as_integer().map(|i| i as f64))).collect();
            at == [f64::from(*x), f64::from(*y)]
        });
        if !same {
            let at: toml_edit::Array = [f64::from(*x), f64::from(*y)].into_iter().collect();
            table.insert(&name, toml_edit::value(at));
        }
    }
    Ok(doc.to_string())
}

/// `text` with comment `id` in its `comments` table set to `(text, node)`
/// (an inline table; the table made at the end if there's none), or
/// removed.
fn with_comment(text: &str, tables: &Tables, id: &str, comment: Option<(&String, Option<&str>)>) -> Result<String, String> {
    let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    let table = tables.get_mut(&mut doc, "comments")?;
    match comment {
        Some((body, node)) => {
            let mut fields = toml_edit::InlineTable::new();
            fields.insert("text", body.as_str().into());
            if let Some(node) = node {
                fields.insert("node", tables.in_file(node).into());
            }
            table.insert(id, toml_edit::value(fields));
        }
        None => {
            table.remove(id);
        }
    }
    tables.drop_if_empty(&mut doc, "comments");
    Ok(doc.to_string())
}

/// `text` without `layout` entry `name` (if it has it).
fn without_layout(text: &str, tables: &Tables, name: &str) -> Result<String, String> {
    let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    if tables.get(&doc, "layout").is_some() {
        tables.get_mut(&mut doc, "layout")?.remove(&tables.in_file(name));
    }
    Ok(doc.to_string())
}

/// `text` without the `layout` entries of the graph under `prefix`
/// (`light/`, a body's; `""` the file's own), keeping a body's inside; the
/// table goes when nothing's left.
fn without_layout_under(text: &str, tables: &Tables, prefix: &str) -> Result<String, String> {
    let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    if tables.get(&doc, "layout").is_some() {
        let table = tables.get_mut(&mut doc, "layout")?;
        table.retain(|name, _| name.strip_prefix(prefix).is_none_or(|rest| rest.contains('/')));
        tables.drop_if_empty(&mut doc, "layout");
    }
    Ok(doc.to_string())
}

/// The comments of the graph under `prefix` (`light/`, a body's; `""` the
/// file's own), without it: not those of a body inside.
fn comments_under(comments: &[InspectedComment], prefix: &str) -> Vec<InspectedComment> {
    comments
        .iter()
        .filter_map(|c| {
            let id = c.id.strip_prefix(prefix)?;
            (!id.contains('/')).then(|| InspectedComment {
                id: id.to_owned(),
                text: c.text.clone(),
                node: c.node.as_ref().map(|n| n.strip_prefix(prefix).unwrap_or(n).to_owned()),
            })
        })
        .collect()
}

/// A name and, before it, its type's icon (as on the graph's pins); `note`
/// is said on hovering it, after the type.
fn typed(ui: &mut Ui, name: &str, ty: &str, note: &str) {
    okami_ui::type_icon(ui, ty);
    let tip = if note.is_empty() { format!("{name}: {ty}") } else { format!("{name}: {ty}\n{note}") };
    settings_ui::name(ui, name, &tip, false);
}

/// The entries of `layout` under `prefix` (`light/`), without it.
/// A file's `[layout]` entries (name, place; in order) and its
/// `[comments]`.
type Places = (Vec<(String, [f32; 2])>, Vec<InspectedComment>);

/// A file's `layout` (in order) and `comments` (where `tables` says), read
/// from its text, named as the graph names them; `None` if it doesn't
/// parse.
fn places_in(text: &str, tables: &Tables) -> Option<Places> {
    let doc = text.parse::<toml_edit::DocumentMut>().ok()?;
    let number = |v: &toml_edit::Value| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)).map(|f| f as f32);
    let mut layout = Vec::new();
    if let Some(table) = tables.get(&doc, "layout") {
        for (name, item) in table.iter() {
            let Some(array) = item.as_array() else { continue };
            let xy: Vec<f32> = array.iter().filter_map(number).collect();
            if let (&[x, y], Some(name)) = (&xy[..], tables.in_graph(name)) {
                layout.push((name, [x, y]));
            }
        }
    }
    let mut comments = Vec::new();
    if let Some(table) = tables.get(&doc, "comments") {
        for (id, item) in table.iter() {
            let Some(fields) = item.as_table_like() else { continue };
            let Some(text) = fields.get("text").and_then(|t| t.as_str()) else { continue };
            let node = match fields.get("node").and_then(|n| n.as_str()) {
                Some(node) => match tables.in_graph(node) {
                    Some(node) => Some(node),
                    None => continue, // on another output
                },
                None => None,
            };
            comments.push(InspectedComment { id: id.to_owned(), text: text.to_owned(), node });
        }
    }
    Some((layout, comments))
}

/// How tall an effect's tracks are, until dragged (points).
const EFFECT_TRACKS: f32 = 240.0;
/// How much room the Graph tab's tools take beside the tabs, at least.
const GRAPH_TOOLS: f32 = 230.0;
/// How wide the settings' columns get.
const PAGE: f32 = 520.0;
/// How big a tool's icon is (points).
const TAB_ICON: f32 = 15.0;

/// Codicon `name`'s glyph (`?` if the font lacks it).
fn icon(name: &str) -> char {
    icons::by_name(name).unwrap_or('?')
}

/// Which time a place in code is reached (from 0), to change.
pub(crate) fn nth_time(ui: &mut Ui, time: &mut u32) {
    let mut nth = *time + 1;
    let count = egui::DragValue::new(&mut nth).range(1..=999).speed(0.05).custom_formatter(|n, _| ordinal(n as u32));
    ui.add(count.custom_parser(|t| t.trim_end_matches(char::is_alphabetic).parse().ok()))
        .on_hover_text("This code runs more than once (a loop, or a helper): which time to show");
    *time = nth.max(1) - 1;
}

/// `1st`, `2nd`, `11th`.
fn ordinal(n: u32) -> String {
    let end = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

/// A button showing Codicon `name`, saying `tip` on hover.
fn icon_button(ui: &mut Ui, name: &str, tip: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(icon(name).to_string()).size(TAB_ICON)).frame(false)).on_hover_text(tip)
}

fn layout_under(layout: &[(String, [f32; 2])], prefix: &str) -> Vec<(String, [f32; 2])> {
    layout.iter().filter_map(|(name, at)| Some((name.strip_prefix(prefix)?.to_owned(), *at))).collect()
}

fn signature(function: &okami_protocol::material::InspectedFunction) -> String {
    let list =
        |items: &[(String, String)]| items.iter().map(|(n, t)| format!("{n}: {t}")).collect::<Vec<_>>().join(", ");
    format!("({}) → {}", list(&function.inputs), list(&function.outputs))
}

fn request(request: &MaterialRequest) -> String {
    serde_json::to_string(request).unwrap_or_default()
}

/// Whether an op names a function (a path) rather than a built-in op.
fn is_function(op: &str) -> bool {
    op.contains('/') || op.contains(':')
}

// ---- the shader, with this material's names ---------------------------------------------

/// What a slot holds, by this material's names: `base_color`, or for an
/// input a call left to its default `lit.power (default)`.
fn slot_name(slot: &InspectedSlot) -> String {
    match (&slot.parameter, &slot.default_of) {
        (Some(name), _) => name.clone(),
        (None, Some(input)) => format!("{input} (default)"),
        (None, None) => "?".to_owned(),
    }
}

/// `wgsl` with this material's names in comments: each slot's field in
/// `struct Material`/`struct Instance` (`s0: vec3<f32>,  // base_color =
/// [0.12, 0.12, 0.16]`), and each read of a slot or a texture
/// (`material.s0/* base_color */`, `texture0/* albedo */`). The shared
/// shader's own text is numbered.
fn annotate_wgsl(wgsl: &str, slots: &[InspectedSlot], textures: &[InspectedTexture]) -> String {
    let mut names: HashMap<String, String> = slots.iter().map(|s| (s.field.clone(), slot_name(s))).collect();
    names.extend(textures.iter().map(|t| (t.field.clone(), t.parameter.clone())));
    let mut out = String::with_capacity(wgsl.len() * 2);
    for line in wgsl.lines() {
        // A field: `    s0: vec3<f32>,`.
        let trimmed = line.trim_start();
        let field = trimmed.split_once(':').map(|(f, _)| f);
        if let Some(slot) = field.and_then(|f| slots.iter().find(|s| s.field == f))
            && trimmed.ends_with(',')
        {
            out.push_str(&format!("{line}  // {} = {}\n", slot_name(slot), slot.value));
            continue;
        }
        out.push_str(&annotate_reads(line, &names));
        out.push('\n');
    }
    out
}

/// Each read of a slot (`material.s0`, `inst.i1`) or a texture
/// (`texture0`) followed by its name in a comment. Whole identifiers only
/// (`s1` isn't `s10`).
fn annotate_reads(line: &str, names: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.char_indices().peekable();
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    while let Some((at, c)) = chars.next() {
        if !ident(c) {
            out.push(c);
            continue;
        }
        let mut end = at + c.len_utf8();
        while let Some(&(k, c)) = chars.peek() {
            if !ident(c) {
                break;
            }
            end = k + c.len_utf8();
            chars.next();
        }
        let word = &line[at..end];
        out.push_str(word);
        let before = &line[..at];
        let slot = before.ends_with("material.") || before.ends_with("inst.");
        let texture = word.starts_with("texture") && word[7..].chars().all(|c| c.is_ascii_digit()) && word.len() > 7;
        if (slot || texture)
            && let Some(name) = names.get(word)
        {
            out.push_str(&format!("/* {name} */"));
        }
    }
    out
}

// ---- the graph's parameters and textures ----------------------------------------------

/// A material's parameter (or a function's input) for the graph view.
fn param_info(p: &InspectedParameter) -> ParamInfo {
    ParamInfo {
        name: p.name.clone(),
        ty: p.ty.clone(),
        kind: match p.per.as_str() {
            "instance" => "instance parameter",
            "input" => "input",
            _ => "parameter",
        }
        .to_owned(),
        note: String::new(),
        label: String::new(),
        value: p.value.clone(),
        texture: (p.ty == "texture" && !p.default.is_empty()).then(|| p.default.clone()),
    }
}

/// A value as a slot writes it (`[1.0, 0.5, 0.0]`, `0.5`, `true`).
fn parse_value(ty: &str, text: &str) -> Option<InspectedValue> {
    let text = text.trim().trim_start_matches('[').trim_end_matches(']');
    let values = text
        .split(',')
        .map(|v| match v.trim() {
            "true" => Some(1.0),
            "false" => Some(0.0),
            v => v.parse().ok(),
        })
        .collect::<Option<Vec<f32>>>()?;
    Some(InspectedValue { ty: ty.to_owned(), values })
}

/// Textures for the graph view: the content folder's files, read by the
/// extension (`read` → `bytes`) and decoded by the preview cache, once each.
struct PreviewTextures<'a> {
    previews: &'a mut Previews,
    outgoing: &'a mut Vec<String>,
}

impl Textures for PreviewTextures<'_> {
    fn texture(&mut self, path: &str) -> Option<(egui::TextureId, egui::Vec2)> {
        // Read once (the time isn't known here; Refresh reads them again).
        if self.previews.get(path).is_none() && self.previews.request(path, 0.0) {
            self.outgoing.push(request(&MaterialRequest::Read { path: path.to_owned() }));
        }
        match self.previews.get(path)? {
            Preview::Image { texture, .. } => Some((texture.id(), texture.size_vec2())),
            _ => None,
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    const INSPECTION: &str = r#"{"type":"inspection","inspection":{
        "path":"materials/lit.material.toml","domain":"mesh","blend":"opaque",
        "parameters":[{"name":"tint","ty":"vec3","default":"[1.0, 0.5, 0.0]","value":{"ty":"vec3","values":[1.0,0.5,0.0]},"per":"material"},
                      {"name":"albedo","ty":"texture","default":"textures/brick.png","per":"material"}],
        "graph":{"nodes":[
            {"id":"pre","op":"functions/glow","inputs":[{"name":"x","ty":"vec3","source":"tint","from":{"kind":"parameter","name":"tint"}}],
             "outputs":[{"name":"y","ty":"vec3"},{"name":"z","ty":"f32"}],"stages":["vertex"]},
            {"id":"lifted","op":"interpolate","inputs":[{"name":"value","ty":"vec3","source":"pre.y","from":{"kind":"node","node":"pre","output":"y"}}],
             "outputs":[{"name":"out","ty":"vec3"}],"stages":["fragment"]},
            {"id":"texel","op":"sample","inputs":[{"name":"texture","ty":"texture","source":"albedo","from":{"kind":"parameter","name":"albedo"}},
                                                  {"name":"uv","ty":"vec2","source":"uv","from":{"kind":"stage","name":"uv"}}],
             "outputs":[{"name":"out","ty":"vec4"}],"stages":["fragment"]},
            {"id":"base","op":"mul","inputs":[{"name":"a","ty":"vec3","source":"lifted","from":{"kind":"node","node":"lifted","output":"out"}},
                                              {"name":"b","ty":"vec3","source":"texel.rgb","from":{"kind":"node","node":"texel","output":"out","path":["rgb"]}}],
             "outputs":[{"name":"out","ty":"vec3"}],"stages":["fragment"],"position":[500.0,40.0]}],
          "outputs":[{"name":"color","ty":"vec3","source":"base","from":{"kind":"node","node":"base","output":"out"}},
                     {"name":"opacity","ty":"f32","source":"0.5","from":{"kind":"constant","value":{"ty":"f32","values":[0.5]}}}]},
        "functions":[{"path":"functions/glow","inputs":[["x","vec3"]],"outputs":[["y","vec3"],["z","f32"]],
          "graph":{"nodes":[{"id":"output.y","op":"mul","inputs":[{"name":"a","source":"x","from":{"kind":"parameter","name":"x"}},
                                                                 {"name":"b","source":"2.0","from":{"kind":"constant","value":{"ty":"f32","values":[2.0]}}}],
                             "outputs":[{"name":"out","ty":"vec3"}]}],
                   "outputs":[{"name":"y","source":"output.y","from":{"kind":"node","node":"output.y","output":"out"}},
                              {"name":"z","source":"1.0","from":{"kind":"constant","value":{"ty":"f32","values":[1.0]}}}]}}],
        "compiled":{"key":"0123456789abcdef","text":"domain mesh\n","wgsl":"fn fs_main() {}",
          "stages":[["fragment",{"nodes":[{"id":"v0","op":"mul","inputs":[{"name":"a","ty":"vec3","source":"s0","from":{"kind":"parameter","name":"s0"}}],
                                           "outputs":[{"name":"out","ty":"vec3"}]}],
                                 "outputs":[{"name":"color","source":"v0","from":{"kind":"node","node":"v0","output":"out"}}]}]],
          "slots":[{"field":"s0","ty":"vec3","parameter":"tint","value":"[1.0, 0.5, 0.0]"}],
          "textures":[{"field":"texture0","parameter":"albedo","default":"textures/brick.png"}],"shared_with":["materials/twin.material.toml"]},
        "errors":[]}}"#;

    fn frame(ctx: &egui::Context, app: &mut MaterialInspector) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui));
        out.textures_delta.clear();
    }

    fn frame_with(ctx: &egui::Context, app: &mut MaterialInspector, events: Vec<egui::Event>) {
        let input = egui::RawInput { events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| app.ui(ui));
        out.textures_delta.clear();
    }

    /// A mouse drag from `from` to `to`, a frame per step.
    fn drag(ctx: &egui::Context, app: &mut MaterialInspector, from: egui::Pos2, to: egui::Pos2) {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(ctx, app, vec![egui::Event::PointerMoved(from)]);
        frame_with(ctx, app, vec![button(from, true)]);
        for k in 1..=10 {
            frame_with(ctx, app, vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 10.0))]);
        }
        frame_with(ctx, app, vec![button(to, false)]);
        frame(ctx, app);
    }

    /// The inspection with blocks: a workstream with a root and node
    /// `base`'s block.
    fn with_blocks() -> String {
        let mut message: serde_json::Value = serde_json::from_str(INSPECTION).unwrap();
        let block = |id: &str, path: &str, parent: Option<&str>| {
            serde_json::json!({"id": id, "label": path, "path": path, "type_name": "okami_asset::graph::blocks::NodeBlock",
                "parent": parent, "children": [], "order": 0, "interfaces": [], "doc": format!("block {path}")})
        };
        message["inspection"]["blocks"] = serde_json::json!({"revision": 1, "workstreams": [{"id": 1, "label": "lit", "realtime": false, "root": "r",
            "blocks": [block("r", "", None), block("b", "base", Some("r"))], "links": [], "mail_links": []}],
            "mail_links": []});
        message.to_string()
    }

    #[test]
    fn the_selected_nodes_block_is_shown_in_the_properties_tab_and_in_blocks() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        app.receive(&with_blocks());
        frame(&ctx, &mut app);
        assert_eq!(app.blocks_prefix().as_deref(), Some(""), "the file's own graph");
        assert_eq!(app.block_id("base").as_deref(), Some("b"));
        assert_eq!(app.view.selected_block(), None);
        let told = |app: &mut MaterialInspector| -> Vec<String> {
            app.take_outgoing().into_iter().filter(|m| m.starts_with(r#"{"type":"block""#)).collect()
        };
        assert_eq!(told(&mut app), [r#"{"type":"block","block":null}"#], "nothing selected yet");

        app.view.select_node("base");
        assert_eq!(app.view.selected_block(), Some("base"));
        frame(&ctx, &mut app);
        assert_eq!(app.blocks.selected(), Some("b"), "selected in Blocks too");
        assert_eq!(
            told(&mut app),
            [r#"{"type":"block","block":"b"}"#],
            "its details in the Properties tab"
        );
        assert_eq!(app.live.shown(), &Showing::Node("base".into()), "and the node previewed");
        frame(&ctx, &mut app);
        assert!(told(&mut app).is_empty(), "told once");
        app.tab = Tab::Blocks;
        frame(&ctx, &mut app);
        assert!(told(&mut app).is_empty(), "the same block");
        assert_eq!(app.live.shown(), &Showing::All, "no node in Blocks");
        // A link's other end clicked in the Properties tab: that block, in
        // Blocks.
        app.tab = Tab::Graph;
        app.receive(r#"{"type":"select_block","block":"r"}"#);
        assert_eq!((app.tab, app.blocks.selected()), (Tab::Blocks, Some("r")));
        frame(&ctx, &mut app);
        assert_eq!(told(&mut app), [r#"{"type":"block","block":"r"}"#]);

        // A function opened from it has no blocks of its own; a compiled
        // stage none.
        app.tab = Tab::Graph;
        app.crumbs = vec![Crumb::Function("functions/glow".into(), "lit".into())];
        assert_eq!(app.blocks_prefix(), None);
        app.crumbs = vec![Crumb::Body("light".into())];
        assert_eq!(app.blocks_prefix().as_deref(), Some("light/"));
        app.crumbs.clear();
        app.mode = Mode::Compiled(0);
        assert_eq!(app.blocks_prefix(), None);

        // An inspection without blocks (an older builder): none.
        app.receive(INSPECTION);
        assert!(app.blocks.graph().is_none());
    }

    #[test]
    fn shows_every_tab_and_opens_functions() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        frame(&ctx, &mut app);
        app.receive(r#"{"type":"busy"}"#);
        app.receive(INSPECTION);
        assert!(!app.busy);
        for tab in [Tab::Graph, Tab::Bindings, Tab::Shader, Tab::Errors] {
            app.tab = tab;
            frame(&ctx, &mut app);
        }
        app.tab = Tab::Graph;

        let pre = app.graph().unwrap().node("pre").unwrap().clone();
        app.enter(&pre);
        assert_eq!(app.crumbs, [Crumb::Function("functions/glow".into(), "pre".into())]);
        assert!(app.graph().unwrap().node("output.y").is_some());
        frame(&ctx, &mut app);
        // A node inside it, selected: previewed as `pre` computes it.
        assert_eq!(app.preview_prefix().as_deref(), Some("pre/"));
        app.take_outgoing();
        app.view.select_node("output.y");
        frame(&ctx, &mut app);
        let told = app.take_outgoing();
        assert!(told.iter().any(|m| m == r#"{"type":"preview","command":{"type":"show","node":"pre/output.y"}}"#), "{told:?}");
        // A body, or a compiled stage: nothing previewed there.
        app.crumbs.push(Crumb::Body("each".into()));
        assert_eq!(app.preview_prefix(), None);
        app.crumbs.pop();
        // A built-in op opens nothing.
        let mul = app.graph().unwrap().node("output.y").unwrap().clone();
        app.enter(&mul);
        assert_eq!(app.crumbs.len(), 1);

        // Unless okami's Rust for it came along.
        let rust = r#""functions":[{"path":"mul","code":"pub fn mul() {}\n","graph":{"nodes":[]},"source":{"file":"crates/a/src/b.rs","line":7}},"#;
        app.receive(&INSPECTION.replace(r#""functions":["#, rust));
        app.enter(&mul);
        assert_eq!(app.code(), Some("pub fn mul() {}\n"));
        frame(&ctx, &mut app);
        app.crumbs.pop();

        // The same material again keeps the place; it can't resolve any
        // more once the function's gone.
        app.receive(INSPECTION);
        assert_eq!(app.crumbs.len(), 1);
        app.receive(&INSPECTION.replace(r#""path":"functions/glow""#, r#""path":"functions/other""#));
        assert!(app.crumbs.is_empty());

        // The function in code: the call seen until a variable's picked.
        const CODE: &str = r#"[{"path":"functions/glow","graph":{"nodes":[],"outputs":[]},"code":"let é = a;\nlet b = é;","variables":[
            {"id":"glow:é#0","start":4,"end":6},{"id":"glow:b#0","start":15,"end":16,"repeats":true}]}]"#;
        let mut coded: serde_json::Value = serde_json::from_str(INSPECTION).unwrap();
        coded["inspection"]["functions"] = serde_json::from_str(CODE).unwrap();
        app.receive(&coded.to_string());
        app.enter(&pre);
        app.tab = Tab::Graph;
        let told = |app: &mut MaterialInspector| {
            frame(&ctx, app);
            match app.live.shown() {
                Showing::Node(node) => Some(node.clone()),
                Showing::All => None,
            }
        };
        assert_eq!(told(&mut app).as_deref(), Some("pre"));
        let pick = |app: &MaterialInspector, id: &str, time| Some(PickedVariable { crumbs: app.crumbs.clone(), id: id.into(), time });
        app.variable = pick(&app, "glow:é#0", 0);
        assert_eq!(told(&mut app).as_deref(), Some("pre/glow:é#0"));
        app.variable = pick(&app, "glow:b#0", 2);
        assert_eq!(told(&mut app).as_deref(), Some("pre/glow:b#0@2"));
        // Edited, it's gone: the call again.
        app.receive(&coded.to_string().replace("glow:b#0", "glow:c#0"));
        assert_eq!(told(&mut app).as_deref(), Some("pre"));
        assert_eq!([1, 2, 3, 11, 12, 21, 113].map(ordinal), ["1st", "2nd", "3rd", "11th", "12th", "21st", "113th"]);
        app.receive(INSPECTION);
        app.crumbs.clear();

        app.mode = Mode::Compiled(0);
        assert!(app.graph().unwrap().node("v0").is_some());
        frame(&ctx, &mut app);
    }

    #[test]
    fn shows_a_function() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        app.receive(r#"{"type":"inspection","inspection":{"path":"functions/shade.function.toml",
            "function":{"path":"functions/shade","inputs":[["x","vec3"],["k","f32"]],"outputs":[["y","vec3"]]},
            "parameters":[{"name":"x","ty":"vec3","default":"","per":"input"},{"name":"k","ty":"f32","default":"2.0","per":"input"}],
            "graph":{"nodes":[{"id":"g","op":"functions/glow","inputs":[{"name":"x","source":"x"}]}],
                     "outputs":[{"name":"y","source":"g.y","link":"g"}]},
            "functions":[{"path":"functions/glow","inputs":[["x","vec3"]],"outputs":[["y","vec3"]],
              "graph":{"nodes":[],"outputs":[{"name":"y","source":"x"}]}}]}}"#);
        assert!(app.is_function());
        assert_eq!(
            signature(app.inspection.as_ref().unwrap().function.as_ref().unwrap()),
            "(x: vec3, k: f32) → y: vec3"
        );
        for tab in [Tab::Graph, Tab::Bindings, Tab::Shader, Tab::Errors] {
            app.tab = tab;
            frame(&ctx, &mut app);
        }
        app.tab = Tab::Graph;
        let g = app.graph().unwrap().node("g").unwrap().clone();
        app.enter(&g);
        assert_eq!(app.crumbs, [Crumb::Function("functions/glow".into(), "g".into())]);
        frame(&ctx, &mut app);
    }

    #[test]
    fn moving_nodes_saves_the_layout_keeping_the_file() {
        let text = "# a brick\ndomain = \"mesh\" # comment kept\n\n[layout]\nkeep = [1.0, 2.0]\nbase = [0.0, 0.0]\n";
        let after = with_layout(text, &Tables::default(), &[("base".into(), [10.0, -5.0]), ("base.b".into(), [3.0, 4.0])]).unwrap();
        assert_eq!(
            after,
            "# a brick\ndomain = \"mesh\" # comment kept\n\n[layout]\nkeep = [1.0, 2.0]\nbase = [10.0, -5.0]\n\"base.b\" = [3.0, 4.0]\n"
        );
        // What the file can read back: `base.b` a name, not a table.
        let made = with_layout("domain = \"mesh\"\n", &Tables::default(), &[("uv.x".into(), [1.0, 2.0])]).unwrap();
        assert!(made.ends_with("[layout]\n\"uv.x\" = [1.0, 2.0]\n"), "{made}");
        let read: toml_edit::DocumentMut = made.parse().unwrap();
        assert!(read["layout"]["uv.x"].is_array());
        assert!(with_layout("layout = 3\n", &Tables::default(), &[("a".into(), [0.0, 0.0])]).is_err());
        // A parameter's copies take over its old single place.
        let copied = with_layout("[layout]\ntint = [1.0, 2.0]\n", &Tables::default(), &[("tint@base.a".into(), [3.0, 4.0])]).unwrap();
        assert_eq!(copied, "[layout]\n\"tint@base.a\" = [3.0, 4.0]\n");

        // The view's move: an edit, from the text it was given.
        let mut app = MaterialInspector::new();
        let message = serde_json::json!({"type": "inspection", "inspection": serde_json::from_str::<serde_json::Value>(INSPECTION).unwrap()["inspection"], "text": text});
        app.receive(&message.to_string());
        app.take_outgoing(); // what it said at first
        app.save_layout(&[("base".into(), [0.0, 0.0])]);
        assert_eq!(app.take_outgoing(), Vec::<String>::new(), "where it already is: nothing to save");
        app.save_layout(&[("base".into(), [10.0, -5.0])]);
        let sent: serde_json::Value = serde_json::from_str(&app.take_outgoing()[0]).unwrap();
        assert_eq!((sent["type"].as_str(), sent["before"].as_str()), (Some("edit"), Some(text)));
        assert!(sent["after"].as_str().unwrap().contains("base = [10.0, -5.0]"));
        // In a body: under its node's id, and read back from there.
        app.crumbs = vec![Crumb::Body("light".into())];
        app.save_layout(&[("diffuse".into(), [7.0, 8.0])]);
        let sent: serde_json::Value = serde_json::from_str(&app.take_outgoing()[0]).unwrap();
        assert!(sent["after"].as_str().unwrap().contains("\"light/diffuse\" = [7.0, 8.0]"));
        let root = [("light/diffuse".to_owned(), [7.0, 8.0]), ("light".to_owned(), [1.0, 2.0])];
        assert_eq!(layout_under(&root, "light/"), [("diffuse".to_owned(), [7.0, 8.0])]);
        // Inside a function's graph: its own file, read first, then edited.
        app.crumbs = vec![Crumb::Function("functions/glow".into(), "lit".into()), Crumb::Body("each".into())];
        app.save_layout(&[("scaled".into(), [3.0, 4.0])]);
        app.save_layout(&[("scaled".into(), [5.0, 6.0])]);
        assert_eq!(app.take_outgoing(), [r#"{"type":"read","path":"functions/glow.function.toml"}"#], "read once");
        let glow = "[outputs]\ny = \"vec3\"\n";
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(glow);
        app.receive(
            &serde_json::json!({"type": "bytes", "path": "functions/glow.function.toml", "mtime": 1.0, "data": data})
                .to_string(),
        );
        let sent: Vec<serde_json::Value> =
            app.take_outgoing().iter().map(|m| serde_json::from_str(m).unwrap()).collect();
        assert_eq!(sent.len(), 2, "each move saved: {sent:?}");
        assert_eq!(sent[0]["path"], "functions/glow.function.toml");
        assert_eq!(sent[0]["before"], glow);
        assert!(sent[1]["after"].as_str().unwrap().ends_with("[layout]\n\"each/scaled\" = [5.0, 6.0]\n"));
        // The next move: no reading again.
        app.save_layout(&[("scaled".into(), [7.0, 8.0])]);
        assert!(app.take_outgoing()[0].starts_with(r#"{"type":"edit","path":"functions/glow.function.toml""#));
        // An engine function (not a file here), or a compiled stage: not saved.
        app.crumbs = vec![Crumb::Function("engine:functions/lambert".into(), "lit".into())];
        app.save_layout(&[("base".into(), [99.0, 99.0])]);
        assert_eq!(app.take_outgoing(), Vec::<String>::new());
        app.crumbs.clear();
        app.mode = Mode::Compiled(0);
        app.save_layout(&[("base".into(), [99.0, 99.0])]);
        assert_eq!(app.take_outgoing(), Vec::<String>::new());
    }

    /// A generator file's output: its places and comments in its
    /// generator's tables, its output box saved as `output.<output>`, its
    /// other outputs' left alone.
    #[test]
    fn a_generator_outputs_places_go_in_its_generators_tables() {
        let text = "[generators.rock.nodes]\nface = { op = \"step\", edge = 0.5, x = \"uv.x\" }\n\n\
                    [generators.rock.layout]\nface = [1.0, 2.0]\n\"output.normal\" = [9.0, 9.0]\n\n\
                    [generators.rock.comments]\nwhat = { text = \"rock\" }\nn = { text = \"normal\", node = \"output.normal\" }\n\
                    a = { text = \"albedo\", node = \"output.albedo.value\" }\nb = { text = \"bare\", node = \"output\" }\n\n\
                    [generators.rock.outputs.albedo]\nvalue = \"face\"\n";
        let tables = Tables { generator: Some("rock".into()), output: "albedo".into() };
        let (layout, comments) = places_in(text, &tables).unwrap();
        assert_eq!(layout, [("face".to_owned(), [1.0, 2.0])], "not the normal's box");
        let on: Vec<_> = comments.iter().map(|c| (c.id.as_str(), c.node.as_deref())).collect();
        assert_eq!(on, [("what", None), ("a", Some("output"))], "a bare `output` says no output: not shown");

        let moved = with_layout(text, &tables, &[("output".into(), [5.0, 6.0]), ("face".into(), [3.0, 4.0])]).unwrap();
        let doc: toml_edit::DocumentMut = moved.parse().unwrap();
        let layout = &doc["generators"]["rock"]["layout"];
        assert_eq!(layout["output.albedo"].as_array().unwrap().len(), 2);
        assert_eq!(layout["face"][0].as_float(), Some(3.0));
        assert!(layout.get("output.normal").is_some(), "kept");
        assert!(moved.contains("[generators.rock.outputs.albedo]\nvalue = \"face\""), "the rest as written");

        let noted = FileChange::SetComment { id: "why".into(), place: "#why".into(), text: "here".into(), node: Some("output".into()), at: None }
            .apply(text, &tables)
            .unwrap();
        let doc: toml_edit::DocumentMut = noted.parse().unwrap();
        assert_eq!(doc["generators"]["rock"]["comments"]["why"]["node"].as_str(), Some("output.albedo"));
        // A generator with no layout yet: made, under it.
        let bare = "[generators.sky.outputs.material]\nop = \"material\"\ndomain = \"sky\"\ncolor = [0.0, 0.0, 1.0]\n";
        let sky = Tables { generator: Some("sky".into()), output: "material".into() };
        let made = with_layout(bare, &sky, &[("output".into(), [1.0, 1.0])]).unwrap();
        let doc: toml_edit::DocumentMut = made.parse().unwrap();
        assert!(doc["generators"]["sky"]["layout"].get("output.material").is_some(), "{made}");
        assert!(without_layout_under(&made, &sky, "").unwrap().parse::<toml_edit::DocumentMut>().unwrap()["generators"]["sky"].get("layout").is_none());
    }

    #[test]
    fn a_generator_outputs_graph_shows_only_comments_on_its_nodes() {
        let text = "[generators.key.nodes]\nglow = { op = \"mul\", a = 1.0, b = 2.0 }\nbox = { op = \"cube\", size = 1.0 }\n\n\
                    [generators.key.comments]\nwhat = { text = \"a key\" }\nfade = { text = \"glow\", node = \"glow\" }\n\
                    shape = { text = \"box\", node = \"box\" }\n";
        let inspection = serde_json::json!({"path": "key.gen.toml", "output": "key.mesh", "kind": "mesh",
            "graph": {"nodes": [{"id": "box", "op": "cube"}]}});
        let mut app = MaterialInspector::new();
        app.receive(&serde_json::json!({"type": "inspection", "inspection": inspection, "text": text}).to_string());
        let (_, comments) = app.places(None).unwrap();
        let ids: Vec<_> = comments.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["what", "shape"], "not the material's node's comment");
    }

    #[test]
    fn resetting_the_layout_takes_the_graphs_places_out_of_the_file() {
        let text =
            "domain = \"mesh\"\n\n[layout]\nbase = [1.0, 2.0]\n\"#why\" = [3.0, 4.0]\n\"light/diffuse\" = [5.0, 6.0]\n";
        // The file's own graph: its places go, a body's stay.
        let reset = without_layout_under(text, &Tables::default(), "").unwrap();
        assert_eq!(reset, "domain = \"mesh\"\n\n[layout]\n\"light/diffuse\" = [5.0, 6.0]\n");
        // The body's: the rest stays; nothing left, no table.
        assert!(!without_layout_under(text, &Tables::default(), "light/").unwrap().contains("light/diffuse"));
        assert_eq!(without_layout_under(&reset, &Tables::default(), "light/").unwrap(), "domain = \"mesh\"\n");

        let mut app = MaterialInspector::new();
        let message = serde_json::json!({"type": "inspection", "inspection": serde_json::from_str::<serde_json::Value>(INSPECTION).unwrap()["inspection"], "text": text});
        app.receive(&message.to_string());
        app.take_outgoing(); // what it said at first
        app.reset_layout();
        let sent: serde_json::Value = serde_json::from_str(&app.take_outgoing()[0]).unwrap();
        assert_eq!((sent["type"].as_str(), sent["after"].as_str()), (Some("edit"), Some(reset.as_str())));
    }

    #[test]
    fn changes_wait_unsaved_in_the_text_and_are_drawn_from_it() {
        let text = "domain = \"mesh\"\n\n[layout]\nbase = [1.0, 2.0]\n\n[comments]\nwhy = { text = \"Because\", node = \"base\" }\n";
        assert_eq!(
            places_in(text, &Tables::default()),
            Some((
                vec![("base".to_owned(), [1.0, 2.0])],
                vec![InspectedComment { id: "why".into(), text: "Because".into(), node: Some("base".into()) }]
            ))
        );
        assert_eq!(places_in("[layout]\nbase = [1, 2]\n", &Tables::default()).unwrap().0, [("base".to_owned(), [1.0, 2.0])], "integers too");
        assert_eq!(places_in("not = = toml", &Tables::default()), None);

        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        let message = serde_json::json!({"type": "inspection", "inspection": serde_json::from_str::<serde_json::Value>(INSPECTION).unwrap()["inspection"], "text": text});
        app.receive(&message.to_string());
        frame(&ctx, &mut app);
        app.take_outgoing();
        assert!(!app.unsaved);

        // A move: an edit of the text (the extension doesn't save it), drawn
        // from the text at once, not when the file is inspected again.
        app.save_layout(&[("base".into(), [10.0, -5.0])]);
        let sent: serde_json::Value = serde_json::from_str(&app.take_outgoing()[0]).unwrap();
        assert_eq!(sent["type"], "edit");
        assert!(app.unsaved && app.stale);
        assert_eq!(app.places(None).unwrap().0, [("base".to_owned(), [10.0, -5.0])]);
        frame(&ctx, &mut app);

        // A reset: every place of the graph gone from the text, at once.
        app.reset_layout();
        assert_eq!(app.places(None).unwrap().0, []);
        assert_eq!(app.places(None).unwrap().1.len(), 1, "comments stay");

        // The text changed elsewhere (an undo): drawn from it.
        app.receive(&serde_json::json!({"type": "text", "text": text}).to_string());
        assert!(app.stale);
        assert_eq!(app.places(None).unwrap().0, [("base".to_owned(), [1.0, 2.0])]);
        // Saved (or undone back to the file): no note.
        app.receive(r#"{"type":"unsaved","unsaved":false}"#);
        assert!(!app.unsaved);
        frame(&ctx, &mut app);
    }

    const EFFECT: &str = "[generators.a.outputs.particles]\nop = \"particles\"\nupdate = \"fx/swirl\"\n";

    /// An effect moved by a function with two places to see, one in a loop.
    fn effect() -> MaterialInspector {
        let code = "fn swirl(p: Particle, dt: f32) -> Particle { return p; }";
        let variables = serde_json::json!([{ "id": "swirl:p.age#0", "start": 9, "end": 10 }, { "id": "swirl:dt#0", "start": 22, "end": 24, "repeats": true }]);
        let inspection = serde_json::json!({ "path": "a.particles.toml", "output": "a.particles", "kind": "particles",
            "effect": { "start": "engine:particles/start", "update": "fx/swirl" },
            "tracks": [{ "name": "size", "ty": "f32", "keys": [{ "time": 0.0, "value": 1.0 }] }],
            "functions": [{ "path": "engine:particles/start", "code": "" }, { "path": "engine:particles/update", "code": "" },
                          { "path": "fx/swirl", "code": code, "variables": variables }] });
        let mut app = MaterialInspector::new();
        app.receive(&serde_json::json!({ "type": "inspection", "inspection": inspection, "text": EFFECT }).to_string());
        app
    }

    /// An effect has its own two tabs, and goes back to the graph with another output.
    #[test]
    fn an_effect_has_two_tabs() {
        let ctx = egui::Context::default();
        let mut app = effect();
        assert_eq!(app.tab, Tab::Bindings);
        frame(&ctx, &mut app);
        app.receive(r#"{"type":"preview","event":{"type":"starting"}}"#);
        let bigger = app.live.covers();
        app.tab = Tab::Function;
        frame(&ctx, &mut app);
        app.receive(&serde_json::json!({ "type": "inspection", "inspection": { "path": "b.material.toml", "kind": "material" }, "text": "" }).to_string());
        assert_eq!(app.tab, Tab::Graph);
        assert!(bigger > app.live.covers());
    }

    /// Its tracks and functions change its text here: changes to undo, as any other.
    #[test]
    fn an_effects_tracks_and_functions_are_edited_here() {
        let ctx = egui::Context::default();
        let mut app = effect();
        frame(&ctx, &mut app);
        app.take_outgoing();
        app.change_file(None, FileChange::Function { role: Role::Update, path: "engine:particles/update".into() });
        let after = EFFECT.replace("fx/swirl", "engine:particles/update");
        assert_eq!(app.text.as_ref(), Some(&after));
        let sent: serde_json::Value = serde_json::from_str(&app.take_outgoing()[0]).unwrap();
        assert_eq!((sent["type"].as_str(), sent["after"].as_str()), (Some("edit"), Some(after.as_str())));
        app.receive(r#"{"type":"undo"}"#);
        assert_eq!(app.text.as_deref(), Some(EFFECT));
    }

    /// A variable of the function that's saved is what the preview shows, until another tab, or function.
    #[test]
    fn a_variable_of_an_effect_is_previewed() {
        let ctx = egui::Context::default();
        let mut app = effect();
        app.receive(r#"{"type":"preview","event":{"type":"starting"}}"#);
        app.tab = Tab::Function;
        app.effect.see("fx/swirl", "swirl:dt#0", 2);
        frame(&ctx, &mut app);
        let sent = app.take_outgoing().join("\n");
        assert!(sent.contains(r#""node":"update/swirl:dt#0@2""#), "{sent}");
        // Its range isn't a parameter: kept when it's inspected again, and by a reset.
        app.live.set("okami_high", vec![3.0]);
        app.keep_values();
        app.live.reset(None);
        assert_eq!(app.live.value("okami_high"), Some(&[3.0][..]));
        assert!(!app.live.has_values());
        app.tab = Tab::Bindings;
        app.take_outgoing();
        frame(&ctx, &mut app);
        assert!(app.take_outgoing().join("\n").contains(r#""command":{"type":"show"}"#));
    }

    #[test]
    fn changes_made_here_are_undone_and_redone() {
        let text = "domain = \"mesh\"\n\n[layout]\nbase = [1.0, 2.0]\n";
        let mut app = MaterialInspector::new();
        let message = serde_json::json!({"type": "inspection", "inspection": serde_json::from_str::<serde_json::Value>(INSPECTION).unwrap()["inspection"], "text": text});
        app.receive(&message.to_string());
        app.take_outgoing();
        let edit = |app: &mut MaterialInspector| -> (Option<String>, String, String) {
            let sent: serde_json::Value = serde_json::from_str(app.take_outgoing().last().unwrap()).unwrap();
            assert_eq!(sent["type"], "edit");
            (sent["path"].as_str().map(str::to_owned), sent["before"].as_str().unwrap().into(), sent["after"].as_str().unwrap().into())
        };
        let base = |app: &MaterialInspector| app.places(None).unwrap().0;

        // Nothing to undo yet: said in the log, nothing edited.
        app.receive(r#"{"type":"undo"}"#);
        let sent = app.take_outgoing();
        assert!(sent.len() == 1 && sent[0].contains(r#""type":"log""#), "{sent:?}");

        // A move, then a reset.
        app.save_layout(&[("base".into(), [10.0, -5.0])]);
        let moved = edit(&mut app).2;
        app.reset_layout();
        edit(&mut app);
        assert_eq!(base(&app), []);

        // Undo the reset: the move's text again, and an edit back to it.
        app.receive(r#"{"type":"undo"}"#);
        assert_eq!(edit(&mut app).2, moved);
        assert_eq!(base(&app), [("base".to_owned(), [10.0, -5.0])]);
        assert!(app.stale);
        // Undo the move: the file as it was.
        app.receive(r#"{"type":"undo"}"#);
        assert_eq!(edit(&mut app), (None, moved.clone(), text.to_owned()));
        assert_eq!(base(&app), [("base".to_owned(), [1.0, 2.0])]);
        // Redo: the move again.
        app.receive(r#"{"type":"redo"}"#);
        assert_eq!(edit(&mut app).2, moved);
        assert_eq!((app.undo.len(), app.redo.len()), (1, 1));
        // A new change forgets what was undone.
        app.save_layout(&[("base".into(), [20.0, 0.0])]);
        edit(&mut app);
        assert!(app.redo.is_empty());

        // Typing in a text field: Ctrl+Z is its own.
        app.typing = true;
        app.receive(r#"{"type":"undo"}"#);
        assert!(app.take_outgoing().is_empty());
        app.typing = false;

        // A function file's change is undone in that file.
        app.crumbs = vec![Crumb::Function("functions/glow".into(), "lit".into())];
        app.save_layout(&[("x".into(), [7.0, 8.0])]);
        let read = app.take_outgoing();
        assert!(read[0].contains(r#""type":"read""#), "{read:?}");
        app.receive(r#"{"type":"bytes","path":"functions/glow.function.toml","mtime":0,"data":"W291dHB1dF0K"}"#);
        let (path, before, after) = edit(&mut app);
        assert_eq!(path.as_deref(), Some("functions/glow.function.toml"));
        // Saved (a new inspection of the same text): the history stays.
        app.receive(&message.to_string().replace(r#"[1.0, 2.0]"#, "[20.0, 0.0]"));
        app.receive(r#"{"type":"undo"}"#);
        assert_eq!(edit(&mut app), (path, after, before.clone()));
        assert_eq!(app.files["functions/glow.function.toml"], before);

        // Changed elsewhere since: the history no longer applies.
        app.receive(&serde_json::json!({"type": "text", "text": "domain = \"mesh\"\n"}).to_string());
        app.receive(r#"{"type":"undo"}"#);
        assert!(app.take_outgoing().iter().all(|m| !m.contains(r#""type":"edit""#)));
        assert!(app.undo.is_empty() && app.redo.is_empty());
    }

    /// What the extension does with the view's edits: the document's new
    /// text back (`text`), and that it's unsaved.
    fn echo(app: &mut MaterialInspector, sent: &[String]) {
        for message in sent {
            let message: serde_json::Value = serde_json::from_str(message).unwrap();
            if message["type"] == "edit" {
                app.receive(&serde_json::json!({"type": "text", "path": message["path"], "text": message["after"]}).to_string());
                app.receive(r#"{"type":"unsaved","unsaved":true}"#);
            }
        }
    }

    #[test]
    fn a_move_with_the_mouse_is_undone() {
        let text = "domain = \"mesh\"\n\n[layout]\nbase = [500.0, 40.0]\n";
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        let message = serde_json::json!({"type": "inspection", "inspection": serde_json::from_str::<serde_json::Value>(INSPECTION).unwrap()["inspection"], "text": text});
        app.receive(&message.to_string());
        for _ in 0..5 {
            frame(&ctx, &mut app);
        }
        app.take_outgoing();
        let was = app.view.node_rect("base").unwrap();
        drag(&ctx, &mut app, was.center(), was.center() + egui::vec2(-120.0, 80.0));
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        let moved = app.view.node_rect("base").unwrap();
        assert!((moved.min - was.min - egui::vec2(-120.0, 80.0)).length() < 2.0, "{was:?} → {moved:?}");
        let sent = app.take_outgoing();
        echo(&mut app, &sent);
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        assert_eq!(app.undo.len(), 1, "one change to undo: {sent:?}");
        assert_eq!(app.take_outgoing(), Vec::<String>::new(), "and no other");

        app.receive(r#"{"type":"undo"}"#);
        // The extension's echo of the edit.
        let sent = app.take_outgoing();
        assert_eq!(sent.len(), 1, "{sent:?}");
        echo(&mut app, &sent);
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        let back = app.view.node_rect("base").unwrap();
        assert!((back.min - was.min).length() < 2.0, "back where it was: {was:?}, now {back:?}");
        assert_eq!((app.undo.len(), app.redo.len()), (0, 1));
        assert_eq!(app.take_outgoing(), Vec::<String>::new(), "not reported as a move");

        // And redone: where it was moved to.
        app.receive(r#"{"type":"redo"}"#);
        let sent = app.take_outgoing();
        echo(&mut app, &sent);
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        let again = app.view.node_rect("base").unwrap();
        assert!((again.min - moved.min).length() < 2.0, "{moved:?}, now {again:?}");
    }

    #[test]
    fn comments_are_saved_into_the_file() {
        let text = "domain = \"mesh\"\n\n[layout]\nbase = [0.0, 0.0]\n";
        let set = |id: &str, node: Option<&str>, at| FileChange::SetComment {
            id: id.into(),
            place: format!("#{id}"),
            text: "Half as \"bright\"\nhere".into(),
            node: node.map(Into::into),
            at,
        };
        let free = set("why", None, Some([1.0, 2.0])).apply(text, &Tables::default()).unwrap();
        let read: toml_edit::DocumentMut = free.parse().unwrap();
        assert_eq!(read["comments"]["why"]["text"].as_str(), Some("Half as \"bright\"\nhere"), "{free}");
        assert!(free.contains("\"#why\" = [1.0, 2.0]"), "{free}");
        // Put on a node: no place of its own any more.
        let on = set("why", Some("base"), None).apply(&free, &Tables::default()).unwrap();
        assert!(on.contains("node = \"base\""), "{on}");
        assert!(!on.contains("#why"), "{on}");
        // Removed: the table goes with its last comment.
        let gone = FileChange::RemoveComment { id: "why".into(), place: "#why".into() }.apply(&free, &Tables::default()).unwrap();
        assert_eq!(gone, text);

        // In a body: ids and nodes after the body's node's, read back without.
        let mut app = MaterialInspector::new();
        let message = serde_json::json!({"type": "inspection", "inspection": serde_json::from_str::<serde_json::Value>(INSPECTION).unwrap()["inspection"], "text": text});
        app.receive(&message.to_string());
        app.take_outgoing(); // what it said at first
        app.crumbs = vec![Crumb::Body("light".into())];
        app.save_comment(GraphEvent::SetComment {
            id: "n".into(),
            text: "x".into(),
            node: Some("diffuse".into()),
            at: None,
        });
        let sent: serde_json::Value = serde_json::from_str(&app.take_outgoing()[0]).unwrap();
        assert!(
            sent["after"].as_str().unwrap().contains("\"light/n\" = { text = \"x\", node = \"light/diffuse\" }"),
            "{sent}"
        );
        let comment =
            |id: &str, node: &str| InspectedComment { id: id.into(), text: "t".into(), node: Some(node.into()) };
        let all = [comment("light/n", "light/diffuse"), comment("top", "base"), comment("light/inner/deep", "x")];
        assert_eq!(comments_under(&all, "light/"), [comment("n", "diffuse")]);
        assert_eq!(comments_under(&all, ""), [comment("top", "base")]);
    }

    /// The preview's over the graph: its frames acknowledged, and a drag on
    /// it turns its camera, not the graph under it.
    #[test]
    fn the_preview_is_over_the_graph_until_hidden() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        app.receive(INSPECTION);
        frame(&ctx, &mut app);
        assert!(!app.live.is_on(), "none until the extension starts one (a function has none)");
        app.receive(r#"{"type":"preview","event":{"type":"starting"}}"#);
        app.receive(r#"{"type":"preview","event":{"type":"loaded","domain":"mesh"}}"#);
        frame(&ctx, &mut app);
        frame(&ctx, &mut app);
        let window = ctx.memory(|m| m.area_rect(crate::live_preview::window_id())).expect("shown");
        app.take_outgoing();
        drag(&ctx, &mut app, window.center(), window.center() + egui::vec2(40.0, 0.0));
        let out = app.take_outgoing();
        assert!(!out.is_empty() && out.iter().all(|m| m.contains(r#""type":"orbit""#)), "{out:?}");

        let mut picture = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8))
            .write_to(&mut std::io::Cursor::new(&mut picture), image::ImageFormat::Jpeg)
            .unwrap();
        use base64::Engine as _;
        let jpeg = base64::engine::general_purpose::STANDARD.encode(picture);
        let event = format!(r#"{{"type":"preview","event":{{"type":"frame","width":8,"height":8,"jpeg":"{jpeg}"}}}}"#);
        app.receive(&event);
        frame(&ctx, &mut app);
        assert_eq!(app.take_outgoing(), [r#"{"type":"preview","command":{"type":"frame"}}"#]);
        *app.live.open_mut() = false;
        app.receive(&event);
        frame(&ctx, &mut app);
        assert!(app.take_outgoing().is_empty(), "hidden: the process waits");
    }

    #[test]
    fn links_ask_the_extension() {
        let mut app = MaterialInspector::new();
        app.receive(INSPECTION);
        assert!(app.take_outgoing().is_empty(), "the preview is the extension's to start");
        // What Bindings' editor does: the value to the process.
        app.live.set("tint", vec![0.0, 1.0, 0.0]);
        assert_eq!(
            app.take_outgoing(),
            [r#"{"type":"preview","command":{"type":"set","name":"tint","value":[0.0,1.0,0.0]}}"#]
        );
        app.post(&MaterialRequest::Open { path: "materials/twin.material.toml".into() });
        app.post(&MaterialRequest::Refresh);
        assert_eq!(
            app.take_outgoing(),
            [r#"{"type":"open","path":"materials/twin.material.toml"}"#, r#"{"type":"refresh"}"#]
        );
        app.receive(r#"{"type":"error","message":"cargo failed"}"#);
        assert_eq!(app.error.as_deref(), Some("cargo failed"));
        app.receive("{");
        assert!(app.error.as_deref().is_some_and(|e| e.starts_with("couldn't read")));
    }

    #[test]
    fn the_shader_shows_this_materials_names() {
        let slot = |field: &str, parameter: Option<&str>, default_of: Option<&str>, value: &str| InspectedSlot {
            field: field.into(),
            ty: "f32".into(),
            parameter: parameter.map(Into::into),
            default_of: default_of.map(Into::into),
            value: value.into(),
        };
        let slots = [
            slot("s1", Some("tint"), None, "0.5"),
            slot("s10", None, Some("lit.power"), "3.0"),
            slot("i0", Some("age"), None, "0.0"),
        ];
        let textures = [InspectedTexture { field: "texture0".into(), parameter: "albedo".into(), default: None }];
        let wgsl = "struct Material {\n    s1: f32,\n    s10: f32,\n};\n    let v0 = material.s1 * material.s10 + inst.i0;\n    let t = textureSample(texture0, sampler0, in.uv);";
        let text = annotate_wgsl(wgsl, &slots, &textures);
        assert!(text.contains("    s1: f32,  // tint = 0.5\n"), "{text}");
        assert!(text.contains("    s10: f32,  // lit.power (default) = 3.0\n"), "{text}");
        assert!(
            text.contains("material.s1/* tint */ * material.s10/* lit.power (default) */ + inst.i0/* age */"),
            "{text}"
        );
        assert!(text.contains("textureSample(texture0/* albedo */, sampler0, in.uv)"), "{text}");
    }

    #[test]
    fn parameters_come_from_the_graph_shown() {
        let mut app = MaterialInspector::new();
        app.receive(INSPECTION);
        let names = |app: &MaterialInspector| app.parameters().into_iter().map(|p| p.name).collect::<Vec<_>>();
        assert_eq!(names(&app), ["tint", "albedo"]);
        let albedo = &app.parameters()[1];
        assert_eq!(albedo.texture.as_deref(), Some("textures/brick.png"));
        assert_eq!(app.parameters()[0].value.as_ref().unwrap().values, [1.0, 0.5, 0.0]);
        // Inside a function: its inputs.
        let pre = app.graph().unwrap().node("pre").unwrap().clone();
        app.enter(&pre);
        assert_eq!(names(&app), ["x"]);
        // A compiled stage: its slots (values parsed) and textures.
        app.crumbs.clear();
        app.mode = Mode::Compiled(0);
        let slots = app.parameters();
        assert_eq!(slots.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["s0", "texture0"]);
        // Shown by their parameter's name, as parameters are.
        assert_eq!((slots[0].label.as_str(), slots[1].label.as_str()), ("tint", "albedo"));
        assert_eq!(slots[0].value.as_ref().unwrap().values, [1.0, 0.5, 0.0]);
        assert_eq!(parse_value("bool", "true").unwrap().values, [1.0]);
        assert_eq!(parse_value("f32", "x"), None);
    }

    #[test]
    fn textures_are_read_once_through_the_extension() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        app.receive(INSPECTION);
        frame(&ctx, &mut app);
        frame(&ctx, &mut app);
        let reads: Vec<String> = app.take_outgoing().into_iter().filter(|m| m.contains(r#""type":"read""#)).collect();
        assert_eq!(reads, [r#"{"type":"read","path":"textures/brick.png"}"#]);
        // The answer (a 1×1 png) is decoded, then shown.
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
        app.receive(&format!(r#"{{"type":"bytes","path":"textures/brick.png","mtime":1,"data":"{png}"}}"#));
        frame(&ctx, &mut app);
        frame(&ctx, &mut app);
        assert!(matches!(app.previews.get("textures/brick.png"), Some(Preview::Image { .. })));
        assert!(app.take_outgoing().iter().all(|m| !m.contains(r#""type":"read""#)));
    }

    #[test]
    fn an_error_names_a_node_to_mark() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        app.receive(&INSPECTION.replace(
            r#""errors":[]"#,
            r#""errors":[{"node":"base","input":"b","message":"wrong type"},{"message":"about the file"}]"#,
        ));
        assert_eq!(app.errors_here().len(), 2);
        app.tab = Tab::Errors;
        frame(&ctx, &mut app);
        app.tab = Tab::Graph;
        app.marked = Some("base".into());
        frame(&ctx, &mut app);
        let pre = app.graph().unwrap().node("pre").unwrap().clone();
        app.enter(&pre);
        assert!(app.errors_here().is_empty(), "errors name the material's own nodes");
    }

    /// A `brushes` output's inspection (as `okami-content-builder --inspect`
    /// gives the platformer's), and its file.
    const TILESET: &str = r#"{"type":"inspection","inspection":{
        "path":"platformer.gen.toml","output":"tiles.brushes","kind":"brushes",
        "outputs":[{"name":"tiles.brushes","kind":"brushes"}],"function":null,"domain":"brushes","blend":"opaque","double_sided":false,
        "parameters":[{"name":"image","ty":"texture","default":"icons/platformer.png","value":null,"per":"material"}],
        "graph":{"nodes":[{"id":"sheet","op":"tileset","doc":"","inputs":[
            {"name":"texture","ty":"texture","source":"image","from":{"kind":"parameter","name":"image","path":[]}},
            {"name":"columns","ty":"f32","source":"4.0","from":{"kind":"constant","value":{"ty":"f32","values":[4.0]}}},
            {"name":"rows","ty":"f32","source":"2.0","from":{"kind":"constant","value":{"ty":"f32","values":[2.0]}}}],
          "outputs":[{"name":"out","ty":"tileset"}],"stages":["fragment"]}],
          "outputs":[{"name":"brushes","ty":"tileset","source":"sheet","from":{"kind":"node","node":"sheet","output":"out","path":[]}}]},
        "functions":[],"compiled":null,"errors":[]},
      "text":"[generators.tiles.parameters]\nimage = { type = \"texture\", default = \"icons/platformer.png\" }\n\n[generators.tiles.nodes.sheet]\nop = \"tileset\"\ntexture = \"image\"\ncolumns = 4\nrows = 2\n\n[generators.tiles.nodes.sheet.tiles]\n0 = { name = \"ground\", type = \"collider\" }\n\n[generators.tiles.nodes.set]\nop = \"brush_set\"\ntiles = \"sheet\"\n\n[generators.tiles.outputs]\nbrushes = \"set\"\n"}"#;

    #[test]
    fn a_selected_tileset_is_told_with_its_tiles_and_a_tile_edit_edits_the_file() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        app.receive(TILESET);
        frame(&ctx, &mut app);
        app.take_outgoing();
        app.view.select_node("sheet");
        frame(&ctx, &mut app);
        let told: Vec<serde_json::Value> = app
            .take_outgoing()
            .iter()
            .filter(|m| m.starts_with(r#"{"type":"block""#))
            .map(|m| serde_json::from_str(m).unwrap())
            .collect();
        let tileset = &told.last().expect("told")["tileset"];
        assert_eq!(tileset["node"], "sheet");
        assert_eq!(tileset["texture"], "icons/platformer.png", "the parameter's picture");
        assert_eq!((tileset["columns"].as_u64(), tileset["rows"].as_u64()), (Some(4), Some(2)));
        assert_eq!(tileset["tiles"]["0"]["name"], "ground");

        app.receive(
            r#"{"type":"tile_edit","edit":{"node":"sheet","tile":3,"value":{"name":"coin","type":"pickup","properties":{"value":2}}}}"#,
        );
        let edits: Vec<serde_json::Value> = app
            .take_outgoing()
            .iter()
            .filter(|m| m.starts_with(r#"{"type":"edit""#))
            .map(|m| serde_json::from_str(m).unwrap())
            .collect();
        let after = edits.last().expect("an edit")["after"].as_str().unwrap().to_owned();
        assert!(after.contains(r#"3 = { name = "coin", type = "pickup", value = 2 }"#), "{after}");
        // Told again, with the tile.
        frame(&ctx, &mut app);
        let told: Vec<String> = app.take_outgoing().into_iter().filter(|m| m.starts_with(r#"{"type":"block""#)).collect();
        assert!(told.last().is_some_and(|m| m.contains(r#""3":{"name":"coin""#)), "{told:?}");
        // Undone: the file as it was.
        app.receive(r#"{"type":"undo"}"#);
        let undone: Vec<serde_json::Value> = app
            .take_outgoing()
            .iter()
            .filter(|m| m.starts_with(r#"{"type":"edit""#))
            .map(|m| serde_json::from_str(m).unwrap())
            .collect();
        assert!(undone.last().is_some_and(|m| !m["after"].as_str().unwrap().contains("coin")), "{undone:?}");
    }

    #[test]
    fn going_to_a_tile_selects_its_tileset_and_the_tile_and_shows_properties() {
        let ctx = egui::Context::default();
        let mut app = MaterialInspector::new();
        // Asked before the inspection is there (the inspector just opened).
        app.receive(r#"{"type":"select_tile","tile":3,"output":"tiles.brushes"}"#);
        frame(&ctx, &mut app);
        app.receive(TILESET);
        frame(&ctx, &mut app);
        frame(&ctx, &mut app);
        let out = app.take_outgoing();
        let told: Vec<serde_json::Value> =
            out.iter().filter(|m| m.starts_with(r#"{"type":"block""#)).map(|m| serde_json::from_str(m).unwrap()).collect();
        let tileset = &told.last().expect("told")["tileset"];
        assert_eq!((&tileset["node"], &tileset["select"]), (&"sheet".into(), &3.into()));
        assert!(out.iter().any(|m| m.contains(r#""type":"show_properties""#)), "{out:?}");
    }
}
