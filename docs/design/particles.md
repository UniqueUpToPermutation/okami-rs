# Particles

Built: a basic particle system, moved by a compute shader (2026-12-27); effects as assets, their motion in WGSL (2026-12-28, step 1
of *Effects as assets* below); tracks over a particle's life, edited in the Timeline (2026-12-31).

## Owner's brief (2026-12-27)

"Could we build something such that a compute shader updates the particles?" Then, on scrubbing them on the timeline:
"Too complicated, we can just live with the fact that we can't scrub a particle system for now. Can we throw together a
basic particle system then?"

2026-12-28: "I think we should now add particle assets in the form of generators, the particle in particular includes a compute
shader for the particle update as well as a material for the sprites."

## How it works

- **The scene has only the emitter**, a component, `ParticleEmitter` (okami-visual `src/particles/`). So it's in prefabs,
  Properties and animation tracks like any other, and it alone is sent: to the renderer, and to other players if it's shared.
- **The particles are the renderer's**, on the GPU. Only a picture: the game can't read them, they meet nothing, and going
  back in time doesn't move them back (they stand still until time is past where it was).
- **`ParticlePrep`** counts the births (`rate` a second, `burst` once, when the emitter appears) and gives them the next slots of
  a ring in the emitter's buffer, the oldest particles'. The ring is big enough for the rate and the longest life, so there's no
  list of free slots, and drawing it from the oldest on costs nothing. A rate (or life) that needs more slots gets a bigger ring, the
  particles there are copied over: no change of settings begins an emitter again (owner, 2026-12-29). At most `MAX_PARTICLES` (65536) an emitter.
- **One compute pass a frame** runs each effect's shader: the newborn set up (a stream's spread through the frame and along the
  emitter's way, so a fast one leaves no clumps), the rest moved, and each written **as a sprite's instance** (`SpriteIn`). So the
  sprite pipelines draw them: any material of domain `sprite` works, and there's no new shader kind.
- Their randomness comes from each one's number and its emitter's seed, so a run is the same each time (the golden image).
- **`okami_swirl`** (the engine's `turbulence`) is an ABC flow at two sizes, pushing neighbours alike: it goes round and gathers nothing.
- They're born in the entity's space (up its +Y, by its scale) and move in the world's.
- A click on one picks its emitter.

## Effects as assets

An effect is a generator's `particles` output, usually beside the material it's drawn with:

```toml
# effects/embers.particles.toml
[generators.embers.parameters]                 # read by both outputs
heat   = { type = "f32", default = 1.0 }
swirls = { type = "f32", default = 2.5 }

[generators.embers.nodes]
dot = { op = "effects/soft_dot" }              # a function in WGSL

[generators.embers.outputs.particles]
op       = "particles"
rate     = 90.0                                # born a second (20)
burst    = 0                                   # at once, when an emitter appears (0)
lifetime = [1.5, 3.0]                          # seconds, between the two ([1.0, 2.0])
update   = "effects/embers_update"             # WGSL; left out: the engine's (so too `start`)
material = "material"                          # the output below, or any sprite material by its path

[generators.embers.outputs.material]
op      = "material"
domain  = "sprite"
blend   = "additive"
color   = { op = "mul", a = "vertex_color.rgb", b = "heat" }
opacity = { op = "mul", a = "vertex_color.a", b = "dot" }
```

```wgsl
// effects/embers_update.wgsl
fn embers_update(p: Particle, dt: f32, time: f32, heat: f32, swirls: f32) -> Particle {
    var q = p;
    q.velocity += (vec3<f32>(0.0, heat, 0.0) + swirls * okami_swirl(q.position, time)) * dt;
    q.position += q.velocity * dt;
    q.size = mix(0.09, 0.02, q.age / q.life);
    return q;
}
```

```toml
[entity.ParticleEmitter]                       # in a scene
particles = "effects/embers.particles.toml"
rate = 40.0                                    # instead of the effect's
values = { heat = 1.5 }                        # instead of its settings' own
```

- **`start`** makes a particle, in the emitter's own axes (+Y its up); the engine then puts it in the world: the entity's scale spreads
  them out and makes them bigger, not faster. **`update`** moves one by a frame, in the world. Each a `.wgsl` file whose function is
  named as it, `Particle` first, giving a `Particle`.
- A `Particle` (okami-asset `content/particles/helpers.wgsl`): `position`, `velocity`, `age`, `life`, `color` (the material's
  `vertex_color`), `size`, `spin`, `seed`. The engine keeps `age` and `seed`; `update` may lower `life` to end one early. A `life` past the
  longest `lifetime` is cut to it (its slot is taken by then).
- They may call `okami_random(p.seed, which)` (0 to 1, always the same for one particle and `which`, 0 to 15; the engine's `start` uses
  0 to 7), `okami_cone`, `okami_ball` and `okami_swirl`.
- **Every other input is a setting**: `dt` and `time` are given; the rest have the generator's parameter of that name as their
  default, else the one on their line (`//= 1.0`). None: an error. A parameter nothing reads is one too (most likely misspelt).
- The engine's own `start` (`speed`, `spread`, `radius`) and `update` (`gravity`, `drag`, `turbulence`, `turbulence_scale`, `size`, `color`,
  `end_color`) are functions like any (`engine:particles/start`, `engine:particles/update`), so a simple effect is only parameters.
- **An emitter's `values`** reach the functions and the material alike: beside particles, a generator's material's parameters are per
  instance. The entity's `InstanceValues`, if it has them, go over them (a game changing one as it goes).
- **The file's path alone is the effect**: of several outputs, the one no other uses (`GeneratorFile::main_output`).
- Content checks the WGSL (naga, in a compute stage), naming the line in the function's file, and shares the result:
  `@particles/<key>.toml` (`ParticlesImporter`, loaded as a `ParticleSystem`). `GpuUploader` adds the renderer's half (`step.wgsl`: bindings,
  births, the sprites written) and makes the pipeline: a `ParticleBackend`. One that fails is logged; the last good one stays.

A one-off (a pickup, an explosion): an entity with a `burst` and `rate = 0`, removed after its `lifetime`. To end a stream softly, set
its `rate` to 0 first: removing the entity removes its particles.

## Tracks

Owner, 2026-12-31: "I want to be able to use the timeline for particles. I think we should allow particles to accept an animated
"float/vec". These animated tracks will then be given to the compute shader, which may then sample its value at each particle's life
time. We should have the ability to open a particles animated tracks in the timeline editor."

A track is a number, or 2 to 4 of them, keyed over a **particle's life: 0 its birth, 1 its end**. The effect has the keys
(okami-animation's: `bezier` unless said, `linear`, `constant`), a function takes the track as an input and samples it:

```toml
[generators.embers.outputs.particles.tracks]
size = [
  { time = 0.0, value = 0.0 },
  { time = 0.2, value = 0.1 },
  { time = 1.0, value = 0.0 },
]
```

```wgsl
fn embers_update(p: Particle, dt: f32, size: TrackF32, tint: TrackVec3, //= [1.0, 0.6, 0.2]
) -> Particle {
    var q = p;
    q.size = okami_track_f32(size, okami_life(p));
    ...
```

- **Types:** `TrackF32`, `TrackVec2`, `TrackVec3`, `TrackVec4`, each with its `okami_track_f32(track, t)` ... `okami_track_vec4`.
  `okami_life(p)` is how far a particle is through its life; `t` may be any other number (its speed, a random one). Before the first
  key a track is its first value, after the last its last.
- **A default** on the input's line, one value or keys (`//= [{ time = 0.0, value = 1.0 }, { time = 1.0, value = 0.0 }]`), is played
  while the effect has no such track. None: an error, as is a track nothing reads, one of another size, or a key past 1. Taken by
  `start` and `update` alike, it's the same track.
- **`engine:particles/over_life`** is the engine's `update` with `size` and `color` as tracks: a simple effect needs no WGSL.
- **An emitter can't set one** (`values`): it's the effect's, the same for all.
- **Exact, not a table of samples:** the build turns the keys into a cubic from each to the next (`okami_animation::Track::pieces`), the
  shader finds the piece and works it out, so a particle has the value the Timeline draws, jumps included. They're a storage buffer of
  the `ParticleBackend`'s (group 1, `okami_tracks`), apart from the WGSL, so moving a key doesn't change the shader's text.

**In the inspector** (okami-webview `timeline.rs`, `show_effect`): an effect's tracks are under its parameters, 0% to 100% of a life,
with no playhead (owner, 2026-12-30: it "has no effect"; every particle is at a time of its own).
A track called `size` can't be set below 0 there (`least_of`): the step draws a smaller one as 0.
*+ Track* lists the ones its functions take and don't have keys yet. Edits are the inspector's: its Ctrl+Z, and Ctrl+S saves them. The
preview shows them at once, unsaved (`PreviewCommand::Unsaved`, its WGSL too; the particles in the air going on). They were in the bottom panel's Timeline at first, which had to be given
back to a scene each time; the owner wanted them "underneath the parameters" (2026-12-30).

The `particle_tracks` example: a column where height is age, and particles along a keyed way.

## Whose clock

A game's particles and materials go by **their scene's time** (`RenderSceneGlobals::time`): they stand still while it's paused. A
scene being **looked at, not played** goes by **the renderer's own clock** (`RenderSceneGlobals::time_from = TimeFrom::Renderer`:
owner, 2026-12-29): real time between the frames drawn, at most 0.1 s a frame, whether or not anything steps the scene. The scene
editor's `apply edits` says so (not for ▶, where the scene's own time is back) and so do the inspector's previews. On that clock:

- there is **one clock for every scene**, so an edit, which places the scene again, doesn't set materials back to 0;
- an emitter **edited** is the same emitter (the editor puts the edited component on its entity, scene-editor.md), so its particles go
  on; one placed again, by an edit that has its scene made again, **goes on with the particles it had** (the nearest one gone in that frame, of the same effect).
  What's `Disabled` itself gives off no more, and what it gave off stands still.
  A scene that isn't drawn (`Disabled` on its root) begins none: an edit's new scene is in the world a few frames before it's
  shown and the old one goes;
- an effect that's **only a burst comes again**, half a second after it's over;
- `Animated` (okami-visual) says which views would change by themselves, and the scene editor draws those at 60 a second instead
  of 2. A scene with nothing moving still idles.

## Seen in VS Code

- **The inspector's preview**: the effect rising from a checkered floor in a dim room, its functions' settings and its material's
  parameters in Bindings; read again as the file, its WGSL or its material is saved, the particles in the air going on. A node of
  its material is shown on a sprite. An effect's preview is bigger than others' until it's resized. An emitter that must move to show anything (a comet's trail) is a small glow.
- **Two tabs** (owner, 2026-12-30; okami-webview `effect.rs`): *Parameters*, with the tracks under them, and *Particle function*: what
  runs every frame (`update`) and at the start (`start`), each picked from the particles' functions there are (the engine's, and every
  WGSL file of the content folder that is one), and its code. What's wrong with the effect is said above either.
- **A variable clicked in the code is seen for every particle**: each a dot of one size, coloured by its own value, black to white over
  a range set beside it (0 to 1 at first); a vector as red, green and blue; magenta where the code didn't get to it. `graph::see_particles`
  records the value (as a material's variables are: `WgslFunction::recording`) and gives it to `okami_shown`, which the step calls for
  what's drawn only: the particles go the way they went. In `start`, it's run again as it was at their birth.
- **Its thumbnail moves**: a loop of two seconds (a burst: its whole life), an animated PNG (okami-preview.md, Thumbnails).

## What it doesn't do

- **No scrubbing** on the scene's timeline (owner): in the editor they go by the renderer's clock, whatever the playhead says.
- **Blended ones aren't sorted** within an emitter (oldest first); emitters are, back to front, among
  everything else blended ([render-stack](render-stack.md) §4). Additive and cut-out ones need no order.
- **Not culled**, no shadows, no collisions.
- They move once a frame by its length (at most 0.1 s), so `turbulence` differs a little with the frame rate.
- An emitter whose `rate` or `lifetime` grows past its slots, or whose effect or material changes to one with other settings, begins again.

## Placing and tuning one in VS Code (2026-12-29)

- **Added** in the viewport's menu, *Add Entity ▸ Particles ▸* the project's effects (`*.particles.toml`): an emitter of the one
  picked, where the click was; or an effect dragged there from the content browser. (*Add component ▸ ParticleEmitter* starts with
  the first effect: an emitter without one doesn't load.)
- **Properties** lists all its effect lets it set: `rate`, its functions' inputs and its material's parameters. One the emitter
  doesn't set is at the effect's value, dimmed; editing it writes it into the emitter's `values`, ↺ takes it out again. A value
  the effect has no setting for (another effect chosen, a parameter renamed) has a warning; it's kept, as it changes nothing.
  Which settings there are the helper says (`effects`, okami-editor's `EffectSettings`), again when the effect is saved.
- `values` is written as an inline table on one line; one written as a table of its own is shown, and edited, only in the text.
- An emitter's settings aren't keyed on the Timeline (an effect's tracks are: *Tracks*, above).

## Later, maybe

The emitter's shape drawn; a behaviour node that fires a burst; sorting on the GPU; sprite sheets; bounds to cull by.
