# Terrain brushes: sculpting, painting, foliage

Draft, 2027-01-01; built (§8): heights, sculpting, painting, ground cover, trees and boulders. Step 4 of [terrain](terrain.md), on the brush model of
[data-and-brushes](data-and-brushes.md). What's still the owner's to decide: §9.

## Owner's brief (2027-01-01)

- A new data type for brushes, **`TextureCollection`**. Its textures can be marked with metadata (that one is a heightmap, say), and
  be on the GPU, on the CPU, or both, by circumstance (both in the editor).
- A new type of brush, the **terrain brush**: it takes a `TextureCollection` and turns it into something else. It can be run again for
  a small section only. For a terrain, running it again means sending the right edits to the GPU.
- The sub-materials of a terrain's material are brushes to paint with, one each. Up to **four materials on any section**.
- Sculpting is done on the GPU by compute shaders, and read back.
- Foliage: a texture too, or something better?

## 1. How it fits the model

| | Grids, faces | Terrain |
|---|---|---|
| Data component | `VoxelGrid`, `FaceTopology` | `TextureCollection` |
| Item | a cell, a face | a **section**: 32 × 32 cells of ground, a patch of the finest level |
| Brush numbers | one an item (`brush`) | up to **four** an item, and how much of each at every sample |
| What numbers mean | `BrushSets` on the entity | a list on the texture (§5) |
| Set brushes | `wall`, `lamp`, `material` | the material's **layers**: `grass`, `rock`, ... |
| Global brushes | chunk generators, the CSG collider | the **terrain brush** |
| A change runs again | changed items and their `reach` | the same: sections changed, and those beside them (slopes look a sample across) |

So `TextureCollection` is one more `Data`, kept by the same keeper, and keys, `Keep` and overrides are as they are.

Words: a **brush** is what it is in okami, something that makes things from data. The round thing dragged over the ground is a **tool**
(raise, smooth, paint) with a **tip** (size, strength, softness).

## 2. `TextureCollection`

```toml
[entity.TextureCollection]
textures.height  = { file = "terrain/hills.heightmap.png", use = "height" }
textures.weights = { file = "terrain/hills.weights.ktx2",   use = "weights", layers = ["grass", "rock"] }
textures.plants  = { file = "terrain/hills.plants.png",    use = "density", ... }   # step 4

[entity.Terrain]                 # the terrain brush's settings; `heightmap` is gone from it
material = "#ground.material"
size = [512.0, 512.0]
height = 90.0
```

- **`use` is one word, not flags** (`is_heightmap`, ...): a texture is never both a height and a weight, and the word settles everything that
  depends on it: its format, which tools work on it, how its smaller levels are made (heights picked, weights averaged), whether it has slopes.
  Values: `height`, `weights`, `density`, `data` (anything else: a game's own).
- **It stays plain data**: names, `use`s and `Resource`s, as scene components must be. No GPU handle is in it.
- **In memory a texture is tiles**, an `Arc` a section (okami-geometry `Heights`). A change copies one section (2 KB of heights), not the map; a snapshot shares
  all of them; what changed is found by comparing pointers (`Heights::changed`). `HeightField` and `HeightTree` read the same tiles.
- **Changed from Rust** with `TextureCollection::edit_heights(from, to, |at, was| now)`: the collider and the picture follow. The change is in the
  world only: a dump, or who else is playing (O6), has the file's heights.
- **Files are pictures**, which other programs can open, and a map shared by two scenes stays one file.

### Where a texture is

Not written in the file: it follows from **who asks**.

| | Game | Editor |
|---|---|---|
| Height | both: drawn, stood on | both |
| Weights | GPU; the CPU too if something asks (footsteps) | both |
| Density | GPU | both |

One side has the **newest** of each texture, and each section a revision that says which version it is.

- **A game: the CPU.** A change (a crater) is made to the tiles, and the terrain brush sends those sections up. Everybody playing must have exactly
  the same ground, which two GPUs' arithmetic doesn't promise.
- **The editor, during a stroke: the GPU.** Its results come back as tiles; the brush, seeing where they came from, doesn't send them up again.

## 3. The terrain brush

`(the collection, which sections) → what's made`. For a section that changed it makes:

1. **what's drawn**: the section's heights at each level of detail, slopes, weights and numbers, on the GPU;
2. **what's known of it on the CPU**: the lowest and highest point in `HeightTree` (culling), and the collider, which reads the same tiles.

**Built** as two readers of the same component, each finding by itself what changed since it last looked:

- `TerrainBrush` (okami-visual `src/terrain/brush.rs`, in the `render` workstream, where the GPU is). A terrain as in its file is drawn from the file's textures, shared. At its first
  change it gets copies of its own (made on the GPU), then only what changed: `HeightPyramid::update` (okami-asset) works out the new texels of every level and slope, and the tree's nodes,
  exactly as if all were made anew (tested).
- `ColliderChanges` in the sim: a new `HeightField` over the same tiles.

**Not built: the keeper and `Over::Section`.** Nothing in the sim makes anything of sections yet, so it would have run for nobody. It comes with the first that
does, a game's own brush over sections. (Trees don't: they're points, whose own keeper asks the ground where it is, §6.)

It makes no entities. What's to be registered is a brush type like any other (`Over::Section`), so a game can have its own over the same data: a
river following the low ground, snow that lies where it's flat.

## 4. Sculpting, on the GPU

Built (step 2).

```text
editor                                render                                  editor
`sculpt` ── the collection's stroke ─▶ `TerrainBrush` (`Sculptor`) ─ SCULPTED ─▶ `sculpt` ─▶ `apply edits`
  ray on the CPU's heights              1 each new dab, by compute                 the heights so far, on the collection;
  tool, dabs so far, over or not        2 levels and slopes of what it touched     once it's over: an edit of the scene's
  (in the scene's delta)                3 copied back, not waited for
```

- **The shaders work in buffers, not textures.** `R16Uint` (heights) and `Rg16Float` (slopes) can't be written by a compute shader in WebGPU. A
  buffer can, copying from it into those textures is allowed everywhere, and reading back is the same copy. The buffer holds `f32`s, so a light touch isn't rounded
  away; at the end of a stroke it's rounded to 16 bits, so what's seen, saved and undone is the same.
- **A stroke travels on the `TextureCollection`** (`CollectionTexture::stroke`: a number, the tool, every `Dab` so far, whether it's over), in the scene's deltas,
  so it's in order with everything else and never dropped. While it's there the ground drawn is the stroke's. Taken off before it came back whole, it's given up.
- **The CPU is a frame or two behind** during a stroke: the ray under the pointer and the patches' boxes use the heights that have come.
- **Tools**: raise, lower (Ctrl), flatten (to the height where the stroke began), smooth, noise, erode. A dab every fifth of the tip's radius, whatever the frame rate; held still, one each 50 ms, so all but smoothing goes on (owner, 2027-01-02).
- **Strength** is fine at the low end and strong at the top: at 1, four times what an even slider would give (`strong`), as the top "seems too little" (owner).
- **Two circles** lie on the ground: where the tip ends, and, fainter, where it begins to fade out (the softness).
- **Erosion** (`sculpt.wgsl`): each dab is 16 rounds of rain falling under the tip and running to all eight samples around. What moves fast down a slope takes ground along (by its water and steepness), and leaves it where it slows:
  gullies, and fans at their feet. Ground steeper than 1.3 (rise over run) slides, or gullies would end in straight walls. Half of what the water still has at the end stays; the rest is washed away. In cell widths, so it looks alike at any resolution.
- **Undo**: a finished stroke is an edit of the scene's (`Change::Picture`): `SceneModel::pictures` has the heights of each heightmap changed, and an undo step the ones
  before. Two share every section that's the same, so a step costs the sections it touched. The list isn't trimmed.
- **What's asked while a stroke is on its way** (undo, save, an edit, Play) waits for it in `await editor`; one still pulled is let go.
- **Save** writes the pictures with the scene (16-bit grey PNG). Heights that are the file's first ones again put its first bytes back. A backup keeps them beside it (`<backup>.heights`). Neither ends a stroke: VS Code makes a backup about a second after each edit, and one used to stop the stroke being painted. A press while the last stroke is still coming back from the GPU waits for it.
- **One open scene at a time** may change a heightmap: a stroke in another is refused, and says so. What one saved, the others show (`SAVED_PICTURES`: content still has the older).
- A heightmap past a storage buffer's limit (about 5400 samples a side) can't be sculpted.

## 5. Painting: four materials a section

(A section of *paint* is 8 × 8 cells; a heightmap's are 32 × 32.)

Built (step 3). **A terrain's material has layers**, each a set of textures, up to 32 of them, in order: the first is the ground nobody has painted.

```toml
[[generators.ground.layers]]
name = "grass"                   # what paint knows it by
color = "grass"                  # textures: pictures, or this generator's outputs
normal = "grass_normal"          # optional
surface = "grass_surface"        # optional: red roughness, green occlusion, blue a height to blend by
scale = 2.0                      # metres a repeat

[generators.ground.nodes]
ground = { op = "engine:functions/layers", contrast = 4.0 }   # those painted here, blended: .color .normal .roughness .occlusion
lit    = { op = "engine:functions/cook_torrance", base_color = "ground.color", normal = "ground.normal", ... }
```

- **Layers are texture arrays**, not pieces of shader: all colours in one array, all normals in another, so a sort's textures share a size (one that differs is magenta, and the log
  says why). A pixel's cost then doesn't grow with how many layers there are. The arrays are copies on the GPU of the textures, made when those load (`LayerArrays`).
- **Everything after `layers` is still a graph**: rock on cliffs whatever is painted, snow, fog. It's a function, not an op of its own: only its WGSL (`okami_ground`, the
  terrain's prelude) is special, and it's refused outside the domain `terrain`.
- **Each layer is a tile in the Brush Palette.** Paint keeps numbers, and `layers` on the texture says what each is, by name; a layer gets the next number when it's first painted with, so
  the material's can be reordered or added to. The list is on the texture, not in `BrushSets`: the renderer reads it, and okami-sim's components are out of its reach.
- **Each section has four numbers and each sample four weights** (`Weights`, okami-asset), together 255. A pixel drawn reads its section's numbers and
  blends at most four layers, whatever is painted beside it. Where layers meet, the higher (`surface`'s blue) shows first.
- **Sections are small**, 8 × 8 cells, so that four is rarely felt: what's painted metres away doesn't matter. Which layers there are is kept coarsely, how much of each at every sample (owner,
  2027-01-01). Smaller costs samples: borders are kept twice, 27% more at 8 cells, 56% at 4, where most samples are on a border and sections have to agree with their neighbours about them.
- **The file is a KTX2 texture** (`<name>.weights.ktx2`, zlib-compressed: Git keeps every version): all sections' samples beside each other as the GPU has them, four channels, and the numbers and the terrain's size as
  the format's key/value data (`okami.numbers`, `okami.samples`). Only the editor writes it. Heightmaps stay PNGs: other programs make and edit those.

**No seams between sections.** Two neighbours may have different fours, so they can't share a border sample: its four weights would mean two things. Each
section has its own 9 × 9 samples, border included, on the CPU and the GPU. One rule keeps them alike: **a layer with any weight on a border is in the four of all sections that share it**. `Weights::paint` keeps
it so. So does the file; one changed elsewhere is made alike when it's read.

**The CPU paints**, not a compute shader as sculpting: weights are small (324 bytes a section), there are no levels or slopes to make after, and a section's four have to agree with its neighbours'
before anything is written. Only sections changed are sent.

**A fifth layer** takes the place of the one there's least of, whose weight goes to the others, on the border too. If none of the four can go without a seam, that
bit isn't painted and the editor says so.

**In the editor** it's the `sculpt` block's fifth tool (`SculptKind::Paint`, with the layer's name). Ctrl/Cmd paints the material's first layer. A stroke is one edit: the picture, and the `TextureCollection` if it has
something new to say. Ground never painted gets its `textures.weights` with the first stroke, and its file when the scene is saved.

Against two numbers a sample (256 layers, two at any point, blended by hand): that needs up to eight layers read a pixel, and three can't mix at one point. Sections of 8 cells are small enough that
four is rarely felt.

## 6. Foliage

Two kinds of plant, stored in two ways, because they differ in all but where they grow (owner, 2027-01-01: trees are painted, then edited as
other entities are, and keep their changes):

| | Ground cover: grass, flowers, pebbles | Trees, bushes, boulders |
|---|---|---|
| Stored as | a density texture: how much grows | **a point each** |
| How many | very many, near the eye only | few, seen from afar |
| Collides, chosen, moved | no | yes |
| Made by | the renderer: a compute shader for the sections near each camera, drawn by an indirect call | a point brush: an entity each, from a prefab |

### Ground cover

Built (step 4). Where each plant stands, how it's turned and how big it is is worked out from the density, always the same way: a plant a cell of a fine grid, moved about by a hash of its place,
there if the hash is under the density, standing on the triangle the ground is drawn with there. Nothing is stored per plant, and sculpted ground takes its plants along. Like particles, it's only a picture, which the
game can't read: nothing collides with it, a click goes through it, and it casts no shadows.

**What can grow** is a component beside `Terrain`, each kind a mesh and a material (`GroundCover`, `CoverKind`):

```toml
[entity.GroundCover]
kinds = [
    { name = "grass", mesh = "#plants.tuft", material = "#plants.grass", grows_on = ["grass", "moss"], spacing = 0.35, distance = 50.0 },
    { name = "poppies", mesh = "#plants.poppy", material = "#plants.petals" },   # only where they're painted
]
```

Also `size` (smallest and largest), `steepest` (degrees), `lean` (0 upright, 1 with the slope), `color`. The op `tuft` makes a tuft of grass; a material's `offset` makes it sway.

**How much** there is where: it grows by itself as the ground is painted with the layers it `grows_on`, and painting adds to that or takes away: `density` (`use = "density"`, `kinds = [...]`), a number a sample and kind.
Painted `p` from −1 to 1, and `g` by itself: `g + (1 − g) p` above 0, `g (1 + p)` below. So painted up it's everywhere, painted down it's nowhere, and not painted it follows the layers, those painted later too.

**Drawn** (`cover.wgsl`, `CoverPrep`): each frame, for each kind and camera, a compute shader goes through the cells round the eye, leaves out those out of sight, and writes the rest as mesh instances,
drawn by one indirect call. They thin out from half of `distance` on, each shrinking away at a place of its own; `distance` is at most 256 spacings, as every cell costs a little.

Otherwise than first drawn here:

- **The kinds are the scene's, not the material's** (`layers.grass.grows`): the same ground can grow other things elsewhere, and a material needn't know of meshes.
- **Any number of kinds a section** (32 a terrain), not four: a plane of the texture each, read only by its own kind's shader. Kinds don't compete as layers do, so there's no seam to mind.
- **But those of one `group` do** (`group = "grass"` on each; owner, 2027-01-02: "tall grass ... should replace short grass and vice versa"): planting more of one plants as much less of the group's others, those that grow by themselves too. Ctrl/Cmd only thins the one.
- **Painted on the CPU**, as layers are: little is written. Its file is `.density.ktx2`.

### Trees and boulders: painted points

Built (step 5). They're point data on the terrain they're painted onto (owner, 2027-01-01: "this should show up as point data on the entity it is painted onto"): its `Points`, and what each makes, its `PointBrushes`:

```toml
[entity.PointBrushes]            # beside the Terrain
palette.1 = { type = "prefab", prefab = "trees/oak.prefab.toml", spacing = 4.0, size = [0.8, 1.2], lean = false, steepest = 45.0 }
[entity.Points]
positions = [[12.5, 0, -3], [20, 0, 4.2]]                       # across it, and how high over the ground
brush = [1, 1]
channels.id = { type = "u32", values = [1, 2] }                 # which it is, for good
channels.rotation = { type = "vec3", values = [[0, 40, 0], [0, 310, 0]] }   # degrees
channels.scale = { type = "vec3", values = [[1, 1, 1], [1.1, 1.1, 1.1]] }
```

`prefab` is the engine's own point brush type (`PrefabBrush`); a game's own types work on a terrain too. `spacing`, `size` and `steepest` are only what the tool places by: changed, nothing placed already moves.

A density (a texture, or gaussians) is wrong here: which trees there are would follow from it, so a change near by could take away one moved by hand. The tool places the
trees themselves:

- **Painting** adds points under the tip, no closer than a spacing, each with a random turn and size; **erasing** takes them out. They're a
  `Points` with `PointBrushes` ([data-and-brushes](data-and-brushes.md) §3): a point's brush makes an entity from a prefab.
- **A point is where it is on the surface, not in the world.** On terrain: x and z across it, and its height **over the ground** (usually 0). Its
  height in the world is worked out. When sections change, the points in them are looked up again and what they made is **moved**: the same entities, with what was changed in them. This needs
  a third answer of a brush's beside `Keep` and `Replace`: `Move` (`Output::Move`: its entities, by name, and where each is now). The points' keeper (`ElementKeeper`) has the ground in its view of
  the data, and asks each point whether the ground under it changed: a few reads each, so sections aren't looked up by point.
- **Edited like any entity.** The gizmo on a tree changes its point: along the ground its place, up and down its height over it. Deleting it deletes the point. Anything deeper (a material of its own) is a
  `BrushOverride`, which goes with the ground too unless it has a `Transform` of its own.
- **Points need ids that last** (a channel `id`). Today they're known by their index, and one taken out renumbers those after it, which would put
  overrides on other trees. Built: points without the channel are known by their place, as before (`ElementId`, `MadeKey::PointId`); `point = 7` in a `BrushOverride`. A number is never given again while a
  point or an override has it.
- **Many are made over several steps**, nearest the camera first ([lod](lod.md) §8), so a big wood doesn't stop the game as it loads.
- **Too steep** after sculpting: it stays. Taking away what somebody placed isn't the tool's to do; a command can, when asked.
- **Leaning with the slope** or upright: a setting of the brush (boulders lean, trees don't).

On CSG objects and other meshes, later: a point remembers which face it's on (a face keeps its `FaceId` when the object is made again) and where on it. When that bit of surface is cut away, the point is
**hidden, not deleted**, and comes back with it; the editor lists those hidden.

Also later: a *scatter* that fills an area (soft blobs, or a density) with ordinary points, and when run again replaces only those nobody touched. And for a wood of many thousands of trees, something lighter than an entity each. Not before
it's measured.

## 7. In VS Code

B on a selected terrain, as on a grid. The bar at the bottom: the tools, and size, strength, softness (`[` and `]`). The Brush Palette: the terrain's layers, then its plants, then the prefabs placed on it and a tile to add one; *Plant* makes more of one grow, or less with Ctrl/Cmd, *Place* puts the prefab chosen under the tip, or takes it away. A prefab's spacing, sizes, lean and steepest slope are in Properties, on the terrain's `PointBrushes`; what's placed is listed in the Scene panel under the terrain, and Delete takes one away. The tip is drawn on the ground. *Add
Entity ▸ Terrain*, making flat ground and its pictures, is still to come: a running helper doesn't see a file new in the content folder.

## 8. Steps

1. **`TextureCollection`**, with heights only. Built, but for the keeper (§3): tiles, `use`, the terrain brush, a changed section sent up alone; `Terrain.heightmap` replaced, both projects converted. *Done when:* the golden images are
   unchanged, and a crater made by a test is drawn and stood on, with only its sections sent.
2. **Sculpting**: the shaders, reading back, undo, save, the tools in VS Code. Built, but for *Add Entity ▸ Terrain*. *Done when:* a stroke undone gives the file back byte for byte.
3. **Layers and painting.** Texture arrays, the function `layers`, numbers and weights. Built. *Done when:* sections with different fours side by side show no seam.
4. **Ground cover**, from the layers and painted density. Built. *Done when:* only painted sections are sent, and plants painted while running are those painted from the start.
5. **Trees**: lasting ids for points, `Move`, points on the ground, the tool. Built, without the keeper of sections (§3). *Done when:* sculpting under trees moves them, the same entities, and erasing one leaves the others' changes theirs.

## 9. Open

- **O1. A fifth layer**: replaces the weakest (built), or isn't painted there?
- **O2. Layers as texture sets** (above), or whole graphs each? Graphs can do more, but a pixel then runs up to four of them, and their textures count against one shader's limit.
- **O3. Does a layer grow its grass by itself**, or is all of it painted? Both (built): a kind says which layers it grows on, and can be painted more or less of.
- **O4. Weights finer than the heights** (two samples a cell), for paths narrower than a metre or two.
- **O5. Far away**, one colour texture for the whole terrain, baked from the layers, would be cheaper and hide repeats.
- **O7. Ground cover's shadows**: it casts none, so grass looks a little flat; and where nothing should grow for another reason than slope or layer (height, water), it's painted away.
- **O6. Changes while playing, with others**: sending changed sections to who's joined ([multiplayer](multiplayer.md) §8).
