# okami-visual internals

## Public API shape

The renderer is **blocks** of the `render` workstream (render-blocks.md,
step 3); there is no `Renderer` trait any more. Assets are
`okami_asset::Resource`s, named by path; the scene names them in its
components; `GpuUploader` turns what content mails into GPU backends.

```rust
// Assets: loaded by content (or made in code), mailed as Loaded<T> / Release<T>
// Materials are graphs (materials.md): content compiles each, sharing its
// shader in the registry (`@shaders/<key>`); a material names its slots.
let lit: Resource<Material> = registry.load(&material_port, "materials/lit.material.toml"); // a generator's output
let cube = Mesh::insert(&registry, &mesh_port, "gen:cube", MeshData::cube(1.0));
let water = (*lit.get().unwrap()).clone()                // a material, changed in code
    .with_texture_named("albedo", checker).with_blend(BlendMode::Alpha)
    .with_param("base_color", Vec3::ONE)              // by the graph's parameter name
    .insert(&registry, &material_port, "gen:water");
// Fonts: Font::split(FontAtlas) → registry.insert(&font_port, path, font, data)

// The scene: components on entities of an ECS world (the sim's)
world.insert(scene, RenderSceneGlobals { time, clear_color })  // one entity (the sim's)
world.insert(e, Camera { fov_y, ..Default::default() })         // the first entity's with one: the lens,
world.insert(e, Transform::looking_at(eye, target))             // its entity's place (it looks along -Z)
world.insert(e, Sky::new(sky_material))                        // likewise
world.insert(e, MeshDraw::new(cube.clone(), material.clone()).with_color(c))
world.insert(e, transform)                       // local; the sim's PropagateTransforms makes the
                                                 // WorldTransform drawn by (none: identity)
world.insert(e, SkinnedDraw::new(mesh, skeleton, material)); world.insert(e, Pose::new(joints))
world.insert(e, TextDraw::new(font, material).with_size(0.5)); world.insert(e, TextString::new("C#"))
world.insert(e, SpriteDraw::new(material).with_billboard(Billboard::Upright))
world.insert(e, InstanceValues::new().with(velocity, 0.8))   // Param::new("velocity"); .set(p, v) merges
world.get_mut::<MaterialValues>(scene).unwrap().set(&material, decay, 2.5)  // persists; .reset(..)

// Per simulation tick: what changed, mailed to the render workstream (tag FRAME_DELTA)
world.collect(&mut delta);                       // RenderDelta = DatabaseDelta<RenderSet>; the first: everything

// A render workstream: runtime::workstream() (window) or runtime::root(&ecs, target, passes)
let root = runtime::root(&Ecs::new(), Target::offscreen(gpu, offscreen), Passes::ALL);
```

- **Draw components hold `Resource`s** (counted: a draw keeps its assets
  alive; the render ECS's copies too). Backends are keyed by `AssetKey`.
  A draw whose assets have no backend yet (or a material of another
  kind) isn't drawn.
- **Parameters are by name**: `Param::<T>::new("name")`. Checked handles:
  `Param::checked(backend.material_params(), "name")` where a
  `ShaderBackend` is at hand (render side). Unknown names are ignored.
- **Crate root**: the blocks (`Target`, `GpuUploader`, `Frame`, `SkyPrep`,
  `MeshPrep`, `SkinnedPrep`, `SpritePrep`, `TextPrep`, `ColorPass`, `TransparentPass`, `HdrPasses`,
  `TonemapPass`, `RenderBegin`, `RenderParallel`, `Passes`), their tags (`CONTEXT`,
  `TARGET`, `SURFACE`, `FRAME`, `*_DRAWS`, `HDR`), the backends
  (`TextureBackend`, ..., `Backends`, `BackendDelta`), `RenderContext`,
  `FrameInfo`, `DrawList`, `FrameTarget`, `OffscreenTarget`,
  `WindowSurface`, `Camera`, `Tonemap`, `HdrImage`, `HDR_FORMAT`, the scene components, `RenderSet`,
  `RenderDelta`, the query aliases, `Param`/`ParamType`/`ParamKind`/
  `ParamInfo`, `RenderError`, `Gpu`; `BlendMode` and `Transform` from
  okami-asset; `okami_asset`, `glam`, `wgpu` re-exported.
- Per-kind contract types live in `static_mesh::`, `skinned_mesh::`,
  `sky::`, `sprite::`, `text::` (draw components, `PRELUDE`, the prep block).

## Files

| File | Role |
|---|---|
| `src/lib.rs` | Module list + `pub use` re-exports + crate docs |
| `src/context.rs` | `RenderContext` (`Arc`, derefs to a `#[doc(hidden)]` `Inner`): GPU, colour/depth formats, every bind group layout, samplers, the white and checker views, one pipeline layout per `ShaderKind`; `GlobalsUniform` |
| `src/target.rs` | `AwaitDisplay` block (Begin, first: the window's surface and its next image) and `Target` block (Begin): makes the context, outputs this frame's `FrameTarget` (window: acquire, resize, Suboptimal/Lost/minimised; offscreen: the texture); `WindowSurface` (+ `open`), `OffscreenTarget` (`read_pixels`); tags `CONTEXT`, `TARGET`, `SURFACE` |
| `src/uploader.rs` | `GpuUploader` block (Begin): 16 inboxes (`Loaded`/`Release` per kind), output `delta: Out<BackendDelta>`; builds backends; materials once their shader and textures are known, rebuilt when one is replaced; pipelines cached per (shader, blend, double-sided) |
| `src/backend.rs` | The backends (components of the render ECS's asset section; `MeshBackend::bounds`, the mesh's `min`/`max`, for visibility), `Backends`, `BackendDelta`; `Pipelines` (a material's: the main pipeline, and the variants built the first time a pass asks, in `OnceLock`s; shared by materials with the same shader, blend and culling) |
| `src/frame.rs` | `Frame` block (Parallel): globals uniform, lights uniform (from `LightQuery`), material params packed + uploaded when changed; `FrameInfo` (`views`: a `FrameView` per active view, its target, camera, globals, sky, lights and shadow cascades from its scene; `frustums`: every view's cameras' (one per layer something in its scene is in: `FrameView::layers`), then its cascades', `FrustumInfo` (its layers' bits, view matrix, group 0), up to `MAX_FRUSTUMS`); `FrameState` keeps GPU state per target; the renderer's own clock, which scenes with `TimeFrom::Renderer` go by (`FrameInfo::time`; design/particles.md, Whose clock); tag `FRAME` |
| `src/animated.rs` | `Animated` block: the targets of the views on the renderer's clock that would change by themselves (an emitter, or something seen whose material reads the time: `MaterialBackend::reads_time`, from its WGSL); tag `ANIMATED`. Does nothing without such a scene |
| `src/particles/` | Particles (design/particles.md): `ParticleEmitter`, `ParticleBackend` (an effect's compute pipeline: its functions and `step.wgsl`, which writes sprite instances; its settings by name; its tracks, group 1), `ParticlePrep` (births; the compute pass), `ParticleRenderer` (colour and ID passes) |
| `src/textures.rs` | `TextureCollection`: an entity's textures (`Height`, `Weights`, `Density`), each with its file, its `use` and, once changed, what it is now (design/terrain-brushes.md §2) |
| `src/terrain/` | Terrain (design/terrain.md): `Terrain`; `brush.rs` (`TerrainBrush`: each terrain's textures, the file's or, once changed, its own, only changed sections sent; output `Grounds`); `cover.rs`, `cover.wgsl` (`GroundCover`; `CoverPrep`: what grows round each camera, a compute dispatch per terrain, kind and camera frustum writing `InstanceRaw`s and an indirect draw's count, `Command::DrawCounted` in `COVER_DRAWS`; the buffer has room for every cell in reach, so the count can't pass it; `sent`: density sections sent; WGSL's ground triangle must agree with `prep.rs`'s grid, and `from` is a reserved word; it's in no ID or shadow pass); `patches.rs` (which patches a camera needs: `select`, plain functions; `Ground`, where it stands; the shader's `terrain_point` must agree with the test's `point`), `TerrainPrep` (a `PatchRaw` instance per patch and frustum, a cascade's chosen by its view's camera (`FrameInfo::seen_from`); a uniform and bind group per terrain), `sculpt.rs`, `sculpt.wgsl` (`Sculptor`: a stroke's dabs by compute shaders in `f32` buffers, its levels and slopes, copied into the textures and read back: `Sculpted`, tag `SCULPTED`), `TerrainRenderer` (colour, ID and shadow passes; nothing blended), `prelude.wgsl` (`terrain_point`, `terrain_normal`); `layers.rs`: painted ground, `LayerArrays` (a material's layers' textures as arrays, copied when they load) and `Paint` (a terrain's weights and numbers, changed sections sent: `Grounds::painted_sent`); read by `okami_ground` in `prelude.wgsl` |
| `src/visibility.rs` | Visibility (design/visibility.md): `VisibilitySettings` (`cull`, `show_bounds`, `show_tree`: for tests and examples, not in the config; through `Frame` into `FrameInfo::visibility`), `ShowBounds` block (each box, and the tree, as debug drawing, tag `BOUNDS_DRAW`, a second input of `DebugPrep`), `SceneBounds` (plain data: an `okami_geometry::DynamicTree<Entity>` of the world boxes of entities drawing meshes, sprites or text, entity → proxy and the `Source`s its box came from (a mesh, a font), entities waiting for one, every mesh's and font's fingerprint as last seen; `update(changed, assets, drawn)`, `drawn` an entity's `Drawn`: the union of its draws' boxes, or waiting), `BoundsTree` block (`Changed<..>` of `WorldTransform`, `MeshDraw`, `SkinnedDraw`, `Pose`, `SpriteDraw`, `TextDraw`, `TextString`) + the four kinds' queries + mesh and font backends; keeps `SceneBounds` in its output, tag `BOUNDS`; `mesh_bounds` (for levels of detail, skinned grown by `SKINNED_MARGIN`), `posed_bounds` (skinned: each joint's box, `MeshBackend::held`, moved by its matrix), `SpriteDraw::world_bounds`, `FontLayout::bounds`), `Visible` (a byte per entity index: `TRACKED` + a bit per view; an entity not in the tree is seen by every view), `Visibility` block (`FrameInfo::views` + `BOUNDS` → `Visible`, tag `VISIBLE`; the views' queries side by side on rayon), `MAIN_VIEW`, `cascade_view(i)`, `MAX_VIEWS` |
| `src/levels.rs` | Levels of detail (design/lod.md): `MeshSettings` (`[meshes] detail`, `smallest`; `EVERYTHING`: neither), `Lenses` (per frustum, the lens its level is judged through: a cascade's is its view's camera's, or a mesh shades itself in specks), `choose` (the coarsest level less than a pixel off), used by `MeshPrep` and `SkinnedPrep`, whose batches are by mesh *and* level |
| `src/ranges.rs` | `VisibleRange { from, to, fade }` (design/lod.md §6): from how far an entity and all under it is drawn; applied by `Visibility` (`RangeScratch`: once a frame for each range), after culling. `Fade`: how much of it, by pixels (`src/fade.wgsl`, `Visible::drawn`, `Pipelines::fading`, `draws::faded_id`). A new kind asks `Visible::drawn`, or `mask`: all or nothing |
| `src/draws.rs` | `DrawList`: a kind's draws as recorded commands (pipeline, bind groups 1+, buffers, draws), group 0 left to the pass; `replay(encoder, variant)` (a render pass or a bundle's encoder); `PassBundle` and `record` (a list as a bundle for one pass) (a material without the variant draws nothing); `covers_target` (the sky); `entity_id`; tags `SKY_DRAWS`..`TEXT_DRAWS`, `DEBUG_DRAWS`; `Command::Fixed` (a pipeline that isn't a material's: drawn by the main variant only) |
| `src/debug/mod.rs` | Debug drawing (design/debug-draw.md): `DebugDraw` (only per scene: `scene(root)` → `SceneDraw`, layers `depth_tested`, `on_top`, and `screen`: 2D text; drawn by the views showing that scene, or the whole world), `DebugLayer` (points, lines, triangles, text; aabb, box, frustum, axes, circle, sphere, grid), the raw GPU structs; `CollectDebugDraw` (the aggregator: a drained `In<DebugDraw>`, mailed to `DEBUG_DRAW` every step), `DebugDrawLinks` (late: links Parallel `Out<DebugDraw>`s to it), `AwaitDebugDraw` (render Begin: the newest drawing, tag `DEBUG_FRAME`) |
| `src/debug/font.rs`, `font.bin` | Debug text's own font (Hack), baked: `cargo test -p okami-visual bake_the_font -- --ignored` writes it again |
| `src/debug/prep.rs`, `debug.wgsl`, `text.wgsl` | `DebugPrep` (a prep block, `Passes::debug`): four growing vertex buffers, fixed pipelines (`DrawList::fixed_pipeline`: main variant only), per layer triangles → lines → points → text, then the screen's text, over everything; the shaders (screen-space line and point quads, antialiased) |
| `src/id_pass.rs` | `Picks` block (Parallel): the `PickRequest`s in its inbox (tag `PICK`) as output `picks` (tag `PICKS`; left waiting while there's no frame). `IdPass` block: only with picks: every kind's ID bundles (`MESH_ID`..`TEXT_ID`, `IdBundles`: opaque and blended apart), played as the stack's passes are (its layers' cameras and clears: what's seen on top is picked), into its own `ID_FORMAT` image + depth (state, remade on resize); each request's square (`radius` around the pixel, clipped) copied back, mapped and waited for in the step (`map_and_wait`: for the callbacks themselves, not only `poll`, as another block's `submit` may be the one calling them; [dependency-notes](dependency-notes.md)); the nearest non-zero ID mapped to an entity through the draw queries; a `Picked { request, entity, region: IdRegion }` per request (outbox, tag `PICKED`). Requests wait while there's no frame |
| `src/depth.rs` | Asking how far away what's drawn is ([render-passes](../design/render-passes.md) §4): `DepthRequest` (tag `DEPTH`) → `DepthRead` (tag `DEPTH_READ`) with a `Surface { entity, point, distance }`, by `Picks` and `IdPass` (`Ask`: a pick or a depth): the whole depth buffer copied after each render pass, `unproject`ed through the camera of the entity's layer; not for every frame |
| `src/stack.rs` | The project's stack of passes (design/render-stack.md §2): `RenderStack` (checked when made: `new`), `StackPass`, `Below`; `runs`: the passes shared out among as few GPU render passes as can be (a clear begins one) |
| `src/layers.rs` | Layers (design/render-stack.md §3): the components `Layer { name }` (inherited, the nearest above) and `LayerCamera { layer, place }` (beside a `Camera`: that layer's, not the scene's; `place`: where the view is, or where its entity is); `Layers` (the project's, looked up by name: `of`, `mask`, `camera`), `seen_from` (which camera an entity is seen through: the editor's gizmo), `MAX_LAYERS` |
| `src/color_pass.rs` | `ColorPass`, `TransparentPass` blocks (Parallel): one per entry of the stack; each gathers its layer's bundles, in draw order (the sky first in one that clears the picture), as `PassDraws` |
| `src/hdr_passes.rs` | The blocks (Parallel) that play the stack's passes, by `steps` (each layer's depth-tested debug drawing after its last pass, all that's on top last) and `play`: `HdrPasses`, those before `post`, into its own HDR image (`Rgba16Float`, state, with the depth buffer; tag `HDR`); `DisplayPasses`, those after it and what's on top of everything, over the tone mapped image, with the same depth buffer |
| `src/occlusion.rs`, `src/occlusion.wgsl` | Ambient occlusion ([ssao](../design/ssao.md)): `OcclusionSettings` (`[occlusion] quality`), `OcclusionTarget` (a view's depth and images, made by `Frame` while its scene's `Ambient::occlusion_radius` asks), `draw_depth` (a kind's list into it, `Variant::Coverage`; the sub-blocks `MeshOcclusion`, `SkinnedOcclusion`, `TerrainOcclusion`), `OcclusionPass` (GTAO, then two smoothing passes; tag `OCCLUSION`, which `HdrPasses` requests). Lit shaders read it by `okami_occluded` (`shader.rs`), written by the material compiler |
| `src/antialiasing.rs`, `src/fxaa.wgsl` | `AntialiasingSettings` (`[antialiasing] mode`, `samples`), `Antialiasing`, `MSAA_SAMPLES` (2, 4, 8), `SampleCounts` (those the GPU has, and the nearest to one it hasn't), `BySamples` (a pipeline for each), and the `Fxaa` block (Parallel, after tone mapping). MSAA is in `hdr_passes.rs` (`Multisampled`, resolved by the last render pass); what's recorded for the picture takes its sample count from `FrameInfo::samples` / `debug_samples` (what's after `post` has 1), its pipelines from `Pipelines::get(variant, samples)`. [antialiasing](../design/antialiasing.md) |
| `src/post/` | Post-processing (design/render-stack.md §5): `PostProcess` (`PostEffect`s: a material of the domain `post`, `after_tonemap`, `values`), `effects_of` (the nearest under a camera; `Frame` puts it on `FrameView::effects`), `PRELUDE` (`post_vs_main`, `PostIn`; group 2 the picture, 3 the effect's own values), `effects.rs`: the `PostEffects` block (Parallel), twice: over light, over the screen's colours; reads one image, draws into the other, in turns |
| `src/merge_depth.rs`, `merge_depth.wgsl` | `MergeDepth` (`HdrPasses`' own): layers that clear the depth drawn with a buffer of their own where the depth is read later (effects), then stamped into the scene's, through its lens (`to_scene`: 2 × 2, from the two projections; `FrustumInfo::projection`). With MSAA the scene's own depth too, its first sample |
| `src/kind_pass.rs` | `color_pass!` / `transparent_pass!` / `id_pass!` / `shadow_pass!`: define a kind's sub-block for that pass and its tag (each records the kind's list with `draws::record` as a `PassBundle` for its pass's formats; the ID one only when `Picks` has requests) |
| `src/transparent.rs` | `TransparentSort` block (Parallel): every kind's blended draws (`TransparentDraws`, tags `<KIND>_TRANSPARENT`, from `transparent_pass!` sub-blocks) merged back to front per camera (`merge`: a stable sort of stretches already sorted; ties in the kinds' order; neighbours of a batch one draw), recorded as a `PassBundle` (tag `TRANSPARENT`) for `TransparentPass` |
| `src/shadow.rs`, `src/<kind>/renderer.rs` | Shadows (design/render-passes.md, "Shadows"): cascades (`splits` of the camera's view, `cascade`: the light's texel-snapped camera over a slice's sphere, its bias; `MAX_CASCADES`), `ShadowUniform` (every cascade's matrix, far end and bias), `draw_shadow` (a kind's list into each cascade's layer, `Variant::Shadow`), `clear_shadow` (by `Frame`, the layers in use); `<Kind>Renderer` (every kind): a composite of the kind's prep and a sub-block per pass it takes part in (`<Kind>ColorPass`, `<Kind>IdPass`, and for those casting shadows `MeshShadow`/`SkinnedShadow`/`TerrainShadow`, tags `MESH_SHADOW`/`SKINNED_SHADOW`/`TERRAIN_SHADOW`, which `HdrPasses` requests) |
| `src/tonemap.rs`, `src/tonemap.wgsl` | `TonemapPass` block (Parallel): a fullscreen triangle reading the HDR image a texel per pixel, times 2^`Camera.exposure`, through `Camera.tonemap` (`none` clips, `reinhard`, `aces`, `agx`, `uncharted2`: Hable's filmic curve, its 2x bias and 11.2 white point), then to the power 1/`Camera.gamma` (1: as tone mapped), into the target, sRGB-encoded by the target if it's an sRGB format, else by the shader; submit. In a view with something to draw after `post` (`FrameView::display`), into an image of its own instead (screen colours, linear, `HDR_FORMAT`). `Present` block (last): that image to the target, encoded; presents a window's texture |
| `src/runtime.rs` | The `render` engine module (`register`, `RenderModule`, `RenderSettings`), startup block `OpenGpu`, `AwaitDeltas`, `RenderBegin`, `RenderParallel` + `Passes`, `RenderRoot`, `root`, `workstream`/`workstream_with`, `FRAME_DELTA`, `DRAWN` |
| `src/ticks.rs` | A sim's fixed ticks: `Tick`, `TICKS`, `Playback` (which tick is shown when), how the camera, poses and time blend |
| `src/scene.rs` | The scene as components (draws, `Pose`, `TextString`, `InstanceValues`, `RenderSceneGlobals` (time, clear colour), `Sky`, `Light`, `MaterialValues` by `(AssetKey, ParamName)`), `RenderSet`, `RenderDelta`, query aliases; `register_components` (scene files: `MeshDraw`, `SkinnedDraw`, `SpriteDraw`, `TextDraw`, `TextString`, `Pose`, `Camera`, `PostProcess`, `CullCamera`, `Sky`, `Light` by their names, serde with defaults as their `new`; `register` does it for the global registry) |
| `src/params.rs` | `Param<T>` (`new`, `checked`)/`ParamType`/`ParamKind`/`ParamInfo`; `ParamName` interning, `ParamValue`, `ParamLayout` (naga reflection, `pack`, `write`) + tests |
| `src/shader.rs` + `material.wgsl` | `GLOBALS_WGSL`, `MATERIAL_WGSL`, `compose`/`compose_with_structs`, `compose_shader(kind, source)` (pub: the whole module a shader compiles as), `reflect_params`, `capture_errors`, `build_shader(ctx, kind, label, source)`, `pipeline(ctx, shader, blend, double_sided, variant)`; `Variant` (`Main`, `Coverage`, `Id`), `ID_FORMAT` |
| `src/instancing.rs` | `InstanceBatches`: sort by `BatchKey`, batch, instance vertex buffer + per-shader parameter segments (storage buffer, one bind group per segment); **per view** (design/visibility.md): `push(key, instance, views_mask, ..)` (a mask of 0: not pushed), `upload(gpu, views)` lays out a section of instances per view (copies share their parameter slot; one shared section when every instance is seen by every view), each `Batch::instances` a `ViewRanges` |
| `src/static_mesh/` | `MeshDraw` (read through `MeshDrawFile`: `material` optional, the engine's `DEFAULT_MATERIAL` when left out), `PRELUDE` (loc 0-2 vertex, 3-8 instance, group 2 `instances`), `prep.rs`: `MeshPrep`, `VERTEX_BUFFERS` |
| `src/skinned_mesh/` | `SkinnedDraw`, `PRELUDE` (loc 0-4 vertex, 5-11 instance, group 2 joints, group 3 `instances`); `skeleton.rs`: private `Skeleton` (asset + inverse binds, skinning matrices) + tests; `prep.rs`: `SkinnedPrep` (joint storage buffer; a draw's `Pose` is its own or the nearest above it, `marked_by::<Pose>`, its matrices uploaded once) |
| `src/sky/` | `PRELUDE` (fixed `sky_vs_main` outputting `SkyIn { view_dir, uv, ndc }`); `prep.rs`: `SkyPrep` |
| `src/text/` | `TextDraw`, `TextAlign`, `PRELUDE`; `font.rs`: `FontLayout` (`new(glyphs, line_height)`, `layout()`, `bounds()`: the glyphs' box, for visibility) + tests; `prep.rs`: `TextPrep` |
| `src/editor_icon.rs` | `EditorIcon`, `Icon`: an icon for the scene editor only, data alone (okami-preview's `icons.rs` makes it a sprite; design/scene-editor.md §2) |
| `src/sprite/` | `SpriteDraw` (`world_bounds`: the box a sprite or billboard can cover, for visibility), `Billboard`, `PRELUDE`; `prep.rs`: `SpritePrep` |
| `tests/render_module.rs` | The module without a real window: startup fails without a window, settings checked; the workstream applies every delta in order, feeds the prep blocks' query pins, returns deltas emptied |
| `tests/render_scene.rs` | A sim world's changes mirrored into a render ECS, without a GPU |
| `tests/material_wgsl.rs` | Material graphs compiled (okami-asset) for every domain, composed with the real preludes (and the default vertex stages), validated by naga (no GPU); the generated `VsOut` starts as the default's |
| `src/*/vertex.wgsl` | Each kind's default vertex stage (`DEFAULT_VERTEX`: `struct VsOut`, `vs_main`), for materials without a vertex graph (M17) |
| `src/light.rs` | `Light` (`LightKind::{Directional, Point}`, colour, intensity, range; scene files: `[entity.Light]`), `MAX_LIGHTS`, `GpuLight`/`LightsUniform` (`pack`: directional first, the first 16) |
| `examples/debug_draw.rs` | Debug drawing beside a lit cube and ball: grid, axes, wire sphere and ring, a box on top seen through the cube, points and lines of several sizes, a see-through fan, a line through the near plane (`Example::debug`, sent every frame like a sim's aggregator) |
| `examples/debug_text.rs` | Debug text: labels (hidden by the cube, on top of it), signs in the world, columns on the screen |
| `examples/culling.rs` | Culling: 24 × 24 pillars, the camera in the middle, 4 cascades, a quarter turning, sprites (all three billboards, fixed ones spinning) and numbers (text) above some; `CullingExample<CULL, SHOW>`; tests: culling on/off pixel-identical, the camera's mesh and sprite instances (`Headless::mesh_instances`, `sprite_instances`) = what `Visible` says it sees, fewer glyphs (`glyph_instances`), `golden/culling.bounds.png` (the tree drawn) |
| `examples/lod.rs` | Levels of detail: 900 knots, 4 cascades; `LodExample<LEVELS>`; tests: under a tenth of the triangles in every frustum, and no colour more than a pixel from where it is without levels |
| `examples/visible_range.rs` | A wood: each tree meshes near by, a card from 28 m on; `VisibleRangeExample<TINTED>` (cards red), and `Fading`, seven trees through the swap; tests: each tree mostly one thing, the same in its shadow |
| `examples/hud.rs` | A HUD (see-through panel, bar, text, a lit cube) after `post`, over patches of light at exposures −3 and 3: `HudExample<EXPOSURE, LINEAR, HUD_THERE>`; tests: its colours the same to the bit, a target that isn't sRGB the same picture, nothing in the layer (straight to the target), picking |
| `examples/occlusion.rs` | A courtyard with and without ambient occlusion; tests: a corner as dark as it should be in every quality, and what's in front of one (glass, a layer, something fading) keeping its own light |
| `examples/antialiasing.rs` | The same scene with none, FXAA and MSAA with 2, 4, 8 samples (golden images of none, FXAA and 4: every GPU has them), and a profile switching between them while it runs; tests: only edges change |
| `examples/post.rs` | Fog (before tone mapping) and a vignette (after), from an entity under the camera; `PostExample<WITH>`; tests: the HUD and the debug line on top the same to the bit, each effect alone, a material of another domain ignored, the fog round a gun whose layer clears the depth the same as without it (`GUN`) |
| `examples/layers.rs` | A gun (layer `weapon`, a lens of its own) pushed into a wall, a glow at its muzzle, a HUD text (layer `hud`, an orthographic camera at its entity), a debug line on the wall behind the gun; tests: which frustum sees what (the gun casts no shadow), the gun picked through the wall |
| `examples/transparent.rs` | Blended things of every kind between each other (smoke, glass, a glow, text), a solid skinned tube behind glass, a floor with a `SortOffset`; drawn by two cameras at once, front and behind (`Headless::with_target`), a golden image each; another with a stack whose transparent pass clears depth |
| `examples/id_pass.rs` | The ID pass: a cube, a sphere behind a soft glow, a cut-out tree, a glass cube, text; its tests pick (`Headless::pick`) and compare the false-coloured ID image with `golden/id_pass.ids.png` |
| `examples/lights.rs` | Lights and tangents: a sun and three circling point lights over ridged meshes (`materials/lights.material.toml`: a `for_each` over the lights) |
| `examples/particle_tracks.rs` | Tracks over a particle's life: the engine's `over_life`, and a function of its own along a keyed way |
| `examples/particles.rs` | A fountain, embers (their own WGSL), smoke, a comet's trail, bursts: `examples/particles/*.particles.toml`, read again when saved; its golden image draws every frame (`GOLDEN_DRAWS_ALL`), since the renderer moves them; a pick test |
| `examples/cull_camera.rs`, `examples/field/` | `cull_camera`: the culling field drawn from high above, culled through a turning `CullCamera` in its middle (its frustum drawn by `ShowBounds`); tests: the golden image, the pillars drawn are the cull camera's (ahead of it, not behind). `field/mod.rs`: `Field`, the field both culling examples draw (a folder, so Cargo doesn't take it for an example) |
| `examples/common/mod.rs` | Example harness: `Example`, `Setup` (assets), `Sim`, `Simulation` (an `Engine` with the render workstream), hot reload, helpers |
| `examples/common/window.rs` | winit window (`ExampleWindow: NativeWindow`), one sim step + one render step per frame (`common::run`) |
| `examples/common/golden.rs` | Headless golden-image test (test builds only): `Headless<E>` (the example drawn offscreen at `GOLDEN_TIME`: `image`, `pick` (a request and an empty delta, one step), `ids_image` (the whole ID image, entities coloured by first appearance: their IDs vary with what else the test binary spawned), `example`, `visible`, `bounds_len`, `mesh_instances(view)`, `sprite_instances`, `glyph_instances` (the `Visibility`, `BoundsTree` and prep outputs; `shadow_cascades`' and `culling`'s tests)), `assert_golden`, `assert_golden_image(name, image)` |
| `examples/materials/` | The examples' materials, a file each (`common::graph_material(name, generator, ..)` loads `materials/<generator>.material.toml`; no WGSL: each computes what its hand-written shader did; the golden images didn't change) |
| `examples/golden/*.png` | Committed golden images, one per example |
| `examples/*_pass.rs` | The examples (the scenes moved to okami-examples, as engine projects): one per pass block, in a workstream with only that pass (`Example::PASSES`): `sky_pass` (covers the target), `mesh_pass` (opaque, alpha, additive, material and instance parameters, a failed texture's checker), `skinned_pass` (rest pose vs posed), `sprite_pass` (the three billboards, `spin`, `uv_rect`), `text_pass` (alignments, lines, missing glyphs, an instance parameter) |
| `examples/textures/` | Not there: `mesh_pass` loads `missing.png` from it, to show a failed load |
| `examples/fonts/` | Noto Sans Regular + its OFL licence |
| `tests/examples_have_golden_tests.rs` | Guard: every example is registered as a golden test |

## The `render` engine module

`src/runtime.rs`; `okami_visual::register(&mut registry)` adds the kind.
Settings (`RenderSettings`): `vsync` (`AutoVsync` / `AutoNoVsync`), `queued_frames`
(default 1; with vsync, wgpu's `desired_maximum_frame_latency`),
`layers` and `passes` (`RenderStack`, a block per pass; like `vsync` read
once, at start: a running ECS workstream can't be rebuilt) and
`[shadows]` in `config/render.toml` (`ShadowSettings`: `distance`, `cascades`,
`map_size`, `blend`; given to `Frame` when the workstream is built, so every
builder (`runtime::root`, `root_with_end`, okami-preview's `add_render`)
takes the settings; the editor and the examples' headless harness parse
the project's `config/render.toml` though they don't run the module).
`[terrain]` (`TerrainSettings`). Its profiles (`config/profiles/render/<name>.toml`,
`src/profile.rs`, [profiles](../design/profiles.md)) are read whole by `RenderSettings::read`
(use it, not `parse`, which leaves them out), and what a scene can have of each, `RenderOptions`
(`shadows`, `terrain`, `meshes`, `antialiasing` and `occlusion`), kept in `Profiles`: a scene's `RenderProfile { name }` chooses one, `Frame` looks it up per
view (the shadow maps are the view's own size; `FrameView::terrain`, `antialiasing`).
**Live settings** (`LiveRenderSettings`, `RenderSettings::live`: those options and
the profiles) can change while it runs: `Frame`'s `settings` inbox
provides `RENDER_SETTINGS`, and the last one mailed in a step is applied
before the frame (a new `map_size` makes the maps again). The scene
editor's helper mails them as `config/render.toml` is edited (VS Code's
Renderer Settings); nothing in a game sends them yet. No `rate`: it draws
when a delta comes. No `clear_color`: that's the sim's (`[modules.sim]`,
see [okami-sim.md](okami-sim.md)), like everything in the scene.

- **configure:** builds the workstream (`Target`'s `surface` inbox
  provides the `SURFACE` tag) and adds the startup block `OpenGpu`.
- **`OpenGpu` (startup workstream, entry thread, once):** requests the
  `WINDOW` tag (okami-engine's `window.rs`; the `winit` module provides
  it). `None` → `io.fail("no window to draw into ...")`. Otherwise
  `WindowSurface::open`: makes the surface from the window's raw handles
  (on the main thread, which macOS requires), opens the GPU
  (`open` is async, waited for with `pollster`; no GPU → `io.fail`), sets `on_uncaptured_error`
  to log (wgpu's default panics), configures the surface (sRGB
  preferred), and mails it through an outbox requesting `SURFACE`. In the
  browser nothing may wait, so a future mails it (`Io::forward`) after
  startup; until then `Target` has no surface and nothing is drawn. No GPU is
  only logged there. Shaders are checked by naga first (`check_source` in
  `shader.rs`), as `capture_errors` can't wait for the browser's answer.
- **The workstream** (`runtime::workstream()`, `workstream_with(&ecs)`,
  or `root(&ecs, target, passes)` for examples and tests;
  `root_with_end(.., end)` with another End block than `Repeat`: the
  scene editor's `Readback`) is
  `okami_ecs::phased(ecs, RenderBegin, RenderParallel, Repeat)`: **the
  scene and the backends live in the workstream's ECS** (the scene a
  mirror of the sim's; the backends in its asset section, by key).
  - **Begin, `RenderBegin`:** `AwaitDisplay` (the window's next image: up to a refresh of the display, so it comes before what's shown is chosen; a window that can't be seen has none, and it sleeps 16 ms instead, or everything would run flat out) → `AwaitDeltas` → `Target` (ordered with
    `r.order`) → `GpuUploader` (linked by the `CONTEXT` tag);
    `AwaitDebugDraw` ordered after `AwaitDeltas` (it looks for the
    debug drawing without waiting: the sim mailed it before the delta).
    - **With a fixed tick** (a `Tick` came by `TICKS`, `src/ticks.rs`) `AwaitDeltas`
      doesn't wait for the sim: a frame whenever the display takes one
      (`SHORTEST_FRAME`, 2 ms, if nothing holds it back), each delta kept in
      `waiting` until `Playback` says the picture has got to the tick before it.
      Its `time` output (`WorldTime::between`) says how far between the last two the
      scene is shown. `root_with_end` has the world keep a frame of history of what
      moves or fades (`WorldTransform`, `Camera`, `Pose`, `RenderSceneGlobals`, the draws' tints
      and sizes, `InstanceValues`, `MaterialValues`; and `Jump`), and the
      queries in `scene.rs` read those as `Shown<T>`: **a new kind reads its transform
      so too**, or it would jump from tick to tick. How each is blended: `ticks.rs`. A
      blended `ParamValue` keeps its newest beside (`to`): the world can't know which
      material a value is for, so `MaterialBackend::pack` takes the newest for the
      fields that change at once (`at_once`: a parameter's `smooth = false`). Lights'
      own colours aren't blended yet. Debug drawing is the newest
      tick's, a little ahead of the scene.
    - **What a game's host puts right is eased** (`[corrections]` in `config/render.toml`, `RenderSettings::corrections`,
      design/multiplayer.md §6): `AwaitDeltas` says with `time` how long it is since the last frame, and the world does it
      (okami-ecs `correction.rs`) as `Shown<WorldTransform>` is read.
    - `AwaitDeltas` waits for a delta mailed to `FRAME_DELTA`, **with no
      timeout: the thread parks until one comes** (owner, 2026-12-01: no
      redrawing unchanged frames; a resize shows the last frame until the
      next delta), **except on its first step** (`#[state] started`), so a
      window gets one frame even without a sim. Then **appends every**
      delta that came, in order, into its `delta` output, keeps the
      newest (emptied) and mails the one it held before to `DRAWN`
      (decision 27's pacing). Lossless inbox. Interrupted at shutdown.
    - `Target` makes the `RenderContext` when the GPU arrives (window:
      the `WindowSurface` mail; offscreen: at construction) and outputs
      this frame's target; `None` (no window yet, minimised, surface
      lost) skips the frame.
    - `GpuUploader` turns this step's `Loaded`/`Release` mail into its
      `BackendDelta`. Without a context, mail waits. **It waits for meshes
      on their way:** `AwaitDeltas` says the loaded meshes its deltas name
      (`NAMED_MESHES`: `MeshDraw`s and `SkinnedDraw`s whose mesh
      `is_loaded()`); any the uploader hasn't had (`Known::meshes`) are
      waited for on its own `meshes` inbox, at most `MESH_WAIT` (1 s: only reached on an overloaded machine;
      it was 100 ms, too short on CI's macOS runners).
      A mesh made in code is loaded in the registry at once, but its data
      comes through content, often after the sim's delta. Without the
      wait, a CSG object built again would draw nothing for a frame: the
      delta takes the old entities away and the new ones have no backend.
      The wait has to be the uploader's: an inbox gives a step only what
      had come when the step began, or while that block waited on it.
  - **Parallel, database load** (on the pool): applies both deltas
    (`BackendDelta`, `RenderDelta`) and refreshes every query and asset
    pin: this frame includes them.
  - **Parallel, `RenderParallel`:** `Frame` → the kinds' prep blocks
    (side by side, each uploads its instances and lists its draws in a
    `DrawList`; the mesh kinds' shadow sub-blocks then draw theirs into
    the shadow map, which `Frame` cleared) → the stack's passes (`scene color pass`, `scene transparent pass`)
    → `HdrPasses` (one render pass into the HDR image) →
    `PostEffects` → `TonemapPass` (into the target) → `Fxaa` (if asked for) → `PostEffects` (those
    after it) → `DisplayPasses` (the stack's passes after `post`) → `Present`, and
    `IdPass` beside it (draws only when a `PickRequest` or a `DepthRequest` waits). Linked
    by tags only. **The workstream steps only when a delta arrives**
    (`AwaitDeltas`): whoever sends a `PickRequest` mails a delta too (an
    empty one will do), or it waits for the next frame. A `Passes` set leaves kinds out (examples testing one):
    ColorPass's request for a missing kind is an unresolved tag (a
    warning) and reads an empty `DrawList`.
- `Target`'s window output drops the surface before the window.
- Tested headless (`tests/render_module.rs`); the window path by running
  an example or a project.

## Example harness

`examples/common/` is included by each example with `mod common;`.
Cargo doesn't build it as an example because it is neither `examples/*.rs`
nor `examples/*/main.rs`. It owns logging, the winit window, the per-frame
loop, quit (Esc), and material hot reload.

- **`Simulation`** builds an `Engine` with one render workstream
  (`runtime::root`, with `E::PASSES`: all by default) and steps it by hand: `step(time)` =
  `simulate(time, &mut Sim)`, set the scene's time, `world.collect` into
  a fresh delta, mail `Example::debug`'s drawing (`DEBUG_DRAW`, before
  the delta, as a sim's aggregator does) and the delta
  (`engine.sender_tag(FRAME_DELTA)`), mail
  `Release`s of dropped assets; `draw()` = `engine.step_all()`.
- **Assets**, as content would: `Setup::graph_material(name, file,
  edit)` compiles `examples/materials/<file>` (`import::load_file::<
  MaterialImporter>` through a `LoadContext` whose direct shader port
  finds the generated shader), gives it what code adds (`edit`: textures
  made in code by parameter name, values, blend) and inserts it as
  `gen:<name>`; `load_texture(file)` loads
  `examples/textures/<file>` the same way (missing: the checker);
  `texture`, `material`, `mesh`, `skeleton`, `font` insert made-in-code
  assets as `gen:<name>`. Procedural sprite textures (`tree_pixels`,
  `soft_dot_pixels`, `ring_pixels`) are shared helpers. Every port's
  callback mails `Loaded<T>` straight into `GpuUploader`'s inbox, reached
  by handle (`engine.root::<RenderRoot>` → `begin` → `uploader` →
  `engine.sender(inbox)`).
- **Hot reload:** a saved material graph is compiled again and each of
  its materials mailed again as a `Loaded<Material>` (same key, through
  `edit` again; its shader may be a new one, its slots too); the
  uploader rebuilds it. The newest front end is kept, holding its shader.
- **Window:** `ExampleWindow` (a winit `Window` as a `NativeWindow`),
  `WindowSurface::open`, mailed to `SURFACE`; resizes are the `Target`'s.
  Time = wall clock, a stall counts as at most 0.25 s.

## Adding an example

1. `examples/<name>.rs`: implement `common::Example` (`TITLE`, optional
   `GOLDEN_TIME`, `init(&mut Setup)`: assets, and the scene's
   entities into `setup.sim` (keep their `Entity`s); `simulate(time,
   &mut Sim)`: change what moves; the rest stays), and call `common::run::<MyExample>()` from `main`. Write
   material graphs in `examples/materials/` and use them with
   `setup.graph_material(name, file, |m| m...)` to get hot reload; make
   the rest with `setup.texture/mesh/skeleton/font`. Testing one kind? Set
   `const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };`.
   Helpers: `checkerboard`, `hue`.
2. At the end of the file:
   ```rust
   #[cfg(test)]
   mod tests {
       #[test]
       fn matches_golden_image() {
           crate::common::assert_golden::<crate::MyExample>();
       }
   }
   ```
3. In `crates/okami-visual/Cargo.toml`: `[[example]] name = "<name>" test = true`.
   This makes `cargo test` build the example as a test binary too.
4. `cargo test -p okami-visual` fails ("no golden image yet") and writes
   `examples/golden/<name>.actual.png`. **Look at it** (agents: read the PNG),
   then `cargo xtask golden accept <name>` and commit the `.png`.

Note: `cargo test` builds the *test* version of an example; to launch the
window, build it with `cargo build -p okami-visual --example <name>` first.

## Golden-image tests

* `assert_golden` initialises the example exactly as the window does,
  simulates frames at `GOLDEN_FPS` (60) from 0 up to `GOLDEN_TIME` (time =
  `frame / GOLDEN_FPS`, exact), mailing each frame's delta, then steps
  the render workstream once (every delta applied, in order) into a
  640x360 `Rgba8UnormSrgb` `OffscreenTarget` (`Target::offscreen`), and
  compares with `examples/golden/<name>.png`. The goldens made with the
  old `WgpuRenderer` still pass unchanged on the blocks (2026-12-03).
* Tolerance: a pixel differs if any channel is off by more than 3; the
  test fails if more than 0.1% of pixels differ. Constants are at the top
  of `golden.rs`. Goldens were made on an RTX 5080 / Vulkan; another GPU
  may need a looser tolerance or its own goldens.
* On failure it writes `<name>.actual.png` and `<name>.diff.png` (red =
  differs over a dimmed golden; gitignored) and panics with stats. Stale
  outputs are deleted at the start of each run.
* Needs a GPU adapter; there is no skip if none is found.
* Review: `cargo xtask golden` writes `target/golden-report.html` (expected
  / actual / diff / hover-to-compare), opens it, and asks `[y/N/q]` per
  failure when run in a terminal. Non-interactive:
  `cargo xtask golden accept <name>|--all`, `cargo xtask golden clean`.
* Refactors that shouldn't change pixels: run the golden tests *before*
  accepting anything; all existing goldens must still pass.
* `xtask/` is a workspace binary crate; `.cargo/config.toml` defines the
  `cargo xtask` alias. It has no dependencies.

## Shader composition

A shader's kind (`okami_asset::ShaderKind`: mesh, skinned, sky, sprite,
text) is its TOML setting. `shader::build_shader` composes
`GLOBALS_WGSL` + `MATERIAL_WGSL` + the kind's `PRELUDE` (+ its
`DEFAULT_VERTEX`, `vertex.wgsl`: `struct VsOut` and `vs_main`, when the
source has no `vs_main`: a material without a vertex graph, M17) + the
user source
(`compose_with_structs`, which appends empty `struct Material` / `struct
Instance` placeholders when the user source doesn't declare them, since
the preludes bind both), reflects the parameter structs, makes the
module, and builds one opaque pipeline to check it links. Pipelines are
per material (`shader::pipeline`: blend and culling are the material's),
cached by the uploader per (shader, blend, double-sided), as `Pipelines`
with their variants.

Shaders are generated from material graphs (okami-asset `graph`), never
written by hand. What a generated source holds, per kind:

| Kind | The compiler writes |
|---|---|
| mesh | `fs_main(VsOut)`, plus `VsOut` and `vs_main(VertexIn, InstanceIn)` if it has a vertex graph (else `vertex.wgsl`'s); optional `struct Material`, `struct Instance` |
| skinned | the same, with `SkinnedVertexIn` |
| sky | `fs_main(SkyIn)` (the prelude has `sky_vs_main`); optional `struct Material` |
| text | `fs_main(VsOut)`, plus `vs_main(@builtin(vertex_index) u32, GlyphIn)` if it has a vertex graph; optional structs |
| sprite | `fs_main(VsOut)`, plus `vs_main(@builtin(vertex_index) u32, SpriteIn)` if it has a vertex graph; optional structs |

**Variants** (design/render-passes.md §3): every kind but the sky also
gets `fs_coverage(VsOut)` (no output) and `fs_id(VsOut) -> @location(0)
u32`, in the same module, sharing `vs_main`. They keep only the
instructions `discard` and the opacity need (`opacity`, or a vec4
`color`'s alpha) and leave a fragment out below `override okami_cutoff`
(0.5 for a blended material's pipelines, 0 for an opaque one's); `fs_id`
returns `in.entity`. Every kind's instance input has `entity: u32` (the
drawing entity's index + 1 in 24 bits, `draws::entity_id`; 0 is nothing; the high byte its `Fade`) after
`param_slot`, and every `VsOut` (`vertex.wgsl`'s and the generated one)
has `@interpolate(flat) entity` after its fixed fields, before the
varyings. `shader::pipeline(.., Variant)` picks the entry point, its
targets (main: the colour; coverage: none; ID: `ID_FORMAT`, `R32Uint`)
and the cut-off; variants always write depth. `ShaderBackend::variants`
says the source has them (not the sky's).

**Wireframe** (`View::wireframe`, per view): `draws::record` records the
view's main variant as `Variant::Wire`: the material's own `vs_main` with
`PolygonMode::Line`, no culling, and a fragment stage of the renderer's own
(one colour), so every material has it, whatever its source. Only meshes'
and the ground's (`Pipelines::wired`: static, skinned, terrain; their blended draws too, recorded with
the opaque ones and left out of `TransparentDraws`); sprites, text, particles
and debug drawing are drawn as always. `Frame` gives such a view a dark
background and no sky, exposure, tone mapping or effects
(`FrameView::wireframe`). It needs the device feature `POLYGON_MODE_LINE`,
asked for where the adapter has it (`Gpu::draws_wireframes`; not in browsers):
elsewhere the view is drawn as always, said once.

Debug drawing for one view only: `DebugDraw::layer_in(root, layer, target)`.

Bind groups:

| Group | Static mesh | Skinned mesh | Sky | Text | Sprite |
|---|---|---|---|---|---|
| 0 | globals (0), lights (1) | globals, lights | globals, lights | globals, lights | globals, lights |
| 1 | material (uniform `Material` + sampler + 4 textures) | material | material | material | material |
| 2 | `instances: array<Instance>` (storage) | joint matrices (storage) | | font atlas + sampler + `FontInfo { px_range }` | `instances` |
| 3 | | `instances: array<Instance>` (storage) | | `instances` | |

Globals: `view_proj`, `inv_view_proj`, `view` (rows = camera right/up/back
in world space), `camera_position`, `resolution`, `time`, `delta_time`.

Lights (`@group(0) @binding(1)`, a uniform of fixed size: `LightsUniform`
↔ `OkamiLights`): the first `MAX_LIGHTS` (16) `Light` components,
directional first, as `OkamiLight { position, kind, color, intensity,
direction, range }`. Shaders read them with `okami_light_count()` and
`okami_light(i)` (in `GLOBALS_WGSL`, so every shader can). A light's
position and direction come from its `WorldTransform` (directional: its
`-Z`). `light.rs` has a test that naga lays the WGSL out as the Rust.
The scene's first `Ambient` (design/ambient.md) is in the same uniform's
first 16 bytes (`ambient: vec3<f32>`, then `count`), read with
`okami_ambient()`; none: zero. The environment BRDF table
(`okami_asset::env_brdf`, `Rg16Float` 128², made once in
`RenderContext::new`) is at binding 5 with a clamping linear sampler at
6, read with `okami_env_brdf(n_dot_v, roughness) -> vec2<f32>`.

Vertex inputs: `VertexIn` is position (0), normal (1), uv (2), tangent
(3: `xyz` along u, `w` the bitangent's sign; see okami-asset
`mesh::tangents`); `InstanceIn` starts at 4. `SkinnedVertexIn` adds
joints (4), weights (5); its `InstanceIn` starts at 6.

(Default `max_bind_groups` is 4: a new group needs care.)
Rust ↔ WGSL layouts must match byte for byte: `GlobalsUniform` ↔ `Globals`, `LightsUniform`/`GpuLight` ↔ `OkamiLights`/`OkamiLight`,
each pass's `InstanceRaw`/`SpriteRaw`/`GlyphRaw` ↔ its `*In`, `Vertex`/`SkinnedVertex` ↔ vertex inputs.

Pipelines (`shader::pipeline`): triangle list, CCW front faces, depth
`Less`, blending per `BlendMode`, depth write only when opaque; sprites
and text always double-sided; the sky: no vertex buffers, depth
`Always`, no depth write, `REPLACE`.

Compile error line numbers refer to the *composed* source, offset by the
globals + parts length. Mapping them back to the user file is a known TODO.

## Frame flow (one step of the render workstream)

1. **Begin:** deltas joined (`AwaitDeltas`), the newest debug drawing
   taken (`AwaitDebugDraw`), target acquired (`Target`),
   backends made (`GpuUploader`): textures uploaded (all mips; a failure →
   the checker, `failed: true`), fonts (atlas `Rgba8Unorm` + info buffer
   + bind group, `FontLayout`), shaders built (an error keeps the
   previous backend), meshes, skeletons; materials (re)built once their
   shader and first 4 textures are known: cached pipeline, views padded
   with white, defaults checked against the shader's layout (warnings),
   uniform buffer.
2. **Database load:** both deltas applied; pins refreshed.
3. **`Frame`:** the active views (`active_views`: every camera with a
   `View` whose scene, its `shows` or its own root, isn't `Disabled`, the
   first per target (the main one through its scene's `Presented` camera, if it has one:
   a behaviour's `set_camera`); with no `View` anywhere, the first camera, or the
   default, into `"main"`, seeing everything; a target the frame doesn't
   have (`FrameTargets`: main and `Target::with_named` ones) is skipped).
   Per view, from its scene: time and clear colour from the root's
   `RenderSceneGlobals`, the sky, lights, ambient and `CullCamera`; the
   camera a `PlacedCamera` (the inverse of its `WorldTransform` without
   scale); `delta_time` = the scene's time minus the last drawn one's; its
   globals uniform written; its camera frustum pushed to `frustums` (the
   cull camera's instead, if any), then one per other layer something in its
   scene is in (a `LayerCamera`'s with globals of its own (`LayerGpu`), else a
   copy of the first with that layer's bit), then its cascades' (the casting
   layers' bits: `ShadowSettings::layers`). A layer name the project hasn't
   got is warned of once. Per material
   backend: its default bytes, then the first view's scene's
   `MaterialValues` for it, uploaded if the bytes
   changed. Names go through the material's `parameters` (a graph
   material's `tint` → its shader's `s0`; `MaterialBackend::field`), as
   do defaults and `InstanceValues` (`pack_instance`: the material's
   per-instance defaults, then the draw's values).
   **`BoundsTree`** (beside `Frame`): the world boxes of the mesh draws
   that changed since the last step (`Changed<T>`), or whose mesh came
   or changed, moved in the tree; then **`Visibility`** (after both): the
   tree of each scene root (and the shared tree of parentless entities)
   walked once per frustum of a view showing that scene → `Visible`, a
   `u64` mask per entity, only in the frustums of its layer. A hidden entity (`okami_ecs::Hidden`, its own or
   an ancestor's: `World::is_hidden`; in `RenderSet`) gets no bits
   (it isn't in `Everything`, the list of what may be drawn, made again only when
   what there is, its parents, layers, boxes or ranges change), so no pass draws it: colour, shadows, the ID pass
   (not picked) and its editor icon (a sprite on it). `Frame` leaves
   hidden lights out of the lights uniform.
4. **The prep blocks** (side by side), each iterating its query (order = the
   draw component's storage order) and skipping draws without backends
   or with a material of another kind; mesh and skinned skip draws no view
   sees (`Visible`, tag `VISIBLE`) and upload a section per frustum
   (`FrameInfo::frustums`); sprites and text upload a section per view's
   camera frustum. Each records one bundle per camera (`PassBundle::frustums`);
   The stack's passes, `HdrPasses`, `TonemapPass` and `IdPass` (the picked view: into main,
   else the first) run per view into its target:
   - **sky**: the scene's sky material, if of kind sky: 3 vertices;
     `covers_target` unless its shader mentions `discard`.
   - **mesh / sprite / text**: model matrix from the entity's
     `okami_ecs::WorldTransform` (identity if none; the sim's `PropagateTransforms`
     makes it from `Transform` and the hierarchy, and `RenderSet` sends
     it, not `Transform`; examples/common syncs it by hand); `InstanceValues` packed into the shader's
     `struct Instance` (by name); pushed into `InstanceBatches`, whose
     `upload` sorts by `(blended, shader, material, mesh)`, assigns
     `param_slot`s per shader segment, uploads. Text lays each string out
     (one instance per glyph). What's blended is written **once more per
     camera, back to front** (`SortPoint`: the middle of its box; a text's
     glyphs as one; an entity's `SortOffset`), and listed as runs
     (`DrawList::blended_run`) for `TransparentSort`.
   - **skinned**: as mesh, plus per draw `Skeleton::skinning_matrices`
     on its pose into one frame-wide `Vec<Mat4>`, its start as the
     instance's `joint_offset`; uploaded to the joint storage buffer
     (grows to the next power of two; bind group rebuilt).
   - Each lists its draws in its `DrawList` (no group 0: that's the
     pass's camera, design/render-passes.md): per batch the params
     segment (on a shader change), pipeline (the material's `Pipelines`,
     every variant) + material bind group (on a material change),
     mesh buffers / font bind group (on a change), one instanced draw.
     wgpu's buffers, bind groups and pipelines are reference-counted
     handles, so a list holds clones, not borrows.
5. **`HdrPasses`** (the default stack; one that clears in the middle takes
   another render pass): colour load op `DontCare` if the sky's list covers the
   target (unsafe token; sound because the sky REPLACE-writes every pixel
   first), else `Clear(clear_color)`; depth cleared to 1.0. One render
   pass replaying the lists in draw order, its globals bound at 0
   before each: **sky first** (depth
   `Always`, no depth write), what's opaque of meshes, skinned meshes,
   sprites, particles and text (`replay` leaves blended materials out of
   the main variant), `TransparentSort`'s bundle (`TransparentPass`), debug drawing, all into the HDR image (`HDR_FORMAT`, the
   target's size: every material pipeline is built for it,
   `RenderContext::color_format`). Submit.
6. **`TonemapPass`:** exposure and the camera's tone mapping, the HDR
   image into the target (`RenderContext::output_format`, sRGB-encoded
   by the target if it's sRGB); `DontCare` load (the triangle writes
   every pixel). Submit; `Present` shows a window's texture. Where something
   is drawn after it (an effect, a HUD), into an image instead, `PostEffects`
   and `DisplayPasses` over it, and `Present` copies that to the target. Light past 1.0
   blends as itself: a glow brighter than white, half transparent, adds
   its real colour (before HDR, the 8-bit target clipped it per channel
   first, so warm glows turned yellow-white).

## Frame semantics

- **Deltas, applied in order, none skipped** (design/render-delta.md):
  the render ECS is what every delta so far made it, a mirror of the
  sim's scene. A delta carries only what changed (a component as it is
  now, or its removal); despawns apply last.
- **No interpolation** (blocks.md decision 27): the sim steps once per
  frame and each frame draws the scene exactly as it is. Removed
  2026-11-30 with the old `render(target, prev, curr, alpha)`, draw
  `key`s, and the lerping of draws, poses, parameters and the camera.
- Instance parameters: per field *name* (`InstanceValues`, a component
  sent whole when it changes; `set` merges into it); never-set fields
  are 0.
- Skinned poses: *local* transforms per joint; missing trailing joints use
  the rest pose.
- Material parameters: **persist** (changed 2026-12-02; they used to be
  per frame): a value set in `MaterialValues` stays until set again or
  `reset`; else the
  default from `Material::with_param` (or 0).
- The camera, clear colour and sky persist until the sim changes them.
  **Camera and sky are components of their own** (2026-12-03), not
  fields of `RenderSceneGlobals`: the sim's `SceneClock` writes the globals
  every step (the time), and a store writes a whole component, so a game
  writing the camera there would lose to it, or overwrite the time;
  switching to another sky material is a cut (no crossfade).
- Blended things (but sprites, sorted by depth) in one batch draw in the order their objects first got
  their draw component in the render ECS (storage order; a removal swaps
  the last one into its place). That's the order of the delta's column,
  which is the sim's storage order in the first delta and first-change
  order after. Give them draw components in the order they should
  composite.
- Sky view direction: computed per vertex (far-plane point via
  `inv_view_proj` minus the eye), *unnormalised*, and interpolated across
  the triangle by the GPU (exact for perspective cameras because the
  far-plane point is affine in screen position). Shaders must
  `normalize(in.view_dir)`.

## Named parameters

- A mesh-like shader may declare `struct Material` (per material,
  `material.<field>`) and `struct Instance` (per instance,
  `instance_data(i).<field>` in the vertex stage; pass to the fragment
  stage yourself). Fields: `f32`, `vec2/3/4<f32>`; names starting with `_`
  are padding (any type, never exposed). Anything else is a
  `RenderError::ShaderParams` at compile time.
- At shader creation the composed source is parsed again with
  `wgpu::naga` and the struct bound at group 1 (Material) and the
  instance group is read: names, kinds, byte offsets (naga applies WGSL's
  uniform/storage layout rules, e.g. `vec3` aligns to 16), and the struct
  size, which becomes the uniform buffer size or the storage array stride.
- `Param<T>` is an interned *name* + type marker, not an offset. Hot
  reload re-reflects (a new `ShaderBackend`); the uploader rebuilds the
  shader's materials (new buffers sized to the new struct); handles keep
  working; values for vanished fields or a changed kind are ignored
  silently.
- Field lists: `ShaderBackend::material_params()` / `instance_params()`;
  `Param::checked(fields, name)` for a checked handle.
- The sky uses the same mechanism: `struct Material` in the sky shader,
  `MaterialValues::set(&sky_material, ..)`; no `struct Instance`.

## Sprites and billboards

- `SpriteDraw` (placed by its object's `WorldTransform`): `size` (world units, times the transform's
  scale), `anchor` (0..1 pivot; (0.5, 0) for things standing on the
  ground), `spin` (in-plane radians), `uv_rect` (sprite-sheet frame), colour,
  `billboard`, `views` and `top` (an upright one's picture holds a cell a side: the one the camera is nearest to is
  drawn, `sprite_view` in the prelude; the build's `with_billboard` makes them, design/lod.md §7).
- It names a `material`, or only a `texture` (`SpriteFile`): shown by the
  engine's sprite material (okami-asset `engine::sprite_material`), alpha
  blended; neither: a plain square; both: refused. The component has a
  `material` either way, so nothing else knows; written back
  (`Serialize`: dumps, shared state) it's the `texture` again. From Rust:
  `SpriteDraw::textured(path, &cx)`. In Properties both fields show, and
  choosing one takes the other out (`sceneModel.withSpriteLooks`,
  `sceneEdits.js`).
- `sprite_corner()` in the prelude builds the quad from `vertex_index`:
  - `Fixed` (0): `model * (offset, 0, 1)`: the transform's XY plane.
  - `Camera` (1): `center + camera_right * x + camera_up * y`, from the
    `view` matrix rows: screen-aligned (not "pointing at" the camera
    position, which would distort near the screen edges).
  - `Upright` (2): right = `cross(Y, horizontal direction to the camera)`,
    up = world Y; falls back to the camera's back direction when the camera
    is straight above.
  - Billboards use only the transform's position and per-axis scale
    (column lengths), not its rotation.
- Texture = material `texture0` (Repeat sampler: keep texture borders
  transparent). A texture parameter's `filter = "nearest"` (`TextureFilter`) keeps
  pixel art sharp: `RenderContext` has two samplers every material shares, and
  each texture slot binds one (`sampler0..3`), same pipelines;
  only magnified, as skipping texels would shimmer. Cut-outs: `discard` + `BlendMode::Opaque` (depth-correct).
  Soft sprites: Alpha/Additive. **Blended things draw back to front**,
  every kind among the others, after the opaque ones (`TransparentSort`),
  by how far in front of the camera the middle of each is; a `SortOffset`
  moves one in that order. Only neighbours in it with the same material
  share a batch, so interleaved materials cost more draws. Two that cross
  each other are still drawn one whole after the other.
- One shader with several materials of different blend modes: blend is
  the material's (a pipeline each); the sprites example does this.

## Text (MSDF)

- **The atlas is built ahead of time**, by okami-content's font importer
  (`okami_content::font`, see [okami-content.md](okami-content.md)): a
  `.ttf`/`.otf` in a project's `content/` compiles to a KTX2 atlas, loaded
  as an `okami_asset::Font` (metrics, the front end) plus `FontData`
  (pixels). The uploader checks it (`Font::check`) and uploads the pixels
  as `Rgba8Unorm` (linear, not sRGB); `FontBackend` keeps the metrics
  for layout. Glyph metrics are in ems; `TextDraw::size` = world units per em.
  The `text` example builds its atlas at startup with
  `okami_content::font::build_atlas` (a dev-dependency), so its golden
  image checks the builder too.
- Encoding: pixel = distance/`range_px` + 0.5 (so `px_range` = full range).
  `text_screen_px_range` converts that to screen pixels via `fwidth(uv)`.
  **Outlines/glows must clamp to `text_max_reach_px(uv)`**: beyond the
  stored range distances saturate, and small or edge-on text would turn
  into solid boxes (this happened in the first render of the example).
- Layout: per frame, per draw, `FontLayout::layout` (lines on `\n`,
  alignment, `index` counts every char incl. spaces/newlines, missing → `?`).
  No kerning, no shaping, no wrapping. cosmic-text would be the upgrade.
- Each glyph is an instance (`GlyphRaw`) with no vertex buffer: 6 vertices
  from `vertex_index`. All glyphs of a draw get the same `Instance` block.
  Text pipelines are forced double-sided.
- Fonts with overlapping contours and debugging atlases: see
  [okami-content.md](okami-content.md#fonts).

## Skinning model

- `okami_asset::Skeleton { parents, rest_pose }`: parents must precede children;
  the rest pose is local transforms. Inverse bind matrices are computed
  from it (`inverse(model_space(rest_pose))`), so drawing the rest pose
  yields identity skinning matrices (tested).
- Vertices: 4 joints (`u16`) + 4 weights (should sum to 1).
- Shader: `instance_model(i) * skin_matrix(v, i) * position`; normals the
  same with w = 0 (fine for rotations and uniform scale).
- A glTF importer for skins (later, okami-asset) would supply explicit inverse bind matrices.
  `Skeleton` may need an optional override field for them then.

## Adding a kind

1. Add the kind to `okami_asset::ShaderKind` (and its TOML name), its
   pipeline layout in `RenderContext::new`, `shader::instance_group`,
   and its `VERTEX_BUFFERS` in `shader::pipeline`.
2. Create `src/<kind>/` with the draw component and `PRELUDE` in
   `mod.rs`, `prelude.wgsl`, and `prep.rs`: a block reading `FRAME`,
   its query and the backends it needs (`In<Assets<..>>`), listing its
   draws into a `DrawList` output that provides a new tag in `draws.rs`.
   Mesh-like? Reuse `InstanceBatches`. Then `renderer.rs`
   (design/render-passes.md P5; copy `sprite/renderer.rs`, or
   `static_mesh/renderer.rs` if it casts shadows): `<Kind>Renderer`, a
   composite of the prep and a sub-block per pass it takes part in,
   linked prep → each: `color_pass!(<Kind>ColorPass, <KIND>_COLOR, ..)`
   `transparent_pass!(..)` and `id_pass!(..)` (`kind_pass.rs`) define the
   colour, transparent and ID ones (`InstanceBatches::list_blended` after
   the draws gives the transparent one its order; add its tag to
   `TransparentSort`),
   `shadow_pass!(..)` the shadow one, whose tag `HdrPasses`
   requests.
3. Add the draw component (`impl Component`, `scene.rs`) to `RenderSet`
   (at most 28 types, `component_set!` in okami-ecs `delta.rs`; the order is the apply order) and a query alias.
4. Add the renderer to `RenderParallel` and `Passes`, and its bundles to
   each pass block that plays them (`ColorPass`, `IdPass`: an input
   requesting its tag, in draw order).
5. New asset kinds: a backend in `backend.rs` (and `Backends`), inboxes
   in `GpuUploader`.
6. Add an example (with golden test) that exercises it.
