# Design: the scene editor as blocks (an ECS workstream, handed to Play)

Status: **decided** (2026-12-20); **step 1 built** (`SceneIndex`, `World::restart_changes`,
database load keeping others' tracks, `ViewCamera`).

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

```text
editor   Begin     AwaitEditor: commands, pacing (as now); holds while the play has the world (§4)
         Parallel  EcsParallel:
                     database load
                     hello          `ready` on the first step; `config` → the renderer's live settings
                     scene text     the text → the edited scene: a Prefab root of the text's scene (§2)
                     selection      `select` commands and picks → what's selected, the active one last
                     playhead       tracks at the playhead, or a state machine's preview (Store per field)
                     gizmo          mode, snap, hover, drags: pointer → Store<Transform>; `moving`/`moved`
                     view           the orbit camera: pointer turns, pans, zooms; Home; through; resize; clicks
                     pick           a click or a drop → PickRequest; Picked → `picked`/`placed`
                     icons          lights' and EditorIcon sprites, cameras' icons (hidden near the eye)
                     outline        boxes round what's selected → DebugDraw
                     draw gizmo     → DebugDraw (on top)
                     visualizers    the sim's drawing of nav graphs and colliders → DebugDraw
                     collect debug draw   (the sim's aggregator)
                     play control   ▶ and ■ (§4)
                     propagate transforms (the sim's block: late, sees the step's writes)
                     database store prefabs (and later expansions) here, as in the sim;
                                    the RenderDelta collected
         End       publish frame: when a frame is due, the delta, the debug drawing,
                   the pick request ──▶ render; else the delta kept for the next (§3)
render, encode, network, content: as now
```

Each block keeps its own state (`#[state]`) and reads the commands it
cares about from `AwaitEditor`'s `COMMANDS` (read, not taken: several
blocks read each). Events go to the network from whichever block makes
them, as `EditScene`'s do now.

**What's shared, and how:**

| What | Owner | How others see it |
|---|---|---|
| The file's entities, in file order | prefab expansion (§2) | a `SceneIndex(i)` component on each, queried |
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
`Prefab` of it on the root, so **the same prefab expansion as the game's**
(database store) makes the entities. Two gains:

- The editor's world looks like the game's: the scene has a scene root,
  so colliders find their scene (the collision visualizer works in the
  editor), and Play can be handed exactly this (§4).
- Expansion stays in one place: components that expand into entities (the
  maze), the next design, run there, seen in the editor and the game alike.

**File order:** the protocol names entities by their place in the file.
Prefab expansion will put a `SceneIndex(i)` on each entity it makes (`i`:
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
   change**: a `ViewCamera` marker; the renderer looks through the camera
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

## 4. Play: the world handed over and back

**One `Ecs`, two workstreams taking turns.** The play workstream is built
on the editor's `Ecs` (the sim module, when `play`, makes the play's `Ecs`
and provides it by tag at startup; the editor module builds its workstream
on it). They never step the world at the same time:

- **The renderer's copy stays whole.** What changed since the last delta
  is recorded by the world itself, per component set (`World::collect`),
  not by each database store, so whichever workstream collects next sends
  exactly what changed since the other's last delta: nothing lost or sent
  twice.
- **`Changed<T>` is the world's too** (`World::take_changes`, per component
  type), so two workstreams taking it would split the changes between
  them. At each handover the world's change tracks restart
  (`World::restart_changes`: the next take reports every entity, as a
  first take does), so the game's first step sees the whole scene, as when
  a game's scene is instantiated, and the editor's first step after ■ sees
  the scene rebuilt. A restarted track logs nothing until it's taken, so
  the workstream not stepping keeps no log. Building a database load used
  to keep only its own tracks (dropping the other workstream's); it now
  adds its own and restarts all.

**▶ (`play control`):**

1. The edited scene is rebuilt from the text in the same world (a new
   root, the old one despawned): what the file says, without what the
   editor laid over it (the playhead's values, icons). Expansions run
   again in store, so the game starts from exactly what the editor showed
   at time 0.
2. The editor's own entities (its camera, marked `EditorOnly`) stay; the
   game's blocks must ignore `EditorOnly` entities where it matters (the
   sim's `Clicks` takes the scene's camera, not the editor's).
3. Next step, `AwaitEditor` sends `PlayMail::Start` (the scene's root
   already in the world: the play starts it as `START_SCENE` would,
   without instantiating it again) and **holds**: it doesn't end its step
   while playing, so the editor's database load and store don't run. It
   still hears commands (■, the pointer and keys: passed to the game as
   now, by `POINTER_INPUT`, `KEY_INPUT`, `WINDOW_INPUT`, `ALL_INPUT`),
   paces the play's steps (`PlayMail::Step` when a frame is due), and
   passes frames back from the renderer to the encoder.
4. The play's End mails its delta **to the renderer directly**
   (`FRAME_DELTA`), as the game's sim does, with its own debug drawing.
   No more `PLAYED` frames spliced into the editor's.

**■:** `AwaitEditor` sends `PlayMail::Stop`; the play's last step clears
what it played (as now: everything but `EditorOnly` entities and the
scene's globals); `AwaitEditor` stops holding; the world's change tracks
restart; `scene text` rebuilds the scene from the text (which couldn't
change: edits are refused while playing); the view goes back as it was.

## 5. Tests

`Session` (the editor stepped by hand for tests) steps the editor
workstream, the render workstream and content in turn, as okami-examples'
headless harness does for the sim. `crates/okami-examples/tests/all/editor.rs`
keeps its cases (a text drawn, Home, the gizmo's drags, the rings, the
scale handles, a refused text, tracks at the playhead) and
`editor_helper.rs` its end-to-end run; new: a play handed over and back
(the world's entities after ■ are the text's again; the renderer's
copy matches the world after each handover).

## 6. Build order

The editor works after each step; the tests above stay green.

1. **Groundwork, each tested alone:** prefab expansion puts `SceneIndex` on
   what it makes (okami-ecs); `World::restart_changes`, database load
   keeping others' tracks (okami-ecs); the renderer's `ViewCamera`
   (okami-visual: `Frame` takes the first camera today).
2. **The editor on an `Ecs`:** the workstream as §1 with `hello`, `scene
   text` (§2), `view`, `propagate transforms`, `publish frame` (§3.4);
   `Editor`'s remaining work still called from a block meanwhile. `Session`
   steps it.
3. **The rest as blocks:** `selection`, `gizmo`, `pick`, `playhead`,
   `icons`, `outline`, `draw gizmo`, `visualizers`; `Editor` gone.
4. **Play handed over** (§4): the shared `Ecs`, `AwaitEditor` holding, the
   play publishing to the renderer, `PLAYED` gone.
5. Then the next design: **components that expand into entities**, in
   database store, so the maze shows in the editor.

## 7. Decided (owner, 2026-12-20: "Keep orbiting during play and rebuild from text")

1. **Looking around while playing** stays: the editor camera is kept
   (`EditorOnly`), `ViewCamera` moves between it and the scene's camera,
   and the game ignores `EditorOnly` entities where it matters.
2. **▶ rebuilds from the text** (§4, step 1) rather than playing the world
   exactly as shown: playhead values, icons and a half-finished drag
   don't leak into the game.
