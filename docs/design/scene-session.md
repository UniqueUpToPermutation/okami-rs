# Design: the editor holds the scene

**Status:** built (2026-12-29): the helper's blocks
(`tests/all/scene_session.rs` in okami-examples), the `CustomDocument`, the panels, `sceneText.js` deleted. Replaces decision E5 of [scene-editor.md](scene-editor.md) ("the `.scene.toml` is the
truth") while a scene is open, and the commands that sent the text (`SceneCommand::Scene` is left for the scene
thumbnails and tests).

## Owner's brief (2026-12-29)

> None of these should rebuild the scene [adding, removing, renaming, reparenting entities; tracks, behaviours, generators; removing a
> component; prefabs, grids, overrides]. All of these things, plus editing components should be handled via messages. We should have a
> block in the editor responsible for applying vscode changes [...] It probably also makes sense to store the undo/redo history in the
> ECS as well [...] we save the previous state of an entity's component in the ECS so that we can replay the undo chain.

> I think we shouldn't store the text anywhere, it is unnecessary. We should define an interface such that vscode can get everything it
> needs from a scene and that scene loading is actually handled by a block in the editor that vscode communicates with.

## 1. Who does what

- **The editor's world is the scene** while it's open. A file is read once, on open, and written on save. No text is kept, neither
  in the helper nor in VS Code.
- **VS Code shows and asks.** It has a copy of what its panels show, sent by the editor, and never works out an edit's result itself.
- **The file is only where a scene is kept.** Changed on disk (git, the text editor, an agent), it's read again and only
  what differs is applied, as one undo step. If there are unsaved edits, VS Code asks which to keep.

## 2. The blocks (editor workstream)

| Block | Does |
|---|---|
| `scene files` | Reads the file (`load_file`, and `reload` when VS Code sees it change) |
| `apply edits` | The only one that changes what the scene is: takes edits, writes the world, records what was there; `undo`, `redo` |
| `save scene` | `save`, `backup`: apart from reading, so what's saved has the edits sent with it; the heightmaps sculpted, into their own files |
| `describe scene` | Tells VS Code what the scene is, then only what changed |

The gizmo, the paint tool and the CSG tools stop asking VS Code to write what they did (`moved`, `voxels_painted`): they hand
`apply edits` the same edits, inside the helper.

## 3. What an entity remembers

- `SceneId`: its number in the scene, never used again. Every message names entities by it (not by place in the file, which shifts).
- `Authored`: its components as the file would have them (name → TOML table), in order. Not the live values: an animated `Transform` is
  where the playhead put it. The live component is made from this one.
- On the scene's root, `AuthoredScene`: the tracks, animations, machines, behaviours and generators, the same way.

**As built:** the three are one `SceneModel` on the tab's entity, not a component on each: the tab stays while ▶ and ■ throw the scene's
entities away, and an edit is done to a copy of it or not at all. `SceneId` is in each entity's `PrefabIndex`.

The scene's root is an entity of the editor's own. (A game makes a file's only top entity the root: a second one added while editing
would have been under the first.)

## 4. Edits

`edit { step, changes }`: applied together or not at all (a value that doesn't load: `refused`, saying why). Changes with the same
`step` as the last (a drag) are one undo step.

| Change | What happens in the world |
|---|---|
| `set { entity, component, value }` | The component made and put on its entity |
| `remove { entity, component }` | Taken off, with what it made |
| `spawn { entity, name, parent, components, before }`, `despawn` | Those entities only |
| `rename`, `reparent` | `Name`, `Parent`; tracks and behaviours naming it follow |
| `set_part { kind, name, value }` | A track, animation, machine or behaviour: the scene's `Animator`, or the `Behaviour`s running it, made again |

A component that made other entities (`PrefabInstance`, a grid, an override's brush) has those taken away and made again, nothing
else. `Csg` and face brushes do so already, by `Changed`.

Generators' outputs are assets: a change to one builds and reloads that asset; the scene isn't touched.

Deleting an entity takes its tracks too; one that a behaviour names is refused (the scene wouldn't load), saying which behaviour.

## 5. Undo and redo

`EditHistory`, on the scene's root: a list of steps, each the changes that undo it, by `SceneId`.
Undoing puts them back through the same code as an edit, and keeps what it replaced for redo. As the time stamps' history
(`okami_ecs::history`), an entry per change; unlike it, numbered by edit rather than frame and not trimmed after a few.

- A deleted entity's `SceneId` is never another's, so undo brings it back as itself (another ECS entity: nothing keeps those).
- **Ctrl+Z stays VS Code's:** the scene is a `CustomDocument`, not a text document. For each step VS Code is given an `undo` and a `redo`
  to call, which send the messages. So there is one list, with the unsaved mark, Save All and revert as in any editor.

## 6. What VS Code is told

`scene { ... }` on open, then `changed { ... }` with only what did. It replaces reading the text in:

| Who | Needs |
|---|---|
| Scene panel | Entities: id, name, parent, order, component names |
| Properties | The selected entities' authored components, and defaults (as `ready` says today) |
| Timeline, State Machines, Behaviours | Tracks, animations, machines, behaviour graphs, as data |
| Copy, paste, duplicate | `copy` answers a scene as TOML for the clipboard; `paste` takes one |

`sceneText.js` (2,700 lines editing TOML by lines) went, and the panels' own copies of the text. The content browser still reads
saved files.

## 7. Saving

The file is read, the values that differ from the scene are changed in it (`toml_edit`), and it's written: **comments, order and
layout stay**, without keeping them in memory. A scene never saved is written plainly.

`backup` writes the same to a place VS Code names, a moment after each edit (its hot exit): a helper that crashes, or VS Code closing,
loses at most the last moment's edits, and the undo list.

**Heightmaps sculpted** ([terrain-brushes](terrain-brushes.md) §4) are part of the scene held (`SceneModel::pictures`), though files of their own: undone with its edits,
written when it's saved, kept beside its backup.

## 8. Play

▶ gives the game a copy of the scene, placed as a game places it, and the edited one stands aside: in the world as it is, not drawn, left
out of the play as another tab's scene is. ■ takes the copy away and shows the edited one again, so its entities keep their ids, its
particles go on and the undo list holds. (Planned first as a `Snapshot` of the edited entities, which the
game would then play with the editor's things on them; decisions.md.)

So while playing the world has both. Blocks don't notice: queries leave the edited one out. What reads a storage whole
(`World::storage`, `entities`) checks `is_left_out`; tests use `Session::all`.

## 9. What this costs

- **The scene editor needs its helper**, for the Scene panel too: with a game that doesn't compile, a scene opens only as text.
- **Unsaved typing isn't seen live.** The text editor beside the scene shows the saved file; its edits arrive on save.

## 10. Steps

**As built,** what an edit needs the whole scene for is the helper's: `key`, `track`, `animation`, `fps` and `machine` changes, beside those
on entities and components. The rest VS Code says with the plain changes (`set_field`, `set`, `spawn`), made from its copy:
Properties, faces, drops (`sceneEdits.js`), and the Behaviours view, which works out its own (`set_part` of `behaviours`).
The three views are given the scene's own tables as text, which they read (`partsText`); no text of the scene is made.

1. `scene files`, `SceneId`, `Authored`, `apply edits` for entities and components, `describe scene`, saving; the scene as a
   `CustomDocument`; the Scene panel, Properties, gizmo and tools on it; undo. (Undo comes with the first step: a `CustomDocument` has none of
   its own, so Ctrl+Z would be gone until then.)
2. Tracks, animations, machines and behaviours; their three views.
3. Prefabs, grids and overrides made again alone. Nothing makes the scene again: the hidden swap and the emitters' hand-over go. **Built.**
4. ▶ and ■ without making the scene again (§8): **built**. `sceneText.js` deleted: **built**.

Until step 2 the Timeline, State Machines and Behaviours would have nothing to edit, so 1 and 2 are merged together.
