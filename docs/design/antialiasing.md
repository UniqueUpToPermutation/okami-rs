# Design: antialiasing

Status: **built** (2027-01-01): FXAA and MSAA. TAA isn't (§5).

The owner: "add FXAA and also please add an option for MSAA", then "add MSAA 2 and 8 with the fallback".

## 1. The setting

```toml
# config/render.toml
[antialiasing]
mode = "msaa"     # "none" (as left out), "fxaa" or "msaa"
samples = 4       # with "msaa": 2, 4 (as left out) or 8 samples a pixel
```

- One of `RenderOptions`' tables, so a [profile](profiles.md) can set it (`[antialiasing]` in `config/profiles/render/low.toml`), each view has its
  scene's, and it changes while the renderer runs (Renderer Settings in VS Code shows it at once).
- **One choice, not two switches**: with MSAA the outlines are smooth already, and FXAA over them only softens. TAA would be a fourth.
- **Off unless asked for**: pictures stay as they were.

| | FXAA | MSAA |
|---|---|---|
| Smooths | every edge in the picture, textures' and highlights' too | the outlines of geometry |
| Softens | small detail a little | nothing |
| Misses | posts thinner than a pixel still break up | cut-outs (`discard`), highlights, edges in textures |
| Costs | two fullscreen passes, 8 bytes a pixel (16 if nothing else came after tone mapping) | 12 bytes a pixel for each sample (at 1080p 50 MB with 2, 100 with 4, 200 with 8), 16 with a weapon layer under effects; bandwidth |

## 2. FXAA

`Fxaa`, a block after `TonemapPass` and before the effects marked `after_tonemap`: film grain isn't edges, and a HUD (passes after `post`) and
the gizmo are drawn later and stay sharp. It needs the screen's colours, so a view with it has `FrameView::display`: tone mapping leaves the
target to `Present`.

The picture there is linear; how bright a pixel *looks* is the square root of its light (`luma` in `fxaa.wgsl`), or edges in the dark would be
missed. The blending itself is of linear colours, as it should be.

## 3. MSAA

Not a block: the passes before `post` are drawn with several samples a pixel (`HdrPasses`' `Multisampled`), brought together (resolved) by the GPU
at the end of their last render pass. Everything later sees the image it always did.

- **2, 4 or 8 samples** (`samples`; another number is refused, as an unknown mode is). WebGPU promises only 4. Natively `Gpu` asks for the
  feature that allows what the GPU itself can do (`TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`), and `SampleCounts` knows which of them both the
  picture and its depth can have.
- **Where the GPU hasn't got it, the next lower it has**, said once in the log: 8 is drawn with 4. Below 2 there's nothing, so 2 is drawn with 4:
  smoother than asked for rather than jagged. In the browser it's always 4. `FrameView::samples` is what a view really has.
- **A pipeline per number of samples.** `Pipelines::get(variant, samples)` makes each the first time something is drawn with it, as it
  does the other variants: a project without MSAA pays nothing, one with it compiles a little more when a material is first seen.
- **A bundle plays only into what it was recorded for**, and what's after `post` has one sample. Which that is goes by layer and by what is
  drawn (`FrameInfo::samples`, `debug_samples`, from the stack's `AfterPost`): a layer has one opaque and one blended pass at most, so each has
  one answer.
- **Depth.** Effects and passes after `post` read one depth a pixel. Where a view has such a reader, `MergeDepth` takes each pixel's first sample (not an
  average: between a wall and the sky there's nothing). Layers that clear the depth (a weapon's) are stamped over it from buffers with as many samples too.
- Picking and shadow maps have one sample as before.
- **Tested** on a software GPU that only has 4: the golden image is of 4, and 2 and 8 fall back there. On a GPU that has them, the `antialiasing`
  example's `more_samples_are_smoother` compares the real thing.

## 4. What it doesn't do well

- **A very bright thing against a dark one keeps its stairs with MSAA**: samples are averaged as light, before tone mapping, so a pixel a quarter
  covered by something 20 times too bright is still white. A resolve that weighs samples by how bright they'll look would mend it.
- **Fog on an edge with MSAA** goes by one sample's distance: the edge pixels of something near, before something far, are fogged as one or the other.
- **Cut-outs with MSAA** (leaves, fences in a texture) keep their stairs. Alpha to coverage would mend it: the material compiler would have to give
  the opacity out instead of a `discard`.

## 5. TAA (not built)

Needs what okami hasn't got: a projection moved by part of a pixel each frame (but not for picking, the HUD or the gizmo), the last picture kept
per target, and where everything was the frame before (transforms, joints, a material's own vertex offsets). The editor draws only when
something changes, and would have to go on for some frames until the picture settles.
