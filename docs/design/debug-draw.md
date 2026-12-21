# Debug drawing (immediate mode)

Status: **built** (2026-12-10). Owner's request: "a new subrenderer for
immediate mode debug 3d. It should be able to draw points, lines, and
triangles (like im3d) … submitted to the renderer every frame, as opposed
to stored in the registry. There should be an aggregator for immediate
mode 3d that collects all debug output from other blocks."

## 1. What it is

Any block draws points, lines and triangles for **one frame**: nothing is
kept, so what isn't drawn again next frame is gone. Nothing goes into the
ECS or the `RenderDelta`s ("the registry"): the drawing travels as mail,
a fresh one every step.

```rust
#[derive(Ports, Default)]
struct ShowBounds {
    #[output]
    debug: Out<DebugDraw>,    // untagged: linked to the aggregator for you
}

impl Block for ShowBounds {
    fn process(&mut self, io: &Io) {
        let mut draw = io.write(self.debug);
        draw.sphere(Vec3::ZERO, 1.0, Vec4::ONE);           // depth-tested
        draw.on_top.aabb(min, max, Vec4::new(1.0, 0.3, 0.8, 1.0));  // over everything
    }
}
```

- **`DebugDraw`**: two `DebugLayer`s: `depth_tested` (hidden behind the
  scene; `DebugDraw` derefs to it) and `on_top` (always seen).
- **`DebugLayer`**: the primitives, like im3d's:
  - `point(at, size_px, color)`: a round point, its size in pixels;
    `square(at, size_px, color)`: a square one (a negative size to the
    shader);
  - `line(a, b, color)` (2 px), `line_width(a, b, width_px, color)`,
    `polyline`;
  - `triangle(a, b, c, color)`: filled, both sides;
  - shapes built from them: `aabb`, `box_lines(Mat4)` (a unit cube
    transformed: an entity's box), `axes(Mat4, length)` (red/green/blue),
    `circle(center, normal, radius)`, `sphere` (three circles), `grid`,
    `frustum(view_proj)` (a camera's: near and far rectangles, joined).
  - Colours are linear RGBA; alpha blends.
- Sizes are **pixels**, whatever the distance (lines and points are
  screen-space quads, antialiased over a pixel's fringe).

## 2. The aggregator, and how it reaches the renderer

```
game block ─Out<DebugDraw>─┐
game block ─Out<DebugDraw>─┼─▶ CollectDebugDraw ─mail DEBUG_DRAW─▶ AwaitDebugDraw ─▶ DebugPrep ─▶ ColorPass
animate…   ─Out<DebugDraw>─┘     (sim Parallel)                      (render Begin)    (Parallel)   (last)
```

- **`CollectDebugDraw`** (the aggregator, in the sim's `SimParallel`): one
  `#[input(merge = Drain)] In<DebugDraw>`. **`DebugDrawLinks`**, a late
  block, links every block's unlinked `Out<DebugDraw>` in the Parallel
  phase to it, as `TrackControlLinks` does for `TrackControl`: blocks
  draw without a tag, as many as like. Drain moves each block's drawing
  in and leaves it empty, so every step starts blank. It mails the whole
  drawing to `DEBUG_DRAW` **every step**, an empty one too (that's what
  clears the last frame's).
- **`AwaitDebugDraw`** (render Begin, after `AwaitDeltas`): the inbox
  providing `DEBUG_DRAW`. Mail goes out when sent, so the sim's drawing
  (sent in its Parallel) arrives before its delta (sent in End). When the
  delta wakes the renderer, `AwaitDebugDraw` looks again without waiting
  (`io.wait(inbox, Some(Duration::ZERO))`: a step's inbox budgets are
  counted when it starts) and takes the newest: the drawing belongs to the
  same sim step as the scene. Several arriving together (the renderer
  behind): only the newest is drawn. None new: the last one is kept, so a
  window redrawn without a new step still shows it.
- **`DebugPrep`** (render Parallel, a kind's prep block: `Passes::debug`):
  writes the points, lines and triangle vertices into three growing
  vertex buffers and lists the draws (`DEBUG_DRAWS`): per layer,
  triangles, then lines, then points.
- **`ColorPass`** draws the list **last**, over everything else.

A workstream other than the sim can collect its own: add a
`CollectDebugDraw` and a `DebugDrawLinks` to its Parallel phase; its mail
reaches the same inbox.

## 3. Drawing

One shader (`src/debug/debug.wgsl`), three vertex stages sharing a
fragment stage, with the frame's globals at group 0 (like every kind):

- **Triangles:** a vertex buffer of `(position, color)`, three per
  triangle.
- **Lines:** instanced, six vertices each: both ends projected, a quad
  `width + 2` pixels wide (square caps; one pixel of fringe faded out).
  An end behind the eye is first clipped to just in front of it, so a line
  through the camera isn't flipped. The distance across is interpolated
  **linearly in screen space** (`@interpolate(linear)`): perspective
  correction would fade a line whose ends are at very different depths
  too early near its near end.
- **Points:** instanced quads, the fragment stage cutting a round point.
- Pipelines: alpha blending, no culling, no depth writes; depth test
  `LessEqual` (`depth_tested`) or `Always` (`on_top`).

Not drawn by other passes: debug drawing has fixed pipelines, not a
material, so `DrawList::replay` plays it only for `Variant::Main`. Picking
never hits it.

## 4. Visualizers (owner, 2026-12-11)

What shows how a scene works, drawn over it, each turned on by name in VS
Code (**okami Debugging** in the activity bar → *Visualizers*, or *okami:
Debug Visualizers…*), in running games and the scene editor alike:

| Name | Draws | By |
|---|---|---|
| `navigation` | every `NavGraph`: nodes, and edges joining them | `DrawVisualizers` (okami-sim) |
| `colliders` | every `Collider`'s shape | `DrawVisualizers` |
| `collision_trees` | each scene's TLAS in the sim's collision world (leaves yellow, branches magenta to blue by height), carried into the world by its scene's placement | `DrawVisualizers` (`draw_collision_trees`) |
| `bounds` | the renderer's tree of boxes (as `show_bounds` does) | `ShowBounds` (okami-visual) |

The extension sends all that's on (`visualizers`,
[okami-vscode](../agents/okami-vscode.md)); the connection, or the scene
editor's helper, mails it under the tag `VISUALIZERS`
(`okami_engine::visualizers`), and a block that draws one asks for that
tag: `requests = VISUALIZERS`, then `shown.has("navigation")`. Graphs and
colliders are drawn faint where something hides them.

While a scene is edited and not playing there's no sim, so the helper's
`Editor` draws the graphs and colliders of its own world with the same
functions (`okami_sim::visualizers`). A graph that only the game's code
makes is there only while playing.

## 5. Not yet

- Text labels (im3d's `Text`): needs the MSDF kind in screen space.
- A per-drawing lifetime ("keep for 2 seconds"): the caller redraws
  instead.
- Game blocks' own debug drawing in the scene editor while not playing (it
  has no sim step then; the visualizers below it draws itself).
- A game's own visualizers in the menu (the list is the extension's).

## 6. Users

- **The scene editor's gizmo** (2026-12-10; okami-editor `Gizmo::debug`):
  `EditScene` mails it, on top, before each frame's delta, so the frame
  and its gizmo are always the same step's. It was drawn on the CPU over
  the read-back pixels before.
- Thick lines with joins (a polyline's segments overlap at corners).
