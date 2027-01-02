# okami-asset

Implements [design/assets.md](../design/assets.md) (assets by path) and
steps 1–2 of [design/render-blocks.md](../design/render-blocks.md) (the
importers; the shader, mesh, skeleton and material kinds). What the
engine sees of an asset is a **front end** (`Texture`, `Font`, `Shader`,
`Mesh`, `Skeleton`, `Material`) in a reference-counted **`Resource<T>`**, from the global
**`registry()`**. Content (loading) and the renderer (backends) both
depend on this crate and find each other by its tags.

## Files

- `lib.rs`: crate docs, re-exports.
- `env_brdf/` (design/ambient.md): the environment BRDF table. `bake.rs`
  (plain `std`: `cargo xtask env-brdf` includes it by `#[path]`; Karis's
  importance-sampled integral, `k = alpha / 2`; `f16_bits`/`f16_value`),
  `env_brdf.rg16f` (checked in, compiled in), `bytes`, `texel`, `lookup`
  (bilinear like the GPU's sampler: the evaluator's `env_brdf`). A test
  bakes texels again: change the bake (or `cook_torrance`'s D or G) and
  run `cargo xtask env-brdf`.
- `graph/` (docs/design/materials.md, step 1): material graphs.
  - `types.rs`: `Type` (f32, vec2..4, bool, texture, light, lights;
    `fits`: same, or an f32 widened to a vector), `Constant` (from TOML:
    a number, 2 to 4 numbers, a bool).
  - `domain.rs` (asset-graphs.md): `Domain` (`Shader(ShaderKind)` or
    `Texture`; `name`, `shader()`, `is_texture`, `ALL`, `FromStr`) and
    `TextureSettings` (`size` → width/height, `srgb`, `mips`; at most
    `MAX_SIZE` 4096).
  - `file.rs`: `MaterialGraph` (`domain: Domain`, blend, double_sided,
    `texture: TextureSettings`, `Parameter`s, `Graph`, layout; a
    material's keys in a texture graph, or the other way round, are
    errors), `FunctionGraph`
    (`FunctionInput`s with optional defaults: an `InputDefault`, a
    value or a stage input of the input's type; outputs, graph), `Graph`
    (`nodes` sorted by id, each followed by the nodes written inline in
    it; `output`), `Node` (`id`, `op`, sorted `inputs`, `body` for
    `for_each`, `inline`), `Input` (`Constant` or `Ref`), `Ref` (`base`
    and a path: output, light field, swizzle). Reading collects every
    problem; an inline node's id is `<owner>.<input>` (`n_dot_l.x`,
    `output.color`), which no reference can spell.
  - `ops.rs`: `OPS` (name, inputs, a typing `Rule`, doc), `builtin`,
    `stage_input` (ops without inputs are also names: `"uv"`),
    `light_field`.
  - `blocks.rs` (material-blocks.md step 1): **a graph as blocks**. `plan`
    walks the graph as the old checker did (inputs first, depth first, in
    file order), resolving every reference to the block and output it
    reads (innermost first: a body's `item` and `acc` (its `#head`), its
    nodes, the graph around it, then parameters or inputs, then stage
    inputs; a node may shadow a stage input, not a parameter), refusing
    cycles before they're links, and giving every error a place in that
    walk (`Sort`), so the blocks' errors sort into the old order. `run`
    builds the workstream (`GraphBlock` composites: the root, a call, a
    `for_each`'s body; `NodeBlock` leaves: op, constant (one per use),
    parameter, stage input, a function's input or output (`value`), a
    `for_each`'s `#head` and `#tail`, `#output`; `CompileBlock` when
    compiling), steps it once and reads each block's report (`Typed`,
    errors) back. On the wires: `Expr` (a `Value`: material `Type`, `Arg`
    (a `NodeTerm`, parameter, stage input, item, acc, constant) and a
    path, or nothing when the source failed and said so). A call is one
    block typed by the function's signature when checking
    (`Calls::Signatures`), a composite of the function's blocks when
    compiling (`Calls::Graphs`), keyed as expansion used to key them
    (`lit/base_color`, `lit/position.default`, `lit/<stage>`,
    `lit.color`); a body's nodes are `<for_each>/<id>` (also inside a
    call: `lit/light/n_dot_l`). `compile_keys` lists the keys (tests).
    `material_blocks`/`function_blocks` build and step the workstream for
    the inspector (compiling when the graph checks, else checking), whose
    block paths name nodes: labels are node ids, and the `for_each`'s
    head and tail are `for each` and `next run` (a space, which no id
    has, so a body's node `next` keeps its path).
    Output ports are keyed `out:<name>`, apart from inputs (`remap` has
    an input and an output `x`).
    A call inside a body gets the body's scope (`Root::bodies`): its
    nodes are in the loop, as the expansion put them (without it,
    `cook_torrance`'s light ops landed outside the loop; caught by
    okami-visual's `material_wgsl` test).
  - `check.rs`: `check_material`/`check_function` (and `_partly`) →
    `Typed` (each node's outputs by scoped id; a built-in op's one output
    is `out`) or every `GraphError`, done by the blocks. `Functions` (a
    signature by path; `NoFunctions`; any `Fn`), `domain_outputs`,
    `swizzle`. A failed node isn't reported again by the nodes that use
    it. One difference from before the blocks: a `for_each` whose `init`
    fails still has its body's own errors reported.
  - `library.rs` (step 2): `Library<S: FunctionSource>` (`Folder`,
    a `BTreeMap` of texts, `EngineOnly`): `function(path)` (read, parsed,
    checked with the library itself, cached; a cycle's chain named),
    `dependencies()` (project files read; `engine:` ones aren't files);
    implements `Functions` and `FunctionGraphs`. The engine's: `ENGINE_FUNCTIONS` (WGSL:
    the shading models, `triplanar` and `sample_inside` (a picture shown
    once: no line of its other side at the edges); none is a graph any more), files
    of `crates/okami-asset/content/functions/` (add a new one to its
    list), and `functions::engine` (Rust); `engine_functions()` names all.
  - `src/functions.rs`: **functions in Rust** (materials.md §2.5):
    `#[material_functions] mod engine`, from which the macro
    (`crates/okami-material-derive`; `okami-material-rust` translates) makes
    `FUNCTIONS: &[RustFunction]`: the WGSL, the Rust as written (shown by
    the inspector), and `run`, which `eval.rs` calls (`WgslFunction::cpu`).
    `functions/math.rs` is WGSL's maths in Rust, by `eval.rs`'s formulas.
    Changing what one computes: raise `GeneratorImporter::VERSION`; what the compiler writes into shaders: `graph::SHADER_VERSION`, which glTF files go by too.
  - **A project's `functions/<name>.rs`** (materials.md §2.7): `FunctionGraph::parse_rust`
    (`wgsl_function.rs`): `okami_material_rust::file` writes the WGSL (and which
    line each of its lines is from, for naga's errors), `read` takes it as any
    `.wgsl`, and `interpret.rs`'s `Program` is made of naga's module: registers
    and steps, run by `eval.rs` through `OnCpu::run` (the engine's: `OnCpu::Compiled`).
    A new function in `functions/math.rs` goes in okami-material-rust's
    `BUILTIN` and in `interpret.rs`'s `maths` too. `tests/rust_functions.rs`
    runs the engine's functions both ways.
  - `variable.rs`: **a variable of a function in code, seen** (materials.md §2.6):
    `WgslFunction::variables` finds the places, `seeing` makes the copy that records one
    (`view.rs`'s `view_variable` calls it in place of the function).
  - `wgsl_function.rs`: **functions in WGSL** (materials.md §2.4): `parse` reads the
    signature with naga into a `FunctionGraph` whose `wgsl` is set and whose
    graph is empty. Every consumer of a function's graph must look at `wgsl`
    first. A call is one block (`#wgsl`) and one `InstrKind::Call`;
    `CompiledMaterial::functions` are the texts its shader needs. The names
    a file may read are declared twice: `DECLARED` there (stubs, for naga)
    and `GLOBALS_WGSL` (okami-visual, the real ones): change both.
  - `import/gltf.rs`: **glTF scenes** (`.glb`; a `.gltf` only with its
    buffers and images embedded, `data:` URIs: a compile knows no path of
    its own, so files beside it can't be read; the error says to pack a
    `.glb`), imported, not edited. Compiles like a generator file: shared
    outputs and a redirect (`<file>.model`) whose whole is its default
    scene (`@scenes/<key>.scene`, a scene file's TOML: an entity per node,
    `Transform` with a quaternion `rotation`, `MeshDraw` naming
    `#mesh.<m>.<p>` and `#material.<i>`, a child per primitive when a mesh
    has several; names made unique) and whose parts are the meshes
    (`@meshes/`, triangles only, normals and tangents made when missing)
    and materials (the engine's `GLTF_MATERIAL`, `engine:materials/
    gltf.material.toml`: Cook-Torrance with base colour, normal,
    metal/roughness and occlusion maps; its graph's parameter defaults set
    per glTF material, then `compile_parsed` + `share_material`, so every
    glTF material shares one shader). Images become `@textures/<key>.ktx2`
    in parallel (rayon), base colour sRGB, the rest linear, capped by
    `GltfParams::max_texture_size` (1024: uncompressed KTX2, a 2048²
    texture is 22 MB). Loaded as itself it's a `Model` (its parts), an
    asset of its own so content has one loader per type. A `#part` in its
    scene resolves to the file (`LoadContext::resolve` takes glTF files
    as it does generator files) and `compiled_extension` sends every load
    of a glTF file, any kind, to its `.model`. Skins and animations (`import/gltf/skin.rs`, design/third-person.md §1):
    parts `#skin.<i>` (`@skeletons/`), `#anim.<name>` (`@clips/`, `import/clip.rs`) and
    `#material.<i>.skinned`; every skin has all the file's joints and the nodes above them;
    a skinned mesh is an entity at the top, joints aren't entities. Not drawn: shape keys, cameras, lights, points/lines, emissive maps (a material
    binds four textures), glass (`KHR_materials_transmission`: opaque).
  - `import/engine.rs`: other engine files under `engine:` paths
    (`ENGINE_FILES`, `include_str!` of `content/`): `GLTF_MATERIAL` (the
    glTF importer's), `DEFAULT_MATERIAL`,
    `engine:materials/default.material.toml`, a purple and
    orange checker (lambert) worn by a `MeshDraw` with no `material`;
    `SPRITE_MATERIAL`, what a `SpriteDraw` with no `material` is drawn in
    (alpha blended, its `image` × the sprite's colour). A sprite's `texture`
    becomes the path `engine:sprite/<texture>` (`sprite_material`), which is
    no file: `engine::load` fills the texture into the built sprite material
    (`material::with_texture`), so each texture has one material, loaded,
    shared and released like any other, all with one shader.
    `sprite_texture` reads the texture back from such a path.
    Prefabs too (`FIRST_PERSON`, okami-character's), read as they are.
    The rest is built on first load from the engine alone (`GeneratorBuild`,
    `CompileContext::detached()`), cached for the process; its shared
    files (`@materials/…`, never on disk) go into the `LoadContext`
    (`add_generated`), where content's `load` finds them too.
    `LoadContext::load` doesn't check `engine:` paths against the
    content folder.
  - `compile.rs` (step 3): `compile_material(material, functions)`
    (checks, then runs the blocks with calls as composites; their
    `CompileBlock` calls `lower` on the output's terms) →
    `CompiledMaterial` (`vertex`/`fragment` `StageGraph`s of `Instr`s,
    `varyings`, `uniforms`/`instance` `Slot`s, `textures`, canonical
    `text`, `key`, `wgsl`) or every error. The module docs explain the
    canonical walk and placement; `canonical_text` prints it
    (`operand_text` one operand; with `has_vertex_stage` and
    `output_stage` from `wgsl.rs`, public for the material inspector,
    `okami_content::inspect_material`).
  - `eval.rs` (step 5): `evaluate(compiled, &Point)` → each output's
    `Value`: the compiled stages run on the CPU (vertex first, its
    varyings handed on as they are), following the WGSL (widening, the
    light helpers). `Point { inputs, lights: Vec<PointLight>, textures,
    uniforms }` (`uniforms`: slot values in place of their own, by index).
    `apply_op(op, args, ty)`: one built-in op on values (the baker's
    per-texel ops). For tests, previews and baking; it panics on an op it
    doesn't know, so add each new op there too. A function in a `.wgsl`
    file gives zeros (only those in Rust run on the CPU); its values are tested on the GPU,
    okami-visual's `tests/shading.rs`.
  - `prefab.rs` (scene-generators.md §2.1): **the prefab ops** (`entity`,
    `prefab`, `combine`, `attach`, `place`, `repeat`, `scatter`,
    `with_billboard`: `Entities`,
    `[[entity]]` tables; `with_billboard`: a half shown near by and a card's request, which
    `import/billboard.rs` answers once the prefab is made, drawing it on the CPU with
    `import/capture.rs`, design/lod.md §7), run by `build.rs` a block per node (`plan_prefab`),
    saved as `@prefabs/<key>.scene`, which okami-ecs's `PrefabImporter`
    loads as a scene. What's written on a node beside its inputs is
    `Node::settings` (`Op::settings`: an entity's `components`, a
    tileset's `tiles`), strings in it naming outputs made full by `split`.
  - `lines.rs` (scene-generators.md §2.2): **lines**, what's drawn in a
    scene (`scene` → `lines`): `curve`, `resample`, `numbered`; copies
    on them (`on_points`, `on_lines`, prefab ops) and meshes along them
    (`pipe`, `ribbon`). `LinePoint::way` is the way a line went, kept when
    `numbered` leaves a point alone.
  - `bake.rs` (asset-graphs.md): **a texture graph (a generator's texture
    output, split out) baked a texture at a time.** `plan_bake(graph, functions, values, pictures)` → `BakePlan`
    (checked as a material, then planned from the output: per node a
    `Kind` (texel-wise `Op`, `Call` (the function compiled once as a
    texture graph of one call, its outputs the function's, run per texel
    with its inputs in `Point::uniforms`), `Sample` (a picture), `Lookup`,
    `Blur`, `Autolevels`, `HeightNormal`, `Output { name, settings }` (one
    per `[output]`, keyed `#out:<name>`)), its inputs' `Source`s (value,
    stage input, node output + swizzle, picture), its size from its
    `Resolution`); `textures()`: a `PlannedTexture { name, settings }` per
    output, `text()`/`key()` its canonical text (only the nodes it reads,
    numbered locally: names and the other outputs don't count, so two
    outputs or graphs computing one texture share it); `workstream()`:
    `Phased<Nothing, BakeGraph, Nothing>` labelled start/bake/done,
    `BakeGraph` a `BakeNode` per node (keyed by node id, an input per
    node it reads, output `textures`: `Fields`) and an `Encode` per output
    (`#encode:<name>`; 8-bit RGBA: f32 grey, vec2 red/green, vec4's w
    alpha; sRGB-encoded when `srgb`); `bake()` steps it once (texels per
    output). A texture graph's `[output]` names are free (blocks.rs's
    `OutputPlan::Free`, by domain), at least one; `[textures]` gives an
    output its own `size`/`srgb`/`mips` (`TextureOverride`,
    `MaterialGraph::output_settings`).
    `Field`: f32 texels of a `Type`, `at`, `sample` (bilinear, wrapping).
    A texture's stage inputs are `wgsl::TEXTURE_INPUTS`; it has no WGSL.
    The whole-texture ops (`Rule::Texture` in ops.rs: `lookup`, `blur`,
    `autolevels`, `height_normal`) are refused by lowering (a material,
    or a function run per texel).
  - `generator.rs` (scene-generators.md step 1): **generator files**
    (`.gen.toml`: `[parameters]` and `[generators.<name>]`, each with
    `[nodes]` and `[outputs]`, values whose type says what is saved (`OutputKind::of_op`; no `kind`): texture, brush set, prefab, material or
    mesh), in a scene (beside its `[[entity]]` tables, which it skips) or
    a library (`GeneratorFile::LIBRARIES`: `.material.toml`, `.mesh.toml`, `.texture.toml`, `.brushes.toml`, `.particles.toml`
    by the kind it makes, `.gen.toml` for several; its path alone is its main output, `main_output`: its only one, or the one its others are for). `GeneratorFile::parse` (other top-level keys
    refused), `holds(path)` (a scene or a library), `is_library`,
    `section(text)` (the file without entities: what a build checksums).
    `split(functions)` → a `SplitOutput { part, made: Split, reads }` per
    output in build order (textures, meshes, materials, each after what it
    reads): a texture graph of one output (domain texture, the output's
    name) or a material graph holding only the nodes it reads, with
    references rewritten (an output by name or `#gen.out` → a texture
    parameter defaulting to its part, `scene.x` → parameter `scene__x`,
    another file's output → `file_<hash>__gen__out`; `__` is refused in
    a generator's own names), checked by `check_material`; a mesh output
    likewise a graph of one output (domain `geometry`, not in
    `Domain::ALL`: no file names it), its value typed `mesh` (`Type::Mesh`,
    not in `Type::ALL`: nothing is declared one) by the op table's mesh
    ops (`cube`, `quad`, `sphere`, `tube`, `tuft`: `Rule::Mesh`, inputs `f32`, some
    with defaults: `Op::defaults`, `default_of`; the checker lets those be
    left out, the inspector shows `default 16.0`). Added checks: only texture outputs are read
    in graphs; a node read by a material and by a texture or mesh output is
    an error (G12); a whole-texture op in a material (the compiler's
    refusal, checked early); output cycles, named by path. A reference by
    part is read only where `read_nodes_with(.., parts = true)`
    (`Ref::parse_part`: base `<path>#<gen>`, path the output).
    Errors: `GeneratorError { generator, error: GraphError }`.
    `split_partly` keeps what did split beside the errors (the inspector
    shows one generator while another is broken).
  - `wgsl.rs`: per-domain tables (`stage_input`: the WGSL of each stage
    input in each domain's stage; `has_vertex_stage`, `output_stage`,
    `MAX_TEXTURES`) and `generate` (also `fs_coverage` and `fs_id`, the
    passes' variants, from only the instructions `discard` and the
    opacity need: `variants`, `needed`). Its names are the preludes'
    (okami-visual `*/prelude.wgsl`, `material.wgsl`): change both
    together, and run okami-visual's `tests/material_wgsl.rs`.
  - `mod.rs`: `GraphError { node, input, message }` (`node` is
    `"output"` for the graph's outputs).
  - Tests: `tests/graph.rs`, `tests/functions.rs`, `tests/compile.rs`,
    `tests/generators.rs`,
    `tests/builtins.rs` (each engine function's values, through `evaluate`),
    `tests/wgsl_functions.rs`, `tests/rust_functions.rs`;
    the WGSL is validated in okami-visual's `tests/material_wgsl.rs`.
- `key.rs`: `AssetKey { id, generation }` (`Copy`, not counted): `id`
  names the path for the life of the process, `generation` counts its
  resources (a path loaded again after its release is the next one).
- `resource.rs`: `Asset` (front end → `Data`, `KIND`, tags `LOAD`,
  `LOADED`, `RELEASE`), `LoadState`, `Resource<T>` (`Arc<Inner<T>>`:
  key, path, atomic state, `OnceLock` front end and error; `get`,
  `state`, `is_loaded`, `error`; loaders call `fulfil`/`fail`, which
  settle once), `WeakResource<T>`. `Inner`'s `Drop` tells the registry.
  `Dependency`: a counted resource of any kind (`Arc<dyn AnyInner>`:
  `key`, `path`, `kind`, `state`, `is_settled`), from `&Resource<T>`.
- `registry.rs`: `registry()` (a `LazyLock`), `Registry` (`Arc<Shared>`;
  `new()` for tests): `load` (live resource, else a new one and a
  `LoadRequest::Load`), `insert` (generated: fulfilled at once,
  `LoadRequest::Insert` with the data; first wins), `get`, `is_alive`
  (key and generation), `take_released` (for content). One mutex over
  path entries and, per kind (`TypeId` → `Kind<T>`), the live map
  (id → generation + `Weak`) and the release queue.
- **`Registry::replace`**: another asset live at a path that has one, under a
  new generation; whoever holds the old one keeps it till they let go, and
  whoever names the path must load it again (the scene editor's `generate`).
- `message.rs`: `LoadRequest<T>` (`Load(weak)` / `Insert(weak, data)`),
  `Loaded<T> { key, path, result }` (sent for failures too; `result` is
  `Contents { front: Arc<T>, data: Arc<T::Data> }` or the error;
  `Loaded::settle` / `inserted` make one; `Loaded::announce` makes one
  and returns the settling as a `Settle<T>` to `apply` after sending
  (content does: what's settled has its mail out); a kept `Loaded` holds a copy of
  the front end, so its resources too: backends keep only data),
  `Release<T>
  { key, path }`, `ContentPort<T>`: a `MailSender<LoadRequest<T>>`
  (`new`, `from_engine` finds the inbox providing `T::LOAD`) or a function
  (`from_fn`): `direct::<I>(root, loaded)` loads source files on the
  caller's thread (`import::load_file`) and hands `Loaded` to
  `loaded` (with an empty `LoadContext`: files naming other assets
  fail); `direct_in::<I>(root, &cx, loaded)` loads those through `cx`,
  holding it weakly (`WeakLoadContext`: no cycle when the port is in
  `cx` itself); `loading_in(&cx, load, loaded)` is the same with any
  load function (`direct_in` is it with `load_file`; okami-preview's
  thumbnails load the compiled content with `okami_content::load`);
  `made_in_code(loaded)` passes inserts on and fails loads.
  `import::load_file::<I>(root, path, cx)` (public, for hot reload) is
  a direct load: it compiles with a `CompileContext::new(root)` (so a
  material reads its project functions) and keeps the shared outputs in
  `cx` (`LoadContext::add_generated`/`generated`); a path starting with
  `@` (`@shaders/<key>`) loads those bytes, already compiled. So a
  material graph loads without content, its shader generated, shared by
  every material computing the same thing.
- `texture.rs`: `Texture` (format, dimension, width, height, depth,
  mips; `d2`, `level_size`, `level_bytes`), `TextureFormat`
  (`Rgba8Unorm`, `Rgba8UnormSrgb`), `TextureDimension`, `TextureData`
  (a buffer per mip; `check` against the front end).
- `font.rs`: `Font` (atlas size, `px_range`, `line_height`, glyphs;
  `split(FontAtlas)`, `atlas()` as a `Texture`, `check`), `FontData`.
- `shader.rs`: `ShaderKind` (`Mesh`, `Skinned`, `Sky`, `Sprite`, `Text`,
  `Post`; `fullscreen`: the sky and effects, without vertex stage or variants;
  `ALL`, `name`, `FromStr`, serde lowercase), `Shader { kind }`,
  `ShaderData { source }`.
- `mesh/`: `mod.rs` (`Mesh { vertices, indices, skinned, min, max }`,
  `MeshGeometry::{Static, Skinned}` with `front()` and `check()`,
  `Mesh::insert`), `geometry.rs` (`Vertex` with a `tangent: [f32; 4]`,
  `MeshData::{quad, cube, uv_sphere, compute_tangents}`, moved from
  okami-visual), `skinned.rs` (`SkinnedVertex`, also with a tangent,
  `SkinnedMeshData::{tube, compute_tangents}`, moved), `tangents.rs`
  (`tangents(positions, normals, uvs, indices)`: per-vertex tangents
  from the triangles' UVs, Lengyel's method; glTF's convention, bitangent
  = `cross(normal, tangent.xyz) * w`). The primitives compute theirs. The
  `.mesh` format is 3 (a table of levels), and `MeshImporter::VERSION` 4
  with it, so content rebuilds every mesh: bump both together (and
  `GltfImporter`'s and `GeneratorImporter`'s, which write meshes too), or
  old compiled meshes fail to load and draw nothing.
- `mesh/levels.rs`: levels of detail ([lod](../design/lod.md)):
  `MeshGeometry::with_levels()` adds simpler versions (`Coarser`: other
  indices into the same vertices, and an error in the mesh's units), by
  meshoptimizer's Rust port (`meshopt-pure`, library name `meshoptimizer`,
  called only here). Importers call it; `Mesh::levels` is the table, finest first, never
  empty. The simplifier joins vertices by the exact bits of their
  position, so `places` first gives those a rounding error apart one
  place, or a seam cracks open. `levels = false` in `<file>.glb.toml` leaves them out.
- `collision_mesh.rs`: `CollisionMesh { mesh: Arc<TriangleMesh> }`
  (okami-geometry's), data `()`: the front end is everything (no backend);
  `CollisionMesh::insert(registry, port, path, vertices, triangles)` builds
  the BVH once. What `ColliderShape::Mesh` names (okami-sim). Made in code
  only; content's `Inserts`/`Releases` serve it.
- `animation_tree.rs`: `AnimationTree { tree, clips }` (`.animation.toml`, `import/animation.rs`; the file and its rules are okami-animation's `tree.rs`).
- `pose_clip.rs`: `PoseClip { length, joints }` (a glTF animation: `JointKeys` by joint name, `Keys<T>` with straight lines between;
  `bind` to a skeleton once, then `pose(time, ..)`; `wrap`; design/third-person.md).
- `skeleton.rs`: `Skeleton { parents, rest_pose, names, inverse_bind }` (the last two may be empty; was okami-visual's
  `SkeletonDesc`; `chain`, `joint_count`, `check`, `model_space`,
  `data`, `insert`), `SkeletonData { inverse_bind }`.
- `material.rs`: `BlendMode` (moved from okami-visual), `TextureFilter`, `ParamValue`
  (`F32`/`Vec2`/`Vec3`/`Vec4`, `From` each), `Material { shader, textures,
  blend, double_sided, filters (by slot), defaults, instance_defaults, parameters }` (`new`,
  `with_texture`, `with_blend`,
  `with_double_sided`, `with_param` (replaces by name), `with_instance_param`,
  `with_parameter(name, field)` (a graph material's name → slot), `data`,
  `insert`); data `MaterialData` (the shader and textures by key, the
  rest as is).
- `transform.rs`: `Transform` (moved from okami-visual; `Component` is
  implemented in okami-ecs). `glam` is re-exported. Serde: written as
  its fields; read through `TransformFile` (`try_from`, every field
  optional, `deny_unknown_fields`): `translation`, `rotation` (quaternion
  x y z w) or `rotation_degrees` (Euler XYZ, not both), `scale` (a number
  or three).
- `import/` (moved from okami-content, render-blocks.md V5): `mod.rs`
  (`Importer`: `Params`, `Asset`, `KIND`, `CONFIG`, `EXTENSIONS`,
  `OUTPUT`, `VERSION`, `compile`, `load(bytes, &LoadContext)` → `(front, data)`;
  `READS` (extensions of files compiles read, not sources: no "unused"
  warning) and `compile_in(source, params, &CompileContext)` (default:
  `compile`), which content builds call;
  `ContentError`; `import::<I>(source, params, cx)` = compile + load in
  memory, for loading without the content machinery; `check_path`:
  relative, no `..`, no `:`; `handles::<I>(file_name)` /
  `has_extension`: a name suffix, `.` + an extension, case ignored).
  - `context.rs`: `LoadContext` (a `Registry` and
  `Arc<RwLock<TypeId → ContentPort<T>>>`; `set_port`, `port`,
  `load::<T>(path)` → `Resource<T>` (checks the path; an error if no
  port loads `T`); clones share the ports; `Default` = global registry,
  no ports). The port is cloned out before loading: a direct port runs
  its importer inside, which may load again. `LoadContext::recording(f)`
  → `(R, Vec<Dependency>)`: every resource any context's `load` gave out
  on this thread while `f` ran (a thread-local; nests, each keeping its
  own). `enter(f)` makes it the
  thread's current context while `f` runs (a thread-local, restored on
  the way out, nesting), `current()` reads it: **`Resource<T>`
  implements serde** (`Serialize`: its path; `Deserialize`: a path,
  loaded through `current()`, an error without one), so components with
  asset fields read from scene files.
  - `compile_context.rs`: `CompileContext` (materials.md M14): `read(path)`
  reads a content file and records it as a dependency; `share(path,
  bytes)` adds a shared output (path starts with `@`; same path, other
  bytes = error); `shared()` what's shared so far; `finish()` →
  `CompileExtras { reads, shared }`. Not
  `Sync` (`RefCell`s): one per compile, and compiles never write, so a
  build graph can run them in parallel. `detached()` (no folder: reads
  fail) for `import`.
  - `generator.rs`: **`GeneratorImporter`** (`gen.toml` → `gen`, config
  `generators.toml`, no params, `READS = ["function.toml", "wgsl", "rs"]`,
  `REDIRECTS = false`: its compiled file is the redirect, a part per
  output, and loading it gives a `Generators` front end listing them).
  Every generated asset is a generator's output (owner, 2026-12-07: "No
  more standalone materials or generated textures"): `build(text, cx)`
  splits the file and makes each output in build order through a private
  `Baker`, sharing it by what it computes: a texture baked (`plan_bake`
  with the file's pictures, and this file's textures as their baked
  8-bit texels, `texels_field`; another file's texture baked again here,
  at most `MAX_DEPTH` files deep) into `@textures/<key>.ktx2`, a material
  (its texture defaults naming this file's outputs bound to
  `@textures/<key>`, `bind_baked`) compiled into `@materials/<fnv>.material`
  (+ its shader), a mesh built by **`graph::plan_mesh`** (`graph/build.rs`:
  checked, then refused what a mesh graph lacks: stage inputs, lights,
  functions, textures; `MeshPlan::workstream` is `start` → `build` (a
  `MeshNode` block per node: a number op computed once with `apply_op`, a
  primitive making its mesh through `MeshSource::from_sizes`, the output
  last, each passing `Made`: a value, a mesh or why it failed) → `done`;
  `build()`, `build_node(id)` for the preview) into `@meshes/<fnv>.mesh`
  (the hash of its bytes). **`GeneratorBuild`**
  builds one output on demand, for the preview: `new(text, cx, values)`
  (values for parameters' defaults, baked into textures), `outputs()`,
  `output(part)`, `build(part)` (shared into its context), `made(part)`
  (what makes it, the textures it reads baked first and a material's
  defaults bound), `plan(part, graph)` (a texture's graph, maybe with a
  call inlined, planned as its bake: for a node's bake), `shared()`.
  `HOSTED_IN = ["scene.toml"]`: a scene with generators is built by it
  too (`Importer::hosted` → `GeneratorFile::section`), to
  `main.scene.toml.gen`. Loading: `load_file`/okami-content's `load`
  read a file's generators (`reads_generators`, `compiled_extension::<I>`:
  anything of a library, a part of a scene) whatever kind is loaded,
  follow the part's redirect, and load inside `LoadContext::within(path,
  ..)`, so `#gen.out` in what loads resolves against that file.
  - `material.rs`: `MaterialImporter` (no source extensions: a material is
  a generator's output; loads `material` files, `@materials/<key>`):
  `compile_parsed(graph, cx)` compiles a split graph (functions read
  through the context), shares `@shaders/<key>.shader` (WGSL +
  canonical text as comments) and gives the `MaterialFile` naming
  `@shaders/<key>`, `textures` in slot order, `defaults` (`s<n>`),
  `instance` (`i<n>`) and `parameters` (name → slot). `textures` are by
  slot, `""` for one without a default (white): slots may have gaps.
  `load_graph(root, graph, cx)` compiles and loads a graph in one go (the
  preview's node views). `load` checks the compiled file (fields, paths, values: a number
  or 2–4 numbers → `ParamValue`), loads the shader and textures through
  the context, and gives the `Material` its `parameters` (name → field)
  and `instance_defaults`.
  `BlendMode` reads as `"opaque" | "alpha" | "additive"`.
  - `skeleton.rs`: `SkeletonImporter` (`skeleton.toml` → `skeleton`,
  config `skeletons.toml`): `primitive = "chain"`, `joints`, `length`
  (`Skeleton::chain`, pairs with the `tube` mesh); compiling checks and
  keeps the TOML, loading builds the skeleton and its `data()`.
  - `particles.rs`: `ParticlesImporter` (no source extensions: a
  generator's `particles` output; docs/design/particles.md): loads
  `@particles/<fnv>.toml` as a `ParticleSystem` (its material loaded), its
  data the WGSL. `graph::compile_particles` (graph/particles.rs) makes
  that: the `start` and `update` files (`wgsl_function::parse_particle`),
  `content/particles/helpers.wgsl`, `struct OkamiValues` (each other input a
  setting), `okami_start`/`okami_update` calling them and `okami_shown`
  (a particle as it's drawn: itself, but with `see_particles`), checked by naga
  in a compute stage. The renderer adds the entry point. An input of a type
  in `wgsl_function::TRACK_TYPES` is a track: its keys, the effect's or the
  line's default, become pieces (`okami_animation::Track::pieces`, five
  `vec4`s each) in `CompiledParticles::tracks`, and the call gets where
  they are (`TrackF32(0u, 3u)`). `particle_tracks` lists them for the
  inspector, even if the effect doesn't compile; `particle_function` reads one, with its variables.
  - `brushes.rs`: `BrushesImporter` (no source extensions: a brush set
  is a generator's `brushes` output; docs/design/content-brushes.md):
  `build_brushes` reads the split graph's one output, a `tileset` node
  (`texture` a texture parameter with a default, `columns`/`rows` whole
  numbers written in, its `tiles` table kept on `Node::tiles` by
  file.rs), checks the tiles (a number below `columns × rows`, a unique
  `name`, a `type`; the other keys its properties) and writes TOML
  (`[[brush]]`: name, type, tile, `uv_rect` half a texel in when the
  picture's size can be read through the `CompileContext`); shared as
  `@brushes/<fnv>.toml`. Loading gives a `BrushLibrary` (material loaded,
  `#` names resolved in the generator file being loaded). The graph
  side: `Type::Tileset`, `Domain::Brushes`, op `tileset`
  (`Rule::Tileset`, `makes_tileset`), `OutputKind::Brushes`,
  `Split::Brushes { graph, material }`; the checker's free output wants
  a tileset (`FreeWant`).
  - `mesh.rs`: `MeshImporter` (no source extensions: a mesh is a
  generator's output; loads `mesh` files, `@meshes/<key>`): `MeshSource`
  is a primitive (`cube | quad | sphere | tube | tuft`, `PRIMITIVES` the op
  table's `MESH_PRIMITIVES`; `from_sizes` from a primitive node's numbers,
  unknown fields refused; `geometry()`), written with `write_mesh`: `OKAMIMSH`, format 1, kind
  (0 static, 1 skinned), vertex and index counts (`u32`, native
  order), then the `Pod` vertex bytes and `u32` indices; `read_mesh`
  checks counts against the length, copies out with
  `bytemuck::pod_collect_to_vec` (no alignment needed), and runs
  `MeshGeometry::check`. Editor descriptions stay in okami-content
  (`ImporterProperties`).
  - `params.rs`: `apply_overrides` (field by field, tables merge; used
  by content's `Override` blocks too) and `params_for::<I>(root, file)`
  (defaults, then `I::CONFIG` in `root` and each folder down, then
  `<file>.toml`; a broken file is an error naming it).
  - `shader.rs`: `ShaderImporter` (no sources, `EXTENSIONS` empty:
  shaders are generated, M7; it loads the registry's compiled
  `@shaders/<key>.shader` files = kind and source as TOML, which
  `compiled_file` writes; `compile` refuses).
  - `ktx.rs`: KTX2 for 8-bit RGBA (`Rgba8`: width, height, srgb, levels).
  `write_compressed`: by zlib, for files kept in a project (paint); both are read.
  Reading, header/level-index serialisation and the data format
  descriptor (`dfd::Basic::from_format`) come from the `ktx2` crate; it
  has no whole-file writer, so `write` lays out header, level index, DFD
  (prefixed with its total size), then levels smallest first, 4-byte
  aligned. Tests validate output through `ktx2::Reader`.
  - `texture.rs`: `TextureImporter` (`png`/`jpg`/`jpeg` → `ktx2`;
  `TextureParams { mips, srgb, max_size }`); loads `(Texture,
  TextureData)` (format from `srgb`, a buffer per mip, checked), baked
  ones (`@textures/<key>.ktx2`) too. Mips by halving with a triangle
  filter, in sRGB values (not linear light), `mip_levels` shared with the
  generator importer. `picture_field` decodes a picture as a texture graph
  reads it (sRGB → linear RGBA).
  - `mod.rs`: **redirects** (`REDIRECT`, `redirect_to`, `redirect_parts`,
  `redirect(compiled, part)`): an output whose lines are `okami-redirect
  @<path>` (what its own name loads) and `okami-redirect @<path> #<part>`
  (one of several) means "load that shared file instead". A **part** is
  named after a `#` (`textures/rock.texture.toml#rock.normal`, `split_part`);
  `load_file`, `import_part` and okami-content's `load` split it off and
  follow the redirect (the target must start with `@`; a part of what
  isn't a redirect, a missing part, or the bare name of what makes
  several without a `color` is an error naming the parts).
  - `sound.rs`: `SoundImporter` (`wav`/`ogg`/`mp3`/`flac`, decoded by symphonia when content is built →
    16-bit samples; `SoundParams { mono }`, `sounds.toml`) → `SoundClip` (`Arc<SoundSamples>`, okami-core's).
  - `heightmap.rs`: `HeightmapImporter` (`heightmap.png`, config
  `heightmaps.toml`, nothing to set; docs/design/terrain.md): a grey picture as
  16-bit samples (`OKHM`, the size, `u16`s); the front end's `Heights`
  (okami-geometry) are in shared sections; loading makes the
  `HeightmapData`: levels of detail (every other sample), slopes with
  mips (`Rg16Float`, each level from the one above as stored, so a part made again
  is the same), and the `HeightPyramid`, which makes both again where sections changed
  (`update`), with the `HeightTree` (lowest and highest per patch).
  - `density.rs`: `DensityImporter` (`density.ktx2`; design/terrain-brushes.md §6): what's planted on a terrain,
  `Density` (`src/density.rs`: a `u16` a sample and plant, `UNPAINTED` the middle; `paint`, `painted`, `changed`),
  written by `write_density`. The plants' names aren't in it (`DensityTexture::kinds`).
  - `weights.rs`: `WeightsImporter` (`weights.ktx2`, config `weights.toml`, nothing to
  set; design/terrain-brushes.md §5): a terrain's paint, `Weights` (`src/weights.rs`:
  sections of 9 × 9 samples, four layers' numbers each; `paint`, `changed`,
  `texels`/`from_texels`), written by `write_weights` and compiled as it is. The layers
  themselves are the material's: `[[layers]]` of a generator with a `terrain`
  material (`Material::layers`, `GroundLayer`), read by `engine:functions/layers`.
  - `font.rs`: `FontImporter` (`ttf`/`otf` → `ktx2`; `FontParams { chars
  (default DEFAULT_CHARS), glyph_px 48, range_px 6 }`, folder file
  `fonts.toml`), `build_atlas(bytes, params) -> okami_core::FontAtlas`
  (moved from okami-visual unchanged; the text example's golden image
  proves the output identical). The atlas is a linear RGBA8 KTX2 (any
  texture viewer, or the texture loader, shows it); the glyph metrics are
  TOML in the KTX2 key/value data under `okami.font` (`ktx::write_with`
  / `read_with`). `load` checks the atlas (`FontAtlas::check`) and gives
  `Font::split(atlas)`: `(Font, FontData)`.
- Tests: `tests/registry.rs` (a fake content loader in a one-block
  engine), `tests/direct.rs` (the direct port: TOML kinds by folder and
  file, failures, textures; meshes, skeletons, materials made in code; a
  material keeping its shader alive).

## Gotchas

- **Never drop a `Resource` while holding the registry's lock**: if it's
  the last, its `Drop` takes the lock (deadlock). The registry upgrades
  weak references under the lock only to return them.
- **The last drop happens on any thread** (the render thread, when database
  load applies a delta removing the last draw). It takes the registry's
  lock briefly; keep resources off the audio thread (assets.md A10).
- **Load requests are never lost:** mailboxes are lossless (the content
  workstream isn't real-time), so `ContentPort::dropped` stays 0. Don't
  call `load` from the audio thread: sending into a lossless inbox may
  allocate.
- **Equality is identity:** two `Resource`s are equal if they're the same
  resource, so a path released and loaded again is a different one.
- **A direct port runs inside `registry.load`**, on the caller's thread,
  compiling every time: fine for examples and tests, never for a running
  game. It runs after the registry's lock is released, so `loaded` may
  load or drop resources.
