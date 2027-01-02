# Design: ambient occlusion (SSAO)

Status: **built** (2027-01-02). Not built: §6.

The owner: "I would like to add SSAO to the engine", and, of light it should darken, "I actually quite like it over the whole picture".

## 1. Setting it

```toml
# a scene
[entity.Ambient]
color = [0.7, 0.8, 1.0]
intensity = 0.3
occlusion_radius = 1.5      # how near things keep the light from each other, world units (1.5 left out); 0: not at all
occlusion_strength = 1.5    # 1: as dark as worked out; more: darker (1.5 left out)

# config/render.toml, or a render profile
[occlusion]
quality = "medium"          # "off", "low", "medium" (left out), "high"
```

- **How it looks is the scene's** (a radius fits a chessboard or a street), **what it costs the project's**, or a [profile](profiles.md)'s.
- **On in every scene with an `Ambient`**, whose radius may be 0. At first a scene had to ask, and the owner, setting only the quality, saw nothing:
  "I turned on SSAO to medium in the demos, but I can't see anything in the editor".
- **The radius left out fits a room or a street in metres.** A chessboard half a metre wide needs its own (`chess`).
- **Where it's off it costs nothing**: no depth pass, no images, one texel bound.
- **Nor does a scene with no mesh or ground in it**, as a 2D one of sprites: there's nothing to darken.
- No `Ambient`, no occlusion; one of `intensity = 0` will do.

## 2. What it darkens

All the light of a lit surface, the sun's too: `okami_occluded`, which the material compiler writes round what `fs_main` returns. A surface is lit if
its shader reads the lights or the ambient light; one that only glows, sprites and text among them, is left as it is.

Physically it's the ambient light alone that corners keep out; the sun has its shadows. It was built so first, and with the examples' faint ambient light
hardly showed in the sun. The owner prefers it over everything.

**In the surface's shader, not over the finished picture**: glass in front of a corner, a weapon in a layer of its own, a pixel at an edge with MSAA each ask for
themselves. What was measured counts only if it's of something as far away as what's drawn (2 %): else the pixels round it are asked, and if none is,
it's open. That check is what makes glass and weapons right.

## 3. How it goes

```text
Frame                     clears each asking view's occlusion depth; binds the result (group 0, binding 7)
├─ mesh occlusion depth   a kind's list, depth only (Variant::Coverage)     MESH_OCCLUSION
├─ skinned mesh ...                                                          SKINNED_OCCLUSION
└─ terrain ...                                                               TERRAIN_OCCLUSION
ambient occlusion         measured, smoothed across, smoothed down           OCCLUSION
HdrPasses                 the picture, as before, reading it
```

- **Measured by GTAO** (Jimenez et al. 2016): in 2 slices through the view direction, how high what's round a pixel rises on either side, 3 samples each; the
  light between the two horizons, weighed by the surface's angle, has a formula. Normals come from the depth. `high`: 3 slices of 4; `low`: as `medium`, at half the size each way.
- **Smoothed by 7 pixels each way**, only along the same surface: one over the distance is a straight line across a flat one.
- **Nothing is kept between frames**: no smears behind what moves, and picture tests always get the same picture. The price is a little less smoothness.
- **A depth pass of its own**, not the picture's depth: it's there before the picture is drawn, has one sample a pixel whatever the MSAA, and may be smaller.
- Fragment shaders only, so the browser can do it.
- At most a fifth of the picture's height is looked across, so it costs the same however near things come: close to a wall the radius is smaller.

## 4. What takes part

Opaque and cut-out static meshes, skinned meshes and terrain of the first layer. Not: glass, sprites, text, particles, ground cover (too thin to shade by:
noise), other layers. Those are drawn as open.

**What's fading** ([lod](lod.md) §6) is in the depth whole while more than half of it is drawn, then not at all (`okami_fade_at_once`). Dithered as in the
picture, a mesh full of holes took its neighbours' depths for its own shape and went grey.

## 5. Seeing it

*Ambient occlusion* in the Debugging tab: how open each pixel is, white to black, in the picture's place. A wireframe view has none.

The example `occlusion` (okami-visual) tests it against what it should be: beside a wall without end half the light is gone, a radius away none is; in each
quality, with MSAA, in the sun, through an orthographic lens. okami-visual's other examples have it off: each shows one thing. Nor do generators' previews have it: a mesh there is of any size.

## 6. Not built, not measured

- **What it costs on a real GPU**: only ever run on a software renderer so far.
- A share of the sun's light to leave alone, if it's too much somewhere.
- Smoothing over frames, which TAA would bring; light bouncing (GTAO's colour, SSGI).
