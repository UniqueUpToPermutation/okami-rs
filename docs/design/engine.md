# Design: the engine, modules and projects

**Status:** first slice implemented in `crates/okami-engine` (see
[okami-engine.md](../agents/okami-engine.md)). Builds on
[blocks.md](blocks.md): the engine described here *hosts* the block
platform's `Engine` and its workstreams.

**Owner's brief (2026-11-28):** Build the core engine in a module-based
fashion. Audio, visual, etc. are each a module; on startup the modules
configure the engine's workstreams as they want. Every workstream
generally runs on its own thread; for now those threads run the compute
graphs, later a thread pool does and the workstream threads (except
audio) only control. *(2026-12-01: the pool runs every Parallel phase;
blocks.md decision 33.)* An okami **project** is a folder with `config/`
(TOML configuring the engine, e.g. which modules to create), `content/`
(textures, sounds, ...) and `crates/` (crates unique to the project). The
VS Code extension becomes `okami-vscode`, with a projects page to see
existing projects and create new ones.

**Owner's choices (2026-11-28):** a project is a **Cargo workspace** (its
binary links okami and the project's crates and registers their modules);
the projects page lists a **projects folder** (`okami.projectsFolder`,
default `~/source/repos/okami-projects` if `~/source/repos` exists, else
`~/okami-projects`) **plus recently opened projects**; the
extension **and** the app-side crate are renamed `okami-vscode`.

## 1. Projects

```
my-show/
├── okami.toml          [project] name = "My Show"   (marks the folder)
├── Cargo.toml         [workspace] members = ["crates/*"], exclude = [".okami"];
│                      okami as path = ".okami/crates/..." (relative)
├── Cargo.lock         copied from okami at creation (same versions)
├── .okami/            okami, a git submodule (projects.md)
├── .gitmodules
├── config/engine.toml which modules, in order, and their settings
├── config/render.toml the renderer's settings; config/audio.toml: the audio's
├── config/profiles/   what a profile changes of them (profiles.md)
├── content/           assets, found by modules via cx.content_dir()
└── crates/
    └── app/           main() { okami_engine::main(registry) }; a project's own
                       modules go next to it
```

- **Why a Cargo workspace:** Rust has no stable ABI, so loading project
  code as plugins (dylibs) is fragile and unsafe. Linking it statically is
  normal Rust: the compiler checks everything, and running a project is
  `cargo run -p app`. Hot-reloading project code is a later question.
- **No project file names a path on the machine** (owner, 2026-11-29).
  okami isn't published, so a project depends on it by path, but only by
  the relative path `.okami/...`. `.okami` is a git submodule (owner,
  2026-12-11, [projects.md](projects.md); a git-ignored link to the
  machine's checkout until then). A clone needs `--recurse-submodules`
  (or `git submodule update --init`). Where okami is, for the tools, gets
  found at run time (`OKAMI_SOURCE`, the tool's own location), never
  compiled in.
- **The template lives in Rust** (`crates/okami-engine/template/`,
  compiled in), and the extension creates projects by running
  `okami-project new`, so the format is defined in one place. okami's
  tests create a project and run it.

## 2. `config/engine.toml`

```toml
[engine]
modules = ["render", "sim"]    # created and configured in this order
update_rate = 30               # host updates per second
# threads = false              # the sim, content and the renderer in turn on one thread, a round per frame (design/web.md)

[modules.sim]                  # one module instance, named "sim";
kind = "sim"                   # optional: the kind defaults to the name
scene = "scenes/main.scene.toml"

[vscode]
address = "127.0.0.1:7878"     # "off" to not connect; OKAMI_VSCODE overrides
```

- The **list gives the order**, because modules may connect to earlier
  modules' mailboxes while configuring. Sections are named instances, so
  a kind can appear twice (two output windows, say) with `kind = ...`.
- **The `render` and `audio` modules' settings have files of their own**
  (owner, 2026-12-31), `config/render.toml` and `config/audio.toml`, the
  settings at the top: `[shadows]`, not `[modules.render.shadows]`. Found by
  the module's kind; a missing file is the defaults (any
  other kind of module can have one too, and **profiles** of it: [profiles.md](profiles.md)), one whose module the
  project hasn't is warned about. In `engine.toml` they're an error that says
  where they go.
- Typos are errors (`deny_unknown_fields`), except that a module's own
  settings are checked by the module. A section not listed is warned
  about and ignored: an easy way to switch a module off.

## 3. Modules

```rust
pub trait Module {
    fn configure(&mut self, cx: &mut Configure) -> Result<(), ModuleError>; // add workstreams, startup/shutdown blocks
    fn start(&mut self, cx: &mut Context) -> Result<(), ModuleError>;        // devices
    fn update(&mut self, cx: &mut Context);                                  // housekeeping, ~30 Hz
    fn stop(&mut self);
}
```

### Startup and shutdown workstreams (owner, 2026-12-01)

Modules that need something from each other before running (the
renderer needs the window's native handle to open the GPU) say so with
**tags**, in two workstreams the runtime builds from what modules add:

```
 startup workstream (runs once, on the program's entry thread)
 ├── winit      provides WINDOW: Option<Arc<dyn NativeWindow>>
 └── render     requests WINDOW → surface, GPU → mails them (by tag) to the render workstream
```

- `cx.add_startup(block)` / `cx.add_shutdown(block)` in `configure`. The
  runtime makes one root per phase with a child per module (labelled with
  the module's name), so modules' blocks link to each other **by tag**
  (blocks.md §5a) and the block order is the dependency order. This
  **replaces services** (`provide`/`query`), which are removed.
- **Startup runs on the program's entry thread** (the host thread),
  once, after every module is configured and started. If a module owns
  the host loop (`winit`), the loop steps it (`Host::startup`) once it's
  ready: winit only opens windows inside its running event loop, and
  macOS wants surfaces made on the main thread. Otherwise `Runtime::run`
  steps it first thing.
- **Results reach running workstreams by mail, by tag** (decision 31):
  a startup block's outbox requests a tag that a running workstream's
  inbox provides. Running workstreams are still built in `configure`;
  **their threads start only after startup succeeded.**
- **Any failure means no main loop** (owner): a module that can't be
  created, configured or started, a tag error, or a startup block that
  fails (`Io::fail`, or a panic) → the main loop isn't launched, threads
  aren't started, and the runtime goes **straight to shutdown**. (This
  replaces "failures are contained": a show that starts half-broken is
  worse than one that says why it didn't start.)
- **Shutdown runs after every workstream thread has stopped**, on the
  entry thread, before the modules' `stop` (in reverse order). Shutdown
  blocks order themselves by tags (e.g. save, then close devices). It
  runs whether or not startup ran, so its blocks must cope with what
  doesn't exist (`None` inputs).
- Each phase's port values are `Option<T>` (ports need a value before
  they're written): `None` = not available.

- **One shared block `Engine`** (`Arc<Mutex<Engine>>`) for all modules, so
  mailboxes connect across modules and inspection sees everything. Only
  control-side work locks it (configuration, rebuilds, knob settings, host
  updates); stepping never does, since each runner owns its graph and gets
  changes through the lock-free command queues.
- **`Configure::add_workstream(label, ws, Schedule::Thread)`**: the
  runtime gives the workstream a thread (after startup), which steps it
  as long as any of its blocks asks (`SHOULD_LOOP`, blocks.md §3a); its Begin phase sets the
  pace. **`Configure::add_paced(label, work, rate)`** is the common case:
  `Phased(Every(rate), work, Repeat)`. A module that steps a workstream
  itself (audio, from the sound card's callback) takes the runner out of
  the engine instead.
- **Registry:** kinds by name; `Registry::builtin()` has `audio`;
  `okami_ui::register` adds `winit`; `okami_visual::register` adds `render`;
  `okami_sim::register` adds `sim`; a project's `app` adds its own
  (`my_module::register(&mut registry)`).
- **The window: `winit`** (okami-ui; owner, 2026-11-29). Runs winit's
  event loop on the host thread (`Module::host_loop`: on some platforms
  it must be the main thread) and forwards keyboard, mouse and window
  events, as `okami_core::input` types (never winit's), through the
  outboxes of the **`ui` workstream**, which it steps as soon as input
  arrives. Listed first in the template so later modules can connect
  (`okami_ui::winit::find`). Closing the window stops the engine.
- **Failures stop the start** (owner, 2026-12-01; was "contained"): any
  module failure is logged and listed by `Runtime::failed()`, and the
  engine goes straight to shutdown (see above).
- ~~Services~~ (2026-11-30) were replaced by startup blocks and tags
  (2026-12-01).
- **Visual: `render`** (okami-visual, 2026-11-30). A `render`
  workstream on its own thread draws into the window. Its startup block
  requests the `winit` module's `WINDOW` tag, opens the GPU and the
  surface on the entry thread, and mails them to the render workstream.
- **Simulation: `sim`** (okami-sim, 2026-12-01). The `sim` workstream
  mails the renderer a `RenderDelta` (what changed in its ECS's scene,
  made by database store) at the end of each step, which runs just before its frame is drawn, without
  interpolation (blocks.md decision 27, [render-delta.md](render-delta.md)).
  `deltas` (default 1) deltas circulate; with 2, it runs a step
  ahead, while the one before renders. Nothing moves yet: Parallel only sets the scene's time
  ([okami-sim.md](../agents/okami-sim.md)).

## 4. Threads

```
host thread (main): module start/update, engine.collect_garbage, VS Code snapshots;
│                    with `winit`: its event loop, which also steps the `ui` workstream
├── okami:render/render Begin: AwaitDeltas parks until a delta comes, joins every one;
│                      Parallel: database load applies them to the render ECS, Render queries and
│                      draws; End: Repeat
├── okami:sim/sim       Begin: after the first n steps, parks until an applied delta comes back,
│                      provides SIM_CLOCK { index, dt, time }; Parallel: database load, SceneClock
│                      (the clock: SIM_STEP, the scene's time), PrefabUploader (scenes),
│                      DefaultScene, PropagateTransforms, the game's blocks, database store (makes the
│                      delta, expands new prefabs);
│                      End: Publish mails the delta (FRAME_DELTA), Repeat
├── okami:parallel#0..N rayon's pool (`[engine] workers`): every workstream's Parallel phase
└── sound card thread  steps the audio workstream (not a runtime thread)
```

- **Now (owner, 2026-12-01; blocks.md §3a):** one thread per scheduled
  workstream, stepping it back to back **while any of its blocks asks**
  (`SHOULD_LOOP`; owner, 2026-12-02: any block, not only End's); its **Begin phase does the pacing** (`Every` sleeps
  until the next tick; if far behind, it skips ahead rather than burst;
  render's `AwaitDeltas` parks until a delta comes). At shutdown
  the runtime interrupts every thread's workstream, so a waiting Begin
  wakes at once. A thread whose workstream stops
  asking ends; **when every thread has ended, the engine shuts down**
  (`Runtime::finished`; an engine with no threads, e.g. audio only, runs
  until stopped). The `ui` (host loop), audio (device) and content
  workstreams aren't phased; ui and audio have a `should_loop` output
  (always `true`) that their hosts check before stepping.
- **The parallel pool** (owner, 2026-12-01; blocks.md decision 33):
  rayon's global pool (`[engine] workers` threads; default one per core
  less one per workstream with a compute-heavy thread of its own, i.e.
  audio, owner 2026-12-02;
  always used, owner 2026-12-02: no setting turns it on) runs every
  workstream's Parallel phase: blocks whose inputs are ready run in
  parallel.
  The workstream threads run Begin (pacing, waiting) and End, and wait
  for Parallel in between. The audio workstream keeps its own real-time
  thread. A Parallel phase with at most one block that has ports stays on
  its workstream's thread (render and sim, today).
- **Order of a run:** create and configure modules → start them →
  startup workstream (entry thread) → workstream threads → main loop →
  halt and join the threads → shutdown workstream (entry thread) → stop
  modules in reverse order. A failure anywhere before the main loop skips
  to the halt. Dropping the `Runtime` without `run` does the same from
  the halt. Ctrl-C ends the process without that for now (no signal
  handling yet).

## 5. The VS Code extension (`tools/okami-vscode`)

- **Projects page** (*okami: Show Projects*): a new-project form (name,
  folder, defaulting to the projects folder) and the projects found (open
  in this window, run, build, fetch okami, reveal, forget). One project
  per window ([projects.md](projects.md)). **Projects view** in the okami
  sidebar: the window's project and its okami; *okami: New Project…* also in **File → New File…**.
- **Inspection** as before: running engines connect and show their
  workstreams and graphs (a project's app connects under the project's
  name).

## 6. Open questions

1. **Live reconfiguration:** reload `engine.toml` while running (add or
   remove modules), or only on restart?
2. **Module dependencies and links in config:** should `engine.toml` wire
   mailboxes between modules (by path), or do modules find each other in
   code?
3. **Content:** ~~a content-server workstream reading `content/`~~
   First slice done (`okami-content`, owner 2026-11-30): importers compile
   `content/` into `target/content/` at build time (a block graph:
   defaults → TOML overrides → compile, culled by MD5 to what changed),
   and the `content` workstream loads on request. Open: hot reload
   (watch `content/`, rebuild, tell listeners).
4. **Shipping a project:** a release build bundling `content/`; okami from
   crates.io or git instead of a path.
5. ~~**The `okami` app**~~: removed with its patch editor (2026-12-05,
   owner); projects are the way to run okami.
