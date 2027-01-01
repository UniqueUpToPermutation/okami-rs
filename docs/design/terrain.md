# Terrain

Steps 1 to 3 built (2026-12-31, 2027-01-01): ground on a heightmap, drawn in patches, culled per view; it casts shadows, is picked, and is solid. Next: editing (step 4).

## Owner's brief (2026-12-30)

"I want to build a terrain renderer. I think a reasonable way to do this is to have the renderer submit patches to the GPU,
each patch can be culled by the visibility computation. A patch will be renderered as a point, then the geometry shader will
transform it into a flat subdivided quad. Then afterwards, tesselation will add detail based on a heightmap texture and
distance from the camera and set the vertical position of the output vertices to that heightmap (selecting the appropriate mip)"

**No geometry or tessellation shaders**: wgpu has neither (WebGPU left them out; Metal has no geometry shaders, and tessellates
in another way). Mesh shaders are experimental in wgpu 30 and native only, and okami also runs in the browser. What follows
does the same with a vertex shader, a known technique (CDLOD: Strugar, *Continuous Distance-Dependent Level of Detail for
Rendering Heightmaps*, 2009): a patch is still a point sent to the GPU, and its detail still depends on the distance, but it's
chosen per patch, on the CPU, and smoothed in the vertex shader. Agreed with the owner.

## 1. In a scene

```toml
[entity.TextureCollection]
textures.height = { file = "terrain/hills.heightmap.png", use = "height" }
[entity.Terrain]
material = "terrain/ground.material.toml#ground.material"   # domain = "terrain"
size = [1024.0, 1024.0]   # across (x) and down (z); default 1000 × 1000
height = 160.0            # white's, over black's; default 100
detail = 1.0              # how far each level of detail reaches; at least 1
```

- **`TextureCollection`** (okami-visual `src/textures.rs`) has the heights, as they are in the file until they're changed
  ([terrain-brushes](terrain-brushes.md) §2). A `Terrain` without one beside it isn't drawn.
- **`Terrain`** is a component (okami-visual `src/terrain/`): its middle is at the entity, the heightmap's black at the entity's
  height, all of it moved, turned and scaled by the entity's transform.
- **A heightmap is an asset** (okami-asset `Heightmap`): a grey picture named `<name>.heightmap.png`, 16 bits a pixel (8 make visible
  steps), from 2 × 2, any size the GPU takes a texture of. **Its pixels are vertices**: 1025 × 1025 makes 1024 × 1024 cells. The size
  in the world is the `Terrain`'s. A file is taken by the importer with the longest suffix that fits, so it isn't a texture too.
  From Rust: `Heightmap::from_fn`. How high the ground is somewhere: `TextureCollection::heights()`, then `between(at)`, in cells;
  `edit_heights` changes them.
- **The material** is a graph of the domain `terrain`: `uv` goes 0..1 over the whole terrain, `world_normal` is the ground's per
  pixel, and the rest is as for a mesh. Tiling textures use `world_position`. Not `blend`ed: such a terrain isn't drawn (a warning).
  It has no `offset` output.

## 2. Patches

A patch is **a grid of 32 × 32 quads** (`PATCH`), the same one at every level. At level 0 its vertices are a cell apart, at level
`L`, `2^L` cells, so a level's patch covers four of the one below: a quadtree, whose top is one patch over everything.

**Choosing** (`patches.rs::select`, on the CPU, for each camera): walk down from the top.

- A node whose box is outside the camera's frustum is left out, with everything in it; once one is wholly inside, what's in it isn't
  tested any more. Boxes are as high as the ground in them (`HeightTree`, made when the heightmap loads, and kept right as it's changed).
- A node nearer to the eye than the level below reaches is split into its four children; else it's drawn. A level reaches
  `5 · detail · 32 · 2^L` cells, twice as far as the one below.

**Drawing** (`TerrainPrep`, `prelude.wgsl`): a patch is one instance of 40 bytes (where it is, its level, the eye, where it morphs), all of
them in one instanced draw a terrain. There's no vertex buffer: the vertex shader makes the grid from the vertex's number and reads
the height from the heightmap's mip for the level.

**No cracks and no popping.** Over the last fifth of its reach a level **morphs** into the next: every odd vertex slides onto its even
neighbour, to the height the next level has there. At the end the patch is triangle for triangle what the coarser one would be.
Neighbours meet exactly because:

1. how far a vertex has slid depends only on where it is (level, column, row) and the eye, so two patches of a level agree on their edge;
2. neighbours are at most one level apart, and where they differ, the finer one has slid all the way along that edge (what the
   `5` is for: at least 4.71 is needed);
3. a level's vertices are every other one of the level below (heights are **picked**, not averaged), so no height is made up.

The distance is measured in cells, along the ground and, up, to the whole terrain's highest point (lowest, from below): the same for every
vertex, so a cliff can't break 1. The price: over ground far below the terrain's highest point it draws finer than it needs to.

`patches.rs`'s tests check all of it: each cell drawn once, neighbours' edges the same points, from many eyes and with sizes that aren't
powers of two. The example's `there_are_no_cracks` checks the picture itself.

## 3. Normals

A far patch's vertices are too far apart to light it by. So normals don't come from them: the heightmap's **slopes** are a second texture
(`Rg16Float`, the height's change per cell, with averaged mips), read per pixel. Hills look the same lit from far away as from near, and lighting
doesn't change as patches morph.

## 4. Visibility

The renderer's tree of boxes ([visibility](visibility.md)) has **one box a terrain**, the whole of it: a camera that sees none of it does
nothing. The patches are the quadtree's, tested against the same frustum. Each camera gets its own patches, for its own eye, and so does each shadow map (§5). A `CullCamera`
culls them from elsewhere, but their detail stays the real camera's.

## 5. Where it's drawn

- **The colour pass**, after the scene's other opaque kinds (they hide much of it). It receives shadows, fog and the scene's lights as meshes do.
- **The shadow maps**, a cascade's patches culled by the cascade's frustum but **as fine as the camera's that sees them**, not the light's: what
  casts the shadow is then the ground in the picture, vertex for vertex, and it doesn't shade itself in specks. Its underside is drawn too, so a sun
  below the horizon doesn't shine through. Shadows reach as far as the project's `[shadows] distance` (`config/render.toml`), 30 by default: hills want
  hundreds, and a bigger `map_size` (for scenes with hills alone: a [render profile](render-profiles.md)).
- **The ID pass**, on a click: the scene editor selects a terrain as it does a mesh, a box round all it could fill.

VS Code's preview shows a terrain material on a few hills.

## 6. Collision

```toml
[entity.Collider]
shape = "terrain"   # the ground of the Terrain beside it
```

- **One ground, said once**: the collider takes the heights of the `TextureCollection` and the `size` and `height` of the `Terrain` on its entity, so what's stood on is what's
  drawn. It's set again when they change, and waits for a heightmap still loading. Everything collision does is the same as for any
  collider: characters, rays, clicks, layers, and the entity's transform.
- **`HeightField`** (okami-geometry) is what it is in the collision world: the heightmap's own heights, shared, not copied, and no tree. Which
  cells a query is over is arithmetic: a capsule looks at the few under it, a ray goes from cell to cell, a cast along its path. A cell's two triangles are
  cut as the renderer cuts them, and it answers as a mesh of them would (its test compares the two).
- **The finest level's triangles**, wherever the camera is: what's drawn far away is coarser, so something far off can look a little sunk in or afloat.
- **A surface, with nothing under it**: one can be below it (a cellar, under a hole to come, O2). What has sunk in past its middle is still pushed
  up, not down, as long as it reaches through.
- Not a kinematic body's shape, as a mesh isn't.

VS Code's *Colliders* visualizer draws it as at most 64 lines each way.

## Steps

1. **Heightmaps, patches, culling, an example.** Built. Examples: `cargo run -p okami-visual --example terrain`, `cargo run -p okami-examples -- terrain`.
2. **Shadows and picking** (§5). Built.
3. **Collision** (§6). Built. okami-demos' `terrain` scene walks over it.
4. **Editing in VS Code.** Sculpting, painting materials, foliage: [terrain-brushes](terrain-brushes.md) (its step 1 built: the ground changes while it's drawn, by sections).

## Open

- **O1. Bigger than one texture** (8192 a side on many GPUs): tiles, loaded as the camera nears.
- **O2. Holes** (caves): the material's `discard` cuts the picture; the collider will need to know.
- **O3. A heightmap made by a generator** (a graph's noise, as textures are baked) rather than a picture.
- **O4. Finer than the heightmap** near the eye: a detail height in the material, or `offset`.
