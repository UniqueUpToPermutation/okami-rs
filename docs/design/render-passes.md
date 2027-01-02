# Design: kinds and passes (depth, shadows, entity IDs)

**Status:** built (2026-12-09: steps 1–4, see *Built so far*; depth
pre-pass and shadows later, their own design). The owner's decisions are under
*Decisions*; sections marked **Proposal** are the agent's; **Open** marks
questions for the owner. Continues [render-blocks.md](render-blocks.md)
(the renderer as blocks) and [materials.md](materials.md) (shaders made
from material graphs).

**Owner's brief (2026-12-09):** "Eventually, we want to be able to have
the subrenderers be able to do different passes (for example, depth
pre-pass, shadow, etc.)", and the scene editor should pick entities by
clicking them, through an **entity ID pass**: "if we had ID as a separate
pass, we wouldn't have to do it every frame. Just when the user clicks."

## Decisions (owner)

P1. **A kind is drawn by several passes** (depth pre-pass, shadows,
    entity IDs, later more), not only into the window.
P2. **Passes may look through different cameras** ("not all passes might
    not have the same camera"): a shadow pass looks from its light.
P3. **Picking is an entity ID pass, run only when asked** (a click), not
    a second target of the main pass drawn every frame.
P4. **A click picks the nearest thing only** (O1: no cycling through
    what's behind), **the entity that draws** (O2: no Alt-click for the
    parent), and **no hover highlight for now** (O3: later).
P5. **Every kind is a block with a sub-block per pass it takes part in**
    (2026-12-10: "Every subrenderer is a block and should create a
    subblock for every pass it supports"), not a pass block per pass
    drawing every kind: a kind decides what it does in a pass, and a kind
    that casts no shadows has no shadow sub-block. Built for shadows,
    then for the colour (was "main") and ID passes, 2026-12-10 (owner:
    "Call them color and id pass"; see "Built so far").

## Built so far

- **Step 1 (2026-12-09): kinds split from passes**, with only the main
  pass (§2). `SkyPrep`, `MeshPrep`, `SkinnedPrep`, `SpritePrep`,
  `TextPrep` (the old `*Pass` blocks, in `<kind>/prep.rs`) upload their
  instances and list their draws in a `DrawList` (tags `SKY_DRAWS` ..
  `TEXT_DRAWS`, `draws.rs`): recorded commands (pipeline with its
  material's key, bind groups from 1, buffers, draws), no group 0.
  `MainPass` (was `Compose`) binds the frame's globals at group 0 before
  each kind's list and replays it, in draw order, in one render pass.
  The render bundles are gone: a bundle fixes its targets' formats, and
  a list must be drawable into any pass's targets. **Every golden image
  unchanged.** §1 below describes the renderer before this step.
- **Step 2 (2026-12-09): the variants** (§3). As built, differing from §3:
  - **One module, three fragment entry points.** The compiler writes
    `fs_coverage` and `fs_id` beside `fs_main` in the same source (not a
    compile per variant), so they share `vs_main` by construction; a
    variant is a pipeline with another entry point. Both keep only what
    `discard` and the opacity need (a vec4 `color`'s alpha when there's
    no `opacity`: the compiler's rule).
  - **The cut-off is a pipeline constant**, `override okami_cutoff`: the
    shader doesn't know its material's blend, the pipeline does (0.5
    blended, 0 opaque).
  - **`entity` is the entity's index + 1** (its low 24 bits; the high byte says how much is drawn while it fades, lod.md §6), not an index into a table of
    the frame's drawn entities: the prep blocks run side by side and
    would need one shared table, while the render world mirrors the sim's
    ids (one id space), so the ID pass maps an index back through it
    (step 3).
  - **Variant pipelines are made on first use** in `Pipelines`, the
    uploader's cached pipelines per (shader, blend, culling), so shared
    by the materials drawn alike; a `DrawList` holds them and
    `replay(pass, variant)` picks. The sky has none.
  - Generator files' importer `VERSION` 2: built content rebuilds its
    shaders with the variants.
  - Tests: `material_wgsl` validates the variants of every domain and
    checks what they keep; a GPU test (`shader.rs`) builds every
    variant's pipeline, opaque and blended. Golden images unchanged.
- **Step 3 (2026-12-09): `IdPass` and its readback** (§4). As built:
  - Beside `MainPass` in Parallel, always there (nothing to do without
    a request). Inbox `requests: Inbox<PickRequest>` (tag `PICK`),
    outbox `picked: Outbox<Picked>` (tag `PICKED`); requests wait while
    there's no frame.
  - **Answered in the same step**, not a frame later: the copies are
    mapped and waited for in the step (a few milliseconds, only when
    asked), so the answer goes out with the frame that drew it.
  - `Picked` carries the square it read (`IdRegion`, clipped to the
    target), besides the nearest entity: the example draws the whole ID
    image through it.
  - The render workstream steps only when a delta arrives: an asker
    mails an (empty) delta with its request. Step 4's editor will.
  - A material's own opacity decides what's there: the example's glass
    is opaque only edge-on, so its edges pick it and its faint middle
    picks what's behind.
  - Example `id_pass` (okami-visual): its picture and its ID image
    (`id_pass.ids.png`, entities coloured by first appearance) as golden
    images; picks of each kind, a cut-out gap, a glow's faint edge, the
    glass, nothing.
- **Step 4 (2026-12-09): picking in the scene editor** (§4). As built:
  - A left press off the gizmo that moves under 4 px is a click; the view
    doesn't turn until it moves further (then by all it moved).
  - `EditScene` mails the `PickRequest` just before the next frame's
    delta; the renderer takes it in the step that delta wakes, or the next
    (a waiting Begin raises only its own inbox's budget), so a frame later
    at most. The `Picked` is turned into the file's entity (up through
    `Parent`s), selected, and said as `picked { entity }`.
  - The extension selects it as a Scene panel click does
    (`sceneEditor.onDidPick`; the panel reveals it). A click on nothing
    deselects; the panel's highlight stays (VS Code's tree view can't
    select nothing).
  - Tested in okami-examples' editor test (one session per process): the
    cube picked, nothing, a nudge still a click, a drag not.

## 1. Today (before step 1)

Each kind's pass block (`SkyPass`, `MeshPass`, `SkinnedPass`,
`SpritePass`, `TextPass`) does two jobs in one `process`:

1. **What to draw** (the kind): query the scene for its entities, skip
   those whose assets have no backend yet, build each instance (model
   matrix, colour, the material's instance values; joint matrices for a
   skinned mesh; glyphs for text), batch them by shader, material and
   mesh, and upload the instance buffers (`InstanceBatches`).
2. **How and where to draw it** (the pass): pick each batch's pipeline
   (the material's one shader), bind the frame's globals (the camera) at
   group 0 and record a `RenderBundle` for the main target's formats.

`Compose` plays the five bundles in draw order into the window or an
offscreen texture.

A second pass of any kind needs step 1 exactly as it is and a different
step 2. Doing both again per pass would repeat the gathering and the
uploads once per pass and kind.

## 2. Kinds and passes (Proposal)

Split the two jobs into two kinds of block:

```
render  (phased, with an ECS)
├─ begin     RenderBegin            (as now: deltas, target, uploader)
├─ parallel  RenderParallel
│   ├─ database load
│   ├─ frame          Frame         globals of the main camera, target size  ──▶ FrameInfo
│   ├─ mesh prep      MeshPrep      ┐ each: its queries, its backends
│   ├─ skinned prep   SkinnedPrep   │ ──▶ Out<DrawList<Kind>>: batches and
│   ├─ sprite prep    SpritePrep    │     instance buffers, on the GPU,
│   ├─ text prep      TextPrep      ┘     true for every camera
│   ├─ main pass      MainPass      the draw lists + the sky → bundles → the target
│   ├─ id pass        IdPass        (only when asked) the draw lists → R32Uint → Picked
│   ├─ (later) depth  DepthPrePass  the draw lists → the depth buffer, before MainPass
│   ├─ (later) shadow ShadowPass    the draw lists, per light → shadow maps ──▶ MainPass
│   └─ database store
└─ end       Repeat
```

- **A kind block** (`MeshPrep`, …) does step 1 once per frame and
  outputs a `DrawList`: the batches (shader, material, mesh, instance
  range) and the buffers they draw from. Nothing in it depends on a
  camera: model matrices are object → world.
- **A pass block** does step 2 for every kind it draws: its **camera**
  (its own globals at group 0; P2), its **targets** (formats, clears),
  each material's **variant** for this pass (§3), and what follows from
  its camera: **culling** (instances outside its view skipped) and, if it
  draws blended things, **sorting** back to front. It records one bundle
  per kind (on the pool, as now) and plays them in its render pass.
- **Passes are linked by what they make and use**, as blocks are: the
  shadow pass's maps are an input of the main pass, the depth pre-pass's
  depth buffer too, the ID pass's image goes to its readback. Those links
  are the frame graph, shown in VS Code's workstream view like everything
  else. A pass with nothing to do (no click; no shadow-casting light)
  records nothing.
- **The sky** stays the main pass's own (it has no instances, and isn't
  pickable, shadowed or pre-passed).
- **Adding a pass** is one block that draws every kind; **adding a kind**
  is one prep block that every pass draws.
- `Compose` becomes `MainPass` (the bundles of the kinds and the sky, in
  draw order, into the target, as now). `Passes` (which kinds a render
  workstream has) stays, and gains which passes.

**Camera-dependent details** belong to the pass: a camera-facing sprite
turns towards the camera of the pass drawing it. For shadows that's the
light; a shadow of what the player sees needs a "facing camera" apart
from the projection camera. Settled when shadows come (§6).

## 3. Shader variants (Proposal)

Every pass must put every vertex where the main pass puts it (a vertex
graph's `offset`, skinning, billboarding), or its image won't line up
with the picture. So the variants come from the **same material graph**,
compiled per variant, sharing the vertex stage:

| Variant | Vertex stage | Fragment stage | Used by |
|---|---|---|---|
| **main** | as now | as now: `color`, `opacity`, `discard`, `normal`, lighting | `MainPass` |
| **coverage** | the same | only what decides whether the fragment is there: `discard`, and for a blended material `opacity` below a cut-off (0.5) discards; none at all when the material can't discard and is opaque | depth pre-pass, shadows |
| **id** | the same | coverage, then `@location(0) u32`: the instance's `entity` | `IdPass` |

- The compiler is one block per node already (material-blocks.md): a
  variant compiles only what reaches the outputs it keeps, so the
  coverage and ID fragments are small.
- `build_shader(kind, variant)` composes it (the kind's prelude, the
  variant's outputs); the uploader's pipeline cache is keyed by (shader,
  blend, double-sided, **variant**); variants are made when first asked
  for (the ID variant only once someone picks).
- Every kind's instance data gains **`entity: u32`**: an index into the
  frame's table of drawn entities (the prep block's `Vec<Entity>`), so
  entity generations never reach a shader. 0 means nothing.

## 4. The ID pass and picking (Proposal)

- **Asking:** the editor workstream mails a `PickRequest { x, y,
  radius }` (frame pixels) to the render workstream (a tag, `PICK`). The
  editor draws only when something changed, so a request makes the next
  step draw.
- **Drawing:** `IdPass` runs only in a step with a request pending (P3):
  every kind's draw list with the **id** variant, through the main
  camera (the same globals as `MainPass`, so it lines up), into an
  `R32Uint` image the size of the target, with its own depth buffer, no
  blending (the cut-off makes transparent parts of sprites and text not
  there).
- **Reading back:** only the pixels around the click (a square of
  `radius`: thin things are hard to hit exactly), copied into a small
  buffer and mapped; the nearest non-zero ID to the click wins. It
  answers `Picked { entity: Option<Entity> }` by mail to the asker: one
  frame later, a few milliseconds offscreen.
- **In the editor:** a left click that moves less than 4 px before it's
  released picks (a drag still turns the view; a click on the gizmo still
  drags it, on the CPU as now). The picked entity is mapped to the file's
  entity (a nested scene's entity → its instance in this file) and said
  as `picked { entity }` (`okami_protocol::scene`); the extension selects
  it in the Scene panel and Properties, as a click there does. A click on
  nothing deselects.
- **Games** can use the same pass for "what's under the mouse".
- **How far away it is** (owner, 2027-01-01; okami-visual `src/depth.rs`): a
  `DepthRequest { x, y, radius, target, id }` (tag `DEPTH`) is answered by a
  `DepthRead { request, surface }` (tag `DEPTH_READ`): the `Surface` drawn
  nearest the pixel: its `entity`, its `point` in the world and its `distance`
  ahead of the camera. `id` is the asker's own (answers go to all who listen).
  - `IdPass` draws it: the same draws, whose depth buffer is then the picked
    picture's (the colour pass's has no blended things). Exact for any mesh, as
    drawn: cut-off parts aren't there.
  - **The whole depth buffer is copied** (WebGPU copies no part of one), and
    only for a `DepthRequest`; a click costs what it did. As each render pass
    leaves it: the next may clear it (a weapon's layer). The last that drew at
    the pixel counts, through the camera of its entity's layer.
  - **Waited for in the step**, as picks are: for a click or a key, not every
    frame. In the browser no answer can be waited for: `surface` is `None`.
  - **Later: the depth of some of the scene only** (owner: the large things, such as
    terrain, without the small). Hence a request of its own and not a field of
    `Picked`: it would say which (a field of `DepthRequest`), and its answer
    stay the same. `Picks` answers together only requests about the same picture
    (now the same target): which things would belong in that comparison, those
    of each drawn apart, each into a depth buffer of its own. For every frame
    (occlusion, say), a pass that leaves its depth on the GPU, not this.

## 5. Tests (Proposal)

- **Step 1 changes nothing on screen:** every golden image (okami-visual's
  per-block examples, okami-examples' scenes) is unchanged.
- **A per-block example for `IdPass`** (render-blocks.md V2): a scene of
  overlapping meshes, sprites and text, its ID image drawn as colours (a
  hash per entity) as a golden image.
- **The editor's test** clicks the cube and gets it; clicks a sprite's
  transparent corner and gets what's behind; clicks nothing and gets
  none.

- **Shadows (2026-12-10), the first pass split by kind (P5):** one
  directional light's cascaded shadow maps. The scene says which light
  casts (`Light.shadows`: the first directional one with it on); the
  project says how (`[shadows]` in `config/render.toml`, `ShadowSettings`, owner
  2026-12-10: "shadow cascades settings should be in the configuration,
  not in the light"): `distance` (how far from the camera, default 30),
  `cascades` (1 to `MAX_CASCADES` = 4, default 4) and `map_size` (default
  1024 since 2026-12-11, was 2048; Renderer Settings offers 512, 1024, 1536 and
  2048, `SHADOW_MAP_SIZES`; a file may say any from 256 to the GPU's limit), and
  `blend` (default 0.2, below). They reach `Frame` when the
  render workstream is built (`runtime::root(.., &RenderSettings)`; the
  scene editor and the examples' golden harness read the project's
  `config/render.toml` too). `Frame` owns the maps (one `Depth32Float`
  texture array, a layer per cascade), cuts the
  camera's view from its near plane to the shadow distance into slices
  (`shadow::splits`: between even and logarithmic lengths), and fits each
  with the light's orthographic camera over the sphere around the slice
  (`shadow::cascade`: a size that doesn't change as the camera turns,
  snapped to whole texels, reaching back the shadow distance for casters,
  a depth bias of two of its texels), uploads them, clears the layers in
  use, and hands a `ShadowTarget` (per cascade its layer and a group 0
  through it, with a 1×1 stand-in map: a texture can't be drawn into and
  read at once) in `FrameInfo::shadow`. The mesh kinds' shadow sub-blocks
  draw their list into every cascade (`Variant::Shadow`, coverage with a
  slope-scaled depth bias; a render pass per cascade, no culling per
  cascade yet) and provide `MESH_SHADOW` / `SKINNED_SHADOW`, which
  `HdrPasses` (then `ColorPass`) requests, so it draws after. Sprites, text and the sky have
  no shadow sub-block. Shaders read them through group 0 (`OkamiShadow` at
  binding 2: the cascades' matrices, far ends and biases; the array at 3;
  a comparison sampler at 4) with `okami_shadow(position)`: the cascade
  by the point's distance in front of the camera, 3×3 filtered samples,
  fading to lit over the last tenth of the distance. Near a cascade's far
  end (`blend`, the last fifth of each slice by default, 0 for none) it's
  mixed with the next one's, `ShadowUniform::blend_from` saying where that
  starts, so no line shows where a coarser map takes over; each map is
  fitted over the part of the slice before that blends into it too. Only
  there are two maps read (18 filtered samples instead of 9): on flat
  ground about 5 to 25% of the picture, by where the camera looks. The
  map rendering costs nothing more. The compiler's
  `okami_light_attenuation` multiplies it in for the light whose `shadow`
  flag is 1: **every lit material has shadows with no change.** Examples
  `shadow_pass` and `shadow_cascades` (golden with 4 cascades and with 1, and blending).

- **Colour and ID passes by kind (P5, 2026-12-10):** every kind is a
  renderer composite (`SkyRenderer`, `MeshRenderer`, `SkinnedRenderer`,
  `SpriteRenderer`, `TextRenderer`, `DebugRenderer`): its prep and a
  sub-block per pass, `<Kind>ColorPass` (all), `<Kind>IdPass` (meshes,
  skinned meshes, sprites, text) and `<Kind>Shadow` (the mesh kinds),
  each linked from the prep's list by the renderer. The colour and ID
  sub-blocks record the list as a **render bundle** for their pass's
  formats (`PassBundle`, tags `<KIND>_COLOR` / `<KIND>_ID`), side by
  side; `ColorPass` (was `MainPass`) and `IdPass` only open their one
  render pass and play the bundles in draw order. A bundle, unlike a
  render pass of its own per kind, keeps one pass (no load and store of
  the image per kind) and lets the kinds record in parallel; the
  earlier reason against bundles (a bundle only plays into the formats
  it was recorded for) no longer holds, since each pass's sub-block
  records its own. The shadow sub-blocks still draw straight into the
  map, a render pass each: depth only, any order. `Picks` (new) takes
  the pick requests (tag `PICK`) and outputs them (`PICKS`), so the ID
  sub-blocks record only on a click. Every golden image unchanged.

## 6. Later passes (Proposal, for when they're built)

A project's own stack of passes, layers, sorted transparency and the depth
pre-pass are designed in [render-stack.md](render-stack.md).

- **Depth pre-pass:** the coverage variant of every opaque batch into
  the depth buffer before `MainPass`, which then tests `Equal` (or
  `LessEqual`) without writing depth: expensive fragment shaders run once
  per pixel.
- **Shadows, further** (one directional light's cascades built, above):
  culling each cascade's draws, blending across a cascade's edge, point lights (six faces or a cube
  map), several casting lights (an atlas), sprites casting (a shadow
  sub-block facing them to the light).

## 7. Build order (Proposal)

1. **Split kinds from passes**, with only `MainPass`: the prep blocks,
   `DrawList`, `MainPass` from `Compose`. Golden images unchanged.
2. **Variants:** `build_shader(kind, variant)`, the compiler's coverage
   and ID outputs, the pipeline cache's variant key, `entity` in every
   kind's instances.
3. **`IdPass` and its readback**, with its example and golden image.
4. **Picking in the scene editor:** click vs. drag, `PickRequest`, the
   `picked` event, the extension selecting it.
5. Later: depth pre-pass; shadows (their own design).

## Answered (owner, 2026-12-09)

O1. **Several things under the click** (clicking again picks the next
    one behind)? **No.**
O2. **Alt-click picks the parent?** **No.**
O3. **Hover highlight** (the entity under the pointer outlined)?
    **Later** (then: an ID pass per pointer move, throttled, or the ID as
    a second target of the main pass in the editor).
