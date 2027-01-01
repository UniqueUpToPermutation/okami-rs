# okami-engine

Implements [design/engine.md](../design/engine.md): projects, modules, the
runtime and its threads, the project template.

## Files

- `files.rs`: `Files` (a folder on disk, or one in a `Bundle`: `read`,
  `folder`) and `Bundle` (a project's files in one, for the browser:
  design/web.md, step 4). A module reads the project's files through
  `Project::files()`, never `std::fs` with `root()`, or it won't run in a page.
- `project.rs`: `Project` (`load(root)`, `vscode_address()` (`OKAMI_VSCODE`, else `[vscode] address`; shared by the runtime and the content builder; `None` always after `without_vscode()`, which the scene editor's helper uses: it talks to VS Code on its pipes), `find(start)` walks up to
  `okami.toml`, `in_memory` for tests), `EngineConfig::parse` (checks
  `engine.toml`; `deny_unknown_fields` on okami's own sections), `Settings`
  (a module's table minus `kind`; `parse::<T>()` via serde), or `config/<kind>.toml` if there is one
  (`render`'s and `audio`'s always: left in `engine.toml`, an error saying where they go), with
  its **profiles** ([design/profiles.md](../design/profiles.md)): `config/profiles/<kind>/*.toml`,
  `Settings::profile(name)` whole, `parse_profiles`; the one `[profiles]` names is already over them.
  Change one with `table_mut`: a `Settings::new` of its table has no profiles. `bundle_config` packs them all.
- `config.rs`: where those files are (`config_file`, `profile_file`, `config_of`), `overlay`, `ConfigFiles` (a kind's
  files as written, to read again as they're edited: the scene editor's helper), and `ConfigInfo`, what a module says is
  in its file (`Registry::configure`; `infer_properties` describes a struct), for VS Code.
- `module.rs`: `Module`, `Configure` (derefs to `Context`;
  `add_workstream`, `add_startup`, `add_shutdown`, `schedule(label, id,
  schedule)` for a workstream a module added to the engine itself, as
  the scene editor's `editor` module does with okami-preview's), `Context` (`name`,
  `project`, `content_dir`, `clock`, `engine()` lock guard,
  `shared_engine()`), `Schedule`, `Registry`.
- `input.rs`: the player's input by tag (`POINTER_INPUT`, `KEY_INPUT`,
  `TEXT_INPUT`, `WINDOW_INPUT`, `ALL_INPUT`): provided by okami-ui's
  window, or by the scene editor's viewport while it plays a scene.
  `WINDOW_EVENTS` is the same as an output, for that workstream's own blocks. The other
  way, `CURSOR_CAPTURE`: the game asking for the cursor (design/first-person.md).
- `controllers.rs`: `Controllers`, the game's blocks that make its signals of the input
  (each a `Controller`: `type Controls`, the component its signals reach;
  `Registry::controller(label, make)`, `Context::controllers()`; design/multiplayer.md
  §4). Whatever provides `WINDOW_EVENTS` calls `Controllers::register` beside it: okami-ui's
  `Ui`, the editor's Begin, `Headless`. `okami_core::KeysHeld` helps one know what's held.
- `window.rs`: the window between modules: `NativeWindow`
  (raw-window-handle traits + `size()`), `WindowPort =
  Option<Arc<dyn NativeWindow>>` and the `WINDOW` tag. okami-ui's `winit`
  startup block provides it, okami-visual's `render` startup block
  requests it. Re-exports `raw_window_handle`.
- `runtime.rs` (design: engine.md §3 "Startup and shutdown"):
  - `Runtime::start`: create → configure (collecting each module's
    startup/shutdown blocks; a failed module's are dropped) → `start` →
    build the `startup` and `shutdown` workstreams (`PhaseRoot`: one
    child per block via `Registrar::child_boxed`, keyed and labelled by
    the module's name, `#n` for a module's extra blocks), add them to the
    engine (so their mail links by tag; VS Code shows them) and take the
    runners back → `check_tags` / log `unresolved_tags`. Nothing steps.
  - `startup()` (also `Host::startup`): steps the startup workstream once
    on the calling thread; `Workstream::failures()` (from `Io::fail` or
    panics) become `ModuleFailure`s, the module being the first label of
    the block's path. Then spawns the scheduled threads. Returns `false`
    (and won't run) if anything failed, now or before. Idempotent.
  - `run() -> Vec<ModuleFailure>`: with no failures, the host loop (which
    must call `host.startup()`) or startup + the sleep loop; then
    `shut_down()`. `main` exits with failure if the list isn't empty.
  - `shut_down()` (also `Host::shut_down`, `Drop`): halt + join threads,
    step the shutdown workstream, `stop` modules in reverse. Once.
  - `Stage`: `Ready` → `Running` | `Failed` → `Down`.
- **ECS:** `Configure::add_paced_with_ecs(label, work, rate)` is
  `add_paced` with `okami_ecs::phased` (database load and store) and returns the
  `Ecs`; any other workstream gets one with `okami_ecs::phased` itself
  (docs/design/ecs.md §6: asked for in code).
- `pace.rs`: `Every` (a Begin block: sleeps until the next tick, `rate`
  a second, skipping ahead when far behind; outputs a `Tick { index,
  period, time }` tagged `TICK`; keeps its beat across rebuilds).
  `Configure::add_paced(label, work, rate)` builds `Phased(Every, work,
  Repeat)` on `Schedule::Thread`; reach `parallel` with
  `engine().parallel::<P>(id)`. Blocks wanting the tick request it:
  `#[input(requests = TICK)] tick: In<Tick>`.
- **Parallel pool:** rayon's global pool; workstreams use it on their
  own (okami-block). `startup()` sizes it with
  `okami_block::configure_parallel_pool`: `[engine] workers`
  (`EngineConfig::workers`; 0 is a config error), else
  `default_parallel_threads(engine.heavy_threads())`: the threads the
  machine runs at once (`available_parallelism`) less one per workstream
  that declared a compute-heavy thread of its own
  (`Engine::set_heavy_thread`; the audio engine does), at least 1 (owner,
  2026-12-02). If the pool already runs (another engine in the process,
  tests): a warning when `workers` was set, else a debug line; never a
  failure. The
  startup log line says how many threads it has.
- **Without threads** (`[engine] threads = false`, and always in the browser:
  [web](../design/web.md) step 2): workstreams on `Schedule::Turn(Stage)` (the
  sim, content, the renderer) are stepped by `Runtime::round`, once each in
  stage order (`Simulate`, `Load`, `Draw`); `Host::round` from the window's
  redraws, or `run`'s own loop, 60 a second. One whose `STEP_AGAIN` output is `true`
  (a sim with several ticks due) steps again first, 8 times a round at most. Nothing may wait in a round
  (`Workstream::take_turns`). `Schedule::Thread` keeps its thread natively, and
  fails startup in the browser. `Runtime::round_failures`: blocks switched off.
- **Threads** (okami-block's `WorkstreamThread`): step back to back until
  halted or no block of the workstream asks any more
  (`Workstream::should_loop`: any `SHOULD_LOOP` output `true`).
  `Runtime::finished()` = there were threads and all have ended; `run`
  and `Host::is_stopped` treat it as a stop (blocks.md decision 29).
  `shut_down` halts them all before joining any, so a Begin waiting for
  mail (or `Every`'s sleep, which uses `Io::sleep`), or a block in
  `Io::blocking`, wakes at once.
- **VS Code** (`[vscode] address`): okami-vscode's `Inspection`, its
  `vscode-writer` and `vscode-reader` workstreams added to the shared engine and
  run from `Runtime::start` (so a project that fails to start still shows
  up) until the runtime is dropped. Not in `workers`: they never finish,
  so they don't count for `finished()`. `update` mails a snapshot when
  `Engine::revision()` moved.
- **Host loop:** `Module::host_loop()` (asked once after `start`) may
  return a `HostLoop`; `Runtime::run` then runs it instead of its sleep
  loop, handing it a `Host` (`startup`, `update`, `update_period`,
  `is_stopped`, `stop`, `shut_down`). It must call `startup()` once it's
  ready, and return if that says `false`. One per runtime: a second module
  asking is a failure. okami-ui's `winit` module uses it (winit's event
  loop must own the main thread on some platforms). `Host` owns the
  `Runtime`, because a browser's loop outlives the call that starts it: there
  `Runtime::spawn` hands the `Host` to `HostLoop::spawn` and returns
  (design/web.md, step 3).
- `modules/audio.rs`: `AudioModule` (`device`, `buses`):
  `BlockAudioEngine::in_engine` with the shared engine; opens the device
  in `configure` (for its sample rate) and plays in `start`. No device →
  silent, not a failure. It makes the project's buses ([design/audio.md](../design/audio.md)) and adds
  the `audio scene` workstream (`Stage::Draw`), whose world the sim keeps up to date. The scene editor's helper keeps the module
  too, so Play is heard.
- `template.rs` + `template/`: `create_project(dir, name, repository)`
  ([design/projects.md](../design/projects.md)). `{{name}}` substituted;
  `*.toml.in` → `*.toml`; then git: `init --initial-branch=main`, `-c
  protocol.file.allow=always submodule add <repository> .okami` (git
  refuses local-folder submodules without it), `config
  submodule.recurse true`, `config push.recurseSubmodules on-demand`;
  copies the submodule's `Cargo.lock` (no paths in it); `add --all` (no
  commit). A failure is `CreateError::Git { command, message }`.
  **No file in a project names a path on the machine** (owner's rule;
  `tests/template.rs` scans every generated file except `.gitmodules`,
  `.okami` and `.git` for the okami and home folders; the test's
  repository is this checkout, so it runs offline). `project_okami(dir)`
  (its `.okami`, if okami's source is there), `okami_commit(dir)` (`git
  rev-parse --short HEAD` in it). `OKAMI_REPOSITORY` is GitHub's okami.
  Where okami is, for the tools, comes from `find_okami_source()` at run
  time: `OKAMI_SOURCE`, else above the running program, else above the
  current folder. Never `env!("CARGO_MANIFEST_DIR")`: that would bake
  this machine's path into the tool and from there into projects.
- **`exclude = [".okami"]` in the project's workspace is required.** Cargo
  makes path dependencies *inside* a workspace's folder members of that
  workspace, so without it okami's crates are adopted by the project and
  fail to inherit `license.workspace` etc. With it, Cargo walks up from
  `.okami/crates/okami-engine` to `.okami/Cargo.toml` (okami's root, in
  the submodule). Tried and rejected: a git dependency patched to the local
  checkout in `.cargo/config.toml` (Cargo still fetches the git source,
  even `--offline` fails).
- `bin/okami-project.rs`: `new <folder> [--name] [--repository]`,
  `check <folder>` (also reports okami: its commit, "not checked out
  (git submodule update --init)" or "no submodule"). The extension runs
  `cargo run -q -p okami-engine --bin okami-project -- new ...` from an
  okami source folder.
- `lib.rs`: `main(registry)`: a project app's main. Project = first arg,
  else `OKAMI_PROJECT`, else found from the current directory; then
  `run_project(start, registry)` (for programs that know their project:
  okami-examples). In the browser: `okami.bundle`, downloaded (`web.rs`),
  `?scene=` for `OKAMI_SCENE`.
- **`OKAMI_SCENE`** (`SCENE_VAR`, 2026-12-11): `run_project` starts this
  scene instead of `[modules.sim] scene` (`Project::with_scene`: a content
  path, or a `.scene.toml` inside `content/` by any path; set on every
  `sim` module; an error, not a panic, for anything else). The template's
  `.vscode/launch.json` passes `${file}`: *okami: debug current scene*
  (CodeLLDB, recommended in its `extensions.json`), *okami: run current
  scene* (VS Code's `node-terminal` launcher, no debugger, no extension),
  *okami: debug project*; `tasks.json` has *okami: run current scene* too. Its
  `tasks.json` also builds and installs the VS Code extension from the
  project's `.okami` (*okami: install extension*, into the default
  profile; *… and reload window*: the reload a `${command:…}` variable
  resolved after the install succeeded), as okami's own `.vscode` does.

## Rules and gotchas

- **Module trait isn't `Send`:** modules live on the host thread (audio
  keeps a cpal stream, which isn't `Send` everywhere).
- **Get handles in `configure`:** after it, scheduled runners move to
  their threads and `engine.root::<R>(id)` returns `Taken`. Later, use
  IDs (`listen_id`, `set_id`), e.g. from a snapshot.
- **`Context::name()` returns `&'a str`** (borrowed from the config, not
  from `cx`) so `cx.add_workstream(cx.name(), ...)` compiles.
- **Don't hold an engine guard across a `match` on its result** (the
  guard lives for the whole match); bind the result first. Bit
  `BlockAudioEngine::apply_wiring`.
- **`BlockAudioEngine`** now holds `Arc<Mutex<Engine>>` (`new` makes its
  own; `in_engine(config, engine, label)` joins a shared one). It locks
  only on control threads. This puts `okami_block::Engine` in okami-audio's
  public API (decision 2026-11-28).
- A module whose `configure` fails may leave workstreams in the engine
  (there's no remove yet); they're never stepped.
- **Any failure means no run** (owner, 2026-12-01): `failed()` non-empty
  → `startup()` refuses, `run()` goes straight to `shut_down()`. Tests
  that expect threads call `runtime.startup()` first.
- The template has no example module of its own any more (pulse was
  removed when the sim became a standard module). `tests/template.rs`
  creates a project and runs its `sim` (okami-sim is a dev-dependency; a
  dev-dependency may point back at a crate that depends on this one). The
  template's manifests and `app` aren't compiled by tests: check a
  generated project builds standalone after changing them (below).

## Testing

- `cargo test -p okami-engine`: config parsing, runtime (threads start at
  startup and tick at their rate, ticks in order, shutdown joins, any
  failure skips the main loop, audio joins the shared engine with
  `device = "none"`, startup/shutdown blocks link by tag across modules
  in any list order and mail a running workstream, a failing startup
  block fails its module and shutdown still runs), template (creates,
  loads, finds from a subfolder, runs `sim` and reads its frame deltas by ID).
- A generated project builds on its own (not automated; slow):

  ```sh
  cargo run -p okami-engine --bin okami-project -- new <scratch>/show --name Show
  cd <scratch>/show && CARGO_TARGET_DIR=<okami>/target cargo build --offline -p app
  ```

  Sharing okami's target dir reuses its compiled dependencies (~45 s).
