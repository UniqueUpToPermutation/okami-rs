# Design: the scene editor as blocks (an ECS workstream, handed to Play)

> **Since 2026-12-29** `scene text` is gone: `scene files`, `apply edits`,
> `save scene` and `describe scene` hold the scene and change it in place
> ([scene-session](scene-session.md)). Where this page says `scene text`
> makes the scene from its text, `apply edits` now does it from the scene
> it holds, and only for ▶ and ■; an edit never makes it again.

Status: **decided** (2026-12-20); **steps 1–4 built** (2026-12-21): the editor is an ECS
workstream of blocks; during Play the world is the play's and the editor **forwards** (§4,
owner 2026-12-21: "Maybe during play, we should have the editor forward instructions rather
than take back the world"). Step 5 (components that expand into entities) is next. What
changed while building: §8.

> It's kinda obnoxious that your maze is basically invisible to me when I see
> the editor. Can we think of a way to potential solve this kind of
> initialization problem? (Owner, 2026-12-20)

> Sorry, where is the editor's settle? I don't see it in the block graph?
> (Owner, 2026-12-20)

> I think we should split the editor into blocks so I can better understand
> the code. (Owner, 2026-12-20)

> OH! I see. We make editor an ECS workflow like sim, but without all of the
> additional blocks of sim? Yeah, that makes sense. And when we go into play
> mode, the ECS can be transferred to the play workstream and when play
> ends, it can be transferred back? (Owner, 2026-12-20)

## Why

The editor's scene is one 1,300-line struct, `Editor` (okami-editor
`editor.rs`), owning a `World` it changes directly, wrapped in one block,
`EditScene`. Everything it does is inside that one node: loading the text,
expanding prefabs, the playhead, hiding the scene's cameras, icons, world
transforms (`settle`), the orbit view, the gizmo, picking, outlines,
visualizers, Play. The graph in VS Code shows none of it, which breaks the
rule that everything is blocks the owner can see (AGENTS.md, owner
2026-12-05). And the next piece of work, components that expand into
entities (the maze seen in the editor), would be hidden there too.

Play makes it worse: it plays a **second world**, built again from the
text by the play workstream; `EditScene` mails it start, step and stop,
forwards the viewport's input to it, and splices its deltas into its own
frames.

## Decisions (owner, 2026-12-20)

1. **The editor is an ECS workstream like the sim**: database load, its
   own blocks, database store; **only the editor's blocks**, not the
   game's (plus the generic ones the sim has where they fit).
2. **Play takes the editor's world, not a copy**: on ▶ the world is handed
   to the play workstream (the game's blocks); on ■ it's handed back.
3. **The view can still orbit during Play** (§7.1).
4. **▶ rebuilds the scene from the text** (§7.2).

## 1. The workstream

As built (okami-editor `blocks/`; the module docs of `blocks/mod.rs` draw it too):

```text
editor   Begin     (none of it touches the world: it runs during Play)
                     await editor   commands, pacing, Play's phases; RUN_PARALLEL false
                                    while the play has the world (§4)
                     hello          `ready` on the first step; `config` → the renderer's live
                                    settings; `visualizers` → the renderer, the play, `visualize`
                     viewport size  `resize`: the frames' size from the next frame on
                     play view      the view during Play: orbit or through → mailed to the play
                     to game        the viewport's input during Play (the window's tags)
         Parallel  EcsParallel (skipped while the play has the world):
                     database load
                     scene uploader nested scenes (the sim's block)
                     scene text     the text → the edited scene: a PrefabInstance root of the text's scene (§2)
                     gizmo          mode, snap, hover, drags: pointer → Store<Transform>; `moving`/`moved`;
                                    drawn on top
                     view           the orbit camera: pointer turns, pans, zooms; Home; through; clicks
                                    and drops → a pick; hands its view to `play view` on ▶
                     pick           PickRequest with a frame; Picked → `picked`/`placed`
                     selection      `select` commands and picks → `Selected` on the file's entities
                     playhead       tracks at the playhead, or a state machine's preview
                     icons          lights' and EditorIcon sprites, cameras' icons (hidden near the eye)
                     outline        boxes round what's selected → DebugDraw
                     visualize      nav graphs and colliders → DebugDraw
                     frame drawing  the step's DebugDraw, for the frame
                     collect events the blocks' events, for `say`
                     propagate transforms (the sim's block: late, sees the step's writes)
                     database store prefabs (and later expansions) here, as in the sim;
                                    the RenderDelta collected
         End       (runs during Play too)
                     publish frame  when a frame is due: the debug drawing, a pick, the delta
                                    (the play's steps' too) ──▶ render; else kept for the next (§3);
                                    Play's start, view, steps, stop ──▶ play
                     say            the step's events ──▶ vscode-link
                     send frame     the frame drawn ──▶ encode
render, encode, vscode-link, content: as before
```

Each block keeps its own state (`#[state]`) and reads the commands it
cares about from `AwaitEditor`'s `COMMANDS` (read, not taken: several
blocks read each). Events go to the link from whichever block makes
them, as `EditScene`'s do now.

**What's shared, and how:**

| What | Owner | How others see it |
|---|---|---|
| The file's entities, in file order | prefab expansion (§2) | a `PrefabIndex(i)` component on each, queried |
| What's selected | `selection` | a pin (`SELECTION`) this step |
| The editor's camera (orbit or through) | `view` | its entity's `Camera` and `Transform`, queried (start of the step) |
| The scene's camera to look through | nobody: it stays in the world (§3) | queried |
| The gizmo's mode, a drag | `gizmo` | a pin to `view` (whether a press was the gizmo's) and to `draw gizmo` |
| The playhead | `playhead` | — |

**No cycle between the pointer, the gizmo and the camera:** the gizmo is
hit-tested against the camera as the step began (the editor camera's
entity, queried), `gizmo` runs before `view` and tells it which pointer
events it took; `view` writes the camera for the next step. The gizmo's
size on screen follows the camera a step late, which no one can see.

## 2. The edited scene is a real scene instance

Today the text's entities go into the world under a bare root entity
(`DynamicDelta::spawn_into`). Instead, `scene text` makes the text a scene
asset of its own (as `Editor::play` already does for Play) and puts a
`PrefabInstance` of it on the root, so **the same prefab expansion as the game's**
(database store) makes the entities. Two gains:

- The editor's world looks like the game's: the scene has a scene root,
  so colliders find their scene (the collision visualizer works in the
  editor), and Play can be handed exactly this (§4).
- Expansion stays in one place: components that expand into entities (the
  maze), the next design, run there, seen in the editor and the game alike.

**File order:** the protocol names entities by their place in the file.
Prefab expansion will put a `PrefabIndex(i)` on each entity it makes (`i`:
its `[[entity]]` in its scene), so the editor finds "the file's entity 3"
by querying the root's children. Nested scenes' entities carry their own
scene's indices; the editor only counts those under its root directly (as
`file_entity` walks up `Parent`s now). A new text: the old root despawned,
a new one with the new text's scene (the new one first, so assets both use
aren't released and loaded again, as now).

## 3. Where staged writes change timing

Every write lands at the end of the step (database store); every block
reads the world as the step began. What that shifts:

1. **A new text** appears at the end of its step (store expands it);
   selection, gizmo and outline see it the step after. Frames come at
   most 60 a second and a text is followed by frames for 2 s, so it's
   invisible.
2. **A drag**: `gizmo` writes the dragged `Transform`s; `propagate
   transforms` is late, so the step's delta has their new world transforms
   (no lag in the picture). The outline and the gizmo drawn in the same
   step read the world as it began: a step behind the object while it
   moves. Fix: `draw gizmo` draws from its own drag (it knows where it put
   things), and `outline` reads the late world transforms (late, as
   `propagate transforms` is). To confirm while building step 3.
3. **The scene's cameras.** The renderer looks through the first `Camera`
   it finds, so today the editor *removes* the scene's cameras (and keeps
   one aside to look through). Staged, a new scene's camera would reach
   the renderer for a frame before its removal. Instead, **a renderer
   change**: a `ViewCamera` marker (since replaced by `View` on the editor's camera: [scene-forest](scene-forest.md) step 2); the renderer looks through the camera
   that has it, else the first. The editor's camera has it; the scene's
   cameras stay in the world, so nothing is taken out on ▶ or put back on
   ■. Looking through the scene's camera moves the marker onto it (in
   Play too, where the game moves it); orbiting moves it back. The sim's
   `Clicks` aims from the same camera (`looked_through`).
4. **Steps without a frame** (a command arrives between frames): the step's
   delta can't be dropped (deltas are never skipped). `publish frame`
   keeps it and appends the next steps' (`DatabaseDelta::append`) until a
   frame is due.
5. **Picks** are unchanged: the request goes with a frame's delta, the
   answer comes by mail a frame later at most.

## 4. Play: the world lent to the play; the editor forwards

**One `Ecs`, two workstreams, one at a time.** The play workstream is built
on the editor's `Ecs` (the editor module finds the play workstream and
builds its own on the play's world). `Ecs::world()`/`world_mut()` are
`AtomicRefCell` borrows, not locks: two threads touching the world at once
panics. So from the step after `start` until the stop's step has come back,
**nothing of the editor's touches the world**: `await editor`'s
`RUN_PARALLEL` output is `false` and the workstream skips its Parallel
phase (okami-block: a Begin block's `bool` output tagged `RUN_PARALLEL`).
Begin and End still run, and they never touch the world.

- **The renderer's copy stays whole.** What changed since the last delta
  is recorded by the world itself, per component set (`World::collect`),
  not by each database store, so whichever workstream collects next sends
  exactly what changed since the other's last delta: nothing lost or sent
  twice.
- **`Changed<T>` is the world's too** (`World::take_changes`, per component
  type). At each handover the world's change tracks restart
  (`World::restart_changes`: the next take reports every entity, as a
  first take does), so the game's first step sees the whole scene and the
  editor's first step after ■ sees the scene rebuilt. A restarted track
  logs nothing until it's taken. Building a database load used to keep
  only its own tracks (dropping the other workstream's); it now adds its
  own and restarts all (`track_also`).

**The phases** (`PlayPhase`, said by `await editor`, one a step):

1. **Starting** (▶): `scene text` rebuilds the scene from the text in the
   same world: what the file says, without what the editor laid over it
   (playhead values, icons: not given while playing). Prefabs expand in
   store.
2. **Handing**: the rebuilt scene is in the world; `view` finds its camera
   (the view starts through it) and mails its view to `play view`; `publish
   frame`, after the step's database store, restarts the change tracks and
   mails `PlayMail::Start`.
3. **On**: the Parallel phase is skipped. Begin forwards: `to game` turns
   the keys, the viewport's size and the pointer events that are the
   game's (`play view` decides, in order: the pointer is the game's while
   the view is the scene's camera) into the window's tags (`POINTER_INPUT`,
   `KEY_INPUT`, `WINDOW_INPUT`, `ALL_INPUT`); `play view` orbits as `view`
   does (`Looking`, shared) and says what to show; `publish frame` mails it
   (`PlayMail::View`) and a step with each frame (`PlayMail::Step`, one in
   flight at a time); the play's steps come back (`PLAYED`) and their
   deltas go on to the renderer with the frames. Other commands are held
   until the world is the editor's again.
4. **StopAsked** (■): what's held is let go (`to game`), `PlayMail::Stop`
   is mailed. **Stopping**: wait for the stop's step (its delta despawns
   what played: everything but `EditorOnly` entities and the scene's
   globals). **Stopped**: the world is the editor's; the change tracks
   restart, `scene text` rebuilds the scene from the text, `view` takes the
   orbit camera where `play view` left it, and looks through the scene's
   camera if it did before ▶.

**The view during Play, in the played world**: the play workstream has one
block of its own, `follow editor view` (okami-sim `FollowEditorView`): told
`At { camera, transform }` it places the editor's camera and gives it the
`ViewCamera`; told `Through(entity)` it moves the `ViewCamera` onto the
scene's camera (the renderer looks through it as the game moves it, that
same step) and sends back where it is (`PlayFrame::scene_camera`), for the
orbit camera to start from when the view leaves it. On stop the play puts
the `ViewCamera` back on the editor's camera.

## 5. Tests

`Session` (the editor stepped by hand for tests) steps the editor
workstream, the render workstream and content in turn, as okami-examples'
headless harness does for the sim. `crates/okami-examples/tests/all/editor.rs`
keeps its cases (a text drawn, Home, the gizmo's drags, the rings, the
scale handles, a refused text, tracks at the playhead) and
`editor_helper.rs` its end-to-end run (Play included: the game hears the
size, a press, a key, a resize, loses the mouse and gets it back). Added:
in Play the world holds a copy of the scene (scene-session.md §8), without the
editor's icons, and after ■ the edited scene again with them; the play
places the editor's camera as told, looks through the scene's camera, and
gives the `ViewCamera` back on stop (okami-sim `tests/play.rs`); a Begin
skipping the Parallel phase (okami-block `tests/phases.rs`).

## 6. Build order

The editor works after each step; the tests above stay green.

Steps 1–4 are built (2–3 together).

1. **Groundwork, each tested alone:** prefab expansion puts `PrefabIndex` on
   what it makes (okami-ecs); `World::restart_changes`, database load
   keeping others' tracks (okami-ecs); the renderer's `ViewCamera`
   (okami-visual: `Frame` takes the first camera today).
2. **The editor on an `Ecs`:** the workstream as §1 with `hello`, `scene
   text` (§2), `view`, `propagate transforms`, `publish frame` (§3.4);
   `Editor`'s remaining work still called from a block meanwhile. `Session`
   steps it.
3. **The rest as blocks:** `selection`, `gizmo`, `pick`, `playhead`,
   `icons`, `outline`, `draw gizmo`, `visualizers`; `Editor` gone.
4. **Play handed over** (§4): the shared `Ecs`, the editor's Parallel phase
   skipped and Begin and End forwarding.
5. Then the next design: **components that expand into entities**, in
   database store, so the maze shows in the editor.

## 7. Decided (owner, 2026-12-20: "Keep orbiting during play and rebuild from text")

1. **Looking around while playing** stays: the editor camera is kept
   (`EditorOnly`), `ViewCamera` moves between it and the scene's camera,
   and the game ignores `EditorOnly` entities where it matters.
2. **▶ rebuilds from the text** (§4, step 1) rather than playing the world
   exactly as shown: playhead values, icons and a half-finished drag
   don't leak into the game.

## 8. What changed while building (2026-12-21)

1. **The editor forwards; it doesn't hold.** The plan had `AwaitEditor`
   hold its step during Play. A first build instead let the editor keep
   stepping as a "guest" on the world (database load and store skipping
   what wasn't its own); that needed strict turns with the play, since
   the world's borrows panic when two threads meet, and a guest mode in
   okami-ecs. Owner, 2026-12-21: "Maybe during play, we should have the
   editor forward instructions rather than take back the world". Built:
   the Parallel phase is skipped (`RUN_PARALLEL`, okami-block), Begin and
   End forward; the guest mode is gone.
2. **Begin and End are composites.** What runs during Play had to leave the
   Parallel phase: `hello` (`visualizers` and `config` act during Play
   too), `viewport size`, `play view` (new) and `to game` in Begin; `say` and `send frame` in End (`collect events` stays in
   Parallel, gathering the blocks' events by link).
3. **The play's deltas still come back through the editor** (`PLAYED`),
   not straight to the renderer as §4 first said: `publish frame` keeps
   one chain of deltas for the renderer across both workstreams, and each
   play step is paced by a frame.
4. **The outline is a step behind a drag** (§3.2): it reads the world as
   the step began. Not fixed yet.
5. **After ■** the view is the orbit camera where the play left it, through
   the scene's camera only if it was before ▶ (as before).
6. **No collect-debug-draw or sim visualizers reused**: `frame drawing`
   collects the editor's own drawing, sent only with a frame and not while
   the play has the world (the play sends its own every step); `visualize`
   is the editor's.
