# okami: agent guide

okami is a **game engine** in Rust, for 2D and 3D games. A game is a project:
its own Rust crates, plus content (scenes, prefabs, materials, meshes,
textures) edited as text files and in okami's VS Code extension (scene
editor, inspectors, a live view of the running engine). Everything that runs
is blocks in workstreams, and each workstream that keeps a world has it in an
ECS. Steady frames, low latency and never crashing while a game runs matter
more than anything else.

It began as a toolkit for live musical improvisation with visuals. MIDI input
and real-time audio are still supported parts of the engine, and their
real-time rules below still hold.

The owner is learning Rust and Cargo through this project. Explain the *why*
behind Rust/Cargo choices briefly when you make them.

## Status

| Crate | State |
|---|---|
| `crates/okami-visual` | Working: the wgpu renderer as blocks of the `render` workstream (its own ECS): Begin waits for deltas (`AwaitDeltas`), acquires the target (`Target`) and turns mailed assets into GPU backends (`GpuUploader`); database load applies both deltas in Parallel; then `Frame`, one prep block per kind (sky, static mesh, skinned mesh, sprite/billboard, MSDF text: each uploads its instances and lists its draws, a `DrawList` with no camera; a kind is a block with a sub-block per pass it takes part in: `MeshRenderer` = `MeshPrep` + `MeshColorPass` + `MeshIdPass` + `MeshShadow`; the colour and ID ones record render bundles), **shadows** (one directional `Light` with `shadows`; how they're drawn is the project's `[modules.render.shadows]` (`ShadowSettings`: `distance`, up to 4 `cascades`, `map_size`): `Frame` fits a map per slice of the camera's view, owns and clears them, each mesh kind's shadow sub-block draws into it, lit shaders read it through `okami_shadow` in the lights' attenuation) and `ColorPass` (plays the kinds' colour bundles into an HDR image in one render pass; [render-passes](docs/design/render-passes.md)); **HDR and tone mapping** (`TonemapPass`, last: the HDR image into the target through the camera's `exposure`, `tonemap` (`none`, `reinhard`, `aces`, `agx`, `uncharted2`) and `gamma`; the editor's orbit view takes the scene camera's); materials' coverage and ID variants; `IdPass` (which entity is drawn where, only on a `PickRequest`: a `Picked` back); **debug drawing** (`DebugDraw`: points, lines, triangles for one frame, mailed every step to `AwaitDebugDraw`, drawn last by `DebugPrep`; [debug-draw](docs/design/debug-draw.md)); **visibility** ([visibility](docs/design/visibility.md): `BoundsTree` keeps the world boxes of what's drawn (meshes by `MeshBackend::bounds`, sprites and billboards by `SpriteDraw::world_bounds`, text by its laid-out glyphs) in an `okami-geometry` BVH, updated from `Changed<T>`; a tree per scene root (parentless entities share one); `Visibility` culls it per frustum (`FrameInfo::frustums`: each view's camera, its cascades; up to `MAX_FRUSTUMS` = 64) into `Visible`, a `u64` mask per entity; the prep blocks upload a section of instances per frustum and record a bundle per view; **every active view drawn** ([scene-forest](docs/design/scene-forest.md) step 2: a camera's `View { target, shows }`, one per target (`"main"` or a named `Target::with_named` offscreen target, `FrameTargets`), its scene's globals, sky and lights; a scene whose root is `Disabled` isn't drawn; the colour, tone-mapping and ID passes per view; named targets added and taken away while running (`TargetMail`, tag `TARGETS`); a `PickRequest` names its target, one target's picks a frame); `[modules.render.visibility]` `cull`, `show_bounds` (live; `ShowBounds` draws the tree); a `CullCamera` component culls the camera's passes from elsewhere (its frustum drawn); the `culling` and `cull_camera` examples). Named shader parameters; the scene as plain-data ECS components (`RenderSet`) naming assets by `Resource`, sent as `RenderDelta`s (`DatabaseDelta<RenderSet>`: only what changed); `Camera` (the lens, perspective or orthographic (`projection`, `height`: 2D scenes); placed by its entity's `WorldTransform`), `Sky`, `Light` and `Ambient` components (lights and the ambient light in a group 0 uniform every shader can read; the environment BRDF table at group 0 too, `okami_env_brdf`, [ambient](docs/design/ambient.md)); draw components readable from scene files; one example per kind (a sim world, a hand-stepped render workstream) with golden tests; `render` engine module |
| `crates/okami-examples` | The example scenes as engine projects (`projects/<name>`: scene file, graph materials and functions, meshes, textures) with game blocks in the sim; `cargo run -p okami-examples -- <name>`; golden-tested headless (content, sim and an offscreen render workstream stepped by hand at a fixed step) |
| `crates/okami-core` | Working: `Clock`/`Timestamp`, MIDI message types (parse/encode), keyboard/mouse/window event types |
| `crates/okami-io` | Working: hot-pluggable timestamped MIDI inputs, MIDI output; `MidiDevices`, the inputs as a `midi` workstream's block (each input's callback sends through its outbox, linked to audio by the `MIDI_IN` tag). Asset loading planned |
| `crates/okami-audio` | Working: `AudioEngine` trait (nodes → `NodeId`s, named params, plain-data `AudioWorld` per tick, live `MidiSender`) implemented by `BlockAudioEngine` on a real-time block workstream; test synth, filter, delay, gain, transpose; cpal output, offline rendering, no-alloc test |
| `crates/okami-block` (+ `okami-block-derive`) | Block platform steps 1–3, 5a and 5b: only blocks without children process (`#[okami_block::block]` on every `impl Block`; a composite's `process` never runs, warned at build: `Workstream::ignored_process`; [scene-forest](docs/design/scene-forest.md)); blocks, ports, interfaces, linking, `Workstream`, `#[derive(Ports)]`, mailboxes, `Engine`, rebuilding while running, linking by tag, Begin/Parallel/End phases (`Phased`, `SHOULD_LOOP`; a Begin's `RUN_PARALLEL` output skips a step's Parallel phase), inputs a block takes from (`#[input(take)]`, `Io::take`), Parallel phases always on rayon's global pool, as parallel as the links allow (`[engine] workers` sizes it), looping while any block's `SHOULD_LOOP` output is true, late blocks built after linking from unlinked marked pins, order edges (ordering without links), `Io::replace`, `MergeMode::Drain`, `Io::forward` (a `Forwarder`: send through a block's outbox from a driver's thread), `Io::blocking` (a blocking call an interrupt cancels), `Io::wait_any` (several inboxes at once), `WorkstreamThread`. Audio, sim and the ECS run on it |
| `crates/okami-sim` | Working (first slice): the `sim` module and workstream, with an ECS holding the scene: Begin waits for an applied delta (after the first n steps) and times the step, Parallel (`SimParallel`) sets the scene's time (`SceneClock`), keeps loaded scenes (`PrefabUploader`), instantiates the default scene (`[modules.sim] scene`, `DefaultScene`), plays scenes' animation tracks (`Animate`: `Transform`s typed, the rest through a `DynamicStore`; the game's `Out<TrackControl>`s), computes world transforms (`PropagateTransforms`), runs entities' behaviours (`RunBehaviours`: waves of signals in parallel until none is left, writes at the end of the step; clicks as rays (`Clicks`), the game's own blocks (`Game::behaviour_value`/`behaviour_timeline`) and signals (`Game::signals`: an enum), timelines made at run time, the node's `then` run once they're over (`NewTimeline`), signals from Rust (`SIGNALS`); [behaviours](docs/design/behaviours.md)), keeps the collision world ([collision](docs/design/collision.md): `Collider` components (shape inline, `offset`, `layers`, `mask`: **collision layers** by name (`CollisionLayers`; the project's in `[modules.sim.collision_layers]`, a symmetric matrix of which hit, a mask left out its layers' row; collision.md §12); `Collider2D` for 2D scenes: the same 3D collider flattened onto z = 0, its kinematic body locked out of z) → `ColliderChanges` → `CollisionWorldKeeper` → `Collision`, tag `COLLISION_WORLD`: a TLAS per scene root, raycasts, points, `world()` for contacts and casts; `in_scene(root)`: one scene's (`SceneCollision`); a step behind the transforms), moves kinematic bodies (`KinematicBody` beside a `Collider`: the game's desired velocity constrained by the world, move-and-slide with slopes, steps and ground snapping; bodies meet by `mass` (overlaps shared by inverse mass, `inf` for elevators, riding what you stand on, impulses and `crushed` reported); the game's `BodyCommands` (velocity changes, summed, and teleports) linked straight into `MoveKinematicBodies`, which moves bodies the step they're sent; `MoveKinematicBodies` → `Transform` and `KinematicMotion`; gravity is the game's), finds ways through `NavGraph`s (a component: nodes and edges; A*; behaviours' `find_path`; [navigation](docs/design/navigation.md)), makes **voxel brushes** ([brushes](docs/design/brushes.md) step 1: `VoxelGrid` (sparse chunks, cells a base64 binary string), `voxel keeper` → `VoxelEvent`s (create, remove, neighbour changed) → the game's brush types (`Game::voxel_brush`, `voxel_brush_fn`; `.icon(BrushIcon)`: the editor's palette; `.set(name)`: brush sets, a grid's `sets` naming those it's painted with in the editor) and chunk generators (`Game::chunk_generator`) → descriptions → `brush spawner`; `SetVoxels` at run time; **content brushes** ([content-brushes](docs/design/content-brushes.md): a grid's `sets` naming a generator's `brushes` output, its brushes made by content brush types: `Game::pixel_brush_type::<P>` (properties read as `P`, its default what an editor offers: `content_type_infos`, `registered_content_types`), the engine's `sprite` and `collider`; each brush's **look** chosen for its type (`Tile::look`, `Tile::sprite` → `Drawn`): a single tile, static or with **variants** (`variant_of`, `above = "filled"`, `left = "empty"`...: the most specific that holds), or **subtiles** (`look = "subtiles"`: a 2 × 3 block, each quarter of a cell by its sides and corner, four quarter sprites), by the neighbours it `joins`; `ContentBrushes` loads the sets, makes a brush again when a neighbour joining it changes, events waiting while they load); **pixel grids** ([2d](docs/design/2d.md) step 1: `PixelGrid`, the same runtime over two dimensions (`Dim`: `Voxels`, `Pixels`), `Game::pixel_brush`/`pixel_brush_fn`/`pixel_chunk_generator`, `SetPixels`, overrides by `cell = [x, y]`, painted on the plane z = 0); `Scene2D` on a 2D scene's top entity (`pixels_per_unit`); overrides (`BrushOverride`: a file entity that is what a brush made, its own components winning; in the scene editor a click selects what a brush made, and its first edit writes its override); the painting tool (the scene editor's B: a ray through the grid's cells, `VoxelGrid::raycast`; click or drag to add against a face or on the floor, a drag keeping to one plane, replace, Ctrl/Cmd to erase; one `voxels_painted` a stroke, written into the file); the same `VoxelBlocks` in the sim, Play and the editor); **sim blocks in the editor** (`Block::in_editor`: the editor makes its own of every sim block that says so, okami's and the game's, their debug drawing in its frame; `Game::add` takes a factory), runs the game's blocks (`register_with_game`) and collects their debug drawing (`CollectDebugDraw`, mailed to the renderer every step); `fixed_dt`; and database store makes the `RenderDelta`, End mails it to the renderer; n deltas circulate (default 2); **Play** (`play`, with `paused`: the scene editor's ▶): a `play` workstream, the same Parallel phase (and `follow editor view`) on **the editor's world**, stepped by the editor's mail (`PLAY`: start, view, step, dump, stop), its deltas mailed back to it (`PLAYED`) |
| `crates/okami-asset` | Working ([assets](docs/design/assets.md); steps 1–2 of [render-blocks](docs/design/render-blocks.md)): assets by path: front ends (`Texture`, `Font`, `Shader`, `Mesh`, `Skeleton`, `Material`) in reference-counted `Resource<T>`s from the global `registry()` (`load` through a `ContentPort` into content's loader, `insert` for generated assets, a loaded/failed flag, `AssetKey` with generations), `Loaded<T>`/`Release<T>` messages and their tags; the importers (texture: pictures; font; shader: the registry's generated shaders; **generator files** (`.gen.toml`, [scene-generators](docs/design/scene-generators.md): **every generated texture, material and mesh is an output of a generator** in one, in a scene (`A.scene.toml`, beside its entities, built apart from them to `A.scene.toml.gen`) or a library (`.gen.toml`); `graph::GeneratorFile` reads, checks and splits each output; `GeneratorImporter` builds them into shared files by what each computes: textures baked on the CPU **a texture at a time** ([asset-graphs](docs/design/asset-graphs.md): every node a block making a texture at its own resolution, texel-wise ops, functions per texel, whole-texture ops like `lookup`, `blur`, `height_normal`, pictures and other outputs as inputs) into `@textures/<key>.ktx2`, materials compiled to WGSL into `@materials/`, meshes (a `mesh`-typed graph of primitives sized by numbers and parameters, built a block per node, `graph::plan_mesh`) into `@meshes/`, brush sets (a `brushes` output: a `tileset` node's texture cut into `columns` × `rows`, its `tiles` table giving tiles a brush's `name`, `type` and properties; [content-brushes](docs/design/content-brushes.md)) into `@brushes/<key>.toml`, loaded as a `BrushSet` (`import::BrushesImporter`); the file's own output a redirect, loaded as `rock.gen.toml#rock.normal`, `#gen.out` in a scene, `scenes/main.scene.toml#gen.out` from elsewhere; `GeneratorBuild` builds one output on demand, for the preview); material and mesh load those), **glTF scenes** (`GltfImporter`: a `.glb` into shared meshes, textures and materials (the engine's PBR material, `engine:materials/gltf.gen.toml#pbr.material`) and its default scene, loaded by part (`chess.glb#mesh.0.0`) and placed by a `PrefabInstance`: imported, not edited), `LoadContext` (a file loads the assets it names, and holds them), engine files under `engine:` (the default material, a purple and orange checker a `MeshDraw` without one wears) and `ContentPort::direct`/`direct_in` (load without content). Content loads and releases through it; the renderer doesn't use it yet |
| `crates/okami-ecs` | Working (first slice): any workstream's ECS: generational entities, sparse-set components, `In<Query<Q>>` (read-only, start-of-step world; `Option`/`With`/`Without`), `Out<Store<T>>`/`Spawn`/`Despawn` (staged, last writer wins, placeholders), `Query::refresh_from` and `World::get_mut` for use outside a workstream, **per scene** (a query view's `by_scene()`, `in_scene(root)`, `scene_of(e)`; tags' `in_scene`: scene-forest step 4), wired by **database load/store** blocks built last, both in Parallel (`okami_ecs::phased`, `Configure::add_paced_with_ecs`); `DatabaseDelta<S>`: what changed in a watched set of components, made by database store (`In<DatabaseDelta<S>>`) and applied by database load (`Out<DatabaseDelta<S>>`), to mirror one world in another; **change tracking** (`In<Changed<T>>` from database load: the entities whose `T` was set or removed since the previous step, by the step's writes or the deltas applied, each once; the first step after a build reports all; `World::take_changes`); **excluded scenes** (`World::exclude_scenes(roots)`: left out of queries, `Changed`s and tag look-ups; the scene editor's other tabs while one plays); an **asset section** (components by `AssetKey`: `World::set_asset`, `In<Assets<T>>`, `Out<AssetStore<T>>`, asset changes in deltas, applied with no map); an **entity hierarchy** kept by the world (`Parent`, `Children`; despawn takes descendants), `WorldTransform` (the `PropagateTransforms` block, late: from the step's `Transform` writes, no lag), **tags** ([tags](docs/design/tags.md): `Tags`, a hash set of entities per tag in the world, `In<Tagged>`; declared in `[modules.sim] tags`), **one entity id space for every workstream** (a process-wide allocator; deltas apply under the sender's ids), `DynamicDelta` + `ComponentRegistry` (any registered type, read from TOML by name, and written back by its `Serialize`); **dumps** (`dump_world`: a world as a flat scene file, to load again and see a bug again; `set_generates` leaves out a component whose entities are written instead); **prefabs** (the loaded asset; docs/design/scenes-and-state.md's words): `Prefab` assets from `.scene.toml`, or `.prefab.toml` for one meant to be placed in others (the same file and importer, `okami_asset::import::SCENE_EXTENSIONS`; `PrefabImporter`), `PrefabInstance` (an entity with one becomes the scene's top entity, or, if it has several, gets them as children, made by database store once the scene's data is there), `Out<Instantiate>`, `PrefabUploader` (the sim keeps loaded scenes); **animation**: a scene's `[[animation]]`s and `[[track]]`s load as an `Animator` (an entity of the instance, its targets mapped to the instance's own, played per animation), `DynamicStore` (components of types chosen at run time, made by the registry's `MakeFn`), `TrackControl` (the game's play/stop/seek/speed of an animation by name, `fire` a state machine's trigger) linked by the late `TrackControlLinks`; **behaviours**: `[entity.Behaviour] run = [{ graph = "<name>", <variable> = <value> }]` (or `graph = "<name>"` for one) gives an entity a `Behaviour` (any number of its scene's graphs, each its own variables, started from the entity's values or the graph's; its scene's entities by name); the scene's state machines in its `Animator`, every animated field blended over weighted layers |
| `crates/okami-geometry` | Working (step 1 of [visibility](docs/design/visibility.md)): `Aabb` (union, surface area, overlap, `transformed` by a world matrix (Arvo), `repaired`), `Frustum` (six planes from a `view_proj` in wgpu's clip space; `test`: outside, crossing, inside), `DynamicTree<T>` (Catto's dynamic BVH: nodes in a `Vec` by index, sibling by branch and bound on the SAH, enlarged boxes, rotations after insertion and removal; `query_aabb`, `query_frustum` with a caller's `QueryStack`, subtrees wholly inside taken whole; `query_ray`: the nearest leaf by the caller's exact test, nearer child first, pruned by the best hit; `cost`, `validate`), `Ray` (`from_ndc` through a camera's inverse view-projection, `transformed` keeping `t`; `Aabb::ray_interval`/`ray_hit`: the slab test and the face entered); **collision step 1** ([collision](docs/design/collision.md)): `Convex` (sphere, capsule, cuboid, triangle; `raycast` in closed form, `raycast_transformed`), `Placed` (one under any affine transform: a core grown by a radius while the transform is a similarity, else whole by its support function), GJK (simplex solved in f64, never worse than its best round, normals from its last triangle) and EPA (flat overlaps reported as `Flat`, no holes), `closest`, `intersects`, `contact` (shortest way out, B towards A), `shape_cast` (conservative advancement, `CAST_TOLERANCE`; touching at the start, a hit only if the motion closes on the normal: moving away or along misses), `SurfaceHit` (was `BoxHit`); randomized checks over turned, scaled and sheared pairs; **step 2**: the `Collider` trait (given its `Placement`, answers in the query's space: `raycast`, `overlap`, `contacts`, `shape_cast`; `Part` paths of ids, `QueryContext` with a `QueryFilter` and pooled stacks, `Flow`), `Convex` and `TriangleMesh` (triangles in a margin-free `DynamicTree`, `MeshError`) as colliders, `DynamicTree::query_aabb_while`; **steps 3–4**: `CollisionWorld` (one `Tlas` per scene instance by root entity, behind `InstanceSet`; a placed scene a node of the scene above, `NodeCollider::{Primitive, Asset, Scene}`: only assets shared; changed only by `apply(&CollisionWorldDelta)`, everything named by entity, an `Owner` per node who alone moves it, refusals as `Refusal`s, boxes refitted upwards; `SceneRef`: a scene as a `Collider`; the sim's and the physics' worlds share only assets and keep in step by deltas alone), `DynamicTree::root_bounds`; `CollisionWorld::within(root)` (the queries over one top scene) and `top_scene_of`; **CSG** ([csg](docs/design/csg.md) step 1: boxes and wedges by union, intersection and subtraction (`CsgSolid::build`), every polygon keeping its `FaceId`, closed and triangulated); plain data, glam only. Used by the renderer's `BoundsTree` and `Visibility` and the sim's collision world |
| `crates/okami-animation` | Working ([timeline](docs/design/timeline.md)): a scene's `[[animation]]`s (`Animation`: `name`, `length`, `loop`, `autoplay`), `[[track]]`s (`Track`: its `animation`, an entity's `Component.field` or its whole `Transform` (keys of `translation`/`rotation_degrees`/`scale`, each part over the keys that have it; rotations slerped, bezier on the sphere; `degrees_near`), keys with `bezier`/`linear`/`constant` interpolation) and `[timeline] fps` (`Tracks`: `check`, `clips`), sampling (`Clip::value_at`, `Track::sample`: automatic clamped bezier, seamless closed loops); **state machines** ([state-machines](docs/design/state-machines.md): `[[machine]]`/`[[state]]`/`[[transition]]`, `Machines::build`, `MachinePlayer` (`fire` a trigger, `advance`, `layers()`: what to show, weighted), `blend_values`/`blend_rotations`); serde only, shared by the runtime, the editor helper and the WebAssembly timeline |
| `crates/okami-behaviour` (+ `okami-behaviour-derive`) | Working (step 1 of [behaviours](docs/design/behaviours.md)): a scene's `[behaviours.<name>]` graphs (`nodes` of `{ op = ... }`, exec wires `then`/`else`, data pins naming `"node.pin"`, variables, inline pure nodes; `Graph::read` checks ops, pins, names and that no wire loops), `Value` (bool, number, vec3/4, entity, none: a wrong type does nothing), and the interpreter `run` (one signal reaching one entity; reads through a `World` trait, returns `Effect`s: set a field, set a variable, play/stop, fire a trigger, send a signal). Events `on_tick`/`on_start`/`on_click`/`on_mouse_move`/`on`; actions `set`, `set_var`, `play`, `stop`, `fire`, `send` (to an entity or `children`), `branch`, `sequence`; pure maths, `select`, `vec3`, `get` (a `Transform` field), `parent`, `child` (by tag), `entity` (by name), `raycast`; **the game's signals and enum pins** (`#[derive(BehaviourEnum)]`, in `okami-behaviour-derive`; `declare_signals`, `Graph::check_signals`; `signal(..)`, `choice::<T>(..)`); a game's own blocks (`catalogue::register`, done by the program through `World::block`/`Effect::Block`; one that takes time, `waits`, goes on by `resume`); `catalogue` (every op's pins, for the editor). Plain data, generic over the entity type |
| `crates/okami-ui` | Working: `winit` engine module (feature `winit`: the window, input forwarded on the `ui` workstream, each kind's outbox providing a tag (`POINTER_INPUT`, `KEY_INPUT`, `TEXT_INPUT`, `WINDOW_INPUT`, `ALL_INPUT`) so a game block in the sim can request it); `canvas::GraphCanvas`, the one graph renderer (nodes, pin rows, wires, pan/zoom, dragging, selection; configured per view by a `CanvasViewer`); `GraphView` (read-only compute graph and block details, builds for WebAssembly) and `MaterialGraphView` (a material's graph: typed pins, constant/parameter nodes, textures, comments, functions expanding in place), both on it; `PropertyInspector` (schema-driven editor for layered settings) |
| `crates/okami-engine` | Working (first slice): projects (`okami.toml`, `config/engine.toml`, `content/`, `crates/`), `Module` trait + `Registry`, `Runtime` (startup workstream on the entry thread, then one thread per workstream, shutdown workstream after they stop; any failure skips the main loop; shared block `Engine`; a module may own the host loop), modules hand each other things by tag in startup/shutdown blocks (e.g. the window), `audio` and `midi` modules, the VS Code connection as workstreams, project template + `okami-project` tool (a new project: a git repository with okami as its `.okami` submodule, [projects](docs/design/projects.md)) |
| `crates/okami-content` | Working (first slice): importers (from okami-asset: textures, fonts, generated shaders, generator files (their textures, materials and meshes shared through a registry); from okami-ecs: scenes; matched by name suffix), a block graph per build (defaults → TOML overrides → compile), MD5 manifest so only what changed rebuilds, `okami-content-builder`; at run time the `content` workstream (per importer a `Load` block filling the registry's `Resource`s and mailing `Loaded<T>`, failures included, and a `Releases` block mailing `Release<T>`; `Inserts` for skeletons, made in code; one `LoadContext` shared by the loaders, so a material loads its shader) and `content` module |
| `crates/okami-protocol`, `crates/okami-vscode` | Working: the inspection protocol (JSON lines over TCP) and the connection that sends `Engine::snapshot`s to VS Code, as blocks: `Inspection` adds a `vscode-writer` (writes) and a `vscode-reader` (connects, reads) workstream to the engine it publishes |
| `crates/okami-webview`, `tools/okami-vscode` | Working: VS Code extension (plain JS): projects page + view (one project per window, opened in place; create/open/run; its okami submodule shown, fetched when missing), a Debugging tab (workstreams, and debug visualizers: [debug-draw](docs/design/debug-draw.md) §4), webviews (WebAssembly) running `GraphView`, the content browser (asset tiles with previews and thumbnails; the **Scenes** view: the same browser, scenes only (`ContentBrowser::scenes`), every scene (not prefab) of the content folder in one list, by stem, opened by a double-click; going inside a scene or library: its generators' outputs, a scene's animations, state machines and behaviours (opened in their tabs) and the assets it names; fields naming those in Properties are tile pickers), a Properties view (a project's live settings (Project Settings: the Projects view, `config/engine.toml`; its Collision Layers section the matrix of which layers hit, layers added and removed), written into the config and shown at once by the scene editor; the selected block's details (the inspector's live preview over them: the output, or the selected node), the content TOML settings in a property inspector, or a scene's selected entity) and the inspector (a `.gen.toml`'s outputs one at a time, any kind, picked in its header: the graph making it, its compile or bake blocks (the selected one's details in the Properties view, all in a Blocks tab), bindings, shader and errors, from `okami-content-builder --inspect`, places and comments saved into the generator's tables; a function file's too; a live preview of the output in the Properties view streamed from `okami-material-preview`, Bindings' values editable for it; a selected `tileset` node's **tile grid** in Properties instead: its picture cut into tiles, a tile's type (the game's, `OKAMI_DESCRIBE=brush_types`), name and properties, its look (single tile or subtiles: its 2 × 3 block outlined) and the brushes it joins, or the brush it's a variant of and its surroundings (a 3 × 3 of either / empty / filled), written into its `tiles` table); the scene editor (`*.scene.toml` and `*.prefab.toml`: Properties opened by a double-click, not a selection (so too in every graph view); the project's helper (one per project, shared by its scene tabs: `sharedHelper.js`) streaming the scene as edited, ▶ to play it as the game would (edits refused until ■), orbit camera, move/rotate/scale gizmo (W/E/R) written to the file, the voxel painting tool (B: click, drag or drag out a rectangle (Shift raises it into a box), replace, Ctrl/Cmd erases; one edit a stroke; the **Brush Palette** view in the okami sidebar: the painted grid's brush sets' types as tiles (every type if it names none; grouped by set; its icon, or a plain paintbrush), the only place to pick one, types outside the sets refused, user-given number keys 1–9, a double-click opening its definition: its generator's graph in the inspector with its tileset node and tile selected, or its Rust), snapping (the magnet and its steps, bottom left of the viewport), a right click's menu (Add Entity ▸ Light ▸ Directional or Point, Camera, Voxel Grid, Pixel Grid, prefabs placed lately first: placed under the click), VS Code's undo and save; the toolbar's dump button (the world as it is, played too, saved as a scene file through a save dialog); *okami: Open Recent Scene…* (the scenes opened, most recent first); the Scene panel: the entity tree from the text (under a voxel grid, what its brushes made, by cell and chunk, greyed: chosen as a click picks them), selection puts the gizmo on (a click in the viewport selects too; several with Ctrl/Cmd-click, the gizmo on the last, a drag moving them all), add/rename/delete/drag to reparent, copy/cut/paste/duplicate (the entities' text on the clipboard); the selected entity's components in the Properties view, values edited into the file (fields of collision layers, and a tile's brush properties of them, a drop-down of the project's layers as checkboxes: `layers.rs`), components added/removed; the Timeline (a bottom-panel tab): the scene's animations one at a time (added, renamed, deleted; length, loop, autoplay), its tracks, keys (diamonds; a Transform's parts on one track) moved/edited/deleted, snapped to the scene's frame rate, a playhead the helper draws at, play; a key button beside animatable values in Properties, animated values keyed at the playhead); the State Machines view (a bottom-panel tab: a scene's machines on the graph canvas, states and transitions added, wired, moved, deleted, their settings in Properties, a preview run in the view and drawn by the helper (`layers`), triggers fired by hand); an entity's behaviours in Properties (a list, each its variables' own values); the Behaviours view (a bottom-panel tab: a scene's behaviour graphs on the graph canvas, nodes added from the ops' catalogue, titled by what they do (no names), commented, variables as their get and set nodes (a variable is its nodes), wired by dragging pin to pin, moved, deleted, their pins edited in Properties, the text edited by the view through `toml_edit`) |
| `crates/okami-preview` | Working: the generator preview, `okami-material-preview`: any output of a `.gen.toml` (`GeneratorBuild`) drawn by the real renderer offscreen: a material on a stand-in scene for its domain (a material ball, a swaying tube, sprites, text, the sky), a texture baked on a labelled card (baked again for Bindings' values), a mesh in clay (its own content a generator file too, `preview.gen.toml`), **all blocks** (`app`): a `preview` workstream (`AwaitPreview` → `PreviewMaterial`: commands, pacing, hot reload, assets and deltas through its outboxes), `render` on its own thread ending in `Readback` (`viewport`, shared with okami-editor; it also mails every drawn target's picture once a step, `views`, each `Image` naming its target: `render_ports`), JPEG frames and commands as JSON lines through a `network` workstream (fed by a `stdin` reader workstream; an `encode` one, its JPEG encoder a block; the main thread only publishes snapshots), shown under Workstreams through the same pipes (`hello`/`snapshot` lines once VS Code asks), hot reload (the generator file and its functions, another domain too), parameter values for the preview only; **thumbnails** (`okami-thumbnails`: every asset of a built content folder drawn small into `<out>/@thumbnails/` with an index, outputs by the preview, scenes with the engine's components only, prefabs expanded; glTF files as their scene; a `thumbnails` workstream of blocks; run by VS Code's content browser whenever they're older than the build; scenes drawn again by the project's app with the game's code, `@thumbnails/game/`) |
| `crates/okami-editor` | Working (step 1 of [scene-editor](docs/design/scene-editor.md)): the scene editor's helper: a project's app in editor mode (`okami_editor::main`, `OKAMI_EDITOR`): run by `Runtime` with an `editor` module: its content and sim modules configured (the game's components; the sim `paused`, no workstream); an `editor` workstream: **an ECS workstream of blocks** ([editor-blocks](docs/design/editor-blocks.md); Begin: `await editor` (commands, frames paced by change, Play's phases), `hello`, `viewport size`, `play view`, `to game`; Parallel: database load, `scene text` (the text a scene placed by a `PrefabInstance`, its entities named by `PrefabIndex`), `gizmo`, `view`, `pick`, `selection`, `playhead`, `icons`, `outline`, `visualize`, `paint`, `made list`, `propagate transforms`, database store; End: `publish frame`, `say`, `send frame`) on the play's world and a `render` one ending in `Readback`, drawn offscreen (`OffscreenTarget::resize`) through an orbit camera (flat in a 2D scene: a `Scene2D` in the file makes it orthographic down −Z, panning (right or middle drag, Space-drag) and zooming about the pointer, the gizmo flat), the project's live settings (`ready { settings }`, `config` → `RENDER_SETTINGS`), a move/rotate/scale gizmo drawn as the renderer's debug drawing (on top) and dragged (snapped: `snap`, Ctrl inverts), or looked through the scene's camera at the playhead (`through`); a click picks the entity drawn there (the renderer's `IdPass`: `picked`); **Play** (`play { on }`): the scene made again from its text in the same world, then **the world is the play's**: the editor's Parallel phase is skipped (`RUN_PARALLEL`) and Begin and End forward the viewport's input to the game (`POINTER_INPUT`, `KEY_INPUT`, `WINDOW_INPUT`), the view (orbiting, or through the scene's camera: the play's `follow editor view` places it) and a step with each frame, the play's deltas drawn; ■ clears what played and makes the scene again; edits locked until stop; `dump` → `dumped`: the world as a scene file (during Play the play's, dumped between its steps); an asset dropped on the viewport is placed (`place` → `placed`: the ground under the pointer and the entity there; the extension adds a `PrefabInstance` or `MeshDraw` entity or sets a material); **tabs** ([scene-forest](docs/design/scene-forest.md) step 3b: every command and event names its tab (`TabCommand`, `TabEvent`; `""` the default, `OKAMI_EDITOR`'s scene), `open`/`close`; a tab an editor-only entity (`EditorTab`), its camera drawing into a target of its own (`tab:<id>`), its state components on it (`SceneTextState`, `ViewState`, `GizmoState`, ...); each tab paced on its own, one render step drawing them all; debug drawing per scene; step 3c: one tab plays, the others' scenes left out of the play's queries and changes (`World::exclude_scenes`) and kept at ■); JSON lines through okami-preview's network/encode workstreams (`okami_protocol::scene`); shown by the extension's scene editor tab, Scene panel and Properties view; **scene thumbnails** (`OKAMI_THUMBNAILS`: the helper driven by a `scene thumbnails` workstream instead of VS Code, every scene drawn as the editor makes it, brushes and all, into `@thumbnails/game/`) |
| `okami-plugin` (VST3) | Planned, not created yet. See [architecture](docs/agents/architecture.md), [design/engine.md](docs/design/engine.md) |
| `third_party/` | The Codicons font. See its README |

## Commands

```sh
cargo check --workspace                             # fast type-check, use constantly
cargo clippy --workspace --all-targets              # keep it warning-free
cargo test --workspace                              # unit tests + headless golden-image test per example
cargo xtask golden                                  # review golden-image failures, accept new images
cargo run -p okami-examples -- static_mesh   # an engine project in a window (also: sky, tentacles, text, sprites, notes, lights, signals, chess)
cargo xtask models                                  # download the models not in the repository (chess's glTF set)
cargo xtask env-brdf                                # bake the environment BRDF table again (after changing cook_torrance's D or G)
cargo run -p okami-visual --example mesh_pass        # one kind in a window (also: sky_pass, skinned_pass, sprite_pass, text_pass, lights, id_pass, debug_draw, tonemap_pass, shadow_pass, shadow_cascades, culling, cull_camera, ambient); Esc quits
cargo run -p okami-io --example midi_monitor         # print incoming MIDI
cargo run -p okami-audio --example play              # play the test synth from MIDI
cargo run -p okami-ui --example input_monitor     # a window; prints its keyboard/mouse events
cargo run -p okami-vscode --example demo             # a small engine for the VS Code extension
cargo run -p okami-engine --bin okami-project -- new <dir> --name <name>   # create a project (git repo, okami from GitHub as its .okami submodule; --repository <url|folder>)
cargo run -p okami-content --bin okami-content-builder -- <content> <out>   # compile content (no args: the project here)
cargo run -p okami-content --bin okami-content-builder -- --describe       # the importers' settings as JSON (for editors)
cargo run -p okami-preview --bin okami-material-preview -- <content> <file.gen.toml[#gen.out]>   # the inspector's live preview (JSON lines)
cargo run -p okami-preview --bin okami-thumbnails -- <content> <out>   # thumbnails of built content, into <out>/@thumbnails/
OKAMI_EDITOR=scenes/main.scene.toml cargo run -p okami-examples -- static_mesh   # the scene editor's helper (JSON lines; a project: cargo run -p app)
OKAMI_DESCRIBE=settings cargo run -p okami-examples -- lights   # the project's live settings as one JSON line (Project Settings without a scene)
OKAMI_DESCRIBE=brush_types cargo run -p app      # the game's content brush types and their default properties, one JSON line (the tile grid's types)
OKAMI_THUMBNAILS=1 cargo run -p app                 # a project's scene thumbnails with its game's code (brushes), into target/content/@thumbnails/game/
cargo xtask webview                                 # build the extension's WebAssembly graph viewer
cargo run -p okami-webview --example screenshot -- material <inspection.json> <out.png>   # a graph view as a PNG (workflow.md)
(cd tools/okami-vscode && npm test)                  # extension tests (Node, no dependencies)
cargo doc -p okami-visual --no-deps --open           # browse the public API
```

## Rules that are easy to break

- **Always `--workspace` for `cargo check`, `clippy` and `test`, never
  `-p <crate>`.** Cargo picks dependencies' features from the crates selected,
  so each `-p` can compile another copy of the dependencies and of every okami
  crate above them, and `target/` never drops the old ones (it reached 133 GB).
  To run fewer tests, filter: `cargo test --workspace --test scenes` (one test
  file) or `cargo test --workspace <part of a test's name>`. Where a wiki page
  says `cargo test -p <crate>`, do this instead. `cargo run` still needs `-p`.
- **Versions are pinned to match `egui-wgpu`** (egui/eframe 0.37, wgpu 30,
  winit 0.30). Don't bump wgpu or winit independently, and don't use winit
  0.31 (beta). An egui widget crate on another egui version must be
  vendored and ported into `third_party/` (see its README), not added
  alongside.
- **Every dependency version lives in the root `Cargo.toml`
  `[workspace.dependencies]`.** Member crates use `dep.workspace = true`.
- **`okami-visual` must not depend on winit** (dev-dependency for examples
  only). Windows and event loops belong to the application; in an
  engine, the `render` module gets the window from the startup
  workstream, by the `okami_engine::window::WINDOW` tag.
- **The renderer is blocks** (render-blocks.md): one block per job
  (`Target`, `GpuUploader`, `Frame`, a block per kind with a sub-block
  per pass it takes part in (render-passes.md P5), `ColorPass`), linked by tags, reading the scene and the backends
  through ECS pins. A new kind is a new prep block every pass draws
  (docs/agents/okami-visual.md, "Adding a kind"); a kind's `DrawList`
  never binds group 0 (the pass's camera).
  Assets reach it only as mailed `Loaded<T>` / `Release<T>`; GPU handles
  stay in backends, never in the scene.
- **`AudioEngine` is a trait** (`okami-audio/src/lib.rs`) implemented by
  `BlockAudioEngine` (modelled on the renderer's old `Renderer` trait): new methods go on the
  trait (with docs), then the impl, then the fake in
  `tests/audio_engine_trait.rs`. Blocks, `AudioDriver` and `okami_block`
  stay private; `AudioWorld` stays plain data.
- **The scene's components (`RenderSet`) must stay plain data:**
  `Resource`s, numbers, glam types. No wgpu handles, no `Arc`s to GPU objects. They
  live in the sim's ECS and travel in `RenderDelta`s.
- **`DatabaseDelta` stays generic** (okami-ecs): nothing renderer- or
  audio-specific in it; a workstream picks its components with a
  `ComponentSet`.
- **Deltas are never skipped.** A delta carries only what changed, so
  dropping one loses changes: the render workstream applies every delta
  that arrived, in order. Mailboxes never drop (see below), so any number
  may be in flight.
- **Every example is a golden-image test** (`test = true` in the crate's
  `Cargo.toml` + a `#[test]` calling `common::assert_golden`). A guard test
  fails if one is missing. Never accept a golden image you haven't looked at.
- **Nothing on the live path may panic on user input.** Shader compile
  errors return `RenderError`; missing resources are skipped silently.
- **Mailboxes never drop a message**, except fixed-size ones: a real-time
  workstream's inboxes, and any inbox (or listener) a real-time outbox
  sends to, which drop their oldest when full (growing would allocate on
  the audio thread). Don't send into a lossless inbox from a real-time
  thread outside the engine (a `MailSender` used there).
- **The audio thread must never allocate, lock, block or log.**
  `okami-audio/tests/no_alloc.rs` aborts if it does; extend it when adding
  to the audio path.
- **Everything is blocks** (owner, 2026-12-05: "I want everything to be
  in blocks where I can verify the structure of your code"). A program's
  logic lives in workstreams of blocks linked by tags and mail, shown in
  VS Code's graph: no main-thread loops doing the work, no
  `engine.listen` / `MailSender` to outside the engine (shown as
  `host`, or not at all). The main thread starts the runtime and
  publishes snapshots; a blocking read is a workstream of its own.
  Tests may step and listen by hand.
- **Platform-agnostic.** (Owner's requirement.) The owner develops on Windows
  and macOS, and nothing may depend on either: use cpal/midir abstractions,
  and keep OS specifics in docs or behind `cfg`.
- **Never work directly on `main`.** Before changing any file, create a
  branch for the task (`git switch -c <type>/<short-topic>`, e.g.
  `feat/particle-subrenderer`). Don't merge, rebase onto, or push `main`
  yourself; the owner merges. See [workflow.md](docs/agents/workflow.md#git).

## Wiki (read the relevant page before working in that area)

- [architecture.md](docs/agents/architecture.md): whole-system design, planned crates, threading
- [okami-visual.md](docs/agents/okami-visual.md): renderer internals (the blocks), frame flow, adding a kind
- [okami-io.md](docs/agents/okami-io.md): okami-core types (clock, MIDI), MIDI devices, event-to-sim time
- [okami-audio.md](docs/agents/okami-audio.md): engine/processor split, patches, real-time rules, timing
- [okami-block.md](docs/agents/okami-block.md): how the block platform's build/compile/step is implemented
- [okami-ui.md](docs/agents/okami-ui.md): the graph canvas, the graph and material views, the property inspector, the window module
- [okami-engine.md](docs/agents/okami-engine.md): modules, runtime threads, project config, template
- [okami-asset.md](docs/agents/okami-asset.md): assets by path: `Resource<T>`, the registry, generations, the messages
- [okami-ecs.md](docs/agents/okami-ecs.md): the ECS crate: storage, queries, stores, database load/store, how a step goes
- [okami-sim.md](docs/agents/okami-sim.md): the sim workstream, how frame deltas circulate with the renderer
- [okami-examples.md](docs/agents/okami-examples.md): the example scenes as engine projects, game blocks, the headless golden harness
- [okami-content.md](docs/agents/okami-content.md): importers, the build graph, culling by checksum, KTX2, the content workstream
- [okami-preview.md](docs/agents/okami-preview.md): the material preview process: its scenes, protocol, hot reload, parameter values
- [okami-editor.md](docs/agents/okami-editor.md): the scene editor's helper: editor mode, its world, camera, gizmo, pacing
- [okami-vscode.md](docs/agents/okami-vscode.md): the VS Code extension: projects page, inspection protocol, client, snapshot, graph view, WebAssembly build
- [dependency-notes.md](docs/agents/dependency-notes.md): API gotchas in wgpu 30 / glam 0.34 / winit 0.30
- [workflow.md](docs/agents/workflow.md): verifying changes, Windows shell quirks, git conventions
- [decisions.md](docs/agents/decisions.md): decision log with reasons; append to it
- [design/engine.md](docs/design/engine.md): **the engine, modules and projects** (what a
  project looks like, module lifecycle, threads now and later)
- [design/blocks.md](docs/design/blocks.md): **the block compute platform** (blocks, ports,
  mailboxes, workstreams, engine, ECS). The planned foundation for audio, render, sim and UI;
  read it before structural work
- [design/render-delta.md](docs/design/render-delta.md): **render frame deltas**: the sim sends
  only what changed; the render workstream keeps the scene in its ECS and its blocks query it
  (first slice built; resources in deltas and a retained GPU side still to come)
- [design/render-blocks.md](docs/design/render-blocks.md): **the renderer as blocks** (built):
  pass blocks recording render bundles (now prep blocks and `ColorPass`, render-passes.md), `GpuUploader`, every kind an asset, examples per block,
  engine examples in `okami-examples`
- [design/render-passes.md](docs/design/render-passes.md): **kinds and passes** (decided,
  2026-12-09; steps 1–3 built: prep blocks, `DrawList`, `ColorPass`; shader variants; `IdPass`): each kind prepared once per frame (a draw list), drawn by several passes (main,
  entity ID, later depth pre-pass and shadows), each its own camera, targets and shader variant
  (main, coverage, id) from the same material graph; picking as an ID pass run on a click
- [design/debug-draw.md](docs/design/debug-draw.md): **immediate-mode debug drawing** (built,
  2026-12-10): points, lines, triangles (and boxes, axes, circles, grids) drawn for one frame,
  depth-tested or on top; any block's `Out<DebugDraw>` collected by the sim's aggregator and
  mailed to the renderer every step (not the ECS), drawn last by the colour pass
- [design/navigation.md](docs/design/navigation.md): **navigation graphs** (built): `NavGraph`, `find_path`.
- [design/assets.md](docs/design/assets.md): **assets by path** (built): front-end structs in
  counted `Resource<T>`s from a global content registry, the ECS's asset section, `GpuUploader`
- [design/materials.md](docs/design/materials.md): **materials as shader graphs** (draft): one graph
  per material in TOML, material functions (shading models), a compiler to WGSL, shaders shared through
  a project-wide registry of compiled graphs, a material inspector
- [design/material-blocks.md](docs/design/material-blocks.md): **the material compiler as blocks**
  (built): every node a block, calls and bodies composites; one graph canvas for the workstream and
  material views; the inspector's blocks
- [design/ecs.md](docs/design/ecs.md): **the ECS** (draft): database load/store blocks built last,
  query and store pins, sparse sets
- [design/asset-graphs.md](docs/design/asset-graphs.md): **generating content with graphs** (step 1
  built: textures baked a texture at a time): one graph format, a `domain` per build target, baked
  on the CPU, every distinct asset one shared file; its files are generators' outputs now
- [design/scene-editor.md](docs/design/scene-editor.md): **the scene editor in VS Code** (decided,
  being built): a scene editor tab (viewport streamed from a helper engine, the file's text, undo, save),
  the Scene panel (entity tree), entities in the Properties tab, a move/rotate/scale gizmo
- [design/scene-generators.md](docs/design/scene-generators.md): **scenes made of generators**
  (draft, 2026-12-07; steps 1–2 built, 3–4 in part): generator graphs in a scene's
  `A.scene.toml` beside its entities (or `.gen.toml` libraries), each making textures, materials and meshes; generators reading each
  other's outputs; no standalone generated assets (built: every example converted); one inspector
  and preview for every output kind; prefabs placed into levels
- [design/state-machines.md](docs/design/state-machines.md): **state machines for scenes**
  (built, 2026-12-10): a scene's machines of states (playing animations) and transitions
  (named triggers or on finish, blending over a duration, optionally an animation of their
  own); the game fires triggers; the State Machines tab on the graph canvas previews them
- [design/behaviours.md](docs/design/behaviours.md): **behaviours** (step 1 built, step 2 in part, 2026-12-10):
  Blueprint-like graphs in a scene file an entity runs when signals reach it (`on_tick`, `on_start`,
  `on` a signal another sent); exec and data pins; the sim's `RunBehaviours` runs waves in
  parallel until no signal is pending, writes landing at the end of the step; clicks, raycasts, a game's own
  blocks and run-time timelines (§8), signals and enum pins defined in Rust (§9); the Behaviours tab in VS Code edits them (live signals next)
- [design/timeline.md](docs/design/timeline.md): **animation tracks and the timeline** (decided,
  2026-12-08; first step built): Blender-like tracks on any number/vector field (`Transform` too) in the
  `.scene.toml` in named animations (each its length, looping or not), seconds, a frame rate to snap to,
  the game playing them by name; the sim's `Animate`; the editor's playhead; a Timeline view in a
  bottom-panel tab
- [design/visibility.md](docs/design/visibility.md): **visibility** (built, 2026-12-11):
  `okami-geometry` (boxes, frustums, a dynamic BVH after Catto's GDC 2019 talk: branch-and-bound
  insertion, enlarged boxes, rotations); in the renderer `BoundsTree` keeps the tree, `Visibility`
  culls it per view (the camera, each cascade), each view drawing its own slice of the instances
  (the `culling` example: 1011 mesh instances drawn instead of 2885);
  okami-ecs change tracking (`In<Changed<T>>` from database load: what changed since the last step)
- [design/collision.md](docs/design/collision.md): **collision** (draft, 2026-12-20): one
  `Collider` trait (primitives, hulls, meshes, the TLAS itself); a TLAS of instances (a shared
  `Arc<dyn Collider>` under any affine transform) on `DynamicTree`, each leaf's BLAS asked in its
  own space; GJK on support functions; a `CollisionWorld` in okami-geometry, read-only during a
  step, changed only by `CollisionWorldDelta`s between steps (the sim's own, later a physics
  workstream's); a TLAS per scene instance, keyed by its root entity, nested as scenes are; the
  `Collider` component holds its shape (inline primitive or asset path) and the world is a cache
  built from components; deltas name everything by entity; only assets shared; one owner per node
- [design/editor-blocks.md](docs/design/editor-blocks.md): **the scene editor as blocks** (decided,
  2026-12-20; steps 1–4 built 2026-12-21): the editor an ECS workstream like the sim (database load, a
  block per job: scene text, selection, playhead, gizmo, view, pick, icons, outline, visualize,
  transforms, database store), the edited scene a real `PrefabInstance` instance; ▶ lends the same world to
  the play workstream (the editor's Parallel phase skipped, `RUN_PARALLEL`; Begin and End forward
  input, the view and steps), ■ gives it back (rebuilt from the text); next: components that expand
  into entities
- [design/brushes.md](docs/design/brushes.md): **brushes: generated scenes** (decided,
  2026-12-22; steps 1–4 built: the runtime and its blocks, okami-demos' maze and blocks level as grids, overrides (`BrushOverride`), the painting tool): a brush is an input plus generation, with edits on top; the first
  kind the voxel brush (a grid of palette numbers painted on faces, unbounded: a sparse map of
  chunks, the grid's chunk and cell sizes, its cells a binary string in the scene file; one brush
  per cell created with the grid and its cell, a chunk generator component per grid for
  whole-chunk geometry); a keeper,
  a collector of `CreateVoxelBrush`, a block per brush type and chunk generator describing what
  to make, one spawner; in the sim, Play and the editor; regenerated when cells change, at run
  time too (`SetVoxels`)
- [design/2d.md](docs/design/2d.md): **2D scenes and pixel grids** (decided, 2026-12-22; steps 1–3
  built): `PixelGrid` on the voxel brushes' runtime made generic over the dimension, `Scene2D` on a
  scene's top entity, an orthographic `Camera`; the editor's 2D view (flat: pan, zoom about the
  pointer, Space-drag) and a flat gizmo; step 3: okami-demos' platformer (run, jump, coins, spikes, a flag)
- [design/content-brushes.md](docs/design/content-brushes.md): **brushes made in content** (decided,
  2026-12-22; built: the `tileset` node, the `brushes` output, `BrushSet`; brush types and `ContentBrushes` in the sim; the palette's `brush_sets`; the tile grid in Properties (`OKAMI_DESCRIBE=brush_types`); okami-demos' platformer painted with them): a generator's
  `brushes` output lists brushes cut from a tileset, each a brush type (the game's Rust, typed
  properties) with properties; grids' `sets` name such outputs; the tile grid edited in Properties
- [design/scene-forest.md](docs/design/scene-forest.md): **one world, a scene forest** (draft,
  2026-12-23): one ECS world per workstream, a scene a root of its entity tree, scene-level data on
  the root, per-scene structures (collision) per root, blocks keep their own state, only blocks
  without children process; replaces [scenes-and-state](docs/design/scenes-and-state.md)
  (superseded: several ECS databases and stateless blocks, dropped)
- [design/csg.md](docs/design/csg.md): **CSG objects and face brushes** (decided, 2026-12-24; step 1 built):
  boxes and wedges combined (union, subtract, intersect) under a `Csg` entity, made at run time;
  each face of the solid keeps its identity and is finished by a face brush (the brush-type
  system; first the `material` type: one mesh per material, planar UVs); a triangle-mesh collider
  by default
- [design/tags.md](docs/design/tags.md): **tags** (built, 2026-12-11): the project's collection, hash
  sets of entities in the world, `child { tag }` in behaviours
- [design/projects.md](docs/design/projects.md): **projects with okami as a submodule** (built,
  2026-12-11): a new project is a git repository with okami at `.okami` as a submodule, pinned,
  edited in place (`submodule.recurse`, `push.recurseSubmodules=on-demand`); one project per VS Code
  window; no more `.okami` links
- [design/ambient.md](docs/design/ambient.md): **ambient light** (built, 2026-12-11): a scene's
  `Ambient` (light from every direction alike), shaded correctly by `cook_torrance` through the
  environment BRDF table (Karis's split sum, `F0·a + b`; the diffuse weighed by `1 − E`), baked once
  by `cargo xtask env-brdf` and checked in (okami-asset `env_brdf`); `lambert`/`blinn_phong` diffuse it

Keep this wiki current: if you change a design or learn a non-obvious fact,
update the matching page in the same change.
