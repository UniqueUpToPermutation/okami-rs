# Okami: A Game Engine in Rust

okami is a game engine for 2D and 3D games, written in Rust. A game is a
project: its own Rust crates, plus content (scenes, materials, meshes,
textures) kept as files. okami comes with a VS Code extension for creating
projects, editing their scenes and content, and looking inside a running
engine (its workstreams and compute graph). It also supports MIDI input and
real-time audio: it began as a toolkit for live music with visuals.

## Installing okami and its VS Code extension

The extension is installed into a VS Code **profile** called `okami`, so it
appears only when you work on okami and its projects, not in every window.
(VS Code can't install an extension into a folder; a profile has its own
extensions, and VS Code remembers which profile each folder uses.)

### 1. What you need

- **Rust** (stable), from [rustup.rs](https://rustup.rs).
- **Node.js** 20 or newer, from [nodejs.org](https://nodejs.org) (to
  package the extension; it has no npm dependencies of its own).
- **VS Code** 1.90 or newer, with the `code` command on your `PATH`: in
  VS Code, run *Shell Command: Install 'code' command in PATH* from the
  Command Palette (on Windows, the installer does this).
- **git**.
- **Linux only:** the ALSA development files for audio and MIDI, e.g.
  `sudo apt install libasound2-dev pkg-config`.

### 2. Download okami

```sh
git clone https://github.com/UniqueUpToPermutation/enso-rs.git
cd enso-rs
cargo build
```

The first build takes a while (it compiles the audio and graphics
libraries); later ones are quick.

### 3. Install the WebAssembly tools (once)

The extension's graph view is Rust compiled to WebAssembly. Add the
target, and the `wasm-bindgen` tool at **exactly** the version in
`Cargo.lock` (they must match):

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

If the version in `Cargo.lock` has moved on, `cargo xtask webview`
(below) says so and prints the right command.

### 4. Create the `okami` profile (once)

Open the `enso-rs` folder in VS Code (`code .`), then:

1. Command Palette (Ctrl+Shift+P, or ⇧⌘P on macOS) → **Profiles: New
   Profile…**
2. **Name:** `okami` (lowercase: the install step looks for exactly this).
3. **Copy from:** *Default Profile*, so your other extensions
   (rust-analyzer and the like) come along. An empty profile would have
   none of them.
4. **Create**, then **Use for Current Window**. The window reloads in the
   `okami` profile, and VS Code remembers that profile for `enso-rs`.

### 5. Build and install the extension

In the `enso-rs` window: Command Palette → **Tasks: Run Task** → **okami:
install extension (okami profile)**. It builds the graph view, packages
the extension and installs it into the `okami` profile. Then run
**Developer: Reload Window** (or run **okami: install extension (okami
profile) and reload window**, which reloads for you once the install
succeeds).

The same from a terminal, in `enso-rs` (works in any shell):

```sh
cargo xtask webview
npm --prefix tools/okami-vscode run package
node tools/okami-vscode/scripts/install.js okami
```

### 6. Check that it works

- An **okami** icon appears in the activity bar, and `okami` in the status
  bar.
- Run a small demo engine: **Tasks: Run Task** → **okami: run remote
  demo** (or `cargo run -p okami-vscode --example demo`). Its compute graph
  opens in a tab within a few seconds.

### 7. Make your first project

Command Palette → **okami: New Project…** (or **okami: Show Projects** for
the projects page, or *File → New File… → okami Project*). The first
project takes a minute: it compiles okami's project tool. New projects go
in `~/source/repos/okami-projects` if `~/source/repos` exists, else
`~/okami-projects` (setting `okami.projectsFolder`).

A project opens as a folder of your current workspace, with okami next to
it. Run it with **Run** on the projects page, or `cargo run -p app` in the
project. A project never contains paths to your machine: it reaches okami
through `.okami`, a git-ignored link the extension makes on each machine.

### Updating

```sh
git pull
```

Then run the task **okami: install extension (okami profile) and reload
window**.

### Uninstalling

In a window using the `okami` profile: Extensions view → **okami** →
*Uninstall*. To remove the profile itself: Command Palette → **Profiles:
Delete Profile…**

### If something goes wrong

- **"Profile 'okami' not found"**: step 4 hasn't been done, or the profile
  has another name (it must be exactly `okami`).
- **"`code` isn't recognised"**: see step 1 (*Install 'code' command in
  PATH*), then open a new terminal.
- **The graph tab says the viewer isn't built**: run `cargo xtask webview`,
  then close and reopen the tab.
- **"can't listen on 127.0.0.1:7878"**: another VS Code window already
  has the extension listening. Close it, or change the setting
  `okami.port` and start okami with `OKAMI_VSCODE=127.0.0.1:<port>`.
- **The extension isn't in a new window**: that window uses another
  profile. Switch it with *Profiles: Switch Profile*, or open projects
  from the `enso-rs` window, which adds them to its workspace.

More detail: [tools/okami-vscode/README.md](tools/okami-vscode/README.md).

## Running the examples

```sh
cargo run -p okami-visual --example [NAME]   # e.g. mesh_pass, sky_pass
cargo run -p okami-examples -- [NAME]        # an engine project in a window, e.g. static_mesh, notes
```

`AGENTS.md` lists the other commands, and `docs/` has the design.
