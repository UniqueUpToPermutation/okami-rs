# Levels of detail

Status: **steps 1 to 4 built** (2027-01-02): every mesh's levels, choosing between them, `VisibleRange`, and billboards made by the build. The rest is a draft; §10 has what's open.

The owner: "I also want to start work on an LOD system. Help me design it?"

## 1. Why

What's far away is drawn with every triangle it has. Measured outside the engine, on the `chess` example's model through the example's
camera position, 1600 × 900 (a trial with meshoptimizer 1.3 and three.js; the numbers the engine gets will differ a little):

| | Triangles |
|---|---|
| The chess set as it is | 1,499,072 |
| Each mesh at the coarsest level less than a pixel off | 144,828 |
| 1,600 of its bishops, as they are | 119,628,800 |
| The same, each at its level | 1,885,152 |

The two chess pictures look alike: 1.5% of the pixels differ by more than 8 of 255. Shadows draw it all again for every cascade, so they gain as
much. Triangles smaller than a pixel also cost the GPU more than their number says: it shades in blocks of 2 × 2 pixels.

Terrain has levels of its own ([terrain](terrain.md) §2) and ground cover thins out with distance ([terrain-brushes](terrain-brushes.md) §6). This is for everything else.

## 2. Three different things

| | For | Who makes it | Step |
|---|---|---|---|
| **A mesh's levels** | any mesh: the same shape with fewer triangles | the content build, by itself | 1, 2 |
| **Visible ranges** | swapping *things*: a tree's leaves for a card, a house's furniture for nothing | the scene's author | 3 |
| **Billboards** | a whole prefab as one picture, or one a side | the content build, for a prefab that asks (§7) | 4 |

The first needs nothing of anyone and can't be seen, so it's first. It can't do everything: a tree's leaves are thousands of separate cards, and a
simplifier has little to merge in those. That's what the other two are for.

**Not clusters** (Nanite: a mesh cut into pieces of ~128 triangles, each at a level of its own). It's the better answer for one huge mesh seen from near and
far at once (a cliff, a scanned building), but it wants the GPU to choose and issue the draws, and mesh shaders or a rasterizer in a compute
shader for the small ones. wgpu's mesh shaders are experimental and the browser has none. Levels per mesh don't stand in its way: both would be made in the
same place, from the same `Mesh`.

## 3. Making a mesh's levels

**In the content build**, for every mesh it writes (a glTF's, a generator's), static and skinned: each level has half the triangles of the one
before, until halving no longer works or few are left (64 triangles, 8 levels). Each is made from the mesh itself, not from the level before, so
errors don't add up. For each: its triangles, and **its error**: how far its surface is from the original's, in the mesh's own units.

**The error is an estimate, not a promise.** It's an average, weighed by area, around the worst place, as the quadrics give it. A small
spike can be further off than it says, so "less than a pixel" is right for nearly everything, not for every pixel.

- **One set of vertices.** A level is only other indices into it, so levels cost at most as many indices again as the mesh has, and nothing else. (Halving:
  ½ + ¼ + ⅛ … < 1.) Skinning works unchanged. The vertices are sorted with the coarsest level's first, so a far mesh reads a short stretch of the buffer.
- **Normals count.** The simplifier weighs how far normals move too, or a smooth piece turns faceted long before its outline changes. Where the texture goes counts as well.
- **Joints count**, for a skinned mesh. At rest a tentacle is a straight tube and the rings along it look needless; without them it can't bend (the first version's `tentacles` example showed it). A skeleton has more joints than the
  simplifier takes numbers, so each vertex gets 8 sums of its joints' weights with fixed signs: vertices moved differently get different sums. An error is then also how far a pose could carry the surface from where it belongs.
- **Seams stay closed.** Along a texture's seam each place has two vertices, which the simplifier keeps together only if they're in the *very* same place. A tube closed with
  `sin(TAU)` misses by a rounding error, and cracks opened in the first version, so vertices within a hundred-thousandth of the mesh's size count as one place (`places`).
- **The simplifier: meshoptimizer**, what Godot uses too, in Rust: the crate `meshopt-pure` 1.3 (MIT, no dependencies), so no C++ compiler is needed and it builds for the browser. On the
  chess set's 15 meshes it gave the same triangles and errors as the C++, to the bit, as fast. It's young (first published in October 2026), so its version is pinned and one
  function calls it (okami-asset `mesh/levels.rs`).
  It collapses edges, the cheapest first, by Garland and Heckbert's quadrics (1997), and only onto vertices that are there already, which is why one set of vertices will do.

The compiled `.mesh` gets a table (version 3), and the front end the same, for blocks that choose:

```rust
pub struct Mesh { /* ... */ pub levels: Vec<MeshLevel> }        // finest first, never empty
pub struct MeshLevel { pub indices: Range<u32>, pub error: f32 } // the first's error is 0
```

`MeshGeometry` made in code (CSG objects, `Mesh::insert`) has one level, unless it asks (`with_levels()`). A setting turns levels off for a file (`levels = false` in `<file>.glb.toml`).

## 4. Choosing one

**By error on the screen, not distance**: the coarsest level whose error is less than a pixel.

```text
pixels = error × scale × (height / 2 × projection[1][1]) / distance
```

`scale` is the entity's largest, `distance` from the eye to the nearest point of the mesh's box (an orthographic camera: no distance). So nobody
sets distances mesh by mesh, and the lens (a sniper's scope), the window's size and a tree painted 1.2 times as big are all right by themselves.

- **No blending, no memory.** A change of less than a pixel needs no fade. And as the choice depends only on this frame, the editor (which
  draws only when something changes), a picture test and a step gone back to all get the same picture. Nothing flickers at a border for
  long enough to see: both sides of it are about a pixel from right at most.
- **For each view its own**: the four panes of the editor, a mirror, a second player.
- **A shadow uses the level of the view it's for**, never the light's: terrain showed why ([terrain](terrain.md) §5). If what casts the shadow isn't what's in the picture, a surface
  shades itself in specks. `FrameInfo::seen_from` says already which camera that is. Later, far cascades may go coarser, up to what their bias hides.
- **Picking, the outline and wireframes** draw what the picture draws: same view, same level. The wireframe view is then the first way to *see* it work.
- **Collision isn't touched**: it has the mesh itself, at every distance, as the terrain's has.

One setting, as terrain has, and a profile can change it:

```toml
# config/render.toml
[meshes]
detail = 1.0      # 2: half a pixel off; 0.5: two pixels, for a slow machine; 0: every mesh as it is
smallest = 1.0    # what's smaller on the screen, in pixels, isn't drawn; 0: everything is
```

`smallest` goes by an entity's box. It's nearly free to ask, and in a big scene it leaves out more draws than anything else here.

## 5. In the renderer

Little moves. `Visibility` already says which frustums see an entity; a batch already has instances per frustum.

- **`MeshBackend`** keeps one vertex buffer and one index buffer, as now, and the table of levels.
- **`MeshPrep`, `SkinnedPrep`**: a batch's key gets the level beside the mesh. An entity is pushed once for each *different* level its frustums
  want, with those frustums' bits: nearly always once. Then `draw_indexed(level.indices, …)`. The passes don't know.
- **Draw calls** grow: what was one batch of 1,600 bishops is five, one for each level in sight. At most the number of levels a mesh, never one an entity.
- **`smallest`** is `Visibility`'s, which sets the masks.
- **Seeing it**: a visualizer *Mesh levels* in the Debugging tab: each mesh in the colour of its level (the owner: "Is it possible to color the meshes?"), green as it is, then yellow, orange, red and violet,
  shaded as it was; cyan a card standing in for something nearer (a sprite with a range of its own that starts somewhere). `okami_tint` in every shader that has `okami_fade`, on in pipelines of their own (`Look::Tinted`). Terrain, text and hand-written shaders stay as they are. Not built yet: the number of triangles drawn, and a slider through a mesh's
  levels in the inspector's preview.

## 6. Visible ranges

```toml
[[entity]]
name = "oak"                      # trees/oak.prefab.toml

[[entity]]
name = "near"
parent = "oak"
[entity.VisibleRange]
to = 60.0                         # metres
# ... trunk and leaves under it, each mesh with its own levels too

[[entity]]
name = "card"
parent = "oak"
[entity.VisibleRange]
from = 60.0
to = 600.0                        # nothing at all from there on; 0 (or left out): no end
[entity.SpriteDraw]
```

- **It covers what's under it**, as `Hidden` and `Layer` do, and like `Hidden` it's only for the eye: what's out of range is still simulated, heard and solid.
- **Measured from the parent**, so the two sides of a change agree where it is, and times its scale, the lens (against a 60° one) and the project's `detail`.
  `detail = 0` is everything at its finest, so as if all were right here. An orthographic camera is as far away as a 60° one that shows as much. Without a parent: from itself.
- **Under several, all have to hold**: a house's furniture from 20 m, a cup on its table from 5.
- **Every kind of drawing** (meshes, sprites, text, particles, terrain) gets it for nothing: `Visibility` takes the frustum's bit away.
- **A card casts no shadow**, as no sprite does: a tree's goes with its swap. So swap past the shadows' `distance`, or give the far side a simple mesh.
- **Seeing it**: a selected entity's range is drawn in the scene editor as rings round what it's measured from. The editor's own view goes by ranges too.
- **Its cost**: each entity looks up through its parents for ranges, each frame, only in a scene that has any.
- **These changes can be seen**, unlike a level's, so they're **faded** (built; the owner asked for it, 2027-01-01): `fade`, a part of the distance, 0.1 if left out: what ends at 60 m goes
  between 57 and 63. 0 switches at once. Both sides of a swap are drawn there, each on its own pixels of one pattern (*dithering*, as Unity and Bevy do), so together they're always whole: give both the same `fade`.
  It depends on the distance alone, never on time, so nothing is remembered and the editor shows what the game does. Without TAA, which okami hasn't got, it's a little grainy close up.
- **How** (`Fade`, `fade.wgsl`): 1 to 127 of 128 steps, coming or going, in the high byte of an instance's `entity` (so an ID has 24 bits), and `okami_fade` in every generated shader but the
  terrain's and the sky's. It discards only in pipelines of their own (`Pipelines::fading`), since a shader that can `discard` keeps a GPU from skipping hidden pixels: what isn't fading costs
  nothing more. Those are made when a material first fades. The shadow fades by the same steps, and the shadow map's filter smooths it. A click is on the side there's more of.
- **What can't fade** (terrain, ground cover, particles, a hand-written shader that doesn't call `okami_fade`) switches in the middle.

## 7. Billboards

The owner (2027-01-01): "could we have automatic billboard generation in the content builder for meshes that request it? We should be allow to choose between a single view (e.g., front), or multiple
views (e.g., front, sides, back, maybe top)." **A prefab asks**, not a mesh (the owner's choice): what's far away is usually several meshes, and a mesh doesn't know its material.

```toml
[generators.wood.nodes]                 # a generator of prefabs (scene-generators.md)
tree = { op = "with_billboard", prefab = { op = "prefab", path = "prefabs/tree.prefab.toml" }, from = 30.0 }
```

- **What comes out** is a prefab of two halves with matching ranges: the one given up to `from` metres, a flat card from there on. It's placed as any other.
- **`views`**: `front` (one picture, whichever way it's seen from: for a tree, round enough), `four` (front, right, back and left; the default) or `eight` (and the corners between: the picture is at most 22.5° off instead of 45°, for twice the texture).
- **`top = true`**, with any of them: from above too, lying flat, for when it's looked down on by more than 45° (the owner asked for eight views, and the top apart, 2027-01-02).
  The card always stands facing the camera; the picture is the side nearest to it, by how the thing is turned.
- **`size`**: texels along a view's longer side, 16 to 1024, 256 if left out. All of them side by side are at most 8192, what every GPU takes.
- **It's lit by the scene**, not as it was when drawn: the pictures are of its colour and of which way its surface faces, in the thing's own space.
- **How**: on the CPU, in the build, so nothing needs a GPU (`import/capture.rs`: orthographic, 2 × 2 samples a texel, each material's graph evaluated there as textures' are; `import/billboard.rs`: what a prefab
  shows, and the card's textures, material and `SpriteDraw { billboard = "upright", views, top }`). The smaller sizes of the picture keep how much of it is covered, or a tree would thin out far away.
  Cards of the same prefab are drawn once: a wood of 900 trees has one.
- **Of a material** it keeps the colour, normals and holes. A function in WGSL can't run there: a shading model (one with `base_color` and `normal` inputs) is understood, others are an error that names it.
- **Not kept**: shine (a card is lit as `lambert` does), what moves (a picture is of the thing at rest), sprites, text and particles in the prefab, and what's blended by adding. A card casts no shadow (§6).
- The example is `wood`; its test draws cabins turned each way as cards and as meshes, and wants them alike.

## 8. Woods

A painted tree is an entity ([terrain-brushes](terrain-brushes.md) §6). Levels make its triangles cheap, not the entity: its transform, box and instance still cost the CPU, every frame for
the instance. So **measure**: a wood of 10,000 and 100,000 trees. If the CPU is still what's slow, far trees can go the way of ground cover: the terrain's
`Points` uploaded as they are, a compute shader choosing and culling them, and an entity only for trees near by or changed by hand. The table of levels is plain data so that a shader can choose by it too.

**Measured** (2027-01-02, `cargo run --release -p okami-examples --example woods`; 4 cores in the cloud and no GPU, so what drawing costs isn't known, and is left out of the numbers:
the tone mapping and HDR passes, where software drawing waits). The CPU's milliseconds a frame, sim and renderer together. *Before*: when everything was gone through each step. *New things*: with an
entity spawned in every frame.

| Trees | A tree is | Entities | Before | Still | Turning | New things |
|---|---|---|---|---|---|---|
| 1,000 | 1 mesh | 1,005 | 7 | 3 | 4 | 4 |
| 1,000 | 5 meshes and a card | 9,005 | 21 | 6 | 6 | 6 |
| 10,000 | 1 mesh | 10,005 | 19 | 4 | 4 | 5 |
| 10,000 | 5 meshes and a card | 90,005 | 173 | 10 | 10 | 19 |
| 100,000 | 1 mesh | 100,005 | 170 | 18 | 21 | 23 |
| 100,000 | 5 meshes and a card | 900,005 | 1,763 | 83 | 86 | 154 |

- **It went by entities, not trees**: a painted tree of five meshes with a card is nine of them (its own, "or card", "model", "card", and the meshes). Most of it was done again though nothing moved.
- So (owner, 2027-01-02) **work is skipped for what hasn't changed**, in every scene, and trees stay entities:
  - a query keeps its list until what it asks about is added to or taken from an entity (`SparseSet::shape`), then is listed again, queries side by side;
  - `PropagateTransforms` goes through what moved and what's under it;
  - `Visibility` keeps a list of what may be drawn (`Everything`), looks only at what a frustum's walk hits, and works out a range once a frame, not for each thing under it.
- **What's left** is mostly `Visibility`: entities with no box (a tree's three that only hold others) aren't culled, so they're gone through every frame; then the renderer's prep blocks, asking of each mesh
  whether it's seen. A new entity has the lists made again.
- **Loading** stopped everything while the trees were made, all in one step: 0.5 s for 10,000 trees of nine entities, 7 s for 100,000. So now (`Later`, brush/elements.rs) **many are made over several steps, those nearest
  the camera first**: 2,000 entities a step (222 of those trees), or a twentieth of all there are if that's more. 50 points or fewer are always made at once. Measured the same way, steps while loading:

| Trees | A tree is | Steps | One takes, most often | The longest | Together |
|---|---|---|---|---|---|
| 10,000 | 1 mesh | 5 | 18 | 19 | 0.1 s |
| 10,000 | 5 meshes and a card | 37 | 25 | 51 | 1.0 s |
| 100,000 | 1 mesh | 39 | 38 | 81 | 1.7 s |
| 100,000 | 5 meshes and a card | 84 | 58 | 412 | 8.8 s |

  - **The ground and what's near are there from the first step**, colliders too; the wood fills in outwards. A game that mustn't show it covers it with a loading screen of its own.
  - **What's put off is in the world** (in `Heard`), so a snapshot goes back to it, and a count of entities, not a clock, says how many a step.
  - **Played with others**, each program makes its own trees, and nothing of them is sent. In a scene for several players (two `PlayedBy` or more) those nearest *any* of them come first, also round one nobody plays yet:
    the host says what's run into, so it must have the trees round the others as soon as they do, and who joins has the same order. The programs don't begin at the same moment, so for a while one has trees the other hasn't,
    but far from every player. A client steps several times a tick, and only the first of those makes any (test: `wood_together`, a host and a guest over the real network).
  - **Edited meanwhile** (a tree painted, moved, erased) the points are gone through again, and come out as if all had been made at once.
  - **A twentieth, not always 2,000**: a step in which something new comes costs by all there are, so a steady 2,000 would take 100,000 big trees several times as long in all. That's what the longest steps are, at the end.

Ground cover itself can use its mesh's levels: two indirect draws a kind, near and far.

## 9. Steps

1. **Levels in the build** (built): the simplifier, `.mesh` version 3, `Mesh::levels`. *Done when:* every level of the chess set passes `check`, its error grows from level to level, and building
   it takes at most a few seconds more.
2. **Choosing** (built): §4 and §5, `[meshes]` in Renderer Settings, the visualizer, an example (`lod`: a field of one model). *Done when:* with levels and without, the example's picture is the same within
   a small limit, its shadows have no specks, and it draws under a tenth of the triangles. Other examples' golden images are looked at again.
3. **`VisibleRange`** (built, and its fade; the example `visible_range`. okami-demos' trees don't use it yet). *Done when:* a tree changes at the same place for its picture and its shadow.
4. **Billboards** (built, §7).
5. **Woods, measured** (§8), and ground cover's levels.

**Measured** (the `lod` example, 900 knots of 24,576 triangles, 640 × 360): 323,330 of 20,496,386 triangles drawn for the camera, 1/63, and under a tenth in every cascade. 0.2% of
the pixels have a colour that isn't within a pixel of there in the picture with every triangle.

The `chess` example through its camera, 1600 × 900: 1.3% of the pixels differ by more than 8 of 255 from the picture with every triangle, 0.14% by more than 32.

## 10. Open

- **O1. Levels per mesh, or clusters?** Decided (owner, 2027-01-01): levels per mesh, made automatically (§2).
- **O2. meshoptimizer, or our own simplifier?** meshoptimizer, in its Rust port (the owner asked for one, 2027-01-01). Our own is a good thing to learn from, as the BVH and GJK were, but what's hard
  is the rest: seams in the UVs, hard edges, borders, slivers. It could come behind the same function.
- **O3 (built so, the owner may still say otherwise). Ranges in metres, or by size on the screen** (Unity's way: "from 10% of the height down")? Proposed: metres, as ground cover's `distance`: easier to picture, and the lens and scale are counted in.
- **O4. Fading at a range's ends?** Decided (owner, 2027-01-01): yes, §6.
- **O5. Levels made by hand** (a modeller's own `_LOD1`): `VisibleRange` does it. Reading them from a glTF's names, or its `MSFT_lod`, when someone has such a file.
- **O6. CSG objects**: few triangles, and changed while editing. One level, unless it's measured to matter.
