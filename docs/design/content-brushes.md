# Design: brushes made in content

**Status:** decided (2026-12-22), built (§7): steps 1–5. Builds on
[brushes.md](brushes.md) (the brush runtime, palettes, sets),
[2d.md](2d.md) (pixel grids) and
[scene-generators.md](scene-generators.md) (generator files, their
outputs).

## Owner's brief (2026-12-22)

> Now I want to focus on making brushes in content. They can be made with
> the graph editor and the output will be a toml file that has a list of
> brushes in it. These brushes might contain properties that can be
> forwarded to the brush function that the brush specifies. First, I want
> us to create a tileset node that allows you to chop a texture into tiles
> with properties like number of width and height images. Then we should
> be able to edit specific tiles with brush data or different brush types.
> So walls and ground can be a "collider" type brush, and coin will be a
> "pickup" brush, etc.

## Decisions (owner, 2026-12-22)

CB1. **Brush types are the game's Rust, with typed properties.** A game
     registers a type by name with a properties struct read from the
     brush's TOML (`game.pixel_brush_type::<Pickup>("pickup", ..)`). The
     engine gives a few general types any game can use (`sprite`,
     `collider`).
CB2. **Tiles are edited in a tile grid in the Properties view**: selecting
     a `tileset` node in the inspector shows its texture cut into tiles;
     click one, pick its type, fill in its name and properties. A tile left
     blank is no brush.
CB3. **A `brushes` output is a brush set**, named by path as any output
     (`platformer.gen.toml#tiles.brushes`). A grid's `sets` names such
     outputs; its palette names brushes in them by name (`coin`). Brushes
     registered in Rust (`pixel_brush_fn`, `voxel_brush`) keep working.
CB4. **2D first**: pixel grids, the platformer moved into content. Voxel
     grids keep their Rust brushes until a later step.

## 1. Words

- **Brush type**: what a brush does, in Rust: given its properties, its
  tile and the cell's event, the entities it makes. `collider`, `pickup`.
- **Brush**: a named use of a type in content: its type, its properties,
  its tile. `coin` is a `pickup` with `value = 1` showing tile 3.
- **Tileset**: a texture cut into `columns` × `rows` tiles, numbered from
  the top left, row by row.
- **Brush set**: the brushes a `brushes` output makes: the set a grid
  names and the palette shows.

## 2. The file

```toml
# content/platformer.gen.toml
[generators.tiles.parameters]
image = { type = "texture", default = "icons/platformer.png" }

[generators.tiles.nodes.sheet]
op = "tileset"
texture = "image"            # a texture: a parameter, a picture, an output
columns = 4
rows = 2

[generators.tiles.nodes.sheet.tiles]   # by tile number; blank tiles left out
0 = { name = "ground", type = "surface" }
1 = { name = "dirt", type = "collider", variant_of = "ground", above = "filled" }   # a brush and a variant
8 = { variant_of = "ground", above = "empty", left = "empty" }   # a variant only: ground's corner
3 = { name = "coin", type = "pickup", value = 1 }   # the rest: the type's properties
4 = { name = "spike", type = "hazard" }

[generators.tiles.outputs.brushes]
kind = "brushes"
tiles = "sheet"              # the tileset node
material = "#tile.material"  # what draws a tile (a sprite material reading the same texture)
```

- A tile's `name` is the brush's name (unique in the set), `type` its
  brush type; every other key is a property, given to the type as TOML.
- `material` is any material output (this file's `#gen.out`, or another
  file's); the tile's place in the texture reaches it as the sprite's
  `uv_rect`.
- The `tileset` node is a node like any: shown in the inspector's graph,
  wired to the output's `tiles`. Only a `brushes` output can use it, and
  a `brushes` output's graph is only its tileset.

The scene names the set:

```toml
[entity.PixelGrid]
sets = ["platformer.gen.toml#tiles.brushes"]
palette = { 1 = "ground", 2 = "dirt", 4 = "coin" }
```

**Variants.** A tile with `variant_of = "<brush>"` is another look of
that brush, shown when its surroundings hold: any of the eight
neighbours `above_left`, `above`, `above_right`, `left`, `right`,
`below_left`, `below`, `below_right` given as `"empty"` or `"filled"`
(`"any"`, or left out: either). A variant tile without `name` and `type`
is only a variant (not a brush, not in the palette); with them it's both
(dirt: a brush, and ground covered). Built onto its brush in the set's
file (`[[brush.variant]]`: tile, `uv_rect`, `when`); a `variant_of`
naming no brush is a build error. Only `surface` reads them so far.

## 3. Building

A `brushes` output builds into one shared file, `@brushes/<key>.toml`
(keyed by its bytes, as meshes are), listing its brushes:

```toml
material = "#tile.material"
texture = "icons/platformer.png"
columns = 4
rows = 2

[[brush]]
name = "coin"
type = "pickup"
tile = 3
uv_rect = [0.751953, 0.001953, 0.998047, 0.498047]   # half a texel in, when the texture's size is known
properties = { value = 1 }
```

The redirect names it by part, so `platformer.gen.toml#tiles.brushes`
loads as a **`BrushSet`** asset (okami-asset): its brushes, the material
loaded (a `#` name resolved in the generator file that made it), the
texture's name (for icons).

## 4. The runtime (okami-sim)

- **Brush types**: `Game::pixel_brush_type::<P>(name, make)`, where `P:
  Deserialize + Default` is the type's properties and `make(&P, &Tile,
  &PixelEvent) -> Vec<MadeEntity>`. A `Tile` has its material, its
  `uv_rect`, its number, and `sprite(event)`: a sprite of the cell's size
  at its centre showing the tile. The engine registers `sprite` (the tile),
  `collider` (the tile and a `Collider2D` box the size of the cell) and
  `surface` (owner, 2026-12-22: "ground should be a special type that is
  dirt unless there is no brush above it", then "give surface the ability
  to have corner tiles ... each tile associated with a surface a specific
  set of surroundings that determines when it appears"): a collider
  showing one of its brush's **variants** (§2) by its eight neighbours.
  A neighbour is *filled* when a solid brush (type `collider` or
  `surface`) of the same set is painted there: coins, spikes and flags
  leave ground its grass. Of the variants whose surroundings all hold,
  the one naming the most neighbours is shown (a tie: the lower tile);
  none: its own tile. Made again when a neighbour becomes solid or stops
  being one.
- **Neighbours**: a content brush's kind is its name in a set, unknown
  until the set loads, so the keeper gives every kind no Rust type has the
  reach of its dimension's farthest-reaching content type (`surface`: 1;
  a game's `pixel_brush_type`: 0). Its `NeighbourChanged` events reach
  `ContentBrushes`, which asks the type; a type made by
  `pixel_brush_type` answers `None` (keep what it made), `surface` makes
  itself again only for the cell above.
- **`ContentBrushes<D>`**, a block per dimension: the collector
  (`GridBrushes`) hands it every event whose kind no Rust brush has. It
  loads the brush sets the event's grid names (a `Resource<BrushSet>`
  each, kept while a grid names it), finds the brush named by the kind,
  and calls its type with the brush's properties (read once per brush, as
  `P`) and tile. An event whose grid's sets haven't loaded yet waits (kept
  in order, never dropped); a kind no set has is warned of once, as an
  unknown kind is now.
- Events, overrides, chunk generators and `SetPixels` are unchanged: a
  content brush is a kind like any other.

## 5. The editor

- **The palette**: the helper says what the grids' content sets hold
  (`brush_sets`: per set, its brushes' names, types and tiles), once
  they've loaded. The palette shows them grouped by set, as Rust sets
  are; a brush's icon is its tile (`BrushIcon` with the set's texture and
  the tile's cell).
- **The inspector**: a `tileset` node draws its texture cut into its
  grid. Selected, the Properties view shows the tile grid (CB2): a tile's
  name, type (from the game's registered brush types) and properties (the
  type's fields, from `P`'s defaults), written into the node's `tiles`
  table (`toml_edit`, the rest of the file kept), one edit per change.
  The inspector's first edit that isn't a layout or a comment.
  Built: the inspector's `block` message carries the selected `tileset`
  node (`okami-webview`'s `tileset::TilesetModel`: its picture, from a
  texture parameter's default or a path; columns, rows; its tiles from
  the file's text); the extension adds the game's types, asked once per
  project of its app (`OKAMI_DESCRIBE=brush_types`: the content and sim
  modules configured, the game registering them; each type's properties
  its `P::default()`, so `P` is `Serialize` too), forgotten when a `.rs`
  file is saved. Properties draws the picture cut into tiles (blank ones
  dimmed) in place of the live preview; a click opens the tile's form:
  its type (the game's, then any others the file uses; none: blank), name
  (unique; a new brush `tile<N>`), and the type's properties (numbers,
  booleans, strings, colours; each its default until set, ↺ back to it;
  a type change keeps only what the new type has). Each change is a
  `tile_edit`, written by the inspector into the node's `tiles` table
  (`tileset::with_tile`; tiles in number order), with its undo. The
  graph's node itself isn't drawn as its tiles yet.

## 6. Open

- Voxel brushes from content (a tile per face, or a mesh): after CB4.
- A tileset's `margin` and `spacing` (pixels between tiles).
- Several brushes on one tile (e.g. a coin over two backgrounds).

## 7. Steps

1. **okami-asset**: the `tileset` op, the `brushes` output, its build into
   `@brushes/`, the `BrushSet` asset and its loader. Tests.
2. **okami-sim**: brush types (`pixel_brush_type`), `sprite` and
   `collider`, `ContentBrushes`, grids' sets naming outputs. Tests.
3. **Editor and palette**: `brush_sets`, content brushes painted, their
   tiles as icons.
4. **Inspector**: the tileset node drawn; the tile grid in Properties,
   editing the file.
5. **okami-demos**: the platformer's tiles as content brushes. Built:
   `platformer.gen.toml`'s `tiles` generator; ground, dirt and brick the
   engine's `collider` (a box per cell: the runner doesn't snag on their
   seams, `tests/play.rs`), the coin, spike and flag the game's `pickup`
   (`value`), `hazard` and `goal`; its chunk generator gone. The editor
   needed a `BrushSet` port in its `LoadContext` (`okami-editor`'s
   `module.rs`), beside the other kinds'.
