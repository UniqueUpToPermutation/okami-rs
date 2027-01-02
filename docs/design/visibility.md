# Design: visibility (a dynamic BVH, frustum culling per view)

Status: **built** (2026-12-11, steps 1–5: `okami-geometry`; `Changed<T>` in okami-ecs; `BoundsTree` and `Visibility` in the renderer; each pass drawing what its view sees; the `culling` example; sprites and text culled too). Owner: "create a new crate
okami-geometry where we build primitives for object–object intersection
etc. We'll start with only boxes and create a dynamic BVH", following
Erin Catto's *Dynamic Bounding Volume Hierarchies* (GDC 2019,
<https://box2d.org/files/ErinCatto_DynamicBVH_Full.pdf>), "then use this
for visibility computation"; "the tree should live in the renderer, there
should be a block that handles the updating of the tree and then a block
that handles visibility for each requested view (and for right now
visibility just means determining what objects are in the frustum)".

## Decisions (owner, 2026-12-11)

1. **A new crate, `okami-geometry`**: primitives and the intersection
   tests between them, starting with boxes (`Aabb`) and a **dynamic BVH**
   as in Catto's talk.
2. **The tree lives in the renderer**: one block keeps it up to date
   (`BoundsTree`), one block computes what each view sees (`Visibility`).
3. **Visibility is frustum culling** for now: which objects are inside
   each view's frustum. No occlusion.
4. **A view's draws are its own slice of the instance buffer** (option
   (a) of three: not an index buffer per view read by the shaders, not
   culling on the GPU). Shaders don't change.
5. **Change tracking is generic, in okami-ecs** (§3): `In<Changed<T>>`
   from database load, for any component, covering **every change since
   the previous step**: incoming deltas and the workstream's own writes.

## 1. The paper, as we'll build it

Slide numbers in brackets.

- **A binary tree of AABBs** [17–21]: leaves hold objects, internal nodes
  exist only to speed up queries (`internal = leaves − 1`); the order of
  two children doesn't matter.
- **The tree's cost (SAH)** [67–74]: the sum of the surface areas of the
  *internal* nodes. Leaves and the root have the same area in every tree
  of the same objects, so only the internal nodes tell trees apart. (A
  ray's chance of hitting a convex shape is proportional to its area.)
- **Insertion** [53–60]: (1) find the best sibling `S` for the new leaf
  `L`; (2) a new internal node becomes their parent, in `S`'s place;
  (3) walk up to the root refitting each ancestor's box.
- **The best sibling, by branch and bound** [77–88]. Choosing `S` costs
  - its *direct cost* `SA(S ∪ L)` (the new parent),
  - plus its *inherited cost* `Σ ΔSA(a)` over `S`'s ancestors `a`, where
    `ΔSA(a) = SA(a ∪ L) − SA(a)` (how much each grows).

  Search from the root with a priority queue, cheapest first; `C_best`
  starts as `SA(root ∪ L)`. At node `n`: if its cost beats `C_best`, it's
  the best so far. Its children can't cost less than
  `C_low = SA(L) + ΔSA(n) + inherited cost of n`, so they're pushed only
  if `C_low < C_best`; otherwise the whole subtree is skipped.
  **This is building, not querying:** it decides where a new leaf goes.
  Queries (§4) are a plain walk.
- **Removal** (not in the talk): the leaf's sibling takes its parent's
  place; the parent is freed; the ancestors are refitted (and rotated).
- **Moving** [89–97]: remove and insert again (refitting alone makes the
  tree worse; rebuilding subtrees is a burst of work). The tree holds
  **enlarged boxes**: a leaf moves only when its tight box leaves its
  enlarged one.
- **Rotations** [98–127]: objects inserted in sorted order (a row of
  them) make a linked list. While refitting up from an insertion, at each
  ancestor `A` (children `B`, `C`; grandchildren `D`, `E` under `B` and `F`,
  `G` under `C`) try the four swaps `B⇔F`, `B⇔G`, `C⇔D`, `C⇔E` and keep
  the one that makes the swapped-into child's area smallest (only that
  child's area changes), or none if none helps (after Kensler 2008).

## 2. The crate: `okami-geometry`

Plain data, no blocks, like `okami-animation`: depends on `glam` only. A
data structure is tested on its own; the blocks using it live in the
workstreams that own it (here `okami-visual`).

```rust
pub struct Aabb { pub min: Vec3, pub max: Vec3 }
impl Aabb {
    pub fn union(self, other: Aabb) -> Aabb;
    pub fn area(self) -> f32;                       // surface area
    pub fn contains(self, other: Aabb) -> bool;
    pub fn overlaps(self, other: Aabb) -> bool;
    pub fn expanded(self, margin: f32) -> Aabb;
    pub fn transformed(self, m: Affine3A) -> Aabb;  // the world box of a local box
}

pub struct Frustum { planes: [Vec4; 6] }
impl Frustum {
    pub fn from_view_proj(m: Mat4) -> Frustum;      // wgpu clip space: depth 0..1
    pub fn test(&self, b: Aabb) -> Containment;     // Outside, Intersects, Inside
}

pub struct DynamicTree<T: Copy> { /* nodes: Vec<Node<T>>, a free list, root */ }
impl<T: Copy> DynamicTree<T> {
    pub fn with_margin(self, fraction: f32, min: f32) -> Self;
    pub fn insert(&mut self, tight: Aabb, data: T) -> ProxyId;
    pub fn remove(&mut self, id: ProxyId) -> Option<T>;               // None: not a leaf
    pub fn move_proxy(&mut self, id: ProxyId, tight: Aabb) -> bool;  // true: it moved in the tree
    pub fn query_frustum(&self, f: &Frustum, stack: &mut QueryStack, hit: impl FnMut(ProxyId, T));
    pub fn query_aabb(&self, b: Aabb, stack: &mut QueryStack, hit: impl FnMut(ProxyId, T));
    pub fn for_each_node(&self, f: impl FnMut(Aabb, u32));          // boxes and heights, to draw it
    pub fn cost(&self) -> f32;                      // the SAH cost
    pub fn height(&self) -> u32;
    pub fn validate(&self) -> Result<(), String>;   // tests: every invariant
}
```

- **Nodes in a `Vec`, linked by `u32` index**, not `Box`es. A node that
  knows its parent would have two owners; indices avoid `Rc<RefCell>` and
  `unsafe`, keep the nodes together in memory, and make a handle a plain
  `Copy` number (Box2D does the same). Freed nodes go on a free list.
- **`ProxyId`** is a leaf's node index. It stays the same while the leaf
  lives (a rotation swaps subtrees, not leaves' nodes).
- **The priority queue** is std's `BinaryHeap`, the cost wrapped so it
  compares with `f32::total_cmp` (`f32` isn't `Ord`, because of NaN), the
  smallest first. Its memory is kept in the tree between insertions.
- **The margin** of the enlarged boxes is the tree's (`with_margin`): a
  fraction of the box's size on each axis, at least a minimum (defaults
  0.1 and 0.05). Too large draws a few more objects; it never hides one.
  A move also reinserts a leaf whose enlarged box has become far too big
  for it (an object that shrank), as Box2D does, so boxes don't stay loose.
- **Removal and rotation:** after a removal the ancestors are refitted and
  rotated too, as after an insertion.
- **Queries take a `QueryStack`** the caller keeps, so nothing allocates
  per frame once warm. A node wholly inside is marked on the stack, and
  the leaves under it are reported with no more tests.
- **No input may panic**: a box with NaNs or `min > max` is repaired
  (`Aabb::repaired`: non-finite parts to 0, sides swapped); an unknown
  proxy gives `None`/`false` (and a debug assertion: removing twice is a
  bug). The tree is on the live path.
- **Later**, when needed: ray casts (the closest hit), more shapes
  (spheres, oriented boxes), pairs of overlapping leaves.

### Tests

- Random insert, move and remove sequences: after each, `validate()`
  (every parent encloses its children, parent links agree, the leaf count
  is right) and every query's hits equal a brute-force loop's.
- The talk's sorted row (256 boxes): without rotations it's a chain
  (height ≥ 100; the boxes pair up, so 128, not 255); with them height
  ≤ 16 and under a quarter of the cost.
- The branch-and-bound sibling equals trying every node's cost.
- `Frustum::test` against boxes in, out, across each plane and the
  corners, from a perspective and an orthographic `view_proj`.

## 3. Tracking changes to components (okami-ecs)

Owner: "We should have a generic mechanism in database load for tracking
changes to components."

**Why it's needed.** Database load applies the incoming deltas at the
start of Parallel, and *drains* them as it does (the changes move into the
world, no copy; that's how deltas are reused without allocating). After
it, a query shows every entity as it is now, but not which ones changed.
A block that keeps something derived from components (the BVH here; later
a physics broadphase, an audio source list) needs exactly the changed
ones. The ECS's `In<DatabaseDelta<S>>` doesn't fit: it's database store's,
made at the end of the step for another workstream to mirror.

**The mechanism.** Any Parallel block may declare

```rust
#[input]
moved: In<Changed<WorldTransform>>,   // unlinked: database load makes it
```

for any component type, in any workstream with an ECS (the renderer, the
sim's `play`, the editor's). Database load makes one output per type asked
for, wired as its query outputs are (an unlinked pin of its own mark
kind); a type no block asks for isn't tracked, and costs nothing.

```rust
pub struct Changed<T> { /* this step's, memory kept between steps */ }
impl<T> Changed<T> {
    /// Entities that have a `T` now that was inserted or replaced.
    pub fn set(&self) -> &[Entity];
    /// Entities that had a `T` and don't now (removed, or despawned).
    pub fn removed(&self) -> &[Entity];
    pub fn is_empty(&self) -> bool;
}
```

- **What it covers: every change to `T` since the previous step's
  Parallel phase**, whoever made it: the previous step's writes applied by
  database store (this workstream's own blocks) and this step's deltas
  applied by database load (another workstream's). So a block sees each
  change once, in the first step that can read it, never a step late. The
  world keeps a change log per tracked type (as it already does for the
  sets it collects deltas of, `World::collect`); database load hands it
  out and clears it.
- **Each entity at most once**, by where it ended up: in `set` if it has a
  `T` now, in `removed` if it had one when the log started and hasn't now
  (several deltas joined in one step, or a set then a remove, collapse).
  An entity added and removed within the log's span is in neither.
- **No values**: read them through a query, which shows the world after
  the changes. Nothing is copied.
- **The asset section** (components by `AssetKey`) gets the same, keyed by
  asset key (`In<ChangedAssets<T>>`), when a block needs it.
- **Tests** (okami-ecs): a delta's sets, removes and despawns appear once
  each; two deltas in one step collapse; own blocks' writes appear the
  next step and not twice; an untracked type logs nothing.

## 4. In the renderer

```
render parallel
├─ database load
├─ Frame          the camera and the cascades ──▶ FrameInfo, Views
├─ BoundsTree     the tree of drawable entities' world boxes ──▶ tree
├─ Visibility     tree + Views ──▶ Visible
├─ MeshPrep, …    each view's visible draws, a slice each ──▶ DrawList
└─ ColorPass, IdPass, shadow sub-blocks: each draws its view's slice
```

### Views

As built: `FrameInfo::frustums`, every view's camera frustum and then its
cascades' (`FrustumInfo { frustum, view, cascade }`), up to
`MAX_FRUSTUMS` (64) in all; `FrameInfo::views`, one `FrameView` per active
view (a camera's `View`: [scene-forest](scene-forest.md) step 2), naming
its camera frustum. `Visible` keeps a `u64` mask per entity. A tree per
scene root, the parentless entities in one shared tree.

**What a cascade sees is wide.** A cascade's map is fitted around a
sphere of its slice and reaches back towards the light, so the far
cascades' boxes take in what's near the camera too (in `shadow_cascades`
the far cascade sees the balls at the camera's feet). Culling by the box
is exact for what the map holds: it draws no less than the map shows.
Tighter cascades (fitting the box to the slice's corners in light space,
or to the casters) would cull more; that's a change to the shadows.

`Frame` outputs `Views`: a frustum per view, by index, made from each
view's `view_proj`.

- **View 0 is the camera's**: the colour pass and the ID pass draw it.
- **Views 1..=n are the cascades'** (one per shadow slice, when a light
  casts shadows). A cascade's box already reaches `distance` back towards
  the light past its slice, to catch casters behind it (`shadow.rs`,
  `cascade`), so its own `view_proj` is the right frustum: a caster
  further back is outside the map's depth and casts nothing in it anyway.
- At most 1 + `MAX_CASCADES` = 5 views, so a view set fits a `u8` mask.

### `BoundsTree`

Keeps a `DynamicTree<Entity>` of the world boxes of the entities that
draw something, and a map entity → `ProxyId`.

- **A world box** is the union of the boxes of everything the entity
  draws (`Drawn`; usually one thing), each through its `WorldTransform`:
  - **a mesh**: its local box (`Mesh::min`/`max`, kept in
    `MeshBackend::bounds`). A skinned mesh's is round its joints' own
    boxes (`MeshBackend::held`: round the vertices each holds), moved as its
    `Pose` moves them.
  - **a sprite** (`SpriteDraw::world_bounds`, the maths of the prelude's
    `sprite_corner`): a fixed one's quad, in its transform's XY plane,
    exactly. A billboard turns to the camera around its position, scaled
    but not rotated by the transform: an upright one's height is exact
    and its width a circle around world Y; a camera-facing one's box holds
    the sphere through its farthest corner. Boxes don't depend on the
    camera, so they don't change when it moves.
  - **text**: its string laid out with its font (`FontLayout::bounds`,
    the glyphs' rectangles without allocating), scaled by its `size`, in
    its transform's XY plane. Waits for its font, as a mesh draw waits
    for its mesh.
- **Only what changed is touched:** entities whose `WorldTransform` or
  draw component changed, or were despawned, this step; and the entities
  drawing a mesh whose backend came or changed (a mesh loaded after its
  draw, a hot reload). An entity whose mesh has no backend yet isn't in
  the tree: it isn't drawn either.
- **What changed comes from database load** (§3): `BoundsTree` reads
  `In<Changed<T>>` for `WorldTransform`, `MeshDraw`, `SkinnedDraw`,
  `Pose`, `SpriteDraw`, `TextDraw` and `TextString`, this step's changes, with
  the world already up to date. It touches only those entities: no pass over every drawable
  entity per frame.
- **The tree lives in its output** (`SceneBounds`, tag `BOUNDS`): an
  output keeps its value from step to step, and `Visibility` borrows it,
  so nothing is copied. A rebuild starts it afresh, and the first step's
  `Changed<T>`s (everything) fill it again.
- **Meshes and fonts that come late or change** are found without asset
  change tracking: each step it compares a fingerprint of every mesh
  backend (its bounds) and font backend (its shared layout's address)
  with what it saw (a few hundred at most); a new or different one redoes
  the entities whose box used it (`Source`, at most a mesh and a font per
  entity), and entities waiting for one wait in a list, tried again every
  step.

### `Visibility`

One block for every view (not one per view: the number of cascades is a
runtime setting, and a workstream's blocks are fixed when it's built). It
walks the tree once per view (rayon, the views side by side) and outputs
`Visible`:

- **a mask per entity**: bit `v` set if view `v` sees it, in a `Vec<u8>`
  indexed by the entity's index (one id space for every workstream, so
  indices are dense), its memory kept between frames;
- **an entity not in the tree is visible to every view** (one waiting
  for its mesh or font), so a kind without bounds is never culled.

Only what a walk hits is looked at, and what has no box: `Everything` keeps
which entities there are to draw, their scenes, layers and ranges, and is made again only
when those change (2027-01-02, [lod](lod.md) §8).

A query takes a fully inside node's subtree whole (no more plane tests),
skips an outside one, and tests the children of one that crosses a plane.

### Prep blocks: a slice per view

Each kind's prep block iterates its draws once, as now, reads each one's
mask, and puts its instance into the section of every view that sees it:

- `InstanceBatches` gets a section per view: per view, its batches in the
  same order, `(blended, shader, material, mesh)`, uploaded one after the
  other into the one instance buffer. A draw seen by three views is three
  instances. The per-shader parameter segments stay shared: copies of an
  instance point at the same parameter slot.
- `DrawList` gets a range per view: each draw's instances per view
  (`ViewRanges`, one range for every view for kinds that aren't culled);
  `replay` takes the view, and skips a draw with none in it.
- **As built:** an instance no view sees isn't pushed at all (a culled
  skinned mesh isn't skinned either; a culled text isn't laid out). When
  every instance is seen by every view, there's one section, shared:
  sprites and text (drawn by the camera only) upload one view, so nothing
  is copied for them.
- The colour and ID sub-blocks record view 0; the shadow sub-block
  records cascade `i` from view `1 + i`.
- Blended draws keep their order within a view (storage order).

### What isn't culled

The sky (it covers everything) and debug drawing (made for one frame,
not in the scene): always drawn.

## 5. Seeing it work

Two visualizers in VS Code (the Debugging tab,
[debug-draw](debug-draw.md) §4; apart since 2026-12-27, owner), drawn by the
`ShowBounds` block as debug drawing: **Culling bounds**, each entity's own
box, green (`SceneBounds::boxes`); **Culling bounds (TLAS)**, the tree: its
leaves (those boxes enlarged) yellow, its branches tinted by height;
`DebugPrep` draws it with the sim's. It isn't a setting: a project always
culls, and has nothing about it in its config or Project Settings (owner,
2026-12-26). `VisibilitySettings` (`cull`, `show_bounds`, `show_tree`) is for tests and
examples, in Rust: culling off, the picture is the same.
**Mesh levels** ([lod](lod.md) §5) isn't drawn by it: the meshes themselves are
coloured by the level they're drawn at.
Culled boxes aren't drawn apart: what the camera culls is off its screen.

- **The `culling` example** (okami-visual): 24 × 24 pillars on a floor,
  the camera in the middle looking to one side, 4 shadow cascades, every
  fourth pillar turning; above some, sprites (the three billboard modes,
  the fixed ones spinning) and their numbers as text. Its tests: the picture with culling on and off is
  the same, pixel for pixel; the camera's pass draws exactly what
  `Visible` says it sees; a golden image of the tree (`culling.bounds`).
  Measured (the golden frame): the camera draws 153 of 577 meshes, the
  cascades 11, 50, 234 and 563, so 1011 instances instead of 2885; 24 of
  96 sprites, and 30 of 96 numbers (83 glyphs instead of 271).
- **Every other golden image is unchanged** with culling on.
- **Culling from another camera** (`CullCamera`, a scene component):
  the camera's frustum is culled through it instead of the
  scene's `Camera`, while the picture is still drawn through the
  `Camera`; its frustum is drawn by `ShowBounds` (orange). The
  `cull_camera` example: the field from high above, culled by a camera
  standing in its middle and turning (its entity's transform, as a
  `Camera`'s); only the wedge it sees is drawn.
  Shadow cascades are still fitted and culled by the `Camera`, so the
  shadows stay right where the picture is drawn.
- **`DrawList::instances(view)`**: how many instances a view draws (the
  tests count with it; a frame statistic later).
- **The block graph**: `BoundsTree` and `Visibility` appear in VS Code's
  workstream view with their links, like every block.

## 6. Build order

1. `okami-geometry`: `Aabb`, `Frustum`, `DynamicTree` (insertion by
   branch and bound, removal, moving with enlarged boxes, rotations,
   queries) and their tests.
2. okami-ecs: change tracking (§3), `In<Changed<T>>` from database load.
3. okami-visual: the bounds in `MeshBackend`; `Views` from `Frame`;
   `BoundsTree`; `Visibility`.
4. A slice per view in `InstanceBatches` and `DrawList`, the passes
   drawing their view's; the counts test; the tree drawn as debug
   drawing; an example.
5. Sprites and text in the tree (owner: "Can you add bounding boxes for
   sprites and text?"); the example gains them.

## Open

- **The margin**: a fixed fraction and minimum to start; to be tuned by
  watching the tree's reinsertions in an example.
