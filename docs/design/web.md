# okami in the browser

**Status: decided (2026-12-25): WebGPU, one thread for now.** Step 1 (it compiles) is built. Nothing has
run in a browser yet: what follows about running comes from reading the code
and the dependencies' sources.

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
cargo check --workspace --target wasm32-unknown-unknown # in okami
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

## Step 2: a schedule without threads

`Runtime::startup` gives each workstream a thread, whose Begin phase waits
(`Io::wait`, `Io::sleep`) until there's something to do. With no threads
`thread::park` returns at once, so a wait whose mail isn't there spins, and
the tab hangs.

Instead, a second kind of schedule: the host steps every workstream itself,
once per animation frame, in a fixed order:

```text
requestAnimationFrame → ui → content → sim → render
```

- The sim waits for a delta back from the renderer, the renderer for one from
  the sim. Stepped in turn, each should find its mail there: the sim's first
  `deltas` steps don't wait, and each render step sends back the delta before.
  To be tested natively, by hand-stepping, before any browser.
- `Every` (content's pace) mustn't sleep: under this schedule it ticks when
  its time has come, else the workstream isn't stepped.
- A wait that would block is a bug here: `Io::wait` returns `TimedOut` and
  logs it, rather than hanging.
- Parallel phases need nothing: without threads, rayon's global pool falls
  back to the current one. It must be left at its default size (sizing it
  explicitly fails, which is only logged).

It's useful natively too: one thread, the same order every time.

## Step 3: starting up

- **The GPU opens asynchronously.** `Gpu::new_blocking` can't work in the
  browser: the window opens, the GPU is awaited, and only then does the
  startup workstream run, with the GPU ready to hand over.
- **The event loop isn't ours to block.** winit's web loop is started with
  `spawn_app` and returns at once, so it must own the `Runtime`; `HostLoop`
  borrows it now (`&mut Host`).
- **Shader errors arrive later.** `capture_errors` blocks on wgpu's error
  scope. On the web it returns the pipeline at once and reports the error
  when it comes; until then drawing with it must be harmless.
- **An entry point** without okami-editor, which every project's `main` goes
  through now. It takes the project from memory instead of a folder, and has
  no environment variables or `ExitCode` to go by.

## Step 4: files

`Project`, the scene and every loader read with `std::fs`. The content is
built natively, as now, and packed with `okami.toml` and `config/` into one
bundle, downloaded before the engine starts. Loaders read through one small
interface: a folder, or the bundle.

Having it all in memory also avoids `GpuUploader`'s wait for meshes still
loading, during which nothing else could run on one thread. Streaming can
come later, if a game's content is too big to download first.

`[modules.content] build` must be off there: there's no source to build.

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
  nothing before a click or a key. Until then a web config leaves `audio` out.
- **Picking by ID** (`IdPass`) waits for a readback, which the browser never
  finishes while waited for. Only the editor uses it; a game's clicks are
  raycasts.

## Open question

- Is one thread fast enough for the demos? Measure the platformer first,
  probably the lightest, then the maze and the CSG scene.
