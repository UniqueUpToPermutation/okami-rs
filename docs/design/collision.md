# Design: collision (one `Collider` interface, two levels, a world changed by deltas)

Status: **draft** (2026-12-20). **Steps 1–6 built** (okami-geometry: `Convex`, `Placed`,
GJK/EPA, `closest`, `intersects`, `contact`, `shape_cast`, rays per primitive; the
`Collider` interface, `Convex` and `TriangleMesh` as colliders; `Tlas`, `InstanceSet`,
`CollisionWorld` (a TLAS per scene, nested), `CollisionWorldDelta`, `Owner`); the rest not yet; §10 lists what's still open.

> I want to start building a physics system for the okami engine, we should
> start with collision. I imagine we should start with defining primitives
> (we already have some in okami-geometry), we will need a capsule for
> players. Then we will need to build an acceleration structure. Luckily I
> already have a BVH implemented, so we should use that. Then, we should
> think about how to assemble a "collision world". The collision world will
> be constant every frame and will only be updated at the end of the frame
> in the same way that we handle everything else in the engine. So, we
> should merge staged changes into it at the end of the frame, the input to
> this will be a CollisionWorldDelta. Furthermore, at some point, we will
> implement a physics engine, and the way that will work is that it will
> run at a different framerate (probably) and send a CollisionWorldDelta to
> the sim at the end of an update cycle. (Owner, 2026-12-20)

> We don't need a new crate, we can build this into okami-geometry. For the
> components attached, we can have them in okami-sim. But the components
> should only be a thin layer above the CollisionWorld. E.g., a component is
> just an identifier to something in the CollisionWorld. […] The collision
> world is split into two parts the top layer approximation structure
> (TLAS) and the bottom layer approximation structure (BLAS), the TLAS in
> our case (although maybe we will have an alternative in the future, so
> you should come up with an appropriate collider interface), allows
> collision queries against the AABBs of collision shapes with transforms,
> then, when we get to a bottom node, we evaluate against the BLAS, which
> might another TLAS or a just primitive shape (triangle, sphere, capsule,
> box, etc.). Everything should implement a generic Collider interface.
> (Owner, 2026-12-20)

> The shapes should be serialized in a global collision world, like I said,
> components are just uuids of bottom nodes in the TLAS. Just u64 is fine.
> (Owner, 2026-12-20)

> Let's make the entity the id for bottom nodes in the TLAS then. Another
> thing to note is that since scenes can import other scenes, there may
> actually be multiple CollisionWorlds (they are stored as entities of the
> root node) and the one of the bottom nodes of a TLAS can be a TLAS of
> another entity. […] The collider attached to an entity will inherit its
> transform relative to its in the CollisionWorld above it. […] Shapes will
> be serialized as part of the CollisionWorld. And the collision world will
> be attached to the scene root (or if there is a scene in another scene,
> there will be another one attached to the subordinate scene root.)
> (Owner, 2026-12-20)

> 1) Log a warning and skip. 2) We don't need this yet. Shapes should be
> handled like resources. (Owner, 2026-12-20)

> Primitives like boxes, triangles, and capsules don't need to be handled
> like resources. But yes, a convex hull, or a mesh for example, will be an
> asset and should be treated like one. […] Shapes are named by scene and
> id. But it might be the case that two scene share the same asset (e.g.,
> convex hull, etc.) (Owner, 2026-12-20)

## Decisions (owner, 2026-12-20)

1. **Everything is in okami-geometry**: the `Collider` interface, the
   primitives, the TLAS, the `CollisionWorld` and its delta. No new crate.
2. **okami-sim's components are a thin layer** over the `CollisionWorld`:
   the world is built from them, like the renderer's `BoundsTree`.
   *Revised 2026-12-20:* the shape itself lives on the `Collider` component
   (decision 15), not an id into a table.
3. **Two levels.** A TLAS holds *instances* (a collider and a transform) by
   their world AABBs; reaching a leaf, the query goes on into that
   instance's BLAS, which is a primitive, a triangle mesh, or another TLAS.
4. **One generic `Collider` interface** that everything implements:
   primitives, meshes, and the TLAS itself (so it can nest, and another TLAS
   can replace ours later).
5. **Instances take any affine transform** (scale, even shear), as world
   transforms do: the TLAS computes each one's world AABB from it.
6. **The bounding volume stays the AABB** (over spheres): tight for
   axis-aligned blocks, floors and a standing capsule, unions exact, and
   it's what `DynamicTree` is built on.
7. **Every scene instance has its own TLAS, on its root entity.** A scene
   placed in another scene brings its own, on the placed root: there are as
   many as scene instances, nested as the scenes are (§5). *Revised
   2026-12-20:* nothing is serialized for it; it's rebuilt from the
   entities' `Collider` components (decision 15).
8. **Ids are plain `u64`s**: okami-geometry stays glam-only, with no
   dependency on okami-ecs. **A bottom node's id in a TLAS is its entity**
   (the entity's bits as a `u64`).
9. **Convex hulls from content can wait**: no hull importer for now.
10. **A collider is placed relative to its collision world**: its entity's
   world transform taken relative to the entity holding the nearest
   collision world above it.
11. **Primitives are plain data; hulls and meshes are assets.** A sphere,
   capsule, box or triangle is written inline in its entity's `Collider`.
   A convex hull or a triangle mesh is an asset ([assets](assets.md)): a
   counted `Resource<…>` by its own path, loaded by content, its backend
   kept by whoever queries it, released when the last reference goes, and
   **shared by every scene naming it** (§8).
14. ~~A shape is named by its scene and its id~~ (superseded by 15).
15. **The shape lives on the component** (owner, 2026-12-20, "I think this
   is a better design"). `Collider { shape, layers, mask }` holds a
   primitive by value or an asset by path; the `CollisionWorld` is a cache
   built from components and isn't serialized. Reasons: the editor edits
   one component and draws from it; no ids pointing from an entity to its
   root's table, which break on copying between scenes, reparenting or
   making a prefab of a subtree; only components are serialized, so
   nothing can disagree. Sharing: hulls and meshes are assets; primitives
   are tiny; prefabs give many entities one definition. okami-geometry is
   unchanged (deltas already carry shapes by value).
12. **A `Collider` with no collision world above it is skipped**, with a
   warning (logged once per entity). Deliberate (owner, 2026-12-20): "ignoring things
   outside of scene bounds makes sense, it means you can effectively have two
   scenes at once"; games won't spawn colliders at the top level.
13. **Queries start at the top world only**, for now; asking one placed
   scene's world by its entity can come when something needs it.

## 0. What exists

From 2026-12-11 ([okami-sim.md](../agents/okami-sim.md#collision-collisionrs)):
`BoxCollider { size, center, layers }` on entities, and `CollisionTree`, a
sim block keeping `Colliders` (a `DynamicTree<Entity>` of world AABBs, each
box's local box and world matrix) from `Changed<BoxCollider>` and
`Changed<WorldTransform>`, given to game blocks by the tag `COLLIDERS`:
raycasts, points, AABB overlap. blocks-game's controller and player use it.

`Colliders` is already a one-level version of this design: a tree of
transformed boxes, the exact test in the box's own space. It becomes the
TLAS, with boxes generalised to any `Collider`.

## 1. The `Collider` interface

Built (step 2, `collider.rs`). **Queries stay in the query's space**: a
collider is handed its `Placement` (its own space carried into the query's,
with the inverse), and answers there. A nested collider gets its parent's
placement times its own (`Placement::then`); a primitive at the bottom
places itself by that whole transform (`Convex::placed`, exact under any
affine transform). (The first draft carried the query down into each
collider's space instead; a contact's depth isn't kept by a transform that
stretches, so under uneven scale it would come back wrong.)

```rust
/// Anything collision queries can be asked of.
pub trait Collider: Send + Sync {
    /// The box around it, in its own space.
    fn bounds(&self) -> Aabb;
    /// The first hit along `ray` within `max_t`.
    fn raycast(&self, placement: &Placement, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit>;
    /// Every part `query` overlaps, until `f` says stop.
    fn overlap(&self, placement: &Placement, query: &Placed, cx: &mut QueryContext,
               f: &mut dyn FnMut(Part) -> Flow) -> Flow;
    /// Every part `query` touches or goes into, with how to push it out.
    fn contacts(&self, placement: &Placement, query: &Placed, cx: &mut QueryContext,
                f: &mut dyn FnMut(Part, Contact) -> Flow) -> Flow;
    /// The first time `query`, moved by `motion · t`, touches a part (0..=max_t).
    fn shape_cast(&self, placement: &Placement, query: &Placed, motion: Vec3, max_t: f32,
                  cx: &mut QueryContext) -> Option<Hit>;
}
```

- **The query side is always convex**: a ray, or a `Placed` (a `Convex`
  under its transform: sphere, capsule, box or triangle). That's every
  query a game or a character controller asks ("is my capsule touching
  anything", "how far can it move this way"). What a collider *contains*
  may be anything, a triangle soup or another TLAS. (Collider-against-
  collider pairs, mesh against mesh, are for the physics step to define.)
- **`Hit` and each contact carry a `Part`**: the path of ids down to what
  was hit. The TLAS pushes the instance's id (a mesh says its triangle beside the path: `Part::triangle`); a
  nested TLAS pushes its own. A small fixed-depth array: nothing on the
  query path allocates.
- **`QueryContext`** holds what every level needs: the filter
  (`QueryFilter`: the query's layers and mask, an id to `exclude`, so a
  capsule sweeping itself doesn't hit its own instance), a pool of tree
  walks' stacks (each walk takes one and gives it back, so nested walks
  don't share one), and the `Part` so far (`within(id, …)`). Kept by the
  caller between queries: once grown, nothing allocates.
- **`Flow`** (`Continue`/`Stop`) lets "is anything there?" stop at the
  first part.
- **A trait object at the leaves**: a TLAS's instances hold
  `Arc<dyn Collider>`, so primitives, meshes and nested TLASes mix in one
  tree, and one hull or mesh is **shared** by every instance of it (a
  hundred rocks, one hull). One virtual call per leaf reached is nothing
  next to the test itself.

## 2. The BLAS kinds

| Collider | Inside | Exact test |
|---|---|---|
| `Sphere`, `Capsule`, `Cuboid` | a primitive | GJK (§3); closed forms for rays |
| `Triangle` | a primitive | GJK; Möller–Trumbore for rays |
| `ConvexHull` (later, with hull assets) | points (and faces for rays) | GJK |
| `TriangleMesh` (built) | triangles in its own BVH (a `DynamicTree` built once, no margin; a static BVH later) | each triangle reached: as `Triangle` |
| `Tlas` | instances | each instance reached: its collider, the query carried into its space |

A capsule is a segment along its local Y, grown by a radius (Y up: a
standing character is an unrotated capsule).

## 3. GJK and the exact tests

**GJK** (Gilbert, Johnson and Keerthi, 1988) finds the distance between two
convex shapes, or that they overlap, without ever looking at their faces.
It needs one thing from each shape, its **support function**: the farthest
point of the shape in a given direction (a sphere: centre + radius ×
direction; a box: the corner whose signs match it; a hull: its point with
the largest dot product).

The idea: two shapes A and B overlap exactly when their **Minkowski
difference** `A − B` (every `a − b`) holds the origin, and their distance is
the origin's distance from it. `A − B` is never built: its support in a
direction `d` is `support_A(d) − support_B(−d)`. GJK keeps a simplex (a
point, segment, triangle or tetrahedron) of such support points, and each
iteration replaces it with the sub-simplex nearest the origin plus a new
support point towards the origin, until no point comes nearer (apart:
distance and closest points) or the simplex encloses the origin (overlap).
Usually 3–10 iterations.

Why it suits this design:

- **One algorithm for every pair.** n shapes need n support functions, not
  n² hand-written tests. A new primitive is one function.
- **Any affine transform is free.** The support of `M·A` is `M · support_A(Mᵀ
  d)`, so a sheared box or a capsule under uneven scale (an ellipsoid-ish
  shape) is tested exactly with no new code. That's decision 5, kept
  exact.
- **A radius on top is free too.** A sphere is a point grown by a radius, a
  capsule a segment grown by one: run GJK on the cores, subtract the radii.
  That's faster and more robust for round shapes (Box2D v3 works this
  way). It's a fast path for rigid (or uniformly scaled) transforms; under
  uneven scale the full support function is used.

What GJK doesn't give, and what covers it:

- **Penetration depth when the cores overlap**: EPA (expanding polytope),
  which continues from GJK's final tetrahedron; SAT for box against box.
  With rounded cores it's rare: a capsule controller keeps a skin width
  and depenetrates from shallow contacts that GJK gives directly.
- **Shape casts**: conservative advancement. Move the query by distance ÷
  closing speed along `motion` and repeat until within a tolerance.
- **Rays**: closed forms per primitive (slab test, ray–sphere,
  ray–capsule, Möller–Trumbore), faster than GJK's ray cast.

Nothing panics on bad input (NaN, a zero radius, a degenerate matrix): no
hit, as `Aabb::repaired` and `Colliders` already do.

## 4. The TLAS

Built (`world.rs`). A scene's `Tlas` holds its **nodes** (`Node`: its
entity as `id`, a `NodeCollider`, a `Placement` relative to the scene's
root, `layers`, `mask`, `owner`) on the existing `DynamicTree`, each leaf
the node's box in the scene's space (`bounds().transformed(placement)`,
Arvo's method). A query walks the tree and, at each leaf it reaches, checks
the filter and asks what the node holds with the node's placement added
(queries stay in the query's space, §1).

- **Exact boxes** (2026-12-20, from the TLAS visualizer: the owner found the
  blocks' boxes too loose). Unlike the renderer's culling tree, a TLAS's
  leaves aren't enlarged: queries prune as tightly as they can, and a placed
  scene's box isn't padded again at every level it's nested in. A move costs
  one tree update, cheap at this scale.
- **A node holding nothing has no leaf**: a placed scene with no colliders
  (a camera or controller prefab) stays a node of the scene above, but out
  of its tree until something solid is in it (`InstanceSet` boxes are
  `Option<Aabb>`).
- **Another TLAS later** (a uniform grid suits a block game, a static BVH
  built once for a level) is another implementation of `InstanceSet` (set,
  move, refit and remove nodes; box and ray queries); the world is generic
  over it.

## 5. The collision world and its delta

Built (steps 3–4, `world.rs`). `CollisionWorld` (okami-geometry) holds **one
TLAS per scene instance, keyed by the scene's root entity**, and which scene
each node is in. In okami-sim it's built from the entities' `Collider`
components, which hold the shapes (§8); here a node holds what it is
directly:

```rust
pub enum NodeCollider {
    Primitive(Convex),          // the node's own value
    Asset(Arc<dyn Collider>),   // a mesh or hull asset: shared by everything naming it
    Scene,                      // the TLAS of the scene whose root is this node
}
```

**Only assets are shared** (owner, 2026-12-20: "Assets are shared across
the program but nothing else is"). A primitive belongs to its node; a
scene's TLAS belongs to this world and changes in place, so a door opens in
one placed house only.

### Nested worlds

A scene placed in another brings its own TLAS. **In the scene above, its
root entity is one node whose collider is that TLAS** (`NodeCollider::Scene`:
the node's id *is* the placed scene's root, so it names it with no other
handle), placed relative to the scene above's root. A query that reaches it
carries on into that scene, down as many levels as scenes nest; a hit's
`Part` is the path of entities down to it (the placed scene's root, then the
entity hit). Each scene answers as a `Collider`
(`SceneRef`), so everything still goes through the one interface.

```text
level (root 100: its TLAS)
├─ floor    node in 100
├─ house    root 200 of a placed scene: node in 100, its collider 200's TLAS
│  ├─ wall  node in 200
│  └─ door  node in 200
└─ player   node in 100
```

Queries start at the **top scenes** (those not placed in another: the
default scene's root). **Nobody writes the world during a step**: blocks
read it through a tag (`COLLISION_WORLD`, replacing `COLLIDERS`), and it
changes only by applying a `CollisionWorldDelta`, **everything in it named
by entity** (owner: "Deltas should name the scene they change only by the
entity id, not by anything else"):

```rust
pub struct CollisionWorldDelta { from: Owner, ops: Vec<WorldOp> }

pub enum WorldOp {
    AddScene { root: u64 },                       // an empty TLAS for a scene
    RemoveScene { root: u64 },                    // it, all in it, and its node above
    Set { scene: u64, id: u64, collider: NodeCollider, transform: Mat4,
          layers: u32, mask: u32, owner: Owner }, // into `scene` (by root entity)
    Move { id: u64, transform: Mat4 },            // only from the node's owner
    Remove { id: u64 },
}
```

`Move` and `Remove` name only the entity: the world knows which scene holds
it. A `Set` of an entity that's in another scene moves it there. Refused
ops are reported (`Refusal`: not the owner, a missing node or scene, a scene
that would hold itself, a transform that can't be undone) for the caller to
log; nothing panics.

**Refitting upwards.** Moving a node in a placed scene can change that
scene's box, and so its node's box in the scene above. Applying a delta
ends by refitting, innermost first, the node of every scene whose box may
have changed. Cheap: one `move_proxy` per changed scene.

Ordered, applied in order; `append` (only from the same sender: its moves
would count as this one's); `Clone` and mailable (assets go as an `Arc`
clone, not the geometry); cleared keeping its capacity. **Never skipped**,
like every delta in the engine.

### Two worlds, one channel

(Owner, 2026-12-20: "the physics workflow and the simulation workflow will
maintain effectively two separate collision worlds (sharing only assets),
and they will synchronize with each other between updates. Otherwise, there
should be absolutely no communication between these two different collision
worlds.")

- The sim and the physics each keep a `CollisionWorld` of their own. They
  share nothing but asset colliders.
- **Deltas are the only channel**, and self-contained: primitives by value,
  assets by their handle, everything else by entity.
- **`apply` reads a delta without consuming it**, so the sim applies its
  own delta to its world and mails the very same delta to the physics:
  both worlds go through identical changes.

### When it's applied

In the sim, step n:

1. **Parallel**: every block reads the world as step n − 1 left it. Writes
   to the collider components and `Transform`s are staged as always.
2. **Between steps** the keeper applies, in order, the sim's own delta (what
   changed in step n) and every physics delta that has arrived (§7),
   oldest first.

The ECS reports step n's changes at the start of step n + 1 (database
load's `Changed<T>`), so in blocks "between steps" is the first thing step
n + 1 does, before any reader (they request the keeper's tag). That's
`CollisionTree`'s timing today: a collider moved in step n is found there
from step n + 1.

## 6. Who moves what

Two different kinds of thing are in the world, and ownership means
something different for each:

- **Instances move: each has one owner.** `Owner::Sim` (placed by its
  entity's `WorldTransform`, relative to its world's entity: the level, triggers, a kinematic character)
  or `Owner::Physics` (a dynamic body: its transform comes only from
  physics deltas). The sim makes no `Move` for a physics-owned instance;
  the keeper drops a physics `Move` of a sim-owned one (logged once).
  Without this, two sources fight over one transform every step.
- **Shapes don't move: they're immutable and shared.** A primitive, hull or
  mesh is behind an `Arc`, read by every instance using it and
  by every workstream holding the world (the sim's and the physics'
  mirror). Nobody edits it in place, so it needs no owner. To change it
  (a hot-reloaded mesh, destructible terrain), build a new one and `Set`
  the instances to it; whoever owns the *instance* sends that.
- **Nested worlds are not shared: one per scene instance.** Ten houses
  placed are ten worlds (sharing their shapes), each with its own nodes
  keyed by its own entities, so a door can open in one house only. A
  world is changed by deltas like the top one; its node in the world above
  is owned like any other (a placed scene moved by the sim, or a whole
  scene as one physics body).

A dynamic body's transform must reach the ECS too, so the renderer draws it
there. A sim block writes its `Transform` from the same physics delta; the
world takes the transform straight from the delta, not a step later from
`WorldTransform`.

## 7. Physics, later (only what the world must allow)

- A `physics` workstream at its own fixed rate, with **its own
  `CollisionWorld`**, a mirror kept the same way.
- sim → physics: the sim's `CollisionWorldDelta` each step (level changes,
  the kinematic player's moves), and commands (impulses) in their own mail.
- physics → sim: at the end of each update cycle, a delta of the dynamic
  bodies' transforms to the keeper's inbox (`COLLISION_DELTA`). Mail is
  lossless, so a sim step that receives several applies them all, in order.
- Different rates: a physics delta could carry its step's time for the sim
  or renderer to interpolate. That's for the physics design.

## 8. okami-sim: the thin layer

The world is a cache of the components, as the renderer's `BoundsTree` is
of what's drawn: **only components are serialized** (decision 15).

- **`Collider2D`, for 2D scenes** (built, 2026-12-22; owner: "2d versions
  of the collider components which are just the 3d versions except the
  collision system has a flag that means they cannot move in the z
  axis"): `shape` (`rect { size }`, `circle { radius }`, `capsule {
  radius, half_height }`), a 2D `offset`, `layers`, `mask`. In the world it
  is the matching 3D collider (a rectangle a box `DEPTH_2D` = 1 deep, a
  circle a sphere), **flattened onto z = 0** whatever its entity's z, so
  sprites layered by z still meet. A kinematic body beside one is
  **planar**: `BodyInput::planar` takes z out of its velocity, its move,
  the contact solve's corrections and its push-out, so it never leaves its
  z (its record's z velocity zero). An entity with both: the `Collider`
  wins. There's no 2D world or solver: one cross-section of the 3D ones.

- **`Collider`, on any entity** (built, step 5): its shape, written inline,
  an `offset` from the entity's origin (owner: "use an offset on
  Collider"; replaces `BoxCollider.center`), `layers` and `mask`:

  ```toml
  [entity.Collider]
  shape = { capsule = { radius = 0.3, half_height = 0.6 } }   # along the entity's y
  offset = [0.0, 0.9, 0.0]
  layers = ["player"]   # the project's layers by name (§12)

  [entity.Collider]
  shape = { box = { size = [1.0, 1.0, 1.0] } }

  [entity.Collider]
  shape = { hull = "rocks/boulder.hull" }   # later: an asset, shared by everything naming it
  ```

  The shape is okami-sim's own serializable enum (`ColliderShape`: `Box`,
  `Sphere`, `Capsule`, later `Hull` and `Mesh` by path), converted to a
  `Convex` or an asset's `Arc<dyn Collider>` when the delta is made, so
  okami-geometry needs neither serde nor okami-asset.
  - **Primitives** are plain data in the component: no loading, no
    counting; copied by value into the node.
  - **Hulls and meshes** are assets, as meshes and textures are: the
    component holds a `Resource<ConvexHull>` (or `Resource<TriangleMesh>`)
    by the asset's path, so everything naming `rocks/boulder.hull` shares
    one. **The sim keeps their backends**: a block (as `PrefabUploader` does
    for scenes) turns `Loaded<T>` into an `Arc<dyn Collider>` in the ECS's
    asset section by the asset's key and drops it on `Release<T>`.
    `ColliderChanges` looks the `Arc` up there, so the delta carries no
    resources and okami-geometry sees only the `Arc`.
  - **An asset not loaded yet**: its node waits and is added the step it
    arrives. **One that failed** (assets.md A14: announced, never retried):
    skipped, warned once.
  - Physics later gets the same `Loaded<T>` mail, or takes the `Arc`s from
    the sim's deltas.
  - **As built for meshes (2026-12-24, csg.md step 3), not the backends
    above:** `ColliderShape::Mesh { mesh: Resource<CollisionMesh> }`, the
    asset in okami-asset (which now depends on okami-geometry), whose
    **front end is the `Arc<TriangleMesh>`** (its BVH built once, when it's
    made). `ColliderChanges` takes the `Arc` from the resource
    (`ColliderShape::node_collider`) and sends `NodeCollider::Asset`, so
    there are no backends to keep and its data is `()`. Content serves the
    kind with `Inserts`/`Releases` (made in code only: CSG objects'
    colliders); no importer yet, so a path in a file doesn't load. A mesh
    not loaded is skipped with a warning and not retried until its
    `Collider` changes; a mesh made in code is loaded at once. A mesh
    can't be a kinematic body's shape (the solver needs a convex one).
    `Collider` is no longer `Copy`.
  - **`shape = "terrain"`** (2027-01-01, [terrain](terrain.md) §6): the ground of the `Terrain` on the same entity, a `HeightField`
    (`NodeCollider::Asset`). Unlike a mesh it's waited for while its heightmap loads.
- **Each scene instance's root gets a TLAS**: the default scene's root and
  every placed scene's (`PrefabInstance`) root, found from the scene hierarchy; no
  component needed (a marker could come if a scene ever needs settings).
  **A root's own collider** (a prefab whose top entity is solid: the
  player's capsule) is a node of its own scene, under the root's id
  (`Set { scene: root, id: root }`); a **top scene** is placed in the world
  by a `Move` of its root. A placed scene leaves the scene above only by
  `RemoveScene` (the sim removes and adds again one moved to the top).
- **A node's transform** is its entity's `WorldTransform` relative to the
  root of the nearest scene above it (`root⁻¹ · entity`). A `Collider` with
  no scene above it is skipped with a warning (decision 12).
- `BoxCollider` is gone; blocks-game's level uses `Collider` with a `box`
  shape.
- **`ColliderChanges`**: from `Changed<Collider>`, `Changed<WorldTransform>`
  and scenes placed and removed, makes the sim's delta for the step (only
  sim-owned moves): scenes added and removed, nodes set and moved. A placed
  scene's root moving moves its node in the scene above, and nothing
  inside it (its nodes are relative to it).
- **`CollisionWorldKeeper`**: holds the `CollisionWorld` in its output (tag
  `COLLISION_WORLD`), applies `ColliderChanges`' delta and then its inbox's.
  The only writer.
- `collision.rs` is replaced; the behaviours' `raycast` node, the editor and
  blocks-game's controller and player move to the new world, and the
  shapes get debug drawing.

## 9. Steps

1. okami-geometry, primitives: `Convex` and support functions, GJK
   (distance, closest points, overlap), the core + radius fast path,
   contacts (EPA, box SAT), shape cast, rays per primitive. Unit tests per
   pair, sheared and unevenly scaled cases, bad input.
2. okami-geometry, the interface (**built**): `Collider`, `Placement`,
   `QueryContext`, `QueryFilter`, `Part`, `Hit`, `Flow`; `Convex` as a
   collider; `TriangleMesh`; `DynamicTree::query_aabb_while`. (`ConvexHull`
   moved to step 7, with hull assets: it needs a shape that isn't `Copy`.)
3. okami-geometry, the world (**built**, `world.rs`): `Tlas` (instances in a
   `DynamicTree` by id; a `Collider`, so it nests), `InstanceSet`,
   `CollisionWorld` (an instance set plus each instance's `Owner`; query
   shorthands in its own space; a `Collider` too), `CollisionWorldDelta`
   (one sender's ops, `from`; `Set`/`Move`/`Remove` by id; `append` only
   from the same sender) and `apply`, which reports what it refused
   (`Refusal`: a move by someone not the owner, a missing instance, a
   transform that can't be undone) for the caller to log. Anyone may set or
   remove; only the owner moves. Restructured by step 4.
4. Nested worlds (**built**): one TLAS per scene by root entity,
   `NodeCollider` (`Primitive` by value, `Asset` shared, `Scene`), deltas
   naming everything by entity (`AddScene`, `RemoveScene`, `Set` into a
   scene, `Move`/`Remove` by entity alone), refitting upwards, `SceneRef`
   (a scene as a `Collider`), `apply` by reference (one delta, two worlds).
   Unit tests: a door moving in its own house only, scenes three deep
   refitting all the way up, cycles refused, only assets shared, two worlds
   kept in step by deltas alone.
5. (**built**) okami-sim: the `Collider` component (its shape inline, read from scene
   files), a TLAS per scene root, `ColliderChanges`, `CollisionWorldKeeper`,
   `COLLISION_WORLD`; everything that used `Colliders` moved over.
6. (**built**) Kinematic bodies (§11): `KinematicBody` (a desired
   velocity, constrained by the world) beside a `Collider`,
   `MoveKinematicBodies`, `KinematicMotion`; move-and-slide, push-out by the
   deepest contact (a mesh's internal edges), slopes, steps, snapping to
   the ground. Unit tests against a hand-built world; a real sim's.
7. Hulls and meshes as assets: importers, front ends, the sim's backends.
8. Physics: its own design.

## 11. Kinematic bodies

Built (step 6, `okami-sim/src/kinematic.rs`). Owner, 2026-12-20: "implement
character control as kinematics bodies components, where we effectively
give a constraint for the velocity of a kinematic body".

- **`KinematicBody { velocity, mass, max_slope, step_height, skin, up }`**:
  the game sets a desired velocity; every surface the body touches (normal
  `n`) allows only `v · n ≥ 0`, and what's left moves it. Other bodies push
  it by mass (below). With physics, its velocity will be prescribed
  (dynamic bodies are pushed out of its way).
- **Its shape is the entity's `Collider`, a separate component** (owner);
  without one it's skipped, warned once.
- **Per scene** (2026-12-24, scene-forest.md step 4): bodies move in
  groups, one per top scene, each group against its own scene only
  (`CollisionWorld::within(root)`, the world's queries over one top scene;
  a body's scene `top_scene_of` its collider's node, else its root's; one
  under no scene against everything). Two scenes in the same place (the
  editor's tabs) don't meet, nor do their bodies.
- **Gravity, jumping, acceleration are the game's** (owner: game gravity is
  often not physics gravity). The game reads **`KinematicMotion`** (written
  by the solver: `velocity` with what blocked it taken out, `moved`,
  `grounded`, `ground_normal`, `ground` (the body it stands on), `touched`,
  `contacts` with impulses, `crushed`) and sets the next velocity.
- **Velocities go to the solver, not the world** (owner, 2026-12-22): a
  game block sends **`BodyCommands`** (`add_velocity(entity, change)`,
  `teleport(entity, to)`), an output linked late to `MoveKinematicBodies`
  (`BodyCommandLinks`, as debug drawing is collected), which runs after
  every sender and moves the bodies by them **the same step**. Changes from
  several blocks **add up**; to ask for a velocity, add `want −
  body.velocity`. `KinematicBody::velocity` is the solver's record (what
  blocked it taken out; a scene file's is where it starts). Before, the
  game wrote the velocity through a `Store<KinematicBody>`, which landed at
  the end of the step and moved the body the next: the `KinematicMotion` a
  game read was about the velocity before last, and integrating from it
  ran two chains a step apart (the platformer's jump zigzagged).
- **`MoveKinematicBodies`** (sim Parallel, after the collision world, before
  `propagate transforms`): gathers every body (one with no `WorldTransform`
  yet waits a step) and runs `move_bodies` (plain, no ECS). World queries
  leave out **every body and its descendants** (`QueryContext::ignore`):
  the world's copies are a step old, and a body's solid children are part
  of it. It writes each body's `Transform` (the move carried into the
  parent's space): **the solver's**, a game writing it the same step would
  race it.
- **Each body alone** (`move_alone`), against the level: carried first (by
  what it stood on), then push out of overlaps (the deepest contact each time, to
  `skin` away: a mesh's internal edges report shallower, tilted ones); slide
  (shape cast, stop `skin` short along the normal, clip what's left and the
  velocity by every plane met: along one, along the crease of two, or
  nothing; up to 4 slides); a surface steeper than `max_slope` is a wall
  while not falling (its normal laid flat, so it isn't climbed); **step
  up** when walking into a wall (up by at most `step_height`, across, down
  onto ground no more than `step_height` above the current ground, measured
  face to face: a rounded foot catching a higher ledge's rim mustn't climb
  it stage by stage); **ground** by a short cast down, judged by **the face
  under the contact** (a short ray just past it: a foot on a ledge's rim
  stands on the flat top, not the tilted edge normal), and only if the
  contact is within about 75° of straight down (a side grazing a rim
  slips off; too slow to get that far in a step, it goes up to 2 cm further on, so that
  it climbs at any speed); **snap down** by up to `step_height` when it walked off a
  slope or low ledge while grounded and not rising. A body of **infinite
  mass** skips all this and moves exactly by its velocity, through the
  level too.
- **Mass** (owner, 2026-12-20: "an elevator should effectively have infinite
  mass so that nothing can divert it from its path, whereas the player
  should have a finite mass. The mass should characterize how bad a
  collision with something else is"). Two overlapping bodies each move a
  share of the overlap by inverse mass, `w = 1/m`: A moves `d·wA/(wA+wB)`.
  The level is infinite mass. `mass = inf` (valid TOML) is `w = 0`; zero,
  negative or NaN count as 1. A light body pushed by a heavy one settles
  at the perfectly inelastic speed, `v·m₁/(m₁+m₂)` (tested: 80 kg pushing
  20 kg at 2 → 1.6).
- **The contact solve** (`solve_contacts`), after every body's own move: 8
  rounds, each from the last round's places for every body at once
  (Jacobi: no body goes first, order doesn't matter). Each round shares
  every body–body overlap by mass and pushes each body out of the level by
  its deepest contact. **What one can't take the other takes**: before a
  body takes its share, a cast says how much of it the level allows; the
  rest goes to the other body. Without it a light crate against a wall took
  99% of each round's overlap into the wall and the wall gave it back, so
  a heavy player gained ~1% a round and walked through the crate (the
  test caught it). Then each body out of the level once more. Bodies meet
  where they are this step, not a step behind; a pair meets if each one's
  mask shares a bit with the other's layers. O(n²) pairs with a box test:
  enough for a handful; a tree when there are crowds.
- **Stepping onto bodies**: the level's step-up leaves bodies out, so the
  contact solve does it for them: a body that was on the ground, overlapping
  another whose top is walkable and no more than its `step_height` above,
  goes up onto it instead of sharing the overlap (a platform, an elevator
  that's down; found by the maze demo, where the character couldn't get
  onto a lift 0.2 high). Not onto a body still overlapped a step up (a
  crate, another character), nor without room above.
- **Ground and riding** (`settle`): the ground under each body where it
  ended: the level, or another body (a cast against its shape this step).
  On another body, `ground` names it, and next step the body is first
  **carried** by that body's move **of that step** (since 2027-01-01; it was its last one's, so a rider lost its
  ground whenever the one below jumped or turned round): bodies move in order, the one below first
  (`carriers_first`). What the contact solve then shoves the one below by, sideways, its riders get too, as far as
  there's room. A rider trails a sideways platform by one step
  (its first, before it knew what it stood on), and the gap doesn't grow.
- **On a client, a body that's as the host says** (`World::is_followed`) has infinite mass and no velocity here:
  it can't give way, as its move would be dropped (multiplayer.md §6).
- **Crushed**: still inside the level or a body of infinite mass by more
  than `max(4·skin, 0.02)` after the solve: an elevator pressing it into a
  ceiling. Nothing can resolve it; `crushed` is set and those contacts are
  marked `crushing`; the game decides.
- **Impulses** (`KinematicContact { other, normal, impulse, crushing }`, one
  per other entity, the hardest): `J = μ·closing speed along the normal`,
  `μ = m₁m₂/(m₁+m₂)` (against the level or infinite mass, the body's own
  mass). Closing speeds are the bodies' last-step moves (`moved/dt`; an
  infinite body's own velocity), so pressing against something that
  already stopped you is 0, and landing from a fall is `m·v`.
- **`clip`** returns the nearest allowed velocity: three planes with
  independent normals pushing back leave only zero (a corner of two walls
  and the floor: falling in, stopped; jumping in, up the corner), and a
  crease is taken only if both of its planes push back (non-negative
  multipliers), else the first that meets every plane.
- **Limits**: bodies aren't swept against each other, only the level, so
  very fast, thin bodies could pass through each other in a step
  (characters move far less than their radius per step). A finite body
  falling onto another sinks into it for that step and is pushed out by
  the solve. Two finite bodies squeezed between walls stay overlapping
  (not "crushed": only infinite mass crushes).
- Later, for physics: a `Move` op carrying the body's velocity, so a
  dynamic body it hits gets pushed by it.

## 12. Collision layers

Built 2026-12-22. The owner asked to define collision layers in the
project settings and for a better way to edit them; asked, they chose
**names in files**, **a matrix in the project's settings** (Unity-like:
which pairs of layers hit) over a mask per collider alone, and **a
drop-down of checkboxes** to edit a set of layers.

- **The project names its layers and which hit which**, in
  `config/engine.toml`:

  ```toml
  [modules.sim.collision_layers]
  level  = { hits = ["player"] }
  player = {}
  ```

  At most 32 (a bit each, by the table's order: alphabetical, as the
  `toml` crate reads tables). **The matrix is symmetric**: a pair hits if
  either names the other. Declared by the sim module before any scene
  loads, as tags are (`declare_collision_layers`, a process-wide table).
- **`CollisionLayers`** (okami-sim `layers.rs`): a `u32` while running;
  in files the layers' names, or `"all"`. The bits are never saved, so
  adding a layer (which can move the others' bits) changes no file. A name
  the project doesn't have doesn't read (the scene doesn't load, saying
  which there are). With **none declared** (a project without layers, or a
  tool without the project's config: okami-thumbnails) any name reads as
  every layer and everything hits everything, as before layers.
- **`Collider`/`Collider2D`**: `layers: CollisionLayers` (default every
  layer) and `mask: Option<CollisionLayers>`. **A mask left out is the
  collider's layers' row of the matrix** (`Collider::hits`,
  `default_mask`): a collider picks only what it is. A collider on a bit
  no declared layer has (every layer, or bits set from Rust) hits
  everything, so colliders that name no layer behave as before.
- **Queries** (`raycast`, `at_point`, `is_solid`) take `impl
  Into<CollisionLayers>` (a `u32` still works). Game code names layers with
  `CollisionLayers::named(["level"])`.
- **The engine's `collider` brush type** takes the same `layers` and
  `mask`, as properties of a tile.
- **Editors find the fields by type.** `CollisionLayers` reads itself as a
  newtype named `CollisionLayers`, so okami-ecs' probe (`field_types`)
  finds a component's (or a brush type's properties') fields of it. The
  helper says them (`ready`'s `layer_fields`, `OKAMI_DESCRIBE=brush_types`'
  `layer_fields`) with the layers and their rows (`collision_layers`), and
  again when the config is edited (`collision_layers` event, from `config
  { text }`). What's already made keeps its bits until it's made again (Play
  makes the scene again).
- **Editing**: Properties and the tile grid show a field of layers as one
  line (the names, "Every layer", or a left-out mask's "From the matrix:
  ..."), opening the project's layers as checkboxes with All, None and (for
  a mask) "From the matrix", which takes the key out of the file. Project
  Settings has a Collision Layers section: the matrix as a triangle of
  checkboxes, layers added and removed (not renamed: files name them).

## 13. Triggers, and what begins to touch (built, 2027-01-01)

Owner: "A trigger box is just an entity with a BoxCollider and an editor icon
set to a trigger icon so it can be selected in the editor", and an
`on_collision` node for behaviours.

```toml
[entity.Collider]
shape = { box = { size = [4, 3, 1] } }
trigger = true                 # not solid
[entity.EditorIcon]
icon = "symbol-event"          # seen and clicked in the editor only
```

- **A trigger isn't in the collision world** (`Collider::trigger`, `Collider2D`
  too): nothing stops at it, no ray or query meets it, and the game needn't
  mask it out everywhere. `FindCollisions` (`collisions.rs`, after the
  collision world) asks the world instead what's inside each trigger.
  Triggers therefore don't meet each other, and a mesh can't be one's shape.
- **One of the two is always a body** (`KinematicBody`): a trigger resting in
  a floor doesn't hear of the floor. Layers and masks count as for any
  collider. What's under the same entity as the trigger (one above the other)
  doesn't count: a sword's trigger doesn't meet who holds it.
- **Bodies meet solid things too**: what they hit as they moved
  (`KinematicMotion::contacts`). One sliding along a wall hits it in some steps and not
  in others, so a pair that touched goes on touching while the two are within
  0.02 (and the body's `skin`).
- **Told once, as they begin to**, to both, in the step after the move. Who
  touches whom is kept in the world (`Touching`, on the trigger or the
  body), sent with the state, so steps gone back to agree. There's no event for parting yet.
- **Whose a mesh's triangle is**: a hit's path ends in a triangle's index for
  a mesh (every CSG object). The sim read it as the entity, for rays and
  bodies' contacts too; now `Part::last` is always whose collider it is, and `Part::triangle` which of its triangles.

## Later (owner, 2026-12-20: on the list, not yet)

- **Convex decomposition**: a closed mesh cut into a few convex hulls
  (approximate, V-HACD or CoACD style, at content build time), stored as an
  asset whose collider is a small nested set of hulls. Needs `ConvexHull`
  (step 7). For block levels, the cheap exact kind: merge runs of adjacent
  cubes into the largest boxes covering them, so a floor is one box and has
  no seams to catch on.
- **Height fields for terrain**: a grid of heights as a collider of its
  own, rather than terrain as a triangle mesh.
- **A mesh's internal edges** (step 6's note): if taking the deepest
  contacts isn't enough, flags per triangle edge made when the mesh is
  built (whether the neighbour across it lies flat), so seam contacts are
  corrected inside `TriangleMesh`.

## 10. Still open

Nothing for steps 1–6.
