# Design: scenes made of generators

**Status:** draft (2026-12-07); steps 1 and 2 built, 3 and 4 in part
(§10): every generated texture, material and mesh is a generator's
output, built by content, and the inspector and preview show any output
of a `.gen.toml`. Changes
[asset-graphs.md](asset-graphs.md) (generated assets stop being files of
their own) and builds on [scenes.md](scenes.md) (the scene format,
prefabs), [materials.md](materials.md) (the graph format, the compiler),
[scene-editor.md](scene-editor.md) (the editor) and the block platform.

## Owner's brief (2026-12-07)

> I want to change the design a little bit. I want a scene to contain a
> collection of generators (these will be graphs like the texture and
> shader graphs). Each generator creates a set of output assets,
> generators can reference the outputs of other generators as inputs. We
> won't have any stand alone generated textures / shaders / meshes, they
> will all be a part of a scene. Then, in my scene preview I should be
> able to see all of the generators, assets, and entities in my scene. We
> will use this pattern to create prefabs that the user will be able to
> place into levels.

## Decisions (owner)

G1. **A scene holds generators**: graphs like today's texture and
    material graphs, each making a set of named output assets (brief).
G2. **Generators read each other's outputs** as inputs (brief).
G3. **No standalone generated assets**: every generated texture, shader
    (material) and mesh belongs to a scene (brief).
G4. **The scene editor shows generators, assets and entities** (brief).
G5. **Prefabs are scenes made this way, placed into levels** (brief).
G6. ~~Generators are written inline in the scene file~~ (2026-12-07;
    replaced the same day by G13).
G7. **A generator may make assets of different kinds** (2026-12-07):
    textures, materials and meshes from one graph, from the start.
G8. **A scene may name other files' outputs** (2026-12-07), by path
    and part: `prefabs/rock.gen.toml#rock.material` (the generator file's
    path, since G13).
G9. **A placement may change a prefab's parameters** (2026-12-07):
    designed now, built after the first slices. Identical settings still
    share one generated asset.
G10. **References are `#generator.output`** (2026-12-07; another
    file's: `<path>.gen.toml#generator.output`).
G11. **Generators that make entities come later** (2026-12-07).
G12. **Baked values reach a shader only as textures** (2026-12-07): a
    material that reads a baked node directly is an error saying to make
    it a texture output and sample it (§3). An automatic hidden texture
    may come later as a convenience.
G13. **A scene's generators are in its `.scene.toml`; libraries are
    `.gen.toml` files** (owner, 2026-12-07, reversing an earlier "A.scene.toml
    and A.gen.toml for the scene A and its generators": "let's move
    .gen.toml back into .scene.toml (we will still allow .gen.toml files,
    they will just compile into a folder of items, as they already do)").
    A scene file holds `[[entity]]` tables, `[parameters]` and
    `[generators]`; its `#gen.out` names its own outputs. A `.gen.toml`
    is a library, named by path. The `[parameters]` a placement sets live
    beside the generators that read them. (The companion `A.gen.toml`
    beside a scene, built first, is gone.)
G14. **One graph a file, named by its kind** (owner, 2026-12-28): outside
    scenes, assets are files in folders, `blocks/player.mesh.toml` and
    `blocks/player.material.toml`, not a file of many (`blocks.gen.toml`).
    `.material.toml`, `.mesh.toml`, `.texture.toml`, `.brushes.toml` and `.particles.toml` are
    libraries as `.gen.toml` is, with the same text. Such a file making
    one asset is named by its path alone (`mesh =
    "blocks/player.mesh.toml"`); one graph making several of a kind keeps
    them together, each by its part
    (`textures/rock.texture.toml#rock.normal`). A `.gen.toml`, for a graph
    making several kinds, or several graphs in a file, still works: a
    default, not a rule. Scenes keep generators of their own (G13).

G15. **What an output is wired to says what's saved** (owner, 2026-12-30:
    "the 'output' block in a generator graph determines what gets saved by
    the content compiler. So if there's an output block that takes in a
    prefab, it saves the corresponding scene, if it takes in a brush set,
    then it saves that"). Prefabs and brush sets are types a graph passes
    (§2.1). `kind` is gone from outputs; this also builds G11.

G16. **A generator reads scenes** (owner, 2027-01-01: "draw points and lines
    in the editor and then have those points and lines feed into a
    generator that will produce a new scene"; built, §2.2).

## 1. Words

- **Generators' file:** a scene (`<name>.scene.toml`: its entities,
  `[parameters]` and `[generators]`), or a **library**
  (`<name>.gen.toml`: `[parameters]` and `[generators]` only) (G13).
- **Generator:** one graph in a generator file, under `[generators.<name>]`. The
  graph format is today's (`[parameters]`, `[nodes]`, `[layout]`,
  `[comments]`, the ops, function files), with typed **outputs**.
- **Output:** one asset a generator makes: a texture, a material or a
  mesh, named (`albedo`, `material`, `mesh`). Named from its file (and
  its scene) as `#<generator>.<output>`, from elsewhere as
  `<path>.gen.toml#<generator>.<output>` or `<path>.scene.toml#…`.
- **Prefab:** a scene meant to be placed (`[entity.PrefabInstance] prefab = ...`,
  as today). Nothing in the file marks it: any scene can be placed.
- **Level:** a scene that places prefabs. Also nothing special.
- **Source asset:** what isn't generated: pictures, fonts, later glTF and
  sounds. These stay files of their own (G3 is about generated assets),
  as do **function files** (a library generators call, shared by every
  scene).

## 2. The files (G13)

A scene and its generators are two files side by side:

```toml
# content/prefabs/rock.gen.toml: the scene's generators

[parameters]                       # what a placement may change (§6)
seed  = { type = "f32", default = 1.0 }
tint  = { type = "vec3", default = [0.42, 0.38, 0.33] }

# ---- one generator, three kinds of output (G7) -------------------------

[generators.rock]
size = 256                         # a texture output's default size, as today's graph's

[generators.rock.nodes]
cells = { op = "engine:functions/voronoi", p = { op = "mul", a = "uv", b = 5.0 }, jitter = "scene.seed" }
face  = { op = "smoothstep", low = 0.0, high = 0.3, x = "cells.edge" }
soft  = { op = "blur", x = "face", radius = 0.006 }
# Read by the material: compiled into its shader (§3).
texel = { op = "sample", texture = "albedo", uv = "uv" }
light = { op = "max", a = { op = "dot", a = "world_normal", b = [0.37, 0.86, 0.28] }, b = 0.2 }

[generators.rock.outputs.albedo]   # a texture: baked
value = { op = "mix", a = [0.08, 0.07, 0.06], b = "scene.tint", t = "face" }

[generators.rock.outputs.normal]
srgb  = false
value = { op = "height_normal", height = "soft", strength = 0.12 }

[generators.rock.outputs.material] # a material: a shader for its domain
op     = "material"
domain = "mesh"
color  = { op = "mul", a = "texel.rgb", b = "light" }

[generators.rock.outputs.mesh]     # a mesh: built
value = { op = "sphere", radius = 0.5, segments = 24, rings = 12 }

[generators.rock.layout]
cells = [0.0, 0.0]
```

```toml
# content/prefabs/rock.scene.toml: its entities, naming its generators' outputs by part
[[entity]]
name = "rock"
[entity.MeshDraw]
mesh     = "#rock.mesh"
material = "#rock.material"

# ...and the generators above, below its entities (or in a library,
# prefabs/rock.gen.toml, named "prefabs/rock.gen.toml#rock.mesh")
```

And a level placing it:

```toml
# content/levels/beach.scene.toml
[[entity]]
name = "rock 1"
[entity.Transform]
translation = [2.0, 0.0, -1.0]
[entity.PrefabInstance]
prefab = "prefabs/rock.scene.toml"
parameters = { seed = 4.0 }        # §6, built later (G9): rock.scene.toml's parameters

[[entity]]
name = "pier"
[entity.MeshDraw]
mesh     = "#pier.mesh"                              # one of beach.scene.toml's generators' 
material = "prefabs/rock.gen.toml#rock.material"     # another file's output (G8)
```

- **A scene's generators are in it** (G13): `#gen.out` in a scene
  names an output of its own generators. The scene builds twice: its
  entities (the scene importer, `main.scene`, generators left out) and
  its generators (the generator importer, `main.scene.toml.gen`, a
  redirect a part per output; `Importer::HOSTED_IN`), each rebuilt only
  when its part of the file changed (`GeneratorFile::section`).
- **A `.gen.toml` is a library** (`content/materials.gen.toml` holding
  the project's common materials), named by path:
  `materials.gen.toml#stone.albedo`. A scene's outputs are named from
  elsewhere the same way: `prefabs/rock.scene.toml#rock.mesh`.
- **`#` means "a part of a file"**, as `rock.texture.toml#normal` does
  today; `#rock.material` alone is a part of this file.
- **Inside a generator**, its own outputs are names like nodes
  (`texture = "albedo"` above), another generator's are
  `"#other.albedo"`, another file's
  `"prefabs/stone.gen.toml#stone.albedo"`, and the file's parameters
  `scene.<name>` (a placement sets them, §6).
- **A library holds `[parameters]` and `[generators]`** only; a
  `[[entity]]` there isn't used (the build warns). Nodes, parameters
  and outputs share one namespace per generator; `scene` and names with
  `__` are refused (the split graphs use them).
- **Editing stays per table:** the graph editor writes a generator's
  `[layout]` and `[comments]` into its own table (`toml_edit`, as
  today), so the rest of the file keeps its formatting.
- **`[generators.<name>.preview]`** says what colour a mesh output is drawn
  in in the inspector and its thumbnail (`tuft = [0.24, 0.44, 0.08]`, linear), as its
  material is whatever it's drawn with; without one, clay.

### 2.1 Outputs are values (G15)

`[generators.<g>.outputs]` has a value by name, and nothing says its kind:

```toml
[generators.camp.nodes]
lamp  = { op = "entity", name = "lamp", components = { MeshDraw = { mesh = "#bulb", material = "#glow" } } }
row   = { op = "repeat", prefab = "lamp", count = 5, step = [2.0, 0.0, 0.0] }
trees = { op = "scatter", prefab = { op = "prefab", path = "prefabs/tree.prefab.toml" }, count = 40, area = [30.0, 0.0, 30.0], seed = 3.0 }

[generators.camp.outputs]
camp = { op = "combine", a = "row", b = "trees" }      # a prefab
bulb = { op = "sphere", radius = 0.1 }                 # a mesh
glow = { op = "material", domain = "mesh", color = [1.0, 0.8, 0.4] }
noise = { value = "height", size = 128, srgb = false } # a number: a texture, with its settings
```

| the value | what's saved |
|---|---|
| a number, `vec2`..`vec4` | a texture, `@textures/<key>.ktx2` |
| a mesh (`cube`, `sphere`, ...) | a mesh, `@meshes/<key>.mesh` |
| a brush set (`brush_set`) | a brush set, `@brushes/<key>.toml` |
| a prefab (below) | a scene, `@prefabs/<key>.scene` |
| `op = "material"` | a material and its shader |
| `op = "particles"` | particles |

- A value is a node's name, a node written inline, or a number; a table with
  a `value` adds a texture's `size`, `srgb`, `mips`. An output and a node
  can't have one name.
- **`material` and `particles`** are whole things, not values other nodes
  read: written in the output, or as a node an output names.
- **Prefab ops:** `entity { name, components }`; `prefab { path }`, a scene,
  prefab, glTF file or another output, placed as it is; `combine { a, b }`;
  `attach { prefab, to }`, as children of `to`'s first; `place { prefab, at,
  turn, scale }`; `repeat { prefab, count, step }`; `scatter { prefab, count,
  area, seed }`; `with_billboard { prefab, from, views, top, size }` (a flat card of it from
  `from` metres on: lod.md §7). Counts and places are numbers, computed like a mesh's sizes.
- **In an entity's components** a string starting `#` names an output:
  `#bulb` of this generator, `#other.mesh` of this file. That's how a brush
  set reaches a grid: `PixelGrid = { sets = ["#brushes"] }`.
- **An output read by a prefab graph** (`a = "camp"`, `"#other.camp"`) is
  placed, not copied: an entity with a `PrefabInstance` of it.
- Copies are named apart (`lamp 2`), and moved ones sit under an entity of
  their own, which has the `Transform`.
- Components are checked when the scene loads, as a scene file's are: content
  doesn't know the game's.
- The saved scene is named as any output: `camps/lamps.gen.toml`, or
  `#camp.camp` in the scene file making it.
- **Not yet:** thumbnails and a live preview of a prefab output, behaviours
  and animations in one, functions called in a mesh or prefab graph.

### 2.2 Scenes as inputs (G16)

What's drawn in a scene (`Points`, and the lines between them,
`EdgeTopology`) goes into a graph, which makes a scene or a mesh from it:

```toml
[generators.garden.nodes]
drawn = { op = "scene", entity = "fence" }   # this scene's; another's: path = "scenes/plan.scene.toml"
fence = { op = "resample", lines = { op = "lines", scene = "drawn" }, spacing = 1.1 }
posts = { op = "on_points", prefab = "post", lines = "fence" }
rails = { op = "on_lines", prefab = "rail", lines = "fence" }

[generators.garden.outputs]
all  = { op = "combine", a = "posts", b = "rails" }   # a scene
pipe = { op = "pipe", lines = "fence", radius = 0.05 } # a mesh
```

| op | gives | |
|---|---|---|
| `scene { path, entity }` | prefab | A scene's entities, copied; only `entity` and all under it, if named. Without `path`, the scene the generator is in |
| `lines { scene }` | lines | Its points and lines, where they are in it |
| `numbered { lines, number }` | lines | Only those with that brush number |
| `curve { lines, steps }` | lines | Smooth, through the same points |
| `resample { lines, spacing, corner }` | lines | Points evenly apart; a turn of `corner` degrees (30) or more keeps its point |
| `on_points { prefab, lines, turn, scale }` | prefab | A copy on each point, its +x along the line; by the point's `scale` channel too |
| `on_lines { prefab, lines, length }` | prefab | A copy along each line, from a prefab `length` long on x, stretched to fit |
| `pipe { lines, radius, around }` | mesh | A tube along them |
| `ribbon { lines, width }` | mesh | A flat strip, its `v` in metres along it |

- **`lines` is a type** of its own, not a prefab: a wire says what it
  carries, and a node that wants lines can't be given a scene by mistake.
- **`prefab { path }` places** a scene (an instance, whatever it has);
  **`scene` reads** it: its entities are in the graph, so they can be used.
- **Content builds it** from files, and again when the scene read changes.
- **In the scene editor it follows each edit**, unsaved: the `generate`
  workstream (okami-editor `blocks/generate.rs`) is mailed the open scenes
  when one changes, makes the meshes and prefabs again that they name and
  that read one of them (through other outputs too), and what came out
  different replaces the asset at its path (`Registry::replace`); `apply
  edits` then sets the components naming it again. Undo and Play follow
  too. It's made when an edit lands, so on letting go of a dragged point.
- **A scene can't place what it's read by, read whole**: name the `entity`
  that has what's drawn, or what's made would be in what it's made from.
- The example is `garden`.

## 3. Mixing kinds in one generator (G7, Proposal)

One graph, three ways a value is computed:

| where a node's value is used | how it's made | today's |
|---|---|---|
| by a `texture` output (or by a node that is) | baked on the CPU, a texture at a time | texture graphs |
| by a mesh or prefab output | built on the CPU when the mesh is, once | primitives (`cube`, `sphere`, ...) a block each, sized by numbers and parameters (built) |
| by a `material` output | compiled into its shader, per pixel or vertex | material graphs |

- **A node's stage is found from what reads it**, as a material's nodes
  get their stage (vertex or fragment) today. **Values cross from baking
  to a shader only as textures** (G12). A material
  reads a baked value by sampling a texture output (or a `texture`
  node), never by referring to a per-texel node directly. A node that
  both a texture output and a material read directly is an error that
  names both and suggests making it an output. This keeps every shader
  input explicit (a texture slot) and the build order plain.
- **Meshes can read baked textures** (displacement, vertex colours from
  a texture) through `sample` at build time; a material can read a mesh
  only through its vertices (as today).
- **The build splits a generator by output kind** and orders the parts:
  textures, then meshes (which may sample them), then materials (whose
  texture slots are bound to the baked outputs). The same split happens
  across generators: what's ordered is the outputs, so generators may
  read each other both ways as long as no output reads itself (a cycle
  is an error naming its path).

## 4. Building (Proposal)

- **A generator file has an importer of its own** (`.gen.toml`, G3,
  G13): it builds every output, each to a file; today's texture,
  material and mesh importers become the per-kind steps it runs. A
  library is built whether or not anything names it (so the content
  browser shows it).
  `.texture.toml`, `.material.toml` and `.mesh.toml` are no longer
  importers of their own (§8 says how the examples move).
- **No duplicates, as now:** each output's key is its canonical text
  (every node it reads, the outputs and parameter values it reads by
  their keys, not by names), so the same texture made by two generators,
  or two scenes, is one file. Outputs go to `@textures/<key>.ktx2`,
  `@shaders/<key>.shader` (plus the material), `@meshes/<key>.mesh`.
- **The compiled scene** is its entities, as written: a `#gen.out` in
  one loads through the scene's compiled generators (a redirect to the
  shared file), so the sim and the renderer don't change. A scene's
  generators depend on the files they name.
- **A generator file is a block graph per build**, as a material is: a block per
  output of each generator (its bake, mesh build or compile underneath,
  today's blocks), linked by what reads what, so independent outputs
  build side by side and the inspector's Blocks tab can show it.

## 5. The scene editor (G4, Proposal)

- **The Scene panel** gets three groups:
  - **Generators**, each listing its outputs;
  - **Assets**: every asset the scene uses (its generators' outputs,
    source files, other files' outputs), each marked by kind;
  - **Entities**: the tree as today.
- **Selecting a generator** opens its graph in the graph editor (today's
  material inspector, editing one table of the file: a document of
  its own, with its own Ctrl+S and Ctrl+Z, as a material's is today).
  Its Blocks tab shows that generator's build. Opening a `.gen.toml`
  directly shows its generators the same way.
- **The viewport follows the file:** the helper is sent the scene's text
  as edited, unsaved, its generators with it.
- **Selecting an asset** shows it in the Properties tab: a texture on a
  card, a material on its stand-in (the ball, the tube, a sprite), a mesh
  turned slowly; selecting a node in the graph editor previews that node
  (as today, in the same place).
- **The viewport** shows the entities, as now, with generated assets made
  in the helper from the text being edited. Each output is cached by its
  key, so moving an entity doesn't rebuild anything and changing one
  node rebuilds only the outputs that read it. A spinner on an
  entity's generator shows while its output is rebuilding.
- **A prefab** opens like any scene; a level shows its placed prefabs as
  entities (their insides not editable from the level, §9).

## 6. Placement parameters (G9: designed now, built later)

- A generator file declares **`[parameters]`** (name, type, default):
  its scene's interface (G13). Its generators read them as
  `scene.<name>`; a library's are set by nobody yet, so only their
  defaults count.
- A placement overrides some (`[entity.PrefabInstance] parameters = { seed = 4.0
  }`). The build generates the prefab once per distinct set of values; a
  set's outputs share files with any equal outputs, so changing only
  `tint` rebakes only what reads `tint`.
- At run time a placement names its variant (the compiled level says
  which), so instancing stays what it is today.
- Not in the first slices: overrides are refused with "placement
  parameters come later" until then, so files written now stay valid.

## 7. What changes, crate by crate (Proposal)

- **okami-asset:** **built (step 1):** `graph::GeneratorFile` reads a
  `.gen.toml` (typed outputs with per-kind settings, `scene.<name>`
  references, `#part` references to outputs: `Ref::parse_part`, `Part`)
  and `split`s it: each output the graph that makes it (`Split`: a
  texture graph of one output, a material, a `MeshSource`), checked, in
  build order. Next: a generator importer whose steps are today's
  texture, material and mesh importers.
- **okami-ecs:** `PrefabImporter` replaces parts with built paths and
  writes the compiled scene; `PrefabInstance` gains `parameters` (later).
- **okami-content:** the build graph orders generator files and scenes by
  what they name of each other; the manifest's keys cover generator
  outputs.
- **okami-preview:** previews an asset or node of a generator, as it does
  a material's or texture graph's today. Its own stand-in scenes become
  scenes with generators (its card and label materials too).
- **okami-editor:** builds generators from the scene's text, caching
  outputs by key.
- **Extension:** the Scene panel's groups; the graph editor opened on a
  scene's generator; Properties previews of assets.

## 8. Migration (Proposal)

- **The example projects** move their materials, texture graphs and
  meshes into generator files: shared ones into a `content/assets.gen.toml`
  library, the rest into the scene that uses them. Keys come from
  content, not names, so **the golden images must not change**: that's
  the migration's test.
- **The engine's own content** (okami-preview's card and label materials,
  the sky) moves the same way, into libraries.
- **Function files, pictures and fonts** stay as they are.
- The old file kinds are refused once the examples have moved, with a
  message saying where they go.

## 9. Open

- **Editing a placed prefab from a level** (open it from its entity, or
  change it in place as an override): later.
- **Run-time generation** (a level placing a prefab with values only known
  while playing, say from MIDI): the build can't make those ahead. That
  could be a later "generate in the sim" path.
- ~~Generators that make entities~~: built (§2.1), but for reading a
  terrain's height to stand on.

- **Filling an outline** (a closed line) with copies, and following a drag
  before it's let go: later.

## 10. Build order (Proposal)

1. **Built.** Format: `.gen.toml` files (`[parameters]`,
   `[generators]`), typed outputs, `#part` and `scene.` references, read
   and checked (kinds, cycles, the texture-to-shader rule) and split per
   output, with errors naming generator and node
   (`okami_asset::graph::GeneratorFile`, `tests/generators.rs`).
2. **Built** (owner, 2026-12-07: "convert everything to a generator? No
   more standalone materials or generated textures"): the generator
   importer (`okami_asset::import::GeneratorImporter`) builds each output
   into `@textures/`, `@materials/`, `@meshes/` by what it computes; the
   file's own output is a redirect a part per output, and a `#part` in
   what a file loads resolves against it. Every
   example converted (each project's `scenes/main.scene.toml`'s generators, moved
   there from a companion `main.gen.toml` on 2026-12-07 (G13); static_mesh's
   `textures.gen.toml` library, okami-visual's `examples/materials.gen.toml`; a file each since G14),
   golden images unchanged; the material, texture-graph and mesh source
   kinds are gone (a leftover one is warned about).
3. **Mixed generators:** one generator of several kinds (**built**: any
   kinds, a material sampling its generator's textures); a mesh output a
   graph like the others (**built**, 2026-12-07: typed `mesh`, its
   primitives ops with defaults, sized by number nodes and parameters,
   built a block per node, `graph::plan_mesh`); meshes sampling textures,
   and mesh ops beyond primitives (transform, merge), not yet. The engine's own content (the preview's
   `preview.gen.toml`) converted.
4. **Editor:** **one viewer for every kind** (built, 2026-12-07, owner: "a
   unified single viewer for all of these generated asset types"): the
   inspector opens a `.gen.toml` and shows one output at a time, picked
   in its header (the graph making it, its blocks, bindings, shader), its
   places and comments saved into that generator's tables; the preview
   in Properties draws the output (a material on its stand-in scene, a
   texture on a card, a mesh in clay; `okami_asset::import::GeneratorBuild`
   builds one output on demand); a scene's generators are inspected the
   same way (*Inspect Generators* on a scene, the editor `okami.sceneInspector`).
   Still to come: the helper builds generators from the scene's text, as
   edited (cached); the Scene panel's
   groups; editing a whole generator (every output) as one graph.
5. **Placement parameters** (§6).
