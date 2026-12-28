# okami-preview

**The generator preview** (owner, 2026-12-04: "a material preview window …
run the engine inside of it … the material ball for static mesh and other
defaults for other subrenderers … modify the material's parameters in
bindings … hot reload a shader if its structure changes"; 2026-12-07:
"convert everything to a generator … use a unified single viewer for all
of these generated asset types"). **One output of a generator file**
(`.gen.toml`, design/scene-generators.md) drawn by the real renderer,
offscreen, streamed to the VS Code Properties tab while it follows an
inspector: a **material** on a stand-in scene for its domain, a
**texture** baked, on a card, a **mesh** standing in clay on the floor.
Which output is the inspector's to pick (`show { output }`).

Why a process of its own: the inspector is a webview (okami-webview,
WebAssembly drawing with WebGL2 through glow), and the renderer needs
wgpu's native backends (wgpu 30 here has no WebGL backend) and threads
(rayon). So the extension runs `okami-material-preview` through the
project's cargo, like `okami-content-builder`, and the webview shows its
frames (decision log, 2026-12-04).

```sh
cargo run -p okami-preview --bin okami-material-preview -- <content folder> <file.gen.toml[#generator.output], content-relative>
cargo test -p okami-preview                 # every domain's scene, values, hot reload, the program end to end (needs a GPU adapter)
OKAMI_PREVIEW_OUT=/some/dir cargo test -p okami-preview   # and save each frame as a PNG, to look at
```

## The protocol (JSON lines)

- **stdin, commands** (`Command`): `frame` (the last frame was shown:
  draw the next), `set { name, value }` (1–4 numbers), `reset { name? }`
  (one, or all, back to the file's), `orbit { yaw, pitch }` (radians,
  added), `home`, `show { output?, node? }` (`output`: another of the
  file's outputs (`rock.normal`; none: the one shown; one it doesn't make:
  its first), built and drawn as its kind is; and in it **a node's
  value**: a material compiled again with the node as its colour
  (`graph::view_node`, through `Assets::material` = `load_graph`), a
  texture's node baked on its own, a card per output of it
  (`BakePlan::bake_node` bakes the node and what it reads, nothing else;
  `Assets::node_texture`), again when a value is set; a node only another
  output of its generator reads is shown as that output reads it
  (`reading`); a node with no texture of its own is an `error`, the last
  bake staying; a node inside a function is `call/node`, as that call
  computes it (`graph::inline_call` replaces the call by the function's
  nodes, `call__node`: `view_node` does it for a material, `drawn` before
  a texture's bake); a variable of a function in code is
  `call/<function>:<name>#<which>@<time>` (`graph::view_variable`: a call
  of a copy recording it, given to `load_graph` beside the graph; not in
  textures); a mesh's nodes aren't shown; all done by
  `bake_if_asked`), `quit` (the
  vscode-link workstream says it when stdin
  closes; also accepted on stdin).
- **stdout, events** (`Event`): `loaded { domain, output, outputs }` (at
  the start, after each reload and when another output is shown: the
  output shown, drawn as `domain` (`texture` for a texture), and every
  output of the file as `{ name, kind }`, in the order it writes them),
  `frame { width, height, jpeg }` (base64), `error { message }`,
  `working` (a bake or compile begins: a node or output to show, a
  texture's values, a changed file, the first load; sent before
  it, and mail goes out at once, so the inspector shows a spinner while
  it runs) and `done` (what `working` began is shown; else `loaded` or
  `error` end it).
- **Backpressure:** at most two frames are in flight (sent, or being
  encoded, and not yet acknowledged with `frame`): with one, each frame
  would wait out the round trip to the view. At most 60 a second, on a
  fixed clock (a late frame doesn't push the next ones later), 512²,
  JPEG quality 85, about 20 KB each (the extension holds a hidden
  tab's frames, so the preview pauses). A hidden or slow view isn't
  flooded, and a view that stops acknowledging stops the drawing.
- **Speed** (2026-12-04, owner: "can we increase the framerate?"): the
  frame is drawn in under 1 ms; encoding it took 21 ms, in the dev
  build the extension runs, because the RGBA → RGB pass and the image
  crate's (generic, so compiled here) JPEG encoder ran unoptimised. So
  `[profile.dev.package.okami-preview] opt-level = 3` (uncapped it then
  makes ~580 frames a second), and encoding runs in a workstream on a
  thread of its own (`encode`), overlapping the next frame's drawing.
- **Big frames** (2026-12-12, owner: the scene editor crawled at high
  resolutions): encoding on one thread took 25 ms at 1080p and 94 ms at 4K,
  the whole of the frame time. `src/jpeg.rs` cuts a frame into up to 16
  strips, encodes them on every core (`jpeg-encoder`, SIMD) and joins them
  into one ordinary JPEG with restart markers, so nothing that reads it
  changed. 60 a second at 4K then, measured at the helper's pipes.
- It runs until stdin closes. Warnings go to stderr (the extension's
  log); `log::error!`s (the renderer's: a shader that doesn't build) are
  mailed to the vscode-link workstream as `error` events by `ErrorLog`
  (`vscode_link.rs`; to stderr before it's up).

## Workstreams

The process is one block engine with five workstreams, **each on a
thread of its own, nothing linked to outside the engine** (owner,
2026-12-05: "move everything related to networking into a networking
workstream with blocks … your jpeg encoder should be visible as a block
in its own workstream too"; then "I want everything to be in blocks
where I can verify the structure of your code"), all shown under VS
Code's Workstreams (`src/app.rs`):

```text
 preview  (its own thread, src/blocks.rs)
 ├─ begin     AwaitPreview "await work": commands, frames back, unsent; paces;
 │            frames ──mail──▶ encode
 ├─ parallel  PreviewMaterial "preview material": the Preview; events ──mail──▶ vscode-link;
 │            assets ──by tag──▶ render's uploader; RenderDelta ──FRAME_DELTA──▶ render
 └─ end       Repeat
 render   (its own thread, src/viewport.rs): the renderer, offscreen, its End
          Readback ──mail──▶ preview; emptied deltas ──DRAWN──▶ PreviewMaterial
 vscode-link  (its own thread)
 ├─ begin     AwaitMessages: waits on its one inbox, sorts what came
 ├─ parallel  HandleMessages
 │  ├─ parse commands   ParseCommands ──mail──▶ preview
 │  ├─ describe engine  DescribeEngine (hello, snapshots, once asked)
 │  └─ write stdout     WriteStdout (events, errors, those lines)
 └─ end       Repeat
 encode   (its own thread)
 ├─ begin     AwaitFrames
 ├─ parallel  JpegEncoder ──mail──▶ vscode-link
 └─ end       Repeat
 stdin    (its own thread)  ReadStdin ──mail──▶ vscode-link
```

Every thread but the main one is a workstream's (owner, 2026-12-05:
"It is fine if main is not part of the blocks system, but everything else
should be"; reader workstreams chosen over one thread waiting on
everything, which stdin can't do portably).

- **Shared with the scene editor's helper** (okami-editor, 2026-12-05):
  the link, stdin and encode workstreams, `Threads` and `ErrorLog`.
  Only the command reader is generic (`ParseCommands<C: Commands>`,
  `add_vscode_link::<C>`; `Commands::quit` is what stdin closing says);
  events travel as JSON lines already made (`VsCodeMail::Send(String)`,
  `VsCodeMail::event(&e)`, `VsCodeMail::error(message)`), and the encoder
  writes `frame` events itself: both programs' `frame` and `error`
  events have the same shape.
- **vscode-link** (`src/vscode_link.rs`): everything to and from the outside.
  One inbox, `VsCodeMail`: a block waits on one inbox at a time
  (`Io::wait`), so lines read from stdin, events to write (the
  encoder's frames, the preview's `loaded` and errors) and engine
  snapshots to publish, all come in there. Begin
  waits for mail with no time limit, so the thread sleeps until there's
  work (owner, 2026-12-05: "I don't want the thread to idle"), and sorts
  it onto tagged outputs the Parallel blocks take.
  `ParseCommands` mails commands through its outbox, `VsCodeLink::commands`:
  linked to the preview's `AwaitPreview` (the scene editor's helper: its
  `AwaitEditor`; tests `VsCodeLink::listen`);
  a line it can't read goes to `WriteStdout` (linked by `HandleMessages`) as an
  `error`; `request_snapshot` isn't a command: it sets `asked` for
  `DescribeEngine`.
- **stdin** (`ReadStdin`, `add_reader`: the process's stdin, or any
  `BufRead` through `ReadStdin::from(source)`, as the tests' pipes): one line per step, blocked until it
  comes, mailed as `VsCodeMail::Line`; at the end `Closed`, and it stops
  asking for steps. A read of stdin can't be cancelled portably, so
  stopping doesn't wait for this thread (`Threads::start(.., join:
  false)`): it ends with the process.
- **encode** (`src/encode.rs`): `AwaitFrames` hands on **every** frame
  (not `AwaitMail`, which keeps only the newest: a frame skipped would
  never be acknowledged, and the preview would stall with it in flight).
  `JpegEncoder` mails each as a `frame` event to the link's inbox
  (`engine.connect_mail`); one that fails is an `error` and goes back
  as `unsent`, which `AwaitPreview` counts as acknowledged.
  `EncodeHandles` gives its `frames` inbox and `unsent` outbox, linked
  to blocks (`sender`, `listen_unsent`: from outside, for tests).
- **preview** (`src/blocks.rs`): `AwaitPreview` sleeps on its three
  inboxes at once (`Io::wait_any`) until the next frame or file check is
  due; it decides when a frame is due (one in the renderer at a time, at
  most 60 a second, fewer than two drawn and not yet shown), passes each
  frame that comes back to the encoder (the renderer's first, unasked
  frame dropped) and every 250 ms says to look at the files.
  `PreviewMaterial` makes the `Preview` on its first step: its twelve
  asset outboxes (`Loaded<T>`/`Release<T>` per kind, providing the
  tags the uploader requests) as `Forwarder`s (`Io::forward`), so the
  importers can mail from inside a compile (`AssetMail`). It applies
  the commands, reloads when the files changed, and when a frame is due
  mails the delta (filled from the ones render returns). An output that
  doesn't build is said (`error`) and tried again when its files change;
  until then nothing is drawn (the frame asked for times out after 2 s).
- **render** (`src/viewport.rs`, shared with the scene editor's
  helper): `Viewport` (the GPU and an `OffscreenTarget`), `add_render`
  (okami-visual's `root_with_end` ending in `Readback`, which reads each
  frame back and mails it).
- **The main thread** (`App::run`) only starts the workstreams on
  `WorkstreamThread`s (`Threads`) and mails the engine's snapshot when
  `revision()` changes, until `quit` (set by `AwaitPreview`); then it
  halts every thread (waking waits) and joins all but stdin's.
- Tests: `vscode_link::tests` (lines → commands, a bad line → an error
  line, closed → `quit` once; the engine on stdout: nothing until
  `request_snapshot`, then `hello` and the snapshot, a new snapshot at
  once, again when asked, no second `hello`), `encode::tests` (every
  frame encoded and written by the link), `tests/app.rs` (the
  program built by `app::build` and run, its stdin a pipe: `hello`, a
  snapshot with the five workstreams and **no mail link to outside the
  engine**, `loaded`, 512² frames while acknowledged, no errors, `quit`
  ends it).
- **VS Code, through the same pipes** (owner, 2026-12-05: "What about
  communication with vscode? That should also be handled in the network
  workstream"; then "Could we do stuff through stdin/stdout?", over a
  socket of its own): **`DescribeEngine`** in the link's Parallel
  phase. Quiet until the first `request_snapshot` on stdin (the
  extension writes it when it starts the program, so one run by hand
  prints no snapshots); then `hello` (okami-protocol's `ClientMessage`,
  app name from `add_vscode_link(.., app)`) and the newest snapshot
  (`okami_vscode::graph`), a new one whenever the main thread publishes
  one, and the newest again on each `request_snapshot`. Its lines go out
  through `WriteStdout`, among the events. No socket, no reader
  workstream, no address: the extension routes these lines to a session
  of its own (okami-vscode.md, "Piped sessions").

## Editor icons (`src/icons.rs`, `src/icon.wgsl`)

`EditorIcons::show(world)` gives every entity with an `EditorIcon` (and no
sprite of its own) a camera-facing `SpriteDraw`: the Codicon's distance
field (`build_atlas`) as a texture, `icon.wgsl` as its shader.
`show_lights` does the same for `Light`s (a sun, a bulb), in the editor
only. `show` is used by the
scene editor (`Editor::settle`) and by thumbnails of scenes that draw
nothing else.

## Thumbnails (`src/thumbnails/`, `okami-thumbnails`)

`okami-thumbnails <content> <out>` draws a 128-pixel picture of every
asset of a **built** content folder into `<out>/@thumbnails/`, for the
content browser (owner, 2026-12-07: "the content manager should have
small visual renders of all assets in an output folder"). VS Code's
content browser runs it whenever the folder it shows is built and its
thumbnails are older than the build (okami-vscode.md, the content
browser), however it was built. Scenes are drawn again by the project's
app (`OKAMI_THUMBNAILS`, okami-editor.md, Scene thumbnails) into
`@thumbnails/game/`, with the game's code (its brushes); VS Code takes a
scene's from there when it's there. `Item::for_key` names the pictures for both.

- **What:** `plan(content, out)` lists every asset: pictures (made small
  on the CPU, `picture_png`), every generator output as the build made it
  (the scene's or library's compiled redirect, `<file>#<gen.out>`),
  scenes, and glTF files (`.glb`/`.gltf`: kind `scene`, keyed by the
  compiled `.model`). An output is drawn by a `Preview` (`Preview::new_in`: the
  inspector's stand-in, a material on its domain's scene, a texture on a
  card, a mesh in clay); a scene by `SceneView` (`thumbnails/scene.rs`):
  its compiled entities loaded from `out` (`okami_content::load` through
  `ContentPort::loading_in` ports), **the engine's components only**
  (`okami_visual::register_components`; a game's skipped,
  `PrefabImporter::load_known`: owner's pick, "Engine parts only"),
  **nested scenes expanded** (a `PrefabInstance`'s scene, a glTF file's or a
  scene file's: kept as its port loads it, which blocks, so all are in
  with the scene's data; put in the world's asset section as
  `PrefabBackend`s, then `World::expand_prefabs`, as a game's database
  store does; a nested scene with a game's components fails to load and
  stays empty); a glTF file is drawn by `SceneView::model`: one entity
  with a `PrefabInstance` of it, so its default scene, as a scene naming it would
  place it. Seen through its own camera, else a three-quarter view
  framed on the meshes' world boxes (the prefabs' too; the entities'
  places if there's no mesh); lit by its own lights, else the material
  preview's key and fill (brighter), on the project's `clear_color` (`config/engine.toml`).
  Drawn at 256 pixels, made 128 (`small_png`).
- **Keys:** each asset's key is what it's drawn from (an output's shared
  file, named by what it computes; a picture's MD5; a scene's compiled
  files and the content manifest) plus `VERSION` (2 since prefabs are
  drawn: every thumbnail drawn again once); its file is
  `<md5 of the key>.png`, so only what changed is drawn again and the
  same asset twice is one picture. `index.json` (`Index { version, items:
  path → Item { key, file, kind } }`, kind `picture`, `texture`,
  `material`, `mesh` or `scene`); pictures nothing names are deleted.
- **Blocks** (`thumbnails/blocks.rs`): a `thumbnails` workstream,
  `AwaitThumbnail` (Begin: while a frame is out, waits for `Readback`, 5 s
  at most) → `Thumbnails` (Parallel: plans once, draws the asset at hand
  `FRAMES` = 6 times at time 1.0 and keeps the last, then clears its
  entities from the renderer's scene (a delta despawning them:
  `Preview::clear`) and begins the next; every stage's assets in **one
  registry**, since asset keys are a registry's) → `Repeat`; `render`
  (`add_render`). The main thread starts both and waits for `done`.
- Tests: `tests/thumbnails.rs` (static_mesh built, every kind indexed,
  128 × 128, the scene drawn, a second run draws nothing).

## Under Workstreams

The binary publishes its block engine (all its workstreams) when it
changes (owner, 2026-12-04: "have the engine of this helper process
displayed under workstreams"), on its stdout once the extension asks
(`DescribeEngine`, above): no socket, so `OKAMI_VSCODE` means nothing
to it (the extension doesn't pass it on). Its app name is `material
preview · <file>`; its session goes when it stops.

## Files

- `src/lib.rs`: `Preview` (`new(mail, content, path)`, `command`,
  `loaded()` (the `loaded` event), `reload_if_changed`, `reload`,
  `frame(time, &mut delta)`: the scene in a sim `World`, each frame the
  `RenderDelta` of what changed), `watch(content, path)`, `Command`,
  `Event`, `Output`, `Image::jpeg`. **`drawn`** builds what's shown: the
  file read, its outputs listed (`outputs_of`, file order), a
  `GeneratorBuild` (okami-asset: the textures the output reads baked
  first, the values set in Bindings for its parameters' defaults), then
  by kind: a material's graph (`made`: its texture defaults bound to the
  baked `@textures/<key>`, shared into the `LoadContext` with
  `Assets::add_shared`) compiled; a texture built and loaded
  (`Assets::built_texture`) for a card; a mesh built by its blocks
  (`GeneratorBuild::mesh_plan`; a viewed node's mesh by `build_node`, a
  number node shows the output's) made into a `Model` drawn with the clay
  material (static, or skinned on a chain: the joints its vertices name,
  up to its top).
- `src/app.rs`: `build` (the engine, its workstreams added and linked)
  and `App::run`; `src/blocks.rs`, `src/viewport.rs`: above.
- `src/assets.rs`: `Assets`: what content would do. What's previewed is
  built from the project's content folder (its functions, its pictures
  through `ContentPort::direct_in`, its baked textures from what the
  build shared), the preview's own materials (`content/preview.gen.toml`:
  `studio`, `floor`, `clay` (`material`, `skinned`), `card`, `label`)
  and font from `content/` here, loaded as
  `preview.gen.toml#<generator>.<output>`; meshes and skeletons made in
  code, each at a path of its own (`unique`: the registry hands back the
  live asset at a path in use); each `Loaded`
  mailed straight to the render workstream's `GpuUploader`, each dropped
  `Resource`'s `Release` too, through an `AssetMail` (a send function
  per kind: the block's forwarders, or `AssetMail::to_uploader`'s
  senders in the hand-stepped tests).
- `src/stage.rs`: the scenes (`Stage`) and the camera (`Orbit`):
  - **mesh:** our own material ball (a lathe: a base, a stem, a sphere;
    not Blender's asset, which isn't ours to ship) on a checker floor;
    a mesh output (`Model`) in its place, its foot on the floor, the
    camera back by its size;
  - **skinned:** a tube on a ten-joint chain, swaying (a tube output on
    a chain of its own joints and length);
  - **sprite:** one, straight on, filling the frame as a texture does
    (owner, 2026-12-27; it was a big one and three small tinted ones, for
    seeing blending; dragging doesn't turn it), no floor (an additive
    sprite on a light floor washes out);
  - **text:** two lines of Noto Sans;
  - **sky:** the material is the sky, the camera looks out (and turns)
    from the origin;
  - **texture:** a camera-facing sprite, a card (`card.material`: the
    texture sampled, unlit; `raw` 1 for a data texture, so its stored
    numbers show), sized to the texture's shape (`card_size`), as big as
    the frame (`CARDS` across: the camera just far enough that it fills
    it, owner: "have the texture occupy the full preview window"); a
    node's several textures in a square grid, each named under it (Noto
    Sans, `label.material`); the camera straight on, not turned. The
    cards are the preview's, not the stage's (`Cards` in lib.rs: made,
    changed or taken away by `Cards::show` after each bake, a material
    resource per card replaced in place).
  Every other scene has the studio sky (`studio.material`), a
  key and a fill light. `Orbit::home(domain)` is each domain's start
  (the stage is by `okami_asset::graph::Domain`).
- `src/vscode_link.rs`, `src/encode.rs`: the workstreams (above).
- `src/bin/okami-material-preview.rs`: the arguments, the logger,
  `app::build(..).run()`.
- `tests/preview.rs` (the `Preview` with a render workstream stepped by
  hand): each example project's material output per domain draws
  something; mesh outputs (cube, sphere, the tentacles' tube) stand in
  clay; the file's first output by default, another (any kind) by
  `show`; a texture is drawn the right way up and shape, and baked again
  for a value; the static_mesh project's textures draw, a data texture
  as stored; a texture's and a material's nodes; a material reading its
  file's texture draws it baked; a `set` changes the frame and `reset`
  restores it; a file changed to another structure (a parameter: another
  shader), broken (an `error`, the last good one kept) and to another
  domain (another scene) is drawn again.

## Hot reload

Every 250 ms `PreviewMaterial` compares the modified times of the file and
of every `*.function.toml`, `*.wgsl` and `*.gen.toml` in the content folder (what it
reads is the build's to say; they're few). A change builds it again and
mails the new `Loaded<Material>` under the **same key**
(`Assets::replace_material`): the uploader rebuilds the backend, so the
same `Resource` on the scene now draws the new shader. A new domain
removes the stage and builds the other one (and the camera goes home); a
mesh output builds its stage again each time. Values set in Bindings
build a texture or a mesh again (their values are built in). A build error is sent and
the last good one stays.

## Parameter values

Kept by name in `Preview::values` and given to the renderer each frame:
a material parameter on the scene's `MaterialValues`
(`set(&material, Param::<T>::new(name), v)`), a per-instance one (its
field starts with `i`, or it's in `instance_defaults`) on the drawn
entities' `InstanceValues`. They're the preview's only: nothing is
written to the file. They survive a reload; the inspector drops those
whose parameter is gone or changed type.

A texture's values aren't the renderer's: they're baked in. A `set` or
`reset` while a texture is shown marks it (`Preview::again`), and
`PreviewMaterial` builds it again in the same step
(`Preview::bake_if_asked`: a `GeneratorBuild` with the values), as new
textures (`gen:preview/texture-<n>`), mailed with each card's material
again; the old ones are released when dropped.
