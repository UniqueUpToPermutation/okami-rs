# okami-vscode, okami-protocol, okami-webview, the VS Code extension

The VS Code extension (`tools/okami-vscode`) does two things:

- **Projects:** the projects page (*okami: Show Projects*: new-project form
  plus the projects in `okami.projectsFolder` and recently opened ones),
  the Projects view, *okami: New/Open/Run Project*, *okami: Build Content*
  (a terminal in the project running `projects.buildContentCommand()`:
  `cargo run --manifest-path .okami/Cargo.toml -p okami-content --bin
  okami-content-builder`; okami not checked out → offers *Fetch okami*).
  `projects.js` (no `vscode` import, tested) finds and describes projects
  (reading `okami.toml`/`engine.toml` loosely, display only; `okami`:
  `okamiState`) and creates them by running `okami-project new` from an
  okami source folder (the open project's `.okami`, else
  `okami.sourceFolder`, else it asks). Recents live in `globalState`. See
  [design/engine.md](../design/engine.md) and
  [design/projects.md](../design/projects.md).
- **One project per window** (owner, 2026-12-11). `currentProject()` is
  the window's first folder that is a project, or okami's own repository
  (`engine: true`, one project). *okami: Open Project…* and the page's
  **Open** use `vscode.openFolder` in this window; the window's own is
  revealed instead. The Projects view shows the current project; inside
  it, after its content folders, its okami (`okamiItem`:
  `projects.okamiSourceOf`, `.okami` checked out and not a link) as
  *okami*, or a `fetchOkami` warning item.
- **okami is the project's `.okami` submodule** (owner, 2026-12-11; was a
  git-ignored link until then). `okamiState(dir)`: `ready`,
  `notCheckedOut` (`.gitmodules` names `path = .okami`), `missing` (no
  submodule, or an old link). *okami: Fetch okami* (`fetchOkami`) unlinks
  an old link, then in a terminal: `git init` if needed,
  `fetchOkamiCommand(state)` (`git submodule update --init`, or `git
  submodule add <OKAMI_REPOSITORY> .okami`), and the two git settings.
  The file watcher on `.okami/crates/okami-engine/Cargo.toml` and
  `.gitmodules` refreshes the view when it lands.
- **Installing per folder:** VS Code has no per-folder installs; a profile
  (`okami`) associated with the repository does it. `code --profile okami
  --install-extension <vsix>` installs into that profile only, but the
  profile must already exist (the CLI answers "Profile 'okami' not found"
  rather than creating it). Task: *okami: install extension (okami
  profile)*.
- **Inspection**, below.

Renamed 2026-11-28 (owner): extension `vscode-okami` → `okami-vscode`,
crate `okami-remote` → `okami-vscode`, `OKAMI_REMOTE` → `OKAMI_VSCODE`; then the viewer crate `okami-inspector` → `okami-webview` (`cargo xtask webview`, JS class `OkamiView`), the Rust UI shown in VS Code webviews.

Inspecting a running okami from VS Code. Four pieces:

| Piece | Where | Role |
|---|---|---|
| `okami-protocol` | `crates/okami-protocol` | The wire types (serde only, so it builds for WebAssembly) |
| `okami-vscode` | `crates/okami-vscode` | `Inspection`: the connection to the host as two workstreams (`vscode-writer` writes, `vscode-reader` connects and reads), sends snapshots; `graph()` converts `EngineSnapshot` → `EngineGraph` |
| `okami-webview` | `crates/okami-webview` | The graph viewer for the webview: `okami_ui::GraphView` in an eframe web app (WebAssembly) |
| extension | `tools/okami-vscode` | Plain JS: socket server, sidebar tree, webview hosting `okami-webview` |

```
okami engine                     VS Code extension host (Node)          webview (Chromium)
───────────                     ─────────────────────────────          ──────────────────
Engine::snapshot ─▶ Inspection ─▶ vscode ──TCP──▶ sessions.js ──postMessage──▶ main.js ─▶ OkamiView (wasm)
   (on revision change)        vscode-reader ◀──      extension.js  ◀─postMessage── request_snapshot
```

## Who listens

The **extension listens** (`127.0.0.1:7878`, setting `okami.port`) and
**okami connects** (`OKAMI_VSCODE`: unset = default address, `off` = never).
So okami can start before or after VS Code and either can restart; the
client retries every 2 s. Several okami processes can connect at once
(sessions). Loopback by default: the engine's structure isn't offered to
the network.

**Piped sessions** (owner, 2026-12-05: "Could we do stuff through
stdin/stdout?"). The helper (scene tabs and live previews) doesn't connect: it speaks the same protocol
on the pipes the extension already has. `materialPreview.startPreview` asks
`inspection.pipe(write)` (inspection.js: the window's current server,
set by extension.js, again on restart) for a session:
`SessionServer.pipe` makes one whose link writes to the process's stdin
and sends `request_snapshot` at once; stdout lines of type `hello` and
`snapshot` go to it (`line`), not to the panel; the process ending ends
it (`end`), and it's removed, not kept as disconnected (its panel starts
a new one); `changed` names it, so a graph open on it says
`disconnected` rather than waiting. A server restart carries piped sessions over (`adopt`).
`startPreview` removes `OKAMI_VSCODE` from the child's environment, and
the helper's project is `without_vscode()`, so neither process's
runtime connects as well (before, the helper had a second
`vscode-reader` and a `vscode-writer` that way).

## Protocol (version 1)

Newline-delimited JSON over TCP: one UTF-8 object per line, each with a
`type`. **Unknown types and unknown fields are ignored** by both sides, so
either can add messages without breaking the other; only an incompatible
change bumps `PROTOCOL_VERSION` (`okami-protocol`).

okami → host:

```json
{"type":"hello","protocol":1,"app":"okami","pid":4242}
{"type":"snapshot","engine":{ "revision": 7, "workstreams": [...], "mail_links": [...] }}
```

- **A workstream is shown as its root block**: the root's `label` is the
  workstream's (`audio`, `sim`, `ui`; set by `Engine::add`), so the
  graph view's tree and the sidebar show one row per workstream, not a
  workstream row over a "(root)" row. Roots from older engines have an
  empty label; the view then shows the type.
- `hello` first on every connection; then the latest `snapshot` (if any),
  then a snapshot whenever the engine's revision changes or the host asks.
- `engine` is `EngineGraph`: `workstreams[]` each with `id`, `label`,
  `icon` (optional: a Codicon name the module chose; missing from older
  engines), `realtime`, `root`, `blocks[]` (root first, parents before children;
  `id`, `label`, `path`, `type_name`, `parent`, `children`, `order` =
  position in execution order, `interfaces[]`), `links[]` (port links,
  `{from, to}` interface IDs) and `mail_links[]` (in-tree mailbox links);
  plus top-level `mail_links[]` made by the engine (`to: null` = a listener
  outside any block). Any link may carry `by_tag: true` (made by a tag;
  omitted when false), and `unresolved_tags[]` lists warning messages for
  tag requests nothing answers (omitted when empty).
  The extension's own JS doesn't show these yet; the WebAssembly graph
  view shows `provides`/`requests` in a block's interface rows.
- Interfaces: `id`, `label`, `path`, `kind` (`in`/`out`/`inbox`/`outbox`),
  `type_name`, `merge` (`single`/`append`/`sum`), `exposed`, `knob`,
  `provides`/`requests` (tag names, omitted when none), and `schema` if
  the type implements `Describe` (omitted otherwise, and from older
  engines): `{name, kind: value|struct|enum|list|unknown,
  fields?: [{name, type}], variants?: [{name, fields?}], item?}`, empty
  parts left out. Converted from `okami_core::describe::TypeDesc` by
  `okami_vscode::schema`.
- **IDs are strings.** Blocks: UUIDs. Interfaces: `"<uuid>:<key as 16 hex
  digits>"`. Keys are 64-bit, which JavaScript numbers would round.

host → okami:

```json
{"type":"request_snapshot"}
{"type":"visualizers","shown":["navigation","colliders"]}
```

`visualizers`: all the debug visualizers that are on (`visualizers.js`
`ALL`: `navigation`, `colliders`, `bounds`; kept in `workspaceState`), sent
after each session's `hello` and to every session when one is turned on or
off. `WriteVsCode` mails it under `VISUALIZERS` (`okami-vscode/src/
visualizers.rs`, `okami_engine::visualizers`), and again with each new
snapshot so a block added since hears it. The scene editor's helper, whose
session is its pipes, reads the same line as a `SceneCommand`. The **okami
Debugging** activity-bar tab holds the Workstreams view (`okami.sessions`)
and the Visualizers view (`okami.visualizers`, a checkbox each; also the
command of that name). What draws them:
[debug-draw](../design/debug-draw.md) §4.

The webview speaks the same messages (the extension forwards `hello` and
`snapshot` unchanged), plus view-only ones: `disconnected`, `select`
(`{"block": id}`, from the sidebar), `show_workstream` (`{"id": n}`: open
that lane and frame it; a workstream clicked in the sidebar sends it, then
`select`s its root), and from the view `ready` and `error`.

**The graph doesn't open on connect** (owner, 2026-12-01):
`okami.openGraphOnConnect` defaults to `false`. Clicking a workstream in
the Workstreams view runs `okami.showWorkstream(session, wsId, rootId)`,
which opens (or reveals) the graph tab and sends `show_workstream`
(queued as `pendingWorkstream` until the tab is `ready`).

## The client (`okami-vscode/src/client.rs`)

Blocks, in the engine they publish (owner, 2026-12-05: "It is fine if
main is not part of the blocks system, but everything else should be").
`RemoteClient` and its two threads are gone.

```text
 vscode-writer  Phased: AwaitVsCode (waits for ToVsCode mail) → WriteVsCode (writes) → Repeat
 vscode-reader  ReadVsCode<M>: one step = one connect attempt or one line read ──mail──▶ vscode-writer
```

- **`Inspection::add(engine, address, options)`** adds both, linked
  (`connect_mail`), icons `vscode` and `plug`; `run(engine)` takes them
  out onto `WorkstreamThread`s; dropping it halts both, then joins.
  `publish(snapshot)` mails `ToVsCode::Publish(Published { snapshot,
  generation })`: the caller never touches the socket. Callers check
  `Engine::revision()` (a counter) every frame and build a snapshot only
  when it moved.
- **Why two workstreams:** a read blocks until the host speaks, and a
  thread blocked there can't be woken by mail (a snapshot to write). The
  link reads under `Io::blocking`, whose cancel shuts the socket, so
  stopping ends a blocked read at once. Connecting can't be cancelled
  (`connect_timeout`, 1 s; the builder uses 300 ms); the retry wait is
  `Io::sleep`, which an interrupt wakes.
- **`WriteVsCode`** (inputs by tag: `SNAPSHOT`, `HOST`): `hello` on
  `Host::Connected`, then the newest snapshot; again on a new snapshot or
  `request_snapshot`. Write timeout 2 s: a write that fails shuts the
  socket, so the reader reads an error, mails `Host::Lost` and reconnects.
- **`ReadVsCode<M: From<Host>>`** is generic over what it mails (a
  program could put `WriteVsCode` in a workstream of its own and link
  the reader to it). The processes a panel starts don't use either: they
  talk on their pipes (Piped sessions, below).
- **Status:** `Watch` (shared by both blocks): `Status`, the newest
  generation published and the newest written, under a mutex + condvar.
  `flush(timeout)`: for short-lived programs (the content builder): waits
  until `sent` catches up with `published`, or the last connect attempt
  failed (`Connecting(Some(_))`: no host, return at once), or the timeout.
- Logs only on connect/disconnect (`info`), failures at `debug`.
- **Who connects:** a project's app (the `Runtime`, session = project
  name; the workstreams run from `Runtime::start` until it's dropped),
  the material preview (its own arrangement, above) and
  `okami-content-builder` (session = `<project> · content`; its graph is
  `vscode-writer`, `vscode-reader` and the `build` workstream it ran, or no build
  if nothing changed).
  Both find the address with `Project::vscode_address()` (`OKAMI_VSCODE`,
  else `[vscode] address`). A finished build stays in the sidebar
  (disconnected) until the next build with the same name replaces it.

## The snapshot (`okami-block/src/snapshot.rs`)

`Engine::snapshot()` is built from each workstream's control-side
`Layout`, which now also keeps the tree (`parent`, `children`, labels,
type names), `links`, `mail_links` and execution order. So it works while
the runner is on the audio thread. Engine-made links are recovered from
`Control::external` by matching mailbox pointers to inboxes
(`Arc::as_ptr`; inboxes keep their mailbox for life). Block type names
are recorded at registration (`type_name::<B>()`; the root's is passed
through `build_with`/`rebuild`, which are generic over `R: Block`).

`BlockAudioEngine::snapshot()` / `revision()` expose it (re-exported as
`okami_audio::EngineSnapshot`, plain data). Deliberately not on the
`AudioEngine` trait.

## The graph view (`okami-ui/src/graph_view.rs`)

`GraphView::set_graph`, `show` (canvas), `show_details`, `set_selected`.
Read-only. Drawn on okami-ui's graph canvas (`canvas::GraphCanvas`, shared
with the material graph; see [okami-ui.md](okami-ui.md)): the layout below
gives each box's place and size, the canvas draws it. Layout is pure (unit-tested): one lane per workstream, **open
by default** (a title bar with a chevron over it; clicking that closes or
opens the lane, until the tab is closed: `set_expanded`, `is_expanded`; `show_workstream(id)` opens
and frames one, `select(block)` opens the block's). Links with a hidden
end are drawn to the closed lane's title bar (inputs left, outputs
right); links inside one closed lane aren't drawn. **The block tree is drawn
nested** (owner, 2026-12-31): a block with children is a frame around them
(`GroupBox`: its title selects it, its chevron contracts it) or, contracted, one
box standing for all of them (`NodeBox::contains`), with pins only for what links
out of it, alike ones (kind, label, type) as one: `events ×6`. What the user opened
and contracted is kept by block id (`Folds`, `set_block_open`, the toolbar's
**Expand all** / **Contract all**: `set_all_blocks_open`); until then the outermost
frames are open and those inside them contracted. `select` opens what the block is
in. `Tree::arrange` lays out one parent's children, a child parent first by itself
(`lay_out`), as a box of its size. Two parents can read from each other (a kind's
passes run at different times): the first to run goes left, and the links back to
it run leftwards. A workstream with
phases (`BlockNode::phase`) is laid out in three bands, **Begin**,
**Parallel**, **End**, left to right (each phase starts right of the previous
one's columns; an empty phase gets a narrow band of its own). Blocks
drawn as boxes are leaves, contracted parents, and an open parent's own interfaces
(beside its children); the parent holding a phase's blocks is its band, not a frame.
They're titled by their label alone, a parent's with how many blocks it holds (the type is in the
details; so a sub-block's label says whose it is: `mesh color pass`, not `color pass`).
Column = depth along the port links between a parent's children; rows by execution order. Drawing in an `egui::Scene`
(pan/zoom). **Canvas text is kept sharp** (`CanvasText`): the Scene zooms
by scaling its layer's finished shapes, which stretches glyphs laid out
at zoom 1 (blurry). So text is drawn on its own untransformed layer,
registered as the next sublayer after the Scene's (so on top), laid out at
the next step up of a ladder of sizes (`raster_px`, four to a doubling, so
the font atlas doesn't fill with sizes) and shrunk to exactly its size and
place at this zoom, not snapped to pixels: it scales as smoothly as the
boxes, with no jump between steps (owner: no pop-in). An egui widget with
text inside a node would blur: use `CanvasText`'s `label`, `wrapped`
(comments) or `selectable` (a transition's row). Tests:
`text_scales_smoothly_and_is_never_stretched`,
`no_text_is_stretched_zoomed_in` (State Machines, Behaviours, materials),
`canvas_text_is_laid_out_at_the_zoomed_size`,
`zoomed_far_out_every_text_is_still_drawn`. Edge colours hash the type name, so equal types look alike.
**Icons** are VS Code's own (Codicons, `okami_ui::icons`, font vendored in
`third_party/codicons`, CC BY 4.0): a workstream's own icon (`icon`,
looked up by name with `icons::by_name` in the font's `codicon.csv`,
vendored with it), else `server-process` / `pulse` (real-time), the same
in the sidebar (`ThemeIcon(ws.icon || ...)`). okami's own: audio `unmute`,
render `device-camera-video`, sim `globe`, ui `record-keys`, content
`library`, startup `rocket`, shutdown `debug-stop`, the content builder's
graph `tools`. Composite `symbol-namespace`, leaf `symbol-class` (as the
sidebar), ports `sign-in` / `sign-out`, mailboxes `mail` / `send`. The
font is a lowest-priority fallback of the normal families (its glyphs are
in the private use area), installed by every `show*` call (egui skips a
font it has), so icons are just characters in strings.
The pointer resting on a block shows its description as a tooltip (`CanvasViewer::tip`,
`doc_text::show_opening`: about 600 characters of it, whole paragraphs).
A click selects a block; one anywhere else but a lane's title selects none (the
Properties view then shows no block).
`show_details`: its name and type, its **Description**, then **Input** and
**Output** (owner, 2026-12-26: only the type, and the description first; the
block's interfaces, split by `is_input`). Each interface's links are
listed right under it (`link_rows`; owner, 2026-12-01), one row per link
showing only the **other end**, as boxes (blocks › **interface**, led by
the workstream only when it's another one; "host listener" for a
listener outside any block). A drawn arrow joins each row to the
interface's icon: for an input it runs **up** from the source into the
icon, for an output it comes **down** from the icon to the target (a
trunk hanging from the middle of the interface's icon, measured from the
glyph, a branch per link; solid = port,
dashed = mailbox; colour as on the canvas: type for ports, weak for
mail, accent between workstreams; hover says which). A link from the
block to itself shows under both its ends. **Clicking the other end's
bold box goes to its block** (owner, 2026-12-01): the view selects it
and brings it into view (`select`), and `take_jump()` hands it out once.
The **Description** is there when the block has one
(`BlockNode::doc`: the block type's doc comment, see
[okami-block.md](okami-block.md#deriveports-crate-okami-block-derive);
omitted from the JSON when empty), drawn by `okami-ui/src/doc_text.rs`:
the Markdown subset doc comments use (paragraphs rewrapped to the view,
lists, fenced code kept as written, `code`, bold, italics; links reduced
to their text, since their targets are Rust paths). It wraps to the
**visible** width (the clip rect), laying each galley out itself: a
`Label` given a `LayoutJob` doesn't wrap in a horizontal layout (list
items), and wide content above (an ID, a table) stretches
`available_width` past the view's edge (test
`text_wraps_to_the_visible_width`).
The Properties view (a details-only copy) posts `select { block }`; the
extension's graph source forwards it to the graph tab as `select`, which
reports `selected` back, so the Properties view follows. With a schema open, the
links come first and the opened type after them (the row is drawn by
hand with `CollapsingState` rather than a `CollapsingHeader`, whose body
always follows its line straight away), so the arrow stays short and
never crosses the fields. Clicking the line opens and closes it, as a
header would. Test: `links_come_before_an_opened_type` (okami-webview).
**Long generic types are folded** (owner, 2026-12-02): `fold_params`
shows `Query<…>`, `DatabaseDelta<…>` and `Store<…>` (list `FOLDED`, whole words only, at
any depth: `Option<DatabaseDelta>`) without their parameters, on the canvas
(pin labels, node widths, block types) and in the details (labels, types,
link ends). The hover tooltip keeps the full type. In the details, a
chevron button after a folded type toggles a list of its parameters
under the interface's line (a single tuple parameter split into its
elements: a query's or delta's components), indented past the links'
arrow (state in egui temp memory, per interface). **Clicking a type's
name opens its source** (owner, 2026-12-02): the block's type, an
interface's type and each listed parameter are links (`type_link`,
underlined on hover; only names with something to open). `source_type`
picks the path to open: the outermost type that isn't the standard
library's (`core::`, `alloc::`, `std::`: `Option`, `Arc`, `Box`, `Vec`
are looked past, as are `dyn` and `&`, which aren't paths; owner,
2026-12-02, clicking `Option<T>` used to fail), and for a listed
parameter, past `With`/`Without` too. The asset section's wrappers are
always looked past (`Assets<PrefabBackend>` opens `PrefabBackend`, as does
`AssetStore<T>` its `T`; owner, 2026-12-03). Nothing left (`Option<f32>`,
`String`): not a link. `take_open_type()` hands it out once; the
Properties view posts `open_type { name }` and `propertiesView.js` calls
`typeSource.openType`: VS Code's workspace symbols (rust-analyzer) for
the last segment, struct/enum/trait/alias kinds, else a text search of
the workspace's `.rs` files (`definitionsIn`); the file matching most of
the path's crate and modules wins (`rank`: `okami_visual` ↔
`okami-visual/`, `scene` ↔ `scene.rs` / `scene/`), opened in the column
that isn't the Properties tab's, never as a preview tab: that would replace the
column's preview tab, which may be the scene shown, and closing it clears Properties. Not found (a library type, say): an
information message. Tests: `queries_and_deltas_are_shown_without_their_parameters`,
`a_clicked_type_opens_its_outermost_path_or_past_wrappers` (okami-ui),
the end of `links_come_before_an_opened_type` (okami-webview),
`test/typeSource.test.js`. An interface with a `schema` that has parts is a
collapsible row (closed by default): struct fields as `name Type`, list
items as `each`, enum variants (`Key(KeyEvent)` opens straight into the
type; all-unit enums, like `Key`, are one wrapped line), each opening
further. `Type ?` marks a field type without `Describe`. To click headers
open in a preview window from a script, set `animation_time = 0` and
leave ~1 s between clicks, or the clicks land mid-animation. To
look at it without VS Code, a throwaway eframe example that calls
`show_details` on `okami_vscode::graph(audio.snapshot())`
works (in eframe 0.37 it's `run_ui_native`, which paints no panel:
wrap it in `Frame::central_panel` or the colours mislead).

**The graph tab is just the graph** (toolbar + `GraphView::show`): the
block tree is VS Code's Workstreams view (the egui tree, `show_tree`,
is gone), and the selected block's details are in the **Properties
view** (below). `Inspector::report_selection` posts `selected { block }`
when the selection changes or a block is clicked (`picked`);
`extension.js` intercepts it (it isn't for okami), gives the Properties
view `block { engine, block }` (again on every snapshot, and when the
tab is ready), opens the view on a pick, and **selects the block's row in
the Workstreams view** (`revealInTree`: `createTreeView` + `getParent`;
items come from factories with stable ids, `session/<id>`,
`<session>/<ws>/<revision>`, `…/<block>`, so `reveal` finds one it
didn't hand out; only while that view is visible, without focus). The
graph area is filled with `panel_fill`: with `Frame::NONE` the web
canvas shows black. The docking (`egui_dock`)
that held tree | graph | details, and later the content browser's
panes, was removed with them: one pane each needs none.

## Recent scenes (`recentScenes.js`)

*okami: Open Recent Scene…* (`okami.recentScenes`; owner, 2026-12-22): a
quick pick of the scenes opened in the scene editor, most recent first,
kept per project window in `workspaceState` (`okami.recentScenes`, 30 at
most). A scene is recorded when its editor opens and whenever its tab comes
forward, so the list is in order of use; the scene open now and files gone
are left out (so Enter goes back to the scene before). Each by name, its
folder relative to the workspace beside it (matched too). No keybinding of
its own: bind one in Keyboard Shortcuts.

## The Properties tab (`okami-webview/src/properties.rs`, `propertiesView.js`)

A webview **panel** in the editor area (`okami.properties`, "Properties";
owner's choice), made on demand by `reveal()` beside the active editor
(`ViewColumn.Beside`, `preserveFocus: true`, so it never takes focus), or
**below it when it's taller than wide** (owner, 2026-12-22): VS Code
doesn't tell extensions an editor's size, so the scene editor's `resize`
(its viewport, filling its group) is noted (`noteEditorSize`) and
`propertiesPlacement.placement` decides; below is the active group split
downward (`workbench.action.newGroupBelow`, the panel made in the empty
group, then the focus given back by `focusGroupCommand`: the ordinal
focus commands, up to eight groups), whatever other groups are open (a
first version split only when the scene editor's group was the only one,
and fell back to beside when it wasn't); unknown shape (no scene editor
yet): beside; each decision logged to the okami output channel,
or with *okami: Show Properties*; running `PropertiesApp` (`<body data-app="properties">`). It follows the
okami tab that was **active last**, its *source* (`propertiesView.follow`
on creation and on `onDidChangeViewState` → active; `forget` on dispose
→ `clear`). Each source keeps its latest message for the view (`state`)
and handles the view's messages (a source with `shown` is told when the
view starts or stops showing it, for what it `stream`s: a material
inspector's live preview):

- **content browser:** the browser sends `inspect { model }`
  (`inspect.rs` `InspectModel`: title, facts, preview path + mtime, a
  notice or sections of `Row`s = what `okami_ui::Property` needs) when the
  model's JSON changes (`send_inspect_model`, compared each frame). The
  view's edits come back as `inspect_change { change: InspectChange {
  kind, target, name, value? } }`, forwarded to the browser, which
  applies them as its own inspector did (pending writes, undo). The
  view's `read` (its preview) is answered from that browser's folder,
  `describe` re-asks the schema. Changes name their settings **file**
  (`InspectChange { kind, file, name, value? }`, not "the selection"),
  and the extension tags each browser's `inspect` with its `source` key
  (the content folder's `pathKey`) and routes `inspect_change { change,
  source }` to that browser (`propertiesView` `track`/`byKey`); a closed
  browser → `error` in the view. The browser refuses a change whose
  owner (the asset, or the folder) is gone, rather than make an orphan
  settings file. Undo/Redo here is the shared history (below).
- **project settings** (`projectSettings.js`, `project_settings.rs`), **a page a file** (`projects.js`'s
  `settingsPages`): **Project Settings** (`config/engine.toml`), **Renderer Settings** (`config/render.toml`)
  and **Audio Settings** (`config/audio.toml`: the device, and the buses with their filters,
  `audio_settings.rs`, whose table of filters a test compares with okami-audio's). A module's page is there only
  if the project lists a module of its kind (`moduleKinds`), so the items in the Projects view follow
  `engine.modules`. Any other module's is there once the app has described it (`ready`'s or `settings`' `configs`:
  `Registry::configure`), or if it has a file; without a description it has no controls.
  **Profiles** ([design](../design/profiles.md)): under each module's item a folder of them (`profilesItem`; *Add New...*:
  `okami.profileNew`, *Delete*: `okami.profileDelete`, in `projectSettings.js`), each a page too: `settings`
  has `profile { name, file, text }`, the settings it goes over, whose values are shown where it says nothing; only its own
  are in its file. Each value has the inspector's pencil
  (`okami_ui::modify_toggle`; Audio Settings' `Part`s: the device, and a bus's `muted`, filters, volume and output), and can't be edited till it's on.
  A bus's filters are modified all together, copied first: a list is replaced whole. Each page is a Properties source of its own (`settings:<dir>:<file>`), with its own undo.
  (The renderer's Render
  Layers section `render_layers.rs`: a layer added with its two passes before
  `post`, removed with them, `casts shadows` and `after post` (its passes moved
  past `post`: a HUD) checkboxes; comments stay with their
  passes.) They hold a
  project's **live settings** (owner, 2026-12-10: "project globals ...
  editable via the properties window"): `settings { title, page, file, profile?,
  sections, text, source, note? }`, the sections the project's scene editor helper
  described in its `ready` (kept per project in `globalState`, so they
  show with no scene open; `file` says whose page each is on) and the file's text. A project
  with none kept (no scene ever opened) has its app asked when shown
  (`describeSettings.js`: `helperRun` with `OKAMI_DESCRIBE=settings`,
  which prints `{ type: "settings", settings, configs }` and exits; `OKAMI_EDITOR`
  set too, so an app from before that mode runs as the helper, its
  `ready` taken and the helper stopped, never as the game); meanwhile, or
  if it fails, `note` says so in place of the sections. (The same runner,
  `describeBrushTypes`, asks for `OKAMI_DESCRIBE=brush_types`: the game's
  content brush types for an inspector's tile grid, and its CSG face brush
types (`face_types` → `faceTypes`: a selected face's `type` drop-down in
the scene editor's Properties, asked the first time a face is selected). `brushTypes.js` keeps
  them per project, asked once, forgotten when a `.rs` file is saved,
  asked again no sooner than 30 s after a failure; the inspector panel
  adds them to a `block` with a `tileset`, answers the tile grid's `read`
  of its picture and passes its `tile_edit`s to the inspector, which
  writes them.) The view
  reads each value at `[<path>]` in its file (unset: the schema's
  default) and an edit makes the file's new text with `toml_edit` (tables
  made as headers, comments kept; a reset removes the key), posted as
  `settings_edit { base, text, source }`; the extension writes it as one edit,
  saves it, and keeps its own Undo/Redo (texts before and after), **only while
  the file is still `base`** (`fileEdits.js`; undo and redo likewise): the view
  once held the text from before a branch change and wrote it all back. Else
  nothing is written, the view shows the file as it is, and says why. The
  file is watched on disk too, since VS Code only tells of documents that are open. Every
  change of that file, however made, goes to the project's scene editors
  as `config { file, text }` (also after their helper's `ready`; a profile deleted: `text` null), shown at
  once. Shown by the Projects view's items
  (`okami.projectSettings`) and making the file the active editor (the Explorer).
  Project Settings is read from the text, not described, in two sections.
  **Simulation** (`simulation_ui`): the sim module's `scene`, `server_tick_rate` and `max_players`,
  which a game reads only as it starts, so they aren't live settings. The
  default scene is an asset tile (`assets::file_field`: an `asset_field` that
  may be empty) with its picker of scenes, ✕ removing the key; **Server tick
  rate** (60 if the file has none) and **Maximum players** (4) are written
  once a drag or typing ends, one Undo each. Its `assets` listing is made by
  `assetListing.js`, shared with the scene editor, and the content folder is
  watched only while Properties shows the settings (`shown`). **Collision
  Layers**: the sim module's `collision_layers` (the module of kind `sim`,
  `sim_module`) as a triangle of checkboxes (`LayerMatrix`: a pair hits if
  either row names the other; ticked, the row names the column; unticked,
  out of both), a layer removed (out of the others' rows too) or added
  (`layer_name_problem`: as okami-sim reads names), never renamed (files
  name them); each row written `name = { hits = [...] }` (`edit_layers`).
- **fields of collision layers** (`layers.rs`, `layers_field`): Properties'
  entity fields carrying `layers` (the project's names and matrix rows,
  `LayerOptions`) and a tile's brush properties in `layer_fields` are a
  combo box (closing on a click outside) of checkboxes, All, None, and
  for a `mask` "From the matrix" (`null`: the key taken out, shown as its
  `layers`' row, `LayerOptions::row`). The scene editor keeps the helper's
  `collision_layers` (`ready`, and the `collision_layers` event sent when
  `config { text }` changes them) and `layer_fields`, and
  `sceneModel.withLayers` adds them to fields (a left-out one added as a
  default); a `set` with a `null` value takes the key out.
  The tile grid gets them from `OKAMI_DESCRIBE=brush_types`
  (`collision_layers`, each type's `layer_fields`) through
  `brushTypes.js` (`Known.layers`) into the model's `collision_layers`.
- **graph:** `block { engine, block? }`; the view keeps a details-only
  `GraphView` (`set_selected` doesn't move the view) and calls
  `show_details`. Clicked types come out as `open_type { name }`, handled by
  `propertiesView.js` itself (any source), opening the source
  (`typeSource.js`).
- **scene editor:** `entity { model?, source }` (`entity.rs`
  `EntityModel`: the selected entity's file index, name, parent,
  components with their fields (`key`, `value` as JSON when the editors
  hold it, `text` as written), the helper's component names
  (`available`) and its last load `error`; no model: nothing selected).
  See "The entity's properties" under the scene editor below. Its source
  has its own `undo`/`redo` (the document's), so the view's Ctrl/Cmd+Z
  goes there while it's followed.
Previews (`preview.rs`, `Previews`: request once per mtime, decode one
per frame) are shared by the browser's tiles and the view's header.
`retainContextWhenHidden` keeps the view's state while it's hidden.
**Revealing:** the content browser posts `picked` on a click (a tile,
folder tile or the background; also when it was already selected): the
Properties view follows it but isn't opened (owner, 2026-12-11: only
right click → *Properties…*). *Properties…* in a file tile's, a folder
tile's or the background's menu selects it and posts `show_properties`,
which follows and reveals. A folder tile's shows that folder's settings
without going into it (`State::settings_of`, the folder edited while no
file is selected; anything else that picks what Properties shows clears
it); the background's, the folder shown. The graph views open it
only on a double-click on a node (`CanvasResponse::double_clicked`):
the Workstreams graph's `selected` with `picked: true`
(`GraphView::double_clicked`), and the Behaviours, State Machines and
inspector views' `show_properties` (their `select`/`block` only make
Properties follow); the panel calls
`propertiesView.reveal()` (setting `okami.properties.revealOnSelect`,
default on): makes the tab, or `reveal(viewColumn, true)` if it's hidden;
never takes focus.

`okami-webview` turns off `okami-ui`'s default `winit` feature, which keeps
winit and the engine out of the WebAssembly build.

## The content browser (`okami-webview/src/content.rs`, `contentPanel.js`)

The **Content view** in VS Code's bottom panel (`okami.content`, a webview
*view* in its own panel container "Content"; owner's choice), showing one
content folder at a time: `showContent` points it at a folder (if it's a
different one: the current folder's `flush`, then `attach`, which
reloads the app with `webview.html` and wires that folder's listing,
watcher, undo subscription, flusher and Properties source, all undone by
the attachment's `dispose`); `okami.content.focus` makes the view the
first time (`resolveWebviewView` then attaches). **The Scenes view** (`okami.scenes`,
its own panel container "Scenes", `media/scenes.svg`; owner, 2026-12-22:
"just the content browser with a flag switched") is a second `Panel` of
the same code: the app `scenes` (`ContentBrowser::scenes`, `scenes_only`)
lists every `.scene.toml` of the content folder (owner: no prefabs), whatever
folder it's in, as one flat list, each tile labelled by its stem (filter by path; no folders, Import,
New Folder or going inside: a double-click opens the scene); it shows the folder the Content view last showed
(`showContent` → `retarget`), else the workspace project's `content/`.
Only the Content view registers its folder's poster and importer; the
Scenes view's Properties source is keyed `scenes:<folder>`; its tiles drag
out (no drops in). The view's description
names the project/folder, so the app's top line is just the path, the filter,
+ (New Folder, Import), the tiles' size and Build ([settings-look](../design/settings-look.md);
`history::named` also sets `on_disabled_hover_text`, since egui shows
`on_hover_text` only on enabled widgets). It becomes the Properties
source on a pick and when it becomes visible. The Projects view lists each project's
content folders as its children (`projects.contentFolders`: `content/`,
then every folder named `content` inside a crate = a folder under
`crates/`, up to two levels deep, with a `Cargo.toml`; searched to depth
6, skipping hidden, `target`, `node_modules` and the inside of content
folders; a `**/content` watcher refreshes the tree, workspace only).
A file's click opens it (owner, 2026-12-11: `okami.openContentFile` →
`contentPanel.openAsset`; the browser pointed at it without coming
forward; *Show in Content Browser* in its menu selects it there). A
folder's click → `okami.openContent` (hidden from the palette) →
`contentPanel.showContent(ctx, project, log, rel, folder, file)`; inline **Build** →
`okami.buildContent` with `{ project, content: rel }` →
`buildContentCommand(rel)`: `content` runs the builder with no folders
(→ `target/content`), others pass `"<rel>" "target/<rel>"` (owner's
choice, 2026-11-30: output mirrors the source path), except a content
folder directly in a project of its own inside this one (`okami.toml`
beside it: okami's example projects, listed under the okami source folder)
→ that project's `target/content`, where its app, scene editor and tests
build it (`projects.outputRel`, used by the build, the browser, the
inspector and the thumbnails alike). Its thumbnails are
drawn by the content browser, below. Crate content isn't
loaded by the `content` module yet. The schema is cached per project,
panels per folder. Same wasm module, `<body data-app="content">` →
`OkamiView.start(canvas, post, "content")` → `okami_webview::app`). One
pane, **Assets**; the selection's settings are in the **Properties
view** (see above). The folder tree is in the **Projects view** instead (owner's choice), under
each content folder: `contentFolder` items (collapsed if they have
folders or files, else leaves) with `contentSubfolder` children
(`content.subfolders`, hidden left out) and then `contentFile` children
(`content.contentFiles`: not hidden, Markdown or settings (a one-part
`textures.toml`, or `<file>.toml` beside its file): sources written in
TOML, `main.gen.toml`, `lambert.function.toml`, are listed; icons from the
file icon theme via `resourceUri`), all carrying `{ project, content,
folder, file? }` (`folder` `""` for the content folder, a file's own
folder for a file). Click → `showContent(…, folder, file)`, which sends
the browser `navigate { folder, select?, inside? }` (on `ready` for a new panel).
A scene editor calls it too (owner, 2026-12-10: a scene selected in the
Explorer opens in the content browser): `inside` its scene when it opens
(shown, then focus handed back to the editor: the view's first show
focuses it) and when its tab comes forward again (`show: false`: pointed
there only, so the bottom panel stays on the Timeline or State
Machines). `inside` doesn't select by click, so Properties keeps
following the scene editor (only `picked` follows the browser).
Context menu: New Folder… (folders; also inline on the content folder),
Rename… and Delete (folders and files; a file's `.toml` goes along); names checked by `content.nameProblem` (the
browser's rules, in JS). With the browser open these go to it
(`tellBrowser`: `tree_new_folder` / `tree_rename`), which
shows them at once; otherwise the extension does them (`direct`). Either
way they're steps in the shared undo history, so Delete doesn't ask.
Delete (the menu, Delete, Ctrl/Cmd+Backspace) takes the selection
(`canSelectMany`), always done here (`deleteContentItems`, after
`undoHub.flush`; an open browser hears the history). **Dragged within the view:
moved** (`dropItems`, the `DRAG` type, which VS Code's own `text/uri-list` of
the same drag would otherwise make a copy): `content.movePairs` plans it and
refuses a taken name, `steps.move` is all or nothing; into another content
folder it's a copy. **A move or a rename (the browser's too) takes references
along** (`references.js`, in `undo.js`'s `move`, one step): whole string values
in the content folder's `.toml`s and the project's `config/engine.toml`
(`file`, `file#part`, an `op`'s function without `.function.toml`, `.wgsl` or `.rs`), only of
files that exist; not comments, keys, or `name`/`text`/`comment`/`doc`. Undo is
the same move backwards, so later edits stay. Refused with unsaved changes in
a file it would touch, a function in use moved to the top folder, and the
engine's own content (listed in okami-asset's code). Rust code in the
project's `crates/` is only reported (`inCode`, `undoHub.tellCode`). Drops of anything else on any of these items:
`importInto(…, folder)`. The tree refreshes on `contentPanel.onDidChangeFiles`
(fired after every browser file operation) and on `**/content` /
`**/content/**` create/delete (workspace only, 200 ms debounce).

**The *okami* entry** (owner's request, 2026-12-04): first in the
Projects view when the okami source folder is known (`okami.sourceFolder`,
or an open workspace folder that is okami; never asks), item
`contextValue == "engine"` with `{ project: { path, name: "okami", engine:
true } }`. Its children are its content folders, found like a project's:
`crates/okami-asset/content` (the engine's own: the `engine:` functions,
`engine:functions/x` = `content/functions/x.function.toml`) and each
example project's `crates/okami-examples/projects/<name>/content`.
Everything a project's content folder does works there, because the
okami source folder is **its own okami**: `okamiSourceOf(source)` is
`source`, and `cargoManifest(dir)` (used by `buildContentCommand`,
`describeArgs`, `inspectArgs`) is `Cargo.toml` there, `.okami/Cargo.toml`
in a project. Builds go to `target/<rel>` of the okami folder
(`projects.outputFolder`, which the material inspector also reads its
*shared with* from).

- **Files stay on the extension side** (webviews can't read them).
  `content.js` (plain Node, tested): `scanContent` (like the build's scan:
  sorted, `/` paths, hidden skipped; Markdown (`.md`, `.markdown`) left
  out: notes, not content (owner's choice); `.toml` files carry their `text`),
  `readPreview` (base64, ≤ 32 MB), `resolveInside` (refuses `..`,
  absolute, backslash, hidden parts; writes must be `.toml`), `describe`.
  `contentPanel.js` sends `content` on open and on every change (a
  `FileSystemWatcher` on `content/**`, 150 ms debounce), answers `read`,
  does `write`/`delete`/`create_folder`/`trash`/`stash`/`restore`/
  `rename`/`import`/`open`/`reveal`/`build`/`describe` (file operations:
  `content.js` `fileOps(root, stashDir, trashFn)`, tested in Node with a
  fake trash). Message list:
  the doc comment at the top of `content.rs`.
- **The schema comes from Rust:** `okami-content-builder --describe`
  prints `okami_protocol::content::ContentSchema` (kinds, config file
  names, extensions, properties with docs, defaults and editors), run
  through the project's `.okami` (first time: compiles the builder;
  cached per project for the session, "Try again" re-runs it). okami not
  checked out → a `schema_error` saying so. A file's kind is found by **name
  suffix** (`kind_for_file`: `main.gen.toml` is a generator file, not a
  stray settings file), as the build does; `kind_for_extension` is for
  single-part extensions only.
- **Layers** as the build's plan: defaults → `<kind config>` in each
  folder from the top down → `<file>.toml`. A selected file edits its own
  TOML; nothing selected (click the background) edits the current
  folder's, one collapsible section per kind. `resolve` gives inherited
  values + their source file per property; a file above that won't parse
  is skipped with a warning; the edited file not parsing disables the
  editor (writing would lose it).
- **Read-only until modified** (owner's choice): each row has a pencil
  toggle; "modified" == "key present in this layer's TOML". On →
  `Set` with the inherited value (writes the key, creating the file);
  off → `Reset` (removes the key). Unmodified editors are disabled and
  show the inherited value. No separate reset button.
- **Writing:** `edit_toml` with `toml_edit` (keeps comments, layout, a
  value's trailing comment; a removed key's leading comment moves to the
  next key or the end). Floats are rounded to 4 decimals. Edits wait in
  `pending` until 0.4 s without changes, then `write`, or `delete` once
  the file has **no keys** left (comments alone don't keep it); the UI
  reads through `pending` so it never jumps back.
- **Undo/redo: one history shared by all okami panels** (owner's choice):
  content browsers, the Properties view and the Projects view's folder
  commands. It lives in the extension (`undo.js` `History`, plain Node,
  tested; `undoHub.js` holds the session's one, registers *okami: Undo /
  Redo*, Ctrl/Cmd+Z in the Projects view) and the extension undoes and
  redoes by itself, so steps outlive their panels. Panels send changes
  (`okami-webview/src/history.rs` `FileRequest`: `settings { path,
  before, after }`, `trash { paths }`, `rename { pairs }`, plus
  `create_folder` and drops), the extension makes each and pushes a step
  (`undo.contentSteps(root, stashDir, trashFn, id)`: `settings`,
  `trash`, `rename`, `newFolder`, `created`); panels send `undo` / `redo`
  (Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z or Ctrl+Y, `history::shortcuts`; **no
  buttons** anywhere, owner 2026-12-07: "get rid of the undo and redo
  buttons everywhere", so the hub's labels aren't sent to them). A
  settings step is the whole file's text before and after: the browser
  records a run of edits when it writes it (`Pending.before` = text when
  the run began; a run ending where it began writes nothing), so a
  slider drag is one step and comments survive. Before every undo/redo
  the hub asks each browser to `flush` and waits for `flushed` (≤ 0.5 s).
  Deleted things are copied into the session's stash first (one temp
  folder, removed on deactivate; VS Code can't restore from the OS
  trash); undoing a creation moves it into the stash (not the trash). A
  step that fails is dropped and reported. The browser applies its own
  requests to its view at once (`apply_locally`); undo/redo results come
  with the listing the hub's change triggers. Browser shortcuts (not while
  a text box has focus): Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z or Ctrl+Y, Delete or
  Cmd+Backspace, F2.
- **Delete / rename** (context menus on tiles, and on folders in the Projects view; not the
  top folder): a file takes its `<file>.toml` along (deleted together,
  renamed together). Rename uses the new-folder name rules (case-only
  changes allowed), selects the stem, and moves the view's paths
  (`move_locally`), so the current folder and selection follow.
- **Drag and drop** (page JS, `media/main.js` `acceptDrops`, capture
  listeners so eframe's own canvas handlers don't run): `drag_hover(x, y)`
  / `drag_end()` tell the app where the pointer is (CSS px from the
  canvas = egui points); `drop_target(x, y)` = first of last frame's
  `drop_zones` containing it: folder tiles, then the assets
  pane (→ the folder shown). Explorer drags carry
  `application/vnd.code.uri-list` / `text/uri-list` → `import { target,
  uris }` (the extension copies with `fs.cp`); OS drags are read with
  `webkitGetAsEntry` (folders recursively, hidden skipped, ≤ 512 MB) →
  `import { target, files: [{path, data | dir}] }`. Taken top-level names
  get ` (2)` (`uniqueName`, before the extension). The extension answers
  `imported { paths }`, which the view records as `Created`.
- **Keys inside a scene or library:** Delete, Cmd/Ctrl+Backspace and F2
  do nothing there (`shortcuts`): the tiles are its outputs and the
  assets it names, not files, while the selected file is still the scene
  itself, so Delete sent the whole scene to the trash. Undo and redo
  still work.
- **Dragging a tile out** (to the scene editor's viewport or an asset
  field in the Properties view; `media/main.js` `offerDrags`, the
  extension's `assetDrag.js`, `media/screenPoints.js`): **not a native
  drag**: Chromium won't deliver drag events between cross-site frames
  on one page, and every webview is its own site (the owner's native
  drag into the scene editor never arrived). Instead a press on a tile
  (`drag_source(x, y)`/`drag_kind`: last frame's tile rects,
  `drag_sources`) that moves 6 px becomes a drag: the canvas captures
  the pointer (the press's frame keeps getting its events wherever it
  goes), egui gets a `pointerup`/`mouseleave` far off the canvas (no
  click), moves are hidden from it, a label follows the pointer, and
  `asset_drag { phase: move|drop|end, x, y (screen), root, path, kind }`
  goes to the extension (moves once a frame; Escape, a cancel or losing
  focus: `end`). `root` is the browser's key, told to the page by
  `drag_root { root }` on `ready`. `assetDrag.relay` passes it to every
  **visible** target (`addTarget`: each scene editor, the Properties
  tab). A target turns the screen point into its own with
  `ScreenPoints`: learnt from any pointer event over it (`screenX -
  clientX`; the zoom from two far points), so it needs the pointer to
  have passed over it once since its layout last changed; unknown, it
  ignores the drag.
- **Tiles are shared** (`assets.rs`): `assets::tile` (a `TileLook`:
  side, folder, kind, selected, the drag's position for a folder's drop
  highlight, the settings dot) and `art` (the preview square),
  `entries` (a folder's listing, filtered) and `breadcrumb` (Up, Top,
  the folders down) are the browser's and the asset picker's.
  **VS Code opens files dropped on any editor tab, webviews included,
  unless Shift is held**, and webviews can't opt out. So there are two
  Shift-free ways in: the **Import** menu (Files… / Folders…:
  `import_dialog { target, folders }` → `showOpenDialog`; Windows and
  Linux pickers can't take both at once) and **dropping on a content
  folder (or a folder in it) in the Projects view** (`createTreeView`
  with a `dragAndDropController`, `text/uri-list`; trees take drops
  directly) → `contentPanel.importInto`, through the open browser's `importers`
  entry when there is one (so it's undoable there), else a plain copy.
  The browser shows the Shift hint (`DROP_HINT`) only in the Import
  button's tooltip (owner, 2026-12-11: too big in the menus and empty
  folders).
- **New folders:** "New Folder" in the Assets toolbar, or right-click the
  background or a folder in the tree → a name row (Enter creates, Escape
  cancels). `new_folder_path` refuses empty names, leading dots (hidden:
  the build skips them), a trailing dot, `/ \ < > : " | ? *` and control
  characters (what Windows forbids, so projects stay portable) and names
  taken by a folder or file *ignoring case* (Windows and macOS). The view
  adds it at once and sends `create_folder`; the extension `mkdir`s it
  (not recursive) and resends the listing.
- **Previews:** requested per visible tile (again when `mtime` changes),
  decoded one per frame: png/jpg via `image` (thumbnail ≤ 256 px, size
  kept for the facts line); ttf/otf added as an egui font family of their
  own (`content:<path>@<mtime>`, after a magic-number check; egui skips a
  font it can't parse) and drawn as "Aa". Settings files aren't tiles: a
  dot on a tile means it has its own `.toml`. **Thumbnails** (okami-preview's
  `okami-thumbnails`): `contentPanel.js` draws them itself, as a child
  process (`content.drawThumbnails`: `cargo run -p okami-preview --bin
  okami-thumbnails -- <rel> target/<rel>` in the project, through its
  `.okami`), whenever the folder is built and they're missing or
  older than the build (`content.thumbnailsStale`: the index against
  `content-manifest.toml`), checked when the browser opens, when it
  becomes visible and when the manifest changes (sent to it when a run
  finishes, not left to the index's watcher), so a build by any route (the Build command, the
  app's startup, the tests) gets them; one run per output folder at a
  time (`drawing`), another after it if it was built again meanwhile;
  what it says goes to the okami output channel. After it, for the
  project's own `content/`, the project's app draws the scenes again with
  the game's code (`content.drawGameThumbnails`: `helperRun.js`
  with `OKAMI_THUMBNAILS`, plus `OKAMI_EDITOR` and no stdin so an older
  app quits as the helper instead of starting the game), when its index
  (`@thumbnails/game/index.json`) is older than the build
  (`gameThumbnailsStale`); `readThumbnails` reads both indexes, the
  game's scenes winning (`game/<file>`). A failed run isn't tried again
  until the next build (`gaveUp`). It sends
  `thumbnails { items }` (`content.readThumbnails(out)`, again when
  `target/<rel>/@thumbnails/index.json` changes) and answers `read` of
  `@thumbnails/<file>` from the output folder (`content.readAsset`); a tile
  with no preview of its own (not a picture or font) shows its asset's, a
  library its first output's, each asked for once (named by what it's
  drawn from). One that moves (an animated PNG: an effect's) plays while
  its tile is on screen (`Preview::picture` asks for the next frame when
  it's due). **Going inside** (owner, 2026-12-07, "Go inside"):
  the open folder in the corner of a scene's or library's tile (`is_generator`;
  `inside_button`, `assets::corner_button`: an `interact` made after the
  tile, so it's on top), or *Go Inside* in
  its menu, shows its generators' outputs and the other assets it names
  (`okami_webview::inside`, read from the file's text: files of the
  content folder and `file#gen.out` strings), as tiles with thumbnails;
  an output is named without its last part when that only repeats the kind
  shown with it (owner, 2026-12-27; `content::output_name`: `character.mesh`,
  a mesh, is `character`; `rock.albedo`, a texture, stays; the tooltip has
  the whole path), so too in asset fields, their pickers and the inspector's
  list of outputs;
  a scene's **parts** too (owner, 2026-12-10: timelines, state machines
  and behaviours in the content browser): its animations (`[[animation]]`
  names, then those only tracks name), machines and behaviours
  (`inside::PartKind`), each a section of tiles with its icon
  (`assets::part_glyph`; a tile's path `file#behaviour:door`,
  `inside::part_path`, never written into a file). Double-clicking one
  sends `open_part { file, kind, name }`: contentPanel.js asks
  `sceneParts.ask` (pending, so the scene editor opening for it doesn't
  bring the Content tab forward, `sceneParts.waiting`), opens the scene,
  focuses the tab (`okami.timeline` / `okami.machines` / `okami.behaviours`);
  that tab, sending the scene, `take`s the ask and posts its view
  `show { name }` (each view's `pick`). **Fields naming parts** in
  Properties are `assets::part_field`s (a tile and a picker of the scene's
  parts of that kind, `none` when it may be unset; in the pickers and the
  content browser a part is a flat row, `assets::part_row`, icon and name,
  no preview): **an entity's behaviours** (`EntityView::behaviours`: the
  `Behaviour` component as a list, from `entityModel`'s `runs`
  (`sceneModel.behaviourRuns`, either form) and `behaviours`
  (`sceneModel.behaviourInfo`: each graph's variables); each run's graph (right-click: Delete), its variables (own values, ↺; the graph's
  dimmed), one to add; a change is `behaviours { runs }`, written by
  `sceneEdits.js` as one `run = [...]` (numbers like the
  graph's); *Add component* offers `Behaviour` when the scene has some;
  the Behaviours tab's renames, deletes and variable changes reach every
  `run` item, `each_run`), a behaviour node's
  `animation`/`machine` pins (`BehaviourItem::animations`/`machines`), a
  state's animations (one field each, ✕, and one to add) and a
  transition's animation (`MachineForm`).
  the breadcrumb ends in the file, Up is Back. Double-click an output:
  `inspect_material { path: "file#gen.out" }`, the inspector opened on
  that output (materialPanel.js `inspect` splits the part: `wanted` for
  one opening, `show` for one open); a named file opens (a scene or
  library has the arrow too). Double-clicking a scene or library opens it
  in VS Code, as any file (owner, 2026-12-08: "Just double clicking should
  just open it in vscode").
  Otherwise double-click opens a file,
  right-click: Open / Reveal / *Inspect Generators* (`.gen.toml` or
  `.scene.toml`, `is_generator`: `inspect_material { path }`, below) / *Inspect Function* / open its
  settings file.
- Tests: `cargo test -p okami-webview` (layers, edits and comments,
  debounce, listing filter, previews incl. broken input, drawing headless),
  `npm test` (`test/content.test.js`).

## The inspector (`okami-webview/src/material.rs`, `materialPanel.js`)

One editor tab per generator file or function (docs/design/materials.md
§9, docs/design/scene-generators.md), read-only but for where the nodes
are (saved into `layout`, below). **It is their default editor** (owner,
2026-12-04): a custom editor, `customEditors` view type `okami.inspector`,
`priority: "default"` for generator files (`*.gen.toml`, `*.material.toml`, `*.mesh.toml`, `*.texture.toml`, `*.brushes.toml`) and `*.function.toml`. A scene's
generators (G13: a scene holds them, beside its entities) open in the
same inspector under a second view type, `okami.sceneInspector`,
`priority: "option"` for `*.scene.toml` (the scene editor stays a
scene's default; `inspect()` picks the view type by the file's name;
keybindings' `when` matches both, `activeCustomEditorId =~
/^okami\.(scene)?[iI]nspector$/`). **A
generator file shows one output at a time** (owner, 2026-12-07: "convert
everything to a generator … a unified single viewer"): its header's
dropdown lists every output of the file with its kind (`rock.albedo ·
texture`, `rock.material · material`, `rock.mesh · mesh`; the
inspection's `outputs`), the file's first by default; picking one posts
`output { output }`, and the panel inspects `file#output` again and
tells the preview `show { output }`. The graph shown is the one making
that output (only the nodes it reads, split out of its generator); a
texture's header shows no blend, the Shader tab says it's baked, not a
shader, Blocks is the bake's workstream (`--inspect` plans it: a block
per node, under `bake/`); a mesh's likewise (domain `geometry`: its
values typed `mesh`, purple square pins with a box icon, an input left to
its default noted `default 16.0`, no stages; the Shader tab says it's
built; Blocks is the build's workstream, a block per node under
`build/`; the mode bar's root says the output's kind). Bindings list only
the parameters the shown graph reads (not the material beside it's). Places and comments go into **that generator's tables**
(`[generators.<name>.layout]`, `[generators.<name>.comments]`;
`material.rs`'s `Tables`: the output's box is saved as
`output.<output>`, other outputs' entries left alone). An output's graph
shows the generator's free comments and those on its own nodes or
`output.<output>`; a comment on a node only another output reads isn't
shown (`inspect_generator`'s `comments_on`, and `places` filtering the
file's comments by the graph's nodes), nor one on a bare `output` (which
output isn't said). Language
`okami-material` ("okami Generators"), *Inspect Generators* in the
Projects view and on a content browser tile;
so clicking one in VS Code's
Explorer (or `vscode.open`, a content browser double-click) opens the
inspector; *Reopen Editor With… → Text Editor* (or the inspector's *Open
file*, `vscode.openWith(uri, "default")`) shows the TOML. Every way in goes
through it (`inspect()` = `vscode.openWith(uri, "okami.inspector")`, so VS
Code keeps one per file and reveals it). `resolveCustomTextEditor` finds
the file's project and content folder with `projects.locateContent` (the
nearest folder up that is a project or the okami source, then its
innermost content folder holding the file); outside any → a page saying
so. **Icons:** a language each: `okami-generated-material`, `-mesh`, `-texture`, `-brushes` and `-particles` by what a generator file makes (`*.mesh.toml`...; a lit ball, triangles, a checkerboard, a paintbrush, sparks; the content browser's glyphs, `file_glyph`, in the same colours), `okami-material` for one of several kinds (`*.gen.toml`: a block graph,
two blocks wired into a third and its output, orange; owner 2026-12-23),
`okami-function` (two nodes and a wire, blue), `okami-scene`
(`*.scene.toml`: a green clapperboard; owner's pick 2026-12-23)
and `okami-prefab` (`*.prefab.toml`: a blue block with a faint copy behind
it; its grammar includes the scene's; owner 2026-12-23) (`filenamePatterns`), each with an `icon` (`media/icons/*.svg`), which
file icon themes show for a language they don't know. Give a changed
picture a new file name: VS Code can go on showing the old one, cached by
its path (hence `material-ball.svg`; 2026-12-28). Their grammars
(`syntaxes/`) just include `source.toml`, so a TOML extension's colours
still apply, but TOML extensions' checking and formatting no longer do
(they work on language `toml`): the owner chose real icons over badges
knowing this. The Projects view uses the same icons (`content.fileIcon`),
and it and the content browser show files without their extensions
(`content.displayName`, `display_name` in content.rs: `maze.scene.toml` →
`maze`; owner 2026-12-23), and a click there
inspects too. **Functions** (owner, 2026-12-04): *Inspect Function* on a
`.function.toml` (same menus; command `okami.inspectFunction`, the same
handler), or *Inspect* above a function's graph opened from a material
(`open { path: "<fn>.function.toml" }`). A function in WGSL has no graph:
stepping into its call shows its code (coloured, as the Shader tab's:
okami-webview's `code_text.rs`, with VS Code's default colours), and the arrow opens the `.wgsl` or `.rs` as text (`InspectedFunction::file`), or, for the engine's functions and built-in ops written in Rust (`tuft`; materials.md §2.8), okami's source at its line (`InspectedFunction::source`, `open_source { file, line }`, in the okami `cargoManifest` names);
a variable clicked there is previewed (`show { node:
"lit/ggx:denom#1@0" }`, materials.md §2.6; the places come with the
inspection, `InspectedFunction::variables`). `--inspect` on a function fills
`MaterialInspection::function` (path, inputs, outputs); `parameters` are
its inputs (`per = "input"`, defaults: a value, a stage input, or empty =
required); no `compiled`. The app then shows the signature in the header,
an *Inputs and outputs* tab instead of Bindings and Shader (each type with
its graph icon, `okami_ui::type_icon`, as the Bindings tab's), and no stage
colours (a function's stages are its caller's).
Opened by *Inspect Generators* on a `.gen.toml` or `.scene.toml`: the
Projects view's file menu (`viewItem == contentFile` and
`resourceFilename` ending `.gen.toml` or `.scene.toml`) or a content browser tile's (`inspect_material`, which
`contentPanel.js` turns into the command). Command `okami.inspectMaterial`,
argument `{ project: { path }, content, file }`; hidden from the palette
(it needs a file). The same file again reveals its tab.

- **Data from Rust:** `content.inspectMaterial(project, file, contentRoot,
  out)` runs `okami-content-builder --inspect <file[#output]> <content> <out>`
  through `.okami` (like `describe`; both go through `runBuilder`, which
  takes the last stdout line as JSON, cargo's noise before it) and gets an
  `okami_protocol::material::MaterialInspection`
  (`okami_content::inspect_generator`: `output`, `kind`, `outputs`; the
  output's graph as split out of its generator, typed, with the
  generator's layout and comments; another generator's errors aren't
  this one's): the authored graph (each node's
  outputs with their types, the stages it runs in, its `[layout]`
  position, a built-in op's doc; each input's type, source text, and
  `from`, a `PortSource`: a node's output (+ swizzle or field path), a
  constant (`InspectedValue`: type and numbers), a parameter, a stage
  input (with its own type, so `uv` read only as `uv.x` is still a
  `vec2` node), or in a body a node around it; a function call's inputs left to
  their defaults too, `from: None`), every function it
  calls (transitively) with its graph, the compiled stages as graphs
  (`v3` nodes), slots, textures, key, canonical text, WGSL, the materials
  sharing the shader (from the output folder's manifest: **as of the last
  build**), and every error with its node and input. It never fails: a
  broken material still shows what parsed.
- **Again on change:** a `FileSystemWatcher` on
  `**/*.{gen,function}.toml` in the content folder; the file itself, any
  function file or another generator file (which ones it reads is the
  build's to know) → inspect again after 300 ms. One run at a time; a change during
  one queues one more. `busy` shows a spinner; a failed run
  (`error { message }`, cargo's last lines) keeps the last inspection.
- **The live preview** (owner, 2026-12-04; `materialPreview.js`,
  `okami-webview/src/live_preview.rs`, the process: docs/agents/okami-preview.md)
  is a square over the inspector's own view, **pinned to its top-right
  corner** and resized by its bottom-left one (owner, 2026-12-28: "in the
  graph viewer … a resizable window pinned to the top right"; from
  2026-12-07 until then in the Properties tab).
  materialPanel.js runs it for a generator file (a function has none)
  from the view's `ready` until the panel closes, as a tab of the project's
  helper (`sharedHelper.attachPreview`, 2026-12-28: it was a process per
  inspector): its commands wrapped as `preview { command }`, its `opening`
  (`open { path: file#output }`, Bindings' values) asked again whenever the
  helper starts again. The inspector is a Properties source for the
  selected block's details only, so opening it doesn't open that tab. The
  preview's events (plus the panel's own
  `starting` and `stopped { message? }`, the last stderr lines: cargo's
  build error; a replaced process's dropped) go to the view as `preview {
  event }`. While the inspector's tab is hidden **it's paused, not
  stopped** (`HeldFrames`: its frames held, not shown nor acknowledged, so
  it stops drawing after the two in flight); shown again, the view gets the
  newest and the rest are acknowledged. The view's `preview { command }`
  (`frame`, `orbit`, `home`, `size`, `show`, Bindings' `set` / `reset`;
  the last `size` and `show` and the values kept by the panel for a
  restarted process) and `preview_start` (*Start again*) go to
  the process. `LivePreview::window` draws it: an `egui::Area` over the
  tab's contents (on the Graph tab, below its bar), always square, never
  larger than fits, untitled (owner, 2026-12-07: "remove the title from the
  preview window": the inspector's header names the output); the header's
  eye button hides it. Fitting the graph keeps it clear of the window
  (`GraphCanvas::fit_clear_of`: beside or below it, whichever draws it
  larger). A function has none: it appears with the
  extension's first `starting`. While the process bakes or compiles (`working` …
  `done`, `loaded` or `error`; owner, 2026-12-07: "a spinning loading
  circle while it is computing something") the frame is dimmed under a
  spinner (`LivePreview::working`).
  Starting, stopped (with *Start again*) and errors are
  drawn over the frame in a child `Ui` that takes no room (`new_child`,
  clipped). It decodes the newest JPEG into one texture each frame and
  then acknowledges it (`frame`), so the process draws only as fast as
  frames are shown (hidden: nothing is acknowledged, so it waits;
  frames replaced unseen are acknowledged with the next one drawn); dragging the image sends `orbit`, a
  double-click `home`. Which output is shown (`loaded`'s `output`) is
  the inspector header's choice (the preview's own output
  dropdown went with texture graphs, 2026-12-07: one picker). **The
  selected node is shown instead** (owner: "view the outputs of individual nodes in the
  preview", "also do this for materials", "show this in the properties
  window when I select a node"): on the Graph tab, the one node selected
  (`GraphContext::previews`; an op, and a texture graph's outputs, each a
  node; `MaterialGraphView::selected_preview`, `okami_ui::Previewed`)
  is given to `LivePreview::pin`, which shows it until
  deselected (the output's own box: the output): a material drawn with
  the node's value as its colour, a texture's node baked then (`show {
  node? }`, told when it changes, again to a restarted process; a node
  only another output of its generator reads is shown as that one reads
  it). A
  node inside a function (owner: "I can't preview things in functions")
  is previewed as the call computes it: one expanded in place by its key's
  path (`lit/scaled`), one opened from its call node by the crumbs' calls
  before its id (`Crumb::Function(path, call)`,
  `MaterialInspector::preview_prefix`: `lit/`, `lit/inner/`). Not in a
  `for_each` body (one of its rounds), a compiled stage, or a function
  file inspected on its own (no call to compute it). A block picked in
  Blocks, or a node with nothing to preview (a parameter, a constant),
  shows the whole.
  The graph's old hint line (what the chevron and open icons do) is gone
  (owner: "get rid of this"). A
  texture's graph shows its output as a node of its own
  (`GraphContext::split_outputs`; owner: "I don't want to hardcode
  specific texture types"), and its nodes' blocks are under `bake/`. In
  **Bindings** each `f32`/`vec2`/`vec3`/`vec4` parameter gets an editor
  while the preview is on (`DragValue`s; a colour button for a vec3 or
  vec4, linear), a ↺ back to the file's value, and *Reset values*; the
  values are the preview's only and are sent again to a restarted
  process (`starting`); a new inspection drops those whose parameter is
  gone or changed type (`keep_parameters`, a `reset` each).
- **The blocks** (docs/design/material-blocks.md step 3): the inspection
  carries the compile workstream the file builds (`blocks`: an
  `EngineGraph` of one engine holding just it, labelled by the file's
  name, from `okami_asset::graph::material_blocks`/`function_blocks`,
  stepped once), and each authored node its block's id (`block`). A
  node's block path is its id (`base`; in a body `light/next`; inside an
  expanded call `lit/scaled`); parameters and stage inputs are blocks by
  name, the outputs `output`, a body's item and acc its head (`light/for
  each`), its acc out its tail (`light/next run`). The view knows each
  node's (`GraphContext::blocks`: the graph's prefix, `""` the file's own,
  `light/` a body's, `None` a compiled stage or a function opened from it,
  whose blocks are per call), and `MaterialGraphView::selected_block`
  gives the one selected node's. The app keeps a `GraphView` of the
  blocks: a **Blocks** tab drawing the workstream (its lane open) on the
  same canvas. The selected block (the selected node's on the Graph tab,
  the one selected in Blocks there) is shown in the **Properties tab**
  (owner, 2026-12-07: "move the properties window out into the properties
  window in its own vscode tab"), not in a panel of the inspector: the
  view posts `block { block? }` when it changes (`tell_block`), and
  materialPanel.js is a Properties source, giving it `block { engine:
  inspection.blocks, block }` (again after each inspection; opened
  beside without focus, as for a compute graph); a link's other end
  clicked there comes back as `select_block`, selected in the Blocks
  tab; the live preview is over them (above).
  Constants, swizzles and defaults have no block the view names. An
  older builder's inspection, without blocks: nothing to show, an empty
  Blocks tab.
- **The app** (`MaterialInspector`): tabs Graph / Blocks / Bindings /
  Shader / Errors (an effect's: Parameters / Particle function), each a
  Codicon and its name (owner, 2026-12-30:
  `type-hierarchy-sub`, `extensions`, `symbol-parameter` (a function's
  Inputs and outputs: `arrow-swap`), `code`, `pass` or `error` and the
  count); the header's *Open file* (`go-to-file`)
  and *Refresh* (`refresh`) and, beside the tabs, the graph's *Reset layout*
  (`discard`), *Fit* (`screen-full`) and a function crumb's *Inspect*
  (`inspect`) are frameless icon buttons (`icon_button`, the glyph by
  name: `okami_ui::icons::by_name`). *As written* or a *Compiled · <stage>*
  is picked in one dropdown (if it's compiled; [settings-look](../design/settings-look.md)). The graph is okami-ui's `MaterialGraphView`
  (`okami-ui/src/material_graph.rs`; owner, 2026-12-04: "very close to the
  workstream viewer"; since 2026-12-05 drawn on the same canvas,
  `okami_ui::canvas::GraphCanvas`, in its material configuration):
  - **Every pin shows its type**: an icon (one to four dots for
    `f32`..`vec4`, a toggle for `bool`, Codicons `file-media` for
    `texture`, `symbol-structure` for a light, `symbol-array` for
    `lights`) and the type's colour on the pin and its wires; textures
    and lights have square pins. Hover: the type and what it is.
  - **Nodes look like the workstream viewer's** (owner: the same
    design; shared code in `okami_ui::canvas`): one box with no shadow, an
    icon and the **op on top** (`mul`, `glow`), the stage it runs in after
    it, smaller (`per pixel`; stages as written; none inside a function, whose
    stages are its caller's), pins on the box's
    edge, each label as far from its pin as in the workstream viewer and
    the type icon inward of it. Icons: `symbol-method` built-in op,
    `symbol-namespace` function call or `for_each`, `symbol-constant`,
    `symbol-parameter`, `sign-out` the outputs. **Names go above the
    box** (owner, 2026-12-04: "put the names above all of the nodes and
    make them bigger … just for materials … with the exception of inputs
    and outputs"): every named node's and parameter's (`ViewNode::name`),
    centred, at `NAME_SIZE` (16 px; the subtitle was 11), drawn in
    the viewer's `decorate`; stage inputs (whose title is their name) and the
    outputs node have none. The workstream viewer is unchanged.
  - **Small nodes** (owner, 2026-12-04): a **primitive op** (arithmetic
    as `+ − × ÷`, comparisons as `< ≤ = …`, one- or two-input math by
    name: `exp`, `cos`, `pow`, `dot`, `normalize`, `max`, …;
    `compact_title`) is drawn small: its symbol in the middle of the box
    (drawn in `decorate`, once the canvas has sized it), its name above
    the box like every node's, no pin labels or type icons (the
    tooltips say them). A **symbol** (`+ − × ÷`, comparisons; `is_symbol`)
    is drawn big in a **circle** (owner, 2026-12-04; the frame's corner
    radius maxed and its margins making it as tall as wide,
    `circle_diameter`: a little less than its pin rows, at least 26 px;
    owner asked for smaller circles); a **name** (`cos`, `normalize`) has the op icon
    (`symbol-method`) next to it, both centred. `clamp`, `mix`, `smoothstep`, `select`,
    `sample`, the `vec` constructors and the light ops keep their labels.
    A **constant** is one line: its colour (a `vec3`/`vec4`, the numbers
    taken as linear and clamped; an `f32` from 0 to 1 as that grey) or
    value, with the `symbol-constant` icon before it and its type's icon
    after (owner: "put icons back on constants and inputs"). A
    **stage input** is one line: an icon of its own (owner, 2026-12-04:
    "an icon for things like world_tangent, vertex_color";
    `stage_icon_name`: `watch` for `time`, `device-camera` for
    `camera_position`, `symbol-color` for `vertex_color`, arrows for the
    normal and tangents, `symbol-field` for the rest), its name, its
    type's icon. A node read around a body has `sign-in`. A **function's input** (`bumps` in `ridged`; a parameter
    of kind `input`) is one line too: `sign-in`, its name, its type's
    icon, its default in the tooltip; a material's parameter stays a box
    (its default or texture shown).
  - **Inline nodes have no name** (owner: "we don't name intermediate
    values like this"): a node written inline (`slope.a.x`) shows only
    its op (and stage); its id is in the tooltip, for errors naming it.
  - **A swizzle or field is a small node** (owner: "`a.rgb` … done with
    an rgb block"): `texel.rgb`, `uv.x`, `item.intensity` go source →
    `rgb` / `r` / `intensity` → reader, one such node per source and
    path (as a source is per reader, one per reader too). Components are titled as colour channels
    (`xyzw` → `rgba`, `swizzle_title`; owner: `x` read as a
    multiplication); a field as written.
  - **Every source is a node**, so every input is a wire: a constant gets
    a node of its own per use, and so does a parameter or input
    (owner, 2026-12-04: "inputs appear multiple times … easier to
    organize the materials like trees"; key `param:tint@node:base.a`), so
    the graph is a tree: each copy sits by its reader (its default: a swatch and value, or **the texture itself**, a 72 px
    thumbnail), a stage input (`uv`, `time`), a body's `item`/`acc`, a
    node around a body: one node each. An input left to a function's
    default has no wire and says its default.
  - **A node has every output it has** (a function's each, named).
  - **A body's reads are wires** (owner: `ridged`'s `normal` "doesn't
    seem to go anywhere"; its readers were inside the lights'
    `for_each`): a node with a body gets an input pin per node around it
    that the body reads (`ports_of`; nested bodies' reads too), wired
    from it, so nothing only a body uses looks unused.
  - Layout: backwards from the end (owner, 2026-12-04): the outputs
    node last, every node one column left of the leftmost node reading
    it (so as far right as it can be: what's late in the graph sits near
    the end, not with the sources). A column is ordered by where its
    wires land (the input pins they go to, `pin_offset`; owner: "avoid
    trivially uncrossable connections"), then neighbours swapped while
    that crosses fewer wires. Each node wants its output level with its
    pins (a flat wire); a column is then placed as near that as it can
    be without overlaps, up as well as down (`settle`: isotonic
    regression, so a crowd spreads around where it wants to be instead of
    pushing everything after it down; owner: the sky's "large blocks
    aren't laid out properly"). A box sits against the right of its
    column, next to what it feeds, a wider comment ending where it does.
    Sizes are estimated (`estimated_size`) only until drawn: once a
    graph's nodes have been drawn, `lay_out_as_drawn` keeps each one's
    drawn size (`measured`, by key, kept across re-inspections) and lays
    out again by them, moving only what's still where the layout put it,
    not reported as a move (owner, 2026-12-04: the sky's wide `horizon`
    boxes over their neighbours; a parameter's monospace value draws far
    wider than counting characters guesses). A node nothing reads keeps its depth (one
    right of the deepest node it reads); in an expanded call, which has
    no outputs node, it ends the box. Nothing laid out overlaps (owner,
    2026-12-04): each node takes a band of its column, its name and the
    comments on it (stacked, the first lowest) over its box
    (`room_above`), and a column is as wide as its comments too; by the
    estimated sizes, so a box much bigger than its estimate can still
    reach a neighbour. `[layout]` wins. Nodes can be dragged (kept while
    the same graph is shown, by node key, across re-inspections); wiring
    does nothing yet (`connect`/`disconnect` are no-ops). *Fit* (or a
    double-click on the background) shows it all again. *Reset layout*
    (owner, 2026-12-04) lays the graph shown out afresh
    (`MaterialGraphView::reset_layout`: its `[layout]`, each node's
    `position` and moves forgotten, so every box moves at once; until
    2026-12-05 nodes with a `position` stayed until the saved file was
    inspected again, a second later) and takes its places out of the
    file's text (`FileChange::ResetLayout`, `without_layout_under`: only
    that graph's, so a body's stay; free comments go under the graph;
    unsaved until Ctrl+S, below).
  - **Comments** (owner, 2026-12-04: "comment nodes … attached to a node
    or … free floating"; the file's `[comments]`, materials.md §2.1): a
    tinted note box (`comment` icon, its text wrapped at 220 px), drawn
    above the box it's on (`Kind::Comment { on }`, kept there each frame
    by `keep_comments_on_their_boxes`, so it moves with it) or free (its
    layout name `#<id>`, saved when moved; unplaced ones go under the
    graph, `place_comments`). Where the graph is saved somewhere
    (`GraphContext::editable`: the file's own graph, a body, a function
    file's), right-click the background → *Add comment* (free, there), a
    box → *Add comment* (on it), a comment → *Edit…*, *Detach from its
    box*, *Delete*. Writing happens in a small window (`comment_window`);
    a new comment's id comes from its first words (`how_many_ridges`,
    `new_comment_id`). The view changes at once and reports
    `GraphEvent::SetComment { id, text, node, at }` /
    `RemoveComment { id }`; the app saves them as moves are saved
    (`FileChange`, `change_file`: the same file and prefix,
    `with_comment` an inline table in `[comments]`, multi-line text as a
    `"""` string; the table goes with its last comment). A body shows
    only its own comments (`comments_under`).
  - **Selecting:** dragging the background draws a selection rectangle
    (owner, 2026-12-04; the canvas's `with_drag_select`); shift adds to the
    selection, command takes away, a click on the background clears it,
    a click on a node selects it (shift adds); dragging a selected node
    moves them all. The **right or middle button**, or
    scrolling (two fingers on a trackpad), pans; pinch or ctrl+scroll
    zooms.
  - **Positions are saved** into the file's `[layout]` (owner,
    2026-12-04: "so that next time I load it, all of the nodes are in the
    same place"). Every box the file can name has a layout name
    (`ViewNode::save`): a node its id, the outputs `output`, a constant
    `<node>.<input>` (`output.<name>` for an output's), a parameter or
    stage input `<name>@<node>.<input>` (`tint@base.a`; its plain name,
    saved before copies, places the first copy, and `with_layout` drops
    it when a copy is saved; a comment on it goes on the first copy,
    `names`), a swizzle `<source>.<part>` as written (`uv.x`;
    `<node>.<output>.<part>` of a node with more outputs); not what's
    inside an expanded call, nor its `default` nodes. Letting go of a
    move (no button down, a named box not where it was built or last
    reported, `report_moves`) gives `GraphEvent::Moved` with **every**
    named box's place, rounded. The app, in the file's own graph or a
    body in it (authored; owner, 2026-12-04: moves inside a `for_each`
    weren't kept), writes them into `[layout]` with `toml_edit`, a body's
    under its node's id (`"light/diffuse"`, `"light/item"`;
    read back with `layout_under`), and in a function's graph opened from
    it into **the function's own file** (owner, 2026-12-04: "moves to
    functions also to be saved"; `layout_target`: the last function crumb
    names the file, bodies after it the prefix). Its text is read first
    (`read { path }` → `bytes`, kept until the next inspection; moves
    made meanwhile wait in `pending`), and the edit names it: `edit { path,
    before, after }`, which `materialPanel.js` applies to that file's
    document (`openTextDocument`; `read` of a function file answers with
    that document's text, so its unsaved changes are kept). Not kept: compiled stages,
    and engine functions (`engine:…`, not a file in the content folder).
    `with_layout`: other entries and the rest of the file kept, dotted
    names quoted) over the text the extension sent with the inspection
    (`inspection { inspection, text }`, the editor document's), and posts
    `edit { before, after }`. `materialPanel.js` applies it to the custom
    editor's `TextDocument` as one `WorkspaceEdit`, only if the document is
    still `before` (else it inspects again); VS Code's undo for the
    document covers it.
  - **Saved only with Ctrl+S** (owner, 2026-12-05: "make it so that it
    doesn't save automatically. Just if the user uses control+S"). Edits
    (moves, resets, comments) leave the documents dirty (the tab's dot;
    the header's *● not saved*, from `unsaved { unsaved }`, which the
    panel sends after every change and save). Ctrl+S (Cmd+S) in an
    inspector is the command `okami.saveInspector` (keybinding `when
    activeCustomEditorId == 'okami.inspector'`): it saves the inspected
    file and the function files this inspector changed (`touched`), as
    does saving the file any other way (`onDidSaveTextDocument`). The
    builder reads files from disk, so until then the inspection is of the
    saved file: the app draws places and comments from **the text as
    edited** (`places`, `places_in`: `[layout]` and `[comments]` parsed
    with `toml_edit`, each node's inspected `position` dropped for its
    name in `[layout]`), and the panel sends `text { path?, text }` on
    every change of those documents (an undo, the text editor), so the
    graph follows. The save re-inspects; the inspection's layout then
    matches.
  - **Undo and redo** (owner, 2026-12-05: "implement undo and redo for
    the material editor"). The app keeps its own history of the changes
    made in it (`Change { file, before, after }`, a whole file's text
    each: a move, a reset, a comment; in this file or a function's).
    Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y (Cmd on a Mac) in an inspector are the
    commands `okami.undoInspector` / `okami.redoInspector` (keybindings
    `when activeCustomEditorId == 'okami.inspector'`, over VS Code's own
    undo, which would miss the function files), which post `undo` /
    `redo` to the active inspector's view (no buttons). Each is an `edit` back to the other text (only if
    the file is still as held here, else the history is forgotten), and
    the view drops its moves (`MaterialGraphView::forget_moves`) so every
    box goes where the text puts it. Ignored while a text field has the
    keyboard (a comment being written: egui's own undo). A new change
    empties redo; a change from elsewhere (`text`, or an inspection whose
    text isn't the one held) or another file empties both. The function
    texts held here now outlive inspections (kept current by `text`), so
    a save keeps the history.
    **What the panel sends back:** texts with `\n` line ends (`textOf`;
    an edit's `\n`s become the document's CRLF on Windows, and a text
    differing only in that read as changed elsewhere and dropped the
    history), and not the changes its own edits make (`echoes`: the texts
    each edit makes, awaited per document; an old one sent back after the
    view's next edit would take that edit back in the view). An edit over
    a text that isn't `before` sends the document's real text and
    re-inspects. The view reports what it did to the log (`log {
    message }`: nothing to undo, a history forgotten), in okami's output
    channel. **Shortcuts reach VS Code from a view** (2026-12-05: Ctrl+Z
    did nothing in the inspector): eframe stops every key at the canvas by
    default (`WebOptions::should_stop_propagation`), and VS Code sees a
    webview's keys only through a listener on its page, so no keybinding
    fired over a view. `web.rs` lets keys held with Ctrl or Cmd through
    (`host_shortcut`); the rest stay the view's. **After changing `materialPanel.js` or `package.json`,
    reload the window** (*Developer: Reload Window*): the webview's
    WebAssembly loads fresh with each inspector, the extension's
    JavaScript and keybindings only on reload.
  - **A function call expands in place** (owner, 2026-12-04: "expandable
    so I can see inside them"): its **›** replaces the node with its
    function's nodes in a frame titled `⌄ glow  lit`, wired straight
    through (what fed the call's input `x` feeds the nodes reading `x`; an
    input left to its default becomes a `default` node; whatever read the
    call's output `y` reads the node making it). Calls inside expand too.
    Clicking the frame's title collapses it. A built-in op's title has
    its doc as tooltip.
  - The open button (`link-external`, on a call or `for_each`, or
    compiled `branch`, of the graph shown; and on an expanded call's
    frame) opens its graph or body on its own (`GraphEvent::Open`);
    breadcrumbs lead back. A toggle switches to the
    compiled stages, whose parameter nodes are slots, drawn as parameters:
    their parameter's name on top (`tint`; `lit.power (default)`;
    `ParamInfo::label`), `slot` or `instance slot` as the title, values
    parsed from the slot's text; textures the same (`albedo`). Owner,
    2026-12-04: `v0`, `s0` "are not useful": the fields (`s0`,
    `texture0`) and the compiled values' numbers (`v3`,
    `GraphContext::numbered`) are only in tooltips; the Bindings tab's
    slots are listed by name too (field on hover). Only the Shader tab's
    WGSL keeps them, annotated with the names. `neg` is drawn by name,
    as `dot` and `max`.
  - **Textures** are read through the extension, as the Properties view
    reads previews: `read { path }` → `bytes`, decoded by
    `preview::Previews` (one per frame), once per path; *Refresh* reads
    them again. A path outside the content folder (`engine:`), or not a
    png/jpg, shows a placeholder.
  - Text is drawn with okami-ui's `canvas::CanvasText` (sharp at any zoom,
    as in the graph view), which the canvas hands every viewer call.
  Errors outline their node (and colour the input) in the material's own
  graph; clicking one in the Errors tab shows it there. The Shader tab
  shows the WGSL with this material's names in comments
  (`annotate_wgsl`: each `struct Material`/`struct Instance` field with
  its parameter and value, each `material.sN`, `inst.iN` and `textureN`
  read with its name; a slot standing for a call's input left to its
  default reads `lit.power (default)`, from `InspectedSlot::default_of`):
  the shared shader's own text is numbered (M8). The Shader tab's
  *Shared with* links post `open { path }` (another inspector);
  *Open file* posts `open_file { path }`.
- Stage placement shown is **as written**: what feeds `interpolate` or a
  vertex output (`offset`, `normal`) runs per vertex, what feeds anything
  else per pixel, possibly both.
- Tests: `cargo test -p okami-content --test inspect` (the inspection),
  `-p okami-webview material` (messages, places, parameters per graph,
  textures read once and decoded, headless frames), `-p okami-ui
  material_graph` (sources become nodes and wires, multiple outputs,
  layout, errors, colours, dragged nodes kept), `npm test` (`inspectArgs`,
  `runBuilder` with a fake cargo). Not automated: how it looks (nothing
  renders egui to an image here).

## The scene editor (`sceneEditor.js`, `sceneDocument.js`, `sceneSession.js`, `sceneCopy.js`, `media/sceneView.js`)

Design: [design/scene-editor.md](../design/scene-editor.md); the helper:
[okami-editor.md](okami-editor.md).

- **The default editor of `*.scene.toml`** (custom editor
  `okami.sceneEditor`; *Reopen Editor With… → Text Editor* for the TOML).
  `projects.locateContent` finds the project (an example project inside
  the okami source counts as one).
- **The helper holds the scene** ([scene-session](../design/scene-session.md), 2026-12-29); VS Code asks and is told:
  - `sceneDocument.js`: a `CustomDocument`. For each edit made (whoever made it: Properties, the gizmo) VS Code is given an
    `undo` and a `redo` that send those messages; save, revert and backup are messages too. Its file changed on disk: `reload`, one
    more step, then saved so that VS Code shows it clean (there's no other way to say so); with unsaved edits, it asks which to keep.
    A new helper opens the last backup (`keep` makes one before *Restart*); steps from before a restart undo nothing.
  - `sceneSession.js` (no `vscode`): one question at a time, the next once it's answered (or 1 s went by), so an edit is always made
    from the scene as it is. A value changed again within 400 ms is the same `step`: a drag undone at once.
  - `sceneCopy.js`: what was told (`scene_opened`, `scene_changed`), by id. **Entities are named by id** everywhere
    (`editor.selected`, `madeList`'s grids, `elements`). `partsText(names)`: the scene's own tables (tracks, machines, behaviours) as text,
    for the views that read them; `revision`: which state of the scene it is.
  - `sceneModel.js`: what Properties and the palette show of it (`tomlValues.js` reads the values). `sceneEdits.js`: what an edit there
    asks (`{ change: "set_field", ... }`), or `{ error }` to say. `entityTree.js`: the hierarchy. None imports `vscode`.
  - **What needs the whole scene to work out is the helper's** (okami-editor `scene::animations`, `scene::machines`): `key`, `track`,
    `animation`, `fps`, `machine`, their types okami-animation's `edit.rs`, shared by the views, the protocol and the helper.
  - The Scene panel's commands are messages directly (`spawn`, `despawn`, `rename`, `reparent`, `copy`, `paste`).
  - `generators` are the inspector's: it edits the file, and the scene is told by the file changing.
- **The helper** is **one per project, shared by its scene tabs and its inspectors' previews**
  (`sharedHelper.js`; scene-forest step 3d), through
  `materialPreview.startPreview` (`label`: its name in the log):
  `helperRun(dir)` (`helperRun.js`) is `cargo run --quiet -p app` in the project,
  or for `crates/okami-examples/projects/<name>` that example
  (`--manifest-path` to the okami workspace); env `OKAMI_EDITOR=` empty
  (editor mode, no default tab; it shows under Workstreams through its
  pipes: a piped session). Each tab `attach`es: a tab id (`t1`, ...),
  `open { path, tab }` sent, every command it sends given its `tab`, the
  helper's events handed to the tab they name (those naming none, such as
  `ready`, `collision_layers`, `stopped`, to every tab). `ready` comes once
  a process: kept (with the latest `collision_layers`) and given to a tab
  opened later. On `ready` the tab sends the last viewport size, the
  document's text and the selection; after that the text whenever the
  document changes (40 ms after the last change). A tab closed sends
  `close` (its picture and scene taken away); the last one closed, the
  helper is kept 30 s (`KEEP_MS`) for a tab opened again, then stopped
  (stdin closed; killed 2 s later if stuck). *Restart the helper* starts
  a new one for every tab (each opened again, given the new `ready`); one
  that stops tells every tab, and the next tab starts another. Stopped
  with the extension (`stopAll` in `deactivate`). Tests:
  `test/sharedHelper.test.js` (a fake process).
- **Sculpting** (brush mode with a terrain selected, `paint-allowed`'s
  `base: "terrain"`): `#sculpt-tools` in the brush's bar (raise, flatten,
  smooth, noise, erode; size, strength, softness), `[` and `]` the size, sent as
  `sculpt { kind, radius, strength, softness }` and kept in the page's
  state. It needs no brush types: the brush button shows once a terrain is
  selected. A stroke can come in between an undo asked for and its answer:
  `sceneSession.js` knows it by a step never seen. *Save As* sends `backup`
  with `save_as`, so heightmaps go into their files, not beside it.
  **Painting** is its sixth tool, with the layer chosen in the Brush
  Palette (`paint_sets`' `layers`; tiles of kind `layer:<name>`,
  `palette.layerGroups`; 1–9 as for brushes), sent as `sculpt { kind:
  "paint", layer }`. A layer's picture is its texture's thumbnail, found
  by the built file it was drawn from (`content.thumbnailDrawnFrom`).
  **Planting** is the seventh, likewise: `paint_sets`' `plants` (the kinds of
  its `GroundCover`), tiles `plant:<name>`, `sculpt { kind: "plant", plant }`.
  **Placing** is the eighth: `paint_sets`' `placed` (the prefabs in its
  `PointBrushes`), tiles `place:<number>`, and `place:+`, which asks for a
  prefab and adds it to the palette (`addPlaced`). A prefab's spacing, sizes,
  lean and steepest slope are rows in Properties (`withPlaced`). What's placed
  is listed under the terrain in the Scene panel; Delete sends `remove_point`.

- **The page is plain HTML** (no WebAssembly: the tree and properties
  are VS Code views): the frame in an `<img>` filling the tab, acknowledged
  on arrival (`frame`); a `ResizeObserver` sends the size in device
  pixels; pointer events in frame pixels (moves coalesced per animation
  frame, pointer capture during a drag, the wheel in lines: pixels / 100);
  Move / Rotate / Scale and Home as icon buttons (inline SVG in
  `currentColor`, so no font in the page's CSP; tooltips name them; also
  W / E / T with no modifier; the mode kept in
  the webview's state and sent as `gizmo { mode }` again when a helper is
  `ready`, and remembered by the extension for a restart); **the
  painting tool** (**brush mode**: B or the brush button, a toggle apart
  from W/E/T (csg.md §9), sent as `brush { on }`, kept in the webview's
  state and remembered by the extension; it paints only while the
  helper's `paint_sets` names a grid `base` (`voxels`, `pixels`; through
  `paint-allowed`; `csg`: a CSG object, its geometry edited with the
  gizmo, what its face brushes made hidden, the palette saying so), the tools and badge shown only then, the Brush
  Palette saying "Select a grid to paint." otherwise (`paletteEmpty`);
  the button shown only when `ready { voxel_kinds }` names some, or a CSG object or a mesh is selected: the kind is picked in the Brush Palette
  view (no dropdown; the first kind until then), a replace toggle and a
  rectangle toggle (`shape`; Shift while dragging raises it into a box,
  the badge says so) beside the
  modes while painting, kept in the webview's state as `painting` and
  sent as `paint { kind, replace }`, remembered by the extension like
  `gizmo`; the helper writes what's painted into the scene itself (`tool edits`),
  one edit per stroke (a click or a drag): brushes.md, "As built (step
  4)"; pressing or letting go of Ctrl, Cmd or Shift with the pointer
  over the viewport sends a `move` where it last was, so the preview
  turns to erasing and back without a move; not while playing; a badge
  at the viewport's bottom while painting, over the brush's bar (`#bottom`, a column in the middle), says what a click does,
  Add / Replace / Erase, following the keys as the page sees them;
  `test/sceneView.test.js` runs the page on a fake DOM; keys reach the
  page only while the viewport has focus, as in any webview, so while
  painting without focus there's no preview: the pointer said to have
  left (on blur, and once for moves while unfocused), said again where it
  is when focus comes back; a left press that brings focus, the page
  unfocused at it or focused under 150 ms before, isn't sent, nor its
  drag: it only focuses); Home; **look
  through the scene's camera** (`#through`: sends `through { on }`; lit
  and enabled by the helper's `camera { through, available }`, so it
  goes out when the view is turned; not kept across a restart; lit too while a
  camera is flown from the Timeline, and ends it);
  **the bars** (settings-look.md, "The scene editor's bars"): `#views` top left,
  `#playing` top middle (at the right in a narrow view), `#rest` ("…": `#dump`,
  `#help`), `#tools` down the left (`#modes`, `#snap`), `#brush-bar` at the
  bottom, there only when one of its groups is `on`; what a button opens is a
  `.pop`, one open at a time (`showPop`);
  **views** (`#view-menu`, which says the one chosen: `#side-free`, `-top`, `-front`, `-side`,
  `#split`; and `#wireframe`; in the webview's state as `look`, sent as `view {
  side, split, wireframe }` on change and on `ready`; the sides locked while
  playing; `#pane-names` over the four panes; the camera button on a side goes
  to the free view first);
  **snapping** (`#snap`: a magnet button and, in what `#snap-more` opens, the translate / rotate° /
  scale increments, in the webview's state as `snap`, sent as `snap {
  on, translate, rotate_degrees, scale }` on change and on `ready`; a
  pointer event carries `ctrl` (Ctrl or Cmd), which inverts it while
  dragging; the keys ignore what's typed in the inputs);
  **transforming by keys** (G / R / S, as in Blender; `keyed`): the page
  reads the keys (first, in the capture phase, so X and the digits aren't
  X-ray's and the modes' meanwhile) and sends the whole of what they say at
  each as `transform { phase, mode, axis, plane, local, amount }`; a press
  of a button, Enter, Space or Escape ends it, losing focus or a Ctrl/Cmd
  shortcut cancels it; `#transform-mode`, at the bottom, says it; the
  helper's `transforming { on: false }`: nothing to transform, or over there;
  not while painting a grid (S, G and R do nothing); a status while the helper builds and starts, and *Restart the
  helper* if it stops (cargo's last stderr lines shown); a load error as
  a VS Code error notification (`notify.js`: shown if the text is still
  wrong a second later, once per error until it loads again).
- **Errors are notifications, not in the views** (owner, 2026-12-24):
  `notify.js`'s `errors()` shows them with `showErrorMessage`, once per
  view until the message changes; a webview's `{ type: "error" }` (the
  graph views' `fail`, the panels' own) goes to the log and a notification.
  Kept in the views: the inspector's compile errors and the State
  Machines view's parse error (what the content says, not a failure).
- **Undo and save are VS Code's own**, answered by the helper (above): what the
  gizmo and the tools do is written there, one Ctrl+Z each.
  The page doesn't stop key events, so VS Code's keys work in it.
- **Dropping assets** (`media/sceneView.js` → `sceneEditor.js` →
  `sceneEdits.dropAsset`): a content browser tile dragged onto the
  viewport (relayed `asset_drag`, above: outlined, its name by the
  pointer) posts `asset_drop` with the frame pixel; no helper running
  yet, or one that doesn't answer `place` in 5 s (older), says so; one from
  another project's content is refused. The editor queues `{kind, path}`
  (`drops`, emptied when a helper starts) and sends `place`; the
  helper's `placed { point, entity }` takes the oldest and edits the
  text in one change (undoable): a **scene** a new entity named by its
  stem at `point` with `PrefabInstance.prefab` (not the scene itself); a **mesh**
  a new entity with `MeshDraw.mesh` and no material (the engine's
  default checker); a **material** on `entity`'s `MeshDraw` or
  `SkinnedDraw` (nothing there: a message). This scene's own outputs are
  written `#gen.out`. A new entity is selected. Textures and fonts
  aren't droppable yet.
- **The fly camera** (owner, 2027-01-01; `media/sceneView.js`, "flying the
  view"): `#fly` or C sends `controller`. Flying, a right press over the free view
  isn't sent as `pointer`: a drag past 4 px, or a movement key, begins the
  flight (`fly`, then `motion`; Pointer Lock as Play takes it, `takeCursor`), so a click
  still opens the menu. While the button's held, its key listener is the
  page's first and lets no shortcut see them. Let go, Escape, blur or a hidden page
  end it. The tab's choice and speed are in `getState`; the last controller used in
  `globalState` (`okami.cameraController`), for new tabs.
- **Help** (owner, 2027-01-01): `#help` or ? lists every key and gesture
  (`media/shortcuts.js`, `SHORTCUTS`: a shortcut changed in `sceneView.js` is
  changed there too), named as on this system; it stays open while one works. ?
  while playing is the game's.
- **The viewport's menu** (owner, 2026-12-22; `media/sceneView.js` →
  `sceneEditor.js` → `sceneMenu.js`, `sceneEdits.addAt`): a right click
  that doesn't drag (4 px: a right drag turns or pans the view), not while
  playing, posts `context_menu`; the editor answers `context-menu` with
  `sceneMenu.menu`: **Add Entity ▸** Line (two points and a line, for a generator to read; P in point mode draws on), Particles (▸ the content folder's
  effects, at most 24: `effectItems`), Light (▸ Directional, Point: `kind` set, a
  directional one turned to slant down, `rotation_degrees = [-50, 30, 0]`), Camera, Voxel Grid, Pixel
  Grid, then prefabs (the ones placed lately first, `okami.recentPrefabs`
  in workspaceState, recorded whenever a `.prefab.toml` is placed, by the
  menu or a drop; then the content folder's others; at most 12; never the
  scene itself). Each row has an icon (owner, 2027-01-01; named in
  `sceneMenu.KINDS`, drawn from `media/menuIcons.js`: SVG, most of them Codicons' outlines, a kind's
  its component's in Properties; a new kind's goes in both). A pick posts `add_entity { what, path? }` and goes the
  drops' way (`drops` gets `{ kind: "add", what, path }`, `place` →
  `placed`): a new entity at the ground under the click, its component
  (`Light`, `Camera`, `VoxelGrid`, `PixelGrid`) as an empty table (its
  defaults), or a prefab as a dropped scene; selected. The menu is plain
  HTML in VS Code's menu colours (`#context-menu`), closed by Escape, a
  click elsewhere, the wheel or the page losing focus.
- **Run Scene in Web Browser** (`okami.sceneRunWeb`, the globe in the Scene
  panel's title bar, where the visualizers' eye was; owner, 2026-12-25): saves
  the scene and runs okami's `xtask web --dev --open` in a terminal
  (`launchFor(..).web`; [web](../design/web.md) step 5), the scene in
  `OKAMI_SCENE` as for ▶, never in the command (a file's name isn't safe in a
  shell). The terminal serves the page; the next press closes it. The
  visualizers keep their view in the Debugging tab and their command.
- **Run and debug a scene** (`sceneRun.js`, 2026-12-11): the Scene
  panel's title bar has ▶ *Run Scene* (`okami.sceneRun`, also the scene editor's
  toolbar button beside ▶, whose page posts `run`: `cargo run -p
  app` in a terminal) and *Debug Scene* (`okami.sceneDebug`: CodeLLDB's
  cargo launch, `vscode.debug.startDebugging`; without CodeLLDB it offers
  to install it or to run instead) for the scene the panel shows, saved
  first, started through `OKAMI_SCENE` (okami-engine). `launchFor(file)`
  is the plain part (tested): only a project's own `content/` scenes, with
  a `crates/app`.
- **The Brush Palette view** (`paletteView.js`, webview view `okami.palette`
  in the okami sidebar; its logic in `palette.js`, its page
  `media/palette.js`). **A CSG object** (`paint_sets { base: csg }`, csg.md
  §9 step 3; the bar at the scene editor's bottom then shows object, face and
  vertex mode (`#csg-object`, `#csg-face`, `#csg-vertex`; Tab cycles
  them) and in vertex mode the X-ray toggle (`#csg-xray`, or X; on unless turned off),
  `csg_edit { mode, xray }` kept in the page's state, resent to a
  new helper; pointer messages carry `alt` (a Ctrl/Cmd+Alt box takes
  away); `editor.csgMode`, `editor.csgGeometry` (face or vertex);
  a mesh of no CSG object (`base: mesh`) shows `#mesh-tools` instead:
  object, point, edge and face mode and X-ray, the modes `paint_sets {
  modes }` leaves out disabled and passed by by Tab; its mode is kept apart
  from a CSG object's (`meshMode`, `csgMode`), and `showEdit` sends the one
  that fits what's selected when it changes;
  leaving them clears the elements; in face mode 1–9 in the viewport
  post `face-brush-key`, the extension applying the brush with that
  number (`paletteKeys`) to the selected face): its face brushes
  (`csgGroups`, each tile showing the key the user gave it). First the set
  `material brushes` (`builtIn`: always there, headed "(built in)"): the
  `material` entries of the object's own palette, as `brush:<number>` tiles
  (`editor.objectBrushes` → `sceneModel.csgBrushes`; their pictures from the
  thumbnails index; a turned one's label says by how much), added to by a drop on a face.
  Then a group per brush set the object names (`editor.paintSets`; none:
  every one, then the types in none): its brushes of the set's types, then
  the types (`editor.faceTypes`, from `OKAMI_DESCRIBE=brush_types`'s
  `face_types`, each with its `sets`) as `type:<name>` tiles, to start
  another from. Last, its brushes of types no set shown has. A type
  outside its sets is refused (a number key's). A click is
  `editor.applyFaceBrush`: every face of `editor.elements` (the helper's
  `picked { elements }`, sent back with `select`) gets its brush
  (`faceBrushOf`: a number, or a brush, `{ type }`, which the object's palette
  finds by value or gets under the first unused number;
  `sceneEdits.setFaceBrushes`, one edit, a
  material brush keeping a face's `uv`), Ctrl/Cmd-click takes theirs
  away; the message under the tiles says how many faces are selected
  (`paletteEmpty`); a double-click opens a material's generator, or where
  the Rust registers a type (`rustFaceTypePattern`). **A grid:** every brush type of the active scene editor
  (`editor.voxelKinds`, from `ready { voxel_kinds }`), each with its icon
  if it has one (`editor.voxelIcons`, from `ready { voxel_icons }`), else
  a plain paintbrush (an SVG, also while its picture isn't built), as
  tiles, its name under it, grouped by brush set (`paletteGroups`: the
  painted grid's sets only, `editor.paintSets` from the helper's
  `paint_sets`; with none, every set (`editor.voxelSets`, from `ready {
  voxel_sets }`) then the types in none; set names shown only when
  there's more than one group). Content brush sets (content-brushes.md)
  arrive as `brush_sets { sets, icons }` once the helper has loaded them
  (`palette.withBrushSets`: a set replaces one of its name, its brushes
  join the kinds, their icons replace those of their kind); the page adds
  their kinds to the ones it paints. The scene editor's page is told the
  types allowed (`paint-allowed`, `allowedKinds`; null: all): number keys
  skip the others, and its badge says when the one painted is outside
  them. The view sends the page nothing it already shows (the scene
  editor says changes many times a second; each rebuilt every tile):
  `editor.iconFile` finds the picture (a picture file in content as it
  is, else the asset's thumbnail in the built content's `@thumbnails`),
  `partStyle` shows an icon's part by background size and position. A
  click is `editor.pickKind` (the page's `pick-kind`: painting with it);
  the one painted (`editor.paintKind`, from the page's `paint`)
  highlighted. A double-click (`open`) opens where the brush is defined
  (`openDefinition`): a content set's output in its generator's
  inspector (`contentSet`: the set's name is its path and output;
  `materialPanel.goToTile`), its tile (`brushTile`: the number of the
  generator's `tiles` entry with `name = "<kind>"`, found through
  `brushLine`) sent as `select_tile { tile, output }` (once the view is
  ready, if it was opening): the inspector waits for that output's
  inspection, selects its `tileset` node on the Graph tab (top level),
  tells Properties with the model's `select` (the tile grid selects it
  once: `TilesetForm::set_model`) and asks to show Properties; a Rust set's brush in
  the project's `.rs` files (okami and `target` left out) by
  `rustBrushPatterns`, best first: a registration with the name written
  out, a match arm on it (`"wall" =>`: a loop registering several), a
  `const` naming it, any mention outside a comment. Number keys: a digit over a tile gives it the key
  (`assignKey`: one brush a digit; again or Backspace: none), kept in
  `workspaceState` (`okami.paletteKeys`) and told to every scene editor
  page (`setPaletteKeys` → `palette-keys`), where 1–9 pick a brush (not
  while playing). Tests: test/palette.test.js, test/sceneView.test.js.
- **The Scene panel** (`sceneTree.js`, view `okami.scene` in the okami
  sidebar; its page `media/sceneTree.js`): the entities of the scene editor
  last active (`sceneEditor`'s hub: `currentEditor()`, `onDidChange` on a
  switch or a text change), **as the helper told them**
  (`session.copy.list()`), so empty until one is up. **A webview, not a tree
  view**: VS Code never tells an extension what the pointer is over in a tree
  view. (`resolveTreeItem` is called on a hover, but after the tooltip's
  delay, once per item, and nothing says the pointer left.) So the page does
  what a tree view would: folding (kept per scene in the page's state),
  Shift/Ctrl/Cmd-clicks, arrows, Home/End, typing a name's start, dragging,
  VS Code's menu (`webview/context` in package.json, a row's
  `data-vscode-context` naming its entity), *Collapse All* in the title bar.
  `sceneRows.js` makes the rows (no `vscode`), each with its depth: entities
  under their parents and, under a voxel grid, what its brushes made (the
  helper's `made`, kept as `editor.madeList`): a group per cell or chunk,
  folded at first, their entities greyed and without the file's commands.
  Rows show names only, not their components (owner, 2026-12-05: those are in
  the Properties tab). Icons are Codicons as SVG (`media/menuIcons.js`): one
  more kind of icon is one more there.
  **Hovering** a row outlines what it is in the viewport: `hover { id }` from
  the page, `editor.hover`, the helper's `hover { entity }`, or `{ made,
  group }` for what a brush made (`group`: all its cell or chunk has). Left,
  the panel hidden or another scene shown: `hover` with nothing.
  **What's selected is the editor's** (`selection`, and `selected`, the active
  one: the gizmo's, Properties shows it; or `made`), and the page shows it:
  `onDidSelect` fires whenever it changes, from anywhere, and `onDidPick`
  (a click in the viewport) also brings the row into view. The page says
  `select { ids, active }`: `editor.selectMany`, or `editor.selectMade` for a
  brush's, alone. test/sceneTree.test.js fakes `vscode`, the page and the
  editor. A new helper is always told
  the Timeline's animation (`time`, even `main` at 0): told nothing it
  would draw every animation's tracks, while a gizmo move is keyed only
  into the Timeline's (else written as the entity's own value, which
  another animation's track then puts back: the lights example's lamps,
  each bobbing, wouldn't move). Delete, Copy, Cut and Duplicate
  take the whole selection (an entity's menu outside it: that one);
  a paste selects every top entity pasted. Commands: Add Entity (title
  bar), Add Child (inline, menu), Rename… (F2, Enter on macOS: refuses a
  taken or empty name, renames the `parent =` lines naming it), Delete
  (inline, Delete / Cmd+Backspace; asks when it has children, which go
  with it; in the viewport too: Delete, or Cmd/Ctrl+Backspace, posted
  as `clipboard { action: "delete" }`; the panel takes Delete and
  Cmd/Ctrl+Backspace on every platform); Copy, Cut, Paste, Duplicate (menu; Ctrl/Cmd+C, X, V, D with
  the panel focused, or in the viewport: VS Code runs C/X/V there as the
  page's copy/cut/paste events, `sceneView.js` posts `clipboard` (the panel's page the same way, as `command`), once
  within 150 ms as one can come twice; D is its keydown; the extension
  runs the same commands and gives the tab the keyboard back): the
  entity and everything under it as a scene's text on VS Code's clipboard
  (`copy`), so it pastes into another scene or a text file; `paste` adds
  them at the end, a taken name made free (`lamp` → `lamp 2`) with their
  `parent`s following, the top ones beside the selected entity (its
  parent), or with nothing selected at the top; all of those
  selected. Duplicate pastes beside the original, the clipboard
  untouched. Tracks and state machines naming them aren't copied;
  anything but `[[entity]]` tables on the clipboard is refused;
  dragging onto an entity reparents, onto the empty space
  below: to the top (never under itself). A parent without a name is
  given one. Each is one step: Ctrl+Z in the scene editor tab undoes it (the
  tree, focused, has no undo of its own).
- Tests: `test/sceneModel.test.js` (what Properties shows: entities, defaults, tracks' marks, behaviours, overrides, effects, faces),
  `test/sceneEdits.test.js` (what each edit asks), `test/sceneMenu.test.js` (what the menu adds).
  `test/sceneSession.test.js`: the copy, its changes, steps, with a fake
  helper. The whole tab was run against a stand-in `vscode` and the real
  helper (not kept; the page must answer each `frame`, or no drop is placed).
- **A CSG face** (design/csg.md, "As built (step 5)"): the one face
  selected in geometry edit (`editor.elements`, `selectedFace()`; a click
  outside geometry edit selects the primitive whole, so `editor.face`
  stays null). `showEntity` puts the face's section
  first (`sceneModel.faceModel`: `Face: <name>`, its `brush` a drop-down of
  `object`, the object's palette (its `BrushSets`'), each with how many faces have it, and
  `make unique`, a copy under a number of its own; then that brush's `type`,
  `material` or one of the game's face types from `brushTypes.js` (in the object's sets), and its
  fields, defaults dimmed). Its edits (component starting
  `sceneModel.FACE_SECTION`) are of the piece's `FaceTopology.brush`, or the object's palette
  (`sceneEdits.setFaceField`, `setFaceBrushes`). A material dropped on a face (`placed { face }`) sets that
  face's brush (`dropAsset`). The viewport's menu adds CSG objects, boxes
  and wedges (`addCsgShape`, as mesh data). A piece moved to another object
  or pasted there gets that palette's numbers for its
  brushes (the helper's `scene/csg.rs`, in the same undo step); one copied without its object has them in a
  comment ahead of it (`# brushes of "room": { 2 = ... }`), which
  its `paste` reads. Tests: `test/sceneEdits.test.js`.
- **The entity's properties** (the Properties tab, while a scene editor
  is the source followed: `sceneEditor.js`'s `source`, `showEntity`;
  the view `crates/okami-webview/src/entity.rs`): on every selection,
  change, `ready` (the helper's component names), `error` or
  `loaded`, the selected entity is read from the copy
  (`sceneModel.entityModel`: each component's `key = value`
  lines; `parseValue` reads strings,
  numbers, booleans and arrays of them; anything else, an inline table
  or a date, has no `value` and is shown as written, read-only) and sent.
  **An entity a brush made** (`picked { made, components }`: not in the
  file) is shown from its components (`sceneModel.madeModel`; the grid as
  its parent) and kept as `editor.made` (selecting anything else clears
  it; a new helper is told again, `select { made }`). Its first edit, in
  Properties or by the gizmo (`moved { made }`), writes an override of it
  under the grid (`sceneEdits.madeChange`: named `<name> (<cell>)`, a
  `BrushOverride`, a copy of the component edited), selects that and
  changes it as any entity; removing a component is refused.
  **An override** shows the components its brush gave it that the file
  doesn't write too (`made_components`, `sceneModel.withBrushComponents`:
  after its own, fields dimmed as not written); an edit to one (or a gizmo
  move, for `Transform`) first copies it whole into the scene,
  since an override's component replaces
  the brush's whole; removing one is refused.
  Fields a tool writes, not a person (`ready { tool_fields }`, from
  `ComponentRegistry::set_tool_fields`: a `VoxelGrid`'s `cells`, a
  `BrushSets`' `palette`) aren't shown at all (`sceneModel.withoutToolFields`).
  A component with no value to show (`sceneModel.withNotes`): mesh data says
  how much there is ("8 points, edited in the viewport"); one with nothing to
  set (its `defaults` an empty list: `Client`, `PointBvh`) is its name alone,
  with no arrow; one whose defaults aren't known says so.
  The entity's name is a title at the top, its icon the scene tree's
  (`sceneModel.entityIcon`) standing on the name's baseline, in line with the components' below; pointed
  at it has an outline, clicked it's a text box (`EntityView::title`).
  Component names are shown in words (`okami_ui::spaced`: `MeshDraw` as "Mesh
  Draw", `Collider2D` as "Collider 2D"), the name files use on hover.
  Assets are named without the `.<kind>.toml` of okami's own files (`content::asset_name`:
  `cube`, `mesh · scenes/lib`), the whole path on hover; one that isn't there as written.
  **Each component has an icon**, before its name and in *Add component*
  (`ready { component_icons }`, from `ComponentRegistry::set_icon`, a Codicon's
  name; `entity.rs`'s `component_icon`): a new component of the engine's needs one
  no other has (`every_component_has_an_icon`, okami-examples' tests); a game's
  without one gets `symbol-misc`.
  **Brush sets** (`BrushSets.sets`): `sceneModel.withSetOptions` gives the field
  `brush_sets { names, built_in, content, elsewhere }` (`names`: the sets with brushes for the
  entity, a voxel grid's, a pixel grid's (a set's `grids` in `ready { voxel_sets }`) or a CSG object's faces'), and the webview draws a row per set
  (an icon, its name, a content one's path under it) with a ✕ and *Add brush set* (`brush_sets.rs`; `content`: the content folder's
  `brushes` outputs too, from its listing); `built_in`, a CSG object's `material
  brushes`, a row that can't be taken away; `elsewhere`, the sets for something else, counted
  under the menu's list, named on hover.
  With the helper's `ready { defaults }`, the fields the file leaves out
  are there too (`default: true`, the default's text and value; in the
  component's order after the written fields that have none, a mesh's
  paths; no `rotation_degrees` beside a written quaternion `rotation`),
  their labels dimmed; editing or keying one writes it as any other
  (owner 2026-12-09: an animated `Camera.eye` the file didn't write
  wasn't shown).
  Selecting makes the tab follow this scene editor (`properties.follow`)
  but doesn't open it (owner 2026-12-22: only a double-click should): a
  double-click in the viewport (`dblclick` → `show_properties`; not
  painting, not playing) or on a Scene panel row (`open`) calls `editor.showProperties()`, which
  reveals it without focus. Picking in the Scene
  panel doesn't make the editor's tab active, so Properties kept showing
  what it followed before (a content browser's selection).
  - A field the helper gave words for (`ready { choices }`: an enum's,
    found by `okami_ecs::field_choices`) is a drop-down
    (`sceneEditor.js` `withChoices` puts them on the field; a word not
    in the list is shown marked; owner 2026-12-05: a sprite's
    `billboard`). Otherwise the view picks an editor by value: a checkbox, a whole number
    (written whole: `index = 3`), a float, a text box, 1–4 numbers in a
    row (a colour swatch first when the key has `color`/`colour` and 3 or
    4 values; its numbers are 0 to 1: an edit clamps, a value out of
    range in the file is shown as it is until edited, owner 2026-12-05). It applies a
    change to its own copy at once and sends `entity_change { entity,
    change: { kind: set | rename | add_component | remove_component, … },
    source }`; consecutive sets of one value send only the latest.
  - Each is an edit (`changedEntity`), one step; a value dragged, one for the
    drag. A set keeps how its number was written (`formatValue`). One the
    helper refuses (the scene wouldn't load) is a warning, and the form goes
    back to what the scene has. Of what a brush made, the change makes its
    override too, which is selected once told.
  - Undo/Redo in the Properties tab: the scene editor tab is shown (VS Code's
    `undo` acts on the active editor) and `undo`/`redo` run there.
  - **Asset fields** (owner, 2026-12-05): the source's `context` (sent
    before its state whenever it's followed: `propertiesView.setContext`)
    is `assets { listing: { root, dirs, files, thumbnails } }`, the
    scene's content folder (`content.scanContent`; the texts of scenes
    and libraries only, this scene's as the editor has it; `thumbnails`
    the built folder's `@thumbnails/index.json` items), sent again 300 ms
    after a change there or to the thumbnails' index (file watchers); its
    `read { path }` is answered with `content.readAsset` (`@thumbnails/`
    from the build folder). The view finds every output of those texts
    (`Listing::index_outputs`, with `inside::inside`, as the content
    browser goes inside). **Every value naming an asset is a tile, never
    text** (owner, 2026-12-09) (`assets::AssetRef::of`): a file in the
    folder, or anything like a path (a folder and an extension, no
    spaces: missing → a warning), or a generator's output (`#gen.out`,
    the scene's own: the model's `scene` path; `file#gen.out`). Drawn as
    `assets::asset_field`: a 40 px tile (preview: a picture's or font's
    own, else its thumbnail (`Listing::preview`); name; kind · folder,
    or · this scene / its file; a chevron). Clicked, an egui `Popup`
    drops down an `AssetPicker` (its folder and filter kept in egui's
    memory per field; opened at the current asset's folder): the
    breadcrumb, a filter, the folders that hold assets of the field's
    kind (a file's by name, `assets::kind_of`; an output's as its
    generator says), those files and the outputs of that kind of the
    scenes and libraries there (this scene's first) as tiles; a click
    sets the value (`set`; this scene's own output written `#gen.out`). A
    button in the field (and by a selected file's title, `InspectModel::open`)
    **opens the asset** (owner, 2026-12-11): `open { path }`, done by
    `contentPanel.openAsset` as a double-click on its tile is: a file in its
    editor, an output in the inspector. Each field is a drop zone (`zone`:
    component and key); the page (`acceptAssetDrops`) takes relayed
    `asset_drag`s (`drag_hover` while moving), over a zone, and hands the drop to
    the app as `asset_drop { zone, path, root }`: set if the root is the
    scene's content folder and the asset (a file, or an output dragged
    from inside a scene or library) is of the field's kind, else an error
    shown above.

## The Timeline (`okami-webview/src/timeline.rs`, `timelinePanel.js`)

Design: [design/timeline.md](../design/timeline.md) §5.

**A camera's row has a camera button** (`look_button`; design/timeline.md §5): `timelinePanel.js` sends which entities
have a `Camera` (`cameras`, from `sceneModel.cameraNames`) and the one flown (`looking`); a click posts `look_through {
entity, on }`, `sceneEditor.lookThrough` sends `through { on, entity }`, and the helper's `camera { entity }` says what is.

- **A webview view** (`okami.timeline`) in a panel container of its own,
  `okami-timeline` (a tab of the bottom panel after Content, icon
  `media/timeline.svg`; owner: "a separate tab", so it isn't stacked
  under the content browser); `webviewHtml(…, "timeline")` runs
  `TimelineApp`. It follows `sceneEditor.currentEditor()` (its
  `onDidChange`: another editor, or its text changed) and posts
  `scene { file, text, time, animation, marks }` or `clear`.
- **Curves and gradients** (design T12): `graph(track, clip, marks)` says how a
  lane shows its track (`Graph::Curve { min, max }`, the field's range, else a number's lowest and highest in the clip;
  `Graph::Gradient`), `draw_graph` samples it every other pixel and just
  before and at each key (a constant key's jump). `marks` is the helper's
  `ready { field_marks }`, kept as `editor.fieldMarks`; Properties gets the
  colours as `Field::color` and the ranges as `Field::range` (`sceneModel.withMarks`). While a key is
  dragged the track drawn is `dragged(…)`. A number's key dragged up or down
  (`KeyDrag { upright, by, raise }`) changes its value: `graph` still reads the row's own
  keys, so the scale holds; let go, `move_keys` asks for a `set_key` per number, then `move_keys` if
  the time changed too (the values first: their keys are still at their indexes).
- **The rows are a tree** (design T13): `lines()` gives each entity, its
  components, their tracks (a `Transform`, all one track, is a line beside the
  components); `closed` holds what's closed, by name, until another scene is
  shown. `toggle` also drops a selection it hides, so Delete can't take a key
  nobody sees. Their icons come with `scene`: `entity_icons`
  (`sceneModel.entityIcons`) and `component_icons` (`editor.componentIcons`, the helper's).
  A field's icon is its type's (`entity.rs`, `FieldType`): Properties tells it by
  the value, choices and layers (`of`), the Timeline by the keys (`field_type`).
  A right-click on a track or a key opens `track_menu` (delete it).
- **A particle effect's tracks** (design/particles.md, *Tracks*) are shown by
  the same `TimelineApp` (`playhead: false`: a particle has a time of its own, so no playhead, nothing that moves it, no *+ Key*: a double-click
  on a row makes one), inside the inspector (`material.rs`, `effect_ui`:
  `show_effect` with the file's text, `contents`, `take_edits`). A track is
  a `Row` of field `life.<name>` in one animation of length 1, `fps` 100, so
  rows, keys and curves are the same code; `effect_bar` instead of the
  animation's. Here the view **makes the edits itself** (`effect_tracks.rs`,
  `toml_edit`); each is one of the inspector's own changes (its undo, its
  `edit`). The inspector's two tabs for an effect are `effect.rs`: the
  functions come with the inspection (`functions`, those of the file as
  saved named by `effect`), all of them with their code, so one chosen is
  shown before it's saved; the preview, and the places to click, wait for that.
- **Reads only** (a scene's). `read` parses the text as a `toml::Table`, each `track`
  item into an okami-animation `Track` (then `check`), keeping its
  animation, entity and field even when it fails, so a broken track is a
  row with its error; the `[[animation]]`s and `[timeline]` are checked as
  `Tracks`, and the view's `Clip`s built over every row (a broken track's
  animation still listed). Text that isn't TOML (mid-typing) keeps the last
  rows.
- **Sounds** (`timeline/sounds.rs`, design/timeline.md §9): blocks on lanes above the tracks, in the same scroll
  area; a box begun over them takes sounds, below them keys (`Sounds::bottom`). Asks `sound_edits { edits: [{ kind: add | set |
  delete, … }] }`, a `set` or `delete` naming the sound's index *and* clip, so an edit meant for one that has
  moved is refused; several are deleted last first. Told `waveforms { clips }` (the helper's) and `audio { config, listing }`
  (config/audio.toml, whose buses it offers, and the content folder's sound files): `timelinePanel.js` sends each only
  when it changes or another editor is shown (waveforms are large). `time` carries `playing: true` as it plays; pausing says `time`
  once more without it, so `setTime` mustn't drop one with the same time.
- **Clips on characters** (`timeline/poses.rs`, design/timeline.md §10): `Line::Clips`, a line per lane under the character's. Asks
  `clip_edits { edits: [{ kind: add | set | delete, … }] }`, as sounds' are. Told `clips { files }` (`gltfClips.js`: the `.glb` files'
  animations, lengths and joints, read from their JSON, again only when a file changes) and, with the scene, `characters` (`sceneModel.js`).
- **A sound's volume and pan** (`part_row`, `part_of`, `sound_key`): two rows under each open lane (`Sounds::open`), of all its
  sounds; their keys are selected on their own (`Sounds::keys`: sound, which, place), never with sounds or tracks' keys. Times are
  from the sound's start; a drag shows `as_dragged`, by the same `drag_keys` that makes the edit. Every change is a `set` of the whole sound.
- **One animation at a time** (`animation`): rows of others are hidden. On
  a scene newly shown it takes the message's `animation` if the file has
  it; after that the view is the one that picks (a `scene` message in
  flight with the old name would otherwise flip it back), unless its
  animation is gone (renamed in the text, deleted): then the first, posted
  as `time`. `pick` starts it from 0 and fits the window to its length.
- **Selected keys** (`keys`: track and index): a box (`box_select`, a drag of
  what's behind the rows, over the keys' places as drawn), or clicks. Moved
  (`MoveKeys`) and deleted (`DeleteKeys`) as one `track_edits` message, the last track's edit
  first, since a track whose last key goes moves those after it: one step to
  undo. Found again in the next text by track and time (`selection`, `settle_selection`).
- **Snap** (`snap`, on): `snap(t, fps, frames)`; Shift inverts it while
  dragging a key, scrubbing or double-clicking. The length field is drawn
  with its value raised into its range (a `DragValue` clamps a 0 shown and
  reports a change otherwise). Numbers that change while playing or
  dragging (the playhead, the frame, a key's time and values) are drawn
  at a fixed width (`steady`: their widest text), so the bar doesn't
  jump. The names column is `names_width`, dragged
  by an edge hit-box over the ruler and rows.
- **The ruler** counts seconds, and frames (`24f`) once zoomed in until a second is 224 px wide (owner, 2026-12-29; `Window::step`): a number
  of frames that divides the frame rate, so whole seconds stay on it.
- **Stripes** (owner: as Blender's): the second half of each gap between the
  ruler's numbers is a faint vertical band behind the keys (`Window::bands`, by the
  ruler's own `Window::step`), so they follow zoom and pan.
- **Asks by kind:** `time { seconds, animation }` (the editor's
  `setTime`: sent to the helper as `time`, again when it restarts; a
  switch redraws Properties, whose `animated` marks are per animation),
  `track_edits { edits: [{ kind: set_key | move_keys | delete_keys | delete_track, track,
  entity, field, … }] }`, `key { edit: { animation, entity,
  field, time, value } }`, `animation_edit { edit:
  { kind: add | set | rename | delete, name, … } }`
  `fps { fps }`, `undo`
  / `redo` (the scene editor's `history`). The panel passes each on to the helper as the change of that
  kind (the editor's `change(make)`); refused: the scene is sent again, undoing the view's own copy.
- **Selection survives a move:** `reselect` (track, time) finds the key
  again in the next text; another file clears the selection and fits.
- **Playing** is the view's: each frame adds `stable_dt` and posts
  `time`; at the animation's length it wraps (looping) or stops there
  (played again at the end: from 0). A hidden
  view stops repainting, so playing pauses.
- **The edits are the helper's** (okami-editor `scene/animations.rs`, tests `tests/scene_animations.rs`): a key goes into the first track
  of that animation, entity and field, replacing one within 0.1 ms, else a new track (`animation =` written unless `main`; a number
  on a track of lists is spread, and back); keys are re-sorted, one moved onto another replaces it, the last deleted takes the track;
  `set` makes the table of an animation only tracks name; renaming and deleting one reach its tracks and the machines' states and
  transitions. Renaming an entity renames its tracks' `entity`; deleting it, or a component, deletes their tracks.
- **A `Transform` is one track** (`field = "Transform"`, keys of
  `translation` / `rotation_degrees` / `scale`): `isKey` takes a value key
  or a key of parts; `sceneModel.trackFields` lists it as `Transform.<part>` for
  each part a key has (so Properties marks them); a key of a
  `Transform.<part>` sets that part on the key at that time or
  a new one, which is given the parts it lacks, so it holds the whole
  Transform (from okami-animation's `Track::sample`, else the entity's own;
  a rotation written near the nearest rotation key by `near_degrees`,
  so slerp's 180° rule holds; a scale fitted to the track's shape);
  `track_edits`' `set_key` takes `part` with `value`. The view's key bar
  shows a Transform key's parts (*Move*, *Turn °*, *Scale*) and, on one
  written by hand without all three, *+ Whole Transform*. The view asks
  for one part when it keys a Transform (one edit, one undo). Every key is a diamond; a linear
  segment is a line, a constant one a bar.
- **Keying from Properties:** `entityModel(copy, id, animation)` marks
  fields a track of that animation animates (`animated`); `entity.rs` draws a key button (a diamond, filled when
  animated) before every number or 1–4-number value, sending
  `entity_change { kind: key }`. In the scene editor, `key` and a `set` of
  an animated field go to `keyTrack` at the playhead, in `editor.animation` (a `set` still waits
  `COMMIT_MS`), and a gizmo `moved` keys the animated `Transform` parts
  and writes the rest. The model carries the `playhead` (time, animation, the
  tracks' text) when a field is animated: `EntityView::sample` shows such fields' values there
  (`Read::values_at`), and a light `playhead { time }` message follows it.
- **Screenshot:** `cargo run -p okami-webview --example screenshot --
  timeline <file.scene.toml> <out.png> [sounds=<messages.json>] [x,y …]` (playhead at 0.5 s).

## The State Machines view (`okami-webview/src/machines.rs`, `machinesPanel.js`)

Design: [design/state-machines.md](../design/state-machines.md) §6.

- **A webview view** (`okami.machines`) in a panel container of its own,
  `okami-machines` (a bottom-panel tab after the Timeline, icon
  `media/machines.svg`); `webviewHtml(…, "machines")` runs `MachinesApp`.
  It follows `sceneEditor.currentEditor()` like the Timeline: `scene
  { file, text, time, animation }` or `clear`.
- **The graph is `GraphCanvas`**, its viewer `Viewer`: a node per state
  (a tab *Start* over the initial one, its animations under its rows; green while the preview is in it), one input pin (entered), an
  output row per transition leaving it (a selectable label: ⚡ trigger or
  *on finish*, the blend, ▸ its animation), wired to the target's input; an
  *any state* node for `from = "*"`, when there are any. Places are the
  file's `place` (a state without one is laid out); a drag is reported as
  one `places` edit.
- **Reads only.** `read` parses the text (`toml::Table`) into okami-animation
  `Machines` and builds them over the Timeline's clips (`timeline::read`,
  shared); an error is shown above the graph, the last good machines kept.
- **Asks by kind:** `machine_edit { edit }` (`MachineEdit`, made by
  the helper, okami-editor `scene::machines`; a transition is named by its index among its
  machine's, file order), `layers { layers }` (the editor's `showLayers`),
  `time { seconds, animation }` (when a preview stops: the playhead
  again; `setTime` resends it after layers even if unchanged), `select
  { item? }`, `undo` / `redo`.
- **Preview** is the view's: a `MachinePlayer` advanced by `stable_dt` each
  frame, its `layers()` posted. **Transitions are taken in the graph**
  (owner, 2026-12-10): each row has a ▶ left of its label (`TAKE_WIDTH`,
  drawn by hand so it's exactly that size, its room kept when not
  previewing, so nodes don't resize), live when `MachinePlayer::take` on
  a copy would start it (that transition, not its trigger by name: one
  name may be on a state's own and an any-state transition; on-finish
  ones too). The bar keeps ▶ / ■ / ⟲ and the status, at a fixed width
  (its widest).
- **Properties:** `select` makes the panel's Properties source (`{ type:
  "machine", item }`) and follows it; Properties draws `MachineForm`
  (machine_form.rs: a state's name, initial, animations, delete; a
  transition's from, to, trigger or on finish, blend, animation, delete),
  whose `machine_edit`s come back to the panel. Undo/redo there go to the
  scene editor.
- **The bar** is `graph_bar.rs`'s, which the Behaviours view shares: the one shown, + and a gear (its name, deleting it; a name
  typed counts as the menu closes), and at the right fit and an ⓘ that says how the graph is used.
- **The edits are the helper's** (okami-editor `scene/machines.rs`): a state renamed is renamed in its transitions and `initial`;
  deleted, its transitions go; a machine renamed or deleted takes its tables along.

## The Animation Tree editor (`okami-webview/src/tree.rs`, `tree_text.rs`, `tree_form.rs`, `treePanel.js`)

Design: [design/third-person.md](../design/third-person.md) §6.

- **A custom text editor** (`okami.animationTree`, the default of `*.animation.toml`), apart from the scene editor: a tree is a
  file of its own. `webviewHtml(…, "animation_tree")` runs `AnimationTreeApp`. The document is VS Code's.
- **The view alone makes edits**: a `TreeEdit` (okami-animation `tree_edit.rs`) is applied to the text by `tree_text::edited`
  (toml_edit, comments kept) and sent as `edit { before, after }`. Properties' edits (`tree_edit`) go to the view too. The
  extension puts them in one after another, over `before` only (else the view gets the text again).
- **Undo is `textHistory.js`**, not VS Code's: that reaches only the active editor, and half the edits are made in Properties.
  Ctrl+Z comes by a keybinding (`okami.undoTree`); the view mustn't also listen for it. Changes within 300 ms are one step.
- **It plays in the view**: `Tree::advance` each frame, `Tree::weights` for what's green. `gltfInfo.js` reads the clips' lengths
  and the joints from the glTF's JSON (`models`).
- **The character** is a `LivePreview` in the helper ([okami-preview](okami-preview.md#an-animation-trees-character)), told where
  the tree is each frame (`pose { state }`) and the file's unsaved text.
- Looked at with `screenshot -- animation_tree <file> <out.png> models=<json>` (and `inside=`, `select=`, `"velocity:=[0,5.7]"`, `preview=<jpg>`).

## The Behaviours view (`okami-webview/src/behaviours.rs`, `behavioursPanel.js`)

Design: [design/behaviours.md](../design/behaviours.md) §7 step 2.

- **The game's own blocks** come from the helper's `ready`
  (`behaviour_blocks`, okami-editor's `behaviour_blocks()`), kept on the
  scene editor (`editor.behaviourBlocks`) and posted before the scene as
  `blocks { blocks, tags, signals, game_enums, fields }` (what name pins' drop-downs
  offer: the project's tags, the game's signals, the enums it defines for the engine's nodes, each component's fields;
  `BehavioursApp::options`, sent on as each pin's `options`). The view registers them in its catalogue (its menu
  group *Game*); until they come, a node it doesn't know has no pins and
  isn't called a mistake.
- **A webview view** (`okami.behaviours`) in a panel container of its own,
  `okami-behaviours` (a bottom-panel tab after State Machines, icon
  `media/behaviours.svg`); `webviewHtml(…, "behaviours")` runs
  `BehavioursApp`. It follows `sceneEditor.currentEditor()`: `scene
  { file, text }` or `clear`.
- **The graph is `GraphCanvas` with wiring**, its viewer `Viewer`: a node
  per named node and per inline pure node (path `owner.pin`, nested ones
  `owner.pin.pin`; a variable read by name in a pin, `x = "open"`, is
  an inline `get_var` node there: `add_node` makes it, `node_mut` writes
  it out as `{ op = "get_var", var = "open" }` before editing it, and
  hoisting writes it so), an action's first input its exec input, the
  catalogue's data pins after it, text pins (component, field, signal,
  animation, …) in the body; exec outputs then data outputs on the right.
  Each kind has its icon and its heading's colour. A `then`
  list's order is in its pin's tooltip (numbers over the targets were
  removed: the owner, "get rid of them"). Places are `[behaviours.<name>
  .places]` (`name = [x, y]`); a node without one is laid out (`lay_out`:
  columns by exec depth from the events, each column wide enough for its
  nodes' inline ones, which stack left of their owner and `INLINE_DROP`
  below its top, under the exec wire coming in; a named value node (no
  exec wires) sits the same way by the action first reading it; nodes go
  in the order they run, depth first, so a fan-out's first row is above its
  second and a chain is level). Exec and data
  colours follow the theme (`exec_color`, `data_color`). A drag writes the
  dragged node's place **and every laid-out node's**, so laying out again
  can't shift the ones not moved.
- **It works its edits out itself** (`toml_edit::DocumentMut`, then
  `change()`), on a document made of what it was told (`scene { revision, text, entities }`: the scene's own tables, and entities with
  their `Behaviour`): `edit { revision, changes }` is what differs (`set_part` of `behaviours`, `set`/`remove` of a `Behaviour`), which
  `behavioursPanel.js` passes on only if the scene is still that `revision`, else it sends the scene again. Edits: add,
  rename (entities' `Behaviour.graph` follow) and delete a behaviour; add
  a node (`OpInfo::new_table`, placed where the menu opened); wire (exec:
  appended to `then`; data: `"name.pin"` or `"name"`, an inline source
  first hoisted to a named node); unwire; moves; variables' nodes (the
  background menu's Variables: *New variable*, `new_variable`, a
  variable and its get node in one change; each variable's Get/Set,
  `add_variable_node`); and the Properties form's `BehaviourEdit`s
  (`set_pin`, `delete_node`, which rewrite every reference;
  `rename_variable` (starting value, `var`s, value pins naming it,
  entities' values), `set_variable`, `set_comment`; `rename_node` is
  still read but the form no longer names nodes). A variable is its
  nodes: `build` lists those `get_var`/`set_var` nodes name as well as
  `[variables]`, and `prune_variables` drops a variable (and entities'
  values of it) once no node names it, after a pin edit or a delete.
  Nodes are titled by `Node::title` (what they do to what; the name pins
  it shows aren't listed again in the body), marked by `icon` (send,
  play, stop, `fire` a state change (`ARROW_SWAP`), `set`, a variable,
  else their kind's) and `tint` (events red, actions blue, values green,
  a variable's nodes purple), and show `comment` over
  their left corner, a `then`'s order over the right.
- **Properties:** `select { item }` (a `BehaviourItem`: the node, its op's
  doc, each pin's value or wire, and the names to suggest) goes to
  Properties as `behaviour`; its `BehaviourForm` asks `behaviour_edit
  { edit }`, forwarded to the view as `apply { edit }`. `undo`/`redo` from
  the view run VS Code's on the scene document.
- **Seeing it:** `cargo run -p okami-webview --example screenshot --
  behaviours <a .scene.toml> <out.png>`.

## The WebAssembly build

`cargo xtask webview`:
1. `cargo build -p okami-webview --lib --target wasm32-unknown-unknown --profile wasm`
   (profile `wasm`: release, no debug info, `opt-level = "s"`, LTO);
2. `wasm-bindgen --target web` into `tools/okami-vscode/media/webview/`
   (git-ignored).

- `wasm-bindgen` (crate) is pinned with `=` in the workspace: the CLI
  must be **exactly** the same version. The xtask checks and prints the
  install command.
- eframe on the web renders with **glow (WebGL2)**: `okami-webview` adds
  the `glow` feature for wasm32 and picks `Renderer::Glow`. wgpu 30 here
  has no WebGL fallback and webviews may lack WebGPU. eframe's default
  `wgpu` feature is still compiled in (workspace default features); turning
  workspace eframe defaults off would shrink the bundle.
- The webview CSP allows `'wasm-unsafe-eval'` (compiling WebAssembly) and
  `connect-src` to the extension's resources (the loader fetches the
  `.wasm`), nothing more. `retainContextWhenHidden` keeps the view's state
  across tab switches.
- Messages cross into Rust as JSON strings (`OkamiView::receive`) and
  out through a JS callback (`post`), so the only schema is the protocol's.

## Testing

- `cargo test -p okami-block` (`tests/snapshot.rs`), `-p okami-protocol`
  (wire shape), `-p okami-vscode` (the workstreams on their threads vs. a
  fake host: hello, snapshots, garbage input, reconnecting, flush,
  stopping during a blocked read), `-p okami-ui` (layout), `-p okami-webview`
  (messages; draws headless).
- `npm test` in `tools/okami-vscode` (session server vs. a fake okami).
- Not automated: the webview itself. Run the extension (F5 in
  `tools/okami-vscode`) with `cargo run -p okami-vscode --example demo`.
