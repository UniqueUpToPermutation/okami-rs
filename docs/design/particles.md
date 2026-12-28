# Particles

Step 1 built, 2026-12-27: a basic particle system, moved by a compute shader.

## Owner's brief (2026-12-27)

"Could we build something such that a compute shader updates the particles?" Then, on scrubbing them on the timeline:
"Too complicated, we can just live with the fact that we can't scrub a particle system for now. Can we throw together a
basic particle system then?"

## How it works

- **The scene has only the emitter**, a component, `ParticleEmitter` (okami-visual `src/particles/`). So it's in prefabs,
  Properties and animation tracks like any other, and it alone is sent: to the renderer, and to other players if it's shared.
- **The particles are the renderer's**, on the GPU. Only a picture: the game can't read them, they meet nothing, and going
  back in time doesn't move them back (they stand still until time is past where it was).
- **`ParticlePrep`** counts the births (`rate` a second, `burst` once, when the emitter appears) and gives them the next slots of
  a ring in the emitter's buffer, the oldest particles'. The ring is big enough for the rate and the longest life, so there's no
  list of free slots, and drawing it from the oldest on costs nothing. At most `MAX_PARTICLES` (65536) an emitter.
- **`step.wgsl`**, one compute pass a frame: the newborn set up (a stream's spread through the frame and along the emitter's way, so a
  fast one leaves no clumps), the rest moved (`gravity`, `turbulence`, `drag`), and each written **as a sprite's instance**
  (`SpriteIn`). So the sprite pipelines draw them: any material of domain `sprite` works, and there's no new shader kind.
- Their randomness comes from each one's number and its emitter's seed, so a run is the same each time (the golden image).
- **`turbulence`** is an ABC flow at two sizes, pushing neighbours alike: it goes round and gathers nothing.
- They're born in the entity's space (up its +Y, by its scale) and move in the world's.
- A click on one picks its emitter.

```toml
[[entity]]
name = "embers"
[entity.ParticleEmitter]
material = "#glow.material"     # domain = "sprite", blend = "additive"
rate = 90.0
lifetime = [1.5, 3.0]
speed = [0.3, 0.9]
spread = 40.0                   # degrees from up
turbulence = 2.5
size = [0.09, 0.02]             # at birth, at death
color = [1.0, 0.7, 0.25, 1.0]
end_color = [1.0, 0.1, 0.0, 0.0]
```

A one-off (a pickup, an explosion): an entity with a `burst` and `rate = 0`, removed after its `lifetime`. To end a stream softly, set
its `rate` to 0 first: removing the entity removes its particles.

## What it doesn't do

- **No scrubbing** on the timeline (owner). In the editor they move while the scene plays (▶), not while it's edited: time stands
  still there.
- **Blended ones aren't sorted** within an emitter (oldest first); emitters are, back to front. Particles draw after all sprites
  and before text. Additive and cut-out ones need no order.
- **Not culled**, no shadows, no collisions.
- They move once a frame by its length (at most 0.1 s), so `turbulence` differs a little with the frame rate.
- An emitter whose `rate` or `lifetime` grows past its slots, or whose material changes to one with other parameters, begins again.

## Later, maybe

A preview while editing and the emitter's shape drawn; a behaviour node that fires a burst; sorting on the GPU; custom motion as a WGSL
function; sprite sheets, spin; bounds to cull by.
