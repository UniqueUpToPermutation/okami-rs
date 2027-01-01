# Render profiles

Status: **built** (2026-12-31).

The owner: "I think we should have profiles for the renderer (this is also how we can do detail setting), a profile is an override a set
of options, then a scene should be able to set which renderer profile it is using."

## 1. Why

`config/render.toml` said one thing for the whole project. A room wants its shadows sharp and near (30 metres); hills want them to reach 700, softer.
A slow machine wants less of both.

## 2. A profile

Named in the project's `config/render.toml`, it says **only what it changes**; the rest is the project's, and follows it when that changes:

```toml
[shadows]
distance = 40.0
map_size = 1024

[terrain]
detail = 1.0

[profiles.outdoors.shadows]
distance = 700.0
map_size = 2048

[profiles.low]
shadows = { cascades = 2, map_size = 512 }
```

What one can set is `RenderOptions`: the tables `shadows`, `terrain` and `antialiasing`, each field of them.

| Field | |
|---|---|
| `shadows.distance`, `cascades`, `map_size`, `layers` | [`ShadowSettings`](render-passes.md) |
| `terrain.detail` | times each terrain's own `detail`; the two together never less than 1, below which patches would crack ([terrain](terrain.md)) |
| `antialiasing.mode` | `none`, `fxaa` or `msaa` ([antialiasing](antialiasing.md)) |
| `antialiasing.samples` | with `msaa`: 2, 4 or 8 samples a pixel |

`vsync` and `queued_frames` are the window's, not a scene's. `layers` and `passes` are blocks made once, when the renderer starts
([render-stack](render-stack.md) §5). A profile that has any of them is refused as the settings are read, as is a field that doesn't exist.

**A new option** for scenes to choose is a field in `RenderOptions` (or in one of its tables), read from `FrameView` by the block that draws by it:
profiles, Project Settings and the checks follow.

## 3. A scene asks for one

```toml
[entity.RenderProfile]
name = "outdoors"
```

On any entity of the scene; its first one counts, as with `Sky` and `Ambient`. None, or an empty name: the project's settings as they are. A name the
project hasn't got is the same, and the log says so once.

- It's in `RenderSet`, so it can change while the game runs. Other shadow maps are made only when `map_size` changes.
- **Each view has its scene's** (`Frame`): two scenes open in the editor's tabs, or drawn into two targets, are each drawn with their own.
- The renderer resolves the name, as it does a `Layer`'s: the sim knows nothing of the renderer's settings.

## 4. In VS Code

- **Project Settings** has *Render Profiles* under the project's own values: each profile the same fields, a pencil on those it changes, the others
  showing the project's. Edits show at once in the open scenes.
- `RenderProfile`'s `name` is a drop-down of the project's (`choices`, said again when profiles are added or removed).

## 5. Open

- **O1: the player's choice.** A detail setting in a game's menu is the player's, not the scene's: "low" should go on in the next scene, and a scene
  that asks for `outdoors` still wants its long shadows on "low". One name per scene can't say both. Proposed: a profile chosen by the program, put
  over the scene's (project, then scene, then player), kept between scenes.
- **O2: more to choose.** What saves most on a slow GPU isn't there yet: drawing the scene at a lower resolution than the screen's.
