# Design: scenes as assets

**Status:** decided (2026-12-03), being built (§8). Comes out of render-blocks.md
step 5 (okami-examples needs a way to fill the sim). Owner's decisions
are under *Decisions*; **Proposal** marks the agent's; **Open** marks
questions for the owner.

## Owner's brief (2026-12-03)

> We need to introduce a scene format. Let us create a TOML serialization
> of an ECS database that we can load through content. Content will load
> the ECS database and send a DeltaDatabase to any listeners, so it should
> send it to the sim workstream and the sim workstream can then treat the
> scene as it needs. A scene becomes an asset and the sim workflow will
> store the backend. And the database store allows you to spawn an
> instance of the scene in the current scene. However, there should be a
> component in the ECS that holds a reference to the underlying scene
> prefab. Please also add an entity hierarchy to the ECS. We specify a
> default scene in the config TOML.

## Decisions (owner)

S1. **A scene format: TOML, a serialized ECS database** (entities and
    their components).
S2. **Scenes load through content.** Content mails what it loaded as a
    `DatabaseDelta` to whoever listens: the sim workstream.
S3. **A scene is an asset.** The sim workstream keeps its backend (the
    loaded database, in its ECS's asset section, as the render workstream
    keeps GPU backends).
S4. **Database store spawns instances of a scene** into the current world.
S5. **An instance holds a reference to its scene** (the prefab): a
    component.
S6. **The ECS gets an entity hierarchy.**
S7. **A default scene is set in config** (TOML).

Answers (owner, 2026-12-03):

S8. **Game blocks move things.** A project's code adds blocks to the
    sim's Parallel phase; they find entities by query and change them
    through store pins. A scene file sets the world up.
S9. **Materials get TOML files; mesh data a fast-loading format** (not
    TOML).
S10. **A scene can hold any registered component type** (not a fixed
    set): deltas get type-erased columns for registered types.
S11. **World transforms are computed in the sim**, and sent to the
    renderer.

## 1. The file (Proposal)

`content/scenes/<name>.scene.toml`. Entities in order, each with a local
name (for references inside the file) and its components, by registered
name; asset fields are content paths:

```toml
[[entity]]
name = "world"
[entity.RenderSceneGlobals]
clear_color = [0.02, 0.02, 0.04, 1.0]
sky = "materials/sky.material.toml"

[[entity]]
name = "ring"
[entity.Transform]
translation = [0.0, 0.4, 0.0]

[[entity]]
name = "cube"
parent = "ring"                       # S6: the hierarchy, by local name
[entity.Transform]
translation = [3.0, 0.0, 0.0]
[entity.MeshDraw]
mesh = "meshes/cube.mesh.toml"
material = "materials/lit.material.toml"
color = [1.0, 0.3, 0.3, 1.0]

[[entity]]
name = "tree"
[entity.Instance]                     # S4/S5: another scene, nested
scene = "scenes/tree.scene.toml"
```

- **Components are serde types, registered by name** (`ComponentRegistry`:
  name → deserialize into a delta). Unknown names and fields are errors
  that name the file and the entity.
- **Asset fields** (`Resource<T>`) are written as content paths; loading
  resolves them through the registry, so a scene holds its assets alive.
- An importer (`PrefabImporter`, `.scene.toml`) checks the file at build
  time and compiles it as is (TOML).

## 2. The asset (S2, S3, Proposal)

- `Prefab` (front end, `Scene` until 2026-12-23: entity names and parents, so code can find
  "cube"); its data is a `DynamicDelta` (entities numbered in file
  order, components of any registered type).
- **Built:** `Prefab`, `PrefabImporter`, `PrefabInstance`, `Instantiate`,
  `PrefabUploader`, `PrefabBackend` are in okami-ecs (okami-asset can't depend
  on it; the data is an ECS type). Components are read at **load**, not
  build: the build's program (okami-content-builder) doesn't know a
  project's components. A `Resource<T>` field reads from a path through
  the loading thread's current `LoadContext` (`LoadContext::enter`), so
  a scene's assets load with it, and its data holds them.
- Content's `Load<PrefabImporter>` mails `Loaded<Scene>` (tag
  `Prefab::LOADED`); the sim workstream has a `PrefabUploader` block (its
  `GpuUploader`) that stores each scene's delta as a `PrefabBackend` in the
  sim ECS's asset section, and drops it on `Release<Scene>`.

## 3. Instances (S4, S5, Proposal)

- A store pin, `Out<Instantiate>`: `instantiate(&scene, parent) ->
  Entity` (a placeholder, like `Spawn`). Database store applies it: the
  backend's entities are spawned fresh, their local references (parent)
  remapped, and the root gets `PrefabInstance { prefab: Resource<Prefab> }` (S5).
  A scene not loaded yet: the instance waits (staged until its backend
  is there) (or fails: **Open**).
- **Built:** the instance is an entity of its own (the placeholder
  `instantiate` returns, made in its own stage after spawns and before
  writes, so the same step can give it a `Transform`), with the
  `PrefabInstance`; the scene's roots become its children (one root alone: below). **Any** new `PrefabInstance`
  does this (a store, `Instantiate`, a nested `[entity.PrefabInstance]` in a
  file): the world marks the entity, and database store expands marked
  entities at the end of every step whose scene data is there (waiting
  otherwise; a failed scene leaves the instance empty). Nesting stops
  at `MAX_PREFAB_DEPTH` (32), so a scene that holds itself ends.
  Despawning the instance takes its entities.
- **A scene with one top entity is that entity** (owner, 2026-12-11: "the
  way that prefabs are implemented is a little weird. The controller
  should be querying its parent, not grandparent"): the entity with the
  `PrefabInstance` becomes it, so there's none between it and where it's placed.
  - What the placement has itself wins, a component whole: its
    `Transform`, its name. The rest comes from the scene. Tags are both's.
  - The scene's tracks of its top entity's `Transform` move it from where
    it's placed, as they would from where its file has it.
  - A behaviour setting its `Transform` sets the placed one: its place in
    the level.
  - A scene with several top entities (a level), one whose top entity
    has a `PrefabInstance` itself, and a glTF file's go under the placing entity,
    as before. (A glTF file's top entity often holds a turn or a scale of
    its own that a placement's `Transform` would lose.)
- Nested `Instance` components in a file are expanded the same way.

## 4. The hierarchy (S6, Proposal)

- `Parent(Entity)` on a child; `Children` kept by the world (not stored
  by hand). Despawning a parent despawns its children.
- `Transform` is **local** (relative to the parent). `WorldTransform`
  is computed from it, and the renderer draws by `WorldTransform`
  (`RenderSet` sends it instead of `Transform`). Entities without a
  parent: world = local.
- **`PropagateTransforms` is a block** (owner, 2026-12-03), in the sim's Parallel
  phase, before database store. **No lag** (owner, 2026-12-03): it's
  built late, takes every block's unlinked `Store<Transform>` (so it
  runs after every block that moves things), lays those writes over the
  start-of-step transforms, and hands them on to database store with
  the world transforms it made. A `Transform` the game writes is on
  screen that step. Not seen until the next: a `Parent` written this
  step; blocks reading `WorldTransform` see the last step's. It writes
  only values that changed, so the delta stays small.
- The world refuses a `Parent` that would make a cycle or that doesn't
  exist. `Component::map_entities` remaps entities held in values
  (`Parent`) where they move to new ids: stores (placeholders) and scene
  instances.

## 4b. One set of entity ids (owner, 2026-12-03)

**Every workstream uses the same entity identifiers.** One allocator in
the process hands out ids, so the renderer's entity for a thing *is* the
sim's: a delta applies under the sender's ids, no map. A world holds the
entities it spawned (it owns them: despawning frees the id) and those it
mirrors (adopted from a delta: despawning only drops them here). A
mirror that meets a later generation of an index it holds drops the
earlier one (its despawn is still on its way from another sender), and
ignores an earlier one. The allocator takes a lock to spawn: never spawn
on the audio thread.

## 5. The default scene (S7, Built)

`[modules.sim] scene = "scenes/main.scene.toml"`: the sim loads it at
startup (through content, which must come first in `engine.modules`)
and instantiates it once loaded (`DefaultScene`, in `SimParallel`). Its
time starts then: `SIM_STEP` (what game blocks request) and the scene's
`RenderSceneGlobals::time` stay 0 until that step and count from it;
`SIM_CLOCK` is the sim's own, from its first step. So a scene's first
frame never shows half of it: **content sends a scene only once every
asset it names has settled** (owner, 2026-12-03; loaded or failed, and
their mail sent first), so its meshes and materials reach the renderer
before its entities do.

`fixed_dt = 0.02` makes every step after the first that long, whatever
the wall clock says: the same steps give the same scene (golden tests).

Game blocks (S8, Built): `okami_sim::register_with_game(&mut registry,
|game| { game.add("spin", Spin::default); Ok(()) })`. The fn runs at
the sim's configure (`game.context()` reaches the engine, for content's
ports); the blocks become children of `SimParallel`, linked by tag
(`SIM_STEP`), their unlinked queries and stores reaching the world.

## 6. Asset files (S9, Proposal)

- **Materials** (`.material.toml`, `MaterialImporter`):

  ```toml
  shader = "shaders/lit.wgsl"
  textures = ["textures/checker.png"]
  blend = "opaque"          # opaque | alpha | additive
  double_sided = false
  [defaults]
  glow_color = [0.2, 0.5, 0.9]
  ```

- **Meshes**: a source describes a mesh (for now `.mesh.toml`: a
  primitive and its sizes, `primitive = "cube"`, `size = 0.8`; glTF later)
  and compiles to `.mesh`: a small header, then the vertex and index
  bytes as the GPU takes them. Loading is a copy, no parsing.
- **Paths inside files** (a material's shader, a scene's assets) resolve
  when the file loads: `Importer::load` gets a `LoadContext` that turns
  a path into a `Resource<T>` through the registry and the content's
  ports. A file's assets load with it, and are held by it.
- **A file waits for what it names** (owner, 2026-12-03): content
  records the resources a load hands out (`LoadContext::recording`, as
  `Dependency`s) and keeps the file back until each has settled. Each
  message is sent before its resource is settled
  (`Loaded::announce` → send → `Settle::apply`), so whatever is settled
  has its mail out. Since a file is settled only after what it names,
  waiting is transitive. Files naming each other (a scene in itself) go
  out together; what's named goes first. Failures settle too (and show
  as failures), so nothing waits forever.

## 7. Registered components (S10, Built)

- `ComponentRegistry` (global, like the asset registry): a type
  registers under a name (`registry.add::<MeshDraw>("MeshDraw")`), with
  serde. Engine crates register their own (okami-ecs `Transform`,
  `PrefabInstance`; okami-visual, in `okami_visual::register`: `MeshDraw`,
  `SkinnedDraw`, `SpriteDraw`, `TextDraw`, `TextString`, `Pose`,
  `Camera`, `Sky`, `EditorIcon`); a project registers its own (in its game fn).
- `Camera` and `Sky` are components (not fields of the sim's
  `RenderSceneGlobals`, which holds the time and clear colour): a scene
  declares its camera, and a game moves it without racing the sim's
  time.
- **`DynamicDelta`**: a delta whose columns are type-erased (one per
  registered type present), deserialized from a scene file and applied
  to a world by the same rules as `DatabaseDelta<S>` (entities mapped,
  values set). `SceneData` is one.
- `Name(String)`: an entity's name from the file, for game blocks to find
  it (`Query<(Name, ..)>`).

## 8. Build order

1. **ECS** (done): `Name`, `Parent` + `Children` (despawn takes
   children), `WorldTransform` + the `PropagateTransforms` block; shared entity
   ids (§4b);
   `ComponentRegistry`, `DynamicDelta`. `Transform` reads from TOML.
2. **Asset files** (done): `LoadContext` in `Importer::load`;
   `MaterialImporter`; the mesh format and `MeshImporter`. In content,
   each loader serves its kind in the workstream's `LoadContext` (a
   queue beside its inbox); without content, `ContentPort::direct_in`.
   Importers match a name suffix (`material.toml`); the content browser
   too (`ContentSchema::kind_for_file`).
3. **Scenes** (done): `Prefab` asset + `PrefabImporter`; content serves
   them; the sim's `PrefabUploader` (backends, in `SimParallel`) and
   `Out<Instantiate>` (database store); `PrefabInstance`.
4. **The sim** (done): game blocks (S8, `register_with_game`),
   `scene = ...` (S7, `DefaultScene`; `SIM_STEP` is the scene's time,
   `SIM_CLOCK` the sim's), `fixed_dt`, `PropagateTransforms` in `SimParallel`; the
   renderer draws `WorldTransform` (S11; `RenderSet` holds it, not
   `Transform`).
5. **okami-examples** (done; render-blocks.md step 5): the six scenes as
   projects (scene, materials, meshes, textures, a module of game
   blocks); golden-tested by stepping the runtime by hand (content, sim,
   render, on one thread) into an offscreen target.

## 9. Open

- MIDI in the engine (the `notes` example played from MIDI inputs
  before it became a project): a module mailing note events to the sim?

- An instance of a scene that hasn't loaded yet: wait (staged until it
  loads), the agent's default.
