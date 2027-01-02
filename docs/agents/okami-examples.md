# okami-examples

okami's example scenes as **engine projects** (render-blocks.md V3,
scenes.md step 5): `static_mesh`, `sky`, `tentacles`, `text`, `sprites`,
`notes`, `signals` (design/behaviours.md: a conductor's beat along five
cubes, each cube its own `place` and the last its own `lit` colour (its
behaviour's variables, set per entity), the ball spun between beats; all
behaviours, no game blocks), `post` (design/render-stack.md §5: lanterns down
a street; fog, glow and a vignette from `prefabs/post.prefab.toml` under the
camera), `terrain` (design/terrain.md: hills from a 16-bit heightmap picture), and
`lights` (materials.md step 4: a sun (casting shadows: the only engine example that does, drawn as its `config/render.toml`'s `[shadows]` says) and three lamps, all
`[entity.Light]`s in the scene file; each lamp an entity with a bulb
`MeshDraw` and a point `Light`, circled by the game; ridged shapes lit
along their tangents), and `chess` (a glTF scene, `models/ABeautifulGame.glb`,
placed whole by a `PrefabInstance` under a low sun with shadows; the model isn't in
the repository: `cargo xtask models` downloads it into the git-ignored
`content/models/`, credits in `CREDITS.md` there; without it the golden
test says it skipped and passes). `csg` (csg.md: a
room of combined pieces, face brushes), `cutscene` (walking into a
trigger shows the game through a camera flown by an animation as a gate opens:
`on_collision`, `set_camera`; `tests/all/cutscene.rs` plays it), `garden` (scene-generators.md §2.2: a path, a fence and trees a generator makes
from points and lines drawn in the scene), `wood` (design/lod.md §7: 900 trees and some cabins, far away the flat cards the content build
draws of them; `tests/all/billboards.rs` compares cards with meshes, and turns on *Mesh levels*), `mannequin` (design/third-person.md §1: a CC0 character from a glTF file, five times, each posed by a clip, `ClipPlayer`;
`tests/all/mannequin.rs` watches its feet; credits in `LICENSE-mannequin.md`), `locomotion` (§2 there: one of them on an animation tree, `person.animation.toml`, taken round a
course by the game, `src/locomotion.rs`), `third_person` (§3 there: the same one played, in the first person course with a gateway; `tests/all/third_person.rs` plays it by keys and the mouse), `doorway` (§4 there: a cutscene, its player walked by keys, pressing a button by a `[[clip]]`, then played; `tests/all/doorway.rs`), and `fence` (data-and-brushes.md: a fence of
points and edges, posts and rails made by point and edge brushes, `src/fence.rs`; a
CSG gate with a beam along each edge its cutting leaves). Each is a project folder (content: a scene file, materials,
meshes, skeletons, textures, fonts, material functions) plus a module of
**game blocks** in the sim.

**Every material is a graph** (materials.md step 7): no WGSL. Where
materials of a project share a graph it is a project function
(`lights`: `functions/ridged`, `sprites`: `functions/sprite`, `text`:
`functions/glow_text`; `static_mesh`'s cobblestones are painted by one in
Rust, `functions/cobble.rs`); the materials share one shader per function, since
an input a material leaves to its default is a slot (materials.md M18). Each graph computes what its hand-written shader
did, so the golden images didn't change. They replaced okami-visual's six scene examples
(2026-12-03), which now has only one example per pass block.

```sh
cargo run -p okami-examples -- sprites          # the window (winit, content, render, sim)
cargo test -p okami-examples                    # golden images, headless
cargo xtask golden                             # review failures (examples/golden/)
```

## Files

- `src/main.rs`: the one program, `okami-examples <name>`: runs that entry of
  `EXAMPLES` (`src/lib.rs`; a new project needs a line there, which a test
  checks). Was a program per example until 2026-12-12: each linked the engine
  and its debug info again.
- `src/lib.rs`: `EXAMPLES`; `run(name, game)` (the real engine: `Registry::builtin`,
  winit, content, render, sim with `register_with_game`, then
  `okami_engine::run_project(projects/<name>)`), `project_dir`,
  `GameFn` (`fn(&mut Game) -> Result<(), ModuleError>`), helpers for
  game fns: `load::<T>(game, path)` (a resource through content's port,
  to hold what a block changes, e.g. a material's parameters),
  `register_component::<T>(name)`; `Orbit { index }` (a component scene
  files give things in a ring: what a game block tells them apart by:
  text's note glow, tentacles' phase, notes' keys); `hue`.
- `src/headless.rs`: `render(name, game, time, (w, h), out)` (and
  `render_project(dir, …)`, the same for a project anywhere: a game's
  snapshots, e.g. a game's `snapshot` example; `OKAMI_SCENE` starts
  another scene, as `okami_engine::main` does): the
  project's own `config/engine.toml`, but modules `content` and `sim`
  only (content built into `out`; sim `fixed_dt` 1/60, `deltas` 2),
  `threads = false`, a small module adding a render workstream with an offscreen
  `Target`, all stepped in the engine's own rounds (`Headless::round`: sim,
  content, render; design/web.md) until the render world's scene time reaches
  `time` (at most 2000 rounds; block failures are errors). Returns RGBA8.
  A round is a step of 1/60 s, so pictures don't depend on the clock;
  A `ui` workstream (okami-ui's `Ui`, the game's controllers) comes first in a round, its
  input given by `Headless::key` and `input`; `play_project` gives a snapshot keys.
  `Headless::start_at(.., Pace::Ticks(rate))` ticks, `set_timing` changes it between rounds.
- `examples/browser.rs`: the one example that runs in a page (design/web.md,
  step 3): made in memory, no content, a turning debug-drawn box, red while a
  mouse button is held. Natively: `cargo run -p okami-examples --example browser`.
- **Motion is tracks** (2026-12-08, docs/design/timeline.md): every
  scene's `[[track]]`s (after its entities, before its generators) circle
  the camera (its parent, `camera turn`, turns; `notes` and `text` key the
  camera's own `Transform` to sway it), turn rings
  (a parent entity, a `Transform` track's `rotation_degrees` 0 → ∓360
  linear, keyed every 90° since slerp turns the short way: `ring`, `lamps`,
  `orbs`, `notes`, `decal turn`, `camera turn`), bob things (`translation` keyed at a
  sine's extremes and zeros, a closed loop) and spin or pulse them
  (`rotation_degrees`, `scale`). `lights` has a state machine, `show`
  (design/state-machines.md): its initial state *moving* plays `circle`,
  `spin` and `bob` (so the picture is what autoplay gave), `stop` blends to
  *still*, `go` back; nothing fires them: it's for previewing in the State
  Machines view. `lights` and `sprites` have no game blocks. What tracks can't key stays in code: material parameters
  (`static_mesh`'s `Glow`, `sky`'s `Sun`, `text`'s `Ring`: note energy),
  `tentacles`' joint poses, `notes`' melody and sparks.
- `src/<scene>.rs`: `game` (registers components, loads what it holds,
  adds its blocks) and its blocks. Blocks request `SIM_STEP` (the
  scene's time), query by component (`Orbit`, `Name`, the draw) and
  write with stores; `notes` spawns its sparks (a `Spark` component, so
  no entity ids are kept across steps: a `Spawn` placeholder is only
  good for its own step) and despawns them.
- `projects/<scene>/`: `okami.toml`, `config/render.toml` and `config/audio.toml` where it sets those up, `config/engine.toml` (`modules =
  ["winit", "content", "render", "sim"]`, `[modules.sim] scene =
  "scenes/main.scene.toml"`, clear colour), `content/`. Compiled content
  goes to `projects/<scene>/target` (git-ignored).
- `scripts/textures.py`: writes the procedural textures (checker, tree,
  soft dot, ring) as PNGs, as okami-visual's harness made them in code.
  Standard library only. `textures.toml` sets `mips = false` to match.
- `tests/all/`: one test program, its tests one at a time (the asset and
  component registries are global: each starts with `crate::alone()`; a new
  test must too). `golden.rs`: a test per scene, rendering at t = 1.0 s, 640 × 360, compared with
  `examples/golden/<scene>.png` (tolerances as okami-visual's).

## Gotchas

- **A golden test that renders nothing** usually means content failed to
  load something, which is logged, not an error: the harness sets up
  `env_logger` (warnings), so `cargo test -p okami-examples --test <name>
  -- --nocapture` shows content's `ERROR` lines.

- **Lights are scene entities** too (`[entity.Light]`): placed by their
  entity's transform (a directional one shines along its `-Z`, so
  `rotation_degrees` aims it). An entity can be both a lamp's bulb and
  its light. Only the first 16 reach shaders, directional first.

- **Camera and sky** are scene entities' components (`[entity.Camera]`,
  `[entity.Sky]`), the camera placed by its `Transform`;
  nothing writes `RenderSceneGlobals` but the sim (every step).
- **The images match the old okami-visual examples** (2026-12-03,
  within the tolerance), but `sprites`, 0.1% off: a few overlapping
  translucent dots drawn in another order. Moving things are where the
  step puts them (`PropagateTransforms` is late: no lag); new entities are placed
  at once (`World::place_new`).
- **The scene's time starts when the scene is made** (`SIM_STEP`), after
  content has loaded it and everything it names: write motion against
  `SIM_STEP`, not wall time.
- Not yet: shader hot reload is the content workstream's to add.

`tests/allocations.rs` (a binary of its own, for its counting allocator): how
often the sim's step allocates, per example, has a limit (`LIMITS`; a new
example needs one). It tells the sim from the renderer by `Headless::round_by`.
