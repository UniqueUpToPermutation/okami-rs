# Workflow

## Environment

Windows 11, NVIDIA RTX 5080 (wgpu picks Vulkan), Rust stable (1.99 as of
2026-11), edition 2024, resolver 3. Both PowerShell and Git Bash are
available.

## Verifying a change

1. `cargo clippy --workspace --all-targets`: no warnings.
2. `cargo test --workspace`. This includes the golden-image tests. If a
   change is *meant* to alter the picture, read the `.actual.png` and
   `.diff.png` to confirm the change is what you intended, then accept
   with `cargo xtask golden accept <name>` and say so in your report. If it
   wasn't meant to, it's a regression: fix it.
3. For renderer changes, also launch the example for a few seconds and check
   stderr for wgpu validation errors or panics (PowerShell):

   ```powershell
   cargo build -p okami-examples
   $p = Start-Process target\debug\okami-examples.exe static_mesh -PassThru -RedirectStandardError "$env:TEMP\okami_err.txt"
   Start-Sleep 5; if (-not $p.HasExited) { Stop-Process -Id $p.Id }
   Get-Content "$env:TEMP\okami_err.txt"
   ```

   To test shader hot reload, edit a file in `examples/shaders/` while it
   runs. Expect an `ERROR … failed to compile` line, then `reloaded …` after
   restoring it.
4. You can't see the window. Say so, and ask the owner to check visuals
   (e.g. smooth motion).
5. **The graph views** (the workstream viewer, the material graph, the
   canvas under both) *can* be looked at: the `screenshot` example draws
   either webview view natively and saves a PNG, which you can read.

   ```sh
   okami-content-builder --inspect "scenes/main.gen.toml#cube.material" <content> <out> > inspection.json
   cargo run -p okami-webview --example screenshot -- material inspection.json shot.png [x,y …]
   cargo run -p okami-webview --example screenshot -- graph engine.json shot.png [workstream ids] [x,y …]
   cargo run -p okami-webview --example screenshot -- properties message.json shot.png [x,y …]
   ```

   `properties` takes one message for the Properties view, as the
   extension sends it (e.g. `{"type":"entity","source":"s","model":{…}}`,
   a model from `sceneModel.entityModel`), or a list of them (`assets`
   first, for asset fields), in a 420 × 520 window. Frames are paced at
   about 60 a second, so a popup opened by a click has faded in by the
   shot (unpaced, it came out half transparent).

   `x,y` (logical pixels, half a Retina PNG's) are clicked first, one
   every ten frames (expand a call, open a lane); `zoom=<factor>,<x>,<y>`
   first zooms a graph about that point. `engine.json` is an
   `EngineGraph` (`serde_json::to_string(&okami_vscode::graph(&engine.snapshot()))`;
   don't step an engine with an `Inspection` in it to get one: its
   reader waits for VS Code). For a change meant to look the same, shoot
   before (a `git worktree` of the base commit, same target dir) and
   after, and compare the bytes: GraphView's move onto the canvas was
   checked so.

## CI

`.github/workflows/ci.yml` (GitHub Actions; the repository is public, so
its runners cost nothing):

- **Jobs:** `Rust (ubuntu-latest)`, `Rust (windows-latest)` and
  `Rust (macos-latest)` (clippy with
  `-D warnings`, then the tests, always `--workspace`), `Web (compiles)`
  (`cargo check --workspace --lib --bins --example browser --target
  wasm32-unknown-unknown`, on Linux;
  [web](../design/web.md)) and `VS Code extension` (`npm test` in
  `tools/okami-vscode`).
- **Tests run under cargo-nextest** (`cargo nextest run --workspace
  --profile ci`, settings in `.config/nextest.toml`), then `cargo test
  --workspace --doc` (nextest skips doc tests). nextest runs every test in
  a process of its own: lavapipe segfaulted with a test file's GPU tests
  running side by side in one process (okami-preview's, 2026-12-25), and a
  segfault kills the whole process without naming the test. Each test
  alone, a crash fails one test by name. Locally `cargo test --workspace`
  stays the way (nextest optional: `cargo install cargo-nextest`).
  Tests that go by the clock are listed there to run alone (`threads-required`): a lock in the test
  program only holds back tests of the same process.
- **When:** pull requests into `main`, and by hand (`workflow_dispatch`:
  Actions ▸ CI ▸ Run workflow, on any branch). A newer push to a pull
  request cancels its older run. `main`'s ruleset requires the check
  `CI result` to pass, and the branch to be up to date with `main`, before
  a pull request merges, so what was tested is what lands; `main` itself
  takes no direct pushes. So an agent can't push to `main`: finished work goes on
  a branch, pushed, and into a pull request the owner merges.
- **The required check is `CI result`** alone: a last job that needs the
  others and fails unless each passed, one name to require however the
  matrix changes.
- **Rendering on the runners:** Linux and Windows runners have no GPU:
  Linux renders with Mesa's lavapipe (Vulkan on the CPU,
  `mesa-vulkan-drivers`), Windows with WARP (software Direct3D 12). macOS
  runners (Apple silicon VMs) render with Metal on the host's GPU through
  a paravirtual device (wgpu's own CI renders there too).
- **Golden images:** `OKAMI_CI` set makes the comparison looser
  (`CI_CHANNEL_TOLERANCE`, `CI_MAX_DIFFERENT_FRACTION` in both golden
  helpers): a software renderer's sampling and filtering differ from a
  GPU's. Locally the strict check stays. A failure uploads the
  `.actual.png` and `.diff.png` images as the run's artifact
  `golden-failures-<os>`.
  A mesh made in code whose levels are made there too needs the same vertices
  on every system: `f32::sin` may differ in its last bit, which is enough for
  other triangles. Use an `f64`'s, rounded (the `lod` example).
- **Linux packages:** `libasound2-dev` (cpal), `libudev-dev`,
  `pkg-config`.
- Debug info and incremental builds are off in CI (smaller, faster), and
  `Swatinem/rust-cache` keeps the compiled dependencies between runs (not
  okami's own crates). CI also runs on every push to `main` (each merge) to fill
  that cache: a pull request can use `main`'s caches, never another pull
  request's. A run whose tests fail saves it too, one that fails to compile doesn't (`Keep what's
  compiled`). Other features of a dependency are another build of it and of all that depends on it.

## Shell quirks

- Multi-line commit messages: write the message to a file in the scratchpad
  directory with the Write tool, then run `git commit -F <that file>`.
  PowerShell here-string piping into `-F -` does **not** work, and Bash
  heredocs trigger permission prompts even though `Bash(git:*)` is allowed.
- Run one command per tool call. Chaining with `&&` / `;`, `cd …` prefixes
  and heredocs can't be matched against simple allow rules, so they
  trigger permission prompts.
- Permission allow rules are per tool: `Bash(git:*)` doesn't cover the
  PowerShell tool.

## Cargo conventions

- Add a dependency: first add it to root `[workspace.dependencies]` by hand
  (Cargo has no command for that), then `cargo add -p <crate> <dep>`, which
  writes `dep.workspace = true`.
- Dev-only deps (winit, env_logger) go in `[dev-dependencies]`.
- `[profile.dev.package."*"] opt-level = 3` keeps dependencies fast in debug
  builds. Don't remove it.

## Git

### Branches

`main` is the owner's branch. Agents work on their own branches:

1. At the start of a task, check `git status` and `git branch --show-current`.
   - On `main` with a clean tree: `git switch -c <type>/<short-topic>`.
   - Already on a task branch the owner pointed you to: continue there.
   - Uncommitted changes you didn't make: stop and ask before touching them.
2. One branch per task. Branch names: `<type>/<short-topic>` in kebab-case.
   Types: `feat` (new capability), `fix` (bug), `refactor`, `docs`, `chore`
   (tooling, deps, config), `experiment` (throwaway exploration).
3. Commit only when asked (or when the owner has said to commit as you go).
4. When done, report the branch name and what's on it. **Don't** merge into
   `main`, rebase, force-push, push to a remote or delete branches unless
   the owner asks for that specific action.

### Other conventions
- `Cargo.lock` is committed (application workspace).
- `.claude/settings.json` (shared permissions) is committed; personal
  overrides go in `.claude/settings.local.json`.
