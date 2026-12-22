# Design: brushes (generated scenes), starting with voxel brushes

Status: **draft** (2026-12-22), for the owner's review. Nothing built. §9 lists
what's still open.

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
   brush type through **a palette in the grid** (`1 = "wall"`); types are
   registered by name. 0 is empty.
4. **One brush per painted cell** ("local"), created with the whole grid
   and its cell's coordinate, and generating itself from them.
5. **Chunk generation beside it.** A grid's entity may carry a **chunk
   generator**, a component of its own (with its own settings, in
   Properties), which runs over a chunk of cells at a time (geometry that
   needs the whole chunk: merged boxes, meshes). **The generator's
   component sets the chunk size and how many local edits a dirty chunk
   waits for** before it's rebuilt. For the maze: one chunk, rebuilt after
   every edit.
6. **The grid is in the scene file**, a component on an entity.
7. **What's made can be edited**, the edit kept as an override: a local
   brush's by (cell, the brush's own name for the entity); a chunk
   generator's by (chunk, the generator's name for it).
8. **Brush types hand over descriptions**: a list of entities to make, each
   named by the brush. One shared block spawns them, keeps track of what
   made what, replaces it on regenerating, and applies overrides.
9. **A changed cell regenerates its brush and its neighbours'** within a
   reach each type declares; everything else stays as it is (a crate the
   game pushed stays pushed).
10. **Grids change at run time too**: the game sends `SetVoxels` messages,
    applied between steps as collision deltas are; what they touch
    regenerates in the game as in the editor.
11. **Made entities may be prefabs** (a scattered tree as a `Prefab`), and
    expand as nested prefabs do.
12. **The maze**: its chunk generator makes the static level (walls,
    curbs, ledges and the plateau merged into boxes, the floor); local
    brushes make the things (crate, elevator, goal, the player's start).
13. **In the editor** made entities sit under the grid, shown in the Scene
    panel (greyed, edited ones marked), editable through overrides; cells
    are painted **on faces**, like voxel editors.
14. **The first slice is the runtime and its blocks** (§8): no painting
    tool, no overrides, the maze not moved over yet.

## 1. The pieces

```text
 file / editor text ──▶ VoxelGrid (component)        game blocks ──SetVoxels──┐
                              │ Changed<VoxelGrid>                              │
                              ▼                                                 ▼
                     ┌──────────────────── voxel keeper ─────────────────────────┐
                     │ each grid's cells; diffs; dirty cells (+ reach); chunk counts │
                     └──────┬───────────────────────────────────┬───────────────┘
                 CreateVoxelBrush (per dirty cell)        BuildChunk (per due chunk)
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
cell = 1.0                        # a cell's size
palette = { 1 = "wall", 2 = "curb", 3 = "crate", 4 = "goal", 5 = "start" }
# Rows along x, one per (y, z) that has cells: where it starts, then runs
# of "id*count" (or one id); 0 is empty. Compact for levels painted in runs.
rows = [
  { y = 0, z = 0, x = 0, cells = "1*17" },
  { y = 0, z = 1, x = 0, cells = "1,0*5,1,0*5,1,0,0,4,1" },
]
[entity.MazeChunks]               # the chunk generator: a component of the game's
chunk = []                        # its size in cells; empty: the whole grid is one chunk
rebuild_after = 1                 # local edits a dirty chunk waits for
wall_height = 1.4                 # its own settings, as any component
```

- **`VoxelGrid`** is okami's (registered by okami-sim): `cell`, `palette`,
  `rows`. It reads into a sparse grid (chunks of 16³ in memory, so a grid
  may grow in any direction as it's painted, negative coordinates too).
- **Chunk generators' components are the game's**, registered like any
  component, plus registered as chunk generators (§4). Every chunk
  generator component has `chunk` and `rebuild_after` (a shared struct it
  flattens in, `ChunkPolicy`), and whatever settings it wants.
- **Brush types have no file presence** beyond their palette name: a type
  is the game's code.
- **Overrides** (not in the first slice) would be entities of the file
  under the grid with a `BrushOverride { key }` (`cell = [3, 0, 4]`,
  `name = "box"`, or `chunk`, `name`), whose components replace the made
  entity's. The made entity is then that entity, so the Scene panel shows
  it as an entity of the file.

## 3. Messages and blocks

**Plain data** (okami-sim `voxel` module):

- `VoxelCells`: the sparse grid of `u32`s, shared as an `Arc` snapshot (a
  brush reads the whole grid without copying it).
- `CreateVoxelBrush { grid: Entity, cell: IVec3, kind: Arc<str>, cells:
  Arc<VoxelCells>, palette: Arc<Palette> }`: make the brush at `cell`
  (`kind`: its type's name; the cell may now be empty, `kind` `""`, which
  removes what it made).
- `BuildChunk { grid, generator: TypeId, chunk: ChunkBounds, cells,
  palette }`.
- `Made { grid: Entity, key: MadeKey, entities: Vec<MadeEntity> }`, the
  description: `MadeKey::Cell(IVec3)` or `MadeKey::Chunk { generator,
  chunk: IVec3 }`; `MadeEntity { name, parent: Option<String> (another of
  the same `Made`), components: Vec<Box<dyn DynamicValue>> }` (any
  component, typed; a `Prefab` among them is expanded as usual). Positions
  are relative to the grid's entity: the brush works in grid space
  (`cell × size`).
- `SetVoxels { grid: Entity, cells: Vec<(IVec3, u32)> }` (by palette
  number; a run-time edit).

**Blocks** (Parallel; linked by tags; a composite `VoxelBlocks` added to
the sim's, the play's and the editor's Parallel phase):

1. **`voxel keeper`**: keeps every grid's `VoxelCells` (by entity), and
   each chunk's count of local edits. From `Changed<VoxelGrid>` (a file
   loaded or edited: diff old and new cells; a new grid: every cell) and
   `SetVoxels` mail (applied in order, nothing lost; written back into the
   `VoxelGrid` component too, so a dump keeps it). Dirty cells: each
   changed cell, and every cell within its old and new types' `reach`
   (§4). Out: `CreateVoxelBrush` for each, and `BuildChunk` for each
   chunk whose count reached its generator's `rebuild_after` (counts
   reset). A grid despawned: everything it made goes (its children).
2. **`voxel brushes`** (the collector the owner proposed): takes every
   `CreateVoxelBrush` (the keeper's, and any other sender's later: a tool,
   a game block), sorts them by type, and hands each type block its own
   (an output per type, by tag). A kind the palette names but the game
   doesn't have is warned once and makes nothing.
3. **A block per brush type** (the game's, e.g. `crate brush`): for each
   `CreateVoxelBrush` of its kind, a `Made` (empty: nothing).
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
  cell). The keeper regenerates the cells within the larger of a changed
  cell's old and new types' reach.
- **A simple type needn't be a block**: `game.voxel_brush_fn("goal", 0,
  |create| Made { .. })`, a plain function, wrapped in a block for it.
- The palette's names are checked against the game's types when a scene
  loads (a warning names the unknown ones).

## 5. Where it runs

- **The game and Play**: `VoxelBlocks` in `SimParallel`, so in the sim and
  the play alike. A grid in a scene the game loads makes its brushes the
  step it's there.
- **The editor**: `VoxelBlocks` in `EditorParallel`. Painting (later) edits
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
  the cell and face; the extension edits the `rows` text.
- **Made entities in the Scene panel**, under the grid, grouped by cell
  and by chunk, greyed; selecting one puts the gizmo on it; an edit writes
  or updates its override entity (§2).

## 8. Steps

1. **The runtime** (the first slice, decision 14): `VoxelGrid` (its file
   form, `VoxelCells`), the messages, `voxel keeper`, `voxel brushes`,
   `brush spawner`, `Game::voxel_brush`/`chunk_generator`, `VoxelBlocks`
   in the sim's, the play's and the editor's Parallel phases. Tests: a
   test game's types and a chunk generator; a grid loads and makes its
   brushes; a changed cell regenerates itself and its reach only; chunks
   rebuild after `rebuild_after` edits; `SetVoxels` at run time; a grid
   shown in the editor (`Session`).
2. The maze moved over (§6).
3. Overrides (§2, §7).
4. The painting tool (§7).
5. Brush types as graphs; other kinds of brushes.

## 9. Still open

1. **The cells' text form** (§2's `rows` of `"id*count"` runs): fine for
   maze-sized grids; a big grid may want a binary file later (decided: in
   the scene file for now).
2. **Chunk size in memory** (16³) versus a generator's `chunk`: a
   generator's chunks are whole numbers of memory chunks, or any size?
3. **Grid space**: uniform cells (`cell = 1.0`) only, or a size per axis?
4. **Removing a cell's brush at run time** while the game holds what it
   made (a crate being pushed): the spawner despawns it. Fine?
