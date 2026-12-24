# Design: scenes, stateless blocks and state

Status: **superseded** (2026-12-23) by [scene-forest](scene-forest.md): the
owner chose one ECS world whose scenes are roots of its entity tree, with
blocks keeping their own state. Of this design only the `Prefab` renames (§9)
and "only blocks without children process" (§2) were kept. Steps 2–3 were
built on branches (`feat/scenes-in-ecs`, `feat/block-state`,
`feat/scenes-by-delta`) and dropped. Kept below as it was.

Was: **draft** (2026-12-23). Decided with the owner:
the words (§1), the two kinds of blocks (§2), several scenes in one ECS
context with entity ids unique across them (§3), singletons (§3.2),
`SceneState` and `GlobalState` (§4), GPU objects of a view keyed by scene
and view (§5.4); later the same day (§12): both file extensions kept,
singletons saved by the components' rules, Play playing a copy, scenes run
one after another, a view as a component on its camera entity (§5.4).
Proposed here, still to agree: the asset rules (§5), the
driver (§6), the checks (§8), the steps (§11) and the open questions (§12).

> Okay. To verify, vscode currently runs multiple helper processes, one per
> view? [...] Yes. I think we should aim for this. I think probably the
> best way to allow for this is to allow workstreams to store multiple
> "worlds" in their ECS context, then deltas refer to one world at a time.
> The each tab gets its own world, and we identify worlds by an uuid. This
> means that every piece of data should be stored in the ECS context, so I
> want you to check that this is indeed the case. (Owner, 2026-12-23)

> I want to make sure that blocks cannot store state. So there are two
> types of blocks, function blocks (bottom level) and composite blocks
> (anything built from function blocks). Function blocks should just be
> defined by pure functions, and composite blocks are not allowed to have
> any functionality. [...] let's use the following nomenclature: scene =
> something stored in an ECS database (e.g., top level), prefab = something
> loaded as an asset. (Owner, 2026-12-23)

> I think Cache is not the right word. Maybe let's call it State. There
> will be two levels, SceneState and GlobalState. Stuff like GPU devices
> and resources can go into the GlobalState of a block. But stuff
> pertaining to a single scene should be in SceneState. (Owner, 2026-12-23)

## Why

Each scene editor tab in VS Code starts its own helper: the project's app
in editor mode (`OKAMI_EDITOR`), a whole engine with its own content, sim
and render workstreams, GPU device and copies of every asset. Three open
scenes are three engines. One helper should serve every tab, each tab its
own **scene** in the same workstreams, sharing the device and the assets.

That only works if nothing about a tab lives anywhere but its scene. Today
most of it lives in blocks (§10): the orbit camera, the gizmo's drag, the
brush chosen, the selection, the playhead, the scene's text, the sim's
collision caches, the renderer's one target. A workstream running the same
blocks on another scene would mix them. So blocks may hold no state of
their own; what they need between steps is in the scene, or declared as
state of one of two kinds (§4).

## 1. Words

- **Scene**: what is stored in an ECS database. Its entities, components
  and singletons; one top-level world. A workstream's ECS context holds
  any number of them, each named by a `SceneId` (a UUID). A scene editor
  tab is one scene.
- **Prefab**: what is loaded as an asset from a file: today's `Scene`
  asset, read from `.scene.toml` and `.prefab.toml`. Placing one makes its
  entities in a scene.
- **Singleton**: a scene's one-of-a-kind data, a component of the scene
  rather than of an entity (§3.2).
- **Asset**: an immutable value named by an `AssetKey`, shared by every
  scene of a workstream (§5).
- **Function block**, **composite block**: §2.
- **`SceneState`**, **`GlobalState`**: what a function block keeps between
  steps, per scene or for all scenes (§4).

These replace names in the code (§9).

## 2. Two kinds of blocks

- A **function block** is the bottom level: a function from its inputs
  (pins, mail that arrived, the step's time) and its declared state (§4)
  to its outputs (pins, staged writes, mail to send). It keeps nothing
  else. Settings given when it is built (a brush type's name, a node's
  plan, `fixed_dt`) are not state: they never change while it runs.
- A **composite block** is built from other blocks: children and the links
  between them, nothing more. It computes nothing and keeps nothing. Its
  build may choose its children from settings (structure), but `process`
  does nothing.

Running a function block on another scene is then only a matter of giving
it that scene's inputs and `SceneState`. Nothing else about the previous
scene can reach it, except through `GlobalState`, which §4 and §8 keep in
check.

Effects stay outside the functions. Waiting for mail, blocking reads, the
wall clock, the network, the GPU queue and the audio device are done by
the workstream's driver or by the one block that owns the device (§4.2).
A function block gets what arrived and returns what to send.

## 3. Several scenes in one ECS context

`Ecs` (okami-ecs) is one `World` today. It becomes a map from `SceneId` to
scene. Each step, database load gives a block the scene it runs on, and
database store applies that scene's staged writes to it.

### 3.1 Entity ids stay unique across scenes

The entity allocator is already process-wide (one id space for every
workstream), and stays so: no two scenes share an entity id. A delta, a
pick or a message naming an entity can't be read against the wrong scene
by accident, and an entity can move from one scene to another unrenamed.

### 3.2 Singletons

A singleton is a component the scene has one of: stored in the database
beside the entities, but kept apart from them. It isn't in queries over
entities, isn't despawned with them, and isn't part of any hierarchy.
Blocks read it with `In<Singleton<T>>` and write it with
`Out<SingletonStore<T>>`, staged and last writer wins, as components are.
It travels in deltas and is tracked by `Changed<T>`, like any component.
**Saving and dumping treat singletons as components** (owner, 2026-12-23):
whatever rule decides whether a component is written (a dump writes every
registered one; a scene file what the editor wrote; a component a
generator makes is left out, `set_generates`), decides for a singleton.

What goes in singletons: data that is about the scene and that other
blocks read, or the renderer mirrors, or a dump should keep. The editor's
view and selection, the playhead, the scene's time and step clock, and
data derived from components that is too costly to rebuild each step: the
collision world (the TLAS and its nodes), grid snapshots, the voxel
keeper's map of grids.

### 3.3 Deltas name their scene

A `DatabaseDelta` is one scene's changes and carries its `SceneId`. The
receiving workstream applies it to its own scene of that id, made when the
first delta for it arrives. Deltas are never skipped, per scene as today.
A `SceneClosed(SceneId)` message ends a scene everywhere: its database,
every block's `SceneState` for it (§4.1) and everything keyed by it (§5.4).

## 4. State

A function block may declare state of two kinds, and nothing else. Both
are fields marked as such (replacing today's `#[state]`), carried over
when the engine rebuilds, as `#[state]` is now.

### 4.1 `SceneState<T>`

One `T` per scene, private to the block: made (`Default`) the first time
the block runs on a scene, given to the block whenever it runs on that
scene, dropped when the scene closes. For a block's own bookkeeping that
nobody else reads: the gizmo's drag, the paint stroke in progress,
`Animate`'s entities seen, `RunBehaviours`' entities started, the picks
still waiting for an answer, what a block last said to VS Code.

When to use `SceneState`, when a singleton (§3.2): if another block reads
it, the renderer mirrors it, or a dump should keep it, it's a singleton.
If only this block needs it, it's `SceneState`. A dump doesn't include
`SceneState`, so loading a dump starts it fresh.

### 4.2 `GlobalState<T>`

One `T` for the block, whatever scene it runs on. For what belongs to the
process, not to any scene:

- **Devices**: the GPU device and queue (the `Target` block), the audio
  output, MIDI ports. Other blocks get them as messages or links, as they
  get `RenderContext` on the `CONTEXT` tag today.
- **Owners' work in progress**: the streamer's uploads and budget (§5.3),
  the uploader's half-built materials.
- **Memos**: pipelines by shader and blend, buffer pools, scratch space.
  Clearing a memo may cost time but never changes a result.
- **Audio** (§7).

`GlobalState` must hold nothing about one scene: no map keyed by entity,
nothing a scene's content decided. Nothing in the type stops it, so §8
checks.

A block with `GlobalState` is a serialization point: two scenes stepping at
once would both write it. Such a block runs its scenes one after another
(or locks). Blocks with only `SceneState` can run any number of scenes in
parallel. That is a reason to keep `GlobalState` to few blocks.

## 5. Assets

### 5.1 How GPU assets reach a draw today

1. A component names its assets by `Resource<T>`, a counted handle from
   the process-wide registry: `MeshDraw { mesh: Resource<Mesh>, material:
   Resource<Material> }`.
2. The content workstream loads the file, fills the `Resource` and mails a
   `Loaded<T>` by tag; a `Release<T>` when the last handle is dropped.
3. `GpuUploader` (okami-visual `uploader.rs`, render Begin) turns each
   `Loaded<T>` into a backend (a texture's view, a compiled shader, a
   material once its shader and textures are there) and writes only a
   `BackendDelta`, which database load applies to the render world's asset
   section by `AssetKey`. It keeps what it builds materials from, and the
   pipelines, in a `#[state]` field (`Known`).
4. The prep blocks read `In<Assets<MaterialBackend>>`,
   `In<Assets<MeshBackend>>`, by the keys the render delta carries.
5. `Target` opens the GPU and links `RenderContext` to the others
   (`CONTEXT`).

### 5.2 Rules

- **Values, not state.** An asset is immutable. A new version replaces it
  under a new generation (`AssetKey` already has generations; hot reload
  works this way). A reader sees one version for the whole step.
- **Shared by every scene of a workstream.** The asset section moves out
  of the scene into a store the workstream's scenes share.
- **One writer per kind.** The content loader makes CPU assets; the
  uploader GPU backends. Changes arrive as deltas between steps, like scene
  deltas. No other block writes an asset (the collision world's "one owner
  per node" rule, for assets).
- **Any block reads.** Through `In<Assets<T>>`, as at the start of the step.
- **A derived asset is one block's job.** CPU texture → GPU texture;
  shader + textures → material; shader + blend + culling → pipeline. Each
  link of the chain one block, so pipelines become assets rather than the
  uploader's state.
- **Scenes keep them alive.** An asset lives while any scene holds its
  `Resource`; the registry is process-wide, so counting across scenes
  needs nothing new.

### 5.3 Streaming

A streamed asset (a texture's mip levels; later meshes' levels of detail,
audio) stays a value by being a series of versions:

- Its backend says what is resident: for a texture, the view and the range
  of levels uploaded. When another level lands, the owner publishes a new
  version. With wgpu: the whole chain allocated once, levels uploaded one
  by one, a new `TextureView` over those ready (cheap). A draw never sees
  a level half uploaded.
- The work in progress (levels on their way, staging buffers, the memory
  budget, what to evict) is the streamer's `GlobalState`.
- What is wanted comes from the scenes: a function block works out from
  each scene and view how much of each asset it needs (a texture's size on
  screen), and mails it to the streamer, which takes the most any scene
  asks for and uploads or evicts within its budget.
- Eviction is the same backwards: a new version over fewer levels, then
  the memory freed.

### 5.4 GPU objects of a view: keyed by scene and view

Render targets, the HDR image, depth, shadow maps, the ID pass's images,
readback buffers: one per view of one scene. They are kept by
`(SceneId, ViewId)`, made when a view first draws, freed when it goes or
its scene closes. They are not assets: no scene shares them. They live in
the `GlobalState` of the block that owns them (the target's, the frame's),
keyed by scene and view, and that block frees a scene's on `SceneClosed`.
Per-frame instance buffers are memos (§4.2), reused for each scene in
turn.

**A view is a component on its camera entity** (owner, 2026-12-23): a
`View` giving its size in pixels and what it draws into (offscreen with a
readback, for an editor tab; the window, for a game). The camera's entity
is the `ViewId`. The editor writes it from the tab's `resize` command; a
game's window module from the window's size. It reaches the renderer in the
scene's delta like any component, and the block owning targets makes,
resizes or frees that view's target when it is added, changed or removed.
This replaces the editor's `ViewportSize` resizing a target it shares with
the renderer.

## 6. The driver: which scenes step

The workstream, not a block, chooses which scenes run each step:

- **Editor**: the scenes with something to do (a command from their tab,
  an edit, a frame due, a pick answered), and every scene in Play.
- **Sim and Play**: each playing scene at its own rate (`fixed_dt` per
  scene, its own clock as a singleton).
- **Play plays a copy** (owner, 2026-12-23): ▶ makes a new scene, its own
  `SceneId`, from the edited scene; ■ closes it. The edited scene is never
  touched by the game, so stopping needs no rebuilding from the text, and
  its view and selection are as they were.
- **Render**: the scenes with a delta or a frame asked for.

A step runs the workstream's blocks once per chosen scene: Begin, Parallel
and End as now, with database load and store on that scene. Scenes run
**one after another** (owner, 2026-12-23: no parallel scenes in the first
version); in parallel later, where no block with `GlobalState` is shared
(§4.2). Mail is received once per step and handed to the scene it
names (§10's protocol); mail that names no scene (a device, a setting)
goes to the blocks that own it.

## 7. Audio

DSP state (a filter's memory, a delay line, an oscillator's phase) is real
state: clearing it changes the sound. There is one output device and one
mix, so it is global by nature: `GlobalState`, allocated before the audio
thread runs, never there. That keeps audio's rules (no allocation, no
locks, no logs) and needs no ECS on the audio thread. If each scene ever
sounds on its own, its voices' state moves to `SceneState`, made off the
audio thread when the scene is added (and `no_alloc.rs` grows to cover
it).

## 8. Checks

- **Interleaving test**: run a scene alone, then the same scene stepped in
  turn with another; its outputs (deltas, frames, events) must be the
  same. A difference means a block leaks state between scenes (in
  `GlobalState`, or a block field missed). Run over the editor's, the
  sim's and the examples' tests, with two scenes of different content.
- **No stray fields**: the `Ports` derive refuses a block's field that is
  not a pin, a child, a setting given at build (marked so) or declared
  state. Composite blocks may not declare state, and their `process` is
  the default (none).
- **Reviews** look at every `GlobalState` field: there should be few, each
  a device, an owner's work, a memo or audio.

## 9. Renames

| Today | Becomes |
|---|---|
| `Scene` (the asset, okami-ecs) | `Prefab` |
| `SceneUploader` | `PrefabUploader` |
| `Prefab` (the component placing one) | `PrefabInstance` |
| `World` (one ECS database) | `Scene` |
| "a TLAS per scene root" (collision) | per prefab instance |
| `#[state]` | `SceneState<T>` / `GlobalState<T>` fields |

`Scene2D` stays (it's on a scene's top entity, describing the scene).
`.scene.toml` and `.prefab.toml` both load as prefabs; the extension says
what the file is meant for (a level to open, a piece to place), as now.
Both extensions are kept (owner, 2026-12-23).

## 10. Where today's state goes

What the audit found (2026-12-23), by block. "Singleton" (§3.2), "scene
state" (§4.1), "global state" (§4.2), "asset" (§5), "per view" (§5.4).

| Block | Holds today | Goes to |
|---|---|---|
| editor `View` | orbit camera, through/home pending, look, last view | singleton (the view), scene state (pending flags, what it said) |
| editor `GizmoBlock` | mode, snap, hover, drag | singleton (mode, snap), scene state (hover, drag) |
| editor `Paint` | brush, replace, shape, hover, drag, sets loaded | singleton (brush, replace, shape), scene state (stroke), asset (sets) |
| editor `SelectionBlock` | selected indices, made ref | singleton |
| editor `Playhead` | time, animation, layers shown | singleton |
| editor `SceneText` | path, text, prefab loaded, generation, `Edited` | singleton |
| editor `PlayView`, `ToGame`, `AwaitEditor` (play) | play phase, camera handed over, input state | singleton |
| editor `AwaitEditor` (pacing) | next frame, in flight, held commands | driver (§6) |
| editor `ViewportSize` | the offscreen viewport | per view |
| editor `Pick` | picks asked, waiting | scene state |
| editor `PublishFrame` | delta pool, pending delta | scene state (pending), global state (pool) |
| editor `Hello`, `MadeList`, `Icons` | what was said or given | scene state |
| sim `ColliderChanges`, collision world | node and prefab maps, the TLAS | singleton |
| sim `GridKeeper`, `ContentBrushes`, `ChunkGeneratorBlock` | grids, snapshot, waiting events, counts | singleton (grids, snapshot), scene state (waiting, counts) |
| sim `Animate`, `RunBehaviours` | entities seen, started | scene state |
| sim `SimBegin`, `SceneClock` | step clock, delta pool, start time | singleton (clock, start), global state (pool) |
| render `Target`, `IdPass`, `Frame` | target, images, shadow maps | per view |
| render `AwaitDeltas` | the held delta | driver (§6) |
| render `GpuUploader` | `Known`, pipelines | asset (pipelines), global state (half-built) |
| render preps | instance buffers | global state (memo) |
| process: editor `ERRORS` | every tab's errors | per scene (a singleton or the protocol's) |
| process: tags, layers, registry, signals, game ops, allocator | the project's | stay process-wide |

`warned` sets (one log line, not one per step) stay global: they change no
result.

The protocol between the extension and the helper carries the `SceneId` in
every command and event; frames are sent per scene. One helper serves the
project's every tab; a tab closing sends `close` and the helper sends
`SceneClosed`.

## 11. Steps

1. **Words**: the renames of §9, no behaviour change.
2. **Scenes in the ECS**: `Ecs` holds scenes by `SceneId`, deltas carry it,
   singletons. One scene everywhere still.
3. **State**: `SceneState` and `GlobalState` replace `#[state]`; the derive
   refuses other fields; every block converted per §10 (the compiler lists
   what's left). The interleaving test.
4. **The driver** runs chosen scenes (§6); the render workstream's per-view
   objects keyed by scene and view (§5.4); assets shared (§5.2).
5. **One helper for every tab**: the protocol's `SceneId`, the extension
   starting one helper per project and routing tabs to it.
6. Later: streaming (§5.3).

## 12. Questions

Answered by the owner, 2026-12-23:

- Keep `.scene.toml` and `.prefab.toml` both? **Yes.**
- Singletons in a dump? **As components**: whatever rules components have,
  singletons have (§3.2).
- Play: the edited scene, or a copy? **A copy** (§6): otherwise a scene
  changed during play couldn't go back.
- Scenes in parallel in the first version? **No** (§6).

- How the renderer learns a view's size and format? **A `View` component
  on the camera's entity** (§5.4).

Nothing is open now; new questions go here.
