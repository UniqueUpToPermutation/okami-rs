# Design: brushes (generated scenes), starting with voxel brushes

Status: **decided** (2026-12-22; the owner's answers to §9 folded in). §8
steps 1–4 **built** (2026-12-22; see "As built" below): the runtime, the
maze, overrides (written by the scene editor when a made entity is
edited), the painting tool.

> I want to switch focus to the idea of generated scenes, which I want to
> call brushes. (Owner, 2026-12-22)

> Brushes can come in different types, but usually, they will have some
> kind of input and then the user will be able to make changes on top of
> them. We will have tooling for each different brush type. A brush in this
> instance will be a voxel brush. For voxel brushes, effectively our tool
> will allow the user to paint integer values into a 3d grid. Each integer
> will be a uuid for a brush type in the scope of the game. Then upon
> creation, a brush will be initialized, and it will get the 3d grid
> contents as well as its location in the grid as input. It will use this
> to generate itself. We should figure how how to build an initialization
> stage so that brushes can be initialized on the fly and show up in the
> editor. I'm thinking we perhaps we have a collector block that collects a
> CreateVoxelBrush message and then have blocks for each type of voxel
> brush that forward the necessary messages needed to create the brush.
> (Owner, 2026-12-22)

> There should be two types of generation, local and chunk. Chunks can be
> sections of the grid that are triggered after a certain number of local
> updates. (For our case, the entire grid can be one chunk). Every voxel
> brush grid entity can have a chunk generator attached to it. The point
> of the chunk generator is to run over chunks of voxels and do stuff like
> generating geometry that requires looking at the entire chunk. Because
> our case is simple, we can just run the chunk generator after every edit.
> But in more advanced games (e.g., like a minecraft type game),
> presumably we would want to have more local edits made before we
> rebuild a whole chunk. (Owner, 2026-12-22)

## Decisions (owner, 2026-12-22)

1. **A brush is an input plus generation, with edits on top.** Brushes come
   in kinds, each with its own tool in the editor. The first kind is the
   **voxel brush**.
2. **Brush types are Rust first, graphs later**: a game registers its
   types in Rust; a graph-defined type can be one more implementation
   later.
3. **A voxel grid holds integers**, painted by a tool. Each integer names a
   brush type through **a palette beside the grid** (`1 = "wall"`); types are
   registered by name. 0 is empty.
4. **One brush per painted cell** ("local"), created with the whole grid
   and its cell's coordinate, and generating itself from them.
5. **Chunk generation beside it.** A grid's entity may carry a **chunk
   generator**, a component of its own (with its own settings, in
   Properties), which runs over a chunk of cells at a time (geometry that
   needs the whole chunk: merged boxes, meshes). **The generator's
   component sets how many local edits a dirty chunk waits for** before
   it's rebuilt. For the maze: one chunk, rebuilt after every edit.
6. **The grid is in the scene file**, a component on an entity; **its
   cells as a binary string** (base64), not meant to be edited by hand.
7. **What's made can be edited**, the edit kept as an override: a local
   brush's by (cell, the brush's own name for the entity); a chunk
   generator's by (chunk, the generator's name for it).
8. **Brush types hand over descriptions**: a list of entities to make, each
   named by the brush. One shared block spawns them, keeps track of what
   made what, replaces it on regenerating, and applies overrides.
9. **A changed cell's brush and its neighbours react** (owner, 2026-12-22:
   "the brush and its neighbors should also get the opportunity to react
   when this happens"). A new cell's brush is created; an erased or
   repainted cell's brush is told it's going (`RemoveVoxelBrush`, while
   what it made is still there); every brush within the reach of the
   changed cell is told (`VoxelNeighbourChanged`) and chooses: generate
   again, or keep what it made (a crate the game pushed stays pushed).
   Everything else is left alone.
10. **Grids change at run time too**: by signals (`SignalMail::paint`; once `SetVoxels`
    messages) that only write the grid's component; what they touch
    regenerates in the next step, in the game as in the editor.
11. **Made entities may be prefabs** (a scattered tree as a `PrefabInstance`), and
    expand as nested prefabs do.
12. **The maze**: its chunk generator makes the static level (walls,
    curbs, ledges and the plateau merged into boxes, the floor); local
    brushes make the things (crate, elevator, goal, the player's start).
13. **In the editor** made entities sit under the grid, shown in the Scene
    panel (greyed, edited ones marked), editable through overrides; cells
    are painted **on faces**, like voxel editors.
14. **The first slice is the runtime and its blocks** (§8): no painting
    tool, no overrides, the maze not moved over yet.
15. **The grid sets the chunk size** and keeps **a sparse map of chunks**:
    painting can go on in any direction without bounds; a chunk exists
    once a cell in it is painted. A generator's chunks are the grid's.
16. **The grid sets the cell size**, per axis.
17. **Erasing a cell at run time despawns what its brush made**, even if
    the game is using it (a crate being pushed), at the end of the step
    its brush was told it's going (decision 9), so it can react first
    (debris where the crate was, a sound, a signal).

## 1. The pieces

```text
 file / editor text ──▶ VoxelGrid (component)        game: signal `paint` ──┐
                              │ ◀───── written ── paint grids ◀────────────────┘
                              ▼ Changed<VoxelGrid>, the step after
                     ┌──────────────────── voxel keeper ─────────────────────────┐
                     │ each grid's cells; diffs; dirty cells (+ reach); chunk counts │
                     └──────┬───────────────────────────────────┬───────────────┘
      VoxelEvents: create · remove · neighbour changed     BuildChunk (per due chunk)
                            ▼                                    ▼
                  voxel brushes (collector)               chunk generator blocks
                    by type ▼                              (one per generator component)
            brush type blocks (one per type: wall, crate, …)        │
                            └────────── Made { grid, key, entities } ┘
                                              ▼
                                       brush spawner
                       spawns, replaces what a key made before, (overrides),
                       marks each made entity (BrushMade); Spawn / stores
```

All in the Parallel phase, one step: what's painted or sent this step is
made at the end of it (staged writes, as everything else), drawn the next
frame. The same blocks run in the sim, in Play and in the editor (§5).

## 2. In the file

```toml
[[entity]]
name = "maze"
[entity.Transform]                # the grid's cell (0, 0, 0) is here; cells along +x +y +z
[entity.VoxelGrid]
cell = [1.0, 1.0, 1.0]            # a cell's size, per axis
chunk = [32, 8, 32]               # a chunk's size in cells (the maze fits in one)
cells = "AQAAABAAAAA…"            # the painted chunks, binary, base64: written by tools, not by hand
[entity.BrushSets]                # its brushes (data-and-brushes.md §4)
sets = ["maze"]                   # those the editor offers
palette = { 1 = "wall", 2 = "curb", 3 = "crate", 4 = "goal", 5 = "start" }
[entity.MazeChunks]               # the chunk generator: a component of the game's
rebuild_after = 1                 # local edits a dirty chunk waits for
wall_height = 1.4                 # its own settings, as any component
```

- **`VoxelGrid`** is okami's (registered by okami-sim): `cell`, `chunk`,
  `cells`; what its numbers mean is the `BrushSets` beside it. In memory a **sparse map of chunks** by chunk
  coordinate (`HashMap<IVec3, Chunk>`, each `chunk.x × chunk.y × chunk.z`
  `u32`s): any coordinate, negative too, no bounds; a chunk is made when a
  cell in it is painted and dropped when its last cell is erased.
- **`cells`, the binary form**: a version byte, then each chunk (in
  coordinate order, so the same grid writes the same string): its
  coordinate (three `i32`s) and its cells run-length encoded (runs of
  `(count: u32, id: u32)`), little-endian, then base64. Painted levels are
  mostly runs, so it stays small. A text a newer version wrote, or a
  broken one, fails the scene's load with a message (the editor shows it),
  never a panic. Changing `chunk` re-chunks the cells.
- **Chunk generators' components are the game's**, registered like any
  component, plus registered as chunk generators (§4). Every chunk
  generator component has `rebuild_after` (a shared struct it flattens
  in, `ChunkPolicy`) and whatever settings it wants; its chunks are the
  grid's.
- **Brush types have no file presence** beyond their palette name: a type
  is the game's code.
- **Overrides** (not in the first slice) would be entities of the file
  under the grid with a `BrushOverride { key }` (`cell = [3, 0, 4]`,
  `name = "box"`, or `chunk`, `name`), whose components replace the made
  entity's. The made entity is then that entity, so the Scene panel shows
  it as an entity of the file.

## 3. Messages and blocks

**Plain data** (okami-sim `brush` module):

- `VoxelCells`: the sparse map of chunks of `u32`s, shared as an `Arc`
  snapshot (a brush reads the whole grid without copying it; a changed
  chunk is copied, the others shared: an `Arc` per chunk).
- **What a brush hears**, `VoxelEvent`s, each with `grid: Entity`, `cell:
  IVec3`, `kind: Arc<str>` (the brush's type), `cells: Arc<VoxelCells>`
  and `palette: Arc<BrushSet>` (the grid as it is now), and what happened:
  - `Create`: its cell was painted with its type: make yourself.
  - `Remove { by: u32 }`: its cell was erased (`by` 0) or repainted
    (another type's number): you're going. What it made is still in the
    world this step (readable through queries, by its `BrushMade`
    marker); the spawner despawns it at the end of the step. A repaint is
    a `Remove` for the old type, then a `Create` for the new one.
  - `ValueChanged`: its cell has another value in one of the grid's other
    channels ([data-and-brushes](data-and-brushes.md) §2): answer as for a
    neighbour's change.
  - `NeighbourChanged { at: IVec3, was: u32, now: u32 }`: a cell within
    its type's reach changed. Answer with a `Made` to generate again, or
    with nothing to keep what it made.

  (`CreateVoxelBrush` in the owner's words is the `Create` event.)
- `BuildChunk { grid, generator: TypeId, chunk: ChunkBounds, cells,
  palette }`.
- `Made { grid: Entity, key: MadeKey, entities: Vec<MadeEntity> }`, the
  description: `MadeKey::Cell(IVec3)` or `MadeKey::Chunk { generator,
  chunk: IVec3 }` (the grid's chunk coordinate); `MadeEntity { name, parent: Option<String> (another of
  the same `Made`), components: Vec<Box<dyn DynamicValue>> }` (any
  component, typed; a `PrefabInstance` among them is expanded as usual). Positions
  are relative to the grid's entity: the brush works in grid space
  (`cell × size`, per axis).
- `SignalMail::paint(grid, cell, id, from)` (by palette number; a run-time edit): the signal
  `paint`, a vec4 of the cell and the number, which behaviours can send too.

**Blocks** (Parallel; linked by tags; a composite `BrushBlocks` added to
the sim's, the play's and the editor's Parallel phase):

1. **`voxel keeper`**: keeps every grid's `VoxelCells` (by entity), and
   each chunk's count of local edits. From `Changed<VoxelGrid>` (a file
   loaded or edited, a cell painted by `PaintGrids`: diff old and new cells; a new grid: every cell).
   For each changed cell:
   `Remove` to its old brush (if it had one) and `Create` to its new one
   (if painted); `NeighbourChanged` to each painted cell within reach of
   it (a cell is within reach if the change is within the reach of the
   neighbour's type, §4; one event per change it sees, in order). Out:
   those `VoxelEvent`s, and `BuildChunk` for each
   chunk whose count reached its generator's `rebuild_after` (counts
   reset). A grid despawned: everything it made goes (its children).
2. **`voxel brushes`** (the collector the owner proposed): takes every
   `VoxelEvent` (the keeper's, and any other sender's later: a tool, a
   game block), sorts them by type, and hands each type block its own (an
   output per type, by tag). A kind the palette names but the game doesn't
   have is warned once and makes nothing.
3. **A block per brush type** (the game's, e.g. `crate brush`; these and the
   chunk generators' are children of one block, `custom brushes`): reacts to
   its kind's events: a `Made` for a `Create` (empty: nothing), a `Made`
   or nothing for a `NeighbourChanged`; for a `Remove`, nothing to
   answer (it goes), but anything else. It's an ordinary game block: it
   may also write components, spawn entities of its own (debris that
   outlives the brush), send signals or mail.
4. **A block per chunk generator** (the game's): for each `BuildChunk` of
   its component, reading its component's settings, a `Made` keyed by
   the chunk.
5. **`brush spawner`**: takes every `Made` (merged from all of them); for
   each, despawns what that key made before and spawns the new
   entities under the grid (parents within the `Made` kept), each marked
   `BrushMade { grid, key, name }`; later, overrides applied. Spawns
   through `Spawn` and the stores: the entities appear at the end of the
   step.

The type and chunk blocks only describe: cleanup and bookkeeping live in
the spawner, once.

## 4. A game's voxel brush types and chunk generators

```rust
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    game.voxel_brush("crate", 0, || CrateBrush::new(cube, crate_material));   // name, reach, factory
    game.voxel_brush("wall", 0, || NothingLocal);                            // the chunk generator makes walls
    game.chunk_generator::<MazeChunks, _>(move || MazeChunksBlock::new(cube, solid));
    Ok(())
}
```

- **A factory, not a block**: the sim, the play and the editor each build
  their own blocks from it (the editor's helper hadn't run game blocks
  before; brushes are the game code it now runs, so what's painted shows).
- **A type's `reach`**: how far its brush looks at neighbours (0: only its
  cell; 1: the 26 around it). A brush hears `NeighbourChanged` for a
  change within its reach.
- **A simple type needn't be a block**: `game.voxel_brush_fn("goal", 0,
  |create| Made { .. })`, a plain function of the grid and cell, wrapped in
  a block that makes on `Create`, keeps on `NeighbourChanged`, and does
  nothing more on `Remove`.
- The palette's names are checked against the game's types when a scene
  loads (a warning names the unknown ones).

## 5. Where it runs

- **The game and Play**: `BrushBlocks` in `SimParallel`, so in the sim and
  the play alike. A grid in a scene the game loads makes its brushes the
  step it's there.
- **The editor**: `BrushBlocks` in `EditorParallel`, as a sim block that
  says it runs in the editor too (`Block::in_editor`; the game's blocks
  may say so as well). The grid's `palette` and `cells` are never
  edited as text: Properties doesn't show them (`set_tool_fields`); the
  painting tool writes them. Painting edits
  the scene's text, as the gizmo does; the text reloads, the keeper diffs
  the grid, and only what changed regenerates. ▶ makes the scene again
  from its text: the play's keeper sees new grids and makes everything.
- **Dumps**: they write made entities as entities, and the grid. Loading a
  dump would make them again: the spawner, seeing a grid whose made
  entities (`BrushMade`) are already there, keeps them instead of
  generating (so a dump keeps a pushed crate where it was). Until then,
  `VoxelGrid` is marked `set_generates`.

## 6. The maze, later (decision 12)

- The `Maze` rows become a `VoxelGrid` (one layer) with a palette: wall,
  curb, ledge, plateau, crate, elevator, goal, start.
- **`MazeChunks`** (the chunk generator): the floor under the grid's
  bounds, and the static cells merged into the largest boxes (today's
  `layout`), each a `MeshDraw` and a `Collider`; colours and heights as
  its settings.
- **Brush types**: crate (a kinematic box), elevator (a platform and its
  `Shuttle`), goal, start (the player, a capsule with its `Walker`); the
  static types make nothing locally.
- `BuildMaze` goes; the maze shows in the editor.

## 7. Editor tooling, later (decision 13)

- **Painting on faces**: a voxel tool in the scene editor's toolbar, a
  palette of the grid's types (the game's names), click a face to add a
  cell against it, click a cell to repaint it, a modifier to erase. The
  helper picks against the grid's cells (a ray through the sparse grid,
  not the renderer's IdPass: empty cells aren't drawn) and answers with
  the cell and face; the helper writes the grid's new `cells` string and
  the extension puts it into the text.
- **Made entities in the Scene panel**, under the grid, grouped by cell
  and by chunk, greyed; selecting one puts the gizmo on it; an edit writes
  or updates its override entity (§2).
- **As built (2026-12-22): picked in the viewport.** A click on what a
  brush made (and no override is) selects it: the outermost made entity
  under the file's (`pick`), named by `MadeRef { grid, cell | chunk +
  generator, name }`, said in `picked { made, components }` (its
  components as a file writes them). Properties shows them; the gizmo
  moves it (`moved { made }`). The first edit, in Properties or by the
  gizmo, writes an override under the grid (`sceneEdits.madeChange`, or the helper: a
  `BrushOverride` and a copy of the edited component, as it is) and
  selects that. Removing a brush's component is refused.
- **As built (2026-12-22): in the Scene panel too.** The editor's `made
  list` block says `made { entities }` whenever what brushes made in the
  file's grids changes (each a `MadeItem`: its `MadeRef` and the made
  entity of the same maker it's under; overrides left out, the file's
  own); the panel shows a group per cell (`cell 0, 0, 2`) or chunk
  (`chunk 0, 0, 0`, "made by Maze") under the grid, collapsed, their
  entities greyed and nested as made. Choosing one is `select { made }`,
  which the helper answers as a pick (`picked { made, components }`); a
  pick in the viewport reveals it in the panel. None of the file's
  commands (rename, delete, drag) apply to them.
- **As built (2026-12-22): the palette.** A brush type may have an icon,
  given at registration (`game.voxel_brush(..).icon(BrushIcon::image(
  "icons/maze.png").cell(0, 0, 4, 2))`: a texture asset by content path,
  or a fraction-sized `part` of it); `ready { voxel_icons }` says them,
  in order. The okami sidebar's **Brush Palette** view (`paletteView.js`, its
  logic in `palette.js`) shows the active scene editor's as tiles (a
  picture file as it is, any other asset as its built thumbnail; every
  type is shown, one without an icon as a plain paintbrush; the palette
  is the only place to pick a type, the toolbar has no dropdown); a click paints with one (`pick-kind`
  to the page: it turns to painting), the one painted highlighted. The
  user gives tiles number keys (a digit over a tile; the same digit or
  Backspace takes it away), kept per workspace; in the viewport 1–9 pick
  theirs. okami-demos' maze: `content/icons/maze.png`.
- **As built (2026-12-22): brush sets.** A brush type is put in sets at
  registration (`.set("maze")`, any number); a grid names the sets it's
  painted with (`BrushSets::sets`, `sets = ["maze"]` in the file; none: every
  brush). `ready { voxel_sets }` says the game's
  sets (name and types, in order). The paint block says the painted
  grid's sets as `paint_sets { sets }` when they change (the selected
  grid, the grid of what's selected, or the file's only one; not while
  the edited scene is placed again after an edit, when it has no root for
  a step or two: that said "every brush" and back, and the palette
  flickered at every stroke), and won't
  add or repaint with a type outside them (erasing is always allowed;
  no ghost is drawn). The Brush Palette shows that grid's sets, each
  under its name (names only when there's more than one group); a grid
  without sets shows every set and then the types in none. The viewport
  (`paint-allowed`) ignores number keys for types outside them and its
  badge says "(not in this grid's sets)". An editing aid only: the game's
  `paint` paints anything. okami-demos: `maze` (the maze's seven),
  `blocks` (the blocks level's block).
- **An override shows the brush's components too** (`made_components`):
  those its file doesn't write, dimmed; editing one copies it whole into
  the file first.

## 8. Steps

1. **The runtime** (the first slice, decision 14): `VoxelGrid` (its file
   form, `VoxelCells`), the messages (`VoxelEvent`s: create, remove,
   neighbour changed), `voxel keeper`, `voxel brushes`,
   `brush spawner`, `Game::voxel_brush`/`chunk_generator`, `BrushBlocks`
   in the sim's, the play's and the editor's Parallel phases. Tests: a
   test game's types and a chunk generator; a grid loads and makes its
   brushes; a removed brush reacts before what it made goes; a changed cell's
   neighbours within reach hear it and keep or remake; chunks
   rebuild after `rebuild_after` edits; painted at run time; a grid
   shown in the editor (`Session`).
2. The maze moved over (§6).
3. Overrides (§2, §7).
4. The painting tool (§7).
5. Brush types as graphs; other kinds of brushes.

§7 is built.

## As built (step 1)

Where the code differs from the plan above, and why:

- **Chunk generators are a function, not a block factory**:
  `game.chunk_generator::<C>(|settings: &C, chunk: &BuildChunk| …)`, run
  by the engine's `ChunkGeneratorBlock<C>`, which also counts the edits
  and decides what's due. A game needed nothing a block gives here, and
  a function can't get the bookkeeping wrong. Brush types stay blocks
  (`voxel_brush`) or functions (`voxel_brush_fn`).
- **`BuildChunk` and `MadeKey::Chunk` name the generator by its
  component's type name**, not a `TypeId`: readable, and usable later as
  an override's key in a file.
- **`ChunkSettings`**, a trait the generator's component implements
  (`fn policy(&self) -> ChunkPolicy`), rather than requiring a field.
- **Events carry the whole grid** (`voxels: VoxelGrid`, cheap to clone:
  `Arc`s) rather than separate `cells` and `palette`: a brush also needs
  the cell size.
- **No double making across ▶**: the keeper adopts a grid it hasn't seen
  whose made entities exist (§5's "keeps them instead of generating",
  done in the keeper, for the editor's and the play's shared world now,
  and for dumps later). Dumps still leave the grid out
  (`set_generates`), as §5 says.

## As built (step 2: the maze, in okami-demos)

- The scene's `maze` entity holds the `VoxelGrid` (one layer, chunks of
  32 × 4 × 32: the maze is one chunk) and the game's `Maze`, now the chunk
  generator's settings (heights, colours, crate mass, `rebuild_after`; its
  `rows` gone). The grid sits half a cell back so cells are centred on
  whole coordinates, as the text maze's were.
- `maze::build::chunk` makes a floor under each layer's painted cells and
  the static types (wall, curb, ledge, plateau, goal's plateau) merged
  into the largest boxes; `MazeBrush` (one block type, made per kind) the
  crate, elevator and goal, from the grid's `Maze`, and again when it
  changes. The static types are registered as brushes that make nothing,
  so the collector doesn't warn of them.
- **The player is not a `start` brush** (§6 listed one): the character
  stays the scene's own entities (its body, eyes and camera), which a
  brush would have to rebuild in code. A `start` type can come when a
  game needs several or spawned ones.
- Until the painting tool, `cargo run -p maze --example rows -- <file>`
  turns a maze drawn as text into the grid's TOML.
- **Run-time edits, played** (2026-12-22): okami-demos' `maze::dig::Dig`
  paints the grid by its players' signals: F digs out the wall, curb or ledge the
  character faces, G builds a wall in the empty cell it faces (not onto a
  body). With `rebuild_after = 1` the chunk generator builds the maze's
  merged boxes again straight after (within the few steps the test waits), colliders with them; the maze's
  `tests/dig.rs` plays the scene in the editor's `Session` and checks
  the grid and the solid boxes after each key.

## As built (step 3: overrides)

- **`BrushOverride { cell | chunk + generator, name }`** (okami-sim,
  registered): an entity of the file, a child of the grid's entity, that
  is the entity its brush names `name`. The spawner uses it in place of a
  new one and gives it the brush's components **except those of a type it
  has that the spawner didn't give it** (the file's: they win); its
  parent stays the file's. `BrushMade::written` records which types are
  the spawner's, on the entity, so the editor and Play (one world) agree.
  Needs okami-ecs' `World::has_component(entity, TypeId)` and
  `QueryView::world()` (the start-of-step world, read-only).
- Made again (a neighbour, settings): the override entity stays, its
  brush components written again. Erased at run time: it goes with its
  cell. **One that comes or goes later** (the editor's first drag, its undo) has
  its cell's brush or chunk made again: the keeper sees `Changed<BrushOverride>`
  and sends a `Create` (chunks: `GridChanges::again`, whatever `rebuild_after`),
  unless it has its `BrushMade` already.
  An override naming something its brush doesn't make is warned of once.
- **Made `Transform`s are written typed** (`Out<Store<Transform>>`), not
  through the `DynamicStore`: `propagate transforms` takes only typed
  writes, so an override entity (which exists already, so database store
  doesn't place it as new) had its world transform a step late, and the
  blocks level made its tiles in the wrong place. Tested.
- okami-demos' blocks level is a grid (`block` brush type, reach 1: made
  again when a neighbour changes). Each block is an entity and so is each
  of its open faces, a `Tile` holding its own paint and goal (owner: "a
  separate entity per face is the best. That entity will be responsible
  for its color"); the painted faces and goals are overrides of tiles
  (`cell`, the face's name).
- Owner (2026-12-22), on paint and goals as brushes of their own beside a
  face: "the best way to implement this is to just allow the user to
  select the entity of the face they care about and edit its properties"
  (overrides, written by the editor: step 4).

## As built (step 4: the painting tool)

- **The toolbar's brush (B)**: a fourth mode beside move, rotate and scale
  (`GizmoMode::Paint`: no gizmo; since csg.md §9 step 1, brush mode: a
  toggle, `brush { on }`, painting only a selected grid), shown only when the game registered
  brush types (`ready { voxel_kinds }`: `BrushTypes::kinds`, carried by
  the play's `AwaitPlay::voxel_kinds` as its editor blocks are). While
  painting, the toolbar shows a replace toggle; the kind is picked in the
  Brush Palette (`paint { kind, replace }`).
- **Clicks**: the view leaves left presses to `paint` instead of
  picking (see Strokes below). `paint` casts the pointer's ray through the grid in its own space
  (`VoxelGrid::raycast`: a 3D DDA through the sparse cells, Amanatides
  & Woo, the face entered) and adds a cell against the face hit, or on
  the grid's floor (layer 0, `floor_cell`) when the ray meets no cell;
  `replace` repaints the cell hit; Ctrl/Cmd-click erases it.
- **The preview** (owner: "it is very difficult to tell where I am
  placing things"): the cell a click would change is a see-through ghost
  (cyan: add, amber: repaint, red: erase), solid enough in the scene and
  faint through what hides it, outlined on top; the face it grows from
  (or the face hit) filled; its layer's grid round it, fading out over 4
  cells; and, off layer 0, a line to the floor with its footprint there.
  The editor test saves it with `OKAMI_SAVE_PAINT=<file.png>`.
- **Strokes** (owner: "can we do brush drag?"): in paint mode a left drag
  paints instead of turning the view (the view leaves left presses to
  `paint`; the right button still turns it, Shift or the middle one
  pans). A stroke stays on the plane it began on: the face hit's
  (adding: the new layer against it; repainting or erasing: the hit
  cells' own) or the floor's, so it paints a row along the floor or a
  layer on a wall and never climbs what it has just painted. Every cell
  between two pointer positions is done (no gaps on a fast drag); it adds
  only where empty, repaints or erases only where painted. The grid is
  written in the world as it goes; `voxels_painted` is said once, when
  it's let go: one edit, one undo, a stroke. A click is a stroke of one
  cell. While dragging, the preview is the plane's cell under the
  pointer.
- **Rectangles** (owner: "paint a rectangle and not just individual
  voxels"): the toolbar's rectangle toggle (`paint { shape: rect }`;
  `free` by default). A drag then paints the rectangle from the cell it
  began on to the one under the pointer, on the same plane a freehand
  stroke keeps to (a floor area, a slab on a wall), painted again over
  the grid as it was before the drag as the corner moves (so shrinking
  it gives cells back), at most 256 cells a side. Add, replace and erase
  alike; drawn as a see-through slab, outlined; one edit when let go.
  **Boxes** (owner: "how do I size the rectangle in the third
  dimension"): Shift held during the drag (Shift only pans the view at
  the press) raises the rectangle across its plane into a box: its
  height is where the pointer's ray meets the upright plane through the
  rectangle's far corner that holds the plane's axis and faces the
  camera, in cells from the rectangle's layer (either way); let go of
  Shift and the drag resizes the base again, the height kept.
- **Starting on nothing**: erase and replace may begin where the ray
  meets no painted cell; the stroke starts at the floor's cell there (a
  rectangle erasing everything inside it, begun beside it).
- **Which grid**: the selected one, or the one holding what's selected
  (a made entity, an override), else the file's only grid.
- **Written**: the grid is set in the editor's world at once (its brushes
  make what it now holds, before the text comes back), and said as
  `voxels_painted { grid, palette, cells }` (the palette an inline table's
  text, the cells the base64 string); the helper writes both into the
  grid's `VoxelGrid` in the scene, one edit per click,
  undone a click at a time. A kind the palette doesn't have gets its next
  number (`VoxelGrid::id_for`).
- **What a stroke leaves behind is cleared in the same edit**: overrides
  of a cell it erased or repainted (they would name what no brush makes:
  in the editor, made again from the text, an override with no brush is a
  bare entity of its own components) are listed in `voxels_painted`'s
  `gone` (their file indices) and deleted by the extension with the
  cells; a type whose last cell it erased or repainted leaves the
  palette (`BrushSet::remove`; types no cell used before the stroke are
  left alone). One undo brings all back. A chunk generator's overrides
  stay: a chunk outlives its cells.
- Tests: the raycast and palette in okami-sim; in the editor test
  (`painting`), a click on an empty grid's floor, one against the face
  it made, Ctrl-click erasing, replace with a new kind; `setVoxels` in
  the extension's tests. Not checked by a test: the outline under the
  pointer, and the toolbar in VS Code.

## 9. Answered (owner, 2026-12-22)

> 1) Can we just have a binary string for the contents of the grid, we
> will not need to edit it by hand. 2) Actually let us make it so that the
> voxel grid specifies the chunk size and that it allocates a sparse map
> of chunks so that a user can keep on painting forever in theory and
> doesn't need to worry about boundaries. 3) Set by the grid. 4) Yes.

1. **The cells are a binary string** (§2: run-length encoded chunks,
   base64).
2. **The grid sets the chunk size** and keeps a sparse map of chunks,
   unbounded; generators use the grid's chunks (decision 15).
3. **Cell size per axis, set by the grid** (decision 16).
4. **Erasing a cell despawns what it made**, in use or not (decision 17),
   after it and its neighbours had the chance to react ("the brush and its
   neighbors should also get the opportunity to react when this happens":
   decision 9).

Nothing open for step 1.
