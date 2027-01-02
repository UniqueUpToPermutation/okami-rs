# Design: the scene editor in VS Code

**Status:** decided (2026-12-05), being built (§6). Builds on
[scenes.md](scenes.md) (the scene format, prefabs, the component
registry), [materials.md](materials.md) §9 and
[okami-preview](../agents/okami-preview.md) (an inspector tab with a helper
engine streaming frames), and the block platform.

## Owner's brief (2026-12-05)

> I want to start building a scene editor in vscode. There should be an
> additional panel in the okami extension, called scene that has a tree
> view of the scene. There should be a properties window for entities,
> and I should be able to edit and have the result show up in the scene.
> We should have an engine running in a helper process that connects to
> vscode and allows for editing and WYSIWYG.

## Decisions (owner)

E1. **A Scene panel** in the okami sidebar: the scene's entities as a
    tree (brief).
E2. **Entities edited in the Properties window**, the result shown in the
    scene at once (brief).
E3. **A helper process runs the engine**, connected to VS Code, drawing
    what is being edited (brief).
E4. **The viewport is a tab in VS Code** (2026-12-05): frames streamed
    into a webview, as the material preview's are.
E5. **Edits change the scene file** (2026-12-05): the `.scene.toml` is
    the truth; the helper shows it as edited, unsaved until Ctrl+S, Ctrl+Z
    undoes (as in the material inspector).
E6. **The game is paused while editing** (2026-12-05): the scene as
    authored, the game's blocks not running. **Play** (built 2026-12-10):
    the toolbar's ▶ runs the scene as the game would, in a world of its
    own, edits locked until ■ (§2, *Play*).
E7. **The first slice** (2026-12-05): the tree, properties and viewport;
    adding, removing and reparenting entities; a move gizmo.

## 1. The pieces (Proposal)

```text
 VS Code                                                        helper process
 ───────                                                        ──────────────
 Scene panel (webview)   ◀── tree ───┐                          the project's app, editor mode
 Properties tab (webview) ◀─ entity ─┤                          (OKAMI_EDITOR=<scene>)
                                     │                          ├─ content   (the project's)
 scene editor tab (webview: viewport,├── scene { text } ──────▶ ├─ editor    (the scene, gizmo)
   the file's text, undo, gizmo      │◀── frame, error ───────  ├─ render    (offscreen)
   input)                            │   pointer, camera ─────▶ ├─ vscode-link (stdin/stdout,
 sceneEditor.js (custom editor of    │                          │             VS Code)
   *.scene.toml; runs the helper)  ──┘                          └─ encode    (JPEG)
```

- **The scene editor tab** is the default editor of `*.scene.toml` (a
  custom text editor, `okami.sceneEditor`), as the material inspector is
  of materials. The extension side (`sceneEditor.js`) makes every edit
  as a `WorkspaceEdit` of the document: a gizmo move, and later a
  property set, an entity added, removed, renamed or reparented. Each is
  one step of the document's own undo, unsaved until Ctrl+S. Its page is
  plain HTML: the viewport, nothing else (built: see
  [okami-vscode.md](../agents/okami-vscode.md#the-scene-editor-sceneeditorjs-scenetextjs-mediasceneviewjs)).
- **The Scene panel** is a page (at first a native tree view, which can't
  say what the pointer is over) in the okami sidebar
  (`okami.scene`), showing the entities of the scene editor tab last
  active: the webview sends the tree (`tree { entities }`) whenever the
  text changes. Selecting there selects in the editor (and the other way
  round); hovering there outlines the entity in the viewport. Its context menu adds a child, an entity at the top, deletes;
  dragging an entity onto another reparents it (onto the panel's empty
  space: to the top).
- **The Properties tab** shows the selected entity (built): its name,
  each component (a section per component, a field editor per value:
  numbers, vectors, colours, text, asset paths, booleans; what those
  can't hold shown as written), *Add component* (the names the helper's
  registry knows) and remove. Changes go back to the scene editor, which
  writes them into the text: a value drawn at once and written when you
  pause (one undo step per drag). Asset paths show as tiles like the
  content browser's; clicked, a mini content browser drops down (the
  same tiles and listing) to pick another of the kind; a file dragged
  from the content browser onto one sets it. The model is read from the text by the
  extension, as the tree is, not sent by the helper: no schemas yet, so
  only the values the file has are shown.
- **The helper** is the project's own program (it registers the game's
  components) started in editor mode: `okami_editor::main(registry)`
  replaces `okami_engine::main(registry)` in the app, and runs the editor
  when `OKAMI_EDITOR` names a scene. The extension starts it with the
  project's run command (`cargo run -p app`; a project may name another
  in `okami.toml`, as the examples do) and talks JSON lines over its stdin
  and stdout, as the inspector's live preview did (now in this same helper). It shows under
  Workstreams too, and draws the debug visualizers turned on there
  ([debug-draw](debug-draw.md) §4).

## 2. The helper (built: [okami-editor](../agents/okami-editor.md))

The project's `content` and `sim` modules as configured (the sim
`paused`: its game's components registered, no workstream), but no
window and no audio, run by `Runtime` with an `editor` module:
an `editor` workstream (the commands, the scene, the gizmo, the
pacing) and `render`, offscreen, each on a thread of its own, fed by
deltas as a game's renderer is; `vscode-link` and `encode` are
okami-preview's, made generic over the commands (owner, 2026-12-05:
"Isn't there a way to bring this into blocks?").

- **The scene from text:** each `scene { text }` is read as the content
  importer reads a file (`PrefabImporter`, from memory: unsaved edits are
  never on disk) and spawned into **a world of the editor's own, in the
  editor workstream** (`DynamicDelta::spawn_into`, whose entities come in file
  order: the file index is the entity's name in the protocol), the new
  instance before the old one goes (what both use stays loaded). Built
  so rather than as a generated `Prefab` asset swapped by a block in the
  sim: paused, the editor needs no sim steps, and everything it does
  (load, move, read where things are) is then a direct change to its
  world. A text that doesn't load is an `error { message }` (the message
  names the entity; tying it to the entity in the views is open); the
  last good scene stays drawn.
- **Paused:** the sim module is configured (the game's setup runs, so
  its components are registered) and its workstream dropped unstepped;
  time stands still at 0. (No `game = false` setting was needed.)
- **Play** (owner, 2026-12-10: "add a play button to the scene preview";
  chosen: everything the game runs, edits locked until Stop): with
  `play` the paused sim adds a **`play` workstream** instead (okami-sim's
  `play`): the sim's own Parallel phase (the game's blocks, behaviours,
  animations, state machines, debug drawing) on a world of its own,
  stepped only when the editor mails it (`PLAY`: `start { scene }` with
  the text's data as its importer reads it, `step { delta }`, `stop`),
  each step's `RenderDelta` mailed back (`PLAYED`) instead of to the
  renderer. `EditScene` takes the text's scene out of its world while
  playing, asks a step per frame (60 a second) and appends every step's
  delta to its frame's (the scene's cameras taken out: the view stays the
  editor's; the first is what `through` looks through), and on stop puts
  the text back as it is by then. The extension refuses every edit
  meanwhile (Properties shows the entity disabled).
  **The game's blocks are the same every play**, their `#[state]` kept:
  only the world is new. A block remembering something about the scene
  ("I've set it up") must forget it when the scene's entities are gone
  (the stop's step runs with none), or keep it in components, which go
  with the scene.
  **The mouse is the game's** while it plays (owner, 2026-12-11: "can we
  have mouse input in the editor window?"), as long as the view is the
  scene's camera, which playing switches to: what a game works out from
  the pointer is right only through its own camera. The camera button off
  gives the mouse back to the view. Its keys are the game's too, whatever
  the view (not with Ctrl, Cmd or Alt: VS Code's).
- **The camera** is the editor's, not the scene's: an orbit camera
  (drag with the middle or right button orbits, scroll zooms, shift pans),
  framing the scene at first (Home: the scene's first camera, else every
  entity in view). The scene's own `Camera` components are removed in the
  editor's world (the renderer looks through the first it finds); the
  entities stay.
  **Or a fly camera** (owner, 2027-01-01): the paper plane button, or C,
  switches. The right button held looks around from the eye, the cursor
  captured, W A S D going, E up, Q down, Shift faster, the wheel setting the speed (to start, what's looked at is a second away);
  let go, those keys are the editor's shortcuts again and the wheel zooms. Back to
  orbiting, it turns around the nearest thing it looks at. Kept per tab; a new one starts with the last used. No gravity or collisions; flat
  views and Play's own view aren't flown.
- **The gizmo** is the helper's: it knows the camera and the world
  transforms. It draws handles on the selected entity into the frame (as
  the renderer's debug drawing, on top of everything: debug-draw.md;
  until 2026-12-10 on the CPU, over the read-back pixels) and hit-tests the pointer events
  the viewport sends, in three modes (`gizmo { mode }`; the tab's Move,
  Rotate, Scale buttons, W/E/T; or G/R/S at once, as in Blender, with an axis and a number): arrows along the world's axes to move,
  squares between them to move in two at once, a middle box to move in
  the plane facing the camera (owner 2026-12-05), rings around them to turn, handles along the entity's own axes to
  scale (and a middle box to scale evenly). A drag changes the entity in
  the helper's world at once (`moving` events), and letting go reports
  what changed, relative to the parent (`moved { entity, translation |
  rotation_degrees | scale }`), which the scene editor writes into the
  text: one undo step per drag.
- **Icons** (owner, 2026-12-11: "a component called editor icon for scenes
  like the controller [...] handled by the sprite renderer"): an entity
  with an `EditorIcon` (okami-visual; `icon`, one of VS Code's by name,
  `color`, `size` in world units) gets a camera-facing `SpriteDraw` in the
  editor's world (okami-preview's `EditorIcons`), so something that draws
  nothing can be seen, clicked and moved. It's in front of everything (its
  shader squeezes its depth against the near plane, and it writes it
  (`BlendMode::AlphaDepth`), so the particles drawn after it don't cover it), icons among
  themselves back to front, as all blended sprites. A nested scene's shows
  where the scene is placed. **Lights have one by default** (owner,
  2026-12-11), without the component: a sun (directional; ours, Codicons has
  none) or a bulb (point), in the light's colour; an `EditorIcon` on the
  light replaces it. **Particle emitters too** (owner, 2026-12-29: "it
  would help to select them"): sparks (`sparkle-filled`, amber); one that is a light too has the light's. **Cameras too**, but not while the view is
  within 1.5 units of it: from Home it would cover everything. The component itself draws nothing: not in the
  game, nor while the scene plays. A scene that draws nothing else has its
  icons as its thumbnail.
- **Edits** (owner, 2026-12-29) are messages to the helper, which holds the scene: [scene-session.md](scene-session.md).
- **Frames:** as okami-preview's (JPEG, at most two in flight, up to 60 a
  second), at the viewport's size (`resize { width, height }`:
  `OffscreenTarget::resize`, so the GPU's copies of assets survive it).
  Paused, nothing changes on its own: 60 a second for 2 s after a
  command, then 2 a second.

## 3. Identity

Entities are named by **their place in the file** (the index of their
`[[entity]]`): names needn't be unique and may be missing. Parents are
by name in the file (`parent = "ring"`), so the editor keeps names
unique when it makes or renames entities, and renames the `parent`
entries that named the old name. Deleting an entity deletes its children
too (as despawn does).

## 4. Protocol (Proposal)

View (scene editor) → helper, through the extension: `scene { text }`,
`select { entity? }`, `gizmo { mode }` (translate, rotate, scale),
`pointer { kind, x, y, button, shift }` (down,
move, up, wheel with `delta`), `resize { width, height }`, `frame` (shown:
the next), `home` (frame the scene again), `view { side, split, wireframe }`
(from the top, the front or the side, four panes at once, meshes as
wireframes), `quit`.

Helper → view: `ready { components }` (every registered component name),
`loaded { entities }`, `frame { width, height, jpeg }`, `error { message
}`, `moving { entity }`, `moved { entity, translation?, rotation_degrees?,
scale? }` (what the drag changed). (Selection is
the view's: picking, later, would add `selected`.)

The types are okami-protocol's (`scene` module), shared by both sides.

## 5. Open

- **Picking** entities by clicking them in the viewport.
- **Snapping;** a local-axes option for moving and turning; a plane
  handle (move in two axes).
- **Schemas for components** (docs, defaults, missing fields): the
  Properties tab edits the values the file has; a component added is an
  empty table, and the helper's error says what it lacks. With schemas
  from the helper (each component's fields and defaults), the tab could
  show every field and add components filled in.

## 6. Build order

1. **Built.** Protocol types; okami-preview's vscode-link and encode shared;
   the `okami-editor` crate: a helper that reads the scene from text,
   draws it offscreen with an orbit camera and streams frames; the move
   gizmo in it (drawn, hit, dragged: step 4's helper side). Tests: a
   scene from text drawn, a gizmo drag, a text refused.
2. **Built.** The scene editor tab (custom text editor, a plain HTML page
   for the viewport, running the helper), the text, gizmo moves written
   to it. Undo and save are VS Code's own: the scene file is the only one
   the editor changes (the material inspector needed its own history
   because its edits reach function files too).
3. **Built.** The Scene panel (tree, selection → gizmo, add, add child,
   rename, delete, drag to reparent; the tree parsed from the document in
   the extension, not sent by a view, so it needs no helper) and the
   Properties tab (the selected entity's values edited, rename,
   add/remove component; asked 2026-12-05).
4. The gizmo: **built**, move, rotate and scale (asked 2026-12-05).
