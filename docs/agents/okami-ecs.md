# okami-ecs

Implements [design/ecs.md](../design/ecs.md) (first slice, E5, and the
deltas of E9–E11): any workstream may have an ECS; blocks reach it through
**query** and **store** ports that two blocks built last, **database load** and
**Database store**, connect, both in the **Parallel** phase. Worlds mirror each other
through **`DatabaseDelta<S>`**: what changed in a watched set of components,
made by database store and applied by database load. Since scenes.md (S6,
S10, S11): an **entity hierarchy** kept by the world (`Parent`,
`Children`), **world transforms** (`WorldTransform`, the `PropagateTransforms`
block), **entity ids shared by every world** (one allocator), and **`DynamicDelta`** + **`ComponentRegistry`**
(components of any registered type, read by name from scene files).
Rests on okami-block's late
blocks, port marks, order edges and `MergeMode::Drain`
([okami-block.md](okami-block.md#late-blocks-marks-and-drain)).

## Files

- `lib.rs`: crate docs (a full example, run as a doctest), `Component`
  (marker trait, `Clone + Send + Sync`: `impl Component for X {}`, or `#[derive(Component)]` (crate `okami-ecs-derive`), which
  also writes `has_field(name)`, `field(name)`, `set_field(name, Value)` and `set_text(name, text)` (any type serde
  reads from a text): what lets tracks and behaviours set its fields
  (`fields.rs`: `AnimatedField`, the types a `Value` fits; the derive finds which fields are one by method
  lookup, `Probe`; `#[serde(rename)]` followed; `#[component(crate = okami_sim::okami_ecs)]` where
  okami_ecs isn't a dependency). Another default method,
  `map_entities(&mut self, map)`: a component that holds `Entity`s (only
  `Parent` so far) overrides it, and it's called wherever a value moves
  to new ids: `apply_store` (placeholders → real),
  `DynamicDelta::spawn_into` (numbered → fresh); `apply_delta` uses it
  only to adopt the entities a value refers to); implemented here for
  `okami_asset::Transform`, which the orphan rule allows only here or in
  okami-asset), `Ecs` (`Arc<AtomicRefCell<World>>`:
  `world()`, `world_mut()`).
- `entity.rs`: `Entity` (index + generation; generation `u32::MAX` marks a
  **placeholder**, numbered from a process-wide atomic counter so parallel
  Parallel blocks never collide). **One allocator for the process**
  (`static ALLOCATOR: Mutex<Allocator>`: generations per index, a FIFO
  free list so indices come back as late as possible): `allocate`,
  `release` (bumps the generation, skipping `u32::MAX`). `Entities` is a
  world's membership: per index the generation held and `Held::{No,
  Mirrored, Owned}`; `spawn` allocates (owned), `adopt` mirrors,
  `despawn` releases only owned ids. `Entity::numbered(i)`: a
  `DynamicDelta`'s own numbering. While a `Lease` is out (each `Snapshot` has
  one), ids released since are kept aside instead of freed, for `revive`.
- `snapshot.rs`: `World::snapshot()` → `Snapshot` (every entity and storage,
  cloned: no list of types, so none is forgotten; not the asset section),
  `World::load_snapshot`. Loading logs only what differs, by the storages' stamps, for
  `Changed` and deltas; keeps the order components are gone through; starts histories
  over. Cost: a clone of everything each time (nothing is shared yet).
- `Disabled` (`hierarchy.rs`), below a scene's root: left out of queries, tags and signals
  (`World::is_left_out`: it, or a scene left out), not colliding. `Changed` and
  `QueryView::get` still give it. On a root only "not looked at". Nothing is disabled in a scene
  that's edited (`Editing` on its root: the scene editor's, but for Play; it goes to the
  renderer too, so it's drawn).
  **What's disabled is still seen and heard**: `Query<EvenDisabled<(..)>>` matches it too, for what shows the
  world, makes it heard, or makes what's seen (the renderer, `PlaySounds`, brushes and CSG objects). `Hidden`
  (in scene files too; each program's own over the network) is what makes it invisible and silent. A player nobody
  plays (`PlayedBy` beside `Disabled`: `World::is_unplayed`) is hidden without being marked.
- `state.rs`: `StateWriter` (host) and `StateReader` (client): a scene's `Server` entities as bytes
  (`wire.rs`: TOML values, compactly), what's changed since the scene was made
  (design/multiplayer.md §8). `follow` must see the scene in its first step: it notes the stamps to
  compare with. Bytes are kept per component by stamp, so only what's changed is written again.
  `write` gives a `SceneChanges` (each component with the tick it last changed); `since(tick)` is what a client that
  has that tick's state is sent, `since(None)` everything. The reader merges it into all it was told
  (`has`: the tick it's at) and refuses one that goes on from a state it hasn't got (`can_read`).
  Types go by their place in the sorted names of `ComponentRegistry::sent()` (`add` and
  `add_state`), which only the same build agrees on.
- A scene's `Animator` is sent as its place alone (`SentType::of_animators`: playbacks, machines' states), onto the one the
  client has from the scene file; one made while playing (`Animator::through`, a timeline) with its poses.
- What animators make of shared entities (`Animator::makes`) isn't sent: `Is::AsMadeBy` names the animator. The writer compares, to
  the last digit, so both ends must work it out alike, from what's sent alone.
- `SpawnedBy { by, key }` (marks.rs) on what's made while playing: its marks are `by`'s, and it has the same name everywhere
  (`SharedName::By`). A client's own of a name the host doesn't tell of is despawned as a state is read. What a client made
  without it has no name, and `correct` leaves it alone.
- `wire.rs` says a value's repeated texts once and packs lists of `f32`s.
- `World::shared_name(root, e)` and `SharedNames::find`: an entity's name in every program (serde), for
  anything else that's sent; `to_bytes`/`from_bytes`: any serde value, compactly, safe to read.
- `StateReader::read` also puts right what the client steps itself, by comparing bytes (`correct`); what the
  state doesn't mention is as `follow` first saw it. The world must be as of the state's tick. Entities
  given another `Transform` are placed again (`place_again`), as the step before would have.
- For steps on the way to one that's drawn: `World::hold_deltas`, `World::resume_frames`.
- On a client `World::is_followed(e)` (shared, not predicted): database store drops writes of
  the *sent* types to it, spawns under it and its despawn, but not a block's whose pins are
  `Store::derived()` (what it only works out from other components). A type
  that isn't sent may be written: it's each program's own (the grid keeper's notes).
- `PlayedBy { player }` (`marks.rs`) and `World::role` (`Role`: alone, host, client): on a client, only its own
  player is predicted (design/multiplayer.md §3), and those `predict_players` names, while near it. `is_own`: predicted and nobody
  else's; `may_be_predicted`: marked so, whoever plays it. Going from predicted to followed, tell the `StateReader` (`release`).
- `marks.rs`: `Server { predicted }` and `Client` (design/multiplayer.md §3). Unmarked is
  local; `Server` goes down the tree, `Client` under it is the way out, the nearest counts
  (`World::server`, `is_local`, `is_predicted`). `World::is_again`: the frame
  was stepped already. Then `is_left_alone(entity)` for local ones: the stores drop what's
  written to them, but for `WorldTransform` and what
  goes with the step (`Component::GOES_BACK`: the scene's clock), and database store
  despawns what was spawned local (`Resolve::finish`: only then is it known under what it is).
  `load_snapshot` leaves local entities as they are. **A test that goes back must mark what
  it expects back.**
- `storage.rs`: `SparseSet<T>` (pages of 1024 sparse slots made on first
  use, dense `entities`, `values` and `stamps` (which write each is of, unique in the
  process: equal stamps, equal values), swap-remove keeps them dense;
  `shape` and `written`: a stamp each of the set as a whole, another whenever its
  entities or their order change, and whenever anything in it does: compare them to skip
  work made from it. `World::shape_of::<T>`, `written_of::<T>`, `hiding`), `TypeMap` (maps by
  `TypeId`, which isn't hashed again),
  `AnyStorage` (the world's type-erased map); `AssetSet<T>` (the asset
  section: `HashMap<AssetKey, slot>` into dense `keys` and `values`).
- **The asset section** ([design/assets.md](../design/assets.md) §7):
  components by `okami_asset::AssetKey` instead of entity.
  `World::{set_asset, asset, asset_mut, remove_asset, asset_storage}`; no
  spawn or despawn (despawning entities never touches it). Watches log
  asset keys per type too (`touch_asset`); `collect` turns them into the
  delta's asset lists; `apply_delta` applies them **before** the
  entity changes of the same type, by key (no map). Pins: `In<Assets<T>>`
  (`view().get(key)`, `iter()`; a `QueryKind` mark, so database load feeds it
  and database store runs after its readers) and `Out<AssetStore<T>>`
  (`set`/`remove` by key; a `StoreKind` mark, stage Write, never
  dropped).
- `hierarchy.rs`: `Name(String)` (serde transparent), `Parent` (private
  field: `new`, `get`; overrides `map_entities`), `Children` (`pub(crate)`
  Vec, read-only outside: `iter`, `as_slice`), `WorldTransform(Mat4)`,
  `PropagateTransforms`, a **late** Parallel block (`r.late_child(.., LateScope::Parallel)`, added
  before database store; its `register_late` drains every unlinked
  `Out<Store<Transform>>` into an input `writes`, lays them over the
  start-of-step transforms (placeholders skipped) and passes them on as
  its output `moved`; output `Store<WorldTransform>`): what moved
  (those writes, `Changed<Transform>`, `Changed<Parent>`) and all under it walked with a
  stack, from its parent's `WorldTransform`, nothing else looked at; an entity gets a `WorldTransform` if it has a `Transform` or a
  `Parent` (parent's × own, identity for what's missing); writes only
  changed values (exact `Mat4` equality: recomputing unchanged inputs
  gives the same bits), removes stale ones. Reads the start-of-step
  world: one step behind the game's writes. `propagate_transforms(world)`
  does the same to a world outside a workstream (okami-editor's world,
  okami-preview's scene thumbnails).
- `dynamic.rs`: `DynamicDelta` (entities numbered `0..n`, generation 0,
  `Entity::numbered`; one type-erased `Column` per type, a boxed
  `Changes<T>`, in first-set order; `set`, `get` (last set), `changes`,
  `spawn_into(&mut World) -> Vec<Entity>`: all fresh entities first, in
  order, then each column, values cloned and mapped; `Clone` via
  `clone_box`).
- `registry.rs`: `ComponentRegistry` (name → `Entry { TypeId, type_name,
  set: fn(&mut DynamicDelta, Entity, toml::Value), write: WriteFn, generates }`,
  `T: Component + Clone + DeserializeOwned + Serialize` read with
  `toml::Value::try_into` and written with `toml::Value::try_from` (`Serialize`
  must write what `Deserialize` reads: types read through a file form
  (`from`/`try_from`) write theirs with `into`, `Pose`, `TextString`);
  `set_generates(name)`: a component that makes entities of its own (the
  maze demo's `Maze`), left out of dumps; `set_tool_fields(name, fields)`:
  fields a tool writes, never a person (a `VoxelGrid`'s `cells`, a
  `BrushSets`' `palette`), which editors don't show (`tool_fields(name)`);
  `set_range(name, field, a..=b)`, `set_color(name, field)` (`FieldMark`; `marks(name)`): what a
  field's numbers mean, only for showing (the Timeline's curves and gradients, Properties' swatches and sliders); `set_icon(name, icon)`,
  `set_icons`: a Codicon's name, shown beside it in editors (`icon(name)`); `writers()`; `add` is
  idempotent for the same type, `NameTaken` for another;
  `global()` = `LazyLock<RwLock<_>>` with the builtins (`Transform`)),
  `ComponentError { Unknown, Invalid { name, message }, NameTaken }`;
  `choices(name)`: the type's `field_choices`. **Defaults, for editors**
  (`set_defaults(name, toml::Table)`, as a file writes them;
  `add_with_defaults::<T: Default + Serialize>` derives them;
  `defaults(name)`: in the struct's field order, from the same probe,
  `field_names`): never used to read a file. The builtins give
  `Transform`'s (`rotation_degrees`, not the quaternion); okami-visual
  derives `Camera`'s and `Light`'s and writes the draws' (not their
  asset fields), checked against their `Deserialize`
  (`defaults_are_what_files_get`).
- `animation.rs` (timeline.md §3): `Animator` (a scene instance's tracks
  on an entity of their own, `Name` "animation", a child of the instance:
  `Arc<AnimatorData { tracks, groups }>` shared by instances, `targets`
  (mapped by `map_entities`, so each instance animates its own), per track
  `Playback { time, playing, speed }`; `advance(dt)`, `control(name,
  TrackAction)`, `values()` (now) / `values_at(t)` (the editor's playhead):
  per animated component a copy of the one the file has (`Base`: read from its
  table **once**, by `Group::read` as the scene loads, in its `LoadContext`) with each
  track's field set (`Component::set_field`; a `Transform` track's `Pose` sets the
  parts it has). A field with no default that the file leaves out takes its
  track's first key. No TOML while playing),
  `TrackControl` (the game's
  commands, `Marked`, drained) and `TrackControlLinks` (late: links every
  unlinked `Out<TrackControl>` to every `In<TrackControl>` in Parallel). The
  format and sampling are `okami-animation`'s (`Track`, `Key`, `Value`,
  `Interpolation`).
  **Behaviours** (design/behaviours.md): `behaviour.rs`'s `Behaviour`
  component (graph index into an `Arc<SceneBehaviours>` shared by the
  scene's behaviours and instances: graphs, entity names, the components they set
  (`SetComponent`: each entity's as the file has it, else its defaults, read once; a `FieldEdit` sets fields
  of the current value, or of that if there's none, through `set_field`/`set_text`), the `LoadContext`; `me`, `top` (the topmost scene
  instance, the entity placing the scene), `entities` (the scene's, mapped
  per instance by `map_entities`), and its `runs`: each a graph and that
  behaviour's variables, read and written by `run` index). The importer's
  `read` takes `[entity.Behaviour]` out of the components (not
  registered: it names graphs of the file; `read_runs`: `run = [{ graph,
  <variable> = <value> }]`, the table itself as one, or empty), and
  `run_values` checks each entity's own values are its graph's variables,
  of their kind; `read_behaviours` reads
  `[behaviours.<name>]` (`okami_behaviour::Graph::read_open`; nodes no registered block does are
  an error only in `load_scene`, as unknown components are) and checks the
  names, animations, machines and triggers it uses; `load_scene` checks its
  `set` components are registered (unless `load_known`) and gives each
  such entity its `Behaviour`. `behaviours` is in
  `GeneratorFile::SCENE_KEYS`.
  **Sounds** (`[[sound]]`, design/timeline.md §9): `TimedSound`s (the cue, its clip loaded), `sounds()`;
  `advance_through(dt, started)` tells which were gotten to. An animator with only sounds moves nothing.
  **Clips** (`[[clip]]`, §10 there): `TimedClip`s; `laid(..)` tells which lie on whom, how far in and how much.
  **State machines** (design/state-machines.md): `AnimatorData` also holds
  the scene's built `machines` (okami-animation `Machine`s, from
  `[[machine]]`/`[[state]]`/`[[transition]]`, checked in `read_tracks` with
  the tracks) and `owned` (the animations a machine plays: their autoplay
  and `TrackControl` play/stop don't apply); `Animator::players` one
  `MachinePlayer` each. `fire(machine, trigger)`, `moving()` (anything
  playing or a machine), `layers()` (every playing animation at weight 1,
  plus each machine's `MachinePlayer::layers`), `values_of(layers)`: per
  field `blend_values`/`blend_rotations` over the layers that animate it,
  with the file's value as the base (a `Transform`'s parts default to
  identity), so two layers on one field **average**. `values_near` /
  `values_of_near` take the rotation each target shows now (its
  `Transform`), so a blended rotation keeps its way round rather than
  flipping to the short way mid-blend (state-machines.md §3). `TrackControl::fire`
  queues a `TriggerCommand`.
  `values_near` works in the caller's scratch memory (`Io::scratch`) and gives
  `Animated`: a `Transform` typed, others boxed.
- `dump.rs`: `dump_world(world, registry, keep) -> Dump { text, warnings }`:
  every entity `keep` takes as an `[[entity]]`, parents first (depth first),
  names from `Name` made unique (`wall.2`; `entity.<n>` without one),
  `parent` by name when the parent is kept; every registered component but
  generators, `PrefabInstance` left out once expanded (its entities are written:
  flat); entities with nothing written below them left out; behaviours and
  animations not written (warned, as comments at the top). Floats an `f32`
  held are written as the `f32` (`tidy`). okami-sim's `play::dump_scene`
  keeps all but `EditorOnly` and the globals. Tests: `tests/dump.rs`.
- `registry.rs` also: `DynamicValue` (a boxed component of a type chosen
  at run time: `insert_into(world, entity)`, `as_any`, `into_any`),
  `MakeFn` (`maker(name)`: TOML → `Box<dyn DynamicValue>`), `type_of(name)`;
  `store.rs`'s `DynamicStore` stages them (Stage::Write, with the typed
  stores).
- `choices.rs`: `field_choices::<T>()`, the words each enum field of a
  struct takes in files, for editors' drop-downs. No reflection: `T` is
  read from a probe deserializer holding no data, which notes the
  field names serde's derive passes to `deserialize_struct`, then once
  per field offers a map with only that field, whose value notes the
  variants passed to `deserialize_enum` (through `Option`, newtypes and
  `#[serde(from)]`) and stops with an error. A hand-written
  `Deserialize` that doesn't ask for a struct gives nothing.
- `prefab.rs` (scenes.md §1–3; `scene.rs` until 2026-12-23): `Prefab` (front end: `entities:
  Vec<PrefabEntity { name, parent }>`, `find(name)`; `Asset` with data
  `DynamicDelta`, tags `okami_ecs::scene::*`), `PrefabImporter`
  (`scene.toml` → `scene`, config `scenes.toml`; `read` checks the shape:
  `[[entity]]` (and the scene's generators, `[generators]`/`[parameters]`,
  built by the generator importer, left out here), names unique, `parent`
  by name, components are tables, no cycles; `[[animation]]`s,
  `[[track]]`s and `[timeline]` checked (`okami_animation::Tracks::check`,
  `Track::check`, naming an entity; `[timeline]` then dropped: it's the
  editor's); the `Animator` plays per animation (`Clip`s; `animations()`,
  `control(name, …)`, `TrackControl` by animation name); compiled = the
  entities and tracks re-serialised; loading a scene with tracks adds one
  more entity, last, with its `Animator` (each animated component made once
  with the first keys to check it; `load_known` leaves out tracks of
  unknown components); `PrefabImporter::load_known` loads skipping components
  nobody registered (named), for tools with only the engine's
  (thumbnails); `load` spawns
  one delta entity per file entity, sets `Name`, `Parent`, then each
  component through `ComponentRegistry::global()` inside
  `cx.enter(..)`; errors name the entity), `PrefabInstance { prefab }`
  (registered builtin), `Unexpanded { depth }` (crate-private marker),
  `MAX_PREFAB_DEPTH` = 32, `PrefabBackend { Loaded(Arc<DynamicDelta>),
  Failed(Arc<str>) }` (asset section, by the scene's key), `PrefabUploader`
  (Parallel block: inboxes requesting `Prefab::LOADED`/`RELEASE`, output
  `AssetStore<PrefabBackend>`).
- `world.rs`: `World` (spawn, despawn (removes from every storage), `get_mut` (direct changes),
  insert/remove/get, `storage::<T>()`, `entities()`, `dropped()`). **Change
  tracking**: `watch::<S>()` adds a `Watch` (per type of the set, a log of
  entities set or removed on; despawns of entities that had one of them);
  `insert`, `remove` (if something was removed) and `get_mut` (whether or
  not you change it) log; `collect(&mut DatabaseDelta<S>)` turns the logs into
  a delta (repeats removed, first-change order kept; values cloned as they
  are now) and empties them; a fresh watch's first collect holds every
  value instead. **Per type for blocks** (`Changed<T>`, visibility.md §3):
  `track::<T>()` adds a `Track` (a log of `(entity, had one just
  before)`; every `touch` passes `had`, so `insert` looks first);
  `despawn` logs tracked types the entity had; `take_changes(&mut
  Changed<T>)` keeps each entity's first entry (what it had at the last
  take), puts it in `set` if it has a `T` now, else in `removed` if it
  had one (added-and-gone: neither), and empties the log; a fresh track
  (new, or reset: `track_also`, which database load calls at every build,
  adds its types and restarts every track, keeping other workstreams' on
  the same world; `restart_changes` restarts them all, at the scene
  editor's handovers to and from Play) reports every entity with a `T` in
  `set` and logs nothing until then. **Mirroring**: `apply_delta(&mut DatabaseDelta<S>)` moves the
  values in (emptying the delta) under the sender's ids: `adopt(e)`
  holds another world's entity here (`Entities::adopt`: `Yes`,
  `Replacing(old)` (a later generation: despawn the old, then hold),
  `Stale`). **The hierarchy**: `insert`
  of a `Parent` goes through `set_parent` (refuses a missing parent or a
  cycle, `is_ancestor_or_self`; unlinks from the old parent; appends to
  the new parent's `Children`, made on first child); `remove` of a
  `Parent` unlinks; `insert`/`remove` of `Children` are refused;
  `despawn` despawns the `Children` first (recursively), then unlinks
  from its parent. `Children` changes are touched, so watches see them. **Prefabs**: `insert` of a `PrefabInstance` whose scene differs from the
  entity's old one adds `Unexpanded { depth: 0 }`; `remove` of it drops
  the marker. `expand_prefabs()` loops until nothing changes: for each
  marked entity, its scene's `PrefabBackend` (missing: keep waiting;
  failed, or no `PrefabInstance`: unmark), `data.spawn_on(self, entity)` (the
  delta's `root`, set by the scene importer for one top entity, is the
  entity itself: its own components stay, `Tags` united, its `Animator`
  told where it's placed, `Animator::place`), other roots
  (entities without a `Parent`) parented to the entity, its `Behaviour`s
  given their `instance`, each entity it made a `PrefabIndex { instance,
  index }` (its place in the scene's file: how the scene editor names the
  file's entities; one it has already is kept), nested markers
  get `depth + 1`; nothing past `MAX_PREFAB_DEPTH`. `EditorOnly` marks the
  scene editor's own entities (its camera) in the world it lends to Play:
  kept when a play is cleared away.
- `tags.rs` ([tags](../design/tags.md)): `Tags` (an entity's, read-only
  once set), the world's `TagSets` (a `HashSet<Entity>` per tag, kept by
  `insert`/`remove`/`despawn` through `forget_tags`), the `In<Tagged>` pin
  (marked as a query, so database load feeds it), and the process's
  declared tags (`declare_tags`, called by the sim module's `configure`).
- `delta.rs`: `ComponentSet` (tuples of 1–16 `Component + Clone`; `Columns`
  = a tuple of `Changes<T>` in a `Columns<T>` wrapper, so the macro can
  implement `Default` and `Clone` past std's twelve; hidden erased helpers `collect`/`apply`/...,
  `Logs` = a watch's entity and asset-key logs),
  `Changes<T>` (ordered set/remove lists: entities, and assets by key;
  `len` counts entity changes, `assets_len` asset ones, `is_empty` both),
  `DatabaseDelta::{set_asset, remove_asset}` by hand, `DatabaseDelta<S>` (`changes::<T>()`,
  `set`/`remove`/`despawn` by hand, `append` (later after earlier),
  `clear`, `is_empty`; `Clone`, so it can be mailed). `Merge` supports
  `Single`/`Drain` (drain = append). `Marked` carries `DeltaInfo { port,
  set, watch, collect, apply }`: one mark for both directions.
- `history.rs`: **components over time** (design/multiplayer.md §7). A world may number
  its frames (`set_frame`; a workstream's Begin block says it in an unlinked
  `Out<WorldTime>`, applied by database load after the deltas). While it does,
  `keep_history::<T>(n)` keeps what `T` was on the last `n` frames (not `Parent`,
  `Children` or `Tags`): `get_at(e, frame)` the latest written by then, `written(e)`
  when it last changed. An entry per change, trimmed as frames pass. `collect`
  stamps deltas with the frame (`DatabaseDelta::frame`), applying one takes the
  receiver there; `append` keeps deltas of different frames apart (`changes()` is then
  the first's only). `show_between(by)`: the world looked at between the previous frame
  and the newest, read by the query terms `Shown<T>` / `Option<Shown<T>>` (a `Cow`;
  `T: Blend`); it's the newest without a history, unnumbered, or not told. An entity
  written on the newest frame is in `Changed<T>` whenever that moves on. `Jump`: put
  there, not moved: not blended, nor what's under it.
- `correction.rs`: **what the host put right, eased** (design/multiplayer.md §6): `Corrections` (a component on a scene's root, said by the
  sim), `World::ease(easing, passed)` once a frame (by `WorldTime::eased`): each entity's `Correction` shrinks, new ones are added.
  `World::shown` adds it to a `WorldTransform` (`Blend::corrected`). As it's taken, the history's previous place is moved by it too
  (`corrected_past`), so a picture between two ticks goes on from where the last one was. What's eased is in `Changed<WorldTransform>` every frame.
- `changed.rs`: `Changed<T>` (`set()`, `removed()`; no values: read them
  through a query); `Marked` carries `ChangedInfo { port, component, take }`.
- `query.rs`: `Term` (a component `T` = required `&T`; `Option<T>`;
  `With<T>`/`Without<T>` filters; possible because `Component` is ours:
  the blanket impls don't overlap), `QueryData` (tuples of 1–8 terms;
  `candidates` = the smallest required set), `Query<Q>` (the pin's value:
  the ECS handle + matching entities, refreshed by database load, or by hand
  with `refresh_from(&ecs)` outside a workstream; capacity kept), `QueryView` (`query.view()` borrows the world: `iter()`, `get()`; per scene (scene-forest.md step 4): `scene_of(entity)` (and `World::is_hidden(entity)`: it or an ancestor has `Hidden`, not drawn but simulated, csg.md §9), `by_scene()` (each scene's root and its matches, `ByScene`), `in_scene(root)`).
  `Marked for Query<Q>` carries `QueryInfo { port: PortType, refresh }`.
  It's listed again only when the `shape` of something it goes by is another (every `Term::shape`; what says
  who's disabled or left out): a term that matches by anything but which entities have a component must say so there.
- `store.rs`: `Store<T>` (`set`, `remove`), `Spawn` (`spawn()` → a
  placeholder), `Despawn`, `Instantiate` (`instantiate(&scene, parent)`
  → placeholder; stage `Instantiate`, between Spawn and Write: every
  instance's entity first (one may parent another), then `PrefabInstance` and
  `Parent`); `Merge` supporting only `Single`/`Drain` (copy
  is a no-op: never used). `Marked` carries `StoreInfo { port, stage,
  apply }`; stages Spawn < Instantiate < Write < Despawn. `Resolve` maps this step's
  placeholders to real entities.
- `blocks.rs`: `DatabaseLoad`, `DatabaseStore` (late blocks, scope Tree, filtering
  pins by `Unlinked::phase`), `EcsParallel<W>` (children `main`, `database store`,
  `database load`, in that registration order; `r.order(load, store)`;
),
  `phased(ecs, begin, work, end)` = `Phased<B, EcsParallel<W>, E>`.
- Tests: `tests/ecs.rs`, `tests/changed.rs`, `tests/assets.rs`, `tests/hierarchy.rs`,
  `tests/scenes.rs`; allocator reuse and `adopt` in `entity.rs`'s unit
  tests (on a private `Allocator`: tests running alongside share the
  global one, so integration tests can't count on an index coming back).

## How a step goes

1. **Begin** (the workstream's thread): may write an `Out<DatabaseDelta<S>>`
   (e.g. the render workstream joins the deltas it was mailed).
2. **Database load** (Parallel, first of the blocks using the world): its
   `DatabaseDelta` inputs (`Drain`) take every writer's delta; it applies them
   (world borrowed mutably), fills each `Changed<T>` output from the
   world's log (`take_changes`: the previous step's store writes and the
   deltas just applied), then lists the matches of each `Query<Q>` output that may
   have changed (`Refresh`: `is_stale`, then `list`, on rayon's pool if the world is big; shared borrow). Every block with a query pin runs after it (a link).
3. **Parallel** blocks (on the pool if pooled): read `io.read(query).view()`
   (many threads may hold shared borrows) and write their
   `Store`/`Spawn`/`Despawn` outputs. Blocks with no ECS pin run whenever
   they like, alongside load and store.
4. **Database store** (Parallel, last of the blocks using the world): after every
   writer (links), every query reader and load (**order edges**, no data).
   Its inputs (`Drain`) take every writer's buffer, in the writers'
   execution order. With the world borrowed mutably it applies them by
   stage: spawns (placeholder → entity), writes (`insert` / `remove`; for
   a placeholder not spawned this step, or a dead entity: dropped and
   counted), despawns (last, so a despawned entity's writes vanish with
   it; not counted). Then `world.expand_prefabs()` (new `PrefabInstance`s whose
   scene is here), then it `collect`s each
   `DatabaseDelta<S>` output.
5. **End**: may take the delta (`#[input(take)] In<DatabaseDelta<S>>`) and mail
   it; `Io::replace` hands database store an emptied one to fill next.

**Which pins they pick up** (unlinked only, one port per type):

| Pin | Phase | Block |
|---|---|---|
| `In<Query<Q>>` | Parallel | load (output); store runs after its block |
| `Out<Store<T>>`, `Out<Spawn>`, `Out<Despawn>` | Parallel | store (input, `Drain`) |
| `Out<DatabaseDelta<S>>` | Begin, Parallel | load (input, `Drain`): applied before the queries |
| `In<Changed<T>>` | Parallel | load (output): entities whose `T` changed since the previous step; load `track_also`s the types asked for at every build (the first step reports everything) |
| `In<DatabaseDelta<S>>` | Parallel, End | store (output): what changed this step; store `watch`es `S` when built, and stops watching sets no pin asks for any more |

## Gotchas

- **Database store registers before database load** (children order): late blocks
  see only *still unlinked* pins, and store must see the query pins (to
  order itself after their blocks) before load links them.
- **A cycle:** a Parallel block that both reads a query and takes a delta from
  Database store would have to run before store and after it (`Cycle` at
  build). Consume deltas in End.
- **Changes are logged until collected.** Nobody collecting a watched set
  means its logs grow: collect every step (database store does).
- **Components owning memory** (`Vec`, `String`, `HashMap`) are cloned
  into a delta when they change: an allocation each time. Plain values
  don't allocate once a delta's columns are warm.
- **Entities are the same in every world.** Applying a delta adopts the
  sender's entity the first time it appears; removing every watched
  component keeps it (only a despawn removes it). Only the world that
  spawned an entity frees its id. Spawning locks the process-wide
  allocator: never on the audio thread.
- **One port per type** (E6): database load and store group unlinked pins by
  `TypeId`; a port's key is the full type name (stable across builds), its
  label **the names of the pins it's linked to** (owner, 2026-12-02:
  `globals`; `meshes, sprites` when blocks name theirs differently;
  `named_after`), so the graph reads like the blocks. Labels may repeat
  within database load or store; keys don't.
- **Hand-linked or tag-linked pins are left alone** (E8): late blocks only
  see interfaces still unlinked after links and tags.
- **A query pin without an ECS** (no database load in the workstream) keeps its
  default: an empty `Query`.
- **The world can't be borrowed mutably while a `QueryView` lives**
  (`AtomicRefCell` panics). Blocks drop their views when `process` returns;
  don't keep one in block state.
- **Draining** means a store output can't also be read by another block
  (`SharedTake` at build): give the other reader its own query instead.
- `Store<T>` needs no `Clone` (merging only ever moves).
- **`WorldTransform` is the step's** (owner, 2026-12-03): `PropagateTransforms`
  makes it from this step's transform writes over the start-of-step
  world. Still a step behind: a `Parent` written this step (the
  hierarchy is the start of the step's), and blocks reading
  `WorldTransform` (they see the last step's; one that must know this step's asks for `PLACED`, a list
  of what moved and where to, and runs after it: it can't move anything then). Added with `r.child`
  instead of `late_child`, `PropagateTransforms` is a step behind. **New things:** an
  entity given a `Transform` while it has no `WorldTransform` is marked
  (`Unplaced`, crate-private, set in `World::insert`) and placed by
  `World::place_new` in database store, after `expand_prefabs`: its
  ancestors' world transforms (or transforms) times its own. Without it,
  a spawned spark or a fresh scene drew at the origin for a frame.
- **A refused `Parent` write is dropped** (counted, through a store):
  a cycle, or a parent that's gone. Children don't need to be in a delta:
  the receiving world rebuilds them from `Parent`.
- **A `DynamicDelta` can't tell its entity `1` from another world's
  `1v0`**: values may only refer to its own entities.
