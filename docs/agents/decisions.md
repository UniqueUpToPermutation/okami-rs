# Decision log

Append new entries at the bottom: date, decision, why.

**2026-11-07: Cargo workspace, one crate per layer.** Shared lockfile and
versions, enforced dependency direction, per-layer examples and tests.

**2026-11-07: Pin wgpu 30 + winit 0.30.** Exactly what egui-wgpu 0.37
needs, so the GUI can share the renderer's device without version conflicts.

**2026-11-07: Renderer = shared state + collection of subrenderers.** Each
subrenderer owns one kind of drawable and defines its shader contract as a
WGSL prelude; users write only `vs_main`/`fs_main`. Lets users customise
shaders freely while the data layout stays fixed.

**2026-11-07: Shader errors are returned, never panic; shaders update in
place.** A typo during a live set must not crash the show.
`update_mesh_shader` keeps the `ShaderId`, so materials switch over automatically.

**2026-11-07: winit stays out of okami-visual.** The app owns windows and the
frame loop (egui needs the events, multiple windows share one renderer,
offscreen rendering stays possible).

**2026-11-07: Users never touch subrenderers; they hand over a
`RenderWorld`.** (Owner's request.) Replaced the earlier design where users
got subrenderers via `renderer.get_mut::<T>()` and queued draws on them.

**2026-11-07: Render between two simulation ticks:
`render(target, prev, curr, alpha)`.** (Owner's request.) The simulation runs
at a fixed tick; rendering interpolates. Consequences:
- Resources are plain `Copy` IDs instead of `Arc` handles, so `RenderWorld`
  is pure, `Send` data that the sim thread can build.
- Instances need a stable `key` to interpolate.
- `Transform` is stored as translation/rotation/scale (lerp/slerp), not as a matrix.
- Camera, time, clear colour and material params live in `RenderWorld`.
- Rendering lags the simulation by up to one tick, so run the sim fast (120-240 Hz).

**2026-11-07: Agents work on branches, never on `master`.** (Owner's
request.) Each task gets a `<type>/<short-topic>` branch; the owner reviews
and merges.

**2026-11-07: Every example is a headless golden-image test.** (Owner's
request.) Examples are built as tests with `[[example]] test = true`, so
the scene code isn't duplicated. Goldens live next to the examples, and
`cargo xtask golden` reviews and accepts them. Tolerance: >3/255 per channel
on >0.1% of pixels fails. Rendering at `alpha = 0.5` also exercises
interpolation.

**2026-11-07: Sky subrenderer: fullscreen triangle, drawn first.** (Owner's
request.) The prelude provides the vertex stage, and users write `fs_main`
using `sky_view_dir()`, which needed `inv_view_proj` in the globals. It's
drawn first with depth `Always` and no depth write. Drawing it last
(depth = 1.0, `LessEqual`) would avoid overdraw but paint over blended
meshes. The sky persists across `clear()` like the camera.
`ShaderId` was renamed `MeshShaderId` next to `SkyShaderId` so mixing them
up is a type error.

**2026-11-07: Skinned mesh subrenderer; the renderer owns skeletons and
interpolates local joint poses.** (Owner asked for a skinned mesh
renderer; pose ownership was the agent's call.) `RenderWorld` carries
*local* joint transforms per draw, packed in one `poses` buffer. The renderer
lerps/slerps them per joint, walks the hierarchy, and applies inverse binds
derived from the rest pose. Interpolating final matrices instead would
shear and shrink the mesh. Joint matrices for all instances go in one
storage buffer (group 2) indexed by a per-instance `joint_offset`.

**2026-11-07: Materials, `ShaderDesc`, `BlendMode` and instance batching
are shared at crate level.** Static and skinned meshes use the same
group-1 material layout, so one `MaterialStore` serves both;
`MaterialShader::{Mesh, Skinned}` records which subrenderer a material
belongs to. These types moved from `static_mesh::` to the crate root, a
breaking path change for users. Existing goldens were verified unchanged.

**2026-11-07: `Renderer` is a trait; `WgpuRenderer` implements it.**
(Owner's choice.) The interface and its docs live in `lib.rs`; the
implementation lives in `renderer.rs`. `render` takes an associated
`Target<'a>` type so the trait doesn't name wgpu types there. ID
constructors (`XxxId::next()`) became public so other implementations can
mint IDs. A GPU-free fake (`tests/renderer_trait.rs`) proves scene code
can be written against `impl Renderer` and tested without a GPU. Next
step when `okami-core` exists: move the trait, `RenderWorld`, IDs and
descriptors there (needs an own texture-format enum first).

**2026-11-07: Named, typed shader parameters via naga reflection.**
(Owner asked to implement the proposal.) Shaders declare `struct Material`
and `struct Instance`; their layouts are reflected at compile time, and
values are set by name (`Param<T>`) per tick and interpolated. This replaced
the anonymous `[Vec4; 4]` material knobs and `MeshDraw::params: Vec4`.
Instance data for different shaders has different strides, so it goes in
one storage buffer per frame, *segmented per shader* (aligned offsets, a
bind group per segment, `param_slot` per instance). Values are **per
tick** (owner didn't choose; matches `RenderWorld` and interpolation). A
persistent layer, e.g. for MIDI controller state, can live above the
renderer. Unset fields fall back to defaults.

**2026-11-07: The sky uses materials; its vertex stage is fixed and outputs
the view direction.** (Owner's request.) `MaterialShader::Sky`;
`world.sky: Option<MaterialId>`; sky shaders get `struct Material` knobs
and texture slots (panoramas). The prelude's `sky_vs_main` outputs an
*unnormalised* `view_dir` per vertex (exact under interpolation; normalise
in the fragment shader), replacing the per-pixel `sky_view_dir()`. This
replaced `Sky`/`SkyParams`/`with_params`. The sky and tentacles goldens were
unchanged within tolerance.

**2026-11-07: Skip the colour clear when the sky covers the screen.**
(Owner's request.) Uses `LoadOp::DontCare`, which wgpu documents as the
fastest load op when every pixel is overwritten. It's sound only because the
sky draws first with REPLACE over a fullscreen triangle. A sky shader whose
source mentions `discard` falls back to `Clear`, so pixels are never left
undefined. Keep this invariant if the sky's draw order or blending changes.

**2026-11-07: MSDF text subrenderer.** (Owner's choice among egui /
glyphon / MSDF.) Text is scene geometry: one instanced quad per glyph,
shaded from an MSDF atlas, so it stays sharp at any size and angle, and
outlines and glows are shader maths. It uses materials and named
parameters like everything else. The atlas is built at runtime with `fdsm`
(pure Rust) from `ttf-parser` outlines, through our own outline adapter
instead of the `fdsm-ttf-parser` crate. Simple layout (lines and
alignment, no kerning or shaping). egui will handle control-UI text, and
glyphon remains an option for tiny overlay text. The example font is
**Noto Sans** (OFL): Inter was tried first, but its overlapping contours
break fdsm's output.

**2026-11-07: Sprite subrenderer with three orientation modes.** (Owner
asked for sprites that double as billboards, facing the camera fully or
only around the vertical axis.) The modes are `Billboard::{Fixed, Camera,
Upright}`; `Fixed` covers plain sprites. The billboard maths runs in the
vertex shader (`sprite_corner()`), which needed the **view matrix in the
globals**: existing goldens were unchanged. `Camera` is screen-aligned
(uses the camera's right/up vectors). `uv_rect` is not interpolated, so
sprite-sheet frames cut cleanly.

**2026-11-08: Audio direction: okami hosts plugins (VST3 first) behind a
MIDI routing graph.** (Owner's answers from the audio brainstorm.) Sound
comes from VSTs (Massive / Massive X ship VST3, not CLAP). A sequencer
with several MIDI output channels feeds both instruments and visuals.
Patches must be rewireable mid-performance, and some visuals will take
audio input. Owner chose to build okami-core + okami-io first.

**2026-11-08: okami-core and okami-io created; MIDI events are stamped on
arrival with one shared `Clock`.** `Timestamp` is u64 nanoseconds (not
`Instant`), so it's plain, testable data. midir's timestamps have a per-port
origin, so they're ignored. `MidiSink` abstracts the destination (mpsc for
the sim, rtrb for audio). `MidiInputs` reconnects hot-plugged devices and
keeps `PortId`s stable by device name. The `notes` example plays from live
MIDI via dev-dependencies, while its golden test keeps the scripted melody
(image unchanged). The owner's branch is now `main` (renamed from `master`).

**2026-11-08: okami-audio: engine/processor split, persistent nodes,
swappable compiled schedules.** The control side compiles a `Patch` into a
`Schedule` with every buffer preallocated and sends it through rtrb. The
audio side swaps it between buffers and sends the old one back to be
freed. Nodes live in a slot table and survive rewiring, so plugin state
won't be lost. MIDI arrives through a lock-free `ArrayQueue` (multi-producer,
so every input feeds it directly) and is placed sample-accurately, one
buffer late (jitter-free rather than quantised to buffers). Panicking nodes
are switched off, and output is clipped and NaN-guarded. `assert_no_alloc`
enforces the no-allocation rule in tests. Stereo planar buses only for now.
midir moved to 0.11 because midir 0.10 and cpal 0.18 linked different
versions of the ALSA library (Cargo allows one `links` per native
library, even for other platforms' dependencies). **The project must stay
platform-agnostic** (owner's requirement).

**2026-11-08: Patch editor with egui-snarl, vendored for egui 0.37; app
on eframe.** (Owner asked for a node-graph companion with
egui-graph-edit. That crate is on egui 0.35, so the owner chose
egui-snarl, on egui 0.36.) egui-snarl and its dependency egui-scale are
vendored in `third_party/` with egui bumped to 0.37; both compiled
unchanged. The app uses eframe 0.37: it shares wgpu 30/winit 0.30 with the
renderer and saves the window/surface boilerplate. Rendering visuals into
the same window later goes through eframe's wgpu render state. Knobs are
`SharedParam` atomics read by nodes and smoothed there: the first step
towards a general parameter system. New audio nodes: Gain, LowPass (TPT
SVF), Delay, Transpose (MIDI).

**2026-11-22: The audio engine's interface mirrors the renderer's; blocks
are private.** (Owner asked for "a clear interface in a similar way to the
visual engine", with blocks underneath.) An `AudioEngine` trait,
implemented by `BlockAudioEngine`, with nodes as resources (`NodeId`s,
never reused), checked named `Param<T>` handles, and a plain-data
`AudioWorld` submitted per tick. Owner's choices:
**declarative** (the world is the whole wiring each tick and the engine
diffs; consistent with `RenderWorld` and the ECS's staged changes), a
**free graph** (any output into any same-signal input; the editor needs
it), and **sequencing on the audio thread** (a future sequencer is a node,
for minimal latency; live MIDI goes through `MidiSender`, not ticks).
Parameters persist between worlds rather than resetting, so a tick that
forgets one doesn't make the sound jump. A world that can't be built keeps
the previous wiring playing and returns its error until the world changes.
okami-ui now depends only on the trait.

**2026-11-28: VS Code inspection: okami connects, the extension listens;
the graph viewer is Rust compiled to WebAssembly.** (Owner asked for okami
to "connect via a socket to a remote host in vscode" that displays all
workstreams and the compute graph, then chose the WASM viewer so code is
shared.) Agent's choices, pending owner review:
- **Direction:** the extension listens on loopback (`127.0.0.1:7878`), okami
  connects and retries, so start order doesn't matter and several okami
  processes can attach. `OKAMI_REMOTE=host:port|off`.
- **Protocol:** newline-delimited JSON over TCP, unknown types/fields
  ignored, `PROTOCOL_VERSION` for breaking changes; IDs as strings (64-bit
  keys would round in JavaScript). Its types live in their own serde-only
  crate (`okami-protocol`) so native and WebAssembly share them.
- **Structure only, for now:** `Engine::snapshot()` (plain data, from the
  control side) plus `Engine::revision()`, so the app sends only on
  change and never touches the stepping threads. Live values (knobs,
  meters, step counts, crashed blocks) would need the runner's
  cooperation: a later step.
- **`okami_audio::EngineSnapshot`** is re-exported (plain data) and
  `BlockAudioEngine::snapshot` is inherent, not on the `AudioEngine` trait:
  a small, deliberate window onto the private blocks, for inspection only.
- **Viewer:** `okami_ui::GraphView` (egui), in the webview via eframe web
  with the glow (WebGL2) renderer; the extension itself is plain JS (no
  build step) because VS Code only runs JavaScript.

**2026-11-28: The engine is modules configuring one shared block engine;
a project is a Cargo workspace.** (Owner's brief and choices in
[design/engine.md](../design/engine.md): modules configure workstreams at
startup, one thread per workstream for now, a thread pool later; project
= `config/`, `content/`, `crates/`; Cargo workspace; projects folder plus
recents; extension and crate renamed `okami-vscode`.) Agent's choices,
pending owner review:
- **`okami-engine` is the module host**, not the ECS (the name was
  reserved for "bevy_ecs world + systems" before decision 17; our ECS will
  be its own crate or module).
- **One `Arc<Mutex<Engine>>`**, locked only on control threads.
  `BlockAudioEngine::in_engine` joins it, which puts `okami_block::Engine`
  in okami-audio's public API: the price of modules sharing an engine.
- **Order from `engine.modules`**, settings from `[modules.<name>]`
  (named instances, `kind` defaults to the name), typos are errors.
- **Failed modules are left out, not fatal.**
- **The template lives in Rust** and the extension calls `okami-project
  new`, so the project format has one definition; the example module is
  compiled by okami's tests. okami is linked by path; okami's `Cargo.lock` is
  copied in.
- **No `visual` module yet**: rendering isn't on blocks. Not faked.

**2026-11-28: Projects open in the current workspace; the extension
installs into an `okami` profile.** (Owner asked for projects to open in
the current workspace rather than a new window, and for the extension's
installation to be local to the okami repository.) VS Code can't install
per folder, so a profile associated with the folder is the mechanism;
created by the owner (copying Default, to keep other extensions), then
`code --profile okami --install-extension`. Projects are appended as
workspace folders so the first folder, and the extension host, stay put.

**2026-11-29: No hardcoded paths: projects reach okami through a
git-ignored `.okami` link.** (Owner: "make sure there is never a hardcoded
path anywhere".) Projects had okami's absolute path in `Cargo.toml` and
the tool had it compiled in (`env!("CARGO_MANIFEST_DIR")`). Cargo can't
read dependency paths from variables, so a machine-local link carries
the location instead; `exclude = [".okami"]` keeps Cargo from adopting
okami's crates into the project's workspace. Rejected: a git dependency
patched locally (Cargo fetches the git source regardless, so offline
builds fail and the repo must be reachable). `env!("CARGO_MANIFEST_DIR")`
stays only in build-time tools that use it in place and never write it
anywhere (xtask, golden-image tests, okami-visual examples): it's Cargo
telling the code where the crate is in this checkout.

**2026-11-29: A `winit` module in okami-ui, on the `ui` workstream; input
in okami's own types.** (Owner: a winit module running on the ui
workstream, forwarding mouse and keyboard events, a default module; not
winit's types for the events; the winit code in okami-ui, okami-core never
depending on it.)
- **Input types in `okami_core::input`** (`Key` named like W3C
  `KeyboardEvent.code`, by position; `MouseButton`, `ScrollDelta`,
  `Modifiers`, window events), translated at the edge like MIDI. All but
  `TextEvent` are `Copy`, so real-time workstreams may take them.
- **The host thread runs winit's event loop**, through a generic
  `Module::host_loop` hook (`HostLoop`, `Host`) in okami-engine: macOS,
  iOS and the web require the main thread, and the runtime mustn't
  depend on winit. At most one module may take the loop.
- **The `ui` workstream steps right after input arrives** (and at least
  `rate` times a second), so the ui adds no tick of latency.
- **Other modules find the outboxes by the root's type** (`find`), in
  their `configure`; so `winit` is listed first.
- **"Default" = in the template**, registered by the app with
  `okami_ui::register`: `Registry::builtin()` (okami-engine) can't name it
  without a dependency cycle (okami-ui → okami-engine). okami-ui's `winit`
  feature keeps it out of the WebAssembly build.
- **`exit_on_close` (default true)**; synthetic key presses on focus are
  dropped, synthetic releases kept (no stuck notes). An event loop that
  can't be made (no display, off the main thread: winit panics there,
  caught) fails the module, not the show.

**2026-11-30: Type structure in the graph view through `Describe`.**
(Owner: an expandable drop-down showing an event's fields; the
structure, not live values, for now.) Rust has no runtime reflection, so
a trait records it: `Describe` in `okami_core::describe` (plain data, no
dependencies, so okami-core describes its own types by hand), derived
elsewhere with `#[derive(Describe)]`. The `Ports` derive captures it per
port by autoref specialization, so no port type has to implement it.
Rejected: `bevy_reflect`/`facet`/`serde_reflection` (a dependency in
okami-core, more machinery than needed).

**2026-11-30: okami-content: importers, a build graph, and a content
workstream.** (Owner's design: an importer per content type with an
offline block (png → ktx) and an online block (ktx → a message out of a
mailbox); `okami-content-builder` builds a block graph of the content
folder; TOML files are configuration (`name.png.toml` for a file, a
folder file per kind like `textures.toml`), chained defaults → folder →
deeper folder → file → compile, each overriding only what it sets; cull
with MD5 checksums kept in the output folder; content runs in its own
workstream.)
- **Culling keeps upstream TOML blocks** of every dirty compile block:
  they supply its parameters even when unchanged (cheap: no compiling).
- **KTX2 through the `ktx2` crate** (owner asked for an existing
  implementation): it parses/validates and serialises the header, level
  index and data format descriptor; it has no whole-file writer, so
  okami lays the file out (~30 lines). Rejected: `libktx-rs` (C library
  and CMake), `ktx2-rw` (Basis Universal, C++).
- **One crate** (library + `src/bin/okami-content-builder.rs`), like
  `okami-project`. Output in `<project>/target/content/` (already
  git-ignored). Outputs keep the source extension (`a.png.ktx2`).
- **Errors flow as values** (`Result` on the ports) so a broken TOML
  file fails exactly the files it configures, by name; failed files
  have no manifest entry and are retried.
- **The `content` module builds at startup** (`build = true`), so
  running a project is enough; the builder is for doing it by hand or in
  a pipeline.

**2026-11-30: Fonts are built by okami-content, not the renderer.**
(Owner: move the font builder from okami-visual to okami-content.) The MSDF
atlas builder (ttf-parser + fdsm) became okami-content's font importer;
the atlas is plain data, `okami_core::FontAtlas`, so okami-content makes it
and okami-visual draws it without depending on each other (okami-visual's
only okami dependency is okami-core). `Renderer::create_font` takes a
prebuilt atlas. Compiled fonts are one KTX2 file: the atlas as a linear
texture, the glyph metrics in its key/value data. The builder moved
unchanged; the `text` example's golden image matched without
re-accepting.

**2026-11-30: The content builder shows its graph in VS Code.** (Owner:
connect through the same interface as the engine.) The build graph runs
in a block `Engine` and is published with the same `RemoteClient` and
protocol, as session `<project> · content`; the address comes from the
same place as the app's (`Project::vscode_address`, shared). A
short-lived program needed `RemoteClient::flush` (wait until sent, at
once if no host). What's shown is the graph that ran (culled to what
changed), not the whole folder: building the rest would compile it.

**2026-11-30: VS Code's icons in the graph view.** (Owner asked for
VS Code-like icons.) Codicons, the font VS Code draws its icons with, is
vendored (`third_party/codicons`, CC BY 4.0, 150 KB) and installed as a
fallback font, so the graph view uses the same icons as the sidebar's
tree. Session titles show the app name only; the process ID moved to
the tooltip (owner: too busy).

**2026-11-30: dockable panes in the graph view.** (Owner asked.) The
webview's tree, graph and details are `egui_dock` tabs instead of fixed
side panels. `egui_dock` over `egui_tiles`: IDE-style tabs with a small
`TabViewer` API, and both already target egui 0.37 so either could be a
plain dependency. Docking stays inside one window (no native tear-off).

**2026-11-30: content browser in VS Code.** (Owner asked: tiles with
previews and a docked property inspector for the content TOML files.)
Same wasm module as the graph view, a second app. The extension owns the
files (webviews can't read them); the importers' settings schema comes
from `okami-content-builder --describe` so Rust stays the one source of
truth (a project's own importers can join later). Own `PropertyInspector`
rather than a crate: existing egui inspectors reflect Rust types the app
links, and these live in okami-content, which doesn't build for wasm.
Edits are saved automatically after a 0.4 s pause, with `toml_edit` so
hand-written comments survive; building stays a separate step (the
Build button).

**2026-11-30: content folders in the Projects view.** (Owner asked.) A
project's content folders are its children in the tree: its own
`content/` and any folder named `content` inside a crate. Clicking one
opens its content browser (the separate "Show Content Browser" command
is gone); Build moved from the project to each content folder. A crate's
content builds into `target/<same path>` (`crates/app/content` →
`target/crates/app/content`): a rule that needs no configuration and
can't collide. Nothing loads crate content at run time yet.

**2026-11-30: content browser file operations.** (Owner asked: undo/redo,
delete to the recycle bin, rename, drag and drop to copy in.) The history
lives in the view (it knows what each change was); file work is done by
the extension. Delete uses VS Code's `useTrash`, and since nothing can
restore from the OS trash, a copy goes into a per-panel temp stash first
so undo works; the history and stash last as long as the panel. Undoing
a creation stashes rather than trashes (no trash clutter). Drops are
handled in the page's JS, not eframe (which can't read folders). A file
takes its own settings file along when deleted or renamed.

**2026-11-30: content folder tree in the Projects view.** (Owner asked.)
The browser's Folders pane moved into the Projects view, under each
content folder (collapsed by default), with New Folder / Rename / Delete
and drops, because a tree view takes drops directly where a webview
needs Shift. Operations go through the folder's open browser when there
is one, so they stay undoable.

**2026-11-30: a Properties view; graph and browser lose their panes.**
(Owner asked.) The content browser's Properties pane and the graph's
Details pane became one VS Code view, "Properties", following the okami
tab active last (as an IDE's inspector follows the selection). The
browser keeps its state and sends a plain-data inspector model; edits
come back to it, so pending writes and undo work as before. The graph's
Workstreams pane was dropped (VS Code's Workstreams view shows the same
tree). With one pane left in each, egui_dock was removed.

**2026-11-30: one undo history for all okami panels.** (Owner: first
separate histories per window, then "all okami panels share undo
history".) It lives in the extension, the one place every panel shares,
and the extension undoes steps itself, so they outlive the panel that
made them (the stash is per session, not per panel). Settings steps are
whole-file text before/after, recorded by the browser when it writes, so
comments survive and a drag is one step. Undo first asks every browser
to flush, so it can't race a pending write. Changes still name their
settings file, so they land in the right place.

**2026-11-30: Content in the bottom panel, Properties in the editor
area.** (Owner asked.) The content browser became the bottom panel's
"Content" view, one content folder at a time (switching writes what's
pending and reloads), with a one-line, icon-only top bar; Properties
became an editor tab opened beside the current editor without focus
(which also removed the focus-stealing workaround a view needed).

**2026-11-30: modules find each other through typed services; the
window is one.** (Owner: "a registry of interfaces and a
QueryInterface<T>()".) `okami_engine::Services`, keyed by
`TypeId::of::<dyn Trait>()`, holding `Arc<dyn Trait>`:
`Configure::provide` in configure, `Context::query` in any phase (so a
module sees services of modules listed before it). The first provider of
an interface keeps it; a second gets `AlreadyProvided`. Interfaces live in
a crate both sides depend on, like a shared C++ header: the window's is
`okami_engine::window` (`NativeWindow`: raw-window-handle traits + size;
`NativeWindowProvider`: `None` until the window opens). okami-engine
gains raw-window-handle 0.6 (no dependencies of its own; winit and wgpu
use it). Rejected: putting it in okami-core (keeps no dependencies),
okami-ui ↔ okami-visual dependencies, a headless first step.

**2026-11-30: the `render` module (okami-visual).** A `render`
workstream on its own thread; its root block opens the GPU and draws (an
empty scene for now) into the window found as a service. The surface is
made on the host thread (the main thread with winit; macOS needs that)
in `Module::update` and mailed to the root's `surface` inbox. No window
service: configure fails. okami-visual now depends on okami-engine and
okami-block (still not winit). GPU errors are logged by
`on_uncaptured_error`, not wgpu's default panic.

**2026-11-30: sim and render pipelined, one sim step per frame, no
interpolation by default.** (Owner: the sim mails a `RenderWorld` to the
render workstream at the end of its step, and its next step runs at the
same time as the render.) The render workstream mails each drawn world
back (cleared, memory kept); two worlds circulate, so the sim is at most
a frame ahead, vsync paces both, and nothing allocates per frame. Why:
no interpolation lag, and sim and render each get a whole frame. Costs
accepted: input shows one frame later than sim-then-render on one
thread, sim rate follows the display, no bit-exact replay. Needs a
schedule that steps a workstream when mail arrives (open). See
blocks.md decision 27 and section 8.

**2026-11-30: the renderer's interpolation is removed.** (Owner asked,
after the decision above.) `Renderer::render(target, &world)` draws one
world as given; gone with it: `prev`/`curr`/`alpha`, draw `key`s and
`with_key`, the lerping of draws, poses, instance and material
parameters, and `Camera::lerp` (`Transform::lerp` stays, as a maths
helper). Supersedes the 2026-11-07 "render between two simulation ticks"
entry. The example harness simulates once per frame (no `TICK_HZ`, no
Space toggle); golden images simulate at 60 fps up to `GOLDEN_TIME` and
were re-rendered (each moved slightly: they used to be half a tick
earlier).

**2026-12-01: workstreams have Begin, Work and End phases, and loop only
on request.** (Owner.) A workstream's root has exactly three children:
Begin and End run on the workstream's thread, Work (later) on a thread
pool. It steps again only if End provides the `SHOULD_LOOP: bool` tag
with `true`; otherwise it finishes, and the engine shuts down when no
workstreams are left. Why: one shape for every workstream, a clear line
between control (the workstream's thread) and computation (the pool),
and the loop's pace moves into the graph (Begin waits for mail, ticks or
vsync), which settles mail-driven stepping. Audio keeps its callback.
See blocks.md decisions 28–29 and §3a.

**2026-12-01: tags are the default way to link blocks.** (Owner.)
Interfaces may provide a typed tag and request one; after explicit
linking, unlinked requests link to the nearest enclosing provider
(scopes follow floating up). No provider: keep the default and warn. Two
providers at the same level: error. Mailbox tags also resolve across
workstreams and from outside senders (`engine.sender(tag)`); ports never
cross workstreams. Why: blocks deep in a tree get per-step values (`dt`)
and mailboxes (MIDI in) without plumbing them through every composite.
See blocks.md decisions 30–31 and §5a.

**2026-12-01: startup and shutdown workstreams replace services.**
(Owner.) Modules add blocks to a startup and a shutdown workstream; the
runtime puts each module's under one root, so they link by tag and run in
dependency order (winit provides `WINDOW`; render requests it and opens
the GPU). Startup runs once on the program's entry thread (inside the
host loop once it's ready: winit opens windows only there, macOS wants
surfaces on the main thread); results reach running workstreams by mail,
by tag; workstream threads start only after startup. Shutdown runs after
every thread has stopped, before modules' `stop`. **Any module failure
(create, configure, start, tags, a failing startup block) skips the main
loop and goes straight to shutdown**, replacing "failures are contained".
`Configure::provide`/`Context::query` and `NativeWindowProvider` are
removed. Why: dependencies between modules become data the scheduler
orders, not polling in `update`; a half-started show is worse than one
that says why it didn't start. See engine.md §3.

**2026-12-01: Begin/Work/End implemented (blocks.md step 5b).** `Phased`
roots; phases run in order and a link back to an earlier phase is a build
error; `SHOULD_LOOP` in End decides another step; `Schedule::Thread` has
no rate any more (the Begin phase paces: `Every` in okami-engine, which
provides `TICK` in place of the old `Tick` step context);
`Configure::add_paced` is the common case; the engine stops when every
thread has finished. *Agent's choices, pending owner review:* workstreams
without phases still build (the `ui` workstream, stepped by the host loop;
audio, by the device; the startup/shutdown workstreams; tests), and
whoever steps them decides; "no workstreams left" counts runtime threads
only, so an engine with none (audio only) runs until stopped.

**2026-12-01: the graph view starts closed.** (Owner.) The graph tab no
longer opens when okami connects (`okami.openGraphOnConnect` defaults to
`false`); clicking a workstream in the Workstreams view opens it with that
workstream's lane open. Lanes start closed (title bar only; open since
2026-12-26, owner) and open or close on a click; phased workstreams show Begin, Work and End as bands.

**2026-12-01: Begin waits for mail.** (Owner asked.) `Io::wait(inbox,
timeout)` parks the workstream's thread until the inbox has mail (taken
in this step), the timeout passes, or the workstream is interrupted;
senders unpark it without ever blocking (`try_lock`, fences: no lost
wake-ups). `Io::sleep` is the interruptible sleep (`Every` uses it).
`AwaitMail<M>` is the ready-made Begin: newest message by tag, replaced
ones mailed back. The render workstream's Begin waits for a `RenderWorld`
(tag `WORLD`), at most a frame, and hands replaced worlds back (`DRAWN`).
At shutdown the runtime interrupts every thread's workstream, joins the
threads, and **only then** runs the shutdown workstream (owner,
confirmed; tested). Why: the sim → render pipeline of decision 27 needs
the renderer to step when a world arrives, without polling.

**2026-12-01: the renderer draws only when a world arrives.** (Owner: no
redrawing unchanged frames.) Its Begin (`AwaitMail`) has no timeout: the
render thread parks until a `RenderWorld` comes (tag `WORLD`). The
render module's `rate` setting is gone. Its startup block mails a first,
empty world in `clear_color`, so the window gets one frame without a
sim. Accepted: a resize or an uncovered window shows the last frame until
the next world (a later "redraw" mail, e.g. from winit on resize, could
wake it). Supersedes "at most a frame" in the entry above.

**2026-12-01: the sim workstream (`okami-sim`), a standard module; pulse
removed.** (Owner: a sim workstream with Begin, Work and End like the
others; no ECS yet, so the frame stays empty; pulse goes, sim becomes a
standard module.) Owner's design for the worlds: **n `RenderWorld`s
(default 2)**; for the first n steps the sim doesn't wait and its End
makes a world and sends it; after that, **its Begin waits** for a drawn
world to come back. n − 1 is how many steps the sim may run ahead.
Agent's choices, accepted with the plan:
- **`Io::take` / `#[input(take)]`** (blocks.md decision 32) so Begin can
  hand the world to End without a copy: ports were read-only to their
  consumers, and the wait belongs in Begin (input is read after the wait,
  not before it). A take input must be its source's only reader.
- **A new crate:** okami-engine can't host the module (okami-visual, which
  owns `RenderWorld`, depends on okami-engine). Registered by the app
  (`okami_sim::register`), listed in the template after `render`.
- **The pool holds at most n − 1** (the renderer always keeps one);
  extras are dropped, which is what happens to the render module's own
  first world, so exactly n circulate. Hence **n ≥ 2** (a settings error
  otherwise).
- **dt** is measured after the wait, clamped to `max_dt` (default 0.1 s);
  `SimStep { index, dt, time }` is provided by tag (`SIM_STEP`).
- **`clear_color` moved from `[modules.render]` to `[modules.sim]`**: the
  sim builds every world. The render module's first world is black.
  Breaking: an `engine.toml` that still sets `render.clear_color` fails
  (unknown field). Supersedes "in `clear_color`" in the entry above.
- **Without a renderer** the sim parks after n steps until shutdown
  (accepted for now; the build warns that `WORLD` has no receiver).
- The template has no example module any more; `tests/template.rs` runs
  a generated project's `sim` instead.

**2026-12-01: one thread pool for every Work phase.** (Owner: a thread
pool that executes all the blocks in the Work phase of each workstream,
as parallel as possible; rayon.) blocks.md decision 33. Agent's choices,
accepted with the plan:
- **One `WorkPool` per runtime**, shared: workstream threads keep Begin
  and End (pacing and waiting) and wait for Work. rayon with its own
  pool, never the global one; `in_place_scope`, a task per block.
- **Dependency-driven:** a block is handed to the pool the moment the
  last Work block it reads from finishes (counters per step), not in
  waves or in execution order.
- **Not pooled:** real-time workstreams (audio), workstreams without
  phases (startup, shutdown, ui), and a Work phase with at most one block
  that has ports, which runs inline (render's and sim's today): nothing
  to run alongside, and the hand-off would only add latency.
- **`Send + Sync` port values** and **`AtomicRefCell` slots**
  (`atomic_refcell`): the cheapest checked, lock-free way for several
  threads to read one output. `Io::read` now returns `AtomicRef`
  (no `Display`; deref it). Blocks themselves only need `Send`: each
  step they move into a per-block `Mutex` for the phase and back.
- **Blocking in pooled Work switches the block off** (`Io::wait`,
  `Io::sleep` panic there).
- **`[engine] workers`**, default one per core less one (the
  workstream threads mostly wait on it).
- Accepted: mail sent by two Work blocks in one step can arrive in either
  order.

**2026-12-01: workstreams choose their icons.** (Owner asked for unique
workstream icons in the VS Code extension; accepted the agent's icons.)
Whoever adds a workstream names a Codicon (`Engine::set_icon`), carried
by the snapshot and the protocol (`icon`, optional, so older engines and
extensions still work); the sidebar uses it as a `ThemeIcon`, the graph
view looks it up in the font's own `codicon.csv` (now vendored next to
the font), so any Codicon works for a project's own workstreams too.
Rejected: a label → icon map in the viewers (only knows okami's own
workstreams). Without one: `server-process` / `pulse` as before. okami's:
audio `unmute`, render `device-camera-video`, sim `globe`, ui
`record-keys`, content `library`, startup `rocket`, shutdown
`debug-stop`, content builder `tools`.

**2026-12-01: the ECS (`okami-ecs`) and late blocks.** (Owner's design:
docs/design/ecs.md E1–E8: any workstream may have an ECS; database load and
Database store are built last from the Work phase's unlinked query and store
pins, one port per type; sparse sets; Rust-typed components; first slice
the core only; asked for **in code** (first a module setting, `ecs =
true`, changed the same day; the setting was built and taken out).)
Agent's choices, accepted with the plan:
- **Generic machinery in okami-block**, the ECS on top (decision 1): port
  **marks** found by the derive like `Describe`, **late blocks**
  (`late_child`, `register_late`, `connect_late`), erased ports
  (`PortType`, `AnyPort`, `Io::read_any`/`write_any`) and
  **`MergeMode::Drain`** (fan-in that takes, in execution order).
- **Queries are read-only views** of the start-of-step world
  (`query.view().iter()`: the view holds the world's shared borrow, so it
  can't be an iterator straight off the port value); components carry a
  marker trait (`impl Component for X {}`) so `Option<T>`/`With<T>`/
  `Without<T>` can sit beside plain types.
- **Stores drain**: buffers start each step empty and are never copied;
  Database store applies spawns, then writes (later writer wins), then
  despawns; writes to entities already gone are dropped and counted.
- **Placeholders** use a reserved generation and a process-wide atomic
  counter (parallel Work blocks spawn without coordinating).
- **In code:** `okami_ecs::phased(&ecs, begin, work, end)`, and
  `Configure::add_paced_with_ecs` for the paced case.
- Open: an ECS on a real-time workstream isn't rejected yet.

**2026-12-02: `RenderWorld` → `RenderFrameDelta`; the render scene in
the render workstream's ECS.** (Owner: rename `RenderWorld` to
`RenderFrameDelta`, carrying only the differences from the last frame;
the render workstream stores its state in its ECS; the renderer blocks
query the ECS. This replaces R7 of design/render-delta.md, "internal to
the renderer", and decision 27's "the sim mails a whole world".)
Agent's choices (first slice; details in render-delta.md *Built so far*):
- **All render state in the ECS**, the key map and scene-wide values
  included (on a root entity), so a rebuilt workstream sharing the ECS
  loses nothing. `RenderScene` wraps it; `apply` writes directly (Begin
  runs alone, before database load), no staging.
- **The renderer draws a `Scene` of queries**, so the same
  `WgpuRenderer` works in the workstream (`Render`'s query pins, fed by
  Database load) and outside it (examples, golden tests: `SceneQueries`
  refreshed by hand, via the new `Query::refresh_from`).
- **The render Begin applies every delta in order** (`ApplyDeltas`,
  replacing `AwaitMail`'s newest-only) and still holds the newest one
  until the next comes: the sim's pacing and pool size stay as they were.
  The inbox holds 64; the sim's `deltas` (renamed from `worlds`, which
  stays as an alias) must be below it.
- **Changes are ordered lists, the later write wins** (like `Store<T>`);
  despawns apply last. Transforms are their own component (the draws lost
  theirs), so a moving object sends only its transform. Material
  parameters now persist until changed.
- **Deferred** (not dropped): resources in deltas (R5), ECS change
  tracking in the sim (R3), retained per-object GPU state (R6),
  `RENDER_ERRORS` (R9). Golden images unchanged.

**2026-12-02: database load and store in Work; `RenderFrameDelta` → generic
`DatabaseDelta`.** (Owner: move database load and database store into the Work phase,
since either can be heavy, and applying deltas with them; replace
`RenderFrameDelta` with a renderer-agnostic `DatabaseDelta` encoding what
changed in the ECS, for watched sets of components, output by database store,
reusable by audio; database load gets an input for `DatabaseDelta`s, applied before
the queries. design/ecs.md E9–E11, render-delta.md R11–R13.)
Agent's choices:
- **`EcsWork<W>` wraps the Work block** with database load and store as late
  children. Load is ordered before query readers by its links; store
  after every query reader and after load by **order edges**, new in
  okami-block (`Registrar::order`, `run_after_late`): ordering with no
  data, which the pooled Work plan respects. Blocks not touching the ECS
  run alongside. Store registers before load (it must see the query pins
  unlinked). `Unlinked::phase` lets them pick pins by phase.
  `Workstream::work::<W>()` now finds `W` inside the wrapper.
- **One pin type, two directions:** an unlinked `In<DatabaseDelta<S>>` (Work,
  End) gets database store's changes; an unlinked `Out<DatabaseDelta<S>>` (Begin,
  Work) is applied by database load (`Drain`, so several writers append).
- **Change tracking lives in the `World`** (`watch`, `collect`), so
  direct changes (setup, examples) count too; a new watch's first delta
  holds everything. Values are cloned as they are when collected.
  Receivers map the sender's entities in a map kept in their world
  (`apply_delta`, `mirrored`): a rebuild keeps it. `RenderKey` is gone.
- **The sim got its ECS** (holding the scene: `RenderSet` components; a
  scene entity with `RenderSceneGlobals` + `MaterialValues`); `SceneClock` sets
  the time. `Publish` hands store an emptied delta with the new
  `Io::replace`, so deltas still circulate without allocating (but for
  components owning memory, cloned when they change).
- **No startup delta** (owner, later the same day): the render Begin
  doesn't wait on its first step, so `OpenGpu` no longer mails an empty
  delta to wake it, and the sim no longer drops the extra delta that
  came back (`deltas` may now be up to `DELTA_CAPACITY`).
- **Instance values are a component sent whole** (`InstanceValues::set`
  merges on the sim side); material values a component on the scene
  entity. Golden images unchanged.

**2026-12-02: the Work phase is the Parallel phase; any block can ask
to loop; the pool is always used.** (Owner: rename the Work phase to the
Parallel phase; a workstream loops while any block's `should_loop` output
is true, so audio and ui get one; the content workstream isn't phased; a
workstream uses rayon for its parallel section automatically, without a
flag.)
- **Renamed:** `Phase::Parallel` (`parallel` on the wire and in paths),
  `Phased { begin, parallel, end }`, `LateScope::Parallel`,
  `Workstream::parallel::<P>()` / `Engine::parallel::<P>(id)`,
  `EcsParallel<W>`, the graph's "Parallel" band. Block types keep their
  names (`SceneClock`).
- **Looping:** `Layout::should_loop` lists every `bool` output tagged
  `SHOULD_LOOP`, anywhere; `should_loop()` is any of them true (several
  are fine now: `SeveralShouldLoop` is gone). `AudioOut` and `Ui` have
  one (always true); the audio driver outputs silence and the winit loop
  stops stepping once nothing asks.
- **Content** is one unphased tree: `Content::paced(Every)` adds the
  pacer as its first child, and its `should_loop` is true while paced.
  `add_paced` (and the ECS variant) stay phased.
- **The pool:** rayon's global pool, from `Workstream::step` whenever a
  phased, non-real-time workstream's Parallel phase has more than one
  block with ports. `WorkPool` and `use_pool` are gone.
  `[engine] workers` only sizes the pool (`configure_parallel_pool`),
  and only the first engine of a process can; later ones get a warning.
- **Default pool size** (owner, later the same day): without
  `workers`, the threads the machine runs at once less one per workstream
  that declares a **compute-heavy thread of its own**
  (`Engine::set_heavy_thread`, like `set_icon`; only audio does, for the
  sound card's callback). At least 1.

**2026-12-03: the renderer is blocks** (owner: render-blocks.md V1, V4;
"Go." for step 3).
- `Target` → `GpuUploader` in Begin (after `AwaitDeltas`); `Frame`, a pass
  per kind and `Compose` in Parallel, linked by tags; backends in the
  render ECS's asset section, by `AssetKey`. Each pass records a render
  bundle; `Compose` plays them back in one render pass.
- **Retired:** the `Renderer` trait, `WgpuRenderer`, typed IDs,
  `create_*`/`update_*`/`destroy_*`, `MaterialDesc`, `TextureDesc`,
  `FontDesc`, `ShaderDesc`, `SceneQueries`/`Scene`, and their fake
  (`tests/renderer_trait.rs`). AGENTS.md's "Renderer is a trait" and
  "Subrenderers are private" rules are replaced by "The renderer is
  blocks".
- **Blend is the material's** (a pipeline per shader, blend and
  culling, cached by the uploader), not the shader's.
- **Parameter handles are unchecked by default** (`Param::new`):
  checking needs the shader's backend, which lives on the render side
  (`Param::checked`). Unknown names were already ignored at runtime.
- **Unresolved tags:** a render workstream without content leaves the
  uploader's inboxes unresolved, and one without some passes leaves
  `Compose`'s requests unresolved: warnings, by design.
- The examples' golden images pass unchanged: the blocks draw what the
  trait drew.

## Open proposals (not decided)

- Inspection: live values in the graph (knob settings, `Latest` outbox
  values, steps, disabled blocks), editing from VS Code, a `GraphView`
  panel in the app itself,
  content browser: thumbnails of compiled output (mips, sRGB off), a
  project's own importers in `--describe`, drag-and-drop import, rename/move, eframe without default features in the wasm
  build (smaller bundle).
- Map shader error line numbers back to the user's file.
- Move the scene's components (`RenderSet`) + ID types into `okami-core`.
- Render-to-texture / full-screen effect subrenderer (feedback trails).
- Scene level: `world.scene` (ambient, fog), keyed lights in a storage
  buffer, optional `lighting.wgsl` helpers; a `struct Scene` for global knobs.
- `// @range(a, b) @default(x)` comment annotations on parameter fields for
  GUI sliders and defaults.
- egui control panel generated from `material_params` / `instance_params`.
- Back-to-front sorting of blended text and meshes by view depth, as
  sprites have, so overlapping alpha surfaces composite correctly.
- Text: kerning (GPOS via a shaper), cosmic-text layout (shaping,
  wrapping, fallback fonts), overlap removal before MSDF generation,
  caching atlases to disk, vertical alignment options.
**2026-12-03: assets by path; `okami-asset`.** (Owner: identify assets by
path, not entity; a front-end struct per kind (a texture's format, size,
depth, mips) in a reference-counted `Resource<T>` from a global registry
that any block can load from, given a port to content's loader; a loaded
flag; failed loads announced, never retried; content mails a release when
the last reference goes; the renderer's `GpuUploader` keeps backends in its
ECS. design/assets.md A1–A14, replacing render-delta.md R5.)
Agent's choices (step 1, the crate):
- **A crate of its own, `okami-asset`**, so content and the renderer
  share the types and find each other by tag (`Asset::LOAD`, `LOADED`,
  `RELEASE`) without depending on each other.
- **One lock per registry**, taken by `load`/`insert`/`get`, the last
  drop of a resource, and draining releases; never by cloning or reading.
  No `Resource` is ever dropped while it's held (that drop might be the
  last, and take the lock). Poisoning is ignored (never panics).
- **`AssetKey { id, generation }`:** a path keeps its number for the life
  of the process; each new resource for it is the next generation. The
  last drop only forgets the live entry if it's still its own (by
  pointer), so a path revived meanwhile isn't lost; its release is queued
  either way.
- **Load requests carry a `WeakResource`**, so a request in flight keeps
  nothing alive and the loader skips one whose resource is gone.
- **`fulfil`/`fail` settle once** (an atomic Pending → Settling →
  Loaded/Failed), so a loaded resource can't later fail; `load` on a
  failed live resource returns it as it is (no retry).
- **`insert` for generated assets**: loaded at once; its data goes through
  the same port (`LoadRequest::Insert`), so content mails it on like a
  load. The first insert of a path wins.
- **Front ends:** `Texture` (own `TextureFormat`/`TextureDimension`, no
  wgpu) with `TextureData` (one buffer per mip, checked by
  `TextureData::check`); `Font` (atlas size, range, line height, glyphs)
  with `FontData` (atlas texels), split from a `FontAtlas`.

Step 2, the asset section (okami-ecs):
- **okami-ecs depends on okami-asset** for `AssetKey` (a generic key type
  would have spread a parameter through `World`, deltas and pins).
- **`In<Assets<T>>`, one type per pin**, instead of a tuple
  `AssetQuery<Q>`: lookups are by key, and nothing joins several asset
  types yet. It reuses the query mark (database load feeds it; database store runs
  after its readers) and `AssetStore<T>` the store mark, so database load and
  store needed no change.
- **Asset changes apply before entity changes** of the same type in a
  delta, by key; a delta's `len` still counts entity changes only
  (`assets_len` for assets), so existing capacity checks hold.
**2026-12-03: mailboxes never drop.** (Owner: make mailboxes never drop
anything; a real-time workstream's mailboxes may still (growing would
allocate on the audio thread), and `Latest` still replaces its unread
value. Replaces blocks.md decision 5's drop-oldest.)
- **Lossless by default:** a `SegQueue` per mailbox, growing as needed.
- **Fixed-size where a real-time thread reads or writes:** an inbox of a
  real-time workstream (fixed when built), an inbox a real-time outbox
  is connected to, a listener on a real-time outbox. The switch is a
  `OnceLock<ArrayQueue>` set on the control thread when connecting, never
  undone; messages queued before it are still delivered first.
- **The sim's `deltas` lost its upper bound** (`DELTA_CAPACITY` was there
  only because a full render inbox dropped deltas).
- A `MailSender` used on a real-time thread into a lossless inbox would
  allocate: not checked (the engine can't see which thread sends).

Step 3 of assets (okami-content), after merging lossless mailboxes:
- **`Importer::Asset` is the front end** (`okami_asset::Texture`/`Font`)
  and `load` returns `(front, data)`; okami-content's `Texture` alias
  (= `Rgba8`), `LoadRequest { id, path }`, `Loaded { id, .. }`,
  `runtime::find` and `Loader` are gone.
- **A `Releases<I>` block per importer** (not one block for every kind):
  each has one typed outbox with its kind's `RELEASE` tag, as each
  `Load<I>` has its kind's `LOAD`/`LOADED`.
- **`load` refuses paths with a `:`** (generated `gen:` paths: nothing to
  read), so a `load` of a generated path fails instead of hitting the
  file system.
- **Failed loads are logged** (error level) where they fail, in the
  loader, besides being mailed.

**2026-12-03: the renderer as blocks; importers in okami-asset.** (Owner:
subrenderers become blocks; okami-visual's examples test one block each,
new golden images; today's scenes move to a new `okami-examples` crate as
golden-tested engine examples; the `Renderer` trait retires; loading code
moves to okami-asset and okami-content keeps the blocks around it.
design/render-blocks.md V1–V7.)
Step 1, the importers:
- **`okami_asset::import`** holds `Importer`, `ContentError`, `ktx`,
  `TextureImporter`, `FontImporter`; files moved with `git mv`, behaviour
  unchanged; their unit tests moved with them.
- **Editor descriptions stay in okami-content** as `ImporterProperties`,
  so okami-asset doesn't depend on okami-protocol. `Importers::add` needs
  `Importer + ImporterProperties` (`impl ImporterProperties for X {}`
  takes the inferred default).
- **okami-content re-exports** the moved modules, so existing paths
  (`okami_content::font::build_atlas`, `TextureImporter`) still work.
- **`import::<I>(source, params)`**: compile and load in memory, for
  examples loading without the content machinery.

**2026-12-03: render-blocks step 2, the new kinds.** (Owner: a shader's
kind is a TOML setting; no TOML materials yet.)
- **`Shader`, `Mesh`, `Skeleton`, `Material` in okami-asset**
  (render-blocks.md §3). A shader without a kind doesn't compile (no
  default: a forgotten kind would otherwise draw as the wrong pass). The
  shader front end is only its kind; the path is its label.
- **One `Mesh` kind for static and skinned** (`MeshGeometry` enum; the
  front end says `skinned`), not two kinds: a draw names a mesh either way.
- **`Transform`, the vertex types, the primitives, `SkeletonDesc` (now
  `Skeleton`) and `BlendMode` moved to okami-asset** (`git mv` where
  whole files moved); okami-visual re-exports them under the old names
  until step 3. `impl Component for Transform` moved to okami-ecs (orphan
  rule). Visual's private validated `Skeleton` now uses the asset's
  `data()` and `model_space` instead of its own copy.
- **`ContentPort` is a mail sender or a function** (`from_fn`): `direct`
  and `made_in_code` are functions run inside `registry.load`/`insert`,
  on the caller's thread, after the registry's lock is released.
- **`apply_overrides` and the path check moved to okami-asset**
  (`import::apply_overrides`, `check_path`), and `params_for` walks the
  TOML chain in one call; content's blocks use the same code.
- **`Releases<T>` is generic over the asset, not the importer**, so the
  made-in-code kinds get one too; with `Inserts<T>`, their loader.
- **The shader's editor property is written by hand**: `kind` has no
  default, so the inferred list (from the defaults' TOML) leaves it out.

**2026-12-03: "ECS load / store / delta" are "database load / store /
delta".** (Owner.) `EcsLoad` → `DatabaseLoad`, `EcsStore` →
`DatabaseStore`, `EcsDelta` → `DatabaseDelta`; the late blocks' labels are
`database load` and `database store` (their IDs, hashed from the label,
change with them: nothing stores them). Everywhere, docs and history
included. Not renamed (not asked): the crate `okami-ecs`, `Ecs`,
`EcsParallel`, `EcsWork`, and "ECS" for the world itself.

**2026-12-03: scenes, ECS (owner).** `PropagateTransforms` runs as a block before
database store (not inside it): `WorldTransform` follows `Transform` a
step later. **All workstreams use the same entity identifiers**: one
process-wide allocator, deltas apply under the sender's ids (no
`EntityMap`, no `mirrored`); a world owns what it spawned (frees the id
on despawn) and mirrors what it adopted. This replaces the receivers'
entity maps of the earlier render-delta work. See scenes.md §4, §4b.

**2026-12-03: the sim's scene step (scenes.md step 4; agent's choices,
on the owner's S7/S8/S11).** `SimBegin` provides `SIM_CLOCK` (the
wall-clock step, or `fixed_dt`); `SceneClock` provides `SIM_STEP`, the
scene's step, 0 until the default scene is made (`DefaultScene` →
`SCENE_STARTED`), so game blocks and shaders share one time that starts
with the scene. Game blocks come from `register_with_game(registry, fn)`,
the fn run at the sim's configure (`Game { context(), add() }`), added
to `SimParallel` with `child_boxed`; `GameFn` is `Rc` (modules aren't
`Send`). The default scene is loaded at configure through
`ContentPort::from_engine`: content must come before the sim, or the
sim fails to configure. `RenderSet` holds `WorldTransform` instead of
`Transform`: the renderer draws what `PropagateTransforms` made.

**2026-12-03: content waits for what a file names (owner).** "The
content workstream should wait before sending out the scene until all
of the constituent assets have been loaded." Agent's choices: it applies
to every kind (a material waits for its shader and textures too); the
names are recorded as the load hands them out (`LoadContext::recording`,
`Dependency`), since a scene's data is type-erased; a failed asset
counts as settled (it shows as a failure; nothing waits forever); files
naming each other go out together; each message is sent before its
resource is settled (`Loaded::announce`/`Settle`), so a settled asset's
mail is already in the renderer's inbox when a scene naming it arrives.

**2026-12-03: `Camera` and `Sky` are components (agent, for scenes
step 5).** They were fields of `RenderSceneGlobals`, which `SceneClock`
stores every step (the time): a game block storing the camera there the
same step would race it (a store writes the whole component; the last
wins). Now the renderer looks through the first `Camera` and draws the
first `Sky`; scene files can declare both. The okami-visual examples set
them on the scene entity (`Sim::set_camera`, `set_sky`); golden images
unchanged. Also: draw components read from scene files (registered by
`okami_visual::register`), a `SkeletonImporter` (`chain`), and
`okami_engine::run_project`.

**2026-12-03: okami-examples (scenes step 5; agent's choices).** The six
scenes are engine projects, one test binary each (global registries),
golden at t = 1 s from content and sim modules plus an offscreen render
workstream stepped by hand (`okami_examples::headless`). Their images
were compared with okami-visual's old ones (looked at, with diffs):
moving things trail by a step (`PropagateTransforms`), all else matches; the new
images are the goldens, for the owner to review. Textures are PNGs
written by `scripts/textures.py`. Things a game moves carry a small
registered component (`Orbit { index }`, or a `Name`) instead of the
game keeping entity ids. **`World::place_new`**: a thing given a
`Transform` without a `WorldTransform` is placed in database store the
step it appears (it drew at the origin for a frame: the `notes`
sparks). Not ported: `notes`' MIDI input (wants an engine module), and
shader hot reload in the window. okami-visual's scene examples, its
`note_key` shader and its okami-io dev-dependency are gone.


**2026-12-03: `PropagateTransforms` has no lag (owner).** It made `WorldTransform`
from the start-of-step world, so everything a game moved drew a step
late (the camera, material values and poses did not). Now it's a late
block in Parallel, registered before database store: it drains every
unlinked `Out<Store<Transform>>`, lays the writes over the start-of-step
transforms, and passes them on (`moved`) with the world transforms
(`write`); database store applies both. For it, a late block is now
handed what the late blocks before it left unlinked (their ports
included), never its own. Still a step behind: a `Parent` written this
step, and `WorldTransform` as blocks read it. okami-examples' goldens now
match okami-visual's old images within tolerance (`sprites` 0.1% off:
draw order of overlapping translucent dots); new images, for the owner.

**2026-12-03: `GpuBridge` is `GpuUploader` (owner).** Block, label
(`gpu uploader`), `RenderBegin::uploader`, `src/uploader.rs`.

**2026-12-03: `Assets<T>` links to `T` (owner).** In the Properties
view, clicking `Assets<SceneBackend>` (or `AssetStore<T>`) opens the
parameter's source, not the wrapper's (`source_type`, `WRAPPERS`).

**2026-12-03: no repeated kind in compiled names (owner).** A source
`<name>.<output>.toml` compiles to `<name>.<output>` (`cube.mesh.toml` →
`cube.mesh`), not `cube.mesh.toml.mesh`; every other source keeps its
whole name plus the output extension (`a.png.ktx2`). No two sources can
meet: a `cube.mesh` source compiles to `cube.mesh.mesh`. A rebuilt source
whose output name changed has its old file deleted.

**2026-12-03: the sim's Parallel blocks renamed (owner asked for better
names; agent's choices).** `work` (`SimWork`) → `scene clock`
(`SceneClock`: it keeps the scene's time, `SIM_STEP`; not `SimClock`,
which would read as the `SIM_CLOCK` tag it consumes); `scenes`
(`SceneBridge`) → `scene uploader` (`SceneUploader`, as `GpuUploader`:
`Loaded<Scene>` in, `SceneBackend`s out); `start` → `default scene`
(`DefaultScene`, unchanged); `propagate` (`Propagate`) → `propagate
transforms` (`PropagateTransforms`, owner's name). `SimParallel`'s
fields follow the labels.

**2026-12-03: render-blocks done (step 6, docs).** The three agent pages
checked against the code; render-blocks.md and assets.md marked built
(their proposals kept as written, *Built so far* recording where the
build differs: the GPU from `Target`'s `CONTEXT`, not a `GPU` tag).

**2026-12-03: materials (owner), design in docs/design/materials.md.**
One graph per material, as in Unreal (the compiler places nodes in
stages; `interpolate` moves work to the vertex stage), replacing "a
graph per stage". No hand-written WGSL anywhere (materials, functions,
nodes): the examples' shaders become graphs and `.wgsl` content goes.
Shaders are shared whatever the parameters are called, and a material's
constants are slots too (revised 2026-12-04: numbers are code; see below). Built-in functions are embedded (`engine:`
paths). Lights: directional and point components, the first 16 in a
storage buffer. Meshes get tangents. Loops are graphs: a `for_each` node
folds its body over a list (the owner's idea; the fold is the agent's).

**2026-12-03: materials step 1, the graph model (agent's choices).** In
`okami_asset::graph`. Reading and checking report every problem, each
naming node and input; a node whose input failed isn't reported again.
Nodes written inline are hoisted as `<owner>.<input>`, an id no
reference can spell. A node may shadow a stage input (`uv = { op = "uv"
}`), not a parameter. No `split` op: swizzles split, `append` joins. An
f32 `color` widens to grey (as Unreal); a vec4 `color` and an `opacity`
together are refused.

**2026-12-03: materials step 2, functions (agent's choices).** The
embedded functions live in okami-asset (`functions/`), beside the
compiler, not in okami-visual as the design first said. Inlining names
things so nothing can clash or be captured: `<call>/<x>` for the
function's inputs and nodes, `<call>.<output>` for its outputs (what
references to the call become), and a node of its own for each stage
input a function reads. A `value` op (identity) carries inputs and
outputs; simplification (step 3) removes it.

**2026-12-04: materials steps 6–7, the registry and the examples (owner:
M14–M17 in materials.md).** Importers get a compile context, safe to run
in parallel: a compile only reads and returns data, and the build alone
writes shared outputs (M14). A key collision is an error (M16). A
material without a vertex graph uses its domain's default vertex stage,
WGSL in the renderer (M17). Agent's choices: a direct port compiles as a
build does and keeps shared outputs in its `LoadContext`, so a graph
material loads without content (okami-visual's examples); an input left
to a function's default was the function's constant (so materials
leaving different inputs out got different shaders: the owner then
decided, M18, that it's the material's, a slot); texture slots may have
gaps (`None`: white); `ShaderImporter` stays only to load the
registry's compiled shaders; a `.wgsl` file in content is a warning.
The examples' graphs compute what their shaders did, so every golden
image is unchanged (their fixed light directions included).

**2026-12-04: materials step 8, the material inspector (owner: "go on to
step 8").** As the design proposed, in VS Code: an editor tab per
material, the `material` app of okami-webview, fed by
`okami-content-builder --inspect` (`MaterialInspection`, values as text:
the inspector only shows them). Agent's choices: the graph is drawn by
hand in an `egui::Scene`, not with egui-snarl (an editor's widget,
optional in okami-ui; read-only needs boxes and wires); the stage a node
is coloured with is as written (feeding `interpolate` or a vertex
output: per vertex), and none inside a function; *Shared with* is read
from the output folder's manifest (as of the last build), so inspecting
never builds; any function file's change re-inspects (which ones a
material reads is the compiler's to know); errors are marked only in
the material's own graph (they name its nodes). Whether the inspector
belongs in the engine's window too stays open.

**2026-12-04: the okami engine in the Projects view (owner: "add the okami
engine itself to the projects view, so that I can see all of the content
underneath").** An *okami* entry lists the okami source folder's content
folders. Agent's choices: the engine's functions moved from
`crates/okami-asset/functions` to `crates/okami-asset/content/functions`,
so they are a content folder like any other (`engine:functions/x` is now
literally that folder's `functions/x`); the okami source folder counts as
its own okami (builds, `--describe` and `--inspect` use its `Cargo.toml`);
and the tree now lists sources written in TOML (materials, functions),
which it had hidden as settings files.

**2026-12-04: functions in the material inspector (owner: "I would like
to be open functions in the inspector").** Agent's choices: one
inspection type and one app for both (`MaterialInspection::function` set
for a function), since a function's graph, its calls and its errors are
shown exactly as a material's; a function isn't compiled on its own (its
stages and slots depend on the material calling it), so it has no shader
tab and no stage colours.

**2026-12-04: materials and functions open in the inspector, with icons
of their own (owner asked; chose "real icons" over letter badges).** The
inspector is the default editor of `*.material.toml` and
`*.function.toml` (a custom editor; the text editor is one *Reopen With*
away). Icons in VS Code's Explorer need a language per kind
(`okami-material`, `okami-function`), so Even Better TOML's validation and
formatting no longer apply to those files (colours do, through a grammar
that includes `source.toml`); the inspector's Errors tab is their check.
Agent's choice: a project inside the okami source folder (the example
projects) uses that okami without a `.okami` link (`okamiSourceOf` looks up
the tree), so inspecting and building their content works.

**2026-12-04: the material graph on egui-snarl, close to the workstream
viewer (owner: "we should be very close to the workstream viewer.
Eventually, I will want to make edits, so it would be good to use snarl
and separate out shared functionality"; plus icons per type and for
structs, constants as constant nodes, colours shown, textures shown "like
unreal does", several outputs per block).** Supersedes step 8's
hand-drawn graph. okami-ui's `MaterialGraphView` draws it; egui-snarl is
no longer optional in okami-ui (it builds for WebAssembly; only okami-audio
stays behind `patch-editor`). Agent's choices: the workstream viewer
stays hand-drawn in an `egui::Scene` (it is a different kind of graph:
lanes, live state), sharing `okami_ui::canvas` (sizes, frames, sharp
text, curves) rather than moving onto snarl; parameters and stage inputs
are nodes too (one per name), not only constants (one per use, so a wire
never fans out from a literal), so every input is a wire; scalar and
vector types get drawn dot icons (count = width), the rest Codicons;
the inspection gained what that needs (ports' types and `PortSource`,
nodes' typed outputs, parameter values), with the checker recording
input types.

**2026-12-04: material graph nodes as the workstream viewer's, and
function calls expand in place (owner: snarl's look "ugly", "why can the
blocks look like the ones in okami graph", the op on top and the name
below it; "factor out the shared code"; "for function blocks, I want them
to be expandable so I can see inside them").** The node's box, header and
pin-label spacing live in `okami_ui::canvas` (`paint_node`, `node_frame`,
`NodeHeader`, `NODE_INSET`), used by both views; snarl's header frame,
drag space, pin outlines and shadow are switched off. Agent's choices:
the stage moved from a coloured title bar (which the workstream viewer
doesn't have) into the subtitle (`base · per pixel`); an expanded call
is replaced by its function's nodes in a frame, wired through, rather
than shown as a miniature inside the node (wires then reach the nodes
inside, and nested calls expand the same way); its frame's title is an
egui `Area` (the only clickable thing over snarl's nodes' layer); opening
a function on its own stays (a link button) for its inspector and file.

**2026-12-04: M9 revised: numbers written in a material are code, not
slots (owner, on `key.material.toml`'s `s0`..`s13`: "WHAT IS THIS? how am
I supposed to understand what is happening?"; chose "numbers stay in
code" over keeping M9 or marking tweakable numbers).** Only parameters
and inputs a material's call leaves to a function's default (M18) are
slots; `key` went from 14 slots to 3 (+2 per instance). Materials that
differ only in a written number no longer share a shader; a value meant
to vary is a parameter. Every golden image is unchanged. Agent's choices:
M18 stays as it was (a default left out is a slot; `Node::left_to_default`
marks it, `Slot::default_of` says which call input it is); the inspector's
Shader tab comments the WGSL with this material's names, while the shared
shader file stays numbered (M8: it is every sharing material's).

**2026-12-04: small nodes in the material graph (owner: don't name
intermediate values; `a.rgb` as a very small `rgb` block; primitive ops
such as `mul`, `exp` smaller, without type or input annotations; constants
just their colour and icon; stage inputs just their name and an icon).**
Agent's choices: which ops count as primitive (arithmetic, comparisons,
and math of one or two inputs that reads without labels; `clamp`, `mix`,
`smoothstep`, `select`, `sample`, `vec*` and the light ops keep labels,
since their inputs' order isn't obvious); arithmetic and comparisons drawn
as symbols (`×`, `≤`), the rest by name; a primitive op the file named
keeps the name under its symbol; one swizzle node per source and path,
shared by its readers; light fields (`item.intensity`) the same as
swizzles; one-line nodes draw on their output's row, with an empty
header.

**2026-12-04: the inspector saves node positions, selects by dragging,
and draws ops in circles (owner: "save the positions of nodes into the
toml so that next time I load it, all of the nodes are in the same
place"; "select multiple nodes with click and drag"; `+ × − ÷` bigger, in
a circle; named ops such as `cos` with the op icon; the `x` swizzle as
`r`; icons back on constants and inputs).** Agent's choices:
- **Every box is saved, not only nodes:** a constant, parameter, stage
  input or swizzle has a `[layout]` name too (`base.b`, `tint`, `uv`,
  `uv.x`), so the whole picture comes back. Moving one node saves every
  box's place, so boxes laid out automatically don't move when the
  others reload. Boxes inside an expanded call aren't saved (the file
  can't name them).
- **The view edits the TOML** (`toml_edit` in the webview, like the
  Properties view's settings), and the extension applies it to the
  editor's document and saves: VS Code's undo covers it, and the
  builder, which reads the file from disk, sees it. A stale `before` is
  dropped and the file inspected again.
- **Function files take `[layout]` too**, since the inspector opens them.
- **A background drag selects; the right or middle button pans**
  (scrolling pans too). Snarl only selects with shift, so the vendored
  copy gets an opt-in `SnarlStyle::drag_select` (third_party/README.md).
  The patch editor keeps snarl's default.
- **Circles for symbols** (arithmetic and comparisons), the op icon for
  names; the swizzle's `xyzw` is titled `rgba` (its saved name keeps
  what the file wrote).

**2026-12-04: comments in material and function graphs (owner: "comment
nodes … can either be attached to a node or can be free floating"; then
"add comments to your materials and functions").** Agent's choices:
- **In the file, a `[comments]` table** (`id = { text, node? }`), so a
  comment travels with the graph and reads well as TOML; the compiler
  ignores it, like `[layout]`. A free comment's place is a `[layout]`
  entry `"#<id>"` (the `#` can't clash with a box's name); one on a node
  has none (it goes above its node). In a body, ids and nodes start with
  the body's node's (`light/why`), as its places do.
- **`node` names any box `[layout]` names** (a node, a parameter,
  `output`, a constant), not just nodes; a name that isn't shown leaves
  the comment free rather than failing.
- **Editing in the inspector** through right-click menus and a small
  window, saved like moves (to the function's own file inside a
  function). Ids are made from the first words of the text, so the TOML
  stays readable. Moving an attached comment does nothing (it stays on
  its box); *Detach* frees it where it is.

**2026-12-04: graphs laid out back from the output (owner: "move
backwards from the output and arrange things so that they are to the
left of everything that depends on them, but if something is fairly late
in the graph, it should be further right").** Agent's choices:
- **Columns as late as possible:** each node one column left of its
  leftmost reader, worked out deepest first so its readers are placed
  before it. Depth (the old rule) only orders that pass and places what
  nothing reads, which stays put rather than jumping to the output.
- **Rows from the right too:** each node level with the middle of the
  nodes it feeds, pushed down when that spot is taken, so wires run
  mostly flat. Not a crossing-minimiser; cheap and good enough until a
  graph shows otherwise.

**2026-12-04: a parameter or input drawn once per reader (owner: "have
inputs appear multiple times instead of having one visual node this will
make it easier to organize the materials like trees").** Agent's choices:
- **Every parameter, function input and stage input** (and a body's
  `item`/`acc`), as constants already were: one copy per input reading
  it, beside that reader. A swizzle follows its source's copy.
- **Saved as `<name>@<node>.<input>`** (`tint@base.a`), so each copy
  keeps its own place; `@` can't be in an id. Files saved before keep
  working: a plain `tint` places the first copy, and the next save
  replaces it. A comment on `tint` goes on the first copy.

**2026-12-04: *Reset layout* (owner: "have a button for resetting
layout").** Agent's choices: it resets the graph shown, not the whole
file (a body's or a called function's places stay; each has its own
button once opened), free comments included, without asking: it's one
edit to the document, so the editor's Undo restores it.

**2026-12-04: no overlaps in the default layout (owner: "have the layout
engine avoid overlapping nodes", with a screenshot: names on the box
above, a comment over its neighbours).** Agent's choices: the layout
places bands, not boxes: a node's name (drawn over its box, so it was
counted at the wrong end) and the comments on it are above the box in
its band, and comments widen their column. Several comments on one box
stack. Checked over every material and function in the repo, bodies
too (153 overlaps before, none after, by estimated sizes); the unit test
`nothing_laid_out_overlaps_names_and_comments_included` keeps it so.
Saved places aren't moved: what the owner put somewhere stays there.

**2026-12-04: rows ordered by the pins wires go to (owner: "avoid
trivially uncrossable connections", a parameter into `a` crossing a
`for_each` into `b`).** Agent's choices: a column's order comes from the
estimated height of the input pins its wires land on, not the middle of
the reader, so two feeding one node follow its inputs; each node is
then placed with its output pin level with them. A node feeding several
readers sits at their average, so neighbours are then swapped while that
crosses fewer wires (adjacent exchange, not a full crossing minimiser).
Over every graph in the repo: 209 crossings between the same two columns
before, 30 after, the rest where any order crosses (a rotation's
`x·c − y·s`, a node feeding both above and below another).

**2026-12-04: columns placed as a whole, boxes to the right (owner: the
sky's "large blocks aren't laid out properly").** Filling a column top
down, each node where it wanted or under the last, let one tall block
push everything after it far below what it feeds. Agent's choices:
- **Isotonic regression per column** (`settle`, pool adjacent
  violators): the order kept, no overlaps, the least squared distance
  from where each wants to be; exact and linear. Nodes move up too, so
  a scope is shifted to start at 0 afterwards.
- **Boxes against the right of their column**, so a small node in a
  column widened by a big one stays by its reader; a wider comment
  ends where its box does, inside the column.
- Over every graph in the repo, by estimated sizes: total wire drop
  76,437 → 50,541 px (sky 4,592 → 2,725), no overlaps, crossings
  30 → 34 (ties that fall the other way once nodes move).

**2026-12-04: laid out by drawn sizes (owner: "There is still wierd
overlap", the sky's `horizon` boxes over each other and a comment).**
The layout's checks used the same estimates as the layout, so a box
drawn wider than estimated (a parameter's value in monospace, the type
name beside it) went unseen. Agent's choices: lay out by estimates for
the first frame, then once by the sizes snarl drew (`final_node_rect`,
graph space: crisp text is off), only moving what the user hasn't, and
remember the sizes by node key so the next re-inspection starts right
(no jump every save). A new graph is fitted after that second layout.
Headless tests can't draw the extension's fonts, so the test gives the
view the sizes it should have drawn.

**2026-12-04: the material preview is a process of its own, streaming
frames (owner: "a material preview window … run the engine inside of
it"; chose "Helper process, streamed").** The inspector is a webview
drawing with WebGL2 (glow); wgpu 30 has no WebGL backend and the renderer
uses threads, so the engine can't run in it. Agent's choices:
- **A new crate, `okami-preview`**, binary `okami-material-preview`, run by
  the extension through the project's cargo like `okami-content-builder`
  (the project's own okami draws it). It steps the render workstream by
  hand on an offscreen target, as the golden tests do, and sends 512²
  JPEG frames (base64 in JSON lines, ~20 KB) only once the last one was
  shown (`frame`): no flooding, and nothing drawn while the tab is
  hidden (the extension stops it then, too).
- **Our own material ball** (a lathe: base, stem, sphere), not
  Blender's, whose asset isn't ours to ship. Each domain has a stand-in
  scene: the ball on a checker floor (mesh), a swaying tube (skinned),
  sprites without a floor (an additive one washes out on it), two lines
  of text, and for a sky the material itself, looked out at.
- **Hot reload by polling** the material's and every function file's
  modified time every 250 ms, compiling again and mailing the result
  under the same key (the uploader rebuilds the backend: a new shader
  for the same `Resource`); another domain builds the other scene. A
  broken file sends an error and keeps the last good material.
- **Values edited in Bindings are the preview's only** (the file keeps
  its defaults): a material parameter through `MaterialValues`, a
  per-instance one through the drawn entities' `InstanceValues`.
- On by default for a material (a toggle in the header turns it off).

**2026-12-04: the preview is a window in the graph's top-right corner
(owner: "a resizable window at the top right corner on the graph
screen").** Instead of a side panel: an `egui::Window` pinned there
(right and top edges fixed, resized from the left and bottom), over the
graph's canvas below its toolbar. Agent's choices: it shows on Bindings
too (where its values are changed, which is pointless without seeing
it), not on Shader and Errors; it can be collapsed, which also pauses
the process (no frame shown, none acknowledged).

**2026-12-04: the preview window is square (owner: "Why is the preview
window not square? Also get rid of the home button and get rid of the
renderer description and make 'preview' a little smaller").** It was a
freely resizable window whose image was the shorter side, under a row
of controls. Now it holds only the frame, a square, and sizes itself to
it; a grip in its bottom-left corner resizes the square (egui windows
can't keep an aspect). Agent's choices: "renderer description" read as
the domain label (`mesh`); *Reset values* left the window too (Bindings
has it); a double-click still brings the camera home; status and errors
are drawn over the frame.

**2026-12-04: the preview window moves, resizes square, closes and comes
back, at 60 fps (owner: "You should be able to move the preview window
and it should be resizeable … it needs to remain square", "can we
increase the framerate?", "there seems to be no way to get the preview
back after closing the window").** Agent's choices:
- Movable by its title bar, starting in the graph's top-right corner;
  the square resized from its bottom-right corner (egui's place for it).
- A × instead of collapsing; the header button says *Show preview* /
  *Hide preview* instead of being a toggle that didn't look like one.
- 60 fps (was 30): `okami-preview` optimised in dev builds (its JPEG
  encoding took 21 ms unoptimised, now well under 2), encoding on its
  own thread, two frames in flight, a fixed frame clock. The webview's
  JPEG decoding (wasm) is now the likely limit; not measured, since
  there's no way to run the webview here.

**2026-12-04: the preview resizes from either bottom corner, its shadow
close under it (owner: "resize from either the left bottom corner or the
right bottom corner and make the shallow [shadow] less offset").** From
the left, the window moves left as it grows (its right edge stays), done
before it's laid out, so there's no frame of wobble. Shadow offset 0, 3
(egui's 10, 20), blur 10.

**2026-12-04: the preview's engine under Workstreams (owner: "have the
engine of this helper process displayed under workstreams").** The
binary connects like any engine (okami-vscode's `RemoteClient`), named
`material preview · <material>` so a restarted one replaces the last in
the list; the extension passes its own listening address in
`OKAMI_VSCODE`, so the preview finds the window that started it even on
another port.

**2026-12-05: the preview's networking and JPEG encoding as workstreams
of blocks (owner: "move everything related to networking into a
networking workstream with blocks … your jpeg encoder should be visible
as a block in its own workstream too").** The binary owns the engine;
`Preview` adds only `render`. Agent's choices:
- **network**: one inbox for everything (`Traffic`), since a block waits
  on one inbox at a time; Begin sorts, Parallel reads commands, writes
  events, publishes to VS Code. The blocking stdin read stays a thread
  posting into that inbox (a block mustn't block; okami-io's MIDI inputs
  do the same).
- **encode**: its own Begin rather than `AwaitMail`, which keeps only the
  newest message: every frame must be encoded, or one in flight would
  never be acknowledged.
- The main thread polls commands (1 ms while waiting for an
  acknowledgement): a `MailReceiver` can't be waited on. Still 60 fps.

**2026-12-05: the preview's VS Code connection in the network workstream
too (owner: "What about communication with vscode? That should also be
handled in the network workstream").** The `VsCode` block replaces
okami-vscode's `RemoteClient` (which connects, writes and reads on threads
of its own) with a non-blocking socket served a little each step. Agent's
choices: connecting uses `connect_timeout` of 100 ms rather than a new
dependency for a non-blocking connect (socket2); the extension's address
is local, where it answers at once. The network's Begin now waits at most
50 ms, so the block gets its turn without traffic. Other engines keep
`RemoteClient`.

**2026-12-05: the network thread blocks, and never idles (owner: "It is
fine if the networking workflow blocks"; "the networking thread totally
should block … I don't want the thread to idle").** This replaces the
entry above's non-blocking socket and its 50 ms turns, which woke the
thread 20 times a second for nothing. Now the blocking parts are on a
link thread (`vscode::keep_connected`), as stdin's reading is:
- **Connect:** waiting up to 1 s, then again 2 s after failing or losing
  the connection.
- **Read:** blocked until the host says something.
- **Post:** each event goes into the network's inbox as a `Host` event:
  `Connected` (with the socket, in an `Arc`, since mail is cloned),
  `Heard`, or `Lost`.

The `VsCode` block writes, blocking, with a 2 s write timeout. A write
that fails shuts the socket, so the link thread notices and reconnects.
Begin waits for mail with no time limit. Agent's choice: why reading
isn't done in a step. A step blocked on the socket couldn't be woken for
frames, and a block can wait on one inbox only.

**2026-12-05: every thread but main is a workstream's (owner: "It is
fine if main is not part of the blocks system, but everything else should
be. The preview's network thread should be folded into the networking
workstream. And midi callback should be in its own workstream.").**
Decided with the owner, from the agent's options:
- **Blocking reads get their own workstreams.** This replaces the stdin
  thread and the VS Code link thread in the preview (entries above). A
  thread blocked in a read can't be woken by mail. Windows has no
  portable way to wait on stdin and a socket together. So each read is a
  workstream of its own (`stdin`, `vscode-link`) mailing the one that
  handles it. The alternative was one thread waiting on everything
  (mio, with the preview talking TCP instead of stdin), a bigger change
  in the extension and okami-block.
- **MIDI devices go in a small `midi` workstream.** midir's callbacks run
  on the OS's threads, which nothing lets us replace. Listing and opening
  ports can't go on the audio thread: it allocates, locks and takes
  milliseconds. (The owner asked whether MIDI could live in the audio
  workstream: its event path already does, through `MidiSource`.) So
  `MidiDevices` owns the inputs and hot-plugs them. Each callback sends
  straight to audio, without a hop through the `midi` thread, through a
  `Forwarder` of the block's own outbox, linked by tag. The link
  therefore shows in the graph.
- **`RemoteClient` becomes blocks everywhere** (owner: "Yes, in this
  change"). The runtime, the okami app and the content builder use
  `Inspection`: `vscode` plus `vscode-link`, in the engine they publish.

Agent's choices:
- **`Io::blocking(cancel, work)`.** Without it, a blocked reader
  couldn't be stopped. Its cancel is run by the interrupt, so stopping
  the link shuts its socket. Stdin can't be cancelled portably, so the
  preview doesn't join the `stdin` thread at shutdown: it ends with the
  process.
- **`Io::forward` returns a `Forwarder` kept current by its workstream**
  on every targets change. This is cheaper to build than shared target
  tables, and it's refused on real-time workstreams, since refreshing
  allocates.
- **`WorkstreamThread`** replaces three copies of "step while asked
  until halted": the runtime's, the preview's, and the app's would-be
  copy.
- **The tag lives in okami-io** (`MIDI_IN`), so okami-audio now depends on
  okami-io. The alternative was two definitions of one name.
- **Config change.** `[modules.audio] midi` is gone; it's now
  `[modules.midi] only`. No project used it.
- **The content builder's graph** now shows `vscode` and `vscode-link`
  next to `build`.

**2026-12-05: each block's doc comment is its description in the
details (owner: "add details comments to each block that are displayed at
the bottom of the properties window").**
- **The text is the block type's Rust doc comment**, captured by
  `#[derive(Ports)]` (`Ports::doc`), not a separate string or file. One
  text serves rustdoc and the inspector, and it can't drift from the
  code. The cost: docs are now read by people who aren't reading the
  code, so each starts with a plain sentence of what the block is for.
- Hand-written `Ports` impls (`Phased`, the render and ECS phases) get it
  through `#[derive(BlockDoc)]`, a const, because a derive can't add a
  method to an impl it doesn't write.
- On the wire, `BlockNode.doc` is skipped when empty, so older snapshots
  and hosts still read each other.
- Drawn as a small Markdown subset (`okami-ui/src/doc_text.rs`, no new
  dependency): `egui_commonmark` would be another egui-versioned crate to
  vendor, for the little doc comments use.

**2026-12-05: the VS Code workstreams say which way they talk (owner:
"vscode-link should be vscode reader and vscode should be vscode write").**
- Workstreams `vscode` → `vscode-writer` and `vscode-link` →
  `vscode-reader`, hyphenated like the other workstream names. The blocks
  follow: `VsCode` → `WriteVsCode`, `LinkVsCode` → `ReadVsCode`
  (`AwaitVsCode` stays: it waits for what to write). In the material
  preview's network, the writer's child is labelled `vscode writer`.
- The icons stay (`vscode`, `plug`). Entries above keep the old names.

**2026-12-05: phase blocks are labelled by what they do (owner: "The
names begin parallel and end still give no idea of what the blocks
actually do").**
- A `Phased` child's label is its type in words (`type_words`), or one
  given with `Phased::named` where the type says little (`RenderBegin` →
  `prepare frame`). Better than renaming the types: code still reads
  `RenderBegin`, `root.begin`.
- Keys stay `begin`/`parallel`/`end`: block IDs don't change, so what VS
  Code holds by ID (selection, open lanes) survives. Paths change.
- The phase is still shown, where it doesn't crowd the label: bands in
  the graph, a `phase` row in the details, a `Begin ·` prefix in the
  sidebar.

**2026-12-05: the material compiler as blocks (owner: "rewrite the
material compiler with blocks. Every material node should be a block",
and one graph renderer for the okami graph and the material graph; chose
our own canvas over egui-snarl, node blocks plus one compile block, and
calls as composite blocks).** Design: docs/design/material-blocks.md.
Step 1 built (okami-asset `graph/blocks.rs`). Agent's choices:
- **Checking keeps its API** (`check_material`, `Typed`, error wording
  and order), now done by the blocks, so the inspector and every test
  are unchanged. Checking makes a call one block typed by the signature,
  because the library hands checking only signatures; compiling makes
  it a composite.
- **Errors in the old order** by planning the blocks in the checker's
  walk and sorting their errors by their place in it.
- **Lowering kept, reading terms:** the compile block lowers each node's
  term (key, op, resolved inputs, scope) with the old canonical walk, so
  keys and WGSL can't change.
- **expand.rs removed;** its tests now check the call composites' keys
  (`compile_keys`).

**2026-12-05: one graph canvas (step 2 of the material blocks; owner:
"there shouldn't be two separate graph renderers"; chose our own canvas,
grown from the workstream viewer's, over egui-snarl).** okami-ui
`canvas.rs`. Agent's choices:
- **A viewer trait, not a data model with every look in it:** the canvas
  places and sizes nodes, rows, pins and wires, handles pan, zoom, drag,
  click and menus; a `CanvasViewer` draws each part's content. The two
  views differ most in content (interfaces vs typed values, swatches,
  textures), so that part stays theirs and the rest is shared.
- **Sizes from the last frame, with a discarded pass when one changes**
  (`request_discard`), as egui's own grids do: rows lay out from both
  edges, so the width must be known first, and nothing flickers.
- **The workstream viewer unchanged:** its layout's sizes are each node's
  minimum, and it keeps drag-to-pan; checked by comparing screenshots
  before and after byte for byte (the new `screenshot` example).
- **egui-snarl optional** (the patch editor's feature): the webview no
  longer compiles it. Moving the patch editor onto the canvas, and
  dropping snarl, is still open (design §4).


**2026-12-05: the material inspector from the block graph (step 3 of the
material blocks).** Agent's choices:
- **The blocks beside the authored graph, linked by path,** rather than
  drawing the blocks as the material graph (design §3's proposal): the
  authored view shows what isn't a block (swizzles, per-use constants
  with swatches, parameters per reader, comments) and saves places in the
  file's terms, so it stays; selecting a node shows its block's details,
  and a Blocks tab shows the whole compile workstream on the same canvas.
- **The `for_each` tail block is labelled `next run`** (was `next`): a
  body's node named `next` had the same path, and paths are how nodes
  find their blocks. Labels with a space can't clash with node ids.

**2026-12-05: the `okami` desktop app and its patch editor removed (owner:
"Can we just get rid of it and the okami desktop app?").** The app
(`crates/okami`: an eframe window with the audio patch editor, audio out
and MIDI) was the only user of okami-ui's `PatchEditor`, and the patch
editor the last user of egui-snarl. Removed: the crate, `patch_editor.rs`
and okami-ui's `patch-editor` feature, the vendored egui-snarl and
egui-scale. Agent's notes:
- **What still covers it:** playing from a keyboard is an engine
  project's `audio` module (`[modules.audio] patch = "synth"`) with the
  `midi` module; `cargo run -p okami-audio --example play` plays the test
  synth without a project. `AudioEngine` and its node kinds stay.
- **Lost:** wiring an audio patch by hand while it plays. A patch editor,
  if wanted again, would be a view on the one graph canvas (with wiring,
  which material editing will want too), not snarl.
- **Clippy is whole again:** the vendored snarl's known clippy error is
  gone with it, so `cargo clippy --workspace --all-targets` runs clean.

**2026-12-05: the inspector's layout reset in one go, and its edits
saved only with Ctrl+S (owner: "sometimes some of the nodes move and then
a second later the rest of the nodes move"; "make it so that it doesn't
save automatically. Just if the user uses control+S").** Agent's notes:
- **The glitch:** a reset forgot the graph's `[layout]` but not each
  node's inspected `position`, so those nodes stayed until the saved
  file was inspected again. The reset forgets both.
- **Unsaved edits are the document's,** not a store of the webview's:
  edits go into the editor's `TextDocument` unsaved (VS Code's dirty dot,
  undo and Save All keep working), Ctrl+S in an inspector saves it and
  the function files it changed. The inspection is of the file on disk,
  so the view draws places and comments from the edited text and follows
  its changes (`text` messages).
- **Comments too:** they went through the same save, and saving only
  some edits on Ctrl+S would surprise.

**2026-12-05: undo and redo in the material inspector (owner: "implement
undo and redo for the material editor").** Agent's choices:
- **The inspector's own history, not the document's undo:** its edits
  can change function files too (moves in a function's graph), which the
  inspected document's undo can't reach, and the history should hold only
  what was done in the inspector. Each entry is a file's text before and
  after, replayed as an `edit` that checks the text is still as held.
- **Keys through the extension:** Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y are
  keybindings of the inspector (`activeCustomEditorId`), which post
  `undo`/`redo` to its view, as Ctrl+S does; the view doesn't read those
  keys itself, so VS Code's handling and egui's can't both act on one
  press. A text field being typed in keeps its own Ctrl+Z.
- **A change from elsewhere ends the history** (the entries' texts no
  longer match), rather than trying to merge with it.

**2026-12-05: keyboard shortcuts pass from the webviews to VS Code (owner:
"the control+Z key binding doesn't work").** eframe's web runner stops
the propagation of every key event by default, so VS Code's webview
script, which forwards keys to the workbench's keybindings, never saw
them. Agent's choice: let through only keys held with Ctrl or Cmd
(`host_shortcut`), so shortcuts reach VS Code while plain keys (typing,
arrows, Tab) stay in the view as before.

**2026-12-05: the scene editor (owner: "start building a scene editor in
vscode … an engine running in a helper process"; asked: the viewport a
tab in VS Code, edits to the scene file, the game paused, first slice
tree + properties + viewport, add/remove/reparent, move gizmo).** See
design/scene-editor.md. Agent's choices for the helper:
- **The project's own program in editor mode** (`okami_editor::main` in
  the app, `OKAMI_EDITOR`), not a separate binary: only it registers the
  game's components, and those are in the scene files.
- **A world on the helper's main thread**, not a sim workstream with an
  editor block: paused, there are no sim steps to run, and loading,
  moving and reading positions become direct changes. The sim module is
  still configured (the game's setup registers its components), its
  workstream dropped.
- **The scene spawned straight from the text** (`spawn_into`, file
  order = protocol index), not inserted as a generated `Scene` asset.
- **The scene's cameras removed** in the editor's world rather than a
  new "active camera" component in the renderer: the editor's need, kept
  in the editor.
- **`OffscreenTarget::resize`** rather than a new render workstream per
  size: a new one wouldn't have the assets already mailed to the old.
- **okami-preview's network and encode shared**, events as ready-made
  JSON lines, so only the command reader is generic.
- **The gizmo drawn on the CPU** over the read-back frame: no renderer
  change, always on top, and the helper already has the pixels.

**2026-12-05: the scene editor tab (step 2).** Agent's choices:
- **VS Code's own undo and save** (edits as `WorkspaceEdit`s of the
  document), not a history of the view's own as in the material
  inspector: the scene file is the only file the scene editor changes.
- **A plain HTML page**, not the WebAssembly app: the tab only shows
  frames and sends the pointer; the tree and the properties are VS Code
  views (steps 3–4).
- **The helper runs while the tab is open, hidden or not**, unlike the
  material preview (stopped while hidden): starting it again means
  loading the whole scene, and idle it sends two frames a second.

**2026-12-05: rotate and scale gizmos (owner: "please make scale,
rotate, and translate widgets").** Agent's choices:
- **One gizmo, three modes** switched from the tab's toolbar and W/E/R
  (the common 3D-editor keys), not three gizmos at once: fewer handles
  over the scene to tell apart.
- **Move and turn along the world's axes, scale along the entity's
  own:** scaling is only along the entity's axes (a world-axis scale of a
  turned entity would shear it, which a `Transform` can't hold).
- **Rotation written as `rotation_degrees`** (Euler XYZ, what the
  importer reads), replacing a quaternion `rotation`: readable, and what
  hand-written scenes use.
- **`moved` carries only what changed** (optional fields): the file's
  other lines stay as written (a hand-typed `scale = 2` isn't rewritten
  by a move).
- **A drag works from the transform at its start**, not by increments:
  no drift, and a turn past 360° comes out right (the swept angle is
  summed).

**2026-12-05: entities in the Properties view (owner: "when I select an
object, I get a property window view of its components").** Agent's
choices:
- **The model read from the text by the extension** (`entityModel`), as
  the Scene panel's tree is, not sent by the helper: it's right before
  the helper is up, and the file is the truth.
- **An entity view of its own** (`entity.rs`), not the content
  inspector's `PropertyInspector`: that one is for layered settings (a
  value inherited until its pencil is clicked); an entity's values are
  all simply in the file. Editors are picked by value, as there are no
  schemas yet; vectors and colours are new here.
- **Values drawn at once, written on a pause** (400 ms): a drag is one
  undo step, and the viewport follows it.
- **Undo in the Properties tab is the scene file's** while a scene is
  followed, not the shared history (which is the content browsers').

**2026-12-05: asset fields, the scene icon (owner: asset links shown "like
the display in the content browser", clicking "should bring up a
mini-content browser drop-down (based on the same code please)", drag and
drop from the content browser; no components in the Scene panel; scenes
an icon like the materials').** Agent's choices:
- **The content browser's tile, listing and breadcrumb moved to
  `assets.rs`**, used by both it and the picker, rather than the picker
  embedding a whole `ContentBrowser` (which carries settings, undo,
  imports, renames).
- **What's an asset, by value:** a text naming a file in the content
  folder (or shaped like a path); the picker offers files of the same
  kind by name (`kind_of`), as there are no component schemas yet.
- **A native HTML drag** out of the content browser (the canvas made
  draggable while the pointer is down on a file tile): the only way a
  drag crosses from one webview to another. It carries the browser's
  root, so a file from another project's content is refused.
- **The listing reaches the Properties view as its source's context**,
  sent when the scene is followed, not inside every entity message
  (which goes on each keystroke).
- **A component's enum fields are found by reading it from a probe
  deserializer** (`okami_ecs::field_choices`), not by a schema derive:
  serde's derive already names the fields and the variants as files
  write them (renames applied), so every registered component gets
  drop-downs with nothing added to it. Owner asked for a drop-down for
  a sprite's `billboard`, 2026-12-05.
- **The processes a panel starts talk to the Workstreams view on their
  pipes, not a socket** (owner, 2026-12-05: "Could we do stuff through
  stdin/stdout?"). The helper had connected twice (its network's
  `vscode-reader`, and its runtime's `Inspection`, because
  `OKAMI_VSCODE` beat `config.vscode = None`). Now: `hello`/`snapshot`
  lines on stdout once asked (`WriteInspection`), a piped session in
  the extension, no `OKAMI_VSCODE` passed, and `Project::without_vscode`
  for the helper. One channel per process, no reader workstream, and a
  session that can't outlive its panel. A game run on its own still
  connects over TCP (`Inspection`).
- **The helper is blocks, run by `Runtime`** (owner, 2026-12-05: "Isn't
  there a way to bring this into blocks?", then "Do both."). Its main
  thread had drained the commands, stepped render by hand and drawn the
  gizmo, so the graph showed `commands → host`. Now an `editor` module
  adds an `editor` workstream (`AwaitEditor` → `EditScene` +
  `DrawGizmo`) and a `render` workstream ending in `Readback`, each on a
  runtime thread; the main thread only publishes snapshots. Agent's
  choices: **one frame in the renderer at a time** (so the overlay drawn
  over a frame is the one recorded with its delta, and a resize happens
  between frames); `Io::wait_any` rather than funnelling the three
  inboxes into one `Traffic`-like enum (each keeps its own type and
  sender); the sim **`paused`** setting rather than taking its
  workstream out after configure; stdin still not joined. `Session`
  stays as the same pieces stepped by hand, for the gizmo tests.
- **The network's blocks say what they do** (owner, 2026-12-05: "some of
  the block names in networking are not clear enough"): `AwaitTraffic` →
  `AwaitMessages`, `Network` → `HandleMessages`, `ReadCommands` →
  `ParseCommands` (it parses lines stdin's reader already read),
  `WriteInspection` → `DescribeEngine` (the engine's structure for the
  Workstreams view), `WriteEvents` → `WriteStdout` (it writes every
  line, not only events); the children labelled `parse commands`,
  `describe engine`, `write stdout`, and the ports after what they carry
  (`received_lines`, `stdin_closed`, `lines_to_write`,
  `newest_snapshot`, `error_lines`, `snapshot_requested`,
  `protocol_lines`). The message type `Traffic` → `NetworkMail` (owner:
  "Message is too generic"; the workstream keeps the name `network`).
- **A hidden material preview is paused, not stopped** (owner,
  2026-12-05: clicking a workstream of the preview opened a graph that
  "just says Waiting for okami…" while Workstreams went blank). The graph
  opens in the inspector's editor group, hiding its tab, and a hidden
  tab stopped its preview, ending the piped session. Now the panel holds
  the hidden tab's frames (`HeldFrames`): unacknowledged, they stop the
  drawing as backpressure already did, and the process (and its
  session) lives until the tab closes. Replaces "stopped while hidden"
  from 2026-12-04. A piped session ending now tells its open graph
  (`disconnected`).
- **The material preview is blocks too** (owner, 2026-12-05: "Yes.
  Please do this, and in the future -- I want everything to be in
  blocks where I can verify the structure of your code"; now a rule in
  AGENTS.md). Its main thread had drained commands (`commands → host`),
  counted unsent frames (`unsent → host`), stepped render, watched the
  files and posted frames and assets through `MailSender`s (not shown in
  the graph at all). Now a `preview` workstream (`AwaitPreview` →
  `PreviewMaterial`) and `render` on its own thread, as the scene
  editor's helper; `Viewport`/`Readback`/`add_render` moved from
  okami-editor to okami-preview (`viewport`) and shared. Agent's choices:
  the assets go through the block's twelve outboxes, linked by the
  uploader's tags, as `Forwarder`s (`AssetMail`), because the importers
  mail from inside a compile; a material that fails to load at the
  start is tried again when its files change (before, the preview had
  to be restarted); `tests/app.rs` asserts no mail link leaves the
  engine, as `editor_helper.rs` now does.
- **Asset graphs, step 1: texture graphs** (owner, 2026-12-07: "expand
  the scope of the material editor to create a programmatic content
  creator … Let's begin with textures … the content system should be
  smart and avoid duplicates like it does for the shader generation
  system"; design/asset-graphs.md). Agent's choices: **one graph format
  with a `domain`** (`graph::Domain`: a shader kind, or `texture`), so
  textures share the ops, functions, checker, compiler, inspector and
  preview with materials; **`.texture.toml`, read by the
  `TextureImporter`** (one loader per asset type; told from a picture by
  its bytes); **baked on the CPU** by the material evaluator, rows in
  parallel (the same bytes on every machine, so one file can serve every
  graph making it, and the builder needs no GPU), not on the GPU;
  **dedupe like shaders**: `@textures/<key>.ktx2` keyed by the canonical
  text, the parameters' values and the settings, the graph's own output
  a **redirect** every loader follows (a new, general mechanism: a mesh
  graph will use it); the graph's `size`/`srgb`/`mips` are its own
  (`textures.toml` settings are for pictures); colours linear, encoded
  to sRGB when `srgb`. okami-asset is `opt-level = 3` in dev builds
  (a 512² bake: 2.7 s → 0.35 s). Not yet: `sample` in a texture graph,
  sharing the GPU texture between two graphs that make the same one,
  tileable noise.
- **Texture graphs work a texture at a time** (owner, 2026-12-07: "can
  we have texture graphs operate on the scale of textures, rather than
  pixels? Blocks that take in textures will spit out other textures";
  then chose texel-wise ops and functions run per texel beside
  whole-texture ops, and **a resolution per node**, relative to its input
  or the graph, over one size per graph). Replaces baking the compiled
  graph per texel from earlier the same day. Agent's choices: checked as
  a material, then planned (`plan_bake`) and built as a phased
  workstream, a block per node in the Parallel phase; per-texel work
  through the material evaluator (`apply_op`; a function compiled once
  as a one-call texture graph with free outputs, its inputs as slot
  values per texel); f32 textures between nodes, 8-bit at the end;
  `lookup`, `blur`, `autolevels`, `height_normal` as the first
  whole-texture ops, refused in materials and per-texel functions; a
  texture parameter's picture as an input (`sample`), read through the
  compile context so changing it rebuilds; the key is the plan's
  canonical text (sizes included). The inspector shows the bake's
  blocks.

- **A texture graph makes a texture per output** (owner, 2026-12-07:
  "one of these asset graphs should be able to spit out multiple
  textures, as it will often be the case that we will generate albedo,
  normal, metallness, roughness etc."). Agent's choices: a texture
  graph's `[output]` names are free (no more `color`/`opacity` pairing:
  a vec4 carries its alpha), at least one; `[textures]` gives an output
  its own `size`/`srgb`/`mips` over the graph's (a normal map `srgb =
  false` beside a colour albedo); each output is deduplicated on its own
  (its key the canonical text of only the nodes it reads), so a shared
  node is baked once per graph and a texture once per project; the
  graph's own output is a redirect with a line per output, and a path
  names one after a `#` (`textures/rock.texture.toml#normal`, the general
  "part" of a redirect: a mesh graph can use it); the bare name loads
  `color` or the only output, otherwise it's an error listing the parts.
  The preview shows a labelled card per output. `rock_normal` became
  `rock` (albedo, normal, roughness).
- **The texture preview and graph, for several outputs** (owner,
  2026-12-07): a dropdown in the preview picks *All outputs* or one
  (`show { output }`; `loaded` lists the outputs); the texture fills the
  preview (the camera placed for the cards' width); the preview window
  starts at 0.3 of the graph view's shorter side; a texture graph's
  outputs are a node each in the graph view ("I don't want to hardcode
  specific texture types"), laid out in the last column, placed in
  `[layout]` as `output:<name>`. The file format is unchanged: still one
  `[output]` table with any names. Also fixed: a texture graph's node
  blocks are found under `bake/`.
- **The material inspector's block details are in the Properties tab**
  (owner, 2026-12-07: "move the properties window out into the
  properties window in its own vscode tab"). The inspector's side panels
  (beside the graph, and in Blocks) are gone; the inspector is a source
  of the Properties view as a compute graph is (`block { engine, block }`,
  the inspection's blocks), so the graph and Blocks get the whole width,
  and a link's other end clicked in Properties selects that block in the
  inspector's Blocks tab.
- **A node's value in the preview** (owner, 2026-12-07: "view the
  outputs of individual nodes in the preview ... see everything along the
  process"; "also do this for materials"). The preview's dropdown has
  *Selected node*: it follows the node selected in the graph. A texture
  graph shows what the node made (the bake keeps every node's textures,
  shared `Arc`s, so switching nodes doesn't bake again). A material is
  compiled again with the node's first output as its colour
  (`graph::view_node`: a number grey, a vec2 red/green, a vec4's rgb;
  the shape kept: vertex outputs, `discard`, a sprite's or text's
  opacity; a mesh made opaque) and drawn on the same stand-in scene, so
  it's what the value looks like on the surface, unlit. Only the file's
  own nodes (not inside an expanded function). The graph's hint line
  went (owner).
- **A node is previewed from its right-click menu, computed then**
  (owner, 2026-12-07: "in the right click drop down menu, we have a
  preview option and this previews the node and computes it on the
  fly"). It replaces the dropdown's *Selected node*: selecting a node
  no longer changes the preview; right-click → *Preview* does (and turns
  the preview on if it was off). A texture graph no longer keeps every
  node's textures from each bake (`bake_all` is gone): the previewed
  node is baked on its own, it and the nodes it reads
  (`BakePlan::bake_node`), so a full bake keeps only its outputs and a
  node costs only its own part of the graph. A split output's node
  previews that output alone. Materials were already compiled on demand.
- **The selected node is previewed in the Properties tab** (owner,
  2026-12-07: "show this in the properties window when I select a
  node"). Selecting a node on the inspector's Graph tab previews it over
  its block's details, computed then as right-click *Preview* does. It
  is a second `okami-material-preview` per inspector (the *node preview*),
  not the live preview's process: the floating preview keeps showing the
  whole material while the Properties tab shows the node, and the
  process needed nothing new (`show { node?, output? }`). It starts at
  the first selection and stays until the inspector closes, so the next
  node shows at once; frame pacing makes an unshown one wait, not draw.
  Right-click *Preview* stays, for the big window.
- **The live preview moved into the Properties tab** (owner, 2026-12-07:
  "Could we just move the preview window into the properties panel?").
  It replaces both the floating window over the graph and the second
  process that previewed the selected node there: one process per
  inspector again, its frames in the Properties tab over the selected
  block's details. It shows the material (or the dropdown's output), and
  the selected node while one is selected (`LivePreview::pin`). The
  right-click *Preview* item went with the window (selecting a node does
  it), and the header's *Show/Hide preview* (nothing to hide over the
  graph). It runs while the inspector is open and waits while the tab
  shows something else.
- **No undo/redo buttons** (owner, 2026-12-07: "Get rid of the undo and
  redo buttons everywhere"). The Properties tab's, the content browser's
  toolbar icons and the material inspector's graph toolbar buttons are
  gone; undo and redo are the keys (Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z or
  Ctrl+Y) and the okami: Undo / Redo commands. The history labels that
  only fed the buttons (`history { undo?, redo? }`) are no longer sent.
- **A spinner while the preview computes; nodes inside functions
  previewed** (owner, 2026-12-07: "make the preview do a spinning loading
  circle while it is computing something"; "I can't preview things in
  functions"). The process says `working` before a bake or compile and
  `done` after (mail is pushed to the network workstream at once, so the
  event goes out while the bake runs); the Properties tab dims the frame
  under a spinner until then. A node inside a function is previewed as
  its call computes it, `call/node`: `graph::inline_call` replaces the
  call by the function's nodes (renamed `call__node`, its inputs the
  call's or the defaults, reads of its outputs rewired), for materials
  and texture graphs alike, so nothing else had to learn about calls. A
  function file inspected on its own still has no preview: there is no
  call to give its inputs.
- **Scenes made of generators** (owner, 2026-12-07; design draft in
  docs/design/scene-generators.md): a scene holds generator graphs,
  each making textures, materials and meshes; generators read each
  other's outputs; no standalone generated assets; prefabs (scenes)
  placed into levels. Owner's choices: generators inline in the scene
  file; one generator may mix kinds from the start; a scene may name
  another's outputs by path and part; placement parameters designed now,
  built later.
- **Scene generators: references `#generator.output`; entity generators
  later; baked values reach a shader only as textures** (owner,
  2026-12-07, G10–G12 of scene-generators.md). The last is the strict
  rule ("A"): a material reading a baked node directly is an error saying
  to make it a texture output and sample it, so every texture a shader
  reads is visible with its size and uv. A hidden automatic texture (or
  compiling what can run in a shader) may come later.
- **Generators live in `.gen.toml` files, not inline in scenes** (owner,
  2026-12-07, G13 of scene-generators.md, replacing G6): `A.gen.toml`
  beside `A.scene.toml` is the scene's (its `#gen.out`); one without a
  scene is a library named by path; `[parameters]` live there. Other
  files' outputs are named by the `.gen.toml`'s path (not the scene's),
  so a part always names one file of one kind. The agent kept `scene.<name>`
  for parameters (a placement of the scene sets them).
- **Step 1 checks before anything builds** (agent, 2026-12-07): each
  output is split into the graph that makes it and checked with the
  existing material check, so build and editor reuse one checker; the
  whole-texture refusal (the compiler's) is checked early for materials;
  a mesh is a primitive with numbers until mesh graphs come.
- **Every generated asset is a generator's output; one viewer for all**
  (owner, 2026-12-07: "convert everything to a generator? No more
  standalone materials or generated textures … use a unified single
  viewer for all of these generated asset types"). The material,
  texture-graph and mesh source kinds are gone; content builds each
  output of a `.gen.toml` into a shared file by what it computes. The
  agent's choices: the inspector shows **one output at a time** (picked
  in its header) rather than a whole generator as one graph, because
  each output's graph is what's checked, compiled or baked (its blocks,
  shader and errors are that graph's), and the view and its editing
  (places, comments) stayed as they were, only saved into the
  generator's tables; the preview shows whatever the inspector shows (its
  own output dropdown removed, so there's one picker), a mesh standing
  in a neutral clay; a node only another output of its generator reads
  is previewed as that output reads it. A broken generator doesn't hide
  the others in the inspector (`split_partly`). A scene value naming an
  output (`#cube.mesh`) is edited as text for now: the asset picker
  lists files, not outputs.
- **A mesh output is a graph, built a block per node** (owner,
  2026-12-07, asking why meshes had no blocks and typed `?`: "Do both").
  Mesh outputs had been read straight into a `MeshSource`: no types, no
  blocks, sizes only literal numbers. Now the op table has a `mesh` type
  and the primitives as ops (some inputs with defaults, a first for
  built-in ops), a mesh output splits into a graph of domain `geometry`
  like a texture's, checked by the same checker, and `graph::plan_mesh`
  builds it as a workstream (`start` → `build` → `done`, a block per
  node, as the texture bake). Neither `mesh` nor `geometry` is
  declarable (kept out of `Type::ALL` / `Domain::ALL`), so no parameter,
  function signature or material can be one. A mesh's file stays keyed
  by its bytes (two graphs making the same mesh share it). Not yet: mesh
  ops beyond primitives, meshes reading textures or calling functions.
- **A scene's generators are in its `.scene.toml`** (owner, 2026-12-07:
  "let's move .gen.toml back into .scene.toml (we will still allow
  .gen.toml files, they will just compile into a folder of items, as
  they already do)"), reversing the companion `A.gen.toml` of G13. A
  scene is built twice, by the scene importer (its entities) and the
  generator importer (`Importer::HOSTED_IN`, to `main.scene.toml.gen`),
  rather than the scene importer building generators itself: each
  importer keeps its one job, the generator build's redirect and
  loading stay as they were, and each rebuilds only when its part of the
  file changes (the generator node's checksum is the file without its
  entities), so moving an entity in the scene editor doesn't re-bake
  textures. Generators are written after the entities; the scene
  panel's entity ranges stop at any other table, since the inspector's
  TOML edits add tables at the end of the file. In VS Code a scene
  stays the scene editor's; its generators open in the inspector as an
  option (`okami.sceneInspector`).
- **Thumbnails are a program of okami-preview's, run after the build**
  (2026-12-07; owner picked "Builder and VS Code" and "Engine parts
  only"). Asked for as a step of `okami-content-builder`, they're
  `okami-thumbnails` instead: drawing needs the renderer and the
  preview's stand-in scenes, and okami-preview already depends on
  okami-content (the builder can't depend back). VS Code runs it on the
  build terminal's next line, so it still happens on every VS Code build
  and never in the app's startup build or the tests. Scenes are drawn
  from the compiled content with the engine's components only (a game's
  are skipped), as the owner chose; outputs by the preview, so a
  thumbnail is what the inspector shows.
- **The content browser draws its own thumbnails** (2026-12-07). Run
  on the build terminal's next line, they only came after a VS Code
  Build, so content built any other way (the app's startup, the tests,
  a build before the extension knew about them) had none, and the owner
  saw no thumbnails. Now the browser runs `okami-thumbnails` as a child
  process whenever the folder it shows is built and its index is older
  than the build manifest (checked when it opens and when the manifest
  changes); the terminal line is gone, so two runs never write the same
  files. Double-clicking a scene goes inside it and opens it in the
  scene editor (owner's request); a library only goes inside.
- **An example's content is built where its own app builds it**
  (2026-12-07). The okami source folder is a project in VS Code, and an
  example's `content/` is one of its content folders, so the extension
  looked for its build in `enso-rs/target/crates/…/content`, where only
  VS Code's Build wrote. The app, the scene editor and the tests build
  into the example's own `target/content`, so the content browser saw
  nothing built and drew no thumbnails. Now a content folder directly
  in a folder with an `okami.toml` is built to that project's
  `target/content` (`projects.outputRel`), one rule for the build
  command, the browser, the inspector and `okami-thumbnails`.

**2026-12-08: animation tracks and the Timeline (owner: tracks on any
float/vec/Transform field, Blender-like, looping or not; seconds, the
game controls them; in the `.scene.toml`; constant/linear/bezier; the
Timeline in the bottom panel beside Content).** Agent's choices (design:
design/timeline.md):
- **Rotation keyed as `rotation_degrees`, per axis** (Blender's Euler
  channels), not quaternions the short way: 0 → 360 is a whole turn, so
  a spin can be keyed.
- **`okami-animation` is serde only**, shared by the runtime, the editor
  helper and the WebAssembly Timeline: one sampler everywhere.
- **The game's track commands apply after the step's advance**, so a
  track started or sought shows that time the same step.
- **`TrackControlLinks` (a late block) instead of a tag** for the game's
  `Out<TrackControl>`s: a tag allows one provider (`AmbiguousTag` with
  several) and warns in every game that has none.
- **Track edits are made by the extension (sceneText.js), not by the
  Timeline's WebAssembly** as first proposed: keying from Properties and
  from the gizmo must work with the Timeline closed (VS Code resolves a
  webview view only once shown), and every other scene edit is made
  there. The Timeline reads the text and asks for edits by kind, naming
  the track's entity and field so a stale edit is refused.
- **An animated field's edits are keyed at the playhead** (Properties,
  gizmo) rather than changing the base, which the tracks would hide.
  Properties still shows base values (open question in the design).
- **The playhead is per scene editor**, kept by the extension; playing
  runs in the Timeline (it wraps after the longest track's end).

**2026-12-08: the examples' motion as tracks (owner: "rebuild all of the
examples that require moving things with timelines instead").** Agent's
choices:
- **Rings turn as a parent** (`ring`, `lamps`, `orbs`, …: one linear
  `rotation_degrees` track) with each thing placed in it by the file,
  rather than every thing keyed around a circle.
- **Closed loops are smooth** (`Track::seamless`): needed for circles and
  bobs keyed as cycles, and what an animator expects of a loop.
- **Periods rounded** (8 s, 30 s, …) from the old formulas' rates: a loop
  must close on a whole turn; the golden images changed (each reviewed).
- **What tracks can't key stays in code:** material parameters, a
  skeleton's pose, the notes' melody and spawned sparks.
- **Animated components that name assets are made in their scene's
  load context**, kept by the `Animator`: keying `MeshDraw.color` from
  Properties failed to load ("read with no LoadContext entered").

**2026-12-08: several animations per scene (owner: "We should have the
ability to have more than one animation. The animations might have
different lengths", "You will also need a way to specify looping or not";
answers: loops on animations only, the frame rate in the scene file).**
Agent's choices:
- **`[[animation]]` tables, and `animation = "…"` on each track** (default
  `main`), rather than tracks nested in their animation: tracks stay flat
  tables that sceneText.js edits a table at a time, and a file of tracks
  without animations still reads (all `main`).
- **A track's `name`, `loop`, `autoplay` and `length` are gone** (refused:
  `deny_unknown_fields`): an animation has them, and `TrackControl` names
  animations.
- **`[timeline] fps` is read and checked by the runtime, then dropped**:
  it only sets the editor's snapping and frame ticks; keys stay seconds.
- **The Timeline's animation is the scene editor's** (beside its
  playhead): the helper draws only that one (the rest at the file's
  values), and Properties and the gizmo key into it. After a scene is
  first shown, the view picks; it only follows the extension when its
  animation is gone, so a message in flight can't flip it back.
- **Snap is the view's** (on by default, not saved): Shift inverts it.

## 2026-12-09: A Transform is one track; rotations slerp; gizmo snapping

- **One track per `Transform`** (owner: "Transforms are only one track"):
  `field = "Transform"`, each key holding any of `translation`,
  `rotation_degrees`, `scale`. Asked whether every key holds the whole
  transform, the owner chose **only the parts it animates**, so a bob in
  one animation and a turn in another still combine. Keys may differ in
  parts (each part plays over the keys that have it), so keying a move at
  a time with only a turn doesn't invent values.
- **Rotations as quaternions** (owner: "slerp, not interpolation of the
  Euler angles"): linear slerps, bezier is a cubic Bézier on the sphere
  with handles from the neighbours' angular velocity. The cost: a turn
  over 180° between two keys can't be said, so keys differ by at most
  180° per axis (checked) and the examples' spins are keyed every 90°.
  Tools write new Euler degrees near the neighbouring key so they never
  trip it.
- **Gizmo snapping on by default**, Ctrl/Cmd inverting it (like the
  Timeline's Shift), increments in the scene editor's toolbar.
- **Timeline keys are all diamonds** (owner); interpolation is shown
  between keys instead.

## 2026-12-09: Properties shows the fields a file leaves out

- The owner asked why an animated `Camera.eye` didn't show: Properties
  read only the file's text. The helper now sends each component's
  defaults (`ready { defaults }`), and fields the file doesn't write are
  shown dimmed with them.
- **Defaults are written in file form, registered per component**
  (`ComponentRegistry::set_defaults`), not taken from `Serialize`
  everywhere: `Transform`'s file form (`rotation_degrees`) differs from
  its struct, and draws name assets that have no default. Types whose
  `Serialize` matches their file form (`Camera`, `Light`, a game's)
  derive them (`add_with_defaults`). Hand-written ones are tested against
  the types' `Deserialize`.
- A component with no defaults registered shows only what the file
  writes, as before.

## 2026-12-09: Several passes per kind; picking is an ID pass on demand

- The owner wants subrenderers to draw more passes later (depth
  pre-pass, shadows) and asked whether entity IDs are such a pass: yes.
  Passes may look through other cameras (the owner: a shadow pass looks
  from its light), so the camera belongs to the pass and the prepared
  instances to the kind (design/render-passes.md).
- ID and colour as two targets of one pass was weighed: one draw, no
  extra frame, but every material needs a main+id pipeline, transparency
  can't be cut out of the ID alone, and only the editor gains. The owner
  chose a separate ID pass, run only on a click; it is the coverage
  variant (needed for depth and shadows anyway) plus one output.

## 2026-12-09: A kind's draws are a list of commands, not a render bundle

- Step 1 of render-passes.md split each kind's block into a prep block
  and the passes that draw it. The prep block's output can't be a
  `wgpu::RenderBundle`: a bundle is recorded for fixed target formats
  (colour + depth), and the ID pass draws into `R32Uint`, a depth
  pre-pass into depth alone. So it's a `DrawList`: the commands (pipeline,
  bind groups, buffers, draws) as data, replayed by each pass into its
  own render pass. wgpu 30's handles are reference-counted, so the list
  holds clones and needs no lifetimes.
- A list never sets group 0: each pass binds its own globals (camera)
  before replaying it. Pipelines carry their material's key so a pass can
  swap in another variant of the material's shader (step 2).
- Kept the example names (`mesh_pass` ...) and golden images: they show
  one kind each, drawn by `MainPass`.

## 2026-12-09: Shader variants are entry points of one module

- Step 2 of render-passes.md. The coverage and ID variants are
  `fs_coverage` and `fs_id` written beside `fs_main` by the material
  compiler, not separate compiles: one module, one `vs_main`, so every
  pass places vertices identically by construction, and a variant is just
  a pipeline (entry point, targets, the `okami_cutoff` override).
- The cut-off is an override constant because blend lives on the
  material (its pipelines), not in the shader.
- An instance's `entity` is the entity's index + 1 rather than an index
  into a per-frame table: the prep blocks run in parallel (one table
  would need sharing), and the render world uses the sim's entity ids,
  so the index resolves there. Generations stay out of shaders.

## 2026-12-09: The ID pass answers in the step that drew it

- Step 3 of render-passes.md. `IdPass` copies back only the squares asked
  about and waits for them in its step (mapping + `poll`), instead of
  answering a frame later: a click is rare, the wait is milliseconds, and
  the answer then belongs to the frame the asker saw. Tests and the editor
  get it from one step.
- The render workstream steps only on a delta (`AwaitDeltas`), so an
  asker mails an empty delta with its request rather than the ID pass
  waking the workstream itself: Begin's waiting stays one inbox.
- `Picked` carries the read square (`IdRegion`), so a test can draw the
  whole ID image as a golden image (entities coloured by first
  appearance, since entity IDs come from a process-wide allocator).

## 2026-12-09: Clicks pick in the scene editor; the view turns only past 4 px

- Step 4 of render-passes.md. A left press off the gizmo is a click until
  it moves 4 px; the view doesn't turn before that, so a click never
  nudges it. The pick request rides with the next frame's delta, since the
  render workstream steps only on deltas; an answer a frame late is fine
  for a click.
- A picked entity inside a nested scene selects the file's entity that
  holds it (the file is what the editor edits).
- The editor's integration test stays one test (one `Session` per
  process: the registries are global); picking is a part of it.

## 2026-12-10: Debug drawing is mail, collected by a drained input

- Owner: immediate-mode debug 3D (points, lines, triangles, like im3d),
  submitted every frame rather than stored, with an aggregator collecting
  every block's (design/debug-draw.md).
- **Mail, not the ECS:** a drawing lives one frame, so it never enters the
  sim's world or a `RenderDelta` (which carry only changes and are never
  skipped). The sim mails it every step, empty too; the renderer draws
  the newest and may skip older ones, unlike deltas.
- **The aggregator is a drained input linked by a late block**
  (`CollectDebugDraw` + `DebugDrawLinks`), like `TrackControl`: game
  blocks write an untagged `Out<DebugDraw>`, any number of them, and
  start every step empty.
- **Same step as the scene:** the drawing is sent in the sim's Parallel,
  before End's delta, and mail goes out when sent; the renderer's
  `AwaitDebugDraw` runs after `AwaitDeltas` and takes it with a
  zero-timeout `wait` (a step counts its inbox budgets when it starts).
  No frame of lag, and Begin still waits on one inbox.
- **Fixed pipelines in the `DrawList`** (`Command::Fixed`): debug drawing
  isn't a material, so it has no coverage or ID variant; only the main
  pass draws it, and picking ignores it.
- **The scene editor's gizmo is debug drawing** (owner, 2026-12-10:
  "move the implementation of the widget to this immediate mode
  renderer"): `Gizmo::debug` replaces the CPU canvas over the read-back
  pixels, so `DrawGizmo` and `Overlay` are gone (`SendFrame` passes the
  frame on). Its hit-testing stays on the CPU, in the same pixels; the
  drawing is sent before the delta, so a frame and its gizmo match as
  before. Boxes needed square points (`DebugLayer::square`, a negative
  size to the shader, so the vertex layout didn't change).
- **Screen-space sizes, linear interpolation:** lines and points are
  pixel-sized quads; the distance across is `@interpolate(linear)`, since
  perspective correction thinned a line running towards the camera.

## 2026-12-10: State machines for scenes (design/state-machines.md)

- Owner: a scene has top-level state machines whose states and
  transitions play its animations; scripting later decides when they
  change; for now a tool to edit them and preview transitions. Owner's
  choices: states play animations, transitions blend over a duration,
  named triggers (or on finish), a bottom-panel tab on the graph canvas
  ("reuse the graph viewer functionality you built for other tools").
- **Flat tables in the scene file** (`[[machine]]`, `[[state]]`,
  `[[transition]]`, each naming its machine), like `[[track]]`s naming
  their animation: the text edits stay table-at-a-time, and a machine is
  diffable.
- **One player for runtime, helper and tab:** `MachinePlayer` in
  okami-animation (serde only, builds for WebAssembly). The tab runs the
  preview itself and sends the helper `layers` each frame, as the Timeline
  sends its playhead, so the helper has no machine state to keep in step.
- **Every animator blends:** values come from weighted layers (a plain
  animation at weight 1), so two animations on one field average instead
  of the last winning. One path rather than a machine-only one; no
  example relied on the old order.
- **A machine owns the animations it plays:** their autoplay and the
  game's play/stop don't apply, so the two can't fight.
- **A trigger during a transition finishes it**, then is looked for from
  its target: no half-blended pile-ups, and the result is predictable.
- **Backward wires loop below** in `GraphCanvas` (all views): A→B and
  B→A otherwise lay on one line.

- **A blended rotation keeps its way round** (owner: the ring jumped on
  `stop`): the short way flips as a still-turning rotation passes
  halfway round from the one it fades into, and no stateless blend of a
  spin can avoid a jump somewhere, so the blend is kept near the rotation
  shown last frame (the `Transform` already in the world; no new state),
  with a 2° margin so a blend starting out still goes the short way.
  Freezing the outgoing animation instead would have stopped loop-to-loop
  transitions dead, and only fixed half the cases.

## 2026-12-10: Assets dropped into the scene editor; an engine default material

- Owner: dragging from the content folder into a scene. A scene dropped
  becomes a new entity placing it (`Prefab`), a mesh a new entity drawing
  it, a material dropped on an object its material; textures and fonts
  not yet. A mesh gets a **default material**, "some kind of checkerboard
  pattern, not white and black: maybe purple and orange".
- The default material is an engine file
  (`engine:materials/default.gen.toml`), a generator like any other,
  built on first use, so it goes through the real compiler and needs no
  project content. `MeshDraw.material` became optional in files: a
  scene can name only a mesh, and it still draws. Writing the default's
  path into the file instead was rejected: the file would then say
  "default" forever, even once the engine's default changes.
- Placement is the ground plane (y = 0) under the pointer, else in front
  of the camera; the owner didn't pick. Dropping onto a surface (its
  depth read back like a pick) is the natural next step. The drop asks
  the helper (`place`) for the point and the entity under it with a
  radius-0 pick, so a material lands on exactly what's drawn there.

## 2026-12-10: Assets dragged between webviews by relay, not a native drag

- The native HTML drag out of the content browser (above)
  never reached the scene editor's viewport: Chromium blocks drag events
  between cross-site frames of one page (Electron restored that check),
  and every VS Code webview is its own site. The Properties view's asset
  fields were in the same position.
- So the content browser keeps the pointer itself (pointer capture: the
  pressed frame gets the moves wherever they go) and sends the screen
  position through the extension (`assetDrag.js`) to every visible
  target, which works out its own coordinates from what the pointer
  showed it earlier (`ScreenPoints`). The price: a target the pointer
  hasn't crossed since its layout changed can't place a drop.

## 2026-12-10: Copying entities copies their text

- Owner: copy and paste in the scene editor. The clipboard holds the
  entities' own `[[entity]]` tables (the selected one and everything
  under it), not an id or a private format: it pastes into another scene
  or a text file, and text from elsewhere pastes as long as it's only
  entities. Taken names get the next free number; a paste goes beside the
  selection, like a new sibling. Tracks and state machines naming the
  copied entities stay behind: copying an entity shouldn't add tracks to
  animations the paste target may not want.

## 2026-12-10: Several entities selected; the last picked is the active one

- Owner: "make it possible to select multiple things". Ctrl/Cmd-click
  adds or removes (the viewport and the Scene panel; Shift for a range
  in the panel, as VS Code trees do). Shift-click in the viewport stays
  a pan.
- One entity is **active**, the last picked: the gizmo sits on it and
  Properties shows it (editing several at once in Properties is left
  for later). Turning goes around the gizmo, i.e. the active entity's
  pivot, not the selection's middle: the gizmo shows where things turn
  around, and it is where the user put it. Scaling is each in place.
- Entities under another selected one are left out of a drag (they go
  with their parent), else they'd move twice.
- The helper says one `moved` per entity with `more` on all but the
  last, rather than a new event: the single-entity case stays as it
  was on the wire.

## 2026-12-10: Selection drawn as boxes; the helper always shown the Timeline's animation

- Owner: "very difficult to see what I have selected … maybe display a
  bounding box". A box round each selected entity, drawn on top (seen
  through what's in front, like the gizmo), the active one brighter: a
  mesh's own bounds turned with it (tight round a turned cube), a group's
  or nested scene's one box round all it draws, a small box for
  something that draws nothing. Meshes' bounds were already on the
  `Mesh` front end, so no new data travels.
- Owner: the lights example's lamps "don't properly move". The helper
  started out drawing every animation's tracks (nothing told it the
  Timeline's animation, `main` at 0), but a gizmo move is keyed only into
  the Timeline's animation; the lamps' positions are on "bob" tracks, so
  a move was written as their own value and "bob" put them back. Now a
  new helper is always told the Timeline's animation: what's drawn is
  what an edit changes.

## 2026-12-10: Behaviours, step 1 (design/behaviours.md)

- Owner: entities talk in signals, a Blueprint-like behaviour routing an
  entity's inputs to outputs, run by a dynamic "Run behaviours" block in
  the sim, in parallel, waves until no signal is pending. Owner's answers:
  writes land at the end of the step (B1), signals are sent to an entity
  (B2), exec and data pins (B3), graphs in the scene file, runtime first
  (B4).
- **A new crate, `okami-behaviour`**, plain data like `okami-animation`: the
  format, its checks and the interpreter, generic over the entity type
  (`World` trait), so the ECS holds graphs without the interpreter knowing
  the ECS, and the editor can reuse it in WebAssembly later.
- **A run returns effects and changes nothing**, reading only the
  start-of-step world: the waves' runs are independent, so `par_iter` is
  safe and the result doesn't depend on how rayon splits them. Each wave
  is in entity order and effects are applied in (wave, entity, run) order:
  the "later wave wins, ties by entity order" of B1. A consequence the
  owner should know: a variable read twice in a step reads the
  start-of-step value both times (`pinger` in the sim test).
- **The file is generator-like**: `{ op = ..., pin = ... }`, `"node.pin"`
  references, inline pure nodes, so step 2's canvas can show it as the
  material graphs are shown. `then` may be a list (a sequence); `branch`
  has `then`/`else`. Exec and data wires may not loop (checked at load);
  `MAX_ACTIONS` per run and `MAX_WAVES` per step cut off what still runs
  away (a signal ping-pong), dropped rather than hanging the sim.
- **`set` on a component other than `Transform`** is made over the file's
  value through the registry, as an animation track's is: no component
  can yet be read back as TOML from the world. `Transform` is typed (over
  the start-of-step value), so behaviours' moves land this step for
  `PropagateTransforms`.
- **`play`/`fire` address the behaviour's own scene instance** (the parent
  of its topmost scene entity, as `Animate` matches an `Animator`'s
  parent). Every instance has that entity, the default scene's too
  (`DefaultScene` instantiates it under an entity with its `Prefab`), so
  instances of one scene are never tied together (the sim test
  `instances_of_a_scene_play_their_own_animations`). Only entities spawned
  some other way, with no parent above their topmost one, would reach
  every instance, as a game's `TrackControl` without `on` does.

## 2026-12-10: the Behaviours tab (behaviours step 2)

- **The graphs' text is edited in the view, in Rust** (`toml_edit`, so
  comments and layout survive), and the extension only writes the result:
  `text { base, text }`, applied only while the document still equals
  `base` (`sceneText.textIfStill`), else the view is sent the scene again.
  The state machines' edits are made by the extension (`sceneText.js`);
  behaviours' are not, because the view already holds the graph and its
  references (renaming or deleting a node rewrites every `"node.pin"` to
  it), and one implementation in Rust is easier to keep right than two.
- **The ops' pins are listed once**, `okami_behaviour::catalogue::OPS`, and
  a test checks the reader agrees with it, so the menu, the nodes' pins,
  new nodes' defaults and Properties can't drift from what loads.
- **Inline pure nodes are shown as nodes**, laid out left of their owner,
  so the graph reads like the file; wiring one somewhere else hoists it to
  a named node (`owner_pin`), as a value can only be named once it is.
- **Wiring is the canvas's** (`with_wiring`, `CanvasResponse::wired`, the
  output end first), so every graph view can use it later; dropping a
  wire on nothing does nothing yet (a menu of nodes to add is a later
  step).
- **No live signals yet**: the editor's helper doesn't run behaviours (the
  sim is paused there), so showing signals as they pass needs the helper
  to run them first.

## 2026-12-10: a scene's animations, machines and behaviours in the content browser

- **Owner's ask:** timelines, state machines and behaviours show in the
  content browser, and Properties fields selecting them bring up the
  content browser (as asset fields do).
- **They're the scene's own, named by name**, not assets with paths: an
  entity or node can only name its own scene's. So they show only inside
  their scene (a section each, beside its generators' outputs), and a
  field's picker lists only that scene's (`assets::part_field`, a picker
  of tiles like the asset picker's, no folders). A tile still needs a
  path (selection, hover): `file#behaviour:door`, used nowhere else.
- **Double-click opens it where it's edited**: the scene in its editor and
  the tab (Timeline, State Machines, Behaviours) on it, through a pending
  ask the tab takes once it shows that scene (`sceneParts.js`), as the
  tabs follow the current scene editor and may not exist yet.
- **An entity's behaviour names come from the text as edited** (sent with
  the entity model), not the content listing (the saved file's text), so
  a behaviour just made in the Behaviours tab can be chosen before saving.

## 2026-12-10: several behaviours per entity, each its own starting values

- **Owner's choices:** a list in `[entity.Behaviour]` (`run = [{ graph =
  "door", speed = 2.0 }, …]`), and "parameters" as editable variables (an
  entity's own starting values), not read-only parameters. The single form
  (`graph = "door"`, values beside it) still reads, so existing scenes
  load unchanged; the editor writes the list.
- **Still one component per entity** (`Behaviour` holding its runs), so a
  query over `Behaviour` still finds every entity that behaves, and one
  store write covers all its variables.
- **Each behaviour reads its own variables** through a `RunView` (the sim's
  `World` for run `n`), and its `SetVar` effects carry the run: the
  interpreter didn't change.
- **An entity's own value must be its variable's kind** (checked at load);
  when the Behaviours tab changes a variable's kind or removes it, the
  entities' own values that no longer fit go with it, so the scene keeps
  loading.
- **The content browser's animations, machines and behaviours are flat rows**
  (owner: "they don't have previews… make them rectangular and flat… the
  icon to the left of the name"; the section says the kind), in the
  pickers too.


## 2026-12-10: behaviour variables are nodes

Owner: "variables should be blocks in the behaviours panel"; chosen: get
nodes in the file. A `get_var { var }` pure node reads a variable (the
reader's `Pure::Var`), the counterpart of the `set_var` action. A bare
name in a pin (`b = "place"`) still reads, and the Behaviours tab shows it
as an inline get node, written out as one only when it's edited or wired
elsewhere: files stay as written until touched. The bar's Variables and
the background menu add `get_<var>`/`set_<var>` nodes named after the
variable.

## 2026-12-10: Play in the scene editor

Owner: "add a play button to the scene preview"; chosen: everything the
game runs (its blocks too), edits locked until Stop. The paused sim gets a
`play` setting that adds a `play` workstream: the sim's own Parallel phase
(so Play runs exactly what the game runs, shown under Workstreams) on a
world of its own, stepped by the editor's mail rather than paced by the
renderer, its deltas mailed back to the editor, which appends them to its
frames. Kept apart from the editor's world, so stopping throws the played
state away and the file's scene comes back untouched; the scene's cameras
are taken out of the played deltas so the view stays the editor's.
Rejected: running the sim's blocks inside the editor workstream (they'd
step the edited world), or switching the renderer between two delta
sources (the renderer's mirror would need resetting each way).

## 2026-12-10: the sim and Play are one workstream with two ends

Owner: "Tie the sim and play workstreams together". Both are now made by
one builder (`okami_sim::blocks::build`: the ECS wiring and the phases'
names) around the same `SimParallel`, and both Begins time steps with one
`StepClock`. Play no longer spawns its scene itself: it hands the scene to
the game's `DefaultScene` (`START_SCENE`), which had drifted: Play's
entities ticked first at time 0, the game's at time dt. A test runs one
scene in both and compares the worlds each step. What stays apart is only
what must: what wakes a step (the renderer's returned delta, or the
editor's mail) and where its delta goes (the renderer, or the editor).

## 2026-12-10: behaviour graphs read like Blueprints

Owner: the layout was "kinda ugly" (an exec wire ran across a value node),
the wires' grey hard to see, too little room above a node's title, and
`eq` should be `equals`. Value nodes now sit below the exec wire coming
into their action (as Unreal's pure nodes do), nodes are laid out
in the order they run, wires are darker on a light theme, and every graph
view's title has 3 px more above it (`TITLE_TOP`). `equals` is the op's
name; `eq` is still read, so older files keep working. Tried and
dropped: exec wires turning into their row at once and running straight
(owner: "looks terrible, don't flatten"); wires stay smooth curves.

## 2026-12-10: behaviour variables are their nodes; nodes have no names to show

Owner: "I don't see why we need this variables panel... if there is a
variable block in the graph, then that variable is defined"; "the user
shouldn't be able to name these blocks. A signal block should be the name
of the signal"; "the user should be able to have comments though". The
bar's Variables menu is gone: *New variable* in the background menu makes
a variable and a node reading it, Properties names it and sets its
starting value, and deleting its last node removes it. The reader agrees:
a `get_var`/`set_var` naming a variable no `[variables]` lists defines it,
starting with no value. Nodes are titled by what they do to what; the
file's keys are made up and only wires use them. A node's `comment` (read
and ignored by the runtime) is shown over it and edited in Properties.

## 2026-12-10: the engine is called okami

Owner: "Can we rename the engine to okami instead of enso?", everything
renamed. Crates `enso-*` → `okami-*` (Rust paths `okami_*`), the VS Code
extension (`okami-vscode`, its commands, views and settings), and the
project conventions: `okami.toml`, the `.okami` engine link,
`OKAMI_EDITOR`. Old names aren't read; the examples were converted in the
same change. The repository and its folder keep the name `enso-rs` until
the owner renames them. Names written into built files changed too (the
mesh header `OKAMIMSH`, the font metrics key `okami.font`, the
`okami_cutoff` shader override), so the mesh, font, shader and generator
importers' versions went up: old built content rebuilds instead of
loading wrong (a stale font built under `enso.font` drew no text at all).

## 2026-12-10: the scene is drawn in HDR, then tone mapped

Owner: "Let's implement HDR plus tone mapping", the first step towards
post-processing (a chain of `post` materials after it, SSAO before the
main pass, later). `MainPass` draws into an `Rgba16Float` image of its own
instead of the target; a new last block, `TonemapPass`, brings it to the
target through the camera's `exposure` (stops) and `tonemap` (`none`,
`reinhard`, `aces` (Narkowicz's fit), `agx` (Wrensch's minimal fit)).
They're on `Camera`, plain data, so the scene file, the Timeline and
behaviours reach them like any field; the editor's orbit view takes the
scene camera's, so the viewport looks as the game does. `none` is the
default, so scenes look as before, with one deliberate change: a blended
draw brighter than 1.0 (the glows) now blends its real colour, where the
8-bit target clipped it per channel first. Six golden images changed
only there (checked by eye) and were accepted; `tonemap_pass` draws a
ramp of light through each tone mapping.

Later the same day, owner: "Can we use Uncharted 2's tonemapping?":
`tonemap = "uncharted2"`, John Hable's filmic curve as shipped (the light
doubled, white at 11.2). Asked after the others looked washed out; they
were checked first: every curve's pixels match its formula through one
sRGB encode, so gamma is right, and the flatness is the curves putting
1.0 below white (raise `exposure` for scenes lit for clipping).

Then, owner: "add a gamma setting in the camera": `Camera.gamma`, after
tone mapping, the picture to the power 1/gamma (1 changes nothing; above
1 brightens the midtones; black and white stay). It's a look, not the
display encoding: sRGB is still applied once, by an sRGB target. A window
without an sRGB surface format used to get linear values (too dark); the
tone mapper now encodes itself there (`encode` in its settings), tested
by drawing into a plain `Rgba8Unorm` target and matching the sRGB
golden. Examples may pick their test target's format (`TARGET_FORMAT`).

## 2026-12-10: shadows; a kind is a block with a sub-block per pass

Owner: "Can we implement a very simple shadow mapping pass?", then, as it
was being built with a `ShadowPass` block replaying every kind's list:
"each subrenderer should implement a shadow/Z pass, rather than
implementing it in a separate block" and "Every subrenderer is a block and
should create a subblock for every pass it supports" (render-passes.md
P5). So `MeshRenderer` and `SkinnedRenderer` are composites of the kind's
prep and its shadow sub-block, each drawing its own render pass into the
map (which `Frame` clears first; `MainPass` waits on their tags); sprites,
text and the sky have none. One directional light (`Light.shadows`, the
first) over a box around the camera's target (`shadow_extent`), texel
snapped; the map and its matrix in group 0; `okami_light_attenuation`
multiplies `okami_shadow` in, so every lit material gets shadows unchanged
(the generator and shader importers' versions went up). The main and ID
passes still replay the kinds' lists: moving them into the kinds too is
the next step of P5, not done here.

## 2026-12-10: the colour and ID passes by kind, as render bundles

Owner, asked whether the main and ID drawing should move into the kinds
too: "Yes. Call them color and id pass." Every kind is now a renderer
composite with a sub-block per pass (`MeshColorPass`, `MeshIdPass`,
`MeshShadow`, ...); `MainPass` is renamed `ColorPass`. The colour and ID
sub-blocks record render bundles, which `ColorPass` / `IdPass` play in
draw order in their one render pass: drawing each kind as a render pass
of its own would load and store the HDR image once per kind (costly on
tile-based GPUs) and chain the kinds one after another; bundles are
recorded in parallel and keep one pass. (Render-passes step 1 dropped
bundles because one only plays into the formats it was recorded for;
with a sub-block per pass, each records its own.) The pick inbox moved to
a small `Picks` block, so the ID sub-blocks know to record only on a
click. Shadow sub-blocks still draw straight into the map.

## 2026-12-10: cascaded shadow maps

Owner: "Could you implement cascading?" `Light.shadow_extent` (a box
around the camera's target) is replaced by `shadow_distance` (how far
from the camera) and `shadow_cascades` (1–4, default 4): the camera's
view is cut into slices (between even and logarithmic lengths, 0.75 of
the way to logarithmic, as most engines do) and each gets a 2048² layer
of one texture array, fitted as the sphere around the slice (its size
fixed as the camera turns, so texel snapping keeps shadows from
shimmering). The shader picks the layer by distance in front of the
camera and fades shadows out over the last tenth. Each kind's shadow
sub-block draws everything into every cascade: no culling per cascade
yet. No importer version change: the globals' WGSL is prepended when a
shader is composed, not stored in built content. Example
`shadow_cascades` compares 4 cascades with 1. The `lights` example
material tilts its normals by a fixed amount even with `bumps = 0`
(cos 0 = 1): with a low sun from the +x side, its floors turn away from
the light, so the example lights from −x.

## 2026-12-10: shadow settings in the project's configuration

Owner: "shadow cascades settings should be in the configuration, not in
the light." `Light` keeps only `shadows` (which light casts: the scene's);
`distance`, `cascades` and `map_size` are `[modules.render.shadows]`
(`ShadowSettings` in `RenderSettings`), given to `Frame` when the render
workstream is built. The render workstream's builders take the settings;
the scene editor and the examples' golden harness read the project's
`[modules.render]` (neither runs the module), so they draw shadows as the
game does. The renderer's own examples set theirs with
`Example::SHADOWS`. Every golden image unchanged.

## 2026-12-10: Live project settings in Properties

Owner: "there should be some config settings that are project globals
... editable via the properties window during editing"; chose: only
settings marked live (can change while running) are shown, opened from
the Projects view, the scene editor's gear and `config/engine.toml` in
the Explorer, shown at once in the editor's view (a running game later).

- **Where they're described:** the scene editor's helper, in its `ready`
  (`SettingsSection`s of `PropertySchema`s at
  `[modules.<module>.<path>]`). It is the project's own program, so a
  module's live settings are described by the code that reads them; the
  extension keeps the last description per project so Properties works
  with no scene open.
- **The file stays the truth:** Properties edits `config/engine.toml`'s
  text (`toml_edit`, comments kept) and the extension writes it as one
  edit and saves it; the helper gets the text (`config { text }`) on
  every change, whoever made it (typed, undone), and parses it as the
  engine does. No second copy of the settings anywhere.
- **Into the renderer by mail:** `Frame` takes `LiveRenderSettings` on
  `RENDER_SETTINGS` (the last of a step wins; a new map size remakes the
  maps). The same inbox is how a game block could change them later.

## 2026-12-11: glTF scenes, imported not edited

Owner: "We should be able to import a GLTF scene (but just not edit it)";
the example is the Khronos "A Beautiful Game" chess set (the Crytek
Sponza's licence, the CRYENGINE agreement, isn't an open one).

- **Like a generator file:** a `.glb` compiles into shared meshes,
  textures and materials and a redirect naming them, its whole the file's
  default scene as a scene file's TOML. So it's loaded by part
  (`chess.glb#material.3`) and placed by a `Prefab`, with nothing new in
  the scene, content or editor: the editor shows the prefab's entities,
  and there's no text of theirs to edit.
- **One engine material:** `engine:materials/gltf.gen.toml#pbr.material`
  (Cook-Torrance, four maps), each glTF material its parameters' values.
  Every imported material shares its shader. A material binds four
  textures, so emissive maps are left out (the colour kept).
- **`.glb`, not loose files:** a compile knows only its own bytes (no
  path), and loose images in the content folder would also be built as
  textures of their own. A `.gltf` must embed everything.
- **Textures capped at 1024** by default: KTX2 is stored uncompressed, and
  the set's 33 images at 2048² would be 740 MB.
- **Not in git:** 43 MB; `cargo xtask models` downloads it (curl) into a
  git-ignored folder, credits beside it. Its golden test passes, saying it
  skipped, without it.

## 2026-12-11: visibility: a dynamic BVH in the renderer, a slice per view

Owner: a new crate `okami-geometry` (boxes first) with a dynamic BVH as in
Erin Catto's GDC 2019 talk; "the tree should live in the renderer, there
should be a block that handles the updating of the tree and then a block
that handles visibility for each requested view (and for right now
visibility just means determining what objects are in the frustum)".
Design: [visibility](../design/visibility.md).

- **Branch and bound builds the tree, it doesn't query it:** it picks the
  sibling that adds the least surface area when a leaf is inserted.
  Frustum queries are a plain walk.
- **A slice per view** (owner chose (a)): each view's visible instances
  in their own section of the instance buffer, so shaders don't change
  and nothing moves to the GPU yet. A draw seen by several views is
  copied per view, cheap at our scale. Not chosen: (b) an index buffer
  per view read by every shader, (c) culling in a compute pass.
- **One `Visibility` block for every view**, not one per view: the number
  of cascades is a runtime setting, and blocks are fixed at build.
- **Change tracking is the ECS's, generic** (owner: "a generic mechanism
  in database load for tracking changes to components"): any block may
  ask for `In<Changed<T>>`, the entities whose `T` was set or removed
  since the previous step, from database store's writes and database
  load's deltas alike. Database load drains its deltas, so without this a
  block could see only the whole world, not what changed in it.
  Owner confirmed it covers the workstream's own writes too, not only
  incoming deltas: otherwise a block would miss changes made beside it.
- **Culling can be switched off** (`[modules.render.visibility] cull`,
  live), and the tree drawn (`show_bounds`): to compare and to look, and
  so a test can check that culling changes nothing on screen (the
  `culling` example's pictures are pixel-identical either way).
- **The far cascades see a lot:** a cascade's box is fitted around a
  sphere of its slice, reaching back to the light, so it is culled only as
  tightly as the map is fitted. Tighter fitting is a shadows change.
- **Sprites and text are culled too** (owner, 2026-12-11: "Can you add
  bounding boxes for sprites and text?"). An entity's box is the union of
  everything it draws. Billboards get boxes that hold every way they can
  turn (an upright one a cylinder's box, a camera-facing one a sphere's),
  not boxes recomputed for the camera: they'd change every time the
  camera moved, and the tree is kept by what changes in the scene.
- **Culling from another camera is a scene component, `CullCamera`**
  (owner, 2026-12-11: "an example which uses a different camera from the
  main one for the frustum culling"), not a setting: a game or example
  moves it like any camera, and it travels in deltas. It replaces only the
  main view's frustum; shadow cascades stay fitted to the `Camera`, since
  the lit shaders pick a cascade by the drawing camera's depth.
- **Scene thumbnails expand prefabs** (2026-12-11; the chess scene's
  thumbnail was empty: its only content is a `Prefab` of its glTF file).
  Nested scenes were loaded but not drawn; now they're expanded as a
  running game expands them. Thumbnails' `VERSION` went to 2 so every
  project's thumbnails are drawn again.
- **glTF files get thumbnails** (owner, 2026-12-11: "a preview for the
  gltf underneath"): drawn as their default scene placed by a prefab,
  framed on the meshes' boxes, lit by a default key and fill when the
  scene has no lights (a glTF file's never does: the importer takes
  meshes, materials and nodes).
- **The content browser doesn't open the Properties view on a click**
  (owner, 2026-12-11: "only when I right click -> Properties..."). A click
  still selects and the view, when open, follows; *Properties…* in a file
  tile's, a folder tile's (owner: "I should be able to right click on a
  folder and get properties too"; its settings, without going into it)
  or the folder background's menu opens it. Other views (graphs,
  the inspector, the scene editor) keep `okami.properties.revealOnSelect`.
- **Shadow maps default to 1024 texels a side** (owner, 2026-12-11: "2048 is
  high for default shadow resolution"; was 2048), in `ShadowSettings::DEFAULT`
  and the project template. The `shadow_cascades` example's one-cascade
  test keeps 2048 (owner's pick): one 1024 map over 60 units loses contact
  shadows near the camera (a lit gap under the front pillar).

## 2026-12-11: ambient light, through the environment BRDF table

- **Ambient light is a scene component, `Ambient { color, intensity }`**
  (owner: "Let's implement ambient, but we should do it correctly for
  Cook Torrance"), not a `Light` kind (no direction, no shadows, not in
  the lights' loop) and not a project setting (scenes differ). The first
  is used; without one there is none. It lives in the lights uniform's
  first 16 bytes, where the count's padding was.
- **`cook_torrance` reflects it through the environment BRDF table**
  (Karis's split sum, exact for light that's the same everywhere): `E =
  F0·a + b` of it reflected, the diffuse weighed by `1 − E`
  (Fdez-Agüera 2019); one table for both. `lambert` and `blinn_phong`
  diffuse it. Each function takes `occlusion` (darkens the ambient only).
- **The table is baked offline and checked in** (owner, option 3 of
  three: not at startup, not as content): `cargo xtask env-brdf`,
  128² `Rg16Float`, compiled in with `include_bytes!`. It's a constant
  of the shading model, the same for every project; a test bakes texels
  again so a changed bake without a new file fails. The bake is plain
  `std` in okami-asset, included by xtask with `#[path]` (one copy of the
  maths; xtask keeps no dependencies), and okami-asset because the
  graph evaluator computes `env_brdf` too.
- **Hard-coded ambient floors go where they were a stand-in for this**:
  the glTF material's `0.2 · albedo` (the chess scene got an `Ambient`
  instead; its golden image now shows the board's Fresnel sheen). The
  examples' own fixed floors stay (their materials' choice).
- **Previews light with the default `Ambient`** (white, 0.2): the
  generator preview's stand-in scenes, and thumbnails of scenes without
  lights (`VERSION` 3).


## 2026-12-11: projects get okami as a git submodule; one project per window

- **A project is a git repository with okami as a submodule at
  `.okami`** (owner: "ideally I would like to use the engine as a
  submodule"), pinned to the commit the project records. Of three ways
  (the link, no pinning; a submodule edited in place; a pinned git
  dependency with a local `[patch]`) the owner chose **the submodule
  edited in place** ("It is kind of annoying to make changes to the
  engine and then have to do this dance"): edits show at once; the extra
  step is a commit in `.okami`, and git does the rest with
  `submodule.recurse = true` and `push.recurseSubmodules = on-demand`,
  set in every new project.
- **Submodule only** (owner): the `.okami` link, `okami-project link`,
  `link_okami`/`linked_okami`, the extension's linking and adding okami
  to the workspace, and the template's `okami.code-workspace` are gone.
  A project without a checked-out submodule gets *okami: Fetch okami*
  (which also replaces an old link).
- **A new project's okami is GitHub's `main`** (owner): `git submodule
  add OKAMI_REPOSITORY .okami`; `--repository` for another (the tests use
  this checkout, with `-c protocol.file.allow=always`, which git needs for
  a local folder). Nothing is committed: the first commit is the owner's.
- **One project per window** (owner: "okami opens only one project at a
  time"): opening another opens it in this window (owner's choice, over a
  new window or asking). okami's own repository counts as one project
  (owner's choice), its content folders the engine's and the examples'.
  Two okami checkouts now exist for the owner (this one and a game's
  `.okami`); pick one per task, or they drift apart.


## 2026-12-11: collision is box colliders in a BVH the sim keeps; input by tag

- **`BoxCollider` on entities, a `CollisionTree` block in the sim building
  a BVH** of them (owner: "like the renderer does for its culling BVH"),
  on the same `okami-geometry` `DynamicTree`. Queries only (raycasts,
  points, boxes) for game blocks, by tag (`COLLIDERS`); no physics yet.
  Oriented boxes: the tree holds world AABBs, exact tests in the box's own
  space. Kept from the start-of-step world, so a step behind transform
  writes, rather than ordering it after `PropagateTransforms` (late, the
  last block): game blocks would then have to run after it too.
- **The window's input reaches game blocks by tag**: `WindowInput`'s
  outboxes provide `POINTER_INPUT`, `KEY_INPUT`, … A game's blocks are
  added inside the sim's `SimParallel` after its `GameFn` returns, so no
  handle exists to `connect_mail` them; a tag needs none, and the engine
  links it when the sim is added (after `winit`). First user: a game's
  character controller picking faces with the mouse.

## 2026-12-11: a played scene gets the viewport's mouse

- **The input tags moved to `okami_engine::input`** (still reachable as
  `okami_ui::winit::POINTER_INPUT`, …), beside `okami_engine::window`: the
  window and the scene editor both provide them, and neither should depend
  on the other.
- **▶ looks through the scene's camera, and the mouse is the game's only
  then.** A game picks with its own camera's ray; from the orbit camera
  every click would land elsewhere. The camera button off gives the mouse
  back to the view, so a playing scene can still be looked at from
  anywhere; ■ restores the view from before.
- **Mouse only.** Keys would need the page to keep them from VS Code's
  shortcuts and to name them as `okami_core::Key`: when a game needs them.

## 2026-12-11: behaviours get clicks, raycasts and a game's own blocks

- **A game registers behaviour blocks; the engine has no "path" or "roll"
  node** (owner: "raycast (in engine)", pathing and "creating the timeline
  (our game)"). A generic `call` node and a built-in `timeline` node were
  tried first and dropped: a registered block has its own pins, checked
  when the scene loads and shown in the Behaviours tab.
- **Blocks don't write to the world; they say what to do** (a `NewTimeline`),
  applied after the last wave. Handing them stores would let one run see
  another's order.
- **The catalogue is global** (as `ComponentRegistry` is): the scene loader,
  the sim and the editor all ask it, and a process runs one game. The
  editor's WebAssembly has its own, filled from the helper's `ready`
  (`behaviour_blocks`).
- **A timeline made at run time is an entity with an `Animator`**, so the
  one block playing scenes' animations (`Animate`) plays it too.
- **At most one click per button a step:** a behaviour's variables change
  at the end of the step, so a second click in it couldn't see that the
  first was taken.

## 2026-12-11: tags, and a placed scene is its top entity

- **Tags are hash sets in the world** (owner), one of entities per tag,
  kept from a `Tags` component as `Children` is from `Parent`: the component
  is what files, stores and Properties handle, the sets what's read.
- **Declared by the project, checked when a scene loads**: finding by a tag
  that doesn't exist fails silently at run time.
- **`child { tag }` replaces `child { name }`** (a day old, with paths like
  `player/player`): names are for reading, and a level may call its player
  anything.
- **A scene with one top entity becomes the entity placing it** (owner: the
  entity between was "weird"). The placement's components win whole, not
  field by field: a delta holds values, not which fields a file wrote.
  Marked by the importer (`DynamicDelta::set_root`), so glTF scenes and
  ones made in code go on as they were.
- **A behaviour keeps its instance** (`Behaviour::instance`, set when the
  scene is placed): it was the parent of its scene's top entity, which is
  now the level.

## 2026-12-11: signals and enum pins come from Rust

- **The game's signals are a Rust enum** (owner: "we should be able to
  define the signals all in Rust"), `#[derive(BehaviourEnum)]` given to
  `Game::signals`; **tags stay in the config**: they're the project's
  content, signals are between its code and its graphs.
- **Runs still compare names**, not variants: a graph is read by programs
  without the game (the editor's WebAssembly, the content build), which have
  no enum. The enum is where names come from and what Rust touches
  (`SignalName` is made from a variant, or from a checked file).
- **Checked after a graph is read** (`Graph::check_signals`), not while: the
  Behaviours view must show a graph with a wrong one to fix it.
- **An enum pin's words are in its `OpInfo`** (`PinKind::Enum`, a `const`
  from the derive), so the reader checks them and editors show them with no
  registry.
- **A derive, so a crate** (`okami-behaviour-derive`): a `macro_rules` can't
  turn `RollDone` into `roll_done`. It names `::okami_behaviour`, which a
  game depends on (as `#[derive(Ports)]` does `okami_block`).

## 2026-12-11: tracks of true and false

- **A state shows and hides by its animation** (owner, of a game's outlines:
  "set by state and timeline not by behaviour"): so a track can key a bool
  field. A behaviour fires the trigger; what a state looks like is its
  animations'.
- **`Value` carries a flag**, its number 1 or 0, rather than being an enum:
  sampling, blending and the Timeline stay one path, with two exceptions (it
  never interpolates; a blend is cut at a half).
- **The key's interpolation is ignored**, not refused: keying one from
  Properties or the Timeline needs no extra word in the file.

## 2026-12-11: a timeline block's `then` waits

- **The run is paused, not signalled** (owner): `Effect::Block` carries a
  `Resume` (the node, and the signal that started the run), kept on the
  timeline's `TimelineEnd`; `okami_behaviour::resume` runs what follows as
  a run of its own. The signal is kept whole so the event's pins still
  read; pure nodes are computed again, as what they read has moved on.
- **`OpInfo::waits`** says so statically: the loop check lets exec wires
  back through such a node (each time round takes a step at least), and an
  unknown one (read without the game) too, since it may be one.
- **`behaviour_timeline` replaces `behaviour_action` and `Actions`** (a day
  old): a timeline was all an action could do, and returning one makes "one
  per node, then go on" the only shape.

## 2026-12-11: a path on a wire, one timeline for all of it

- **`Value::Points(Arc<[Vec3]>)`** (owner: `find_path` passes a path into
  `roll_timeline`, "that then sets up the entire timeline"). Points, not a
  list of any values: a path is what was asked for, and it needs no types
  for what's inside. `Value` is no longer `Copy` for it; the `Arc` keeps
  its clones cheap.
- **`NewTimeline::set(time, component)`**: with one timeline for the way,
  the graph no longer hears each landing. A component (the game's own Rust
  type) rather than an exec pin per landing or a signal: the painting reads
  a component anyway, and two landings in one long step would be two writes
  of the same field. `Animate` gives them, through its `DynamicStore`.

## 2026-12-11: `in_state`, behaviours ask state machines

- **A pure node, not an event per state** (owner: the game's controller
  keeps `ready`/`waiting` in a state machine instead of a variable): what it
  replaces is a variable read in a branch. Entering a state as an event can
  come when something needs it.
- **A transition under way counts as its target**, as `fire` treats it: a
  blend is how it looks, not where it is.
- **Read as the step began**, like everything a run reads: a trigger fired
  this step shows in the next.
- **A scene with a machine and no tracks gets an `Animator`**: it had none,
  so a machine that animates nothing was never there to ask.

## 2026-12-11: navigation graphs

- **`NavGraph` is a component and `find_path` the engine's node** (owner):
  [navigation](../design/navigation.md). In okami-sim beside the colliders,
  as `find_path` is a block like `raycast`.
- **An edge may have a cost** (agent's choice): the game's rolls all count
  the same though their cells are 1 or 1.41 apart, so lengths would pick
  other ways than the fewest rolls. A* stays exact by scaling its guess by
  the cheapest cost for each unit of length.
- **The path includes both ends**, so a game sees which node it starts at.

## 2026-12-11: a Debugging tab and debug visualizers

- **Workstreams moved to an activity-bar tab of its own, okami Debugging**
  (owner), with a **Visualizers** view under it:
  [debug-draw](../design/debug-draw.md) §4.
- **The extension keeps what's on and tells every okami** (agent's choice),
  not a setting in `engine.toml`: it's how someone is looking, not how the
  project is, and it shouldn't show up in a commit.
- **Blocks hear it by tag** (`VISUALIZERS`), so whoever has the thing draws
  it: the sim its graphs and colliders, the renderer its tree.
- **A fixed list** for now: a game can't add its own to the menu.

## 2026-12-11: `on_mouse_move`, and action blocks again

- **`on_mouse_move` fires when the ray changes** (owner: a game's path
  preview "triggered by the signal mouse move"), so a camera moving over a
  still mouse counts. Leaving the window fires it once more with no ray: a
  `raycast` from it misses, so one branch (or none) covers both, rather
  than a second event to clear what the first showed.
- **`behaviour_action` is back** (agent's choice), smaller: it was dropped
  while making timelines was all an action did. It only gives components
  (`BlockWrites::set`). There's no engine node drawing lines: debug drawing
  lasts a step and this event doesn't come every step, so what's drawn has
  to be kept somewhere, and how a way looks is the game's.

## 2026-12-11: `EditorIcon`

- **Data in okami-visual, drawn by whoever edits** (owner: handled by the
  sprite renderer): the editor turns it into a `SpriteDraw` in its own
  world. The renderer needn't know about editors, a game loading the scene
  pays nothing, and clicking works as for any sprite (`IdPass`).
- **An enum of Codicons, not an image** (agent's choice): a name picks one,
  with no art to make or ship. About fifty of the font's 600: what a
  drop-down can hold. One more is a line in `editor_icon.rs`.
- **In front of everything** (agent's choice; the owner asked for depth
  testing, then took it back the same day): what has an icon is often at
  a scene's origin, inside its meshes. Icons among themselves draw back to
  front.
- **World units, not pixels** (agent's choice): sprites' bounds, culling and
  billboards are in world units, and distance stays readable.
- **Lights and cameras have one without the component** (owner). A camera's
  isn't drawn while the view is within 1.5 units of it, as it is at Home.

## 2026-12-11: a camera is placed by its transform

Owner: "get rid of eye target and up and simply use the inverse
WorldTransform of the camera as the view transform".

- **`Camera` is the lens**; `PlacedCamera` (agent's choice) is one with where
  its entity is, for whoever needs a view: the renderer, clicks, the gizmo.
  `CullCamera` likewise. So a camera can have a parent, be moved by the
  gizmo, tracks and behaviours, and a nested scene's follows it.
- **The transform's scale is left out** (agent's choice): a scaled parent
  moves the camera but doesn't stretch the picture.
- **No `Transform`: at the origin, looking along -Z**, as anything else. A
  scene with no camera at all is still seen from a little above.
- **`Transform::looking_at(eye, target)`** aims one in code. In files it's
  `rotation_degrees`; an `eye` in `[entity.Camera]` is now an unknown field.
- **Examples that circle turn a parent** (`camera turn`): a true circle, where
  the keyed `eye` went a little inside it, so six golden images changed by
  less than a pixel along edges.

## 2026-12-11: blended sprites back to front

- Owner asked. By the middle of each sprite, across materials, so a batch is
  a run of neighbours with one material (agent's choice: right first;
  additive ones could be kept together, but their order against alpha ones
  shows).

## 2026-12-11: no gear in the scene editor

- Owner: the toolbar's settings button removed. Project Settings is in the
  Projects view, and shows for `config/engine.toml`.

## 2026-12-12: one program for the example projects

- Owner asked: nine programs each linked the engine and its debug info (a
  `.pdb` of ~180 MB each), and opening another example's scene waited for its
  link. Now `okami-examples <name>`.
- **Its tests are one program too, run one at a time** (owner): eleven before,
  for the same reason. The asset and component registries are global, so each
  test holds a lock (`alone`, agent's choice: a plain `cargo test` works, with
  no `--test-threads=1` to remember).
- **No debug info for dependencies in dev builds** (owner).

## 2026-12-12: frames for VS Code encoded in strips

- Owner: the scene editor crawled at high resolutions, and "do we even need to
  encode it?". Kept JPEG: raw 4K frames are 33 MB, 16 ms for the first pipe
  alone, before the hops to the page. Encoded on every core instead, joined
  into one JPEG (agent's choice, over sending strips: no protocol change).

## 2026-12-12: `on_key`

- Owner: a game's camera turned by the arrows or WASD, "using behaviours".
  `on_key { key }` hears a press, not its repeats or its release (agent's
  choice: what a turn needs; held keys can come with something that does).
- **Keys are named as `okami_core::Key` names them**, not in `snake_case`: one
  list, and the web's names too, so the scene editor sends the page's as is.
- **Keys reach a scene played in the editor**, whatever its view: unlike the
  mouse's place, a key means the same through any camera.
- **The editor looks through a nested scene's camera** if the file has none of
  its own (the game's camera is a scene by itself): played, the view stayed the
  editor's, and the game had no mouse.

## 2026-12-12: moving in the Projects view

- Owner: dragging there copied; it should move, "handle rewriting references
  correctly", take several things, and have Delete / Cmd+Backspace.
- **Into another content folder it still copies** (agent's choice): that one is
  often okami's, another repository.
- **Nothing is overwritten**: a taken name refuses the whole move.
- **Rust code naming a moved file is pointed out, not changed** (agent's
  choice): the same path can be another project's, as the examples' are.

## 2026-12-20: collision as one `Collider` interface over two levels

- Owner: collision first, towards physics; a capsule for players; the world
  constant during a step and changed only by merging a `CollisionWorldDelta`
  at its end; a physics workstream later sending such deltas at its own rate.
  Design: [collision](../design/collision.md) (draft).
- **No new crate**: the interface, primitives, TLAS and world in
  okami-geometry; okami-sim's components only identify things in the world.
- **TLAS and BLAS behind one generic `Collider` interface** (owner): the TLAS
  holds transformed instances by their AABBs, a leaf's BLAS is a primitive, a
  mesh or another TLAS, and another TLAS can replace ours.
- **AABBs over bounding spheres** (owner asked): tighter for blocks, floors and
  a standing capsule, unions exact, what `DynamicTree` is built on.
- **Instances take any affine transform**; GJK's support functions make that
  exact for convex shapes (agent's proposal, over baking scale into shapes).
- **One owner per instance; BLAS geometry immutable and shared** behind an
  `Arc` (agent's proposal, answering the owner's question about hulls and
  meshes): changing it means a new one, `Set` by the instance's owner.
- **Shapes live in a serialized, global collision world; a component is only a
  `u64` id** of a bottom node in it (owner). Ids are `u64`s, so okami-geometry
  needs no okami-ecs. Hull importing waits.
- **A `CollisionWorld` per scene instance, on its root entity**, its shapes
  serialized in it (owner): a placed scene brings its own, which is a bottom
  node of the world above. A bottom node's id is its entity; a collider is
  placed relative to the nearest world above it. Nested worlds are one per
  instance, sharing shapes (agent's note), and a moved inner node refits its
  world's node upwards.
- **Primitives are plain data; hulls and meshes are assets** (owner): a box,
  capsule, sphere or triangle written inline in its world's shape table; a
  hull or mesh a counted `Resource` by its own path, shared by every scene
  naming it, its `Arc<dyn Collider>` backend kept by the sim, so okami-geometry
  sees only the `Arc`. A shape is named by scene and id (owner). A `Collider`
  with no world above it is skipped with a warning (owner).

## 2026-12-20: collision deltas name everything by entity; only assets are shared

- **Deltas name scenes and nodes only by entity** (owner): a scene by its root
  entity, a node by its own; `Move`/`Remove` by entity alone (the world knows
  the scene), a placed scene a node whose id is its root.
- **Only assets are shared** (owner): primitives by value in their node, a
  scene's TLAS owned by the world and changed in place (one per placed copy),
  meshes and hulls behind an `Arc`.
- **The sim and the physics keep two worlds, sharing only assets, in step by
  deltas alone** (owner): no other communication. `apply` takes the delta by
  reference so one delta goes to both (agent's choice).
- **Queries stay in the query's space** (agent's choice, step 2): a collider
  gets its placement; carrying the query down wouldn't keep contact depths
  under uneven scale.
- **The shape lives on the `Collider` component** (owner, 2026-12-20,
  reversing "components are only ids"): a primitive inline or an asset by
  path; the collision world is a cache built from components and not
  serialized. Easier editing, no entity→root shape ids to break on copy,
  reparent or prefab, one serialized source. okami-geometry unchanged.
- **`Collider` has an `offset`** (owner), replacing `BoxCollider.center`.
- **A scene root's own collider is a node of its own scene**, under the
  root's id; top scenes are placed by a `Move` of their root (agent's
  choice, step 5: a prefab's top entity, the player, carries its capsule).
- **Collision TLAS leaves are exact** (no margin), and a placed scene with
  nothing in it has no leaf (agent's fix, after the owner saw loose boxes and
  stray small ones in the TLAS visualizer): enlarged leaves suit the
  renderer's moving objects, but padded static level blocks, and padded a
  placed scene once per level of nesting; empty prefabs showed as 0.1 boxes.
- **Colliders outside any scene stay ignored** (owner, 2026-12-20): "it
  means you can effectively have two scenes at once"; games won't spawn
  colliders at the top level.

## 2026-12-20: kinematic bodies

- **Character control is a kinematic body: a velocity constraint** (owner):
  the game sets a desired velocity, the world's surfaces allow only
  `v · n ≥ 0`, the rest moves the body; nothing pushes it.
- **Gravity is the game's** (owner: "often it is different from physics
  gravity"); the body reports `KinematicMotion` for the game to use.
- **A `KinematicBody` sits beside a `Collider`** (owner), the shape not
  repeated.
- **Ground is judged by the face under the contact, steps face to face**
  (agent's, from failing tests): a rounded foot on a ledge's rim reports a
  tilted normal; measured per attempt, it climbed a too-high ledge in stages.
- **Bodies meet each other by mass** (owner: "an elevator should
  effectively have infinite mass so that nothing can divert it from its
  path, whereas the player should have a finite mass. The mass should
  characterize how bad a collision with something else is"): overlaps
  shared by inverse mass in a contact solve that meets bodies where they
  are this step; `mass = inf` moves exactly by its velocity; impulses
  (`μ·closing speed`) reported per contact; `crushed` when caught between
  infinite masses, for the game to decide. Riding: a body is carried by
  the body it stood on.
- **The contact solve is Jacobi, and a body's share is limited by the
  level** (agent's): Jacobi so no body goes first; the limit because a
  light crate against a wall otherwise took nearly all of every round's
  overlap into the wall, and a heavy player walked through it.
- **World queries leave out every body and its descendants** (agent's):
  the world's copies of bodies are a step old, and a body's solid children
  are part of it (they only excluded the body's own node before).
- **A body with no `WorldTransform` yet waits a step** (agent's fix): on
  its first step the block placed it at the origin.
- **A body steps up onto a low body in the contact solve** (agent's fix,
  from the maze demo): the level's step-up leaves bodies out, so walking
  into a platform 0.2 high was an overlap pushed back sideways.

## 2026-12-20: the scene editor becomes an ECS workstream (draft design)

- **The editor is split into blocks** (owner: "I think we should split the
  editor into blocks so I can better understand the code"): today `Editor`
  does everything inside the one `EditScene` block, unseen in the graph.
  It becomes an ECS workstream like the sim with only the editor's blocks
  ([editor-blocks](../design/editor-blocks.md)).
- **Play takes the editor's world** (owner): one `Ecs`, the editor and the
  play workstream taking turns; the renderer's copy stays whole because
  `World::collect` tracks changes in the world, per set. Chosen over a
  chain of blocks passing a plain `World` along (a second, home-made ECS).

## 2026-12-21: the scene editor as blocks, built; the editor forwards during Play

- **During Play the editor forwards; it doesn't step the world** (owner:
  "Maybe during play, we should have the editor forward instructions
  rather than take back the world"). `Ecs::world()`/`world_mut()` are
  `AtomicRefCell` borrows: two threads on the world at once panics. A
  first build let the editor keep stepping as a guest (its stores writing
  only its own entities, strict turns with the play): dropped. Now the
  editor's Parallel phase is skipped while the play has the world, and
  Begin and End (which never touch it) forward the input, the view and
  the steps.
- **`RUN_PARALLEL`** (okami-block, agent's): a Begin block's `bool` output
  with that tag skips the step's Parallel phase when `false`; End still
  runs. A general way for a workstream to lend its world for a while,
  visible in the graph as a tagged output.
- **The play places the editor's camera** (agent's): a play-only block,
  `follow editor view`, takes the editor's view by mail (`PlayMail::View`):
  the editor's camera where the orbit camera is, or the `ViewCamera` moved
  onto the scene's camera so the renderer follows the game's camera the
  same step. okami-sim can't use okami-editor's `OrbitCamera` (it's the
  editor's dependency), so the editor's Begin orbits and the play only
  places.
- **The play's deltas still come back through the editor** (`PLAYED`), not
  straight to the renderer as the draft said: one chain of deltas for the
  renderer across both workstreams, and play steps paced by frames.
- **After ■ the view keeps where Play left the orbit camera**, through the
  scene's camera only if it was before ▶ (as before).

## 2026-12-22: dumping the world to a scene file

- **A dump button in the scene editor** (owner: "it would be useful to dump
  everything to a scene file so that we can recreate bugs like this ...
  add a dump option to the scene viewer that opens a save file dialog").
  The helper writes the world as it is (the played world during Play)
  and the extension asks where to save it once it's back, so the dump is
  of the moment of the click.
- **Flat** (owner's choice of three): every entity as it is, the hierarchy
  by name, no `Prefab`s once expanded; a component that makes entities of
  its own (`Maze`) is marked by the game (`set_generates`) and left out,
  or loading would make them twice. Rejected: waiting for components that
  expand into entities (step 5 of editor-blocks) first; writing only the
  file's entities plus overrides (entities spawned at run time have no
  stable names to match).
- **Every registered component must `Serialize`** (agent's): `add` requires
  it, so a dump never silently drops a type. The renderer's draws gained
  derives (`MeshDraw`, `SpriteDraw`, `TextDraw`, `SkinnedDraw`, `Sky`;
  `Pose` and `TextString` through their file forms).
- **During Play the play dumps** (agent's): the editor mails
  `PlayMail::Dump` and the play writes its world between its steps (only
  one thread may borrow the world); the text comes back in `PlayFrame`.
- **Snapping moved to the bottom left of the viewport** (owner), its own
  bar, out of the top-right toolbar; the error box sits above it.

## 2026-12-22: a cast that starts touching hits only if it closes

- **The maze's player stuck on a curb's rim** (owner's dump,
  `tmp.scene.toml`): its foot rested on the curb's edge 0.0001 deep,
  inside `CAST_TOLERANCE`, and `shape_cast` answered t = 0 to every
  motion, so each slide travelled nothing, every way, even straight off.
- **Fix in okami-geometry** (agent's): touching at the start (or within the
  tolerance), a cast is a hit only if the motion goes into B's normal by
  more than `CLOSING` (1e-4) of its length. Exact for convex shapes: under
  translation the gap is convex in t, so a gap not closing where they
  touch never closes. The relative threshold matters: the solver clips a
  motion onto the plane it touched, and rounding left a closing speed a
  hair above 0, which hit again and looped.
- Tests: `a_cast_already_touching_moving_away_or_along_misses`,
  `a_foot_on_a_rim_walks_off_it` (okami-geometry), and
  `a_foot_resting_on_a_curbs_rim_walks_every_way` (okami-sim, the dump's
  exact place; fails without the fix).

## 2026-12-22: brushes (generated scenes), designed

- **Brushes** (owner): generated scenes, an input plus generation with
  edits on top, a tool per kind; the first kind voxel brushes. Design in
  design/brushes.md with the owner's answers: types in Rust first (graphs
  later), a palette per grid, one brush per cell plus chunk generators
  (their own components, which set chunk size and rebuild policy), the
  grid in the scene file, edits as overrides by (cell or chunk, name),
  descriptions handed to one spawner, a changed cell's reach regenerated,
  run-time edits by `SetVoxels` messages, made entities shown under the
  grid, painting on faces, prefabs allowed. First slice: the runtime and
  its blocks.
- **Collision assets (step 7) wait** (owner: "primitives are probably good
  for the time being").

## 2026-12-22: voxel brushes, step 1 built

- **The runtime and its blocks** (design/brushes.md §8 step 1): okami-sim's
  `voxel` module; `VoxelBlocks` in the sim's, the play's and the editor's
  Parallel phases.
- **Chunk generators are functions of their component** (agent's): the
  engine's `ChunkGeneratorBlock<C>` counts edits and calls the game's
  function; a block factory gave a game nothing but bookkeeping to get
  wrong. Brush types may still be blocks.
- **The keeper adopts a grid whose made entities exist** (agent's): the
  editor and Play share one world; without this ▶ would make every brush
  a second time. Tested in okami-examples' editor test.
- **Generators named by their component's type name**, not a `TypeId`
  (agent's): readable, and a key a file can hold for overrides later.

## 2026-12-22: brush overrides (step 3)

- **An override is the made entity** (design/brushes.md §2): a
  `BrushOverride` file entity under the grid takes the place of what its
  brush names; its own components win. Which components are the brush's
  is kept on the entity (`BrushMade::written`), not in a block's state,
  so the editor's and the play's spawners agree in their shared world.
- **Made `Transform`s are written typed** (agent's): `propagate
  transforms` takes only `Store<Transform>` writes; through the
  `DynamicStore` an existing entity's world transform came a step late
  (the blocks level's tiles were laid at the grid's corner).
- **Paint and goals stay `Block` fields, set by overrides** (owner: "just
  allow the user to select the entity of the face they care about and
  edit its properties"), not brushes of their own beside a face.
- **A face is an entity** (owner: "separate entity per face is the best.
  That entity will be responsible for its color"): okami-demos' `block`
  brush makes a `Tile` per open face; a face's paint and goal are its
  tile's, set by an override of the tile.

## 2026-12-22: sim blocks in the editor (`Block::in_editor`)

- **A sim block says whether it runs in the scene editor too** (owner:
  "allow sim blocks to specify whether they should be included in the
  editor's pipeline"; asked: on the block type, and okami's as well as
  the game's). `Block::in_editor() -> bool`, false by default. Why: the
  editor showed what brushes made but not what the game's blocks do to
  it (okami-demos' tile colours and goals); a special case per block
  (as the voxel blocks were) doesn't scale.
- **`Game::add` takes a factory** (`game.add("tiles", Tiles::default)`):
  the sim, Play and the editor each need their own instance. The sim asks
  one made instance `in_editor()` and hands the editor the factories that
  say yes (`editor_blocks`, through Play's `AwaitPlay`).
- **Their debug drawing joins the editor's frame** through a late
  `DebugDrawLinks` into `FrameDrawing`'s second, unlinked input: blocks
  draw as they do in the sim, nothing linked by hand.
- **okami-demos splits `Level`** into `Tiles` (draws paint and goals,
  editor too) and `Level` (says when the level is complete, played only).

## 2026-12-22: a voxel grid's palette and cells aren't edited in Properties

- **Fields a tool writes are hidden from Properties** (owner: "I shouldn't
  be able to edit cells in the voxel grid, or the palette. Please remove
  these from the editor"). `ComponentRegistry::set_tool_fields(name,
  fields)`, sent in `ready { tool_fields }`; the extension drops them
  from the selected entity's components. A general mark, not a
  `VoxelGrid` special case in the extension: any component may have
  fields only its tool writes. They stay in the file and are read as ever.

## 2026-12-22: picking what a brush made

- **A click on a made entity selects it, not its grid** (owner: "I can't
  select any of the other blocks besides the ones that have a source or
  goal"). Named by `MadeRef` (grid index, cell or chunk, name), not a
  world entity: made entities are made again with every text, and the
  name is what an override holds.
- **An override is written at the first edit, not at the click**
  (agent's): clicking around mustn't fill the file with empty
  overrides. It carries the edited component whole, as it was, since an
  override's component replaces the brush's whole.
- **The outermost made entity below the file's is picked** (agent's): an
  override is placed under the grid, so a made entity under another made
  one would be moved in the wrong space.

## 2026-12-22: a voxel grid's editor icon

- **A voxel grid without an `EditorIcon` gets one** (owner: "add an
  editor icon for a voxel grid"): Codicons' `table` (added to `Icon`),
  drawn by the editor's `icons` as lights' and cameras' are, at the
  grid's origin. A click on it selects the grid (a click on what it
  made selects that).
- **An override shows its brush's components** (owner: "is it possible
  for us to still see the other components that haven't been
  overridden"): the helper says the selected override's components as
  the world has them (`made_components`); Properties shows those the file
  doesn't write, dimmed. An edit copies the component whole first
  (agent's): an override's component replaces the brush's whole, so
  writing one field alone would put the rest back to defaults (a tile's
  rotation and scale lost on a move).


## 2026-12-22: the voxel painting tool (brushes step 4)

- **Picked by a ray through the grid, not the renderer's IdPass**
  (design §7): an empty cell isn't drawn, and what a brush makes needn't
  fill its cell, so the helper walks the sparse cells (a DDA) in the
  grid's own space. The floor (layer 0) is where an empty grid starts.
- **A fourth mode, not a separate tool** (agent's): painting and moving
  can't both have a click; as a mode of the gizmo's toolbar (B) the view
  knows whose clicks are whose, and W/E/R/B switch as one row.
- **Ctrl/Cmd erases; replace is a toggle** (agent's): Shift already pans
  and Alt is VS Code's; the pointer carries only Shift and Ctrl/Cmd.
- **The grid is written in the world at once, and the text follows**
  (agent's): the brushes make the new cell without waiting for the
  extension's round trip, and a second click before the text comes back
  paints on the first. Each `voxels_painted` carries the whole grid, so
  edits applied in order end where the last click left it.
- **The preview shows depth, not just a box** (owner: "very difficult to
  tell where I am placing things"; the how is the agent's): an outline
  alone gives no sense of how far away a cell is. The ghost is depth
  tested (it hides behind walls, as the cell would), with a faint copy on
  top so it's never lost; the layer's grid and the line to the floor say
  which height and which column it's in.

## 2026-12-22: painting strokes

- **A drag paints; the right button turns the view** (owner asked for
  brush drags; the split is the agent's): a left drag can't both turn the
  view and paint. Right-drag already turned it, Shift and the middle
  button pan.
- **A stroke keeps to its first plane** (agent's, as voxel editors do):
  following the ray each move would climb the cells the stroke has just
  painted, building a staircase towards the camera. On one plane a drag
  makes a row on the floor or a layer on a wall.
- **One edit a stroke** (agent's): the file is written when the stroke
  is let go, so undo takes back what one drag did; the world has the
  cells as it goes, so what's painted shows at once.

## 2026-12-22: painting rectangles

- **A toggle, not a modifier** (agent's): Shift already pans the view and
  Ctrl/Cmd erases, so a rectangle is a toolbar toggle (`shape: rect`)
  that combines with replace and with erasing.
- **Painted again from the grid as it was** (agent's): as the corner
  moves the rectangle can shrink; painting over the stroke's own cells
  would leave the larger one's behind.

## 2026-12-22: raising a rectangle into a box

- **Shift during the drag** (agent's; owner asked how to size the third
  dimension): Shift at the press pans the view, but once a paint drag
  has begun the view ignores it, so it is free to mean "height". A
  second drag or a toolbar height field would cost a step for every box.
- **The height read on an upright plane through the far corner, facing
  the camera** (agent's): the drag's own plane can't give a height (the
  ray meets it at one height only), and a plane facing the camera turns
  vertical pointer motion into height at any angle the view is turned.
- **Erase and replace start on the floor's cell when nothing is hit**
  (owner: "Rectangle erase doesn't let me start on an empty block"):
  before, a stroke that erased had to begin on a painted cell.

## 2026-12-22: a stroke clears what it leaves behind

- **Overrides of erased or repainted cells are deleted with the stroke**
  (owner chose the cleanup; how is agent's): left in the file, made again
  from the text with no brush to adopt them, they were bare entities of
  their own components (a `Block` with no box). Repainting counts: the
  cell's brush is another type's, which won't make what they name. The
  helper lists them (`gone`), the extension deletes them in the stroke's
  edit, so one undo restores both.
- **A type leaves the palette only when the stroke erased its last
  cell**: types already unused (written by hand) aren't the stroke's to
  remove. Numbers aren't reused until the highest goes (`id_for` takes
  the highest plus one), so no cell changes meaning.

## 2026-12-22: made entities in the Scene panel

- **The helper says the list; the panel doesn't read the world**
  (agent's): what brushes made isn't in the text the panel parses, and
  only the helper runs the brushes. `made { entities }` is said whole
  whenever it changes (compared with what was said): a grid's few
  hundred entries are small, and a whole list can't drift.
- **A group per cell or chunk, collapsed** (owner's §7: "grouped by cell
  and by chunk, greyed"): a level's grid makes hundreds; collapsed they
  don't bury the file's entities.
- **Overrides aren't listed twice**: they are the file's entities, shown
  from the text under the grid already.
- **Selecting by name is answered as a pick** (agent's): the extension
  needs the made entity's components for Properties, which only the
  helper has; `picked { made, components }` already carries them.

## 2026-12-22: no paint preview without focus

- **The page hides it** (owner: "if the scene window doesn't have focus,
  it doesn't activate the brush placement helper"): unfocused, Ctrl/Cmd
  can't reach the page, so the preview could show the wrong action. The
  page says the pointer left (on blur, once for unfocused moves), and
  where it is again when focus returns. Only while painting: the gizmo's
  hover still follows the pointer.
- **The click that brings focus back doesn't paint** (owner: "if I click
  back into focus, it doesn't place something"): its press, its drag and
  its release aren't sent while painting; its release says where the
  pointer is (the preview back). The focus event can come just before
  the press or after it, so a press within 150 ms of focus counts too.

## 2026-12-22: the brush palette

- **Icons given in Rust at registration** (owner's choice): beside the
  brush; `.icon(BrushIcon)` on what `voxel_brush` returns
  (`BrushType`), so registering stays one statement.
- **Any texture asset, a part in fractions** (owner's choice of any
  asset; fractions agent's): a picture file is shown as it is, anything
  else as its thumbnail, which is smaller than the asset: fractions mean
  the same part at any size. `cell(column, row, columns, rows)` for
  atlases of equal icons.
- **A VS Code side view** (owner's choice), webview (pictures).
- **Number keys the user gives** (owner: "The user should be able to
  assign number keys to brushes in the palette"): a digit pressed over a
  tile, one brush a digit, kept in the workspace's state (the user's
  setup, not the project's file); 1–9 in the viewport pick, and turn to
  painting.

## 2026-12-22: brush sets

- **A brush's sets given at registration** (owner's choice): `.set(name)`
  on `BrushType`, beside `.icon`; a type may be in several.
- **A grid naming no sets takes every brush** (owner's choice): scenes
  from before keep working.
- **The palette shows the painted grid's sets** (owner's choice), grouped
  by set; the painted grid is the paint tool's own choice (selected grid,
  the grid of the selection, the only grid), said by the helper as
  `paint_sets`, so the palette and the tool never disagree.
- **Outside the sets: refused in the editor** (owner's choice), by the
  paint block (the authority), not only the page; the game's `SetVoxels`
  isn't checked: sets are for editing.
- **`sets` always written** (agent's): Properties lists a component's
  fields from its default's serialization, so an empty list left out
  would never be offered there.

## 2026-12-22: pixel grids and the orthographic camera

[2d.md](../design/2d.md) step 1.

- **One core over two dimensions** (owner's choice: own component,
  shared core): `Dim` (`Voxels`, `Pixels`) gives the cell and size types,
  the component's name and the tags; the keeper, collector, brush blocks
  and chunk generators are generic over it. Cells are kept in 3D inside
  (`VoxelCells`, a pixel's z always 0), so storage, chunks and the
  spawner are shared; a 2D brush only ever sees `IVec2`.
- **Separate tags per dimension** (agent's): a voxel brush never hears a
  pixel grid, and a brush kind belongs to one dimension.
- **`BrushEvent.now`, `BuildChunk.now`** (agent's): renamed from
  `voxels`, which read wrongly for a pixel grid. okami-demos updated.
- **Plain-function brushes still make only on `Create`** (unchanged): a
  neighbour's change is heard by block brushes.
- **The paint tool paints a pixel grid as one layer of voxels**
  (agent's): the block converts it in and out, so strokes, rows,
  rectangles, sets and overrides are the same code; Shift (boxes) does
  nothing on a pixel grid.
- **`Camera.projection` and `height`** (owner's choice: orthographic);
  `half_height_at`/`world_per_pixel` (agent's) so shadows and the gizmo
  ask the lens instead of reading `fov_y`.

## 2026-12-22: the editor's 2D view

[2d.md](../design/2d.md) step 2.

- **Flat is a mode of `OrbitCamera`, not a second camera** (agent's): its
  `distance` still sizes the view (`half_height`), so panning, zooming,
  Play's view and the handover between them work unchanged; the eye sits
  500 in front of the target along +Z, so near and far don't move with
  the zoom.
- **A plain left drag does nothing in 2D** (the owner's decision 5 names
  middle/right drag and Space + left for panning): it stays a click.
  Shift + left pans too, as in 3D.
- **Space travels with the pointer** (`Pointer.space`, agent's): the
  webview tracks it (not while playing: then it's the game's key), so the
  helper needs no key state of its own.
- **2D is read from the file** (`Edited::is_2d`: a `Scene2D` among the
  file's own entities, agent's), by the view and the gizmo each; a nested
  scene's `Scene2D` doesn't make the file 2D. The view asks only once the
  file's entities are placed: a new text (every paint stroke writes one)
  leaves the `Scene2D` out of the world for a step, and asking then flipped
  the view to 3D and back, homing it (the "camera resets after painting"
  bug, 2026-12-22).
- **Velocities go to the kinematic solver as commands, not through the
  ECS** (owner, 2026-12-22: "feed all velocity updates into the solver,
  rather than the ECS store"). A `Store<KinematicBody>` write lands at the
  end of the step, so the body moved by it a step later, and a game reading
  `KinematicMotion` saw the move of the velocity before last (the
  platformer's jump zigzagged between two chains). `BodyCommands`, linked
  late into `MoveKinematicBodies` like debug drawing into its collector,
  moves bodies the step they're sent. Commands are **changes that add up**
  (owner's choice over last-wins), so a push and a run don't fight;
  `KinematicBody::velocity` is the solver's record. Teleports are commands
  too (owner), replacing the `Teleport` component of earlier that day.
- **2D collision is the 3D collision in one plane** (owner, 2026-12-22):
  `Collider2D` (rect, circle, capsule) is the matching 3D collider
  flattened onto z = 0, and a kinematic body with one is locked out of z
  inside the solver, not after it (velocity, move, contact corrections,
  push-out), so mixed 3D geometry can't push it off its plane. Flattening
  rather than extruding deep keeps circles and capsules meeting whatever
  z their sprites are layered at.
- **Prefabs are named `.prefab.toml`** (owner, 2026-12-22: "label prefabs
  with .prefab.toml"). Nothing else differs: the same file format, the
  same `SceneImporter`, generators in either, the scene editor opens both,
  and either may be placed by a `Prefab` or started as the game's scene;
  the name only says how it's meant to be used. The suffixes are listed
  once in Rust (`okami_asset::import::SCENE_EXTENSIONS`, `is_scene`; the
  WebAssembly webview and okami-engine, which can't depend on okami-asset,
  repeat the two) and once in the extension (`sceneFiles.js`). A prefab
  builds to `a.prefab.toml.scene`, apart from a scene `a.scene.toml`'s
  `a.scene`.

## 2026-12-22: the Scenes view is the content browser, scenes only

The owner wanted a scene browser and asked that it be "just the content
browser with a flag switched", showing every scene even outside the top
content folder. So it is the same `ContentBrowser` (`ContentBrowser::scenes`,
the webview app `scenes`) and the same `contentPanel.js` code registered as
a second view: the flag only changes what's listed (every scene of the content
folder, flat; prefabs left out, owner's choice) and leaves out folder-making and
importing. It follows the Content view's content folder, since a browser
holds one folder and its thumbnails are drawn per folder.

## 2026-12-22: scene thumbnails drawn by the project's app

Scene thumbnails showed no brushes: `okami-thumbnails` is okami's program
and has no game code, so voxel and pixel grids made nothing. Asked how to
fix it, the owner chose the project's app run headless after builds
(over thumbnails grabbed from the scene editor on save). The mode
(`OKAMI_THUMBNAILS`) is the scene editor's helper driven by a workstream
in VS Code's place, so every scene is made exactly as the editor makes it
(the game's brushes, chunk generators and in-editor blocks) and nothing
new needs to know how. Its pictures are kept apart (`@thumbnails/game/`,
its own index) rather than merged into okami's index, so neither program
deletes the other's; VS Code prefers the game's. Their keys include the
app's build, since the game's code decides what brushes make. Found on the
way: the helper panicked at every quit (the play's Parallel phase running
on the editor's world after its Begin was interrupted); fixed with
`RUN_PARALLEL`.

## 2026-12-22: collision layers by name, a matrix in the project's settings

Colliders' `layers` and `mask` were bare `u32`s, edited as numbers. The
owner asked to define layers in the project settings and edit them better;
asked, they chose names in files (not numbers), a matrix of which layers
hit in `[modules.sim.collision_layers]` (a collider picks its layers, its
mask from the matrix unless it sets one), and a drop-down of checkboxes.
The bits are the run's own, never saved, so the table's order (alphabetical,
as `toml` reads it) can move them freely. The matrix is symmetric (either
naming the other is enough), as a collision matrix reads. With no layers
declared any name reads as every layer, so tools without the project's
config (okami-thumbnails) still load scenes. Editors find fields of layers
by type through the probe (a newtype named `CollisionLayers`), not by
field name. Layers aren't renamed in Project Settings: files name them, so a
rename there alone would break them. docs/design/collision.md §12.

## 2026-12-22: Properties opens on a double-click in the scene editor

Selecting an entity (viewport or Scene panel) no longer reveals the
Properties view; it still makes Properties follow the scene editor, so an
open view updates. A double-click opens it. Owner's request. The Scene
panel's tree view has no double-click event, so each row gets a command
and two clicks on the same row within 500 ms count as one.

Later the same day (owner: yes, the graph views too): the Behaviours,
State Machines, inspector (Graph and Blocks tabs) and Workstreams graph
views open Properties only on a double-click on a node too. The graph
canvas reports the node double-clicked (`CanvasResponse::double_clicked`);
the views post `show_properties` (the Workstreams graph its `picked`).
A selection still makes Properties follow. A State Machines double-click
also still enters the state in a running preview.

## 2026-12-23: scenes, stateless blocks, SceneState and GlobalState (draft)

The owner wants one editor helper to serve every scene editor tab, each tab
its own scene in the same workstreams. An audit found most of a tab's state
in blocks' fields (`#[state]`, 86 of them), the sim's caches keyed by
entity, and the renderer's one target. Decided with the owner: **scene** is
what an ECS database stores (several per workstream, by a UUID; entity ids
stay unique across them; singletons for a scene's one-of-a-kind data),
**prefab** what is loaded as an asset; blocks are function blocks (pure but
for declared state) or composites (structure only); state is
`SceneState<T>` (per scene, private) or `GlobalState<T>` (devices, owners'
work, memos, audio; checked by an interleaving test); GPU objects of a view
keyed by scene and view; streamed assets as versions. The owner chose
"State" over "Cache". docs/design/scenes-and-state.md.

## 2026-12-23: renames, step 1 of scenes-and-state

The words of docs/design/scenes-and-state.md §1, no change in behaviour.
The component placing a prefab, `Prefab { scene }`, is now
`PrefabInstance { prefab }` (files: `[entity.PrefabInstance] prefab =`).
The loaded asset `Scene` is now `Prefab`, with `PrefabEntity`,
`PrefabImporter`, `PrefabParams`, `PrefabIndex`, `MAX_PREFAB_DEPTH`,
`PrefabBackend`, `PrefabUploader`; okami-ecs's `scene.rs` is `prefab.rs`.
Kept: the asset kind's strings (`KIND`, `OUTPUT`: `"scene"`, which name
compiled files and the kinds the extension switches on), the protocol's
`Scene` messages, `Scene2D`, `SceneText`, `SceneCommand`/`SceneEvent`,
and private structs named `Scene` (the gizmo's, the collision world's).


## 2026-12-23: one world, a scene forest; scenes-and-state dropped

The owner reversed scenes-and-state: rather than several ECS databases per
workstream (by `SceneId`) and blocks without state (`SceneState`/
`GlobalState`), one ECS world whose scenes are roots of its entity tree,
scene-level data on the roots, structures such as collision built per root,
and blocks keeping their own state. Its steps 2–3 (built on branches) were
dropped; the `Prefab`/`PrefabInstance` renames were kept, the ECS database
stays `World`. Kept from it too: only blocks without children process. The
owner chose to skip a composite's `process` rather than refuse it, with a
compile-time flag from `#[okami_block::block]` and a warning when the
workstream is built (whether a block has children is known only then).
docs/design/scene-forest.md.

## 2026-12-23: a scene's root is any entity without a parent

Offered a `Scene` marker component, the owner chose the plain rule: every
entity without a parent is a scene's root. The scene's globals
(`RenderSceneGlobals`) and material values moved from an entity of their
own onto the root; the sim's `SceneClock` gives roots placed from a scene
file their globals and keeps each root's time. A game's parentless entity is
a scene of its own (no globals unless it's given them).

## 2026-12-23: every active view drawn; Disabled scenes

Step 2 of scene-forest first hid every scene but the one looked through;
the owner rejected that ("the renderer should just render all views that
are active") and asked for a disabled marker that the editor's hidden tabs
put on their roots. Built: a camera's `View { target, shows }` (replacing
the `ViewCamera` marker), one view per target; `Frame` makes a
`FrameView` per active view from its own scene; frustums of every view
in one list (`MAX_FRUSTUMS` = 64, a `u64` mask per entity in `Visible`);
a bounds tree per scene root, parentless entities sharing one so a flat
world stays one tree; bundles, colour, tone-mapping and ID passes per
view. `Disabled` is a component, not a project tag: tags are names a
project declares, this one is the engine's and must reach the renderer in
`RenderSet` (with `Parent` and `View`). The editor's tab says
`visible { on }`; `scene text` disables the edited root while hidden.
Limits accepted for now: a material's values from the first view's scene,
picks through one view, sprite depth by the first view seeing it.

## 2026-12-24: the scene editor's tabs in one helper (scene forest 3b)

Every scene editor command and event names its tab; a tab is an
editor-only entity, its camera, holding the tab's state as components
(`SceneTextState`, `ViewState`, ...) rather than maps in blocks (the
owner's choice), so blocks keep only what's every tab's (loaded brush
sets, retired scenes, the renderer's pictures). One render step draws
every tab's view into its own named target; each tab is paced on its own.
A tab's `open` is passed to the Parallel blocks again the step after, once
its entity is in the world (spawns land at the end of a step). Debug
drawing is per scene, so a tab's gizmo and outline show only in its
picture. The default tab `""` keeps the one-tab protocol working (the
extension, tests and thumbnails) until the extension shares a helper (3d).

## 2026-12-24: one tab plays; the others' scenes left out (scene forest 3c)

Play runs on the one world every tab is in, so the play must not touch
the other tabs' scenes. Rather than a filter in every block, the world
keeps a set of excluded scene roots (`World::exclude_scenes`) that queries,
`Changed`s and tag look-ups skip at refresh; `get` still reads anything
(an id is a deliberate reference). It's world state, not a workstream's,
because the editor and the play share the world but never run at once;
the editor clears it when the world comes back. Nothing is excluded by
default and then it costs nothing; with exclusions each candidate walks up
to its root, which is fine for the editor's few scenes.

## 2026-12-24: one scene editor helper per project (scene forest 3d)

The extension's scene tabs share one helper process per project
(`sharedHelper.js`) instead of one each: one build, one GPU device, one
content load, and a scene opens at once once the helper runs. It gives each
tab a handle like a process of its own (`send`, `stop`, `restart`), so the
scene editor's code hardly changed; the handle names the tab in commands
and filters events by it. The helper is kept 30 s after its last tab
closes, so closing and reopening a scene doesn't rebuild and reload.
Restart is for every tab at once (they share the process). The default tab
`""` stays for tests, thumbnails and anyone running the helper by hand.


## 2026-12-24: debug drawing is always a scene's

Owner: debug draw calls must specify a scene. Drawing that wasn't scoped
used to be drawn in every view, so once scene tabs shared one helper, a
game played in one tab (the blocks level's path) showed in another (the
maze). Now `DebugDraw` holds only per-scene drawing: `draw.scene(root)` is
a `SceneDraw` (the two layers), drawn by the views showing that scene and
by views of the whole world (a top-level camera without `View::shows`,
i.e. a game), which draw every scene's. Making it the only way in means
the compiler finds every block that forgot, instead of a leak someone
notices in another tab. The renderer's bounds view keeps the top-level
entities' shared tree: each leaf in its own scene, the branches with the
last leaf's (they mean something only in a view of the whole world).

## 2026-12-24: scenes kept apart (scene forest step 4)

Several scenes in one world must run without touching each other, even in
the same place (the editor's tabs). Behaviours' names, `child { tag }` and
the collision trees already stayed in their scene; what didn't was game
code asking the whole world ("the first player", every scene's coins),
world-wide collision queries (a body in one tab crushed by another tab's
falling body) and per-scene state in block fields. Owner's choices: a
grouping helper on query views (`by_scene`, `in_scene`) rather than
per-scene queries; per-scene tag look-ups added beside the world-wide
ones; a scene's state a component on its root. Tags by scene filter the
world-wide set instead of keeping a second index per root, which every
reparenting would have to move. Collision gets one scoped view
(`CollisionWorld::within`) rather than a scoped copy of each query, so the
kinematic solver's helpers only change type. Input stays the window's,
handed to every scene.

## 2026-12-24: CSG objects' meshes are made in the sim, aligned to the object

CSG objects (design/csg.md step 2) are built by one sim block, `csg
keeper`. It rebuilds the whole object whenever anything about it changes,
since CSG isn't local, and makes one mesh per material. Those meshes are
inserted into the registry and reach content through the block's own
outbox (requesting `Mesh::LOAD`), not through a `MailSender`, so the link
shows in the graph. Face UVs are projected along the **object's** axes,
not the world's: moving an object then carries its textures with it,
which suits prefabs placed many times. Made entities are left out of
dumps because the object makes them again.

## 2026-12-24: a collision mesh's front end is its BVH

`CollisionMesh` (okami-asset) holds an `Arc<TriangleMesh>`, built once
when it's made, instead of having the sim keep backends from `Loaded<T>`
in the ECS's asset section, as collision.md §8 planned. Nothing but
collision reads it, every collider naming it shares the `Arc`, and
`ColliderChanges` needs no extra block or lookup. The cost is that
okami-asset now depends on okami-geometry, which only needs glam.
`Collider` stops being `Copy` because its mesh shape holds a `Resource`.

## 2026-12-24: CSG faces picked without a face mode

csg.md §6 planned a face mode (a key, like B for painting). A click on a
CSG object already has to find the face it hit to know which primitive
it picked (the ID pass only knows the object's mesh), so the click
selects both: the primitive (the gizmo's) and its face (outlined, its
brush a `Face: <name>` section first in Properties). It saves a mode to
switch in and out of, and nothing is lost: the primitive's components
are still below the face's section.

## 2026-12-24: no blank frame when an edit remakes a scene

Editing a CSG face in Properties made the object flicker. Two gaps added
up, and both are fixed where they arise rather than in the CSG keeper.

- **The renderer** drew a delta whose meshes hadn't come. A mesh made in
  code is loaded in the registry at once, but its data comes through
  content, often after the sim's delta. `GpuUploader` now waits (at most
  100 ms) for the loaded meshes the step's deltas name. This covers
  every mesh made in code, not only CSG's.
- **The editor** replaced the edited scene's root in one step, while the
  new root's entities, and what's made of them, only exist a step or two
  later. The new root now stays `Disabled`, with the tab's view on the old
  one, until its entities are in the world.

A first attempt kept the old meshes in the CSG keeper until the new ones
loaded. It didn't help with edits: the editor remakes the whole scene, so
the old object and its meshes go with the old root.

## 2026-12-24: brush mode a toggle on the selected brush base; `Hidden`; mesh primitives

Owner's design (csg.md §9).
- B toggles brush mode. It works on the selected brush base only: a
  grid's painting tools, or a CSG's geometry editing. The fallback to the
  file's only grid goes.
- A new `Hidden` component: not drawn and not picked, still simulated and
  colliding, inherited by children. `Disabled` is meant to stop
  simulation too, which it doesn't yet.
- In CSG brush mode, what face brushes made is hidden. Shift-click
  selects vertices, edges and faces, and the gizmo moves them; rotating a
  face tilts it. Face brushes are applied from the palette to the
  selected faces.
- Brushes needn't be convex. Primitives that can't stay boxes or wedges
  become closed polygon meshes, kept as a half-edge structure while
  editing and stored as vertices, face loops and face names. The BSP
  already takes any closed solid.

## 2026-12-24: errors as VS Code notifications

The owner: errors the viewers showed in their pages (the scene editor's
load error banner, a graph view's failure, the projects page's line) are
sent through VS Code's notifications instead. `notify.js` shows each once
until it changes; a scene's load error only if it's still wrong a second
later, so typing doesn't raise one per keystroke. Errors that describe the
content (compile errors in the inspector, a machine that doesn't parse)
stay in their views.

## 2026-12-24: CSG brush mode has two modes, not Shift-click

The owner found Shift-click element selection "kinda janky": brush mode
on a CSG object is now object mode (clicks select primitives, the gizmo
moves them) or geometry edit (plain clicks pick vertices, edges and faces,
Ctrl/Cmd adds; what a click would pick always drawn; no gizmo), switched
by two toolbar buttons or Tab (`csg_edit { geometry }`). Shift pans again,
as everywhere else.

## 2026-12-24: CSG geometry edit selects one kind at a time, and by boxes

The owner asked for box selection, with vertex, edge and face modes. The
mode governs clicks as well as boxes (Blender's select modes): a click
can't pick a vertex when a face was meant. A left drag is the box (the
view turns with the right button then, as while the painting tool is
on); it selects the visible elements wholly inside it (the owner first
chose those it touches, then asked for wholly inside: a face is wholly
inside when every corner of it as the solid has it is), Ctrl/Cmd adding, Ctrl/Cmd+Alt taking away. Keys 1, 2, 3
switch kinds, taken from the palette's number keys while brush mode is on
a CSG object (the palette has no number keys for face brushes yet).
Faces are found by rays cast over the box rather than by polygon
overlap: only faces seen count, and the solid's raycast already says
which face is seen at a pixel.

## 2026-12-24: CSG push and pull: a face moves its own corners

Step 4 of csg.md §9. A box's face, or a wedge's bottom, back or side,
moves its own corners and no others, so a wedge's slope tilts when its
bottom or back moves (the slope shares their edges). That is what moving a
face's vertices does, which is how step 5 will move faces of mesh
primitives, so the two agree. A wedge's slope can't move its corners
alone and stay a wedge, so it grows the wedge evenly about the bottom
back edge, the slope moving parallel to itself. Drags snap to the move
snap step, not the object's `grid` (csg.md said `grid`, but it is a
rounding before CSG, 0.001-ish, too fine to drag by). The arrow shows in
any of W/E/R until rotating and scaling elements come.


## 2026-12-24: CSG faces are dragged, one at a time

The owner, after trying step 4: a face is pushed by dragging the face
itself, not a one-arrow gizmo on the selected faces, and only one face is
selected at a time. In face mode a press selects the face under it and
its drag pushes it, so nothing has to be selected first; faces have no
box and Ctrl/Cmd doesn't add (`selection` keeps only the last face
whatever it's told). The drag moved from `gizmo` to `elements`, which
already keeps the object's solid to find the face pressed and where;
`Gizmo::single` went with it. The pointer follows the normal's line
through the point pressed, except a face seen nearly head-on, where that
line hardly moves on screen: there dragging up pushes out.

## 2026-12-24: CSG vertices and edges moved by the gizmo

Step 5 of csg.md §9, without tilting faces. With vertices or edges
selected, the W/E/R gizmo is on their centre, along the world's axes (the
selection can span several primitives, each its own axes), snapped to
the magnet's steps like every gizmo drag. It reuses the entity gizmo's
`Drag` and its change math, applied to points in the world and mapped
back into each primitive's space, so the three modes behave as they do
for entities. A box or wedge becomes a mesh on the first move; its
corners keep their numbers, so the selection stays. The file holds only
the loops (`MeshShape`); the checks pair each directed edge with its
reverse, which is what a half-edge structure's twins give, so none is
kept until an edit needs walking round vertices. The crossing check is
pairwise over triangles with a box test, fine for brushes of tens of
faces. A press on the gizmo takes it, so in the small test view clicks
beside a selected vertex had to move.

## 2026-12-24: a CSG face is one polygon again after the BSP

The owner saw many needless lines on the courtyard's floor. The csg.js
BSP splits a polygon along every node plane it spans, across its whole
width, and never joins the pieces: the floor's top was 54 pieces and 159
triangles. Kept the BSP (robust, already tested) and merged each face's
pieces after it instead of choosing split planes better (helps a little)
or a new boolean method (cuts only where surfaces meet, but a rewrite
needing exact arithmetic). Shared edges cancel, the boundary is traced
into outlines and holes, then T-junctions are mended once more, so only
neighbours' real corners stay in edges. Triangulated by `earcut` (the
Mapbox algorithm; holes handled, no panics on bad geometry, only on bad
hole indices, which we make), its triangles split where a ring vertex
lies on an edge, since earcut drops vertices on straight stretches. A
merge that doesn't cover the pieces' area keeps the pieces. Loops are
traced in a fixed order (`BTreeMap`s), as the same edits must make the
same solid. `Face.polygons` became `Face.triangles` for game brush types,
as the polygons are no longer convex. The courtyard: 1009 polygons and
2278 triangles became 85 and 288.

## 2026-12-24: a click on a CSG object selects the primitive whole

The owner: with brush mode off, selecting a brush does exactly what
brush mode's object mode does; brush mode differs only in hiding what
the faces' brushes made. So clicks no longer select a face (the
`selection` block keeps none). A face's brush is edited in Properties
when geometry edit selects that one face; its edits go to the face's
primitive, as geometry edit selects the object. A selected or hovered
face in geometry edit is drawn as what's left of it in the solid (its
merged polygons, holes and all), not the primitive's whole face, which
showed parts cut away or covered. The `face` fields of `picked`/`select`
and `Selected` stay, unused by clicks, until something needs them or
they're cleaned away.

## 2026-12-24: a selected CSG face has the gizmo too

The owner: in face mode the W/E/R gizmo is shown on the selected face,
and using it is the same as selecting the face's corners; a drag on the
face that doesn't touch the gizmo still pushes it along its normal. The
gizmo block's `points` takes a face's corners (its loop, numbered as
the primitive's mesh has them), so everything else is the vertex
gizmo's. The gizmo takes a press on its handles before the view sees
it, so the push starts only off the gizmo; its handles sit on the
face's middle, so there the gizmo wins.

## 2026-12-24: CSG geometry edit without select modes

The owner, after trying vertex, edge and face modes: back to clicks that
pick whatever is under the pointer (a vertex first, then an edge, then a
face), and a left drag that boxes vertices. Asked about the rest: the
push starts from a drag on the selected face (elsewhere a drag is the
box; the face's gizmo moves it too); a box takes only vertices; and
Ctrl/Cmd-click mixes vertices, edges and faces freely (Properties shows
a face's brush only when that face alone is selected). `csg_edit` lost
`select` and the protocol `ElementKind`. The view can't tell a press on
the selected face (it asks `elements` before `elements` runs), so it
still asks for a box, which `elements` ignores while it pushes. Faces
few pixels across (the front of a floor seen from above, in a small
view) are all within their edges' reach and so can't be clicked: zoom
in, or click the edges and vertices instead.

## 2026-12-24: CSG face mode and vertex mode, X-ray

Without select modes, pushing a face took two steps (click it, then
drag it). The owner liked dragging a face straight away, so brush mode
on a CSG object has three modes, cycled by Tab: object, face and vertex
(`csg_edit { mode, xray }`, `CsgMode`). Face mode is the old face mode: a
press selects the face seen and its drag pushes it, one face at a time,
no box. Vertex mode takes vertices and edges: a click picks a vertex,
else an edge, and a drag boxes vertices. X-ray, the owner's, is a toggle
in vertex mode that draws every vertex and edge and lets clicks and
boxes pick them whether seen or not (`Sight::xray`: anything on screen
counts as seen). Face brushes are applied in face mode, by a palette tile
or by the number the user gave it. That number was stored before, but
CSG tiles never showed it and the viewport ignored digits on a CSG
object.

X-ray is on by default (owner, the same day): the page starts with it on unless it was turned off, and so do `csg_edit` without `xray` and the helper's `ViewState`.

## 2026-12-24: CSG splits only what's near, and builds by islands

The owner worried that with many surfaces the BSP pollutes the CSG far
away: a plane is infinite, so csg.js splits every polygon one crosses,
and every edit rebuilt the whole object. Chunks were weighed and put off.
They are exact, because CSG is local, and they'd help culling, but they
cut faces at the seams, which the editor's whole-face selection and
pushing would have to undo. Asked to choose, the owner took the two
cheaper steps. First, each BSP keeps its solid's box, so a polygon clear
of it is decided without the tree. Second, islands of touching
primitives are built alone and cached, so an edit rebuilds only its
island. The results are the same as before (the tests compare them).
Chunks come next if a level joined to one floor gets slow.

## 2026-12-25: CI on GitHub Actions, through a merge queue

The owner asked for CI on GitHub, and is turning on a merge queue: `main`
is only changed through the queue, and the queue runs CI. Asked to
choose, the owner took Linux and Windows (macOS runners can't render),
pull requests plus the merge queue plus pushes to `main` as the triggers,
and a looser golden-image check in CI. The runners have no GPU, so they
render in software (lavapipe, WARP), and those differ from a GPU by more
than the strict check allows (3/255 on 0.1% of pixels). `OKAMI_CI`
selects 16/255 on 2% instead, a first guess to tighten once CI's real
differences are known. No `cargo fmt` check: okami isn't formatted by
rustfmt.

macOS was added the same day at the owner's asking. Its Apple-silicon
runners render with Metal on the host's GPU through the VM's paravirtual
device; the old Intel runners had none, which is why it was first left
out. It also gets the looser golden check until its numbers are known.

On the first run, okami-preview's tests segfaulted on Linux (lavapipe:
twelve engines, each with its GPU device, created side by side in one test
process). CI's tests therefore run under cargo-nextest, a process per test,
as wgpu's own CI does: a driver crash fails one test, named, and the
registries' global state is never shared between tests. Doc tests run apart
(`cargo test --doc`), since nextest skips them.

Then CI was made to run only in the merge queue (and by hand), the owner
finding a run before merging overkill. Pull requests start the workflow
with every job skipped, since the queue takes a pull request only once its
required check passed on it; that check is one `CI result` job needing the
others, because skipped matrix jobs never get their per-system names.
Pushes to `main` no longer run it: the queue tested that very commit.

The merge queue turned out to need a repository owned by an organization,
and okami-rs is the owner's own. So CI runs on pull requests after all
(newer pushes cancelling older runs), and `main`'s ruleset requires
`CI result` before merging, the branch up to date with `main`: for one
developer, what the queue would have given.

`MESH_WAIT` (the renderer's wait for the meshes a step's deltas name) went
from 100 ms to 1 s: on CI's macOS runner (3 cores, tests under nextest
each an engine of its own, side by side) a CSG mesh's mail took longer, and
the editor test caught the floor missing for a frame. The meshes waited
for exist already (made in code), so the wait is only their mail's trip;
the limit matters only on a machine so overloaded a slow frame beats a hole.

CI runs on `main` again after each merge, for its cache alone: the owner asked
to reuse compilation, most of it dependencies. Each new pull request started
from nothing, since GitHub shares only `main`'s caches between them (on Linux,
clippy took 185 s without the cache and 16 s with it). `cache-on-failure` stays
off: a run stopped partway would leave a half-filled cache in use until
`Cargo.lock` changes.

## 2026-12-25: okami in the browser, compiling first

The owner asked what the web would take, then for the design and the compile
fixes ([web](../design/web.md)). Decided: WebGPU on one thread for
now, since WebAssembly threads need nightly Rust, special hosting headers and a renderer
that keeps its GPU handles on one thread. The fixes are per target, so native
builds keep the same features. `okami_core::Instant` replaces std's in what a
game runs, because std's compiles for the web and then panics; okami-core
stays without dependencies natively. CI checks that the workspace compiles for
the web, at the owner's asking, so a native-only dependency can't break it
unnoticed.

Then taking turns (web.md step 2): the engine without threads steps the sim,
content and the renderer in rounds on the entry thread, each module saying its
workstream's `Stage`. The owner questioned a proposed `ready()` on `Block`
("can't we do all initialization in the init workstream?"): it was about
waits each frame, not initialization, but turned out not to be needed, since
the order puts the mail there and `RUN_PARALLEL` leaves a step safely.

Then starting up in a browser (step 3). Planned with the GPU awaited before the
startup workstream; built without that, because the renderer already does
without a surface until one is mailed to it.

Then the project's files (step 4): one downloaded bundle of okami's own simple
format rather than a zip or tar crate, since it only needs names and sizes and
web servers already compress. Loaders read through `Files`, an enum rather than
a trait: there are two kinds, and it stays a plain cloneable value.

Then packaging (step 5): in xtask, run through `.okami`'s manifest as the
content builder is, with its own few lines of file server, so trying a page
needs nothing installed beyond wasm-bindgen. The globe leaves everything to it.

Then changing scenes while a game runs (okami-demos' menu). By mail to
`DefaultScene`, which already makes the first scene, rather than a new block:
one place decides what plays. The old scene stays until the new one has
loaded, then both change in one step, so there's no empty frame and no
loading state for games to handle. All roots go, not only the scene's own:
what a game spawned without a parent would otherwise pile up in the next.
Touches became the left button (okami-ui), so a page can be used on a phone.

The menu itself was Rust blocks first, then behaviours (owner: "implement the
menu with behaviours instead of in rust", "I want a load scene node"). That
took `load_scene`; text as a value, so that one graph on every card starts the
scene its card names; and `Camera.width` in place of a block that kept the
cards in view. The chosen card is where the highlight is, not a variable: one
thing to move, and cards ask it. The arrows are raycasts from card to card, so
a new card needs no wiring.

## 2026-12-26: multiplayer, the design started

The owner's plan ([multiplayer](../design/multiplayer.md)): a server and clients
that predict, from one gameplay made of behaviours and signals. Decided so far:
state that affects gameplay is always in the ECS (blocks' fields survive a
rewind); client and server need a fixed tick; whole snapshots are the truth, and
at first a client always goes back to them; the platformer first. That makes
components stored across time, where the plan began, something for later:
loading a snapshot is the rewind.

What crosses the network went back and forth that day. Signals alone would leave
a client unable to tell it's wrong; state alone loses what happens once. So both:
the server sends state, which is what's true, and the signals the world sent to
players (hits, deaths), numbered so each is shown once and never guessed. Clients
send input, as signals: the ui workstream's to the sim, of the game's own type,
recorded for each tick, sent and kept for stepping again. Clients predict other
players as well, so that two can bump into each other: a hard case the owner wants
tested from the start.

A jump pad showed that "player or not" was the wrong line: its signal comes from the
world, yet must act at once. The owner's answer: mark entities `Predicted`, players
and pads alike, and draw the barrier round those. It replaced marking signal types,
because what decides is whether both ends are guessed, not what the signal says.

Then the fixed tick (step 1). I had begun blending in a renderer block that kept its
own last two values; the owner: "the way the renderer should blend is by being able
to access previous states in the ECS". So history came first after all, in the
world itself: past values by frame, for the types asked for. The renderer keeps one
frame of it; snapshots and rewinding will keep more. It costs a sim that doesn't
number its frames nothing.

What else was chosen, and why:

- **`Shown<T>` as a query term**, not a blended copy of the transforms: a copy
  would be stale by a frame, or have to be made before every query.
- **Deltas say their frame**, and several joined in one step stay apart, each applied
  on its own frame: merged, "the frame before" would be lost.
- **The picture lags by as long as ticks really take**, not by a fixed margin: a
  margin is either wasted or, on a slow machine, too short.
- **A step that sleeps does nothing else.** A step's mail is what had come when it
  began, so a tick begun after the sleep would have missed the keys pressed in it.
- **`STEP_AGAIN`** rather than stepping several ticks inside one step: each tick
  stays a step, with its own frame, delta and mail.

The default scene and the tick are edited in Project Settings (owner: "please make
that editable and also default scene"), in a section drawn from the config's text
like the collision layers. They aren't live settings: those are shown at once by the
scene editor, and the sim reads these only as it starts, which the section says.

Material values fade between ticks (the platformer's win rings had jumped: they were
debug drawing, which has no "same line a tick ago"). Blended by default, with
`smooth = false` on a material's parameter to opt out: the material knows that a
number is a picture's, neither the engine nor every block that sets it does. The world
blends without knowing materials, so a blended value carries its newest, and packing
picks.

Visibility left the config and Project Settings (owner: "the visibility stuff should
be removed from the properties window and the config, though I still want to keep the
debug option"). Culling off was only for comparing, which tests do in Rust; the bounds
were a visualizer in the Debugging tab already.

**2026-12-26: MIDI removed for now.** (Owner: "can we remove all of the midi stuff? We
will return to that later.") Gone: the okami-io crate (which was only MIDI) and midir,
okami-core's message types, the `midi` module, the `MidiIn` and `Transpose` nodes and
`AudioEngine::midi_sender`. The test synth went too: only notes could play it. So the
audio engine has effects and an output but nothing to play (the owner chose this over
keeping the synth, or removing audio as well), and `[modules.audio]` lost `patch` and
`gain_db`, which only set the synth up.

- **To bring it back:** `67b43dc` is the last commit with it. Its
  `docs/agents/okami-io.md` has what was learnt about devices (WinMM's one program per
  input, CoreMIDI's slow first start). midir must be 0.11 or newer: 0.10 linked another
  ALSA than cpal.
- **What stays for it:** `Io::forward`, `Events`/`Stamped`, `AudioContext::frame_of`
  and `Signal`, all useful to other sources as well.
- The public-interface tests moved into the crate, for a source only tests have
  (`NodeDesc::Constant`). `no_alloc.rs` renders silence, through the same code.
- A config that still names `midi`, `patch` or `gain_db` doesn't start, and says which.

**2026-12-26: Snapshots are the whole world** (multiplayer.md step 2). `Component` is
`Clone` now, so `World::snapshot` copies every storage. The alternative was a list of the
types that are gameplay state, which someone would forget to add to. It costs a copy of
everything a tick; sharing what didn't change can come when it's too slow.

- **Loading is a change like any other**: caches (the collision world, a grid's tiles, the
  renderer's scene) follow through `Changed` and deltas, so none needs to know of going
  back. Each write has a stamp, so only what really differs is reported, without asking
  components for `PartialEq`.
- **`Messages<T>` instead of mail between the sim's blocks**: `VOXEL_EDITS` and
  `PIXEL_EDITS` are gone, `SIGNALS` is for other workstreams. A coin is erased a step
  sooner. The price: a block can't send to one it hears from.
- **The keeper's copy of a grid can't be what's compared with** after going back: its
  tiles would be made again, as new entities. What the brushes last heard is on the
  grid (`Heard`).

**2026-12-26: The timing isn't a setting, it's what the game is doing** (owner: "when
someone is not playing multiplayer we should use variable tick rate because there is less
latency"). `tick_rate` in the config, which chose it for good, is gone: a sim starts with
a step per frame and is told by mail to tick (`Timing`, `TIMING`), and back. The config
only has `server_tick_rate` (60). A config that still says `tick_rate` doesn't start.

- **The price: gameplay runs with both kinds of step.** A game must give the same result
  whatever `dt` is, or it plays differently alone and online. Tests at one `fixed_dt`
  don't show that.
- **Deltas are counted by what the renderer has**, not by how many were made: ticking
  makes as many as it needs, and coming back they'd otherwise all be on their way at once,
  each a frame of lag.
- A tick may be longer than `max_dt` now: refusing it would make one setting's default
  depend on the other.

**2026-12-26: Bodies are moved by their average velocity over a step** (the platformer's
`Stride`, multiplayer.md step 3). Moved by the velocity at the step's end, its runner
jumped 2.29 tiles high at 36 steps a second and 2.14 at 240: the same keys took it over
the bricks at one and into them at the other. The game's job, since gravity is the
game's: it sends the solver the average, keeps the velocity at the end in a component,
and goes on from the solver's where something was in the way. `Pace::Rounds` has a `step`,
to play a project at several rates and compare.

**2026-12-26: Players' input is the game's signals, made beside the window** (owner:
"several blocks in the ui workstream that take in the output of window and process them
and send out signals to the sim workstream. Each scene has a separate controller").
`Controllers` (okami-engine), `SIGNALS`, `PlayerInput` (okami-sim).
The platformer and the maze have one; the blocks puzzle and the menu are clicks and
`on_key` in behaviours still: what's under the mouse is asked of the sim's own world.

- **A controller names the component type it controls** (`Controller::Controls`), and its
  signals reach the entities with one (owner). Tried first: a `Controlled` component naming
  its controller (one more thing to put on an entity that's a `Runner` already), then
  signals heard by whoever uses them (two controllers couldn't both have a `jump`).
- **A signal is for one entity or for each with a component** (`To`), and that's the only
  difference: one `SignalMail`, one inbox from outside (`SIGNALS`), which is recorded.
  Whom it's for is worked out in the step, not recorded: it depends on the world stepped.
- **Registered with the `Registry`, not with `Game`**: the window is configured before
  the sim, and the scene editor has no window but the same controllers.
- **They read `WINDOW_EVENTS`, an output, not the window's mail**, which would reach a
  block of its own workstream a step later.
- **Losing the keyboard lets every key go** (`KeysHeld`): a window isn't told of a key
  let go while another has it, and the runner ran on.
- **`Headless` has a `ui` workstream** (`Headless::key`, `input`), so tests press keys as
  the window does. A block in the sim that provides `KEY_INPUT` would be a second one.

**2026-12-26: What a client sends is what enters its predicted entities from outside**
(owner): signals from another workstream, or from a client-only entity. So the blocks
scene's controller (mouse, ray, hints) can be client-only, and `move` is what's sent.
Recording is by that crossing, not by the inbox it came through (multiplayer.md §4).

- **With the wave it was heard in** (owner), so a step stepped again, and the server's,
  hear it in the same one. Rather than run all client-only behaviours first: they can
  answer the predicted ones within the tick.
- **`Client` entities are left alone by a step stepped again**, in one place: database
  store drops writes to them, and a snapshot loaded leaves them as they are. A game's own
  blocks needn't know.
- **The record is mailed, not shared**: `RunBehaviours` runs after `PlayerInput`, so what
  it found entering is in the record when the next step begins, soon enough.

**2026-12-26: Players are in the scene, by number; a client's keys reach only its own**
(owner; multiplayer.md §3, "Players"). `PlayedBy { player }`, `Disabled` until somebody joins.
Whoever joins when every player's taken spectates.

- **Other players aren't predicted any more.** Replaces "other players are predicted too": it's
  simpler, and nobody jumps about for a wrong guess; only pushing somebody feels late.
- **It's in the delivery rule, not a switched-off controller component**: the server's
  snapshots, where every player is on, would switch them on again each time.
- **`Disabled` now means disabled** on any entity but a scene's root (csg.md §9 had left it
  to do): left out where scenes left out are (`World::is_left_out`: queries, tags,
  signals), and by the collision world and the renderer. On a root it stays "nobody looks at it",
  since the editor works on hidden tabs. `Changed` still lists it, so what's made from
  components stays right. Not while a scene's edited (`Editing` on its root, but for
  Play), or a player who's off couldn't be seen or placed.
- **`PlayedBy`, not `Player`**: the blocks demo has a `Player`; such a name is a game's.
- **Who's own is the world's, not a component's**: a snapshot would overwrite it.

**2026-12-26: The helpers' `network` workstream is `vscode-link`** (owner: "rename this to
vscode-link maybe and have networking on a separate workstream"). It carries VS Code's
commands, events and frames, over stdin and stdout; nothing of it is a network. `network` is
kept for the game's own, multiplayer's: the scene editor's helper plays the game too, so both
can be in one engine. In code: `okami_preview::vscode_link` (`VsCodeMail`, `VsCodeLink`,
`add_vscode_link`). A game's own connection stays `vscode-writer` and `vscode-reader`.
(An older `vscode-link`, 2026-12-05, was what's now `vscode-reader`.)

**2026-12-26: Playing together is tested with two programs, over UDP** (owner: "I want to test
host/client"; "I thought games used udp?"; multiplayer.md §8). Replaces a server and two
clients in one process, and the agent's first proposal, TCP.

- **The host's sim is the server's**: one sim a program. Two in one would have needed every tag
  linked per sim, and the host's player would have had lag of their own making.
- **`Role` in place of `own_player`**: a host steps everybody, but its keys must reach only its
  own player, which `None` couldn't say.
- **`OKAMI_HOST=1` hears only this computer.** Being reachable from a network is asked for by
  its address.
- **JSON for now**: what's said is small. The snapshots will need bytes.
- **The host decides the scene**: a client's own menu and Esc change nothing.

**2026-12-26: Entities are local unless they're marked `Server`** (owner: "by default we have all
entities be "client" … server is an explicit flag that the user has to toggle on an entity";
multiplayer.md §3). Replaces `Predicted` and everything else being shared.

- **`predicted` is a field of `Server`**, so nothing can be predicted without being shared.
- **`Client` stays**, only as the way out under a server entity.
- **What it costs:** a forgotten mark is quiet: each program goes its own way. Hence the sim's
  warning (a shared body meets a local one that moves) and the marks in the Scene panel.
- **The scene's clock goes back though its root is local** (`Component::GOES_BACK`), and the
  platformer's level state moved from the root to an entity of its own.

**2026-12-26: A host lets in only the same build** (owner: "check that the server and client have the
same binary somehow"; multiplayer.md §8). The MD5 of the program's file, compared only
between equal platforms (macOS and Windows never make the same file), and of the content
and the sim's settings. Not a version number: nobody would remember to change it.

**2026-12-26: The host sends the state of what's shared, whole, every tick** (owner: "why can you not
just send server entity state across the udp connection?"; multiplayer.md §8).

- **Changes since the scene was made**, which both sides made alike: small, and yet no state needs
  the one before it. Changes since the last one a client has would be smaller, and need
  confirming: step 4.
- **Components are registered to be sent** (`add_state`), by name in the registry like those of scene
  files, not marked beside each type: one place in a game says it. Not registered: named in the log.
- **As TOML values in bytes**: every component can be written so already, and it's a few hundred
  bytes more than by hand. No new dependency.
- **A client's blocks run over everything still**, and what they write to the host's is dropped, so a
  game's blocks needn't know. A test that steps another's runner must be the host.

**2026-12-26: Clients' input is sent before clients run ahead** (multiplayer.md §8). The order of two
steps: with it both players are seen in both windows, which can be tried by hand, and the client's
tick (§6) then only changes when it's heard and what the client does with the host's answer.

- **Its own confirmation** (`Got`), not one in the state: input matters most when states are lost.
- **The host keeps signals as far apart as they were sent**, by a small wait, instead of hearing
  each as it comes: a jump is as high as it was held.

**2026-12-26: A client is as far ahead as its input needs** (owner: "can we have the amount the client runs
ahead depend on the latency?"; multiplayer.md §6).

- **By how early its input comes to the host**, not by a measured latency: that's what matters, and it has
  the unevenness, the host's own delay and the clocks' drift in it.
- **Slowly by the ticks' length** (5%), at once only when far too late: a jump is seen.
- **Always going back**, right or wrong (owner, earlier: "at the beginning we should just always rewind for
  testing"), but every other tick only for a program too slow for it.
- **What the host doesn't mention is as the scene was made**, rather than the host sending its players whole:
  a state stays small.
- Replaces the wait at the host that kept signals apart: with the same numbers a tick is a tick.

**2026-12-26: The display is waited for before choosing what to show** (owner: "I would like to minimize the
amount of latency between player input and what shows up on screen"). `Target` got the window's next image after
`AwaitDeltas` had chosen the moment between two ticks: with vsync that wait is up to a refresh, and the
picture was that much older. Now `AwaitDisplay` is first. Offscreen targets are still looked up last: the editor resizes them.

**2026-12-26: Two things met at the same distance: the lower id** (`comes_first` in okami-geometry's `world.rs`,
`Solver::deepest`). It was whichever the tree had first, and a tree gone back to has another order: steps played
again reported another tile of the same wall (`KinematicMotion::contacts`; platformer's `rewind` test).

**2026-12-27: What's worked out from other components is never dropped** (`Store::derived`, okami-ecs; multiplayer.md §3,
Brushes). A client of the CSG scene had no courtyard: its keeper hears of a new scene in a step stepped again, always,
and what it spawned was dropped as local.

- **Why anything is:** what goes on from its last value (a fall, a timer, a camera's easing) would go on several times
  a tick, as local entities don't go back. A brush comes to the same in any step, and hears of a change once.
- **It's the writer that says so, on its pins** (`#[output(initial = Store::derived())]`), not the entity written to. By entity
  (whatever is `Component::MADE`) missed a tile edited in the scene, which is there before its brush fills it in.
- **Dropped:** telling changes of local entities again until a new step (built four times to keep one); letting local
  entities go back too (they depend on what isn't recorded, like the mouse, and sounds would start again).
- **Owner:** brushes change by signals that only write the ECS, aren't predicted, and are made again once, in the
  same tick as at the host. Changing one that isn't shared is refused while playing together.

**2026-12-27: Grids are painted by a signal, and what's made is sent once it changes** (multiplayer.md §3).

- **`SetVoxels`/`SetPixels` are gone** (owner: "the mechanism for changing brushes during gameplay is through signals"): the
  engine's signal `paint` writes the grid's component, and its brushes hear in the next step, on a client in the same tick
  as at the host. A block that hears a grid's events can paint it now: no loop.
- **The state says what happened to a made thing since it was made** (a pushed crate, a lit goal): it was left out whole, so
  each program had its own crates.
- **A snapshot keeps the changes no `Changed` had told of yet.** A step stepped again from one heard less than the first
  time: a grid painted just before it was never made.
- **State that both must agree on is compared to the last digit**: no "close enough, don't write it" (the maze's `Facing`
  was put right every tick for a rotation 6e-8 off).

**2026-12-27: The blocks level for up to four** (okami-demos; multiplayer.md §4).

- **`own_player`, an engine block for behaviours**: the scene's player that's played here. A tag (`child { tag = "player" }`)
  finds the first of several.
- **The controller asks each step instead of waiting for an answer.** `arrived` and `refused` are gone, and its state machine: the
  host has no such entity to answer, and the way from where the player is is right after a correction too.
- **The grid is `Server`, not predicted**, as brushes are: a face is painted a round trip after its cube lands on it.
- **The cube's body is `Client`**: it only shows the player. Its breathing isn't in the state, so it was put right every tick.
- **A predicted entity the host makes was marked and unmarked every tick on a client** (`StateReader::read`): what the state says of
  one that becomes the client's own while it's read is now what the client's own is compared with.
- **State machines are in the state** (owner: "the server should tell its clients when something shared enters a different
  state"): the other players' cubes weren't squashed as they rolled, their machines never having left `idle` on a client.
  Dropped: a `rolling` of the game's own beside the machine, which would say the same twice, in every game.

**2026-12-27: States are sent until they're acknowledged** (multiplayer.md §8; owner: "I think states should only be sent
until there's an acknowledgement").

- **Each client is told what changed since the state it says it has**, not everything each tick: 145 to 419 bytes instead of
  1,005 to 3,333 in the four games. The confirmation goes in the input datagram, which is sent every tick anyway.
- **Not a message per change, each confirmed by itself**: states would mix ticks. A state is still all of one tick once read.
- **The client merges it into everything the host has said**, and goes on from that as before: correcting didn't change.
- **A state machine that runs on hasn't changed**, or it'd be sent every tick for its time alone.

**2026-12-27: Timelines are sent, not what they move** (multiplayer.md §8; owner: "it would make more sense for the host to send the
timeline it generates rather than samples from that timeline").

- **The host checks what it leaves out**: it works out what a client will, and says the value where that's not it. So any block may still
  write an animated component, and nothing has to declare where a write came from.
- **Matched by who made it and in which step** (`SpawnedBy`), not by comparing timelines. A client's roll begun in another tick than the
  host's was put right each tick and moved back by its own timeline; now it's replaced.
- **Marks go up through who made it**, instead of `Server` or `Client` copied onto each timeline: another player's timeline was marked
  predicted on every client.
- **A rotation of length 1 is read as it's written** (`Transform`): normalized again, it was off in the last digit.
- **It isn't smaller for the blocks** (about 330 bytes a state instead of 145): a way of several rolls is longer than its cube's
  samples in a round trip. It's right on its way, which samples weren't.

**2026-12-27: Navigation graphs are made of entities, and the game's rules say what going costs** (navigation.md; owner: "store the NavGraph
nodes and edges as entities and have the corresponding data types stored as components in the ECS").

- **What's searched is worked out from them** (`NavIndex`, by `nav keeper`): A* over components one by one would be slow, and a list kept by hand
  beside them would go out of step.
- **The rules are an enum of the game's** (owner), as its signals are: `find_path`'s `costs` takes a variant, and a `match` in Rust says what each
  means. Dropped: functions registered one by one under names, with a trait for kinds of them. An enum has the list, the names and the docs in
  one place, and the compiler says when a rule has no meaning.
- **A rule is in two parts**, so what holds for the whole search is worked out once, and each edge is only asked about when the search comes to it.
- **A rule gives a cost, infinity being "can't go"** (owner), instead of yes or no: one kind of rule for both, and it can depend on who goes.
- **`algorithm` is the scene's choice, `a_star` unless it says `dijkstra`** (owner: a cost function "at their own risk"). A*'s guess of what's ahead goes by
  the edges' own costs, so a rule that only makes edges dearer or shuts them is safe; one that makes them cheaper can get a dearer way than there is.
  It's never wrong in another way: it ends, and all programs find the same.
- **The inline `nodes`/`edges` lists are gone**: nothing but tests used them. Edges in files wait for components that name entities.

**2026-12-27: No two cubes share a cell** (okami-demos, `ways.rs`).

- **A cube has its whole way as it sets out** (owner: two blocks can't occupy the same place in the graph), and the corners it swings through; each cell is free
  once left. Claiming only the next cell could leave two cubes facing each other, both stuck.
- **What's taken is worked out in the search from the cubes** (`PlayerState`, `Way`), not written onto the nodes: that would be a step late, and a second place to say it.
- **Two that set out in the same step** can't have known: the lowest number goes, the others' timelines are called off before they move
  (`TrackControl::cancel`, new; a despawn alone still let that step's pose through).

**2026-12-27: A game hosts, joins and leaves while it runs, asked by behaviours** (okami-net; owner: a singleplayer/multiplayer switch
in okami-demos' menu, "as much of this as possible through behaviours").

- **Nodes for what only the engine can do** (`host_game`, `join_game`, `leave_game`, `multiplayer`, `on_text` and a few for texts); how a menu looks
  and what it says stays in the scene.
- **The network's workstreams are always there**, with both ends in them, instead of workstreams added when asked: nothing is linked again
  while a game runs. Each end starts afresh when the link's number changes.
- **`multiplayer` is read from the engine, not kept by the menu**, so its switch is right after a demo, when the menu is a new scene.
- **Asked from a menu, hosting is on every network** (`0.0.0.0`): that's what the player asks for. `OKAMI_HOST=1` still hears only this computer.
- **A client changes scene only in a new step**: a scene that had loaded by a step stepped again was started in it, and its root, being local, was gone
  with that step. On a slow network a guest stayed behind about 4 times in 10.
- **`max_players` is a game setting** (owner), 4 unless it says otherwise, beside `server_tick_rate`; it was 33, fixed in the code.
- **`view_ray`** (for the menu's players, in the corner) instead of a way to anchor entities to the window: one more node, and it does for 3D too.
- **Esc in another's game leaves it first**: on a client `load_scene` does nothing, the host decides the scene.

**2026-12-27: Behaviours in Rust** (owner; [rust-behaviours](../design/rust-behaviours.md)).

- **A behaviour is a component whose functions hear signals**, not a new kind of thing: variables, files, Properties, snapshots
  and what's sent to others came with that.
- **`async fn`, cut by a macro into plain data** (owner: "async is very nice"), instead of real futures: those can't be copied,
  gone back to or sent. The other ways looked at were closures (`cx.then(|me, cx| ...)`: the same trouble) and a function
  per step, which is what the macro writes.
- **Types written for what's kept over a wait**: a macro sees no types. It asks only for those needed after one, and says which.
- **`for` is refused around a wait** rather than half supported: its iterator can't be kept. A `while` can.
- **Graphs' variables change at once too**, so both kinds go by one rule. okami-demos' camera cleared a variable before using it, relying
  on the old one; its order is turned round.
- **One list of behaviours in Properties** (owner), graphs and Rust alike, outside the `Behaviour` section: whoever adds one
  needn't know that a graph is run by a component and one in Rust is a component.
- **okami-demos' menu went from graphs to Rust** (owner): behaviours read each other's components, so the entities that only held
  a number for others (`chosen`, `row`, `typed`) are gone.

## 2026-12-27: CI keeps what it compiled when a test fails

A pull request that changed two features low in the tree (serde's `rc`, syn's `visit`) recompiled most
dependencies on every run, as its macOS tests failed and only a run that passed saved the cache. Owner: keep it on a
failure. Not by `cache-on-failure: true` (2026-12-25: a half-filled cache would stay): the tests are built in
a step of their own, and saving is allowed after it (`CACHE_ON_FAILURE`, which rust-cache reads at the job's end).

## 2026-12-27: Textures in WGSL functions; triplanar converted

Owner: "can you also convert triplanar?" ([materials](../design/materials.md) §2.4.) No function of the engine's is a graph now.

- **A texture parameter, and `okami_sample(map, uv)`**, rather than WGSL's `textureSample` and the renderer's sampler: a call
  works per vertex too, as a graph's `sample` does. A shader has both stages, so there the function is written a second time,
  reading the top mip.

## 2026-12-27: Particles, moved by a compute shader

Owner: a compute shader updates them; no scrubbing on the timeline ("too complicated"); basic. ([particles](../design/particles.md).)

- **Stepped, not worked out from age**: swirling air has no formula for where a particle is.
- **Written as sprites' instances**, so sprite materials and pipelines draw them: no shader kind, no new material domain.
- **A ring of slots, births counted on the CPU**: no free list or indirect draws, and oldest-first order for nothing.
- **Not order-independent transparency**: additive ones need no order; sorting on the GPU first, if smoke asks for it.

## 2026-12-27: A variable of a function, seen

Owner: functions in code, but "I still like the ability to be able to look at the output of a variable in the properties
window". ([materials](../design/materials.md) §2.6.)

- **Clicked in the inspector's code, not at the cursor of a text editor**: the inspector knows which material and which call,
  and the engine's functions have no file to put a cursor in.
- **A copy of the function that records the value**, not one cut short with a `return` there: a loop's later rounds and a
  helper called twice can be looked at too, and "not reached" is known.
- **naga picks the type**: the ways to make a colour of it are tried until one checks, instead of working types out ourselves.

## 2026-12-27: The engine's functions in Rust

Owner: "do the conversion". ([materials](../design/materials.md) §2.5.)

- **One source for the CPU and the GPU**: 17 functions in Rust, their WGSL written by a macro. `blinn_phong` went to WGSL (it needs
  the lights); `triplanar` stays a graph (it samples).
- **A macro of our own, not rust-gpu**: no nightly compiler, no SPIR-V to convert for the browser.
- **Maths with WGSL's types** (`pow` of two vectors), since a macro sees none: rustc then checks what WGSL will take.
- **The macro makes a `.wgsl` text**, read as a file is, so signatures, defaults, checking and shaders have one path.
- **Fixed loops are written out**: with wgpu's guard on loops, Metal (macOS 27.3, M6) got 15 of 16 `voronoi` values wrong;
  without it, or without a loop, none. The guard stays on: a shader that hangs would take the machine with it.
- **Checked against the graphs they were**: 3750 values, 3652 the same to the last bit, the rest within 0.0000013; and `noise`'s
  1.4142 is √2 now. No golden image changed.
- **Lost:** previewing a node inside `voronoi` and the like, and their entries in the content browser.

## 2026-12-27: Functions in WGSL

Owner: a graph isn't the best view of everything; functions can be written in WGSL, and the standard shading models are.
Reverses materials.md's M7 for functions ([materials](../design/materials.md) §2.4).

- **The signature is WGSL's own**, with `//=` comments for what it can't say (defaults, an output's name), instead of a TOML
  file beside it: one file, still valid WGSL to every other tool.
- **Its text goes into the shader as written**, one call one instruction, rather than being turned into graph nodes: `for`,
  `var` and helpers just work, and the driver optimises them.
- **Materials stay graphs**: that's where parameters, textures and the inspector's editing are.
- **Not baked into textures.** That runs on the CPU. Looked at and dropped for now (owner): baking on the GPU, and turning
  WGSL into Rust (naga-rust), which works at compile time only, not for a project's own files.
- **The shading models' numbers are checked on the GPU** (okami-visual `tests/shading.rs`), as `graph/eval.rs` can't run them.

## 2026-12-28: The tools key the whole Transform

- **Owner:** "when setting transform in the timeline, we actually set the whole transform and not the translation, rotation, and scale
  piecemeal". This turns round 2026-12-09's "only the parts it animates" for the Timeline, Properties and the gizmo: a key they
  make, or set a part of, holds all three, the others as they are at that time.
- **The file still takes keys with some parts**, played as before: the examples' turn in one animation and bob in another combine
  only because neither has the other's part. Keying such a track with the tools gives it all three, and then it no longer combines.
- **The extension samples tracks itself** (pose.js), as keying works with the Timeline closed and no helper running. One file of
  poses is checked by its tests and okami-animation's, so the two can't part.

## 2026-12-28: The live preview runs in the project's helper

- **Owner:** "The material preview seems to use its own codepath, can we modify it so that it uses the single helper process?"
  An `okami-material-preview` per inspector was a second GPU device, renderer, registry and link each; now the previews are tabs of
  the helper ([okami-preview](okami-preview.md)), and that program is gone.
- **A `preview` workstream of its own**, sharing the renderer, rather than blocks of the editor's: a bake doesn't hold up a scene
  tab, and previews go on during ▶.
- **Offscreen targets drawn on demand**, for the editor's tabs too: with one renderer, a preview at 60 frames a second would
  otherwise draw and read back every open scene as often.
- **The cost:** a preview needs the project's Rust to compile, as the scene editor does. Before, it needed only okami's.

## 2026-12-28: The live preview is in the graph viewer again

- **Owner:** "I think the preview window makes more sense in the graph viewer. Could we have it there as a resizable window pinned to
  the top right." This turns round 2026-12-07's move into the Properties tab, so opening an inspector no longer opens Properties.
- **Square still** (owner, 2026-12-04), resized by its bottom-left corner, as its top-right one is pinned.
- Agent's choices: over every tab, not only Graph (Bindings changes its values); an eye button in the header hides it, as it covers
  part of the graph; a `tileset` node's tile grid stays in Properties.

## 2026-12-28: One graph a file, named by the kind it makes

- **Owner:** first "get rid of the idea of generator collections (e.g., blocks.gen.toml) ... this shouldn't just be done with a folder
  and individual items", then, on graphs whose outputs share nodes (`rock`'s albedo, normal and roughness): "I don't think we should
  get rid of the concept of generator collections, I just think by default we should avoid having more than one graph in one file",
  and "not .material.gen.toml, just material.toml". Every collection became a folder of `.material.toml`, `.mesh.toml`,
  `.texture.toml` and `.brushes.toml` files ([scene-generators](../design/scene-generators.md) G14).
- **The format is as it was:** only the names of files are new, so several outputs, several graphs and `.gen.toml` still work.
- **Scenes keep their own generators** (owner, asked).
- Agent's choice: a file making one asset is named by its path alone, else `blocks/player.mesh.toml#player.mesh` says it three
  times. In a node's input, another file's texture is still named by part; a texture parameter's default may be a path alone.

## 2026-12-28: Particle effects are generators, moved by WGSL functions

- **Owner:** "add particle assets in the form of generators, the particle in particular includes a compute shader for the particle
  update as well as a material for the sprites"; the design below was shown and agreed. ([particles](../design/particles.md).)
- **One generator, two outputs**, `particles` and `material`, sharing parameters; the motion functions in WGSL, not nodes; the
  engine keeps births, slots and buffers. `ParticleEmitter` lost its 14 settings: they're the inputs of the engine's own two functions.
- Agent's choices: a function's inputs are the settings, matched by name with the generator's parameters (nothing listed twice); a
  parameter nothing reads is an error; `values` reach the material too, so its parameters are per instance beside particles; a
  file's path alone is its output that no other uses, so an effect needs no `#embers.particles`; the random numbers are the old ones,
  so the golden image checked the move before the embers got their own function.

## 2026-12-29: What's looked at plays by the renderer's clock; thumbnails that move

- **Owner:** "have the playback of the particles live solely in the renderer [...] an editor flag that will simply play the particles
  with the correct delta time regardless of whether or not the underlying scene has actually stepped [...] likewise for materials
  that depend on time"; controlled by a timeline: later. ([particles](../design/particles.md), Whose clock.)
- **The flag is on the scene** (`RenderSceneGlobals::time_from`), not on the renderer: the editor draws the played scene and edited
  ones with one renderer, and ▶ must follow the game's time (paused is paused).
- Agent's choices: one clock for all such scenes, and emitters placed again take over the particles there were, since every edit
  places its scene anew; bursts come again; the editor idles unless the renderer says the picture changes by itself (`Animated`).
- **Owner:** "make it so that the thumbnails are animated". Animated PNGs: one file as before, no index to change, decoded by the
  `image` crate already in the webview; written with `png`, which `image` uses (it can't write them itself).

## 2026-12-29: An emitter's settings in Properties

- The **helper says** what an effect lets an emitter set (`SceneEvent::Effects`): they're its functions' inputs and its material's
  parameters, known once both are loaded, and VS Code reads neither. Said for the scene's emitters only.
- **An inherited value is dimmed, an own one has ↺**, as a behaviour's variables have; a value the effect doesn't know is kept with a
  warning, so trying another effect loses nothing.
- **Particles in the menu is a list of effects**, not an empty emitter: `particles` has no default an emitter could load with.
- A colour with an alpha is edited unmultiplied: picking one at alpha 0 made it black.

## 2026-12-29: Emitters keep their particles through edits, and have an icon

- **Owner:** particles shouldn't "restart when a value changes [...] the particles should keep their values". They did when a rate
  needed more slots, or an effect got other settings. Now the ring is copied into a bigger one on the GPU, never made anew. A ring
  doesn't shrink: a few empty slots cost less than another copy. And every edit did, in the live editor: the new scene's emitters
  began while it was still hidden, so none were left to take over the old ones' particles. Emitters of a scene not drawn now wait.
  (A test of an edit must draw frames between the editor's steps: `Session::scene` runs them all at once, which hid this.)
- **Owner:** "give particles an icon in the scene viewer [...] like sparks": the scene editor's `icons` gives emitters one.
- Icons write depth (`BlendMode::AlphaDepth`, made in code only, not a word in files): particles are drawn after sprites and
  covered them. Drawing sprites last instead would have changed how games look.

## 2026-12-29: An edited component is put on its entity

- **Owner:** "vscode sends the edited component to the editor workstream and the editor emplaces it onto the entity (after which the
  renderer picks it up and the renderer can decide how it wants to handle this, but the best thing to do is not to recreate any
  resources unless it needs to)". Before, every edit had the whole scene made again from its text and swapped in, which
  restarted everything that goes by entity, particles first.
- `SceneCommand::Components { text, components }`. VS Code compares the text with the last it sent (`componentEdits`), so undo, typing
  and gizmo drags go the same way as Properties. `text` comes too: ▶, ■ and a scene made again are from it.
- **Made again still**, from the text: entities added, removed, renamed or reparented; tracks, behaviours and generators edited; a
  component taken away; `PrefabInstance`, grids and brush overrides (what they made is there already). The emitters' hand-over
  is for those.
- An animated component's edit changes its `Animator`'s base (`with_base`), and the playhead makes the component from it.
- Icons were given once; they now follow what they're of (a light's colour).

## The scene edited by messages: the helper's blocks (2026-12-29)

- **Owner:** nothing an edit does should make the scene again; a block applies VS Code's changes; undo in the ECS; no text kept.
- **One path:** an edit, undo, a file changed on disk and opening all change a `SceneModel`, and what differs from what the world has is
  put there. Rather than a way for each change into the ECS: those would each have to be right, and undo's too.
- **Every edit is checked by the game's loader**, whole: a scene the editor holds can always be loaded. About 0.5 ms.
- **The root is the editor's own**, not the file's only top entity.
- Deleting an entity a behaviour names is refused; renaming one renames it in tracks and behaviours.
- Replaces `SceneText`, its hidden swap and `emplace`.
- **VS Code is moved over** by laying out the scene it was told as TOML for the code that edits TOML (sceneText.js, the Behaviours view),
  and sending what differs. Rather than writing those edits anew first: undo, saving and ids had to change all at once, these didn't.
- A scene whose file changed is saved again once it's read, as VS Code has no way to be told a document is clean.

## ▶ plays a copy; the edited scene stands aside (2026-12-29)

- Instead of the `Snapshot` planned in scene-session.md §8. **Owner:** "keep the copy". The game gets the scene loaded as a game loads it; the
  edited entities have the editor's things on them (timeline poses, icons, hidden faces, its own root), each to be taken off first. (That
  `World::load_snapshot` leaves local entities as they are isn't the reason: the editor plays alone, it could restore all.)
- The other tabs' scenes already sat a play out (`exclude_scenes`, `Disabled` on the root), so the played tab's does too.
- Nothing is made again on ■: the entities, the undo list and the emitters' particles go on. It costs the scene's memory twice while playing.
- The emitters' hand-over (`ParticlePrep` giving a gone emitter's particles to the nearest new one) is gone: an edit changes the emitter there is.
- Tests that look through the world while playing find both scenes: `Session::all::<T>()` gives the play's.

## sceneText.js is gone: edits are the helper's messages (2026-12-29)

- **What needs the scene to work out became messages** (keys, tracks, animations, state machines), one per kind of edit, made in
  okami-editor; what doesn't is said with the changes there are already (a value: `set_field`). Rather than a message for every button.
- The views' edit types live in okami-animation (`edit.rs`), so the views, the protocol and the helper share them.
- **The extension no longer samples tracks** (pose.js gone): the helper runs whenever a scene is open.
- **The gizmo keys the whole Transform** of an animated entity, as the Timeline does (one drag had keyed only the parts moved).
- **The Behaviours view works out its own changes** from a `revision` of the scene, refused if it's no longer that one: its edits are
  rewrites of a graph, which the view alone understands.
- `SceneCommand::Components` is gone; `Scene { text }` stays for the thumbnails' driver and tests.

## An override that comes or goes has its brush make again (2026-12-29)

- **Bug (owner):** a crate of the maze moved, then undone, stayed where it was dragged. Since edits no longer make the scene again,
  nothing told a grid's brush of an override: the brush's entity stayed beside an empty one.
- **The keeper does it, not the editor:** an override is the sim's idea, and the same holds for one added while a game runs.

## A scene's file keeps its line endings (2026-12-30)

- **Bug (Windows CI):** `toml_edit` writes `\n` whatever it read, so saving a scene checked out with CRLF changed its every line.
  `scene::file::write` gives back CRLF to a file that had it; the tests write every scene both ways, on every system.

## 2026-12-30: One model for brushes: data components and brush sets

Owner's model, planned in [data-and-brushes](../design/data-and-brushes.md).

- **Owner:** data components (points, edges, faces, pixel and voxel grids) with channels; a brush a function from a scene and what
  changed to a frame delta; a brush set numbers its brushes, a global brush has no number; a CSG object's children composed into a
  mesh on it, which its brushes run on.
- **Face brushes are a palette on the `Csg`** (owner, asked), its children's faces storing numbers, as grids do. Turns round
  2026-12-24's brushes inline on faces ([csg](../design/csg.md), decision 5): one edit changes every face with a brush.
- **A brush triggered again may keep what it made** (owner, asked): a crate pushed stays pushed when a neighbour changes, so brushes
  aren't quite pure functions.
- **Edges and points trigger their neighbours too** (owner, asked): edges sharing an end, points joined by an edge; a joint needs
  both sides. A type may say it doesn't look (`reach` 0).
- **Step 1, the names:** okami-sim's `voxel` module is `brush`; `VoxelTypes`, `VoxelMade`, `VoxelBlocks` are `BrushTypes`,
  `BrushOutputs`, `BrushBlocks`; the asset `BrushSet` is `BrushLibrary`. The old names are deprecated aliases until okami-demos moves
  (`BrushSet`'s until step 2 takes the name). Names that are the 3D grids' own (`VoxelGrid`, `VoxelEvent`, `Game::voxel_brush`)
  stay, as do scene files, messages to the editor and `with_voxels`.
- **Step 2, the model on grids:** `Data`, `DataDelta`, `Trigger` and one `DataKeeper` (`brush/data.rs`); a grid's palette is a
  `BrushSet`; set brushes and chunk generators one list, by what a run covers. Games' own words (`VoxelEvent`, `cell`) stay, made
  from the triggers by the collector, so okami-demos builds as it is.
- **No brush in a set brush's key**, against the plan: an item has one number, so its key can't clash, and with it a cell's
  `BrushOverride` would go when it's repainted. `Over::All` and a brush's properties wait for the steps that use them (7, 6).
- **Fixed on the way:** a removal was looked up in the new palette, so a number taken out left what its cells made behind, and one
  given another brush told the wrong type. The keeper reads the palette the cell had.
- **Step 3, channels:** `Channels` in okami-geometry (whole arrays, for the mesh data of step 4) and, on grids, `GridChannel`, a
  sparse `VoxelCells` per 32-bit word of the values: one tested form of chunks for both, at a look-up per word. A value is its
  cell's, and stays when the cell is painted or erased (a height map isn't the walls' on it). A brush whose own value changed
  hears `ValueChanged`, not removed and created, so it may keep what it made. Painting values in the editor isn't built.
- **Step 4, mesh data:** no `twin` array, against the plan: an edge's halves are `2e` and `2e + 1`. Where two pieces of solid touch
  along a line there's an edge for each, its faces paired by the angle round the line. A mesh with gaps is one all the same (a
  half-edge of no face), since the CSG builder leaves some. Components in no registry, so in no file or shared state.
- **Step 5, CSG composes:** `shape data` → `csg composer` → `csg keeper`, by tags within a step and in the world after it. What
  was composed is kept with its inputs in the world (`CsgComposite`), not in the composer: a snapshot can hold a moved
  primitive with the meshes from before it, and a block remembering only its last build would leave them. The keeper draws from
  the exact (`f64`) solid there, so what's drawn is as it was. A child is known by its place in the object, not its entity.
- **Step 6, the `Csg` palette:** `palette.<n>` on the `Csg`, `faces.<name> = <n>` on its children, `brush = <n>` for the rest;
  inline brushes fail to load, saying where they go now. A face's number is its mesh data's `brush` channel, the same as a
  grid's cells'. In Properties a face's `brush` drop-down holds *make unique* as a choice, so nothing new was needed between
  the page and the extension; every other field edits the palette's entry, for all its faces, and each choice says how many
  that is. Painting or dropping a material on a face changes that face only: the brush is found in the palette by value, or
  added. Copied primitives carry their brushes in a comment, so the clipboard is still scene text.
- **No nesting** of `Csg` objects (owner): a `Csg` under another isn't composed into it, and a `CsgShape` beside a `Csg` is
  ignored with a warning; before, the two wrote the same mesh components over each other.
- **Step 7, face brushes on the grids' runtime:** faces are a `Data`, over the same `Keeping` and `brush spawner`; `CsgKeeper` and
  `CsgMade` are gone. The keeper's core is a struct, not the block, because composites come by tag in the step they're made:
  read from the world, every drag would lag a step. A `BrushSet` has properties (`P`), so faces compare brushes by value with
  their materials, not a text of them. Looks are kept per face on the object, in the world: only the brushes that ran know
  theirs anew, and a snapshot takes them back. `face_brush_type` has reach 1 (owner: neighbours by default);
  `face_brush_output` takes a reach and may keep. What faces make can now be told apart by programs playing together, as a
  grid's tiles are: a change the host makes to one is sent. An object's meshes and collider still aren't.
- **Step 8, editors by data:** picking, outlines and element editing read composites and mesh data; nothing in the editor builds a
  solid any more. Vertex and face mode work on any entity with `Points` (and edges, faces), a CSG object or not. Edits go to the
  source in the file, so data a block made can be selected, not dragged: a drag that no file keeps would be lost at the next edit.

## 2026-12-30: The CSG judges faces by primitives alone

`CsgSolid::build` left some solids open, and never ended on some turned
boxes (csg.md, "Closed, and always finished"). The gaps came from csg.js's
way of adding each operation's polygons to the tree of the solid so far.
Making that tree anew after each operation was the small change, and mended
the first 4,000 random solids; of turned and snapped ones 1 in 30,000 was
still open with a real patch missing, since a tree made of rounded pieces can be
wrong about a whole region. So no tree is made of results: every face is cut
by the other primitives, as given. Union, subtract, intersect and turning
solids inside out all went, for one rule (solid on one side alone), and it's
faster. Not chosen: exact arithmetic (corners on a grid allow it, but nothing
ordinary is left that needs it), and filling gaps with polygons afterwards
(it would hide a wrong solid). A face keeps the owner it had, checked face by
face against the old build on 6,000 random solids.

## 2026-12-30: One `Csg`, its pieces mesh data; point and edge brushes

- **A piece is a `Csg` and mesh data** (owner: "it should just hold a mesh",
  then "`CsgShape` should just hold the operation, and the mesh should be stored
  in point, line, and face data", renamed `Csg`). Boxes and wedges are only
  what the editor starts one from. Files are longer; in return there's one
  shape for the file, the world, the editor's tools and the brushes, and no
  `shape data` block. A `Csg` is a piece if it's under another, else an object:
  no field says which, so none can disagree with the tree.
- **Brush numbers are an array beside the faces** (owner), not a table by face
  name: it is the `brush` channel, written shortly. Same for points and edges.
- **An object's own mesh data aren't written or sent**
  (`set_worked_out_by`): they're its pieces', combined again by each program.
- **Old scenes don't load** (`CsgShape` is unknown): the three there were (the
  `csg` example, okami-demos' courtyard and its particles' camp) are
  converted. No reader for the old form, as nobody else has one.
- **A piece moved or pasted takes its brushes along** in the helper
  (`okami-editor/src/scene/csg.rs`), since `main` moved scene editing there: one
  undo step, the numbers looked up by the brush's value.
- **Point and edge brushes** (step 10) are one generic implementation. Items
  are told by index, as a list has no other name for them. What cutting makes
  has number 0: a set's own `brush` takes it. Channels aren't interpolated,
  since a brush number between two others means nothing.
- **Trees are components asked for** by adding one, a step behind the data:
  within the step they'd have to be handed on by tag, and nothing needs that yet.
- **Not built:** painting point and edge numbers in the editor, listing their
  types there, and global brushes of a game's own over mesh data.

## 2026-12-30: Curves and gradients in the Timeline

- **Owner:** fields marked with a finite range show their curve "as one might see an automation curve in a DAW"; colours a gradient.
  Then: every single number does, over "the range of the quantity over the animation. But if range is set, then it should use that range"
  ([timeline](../design/timeline.md) T12).
- **Nothing was marked before**, so the marks are new: in the component registry (`set_range`, `set_color`), beside its other hints for
  editors, and as `#[range]` and `#[color]` on a behaviour's fields.
- Agent's choices: **a range is for showing, not a limit** (a light may be brighter than 10), so Properties doesn't hold a value to it;
  a curve outside its range is drawn at the lane's edge. RGB counts as a colour too (`Light.color`). The engine's own ranges are only where there's a natural
  end: `Camera.fov_y` 0–π, `SpriteDraw`'s `anchor` and `uv_rect` 0–1.

## 2026-12-30: Component types have icons

Owner: an icon for every component type, in Properties and in *Add
component*. A type is given its icon where it's registered
(`ComponentRegistry::set_icon`, a Codicon's name) and the helper says them in
`ready`, so a game's components can have theirs, and the panel keeps no list of
the engine's. The names aren't checked at run time (okami-ecs has no font); one
that isn't there draws the plain icon. A test holds the engine's to one each, all
different. Drawn in the text's colour: colours mean kinds of asset here.

## 2026-12-30: Properties says nothing for a component with nothing to set

"No values in the file" was shown for three different things, and was wrong
for mesh data, which the file has and Properties hides. Owner: nothing for a
component without settings; mesh data says how much there is. `ready`'s
`defaults` now lists a component whose defaults are known and empty, which is
how the panel tells it from one registered without defaults.

## 2026-12-30: Component names are shown in words

Owner: spaces between the capitals of component names. Only how the panel draws
them (headers, *Add component*, the Rust half of *Add behaviour*): files, messages
and code keep `MeshDraw`, which shows on hover. A graph's and a CSG face's names
are the scene's own and stay as written.

## 2026-12-30: The entity's name is a title, not a box

Owner: the name at the top of Properties looked ugly. It was a text box in a
heading's size: the darkest thing in the panel, its text duller than the headers
below. It now looks like a box only while edited.

## 2026-12-30: Debug text

Owner: debug drawing should write text, in the 3D scene or in 2D over
everything. `text` and `text_in_world` are among a `DebugLayer`'s primitives
(so depth-tested or on top); `SceneDraw::screen` is the 2D one, still a
scene's, by the rule of 2026-12-24.

- **A font of its own, baked in**, not a `Font` asset: debug text must work in a
  project with no fonts, before anything has loaded. A monospace, so columns
  line up. The MSDF's three channels are baked to one (corners a little
  rounder, 132 KB instead of 512).
- A debug console was asked for next, then dropped by the owner.

## 2026-12-30: `BrushSets`, a component of its own

- **What an entity's brush numbers mean is one component** (owner), `BrushSets`,
  holding both the sets named and the numbered palette, beside a `VoxelGrid`, a
  `PixelGrid` or a `Csg`, which keep only data. Before, grids had `sets` and
  `palette` of their own and a `Csg` a palette of another type.
- **One palette form for all**: an entry is a type's name, or a table of it and
  its properties. Names alone for grids and tables alone for CSG objects would
  have meant a component that reads differently by its neighbours.
- **`Csg::brush` stays**: it's a number (the faces' that have none), not what a
  number means.
- **Brushes hear a `Painted` grid**, the two components together, rather than
  the grid with a palette copied into it: a brush needs both, and the grid as a
  component mustn't seem to have what it doesn't.
- **`material brushes` is made by the editor, not written** (owner: it can't
  be edited; it lists only the object's materials). It's what the palette's
  `material` entries already are, so a file has nothing to disagree with.
- **Face brush types have sets** as the grids' do (`.set("lamps")`):
  `face_brush_type` gives a `FaceBrushType` instead of the `Game`, so calls
  aren't chained any more.
- **No sets named still means every brush**, so taking away the last one offers
  all of them.
- **Point and edge brushes keep their own palettes**: an entity can have both,
  and a `Csg`'s, each numbered apart.
- **Old scenes don't load** (an unknown field): okami's and okami-demos' are
  converted. No reader for the old form.
- **A `Csg`'s `layers` and `mask` are `collision_layers` and
  `collision_mask`** (owner): on a component that isn't a collider, "layers" alone
  doesn't say of what. `Collider`'s keep their short names. The webview pairs a mask
  with its layers by name (`layers::layers_of_mask`).
- **Only sets an entity can use are offered**, and the rest counted ("2 sets for
  voxel grids not shown"; owner asked where the others were): a CSG object's menu
  had left out grids' sets without a word, and a voxel grid's offered pixel grids'.

## 2026-12-30: An output's value says what's saved

- **Owner:** "The prefab/scene type should be a valid data type to be passed in generator graphs, furthermore, brush set should also be
  a valid type. [...] the "output" block in a generator graph determines what gets saved by the content compiler."
  ([scene-generators](../design/scene-generators.md) G15, §2.1.)
- **`kind` is refused, not read**, with a message saying what to write: every file in both repositories is converted.
- Agent's choices: `material` and `particles` stay whole things an output is (`op = "material"`), as a shader's colour is computed per
  pixel and can't be passed on when content builds; a brush set is a `brush_set` node over the `tileset`.
- **Prefabs are plain `[[entity]]` tables to okami-asset**, which can't depend on okami-ecs: components are checked at load, as before.
- **File names keep their kinds** (`.brushes.toml`, `.mesh.toml`; owner's G14): a label for views and pickers, checked against what's
  made, no longer what decides it. A prefab's generator is a `.gen.toml`, as `.prefab.toml` is a scene.

## 2026-12-30: A first person character, shipped with the engine

[design/first-person.md](../design/first-person.md). Owner's choices: built in rather than copied into projects;
moving and looking before shooting; a modern feel.

- **A crate of its own, `okami-character`**, over okami-sim: a game that doesn't want it doesn't register it.
- **The engine ships prefabs** (`engine:prefabs/...`): in okami-asset's `ENGINE_FILES` with its materials, loaded by
  whichever importer asks. Their components are registered by another crate; a prefab naming one that isn't fails to
  load, as any does.
- **Capturing the cursor is a wish mailed by the game**, not a setting of the window: only the scene playing knows it,
  and the scene editor and a browser can't do it without a click.
- **Mouse motion is an event of its own**, sent only while captured: positions stop changing then, and no game should
  turn a camera by an uncaptured mouse by accident.
- **`MoveKinematicBodies` outputs this step's motions** (`BODY_MOTIONS`): a camera that smooths a stair a step late jumps
  up and back down first.
- **Signals look by mouse units, not angles**: the sensitivity is the character's.
- **No sprint** (owner, the same day: "I don't like sprinting in FPS games. I would prefer to just have a fast movement
  speed"): one `speed`, 8 m/s, the first version's sprint, every way alike. Shift is free for a game.

## 2026-12-30: A stack of render passes (draft)

Owner: a project should define its passes in order, each saying how it treats
what's below, so a first-person weapon never clips into the scene. Designed in
[render-stack.md](../design/render-stack.md), nothing built yet.

- **Layers apart from passes** (agent's proposal): "scene colour" and "weapon
  colour" are one pass type on two sets of entities. Shadow maps stay out of
  the stack; which layers cast is a setting (owner).
- **Transparent draws of every kind go to one sorting block** (owner), as
  records, not the callbacks first suggested: neighbours can be merged into
  one draw, and nothing allocates per object. Sorted by the box's centre.
- **The editor's orbit view draws the full stack** (owner), not every layer as
  part of the scene, which the agent had proposed.

## 2026-12-30: Sorted transparency, as built

Step 1 of [render-stack.md](../design/render-stack.md). It differs from the
draft in one way: kinds hand over *runs already sorted*, not an item per
entity with its box. A kind has to write its instances in sorted order anyway,
or neighbours couldn't share an instanced draw; given that, the sorting block
merges by depth alone, and a stable merge leaves equally far things in the
kinds' old order without comparing kinds, batches or entities.

- **Blended instances are written twice** (grouped, and per camera in order)
  instead of making shadows and picking draw in sorted order too: there are
  few of them, and the passes that don't care keep their batches.
- **A draw remembers what was bound** (`draws::Bound`) rather than each prep
  block listing its blended draws separately: preps list draws as before.

## 2026-12-30: The stack of passes as settings; post-processing in the scene

Step 2 of [render-stack.md](../design/render-stack.md).

- **Post-processing is components on an entity, not project settings**
  (owner): the project's `passes` only say where it happens (`post`). It sits
  under the camera (owner), usually as a standard prefab, so each camera has
  its own. To be built in step 5; `post` is tone mapping until then.
- **The stack is read once, at start.** Rebuilding the render workstream while
  it runs, as the draft had it, would panic: database load borrows the world
  when it's built (`track_also`), and the render thread may have it.
- **`RenderSettings` is checked as it's read** (`#[serde(try_from)]`): a
  `RenderStack` that exists can be drawn, so nothing downstream checks again.

## 2026-12-30: Render layers and their cameras

Step 3 of [render-stack.md](../design/render-stack.md), as designed. What was
settled while building it:

- **A frustum carries all that depends on the camera** (its layers' bits, view
  matrix, group 0), and bundles and blended runs are kept by frustum, not by
  view: prep blocks and passes needed no notion of layers, only which frustum.
- **A layer takes a frustum only when something in the scene names it**, so a
  project's layers cost nothing in scenes without them.
- **Debug drawing says its layer** and is recorded as two bundles: what's
  depth-tested must be drawn while its layer's depth is there, the gizmo last.
- **The CPU tools keep the scene's camera** (painting, geometry edit, CSG
  picking): nobody edits levels in a layer with another lens.
- **A layer added in Project Settings brings its passes**, or it would be a
  layer that isn't drawn; the order of passes stays the text file's.

## 2026-12-30: The mouse's own movement, without pointer acceleration

Looking around in first person felt off to the owner on macOS, and much better with
the system's pointer acceleration switched off: winit's motion has it there.

- **okami reads the unaccelerated movement itself on macOS** (`raw_mouse.rs`), rather than
  patching winit or asking players to change a system setting. winit's is the
  fallback. The `objc2` crates it takes are the versions wgpu already uses.
- **No setting for it**: raw is what a captured cursor is for. The units are the
  mouse's, so `FirstPerson`'s `sensitivity` is what adjusts to it (0.2 by default, was 0.12).
- VS Code's Play asks its browser for the same (`unadjustedMovement`), and takes the
  accelerated movement where that's refused. winit's web page still has the accelerated one.

## 2026-12-30: A step just before its frame, and one picture queued

Looking around still trailed the mouse with vsync (owner). Two of the refreshes between them were
ours to save:

- **The sim no longer steps a frame ahead** (`deltas = 1`, the default now): the renderer gives its delta back
  when the display is ready for a frame, and the sim steps then. In okami-demos' first person course, from
  a step's beginning to its frame handed to the display: 17.5 ms before, 1 to 4 ms after, still 60 frames a second.
  `deltas = 2` is as it was, for scenes whose steps are too long to fit with the drawing.
- **One finished picture waits for the display, not two** (`[modules.render] queued_frames = 1`). The cost: CPU and
  GPU share one refresh, so a heavy scene drops frames sooner. By wgpu's and Metal's documentation a
  refresh less; not measured on a screen.
- **A window that can't be seen is paced by a 16 ms sleep** (`AwaitDisplay`): wgpu says `Occluded` at once, and
  the sim and the renderer ran flat out (7 cores; 0.4 since). The game goes on, as someone may be listening, or hosting.

## 2026-12-30: Fields have icons, by their type

Owner: icons for component fields, based on their type. In Properties (a
behaviour's variables too) and the Timeline, dimmer than the components'. The
type is told by the value as the panels already have it, not said by the
helper: what they edit it as is what its icon says.

## 2026-12-30: Tracks are deleted from a menu

Owner: deleting a track is a right-click on it, then Delete, not a button on
every row of the Timeline. The same menu on a key offers the key as well.

## 2026-12-30: Passes after tone mapping

Step 4 of [render-stack.md](../design/render-stack.md), as designed: tone
mapping into a second image, the passes after `post` over it, `Present`.

- **Whether a view needs the second image is worked out each frame**
  (`FrameView::display`), so a project with a HUD layer pays nothing in scenes
  without a HUD.
- **`Present` is a block in every stack**, even where it only shows the window:
  one place presents, last, whatever comes before it.
- **The depth buffer goes on past `post`**, so `keep` means the same there.
- **Clicks on a HUD aren't built** (O2): the sim doesn't know the stack's
  order, and where it should learn it is the owner's to decide.

## 2026-12-30: Post-processing is a component under the camera

Step 5 of [render-stack.md](../design/render-stack.md). The owner: effects are
components on entities, not project settings; usually a prefab, a child of the
camera.

- **`PostProcess` lists materials** of a new domain, `post`, so an effect is a
  graph (or WGSL functions) like any material, with the inspector, preview, hot
  reload and per-use values that brings.
- **Reading the picture is two ops** (`picture`, `picture_distance`), not stage
  inputs, as an effect reads other places than its own pixel.
- **Two images taking turns, one block type used twice.** No effects, no cost.
- **Images have unique generations**: tone mapping keeps its bind group by
  them, and the image it reads now depends on how many effects there are.
- **The orbit view takes the scene camera's effects**, as its exposure.
- **No built-in bloom yet** (O5): a wide one needs smaller images.

## 2026-12-30: A layer that clears the depth keeps the scene's for effects

The owner asked for a second depth buffer, so fog works with a weapon's layer
([render-stack.md](../design/render-stack.md) §5, O1).

- **Two buffers, then one.** Fog reading only the scene's depth would fog the
  weapon as the wall behind it, so the weapon's is stamped into the scene's once
  drawn. Effects go on reading one buffer; no material changes.
- **Turned into the scene's lens**: a depth means nothing without the lens it
  was drawn through. Only distance matters for that, so it's a 2 × 2 worked out
  on the CPU.
- **Not a second `post`** before the weapon (O4), which would leave weapons out
  of the fog altogether; it may still come for effects that should.

## 2026-12-30: Scratch memory for blocks, not a bump allocator for everything

The owner asked for each workstream to use a bump allocator for all allocations
of a run, for predictable steps.

- **Only what a block asks for** (`Io::scratch`), not every allocation: some of
  what a step allocates outlives it (mail, components; 10–15% was freed in a
  later round), and wgpu and rayon choose their own. Redirecting the program's
  allocator would leave those pointing into reset memory.
- **A block's own**, not the workstream's: blocks run in parallel, and a shared
  one would need a lock. Lifetimes make keeping any of it a compile error.
- **Outputs and mail** go on reusing their buffers.
- **Used where lists grew with the scene**: animated values, behaviours' waves.
  An animated `Transform` is also made without going by TOML, which was most of
  it (`static_mesh`: 329 allocations a sim step to 95).
- **A limit in a test** for every example's sim step
  (`okami-examples/tests/allocations.rs`), so it stays so. Not the renderer's:
  most are wgpu's, and differ by driver.
- **Not done**: rayon's one per Parallel block (about 50 a step), and
  components behaviours set, made through TOML each step.

## 2026-12-30: Animations set fields, with no TOML while playing

The owner: "there is no reason why the timeline should use TOML underneath the
hood". Each step made an animated component again from its table in the file,
with the field put in, through serde.

- **The file's component is read once**, as the scene loads; a step copies it
  and sets the animated fields by name.
- **`#[derive(Component)]`** writes that setter, on `Component` itself, whose
  `impl Component for X {}` goes on working: its fields just can't be animated.
  A track on one is refused as the scene loads, naming the field. No falling back
  to TOML, which would hide it.
- **Still from the file's values, not the entity's current ones**: what an
  animator makes must follow from the animator alone (multiplayer compares it,
  the editor's playhead shows any time). A game changing another field of an
  animated component is still overwritten (timeline.md §3).
- **`Animator::with_base` went**: nothing called it.
- **Behaviours too** ("Do behaviours too"): `set` was the same table and serde.
  It changes its field of the component **as it is now**, as it did a
  `Transform`'s: game code's other fields are no longer overwritten. (Unlike a
  track's, its result is state, not worked out again from the file.)
- **Applied by database store** (`DynamicStore::edit`), the one place with the
  current value of a type chosen at run time to change.
- **Text through serde** (`set_text`), without TOML: strings, enums' words and
  assets' paths, which behaviours could set before.
- **A `set` of a field that can't be is an error when the scene loads**, not
  skipped in silence; a value that doesn't fit is said once.

## 2026-12-30: Render blocks are named for their sub-renderer

The owner found the render workstream's graph hard to read: six blocks called
`color pass`, five called `id pass`.

- **A sub-block's label starts with its kind** (`mesh color pass`, `sprite prep`),
  though its path says it too: the graph draws leaves without their composites.
- **The graph shows labels only**, no type name or order number (owner). The type
  is in the selected block's details; the order can be read from the columns.

## 2026-12-30: Properties shows animated values at the playhead

It showed the file's, an open question of [timeline.md](../design/timeline.md)
§7. The owner set a key, changed its colour, and saw it go back to the prefab's red;
the key button then wrote that red into the key. What's shown is now what's
drawn, what an edit changes and what the button keys. The view samples (it has
okami-animation), so a playing Timeline costs a small message a frame. The selected key is yellow (owner).

## 2026-12-30: A sprite can name just a texture

The owner asked for it: showing a picture took a material file that only sampled it.

- **The texture becomes a material while loading** (`engine:sprite/<texture>`,
  the engine's sprite material with it filled in), as glTF's materials are made.
  `SpriteDraw` keeps one `material`, so batching, picking, blending between steps
  and the games' code are as they were.
- **Alpha blended**, right for soft and hard edges alike. A cut-out that writes
  depth is still a material's to ask for.
- **Neither is a plain square**, so *Add component* gives something to see; both is
  an error, as neither could win without surprising someone.

## 2026-12-30: Sharp pixels are a texture parameter's setting

The platformer's runner, moved to a plain `texture`, looked blurry: its edges were
blended where its material had cut them out. Offered a filter on the texture file, the
owner put it in the material; then, not the material's one for all its textures but
each texture's own, from a shared pool of samplers.

- **`filter = "nearest"` on a texture parameter**: how a picture is shown, not what it is, so
  one atlas can be sharp in one material and smooth in another, and one material can
  have a pixel-art picture beside a smooth mask.
- **Two samplers in all**, made once in `RenderContext`; each of a material's four slots
  binds one (`sampler0`..`sampler3`). The shader and pipelines are the same for either.
- **A function in WGSL is still written without samplers** (`okami_sample(map, uv)`): the
  compiler gives each texture parameter one beside it, through the file's own functions.
- **Only magnified.** Drawn smaller, nearest would skip texels, which shimmers as
  things move.
- **A sprite's plain `texture` stays smooth and blended.** Pixel art names a material.

## 2026-12-31: The game's brushes under one block; the graph view shows the tree

The owner: every brush type a game registers had a block of its own beside the
engine's; "it would be better if we had them be children of a custom brushes
block", and the graph viewer should show the hierarchy, its parents opened and
contracted.

- **`custom brushes`** holds them (brush types and chunk generators). Only a
  parent: each is still a block, linked by tags, run in parallel. It isn't there
  for a game that has none. The game's face, point and edge brush types were
  already functions run by one engine block each.
- **A contracted parent has only the pins that link out of it, alike ones as
  one**: twenty brushes reading `events` are one `events ×20`.
- **The outermost parents start open, those in them contracted** (agent's
  choice): the sim and the renderer read as a list of their parts.

## 2026-12-31: Particles sample tracks keyed in the Timeline

- **Owner:** particles take "an animated float/vec", given to the compute shader, sampled "at each particle's life time", and opened
  in the Timeline. ([particles](../design/particles.md), *Tracks*.)
- Agent's choices, the format's: tracks are the effect's, in its `particles` output, over 0 to 1 of a life; a function takes one by
  type (`TrackF32`) and samples it when it likes, instead of the engine setting size and colour itself.
- **Cubics worked out in the shader, not a table of samples**: exact, small (80 bytes a key), and jumps stay jumps.
- **The Timeline edits the file's text itself** for an effect: no helper holds a generator file, as one does a scene. The changes are
  the inspector's own, so there's one undo for the file.
- **The Timeline follows the editor in front**, as it does between scenes, rather than having a picker.

## 2026-12-31: Sounds, buses and listeners; `Disabled` is still seen and heard

[design/audio.md](../design/audio.md). The owner asked for buses with stacks of filters, sounds as assets
loaded whole, a `Sound` component naming its bus, and listeners whose filter places a bus's sounds.

- **Each step says all that plays**, not what changed: the audio thread takes only the newest frame, and a
  delta it missed would be lost.
- **Buses are settings, sounds aren't nodes**: buses are made once out of `AudioEngine`'s nodes; a node per sound
  would rebuild the audio graph each time one starts.
- **A listener filter only first**: placing needs each sound apart, and after the first filter they're mixed.
- **Decoded when content is built** (symphonia, MPL-2.0, in pure Rust), to 16-bit samples: no decoder in the
  game, nothing to decode while it plays.
- **`Disabled` isn't simulated, but is seen and heard; `Hidden` is invisible and silent** (owner). Replaces
  2026-12-26's "not drawn". What shows the world asks for it (`EvenDisabled`) rather than every simulating
  block leaving it out: forgetting that would run what's switched off.
- **A player nobody plays stays hidden** (owner), by the rule rather than by a `Hidden` the `players` block
  sets: scene files with only `Disabled` go on working, and a client's own hiding isn't mixed up with it.
- **`Hidden` isn't sent to others playing**: one's own body is hidden from oneself only.

## 2026-12-31: The renderer's and the audio's settings have files of their own

`config/render.toml` and `config/audio.toml`, each with a page in Properties and an item in the Projects view
(**Renderer Settings**, **Audio Settings**, beside **Project Settings**). Owner: "separate the audio and render
configs ... separate entries for them in the project view".

- **They belong to a module** (owner): a project without a `render` or `audio` module has neither the item nor
  any use for the file. Found by the module's kind, not its name, so the file's name is always the same.
- **Settings at the top** (`[shadows]`, `[buses.world]`): the file already says whose they are.
- **Left in `engine.toml`, they're an error that says where to move them**, not read from both: two places for one
  setting would need a rule for which wins, and the editor writes only one of them.
- **The audio's filters are listed again in okami-webview**, which can't build okami-audio for its web page; a test
  compares the lists.

## 2026-12-31: The audio has a world of its own

The `audio scene` workstream (okami-audio, `scene.rs`) keeps a copy of what's heard of the scene, sent by
deltas as the renderer's is. Owner: "I like the idea of an audio renderer having its own version of the world like the
renderer does, but latency sucks".

- **Sooner, not later**: the delta is made at the end of the step, so a sound is heard the step that makes it;
  `PlaySounds` in the sim read the step's beginning, a step behind. The hand-off is about 0.1 ms, 0.7 ms with 10,000 entities moving.
- **Not on the audio thread**: an ECS allocates and frees, and real-time mail drops when full, where a lost delta
  would be a sound that never stops. That thread is still told in whole what plays.
- **The sim never waits for it**, unlike for the renderer: deltas that aren't back are made anew.
- **A mail every step, changes or not**: a clip that has loaded meanwhile starts then, with nothing to poll.
- **The audio module makes it, and the sim copies nothing without that module**: they belong together.
- **Moving entities cost**: every `WorldTransform` that changes is sent, heard or not, as to the renderer. A `ComponentSet` can't say
  "only of entities with a `Sound`"; worth it only for many thousands moving.

## 2026-12-31: Terrain is patches chosen on the CPU, not tessellation

Step 1 of [terrain.md](../design/terrain.md). The owner proposed points turned
into quads by a geometry shader and refined by tessellation; wgpu has neither
stage, so, agreed with the owner, a quadtree picks patches per camera and the
vertex shader lays them on the heightmap (CDLOD).

- **A patch slides into the next level** before it ends, by its vertices'
  distance alone, so there are no cracks to hide with skirts and no popping.
- **Levels pick samples, not averages**: a coarser level's vertices are some of the
  finer's, which the seams depend on. Normals come from averaged slopes instead,
  per pixel.
- **Height counts for the distance once for the whole terrain**, not per vertex: a
  cliff would make neighbours disagree.
- **Heightmaps are an asset of their own** (`.heightmap.png`), not textures: 16
  bits, their pixels vertices, read on the CPU too (culling now, collision
  next). Importers now give a file to the longest suffix that fits.
- **One entry in the visibility tree a terrain**; its patches are culled by
  their quadtree.

## 2026-12-31: A terrain's shadow is cast by the ground in the picture

Step 2 of [terrain.md](../design/terrain.md).

- **A shadow map's patches are chosen from the camera's eye**, not the light's,
  and only culled by the light's frustum. Chosen by the light's, the two grounds
  differ and one sticks through the other (12% of a test picture in specks).
- **`shadow_pass!`** makes every kind's shadow sub-block now: with a third kind,
  a copy each no longer paid.
- **The editor's box is as high as the terrain could be** (`height`), not as its
  highest point is: that would mean reading the heightmap every frame.

## 2026-12-31: Render profiles, chosen by the scene

[render-profiles.md](../design/render-profiles.md). The owner: a profile overrides
a set of the renderer's options, and a scene sets which one it uses.

- **A profile says only what it changes**, laid over the project's as TOML tables
  and then read as the settings are, so its mistakes are found the same way.
- **Only what can differ from scene to scene**: shadows and terrain detail. `vsync`,
  `layers` and `passes` are the window's or blocks made at start: refused.
- **Resolved per view**, so the editor's tabs each show their own scene's.

## 2026-12-31: Render profiles moved to `config/render.toml` with the rest

- Merged with the settings files of their own: a profile is `[profiles.<name>]`, terrain `[terrain]` there, and the Renderer Settings page
  edits them (not `[modules.render.profiles]` in `config/engine.toml`, as they were built).
- **The terrain golden images were made again on macOS**: the speckle of its ground material differs from the machine they came from
  (the branch by itself draws the same as merged).

## 2026-12-31: The scene editor's four panes are four cameras, one of them the tools'

The owner asked for wireframes, top, bottom and side views, and all four views
in a split screen.

- **A pane is a renderer view with a target of its own**, put together by
  `send frame`: the renderer draws any number of views already, and the
  extension still gets one picture a tab.
- **The tab's own camera is the pane the pointer is in.** Every tool reads one
  camera, one size and one pointer; keeping that, none of them had to learn of
  panes. The price: a pointer entering another pane waits a step.
- **The fourth pane is the ordinary view**, turned freely.
- **Wireframe is a view's, not a material's**: the material's vertex stage and
  a fragment stage of the renderer's. Lines need a device feature browsers
  don't have; the editor's helper is native.
- **A play is in one view**: it's what the game would show.

## 2026-12-30: The games' logic is behaviours, not blocks

The owner: "get rid of a bunch of custom blocks in the demo and reimplement them as
behaviours if possible". Eleven of okami-demos' blocks became behaviours in Rust, each on the
entity it's about, its state its own fields instead of a component beside it.

- **What `cx` gained for it**: `add_velocity`, `teleport`, `paint`, `draw`, `raycast`, `children`,
  `is_controlled_here`. Body commands are an output of `RunBehaviours`, so the solver
  runs after it and moves a body in the step it's told.
- **`tick` comes last in wave 0**, after the step's input and signals (it was heard before them): a
  character moving every step would else act on a key one step late.
- **Blocks stay** where one looks at many entities to decide (`right of way`, `player paint`,
  `navigation`), makes entities, or runs in the editor (`tiles`, the brushes).

## 2026-12-30: A particle effect's inspector has its tracks and its functions

- **Owner:** "actually show the timeline underneath the parameters"; a bigger preview; only two tabs, the parameters and the particle
  function, which picks the function "through an asset browser" and shows its code; "if you click on a variable in the source code, it
  should preview the value of that variable for every particle". ([particles](../design/particles.md), *Seen in VS Code*.)
- **The Timeline moved, not copied**: the bottom panel no longer follows an effect, so it stays its scene's, and an effect's tracks have
  one place. The change is made where the text is, so there are no echoes to tell apart.
- **Every particles' function comes with the inspection**, with its code: one picked is read at once, before the file is saved.
- **A value seen changes only what's drawn** (`okami_shown`), not the particles, so they're where the effect has them.
- **A range set by hand** rather than found: the values are on the GPU, and one read back would move as they do.

## 2026-12-30: Number keys are dragged up and down in the Timeline

- **Owner:** asked why keys of scalar values couldn't be moved vertically. No reason: it wasn't built. ([timeline](../design/timeline.md) §5.)
- **A drag goes one way**, the one it began: moving a key in time shouldn't nudge its value. Alt for both (Shift is snapping, Ctrl/Cmd selecting).
- **The scale holds while dragging**: fitted to the keys as they moved, it would slide the key away from the pointer.
- **Rounded to about a pixel's worth**, so files get `2.35`, not `2.3461538`.

## 2026-12-30: No playhead over a particle effect's tracks

- **Owner:** "the playhead has no effect, so perhaps add an option to hide it and all of the related controls". `TimelineApp::playhead`, off
  for an effect: no line, ruler scrubbing, start, time, *+ Key* or arrow keys. Keys are made by a double-click on a row.
- **A double-click may take 0.5 s** (egui: 0.3), as the systems have it, in every one of the extension's views; the Timeline's hint tells of it.

## 2026-12-30: A particle effect's preview shows it unsaved; its size stops at 0

- **Owner:** a size keyed to "a ridiculous value" and "nothing in the preview": it wasn't saved, and the preview read the file.
  Now the panel sends the document's text (`PreviewCommand::Text`), as Bindings' values already showed at once.
- **Only `*.particles.toml`**: an effect builds in milliseconds; a texture's bake on each key typed wouldn't. WGSL files are read as saved.
- **Owner:** "I shouldn't be able to set size to be negative": a track named `size` stops at 0, dragged or typed.

## 2026-12-31: Every preview shows what isn't saved yet

- **Owner:** "I shouldn't need to save my changes in order to see them in the preview window. That is ridiculous." Not only an effect's
  file now: any generator file, and the WGSL, function and other generator files it reads (`PreviewCommand::Unsaved`, instead of `Text`).
- **All the unsaved files are sent, and the preview knows which it read**: the extension can't tell what a graph reads, and a texture
  shouldn't bake again for an edit elsewhere.
- **At most every 100 ms, not once typing stops**: a drag is seen as it goes. A texture slow to bake shows the newest text once it's done.
- The graph, its blocks and its shader in the inspector are still the saved file's: `okami-content-builder --inspect` reads the disk.

## 2026-12-31: A front view instead of the bottom one; the wireframe button's icon

- **Owner:** "replace bottom view with front view", and the wireframe icon is "not clear enough". The front is +Z, as a CSG box's
  face called `front` is: X to the right, Y up. What's dropped there lands level with the middle of the view, as from the side.
- **The icon** was a globe, which reads as "web": now a ball of triangles.

## 2026-12-31: Noise hashes whole numbers, not a sine

- CI drew the terrain example 3% apart from its golden image on Windows and on its Mac: `hash` was `fract(sin(..) * 43758.5)`, and a sine
  0.0004 off (Direct3D allows 0.0008) is another number altogether, so the material's noise was another on each GPU.
- **Owner:** replace it for the whole engine, rather than bake that one material's noise. Now PCG2D (Jarzynski and Olano, 2020) on the
  bits of the point's two numbers. All noise looks as it did but has another pattern; both terrain golden images are new, and
  okami-visual's hills, made of `fbm`, are other hills.
- **Not a hash of `fract`s** (Hoskins'), first tried: Metal may fuse a multiply and an add, and what that rounds differently grows too.
- `#[material_functions]` takes a little more Rust for it: `^`, `>>`, `wrapping_add`, `wrapping_mul`, `bits(x)`.

## 2027-01-01: What the host puts right is eased in the picture

- **Owner:** a correction should not be applied in the renderer at once, but added "to a correction variable that every frame has a fraction
  of itself applied". Built so, per entity, moved and turned (multiplayer.md §6); the sim is still right at once.
- **The fraction goes by the time passed** (a half-life, 0.1 s), not a fixed share a frame, which would be over sooner on a faster display.
- **In the renderer's world, where a `Shown<WorldTransform>` is read**, not in each kind of drawing: so a new kind has it, and a
  name over a head or the camera keeps to what it belongs to.
- **The sim says what was wrong; the renderer doesn't guess it** from a jump in what it's sent: it couldn't tell a correction from a fast move.

## 2027-01-01: Players who touch are predicted together

- **Owner:** "Any time two players interact with other, everything glitches out." On a client, one's own player was some 200 ms ahead of the others, and
  collided with where they'd been.
- **Others near one's own are predicted too, while they are**: a refinement of multiplayer.md's decision 11 ("only its own player is
  predicted"). Not everybody: who's far off is smooth and right as the host has them, and a guess would only make them wrong.
- **Not drawing one's own later instead**, which would be right as well: the player would feel the network in each key.
- **Riders move with what they stand on in the same step**: it was the one after, which made a rider fall and land as the other jumped, alone on
  one computer too.

## 2027-01-01: Terrain's collider is the `Terrain` beside it

- **Owner:** "add a collider type for terrain". `shape = "terrain"`, with nothing to set: a heightmap and size of its own could differ from
  the ones drawn.
- **No tree over a heightmap**: a grid's cells are found by arithmetic, so `HeightField` holds only the shared heights. As a `TriangleMesh`, a
  1025 × 1025 heightmap would be two million triangles and their BVH.
- **Found on the way: a hit on a mesh named its triangle as the entity** (`Part::last`), so rays, clicks and bodies' contacts on CSG objects
  gave a wrong entity. `Part` now says the triangle beside the path (`Part::triangle`); `last` is always the entity.
- **The first person camera sees 1 km** (it was the default 100 m, which cut mountains off). Depth's precision hardly changes: `near` sets it.

## 2027-01-01: A terrain's heights are a `TextureCollection` beside it

- **Owner's design**: a data type for brushes holding textures with what they're for, and a terrain brush that can make a small section again
  ([terrain-brushes](../design/terrain-brushes.md)). `Terrain.heightmap` is gone; a scene with it says so (`unknown field`).
- **Shared sections, compared by pointer**, not a list of edits: an edit list must reach every reader once and in order, and a world gone back to
  (`Snapshot`) would have to undo it. Two collections can always be compared.
- **The textures are sent from the render workstream**, by `TerrainBrush`, since GPU handles stay there. The delta carries the component, whose
  sections are `Arc`s, so nothing is copied on the way.
- **Slopes' smaller levels come from the 16-bit floats of the level above**, no longer from exact ones, so that a part made again is the same to the bit.
- **No keeper in the sim yet**, though planned for this step: nothing there makes anything of sections until trees do.
- A `RenderSet` can now have 30 components.

## 2027-01-01: Sculpting: the GPU works strokes out, the scene holds the heights

- **Owner:** keep the heights on the GPU and edit them with compute shaders, reading back. Read back as one paints, not at the save: the pointer's ray, culling and
  Play need them.
- **A stroke is data on the `TextureCollection`**, every dab so far, not edits mailed beside the deltas: one way in, in order, and a renderer that
  missed a step (none was due) catches up by itself.
- **What comes back is the whole `Heights`**, sharing the sections that are the same: as cheap as a list of sections, and nothing to put together.
- **The heights are in `SceneModel`** (`pictures`), so undo, redo, VS Code's list and the unsaved mark needed nothing new. They're in no
  scene's text, so the model carries them over when its file is read again.
- **Undone to the first heights, a save puts the first bytes back**: a PNG encoded again would differ though its picture doesn't.
- **Commands wait for a stroke in `await editor`**, one place, rather than in each block that takes them.
- **Dabs by distance, not by time**: a stroke is the same at any frame rate. Held still it does nothing more.

## 2027-01-01: Painted ground: layers by number, four a section, on the CPU

- **Layers are a list** (`[[generators.<g>.layers]]`), not a table by name: the first is the ground nobody has painted, so order means something.
- **Read by a function (`engine:functions/layers`), not a new op**: a WGSL function can already have several outputs, and the graph, the inspector and the compiler needed nothing more.
- **What paint's numbers mean is on the texture**, not in `BrushSets` as first drawn: the renderer needs it and doesn't know okami-sim.
- **Numbers and weights in one picture**, not two: an importer gets one file, and one without the other is no use.
- **Painting isn't a compute shader**: every section's four must agree with its neighbours' before a sample is written, little is written, and nothing is worked out from it.
- **Each section has its own border samples**: shared ones would mean two things where fours differ. Tested: the picture is that of sections with the same four.
- **Textures copied into arrays on the GPU**, twice the memory while both are held, rather than baked as arrays: a layer stays an ordinary texture, that other materials can use and the preview draws.
- **Ctrl paints the first layer** instead of fading the chosen one: ground that's all one layer has nothing to fade to.

## 2027-01-01: Paint is a KTX2 texture, in sections of 8 × 8 cells

- **Owner:** the layers' numbers needn't be at the weights' resolution. Sections went from 32 to 8 cells: the limit of four layers is then a few metres' matter,
  for 27% more samples and the same work a pixel. Two numbers a sample, blended by hand, would read up to eight layers a pixel.
- **KTX2, not PNG** (owner): four channels are kept as they are, and the numbers have a place of their own. No old paint was to be kept, so PNGs of paint aren't read.
- **Compressed by zlib**, which the format allows: mostly one layer, it packs well. `flate2` was compiled already (for PNGs), and is pure Rust, unlike zstd. Built textures stay uncompressed, to load fast.
- **Heightmaps stay 16-bit PNGs**: other programs make and edit those, and they're compiled to our own format anyway.

## 2027-01-01: Ground cover: what grows is the scene's, placed by a compute shader every frame

- **Nothing per plant is kept**: a hash of each cell of a grid says where a plant stands, so it's the same one every frame, sculpted ground moves it, and only painted density is stored.
- **`GroundCover` beside `Terrain`**, not `grows` in the material's layers, as first drawn: two scenes with one ground can grow different things.
- **It grows by layer, and painting changes that**, rather than painting saying how much: grass follows a path painted later.
- **One indirect draw a kind and camera**, recorded in the render bundles like the other draws: the CPU never learns how many there are. Room for every cell in reach is set aside, so nothing checks for too many.
- **A grid cell each, no clumps or blue noise**: even enough, and a cell needs to know nothing of its neighbours.
- **No shadows, no picking**: it would be drawn again for every cascade, and a click on grass is meant for the ground.
- **An op `tuft`** rather than a mesh file: content made here is made by generators, and grass wanted one.

## 2027-01-01: Points, edges and faces of a mesh of its own, each a mode

- **Owner:** editor tools for entities with a point set, edges and faces, "very similar to the CSG tools except that they have distinct
  modes for points, edges, and faces", none of them for what the entity hasn't got; only in brush mode, and not for what's part of a CSG.
  Before, such a mesh had the CSG object's own face and vertex mode.
- **The same blocks, two more `CsgMode`s** (`point`, `edge`): `paint_sets { base: "mesh", modes }` says which the mesh has. The page keeps
  a mode for CSG objects and another for meshes, and sends the one that fits what's selected.
- **A mesh of its own needn't be a solid** (`MeshData::moved`): a CSG primitive's edits are refused unless they leave one, which would
  have refused every edit of points, lines and open surfaces. Only a face left without area is refused.
- **The brush button no longer needs the game's brush types**: a CSG object or a mesh selected is enough.

## 2027-01-01: Blender's keys: G, R and S, and 1, 2 and 3

- **Owner:** 1/2/3 to switch between points, edges and faces, and G, R and S to move, rotate and scale, "followed by X, Y, or Z [...] and a
  number input to specify an amount (optional)": "I want to emulate blender controls".
- **R rotates, so the scale gizmo's key is T** (it was R). W and E still show the other two gizmos.
- **The page keeps the keys, the helper the transform**: each key sends the whole of what's typed so far (`transform`), so the helper needs
  no text editing, and a lost or repeated message can't leave the two apart. It's the gizmo's own drag with nothing held: the same snapping,
  selection, undo and refusals.
- **Digits keep their meaning where brushes have them**: painting a grid, and a CSG object's face mode, whose number keys finish a face.
- **Losing focus cancels**: the page no longer hears Enter or Escape.

## 2027-01-01: Profiles are files, for any module

- **Owner:** profiles go "underneath the profiles/ folder of config/", one set for audio and one for the renderer, "a set of overrides to the
  default configuration", listed under each module's settings in the Projects view with *Add New...*, and "this work should be general".
- **`config/profiles/<kind>/<name>.toml`**, instead of `[profiles.<name>]` in `render.toml`, which is now an error saying where they go.
  A folder a kind, so a render and an audio profile can share a name.
- **okami-engine reads them, not the modules**: any kind has them by having the files. `Registry::configure` only describes them for VS Code.
- **`[profiles]` in `engine.toml` chooses for the start**, so that a module of the game's own has a use for one without writing any code.
  A scene's (`RenderProfile`, new: `AudioProfile`) goes over that.
- **A profile may say anything its module's settings can** (`vsync` was refused in one before): what a scene can't change counts when the
  project starts with it, and the log says so when a scene asks.
- **Audio keeps its nodes** from one profile's buses to the next: made afresh, every sound would start again and echoes be cut off.

## 2027-01-01: A bus can be muted

- **Owner:** yes to a switch that turns a bus off, for profiles to override, rather than a profile removing one of the project's buses:
  its sounds would go to `master`, without the filters that place them.
- **The same volume node, at silence**: sounds aren't started again, and it fades rather than clicks. What feeds into the bus is silent with it.

## 2027-01-01: FXAA, and MSAA as an option

- **Owner:** "add FXAA and also please add an option for MSAA". ([antialiasing](../design/antialiasing.md).)
- **One setting, `[antialiasing] mode`**, not a switch each: the two don't add up, and TAA would be another mode. In `RenderOptions`, so
  profiles set it. `none` unless asked for: no project's picture changes.
- **FXAA is the engine's, not a `post` material** each project copies: it must come before the effects over the screen's colours and after
  tone mapping, and it's a question of detail (a profile's), not of a scene's look (`PostProcess`).
- **MSAA is always 4 samples**, WebGPU's one promise, resolved by the GPU before effects, so they and everything later are as they were.
- **Depth for effects is one sample's**, not an average: an average is a distance at which there's nothing.

## 2027-01-01: MSAA with 2, 4 or 8 samples

- **Owner:** "add MSAA 2 and 8 with the fallback". Replaces "always 4" above. ([antialiasing](../design/antialiasing.md) §3.)
- **A number beside the mode** (`samples`, 4 as left out), not modes `msaa2`, `msaa8`: a profile can change just one of them.
- **A GPU without it draws with the next lower it has, and 4 in place of 2**: never with none, and it's said once in the log.
- **No golden images of 2 and 8**: many GPUs (the browser, CI's software one) haven't got them. Their test compares them with 4.

## 2027-01-01: Sounds in an animation

- **Owner:** "the ability to put sounds in timelines ... basically submit the sound as a one-off to the sound engine ... support
  scrubbing ... specify the bus ... volume, pan, etc." ([timeline.md](../design/timeline.md) §9).
- **`[[sound]]`s of their own, not tracks with sound keys**: a track animates a field of an entity; a sound has a length, a waveform and
  settings, and no entity.
- **One-offs go with the step's changes, not by a mailbox of their own**: what a step starts is heard with it, and steps stepped again in
  multiplayer, whose changes are held back, can't start it twice.
- **Seeking starts nothing**, not even what's under the new place: a game that seeks would hear sounds begin halfway.
- **The editor hears through a message of its own (`PREVIEW`), all of it each time**, as `SoundFrame`: a dropped or late one leaves nothing
  playing. Each says how far to play, so a Timeline that closes goes quiet in half a second.
- **Scrubbing plays 80 ms from the playhead**, no pitch following the speed of the drag: simpler, and one hears which syllable it is.
- **Waveforms come from the helper**, which has the clips decoded: the webview would need a decoder per format.

## 2027-01-01: A sound's volume and pan are lanes with keys

- **Owner:** "editing pan and volume ... I would like them as dropdown tracks from the sound" ([timeline.md](../design/timeline.md) §9).
- **Keys inside the `[[sound]]`, timed from its start**, not `[[track]]`s naming a sound: a sound has no name to be found by, and its
  fades must move, and go, with it.
- **Keys count instead of `volume_db` and `pan`, not on top of them**: what a lane shows is what's heard.
- **A lane of volume and one of pan for each lane of sounds**, not two for each sound: a lane's sounds follow each other, so their curves do.
- **Sampled on the audio thread** (sampling never allocates; the `SoundKeeper` holds the curves as it does samples): the sim steps 60 times
  a second and a preview is mailed when the playhead moves, both too seldom for a fade to be smooth.

## 2027-01-01: Cameras flown from the Timeline, triggers, a cutscene

- **Owner:** switch the editor's camera to one animated by a timeline, by "a camera icon next to such an entity", moving it then making or
  changing a keyframe; the presented camera set in behaviour graphs; `OnCollision`; a trigger box that's "just an entity with a
  BoxCollider and an editor icon"; a scene where walking into one starts a cutscene. ([timeline](../design/timeline.md) §5,
  [behaviours](../design/behaviours.md) §8, [collision](../design/collision.md) §13.)
- **The icon is on the Timeline's rows**, for any entity with a `Camera`, a track or not: the first move makes the track.
- **A key as the drag ends**, not at each move: a scene's file isn't rewritten sixty times a second, and a drag is one undo.
- **`Presented`, a marker, rather than moving `View`s**: the first person character puts its `View` back on its player's eyes every
  step; a cutscene shouldn't fight it, and taking the marker away is all that ending one takes.
- **`trigger` is a field of `Collider`**, not a component of its own: a box is then made, drawn and edited as any. Without it a
  collider is solid, and the player would stop at the box.
- **`on_collision` is heard once, as they meet**, by both. Every step they touch would run a cutscene's start again and again.
- **Hits on meshes named the wrong entity**: a triangle's index was read as one, so the example's floor "was" the player. Fixed for rays and contacts too.
- **`FirstPerson.frozen`** rather than speed 0: a scene would have to know the speed to give back.

## 2027-01-01: No first person character in Add Entity

- **Owner:** "I don't think it should be" an option there. The menu has what any scene may need, and the project's own prefabs; the
  character is one kind of game's. It's placed by its prefab, as in the examples.

## 2027-01-01: A fly camera in the scene editor

- **Owner** asked for an FPS camera beside the orbit one, and a way to switch. Agreed: the right button held flies (W, E, T, S, G and B
  stay shortcuts otherwise), a button and C switch, a new tab starts with the last used.
- **One camera, two controllers** (`CameraController`, an enum: two, known here): both move the `OrbitCamera`, so nothing is converted
  and the picture never jumps.
- **`fly` says a direction, not steps**: the helper moves by elapsed time, so the speed isn't the key repeat's or the frame rate's.
- The perspective view sees at least 1000 units (it was 100 close up), orbiting too: else switching back would cut the view off.
- **The pivot and the speed come from what's nearest** (owner: "we should set the pivot based on the nearest object to the camera",
  "when entering we should set speed accordingly"). What's in the middle of the picture wins over what's only nearer: over a floor or
  terrain the nearest thing is always the ground, and the pivot has to be straight ahead or the picture would jump.
- **Depth queries** (owner: "a useful feature", for later work too; "we may want to render a depth buffer for a subset of objects"):
  requests and answers of their own (`DepthRequest`, `DepthRead`), drawn by `IdPass` for now, rather than a depth on `Picked`: what
  is drawn for one can then become the request's to say (render-passes.md §4). The pivot and the speed are told from it, by boxes
  only where nothing is drawn.

## 2027-01-01: A project's functions in Rust, a file each

Owner: "make it possible for generators to call single function rust files in the content folder". ([materials](../design/materials.md)
§2.7.) The engine's were in Rust already, a project's own had to be a graph to be baked into a texture.

- **Interpreted, not compiled.** Content is built by programs compiled before the file is written (the builder, the editor's helper
  with its live preview, a page in the browser). Running rustc and loading a library would take seconds an edit, need `unsafe`, and not
  work in a browser. Slower per texel: fine for what's baked once.
- **The same small part of Rust as `#[material_functions]`**, by the same code, now a crate of its own (okami-material-rust: a macro's
  crate can export only macros). So a file works in shaders as well, and can move into the engine unchanged.
- **What runs is the WGSL made of it, as naga typed it**, not the Rust's own tree: naga has worked out every type, and a texture and a
  shader can't come to differ over what the code means. The price: naga checks the types, so its errors speak of WGSL, and
  a few things rustc would refuse pass.
- **Checked against rustc**: every function of the engine's, read from its text and interpreted, gives what the compiled one does.

## 2027-01-02: Settings pages: less text, two columns

- **Owner:** "The settings panel looks super ugly [...] way too much text"; the plan ([design/settings-look.md](../design/settings-look.md)) agreed,
  the audio page first.
- **Explanations are tooltips.** They were read past each time, and pushed the controls apart.
- **Described sections no longer fold**: a heading and space, as the rest of the page.
- **Buttons that show on hover are in a right-click menu too**: hidden ones are hard to find.

## 2027-01-02: Components are deleted from a right-click

- **Owner:** "remove the "x" button and change deletion to right click on component -> delete". Behaviours an entity runs go the same way.
- **Properties has the settings pages' look** ([design/settings-look.md](../design/settings-look.md)): cards, and the same two columns all down.

## 2027-01-02: A bus has an icon, and sounds choose theirs from a list

- **Owner:** "Bus should be a drop down menu, and I would like it if we could have icons for each bus."
- **`icon` is in `config/audio.toml`** with the rest of the bus, which the audio engine reads and ignores: whoever opens the project sees the same.
- **A profile can't change it** for one of the project's buses: a profile is about how things sound.

## 2027-01-02: Properties' controls suit what they hold

- **Owner:** "Yes, build all four": axis colours, a wide colour swatch, sliders for fields with a range, units
  ([design/settings-look.md](../design/settings-look.md)).
- **Units by the field's name**, not a mark of their own: `_degrees` and `_db` say it already, in files too. `Camera.fov_y` (radians) has none.
- **The picker's numbers are linear**, 0 to 1, not egui's 0 to 255: with the boxes gone, it's where one reads what the file says.

## 2027-01-02: The Timeline, quieter

- **Owner:** "can you also work on making the timeline prettier too?"
- **One ground, and a faint grid at the ruler's numbers**, for stripes over rows of two shades: a plaid that fought the keys.
- **One bar**; an animation's name, length, autoplay, the frame rate and deleting it are behind a gear: set once, and the name was there twice.
- **Names as in Properties** (`Intensity`, its unit left off), with the value at the playhead beside them.
- **A track with neither a curve nor a gradient is a soft bar** from its first key to its last: it looked empty.

## 2027-01-01: The node graphs' look

- **Owner:** "Yup. Go ahead", to nodes as solid cards, softer wires, a Start mark, and one calm toolbar ([design/settings-look.md](../design/settings-look.md)).
- **Done in the canvas**, so every graph view changes at once; a view only chooses a heading's colour.
- **The wires on the node under the pointer stand out**, as the selection's do: which goes where is seen without clicking.
- **States can be dragged**: the design said so, but the view never let its nodes move.

## 2027-01-01: Menus as VS Code's

- **Owner:** "the styling on all of the drop down menus looks kinda weak compared to vscode."
- **By egui's style providers** (its `experimental` feature, in the workspace's `egui`): they're told where a button is, so a button in a menu is
  drawn as a row without each menu saying so. An ordinary style can't: its hover colour would be every button's.
- **VS Code's default colours, fixed**: the panels don't follow the editor's theme in anything else either, only dark or light.

## 2027-01-01: Trees and boulders are points of the terrain

- **Owner:** "I think that this should show up as point data on the entity it is painted onto." So nothing new holds them: the
  terrain's own `Points`, with `PointBrushes` beside it, in the scene file and Properties like any mesh's.
- **Beside a `Terrain`, a point's y is its height over the ground**, rather than in the world with a flag saying so: sculpting then
  changes no data of the points, and undoing a stroke brings nothing of theirs back.
- **Lasting numbers are a channel (`id`), only for points that have it.** Meshes' points stay known by their place: an edit of
  geometry has no use for them, and would have to keep them up.
- **`Output::Move` names entities and says where they are**, not by how much: the same answer twice is the same place, so the
  gizmo, which has moved the tree already, and the brush agree.
- **The gizmo changes the point**, not an override: a tree moved still stands on the ground when it's sculpted.
- **No keeper of sections**: each point asks whether the ground under it changed, a few reads. Looking up which are in a changed
  section can come when it's measured to matter.
- **The spacing between two kinds is the lesser one's**: bushes stand between trees.

## 2027-01-01: Hovering in the Scene panel outlines in the viewport

- **Owner:** "when I hover over an item in the scene panel, it highlights the object in the scene view".
- **The panel is a webview now**: VS Code's tree views have no hover event. `resolveTreeItem` was the only other way: called once an item,
  after the tooltip's delay, and never told when the pointer leaves. The page does by hand what the tree view gave (folding, keys,
  dragging, menus), and gains what it couldn't: several rows shown selected after a pick in the viewport, and none after a click on nothing.
- **The selection's box in a colour of its own** (blue), over the selection's: what's hovered is told apart from what's selected, also
  among several selected. Hovering never selects nor moves the view.

## 2027-01-01: The renderer takes what's asked of it in the step it's asked for

- **Found by CI**: the editor's frames stopped for two seconds while flying, on a busy machine. What to draw
  (`TargetMail::Draw`) is mailed just before the delta that wakes the renderer, whose step began long before, so `Target`
  found it a step later: always one behind. A step that began late took two at once, the next found none, drew nothing and
  answered nobody, and the editor waited out its `RENDER_TIMEOUT`.
- **`Target` takes all its mail that has come**, as `AwaitDebugDraw` does (a wait of zero), until there's none: a wait
  raises what a step may take only once it has taken what was there when it began.

## 2027-01-01: Mesh tools, and extruding half of a cut face

- **Owner** asked for a subdivide tool (two edges selected, the face between them cut), for moving one of the two halves to be an
  extrusion, in the CSG editor and the mesh editor alike, and for "a few other tools that could be useful". "The implementation of these
  tools will be shared between both": functions of `MeshData` (okami-geometry `mesh_edit.rs`), one block (`elements`), one toolbar group.
  Only what's checked after differs: a CSG piece must be a solid.
- **Loops of points while editing, not half-edges in place**: topologies are made whole (data-and-brushes.md §2), and a loop is easy to
  cut. `MeshData::from_loops` finds the edges again.
- **Extrusion is told from the geometry** (a face beside it in its plane), not remembered from the cut: it's the same after saving,
  undoing, or for faces made by hand. Only when it leaves the plane: sliding a cut along stays possible.
- **The corners' ways**: along the plane of the face across the side and of the wall, so neither bends and no needless triangles appear.
- **Positions are written to a millionth** (a ten-thousandth before): a slanted face of four corners or more read back rounded was further
  off its plane than a face may be, and the next edit split it into triangles.
- **Shift+D, not Ctrl+X, dissolves**, and D subdivides: Ctrl/Cmd keys are VS Code's.

## 2027-01-01: Generators read scenes

- **Owner:** "draw points and lines in the editor and then have those points and lines feed into a generator that will produce a new
  scene". Points and lines are `Points` and `EdgeTopology`, as the editor's point mode and the `fence` example have them: nothing new to draw.
- **A `lines` type and ops on it**, not one big "fence" op: curving, spacing, and placing are apart, so a path, its lamps and its paving
  come from one line.
- **Point brushes stay**: they're the game's Rust, run in the sim. A generator is made ahead, with no code, and can make meshes.
- **Edits are followed by a workstream of its own**, through the same build as content's with the unsaved texts on top: one way of
  making an asset, and a slow one holds up no frame.
- **An asset made again replaces the one at its path**, under a new generation: names in scenes stay, and the renderer, which goes by
  generation, needs nothing new.
- **`resample` keeps corners**: evenly spaced posts alone cut them, and the fence left what was drawn.
- **Extend (P)** rather than a pen clicking on the ground: it works in any plane, by the gizmo, with the tools there are.

## 2027-01-01: The content browser's files as cards, folders as rows

- **Owner** picked it from a picture of six changes ([settings-look](../design/settings-look.md), "The content browser"). Folders filled the view with black
  squares, and every file said its kind in words.
- **Kinds are told by an icon and its colour**, the same as the file icons the extension gives VS Code. Names have less room so; the path is on hover.
- **Empty sections aren't shown** inside a scene: each said which tab makes what's missing, but four of them hid what was there.

## 2027-01-01: The generator inspector's look

- **Owner** asked for the generator graphs to have the other graphs' look: their toolbar and tabs had three lines, and the graph a frame of its own
  ([settings-look](../design/settings-look.md), "The generator inspector").
- **A graph stays fitted until it's moved**: it was fitted once, in the small view VS Code opens with, and stayed tiny in the one it grew to.
- **A vector parameter is a colour** in a material or texture; in an effect only if its name says so: gravity had a green swatch.

## 2027-01-01: The scene editor's toolbar as bars

- **Owner** picked all six changes from a picture ([settings-look](../design/settings-look.md), "The scene editor's bars"), and asked for text that can be read.
- **Seeing the scene from a side and changing a snap step take two clicks** now, in exchange for the room. Snapping on and off is still one.
- **The bars are the theme's editor widget colours, the text brighter than the theme's**: it's read over a picture, not over the editor.

## 2027-01-01: Levels of detail: simpler versions of every mesh, made by the build

- **Owner** chose automatic levels per mesh, over clusters (Nanite: needs what the browser hasn't got) and levels made by hand
  ([lod](../design/lod.md)).
- **Owner:** "Is there not a rust version of the meshoptimizer?" There is: `meshopt-pure`, the same results as the C++ to the bit on
  the chess set, as fast. Young, so pinned and called from one function.
- **Chosen by error on the screen, from this frame alone**: no distances to set, no fading, no memory of the last frame, so the editor
  and the picture tests always get the same picture.
- **A shadow's level is its view's**, not the light's: what casts is what's seen.
- **Vertices a rounding error apart are one place** to the simplifier. By exact bits, a sphere's seam (`sin(TAU)` isn't 0) opened
  into cracks, seen first as light specks in the example's picture.
- **Normals weigh as much as the surface** (1, not the 0.5 tried first): a third more triangles, and no blotches on tight bends.
- **A skinned mesh's joints weigh in its levels**, as 8 signed sums of their weights: simplified by its rest pose alone, a straight tentacle lost the
  rings it bends at. Found by the `tentacles` golden image, which wasn't accepted.

## 2027-01-01: Visible ranges

- **Measured from the parent**: two children that swap at 60 m agree where 60 m is, wherever in the tree each is.
- **In metres, through a 60° lens**, not by size on the screen: easier to picture. The lens, scale and `detail` are counted in, so a
  sniper's scope sees leaves, not cards.
- **No end is `to = 0`**, not infinity: Properties then shows a number that can be typed over.
- **A plain switch, no fade**: first to be looked at (lod.md O4).

## 2027-01-01: Visible ranges fade

- **Owner** chose a fade before merging ([lod](../design/lod.md) §6), over the plain switch.
- **By distance, not time**: no memory, so a picture still depends on its frame alone, and the editor shows what the game does. Standing
  still in the middle of a swap shows the pattern; a tenth of the distance is short enough to walk through.
- **`fade` is a part of the distance**, not metres: one default fits a cup at 5 m and a wood at 600, and the two sides of a swap agree without thinking.
- **In `entity`'s high byte**, not a new field of each kind's instances: five layouts and two compute shaders stay as they are. It costs IDs past 16.7 million entities.
- **CI's golden images let a few hundred pixels by** (`OKAMI_CI`), so a wood's fading trees passed as they were before. `visible_range.fading` is close up for that.

## 2027-01-02: Billboards made by the content build

- **Owner** asked for them, from one view or several ([lod](../design/lod.md) §7), and chose that **a prefab asks**, not each mesh.
- **Drawn on the CPU**, by the evaluator that bakes textures: the build has no GPU on a CI machine or in a container, and every machine gets the same file. Cost: functions in WGSL can't run, so shading models are
  recognized by their inputs.
- **Colour and normals, not a lit picture**: the scene's own lights shade a card, so it matches the mesh it swaps with at any time of day.
- **`SpriteDraw.views`**, not a kind of its own: a card batches, fades, sorts and is picked as sprites are.

## 2027-01-02: *Mesh levels* colours the meshes

- **Owner:** "Is it possible to color the meshes?" Boxes round them, the first version, hid each other in a crowd. Each mesh is now drawn in its level's colour, in pipelines of their own, so what isn't being
  looked at so costs nothing.

## 2027-01-02: Billboards of eight views, the top apart

- **Owner:** "Could we add an option for 8-way view? (I assume top view is a toggle?)" So `views` is `front`, `four` or `eight`, and `top` a switch beside it, for any of them ([lod](../design/lod.md) §7).
- `sides` and `sides_and_top`, merged the same day, are gone: nothing but the example used them.

## 2027-01-02: The terrain editor, used

**Owner**, after using it: two circles for softness, painting while held still, strokes that "just stop randomly", an erosion tool, more
strength, plants that replace each other, readable previews of small plants, and dark prefabs lit ([terrain-brushes](../design/terrain-brushes.md) §4).

- **Erosion is a brush**, not a filter over the land: rain under the tip only, by the same compute shaders, seen as it's dragged and undone as a stroke.
- **Water on a grid, not single drops**: each round is the same for every sample, so a GPU does it at once and there are no lucky drops to see.
- **Groups of plants, not "one plant a place"**: poppies stand in grass; tall grass and short grass don't. So a kind says its `group`.
- **A plant's preview colour is its generator's** (`[preview]`), as the mesh has no material of its own there.
- **Light for scenes without any is the renderer's, by a flag**, not entities the editor adds: nothing to hide from the tree, picks, dumps and saves.

## 2027-01-02: Nothing is done again for what hasn't changed

**Owner**, shown what big woods cost ([lod](../design/lod.md) §8): "Skip work for what hasn't changed", rather than far trees without entities.

- **Queries keep their lists by stamps, not by lists of changes**: every `SparseSet` has a number that changes whenever its entities or their order do (`shape`), and a query is listed again when one of its
  numbers is another. Adding to a list in place would have to keep the storages' order (steps stepped again depend on it), and a removal swaps the last one in. Listing again is rare, and side by side it's cheap enough.
- **`PropagateTransforms` starts from what moved** (this step's writes, and `Changed<Transform>` and `Changed<Parent>`), not from the roots.
- **`TypeId`s aren't hashed again** to find a storage: std's hash was most of reading a component.
- **Entities without a box are still asked about each frame**: leaving out kinds known not to draw would silently lose a new kind's.

## 2027-01-02: Ambient occlusion

- **Owner** chose it on the ambient light alone first, then over the whole picture ([ssao](../design/ssao.md) §2): in the sun the first hardly showed.
- **In the lit surfaces' shaders, not over the finished picture**: glass, weapon layers and MSAA come out right, and what glows isn't dimmed.
- **The radius is the scene's (`Ambient`), the quality the project's**: one is how it looks, the other what it costs.
- **On in every scene with an `Ambient`** (owner, the same day), no longer only where a radius was written: setting the quality alone had shown nothing.
- **Nothing kept between frames**, for the same reasons as levels of detail: a picture depends on its frame alone.
- **What's fading is in its depth whole or not at all**: dithered, it shaded itself.

## 2027-01-02: Many painted trees are made over several steps

**Owner** agreed, having asked how it is for multiplayer ([lod](../design/lod.md) §8).

- **Put off in the points' keeper**, not where prefabs become entities: there half a scene would be in the world with nothing saying so. Here an item simply has no brush yet, which edits, overrides and snapshots know already.
- **By a count, not by the clock**, so the same steps make the same trees.
- **Nearest the camera first**, measured once as the points come: what's behind a player is as solid as what's before them. **In a scene for several players, nearest any of them**, asked of the scene, not of who's playing:
  a host loads its scene before the network tells it that it's one.
- **Only a tick's first step makes any**, on a client that steps several: each was making as many, 8,000 entities in its first tick.
- **The CSG composer said "no object" of every entity moved or parented**, which woke the points' keepers for each new tree. It says so now only of what was one.

## 2027-01-02: Animated models, towards a third person character

**Owner** wants a third person character with animation trees, and chose: it faces where it goes, and strafes while the right mouse button is
held; a timeline's clips go over the tree's pose, not into the tree; in cutscenes position keys move it ([third-person](../design/third-person.md)). Step 1:

- **A `Pose` is for everything under its entity**: a glTF mesh is one draw a material, and clothes are meshes of their own. One `Pose` each would be
  copies to keep alike, and a game would have to find them.
- **All a file's skins share one list of joints**, with the nodes above them: that's what lets one pose fit them all.
- **Clips by joints' names, not numbers**: animation libraries come as files of their own.
- **`ClipPlayer`'s pose is the scene's time alone**, no state: enough to show a model. What starts and stops is the tree's (step 2).
- **Its box is its joints' boxes, moved**, instead of the rest pose's and half as much again: exact enough, and right when a clip leaves the spot.
- **The model is in the repository**: 20 of 120 clips, needless keys left out, 0.9 MB (the original 21). CC0.

## 2027-01-02: Animation trees

[third-person](../design/third-person.md) §2; the plan was the owner's and ours, these came up building it:

- **A tree measures how its character moves** (`from = "velocity"`), rather than being told: keys on a `Transform`, the collision solver and a
  host's corrections all make it walk, and a cutscene needs no walking clips placed.
- **One stride for the whole tree**, not one a blend: a run leaning into a turn, or fading from another state, stays in step by itself.
- **Where a clip's stride starts is found from its feet**, and its speed is written in the file: the first is tedious by hand and always well defined;
  the second isn't when the feet slide in the clip.
- **Triangles, not gradient bands, for 2D blends**: three clips at most, and exactly the speed asked for.
- **States in states are refused**: each machine is in one state whoever shows it; nothing needed it yet.

## 2027-01-02: The third person character

[third-person](../design/third-person.md) §3; facing and strafing were the owner's choice, these came up building it:

- **Going freely, it goes where it faces**, not at once where it's asked: it runs round corners, and its feet needn't slide sideways. At 480°
  a second a quarter turn takes a fifth of a second, so it still answers.
- **Its model is a child the scene adds**, not part of the prefab: the engine would have to ship one (the mannequin is 0.9 MB, in every
  program), and a game replaces it anyway. An entity may be a child of a prefab's instance, so nothing is copied into the project.
- **A `look` node that says where the head ends up**, rather than one adding an angle: turning clips move the head themselves.
- **Two kinds of character, two sets of components**, sharing how they speed up, jump and climb stairs (`motion.rs`): a component with
  both kinds' settings would show in Properties what does nothing. One call registers both: a few allocations a step more for a game with only one.

## 2027-01-02: Feet held on the ground

[third-person](../design/third-person.md) §5; these came up building it:

- **Part of the tree's file and block**, not a component of its own: which clips have a foot down when is the tree's to know.
- **`PlayTrees` after `PropagateTransforms`** (the tag `PLACED`), not a late block of its own: nothing it writes moves anything, and a
  character's speed is then this step's too.
- **A foot is held by its toes, its heel free**: clips roll over the ball of the foot, and a leg too short has somewhere to go.
- **It lands ahead by half of what it last fell behind**: starting from the clip's place, both legs trailed to one side, strafing.
- **Kinematic bodies step up however slow they are**, and stand though a ledge's rim is beside their foot: walking up to a stair
  stopped there, its foot never far enough over the rim in one step for it to hold.

## 2027-01-02: The Animation Tree editor

[third-person](../design/third-person.md) §6; these came up building it:

- **An editor of the file, not a bottom-panel tab**, as the plan had it: state machines and behaviours are parts of a scene and follow the scene
  editor; a tree is a file many characters share, so it opens as a generator does.
- **The tree plays in the editor, the helper only poses**: the graph shows what plays without waiting for a process, and the
  two can't come apart.
- **Its own undo**: edits made in Properties are undone there or in the editor alike.
- **Feet aren't held in the preview**: it's where clips' speeds are set, and holding would hide that they're off.

## 2027-01-02: Cascades blend into each other

The owner asked for it ([render-passes](../design/render-passes.md), "Shadows"); these came up building it:

- **Both maps read and mixed, not one picked by a pattern of pixels**: a pattern reads one map, but shows as grain without a temporal
  antialiasing to smooth it.
- **A fifth of each slice by default**: at a tenth the line still showed in the trellis picture (`shadow_cascades.blend`).
- **A setting, `blend`**: what it costs on a real GPU hasn't been measured, and 0 reads one map everywhere, as before.

## 2027-01-02: The code behind a built-in node

The owner asked to see the source of a node such as `tuft` ([materials](../design/materials.md) §2.8):

- **The code comes with the inspection**, cut from the text okami was compiled with, rather than read from `.okami`: it can't differ from what ran.
- **Opening the file goes to the project's own okami**, which may have been edited since: that's the one to edit.

## 2027-01-02: Running takes shorter, quicker steps

Phil said the run looked too slow. The jog clip was played at its own speed; it takes long steps, 2.1 a second, where people running at
5 m/s take about 2.7 ([third-person](../design/third-person.md) §5):

- **`speed` beside `moves` changes how many steps, not how fast it goes**: a clip played quicker has its steps made shorter, the feet
  brought nearer the hips along the way it goes (two-bone IK), so they don't slide. One number in the file, no new clips.
- **Between 0.3 and 1.6 of a clip's own steps**: outside of that legs look wrong, and the feet slide a little instead.
- **Walking backwards is the walk played backwards** (a negative `speed`): the slowed jog backwards hopped, 1.3 steps a second.

## 2027-01-02: Clips of a timeline are laid over the tree's pose

Agreed with the owner ([third-person](../design/third-person.md) §4):

- **Over the tree, not inside it**: a cutscene can play any clip without the tree knowing it, and the tree, which runs on, has the
  right pose when the clip has faded out. A slot inside a tree can come later.
- **Keys move the character**, not movement recorded in the clip: a path one sees and edits. A clip that travels needs keys to match.
- **An editor scrubbing runs the tree from the animation's start**: a tree depends on what came before, so a pose worked out from the
  playhead alone wouldn't be the one the game shows.
