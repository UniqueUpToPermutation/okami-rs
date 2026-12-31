# Design: one world, a scene forest

Status: **draft** (2026-12-23). Decided by the owner; replaces
[scenes-and-state](scenes-and-state.md).

## Decisions

- **One ECS world per workstream.** Several scenes are several **roots** of
  its entity tree: a scene forest. The ECS database stays `World`; a
  **scene** is a root and what's under it.
- **Scene-level data lives on the scene's root entity** (its clock, the
  editor's view and selection, a 2D scene's `Scene2D`): components there,
  not a separate store.
- **Per-scene structures are built per root**: the collision world's
  acceleration structures (it already keeps a TLAS per scene root,
  collision.md), visibility, anything that must not mix two scenes.
- **Blocks keep their own state as fields** (`#[state]`), state about the
  process and the block's job, as before scenes-and-state. **Not state that
  affects gameplay**: that's always in the ECS (owner, 2026-12-26;
  [multiplayer](multiplayer.md) §2).
- **Only blocks without children may process.** A block with children is
  structure only: the workstream never calls its `process` (built
  2026-12-23). `#[okami_block::block]` on every `impl Block` says at compile
  time whether the impl gives `process` a body that does something
  (`Block::defines_process`); when the workstream is built, a block with
  children whose impl does is warned about (`log::warn!`, and
  `Workstream::ignored_process`). Whether a block has children is only known
  then (it registers them), so the warning can't come from the compiler.
  Work in a composite moves into a child block.
- **A scene's root is any entity without a parent** (owner, 2026-12-23:
  not a marker component). `World::scenes()`, `World::scene_of(e)`, and in
  a block `In<ParentQuery>`'s `view().scene_of(e)` (okami-ecs).
- **Prefab** stays the loaded asset (`Prefab`, placed by `PrefabInstance {
  prefab }`), from scenes-and-state §9.

## Steps

1. **What a scene is; its data on its root** (built 2026-12-23): the
   lookups above; no separate globals entity: `RenderSceneGlobals` (time,
   clear colour) and the scene's `MaterialValues` on the root. The sim's
   `SceneClock` gives a root placed from a scene file its globals, and keeps
   each root's time from the step that made it; the editor's `scene text`
   gives the edited scene's root its globals. `SIM_STEP` stays the
   default scene's.
2. **Every active view drawn** (built 2026-12-23; owner: "the renderer should
   just render all views that are active"; "a disabled tag ... we do not
   draw scenes that are disabled"):
   - **`View { target, shows }`** on a camera entity replaces the
     `ViewCamera` marker: `target` names where it's drawn (`"main"`: the
     render workstream's own target, the window or the helper's image;
     another name: an offscreen target the program registers with the
     renderer, e.g. an editor tab's image; unknown names are skipped);
     `shows` is the scene a camera outside it shows (the editor's camera:
     the edited root), else the camera's own scene. One view per target.
   - **`Disabled`**, a marker component on a scene's root: its views aren't
     drawn. (A component, not one of the project's tags: tags are names a
     project declares; this one is the engine's, and travels to the
     renderer with the rest of `RenderSet`, as does `Parent`.)
   - **The renderer draws every active view each frame**: `Frame` makes one
     `FrameView` per view (its camera, globals, lights, sky and ambient from
     its scene, its shadow cascades); the frustums of every view in one
     list, each knowing its view and whether it's the camera's or a
     cascade's; `Visible` a `u64` mask per entity (up to 64 frustums);
     each kind uploads a section of instances per frustum and records a
     bundle per view; the colour, tone-mapping and ID passes run per view
     into its target (picks name their target).
   - **A bounds tree per scene root** (as collision keeps a TLAS per root):
     each view culls against its own scene's tree; an entity without a box
     (sprites, text) is seen by its own scene's views only. Entities that
     are roots themselves share one "top" tree, so a flat hand-built world
     stays one tree; every view walks it. A view with no scene (no View
     anywhere: the first camera into main, a parentless camera) sees
     every tree.
   - **The editor's tabs**: the extension says `visible { on }` when its
     tab is shown or hidden (and once on ready, if hidden); `scene text`
     puts `Disabled` on the edited root while hidden (on a root it makes
     while hidden too). During Play the command waits until ■, so a tab
     hidden while playing draws until then.
   - **Limits, as built**: a material's values come from the first view's
     scene (one buffer per material); a sprite's depth sort is by the
     first view that sees it; picks go through one view (the one into
     main, else the first); more than 64 frustums (views and their
     cascades) are skipped with a warning. Play's look-through copies the
     scene camera's lens and placement onto the editor's camera (the View
     stays there), a step behind the game.
3. **The editor serves several tabs** from one helper (owner, 2026-12-23:
   one helper per VS Code window, shared by its scene tabs):
   - **3a, the renderer** (built): named targets added and taken away while
     it runs (`TargetMail` to `Target`'s inbox, tag `TARGETS`); `Readback`
     mails every drawn target's picture once a step (`views`, each `Image`
     naming its target); a `PickRequest` names its target, the ID pass
     drawing one target's picks a frame (others wait for the next).
   - **3b, tabs in the helper** (built): every command and event may carry a `tab`;
     `open { path }` and `close`; a tab is an editor-only entity
     (`EditorTab`) that is its camera (a `View` into a target named after
     the tab, showing its root) and **holds the tab's state as components**
     (its scene, orbit view, gizmo, snap, painting tool, playhead), not
     maps in blocks; `Selected` stays on the selected entities. Each tab's
     frames paced on their own, all visible tabs drawn in one render step.
     `OKAMI_EDITOR=<path>` opens a default tab (`""`) for commands without
     one: tests, thumbnails, and the extension until 3d. As built: a tab
     is `Disabled` until it shows a scene; each block loops over the tabs,
     reading its `…State` off the tab's entity and writing it back; a
     tab's `open` reaches Begin (its picture) and the tabs block (its
     entity) at once and the Parallel blocks again a step later, once the
     entity is in the world; debug drawing is per scene (`DebugDraw::scene`, the only
     way to draw: every block says which scene), drawn only by views
     showing that scene or the whole world.
   - **3c, Play** (built): one tab plays at a time; the others stay drawn, read
     only, until ■. The ECS keeps the other tabs' scenes out of the play's
     queries (excluded scenes), and ■ clears all but editor-only entities
     and those scenes. As built: `World::exclude_scenes(roots)` (queries
     don't match their entities, `Changed`s don't list them, tag look-ups
     don't find them; `get` still reads them, and a scene spawned later
     isn't left out); `PlayMail::Start { exclude }` carries the other tabs'
     entities and scene roots; the stop's step still leaves them out, and
     the editor lets them in again when it has the world back (`Stopped`).
     A tab's commands wait until its entity is in the world (a tab opened
     during Play: after ■); `dump` is the tab's own scene.
   - **3d, the extension** (built): one helper per window, started with the first
     scene tab, kept a little after the last closes; lines routed by tab.
     As built: per project folder (a window has one), `sharedHelper.js`;
     the helper runs with `OKAMI_EDITOR` empty; `ready` kept and given to
     tabs opened later; ▶ in a tab while another plays is refused with an
     `error` ("another scene is playing").
4. **Scenes kept apart** (built, 2026-12-24): several scenes in one world
   run without touching each other, even in the same place (the editor's
   tabs, levels side by side). Already so before this step: behaviours'
   entities by name (each placed copy its own table), `child { tag }` (an
   entity's own children), the collision world's trees (one per root).
   This step:
   - **Queries by scene** (owner: a grouping helper): `QueryView::by_scene()`
     (each scene's root and its matches, in order), `in_scene(root)`,
     `scene_of(entity)` on every view (the world finds the root; no
     `ParentQuery` needed). A game block that wants "the player" takes each
     scene's.
   - **Tags by scene** (owner: added beside the world-wide ones):
     `TaggedView::in_scene(tag, root)`, a filter of the world-wide set (no
     second index kept, which reparenting would have to move).
   - **Collision by scene**: okami-geometry's `CollisionWorld::within(root)`
     (the same queries over one top scene; `None`: all) and
     `top_scene_of(id)`; okami-sim's `Collision::in_scene(root)` →
     `SceneCollision` (`raycast`, `at_point`, `is_solid`, `within()`).
     Kinematic bodies move in groups, one per scene, each against its own
     scene (a body's scene the top one its collider is in, else its root's):
     bodies of two scenes never meet. Behaviours' `raycast` asks the
     entity's own scene (`BlockContext::scene_collision`).
   - **Per-scene state on the root** (owner): a game block's state for a
     whole scene is a component on the scene's root, read by a query and
     written by a store (in dumps if registered, gone with the scene);
     state per entity a component on the entity, or a map by entity in
     the block (correct across scenes: entity ids are unique). okami-demos:
     the blocks game's `RollCells`. (A level's rules are behaviours since 2026-12-30, their state
     their own fields, on an entity of the scene.)
   - Debug drawing always a scene's (`DebugDraw::scene`, the same day).
   Not scoped: input (keys, the pointer, clicks' rays) is the window's,
   handed to every scene; the scene editor plays one tab at a time anyway.

## Still to design

- How the editor serves several tabs (step 3): a root per tab in the
  editor's world, a camera with a `View` into the tab's named target
  (`Target::with_named`), picks per target.
- Which systems need a structure per root beyond collision.
