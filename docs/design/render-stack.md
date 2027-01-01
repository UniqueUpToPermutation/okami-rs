# Design: the render stack (layers, passes, transparency)

**Status:** steps 1 to 5 built (2026-12-30: sorted transparency, §4; the
stack as settings, §2 and §5; layers and their cameras, §3; passes after
`post`, §5; post-processing, §5); depth passes a draft. What the owner decided is
under *Decisions*; the rest is the agent's **proposal**, and **Open** marks
questions left. Continues [render-passes.md](render-passes.md) (kinds and
passes) and [visibility.md](visibility.md) (frustums).

**Owner's brief (2026-12-30):** depth, colour, transparent and post-process
passes; "we should be able to define a stack of passes on a project level.
And each pass should specify how it interacts with the pass below it (e.g.,
clear depth)." The example is a first-person shooter: the weapon drawn over
the scene "without fear of it clipping into the environment", and a HUD after
post-processing.

## Decisions (owner, 2026-12-30)

S1. **A project defines a stack of passes**, each saying what it does with
    the picture and depth below it.
S2. **Transparent things have a pass of their own**, drawn back to front;
    particles are drawn there.
S3. **Which layers cast shadows is a setting.** The weapon needn't.
S4. **The editor's orbit view draws the full stack**, as the game does.
S5. **Each kind gives its transparent draws to one sorting block**, with
    their boxes and centres. They're given as records rather than callbacks,
    and sorted by the box's centre (§4).
S6. **Post-processing is the scene's, not the project's**: a component on an
    entity, which "a standard prefab that sets the post processing stack"
    carries. The project only says where in the stack it happens.
S7. **That prefab is a child of the camera**, so each camera has its own (§5).

## 1. Before

- The order is fixed in code: shadow maps, `ColorPass` (one render pass:
  sky, meshes, skinned meshes, sprites, particles, text, debug drawing),
  `TonemapPass`. `IdPass` runs beside them on a click.
- Every material kind but the sky has a depth-only variant
  (`Variant::Coverage`). Shadows use the same shader entry point; nothing
  draws a depth pre-pass.
- **Transparency is sorted within a kind only.** Sprites and particle
  emitters go back to front; blended meshes and text aren't sorted. Kinds are then drawn
  one after another, so a glass mesh is drawn before an opaque skinned mesh.
  Glass writes no depth, so a character behind it paints over it.
- A sprite seen by several views is sorted for the first of them only.

## 2. Layers and passes

Two separate things:

- A **layer** says *which entities*: `scene`, `weapon`, `hud`.
- A **pass** says *what is done*: draw a layer's depth, colour or
  transparent things, or work on the whole picture.

"Scene colour" and "weapon colour" are the same pass type on two layers.

```toml
# config/render.toml
layers = ["scene", "weapon", "hud"]   # the first: entities that name none
passes = [
  { type = "depth",       layer = "scene",  depth = "clear" },
  { type = "color",       layer = "scene",  color = "clear" },
  { type = "transparent", layer = "scene" },
  { type = "color",       layer = "weapon", depth = "clear" },
  { type = "transparent", layer = "weapon" },
  { type = "post" },
  { type = "transparent", layer = "hud",    depth = "clear" },
]

[shadows]
layers = ["scene"]                    # who casts (S3)
```

| Type | Draws | Fields |
|---|---|---|
| `depth` | the layer's opaque things, depth only | `layer`, `depth` |
| `color` | the layer's opaque things (cut-outs too) | `layer`, `color`, `depth` |
| `transparent` | the layer's blended things, back to front (§4) | `layer`, `color`, `depth` |
| `post` | the camera's post-processing, ending in tone mapping (§5) | none (S6) |

- `color` and `depth` are `"keep"` (the default) or `"clear"`. The first
  pass that uses either always clears it.
- **The sky** belongs to the pass that clears the colour: it's the
  background, as `clear_color` is.
- **Left out, the stack is** `color`, `transparent`, `post` over one
  layer, `scene`: today's picture, but for the sorting.
- **At most 16 layers** (`MAX_LAYERS`), none without a name.
- `shadows.layers` left out: only the first layer casts; `[]`: none does. It
  can change while the scene editor shows the project; `layers` and `passes`
  can't (§5).
- **Shadow maps aren't in the stack.** They are drawn per light and cascade,
  not per layer of the picture, always before it.

### Putting an entity in a layer

```toml
[[entity]]
name = "rifle"
[entity.Layer]
name = "weapon"
```

- `Layer` is **inherited** by children, the nearest one winning, as `Hidden`
  is: tagging a weapon's root covers its glTF parts and muzzle flash. An
  entity is in exactly one layer.
- It holds the **name**, not a bit. The sim reads scene files and knows
  nothing of the renderer's settings (it may run without a renderer), so the
  renderer resolves the name. `View::target` is a name for the same reason.
- It joins `RenderSet`, so it can change while the game runs.

### Mistakes in a stack

Checked when the settings are read: an unknown layer, type or field, two
`post`s, a `color = "clear"` after `post` (it would throw the picture away), a pass listed twice for a layer, a `transparent` before its own
layer's `color`. At start that is a configuration error; while the scene
editor is showing the project, the stack it has stays and the error is
reported. What isn't built yet (`depth` passes) is
refused the same way, saying so. A layer no pass draws is a
warning. An entity naming a layer that doesn't exist is drawn in the first
one, with a warning once per name. Never a panic. A stack without `post`
gets one at the end, since something must bring HDR to the target.

## 3. Cameras and visibility

A layer is drawn through one camera, whatever passes draw it: its depth and
colour passes must agree. By default that's the view's camera. Another is an
entity with a `Camera` and a `LayerCamera`:

```toml
[entity.Camera]
fov_y = 0.9
near = 0.01
[entity.LayerCamera]
layer = "weapon"
place = "view"      # or "entity"
```

- **`place = "view"`**: only the lens is this camera's; it stands where the
  view's camera stands. For weapons.
- **`place = "entity"`**: it stands where its entity does. For HUDs, usually
  orthographic.
- It's in the scene, not the project's settings, so a game can animate it
  (aiming down sights narrows the weapon's `fov_y`).
- A camera with a `LayerCamera` is never the scene's camera: `active_views`
  and `looked_through` pass over it. `exposure`, `tonemap`, `gamma` and
  the post-processing come from the view's camera only.
- A layer whose camera is `place = "entity"` receives no shadows: cascades
  are chosen by distance from the view's camera, which means nothing there.
  A `place = "view"` layer receives them as the scene does.

**Layers are frustums.** `FrameInfo::frustums` is, per view, one per
layer that something in its scene names (the first layer's always), then the
cascades; each `FrustumInfo` with its layers' bits, its view matrix and its
group 0. A layer no pass draws gets none. `Visibility` clears an
entity's bit in every frustum not of its layer, and in the cascades' unless
its layer casts (S3). The instance sections and
`DrawList::replay(.., frustum)` then work per layer unchanged. Two layers
through the same camera share one walk of the tree. Bundles (`PassBundle`)
and blended runs are kept by frustum, so a pass picks its layer's.

`MAX_FRUSTUMS` is 64: with three layers and four cascades a view takes
seven, so nine views fit at once. Layers with nothing in a scene take none.

**The orbit view (S4)** replaces the view's camera, so:

- the scene and the weapon are seen from the orbit camera; the weapon is at
  its place in the world but shows through walls, as its pass clears depth;
- the HUD stays fixed to the viewport;
- picking plays the same stack: `IdPass` goes through the layers in order,
  each through its own camera and clearing depth where the stack does, so
  what's seen on top is what's picked;
- the gizmo, outlines and icons use the camera of the selected entity's
  layer. The tools that work on the CPU don't: painting grids and geometry
  edit look through the scene's camera, so they're off in a layer with another
  lens. The *Culling bounds* visualizer draws every box through it too.

## 4. Transparency

```
mesh prep ─▶ MeshTransparent ─┐
skinned ... SkinnedTransparent ┤
sprites ... SpriteTransparent ─┼─▶ TransparentSort ─▶ a bundle per view and pass
particles . ParticleTransparent┤
text ...... TextTransparent ───┘
```

Each kind keeps a sub-block per pass (render-passes.md P5). For transparency
it hands over records instead of recording a bundle, because a bundle can't
be interleaved with another kind's.

```rust
struct TransparentDraws {
    batches: Vec<BlendedBatch>,     // what each needs bound, and its geometry
    views: Vec<Vec<BlendedRun>>,    // by view, the farthest first
}
struct BlendedRun {
    frustum: usize,
    depth: f32,                     // in front of that camera
    batch: usize,
    instances: Range<u32>,
}
```

**What's sorted as one** is a mesh, a skinned mesh, a sprite, a text (all its
glyphs) or a particle emitter (two draws when its ring wraps). Its place is
the middle of the box it's culled by, worked out by its kind from the same
transform it's drawn with, not read from `BoundsTree`: the tree's boxes are
enlarged, so the order would depend on how a thing moved. Emitters have no
box on the CPU and use their place. The box itself needn't travel further:
the kind turns it into a depth per camera.

A run holds as many instances as are equally far and share a batch, so a
text's glyphs, or a flat scene's sprites, are one.

**Why records, not callbacks:**

- the sorter can see that neighbours share a batch and draw them together;
- a list of closures of different types needs a `Box<dyn Fn>` each, which
  usually allocates per object per frame, and each must own what it draws
  with, as it outlives the block that made it. Records reuse one `Vec`;
- plain data can be checked in a test and shown in VS Code.

**The order**, per frustum:

1. Distance along the camera's forward axis, farthest first, less
   `sort_offset`. Not the distance to the eye: this one is right for things
   facing the camera and for orthographic cameras, and is what sprites and
   emitters use today.
2. Ties: the kinds' order as before (meshes, skinned, sprites, particles,
   text), then batch, then the order the entities are kept in. A flat 2D
   scene is all ties, so it stays as it was and never flickers.

**Batching survives.** `InstanceBatches` keeps a section per frustum grouped
by batch, for shadows and IDs, which don't mind the order. After them it
writes what each camera sees of the blended ones once more, back to front. So
`TransparentSort` only merges stretches that are sorted already (a stable
sort by depth, which leaves ties in the kinds' order by itself), and
neighbours of one batch are neighbours in the buffer: one instanced draw.

**`SortOffset { towards_camera }`**, a component, moves an entity towards the
camera for sorting only, in world units (below 0: drawn earlier): for a large water plane, whose centre says little.

**What sorting whole things can't do:** two transparent things crossing each
other, a mesh over itself (a glass's front and back), particles of two
overlapping emitters. A box's nearest or farthest corner would only fail in
other cases. Order-independent transparency would solve them, and could
replace `TransparentSort` with the kinds unchanged but for shader outputs.

## 5. Drawing the stack

```
render parallel
├─ frame setup, bounds tree, visibility culling
├─ a renderer per kind: "mesh prep", "mesh shadow pass", "mesh color pass", ...
├─ "scene color pass", "scene transparent pass", ...   one block per pass: its bundles, its clears
├─ draw hdr passes     plays those before tone mapping
├─ post effects (hdr)  the camera's effects, over light
├─ tone mapping
├─ fxaa                its edges smoothed, if the settings ask (antialiasing.md)
├─ post effects (after tone mapping)   its effects over the screen's colours
├─ draw display passes plays the passes after it, and on-top debug drawing
└─ present
```

- **One block per pass of the stack** (`ColorPass`, `TransparentPass`), made
  from the settings when the workstream is built and linked by handle, so VS
  Code's graph shows the project's stack.
- **Read once, at start**, as `vsync` is. The draft had a new stack rebuild
  the running workstream; it can't: building an ECS workstream borrows its
  world, which panics while a step on another thread has it. The scene editor
  says to close and reopen the project's scenes instead.
- **Few GPU render passes.** A tile-based GPU (phones, Apple's) writes its
  tiles out and reads them back between render passes. So the pass blocks
  only gather bundles, and one block plays a run of them in one render pass,
  beginning another only where something is cleared. The default stack stays
  one render pass, as now.
- A pass with nothing to draw costs nothing; its clear moves to the next.

**After tone mapping.** Material pipelines are made for `HDR_FORMAT` only.
Rather than a second set for the target's format, tone mapping writes into a
second image in `HDR_FORMAT` holding screen colours (0..1, linear), passes
draw into that (`DisplayPasses`), and `Present` copies it to the target,
encoding sRGB if the target doesn't. HUD colours come out as authored,
untouched by exposure, `gamma` and bloom.

- It's decided per view and frame (`FrameView::display`): where nothing in
  the scene is in a layer drawn after `post`, tone mapping writes to the
  target as without such passes, and the second image isn't made.
- The depth buffer is the one the passes before used: `depth = "keep"` after
  `post` still means what's in front of the scene.
- The sky is never drawn after `post`, even if nothing comes before it.

**Debug drawing** isn't listed in a stack. It's a scene's first layer's
unless it says another (`DebugDraw::layer(scene, "weapon")`). Depth-tested
drawing comes after its layer's last pass, while that depth is there; on-top
drawing (the gizmo) after the last geometry pass, over weapon and HUD (after
`post` too, so its colours aren't tone mapped then). So a
kind of its own records two bundles (`DebugBundles`).

**Post-processing** (S6, S7) is a component on an entity under the camera,
usually from a prefab placed there:

```toml
[[entity]]
name = "camera"
[entity.Camera]

[[entity]]
name = "post"
parent = "camera"
[entity.PrefabInstance]
prefab = "prefabs/post.prefab.toml"
```

```toml
# prefabs/post.prefab.toml
[[entity]]
name = "post"
[entity.PostProcess]
effects = [                      # in order
  { material = "post/fog.material.toml#fog.material", values = { density = 0.05 } },
  { material = "post/vignette.material.toml#vignette.material", after_tonemap = true },
]
```

- A view uses the **nearest `PostProcess` under its camera** (the camera's
  own, else the least deep under it, the first of those); another is ignored
  with a warning. One under a second camera is that one's; a hidden
  one doesn't count, which switches it off. None: tone mapping only. Two cameras can so differ, and a
  prefab made for many scenes is changed in one place.
- `exposure`, `tonemap` and `gamma` stay on the `Camera`. Tone mapping comes
  after the effects, but for those marked `after_tonemap`: before it they see
  light, after it screen colours.
- An effect is a full-screen triangle with a material of a new domain,
  `post`, whose graph reads the picture so far: the ops `picture` (its
  colour at a `uv`) and `picture_distance` (how far in front of the camera
  what's there is), the inputs `screen_uv`, `world_position`, `view_dir` and
  `texture_size`; in WGSL functions `okami_picture(uv)` and the like
  (okami-visual `post/prelude.wgsl`). Refused in any other domain.
- Its `per = "instance"` parameters are the effect's own, set in `values`; an
  `InstanceValues` on the same entity goes over them (a game fading the fog).
- **The two images take turns** (`PostEffects`, twice in the graph): each
  effect reads one and draws into the other. No effects: no second image, no
  copy. An effect whose material isn't loaded, or isn't `post`, is left out.
- A view with effects draws what's on top (the gizmo) after them and after
  tone mapping (`FrameView::display`), so they don't fog it. A HUD in passes
  after `post` isn't touched either.
- It's plain data in `RenderSet`: a game can change it while it runs, and
  prefab overrides work on it as on anything else.
- **One place in the stack**, after every layer before `post`. What should
  skip a weapon altogether waits for O4.
- **The orbit view** isn't the scene's camera: it takes the scene camera's
  `PostProcess`, as it takes its exposure and tone mapping.

**The depth effects read** is how far away what's *seen* is, though a weapon's
passes clear the depth (the owner, 2026-12-30: "can we have the second layer
use its own depth buffer?"). `HdrPasses` gives a pass that clears only the
depth another buffer, empty, and so keeps the scene's; when that layer is done
its depth is stamped into the scene's wherever it drew (`MergeDepth`), turned
from its own lens's into the scene's for the same distance. The scene reads
right all round the weapon, and the weapon as near as it is.

- `depth = "clear"` still says it all: no setting of its own.
- Only in a view whose depth is read afterwards: one with effects, or with
  something drawn by a pass after `post` that keeps the depth. It costs a depth
  buffer of the target's size and a fullscreen pass per such layer; the clear
  began a render pass anyway.
- Blended things (a muzzle flash) write no depth: they're fogged as what's
  behind them, as anywhere in the scene.

**Depth passes** draw the coverage variant of opaque things. The same
layer's `color` pass then tests `LessEqual` and writes no depth, if nothing
cleared it between: another pipeline per material, made on first use. Both
passes must compute the same position to the bit, so the compiler has to mark
`vs_main`'s position `@invariant`, which it doesn't today. Never in the
default stack: it saves shading where things overlap much, but costs drawing
everything twice, and tile-based GPUs often gain nothing.

## 6. Build order

Each step is usable alone and leaves the workspace's tests passing.

1. **Transparency** (§4; **built**), still in the fixed order: opaque kinds,
   then the sorted ones, in `ColorPass`'s one render pass. *Tests:* the order and merged runs as plain data; two views
   sorting differently; a golden example with glass in front of and behind a
   skinned mesh, sprites and particles between. Existing golden images may
   change where kinds overlap: each looked at.
2. **The stack as settings** (§2, §5; **built**) with one layer; the default stack
   gives step 1's images exactly.
3. **Layers and their cameras** (§3; **built**), shadow layers, picking, the gizmo.
   Golden example: a weapon inside a wall (`layers`). `Layer` as a drop-down in
   Properties, `layers` in Project Settings (which writes a new layer's two
   passes before `post`; their order is edited in the file).
4. **Passes after tone mapping** (§5; **built**): the second image and
   `present`. Golden example: a HUD whose colours don't change with exposure
   (`hud`). *After post*, a checkbox per layer in Project Settings.
5. **Post-processing** (§5; **built**): `PostProcess` and `post` materials.
   Golden examples: fog and a vignette (`post`, okami-visual), and a project
   whose effects are a prefab under the camera (okami-examples' `post`).
6. **Depth passes**, measured on a scene with heavy overlap before
   recommending them.

## Open

- **O1. A weapon's depth for later effects.** Built (2026-12-30): *The depth
  effects read* in §5. An effect comparing neighbours (ambient occlusion) may
  still darken the wall round a weapon, the two being close on the screen: O4.
- **O2. Clicks in the game** (`on_click`) are rays through the scene's
  camera in the collision world, so a HUD's buttons, seen through another,
  aren't hit. Proposal: a click tries the layers from the top down, each
  through its camera. The sim doesn't know the stack, so either `layers` moves
  to where both read it, or the renderer mails the order it draws them in;
  and a layer with another camera needs its hits kept to what's in it, or a
  HUD's ray would go on into the scene. Not built: the owner to decide.
- **O3. Hiding a layer in the editor.** With the full stack in the orbit view
  a HUD covers the scene being edited. Proposal: a menu of layers to hide in
  the viewport, saved nowhere.
- **O4. Effects on the scene only.** One `post` in the stack means fog can't
  come before the weapon and bloom after it. Proposal: a second `post` with a
  name (`{ type = "post", name = "scene" }`), which an effect may ask for.
- **O5. Wide blurs.** An effect is one full-size pass, so a glow reads as many
  places as it's wide: fine for a small one (`projects/post`), slow for a wide
  bloom or a good depth of field. Those want the picture made smaller, blurred
  and made larger again. Proposal: a `bloom` built into the renderer (an
  effect without a material), as every game wants the same one, rather than
  steps at several sizes in material files.
- **O6. Editing `effects` in Properties.** A list of tables, shown there as
  text that only the file edits. Proposal: rows like behaviours'.
