# okami-editor: the scene editor's helper

Design: [design/scene-editor.md](../design/scene-editor.md). The helper
is **the project's own program** in editor mode: a project's app calls
`okami_editor::main(registry)` (the template does; `okami_examples::run`
calls `run_project`), which runs the project as ever unless
`OKAMI_EDITOR` is set (to the scene's path, shown in VS Code), and then
runs the helper. Being the project's program is what gives it the game's
components (registered by the game's setup in the sim's `configure`).

## The helper as workstreams (`lib.rs`, `module.rs`)

`run_helper(start, registry, scene, out, input, output)` (`run_editor`
passes stdin and stdout) runs the project **through `Runtime`, as a game
runs** (owner, 2026-12-05: "Isn't there a way to bring this into
blocks?"):

- `editor_project`: the project's config with only its `content` and
  `sim` modules (`without_vscode()`: the helper speaks through its
  pipes); content always builds (into `out` if given), the sim's `scene`
  removed (the scene is the editor's) and **`paused = true`, `play =
  true`**: the sim's `configure` runs the game's setup (its components
  registered) and adds only its `play` workstream, which sleeps until the
  scene editor's ▶ (E6; okami-sim.md, *Play*). Its `clear_color` is kept for
  the editor, and so is `config/render.toml` (not run: its settings, the
  shadows, go to the editor's own render workstream, so the view's
  shadows are the game's).
- The `editor` module (`EditorModule`, `module::KIND`) is registered and
  appended to the config. Its `configure` adds the workstreams below and
  links them; the runtime runs each on a thread of its own
  (`Configure::schedule`). Its `update` (the main thread) publishes the
  engine to VS Code through the link when its revision changes.
- The main thread loops `runtime.update()` until `quit` (an `AtomicBool`
  set by `AwaitEditor`) or the runtime finishes, then `shut_down`.

```text
 stdin        ReadStdin: a line per step ──mail──▶ vscode-link   (started by the module, not joined)
 vscode-link  commands ──▶ await editor; events, frames, snapshots ──▶ stdout (okami-preview's)
 editor       an ECS workstream of blocks (blocks/, below), on the play's world
 render       the renderer (offscreen), its End Readback: the frame ──▶ await editor (okami_preview::viewport)
 preview      the inspectors' live previews, on the same renderer, each tab its own target ([okami-preview](okami-preview.md))
 generate     what generators make from the open scenes, made again as they're edited (`blocks/generate.rs`) ──MadeAgain──▶ await editor
 encode       send frame's frames as JPEG ──▶ vscode-link; unsent ──▶ await editor (okami-preview's)
 play         the sim's Play (okami-sim.md): the game's blocks, on the same world, while playing
 content      the project's
```

Reading stdin can't be interrupted on every platform, so the `stdin`
workstream isn't the runtime's (it joins its threads): the module starts
it with okami-preview's `Threads` (`join = false`) and it ends with the
process or with stdin.

## The editor workstream (`blocks/`)

Design: [design/editor-blocks.md](../design/editor-blocks.md). `add_editor`
(module.rs) builds it, `Phased<EditorBegin, EcsParallel<EditorParallel>,
EditorEnd>` (`EditorRoot`), on the **play workstream's `Ecs`** (found by
its label; none: a world of its own, and ▶ says it can't play), with the
**tabs** ([scene-forest](../design/scene-forest.md) step 3b): every
command is a `TabCommand` (`tab`, `""` the default, which `OKAMI_EDITOR`'s
scene opens), every event a `TabEvent`. `open { path }` makes a tab: `viewport size`
(Begin) an offscreen picture added to the renderer as target `tab:<id>`
(`TargetMail`), the `tabs` block an editor-only entity (`EditorTab { id }`)
that is the tab's camera (`View` into its target, `Disabled` until
`apply edits` gives it a scene); `close` takes both away. **A tab's state
is components on its entity** (`EditedSceneState`, `ViewState`,
`GizmoState`, `SelectionState`, `PickState`, `PlayheadState`,
`PaintState`, `MadeListState`): each block loops over the tabs, takes the
tab's commands (`commands_for`), and writes its state back; per-tab pins
are maps (`PerTab<T>`, by tab entity; `SIZE` by tab id). Debug drawing
is always a scene's (`DebugDraw::scene(root)`), drawn only in views
showing it (or the whole world), so the played game's drawing stays in
its tab. `EditorHandles` are what the module and `Session` connect
(the renderer's `views` into `frames`, `targets` into its `Target`). The module docs of `blocks/mod.rs` draw every
block. Blocks talk by tags (`COMMANDS`, `FRAME_DUE`, `PLAY_PHASE`, `SIZE`,
`EDITED`, ...); each reads the commands it cares about from `COMMANDS`.

**Begin** (none of it touches the world: it runs during Play):

- `await editor` (`AwaitEditor`) sleeps on its inboxes at once
  (`Io::wait_any`: commands, frames back from Readback, frames the encoder
  couldn't send, the play's steps) until the next frame is due, hands the
  commands on and says whether a frame is due. **Each tab paced by change**
  (`TabPace`; one render step draws every tab, only the due tabs' pictures
  go on, `frame` acknowledging one of its tab's; a hidden tab none): 60 a
  second for 2 s after any command (what a text names may still be
  loading) and while its picture changes by itself (`Image::animated`, what
  the renderer's `Animated` says: particles and materials reading the time
  go by the renderer's clock in a scene being edited), else 2 a second; never more than two waiting to be shown (the
  scene editor says `frame` for each). **One frame in the renderer at a
  time**: a frame is asked for only once the last came back (or 2 s
  passed). `Pace::ByHand` (tests): it waits only for a step
  asked of the play to come back (so a test reads a still world); a frame is due when
  `ask_frame` is set. It says where Play is (`PlayPhase`) and, through
  `RUN_PARALLEL`, whether the Parallel phase runs (not while the play has
  the world: `PlayPhase::away`); commands for the Parallel phase that come
  then are held until it runs again.
- `hello`: says `ready { components, choices, defaults, tool_fields, settings }`
  (`tool_fields`: what Properties doesn't show, `okami_editor::tool_fields`; `field_marks`: colours and ranges, `okami_editor::field_marks`) on the
  first step (`configs`, `settings`: the modules' settings files with a page,
  and what's in them, `EditorConfigs`, from `Registry::configure`: sections of `PropertySchema`s, each at
  `[<path>]` in its `file`, `config/render.toml`'s `shadows` and `terrain` now;
  also printed alone by `okami_editor::main` when `OKAMI_DESCRIBE=settings`
  (`describe`: one line `{"type":"settings","settings":[...],"configs":[...]}`, checked
  before `OKAMI_EDITOR`); `choices`: per component, the words its enum
  fields take, `okami_ecs::field_choices`, and the project's render layers and profiles (said again, `choices`, when a `config` text adds or removes a profile); `defaults`: per component its
  fields' defaults as TOML text, `okami_editor::defaults`); a `config {
  file, text }` command says a settings file as edited: `config/engine.toml`'s
  collision layers are declared, `config/render.toml` and its profiles are read
  together (`EditorConfigs::render`; no `text`: the file is gone) and mailed to the renderer's `Frame` on
  `RENDER_SETTINGS` (a text that doesn't read is an `error`); `visualizers`
  are mailed to the renderer and the play, and are `visualize`'s
  (`SHOWN_VISUALIZERS`). Both act during Play too.
- `viewport size` (`ViewportSize`): `resize` is applied with the next frame
  (`OffscreenTarget::resize`, below); `SIZE` is the frames' size now.
- `play view` (`PlayView`) and `to game` (`ToGame`): the view and the
  game's input during Play (below).

**Parallel** (`EditorParallel`, between database load and store):

- `scene uploader`: the scenes content loaded (nested prefabs), as the sim's.
- **The scene** ([scene-session](../design/scene-session.md)), four blocks:
  - `scene files` (`SceneFiles`): `load_file { file, path, backup }` and `reload`: the file read into a `SceneModel` (`SCENE_READ`). A
    file the editor just wrote is known by its hash and left alone.
  - `apply edits` (`ApplyEdits`): the only one that changes what the scene is. State on the tab (`EditedSceneState`): the model, the
    model the world has (`placed`), the `EditHistory`. `edit`, `paste`, `undo`, `redo`, a file read and what the tools did are done to
    a copy of the model, checked by the game's own loader (`PrefabImporter::load_table`; `refused` if a file of it wouldn't load), and
    then `sync` puts what differs (`SceneDiff`) in the world, its values taken from the loader's `DynamicDelta`. Opening is the same
    from an empty world. About 0.5 ms an edit (menu, 45 entities).
    - **The root is the editor's own** (`EditedRoot`), above the file's top entities, with no `PrefabInstance`: a game makes a file's
      only top entity the root, and a second one added would be under it. Only ▶ places the scene as a game does.
    - `PrefabIndex.index` is the entity's `SceneId`; the `Animator`'s entity has `u32::MAX`. During Play it's the place in the file.
    - Made again, with what's under it: an entity whose `PrefabInstance`, `BrushOverride` or generating component (grids) changed.
      An override's other components are set in place (and taken out of `BrushMade::written`: the file's now); one losing a component is
      made again, so its brush gives it its own. What an override replaces, or leaves when undone, is the grid keeper's to make again
      (okami-sim.md). Tested in okami-demos (`app/tests/overrides.rs`).
    - All `Behaviour`s and the `Animator` are set anew with every edit: they hold every entity's id and name. A component a track let
      go of gets its written value back.
  - `save scene` (`SaveScene`): `save`, `backup`; after `apply edits`, so it has the step's edits. `SceneFileState`: which entity each
    of the file's is, and its hash.
  - `describe scene` (`DescribeScene`): `scene_opened`, then `scene_changed` with only what did, compared with what it last told.
  - `scene { text }` (thumbnails, tests) goes the same way: the text's entities
    recognized (`recognize`), what differs applied, the ids then renumbered to places. Nothing is told, `loaded` aside.
- `ask generators` (`AskGenerators`): mails the tabs' scenes to `generate`
  when one changed (scene-generators.md §2.2). Its answer, `MadeAgain`, is
  taken by `await editor` (kept there while Play has the world) and goes by
  the tag `MADE_AGAIN` to `apply edits`, which gives the prefabs' entities
  to the world and sets the components naming what was made again
  (`EditedSceneState::stale`: in the next diff as if they'd changed).
  `generate` compares with what content built, so opening a scene makes
  nothing again. Tested by okami-examples `tests/all/scene_generators.rs`
  (`OKAMI_PICTURES=<folder>` saves pictures).
- `tool edits` (`ToolEdits`): what the gizmo, painting and CSG tools said (`TOOLS_DID`), kept on the tab for `apply edits`, which runs
  before them: it takes them at the next step (`scene/tools.rs`), as one undo step. The world has their values already, so `placed` gets
  them too. An animated `Transform` dragged is keyed at the playhead (the whole of it); a brush's entity gets an override,
  and an override with none of its own a `Transform`, whole.
- `gizmo` (`GizmoBlock`): the mode, snapping, the pointer on the gizmo:
  drags → `Store<Transform>`, `moving`/`moved` (below); drawn on top
  (`DebugDraw`); the pointer events it didn't take go to `view`
  (`POINTER_LEFT`).
- `view` (`View`): each tab's camera (below); clicks and drops → a pick
  to ask (`PICK_ASK`); while painting (`gizmo { mode: paint }`), clicks
  are `paint`'s instead (a left press and its drag; the right button
  still turns the view).
- `hide made` (`HideMade`): brush mode on (`brush { on }`, per tab in
  `HideMadeState`) with a CSG object selected (`brush_csg`: the selected
  one, or the one a selected primitive is in), what its face brushes made
  (`MadeKey::Face`) gets `Hidden`; worked out from the world every
  step (a face's are made anew when it changes), only the marks
  that differ change; the object found by the selection's file index (the
  marks lag a step after an edit); the objects provided as
  `HIDE_BRUSH_MADE` to the sim's `face brushes`, which hides what it makes for
  them as it makes it (no frame shown on a rebuild); only a tab's current
  scene un-hidden (an edit's old one keeps its marks while still shown). `paint` says `paint_sets { base: csg }` then (no
  painting; the gizmo edits the primitives).
- `mesh_tool`s (csg.md §9, "Mesh tools") are `elements`' too: one a step
  (`ElementsState::tools`), on the mesh's own components, not the object's
  composite (a step behind), said by `reshaped`, selected by `ElementPick`.
- `elements` (`Elements`, csg.md §9 step 3): reads mesh data, not shapes
  (`edited_mesh`: the CSG object, else the active entity if it has
  `Points`, said as `paint_sets { base: mesh }`); a mesh with
  none in the file to write edits to is only selected. A face without a name goes
  by its number (`face_name`). Face and vertex mode (brush
  mode on a CSG object, `brush_csg`, with `csg_edit { mode, xray }`:
  `ViewState::csg_mode`, `geometry()`, `xray()`), a left press is the
  view's, as painting's is (`ElementPress`: the right button turns the
  view). Vertex mode: a click (`ElementAsk::Click`) or past `CLICK_SLOP`
  a box (`ElementAsk::Box`, drawn while dragged, `done` once released;
  `Cancel` if the pointer leaves); a click picks a vertex, else an edge
  (`pick`: `nearest` vertex, `nearest` edge), a box the vertices inside
  it, in sight (`box_pick`); X-ray (`Sight::xray`) makes everything on
  screen in sight and draws every corner and edge faintly. Face mode
  (`ElementPress::face`): the press is the click at once (never a
  toggle) and no box; `elements` starts its push on the face pressed
  (below). `selection` keeps only the mode's elements (`CsgMode::selects`;
  face mode's last face). A press
  on a selected element's gizmo (`gizmo`'s `points` takes a face's
  corners too) is the gizmo's before the view sees it;
  not a pick:
  picked on the CPU, no ID pass (only the object matters, and hovering
  needs an answer every step): the ray cast at the object's solid (its
  `CsgComposite`'s; a mesh's own, `CsgSolid::of_mesh`) for the
  face seen (a cutter's only where it cuts: its own box, sticking out of a
  wall or lidding a pit, has no surface; owner, 2026-12-24); first, though, the nearest
  corner of any primitive within reach (on the object or past its
  outline; only one in sight: nothing of the solid in front of it, by a
  ray through its own pixel, a cutter's too; owner, 2026-12-24), else the nearest edge within reach,
  else the face (reach a distance in world units at the corner's depth,
  the edge's nearest point's: `reach`, nearer the eye more pixels, 14–36 px
  for corners, 10–24 px for edges; the primitive under the pointer's
  half a pixel nearer, for corners two share) (`ElementPart::{Vertex, Edge, Face}`: okami-geometry's
  `PrimitiveShape::corners`/`face_loops`/`edges` number them), as
  `ELEMENT_PICKED` to `selection` (its `elements`, by `ElementHow`: a
  click or a box selects just that, a Ctrl/Cmd click adds or takes away,
  a Ctrl/Cmd box adds, with Alt takes away; another kind selected keeps
  only its elements; any other pick or `select` sets them anew; said in `picked { elements }`, the entities unchanged).
  On a mesh of its own (`BrushBase::Mesh`, `edited_mesh`) the modes are
  `point`, `edge` and `face` (`mesh_modes`: those it has, said in
  `paint_sets { modes }` by `paint`); `elements` picks and boxes the mode's alone
  (`CsgMode::selects`, `boxes`), draws points and lines that have no faces
  itself, and it and `gizmo` move points by `MeshData::moved`, which needs
  no solid. Written (`mesh_said`): only the components it has.
  `selection` follows `brush` and `csg_edit` too: in geometry edit a
  selected primitive becomes its object (`csg_holding`), out of it the
  elements go; in brush mode no face is selected (object mode: the
  primitive whole, its outline), each said with `picked`; `outline` draws no box round the
  object then, only its cutters. What a
  click would pick (`ElementsState::pointer`, from the pointer events) is
  drawn on top (a corner's square, an edge, a face tinted), the elements
  selected in yellow.
  **Push and pull** (csg.md §9 step 4): `elements` takes the pointer
  events too (`POINTER_LEFT`, as the view does): a left press on the
  selected face (`Sight::face_hit`: the ray at the solid, where it hits;
  the face among `SelectionState::elements`) starts a
  `FaceDrag` (the primitive's shape and `Transform` then, its world
  normal by the inverse transpose, `per_unit`: how far one of its own
  units goes along it, for a scaled primitive); past `CLICK_SLOP`
  (`moving` once) the pointer's place along the normal's line through
  the hit (`line_along`), or, the face seen nearly head-on (`HEAD_ON`, by
  the press's ray), how far it went up in pixels over the pixels a unit
  across the normal there; snapped to the move step (the tab's
  `GizmoState::snap`, Ctrl/Cmd inverting), through okami-geometry's
  push, the primitive's mesh data and
  `Transform` (`moves`) written as it goes; a push leaving a side under
  `LEAST_SIDE` keeps the last valid place. Let go (or the pointer gone):
  `reshaped { entity, components }` (each its TOML), written into the
  scene (`tool edits`). Nothing hovered meanwhile.
- `sculpt` (`Sculpt`, `blocks/sculpt.rs`): brush mode on a terrain
  ([terrain-brushes](../design/terrain-brushes.md) §4). A left drag makes a
  `Stroke` on the terrain's `TextureCollection`; the renderer mails the
  heights back (`SCULPTED`), and a finished one is in its `SculptState`
  (`count`, `done`) for `apply edits`. It also keeps every terrain's
  `changed` heights as its scene's `pictures` say, the play's copy too. The
  view and the gizmo leave left presses to it (`sculpted_terrain`).
  Held still it goes on (`held`); `await editor` keeps frames coming for it, and
  lets `Save` and `Backup` through while it's pulled without ending it
  (`waits_for_a_stroke`). A press while the last is on its way back is kept (`queued`).
  Its tool `paint` is worked out in the block (`Painting`), no renderer
  asked. Its edit can change the scene's `TextureCollection` too
  (`StrokeDone::textures`). Ground never painted names a file that isn't
  there yet: a `Resource` inserted by `pictures::unsaved` stands in, held
  by `Sculpt` (and by `SceneFiles` for a backup's). What `apply edits` set
  this step (`TEXTURES_SET`) `sculpt` leaves alone: its own write, from the
  world as it was, would put the old component back.
  `place` (`Placing`) adds points to the terrain's `Points` as it's dragged,
  or with Ctrl/Cmd takes them away, with the overrides of theirs: an edit like
  the element tools' (`reshaped`), no picture written. `scene/points.rs` has
  what an edit does to points: `remove_point` (Delete on a placed thing), and
  the gizmo on one, which changes its point, not an override (`point_moved`).
  `await editor` holds undo, save, edits and ▶ while a stroke is on its way
  (`waits_for_a_stroke`). `pictures.rs`: the PNGs read and written, backups.
- `paint` (`Paint`): the painting tool (brushes.md, "As built (step
  4)"), on while brush mode is (`brush { on }`, csg.md §9): the grid
  painted is `brush_grid`'s (the selected one, or the one holding what's
  selected; nothing else: nothing painted, clicks select, the view and
  the gizmo asking the same function; what a brush made selected: the grid
  its `MadeRef` names, since the entity itself goes and comes as cells are
  painted), said with its sets as
  `paint_sets { sets, base }` (`base`: `voxels`, `pixels`, `csg`, `mesh`, `terrain`, none; held
  while the selection is marked again after an edit, or made again by its brush), the ray through its cells
  (`VoxelGrid::raycast`), the cell a click would change drawn as a ghost
  with the face it grows from, its layer's grid and a line to the floor;
  a press and its drag → a stroke on one plane, the grid written as it
  goes (`Store<VoxelGrid>`, and `Store<BrushSets>` for its palette: its brushes make it at once), and on release
  `voxels_painted { grid, palette, cells, gone }` for the file (`gone`:
  overrides of cells the stroke erased or repainted; a type whose last
  cell went leaves the palette). A `PixelGrid` (2d.md step 1) is painted
  the same way, converted to a one-layer `VoxelGrid` and back
  (`as_voxels`/`as_pixels`, `Target.flat`): the cell where the ray meets
  its plane z = 0, a square preview and a fading grid on the plane, no
  boxes (Shift ignored), written through `Store<PixelGrid>`, said with
  `component: "PixelGrid"` (`tool edits` writes that
  component's `cells`, and the palette into `BrushSets`). The painted grid's sets that name a part (content brush sets,
  content-brushes.md) are loaded through the editor's `LoadContext` and,
  once loaded (and whenever one changes), said as `brush_sets { sets,
  icons }`: each set's brush names, and their tiles as icons (the set's
  texture, the tile's cell as the part); kept with the game's sets so
  `allowed` lets them be painted.
- `effects` (`EffectSettings`): `effects { effects }`, by path, what each
  particle effect of the scene's emitters lets one set (`EffectInfo`: `rate`,
  `values`, as TOML at the effect's own values): its functions' inputs and
  its material's per-instance parameters by name; once loaded, again when one
  changes; those no emitter has now stay in it. Properties' fields
  `values.<name>` (`sceneModel.withEffects`).
- `made list` (`MadeList`): `made { entities }`, every entity a brush or
  chunk generator made in the file's grids but overrides, with the made
  entity it's under; said when it changes, not while playing (the Scene
  panel's list, brushes.md §7). `selection` answers `select { made }`
  with `picked { made, components }`, as a pick.
- `pick` (`Pick`): the pick asked goes with the next frame (`PICK_REQUEST`,
  `PICK_RADIUS` 3 px); what comes back (`PICKED`) is the file's entity it
  is or holds (up its `Parent`s), to `selection`, or a `placed { point,
  entity }` for a drop. Or, a click on what a brush made (`BrushMade`,
  not the file's): the outermost made entity below the file's, as a
  `MadeRef` (`made_ref`: its grid's index, cell or chunk, name).
- `selection` (`SelectionBlock`): `select { entity, entities }` and picks
  (a Ctrl/Cmd click adds what it picks as the active one, or takes it
  away; picking nothing leaves it); says `picked { entity, entities }`;
  marks the file's selected entities with `Selected { active }` (the
  others' marks removed). Or one made entity alone (`made`: picked, or
  `select { made }`), found again by its `MadeRef` whenever it's made
  again (`made_entity`), said in `picked { made, components }`
  (`component_texts`: the registry's writers). The gizmo moves it as any
  (`moved { entity: <its grid>, made }`). The active entity, if it's an
  override (the file's, `BrushMade` too): its components as the world has
  them (the brush's and the file's), `made_components { entity,
  components }`, said when it's selected and whenever they change.
- `hover` (`HoverBlock`): the Scene panel's row under the pointer
  (`hover { entity }`, or `{ made, group }`; nothing: none) as a `Hovered`
  mark on what it is, found again whenever it's made again; `group`: all
  a cell's brush or a chunk's generator made. Not while playing.
- `hear timeline` (`HearTimeline`, timeline.md §9; only with the project's `audio` module, whose `PREVIEW` it mails):
  the scene's sounds at the playhead. `time { playing: true }`: each voice is said to play half a second
  on from the last `time` (a Timeline closed goes quiet by itself), started again only if it's 0.1 s from where the
  playhead has it, or the audio would click at every late frame. `playing` false and the playhead moved: 80 ms from there. No `time`
  at all, or the same again: quiet.
- `waveforms` (`Waveforms`): every clip the scene's sounds name, once loaded, said to the Timeline as
  `waveforms { clips }`: its length and up to 200 peaks a second (lowest and highest, a byte each, base64).
- `playhead` (`Playhead`, timeline.md §4; a character with a tree is run from the animation's start to it, third-person.md §4): `time { seconds, animation }`
  applies every `Animator` at it (`values_at`: that animation's tracks,
  wrapped when it loops, the others' fields at the file's values; none
  named: every animation), nested scenes' too, only when due (a new time, a
  new text, an animator changed): `Transform`s by `Store`, the rest by a
  `DynamicStore`. **A state machine preview** (state-machines.md §5): the
  `layers` command is drawn instead (`Animator::values_of`); the next
  `time` shows the playhead again. Not from ▶ on.
- `icons` (`Icons`): sprites for `EditorIcon`s, lights without one (a sun,
  a bulb, in their colour), voxel grids without one (`table`, a grid, at
  the grid's origin: its cell 0's corner), particle emitters without one
  (sparks) and the scene's cameras (their
  own icon, else a camera), not for one within 1.5 units of the view's eye (from Home the
  view is there); not while playing (the game gets none).
- `outline` (`Outline`, on top, 3 px; rings where a selected entity's `VisibleRange` begins and ends): a box round each selected entity,
  the active one brighter, and round what's `Hovered` (blue, selected or not): one mesh's bounds, sprite's quad (its anchor and
  spin counted; a billboard's box holds it whichever way it faces) or text's
  glyphs (`TextDraw::local_bounds`) or terrain's whole size and height, turned with it; several (a
  group, a nested scene, down its `Children`) one world box; nothing drawn
  (a light, a camera) a 0.3 marker box, or one as big as its icon, but not
  round the eye. Icons (tag `ICONS`, said by `icons`) don't count as drawn: a
  light in a group doesn't make its box bigger. It reads
  the world as the step began: a step behind a drag.
  A CSG primitive is drawn as its shape's edges instead, and its object's
  subtract and intersect primitives as red and blue wireframes. A selected
  face (`Selected { face }`; clicks no longer set it: a click selects the
  primitive whole, and geometry edit selects faces, drawn by `elements`
  from the solid's merged polygons; from a click: `pick` casts the click's ray at
  the object's `CsgComposite`) is drawn
  filled and edged: the composite's polygons carrying its `FaceId`. The selection keeps the face
  by name (`SelectionState::face`, `picked { face }`, `select { face }`).
- `visualize`: nav graphs and colliders, as VS Code's Debugging tab says.
- **The sim blocks that run in the editor too**: every one whose
  `Block::in_editor()` is true, okami's (`voxels`) and the game's (e.g.
  okami-demos' `tiles`, drawing tiles in their paint and goals), made
  from `EditorParts::sim_blocks` (Play's `AwaitPlay::editor_blocks()`)
  under their labels. Their unlinked `Out<DebugDraw>`s reach `frame
  drawing`'s `sim_draws` through the late `sim drawing links`
  (`DebugDrawLinks`). Like the rest of the Parallel phase, they don't run
  in Play (the play's own do).
- `frame drawing` (the step's drawing, for the frame), `collect events`
  (the blocks' events, for `say`), `propagate transforms` (late, the
  sim's), then database store.

**End** (runs during Play too):

- `publish frame` (`PublishFrame`): when a frame is due, mails the
  renderer the step's drawing (not while the play has the world: it sends
  its own), a pick if one is asked, and **what changed since the last
  frame**: the editor's steps' deltas and the play's steps', appended
  (deltas are never skipped; emptied ones come back on `DRAWN` to be
  filled again). Play's mail goes from here (below).
- `say`: the step's events ──▶ vscode-link. `send frame`: the frames that came
  back (split, the panes' put together: `compose`) ──▶ encode, each naming its tab (the `frame` event's `tab`; none for
  the default).

**The tab's camera** (`view`): the orbit camera (`OrbitCamera`; a drag
turns, Shift or the middle button pans, the wheel zooms: `Looking`, shared
with `play view`), written to the tab's entity when it changes; the
renderer draws each tab's camera into its picture; while the tab
is hidden (`visible { on: false }`) the edited root is `Disabled` and
nothing is drawn. The
scene's cameras stay in the world. **Home** (`home`, and the first text):
the scene's camera (`OrbitCamera::looking`, turning around a point as far
ahead as the middle of what the scene draws: `distance_ahead`), else every
entity in view. **Looking through** (`through { on }`): the tab's camera
follows the scene's (the first in the file, else one in a scene nested in
it), at the playhead; turning, panning or zooming leaves it for the orbit
camera from there. The orbit camera takes the scene camera's `exposure`,
`tonemap` and `gamma`. Says `camera { through, available, entity }` when any
changes. **Flying a camera** (`through { on, entity }`, timeline.md §5;
`ViewState::piloted`): seen through that camera of the file's (`entity`, its
index), and the pointer's turns, pans and wheel move it (`camera::move_camera`,
as the orbit camera would go, keeping its roll) instead of leaving it. The
pose is written as the gizmo's is (`moved { look }`, `tools.rs` keys it in the
animation shown, even with no track yet) when the drag ends, or 0.6 s after
the wheel's last turn; `look` numbers the gesture, so one is one step to undo.
Play, and a view from a side, stop it. **Controllers** (`controller { orbit | fly }`, `CameraController`;
owner, 2027-01-01): what moving the free view does. Both move the one
`OrbitCamera`, so switching never moves the picture: `fly` turns about the eye
(`look`; the target goes) and the wheel goes on past the target
(`OrbitCamera::apply`, `move_camera`); back to `orbit`, the target is put as
far ahead as what the view looks at: the surface drawn in the middle of the
picture (`Measure`: a `DepthRequest` with the next frame due, its answer a step
later, icons left out), and until then, or with nothing there, by boxes (`blocks/focus.rs`: the nearest thing in the
middle of the picture, a box's middle, a CSG face or the ground; else the nearest
object in the picture; else the ground below; what the camera is inside the
box of doesn't count). To `fly`, `fly_speed` says how fast by the same distance (a
second away, 1 to 200 units/s), once the scene's meshes are loaded; the page takes
it as it's switched to and in a new tab, until the wheel sets another. `fly { on, right, up, forward, speed }`
(`Flight`) says which way until the next one: `view` goes on by the
time since its last step (`ViewState::flown`, at most 0.1 s), `motion` looks
around, and `await editor` keeps the tab at full rate (`TabPace::flying`: a key held
says nothing more). Stopped by `fly { on: false }`, `home`, `through`,
another controller, a hidden tab, a side, a 2D scene, Play. Through a camera of the
file's, a flight moves it and is one gesture (one key, one step to undo).
Flat views and Play's own view orbit, whichever it is. **A 2D scene** (2d.md step 2: the file has a `Scene2D`,
`Edited::is_2d`): the orbit camera is flat (`OrbitCamera::flat`: its eye
500 in front of the target along +Z, orthographic, as tall as a
perspective view `distance` away would be (`half_height`), so panning and
zooming need no second state); `Looking::flat`: the middle or right button
pans, or Space or Shift with the left (`Pointer.space`, sent by the
webview while Space is held); a plain left drag does nothing (still a
click); the wheel zooms about the pointer (`zoom_at`); Home through the
scene's camera is `looking_flat` (as tall as it sees), else the scene
framed from in front; drops land on z = 0. Play's view keeps it flat. The
gizmo is flat too (`Gizmo::flat`, `shows`): X and Y arrows and the XY
square, the ring around Z, X and Y scale handles, the middle box scaling X
and Y only. **A left click picks** (render-passes.md step 4): a left press (no
Shift) that moves less than 4 px before it's let go; further, it turns the
view by all it moved. **Dropping** (`place`): the pointer's ray on the
ground (y = 0, when it points down and meets it within 10⁴), else in front
of the camera; asked with a radius-0 pick.

**Sides, panes and wireframes** (`view { side, split, wireframe }`,
`blocks/panes.rs`): seen from the `top`, the `front` (+Z) or the `side` (+X), the
orbit camera is as a flat one is, along that axis (`OrbitCamera::side`,
`axes`; `is_flat`). `ViewState` keeps one per side; Home frames the scene in
all of them, `through` is the free view's alone, and drops from the front or the side land
level with the pointer. **Split**, the picture is four panes (free, top,
front, side; `layout`), each a camera entity and a renderer target of its own
(`pane_target`: `tab:<id>`, `tab1:<id>`, ...). Every tool works in one view,
the tab entity's, so that one *is* the pane the pointer is in: `await editor`
(`PaneRouter`, which keeps each tab's view and says it as `PANES`) gives
pointer events in that pane's pixels, `SIZE` is that pane's, and
`pane cameras` (`PaneCameras`) gives the tab's camera that pane's target and
makes three more (`PaneCamera`, `EditorOnly`) for the others, placed by
`view`'s `PANE_VIEWS`. The pointer in another pane: the tab's view moves there
that step, and the event with the tab's later commands waits for the next,
which comes at once (tests: step twice). A drag stays its pane's until the
button is let go. The gizmo is drawn in every pane as that pane's camera sees
it (`DebugDraw::layer_in`), a box selection in its own. The four pictures are
one frame to the pacing. `pane cameras` is the only writer of `View`s for the
tabs. A playing tab is in one free view (its wireframes kept), back after ■.

**The gizmo** (`gizmo`): left on a handle drags it, always from the
transform it had when the drag began (`moving` once), and on release says
what it changed, relative to the parent, for the scene editor to write:
`moved { entity, translation }`, `{ entity, rotation_degrees }` (Euler XYZ)
or `{ entity, scale }`. With several selected the gizmo is on the active
one and a drag holds them all (those under another selected entity left
out): moved by the same world offset, turned around the active one's start
position, or scaled each in place; a `moved` each, all but the last `more`.
No gizmo on a camera the view is at. On an entity in a render layer with a
camera of its own it's seen, hit and drawn through that one
(`okami_visual::seen_from`), as its outline is; painting, geometry edit and
CSG picking go through the scene's camera whatever the layer. A `LayerCamera`'s
camera is never the scene's (`View::find_camera`).

**By keys** (`transform`: `KeyTransform`; G/R/S, as in Blender): the same
`Drag`, with `keys` set and no handle: `GizmoState::hold_keys` begins it on
what the gizmo is on (selected elements, or the active entity and the rest),
from where the pointer was last seen, and changes its gizmo's mode and axes
(the world's, or the entity's own) and handle (`Axis`; `Plane`; `Centre`:
free) at each key. `Drag::keyed` works out the change from where it all was:
the amount typed, or the pointer, snapped as a handle's. Free, a turn is
around the way the view looks, a scale is how much further the pointer is
from the middle. The pointer's other events are swallowed until `done`
(`said`, as a drag let go) or `cancel` (the held transforms or meshes
written back). In four panes it stays in the pane it began in
(`PaneRouter::keys`). The axes it keeps to are drawn across the view
(`Gizmo::guides`). `transforming { on: false }` only when it ends unasked.

**Geometry edit's gizmo** (csg.md §9 step 5): with vertices or edges
selected (`SelectionState::elements`; an edge its two ends; faces are
dragged by `elements`, above), `GizmoState::points` puts the gizmo of
the mode (W/E/T) on their centre in the world, along the world's axes,
and holds each primitive they're of (`HeldPoints`: its mesh data then;
its own space to the world and back). A
drag is the same `Drag` (`points` set, `held` empty, `start` the
identity: its scale the snapping base), its `Change` (move, turn, scale,
snapped as any) applied to each vertex in the world about the gizmo,
then back in the primitive's space; each mesh `settled` (okami-geometry:
bent faces split, `SplitFaces`; checked a solid); if any isn't, all stay
where they last were. Written into the world as it goes (`reshaped`, a
store per part of the mesh data, its `Transform` untouched; a face split takes its
brush and other channels along); let go: `reshaped { entity, components }` per
primitive, all but the last `more`, as `elements`' push says it.
A press on the gizmo takes it, so a click right beside a selected vertex
grabs the gizmo rather than picking.

- **Gizmo mode** (`gizmo { mode }`; a drag in progress ends):
  - *translate*: the world point on the axis nearest the pointer's ray,
    minus where the drag took hold, through the parent's inverse world
    matrix.
  - *rotate*: the angle the pointer has swept around the gizmo's centre
    on screen (summed move by move, so past a whole turn too; ignored
    within 2 px of the centre), negated when the axis points at the
    camera; the world turn is put into parent space.
  - *scale*, along the entity's own axes: a handle scales that axis by how
    far along it the pointer is now over where it took hold (at least
    0.01×); the middle box scales evenly, doubling every 100 px right or up.
- **Snapping** (`snap { on, translate, rotate_degrees, scale }`; on, 0.25 /
  15° / 0.1 by default; `Pointer.ctrl` inverts it for the move): translate
  rounds the distance along the axis, rotate the swept angle, scale the
  axis's factor (an even scale: the largest axis's new size, the others in
  proportion).
- **`OffscreenTarget::resize`** (okami-visual): swaps in a texture of
  another size behind a lock, so GPU backends survive a viewport resize.
  The `Viewport` (okami-preview's `viewport.rs`) is shared by `viewport
  size`, the renderer and `Readback`.

## Play (`play { on }`)

**One tab plays** (the one that sent ▶; scene-forest step 3c): `publish
frame` sends `PlayMail::Start { exclude }` with every other tab's entity
and scene root (`other_tabs`), which the play leaves out of what its
blocks see (`World::exclude_scenes`) and keeps when it stops; `await
editor` lets them in again at **Stopped**. The other tabs stay drawn
(their pictures paced as idle), their commands held until ■ (but for
their pictures': `resize`, `frame`, `close`).

The play workstream runs on **the editor's world**; while it has it the
editor's Parallel phase is skipped and the editor **forwards**
(design/editor-blocks.md §4). By `PlayPhase`, one a step:

- **Starting** (▶; "can't play" if the program has no play workstream):
  `apply edits` places a copy of the scene as a game does (no playhead
  values, no icons) and sets the edited one aside (`Disabled` on its root,
  left out of the play: `other_tabs`). **Handing**: `view` mails its view to `play view`
  (`VIEW_HANDOVER`; the view starts through the scene's camera); `publish
  frame` restarts the world's change tracks and mails `PlayMail::Start`.
- **On**: Parallel skipped. `play view` orbits as `view` does (from where
  it was) or looks through the scene's camera, and says which pointer
  events are the game's (`GAME_POINTER`: while it looks through); `to game`
  (`input.rs`'s `GameInput`) turns those, the keys and the viewport's size
  into `okami_engine::input`'s `POINTER_INPUT`, `KEY_INPUT`,
  `WINDOW_INPUT`, `ALL_INPUT`, as a window does in a game (and `WINDOW_EVENTS`,
  for the game's `controllers`, beside it); the game asking for the cursor is said to the page (`capture`), whose
  `motion`s are the game's; through off lets
  go of held buttons and says `Left`. `publish frame` mails the view when
  it changes (`PlayMail::View`: the play's `follow editor view` places the
  editor's camera, or copies the scene camera's lens and placement onto it) and a
  step with each frame (one at a time); the play's steps (`PLAYED`) come
  back with their deltas, appended to the frames'.
- **StopAsked** (■): held input let go (the keys by `Focused(false)`), `PlayMail::Stop`. **Stopping**:
  until the stop's step is back (its delta despawns what played).
  **Stopped**: change tracks restart, the edited scene is shown again (the
  same entities, what tools and playhead made of them too), `view` takes the orbit camera where Play left it, through the
  scene's camera if it was before ▶. `playing { on }` is said each way.

**`dump`** (the world as a scene file, `dumped { text, warnings }`):
`await editor` dumps at once while the world is the editor's (Begin runs
alone; `okami_sim::play::dump_scene`); while it's the play's (**On**) it
sets `DUMP_PLAY`, `publish frame` mails `PlayMail::Dump` before the step,
the play's `AwaitPlay` dumps between steps and `PlayPublish` sends it back
in that step's `PlayFrame::dump`, which `await editor` says as `dumped`.
Asked while stopping, it waits (held) and dumps the edited scene.

Tested end to end in okami-examples' `tests/all/editor_helper.rs` and by
`Session` in `tests/all/editor.rs`.

When the helper stops, the play's Begin (`AwaitPlay`) is interrupted with
no step to take: it turns its `RUN_PARALLEL` off, so the play's Parallel
phase (its database load) doesn't run on the world the editor is still
using. It used to, and panicked (`already mutably borrowed`) at every quit.

## Scene thumbnails (`thumbnails.rs`, `OKAMI_THUMBNAILS`)

okami-preview's `okami-thumbnails` has no game code, so what a game's
brushes (voxel and pixel grids) and in-editor blocks make isn't in its
scene thumbnails (owner, 2026-12-22: "the scene's thumbnails don't seem to
include brushes"; chosen: the project's app, headless). With
`OKAMI_THUMBNAILS` set the app is the helper (`run_thumbnails`: the same
`editor_project`, content built, the sim paused, the editor's workstream
and the game's in-editor blocks) with a driver workstream in VS Code's
place (`EditorIo::thumbnails`; `add_shots`): `scene thumbnails` = `await
frame` (`AwaitShot`: the editor's `drawn` and `events`, or a 250 ms
timeout) → `draw scenes` (`Shots`). Per scene of `okami_preview::thumbnails::plan`
(kind `Scene`, prefabs too): `scene { text, path }` (the protocol's
`path`: another file's `#gen.out`s; `apply edits` opens it), `loaded` →
`home` (its camera, else all of it), every frame answered with `frame`,
kept once 8 are in and 3 in a row are the same (or after 20 s); one that
changes by itself (`Image::animated`) plays 1.5 s, then a loop of it is
recorded in real time (`thumbnails::looping`); made small (`small_png`) into `<out>/@thumbnails/game/` with its own
`index.json`; a frame of one colour (nothing drawn: a controller prefab)
isn't kept, so okami's (its icons) stays. Keys: okami's for the scene plus
the app's build (`app_stamp`: the executable's size and time), so a code
change draws them again. No icons (`EditorLook::icons` off). Done: the
index written, orphans deleted, `quit` set; the report printed as
`okami-thumbnails` prints it. Four demos scenes: about a second.

## `Session` (lib.rs)

The same workstreams **stepped by hand**, for tests: `Session::start(start,
registry, out, scene)` runs the editor project's modules
(`Runtime::start`), adds the render workstream (`viewport::add_render`)
and the editor (`add_editor`, `Pace::ByHand`), and puts content and the
play on threads. `command` mails a command and steps the editor (what it
said comes back; `picks`, `made_picks` and `placed` are kept); `render()` steps the
editor with a frame due, the renderer once, and the editor again, and
returns the frame; `scene`, `select`, `pointer` (what it says: the gizmo's `moving`/`moved`, the painting tool's `voxels_painted`), `play`, `stop_play`, ...
wrap the commands (`dump()` steps until the dump comes back); `world()`, `entity(i)`, `gizmo()`, `orbit()`, `view()`,
`through()`, `selection()` read the world and the tab's state components
back. It talks to one tab (`""` first): `open_tab(id, path)` opens another
and talks to it, `use_tab` switches; events and frames are the tab's.

## Gizmo (`gizmo.rs`)

`Gizmo::new(mode, origin, axes, camera, size)`: the same size on screen
whatever the distance (`unit`: world units per pixel at the origin's
depth), drawn by the renderer as debug drawing (`Gizmo::debug(layer,
active)` into the on-top layer: over everything, no depth; colours
given in sRGB, made linear; arrowheads shaped on screen and put back on
the plane through the origin facing the camera, `on_plane(forward, ..)`;
boxes are `DebugLayer::square`s), lines 5 px wide (in the frame's device pixels; the translate
arrows end in filled triangles, 20 px long and 17 wide, straddling the
arrow's end so it stays the point that's hit; the scale handles in
squares 15 px across), the handle under the pointer or dragged in yellow, 7 px wide,
drawn last.

- *translate*: three world-axis arrows, 80 px; hidden when shorter than
  12 px on screen (pointing at the camera). Between each two, a square
  (`plane(axis)`, `Handle::Plane(axis)`: the plane across `axis`, in its
  colour, 45 % over the scene, from the arrows to half their length along each,
  two sides on them, owner 2026-12-05;
  hidden under 60 px², seen edge on), drawn first; and a white box in
  the middle (`Handle::Centre`, 13 px). Dragging a square or the box
  moves in a plane through the origin: the square's, or the box's,
  across the camera's `forward` (the plane facing it). `on_plane(normal,
  pointer)` is where the pointer's ray meets it (none when nearly along
  it); the drag holds the point it met first (`Drag::grab`), so the
  entity stays under the pointer.
- *rotate*: three rings, 70 px radius, around the world's axes (64
  points each, perspective included, so a ring seen edge-on is a line).
- *scale*: three handles along the entity's own axes, and a white box in
  the middle (taken first).

Hit: a middle box first, then a square the pointer is in, then within
10 px of a segment or ring (the nearest wins). `along(direction,
pointer)`: where on the line through the origin the pointer's ray
(unprojected through the inverse view-projection, wgpu depth 0..1) passes
nearest, so the entity stays under the pointer at any angle.

## Tests

- Unit: the orbit camera (looking through a camera keeps it, turning
  keeps the distance), the gizmo (arrows hit at their tips, a point on an
  axis found, rings and the middle box hit, squares hit inside and gone
  edge on, colours drawn).
- `crates/okami-examples/tests/all/editor.rs`: a `Session` on the
  `static_mesh` project: a scene from text drawn (frames until content
  has loaded it), only the editor's camera looked through (the scene's
  stays in the world), Home at the scene's camera,
  the gizmo's X tip in its colour, a drag along X → `moving`, `moved`
  with x > 0 only; a drag on the XZ square → moved in X and Z, not Y; a
  drag on the middle box → moved across the camera's view, under the
  pointer; an eighth turn on the Z ring → `rotation_degrees`
  ≈ [0, 0, ±45]; a drag out along the X scale handle → scale x > 1 only;
  50 px right on the middle box → √2 evenly; a text with an unknown component refused (the last stays);
  a track on the cube's translation: still 2 entities, x 0 at time 0, 1 at
  1 s, 2 past the end; Play: the world holds the scene made again, without
  its icons, and after ■ the text's scene with them.
- `crates/okami-examples/tests/all/editor_helper.rs`: `run_helper` on a
  thread, its stdin a `std::io::pipe`, its stdout a shared buffer,
  acknowledging frames as VS Code does: `ready`, `hello` and a snapshot
  with content, vscode-link, encode, render and editor (no sim), `loaded`
  with 2 entities, a frame the size asked for, no errors; Play: the game
  hears the size, a press, a key, a resize, loses the mouse when the view
  leaves its camera and gets it back; `quit` → success.
  `the_timelines_sounds_are_heard`: the `sounds` project with a stand-in for its `audio` module that keeps each
  `Preview`: a sound played over, stopped, dragged over. (`Session` has no audio module, so no `hear timeline`.)
- By hand: `OKAMI_EDITOR=scenes/main.scene.toml
  target/debug/okami-examples static_mesh`, JSON lines on stdin
  (`{"type":"request_snapshot"}` for its engine, as VS Code asks).

## The scene as data (`src/scene/`)

What `apply edits` works on ([scene-session](../design/scene-session.md)):

- `SceneModel`: entities by `SceneId` (`Authored`: name, parent, components as TOML tables), their order, and the file's other tables
  (`parts`). `apply(&[Change])` does all or nothing and returns the `Change`s that undo it.
- `SceneModel::pictures`: the heightmaps sculpted, the weights painted and the plants planted (`Picture`), by file; no part of the scene's text, nor of `SceneDiff`.
- `SceneDiff::between(old, new)`: what differs: how the world and VS Code are brought up to date.
- `EditHistory`: those by step; edits with the last one's `step` join it.
- `file::read`, `file::write(text, ids, scene)`: writing changes only values that differ, with `toml_edit`. `ids` are the entities the
  file has, in order (from when it was read or last written).
- `toml_edit` writes tables by their `position`, not by their place in the document: a table added in the middle is given the next
  one's position, or it lands at the end.

## Scenes without lights

A scene with no `Light` and no `Ambient` (a prefab, usually) is drawn with a key, a fill and the
default ambient: `apply edits` sets `RenderSceneGlobals::preview_lights` on an edited scene's root,
and the renderer's `Frame` packs them (`light::preview_lights`). No entity has them, so they're in no
tree, pick, dump or file; played, the scene is as the game has it. Its thumbnails are lit alike.
