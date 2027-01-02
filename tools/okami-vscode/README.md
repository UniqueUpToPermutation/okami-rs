# okami for VS Code

- **Projects:** see your okami projects and create new ones (*okami: Show
  Projects*, the **Projects** view in the okami sidebar, or *File → New
  File… → okami Project*). Open or run them from there.
- **Content:** browse a project's `content/` folder as tiles with
  previews (images, fonts) and edit how each file is built in the
  **Properties** view (click a content folder under a project in the **Projects**
  view).
- **Debug visualizers:** navigation graphs, colliders, culling bounds and the
  trees of both drawn over the scene, in running games and the scene editor: tick them
  under **okami Debugging** in the activity bar, or run *okami: Debug
  Visualizers…*.
- **Inspection:** a running okami shows every workstream, its block tree,
  and the compute graph (blocks, port links, mailbox links, execution
  order).

## Projects

An okami project is a folder (and Cargo workspace):

```
my-show/
├── okami.toml          the project's name
├── config/engine.toml which modules the engine creates, and their settings
├── config/render.toml the renderer's settings (config/audio.toml: the audio's)
├── content/           textures, sounds, ...
└── crates/            the project's code: app (the binary), and any modules of its own
```

A new project is a git repository (branch `main`) with okami as a git
submodule at `.okami`, cloned from GitHub's okami (`main`), everything
staged for your first commit. Creating one runs okami's own tool from an okami
source folder: the open project's `.okami`, else setting
`okami.sourceFolder` (you're asked once if neither). The first time, that
compiles the tool, so it takes a minute. New projects go in
`okami.projectsFolder` (default `~/source/repos/okami-projects` if
`~/source/repos` exists, else `~/okami-projects`), which the page also
lists, along with projects opened recently.

**One project per window.** **Open** (on the page, *okami: Open
Project…*, or the Projects view's welcome) opens a project in this window,
in place of what's open; VS Code asks to save first. The window's project
is its first folder that is an okami project, or okami's own repository,
which counts as one project (its content folders: the engine's and the
example projects').

**The engine is the project's own.** A project builds against the okami
in its `.okami` submodule, pinned to a commit the project records. The
Projects view shows it as *okami* under the project; change okami there
(its content and its code, in `.okami`), commit in `.okami`, then commit
the project (the new pointer). New projects set `submodule.recurse` (pull
and checkout update `.okami`) and `push.recurseSubmodules=on-demand`
(pushing the project pushes okami's new commits first). A project cloned
without `--recurse-submodules`, or an old one with a `.okami` link to a
checkout, shows a warning instead: click it (*okami: Fetch okami*) to run
`git submodule update --init`, or add the submodule (removing the old
link; the checkout it pointed at stays).

Run a project with **Run** on the page, the inline ▶ in the Projects view,
or `cargo run -p app` in the project. It connects here, and its graph
opens.

A project's content folders are listed under it in the **Projects** view:
its own `content/`, and any folder named `content` inside one of its
crates (`crates/<crate>/…/content`). Expand one to see its folders and
files (collapsed to start with; settings and Markdown files aren't
listed). Click a folder to browse it, or a file to open it (a scene in the
scene editor, a `.gen.toml` library in the inspector). Right-click for
**Show in Content Browser** (a file, to change its settings), **New Folder…**, **Rename…** and **Delete** (to
the trash; a file's settings go with it); drop files or folders from the
Explorer or your file manager onto any of them to copy them in (no Shift
needed here; onto a file: next to it). Drag things within the view to move
them (into another content folder: copied); Ctrl/Cmd- or Shift-click selects
several, to drag or delete together; Delete or Ctrl/Cmd+Backspace deletes.
Moving or renaming changes the content files that name it, and
`config/engine.toml`; Rust code naming it is pointed out.
They can be undone (Ctrl/Cmd+Z, or *okami: Undo*). **Build**
(the inline 📦 on a content folder, or **Build Content** on the page for
`content/`) compiles what changed into the same path under `target/`
(`content/` → `target/content/`, `crates/app/content/` →
`target/crates/app/content/`), in a terminal (`okami-content-builder`, run
through the project's `.okami`). Running the project builds
`content/` too, when it starts; crates' content isn't loaded at run time
yet.

```
okami engine ──TCP, JSON lines──▶ this extension (listens on 127.0.0.1:7878)
                                 ├─ sidebar: sessions → workstreams → blocks
                                 └─ webview: the graph viewer, Rust compiled to WebAssembly
```

The extension **listens** and okami **connects**, so start them in any order;
either side can restart and they find each other again (okami retries every
2 s).

## Setup

```sh
# once: the WebAssembly target and the matching wasm-bindgen
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked

# build the graph viewer into media/webview/ (again after changing it)
cargo xtask webview
```

Then load the extension, either:

- **For development:** open `tools/okami-vscode` in VS Code and press F5. A
  second window opens with the extension loaded (on the okami repository).
- **Installed, only for okami (recommended):** VS Code can't install an
  extension into a folder, but a **profile** does the same job: it has its
  own extensions, and VS Code remembers which profile each folder uses.
  1. With the okami repository open: *Profiles: New Profile…*, name it
     `okami`, **Copy from: Default** (so rust-analyzer and your other
     extensions come along), and use it for this window.
  2. Run the task **okami: install extension (okami profile)** (it builds,
     packages and runs `code --profile okami --install-extension
     okami-vscode.vsix`), then *Developer: Reload Window*; or **okami:
     install extension (okami profile) and reload window**, both in one.
  3. If you installed it everywhere before: `code --uninstall-extension
     okami.okami-vscode` removes it from the Default profile.

  The extension is then only in windows using the `okami` profile; this
  folder reopens with it. (Installing into a profile needs the profile to
  exist: the CLI won't create one.)
- **Installed everywhere:** `npm run package` in this folder makes
  `okami-vscode.vsix`; install it with *Extensions → … → Install from VSIX*,
  or the task **okami: install extension (all windows)**.

From the repository root in VS Code, the same steps are tasks (*Tasks: Run
Task*): `okami: build webview (wasm)`, `okami: package extension (.vsix)`,
`okami: install extension`, `okami: run remote demo`, `okami: run app`; and
the launch configuration **Run okami extension** (F5) builds the viewer and
opens the development window. `vsce` is pinned (3.2.2) because newer
releases need Node ≥ 20.19.

## Use

1. Run okami: a project (the Projects view's Run, or e.g.
   `cargo run -p okami-examples -- static_mesh`), or
   `cargo run -p okami-vscode --example demo` for a small made-up engine
   that rebuilds itself every 3 s.
2. Click a workstream in the **Workstreams** view (okami Debugging in the
   activity bar): the graph opens with that workstream's lane open. The
   `okami` status bar item and *okami: Show Compute Graph* open it too; set
   `okami.openGraphOnConnect` to open it whenever okami connects.

In the graph, workstreams start open: click a title
to close or open it. A workstream with phases shows them as three bands,
**Begin**, **Work** and **End**. Drag to pan, scroll or pinch to zoom, click a block for its
details (the **Properties** tab opens beside it, and the block's row is
selected in the Workstreams view), hover a pin for its type and ID. **Fit** shows everything;
**Refresh** asks okami for a fresh snapshot. Clicking a block in the sidebar
selects it in the graph.

What you see:

- one **lane per workstream**, each block a box in a column by its depth
  along port links, ordered top to bottom by execution order (`#n`);
- a block with others in it is a **frame** around them, or one box with the
  pins that link out of it (`events ×6`: six alike); its arrow opens and
  contracts it, **Expand all** and **Contract all** do every one;
- **solid curves:** port links (same step), coloured by the type they carry;
- **dashed grey:** mailbox links inside a workstream;
- **dashed accent:** mailbox links the engine made, usually between
  workstreams; one ending in "host" goes to a listener outside the engine;
- pins: ● port, ■ mailbox, ○ knob (an unconnected input).

## The content browser

It's the **Content** view in the bottom panel (next to Terminal and
friends): click a content folder, or a folder or file in one, under a
project in the **Projects** view (that's where the folder tree is) to
show it there. Its top line is the folder's path, the filter, **+** (a new folder, or
importing), the tiles' size and **Build**. The selection's settings are in the
**Properties** tab. Opening a scene (from the Explorer, say) also takes
the browser inside it; switching back to a scene's tab points it there
again without bringing it in front of the Timeline.

- **Assets:** tiles with previews. Click a tile to edit its settings,
  click the background to edit the folder's; double-click opens a file
  (a scene in the scene editor); the open folder that shows in the corner of a scene's
  or `.gen.toml` library's tile under the pointer goes inside it: its generators, a scene's
  animations, state machines and behaviours (double-click one to open the
  scene and its Timeline, State Machines or Behaviours tab on it), and the
  assets it uses;
  once the content is built, tiles show thumbnails, drawn in the
  background (the first time compiles the drawing program, which takes
  a minute; it says what it did in the okami output channel);
  right-click for more. A dot on a tile: it has settings of its own.
  **+ ▸ New Folder** (or right-click the background) makes a folder. Right-click a file or folder to **Rename** (F2) or
  **Delete** it (Delete key; it goes to the trash, with its settings
  file). **+ ▸ Import Files…** or **Import Folders…** copies things into the folder
  shown. You can also drag them in from the Explorer or your file
  manager, but **hold Shift as you drop**: otherwise VS Code opens them
  instead (it does that for any drop on an editor tab). Dropping onto a
  folder tile copies into that folder. Or drop them on a folder in the
  **Projects** view, which needs no Shift.
- **Project Settings**, **Renderer Settings** and **Audio Settings**
  (items under the project in the **Projects** view, or selecting its
  `config/engine.toml`, `config/render.toml` or `config/audio.toml`), in
  **Properties**: the default scene, multiplayer and collision layers;
  shadows, antialiasing, ambient occlusion and render layers; the output device, and the buses with their
  filters. The last two are there only if the project has a `render` or
  `audio` module; a module of your own has one too, once it describes its
  settings and you've opened a scene. In each module's settings is a
  **Profiles** folder: right-click it and choose **Add New...** to make a set
  of changes to those settings (`config/profiles/render/low.toml`), click one
  to edit it, right-click it to delete it. Edits are written into the file (with Undo/Redo). The
  scene editor redraws with new shadows, antialiasing and ambient occlusion straight away; the rest is used
  when the game starts again.
- **Undo / Redo** (toolbar, Ctrl/Cmd+Z and Ctrl/Cmd+Shift+Z) is one
  history shared by all of okami's panels: settings changes, new folders,
  drops, renames and deletes, from the Content view, the Properties tab and
  the Projects view (Ctrl/Cmd+Z there too, or *okami: Undo*). It lasts for
  the VS Code session, also after a browser is closed.
- **Properties** (a tab in the editor area, opened beside what you're
  working on when you select something, without taking focus, unless
  `okami.properties.revealOnSelect` is off; or *okami: Show Properties*):
  the settings the build
  uses for the selection, read-only until you click a setting's pencil. A pencil that's on means
  the setting is in this file (`<file>.toml`, or the folder's
  `textures.toml` / `fonts.toml`), starting from the value it inherited;
  turning it off removes it from the file, and the file goes once nothing
  is left in it. Hover a name to see where an inherited value comes from.
  Changes are saved a moment after you stop, keeping comments; the
  Properties tab's Undo / Redo is the same shared history.
  **Build** compiles what changed.

The settings each importer has come from `okami-content-builder
--describe`, run through the project's `.okami` (the first time
compiles it, which can take a minute).

## The Timeline

The **Timeline**, a tab of its own in the bottom panel (beside Content), shows the open
scene's animations (`[[animation]]`s in its `.scene.toml`; tracks that name
none are in `main`) one at a time. Pick one in its bar; ＋ adds one, its
name's field renames it, 🗑 deletes it with its tracks. Each has a length
(*Auto*: its last key), *Loop* (round again at its length) and *Autoplay*
(plays when the scene starts; off: when the game says). The frame rate
(`[timeline] fps` in the file, 24 by default) is what *Snap* (on by
default) snaps keys and the playhead to.

Below, a row per animated field of that animation, grouped by entity,
keys as diamonds (a line to the next: linear; a bar: constant; nothing:
smooth). A `Transform` is one row: a key holds whichever of its position,
rotation and scale were keyed then (*+ Move*, *+ Turn*, *+ Scale* add
one; × removes it), and rotations turn the short way between keys. Drag
on the ruler to move the playhead (the scene editor draws the animation
there); ▶ or Space plays; ←/→ step a frame. Click a key to edit its time,
value and interpolation above; drag it in time (Shift: snapping the
other way), or a number's up and down to change its value (a drag goes the way
it began; Alt: both); Delete removes it; double-click a row to add a key there.
Drag the names column's edge to resize it. Ctrl+scroll zooms.

**A particle effect:** open one (`*.particles.toml`) and the inspector plays it,
with two tabs. *Parameters* has its settings and, under them, what's keyed
over each particle's life, 0% when it's born to 100% when it goes: *+ Track*
adds one its functions take; double-click a row to add a key; keys are edited as
a scene's are (there's no playhead: each particle is at its own age). *Particle
function* has the WGSL that runs for each particle, every frame or at the
start: click its tile to choose another. Click a variable in the code and the
preview shows its value for every particle, black to white over the range you
set. Ctrl+S saves the effect.

Every preview follows what you change before it's saved: the file itself, and
any WGSL, function or other generator file it reads.

In the scene editor's **Properties**, a value naming an asset (a file, or
a generator's output like `#key.material`) is a tile with its preview:
click it to pick another of the same kind, from the content folder's
files and the outputs of its scenes and libraries.
The button at its right opens the asset itself: a scene in the scene
editor, a generator's output in the inspector. (A file selected in the
Content view has an **Open** button by its name.)

The scene editor's **Properties** shows every field of a component the
engine knows the defaults of, the ones the file leaves out dimmed (their
default); editing one writes it into the file.

To animate a value, press the diamond before it in the **Properties**
tab: it is keyed at the playhead, in the Timeline's animation (filled:
the field has a track there). Once a
field is animated, changing it in Properties or with the gizmo keys it
at the playhead. Every change is an edit of the scene file (undo, save).

Select several entities with Ctrl/Cmd-click (in the viewport or the
Scene panel; Shift-click a range in the panel). The gizmo sits on the
last one picked, and Properties shows it; dragging moves, turns (around
the gizmo) or scales them all. Delete, copy, cut and duplicate take them
all.

What's selected (entities, or a mesh's points, edges or faces) can be
moved by keys too, as in Blender: **G** moves it, **R** rotates it, **S**
scales it, following the mouse with no button held.

- **X**, **Y** or **Z** keeps to that axis; the same key again, to the
  selected entity's own axis; a third time, to none. With Shift, to the
  other two axes.
- A number is how much: `G X 2.5` Enter moves by 2.5, `R Z 90` turns by
  90°, `S 2` doubles. `-` changes its sign, Backspace takes a digit away.
- A click, Enter or Space keeps it; a right click or Escape puts it all
  back.

In brush mode, on a CSG object's vertices, edges and faces or on a mesh's
own, the bar at the bottom has tools for what's selected:

- **Subdivide** (D): cuts the selected edges in their middles, and the
  face between two of them; or a selected face into four.
- **Loop cut** (L): cuts an edge and those across from it, all the way
  round.
- **Connect** (J): cuts a face from one selected point to another.
- **Inset** (I): makes a smaller face inside the selected one.
- **Merge** (M): makes the selected points one.
- **Dissolve** (Shift+D): takes away edges between faces in one plane.

Move one half of a cut face, or an inset one, and it's extruded: the rest
stays, with walls between them.

W, E and T choose which gizmo is shown (move, rotate, scale). In brush
mode, 1, 2 and 3 are a mesh's points, edges and faces.

Delete (or Cmd/Ctrl+Backspace) deletes what's selected, in the scene
editor or the Scene panel.

Copy, cut, paste and duplicate entities with Ctrl/Cmd+C, X, V and D in
the scene editor or the Scene panel (or its right-click menu). An entity
goes with everything under it; a paste lands beside the selected entity,
renamed if its name is taken (`lamp` → `lamp 2`). What's copied is the
entities' text, so it pastes into another scene too. Animation tracks
aren't copied with them.

Click an entity in the scene editor's viewport to select it (in the
Scene panel and Properties too); click empty space to deselect. A click
picks what's drawn under the pointer, its transparent parts left out (a
sprite's soft edge picks what's behind). Dragging still turns the view.

Point at an entity in the Scene panel to see where it is: it gets a blue
box in the viewport, without being selected.

Drag an asset from the Content tab into the scene editor's viewport
(move the pointer over the scene editor once first, so it knows where
it is on screen): a scene is placed as a new
entity, a mesh becomes a new entity drawing it (in a purple and orange
checker until you give it a material), and a material dropped on an
object gives it that material. New entities land on the ground under the
pointer, or in front of the camera when it points at the sky.

**Run Scene in Web Browser** (the globe in the Scene panel's title bar) saves
the scene, builds the project as a web page in a terminal and opens it in your
browser, one with WebGPU. The terminal serves the page: close it when you're
done. It needs the WebAssembly target and `wasm-bindgen` (Setup, above; the
terminal says what's missing).

**Play** (▶, at the top of the scene editor) runs the scene as the
game would: its behaviours, autoplaying animations and state machines,
and the game's own blocks, from the text as it is (unsaved changes
too), in a world of its own; you keep the editor's camera (or the scene's,
with the camera button). While it plays, edits wait: the gizmo, drops,
the Scene panel, Properties (shown greyed) and the other tabs' changes are
refused until ■ stops it and the scene shows as the file has it again.

The button beside ▶ (a window with an arrow out of it) runs the scene in a
window of its own instead, as the Scene panel's *Run Scene* does: it saves the
scene, then builds and starts the game with it in a terminal.

To see a camera track play, press the camera button in the scene editor
(beside Home): the viewport looks through the scene's camera at the
playhead while you scrub or play the Timeline. Turning, panning or zooming
the view goes back to the editor's own camera, from that spot.

The menu at the top left chooses how the scene is shown: in perspective,
from the **top**, the **front** or the **side**, or **all four at once** in a
split view. From a side the view is orthographic: the middle or right button
(or Shift-drag, Space-drag) pans, the wheel zooms about the pointer. In the
split view, selecting, dragging the gizmo and painting work in each part; the
house button brings the scene into view in all of them. The button beside the
menu draws the meshes as **wireframes** (if your graphics card can). While the scene
plays, it's in one view.

In the scene editor, the magnet button under Move / Rotate / Scale turns
**snapping** on (it is by default): moves go in steps of 0.25, turns of
15°, scales of 0.1; the arrow under it opens the steps, to change them. Hold Ctrl (Cmd
on a Mac) while dragging to do the opposite.

## State Machines

The **State Machines** tab (in the bottom panel, beside the Timeline) shows
the open scene's state machines as a graph: a box per state (a *Start* tab on the one it
starts in, the animations it plays under its name), a row per transition
leaving it (its trigger, or *on finish*, and how long it blends), wired to
the state it goes to. Pick a machine in the bar; ＋ adds one, the gear
renames or deletes it. Right-click the background to add a state,
a state to start there, add a transition from it or delete it;
drag states to arrange them. Click a state or a transition to edit it in
Properties.

**▶ Preview** plays the machine in the scene editor's viewport from its
initial state. Each transition's row then has a ▶: click it to take that
transition now (dimmed when the preview isn't in the state it leaves).
⟲ starts again, ■ stops (the Timeline's playhead again). Double-click a state to jump to it. Every change is an
edit of the scene file (undo, save). The `lights` example has a machine,
`show`, to try.

## Behaviours

The **Behaviours** tab (in the bottom panel, after State Machines) shows
the open scene's behaviours (its `[behaviours.<name>]` graphs) one at a
time: a node per node of the graph (events red, actions blue, values
green), the exec wires (grey, numbered when one `then` runs several in
order) and the data wires (blue). Values written inside a node's pin (an
inline `{ op = ... }`) show as their own nodes left of it. Pick a
behaviour in the bar; ＋ adds one, the gear renames it (entities using it
follow) or deletes it. Nodes have no names: each is titled by what
it does to what (the signal, the animation, the variable); give one a
comment in Properties to say why it's there. Variables are nodes:
*New variable* (right-click the background, *Variables*) adds one and a
node reading it; select it to name the variable (renamed everywhere) and
set its starting value in Properties; delete its last node and it's gone.
A variable read in a pin by its name shows as its get node, wired in.

Right-click the background to add a node (by group: events, actions,
values, maths; *Variables*: *New variable*, and each variable's Get and Set). Drag from a pin to a pin to wire it: an exec output to an
action, or a value to an input. Drag nodes to arrange them. Right-click a
node to unwire its `then`/`else` or delete it. Click a node to edit its
pins in Properties: a value, a name (with suggestions for animations,
variables and entities), or ✕ to unwire one. Every change is an edit of
the scene file (undo, save). The `signals` example has three behaviours to
try. An entity runs behaviours from its **Behaviour** component (Add
component → Behaviour): in Properties, add any number, each picked from
the scene's; each shows its variables, the behaviour's values dimmed;
editing one gives that entity its own (↺ goes back).

In Properties, fields naming one of the scene's animations, state
machines or behaviours (an entity's `Behaviour` graph, the animation a
node plays or a state plays, the machine a `fire` node fires) are tiles,
like asset fields: click one to choose from the scene's.

## Settings

| Setting | Default | |
|---|---|---|
| `okami.port` | `7878` | Where to listen. Tell okami with `OKAMI_VSCODE=127.0.0.1:<port>`. |
| `okami.host` | `127.0.0.1` | Loopback only by default. |
| `okami.openGraphOnConnect` | `false` | Open the graph when okami connects (otherwise: click a workstream). |
| `okami.projectsFolder` | `~/source/repos/okami-projects` (if `~/source/repos` exists), else `~/okami-projects` | Where new projects go, and where the page looks. |
| `okami.sourceFolder` | (asked) | An okami checkout to run the project tool from when no project is open (new projects get their own okami from GitHub). |
| `okami.properties.revealOnSelect` | `true` | Open the Properties tab when you double-click a block in a compute graph. |

`OKAMI_VSCODE=off` stops okami connecting at all.

## Code

- `extension.js`: VS Code glue for inspection (tree, status bar, graph panels).
- `references.js`: what names a content file, when it's moved or renamed.
- `projectsPage.js`: the projects page, the Projects view, new/open/run.
- `projects.js`: finding, describing and creating projects, no `vscode`
  import; tested by `npm test` (`OKAMI_TEST_CREATE=1` also creates one for real).
- `media/projects.js`: the projects page's script.
- `sessions.js`: the socket server and sessions, no `vscode` import;
  tested by `npm test`.
- `contentPanel.js`: the content browser's panel (files, watcher,
  messages); `content.js`: its file side without `vscode` (listing,
  previews, path checks, `--describe`), tested by `npm test`.
- `timelinePanel.js`: the Timeline view; the edits it asks for are
  made by the scene editor's helper, as every scene edit is.
- `machinesPanel.js`: the State Machines view; its edits (and the
  Properties form's) are the helper's too.
- `sceneCopy.js`: the scene as the helper told it; `sceneModel.js`: what the
  views show of it; `sceneEdits.js`: what an edit asks. No `vscode`; tested by `npm test`.
- `behavioursPanel.js`: the Behaviours view; it works out its
  changes itself (in Rust, `crates/okami-webview/src/behaviours.rs`), the panel
  passing them on if the scene hasn't changed meanwhile.
- `webviewHtml.js`: the page the WebAssembly webviews use.
- `media/main.js`: runs in the webview, loads the WebAssembly app
  (`crates/okami-webview`: graph or content browser) and relays messages.
- Protocol: `docs/agents/okami-vscode.md`.

Plain JavaScript with `// @ts-check` (VS Code type-checks it as you edit),
so there's no build step for the extension itself.
