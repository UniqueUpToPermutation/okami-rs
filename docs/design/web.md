# okami in the browser

**Status: decided (2026-12-25): WebGPU, one thread for now.** Steps 1 (it
compiles), 2 (one thread), 3 (starting up) and 4 (files) are built:
okami-demos runs in a page. Putting the page together is still by hand (step 5).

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
  it'd come a frame late, and `GpuUploader` would wait its whole 100 ms for it.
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
content. By hand, until step 5:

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

To try a project by hand until step 5: build `app` as step 3 builds the
example, and put `okami.bundle` beside the page.

okami-demos' four scenes run this way in WebKit (macOS 27.3, an M6, 1920 ×
1080, okami itself unoptimised, nobody playing): 60 frames a second, the
display's rate there, the longest frame 23 ms. The platformer was run with a
(simulated) key.

## Step 5: packaging

`cargo xtask web`: builds the content and the bundle, the app
(`--profile wasm`), `wasm-bindgen`, and an HTML page with the canvas, into a
folder any static server can serve. `cargo xtask webview` already does the
middle part for the extension. It says so plainly if the browser has no
WebGPU.

The Scene panel's *Run Scene in Web Browser* (the globe) then runs it for the
scene shown and opens the page. Until then the button says it can't yet.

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
