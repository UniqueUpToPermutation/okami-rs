# okami-content

Compiling a project's `content/` into runtime formats (build time) and
loading them in a running engine (the `content` workstream). One crate: a
library and the `okami-content-builder` executable (`src/bin/`).

## Files

- **The importers are in okami-asset** (`okami_asset::import`, owner
  2026-12-03, render-blocks.md V5): `Importer`, `ContentError`, `ktx`,
  `TextureImporter`, `FontImporter`, `SoundImporter`, `import::<I>()`; re-exported here
  (`okami_content::font::build_atlas` still works). See
  [okami-asset.md](okami-asset.md).
- `importer.rs`: `Importers` around okami-asset's `Importer` (`Params`, `Asset`, `KIND`, `CONFIG` = the
  folder override file name, `EXTENSIONS`, `OUTPUT` extension, `VERSION`,
  `compile(bytes, params) -> bytes`, `load(bytes, &LoadContext) -> (Asset, Asset::Data)`:
  `Asset` is an `okami_asset::Asset` front end, `okami_asset::Texture` or
  `Font`, and its data, `TextureData` or `FontData`),
  `ContentError`, `Importers` (`builtin()` = texture, font, shader (no
  sources: it loads the registry's generated shaders),
  material and mesh (no sources: generators' outputs), skeleton,
  generator (generator files, `.mesh.toml`, `.gen.toml`..., and a scene's generators: every
  generated texture, material and mesh is an output of one,
  scene-generators.md), scene (`okami_ecs::PrefabImporter`: content depends on
  okami-ecs for it); `add::<I>()`). `AnyImporter::handles(file_name)`
  matches a **name suffix** (`okami_asset::import::handles`; of several, the
  longest: `a.heightmap.png` is a heightmap, not a texture: `plan::handled_by`), so an
  extension may have several parts (`gen.toml`).
  `AnyImporter::hosted(file_name, bytes)` (`Importer::HOSTED_IN` +
  `hosted`): another kind's file holding sources of this one, a scene's
  generators. plan.rs adds a compile node for it keyed
  `"<rel> (<kind>)"` (`hosted_key`: `scenes/main.scene.toml (generator)`,
  apart from the scene's own node), its checksum only what `hosted`
  returns (the generators, not the entities), its output
  `main.scene.toml.gen`, its params the folders' (the file's own
  override is the scene's). An
  `Importer` gets its four blocks for free through `AnyImporter` (the
  importer with its types erased, so one build holds many kinds).
- `params.rs`: the build blocks, generic over the importer. `Defaults<I>`
  (output `params`, initial value = `I::Params::default()`), `Override<I>`
  (`input` → `params`: `apply_overrides`, i.e. serialise the params to a
  TOML table, overlay the file's table (tables merge, values replace),
  deserialise; `deny_unknown_fields` makes typos errors), `Compile<I>`
  (`input` → `outcome`: reads the source, compiles, writes atomically).
  Port values are `Resolved<P> = Result<P, Arc<str>>`: a broken TOML file
  flows down as an error naming itself, so the files it would configure
  fail with that message.
- `plan.rs`: scan (walkdir, sorted, hidden files skipped, paths `/`
  separated) → `Plan` (plain data): per importer a defaults node, folder
  overrides (`textures.toml`, shallowest first, each fed by the nearest
  above), per source file an optional own override (`a.png.toml`) then a
  compile node. **Every node's upstream comes before it** (dirtiness is
  one pass). Unused TOML files → warnings, except files an importer's
  compiles read (`Importer::READS`: `function.toml`, `wgsl`, `rs`). A file whose path
  starts with `@` is an error: `@` is the output folder's generated part.
  A `.wgsl` file is a function materials call, not a shader of its own; a `.rs` one a
  function textures call too.
- `build.rs`: `build(content, out, importers, options)`. Dirty = checksum
  differs from the manifest, or (compile) the output is missing, a file
  it read (`dependencies`) changed or is gone, or a shared output it
  names is missing, or upstream dirty. **Kept = dirty compile nodes + everything upstream of
  them** (their parameters come from there even when unchanged; owner's
  "remove what isn't downstream of a change" plus this). The kept nodes
  become a data-defined `ContentBuild` root (child per node,
  `child_with_id(root.child(Key::named(key)))`, links `params` →
  `input` by `connect_ids`), stepped once; outcomes read with `read_id`.
  A panicking importer leaves `Outcome::NotRun` (the block is disabled):
  reported as a crash. Failed files get **no manifest entry**, so they're
  retried. Outputs of sources that are gone are deleted.
  **Compiles run in parallel-safe isolation** (materials.md M14): a
  `Compile<I>` block gives `I::compile_in` its own `CompileContext`
  (the content folder), writes only its own output, and returns what it
  read (path, MD5) and its **shared outputs** (path, bytes) in
  `Outcome::Compiled`. After every compile the build alone handles the
  shared outputs: sources not rebuilt claim theirs first (bytes on
  disk), then rebuilt ones in plan order; the same path with other bytes
  fails the later source, naming the first, and deletes its output
  (M16). Each claimed file is written only if its bytes changed
  (`BuildReport::shared_written`); ones the old manifest names but the
  new one doesn't are deleted (`shared_removed`). A failed source keeps
  its old `shared` list (its last good output still names them).
  Shared outputs are `@shaders/<key>.shader` (materials' shaders),
  `@textures/<key>.ktx2`, `@materials/<key>.material` and
  `@meshes/<key>.mesh` (a generator's outputs, by what each computes:
  the generator file's own output is a redirect, a part per output,
  which `load` follows to the part after a `#`:
  `textures/rock.texture.toml#rock.normal`, `scenes/main.scene.toml#blob.material`
  (read from `main.scene.toml.gen`, `compiled_extension::<I>`)). A
  `.gen.toml` with `[[entity]]` tables is warned about. So is a file
  named by a kind it doesn't make (`odd.material.toml` making a mesh).
- `describe.rs`: parameters described for editors: `ImporterProperties`
  (an `Importer` extension trait, since the schema is protocol types;
  `Importers::add` needs it; implemented here for the built-in importers).
  `Importer::properties()` (default: `infer_properties(&Params::default())`
  = the top-level TOML values in declaration order, read through
  `toml_edit` since `toml::Table` sorts; tables/arrays left out);
  `PropertiesExt::{doc, editor}` refine by name; `Importers::schema()` →
  `okami_protocol::content::ContentSchema`, printed by
  `okami-content-builder --describe` for the VS Code content browser. A
  test requires every built-in property to have a doc.
- `inspect_material.rs`: `inspect_generator(content, out, "a.gen.toml#gen.out")`
  → `okami_protocol::material::MaterialInspection` of one output (no
  part, or one it doesn't make: the first; `output`, `kind`, `outputs`:
  every output with its kind; the graph making it, split out with
  `split_partly` so another generator's problem isn't this one's, given
  its generator's layout and comments, then described as a material
  (compiled) or a texture (its bake's blocks); a mesh's generator as
  written); `inspect_function(content, path)` for a `.function.toml`
  (one in WGSL is seen from a material that calls it: `InspectedFunction::code`)
  (signature, graph, calls, errors; not compiled); `inspect` picks by
  name. Printed by `okami-content-builder --inspect <file[#output]>
  [<content> <out>]` for the inspector (docs/agents/okami-vscode.md). Never fails (errors
  go in the inspection). Reads functions through a `graph::Folder`;
  *shared with* from `out`'s manifest. Carries the file's compile
  workstream (`blocks`, an `EngineGraph` through `okami_vscode::graph`,
  labelled by the generator's name) and each node's block id, found by path
  (`blocks()`; material-blocks.md step 3). `tests/inspect.rs`.
- `manifest.rs`: `<out>/content-manifest.toml`: `checksums` (key → MD5
  hex; keys are content paths, or `@defaults/<kind>` = MD5 of kind,
  version and serialised defaults), `outputs` (source → output path),
  `dependencies` (source → file it read → MD5) and `shared` (source →
  shared outputs it names, `@shaders/<key>.shader`).
  Unreadable → empty (rebuild everything).
- `load.rs`: `compiled_path(out, "a/b.png", "ktx2")` = `out/a/b.png.ktx2`
  (keeps the source extension: `a.png` and `a.jpg` stay apart), but a
  `<name>.<output>.toml` source drops its `.toml` (`main.gen.toml` →
  `main.gen`, not `main.gen.toml.gen`; owner, 2026-12-03). A source
  whose recorded output differs from its new one has the old file
  deleted when it's rebuilt (`build.rs`). `load::<I>(out,
  path, cx)` → `(front, data)` (refuses `..`, absolute paths and anything with a
  `:`, i.e. generated `gen:` paths); `load_from` the same from `Files`, which the
  online blocks read (disk, or a bundle). The online blocks
  ([design/assets.md](../design/assets.md)): `Load<I>` (inbox `requests:
  LoadRequest<I::Asset>`, tag `Asset::LOAD`, fed by the registry through a
  `ContentPort`; outbox `loaded: Loaded<I::Asset>`, tag `LOADED`): upgrades
  the request's weak resource (gone: skipped), reads the file inside
  `LoadContext::recording` (the `Dependency`s it named), and mails
  `Loaded { key, path, result }` either way (failures logged, never
  retried), **then** settles the resource (`Loaded::announce` →
  `send` → `Settle::apply`); an `Insert` (generated) is passed on. **A
  file whose named assets haven't all settled waits** (`#[state]
  waiting`, re-checked each step; content is paced): `ready()` takes the
  largest set whose names are settled or waiting here too (a cycle goes
  out together), and sends what's named first. With nothing waiting and
  nothing pending, a load goes out at once, in request order. It holds
  the resource until the message is sent, so a release always follows
  its `Loaded`. `Releases<T>` (per asset kind; outbox `released:
  Release<T>`, tag `RELEASE`): each step, `registry.take_released::<T>()`.
  `Inserts<T>`: the loader of a kind made only in code (skeletons, when
  the importers don't include `SkeletonImporter`):
  passes inserts on, fails (and logs) a load from a file. The path check
  is `okami_asset::import::check_path`. **The workstream's
  `LoadContext`:** `Load::new(out, &cx)` / `Inserts::new(&cx)` put a port
  for their kind into it, a `Queue<T>` (`Arc<Mutex<Vec<LoadRequest>>>`)
  that `process` drains after its inbox. A file naming another asset (a
  material's shader) requests it there; it's served this step if that
  loader runs later, else the next.
- `runtime.rs`: the `content` workstream, **not phased** (owner,
  2026-12-02: nothing in it runs in parallel): root `Content` with, when
  `paced(Every)`, a `pace` child registered first (no inputs, so it runs
  first each step and sleeps until the tick), then per importer a
  `Load<I>` child (key `Key::named(KIND)`, label the kind) and a
  `Releases<I::Asset>` child (`"<kind> release"`), then, if no importer
  is of kind `skeleton`, the same pair (`Inserts<T>`, `Releases<T>`) for
  `Skeleton`, and always that pair for `CollisionMesh` (made in code only:
  CSG objects' colliders). One `LoadContext` (its
  registry) is shared by all the loaders. Its registry is the global
  one (`with_registry` for tests). Find a loader by tag:
  `ContentPort::<Texture>::from_engine(&engine)` (the old
  `runtime::find`/`Loader` are gone); listen to `Texture::LOADED` /
  `RELEASE` with `listen_tag`. `should_loop` output (tag
  `SHOULD_LOOP`): `true` while paced, so its thread loops; `false` built
  by hand (`Content::new`, tests step it). The `content` module (`out`,
  `build`, `rate`: builds in `configure`, logs failures, adds the
  workstream on its own thread) and `register`.
- **VS Code:** `BuildOptions::vscode: Some(Inspect { address, app })`
  makes `build` connect (from the start, in the background; connect
  timeout 300 ms, since on Windows a refused loopback connection takes
  the whole timeout), put the build workstream in a block `Engine`
  (label `BUILD_WORKSTREAM` = `build`), publish its snapshot before
  stepping (an empty engine if nothing changed), and `flush` (2 s max)
  before returning. The `content` module builds without it (its app
  connects later, on its own).
- `bin/okami-content-builder.rs`: no folders → the project around the
  current directory (`Project::find`): `content/` → `target/content/`.
  `--force`. `--bundle <file>` packs the project too (`bundle.rs`, for the
  browser). Exit 1 if a file failed. Shows itself in VS Code as
  `<project> · content` at `Project::vscode_address()` (outside a
  project: `OKAMI_VSCODE`, else the default, as `okami content`).

## Fonts

(The font importer is in okami-asset now; kept here for its notes.)

- How the atlas is made: per character in `chars`, an fdsm shape from the
  ttf-parser outline (font y-up, offset into bitmap pixels), edges
  coloured (`edge_coloring_simple(0.03)`), an f32 MSDF with sign and error
  correction, converted to u8 and flipped top-down; bitmaps shelf-packed
  (tallest first) into a 1024-wide atlas, height a power of two. Pixel =
  distance/`range_px` + 0.5.
- **Fonts with overlapping contours** (e.g. Inter as shipped) produce
  spikes and specks at stroke joins: fdsm has no overlap support. Use
  fonts with overlaps removed (Noto Sans). A real fix = boolean-union the
  outlines before generating (not implemented).
- Debugging an atlas: open the compiled `.ktx2` in a texture viewer (or
  dump `FontAtlas::pixels` to a PNG). Clean MSDFs have smooth bands;
  artifacts show as specks at corners.

## Gotchas

- A project can't `cargo run -p okami-content` (it's a dependency, not a
  member): `cargo run --manifest-path .okami/Cargo.toml -p okami-content
  --bin okami-content-builder` from the project folder.
- Block port keys are the field names (`params`, `input`, `outcome`):
  `build.rs` links and reads by them.
- The build graph's IDs derive from a random root per run, so they're
  stable within a build only.

## Testing

`cargo test -p okami-content`: overrides and typos, KTX2 round trips (via
the `ktx2` parser), MD5 against RFC 1321, texture params, and
`tests/build.rs` on a real folder: fonts (settings from `fonts.toml`
and the file's own TOML), chains (root, folder, deeper folder,
file), incremental rebuilds (file TOML, folder TOML, source, deleted
output, removed source, `--force`), failures named and retried, and the
`content` workstream loading through the registry (loaded, failed,
escaping, generated, released before loading) and announcing releases;
generators (two computing the same texture share one baked file,
deleted once nothing names it; a material samples one; a file's outputs
each a shared file, loaded by `#part`).
