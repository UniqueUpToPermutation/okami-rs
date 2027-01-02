# Design: materials as shader graphs

**Status:** draft (2026-12-03). **Since 2026-12-07 a material is a
generator's output** (`op = "material"` in a `.gen.toml`,
[scene-generators.md](scene-generators.md)), not a `.material.toml` of
its own; the graph format and the compiler below are unchanged. The owner's decisions are under
*Decisions*; sections marked **Proposal** are the agent's; **Open** marks
questions for the owner. Builds on [render-blocks.md](render-blocks.md)
(materials and shaders are assets; a pass per kind) and
[assets.md](assets.md).

**Owner's brief (2026-12-03):** a material system like Unreal Engine's.
Material definitions are stored in TOML, but a material is effectively a
set of shader graphs; the **material compiler** generates all the shader
code. Common things (**shading models** such as Cook-Torrance and
Blinn-Phong, and other useful primitives) live in **material function**
files. Compiling a material produces the shader graphs it needs and its
**set of bindings**; the graphs are then compared against a **registry
of every shader graph in the project**, and a match reuses that shader
instead of compiling one per material. A **material inspector** shows
the graphs of each material.

## Decisions (owner)

M1. **Materials are graphs, written in TOML** (brief).
M2. **The material compiler generates the shader code** (brief).
M3. **Material functions** in their own files hold shared pieces,
    shading models included (brief).
M4. **Shaders are shared** by comparing compiled graphs against a
    project-wide registry (brief).
M5. **A material inspector** shows each material's graphs (brief).
M6. **One graph per material, as in Unreal** (2026-12-03; it replaces
    the brief's "a graph per stage"). The compiler decides which stage
    each node runs in; an `interpolate` node moves work to the vertex
    stage. Compiled, it is still one graph per stage, which is what the
    registry compares.
M7. **No hand-written WGSL**: not as materials, not in functions, not as
    a node. The only WGSL is what the compiler generates (and the
    renderer's own preludes). The examples' shaders become graphs.
    **Reversed for functions (2026-12-27):** a function may be written in
    WGSL (§2.4) or, the engine's, in Rust (§2.5). Materials stay graphs.
M8. **Parameter names don't count:** two materials that compute the same
    thing share a shader, whatever their parameters are called.
M9. **Numbers are code** (revised 2026-12-04; it was "constants become
    slots"): a number written in a material goes into the shader as a
    literal, so `metallic = 0.0` and `metallic = 0.5` are different
    shaders. Only parameters (and M18's defaults) are slots. To share a
    shader across values, make the value a parameter. Why: every number
    a slot made shaders unreadable (`key.material.toml` had 14 slots, 11
    of them numbers like the `0.0` in `max(x, 0.0)`) and kept the GPU
    compiler from folding them.
M10. **The built-in functions are embedded in the engine** (`engine:`
    paths).
M11. **Lights: the minimum of §6**, built as part of materials.
M12. **Meshes get tangents**, for normal maps.
M13. **Loops are graphs too:** a `for_each` node runs its body, a graph,
    once for each item of a list (the owner's idea; the shape is the
    agent's, §2.3). Shading models loop over the lights with it.
M14. **Importers get a context** to read other content files (recorded
    as dependencies) and to hand the build shared outputs (a registry
    shader), rather than content special-casing materials (2026-12-04).
    **It must be safe to run compiles in parallel:** a compile only
    reads and returns data; one step after all compiles writes shared
    outputs and the manifest.
M15. **Old-style materials** (`shader = "x.wgsl"`) keep working until
    step 7 moves the examples to graphs (2026-12-04).
M16. **A key collision is an error** naming both materials: two
    different canonical texts with one key isn't merged or worked
    around (2026-12-04).
M17. **A material without a vertex graph uses the renderer's default
    vertex stage** for its domain, written in WGSL in the renderer
    (2026-12-04): the compiler then writes only `fs_main`. Such shaders
    differ only in their fragment stage.
M18. **An input a material leaves to a function's default is a slot**
    (2026-12-04), shown as `<call>.<input> (default)`. A number given
    instead is code (M9). Defaults of calls inside a function stay that
    function's code.

## Built so far

- **Step 8 (2026-12-04): the inspector** (§9), in VS Code: *Inspect
  Material* on a `.material.toml` (Projects view, content browser) opens
  a tab with the graph, bindings, shader and errors.
  - `okami_protocol::material::MaterialInspection`, made by
    `okami_content::inspect_material` and printed by
    `okami-content-builder --inspect <material> [<content> <out>]`. It
    never fails: what didn't parse or compile is an error next to what
    did.
  - The graph is okami-ui's `MaterialGraphView`, on egui-snarl (owner,
    redesign the same day: snarl, so it becomes the editor; shared look
    with the workstream viewer, `okami_ui::canvas`). Every pin shows its
    type (icon and colour); constants, parameters and stage inputs are
    nodes (a colour swatch for a vec3/vec4, a texture's picture); a
    node has all its outputs. Nodes look like the workstream viewer's
    (the op on top, its stage under it), each node's name above its box. Laid out back from the output
    (each node just left of what reads it) or by `[layout]`; stage as written (feeding `interpolate` or a vertex
    output: per vertex); function calls expand in place, and functions
    and bodies open on their own; a toggle to the compiled stages.
    The inspection carries what that needs: each port's type and its
    `PortSource`, each node's typed outputs, parameters' values.
  - *Shared with* comes from the output folder's manifest, so it is as of
    the last build. The extension inspects again when the material or
    any function file of its content folder changes.
  - Not automated: how it looks (no rendering harness for the webview).
  - **Functions** open in it too (*Inspect Function*, or *Inspect* on a
    function's graph): signature, inputs with defaults, outputs, graph,
    errors; no shader (a function compiles only inside a material).
- **Step 7 (2026-12-04): the renderer and the examples.** No WGSL is
  written by hand any more (M7): every example is a graph, and every
  golden image is unchanged.
  - **Default vertex stages (M17):** each pass has a `vertex.wgsl`
    (`DEFAULT_VERTEX`: `struct VsOut` and `vs_main`), which
    `compose_shader` adds to a source without a `vs_main`. A material
    with a vertex graph (`offset`, `normal`, an `interpolate`) gets a
    generated `vs_main` whose `VsOut` starts with the same fields
    (tested, so the two can't drift).
  - **What the examples needed:** `front_facing` (a bool, fragment),
    `text_reach` (text: how far past a glyph's edge its atlas knows the
    distance), a `discard` output (a bool: the pixel is dropped; mesh,
    skinned, sprite, text), and `offset` for text (x and y in the
    text's plane).
  - **Values by name:** a `Material` carries `parameters` (name → the
    shared shader's field: `tint` → `s0`) and `instance_defaults`
    (per-instance parameters' defaults); the `MaterialBackend` maps
    `MaterialValues`, `InstanceValues` and defaults through them, and
    packs each draw's `struct Instance` from the material's defaults.
    `MaterialBackend::params()` lists them by name.
  - **okami-examples' projects are graphs** (no `.wgsl` left there), the
    golden images unchanged. Shared graphs are project functions. At
    first an input left to a function's default was the function's
    constant, part of its code, so materials leaving different inputs
    to defaults got different shaders; since M18 it's a slot of the
    material's.
  - **okami-visual's examples are graphs too** (`examples/materials/`),
    loaded without content: a direct port (`import::load_file`) compiles
    with a real `CompileContext` and keeps the shared shader in the
    `LoadContext`, where the direct shader port finds `@shaders/<key>`.
    `Setup::graph_material(name, file, edit)` adds what code gives a
    material (`with_texture_named("albedo", ..)`, values) and reloads
    the graph when saved (its materials mailed again through `edit`).
  - **Retired:** `.wgsl` sources (a warning in a content folder),
    `ShaderImporter`'s sources and `kind` setting (it only loads the
    registry's compiled shaders now), and material files without a
    `domain` (M15's interim).
  - **Texture slots may have gaps:** `Material.textures` is by slot,
    `None` binding white, and a compiled file writes `""` for a slot
    without a default.
- **Step 6 (2026-12-04): the registry in content** (see §11, 6).

- **Step 1 (2026-12-03): the graph model** (`okami_asset::graph`, see
  [okami-asset.md](../agents/okami-asset.md)): `MaterialGraph::parse` and
  `FunctionGraph::parse` (every problem reported, inline nodes hoisted as
  `<owner>.<input>`), the built-in ops with their typing rules
  (`graph::ops`), and `check_material`/`check_function`: references
  (nodes and their outputs, parameters or inputs, stage inputs, `item`
  and `acc`, light fields, swizzles), types with f32 widening, `for_each`
  bodies, function calls through a `Functions` lookup (by signature;
  loading them is step 2), domain outputs, cycles and name clashes.
  Differences from §2: no `split` op (a swizzle does it; `append` builds
  vec4 from vec3 and f32); an f32 `color` widens to grey; a vec4 `color`
  with `opacity` is an error (its alpha is the opacity).
- **Step 2 (2026-12-03): functions** (`graph::Library`, `expand_material`):
  a library reads functions by path, from a `FunctionSource` (a content
  folder: `<path>.function.toml`) or embedded (`engine:`), checks each
  once, refuses cycles (naming the chain), and lists the project files it
  read (`dependencies`, for content's rebuilds). Expansion inlines every
  call: a `value` node per input (`lit/base_color`, the call's value or
  the default), the function's nodes prefixed (`lit/light`; a body's
  too, since step 5: `lit/next`), a node per stage input it reads (`lit/lights`, so the
  caller's nodes can't capture the name), and a `value` node per output
  (`lit.color`), which references to the call are renamed to. A new
  built-in op `value` (identity) makes that possible. The embedded
  functions are in **okami-asset** (`crates/okami-asset/content/functions/`), not
  okami-visual (§7): the compiler is there, and can't depend on the
  renderer. `unlit` and `lambert` then; the rest in step 5.
- **Step 3 (2026-12-03): the compiler** (`graph::compile_material` →
  `CompiledMaterial`): check, expand, check again, then lower each stage
  to instructions (`Instr`: an op, a `ForEach` with its body, or a
  `Branch` with its two blocks), make the slots, write the canonical
  text, its key and the WGSL. Where it differs from §4:
  - **Canonical by walking back from the outputs** (color, opacity,
    offset, normal; each op's inputs in declared order), numbering
    instructions and slots as they're met, instead of a topological sort
    with ties broken by content: nothing in that walk depends on ids,
    names, values or file order. Nodes no output reaches are never met,
    so they're dropped for free. Equal ops in one block are merged.
  - **Slots are numbered by kind, not by type:** `s0..` (`struct
    Material`), `i0..` (`struct Instance`), `texture0..3`. A bool slot
    is an f32 field, read as `(material.s0 != 0.0)`. Numbers, a
    function's or a material's, are written into the code as literals
    (folding them is left to the GPU compiler: M9).
  - **Placement:** a node goes in the innermost `branch` side or
    `for_each` body holding all its uses, but never into a body it isn't
    in, and a `sample` never into a branch (its derivatives need every
    pixel of a quad on the same path; it's computed before the `if`).
  - **Stages:** the fragment stage is lowered first; each `interpolate`
    becomes a varying (`var0..`), which the vertex stage then computes
    along with `offset` and `normal`. A material with neither gets the
    domain's default vertex stage (`vertex: None`). The sky's vertex
    stage is its prelude's, so an `interpolate` there is per pixel.
  - A stage input the domain's stage doesn't have is an error naming the
    node (`text_coverage` in a mesh, `uv` in the sky). So is a
    per-instance parameter in the sky (it has no instances), and more
    than 4 textures. `world_tangent`/`world_bitangent` come with step 4.
  - **Key:** FNV-1a (64-bit) of the canonical text, 16 hex digits.
  - **WGSL** (`graph/wgsl.rs`): `struct Material`, `struct Instance`,
    `VsOut` (the domain's fixed varyings, then `var0..`), `vs_main`,
    `fs_main`; a `for_each` is a `for` loop over `okami_light(i)`, a
    `branch` an `if`. Every domain's output validates against its real
    prelude with naga (okami-visual `tests/material_wgsl.rs`, through the
    now public `compose_shader`), the light contract (§6) stubbed until
    step 4.
  - Function inputs may default to a stage input (§2.2); `lambert`'s
    `normal` and `position` now do.
- **Texture graphs (2026-12-07, asset-graphs.md):** the same format with
  `domain = "texture"` in a `.texture.toml`, baked when content builds;
  more built-in functions (`checker`, `tile`, `bricks`, `disc`, `hash2`,
  `fbm`, `voronoi`), usable in materials too. `MaterialGraph::domain` is
  a `graph::Domain` now (a `ShaderKind`, or `Texture`).
  Texture graphs are baked a texture at a time (each node a block); their
  whole-texture ops (`lookup`, `blur`, `autolevels`, `height_normal`)
  and node `resolution` aren't a material's.
- **Step 5 (2026-12-04): the built-in functions** (§7), each a file in
  `crates/okami-asset/content/functions/`: `blinn_phong`, `cook_torrance`,
  `fresnel_schlick`, `normal_from_map`, `rim`, `triplanar`, `remap`,
  `rotate_uv`, `noise`, `srgb_to_linear`, `linear_to_srgb`, and `hash`
  (what noise is made of, useful alone). Choices:
  - **Brightness:** `cook_torrance` is scaled by pi (as `blinn_phong`'s
    diffuse is lambert's), so a rough non-metal under a light is about
    as bright as `lambert`: switching models keeps the exposure. Light
    intensities are in those units.
  - **Normal maps are "green up"** (OpenGL, glTF, Blender): green toward
    the image's top, where v gets smaller, so `normal_from_map` uses
    `-bitangent` for it. `strength` 0 is flat.
  - **`noise`** has two outputs, `value` (0..1) and `gradient` (Perlin's,
    about -1..1); only what's used is computed. `remap` is for f32s only
    (functions have one signature).
  - **Inputs default to stage inputs** where it reads naturally:
    `rotate_uv`'s `uv` is `uv`, the shading models' `normal`, `position`
    and `view` are the pixel's.
  - **Tested by value:** a CPU evaluator for compiled materials
    (`graph::evaluate`, at one `Point`: stage inputs, lights, textures)
    runs each function where the answer is known (`tests/builtins.rs`);
    naga validates them all (okami-visual `tests/material_wgsl.rs`). The
    evaluator is new; the inspector can use it for previews.
  - **Two expansion fixes** it found: a stage input default gets a node
    of its own (`lit/position.default`), so an input may default to the
    stage input of its own name (`uv`); and a function's body nodes get
    the call's prefix too, so a call inside a body (`f`, making `f/f0`)
    can't capture the function's own node of that name once prefixed
    (`f/` + `f0`).
- **Step 4 (2026-12-03): tangents and lights in the renderer.**
  - **Tangents:** `Vertex` and `SkinnedVertex` have `tangent: [f32; 4]`
    (location 3; the instance attributes moved up one). okami-asset
    `mesh::tangents` computes them per vertex from the triangles' UVs
    (Lengyel; MikkTSpace waits for an importer of baked normal maps,
    since there's no glTF yet), and every primitive has them. The
    compiler's `world_tangent` and `world_bitangent` now exist in the
    mesh and skinned domains (the fragment stage gets the world tangent
    and its sign through `VsOut`, and makes it perpendicular to the
    interpolated normal again).
  - **Lights:** a `Light` component (okami-visual; directional or point,
    colour, intensity, range; `[entity.Light]` in scene files), placed by
    its entity's `WorldTransform` (directional: along its `-Z`). In
    `RenderSet` (which made it 13 types: okami-ecs's `ComponentSet` now
    goes to 16). `Frame` packs the first 16, directional first, into the
    group 0 uniform; `GLOBALS_WGSL` declares the contract above, so the
    naga test needs no stub, and every hand-written shader may use it.
  - **Shown:** okami-visual's `lights` example (a sun, three circling
    point lights, ridged meshes lit along their tangents), a new golden
    image for the owner to review.

## Before materials (2026-12-03)

- A `Material` (okami-asset) was one hand-written WGSL `Shader` plus
  textures (`texture0..3`), blend, double-sided, and defaults for the
  fields of the shader's own `struct Material`.
- The renderer glues each shader to fixed parts before compiling it
  (okami-visual `shader.rs`): globals (group 0), the material bindings
  (group 1, `material.wgsl`), and the prelude of its kind (`mesh`,
  `skinned`, `sky`, `sprite`, `text`: vertex inputs, `struct Instance`,
  helpers). naga reflects `struct Material` and `struct Instance`, and
  values are then set by name (`Param`, `MaterialValues`,
  `InstanceValues`).
- Pipelines are already shared per (shader, blend, double-sided): two
  materials on one shader cost one pipeline. Writing shaders by hand is
  what keeps that from happening more.
- **There are no lights.** `lit.wgsl` hardcodes a direction.

## 1. Words

- **Material:** a `.material.toml` file. Its domain (which pass), blend,
  parameters (with defaults), and **one graph** ending in the domain's
  outputs.
- **Material function:** a `.function.toml` file. Typed inputs and
  outputs, and a graph between them. Used in a material as a node.
- **Stage:** where a node's code runs: vertex or fragment. Decided by
  the compiler (§4), not written in the file.
- **Compiled graph:** one per stage. Functions expanded, types inferred,
  dead nodes dropped, parameters replaced by **slots**,
  put in a canonical order. Its canonical text is its identity.
- **Shader:** the WGSL generated from a domain's compiled graphs. One
  per distinct set of compiled graphs in the project, however many
  materials use it.
- **Bindings:** what a material puts into a shared shader: each slot's
  value (from a parameter's default), which parameter name
  goes to which slot, and its textures.

## 2. The files (Proposal)

### 2.1 A material

```toml
# content/materials/brick.material.toml
domain = "mesh"          # the pass: mesh, skinned, sprite, text, sky, terrain, post
blend = "opaque"         # as now; double_sided = false too

[parameters]             # the knobs: set by name, from files and from code
tint      = { type = "vec3", default = [1.0, 0.9, 0.8] }
roughness = { type = "f32",  default = 0.6, range = [0.0, 1.0] }
albedo    = { type = "texture", default = "textures/brick.png" }
sway      = { type = "f32", default = 0.0, per = "instance" }   # an `Instance` field

[nodes]
uv     = { op = "uv" }
texel  = { op = "sample", texture = "albedo", uv = "uv" }
base   = { op = "mul", a = "texel.rgb", b = "tint" }
up     = { op = "vec3", x = 0.0, y = "sway", z = 0.0 }
lit    = { op = "engine:functions/cook_torrance", base_color = "base",
           roughness = "roughness", metallic = 0.0, normal = "world_normal" }

[output]
color  = "lit"           # fragment: what the pixel is
offset = "up"            # vertex: added to the object-space position
```

- **A node** is a table named by its id: `op` (a built-in op, or a
  function's path), and its inputs by name.
- **An input** is a constant (a number, or an array for a vector) or a
  string naming where the value comes from:
  - a node (`"base"`), or one of its outputs (`"lit.color"`);
  - a parameter (`"tint"`);
  - a stage input (`"world_normal"`, `"time"`).
  
  A swizzle may follow (`"texel.rgb"`). Node ids and parameter names
  must not clash (an error naming both).
- **The outputs** depend on the domain (§3). Each has a default: no
  `offset` means no offset.
- **Parameters** are `f32`, `vec2`, `vec3`, `vec4` or `texture`, with a
  default. `per = "instance"` makes one a `struct Instance` field (set per
  draw, as `InstanceValues` is now); the default is per material.
  With a fixed tick, values the game sets are drawn on their way from one
  tick's to the next's; `smooth = false` makes one change at once (a
  picture's number, a time), as a `bool` always does. It isn't part of the
  shader's key: the material says it (`at_once`), the shader is shared.
  A texture's `filter` is how it looks magnified: `"linear"`, smooth, or
  `"nearest"`, sharp pixels, for pixel art. Not in the key either: the renderer
  has one sampler for each, shared by every material, and a texture's slot
  is bound with the one it asks for.
- **Constants** (`metallic = 0.0`, `x = 0.0`) are code (M9), as a
  function's are (π, the 0.04 in Fresnel): written into the shader as
  literals. A value meant to differ between materials sharing a shader
  is a parameter. An input a material's call leaves to its default is a
  slot (M18).
- **`interpolate`** (`{ op = "interpolate", value = "..." }`): its input
  is computed per vertex and interpolated across the triangle, as
  Unreal's *Vertex Interpolator*. The only way to choose a stage, and
  only an optimisation: without it, everything that reaches `color` runs
  per pixel.
- **An optional `[layout]` table** keeps node positions for the
  inspector (`base = [320, 80]`; also a function file's); the compiler
  ignores it. The inspector writes it when nodes are moved, naming every
  box it draws: nodes by id, `output`, a constant `"<node>.<input>"`, a
  parameter or stage input, drawn once per input reading it, as
  `"<name>@<node>.<input>"` (`"tint@base.a"`; a plain `tint`, saved
  before, places the first and goes at the next save), a swizzle
  `"<source>.<part>"`;
  inside a `for_each`'s body the same, after the node's id
  (`"light/diffuse"`). A function's graph, opened from a material, saves
  into the function's own file.
- **An optional `[comments]` table** holds notes for people (owner,
  2026-12-04), in a material or a function: `why = { text = "…", node =
  "slope" }` sits on that box (any name `[layout]` uses: a node,
  `output`, a constant's `"<node>.<input>"`; a parameter's name puts it
  on the parameter's first copy); without `node`
  it floats, placed by `[layout]`'s `"#why"`. In a `for_each`'s body the
  id (and `node`) start with the node's: `"light/why"`. The compiler
  ignores them; the inspector draws, adds, edits and removes them.

### 2.2 A material function

```toml
# as engine:functions/lambert was, before it was WGSL (2.4)
[inputs]
base_color = "vec3"
normal     = { type = "vec3", default = "world_normal" }    # unless the call says
position   = { type = "vec3", default = "world_position" }

[outputs]
color = "vec3"

[nodes.light]                # see 2.3
op   = "for_each"
over = "lights"
init = [0.0, 0.0, 0.0]

[nodes.light.body]
l       = { op = "light_direction", light = "item", position = "position" }
n_dot_l = { op = "saturate", x = { op = "dot", a = "normal", b = "l" } }
next    = { op = "add", a = "acc", b = { op = "mul", a = "item.color", b = "n_dot_l" } }

[nodes.light.output]
acc = "next"

[output]
color = { op = "mul", a = "base_color", b = "light" }
```

- **A function** is a graph with named, typed inputs and outputs. In a
  material, it's a node whose inputs and outputs are those.
- An input may have a **default**, used when the call leaves it out: a
  value, or a stage input of its type (`"world_position"`), so a shading
  model lights the pixel it's on unless told otherwise.
- A function calls other functions; a cycle is an error that names it.
- **Built-in ops** (the compiler's own, each a small piece of WGSL):
  - arithmetic: `add`, `sub`, `mul`, `div`, `neg`;
  - functions: `dot`, `cross`, `normalize`, `length`, `mix`, `clamp`,
    `saturate`, `pow`, `exp`, `sin`, `cos`, `fract`, `floor`, `min`,
    `max`, `step`, `smoothstep`, `reflect`, …;
  - building vectors: `vec2..4` (from f32s), `append` (vec3 and f32: a
    vec4); a swizzle splits them (`"n.xy"`);
  - comparisons and choice: `select` (both sides are computed, then one
    is picked: for cheap per-pixel choices) and `branch` (a real `if`:
    only the side taken runs, so a branch on a parameter, the same for
    every pixel of a draw, skips the other side's work almost for free;
    one on a per-pixel value costs both sides where pixels of a warp
    disagree);
  - textures: `sample`;
  - stage inputs: `uv`, `position` (object), `world_position`,
    `world_normal`, `world_tangent`, `view_dir`, `time`, `vertex_color`,
    `screen_uv`, `lights`, …;
  - `for_each` (§2.3) and `interpolate`.
  
  Types are inferred. A scalar widens to a vector (as WGSL's `vec3(x)`);
  anything else that mismatches is an error naming the node and input.

### 2.3 `for_each` (M13)

A node that runs its **body**, a graph of its own, once per item of a
list, and **folds** the results: the body gets the item and the value
so far (`acc`), and its output is the next value. The node's output is
the last one. A sum over lights is a fold whose body adds.

```toml
[nodes.direct]
op   = "for_each"
over = "lights"              # a list: today only `lights`
init = [0.0, 0.0, 0.0]       # acc before the first item (its type is acc's)

[nodes.direct.body]          # run per light; reads `item`, `acc`, and the outer graph
l       = { op = "light_direction", light = "item", position = "world_position" }
n_dot_l = { op = "saturate", x = { op = "dot", a = "world_normal", b = "l" } }
added   = { op = "mul", a = "item.color", b = "n_dot_l" }
next    = { op = "add", a = "acc", b = "added" }

[nodes.direct.output]
acc = "next"                 # the value the next item gets
```

- The body reads the outer graph's nodes, parameters and stage inputs
  by name, as any node does. Outer nodes are computed once, before the
  loop, not per item.
- `item` has the list's element type: a light has `kind`, `color`,
  `intensity`, `position`, `direction`, `range`. `light_direction` and
  `light_attenuation` are built-in ops over a light.
- An accumulator of several values (diffuse and specular, say) is a
  `vec4`, or two `for_each` nodes over the same list. Records can come
  later if functions need them.
- Generated as a WGSL `for` loop over the list's count (the lights
  uniform carries it), with `acc` a `var`.
- **Nested inline nodes** (`x = { op = "dot", ... }` above) are allowed
  anywhere an input is: shorthand for a node with a generated id.

### 2.4 A function in WGSL (built, 2026-12-27)

Maths with several steps reads better as code than as a graph, so a
function may be a `.wgsl` file instead of a `.function.toml`:

```wgsl
// functions/wrapped.wgsl, called by { op = "functions/wrapped", base_color = ... }
fn wrap(d: f32, by: f32) -> f32 {
    return saturate((d + by) / (1.0 + by));
}
fn wrapped(
    base_color: vec3<f32>,
    normal: vec3<f32>,    //= world_normal
    position: vec3<f32>,  //= world_position
    by: f32,              //= 0.5
) -> vec3<f32> {          //= color
    var light = okami_ambient();
    for (var i = 0u; i < okami_light_count(); i += 1u) {
        let item = okami_light(i);
        let n_dot_l = dot(normal, okami_light_direction(item, position));
        light += item.color * item.intensity * okami_light_attenuation(item, position) * wrap(n_dot_l, by);
    }
    return base_color * light;
}
```

- **The function named as the file is the node**: its parameters the
  inputs, what it returns the output. Others in the file, structs and
  constants are its own; two files may use the same names (the compiler
  adds a suffix made from the file's path and text to each).
- **`//=` on a parameter's line** is its default, as in a graph's
  `default`: a number, `[1.0, 0.0]`, or a stage input. On the line of
  the `->` it names the output (else it's `out`). An ordinary comment to
  WGSL, so other tools read the file too.
- **Returning a struct** of the file's gives an output per field.
- **It can read** the lights (`okami_light_count`, `okami_light`,
  `okami_light_direction`, `okami_light_attenuation`), `okami_ambient`,
  `okami_env_brdf` and `okami_shadow`. Not bindings.
- **A texture is an input** (`map: texture_2d<f32>`, given a texture
  parameter), read with `okami_sample(map, uv)`, by that parameter's `filter`
  (the compiler passes its sampler along); `triplanar` is one. Never
  put inside a `branch`; per vertex the top mip is read, by a copy of the
  function. WGSL's own `textureSample(map, material_sampler, uv)` is per pixel
  only (`material_sampler`, right after a texture: that texture's).
- **Called as any function**, by the same path, from materials and graph
  functions. Both files at one path is an error. It can't call a graph.
- **Checked by naga**, the parser wgpu itself uses, when the content is
  built; errors have the file's line.
- **Not in textures** (`domain = "texture"`): those are baked on the CPU,
  which has nothing to run WGSL with: write it in Rust (§2.7). Nor in mesh graphs.
- **Derivatives** (`dpdx`, `fwidth`): per pixel only (an error where a
  value is computed per vertex), and such a call is never put inside a
  `branch`.
- **A shader's key** has the file's whole text, comments too.
- In the inspector, stepping into the call shows the code; the arrow
  opens the file.

- **Loops: check what they make on a Mac.** wgpu guards every loop
  against running for ever, and Metal's compiler (macOS 27.3) made wrong
  numbers of some guarded ones (2026-12-27: nested loops, or a light
  chosen by `if`s in one; loops over the scene's lights are right). A
  small fixed loop is safer written out.

### 2.5 The engine's functions in Rust (built, 2026-12-27)

A function that textures use too has to run on the CPU and on the GPU.
Those of the engine's are written once, in Rust
(okami-asset `src/functions.rs`), in a module marked
`#[material_functions]`:

```rust
#[output(value)]
pub fn checker(#[default(uv)] uv: Vec2, #[default([8.0, 8.0])] cells: Vec2) -> f32 {
    let cell = floor(uv * cells);
    fract((cell.x + cell.y) * 0.5) * 2.0
}
```

- **Rust compiles it**, for baking; **the macro writes it in WGSL**
  (okami-material-derive, by okami-material-rust), read from then on as a `.wgsl` file is
  (§2.4): one instruction where it's called, its code in the shader.
- **`#[default(..)]`** on an input, **`#[output(name)]`** on a function
  returning one value; a struct of the module's gives an output per field.
- **A small part of Rust**: `let`, `let mut`, `if`, `for` over a fixed
  range (each step written out, see §2.4 on loops), vectors, swizzles
  (`v.xy()`), calls, and on a `u32` `^`, `>>`, `wrapping_add` and
  `wrapping_mul` (`bits(x)`: a number's). A macro sees no types, so the maths is
  `functions::math`'s, with WGSL's names *and* types: what Rust accepts
  there, WGSL does. Anything else is a compile error at its line.
- **A project's own** go in files of its content folder, one each: §2.7.
- **The same numbers on both** is a test (okami-visual
  `tests/shading.rs`): every function at 64 points.
- **`hash` is made of whole numbers** (PCG2D, on the bits of its point;
  2026-12-31), so noise is the same on every GPU and in baked textures. It
  was a sine times 43758, and GPUs' sines differ by enough to make other
  noise of it: write no hash that way in a project's WGSL either. Only a
  point that's itself the same is hashed the same: whole numbers (a cell)
  are, a computed `uv` may differ in its last bit.
- Its variables can be seen where a material calls it (§2.6), not where a
  texture does.

### 2.6 Seeing a variable (built, 2026-12-27)

Step into a call of a function in WGSL or Rust in the inspector and click
a variable: the preview draws it on the material ball, as that call
computes it (the call itself, until one is picked). A number or bool is
grey, a vec2 red and green, a vec3 its colour, a vec4 its rgb.

- **Where it's clicked matters.** Where a statement sets it (`let d =`,
  `light +=`): its value after that. Where it's read: what's read. A
  field (`item.color`) can be clicked; a whole struct has no colour.
- **Which time.** Code in a loop or a helper may run a place more than
  once: the bar over the code picks the 1st, the 2nd... (in `lambert`, by
  light). **Magenta**: the code doesn't get there, for that pixel.
- **A sprite or text** keeps its opacity round the value, unless the call is
  what makes the opacity: then the whole sprite shows.
- **How:** a copy of the function records the value where it's written
  into a private variable, and a function around it returns that instead
  (okami-asset `graph/variable.rs`; `view_variable`). Only the preview
  compiles it, and only the call looked at uses it.
- **In Rust**, a place is matched to the WGSL made from it by counting
  where its name is written, a fixed `for`'s body once per step; where the
  counts differ (`TAU`, a number in the WGSL) it can't be clicked.
- **Not in a texture**: it's baked by the compiled Rust, which has no
  such copy.
- It's named by its function, name and count (`lit/ggx:denom#1@0`), so an
  edit elsewhere in the file keeps it, drawn again when saved.

### 2.7 A project's function in Rust (built, 2027-01-01)

A function textures and materials both call, in a file of the content
folder:

```rust
// functions/stripes.rs, called by { op = "functions/stripes", count = 6.0 }
use okami_asset::functions::math::*;

/// Soft stripes across `uv`.
#[output(value)]
pub fn stripes(#[default(uv)] uv: Vec2, #[default(4.0)] count: f32) -> f32 {
    smoothstep(0.2, 0.3, abs(fract(uv.x * count) - 0.5))
}
```

- **The function named as the file is the node**, as in a `.wgsl` file
  (§2.4); others, structs and constants help it. `pub` and the `use` line
  change nothing: with them, the file's text can move into the engine's
  module as it is.
- **The same part of Rust as the engine's** (§2.5): no methods but swizzles,
  no `while`, no crates, `#[default(..)]` and `#[output(..)]`. It can't read
  lights or textures (that's WGSL's), nor call the engine's functions or a
  graph: give it what they make as an input.
- **No compiler is run.** A project's content is built by a program that's
  already compiled, so a `.rs` is read as it's built: a change is seen at
  once in the preview, in the browser's bundle there's nothing to load, and
  a file can't do anything but sums.
- **In a shader** it's the WGSL written from it, one instruction where it's called.
- **In a texture** that same WGSL runs on the CPU, as naga typed it
  (okami-asset `graph/interpret.rs`), a step at a time per
  texel: about 8 times slower than the engine's compiled ones (512² of `fbm`,
  five octaves of noise: 0.9 s against 0.1 s, 4 cores). Noise itself is best
  left to the engine's nodes.
- **rustc doesn't see it**: naga checks the types, by WGSL's rules, which are
  nearly Rust's. It takes a few things rustc wouldn't (`x * 2` of an
  `f32`). Errors have the file's line, though what naga says is about WGSL
  (`vec3<f32>`, not `Vec3`).
- **Not for particles** (`start`, `update`: WGSL), nor in mesh graphs, which
  call no functions yet.
- **If what the interpreter computes changes**, raise
  `GeneratorImporter::VERSION`, as for the engine's functions.
- The example: `static_mesh`'s cobblestones (`functions/cobble.rs`).

### 2.8 Reading the engine's own code (built, 2027-01-02)

A node that is a Rust function of okami's (a mesh's `tuft`, `sphere`, `pipe`;
a texture's `blur`, `height_normal`; lines' `curve`) opens as a function in
code does, by the arrow on it, and shows that Rust. There, and for the
engine's functions (`fbm`, `lambert`), the file button opens okami's source
at the line.

- **What's shown is what runs**: the text is in okami as it was compiled
  (okami-asset `graph/source.rs`, a table of op, file and function), the
  function cut out of its file. A test fails if one is moved or renamed.
- **The file** is the project's own okami (`.okami`); no button where its
  source isn't there.
- **Not for the other built-in ops**: `mix` or `mul` is one instruction,
  `scatter` a few lines among others'.
- Its variables can't be seen: it's compiled Rust (§2.6).

## 3. Domains and outputs (Proposal)

| Domain | Outputs (stage) |
|---|---|
| `mesh`, `skinned` | `offset`, `normal` (vertex); `color` (vec4, or vec3 with `opacity`) (fragment) |
| `sprite`, `text` | `color`, `opacity` (fragment) |
| `sky` | `color` (fragment) |
| `post` | `color` (fragment): an effect over the picture so far ([render-stack.md](render-stack.md) §5) |

The prelude of each domain stays the contract: it fixes the vertex
inputs and the stage inputs. The generated `vs_main` and `fs_main`
replace today's hand-written ones. (Since 2026-12-09 it also writes
`fs_coverage` and `fs_id`, the passes' variants: render-passes.md §3.)

The shading model is not a property of the material, as it is in Unreal.
It's a function node that `color` is wired to. A material without one is
unlit.

## 4. The compiler (Proposal)

In okami-asset, beside the importers (`okami_asset::graph`), so
the content builder, the runtime and the inspector all share it:

1. **Read:** the material, and the functions it names (recorded as
   dependencies, the way scenes name assets: changing a function rebuilds
   the materials that use it). `engine:` functions come from the
   engine's embedded files.
2. **Check:** types inferred along the graph. Errors are values, each
   naming its file, node and input; a broken material fails alone.
3. **Expand:** function nodes are inlined; `for_each` bodies stay
   bodies.
4. **Place in stages:** walking back from each output:
   - a vertex output's nodes run in the vertex stage;
   - a fragment output's nodes run in the fragment stage, except what's
     upstream of an `interpolate`, which runs in the vertex stage;
   - a node that both stages need is computed in both;
   - a node that only exists in one stage, used in the other, is an
     error (`screen_uv` feeding `offset`, say).
   
   The result is **one graph per stage**, with each `interpolate`
   becoming a varying.
5. **Simplify:** common subexpressions merged; nodes no output reaches
   dropped, with the parameters only they used. Numbers stay literals
   (M9); folding them is the GPU compiler's.
6. **Canonicalise:**
   - parameters become slots, numbered in order of first use, so their
     names and values don't matter (M8); numbers are part of the code
     (M9);
   - node ids become their position in a topological order, ties broken
     by content.
   
   The result is the **compiled graph** of each stage, a value with a
   canonical text form.
7. **Generate:** WGSL from the domain's prelude, a `struct Material` of
   the uniform slots, `struct Instance` of the per-instance ones,
   `texture0..n` for the texture slots, and `vs_main` and `fs_main` from
   the stage graphs. Today's reflection (`ParamLayout`) works on it
   unchanged.
8. **Bindings:** per material, each slot's value (a parameter's default
   or a constant), parameter name → slot, and its textures in slot
   order. `MaterialValues` and `Param::new("tint")` keep working by
   name: the material backend maps names to the shared shader's slots.
   Constants have no name, so code can't set them.

## 5. The shader registry (Proposal)

- **At build time** the content builder keeps the project's compiled
  graphs: key = (domain, a hash of each stage's canonical text), with
  the full text kept so a hash collision can't merge two shaders. A
  material's compiled file names its shader by that key.
  - The shader is written once, to
    `target/content/@shaders/<key>.shader`.
  - The manifest records which materials use each shader. A shader no
    material uses is deleted.
- **At run time** a material's shader is an ordinary
  `Resource<Shader>` at that generated path: loaded once, counted, and
  released when its last material goes. Content waits for it before
  sending the material, as it does for the assets a scene names.
- **Editing a material** that only changes values, textures, constants
  or blend rebuilds its bindings, and nothing is recompiled. A change to
  the graph finds or makes another shader.
- **Pipelines** are shared per (shader, blend, double-sided), as now.
  With fewer shaders there are fewer pipelines, and passes batch more.
- **`.wgsl` content files go** (M7; back since 2026-12-27 as functions,
  §2.4, not as shaders). `Shader` stays an asset kind, but
  only the compiler makes them; `ShaderImporter` and `ShaderKind` from
  TOML are retired, and the domain moves to the material.

## 6. Lights (M11)

- **`Light` components** in the scene: directional and point, with
  colour and intensity (a point light also a range), from scene files
  and stores, sent to the renderer like other `RenderSet` components.
- **The first 16** (directional first) go into a `lights` buffer in
  group 0, with their count, beside the globals (built: a uniform of
  fixed size, binding 1, rather than a storage buffer: 16 fit, and
  every backend has uniforms in every stage).
- **Graphs read them** as the `lights` list, through `for_each`.
- **The contract** the generated WGSL uses (step 3), which the renderer
  declares: `struct OkamiLight { position: vec3<f32>, kind: u32, color:
  vec3<f32>, intensity: f32, direction: vec3<f32>, range: f32 }` (`kind`
  0: directional, 1: point), `okami_light_count() -> u32` and
  `okami_light(i: u32) -> OkamiLight`. The shader writes its own
  `okami_light_direction` and `okami_light_attenuation` from them.
- **Shadows** came later (render-passes.md); **ambient light** too
  (ambient.md, 2026-12-11): a scene's `Ambient`, the `ambient` op
  (`okami_ambient()`), and the environment BRDF table (`env_brdf`,
  `okami_env_brdf`) through which `cook_torrance` reflects it. Light from
  a sky's own material (image-based lighting) is still to come.

## 7. Built-in functions (M10)

Embedded in the engine and addressed as `engine:functions/<name>`. They
are in okami-asset, shown by the inspector like any other: the shading
models and `triplanar` in WGSL (§2.4; `content/functions/`), the rest in Rust (§2.5; `src/functions.rs`). A project's own functions are content files.

- **Shading models:** `unlit`, `lambert`, `blinn_phong`, `cook_torrance`
  (GGX, Smith, Schlick); each loops over `lights`.
- **Primitives:**
  - `fresnel_schlick`;
  - `normal_from_map` (tangent space, M12);
  - `rim`, `triplanar`, `sample_inside`, `remap`, `rotate_uv`;
  - `noise` (value and gradient);
  - `srgb_to_linear` and back.

## 8. Tangents (M12)

`Vertex` gains a `tangent: vec4` (xyz, and the bitangent's sign in w).
Primitives generate them. Imported meshes read them, or compute them
(MikkTSpace) when the file has none. The mesh and skinned preludes pass
them on as the `world_tangent` stage input.

## 9. The material inspector (built: step 8)

Built as proposed, with egui-snarl (okami-ui's `MaterialGraphView`), and
more about values: typed pins with icons, constant / parameter / stage
input nodes, colour swatches, texture thumbnails, a node's every output.
See Built so far and docs/agents/okami-vscode.md.

A VS Code webview, like the content browser: the same wasm module
(`okami-webview`), a new app `material`. It opens from a material in the
content browser or the Projects tree (*Inspect Material*).

- **The graph:** drawn as nodes and wires (egui-snarl, already in
  okami-ui), laid out in columns back from the output (each node just left of
  the first node reading it), unless the file's `[layout]`
  says otherwise. Read-only to begin with.
  - Clicking a function node opens its graph; a `for_each` opens its
    body.
  - A toggle switches between the **authored** graph and the
    **compiled** ones, a graph per stage with slots and canonical order,
    which shows why two materials share a shader.
  - Each node is coloured by the stage the compiler placed it in.
- **Bindings:** each slot with its parameter (or constant), type and
  value.
- **Shader:** its key, the generated WGSL (each slot and texture read
  annotated with this material's name: `material.s0/* base_color */`,
  since the shared text is numbered), and the other materials that
  share it, each one a link.
- **Errors** in place: the node and input a message names are marked.
- **Where the data comes from:**
  - `okami-content-builder --inspect <material>` prints an
    `okami_protocol::material::MaterialInspection` (JSON), as
    `--describe` prints the schema now;
  - the extension runs it again when the material, or a function it
    uses, changes.

- **Preview** (owner, 2026-12-04; built): a resizable square pinned to
  the inspector's top-right corner (2026-12-28; from 2026-12-07 until then
  in VS Code's Properties tab), for a generator's output while its
  inspector is open: the material (or the
  selected node) drawn by the real renderer on
  a stand-in scene for its domain (a material ball on a floor, a swaying
  skinned tube, a sprite, text, the sky itself), turned by dragging. It
  runs in the project's helper, the scene editor's (crates/okami-preview;
  the webview can't run wgpu), streaming frames. Saving the material or
  a function redraws it, a new shader or another domain included;
  Bindings' values can be changed for it (not the file). See
  docs/agents/okami-preview.md.

Moving nodes is saved into `[layout]` (owner, 2026-12-04). Editing the
graph itself in the inspector (wiring, adding nodes, writing the TOML
back) is a later step; the format allows it, since every node has an id.

## 10. Open

- **Static switches** (Unreal's compile-time parameters, one shader per
  value): later, perhaps never. A `branch` on a parameter already skips
  the work not taken (the whole draw takes one side); what a static
  switch saves beyond that is the registers the untaken side reserves
  (occupancy) and optimisation across the branch. Worth it for heavy
  optional features if profiling shows it. They'd be resolved before
  canonicalisation, so the registry would share them as it is.
- **The inspector** is in VS Code (step 8). In the engine's window too?
  The app is plain egui, so it could be.
- **`for_each` over other lists:** only `lights` now. Later perhaps
  instance arrays or a material's own list parameters?

## 11. Build order (Proposal)

1. **The graph model** (okami-asset): the TOML format, built-in ops,
   inline nodes, `for_each` bodies, types and checking, errors naming
   node and input. Tests.
2. **Functions:** `.function.toml`, `engine:` paths, expansion, cycles,
   dependencies.
3. **The compiler:** stage placement and `interpolate`, simplification,
   canonicalisation (slots for parameters and constants), WGSL per
   domain, bindings. Tests: equal graphs with different names and
   constants give one compiled graph; the generated WGSL validates with
   naga for every domain.
4. **Tangents** (§8) and **lights** (§6) in the renderer.
5. **The built-in functions** (§7).
6. **The registry** in content: shaders by key, written once, the
   manifest's users, unused ones deleted, value-only edits compiling
   nothing. **Done:** a graph material (one with `domain`) compiles
   through a `CompileContext` (M14) to a `.material` naming
   `@shaders/<key>`, with `parameters` (name → `s0`/`i0`/`texture0`)
   and `instance` values; the shader (its WGSL, then the canonical text
   as comments) is a shared output the build writes once after every
   compile. The manifest records each source's `dependencies` (function
   files read → MD5: changing one rebuilds it) and `shared` outputs (one
   named by nothing is deleted). A collision fails the later material
   (M16). Old `shader = "x.wgsl"` materials still build (M15).
7. **The renderer and the examples:** a material's bindings over a
   shared shader (name → slot). Every example's shader becomes a graph;
   `.wgsl` content and `ShaderImporter` go. Golden images: the same
   where the graph computes the same thing; new ones (for the owner)
   where they're now lit by lights. **Done** (see Built so far): every
   graph computes what its shader did, so no golden image changed; the
   examples' fixed lights stay until the owner wants them lit by
   `Light`s.
8. **The inspector** (§9): protocol types, `--inspect`, the webview app.
   **Done** (see Built so far).
9. Docs: okami-asset.md, okami-content.md, okami-visual.md, okami-vscode.md,
   AGENTS.md, decisions.
