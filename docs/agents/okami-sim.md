# okami-sim

The simulation workstream (design: [blocks.md §8](../design/blocks.md#8-simulation-and-the-ecs),
decision 27, [render-delta.md](../design/render-delta.md),
[ecs.md](../design/ecs.md) E9–E11). It steps the world (an ECS, holding
the scene as `RenderSet` components) and mails a `RenderDelta` (what
changed in the scene since its previous one, made by its database store) to
the render workstream each step, and runs its next step while that one is
drawn. Its Parallel phase holds the clock, the loaded scenes, the
default scene (`[modules.sim] scene`), the world transforms
(`PropagateTransforms`) and **the game's blocks** (`register_with_game`), which
move things by writing components. Scene-level data is on each scene's
root (any entity without a parent, docs/design/scene-forest.md): the default
scene's root gets its globals (the clear colour, the time) and material
values the step after it's made; every later delta carries only the time.
Until a scene's root has globals the renderer draws with the defaults (a
black background while the scene loads).

## Files

- `lib.rs`: crate docs (the pipeline diagram), `WORKSTREAM = "sim"`,
  `SimStep { index, dt, time, numbered }` (`Describe`), the tags `SIM_CLOCK`
  (Begin's step), `SIM_STEP` (the scene's step, from `SceneClock`: what game
  blocks request), `SCENE_STARTED` (`DefaultScene` → `SceneClock`),
  `START_SCENE` (Begin → `DefaultScene` and `SceneClock`: a scene to start,
  on the one step that starts it), `CHANGE_SCENE` (a game block's mail, or
  behaviours' `load_scene`, `ChangeScene { scene }` → `DefaultScene`: another scene instead;
  `set_camera` → `okami_visual::Presented` on the camera, off the scene's others;
  `host_game`, `join_game`, `leave_game` → `MULTIPLAYER_REQUESTS`, mailed to okami-net, which answers by `MULTIPLAYER`; `on_text` hears `TEXT_INPUT`),
  `SCENE_CHANGED` (`DefaultScene` → `SceneClock`, that step) and `EMPTY_RENDER_DELTA` (Begin → End),
  `register`, `register_with_game`; `StepClock` re-exported.
- `lib.rs`'s `EMPTY_RENDER_DELTA` is `Tag<Option<RenderDelta>>`: an emptied delta
  from Begin for End to hand database store.
- `blocks.rs`: `workstream(&SimSettings)` (a new ECS) /
  `workstream_with(&settings, &ecs)` / `workstream_with_parallel(&settings,
  &ecs, SimParallel)` = `build(ecs, SimBegin, …, parallel, Publish)`
  (`SimRoot`). **`build` is the one builder of both the sim and Play**
  (`okami_ecs::phased` and the phases' names); `StepClock` the one step
  timer both Begins use (first step dt 0, then `fixed_dt` or real time
  clamped to `max_dt`; `restart`); `SimParallel` is a container with children
  `scene clock` (`SceneClock`), `scene uploader` (`okami_ecs::PrefabUploader`:
  `Loaded<Scene>`/`Release<Scene>` → `PrefabBackend`s in the asset
  section; its tags go unmatched without content, a warning), `default scene`
  (`DefaultScene`), `run behaviours` (`RunBehaviours`, `behaviours.rs`,
  design/behaviours.md §4: every entity's `okami_ecs::Behaviour`; wave 0
  `start` (first step seen: no `Started` on it yet), clicks, keys, signals from outside, then `tick`; then waves of
  the signals sent, each wave's entities in parallel with rayon (`par_iter`
  over a flat list sorted by entity, in the step's scratch memory; split in shares of neighbours, each with a `Runner` (its arena and lists, kept), read back in order: deterministic),
  reading only start-of-step queries through a `View` implementing
  `okami_behaviour::World`, until none is pending or `MAX_WAVES` (64; the
  rest dropped, logged once); then the effects in order: `Transform` fields
  over the start-of-step value (`Store<Transform>`), other components as
  edits of their fields (`Behaviour::edit` → `DynamicStore::edit`, applied to the value the entity has
  when it's stored; a target outside the setter's scene is skipped), `play`/`stop`/`fire` on its
  `Out<TrackControl>` for the instance (`Behaviour::instance()`,
  the entity placing its scene, the default scene's too;
  none only for entities spawned without one: every instance), variables as
  `Store<Behaviour>`, then the timelines its blocks make; added before
  `animate`, whose input its track control is; design/behaviours.md §8:
  `clicks` (`Clicks`, `clicks.rs`: mouse presses as rays, tag `CLICKS`),
  the game's signals (`signals.rs`: `In<Messages<SignalMail>>`, for one entity or for
  each with a component (`To`), from the sim's blocks and from `PlayerInput`, whose
  `SIGNALS` inbox is for other workstreams; `Game::signals::<S>()`, given by
  the module's `configure` to `okami_behaviour::declare_signals`), and `BehaviourBlocks` (`behaviour_blocks.rs`: the
  engine's `raycast`, `own_player` (who's played here) and `find_path` (`navigation.rs`: a `NavGraph`'s `NavNode` and `NavEdge` entities,
  worked out into a `NavIndex` by `NavKeeper`, A* or Dijkstra (`NavAlgorithm`), the game's `NavCosts` enum; design/navigation.md; drawn by `DrawVisualizers`,
  `visualizers.rs`, when VS Code turns them on) and the game's, run through `World::block` and
  `Effect::Block`). A `NewTimeline` becomes an entity with an
  `Animator::through` and a `TimelineEnd`; `animate` gives what it moves the
  components `NewTimeline::set` timed (`TimelineEnd::passed`), writes that exact
  pose once it's `finished`, and the step after, `RunBehaviours` despawns
  it and goes on with what waited, `TimelineEnd::then`). Behaviours in Rust
  (`rust_behaviours.rs`, design/rust-behaviours.md): `Game::behaviour::<T>(name)` adds an `Of<T>`, known to
  `RunBehaviours` as a `Kind`; an entity's is copied out the first time it hears something in a step (`Held`, in `Working`
  beside the graphs' variables set), changes through the waves and is written at the end if it differs; its waits are in a
  `Waits<T::Parts>` beside it. Then `animate` (`Animate`, `animate.rs`: plays every
  `okami_ecs::Animator`, its state machines too: the game's triggers
  applied after its other commands, the blended values written, rotations
  kept near the transforms as last shown (its `transforms` query);
  timeline.md §3, state-machines.md §4), `track control links`
  (`okami_ecs::TrackControlLinks`, late: every game block's unlinked
  `Out<TrackControl>` → `animate`'s drained input, so any number may control
  animations (by name), no tag), `collect debug drawing`
  (`okami_visual::debug::CollectDebugDraw`, the aggregator: every block's
  `Out<DebugDraw>`, linked by the late `debug drawing links`, mailed to the
  renderer each step; design/debug-draw.md), `collider changes` and
  `collision world` (`ColliderChanges`, `CollisionWorldKeeper`, `collision.rs`, below), `propagate transforms` (`okami_ecs::PropagateTransforms`) and the game's
  blocks (`with_game(GameBlock…)`, added with `child_boxed` under their
  labels; `Game::add(label, make)` keeps a `BlockFactory`, so the sim,
  Play and the editor each make their own; `editor_blocks` picks those
  whose block says `in_editor()` (okami's `BrushBlocks` among them),
  carried by `SimParallel::with_editor_blocks` to `AwaitPlay::editor_blocks()`; `with_scene(Option<Resource<Prefab>>)` for the default scene:
  the builder hands it to `SimBegin`, which outputs it on `START_SCENE` on
  its first step); `with_scenes(Option<ContentPort<Prefab>>)`: what loads
  the scenes changed to (Play has none).
  `DefaultScene` (`#[state]` scene + done; a scene on `START_SCENE`
  replaces it and starts again): once `In<Assets<PrefabBackend>>`
  has the scene (loaded or failed) it writes `Out<Instantiate>` once;
  it outputs `started` (`SCENE_STARTED`) every step, true from then on
  (at once without a scene). **Changing scenes** (`ChangeScene::to(path)`
  mailed to `CHANGE_SCENE`; the last of a step wins): it loads the scene,
  the old one playing on; the step its backend is there it despawns every
  scene root (`SceneRoots`: parentless entities, so what the game made
  too) and instantiates the new one, `SceneClock` starting again. One that
  fails is logged and changes nothing. In the editor's Play it's only
  logged. Blocks keep their own state through it: key it by entity (ids are
  never reused) and drop what's gone. The sim's clear colour goes to `SimParallel`
  (`SimSettings::clear_color()`), for `SceneClock`. The three blocks.
- `module.rs`: `SimSettings` (`deltas`, serde alias `worlds` for old
  configs; `max_dt`, `fixed_dt: Option<f32>`, `server_tick_rate: f64` (60), `max_players: u32` (4, the host too; okami-net refuses more) and `timing` (not in the config; both below), `clear_color`, `scene:
  Option<String>`, `paused` (configure runs the game's setup, so its
  components are registered, and adds no workstream: the scene editor's
  helper), `play` (with `paused`: adds the `play` workstream instead,
  below); `check()`: `deltas` ≥ 1, positive `max_dt`/`fixed_dt`,
  `scene` a content path), `SimModule` (`with_game(GameFn)`; configure
  loads the scene through `ContentPort::<Scene>::from_engine`, so
  **content must come before the sim**, an error otherwise; calls the
  game's fn with a `Game` (`context()`, `add(label, block)`); adds the
  workstream on `Schedule::Thread`). `GameFn` is an `Rc<dyn Fn>`: the
  registry's factories and modules aren't `Send`.
- `tests/sim.rs`: the sim on a thread with the test standing in for the
  renderer (listening on `Publish`'s outbox by handle, returning deltas
  through `engine.sender_tag(DRAWN)`), and one test with the real render
  Begin (`AwaitDeltas`), database load applying into an ECS, and a stand-in
  Parallel querying the scene's time.
  `tests/module.rs`: registration, settings errors, a runtime that starts
  and shuts down, a game's fn called at configure, a scene without
  content failing. `tests/game.rs` (stepped by hand, `deltas = 1000` so
  nothing waits, `fixed_dt = 0.5`): fixed steps, the default scene made
  once its backend is there with its time starting then, a game block
  moving a `Transform` and `WorldTransform` following in the same step.

## How deltas circulate

n = `deltas` (default 1; at least 2 when taking turns, without threads) deltas exist; the sim runs at most
n − 1 steps ahead of the renderer. With 1, a step begins when the display is ready for its
frame (`AwaitDisplay`, then `AwaitDeltas` gives back what it held), so it has the newest input.

1. **`SimBegin` (Begin)** owns the `DRAWN` inbox (capacity n) and a
   pool of returned deltas (`#[state]`, so a rebuild loses none).
   - Steps 0..n: no wait; outputs `None` on `empty_render_delta` (tag
     `EMPTY_RENDER_DELTA`).
   - After that: if the pool is empty, `Io::wait(drawn, None)` parks the
     thread until the renderer returns one (or the workstream is
     interrupted: it outputs `None` and returns). Outputs the delta.
   - Then measures `dt` since the previous step's start (**after** the
     wait, so time counts from when the step really starts), clamped to
     `max_dt`, or `fixed_dt` if set; the first step's is 0. `time` is
     the sum of the `dt`s. Provided as `SIM_CLOCK`.
   - **The newest delta comes back last:** the render Begin
     (`AwaitDeltas`) keeps it until its next step begins, and gives it back before it waits
     for another. (The render module used to send a first delta of its
     own, which came back too and had to be dropped here; since
     2026-12-02 its first step simply doesn't wait.)
2. **Parallel:** database load (queries); `PrefabUploader` (scene
   backends); `DefaultScene`; `PropagateTransforms`; the game's blocks;
   **`SceneClock`**, the clock: reads `SIM_CLOCK`, `SCENE_STARTED` and
   every root (`SceneRoots`), provides `SIM_STEP` (the default scene's
   step: `dt` and `time` 0 until the scene starts, then `time` counts from
   that step, `#[state] start`); stores each root's `RenderSceneGlobals`
   (`globals`): a root with globals keeps its time from the step it was
   first seen (`#[state] starts`, by entity: that step's time less its
   `dt`, the step that made it), a root placed from a scene file
   (`PrefabInstance`) without them gets them and empty `MaterialValues`;
   the settings' clear colour goes to new roots, and to all when it changes
   (`#[state] given`), otherwise a root keeps the game's; database store applies it, then collects what changed in
   `RenderSet` into its output for `Publish` (it watches `RenderSet` from
   the moment it's built; the first delta holds the whole scene).
3. **`Publish` (End):** `#[input(take)] render_changes: In<RenderDelta>`
   (unlinked: database store fills it) and `#[input(take, requests =
   EMPTY_RENDER_DELTA)] empty_render_delta`. With an emptied delta from Begin: **`io.replace(render_changes,
   emptied)`** takes the full one and gives database store the emptied one to
   fill next step (no allocation). `None` while it has made fewer than n:
   `io.take(render_changes)` (database store makes a new one next step; counted,
   `#[state]`). `None` after that: Begin was interrupted, publish nothing.
   Sends it on its `render_delta` outbox (requests `FRAME_DELTA`). Provides `SHOULD_LOOP
   = true`.

## Going back in time

Between steps, `ecs.world().snapshot()` and `ecs.world_mut().load_snapshot(&s)`
(okami-ecs.md), and the next step is the one after the snapshot's. It needs steps that are
all as long (`Timing::Fixed` or `fixed_dt`): then the world's frames are the steps' numbers,
and `SimBegin` asks the world which is next (`StepClock::go_on_after`); a step's time is
counted from its number, not added up, so it's the same to the last bit.

**What a sim block may keep in fields**: caches made from components, and what the player
never notices. The rest is on entities: `Started` (had `on_start`), `SceneTime` (on a
root), `Heard` (what a grid's brushes know of it), `Animator::shown`. **Blocks tell each
other things with `Messages<T>`** (`messages.rs`: read the step they're sent, linked by a
late `MessageLinks<T>`), not mail: mail on its way is in no snapshot.

**Played together:** `ShareState` (`share.rs`) mails a host's state after each fixed tick (`SHARED_STATE`, a `SharedScene`: the network
cuts each client's from it). A client's `SimBegin` says which state it has (`STATE_HELD`). A
client's `SimBegin` hears them (`HOSTS_STATE`), and `FollowHost` (`follow.rs`) goes back to one as each tick
begins and steps again from there (design/multiplayer.md §6):

- **Several steps a tick:** `Follow::Again` ones have `StepKind::None` (nothing's published),
  `World::hold_deltas` (what changed is in the last step's delta) and `World::is_again`. They're not waited
  for: `STEP_AGAIN`. A block that mails something each step does it in these too.
- **`Lead`** makes the next tick due sooner or later (`next_in`), or jumps, by `INPUT_SPARE`.
- **`Prediction`** on the scene's root: how far ahead, how often wrong, by how much; logged every 600 states.
- **`Corrections`** on the scene's root, for the renderer to ease: `begin` keeps where all that's predicted was shown, and `compare`
  lists what's elsewhere once the world is at that tick again (the last few ticks' entries, as the renderer may take several at once).
- **Other players near one's own are predicted too** (`near.rs`, design/multiplayer.md §6, "Players who touch"): `Near::look` says who,
  only as a host's state is taken, before going back to it. Who's let go of is named to `StateReader::release`, which puts it right once more.
  A new rule about "one's own player" asks `World::is_own`, not `is_predicted`.
- `ScenePlay` on the root says which play it is, so a state of the one before isn't taken for this
  one's, and `in_step` once its ticks are the host's. Nothing is told the host before.
- **`SimStep::time`** is the scene's own (`SceneTime`) while played together: the same in every program.

A client's `PlayerInput` mails what it records for its own player, and each tick that it's at it
(`CLIENTS_INPUT`, `remote.rs`); the host's gets it (`PLAYERS_INPUT`), hears it in the tick it's of (`Others`),
and treats it as its controllers', in the wave it came with.

Not covered: the maze's `Shuttles`; a snapshot from before a `ChangeScene`; a
chunk generator's count of edits (`rebuild_after` over 1); a brush set still loading
(`ContentBrushes::waiting`); where the mouse is (`Clicks`).

Tests: `tests/rewind.rs`, and okami-demos' `platformer/tests/rewind.rs` (through
`Headless::sim()`): a new game should have one like it.

**What enters the predicted entities is recorded** (`signals.rs`, `PlayerInput`;
design/multiplayer.md §4): from another workstream (`SIGNALS`, wave 0), or sent by a
local entity's behaviours, in the wave it was heard in (`RunBehaviours` finds those, and
mails them to the record, `ENTERED`, there when the next step begins). Only what lands on
a predicted entity (`[entity.Server] predicted = true`): a new game marks its players. A step gone back to gets the signals
it had, so a test presses keys once. What comes while
steps are played again waits in the inbox for the next new one. Input by `KEY_INPUT` mail or
`on_key` isn't recorded: it's for local entities, which aren't stepped again.

**Who's playing** (`players.rs`; design/multiplayer.md §3): a scene holds its players,
`PlayedBy { player }`, all but the first `Disabled`. `PlayerChange` mail to `PLAYERS` switches
them (the `Players` block; it goes through the storage, since no query matches what's
disabled). `Role` mail to `ROLE` (`SimBegin`) says whether this is a host or a client, and which player is its own:
on a client only that one is predicted, and `To::Each` reaches only it (`World::is_controlled_here`).
Tests: `Headless::send(tag, mail)`; okami-demos' `platformer/tests/players.rs`.

## Timing: a step per frame, or a fixed tick

`Timing` (design/multiplayer.md §1). **`Variable`**, how every sim starts: a step per frame
drawn, paced by the deltas the renderer gives back. **`Fixed { rate }`**, for multiplayer:
the clock paces the sim, not the renderer, at `rate` or the project's `server_tick_rate`.
A block mails one to `TIMING`; `SimBegin` changes at its next step, there and back:

- Paced by how many deltas the renderer has (`SimBegin::out`, fewer than `deltas` to
  begin a step), so whatever number ticking made, no more than usual are on their way
  once it's variable again.
- Variable steps aren't numbered (`WorldTime::unnumbered`, `World::stop_frames`), so no
  history is kept, and nothing can be gone back to. The step's index and the scene's time
  go on through both.
- The renderer sees it by the deltas: one without a `Tick` ends the drawing between ticks.

With a fixed tick:

1. **`SimBegin`**: if no tick is due (`TickClock`), the step only sleeps until one is
   (`RUN_PARALLEL` false, `STEP_KIND` `None`; taking turns, it doesn't sleep). A step
   of its own, so that input that came meanwhile is in the tick. Else it begins it:
   `dt` exactly the period, `WorldTime { frame: step.index }`, a returned delta if
   there is one, `STEP_AGAIN` if another is due already.
2. **`Publish`** mails a `Tick` (its frame, when it was due, when it was ready) to `TICKS`,
   then the delta, made new if none had come back.
3. **The renderer** (okami-visual.md, `AwaitDeltas`) lets each delta in when it's due on
   screen and draws between the last two.

`MoveKinematicBodies` writes `Jump` on a teleported body, so it isn't drawn on its way;
a block that puts something elsewhere through its `Transform` should write
`Out<Store<Jump>>` too. Play in the scene editor still steps once a frame. Without a
renderer the sim ticks on.

## Gotchas

- **Deltas are never skipped or duplicated:** each holds changes no other
  has. The render inbox never drops one (mailboxes are lossless), so
  `deltas` has no upper bound.
- **No renderer, no progress:** without the `render` module nothing
  returns deltas, so after n steps the sim parks until shutdown (the
  build warns that `FRAME_DELTA` has no receiver). Fine for now; a
  headless sim would need a timeout or its own pacing.
- **Outside listeners:** `Engine::listen_tag` finds outboxes that
  *provide* a tag; `Publish`'s outbox *requests* `FRAME_DELTA`, so tests
  and tools listen by handle or ID (`end/render_delta`).
- **The clear colour is the sim's** (`[modules.sim] clear_color`, on the
  scene entity); without a sim, the render module's one frame is black.
- **A returned delta is refilled the step after it comes back:** database
  store fills the delta Publish handed it the step before. Only the
  buffer waits; each step's changes go out in that step.
- **Game blocks go in Parallel, next to `SceneClock`** (children of
  `SimParallel`): anything they give a `RenderSet` component (with
  stores) reaches the renderer by itself, and a `Transform` they write
  shows (as `WorldTransform`, what the renderer draws by) the same step:
  `PropagateTransforms` is a late child of `SimParallel`, so it takes every game
  block's transform writes and runs after them.
  Requesting `SIM_STEP` orders them after `SceneClock`.
- **Two times:** `SIM_CLOCK` counts from the sim's first step,
  `SIM_STEP` (and the scene's `RenderSceneGlobals::time`) from the step
  the default scene was made. Game blocks use `SIM_STEP`, so what they
  move agrees with the shaders' time.
- **The default scene comes whole:** content sends a scene only once
  the assets it names have settled (their mail first), so its first
  frame has its meshes and materials.
- okami-engine can't host this module (okami-visual depends on it, and the
  sim needs `RenderSet`), hence the crate.

## Collision (`collision.rs`)

Rebuilt 2026-12-20 on okami-geometry's collision world
([collision](../design/collision.md) §8; replaced `BoxCollider`, `Colliders`,
`CollisionTree`, `COLLIDERS`). Queries only: nothing is pushed apart yet.

- `Collider { shape, offset, layers, mask }` (scene files: `[entity.Collider]
  shape = { box = { size = [1, 1, 1] } }` / `{ sphere = { radius } }` /
  `{ capsule = { radius, half_height } }`, capsules along the entity's y;
  registered by `register_components`): the shape lives on the component
  (owner's decision); the world is a cache built from components, never
  saved. `ColliderShape::convex` makes okami-geometry's `Convex`;
  `ColliderShape::node_collider` makes the world's node: a primitive, or
  for `Mesh { mesh: Resource<CollisionMesh> }` (CSG objects' colliders)
  the shared `Arc<TriangleMesh>` the asset's front end holds
  (`NodeCollider::Asset`), or, for `Terrain` (`shape = "terrain"`), the
  ground of the entity's `Terrain` and `TextureCollection` (a `HeightField`, a new one when the heights are changed; `waiting` while its
  heightmap loads; design/terrain.md §6). `Collider` isn't `Copy` (the mesh's
  `Resource`); a mesh can't be a kinematic body's shape.
- `Collider2D { shape, offset, layers, mask }` (`ColliderShape2D`: `rect
  { size }`, `circle`, `capsule`; registered): `as_3d` the same 3D collider
  (a rect a box `DEPTH_2D` deep), placed by its world transform
  `flattened` onto z = 0; `effective_collider` (a `Collider` wins) is what
  `ColliderChanges`, the kinematic mover and the colliders visualizer use.
  A kinematic body with one is planar (no z, `BodyInput::planar`).
- **Collision layers** (`layers.rs`, [collision](../design/collision.md)
  §12): `CollisionLayers` (a `u32`; names or `"all"` in files, a newtype
  named `CollisionLayers` to serde so the probe finds its fields), the
  project's table declared by `SimModule::configure` from
  `[modules.sim.collision_layers]` (`declare_collision_layers`, a process
  global like tags; none: any name is every layer). `Collider.mask` is an
  `Option`: `Collider::hits` is it or `default_mask(layers)`, the
  layers' row of the symmetric matrix; what `ColliderChanges` and the
  kinematic solver use. Gotcha: tests that declare layers share the
  process's table (`layers::TEST_LOCK` in unit tests; an integration
  test file is its own process).
- **A TLAS per scene instance**, keyed by its root: an entity with a
  `PrefabInstance` (the default scene's root and every placed scene's). A placed
  scene is a node of the scene above; a collider a node of the nearest
  scene at or above its entity, placed relative to that root
  (`root⁻¹ · world · offset`); a root's own collider a node of its own
  scene. **No scene above: skipped, warned once** (owner's decision).
  Node ids are `Entity::to_bits` (`from_bits` back; added to okami-ecs).
- `ColliderChanges` (`collider changes`): from `Changed<Collider>`,
  `Changed<WorldTransform>`, `Changed<PrefabInstance>` and `Changed<Parent>` (a
  moved subtree) makes the sim's `CollisionWorldDelta` (tag
  `COLLIDER_CHANGES`): scenes added/removed (a placed scene moved to the top
  is removed and added again: no op takes a placed scene out), placed scenes
  moved, colliders set/moved/removed. It remembers what it told the world
  and sends only real changes: moves under `1e-5` aren't sent, so a root
  moving moves only its node above (its descendants' world transforms
  change, their placement relative to it doesn't).
- `CollisionWorldKeeper` (`collision world`): applies that delta (refusals
  logged) and keeps `Collision` in its output, tag **`COLLISION_WORLD`**: a
  game block asks with `#[input(requests = COLLISION_WORLD)] collision:
  In<Collision>`. The only writer; physics deltas will be applied here too.
- `Collision`: `in_scene(root)` → `SceneCollision`, one scene's queries
  (scene-forest.md step 4: what a game asks; `everywhere()` for all):
  `raycast(ray, max_distance, layers) -> Option<RayHit { entity, distance,
  point, normal }>`, `at_point`, `is_solid` (a 1e-4 sphere's overlap),
  `within()` for the rest (contacts, shape casts, `Part` paths). The same
  three on `Collision` itself ask every scene. `contains`, `world()`.
  `layers` arguments are masks (`ALL_LAYERS`). Behaviours' `raycast` asks
  the entity's own scene (`BlockContext::scene_collision`).
- **A step behind the transforms**, as before: a collider moved in step n
  is found there from step n + 1; a game waiting for its colliders checks
  `Collision::contains`.
- **Visualizers** (`visualizers.rs`, VS Code's Debugging tab): `colliders`
  draws every `Collider`'s shape (boxes, spheres' great circles, capsules'
  rings and sides) from the components; `collision_trees` each scene's TLAS
  (`draw_collision_trees`: every tree node's box, carried by
  `CollisionWorld::scene_to_world`, so a placed scene's turn with it).
- Tests: `tests/collision.rs` (a real sim: the step's lag, a placed prefab
  with its own capsule and a hat moving as one, removal and despawning, a
  collider with no scene skipped); behaviours' raycast tests.

**What begins to touch** (`collisions.rs`, [collision](../design/collision.md) §13): `FindCollisions` (`collisions`, after the
collision world) → `Collisions` (tag `COLLISIONS`) → `RunBehaviours`' `on_collision`; `Touching` keeps who touches whom in
the world. A hit's `Part` ends with the entity (`part.last()`); which triangle of a mesh or terrain is apart (`part.triangle()`).

## Kinematic bodies (`kinematic.rs`)

Built 2026-12-20 ([collision](../design/collision.md) §11). `KinematicBody`
(scene files: `[entity.KinematicBody] velocity`, `mass` (`inf` for an
elevator), `max_slope` (degrees), `step_height`, `skin`, `up`; registered)
beside a `Collider`; the game changes its velocity by `BodyCommands`
(`add_velocity`, summed over blocks; `teleport`), an output linked late
(`BodyCommandLinks`, `body command links`) into the solver's drained
`In<BodyCommands>`, so the solver runs after every sender and moves bodies
the same step; `velocity` is the solver's record, written back each step
(gravity is the game's).
`MoveKinematicBodies` (`move kinematic bodies`, after `collision world`)
gathers the bodies (one with no `WorldTransform` yet waits a step), leaves
every body and its descendants out of world queries
(`QueryContext::ignore`), works out riding (what each stood on last step
carries it: what it stands on moves first, and its move of this step is added) and runs `move_bodies`: each body alone against the level,
then the contact solve (overlaps shared by inverse mass, 8 Jacobi rounds,
what the level won't let one take going to the other), then ground and
crushing. It writes each `Transform` (the solver's: don't write it from the
game the same step; to put a body somewhere, `teleport` it: that step it's
there, its `KinematicMotion` starts over, and it's left out of the other
bodies' solve) and `KinematicMotion` (`velocity` with what blocked it
taken out, `moved`, `grounded`, `ground_normal`, `ground` (a body),
`touched`, `contacts` (`KinematicContact`: other, normal, impulse,
crushing), `crushed`). `move_bodies` is plain (no ECS), so it's unit-tested
against a hand-built `CollisionWorld`: falling, walls, corners, ramps
(walkable and not), steps (low and high), snapping off a low ledge and
falling off a high one, push-out, the plane clipping (a floor corner
too); equal masses meeting in the middle, 80 kg shoving 20 kg at the
inelastic speed and the impulse of their first touch, a crate against a
wall not pushed into it, stepping onto a low platform but not a high one, an elevator carrying a rider up exactly, a
platform carrying one sideways, an elevator crushing one into a ceiling,
a landing's impulse. `tests/kinematic.rs`: a real sim (falls, lands,
walks; no `Collider`: skipped; an infinite platform carrying a rider whose
solid hat it never meets). The `velocity` a game sets in step n is read in
n + 1 (queries are the start-of-step world).

## Sounds (`sound.rs`)

The components are okami-audio's (`scene.rs`), registered here. If the project has an `audio` module
(`SimParallel::with_sounds`), `publish sounds` (`PublishSounds`) mails the audio's own world what each step changed,
after database store ([design/audio.md](../design/audio.md)), so what a step starts is heard at once. `say who
hears` looks up beforehand what isn't in components (the `Role`, the scenes left out: a block can't both query the world and take
the step's delta). What `animate` started (`STARTED_SOUNDS`: an animation's `[[sound]]`s, design/timeline.md §9) goes
with them, as `OneOff`s. In Play too: its world holds the edited scene as well, left out.

## Play (`play.rs`)

The scene editor's ▶ (design/editor-blocks.md §4). With `paused` and
`play` the module adds a `play` workstream (`play_workstream`):
`AwaitPlay` (Begin) → `EcsParallel<SimParallel>` (the game's blocks, and
`follow editor view`) → `PlayPublish` (End), made by the sim's own
`build`, its steps timed by the same `StepClock`. Only the ends differ:
what wakes a step and where its delta goes. **Its world is the editor's**
(`AwaitPlay::ecs`: the editor builds its workstream on it): from `Start`
until the stop's step is sent back only the play touches it (the editor's
Parallel phase is skipped, `RUN_PARALLEL`).

- `AwaitPlay` sleeps on its inbox (`PLAY`, the editor's `PlayMail`):
  `Start`: the editor has just put the scene in the world (a `PrefabInstance`
  root, expanded by the first step's database store, so its behaviours
  first tick on the second step, as in the game); the clock from 0.
  `View(EditorView)`: where the editor looks from, from the next step.
  `Step(Option<RenderDelta>)` runs a step (the delta, emptied, for
  database store to fill); `Stop` despawns everything but `EditorOnly`
  entities, and runs one more step so its delta says so.
- `follow editor view` (`FollowEditorView`): `EditorLook::At { camera,
  transform }` places the editor's camera (its `View` stays on it);
  `Through(entity)` copies that scene camera's lens and world placement
  onto the editor's camera each step (a step behind the game) and says
  where it is
  (`PlayFrame::scene_camera`). Writes only what differs.
- `PlayPublish` mails `PlayFrame { delta, time, scene_camera, stopped }`
  (`PLAYED`) to the editor, not `FRAME_DELTA` to the renderer.
- No globals entity is made (the editor's world has the scene's): the
  scene's time goes back with each frame instead.
- Its `CollectDebugDraw` mails the game's debug drawing to the renderer
  as the sim's does (the editor sends none while playing).
- Tests: `tests/play.rs` (start, steps, stop, start again;
  `play_steps_as_the_game_does`: one scene in the sim and in Play, the
  same world step for step; the editor's view followed, given back on stop).

## CSG objects (`csg.rs`)

A `Csg` under another is a piece: `op`, and its shape as `Points`,
`EdgeTopology`, `FaceTopology` (their file form: data-and-brushes.md §2). One
that isn't is the object. The CSG build takes a mesh's faces as they turn (all
reversed under a mirroring transform) and triangulates any face not flat and
convex, each piece keeping its `FaceId`.

`csg` (`CsgBlocks`, a composite, `in_editor`) sits in `SimParallel` and in
`editor_blocks`. Its blocks hand on in one step, by tag; what they make is
in the world from the next:

- `csg composer` (`CsgComposer`; tag `COMPOSITES_MADE`): the pieces
  of a `Csg` with mesh data → the object's own `Points`,
  `EdgeTopology`, `FaceTopology` (its faces' channels the children's, and
  `source_child`, `source_face`) and `CsgComposite` (the exact solid, the
  children by place). A child's data, `Transform` or `Parent` changing makes it
  look; it composes only if what the `CsgComposite` in the world was made of
  differs. Its own writes come back to it as changes a step later: that
  comparison is what ends it. Islands are kept per object (`caches`, a
  `CsgCache`), so only those whose primitives changed are built again
  (csg.md §3, "Islands").
- `face keeper`, `face brushes`, `csg meshes`, `csg collider`: below.

A face's brush is a number of its object's palette (`BrushSets::palette`,
from 1), in the `brush` channel of its piece's faces, which the
composite carries; `Composite::face_brush` reads it. 0 (or no channel) is the
object's `Csg::brush`, 0 again the default material. A brush written where its
number goes fails to load, saying where it belongs. Objects don't nest: a
piece's own children aren't combined. The object's own mesh data are left out
of dumps and what's sent to other programs
(`ComponentRegistry::set_worked_out_by::<Points, CsgComposite>` and so on).
A piece's corner and edge channels carry over too (`compose.rs`'s `carried`);
corners and edges the cutting made have 0.

The scene editor's picking, outlines and element editing read these too
(`Composite::parts`, `solid`), a step behind a drag.

Brushes on an object's faces (`csg/faces.rs`) run as the grids' do:

- `face keeper` (`FaceKeeper`, tag `Faces::CHANGES`): `Faces` is a `Data`, its
  view `FaceData` (the composite, its `BrushSets`' palette, the
  object's default number), its item a `FaceId` (the child's place, the
  face's number there; all its pieces). It uses the grids' `Keeping`, but takes
  composites from `COMPOSITES_MADE`, so all is in the step they're composed in.
  A face changed if its outline did (`same_region`), its brush by value, or a
  value in a channel; `near` is the faces across an edge, by reach.
- `face brushes` (`FaceBrushes`): runs the triggered ones: `material` (a look
  only), and the game's types (`Game::face_brush_type`: reach 1;
  `face_brush_output`: any reach, may answer `FaceOutput::Keep`; both give a
  `FaceBrushType`, to put in brush sets with `.set("lamps")`; kept in
  `BrushTypes::faces`). A `Face` says why it runs (`change`), its
  `neighbours` and its channels' values (`value`). Entities go to the `brush spawner` as
  `Made` under `MadeKey::Face`; looks into `FaceLooks` on the object (tag
  `LOOKS_MADE` in the step). Objects named by `HIDE_BRUSH_MADE` (only the
  editor provides it; csg.md §9) have theirs made `Hidden`.
- `csg meshes` (`CsgMeshes`): a global brush, one `MeshDraw` entity per
  material under `MadeKey::AllFaces { brush: "meshes" }`, again when a shape or
  a look changed. Its meshes are inserted into the registry through a
  `ContentPort::from_fn` that queues the requests, then sent through the
  block's `Outbox<LoadRequest<Mesh>>`, so content passes them on to the renderer.
- `csg collider` (`CsgCollider`): another, every face's triangles welded into
  a `CollisionMesh` on one entity, on the `Csg`'s `collision_layers`/`collision_mask`; built again
  only when a shape changed (other layers take the same mesh).

What they make is marked `BrushMade`, its `grid` the object
(`MadeKey::is_of_mesh`). Faces have no overrides, and the editor doesn't list
what they made.

Gotchas:

- `tests/collision.rs` checks no tag with "collision" in it goes
  unanswered, except `csg collider`'s `collision_mesh::load` (no content there).
- A mesh path is new for every build (`csg:<object>/<build>/<n>`):
  `Registry::insert` returns the live resource when the path is taken.
- Without content (sim tests), those outboxes go unanswered: `tests/sim.rs`
  expects `csg/` ones among the unresolved tags.
- `dump_scene` leaves out what faces' brushes made.

Tests: `tests/csg.rs`. The `csg` example in okami-examples has a golden
image. Design: docs/design/csg.md.

## Point and edge brushes, trees (`brush/elements.rs`, `bvh.rs`)

`mesh brushes` (`MeshBrushBlocks`) sits beside `csg`: `point keeper` →
`point brushes`, `edge keeper` → `edge brushes`, on any entity with
`PointBrushes` or `EdgeBrushes` and the mesh data. One generic pair over
`Element` (`AtPoints`, `OnEdges`), on the grids' `Keeping`; a composite is
taken from `COMPOSITES_MADE`, so all is in the step it's composed in. Types:
`Game::point_brush_type`, `edge_brush_type` (a `reach`, may answer
`Output::Keep`; `BrushTypes::points`, `edges`). Items are told by index
(`MadeKey::Point`, `Edge`); no overrides, and dumps leave them out, as faces'
(`MadeKey::is_of_mesh`).

Points with the channel `id` have lasting numbers instead (`ElementId::Lasting`,
`MadeKey::PointId`), and can be overridden (`BrushOverride` with `point = N`).
Beside a `Terrain` a point's y is its height over the ground (`brush/ground.rs`,
`Ground`): nothing is made until the heights are loaded, and a point runs again
when the ground under it changed. The engine's type `prefab` (`PrefabBrush`)
then answers `Output::Move`: the same entities, put where they are now by the
spawner. Design: design/terrain-brushes.md §6.

`mesh trees` (`BvhKeeper`) brings `PointBvh` and `FaceBvh` up to the mesh data
of the entities that have one: in the world a step after the data.

**Many new items are made over several steps** (`Later`, in the data `Heard` keeps; [lod](../design/lod.md) §8):
until its turn an item's number is 0, as if it had no brush, so a diff makes it when it comes. Prefabs are
counted by their entities once they've loaded: more than 50 points wait for that. The order is by the
nearest player in a scene for several, else the camera; of a tick's steps on a client only the first makes any. `is_making(world)` says
whether any are to come (the editor goes on drawing frames till then).

Tests: `tests/elements.rs`; the `fence` example, with a golden image.

## Brushes (`brush/`)

design/brushes.md (§8 step 1 built, 2026-12-22). `BrushBlocks` (a
composite, child `voxels`) sits in `SimParallel`, so in the sim and in
Play, and in the editor's `EditorParallel` (`BrushBlocks::in_editor` is true:
the editor makes its own from `AwaitPlay::editor_blocks()`, as any sim
block that says so). The game adds types through `Game::voxel_brush`
(a block factory), `voxel_brush_fn` (a function, wrapped in `FnBrush`) and
`chunk_generator::<C>` (a function of its component and a `BuildChunk`);
`voxel_brush_output` is a function that answers its neighbours' changes too
(`Output::Keep` or `Replace`); they become `BrushTypes`, factories so each workstream makes its own
blocks, children of `custom brushes` (`CustomBrushes`, there only if the game has any).

**Pixel grids** (design/2d.md step 1): everything below is generic over a
`Dim` (`dim.rs`: `Voxels`, `Pixels`: the cell and size types, the
component's name, its tags, `to3`/`from3`); the voxel names are aliases
(`VoxelGrid = Grid<Voxels>`, `VoxelKeeper = DataKeeper<Voxels>`, ...).
`BrushBlocks` holds a keeper and a collector per dimension (`pixel
keeper`, `pixel brushes`) on their own tags (`PIXEL_CHANGES`,
`PIXEL_EVENTS`), so a voxel brush never hears a pixel
grid; one spawner takes both. Inside, cells stay 3D (`VoxelCells`, a
pixel's z = 0; `D::depth` keeps the keeper's neighbour search in the
plane); a brush sees `IVec2`. `MadeKey::Pixel`, `PixelChunk`: overrides
written `cell = [x, y]`. The game: `Game::pixel_brush`, `pixel_brush_fn`,
`pixel_chunk_generator` (a `BuildPixelChunk`). A brush's event and a
chunk build call the grid `now` (was `voxels`). `Scene2D`
(`scene2d.rs`) is only a marker the editor will read (step 2).

- `grid.rs`: `VoxelCells` (a sparse `HashMap<IVec3, Arc<Chunk>>`, chunks
  made by painting and dropped when emptied; clones share chunks, a
  changed one is copied by `Arc::make_mut`; `changes_from` skips chunks
  both share; `encode`/`decode`: the binary base64 form, re-chunked when
  the file's `chunk` differs, broken text an error), and the
  `VoxelGrid` component (file form `VoxelGridFile`: `cell`, `chunk`,
  `cells`), registered as `VoxelGrid` and
  marked `set_generates` (dumps write the made entities, not the grid). `Painted<D>` (`PaintedVoxels`, `PaintedPixels`) is a grid with
  its `BrushSets`: what brushes and chunk generators hear (`event.now`,
  `chunk.now`: `kind_at(cell)`), and `Painted::of(&world, entity)` for anyone
  else; it reads as the grid (`Deref`) and is no component.
- `paint.rs`: `paint grids` (`PaintGrids`, beside `run behaviours`, which hands it the signals for grids): the signal
  `paint` (`GridSignal`, the engine's own, declared beside the game's) written into the grid's component. The keeper hears
  in the next step. One that isn't shared is refused while playing together.
- `channel.rs`: a grid's other channels (`GridChannel`: a `u32`, `i32`, `f32` or
  `vec2`–`vec4` per cell, a `VoxelCells` of bits per word; `Grid::value`,
  `set_value`; `brush` is the cells), in the file's `channels` table, left out
  when there are none. A value changed runs its cell's brush again
  (`ValueChanged`: `voxel_brush_fn`'s makes itself again) and tells those near.
  A chunk with values alone is a chunk generator's too (`Grid::chunks`). No signal sets
  one yet (`paint` is the brush number's): a block writes the grid.
- `set.rs`: `BrushSet`, a `Brush` per nonzero number, and the component
  `BrushSets` beside a grid or a `Csg`: `sets`, the brush sets the editor offers
  (`allows`; none: every brush), and `palette`, a `BrushSet` whose entries are
  a type's name or a `FaceBrush` table. `MATERIAL_BRUSHES` names the set every
  CSG object has (never in `sets`).
- `data.rs` ([data-and-brushes](../design/data-and-brushes.md) §3): the model, for
  any kind of data. `Data` (its component, items, set, `diff`, `near`, `key`;
  every `Dim` is one, in `dim.rs`), and `voxel keeper` / `pixel keeper`
  (`DataKeeper<D>`: a copy of each grid to hand out;
  `Changed<VoxelGrid>` and `Changed<BrushSets>` diffed, from what its brushes last heard (`Heard`, on the
  grid's entity), brushes by value (a renumbered palette changes
  nothing; a new cell size, or other content sets, makes everything again); a `Trigger` for each item
  changed: `Removed { by }` to the brush it had (by the palette it had it from),
  `Created` to the new, or `Changed` (the same brush, another value in a channel), then
  `Touched` to numbered items whose type's reach covers it (items
  changed this step left out); `VoxelChanges` on `VOXEL_CHANGES`, with each
  grid's `DataDelta` (`All`, `Items`, `Gone`: what global brushes read) and
  every grid's snapshot). **A grid it hasn't seen
  whose `BrushMade` entities exist is adopted**, not made again: that's
  how ▶ plays what the editor made, and why the editor and the play don't
  make things twice in their shared world.
- `mod.rs`: `voxel brushes`
  (`VoxelBrushes`): the triggers as events (`Remove`, `Create`, `ValueChanged`,
  `NeighbourChanged`), by type (`VoxelEvents::of(kind)`,
  `VOXEL_EVENTS`); a kind no Rust type has goes to `content` (for the
  content brushes). `ChunkGeneratorBlock<C>`:
  counts edits per (grid, chunk), builds a chunk once `rebuild_after` are
  reached, every chunk of a new grid or of one whose `C` changed; keyed
  `MadeKey::Chunk { generator: C's type name, chunk }`.
- `content.rs` (docs/design/content-brushes.md): content brush types
  (`BrushTypes::content_type_of::<D, P>`, `Game::pixel_brush_type`: a
  `ContentFn<D>`, the brush's TOML properties read as `P`, its default when
  it has none; kept as `Arc<dyn Any>` and downcast by dimension), the
  engine's `sprite` and `collider` (`BrushTypes::with_engine_types`, which
  the sim module starts from; `SpriteBrush`, `ColliderBrush`), `Tile`
  (`number`, `uv_rect`, `material`, `sprite(event)`/`tinted`), and
  `ContentBrushes<D>` (`voxel content brushes`, `pixel content brushes`):
  every `content` event's grid's sets that name a part (`#`) loaded through
  the module's `ContentPort<BrushLibrary>` (`BrushTypes::set_brush_sets`, from
  content); a grid's events wait in order while any of its sets is
  pending; a waiting `Create` whose cell has been painted over since is
  dropped, as is one whose grid has other content sets since; a kind no set has, a type the game hasn't, properties that
  don't read: warned once, nothing made.
- `made.rs`: `Made`/`MadeEntity` (descriptions), `BrushOutputs` (Marked,
  drained; `BrushOutputLinks`, late, links every block's `Out<BrushOutputs>` to
  the spawner), `BrushMade` (on every made entity), `brush spawner`
  (`BrushSpawner`): the last description of a key this step wins; it
  despawns what the key made (found by `BrushMade` in the step's start
  world) and spawns the new ones as the grid's children (or of another of
  the same description, by name), their components through a
  `DynamicStore`; a `Remove` with no new description despawns; a grid
  whose `VoxelGrid` went loses all it made. All at the end of the step, so
  a removed brush still sees what it made while it reacts.
- **Overrides** (`made.rs`, design/brushes.md "As built (step 3)"):
  `BrushOverride` entities under the grid are what their brush makes
  under that name; the spawner skips the components they have of their
  own (types not in `BrushMade::written`, checked with
  `World::has_component` on `QueryView::world()`), keeps them when the
  brush is made again, despawns them with their cell at run time. One that
  comes or goes has its cell or chunk made again (`GridKeeper::overrides_of`). Made
  `Transform`s go through a typed `Store<Transform>`: `propagate
  transforms` ignores a `DynamicStore`'s, which left an override's world
  transform a step late.
- Tests: `tests/voxel.rs` (a test game: a block type, a function type with
  reach 1, a chunk generator; made on load, removal heard first, repaint,
  neighbours remake or keep, `rebuild_after`, painted at run time, a grid
  gone), the unit tests in `grid.rs` (binary form, re-chunking, diffs,
  file form), and okami-examples' editor test
  `voxels_in_the_editor_and_play`.

## Characters posed by clips

`PlayClips` (`clips.rs`, "play clips", in the Parallel phase and the editor's
blocks): each `ClipPlayer { clip, speed, start, looping }` becomes the `Pose` of its
entity, by the scene's time alone ([third-person](../design/third-person.md) §1). A clip is bound
to the skeleton of the first `SkinnedDraw` under the entity by joints' names; nothing is written
until both are loaded, nor while the pose stays the same. In the scene editor it stands at `start`.

`PlayTrees` (`trees.rs`, "play trees") poses by an animation tree instead (§2): `TreePlayer { tree }`, `TreeValues` (its
parameters the game sets, by name), `TreeState` (made and kept by the block: where it is in the tree, and where its entity was,
to measure how it moves). A tree is worked out on a skeleton once (`Bound`: joints by name, where each clip's stride starts, layers' joints).
With `[feet]` in the tree, `feet.rs` (`stand`) then bends the legs (§5): a foot down stays where it was put, on the ground a ray finds; where
each is held is kept in `TreeState`. The block runs after `propagate transforms` (`PLACED`), so it knows where things end this step.
**A timeline's clips** (§4): `Animate` says by `LAID` (`laid.rs`, `LaidOut`) which clips lie over whom and how much, and whose
`Transform` has keys; `PlayTrees` and `PlayClips` blend them over their pose before the feet are held, kinematic bodies are put where
the keys say, and `ThirdPersonWalk` lets go of a player who's led.
`examples`: `locomotion`, `doorway`; `tests/all/locomotion.rs` measures how far the feet slide (`cargo test --workspace --test all locomotion -- --nocapture`).
