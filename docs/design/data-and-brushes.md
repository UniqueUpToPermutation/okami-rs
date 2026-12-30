# Data components, brush sets, CSG

Decided, 2026-12-30 (§6): steps 1–8 built. One model under the voxel and pixel
brushes ([brushes](brushes.md), [2d](2d.md)), the content brushes
([content-brushes](content-brushes.md)) and the CSG face brushes
([csg](csg.md)), which were two separate runtimes until step 7.

## Owner's model (2026-12-29)

1. **Data components** hold data: points, edges, faces, a pixel grid, a
   voxel grid. Each has **channels**, arrays of a type indexed by item.
   Acceleration structures (BVH, BSP) are separate components. Edge
   topology holds each half-edge's vertex and pair; face topology maps
   half-edges to faces and gives each face a half-edge.
2. **A brush** is a function from a scene and a data delta (perhaps "all")
   to a frame delta. **A brush set** gives brushes nonzero integers, puts an
   unsigned integer array on the data, runs each brush on the items with its
   integer, and takes the union of the results. **A global brush** has no
   integer and applies to the whole object. Each data type has its own rule
   for which brushes a change triggers again.
3. **CSG**: children with mesh data and an operation are composed into a
   mesh on the CSG entity, and that entity's brushes run on the composite.

## 1. Where the code is now

| Model | Today | Gap |
|---|---|---|
| Pixel, voxel grid | `Grid<D>`, sparse chunks of `u32` | Only one array: no other channels |
| Points, edges, faces | `MeshShape` (vertices, face loops) and `CsgPolygon`; neither is a component | All of it |
| Half-edges | None: `MeshShape::check` pairs directed edges, then drops them | All of it |
| BVH | `DynamicTree`; `TriangleMesh` has one inside | No component |
| BSP | Private to `csg.rs`, thrown away after a build | No component |
| Brush set | A grid's `palette` (number → name) and the game's registered types | No type of its own; `BrushSet` is the name of the content asset |
| Set brush | `voxel_brush`, `pixel_brush_type`: run per cell | Faces go another way (`FaceFn`, inside `CsgKeeper`) |
| Global brush | `chunk_generator` | Not called one; none for faces (the CSG collider is one, hard-coded) |
| Retrigger | Grids: by cell and `reach` | CSG: any change despawns and makes again everything |
| CSG | `CsgKeeper` composed, brushed, meshed and collided in one block (until step 5) | The composite was never stored |
| Editors | Paint: any grid. Vertices, edges, faces: only a `Csg`'s `CsgShape` children | Not on data components |

So grids already fit the model and mostly need naming. **The work is mesh
data and taking `CsgKeeper` apart.**

One difference from the brief: the platformer's grid doesn't make one vertex
buffer per brush. Each cell makes its own entity (with a sprite, or four),
which coins, hazards and overrides rely on. The model allows both (§3,
`Over`); this plan keeps cells as entities.

## 2. Data components

In okami-geometry, plain data; `Component` implemented in okami-ecs, as
`Transform`'s is. Every array is an `Arc`: a world snapshot clones every
component, and an unchanged array is recognised by its pointer.

```rust
pub enum Channel { U32(Arc<[u32]>), I32(..), F32(..), Vec2(..), Vec3(..), Vec4(..) }
pub struct Channels(BTreeMap<Arc<str>, Channel>);    // each as long as there are items

pub struct Points       { pub positions: Arc<[Vec3]>, pub channels: Channels }
pub struct EdgeTopology { to: Arc<[u32]>, pub channels: Channels }   // per half-edge; its twin is h ^ 1
pub struct FaceTopology { next: Arc<[u32]>, face: Arc<[u32]>,     // per half-edge
                          loops: Arc<[u32]>, face_loops: Arc<[u32]>, // per loop, per face
                          pub channels: Channels }
```

- **An edge's halves are `2e` and `2e + 1`**, so the half pair is worked out,
  not stored: nothing to disagree, and an edge's channel value is at `h / 2`.
- **`next` is added to the owner's list**: without it a face can't be walked.
- **A face has one half-edge per loop**, its outline's first, not just one:
  composites have faces with holes (measured below).
- **Edges alone work**: a half-edge's face may be none. Edge channels are
  per edge, not per half-edge.
- **`MeshRef { points, edges, faces }`** borrows the three and checks that
  they agree; everything that walks a mesh goes through it. `MeshData` holds
  the three as made: `MeshData::from_loops`, `MeshShape::data`,
  `CsgSolid::mesh` (face `i` is polygon `i`, so its `FaceId` is there).
- **The brush array is the `u32` channel `brush`**, 0 for none. For a grid it
  is `cells`. Its other channels are kept by chunk beside them, and written
  in a `channels` table only when there are any, so existing files don't
  change:

  ```toml
  [entity.VoxelGrid]
  channels.height = { type = "f32", values = ["AQ…"] }   # a text per word: a vec3 has three
  ```

  Each word is a `VoxelCells` of the values' bits, so sharing, diffing,
  re-chunking and the binary form are `cells`' own. **A value is its cell's,
  not its brush's**: painting or erasing the cell leaves it, and a cell with
  nothing painted may have one.
- **Not in scene files at first.** Mesh data is worked out from a source
  component that is (`CsgShape`: box, wedge, mesh), so dumps and multiplayer
  need no new rule: each program derives it, as it does what brushes make.
- **BVHs are separate components** (`FaceBvh`, `PointBvh`) kept by a block
  from `Changed`, only on entities that ask for one.

**Checked, 2026-12-30.** `CsgSolid::build` run on real and awkward objects;
every directed edge had its reverse each time, so half-edges can be built:

| Object | Polygons | With holes | Source faces in several pieces | Edges used twice |
|---|---|---|---|---|
| okami-demos courtyard (19 primitives) | 85 | 4 | 4 | 0 |
| `csg` example (7) | 31 | 5 | 0 | 0 |
| Floor with 100 posts | 506 | 1 | 0 | 0 |
| Two boxes sharing only an edge | 12 | 0 | 0 | 2 directed |
| Two cuts meeting at an edge | 14 | 2 | 0 | 2 directed |

The last two are non-manifold: four faces round one edge. The builder makes
that two edges, pairing the faces round the same piece of solid; the points
stay one.

**Every composite is closed** (mended 2026-12-30; csg.md, "Closed, and
always finished"). Building step 4 found that of 2,000 random ones 71 had
gaps, and that `CsgSolid::build` never ended on some turned primitives
snapped to the grid. Now none of 210,000 random solids has a gap (boxes,
wedges and L-shaped meshes; whole coordinates, turned, turned and snapped,
turned by a hair), and `any_solid_is_a_closed_mesh` asserts it for 2,000. One kind
can still be open: with a turned primitive a grid step or two across, which
snapping can fold flat, so that it's no solid itself (1 of 30,000 objects
made only of such). A `MeshShape` may be open too, so what reads mesh data
still handles an edge with a face on one side only.

## 3. Brushes

```rust
pub trait Data { type View; type Item; /* brushes, number, numbered, diff, near(item, reach), key(item) */ }

pub enum DataDelta<I> { All, Items(Vec<ItemChange<I>>), Gone }
enum Over { Item { reach: u32 }, Chunk }          // what one run of a grid's covers
pub enum Output { Keep, Replace(Vec<MadeEntity>) }
pub enum FaceOutput { Keep, Replace(FaceMade) }      // a face's look too

pub struct BrushSet<P = ()> { brushes: BTreeMap<NonZeroU32, Brush<P>> }   // the assignment
pub struct Brush<P = ()> { kind: Arc<str>, properties: P }   // a face's: its `FaceBrush`
```

- **Set brushes and global brushes are one type of thing**, registered with
  or without a number in a set. Today's `voxel_brush` and
  `pixel_brush_type` are set brushes over `Item`; `chunk_generator` is a
  global one over `Chunk`; the CSG collider and
  meshes are global ones over all of an object's faces (`MadeKey::AllFaces`),
  blocks of the engine's: games can't register one over faces yet, as nothing
  has asked.
- **The frame delta is `Made`, keyed** by entity and `MadeKey`. No two
  brushes share a key, so a union can't conflict: a global brush's has its
  name, and a set brush's is its item, which has one number. (The plan was to
  put the brush in every key. That would drop a cell's override when it's
  repainted, and say nothing more.) The spawner stays the one place that turns it into spawns and
  despawns. Overrides still name a region and an entity, so files don't
  change.
- **`Keep` stays possible.** A brush triggered again may leave what it made:
  a crate a player pushed must not jump back because its neighbour was
  painted. This is the one departure from a pure function.
- **Other inputs trigger too**: a brush names the settings component it reads
  (the maze's brushes read `Maze`), and a change to it counts as `All`.
  Not built: chunk generators do it for their own component, and `MazeBrush`
  by hand.
- **Blocks remain**: `voxel_brush` still takes a block, given the triggers as
  events (created, removed, touched).

**What a change triggers** (global brushes: any change)

| Data | Set brushes run on |
|---|---|
| Pixels, voxels | The changed cells, and painted cells within their type's `reach` (as today) |
| Faces | Changed faces (added, a corner moved, the outline or a channel changed), and those across an edge from one |
| Edges | Changed edges (added, an end moved, a channel changed), and those sharing an end with one |
| Points | Changed points (added, moved, a channel changed), and those joined to one by an edge; without edges, only themselves |

The number is a channel too. An item whose number stays and whose value in
another channel changes isn't removed and created: its brush hears that it
changed (`ValueChanged`), its neighbours as of any change. What's removed loses what it made, and its
neighbours run again. **Point, edge and face brush types have a `reach`** like
the grids': 1, their neighbours, unless they say 0, only themselves (a lamp on
each point needn't look around; a fence's joints must).

Only the matching **items** run again, not every item with that number,
unless the brush is over `All`.

**One keeper, generic over `Data`** (`Keeping`), replaces `GridKeeper` and half of
`CsgKeeper`. `DataKeeper` feeds it from the world; `face keeper` from the
composites of this very step, which aren't there yet. It compares the data with `Heard<D>` in the world, as
`GridKeeper` did, so a world gone back to makes nothing twice.

## 4. CSG

```text
CsgShape ─▶ shape data ─▶ csg composer ─▶ face keeper ─▶ face, edge, point brushes ─▶ spawner
(child)    Points, Edges,   the same three   triggers       global: collider             face looks ─▶ one mesh
           Faces, brush     on the Csg                                                                 per material
```

- **All in one step**, handed on by tags as the grids' blocks do, and written
  to the world as well. Going through the world alone would add a step per
  arrow and show as lag while dragging.
- **The operation becomes its own component**, `CsgOp`, set from `op` in
  `CsgShape`, which is still what files say. The order stays unions,
  intersections, subtractions.
- **Any child with mesh data and a `CsgOp` is combined**, whatever gave it
  them; a `CsgShape` is one source. (Not one with a hole in a face yet: it's
  left out, with a warning.)
- **Channels carry over**: a composite's face takes its child face's
  channels, plus `source_child` and `source_face`: which child, by its place,
  and which of its faces. Points' and edges' channels, with new corners
  interpolated, come with the brushes that read them (step 9).
- **The object has the exact solid too** (`CsgComposite`): mesh data are
  `f32`s, and triangles cut from corners rounded to them can miss the
  neighbours' corners along an edge. Face `i` is its polygon `i`. It keeps
  what it was made of, and is made again only when that differs: in the world,
  not in the block, so a snapshot loaded takes both back.
- **A face brush's item is the source face, all its pieces together.** A wall
  standing across a floor cuts its top in two, and a lamp there must still
  make one light. This is what happens now, and it gives a key that survives
  a rebuild. The child is keyed by its place in the object, the same in every
  program, not by its entity.
- **The `Csg` holds a palette, its children numbers** (owner, 2026-12-30),
  as grids do. This replaces csg.md's decision 5, brushes inline on faces:

  ```toml
  [entity.Csg]
  brush = 1                # faces with no number of their own
  palette.1 = { type = "material", material = "#stone.material", uv = { scale = 2.0 } }
  palette.2 = { type = "lamp", color = [1.0, 0.6, 0.3], intensity = 4.0 }

  [entity.CsgShape]        # a child
  shape = { box = { size = [1, 3, 1] } }
  faces.top = 2
  ```

  - **One edit changes every face with that number.** To change one face
    alone, Properties offers *Make unique*: its entry copied under a new
    number. Two faces differing only in `uv` need two entries.
  - **A face's number is its mesh data's `brush` channel**, as a grid's
    cells', set from `faces` by `shape data` and carried to the composite; a
    child of plain mesh data may have one too.
  - **Brushes are compared by value**, so renumbering triggers nothing. A number the palette lacks draws the
    default material, with a warning.
  - **A child pasted or moved into another `Csg` takes its brushes along**:
    the editor finds or adds the same entries there and renumbers its faces.
    Otherwise its numbers would mean another object's brushes. A face
    without a number takes the new object's own brush.
  - **An entry no face has stays**, until taken out by hand: it's a brush to
    use again, as an unpainted one of a grid's.
  - **Inline brushes stop loading**, with an error naming the palette. Two
    scenes use them (the `csg` example, 4 faces; okami-demos' courtyard, 8),
    converted by hand in the same change.
- **Looks stay merged into one mesh per material**, so draw calls don't grow.
- **What improves**: moving one box remakes only the brushes on faces it
  touched. Until step 7 every lamp in the object was despawned and made again.
  An object's collider and meshes are still built whole, the collider only
  when a shape or the layers change, the meshes when a shape or a look does.
- **A face has changed** when its outline or holes have (compared corner by
  corner, to 1e-8, from any corner on, leaving out corners along a straight
  edge: a neighbour's), or a value in a channel. Nothing is kept of a place:
  a child taken out shifts those after it, whose brushes run again.
- **How each face is drawn is kept on the object** (`FaceLooks`), so a face
  whose brush didn't run, or kept what it made, is drawn as it was.
- **Fixed on the way**: a face's index was a `u8`, so past 256 a mesh
  primitive's faces took each other's brushes. It's a `u32`.
- **No nesting** (owner, again 2026-12-30): a `Csg` under another isn't part
  of it, and a `CsgShape` on a `Csg` is left out, with a warning: the mesh
  data on that entity are the object's.

## 5. Steps

Each is one pull request into okami-rs, and the engine works after each.

1. **Names** (built, 2026-12-30). okami-sim's `voxel` module becomes `brush`; `VoxelTypes`,
   `VoxelMade`, `VoxelBlocks` become `BrushTypes`, `BrushOutputs`,
   `BrushBlocks`; the content asset `BrushSet` becomes `BrushLibrary`, freeing
   the name. Old names stay as deprecated aliases until okami-demos moves.
   *Done when:* no test changes but for names.
2. **The model, on grids** (built, 2026-12-30). `Data`, `DataDelta`, `Over`, `Output`, `BrushSet`
   (a grid's `palette`), keys with the brush, the generic keeper; pixels and
   voxels moved onto it. *Done when:* the voxel, pixel, content brush and
   rewind tests pass with their expectations unchanged, and so do
   okami-demos' three grid games.
3. **Channels**, and on grids (built, 2026-12-30). *Done when:* a grid with a second channel is
   read, written and re-chunked; files without one are written as before.
4. **Mesh data** in okami-geometry (built, 2026-12-30): the three types, `MeshRef`, builders from
   `MeshShape` and `CsgSolid`. *Done when:* §2's five objects round-trip
   with every invariant checked. Can be done beside 2 and 3.
5. **CSG composes** (built, 2026-12-30). `CsgKeeper` split into `shape data`, `csg composer`, and
   the rest reading the composite; `CsgOp`; `u32` faces. *Done when:* the
   `csg` golden image and `tests/csg.rs` are unchanged.
6. **The `Csg` palette** (built, 2026-12-30). The file format, the extension (`sceneText.js`:
   setting, reading and dropping a face's brush, mesh edits' split faces,
   paste, reparent; *Make unique*), the Brush Palette showing the object's
   entries, both scenes converted. *Done when:* golden images are unchanged,
   and a child moved between objects keeps its looks.
7. **Face brushes on the common runtime** (built, 2026-12-30). Face `Data`, looks,
   the collider as a global brush; `CsgKeeper` and `CsgMade` go. *Done when:*
   as 5, and a new test: moving one box leaves a distant lamp's entity alive.
   The riskiest step: the editor (`pick`, `hide made`) reads `CsgMade`.
8. **Editors by data, not by component.** Element selection reads `MeshRef`,
   so the point, edge and face tools work on whatever has that data; painting
   a face goes through the brush set. Edits are written to the source. (Built:
   mesh data with no source in the file are selected, not dragged.)
9. **Point and edge brushes**, point and edge sets of their own in scene
   files, BVH components. *Done when:* an example of each.

okami-demos follows after 1, 2, 6 and 7, by moving its `.okami` submodule.

Not in this plan: a kept BSP (`CsgCache` already rebuilds only islands that
changed), edge smoothing, navigation graphs as point and edge data.

## 6. Decided (owner, 2026-12-30)

- **Face brushes are a palette on the `Csg`**, its children's faces storing
  numbers (§4).
- **A brush triggered again may keep what it made** (`Output::Keep`, §3).
- **Edges and points trigger as grids and faces do**: what changed and its
  immediate neighbours, by §3's table, each type with a `reach`.

Nothing open.
