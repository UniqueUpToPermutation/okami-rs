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
CB3. **An output wired to a `brush_set` is a brush set** (until
     2026-12-30, `kind = "brushes"`), named by path as any output
     (`platformer/tiles.brushes.toml`). A grid's `BrushSets` names such
     outputs in `sets`; its palette names brushes in them by name (`coin`). Brushes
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
- **Brush set**: the brushes a `brush_set` node makes: the set a grid
  names and the palette shows.

## 2. The file

```toml
# content/platformer/tiles.brushes.toml
[generators.tiles.parameters]
image = { type = "texture", default = "icons/platformer.png" }

[generators.tiles.nodes.sheet]
op = "tileset"
texture = "image"            # a texture: a parameter, a picture, an output
columns = 4
rows = 2

[generators.tiles.nodes.sheet.tiles]   # by tile number; blank tiles left out
0 = { name = "ground", type = "collider", look = "subtiles", joins = ["dirt"] }   # tiles 0, 1, 4, 5, 8, 9
2 = { name = "dirt", type = "collider" }
13 = { name = "sign", type = "sprite" }
14 = { variant_of = "sign", below = "empty" }   # a variant only: the sign, floating
3 = { name = "coin", type = "pickup", value = 1 }   # the rest: the type's properties
4 = { name = "spike", type = "hazard" }

[generators.tiles.nodes.set]
op = "brush_set"
tiles = "sheet"              # the tileset node
material = "#tile.material"  # what draws a tile (a sprite material reading the same texture)

[generators.tiles.outputs]
brushes = "set"
```

- A tile's `name` is the brush's name (unique in the set), `type` its
  brush type; every other key is a property, given to the type as TOML.
- `material` is any material output (this file's `#gen.out`, or another
  file's); the tile's place in the texture reaches it as the sprite's
  `uv_rect`.
- The `tileset` node is a node like any: shown in the inspector's graph,
  wired to a `brush_set` node's `tiles`; the output is that node. A brush
  set's graph is only those two.

The scene names the set:

```toml
[entity.PixelGrid]
[entity.BrushSets]
sets = ["platformer/tiles.brushes.toml"]
palette = { 1 = "ground", 2 = "dirt", 4 = "coin" }
```

**Looks.** A brush is a single tile (`look = "single"`, the default) or
subtiles (`look = "subtiles"`); `joins = ["dirt", "brick"]` names the
other brushes whose cells count as its own when its look depends on its
neighbours.

- **Variants** of a single tile: a tile with `variant_of = "<brush>"` is
  another look of that brush, shown when its surroundings hold: any of
  the eight neighbours `above_left`, `above`, `above_right`, `left`,
  `right`, `below_left`, `below`, `below_right` given as `"empty"` or
  `"filled"` (`"any"`, or left out: either). A variant tile without
  `name` and `type` is only a variant (not a brush, not in the palette);
  with them it's both. Built onto its brush (`[[brush.variant]]`: tile,
  `uv_rect`, `when`); a `variant_of` naming no brush, or a subtile one, is
  a build error.
- **Subtiles**: the brush's tile anchors a block 2 tiles wide and 3
  high, the usual layout of such tilesets:

  ```
  ┌──────┬──────┐
  │ icon │inner │   the brush's own tile, and its four inner corners
  ├──────┼──────┤
  │ island 2 × 2│   outer corners, edges and middle, as a little island
  │             │   would show them
  └──────┴──────┘
  ```

  Each quarter of a cell takes one of five pieces by its horizontal
  neighbour, its vertical neighbour and the corner between: neither
  joined, the island's corner; only the horizontal, its top or bottom
  edge; only the vertical, its left or right side; both and the corner,
  its middle; both without the corner, the inner corner. The block's
  other five tiles stay blank in the table (a build error otherwise),
  and it must fit in the sheet. Built as each quarter's five rectangles
  (`subtiles`, 20 of them).

## 3. Building

A brush set output builds into one shared file, `@brushes/<key>.toml`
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

The redirect names it, so `platformer/tiles.brushes.toml`
loads as a **`BrushLibrary`** asset (okami-asset): its brushes, the material
loaded (a `#` name resolved in the generator file that made it), the
texture's name (for icons).

## 4. The runtime (okami-sim)

- **Brush types**: `Game::pixel_brush_type::<P>(name, make)`, where `P:
  Deserialize + Default` is the type's properties and `make(&P, &Tile,
  &PixelEvent) -> Vec<MadeEntity>`. A `Tile` has its material, its
  number, its **look** in this cell (`TileLook`: one part of the texture,
  or four quarters), chosen for it, and `sprite(event)` (a `Drawn`): the
  cell's entity `tile` at its centre, showing the look (a sprite of the
  cell's size, or four quarter sprites under it); `.with(component)`
  gives that entity the type's components. The engine registers `sprite`
  (the tile) and `collider` (the tile and a `Collider2D` box the size of
  the cell).
- **Looks** (owner, 2026-12-22: "we should have sub-tile brushes and
  single tile brushes, the single tile brush should support both just
  static tiles but also variants"; it replaced a `surface` type that
  showed variants by solid neighbours): the look is the brush's, its type
  only says what's made. A neighbour is **joined** when it holds the same
  brush or one the brush `joins`. A single tile shows its variant (§2)
  whose surroundings all hold, the one naming the most neighbours (a tie:
  the lower tile), else its own tile. Subtiles: each quarter by its two
  sides and the corner between them (`Piece::of`).
- **Neighbours**: a content brush's kind is its name in a set, unknown
  until the set loads, and any may look at its neighbours, so on a pixel
  grid the keeper gives every kind no Rust type has a reach of 1.
  `ContentBrushes` makes a brush again on a `NeighbourChanged` only if its
  look depends on its neighbours (variants, subtiles) and the change is
  one of its eight neighbours joining it or no longer joining it.
- **`ContentBrushes<D>`**, a block per dimension: the collector
  (`GridBrushes`) hands it every event whose kind no Rust brush has. It
  loads the brush sets the event's grid names (a `Resource<BrushLibrary>`
  each, kept while a grid names it), finds the brush named by the kind,
  and calls its type with the brush's properties (read once per brush, as
  `P`) and tile. An event whose grid's sets haven't loaded yet waits (kept
  in order, never dropped); a kind no set has is warned of once, as an
  unknown kind is now.
- Events, overrides, chunk generators and painting at run time are unchanged: a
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
   `@brushes/`, the `BrushLibrary` asset and its loader. Tests.
2. **okami-sim**: brush types (`pixel_brush_type`), `sprite` and
   `collider`, `ContentBrushes`, grids' sets naming outputs. Tests.
3. **Editor and palette**: `brush_sets`, content brushes painted, their
   tiles as icons.
4. **Inspector**: the tileset node drawn; the tile grid in Properties,
   editing the file.
5. **okami-demos**: the platformer's tiles as content brushes. Built:
   `platformer/tiles.brushes.toml`; ground, dirt and brick the
   engine's `collider` (a box per cell: the runner doesn't snag on their
   seams, `tests/play.rs`), the coin, spike and flag the game's `pickup`
   (`value`), `hazard` and `goal`; its chunk generator gone. The editor
   needed a `BrushLibrary` port in its `LoadContext` (`okami-editor`'s
   `module.rs`), beside the other kinds'.
