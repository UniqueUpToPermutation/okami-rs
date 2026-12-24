# CSG objects and face brushes

Decided, 2026-12-24; steps 1–4 built. Level geometry built from simple solids combined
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
   content later.
6. **No nesting**: a primitive is a box or a wedge, never a CSG object.
7. **Subtractions always after unions**, whatever the children's order
   (as Hammer's carving). Intersections come between the two: unions,
   then intersections, then subtractions, each in child order.

## 1. Words

- **CSG object**: an entity with a `Csg` component; its solid is its
  primitives combined.
- **Primitive**: a child entity of a CSG object with a `CsgShape`: a box or
  a wedge, placed by its `Transform`, and how it combines (`op`).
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
brush = { type = "material", material = "materials/stone.gen.toml#stone.material" }

[[entity]]
name = "floor"
parent = "room"
[entity.Transform]
translation = [0, -0.5, 0]
[entity.CsgShape]
shape = { box = { size = [10, 1, 10] } }
faces.top = { type = "material", material = "materials/grass.gen.toml#grass.material" }

[[entity]]
name = "doorway"
parent = "room"
[entity.CsgShape]
shape = { box = { size = [1, 2, 3] } }
op = "subtract"

[[entity]]
name = "ramp"
parent = "room"
[entity.CsgShape]
shape = { wedge = { size = [2, 1, 4] } }
faces.slope = { type = "material", material = "materials/planks.gen.toml#planks.material", uv = { scale = 0.5 } }
```

- **`Csg`** (the object): `brush`, the face brush of every face that names
  none; `grid` (snap, default 1/64): what positions are rounded to before
  CSG, so edits come out the same each time.
- **`CsgShape`** (a primitive): `shape`, `op` (`union`, the default;
  `subtract`; `intersect`), `faces` (a face brush by face name). Applied
  unions first, then intersections, then subtractions (decision 7), each
  in child order.
  A subtracted primitive's faces finish the hole it cuts (turned inside
  out): `faces` on a subtract are the hole's.
- **Shapes**, centred on their entity:
  - `box { size }`: faces `top`, `bottom`, `left`, `right` (−x, +x),
    `front`, `back` (+z, −z).
  - `wedge { size }`: a box with its top edge at the front dropped to the
    bottom, a ramp up towards −z. Faces `bottom`, `back`, `slope`,
    `left`, `right`.
- **Face brushes inline**, as above (decision 5). Named sets (a
  generator's `face_brushes` output, as content brushes' `brushes`) later.

## 3. The geometry

okami-geometry, plain data (glam), no ECS:

- A primitive is **convex: a set of planes** (6 for a box, 5 for a wedge),
  each plane tagged with its face's id `(primitive, face)`, in the CSG
  object's space (the primitive's `Transform` relative to the object).
- **Polygons and a BSP** (the classic csg.js method): each primitive's
  faces as convex polygons; union, subtract and intersect by clipping
  polygons against the other's BSP. **f64**, positions snapped to the
  object's `grid`, a plane epsilon; split polygons keep their face id, so
  every output polygon knows the face it came from.
- Output: `CsgSolid { faces: Vec<SolidFace> }`, a `SolidFace` per face id
  with its polygons, plane and area; `triangulate()` (fans: the polygons
  are convex), and T-junctions mended between neighbouring polygons
  (cracks show otherwise).
- Deterministic: the same primitives make the same polygons, in the same
  order.

## 4. Face brushes (okami-sim)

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
  Parallel phase (`in_editor`), as `VoxelBlocks`.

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
- **Face mode** (a key, like B for painting): a click picks a face: the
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
5. **The editor**: adding primitives, face mode, dropping materials,
   wireframes for subtract and intersect.

## As built (step 1, okami-geometry `csg.rs`)

- `CsgPrimitive { id, shape: PrimitiveShape::{Box, Wedge} { size },
  transform, op: CsgOp }`, `PrimitiveShape::face_names()` / `face(name)`;
  `CsgSolid::build(&primitives, grid)` → `polygons` (`CsgPolygon {
  vertices, plane, face: FaceId { primitive, face } }`), `faces()` (by
  face id), `triangles()` (`CsgTriangle`), `volume()`.
- csg.js's operations on an arena BSP (nodes in a `Vec`, explicit stacks),
  f64, `PLANE_EPSILON` 1e-6. Faces oriented away from the primitive's
  middle, so a mirroring transform works; a primitive with no volume or
  not finite is left out; no union: empty.
- Closing: vertices welded (1e-6), then every vertex lying on another
  polygon's edge inserted into it. O(edges × vertices) with a box test:
  fine for rooms; a spatial hash if levels grow large.
- Triangulation: ears whose new diagonal has no vertex on it (else a
  T-junction inside the face), never zero-area; if none is left, a fan
  from the middle.
- Tests: volumes of union, subtract, intersect; a wedge's slope; a hole's
  faces are the cutter's, facing into it; subtractions after unions
  whatever the order; T-junctions mended (every edge meets its reverse);
  turned, mirrored, snapped; nothing to build; determinism; 60 boxes.

## As built (step 2, okami-sim `csg.rs`)

- Components `Csg { brush, grid }` and `CsgShape { shape, op, faces }`
  (registered; `shape = { box = { size } }` or `{ wedge = { size } }`,
  `op` `union`/`intersect`/`subtract`). Face brushes are
  `FaceBrush::Material(MaterialBrush { material, emit, uv: FaceUv {
  scale, offset, rotation } })`, written `{ type = "material", ... }`.
- **One block, `csg keeper`** (`CsgKeeper`), not yet a `CsgBlocks`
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
- `Csg` has `layers` (default: every one) and `mask` (default: the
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
  polygons, area, centre }` is in the object's space (convex polygons,
  counter-clockwise from the front; several where cuts split the face).
  `FaceMade { look: Option<MaterialBrush>, entities: Vec<MadeEntity> }`:
  `FaceMade::drawn(brush)`, `hidden()` (not drawn, still collides),
  `default()` (the checker), `.with(entity)`. Its entities go under the
  object (a `parent` naming another of the same face's), marked
  `CsgMade`, and are made again with the object.
- **No per-type blocks**, unlike the voxel brushes and unlike §4's
  diagram: the keeper calls the types itself, as `ContentBrushes` does
  content brush types. The object is rebuilt whole and its meshes need
  every face's look before they can be built, so a round trip through
  other blocks would add a step of lag. `FaceBrushTypes` (name →
  function) lives in `VoxelTypes::faces`, the game's brush registry,
  which already reaches the sim, Play and the editor.
- `FaceBrush` is `Material(MaterialBrush)` or `Game { kind, properties }`,
  read from and written back to a TOML table (`try_from`/`into`):
  `type = "material"` must have only the material brush's fields, and any
  other `type` is the game's. A face naming a type the game doesn't have
  is drawn in the default material, with a warning once per object and type.
- Tests: `okami-sim/tests/csg.rs`'s `a_games_face_brush_type_makes_its_faces`
  (a hidden top with a tuft above its middle, from the type's property;
  an unknown type drawn); `csg.rs`'s parsing test.
- Not yet: the editor offering the game's face brush types and their
  default properties (step 5, as content brush types'
  `OKAMI_DESCRIBE=brush_types` are).

## 8. Answered (owner, 2026-12-24)

Inline face brushes first (decision 5); no nesting (decision 6);
subtractions after unions (decision 7).
