# The first person character

**Status: step 1 built (2026-12-30): moving and looking. Step 2, shooting, not begun.**

> I would like to start building a template first person shooter character as
> an okami default. (Owner, 2026-12-30)

Decided by the owner: it's **built into the engine** (a crate and a prefab every game
gets improvements to), not copied into projects; **moving and looking first**, shooting
once that feels right; a **modern** feel: quick to start and stop, a little steering
in the air, crouch held; **no sprint**, one fast speed instead (8 m/s;
"I don't like sprinting in FPS games").

## Using it

The program registers `okami-character` (new projects do):

```rust
okami_sim::register_with_game(&mut registry, |game| { okami_character::game(game)?; Ok(()) });
okami_character::controllers(&mut registry);
```

A scene places the prefab, in its file (not in the scene editor's Add Entity menu:
it's one kind of game's; owner, 2027-01-01). What the placing entity has itself replaces the prefab's, whole, so
its settings are there to edit in Properties:

```toml
[[entity]]
name = "player 1"
[entity.Transform]
[entity.PrefabInstance]
prefab = "engine:prefabs/first_person.prefab.toml"
[entity.PlayedBy]
player = 1
[entity.FirstPerson]
speed = 6.0
```

WASD or the arrows go, the mouse looks, Space jumps, Ctrl or C held crouches. C because Ctrl+W closes a browser's tab. Try it:
`cargo run -p okami-examples -- first_person`.

## The parts

| | |
|---|---|
| `FirstPerson` | How it moves (its doc lists every setting) |
| `FirstPersonEyes`, `FirstPersonBody` | Its children, directly under it: the one with the `Camera`; the model others see |
| `FirstPersonState`, `StairStep` | How it's going: components, so it's gone back to and sent like any state |
| `FirstPersonSignal` | `Move`, `Look`, `Jump`, `Crouch`: what a player says. Another controller (a gamepad's) says the same |
| `FirstPersonController` | Keys and mouse → signals, beside the window |
| `FirstPersonWalk` | Signals → velocity (`BodyCommands`), height (its `Collider`) |
| `FirstPersonLook` | Eyes and body placed, after the bodies have moved |
| `OwnView` | The `View` on one's own eyes, one's own body `Hidden` |
| `CaptureCursor` | Asks for the cursor while there's a character to play here |

- **No step's delay when looking**: `FirstPersonWalk` hands this step's look on by an
  output, not through the world, which has it only at the end of the step.
- **Stairs**: the solver steps up at once; the eyes stay and catch up over about 0.2 s.
  They must know of a step the moment it happens, so `MoveKinematicBodies` also gives
  this step's motions as an output (`BODY_MOTIONS`).
- **A jump counts a little early and a little late** (`jump_grace`).
- **It stands up only where there's room**: a slimmer capsule asked of the collision world.
- **The feet stay** when it crouches, in the air too.

## The cursor

- `PointerEventKind::Motion`: how far the mouse itself moved, only while the cursor is captured; without the
  system's pointer acceleration (in the window; in VS Code where its browser can; not in a web page).
- A sim block mails `CursorCapture` to `CURSOR_CAPTURE`, whoever has the window. It's a wish: Escape and
  other windows always give the cursor back, a click takes it again.
- The window (okami-ui's `CaptureCursor`): `Locked`, or `Confined` where that can't be (X11), the cursor
  put inside first. A browser captures only on a click, and Escape never reaches the page.
- The scene editor: `capture { on }` tells the page, which uses Pointer Lock and sends `motion { dx, dy }`;
  only while the view is the scene's camera.

## Whose camera

The renderer draws cameras with a `View`, else the first camera. `OwnView` puts a `View` on one's own eyes, so
they're looked through whatever other cameras the scene has. In the scene editor's Play, "through the scene's camera"
follows it too (`FollowEditorView`). A behaviour's `set_camera` (`Presented`) wins over it: a cutscene.

**Held still:** `frozen = true` on `FirstPerson` and its player can't move, turn or jump it (it still falls, and keys let
go meanwhile are let go). A behaviour sets it: `set { of, component = "FirstPerson", field = "frozen", value = true }`.
`cargo run -p okami-examples -- cutscene` has both.

## Not yet

- Shooting (step 2): a ray from the eyes, what's hit told by a signal, a crosshair.
- Gamepads; keys and mouse sensitivity chosen by the player rather than the scene.
- Jumping off something that moves doesn't keep its speed.
- A client sends every `Look` signal to the host: a fast mouse says many a tick.
