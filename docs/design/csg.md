# CSG objects and face brushes

Decided, 2026-12-24; steps 1–5 built; brush mode and editing geometry decided (§9). Level geometry built from simple solids combined
(union, subtract, intersect), each face of the result finished by a **face
brush**: at first a material, later anything a brush type makes. Made at
run time, in the sim, Play and the editor, as voxel grids are.

## Owner's brief (2026-12-24)

"You can apply brushes to faces of a csg object, brushes can be many
things, but we can start out by just allowing a brush to be a material that
gets applied to the surface. By default, a CSG entity will generate a set of
triangles for itself from the CSG and then put that geometry into an
entity. Brushes can specify whether they want triangles created for the
face and what material to use."

## Decisions (owner, 2026-12-24)

1. They're called **face brushes**: the brush-type system okami has
   ([brushes](brushes.md), [content-brushes](content-brushes.md)), with
   CSG faces as a third kind of input beside voxel and pixel cells.
2. **Boxes and wedges** to start. No cylinders or spheres: those are
   better as meshes.
3. **Made at run time** from the primitives, everywhere (sim, Play,
   editor); nothing baked into content.
4. **A collider by default**, from the solid's triangles. Opting faces out
   can come later.
5. **Face brushes inline** in the scene file to start; named sets in
   content later. *(Since 2026-12-30: a numbered palette in the object's
   `BrushSets`, its children's faces numbers of it: [data-and-brushes](data-and-brushes.md)
   §4. Examples below are as they're written now.)*
6. **No nesting**: a primitive is a box or a wedge, never a CSG object.
7. **Subtractions always after unions**, whatever the children's order
   (as Hammer's carving). Intersections come between the two: unions,
   then intersections, then subtractions, each in child order.

## 1. Words

- **CSG object**: an entity with a `Csg` component; its solid is its
  primitives combined.
- **Primitive** (a *piece* in the code): a child entity of a CSG object with a
  `Csg` of its own, how it combines (`op`), and its shape as mesh data, placed by
  its `Transform`. (Until 2026-12-30 a `CsgShape` with a box, wedge or mesh.)
- **Face**: one face of a primitive, by name (`top`, `slope`, …). After
  CSG, a face of the solid is a set of polygons that all came from the same
  primitive face: it keeps its identity while the shapes around it change.
- **Face brush type**: Rust, given its properties and a face, says what to
  make (triangles with a material, later trims, decals, props).
- **Face brush**: a use of a type with properties: `stone` is the
  `material` type with `material = "…stone.material"`.

## 2. In the file

```toml
[[entity]]
name = "room"
[entity.Transform]
translation = [0, 0, 0]
[entity.Csg]
brush = 1
[entity.BrushSets]
palette.1 = { type = "material", material = "materials/stone.material.toml" }
palette.2 = { type = "material", material = "materials/grass.material.toml" }
palette.3 = { type = "material", material = "materials/planks.material.toml", uv = { scale = 0.5 } }

[[entity]]
name = "floor"
parent = "room"
[entity.Transform]
translation = [0, -0.5, 0]
[entity.Csg]
[entity.Points]
positions = [[-5, -0.5, -5], [5, -0.5, -5], ...]
[entity.EdgeTopology]
edges = [[6, 7], [7, 3], ...]
[entity.FaceTopology]
faces = [[0, 2, 4, 6], ...]
names = ["top", ...]
brush = [2, 0, 0, 0, 0, 0]

[[entity]]
name = "doorway"
parent = "room"
[entity.Csg]
op = "subtract"
# its Points, EdgeTopology and FaceTopology

[[entity]]
name = "ramp"
parent = "room"
[entity.Csg]
# likewise, `brush` 3 at the face named "slope"
```

- **`Csg`** (the object): `brush`, the number of every face that has none, in
  the `palette` of the `BrushSets` beside it, its face brushes by number; `grid` (snap, default 1/64): what positions are rounded to before
  CSG, so edits come out the same each time.
- **A primitive**: `Csg { op }` (`union`, the default; `subtract`;
  `intersect`) and mesh data ([data-and-brushes](data-and-brushes.md) §2), a
  palette number per face in its `brush` array. Applied
  unions first, then intersections, then subtractions (decision 7), each
  in child order.
  A subtracted primitive's faces finish the hole it cuts (turned inside
  out): a subtract's `brush` numbers are the hole's.
- **Shapes the editor starts one from**, centred on their entity, with these
  names for their faces:
  - `box { size }`: faces `top`, `bottom`, `left`, `right` (−x, +x),
    `front`, `back` (+z, −z).
  - `wedge { size }`: a box with its top edge at the front dropped to the
    bottom, a ramp up towards −z. Faces `bottom`, `back`, `slope`,
    `left`, `right`.
- **Face brushes in the object's palette**, as above (decision 5). Named sets (a
  generator's `face_brushes` output, as content brushes' `brushes`) later.

## 3. The geometry

okami-geometry, plain data (glam), no ECS:

- A primitive is **its faces as convex polygons** (6 for a box, 5 for a
  wedge; two triangles for one that snapping bends), each tagged with its
  face's id `(primitive, face)`, in the CSG
  object's space (the primitive's `Transform` relative to the object).
- **Polygons and BSPs**: each primitive's faces cut by the BSPs of the
  others, and kept where there's solid on one side alone (first built
  with csg.js's clipping of one solid by another; see "Closed, and
  always finished"). **f64**, positions snapped to the
  object's `grid`, a plane epsilon; split polygons keep their face id, so
  every output polygon knows the face it came from.
- Output: `CsgSolid { faces: Vec<SolidFace> }`, a `SolidFace` per face id
  with its polygons, plane and area; `triangulate()` (fans: the polygons
  are convex), and T-junctions mended between neighbouring polygons
  (cracks show otherwise).
- Deterministic: the same primitives make the same polygons, in the same
  order.

## 4. Face brushes (okami-sim)

(As planned at first. Since 2026-12-30 faces are data like grids, on their
runtime: [data-and-brushes](data-and-brushes.md) §3, §4. Below, `csg keeper` is
now `face keeper`, `face brushes`, `csg meshes` and `csg collider`, and
`CsgMade` is `BrushMade` with `MadeKey::Face` or `AllFaces`.)

(`CsgShape`, below and in the steps as built, is what a primitive was until
2026-12-30.)

The brush runtime as voxel grids have it, with faces for cells:

```text
 Csg + CsgShape children ──▶ csg keeper ── FaceEvent per face ──▶ face brushes (collector)
   (Changed<…>, Transforms)     builds the solid                       by type ▼
                                                                face brush type blocks
                                                                       │ Made { csg, key, entities }
                              brush spawner (the voxel brushes') ◀─────┘
```

- **`csg keeper`**: watches `Csg`, `CsgShape` and the primitives'
  `Transform`s (`Changed`), rebuilds an object's solid when one of them
  changed (the whole object: CSG isn't local), and sends a **`FaceEvent`**
  per face: `Create`, `Remove`, or `Changed` (its polygons moved), with the
  object, the face id, its polygons and plane, and its brush (the face's,
  else the object's).
- **Face brush types**: `Game::face_brush_type::<P>(name, make)` with
  `make(&P, &FaceEvent) -> Vec<MadeEntity>`, like `pixel_brush_type`. The
  engine registers **`material`**: properties `material`, `emit` (make
  triangles: default true), `uv` (below). A face with no brush is drawn
  with the default material (the checker), so nothing goes missing.
- **One mesh per material, not per face**: per object, the `material`
  faces with the same material and `emit` are merged into one mesh (a
  draw call per material). So the engine's `material` type is handled by
  the keeper itself (a built-in, like a chunk generator), and only game
  types go through blocks per face. Each mesh an entity under the object,
  marked `BrushMade { key: MadeKey::Material(..) }`.
- **The collider**: every face's triangles (emitted or not: decision 4)
  as one triangle mesh, on an entity under the object.
- Meshes and the collider's triangles are **assets made at run time**:
  inserted into the registry (`Resource<Mesh>` made in code, as skeletons
  are with `Inserts`) and released when the object is rebuilt or goes.
- **`CsgBlocks`**, a composite in the sim's, the play's and the editor's
  Parallel phase (`in_editor`), as `BrushBlocks`.

### UVs

Planar, Hammer-style: each face projected on its plane, aligned to world
axes (the dominant axis of its normal), so textures stay continuous across
faces and edits. `uv = { scale, offset, rotation }` on the brush (scale in
world units per texture repeat). Triplanar is a material's choice instead.
Tangents from the projection, for normal maps.

## 5. What's new elsewhere

- **okami-geometry**: `Csg` building (§3).
- **A triangle-mesh collider component**: `Collider`'s shapes are box,
  sphere and capsule; the CSG collider needs one naming a triangle-mesh
  asset (the collision world has `NodeCollider::Asset` and `TriangleMesh`
  already). Likely `ColliderShape::Mesh { mesh }`, useful for imported
  meshes too.
- **Meshes made in code** at run time: `Inserts<Mesh>` in content, as for
  skeletons.

## 6. The editor

- A CSG object's primitives in the Scene panel like any children: add a
  box or wedge (right-click ▸ Add Entity ▸ CSG ▸ Box / Wedge, under the
  object), reorder (the order within each kind of operation), the gizmo moves, turns and
  scales them; a subtract or intersect primitive drawn as a wireframe
  (debug drawing) when selected, since it has no faces of its own.
- **Face mode** (a key, like B for painting; built without the mode: a
  click on the object picks both, see "As built (step 5)"; replaced by
  brush mode's geometry editing, §9): a click picks a face: the
  ray against the object's solid on the CPU (the ID pass knows entities,
  not faces). The face is outlined; its brush in Properties, edited into
  the primitive's `faces`.
- A material dropped on a face sets its brush (`material` type); the Brush
  Palette shows face brushes (§8 question 1).

## 7. Steps

1. **okami-geometry CSG**: planes, polygons, BSP, union / subtract /
   intersect of boxes and wedges, face ids kept, snapping, triangulation,
   T-junctions; tests (volumes, face areas, ids after cuts, determinism).
2. **The runtime**: `Csg`/`CsgShape` components, `csg keeper`, the
   `material` face brush (meshes per material, planar UVs), meshes made in
   code, the default material; an example (`okami-examples`: a room with a
   doorway and a ramp) and its golden image.
3. **Collision**: the triangle-mesh collider, made for every object; a
   kinematic body walks the example's ramp.
4. **Game face brush types** (`Game::face_brush_type`) through the
   collector and the spawner.
5. **The editor**: adding primitives, picking faces, dropping materials,
   wireframes for subtract and intersect. Built: see "As built (step 5)".

## As built (step 1, okami-geometry `csg.rs`)

- `CsgPrimitive { id, shape: PrimitiveShape::{Box, Wedge} { size },
  transform, op: CsgOp }`, `PrimitiveShape::face_names()` / `face(name)`;
  `CsgSolid::build(&primitives, grid)` → `polygons` (`CsgPolygon {
  vertices, plane, face: FaceId { primitive, face } }`), `faces()` (by
  face id), `triangles()` (`CsgTriangle`), `volume()`.
- An arena BSP per primitive (nodes in a `Vec`, explicit stacks), f64,
  on a plane within 1e-9 when corners are snapped, `PLANE_EPSILON` (1e-6,
  as transforms are f32s) when they aren't. Faces oriented away from the primitive's
  middle, so a mirroring transform works; a primitive with no volume or
  not finite is left out; no union: empty.
- **Always done** (2026-12-29): a node keeps the polygon it has its plane
  from without testing it, so a tree of `n` polygons ends; one a hair off
  its own plane went from child to child for ever. And a primitive whose
  faces the `grid` would bend (a tilted box's) isn't snapped to it, so it
  keeps its size; what it touches is built with it at `PLANE_EPSILON`.
- **Only what's near is split** (2026-12-24): a BSP plane is infinite,
  so csg.js splits every polygon a primitive's plane crosses, however far
  away (a post on a floor's corner cut its bottom and sides). Each tree
  keeps the box round its primitive (`Bsp::bounds`): a polygon clear of it
  (`BOX_MARGIN`, 1e-4) is wholly outside, whole, without going through the
  tree. One the tree cuts into pieces that are all alike is kept whole too.
- **Closed, and always finished** (2026-12-30). Two bugs and what they
  taught:
  - *It never ended* on some turned boxes: snapping a turned quad's corners
    bends it off its own plane, the tree cut it by that plane, and its
    pieces, having the same plane, again for ever. Now what
    snapping would bend isn't snapped (above); a face that isn't flat all
    the same is split into two triangles, along the diagonal that bulges
    out, so a box stays convex (a mesh's face: its triangles), all with the
    face's `FaceId`; and `Bsp::new` always keeps the polygon that gave a
    node its plane there, so it ends for any polygons.
  - *Gaps*, and at times the wrong shape. As in csg.js, each operation
    added B's polygons to the tree of A. A leaf of A's tree wholly inside B
    gets no polygon, so it went on saying outside, and the next operation
    was wrong there: a box cut away entirely, then cut again, left faces.
    Building the tree anew each time mended nearly all, but a solid made so
    far is only right to a rounding, and one sliver on the wrong side of a
    plane turned a whole region inside out. So only primitives have trees
    (`boundary`): each face is cut by every other primitive near it, and a
    piece is surface where the solid is on one side of it alone. Where
    several primitives have a face there, it's that of the last to make it
    surface, as before (a hole's ceiling in the plane of a buried box's top
    is the cutter's).
  - What follows keeps it closed: a vertex is dropped from every polygon
    that has it or none (`drop_straight`), and corners two faces at a
    shallow angle put a little apart are stitched (`stitch`, up to 1e-3,
    open sides only; needed about once in 20,000 unsnapped solids). Of
    160,000 random solids one, of boxes turned by under a degree, still had
    a gap; mesh data can say so (an edge with a face on one side).
  - Twice as fast on a wall of 300 overlapping boxes, the same on a floor
    with 400 posts.
- **Islands** (2026-12-24): primitives whose boxes touch (directly or
  through others) make an island; islands never meet, so each is built
  alone (`CsgSolid::build_cached`) and its solid kept in a `CsgCache`
  (the island's primitives, the grid, its polygons): a build makes again
  only the islands whose primitives changed (moving a box rebuilds its
  island and the one it joins or leaves). An object with an intersecting
  primitive is one island (an intersection takes away everything outside
  it). The composer keeps a cache per object; the editor reads what it made. A level where everything
  touches one floor is one island: chunks (cutting the solid by a grid of
  boxes, csg's locality making each chunk exact) are the next step if
  such levels get slow, and would cut their meshes for culling too.
- Closing (`csg_faces::close`): vertices welded (1e-6), then every vertex
  lying on another polygon's edge inserted into it (looked for in a grid),
  then what's still open stitched.
- **One polygon per face** (`csg_faces`, 2026-12-24): the BSP cuts a face
  along the planes of everything near it, wherever they reach, and never
  joins the pieces again (the courtyard's floor top was 54 pieces, the
  whole object 1009 polygons and 2278 triangles). Once closed, each
  face's pieces are merged: the edges two pieces share appear once each
  way and cancel; what's left is traced into loops (the face on the left,
  turning furthest left where loops touch at a point), loops sorted into
  outlines (anticlockwise) and holes (clockwise, each in the smallest
  outline around it). Then vertices along straight stretches are dropped,
  but where they're a corner of a neighbour. A `CsgPolygon` is then a region of
  a face, convex or not, with `holes`. A merge whose triangles don't
  cover the pieces' area keeps the pieces. The courtyard: 85 polygons,
  288 triangles, the floor's top one polygon with 5 holes.
- Triangulation: the `earcut` crate (Mapbox's, outlines with holes),
  then any triangle with a ring's vertex along an edge split there (earcut
  drops vertices on straight stretches; neighbours need them: no cracks),
  none of zero area.
- Tests: volumes of union, subtract, intersect; a wedge's slope; a hole's
  faces are the cutter's, facing into it; subtractions after unions
  whatever the order; T-junctions mended (every edge meets its reverse);
  turned, mirrored, snapped; nothing to build; determinism; 60 boxes;
  2,000 random solids closed, and solid just where their shapes say.

## As built (step 2, okami-sim `csg.rs`)

- Components `Csg { brush, grid }` and `CsgShape { shape, op, faces }`
  (registered; `shape = { box = { size } }` or `{ wedge = { size } }`,
  `op` `union`/`intersect`/`subtract`). Face brushes are
  `FaceBrush::Material(MaterialBrush { material, emit, uv: FaceUv {
  scale, offset, rotation } })`, written `{ type = "material", ... }`.
- (Six blocks since 2026-12-30, `CsgBlocks`: [data-and-brushes](data-and-brushes.md) §4.)
  **One block, `csg keeper`** (`CsgKeeper`), not yet a `CsgBlocks`
  composite: game face brush types (step 4) will add the collector and a
  block per type beside it. It's in `SimParallel` and in
  `editor_blocks` (`in_editor`), so the sim, Play and the editor all make
  CSG objects.
- When it rebuilds: an object's `Csg` set or removed, or one of its
  primitives' `CsgShape`, `Transform` or `Parent` changes. It remembers
  which object each primitive went into, so a primitive removed or moved
  to another parent rebuilds the old object as well. A primitive is a
  **direct** child with a `CsgShape` (decision 6: no nesting).
- What it makes: per object, the triangles grouped by material (by path;
  no brush or no material means the engine's default checker). Each group
  becomes a `Mesh` inserted into the registry under
  `csg:<object>/<build>/<n>` (a new path every build, since `insert`
  keeps the first) and drawn by an entity under the object:
  `Transform::IDENTITY`, `MeshDraw`, `CsgMade { object }`. A rebuild
  despawns those entities and makes new ones; the old meshes are released
  once their `MeshDraw`s go. Flat shading: three vertices per triangle.
  Tangents come from the UVs.
- **UVs are object-aligned**, not world-aligned as §4 said. They are
  projected along the object's axis nearest the face's normal, so moving
  or turning the object carries its textures with it, and moving a
  primitive keeps them continuous. `uv.scale` is object units per
  repeat; v runs down.
- **Assets reach content through the keeper's outboxes**: a
  `ContentPort::from_fn` queues the registry's requests, and the keeper
  sends them through `Outbox<LoadRequest<Mesh>>` (requests
  `Mesh::LOAD`) and `Outbox<LoadRequest<Material>>` (the default
  material). Content's mesh loader passes inserts on to the renderer as
  `Loaded<Mesh>`. These are links in the graph, not a `MailSender`, and
  no `Inserts<Mesh>` was needed, since the mesh importer's `Load`
  already passes inserts on.
- Dumps (`dump_scene`) leave out `CsgMade` entities: loading the dump
  makes them again from the object, and their meshes' `csg:` paths can't
  be loaded from a file.
- The `csg` example (okami-examples) is a room: a floor, two walls, a
  doorway with a plank sill and a window cut out, and a ramp up to a
  landing. It has a golden image. `tests/csg.rs` checks that the mesh is
  made, made again only when a primitive moves, and gone once the
  object's `Csg` is removed.

## As built (step 3: the collider)

- The keeper makes the collider with the meshes: every face's triangles
  (also those whose brush has `emit = false`), welded into one indexed
  mesh, inserted as a `CollisionMesh` (`csg:<object>/<build>/collider`,
  sent to content through `Outbox<LoadRequest<CollisionMesh>>`). It sits
  on its own entity under the object (`Collider { shape: Mesh, layers,
  mask }`, `CsgMade`), made again with the meshes.
- `Csg` has `collision_layers` (default: every one) and `collision_mask` (default: the
  layers' row of the project's matrix), passed on to that `Collider`.
- The object needs a scene above it (a `PrefabInstance` root), like any
  collider.
- `ColliderShape::Mesh` and the `CollisionMesh` asset are described in
  collision.md §8 ("As built for meshes"). The collider visualizer draws
  a mesh's triangle edges.
- Tests (`okami-sim/tests/csg.rs`): rays hit an undrawn top face and the
  floor of a pit cut out; a kinematic capsule falls onto a CSG floor and
  walks up a wedge at the slope's height.

## As built (step 4: the game's face brush types)

- `Game::face_brush_type::<P>(name, make)`, `make(&P, &Face) -> FaceMade`.
  `P` is read from the brush's fields (other than `type`), missing ones
  from `P::default()`. `Face { object, primitive, name, normal,
  triangles, area, centre }` is in the object's space (its triangles,
  counter-clockwise from the front; once a face's polygons, convex).
  `FaceMade { look: Option<MaterialBrush>, entities: Vec<MadeEntity> }`:
  `FaceMade::drawn(brush)`, `hidden()` (not drawn, still collides),
  `default()` (the checker), `.with(entity)`. Its entities go under the
  object (a `parent` naming another of the same face's), marked
  `BrushMade`, and are made again when the face or one beside it changes
  (until 2026-12-30: with the object).
- **No per-type blocks**, unlike the voxel brushes and unlike §4's
  diagram: the keeper calls the types itself, as `ContentBrushes` does
  content brush types. The object is rebuilt whole and its meshes need
  every face's look before they can be built, so a round trip through
  other blocks would add a step of lag. `FaceBrushTypes` (name →
  function) lives in `BrushTypes::faces`, the game's brush registry,
  which already reaches the sim, Play and the editor.
- `FaceBrush` is `Material(MaterialBrush)` or `Game { kind, properties }`,
  read from and written back to a TOML table (`try_from`/`into`):
  `type = "material"` must have only the material brush's fields, and any
  other `type` is the game's. A face naming a type the game doesn't have
  is drawn in the default material, with a warning once per object and type.
- Tests: `okami-sim/tests/csg.rs`'s `a_games_face_brush_type_makes_its_faces`
  (a hidden top with a tuft above its middle, from the type's property;
  an unknown type drawn); `csg.rs`'s parsing test.
- The game's types are listed for editors with their default properties
  (step 5).

## As built (step 5: the editor)

- **No face mode.** A click on a CSG object already finds the face it hit,
  so a separate mode (the plan's §6, a key like B) wasn't needed. The
  click selects the primitive whose face it hit (the ID pass picks the
  object's mesh, `CsgMade`; the pick block builds the object's solid again
  and casts the click's world ray at it, `CsgSolid::raycast`: the nearest
  front-facing polygon) and **that face** too. (Since 2026-12-24 the
  face isn't kept: a click selects the primitive whole, as object mode
  does; geometry edit selects faces. The plumbing below is still there,
  unused by clicks.)
  - The face travels on `PickedFile { face }`, the tab's `SelectionState`
    (`face()`), `picked { face }` and `select { face }` (so the extension
    gives it back when it reconnects).
  - It sits on the active entity's `Selected { face: Option<u8> }` mark
    (`CsgShape::face_index`/`face_name` convert).
  - Any other click or selection drops it.
- **Outlines** (`outline`): a selected primitive is drawn as its shape's
  edges, and its object's subtract and intersect primitives as red and
  blue wireframes (they have no faces of their own). The selected face is
  drawn filled and edged: the polygons of the object's solid that carry
  its `FaceId`, i.e. what's left of it after the cuts, from the object's
  `CsgComposite`.
- **Properties**: the selected face is a section of its own, first,
  `Face: <name>` (`sceneModel.faceModel`):
  - `brush` is a drop-down: `object` (no number: the object's own), each of
    the object's palette, or `make unique` (a copy, for this face alone);
    `type` one of `material` and the game's face brush types.
  - Then the brush's fields. For `material` these are `material`, `emit`,
    `uv.scale`, `uv.offset` and `uv.rotation`. For a game type they are its
    properties. Unwritten fields are dimmed at their defaults.
  - Edits are written into the brush's `palette.<number>` line, for every
    face that has it (`setFaceField`). Dotted keys go inside tables.
    Removing the section takes the brush away. Faces written as one
    `faces = { ... }` table aren't rewritten.
- **The game's face brush types**: `Game::face_brush_type::<P>` now needs
  `P: Serialize` too, and records `P::default()` as a table.
  `OKAMI_DESCRIBE=brush_types` lists them as `face_types` (the content
  types' shape, `grid = "faces"`), read by the extension's `brushTypes.js`
  (`faceTypes`) the first time a face is selected.
- **Adding primitives**: right-click ▸ Add Entity ▸ CSG ▸ Object, Box or
  Wedge. A box or wedge goes under the clicked entity's object, else under
  a new "csg object", standing on the point clicked.
- **Dropping a material on a face** sets that face's brush (`placed
  { face }`). It keeps an existing material brush's other fields.
- Tests:
  - okami-examples' editor test `csg_faces_picked`: a click into a pit
    selects the pit and its `back` face, and a drop names it.
  - okami-geometry's `rays_find_the_face_they_enter`.
  - The extension's `csgFaces.test.js` (reading, writing, the section, a
    drop) and `sceneMenu.test.js`.
- Not yet: the Brush Palette showing face brushes (§8 question 1).


## As built (§9 step 1: brush mode follows the selection)

- `brush { on }` (okami-protocol), apart from `gizmo { mode }`;
  `GizmoMode::Paint` is gone. The page's B and brush button toggle it (W,
  E, R leave it alone), kept in its state (an old `mode = "paint"` read
  as brush on).
- The helper's `paint::brush_grid`: the selected grid, or the grid
  holding what's selected; no fallback to the file's only grid. `paint`,
  `view` (whose left presses are paint's) and `gizmo` (none while
  painting) ask it of the same world.
- `paint_sets { sets, base }`: `base` `voxels`, `pixels` or none. Held
  while the selection is chosen but not yet marked (the scene placed
  again after an edit), so the palette doesn't flash empty.
- The page paints, shows the tools and the badge only with a base; the
  Brush Palette reads "Select a grid to paint." without one. Picking a
  brush there turns brush mode on.
- Not yet: the CSG base (steps 2–3).


## As built (§9 step 2: `Hidden`)

- `okami_ecs::Hidden` beside `Disabled`, and `World::is_hidden(e)` (it or
  an ancestor; cheap when nothing is hidden). Not registered at first; in scene
  files too since 2026-12-31.
- The renderer: `Hidden` is in `RenderSet`; `Visibility` gives hidden
  entities no frustum (`drawn_entities`), so colour, shadows and the ID
  pass leave them out (not picked; their editor icons, sprites on them,
  go too); `Frame` leaves hidden lights out. Nothing else reads it: they
  run and collide as before.
- `MadeKey::Face` (in `BrushMade`) is on what face brush types made, not on
  the object's meshes or collider (`AllFaces`).
- The editor's `hide made` block: brush mode on and a CSG object selected
  (or a primitive of one, found by its place in the file: the selection
  marks come a step after an edit's new scene), those entities
  get `Hidden`; off, or the selection elsewhere, they lose it (only in a
  tab's current scene: an edit's old one, still shown, keeps them).
- No flicker on a rebuild (a gizmo drag, an edit): `hide made` names the
  objects to `face brushes` (`HIDE_BRUSH_MADE`, provided only in the
  editor), which makes their face brushes' entities `Hidden` as it makes
  them. Marking them a step later showed them for a frame or two.
- `paint_sets { base: csg }` with a CSG object selected: the page doesn't
  paint (the gizmo edits the primitives, clicks select) and the palette
  says the geometry is being edited.

## 8. Answered (owner, 2026-12-24)

Inline face brushes first (decision 5); no nesting (decision 6);
subtractions after unions (decision 7).

## 9. Brush mode and editing geometry (decided, owner, 2026-12-24)

Replaces step 5's face picking (no mode: a click selected a primitive and
its face) and the painting tool's choice of grid (the selected one, else
the file's only grid).

### Brush mode is a toggle

**B toggles brush mode**, apart from the gizmo's W/E/T. What it does
depends on the selected **brush base**:

| Selected | Brush mode |
|---|---|
| A voxel or pixel grid (or what one of its brushes made) | The grid's painting tools (placement: click, drag, rectangle, box; replace; erase) and its sets in the Brush Palette, as painting works today |
| A CSG object or one of its primitives | **Geometry editing** (below) |
| Nothing, or anything else | Nothing: clicks select as usual, the palette says "Select a grid or CSG object" |

The grid fallback (the file's only grid) goes: brush mode works on what
is selected and nothing else.

### `Hidden`: drawn no more, still simulated

A new engine component, beside `Disabled`:

- **`Hidden`**: the entity and everything under it **aren't drawn**, and
  **can't be picked** (no clicking what you can't see), but they're
  **simulated** as before: their blocks run, **they collide**.
- **`Disabled`**: not simulated, but **still seen and heard** (owner, 2026-12-31;
  multiplayer.md §3). `Hidden` is silent too. On a scene root it does less: the
  scene's views aren't drawn, and nothing else.

The renderer leaves hidden entities out where it leaves out a disabled
scene (visibility, the ID pass): an entity is hidden if it or an ancestor
has `Hidden`. A scene file can have it (since 2026-12-31); what the editor hides
is never written.

### Geometry editing (a CSG selected, brush mode on)

- **What the face brushes made is hidden**: every entity they made, not
  the object's meshes (a lamp's light, grass tufts) gets `Hidden` while
  brush mode is on, and loses it when it's turned off or the selection
  leaves the object. The meshes (the geometry) stay drawn.
- **Three modes** (owner, 2026-12-24, replacing Shift-click: "kinda
  janky"; at first object mode and one geometry edit, then face and
  vertex mode, owner, 2026-12-24: "I liked the ability to simply drag a
  face without clicking twice"): brush mode on a CSG object is in
  **object mode** (its start), **face mode** or **vertex mode**, chosen
  by three toolbar buttons or cycled by Tab (`csg_edit { mode, xray }`,
  kept per tab by the page). Face and vertex mode are **geometry edit**
  below.
  - **Object mode:** a click selects a whole primitive (the brush), the
    gizmo moves it; only its outline is drawn, no face of it selected or
    filled (owner, 2026-12-24). Outside brush mode a click does exactly
    the same (owner, 2026-12-24); brush mode only hides what the faces'
    brushes made. A face's brush is shown in Properties (`Face: <name>`)
    when face mode selects it, and a selected or hovered
    face is drawn as what's left of it in the solid (its merged polygons,
    outline and holes), not the primitive's whole face.
  - **Geometry edit:** the object selected, not a primitive of it (a
    primitive selected becomes its object, so too one chosen in the Scene
    panel; its box not drawn, its cutters' wireframes are); the gizmo
    on the selected vertices, edges or face (step 5; a face's gizmo moves
    its corners as if they were selected, owner, 2026-12-24, while a drag
    on the face off the gizmo pushes it, below). **Face mode:** a press
    selects the face seen under it, **one face at a time** (Ctrl/Cmd or
    not), and its drag pushes it (below): no box; a click on nothing
    clears it. **Vertex mode** (vertices and edges): a plain click selects
    **a vertex, else an edge** under the pointer; Ctrl/Cmd-click adds to
    (or takes from) the selection, the two mixing; a click on nothing
    clears it. **A left drag is a box of vertices** (the view turns with
    the right button then, as while painting): the vertices inside it,
    in sight, Ctrl/Cmd adding, Ctrl/Cmd+Alt taking away; drawn while it's
    dragged. **X-ray** (owner, 2026-12-24; a toolbar toggle in vertex
    mode, or X; on by default, owner, 2026-12-24): every primitive's vertices and edges drawn faintly, and picked
    by clicks and boxes whether seen or not. Switching mode keeps only
    the new mode's elements. A face is the one seen under the pointer (the ray cast at
    the object's solid; a cutter's only where it cuts); a vertex the nearest
    of any primitive within reach of the pointer, on the object or just
    past its outline, only one in sight (owner, 2026-12-24: faces, vertices
    and edges alike only as seen, a cutter's too, where it can be seen); an
    edge likewise;
    reach is a distance in world units at the vertex's (edge's) depth, so
    nearer ones are easier to hit (owner, 2026-12-24), within a few pixels
    at least and a few dozen at most (X-ray: in sight or not). What a click would pick is always highlighted under the pointer
    (vertex dots, edge lines, a face tint); selected ones are drawn in
    yellow. Shift pans, as everywhere. Leaving geometry edit clears the
    elements.
- **Meshes of no CSG object** (owner, 2027-01-01): brush mode on an entity
  with mesh data of its own (`Points`, and maybe `EdgeTopology` and
  `FaceTopology`) has the same tools in **object, point, edge and face
  mode**, buttons of their own (`#mesh-tools`) or Tab: a click or a box takes only the
  mode's elements (a box of edges: both ends in it, the middle in sight).
  What it has none of can't be chosen (`paint_sets { modes }`). Points and
  lines without faces are always drawn while edited: nothing else shows
  them. X-ray in point and edge mode. Edits needn't leave a solid
  (`MeshData::moved`): only a face left without area is refused; a bent face
  splits, unless the mesh has holes or edges of no face.
- **Push and pull** (step 4, built 2026-12-24; by dragging the face
  itself, owner, 2026-12-24, at first a one-arrow gizmo on the selected
  faces): in face mode a left press on a face (selecting it) and a drag
  past a few pixels moves it along its normal, following the pointer along the
  normal's line (a face seen nearly head-on, where that line hardly moves
  on screen, by dragging up and down instead), snapped to the move snap
  step (the magnet's: the object's `grid` is a rounding before CSG, too
  fine to drag by), resizing its box or wedge: a box's face, or a wedge's bottom, back or
  side, moves its own corners and no others (a wedge's slope tilts with
  its bottom or back, sharing their edges); a wedge's slope grows the
  wedge evenly about its bottom back edge, the slope moving parallel to
  itself (okami-geometry `PrimitiveShape::push`). Drawn live (the
  primitive's `Points` and `Transform` in the editor's world); let go,
  `reshaped { entity, components }`: one edit. A side pulled
  in below 0.01 stops the drag where it last was.
- **Transforming** (vertices and edges built in step 5, 2026-12-24):
  with vertices or edges selected (an edge is its two vertices) the
  gizmo is on their centre, along the world's axes; W moves them, E
  turns them about the centre, R scales them about it, snapped to the
  magnet's steps like any gizmo drag (the object's `grid` is a rounding
  before CSG, too fine to drag by). The first such edit turns a box or
  wedge into a mesh (its corners keep their numbers, so the selection
  stays); every move is settled (bent faces split) and checked, and one
  that would leave no solid keeps the last valid place. Let go:
  `reshaped`. Faces are pushed by dragging them (step 4); **rotating a
  face to tilt it** is still to come. A whole primitive selected moves as
  an entity, as now.
- **Mesh tools** (owner, 2027-01-01; built): what cuts and joins the
  elements selected, one implementation for a CSG object's pieces and
  meshes of their own (okami-geometry `mesh_edit.rs`, on `MeshData`; a
  piece must be a solid after, else the edit is refused). `mesh_tool {
  tool }`, done by `elements`; toolbar buttons (`#element-tools`) and keys,
  each in the modes that select what it needs; what it made is selected;
  one that can't says why (`tool_refused`, a note in the viewport).

  | Tool | Key | On | Does |
  |---|---|---|---|
  | Subdivide | D | edges, a face | A point in the middle of each edge; a face with two of them is cut between them, one with all four (or more) from its middle. A face: as if all its sides were selected |
  | Loop cut | L | an edge | It and every edge across a four-sided face from it cut, all the way round or until a face has other than four sides |
  | Connect | J | points | The faces between them cut, from one to the other; two points of a mesh without faces: a line between them |
  | Extend | P | a point | The next point of a line, a line to it from the one selected, on the way the line went; not for a CSG piece. Drawing a line: *Add Entity ▸ Line*, then P and the gizmo, again and again |
  | Inset | I | a face | A smaller one inside it, as far in all round |
  | Merge | M | points, edges | One point, in their middle |
  | Dissolve | Shift+D | edges, points | Edges between faces in one plane gone, the faces one; points left on a straight side gone |

  Two vertices selected count as the edge between them. New faces take the
  channels (the brush) of the face they came from and are named `f<n>`; new
  points have none.
- **Extrusion** (owner, 2027-01-01; built): a face with another beside it
  in its plane, as a cut's two halves or an inset's inside, moved off that
  plane **stays joined to it by walls** (`MeshData::extrudes`, `extruded`),
  by a push, the gizmo or G alike; the other stays. Moved within its
  plane, turned or scaled, its corners move, as they did. Where it's beside a face
  in another plane that one grows with it and stays flat. Beside a face
  extruded before, the walls between them are shared; level with it isn't
  a mesh (a wall of no height), so a drag holds just before it and goes on
  past it. To join two level faces again: dissolve, before they're moved.
- **Face brushes:** in face mode select a face, then click a tile in the Brush
  Palette, or press the number the user gave it (hovering a tile and
  pressing 1–9, as for grids' brushes; owner, 2026-12-24): the face gets
  that brush (its number in `FaceTopology`'s `brush`), one edit. Ctrl/Cmd-click on a tile
  takes its brush away (back to the object's). Dropping a material on a face still sets it. The selected
  face's brush is also edited in Properties (`Face: <name>`, step 5).
- **The palette's tiles** for a CSG, *as built (2026-12-30;
  [data-and-brushes](data-and-brushes.md) §4, "`BrushSets`")*: the built-in set
  `material brushes` (the materials of the object's own palette; a material dropped
  on a face joins them), then the brush sets the object names, each its
  brushes of the set's types and the types, to begin another. *As first
  thought, not built:* the presets of the face brush sets
  the object names (`sets`, made in content: a
  generator's `face_brushes` output, each preset a name, a type and its
  properties, e.g. "stone floor" = `material` stone at `uv.scale` 2),
  else the game's face brush types (their defaults) and a `material` tile
  per material in the content folder.

### Primitives that aren't boxes: half-edge meshes

Moving a face along its normal keeps a box a box (a resize: `size` and
`translation` written). Anything else (an edge, a vertex, a tilted face)
can't be written as a box or a wedge. (Since 2026-12-30 nothing is: every
primitive is mesh data in the file, as [data-and-brushes](data-and-brushes.md)
§2 has it, and no edit turns one into another. What follows is how it
was decided and first built.) A brush **needn't be convex**, so
the new primitive is a **closed polygon mesh**, kept as a **half-edge
structure** while editing:

```toml
[entity.CsgShape]
shape = { mesh = { vertices = [[-1, 0, -1], [1, 0, -1], ...],
                   faces = [[0, 1, 2, 3], [4, 5, 6, 7], ...],
                   names = ["bottom", "top", ...] } }
faces.top = 1
```

- **In the file:** vertices (in the primitive's space), faces as loops of
  vertex indices (counter-clockwise from outside), and each face's name
  (box and wedge faces keep theirs; new ones are `f<n>`). The half-edge
  structure (twins, next, the faces round a vertex) is built from these
  when editing and in okami-geometry; the file stays plain. (As built:
  okami-geometry's `MeshShape` is the file's form; the checks pair each
  directed edge with its reverse, the half-edges' twins, without keeping
  a half-edge structure: nothing has needed one yet.)
- **A box or wedge turns into a mesh** the first time an edit can't keep
  it one (an edge or vertex moved, a face tilted). Its face names carry
  over, so its face brushes stay.
- **The CSG needs nothing new in kind:** the BSP works on any
  closed solid, convex or not. A mesh primitive is its faces as polygons,
  each keeping its `FaceId` (the face's index).
- **It must stay a solid:** closed, every edge shared by exactly two
  faces, faces not crossing each other. An edit that would break this is
  refused (the gizmo stops at the last valid place). Cheap checks first
  (manifold from the half-edges), the crossing test on the faces touched.
- **Faces bent out of plane** (a vertex of a quad moved off its plane)
  are **split into triangles** along the shortest diagonal (owner,
  2026-12-24). The first keeps the face's name and brush; the others are
  new faces (`f<n>`) given the same brush, written as their own
  `faces.f<n>` lines.
- **Coplanar faces aren't merged** (owner, 2026-12-24): faces that end
  up in one plane stay separate faces (the pieces the BSP cuts one face
  into are merged: §3, "One polygon per face"; different faces never). A line eraser tool, removing the
  edge between two faces, can come later (built, 2027-01-01: Dissolve).

### Steps

1. **Brush mode follows the selection** for grids: the toggle, the
   painting tools only for a selected grid, the palette's empty state.
2. **`Hidden`** (okami-ecs; the renderer's visibility and ID pass;
   inherited), and CSG brush mode hiding what face brushes made.
3. **Element selection** (built, 2026-12-24): face mode's presses picking faces, vertex mode's clicks picking vertices or edges and boxes picking vertices (X-ray: hidden ones too),
   hover and selection drawing; face brushes applied from the palette
   (the automatic tiles).
4. **Push and pull** (built, 2026-12-24): faces of boxes and wedges moved
   along their normals (resizes).
5. **Mesh primitives** (built, 2026-12-24, but tilting faces): the
   `mesh` shape (okami-geometry `PrimitiveShape::Mesh(MeshShape)`,
   okami-sim `ShapeKind::Mesh`), non-convex faces triangulated for the
   BSP, validity checks (`MeshShape::check`: closed and facing one way,
   some volume, no faces crossing), bent faces split (`split_bent`);
   vertices and edges moved, turned and scaled by the gizmo, a mesh's
   faces pushed; boxes and wedges turned into meshes on the first such
   edit; `reshaped` written into the scene by the helper
   (split faces given their face's brush). Faces tilted: not yet.
6. **Face brush sets in content:** the `face_brushes` output and
   `BrushSets.sets` naming them.

### Later

- Extruding a face to the height of the one beside it (the wall between
  them gone).
- Mesh tools on several faces at once (face mode selects one); a bevel.
