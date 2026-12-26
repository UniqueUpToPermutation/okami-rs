# okami in the browser

**Status: decided (2026-12-25): WebGPU, one thread for now.** Steps 1 (it
compiles), 2 (one thread), 3 (starting up), 4 (files) and 5 (packaging) are
built: okami-demos runs in a page, opened by the Scene panel's globe.

> What would be required to compile okami and the okami-demos to web?
> (Owner, 2026-12-25)

## The target

`wasm32-unknown-unknown`, stable Rust, **WebGPU**, **one thread**. A game
runs in a canvas; the editor, the content builder and the VS Code extension
stay native.

- **No WebGL2.** The vertex shaders read instances and joints from storage
  buffers, which WebGL2 doesn't have.
- **One thread for now** (owner, 2026-12-25). What threads would take, if one
  proves too slow:

| | One thread | WebAssembly threads |
|---|---|---|
| Toolchain | stable | nightly, `std` built again with atomics |
| Hosting | any static host | needs the isolation headers (COOP, COEP) |
| Renderer | as it is | wgpu's handles can't leave their thread: prep blocks can't record bundles on rayon's pool |
| Speed | the sim and the renderer share a core | in parallel, as native |

The schedule below is needed either way: the browser's main thread may never
block, whatever other threads there are.

## Step 1: it compiles (built)

```sh
rustup target add wasm32-unknown-unknown
cargo check -p app --target wasm32-unknown-unknown      # in a project
cargo check --workspace --lib --bins --example browser --target wasm32-unknown-unknown # in okami
```

CI runs the second on every pull request (`Web (compiles)`). It can't catch a
`std::time::Instant`, which compiles and then panics in the browser.

- **Time:** `okami_core::Instant` is std's, and `web_time`'s in the browser,
  where std's `Instant::now()` panics. Anything a game runs uses it, never
  `std::time::Instant` (the compiler won't say: std's compiles too).
- **Random numbers:** uuid's `js` feature, on the web only (okami-block).
- **GPU handles:** wgpu's `fragile-send-sync-non-atomic-wasm`, on the web only
  (okami-visual). Blocks must be `Send`, and wgpu's web handles are
  JavaScript objects, which aren't. The feature says they are while the
  program has one thread; in a build with threads it does nothing, and
  okami-visual stops compiling (about 200 errors) instead of being wrong.
- **naga:** a dependency of okami-visual's own; wgpu doesn't re-export it on
  the web, where the browser compiles the WGSL.
- **MIDI:** okami-io has only the `MIDI_IN` tag there. The `midi` module adds
  nothing and logs it, so a project's config needn't change.

## Step 2: taking turns (built, 2026-12-25)

Natively `Runtime::startup` gives each workstream a thread, whose Begin phase
waits (`Io::wait`, `Io::sleep`) until there's something to do. With no threads,
`thread::park` returns at once: a wait whose mail isn't there spins, and the
tab hangs.

Instead the host thread steps the workstreams itself, in turn, one **round**
per frame:

```text
frame ─▶ ui ─────▶ sim ─────▶ content ─────▶ render ─▶ back to the browser
         input     the step,  meshes made,   draws that
                   its delta  assets asked   same step
                              for
```

It's an engine setting that works natively too (`[engine] threads = false`),
and the only way in the browser. So all of this could be built and tested
before there's a page to load.

### The order

A module says where its workstream comes in the round, not the config's
module order (which has `render` before `sim`):

`Schedule::Turn(Stage)`, with `Stage` one of `Simulate`, `Load`, `Draw`.
`ui` goes first, stepped by the window's loop as now.

- **Input shows in the same frame:** `ui`, then the sim, then the render of
  that very step. With threads the sim runs up to `deltas − 1` steps ahead.
- **Content comes after the sim, not before.** A mesh the sim makes in code
  (a CSG object's) reaches the renderer through content. The other way round
  it'd come a frame late, and `GpuUploader` would wait its whole `MESH_WAIT` for it.
- What content loads for the sim (a scene) is seen a frame later: fine.

`Schedule::Thread` stays, for a workstream that must have a thread because it
blocks or is slow (`midi`, the VS Code connection, the preview's). Natively it
keeps one, beside the round. In the browser it's a startup failure naming the
workstream, not a hang.

### Never waiting

A workstream in a round is told so (`Workstream::take_turns`): `Io::wait` and
`Io::sleep` then return at once whatever they find, `TimedOut` if they had a
time limit, else `Interrupted` (so a block looping until its mail comes gives
up). The order makes sure the mail is there. If it isn't, something broke
(the renderer failed, say):

| Block | With nothing there |
|---|---|
| `SimBegin` | skips the step's Parallel phase (`RUN_PARALLEL`): the world stands still, no change is lost; says so once |
| `AwaitDeltas` | the scene is drawn again as it was |
| `GpuUploader` | draws without the missing mesh |

A `ready()` on `Block`, asked before each turn, was considered and dropped (owner,
2026-12-25): it'd never say no in normal running, and `RUN_PARALLEL` already
leaves a step safely.

With `deltas = 2`:

| Round | Sim | Renderer |
|---|---|---|
| 1 | fills delta A (doesn't wait) | doesn't wait; keeps A |
| 2 | fills B (doesn't wait) | keeps B, sends A back |
| 3 | has A | keeps A, sends B back |

`content` isn't paced in turns: at 60 a second on a 120 Hz screen it would
miss every other round, and meshes with it. It steps every round. A
workstream with a rate of its own (`Configure::add_paced`) keeps a thread, so a
game can't have one in the browser yet.

### Who starts a round

The window: `request_redraw`, and a round on each `RedrawRequested`, then
asked for again. In the browser that's `requestAnimationFrame`, so a hidden
tab stops by itself, and `max_dt` keeps the step after it short. Natively vsync paces it
(getting the window's next image waits). Input still steps `ui` as it comes.

Without a window (tests), `Runtime::run`'s own loop does rounds, 60 a second.

### Parallel phases

They run as they do now, through rayon. Natively they still use its pool: a
setting for turns isn't one for `workers`. In the browser rayon falls back to
the current thread, **but only if nothing sized the pool first**. A
`build_global` that fails uses up rayon's one initialisation, and the next use
panics. So `configure_parallel_pool` does nothing there.

### Stopping

A workstream none of whose blocks asks for another step (`SHOULD_LOOP`) has
finished, as with threads. Shutting down just stops the rounds, then runs the
shutdown workstream: there's nothing to interrupt or join.

### What it costs

Nothing overlaps any more: the sim, content and the renderer add up, and a slow
step (content decoding a big asset) delays the frame. The CPU time of a
round, natively (the owner's Mac, 2026-12-25; dev build, rayon held to one
thread, 1280 × 720 offscreen, nobody playing; the GPU's own time not
counted):

| Demo | Mean | 99th percentile |
|---|---|---|
| Platformer | 1.3 ms | 3.3 ms |
| Level (blocks) | 2.2 ms | 3.2 ms |
| Maze | 2.2 ms | 4.6 ms |
| CSG | 2.3 ms | 3.7 ms |

A frame at 60 Hz has 16.7 ms, so there's room for WebAssembly to be several times
slower. In a window all four keep up with a 120 Hz display in turns.

### How it's tested

okami-examples' headless harness runs on these rounds, so every golden image
does. Its `turns` tests check that each round draws a new step with 2 and 3
deltas, and that a mesh made in code is drawn in the round that makes it (it
fails with content before the sim).

## Step 3: starting up (built, 2026-12-25)

- **The GPU opens while the engine already runs.** `OpenGpu` (the `render`
  module's startup block) can't wait for it, so there it gives its outbox to a
  future (`Io::forward`), which mails the surface once it's open. The
  renderer already does without one until it comes: asset mail waits in its
  inboxes and nothing is drawn. No new stage in starting up. If it doesn't
  open (no WebGPU), the log says why.
- **The page owns the loop.** `Runtime::spawn` (in place of `run`) hands the
  engine to the window module's `HostLoop::spawn`, which starts winit's loop
  (`spawn_app`) and returns. `Host` owns the `Runtime` for this, natively too.
- **The canvas** is the page's `<canvas id="okami">`, as large as the page lays
  it out; without one, a canvas of the configured size is added to the page.
- **Shader errors** come too late to be waited for. So the whole source is
  checked first by naga (`check_source`), as wgpu does natively, and a broken
  shader isn't used. What only the browser objects to is logged when it
  answers; drawing with it can cost the frame.
- **The console** gets the log (`info` and up) and panics
  (`okami-engine/src/web.rs`).
- **The entry point is the project's own `main`**, unchanged:
  `okami_editor::main` finds no environment and runs the project
  (step 4).
  `okami_engine::run(project, &registry)` runs one made in memory.

It's tried with `crates/okami-examples/examples/browser.rs`: a turning box, no
content. Step 5 packages projects, so this is by hand:

```sh
cargo build -p okami-examples --example browser --target wasm32-unknown-unknown
wasm-bindgen target/wasm32-unknown-unknown/debug/examples/browser.wasm --target web --no-typescript --out-dir <site>
# <site>/index.html: <canvas id="okami"></canvas>
#   <script type="module">import init from "./browser.js"; init();</script>
python3 -m http.server -d <site>
```

Seen working in WebKit (macOS 27.3): 60 frames a second, the mouse, the canvas
resized, the right colours, the message without WebGPU. Not tried in Chrome or
Firefox yet.

## Step 4: files (built, 2026-12-25)

A page has no folders, so the project comes as one file, an
`okami_engine::Bundle`: its `okami.toml`, `config/engine.toml` and compiled
content (not the build's manifest, nor thumbnails). Built natively, in the
project's folder:

```sh
okami-content-builder --bundle okami.bundle     # builds the content first
```

- **Reading.** `okami_engine::Files` is a folder on disk or one in a bundle.
  `Project` and the content loaders (`load_from`) read through it; nothing
  else in a running game reads files. Everything else that uses `std::fs` is
  the build or the editor, natively only.
- **In the browser** `okami_engine::main` downloads `okami.bundle` from beside
  the page, then starts the engine. `?scene=scenes/maze.scene.toml` in the
  page's address starts that scene, as `OKAMI_SCENE` does natively. What goes
  wrong (no file, a broken one, no such scene) is in the console.
- **The config needn't change.** A bundled project's content is always in its
  `content` folder, built already: `[modules.content]`'s `out` and `build`
  don't apply.
- **All in memory** before the first frame, so nothing waits for a file on the
  only thread. Streaming can come later, if a game's content is too big to
  download first.
- **The format** is okami's own (`files.rs`): a list of names and sizes, then
  the data. A broken one is an error, never a panic. It isn't compressed,
  since web servers compress what they send: okami-demos' is 530 KB, 50 KB
  gzipped.

okami-demos' four scenes run this way in WebKit (macOS 27.3, an M6, 1920 ×
1080, a dev build: okami optimised, the games' own crates not; nobody playing): 60 frames a second, the
display's rate there, the longest frame 23 ms. The platformer was run with a
(simulated) key.

## Step 5: packaging (built, 2026-12-25)

In a project's folder:

```sh
cargo run --manifest-path .okami/Cargo.toml -p xtask -- web          # target/web/, to publish
cargo run --manifest-path .okami/Cargo.toml -p xtask -- web --dev --open scenes/maze.scene.toml   # to try
```

(`cargo xtask web`, but a project's workspace has no xtask of its own.) It
builds the app, runs `wasm-bindgen`, packs the bundle and writes the page
(`xtask/src/web.html`): four files that any static server can serve, over
https (browsers have WebGPU only there and on localhost).

- **To publish**, optimised for speed with link-time optimisation, by a
  profile given on cargo's command line, so a project needs nothing in its
  `Cargo.toml`. Content that doesn't build fails it. The page works from any
  folder of a site, so on GitHub Pages: okami-demos' `.github/workflows/pages.yml`
  builds and publishes it from `main`. okami-demos' page is
  15.9 MB, 3.7 MB gzipped (a menu's four pictures are 4.9 MB of the bundle
  uncompressed: textures are stored as plain RGBA).
- **`--dev`** builds as `cargo run -p app` does, into `target/web-dev/`: quicker
  to build again, a bigger download. Broken content is left out with a
  warning, as natively.
- **`--serve`** serves those four files, and nothing else, to this machine only,
  on a free port. **`--open`** opens the page too, at a scene: the one given,
  else `OKAMI_SCENE`'s.
- **The page** says why there's no game: no WebGPU, no bundle, a bad scene, a
  panic. The engine writes that in its `#okami-message`, if a page has one, and
  gives the page the project's name if it has no title.

The Scene panel's *Run Scene in Web Browser* (the globe) saves the scene and
runs `web --dev --open` in a terminal, which serves the page until it's closed
or the globe is pressed again.

## What's different there

- **A panic ends the game.** Natively a block that panics is switched off and
  the rest runs on. This target aborts on panic, so `catch_unwind` catches
  nothing. "Never crash" rests on blocks not panicking.
- **Audio** comes later. cpal has a browser backend, and browsers play
  nothing before a click or a key. Until then the `audio` module finds no
  device there, logs that as an error, and the game runs silently.
- **Picking by ID** (`IdPass`) waits for a readback, which the browser never
  finishes while waited for. Only the editor uses it; a game's clicks are
  raycasts.

## Open questions

- One thread is fast enough for the demos on a fast Mac (step 4). Slower
  machines, and bigger games, aren't measured.
- Chrome and Firefox haven't been tried.
