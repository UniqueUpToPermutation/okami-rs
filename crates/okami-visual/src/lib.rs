//! # okami-visual
//!
//! The GPU renderer, as blocks of the `render` workstream.
//!
//! ```text
//!   simulation (one step per frame)        content (or code)
//!   ───────────────────────────────        ─────────────────
//!   sim ECS ── RenderDelta ──┐             Loaded<T>, Release<T> ──┐
//!   (database store: what    │                                     │
//!    changed)                ▼                                     ▼
//!   render  Begin:    AwaitDisplay ─▶ AwaitDeltas ─▶ Target ─▶ GpuUploader (backends, by asset key)
//!           Parallel: database load (the scene and the backends, into the render ECS)
//!                     Frame ─▶ a renderer per kind (SkyRenderer, MeshRenderer, ...):
//!                              its prep, then a sub-block per pass it takes part in
//!                           ─▶ TransparentSort (every kind's blended draws, back to front)
//!                           ─▶ ColorPass, TransparentPass: a block per pass of the project's stack
//!                           ─▶ HdrPasses (plays them in one render pass, HDR)
//!                           ─▶ PostEffects (the camera's effects over light)
//!                           ─▶ TonemapPass (to the target; to an image, if something comes after it)
//!                           ─▶ PostEffects (its effects over the screen's colours)
//!                           ─▶ DisplayPasses (the stack's passes after `post`: a HUD)
//!                           ─▶ Present
//! ```
//!
//! * **The scene is ECS components** ([`WorldTransform`](okami_ecs::WorldTransform),
//!   [`static_mesh::MeshDraw`], ..., [`RenderSceneGlobals`]): plain data
//!   naming its assets by [`Resource`](okami_asset::Resource), no GPU
//!   handles. The sim keeps them in its ECS; **each frame** it sends what
//!   changed, a [`RenderDelta`] (a generic `okami_ecs::DatabaseDelta` of
//!   [`RenderSet`]). Applied in order to the render ECS, deltas mirror
//!   the sim's scene there; the passes draw it from ECS queries as it then
//!   is (no interpolation: the sim steps once per frame).
//! * **Assets become backends** ([`GpuUploader`]): every `Loaded<T>` mailed
//!   (textures, fonts, shaders, meshes, skeletons, materials) is uploaded
//!   into a backend ([`TextureBackend`], ...), kept in the render ECS's
//!   asset section by key; a `Release<T>` drops it. A failed texture is a
//!   magenta/black checker; a draw whose assets have no backend yet isn't
//!   drawn.
//! * **Each kind is a block with a sub-block per pass it takes part in**
//!   ([`MeshRenderer`], ...; design/render-passes.md P5): its prep
//!   ([`MeshPrep`], ...) reads its draws and the backends through pins,
//!   uploads its instances and lists its draws ([`DrawList`]) once a
//!   frame; each pass's sub-block draws that list through the pass's
//!   camera: the colour pass's and the ID pass's record it as a render
//!   bundle ([`MeshColorPass`], [`MeshIdPass`]) which the pass's block
//!   plays in draw order ([`ColorPass`], [`TransparentPass`], the picture's,
//!   through [`HdrPasses`]: the project's stack, [`RenderStack`];
//!   [`IdPass`], which entity is drawn where, only when asked
//!   ([`PickRequest`])); the shadow pass's draws into the shadow map
//!   ([`MeshShadow`]). A workstream may have only some kinds
//!   ([`runtime::Passes`]).
//! * **Shaders** are written against their kind's contract, a WGSL
//!   prelude prepended to your code (see [`static_mesh::PRELUDE`],
//!   [`skinned_mesh::PRELUDE`], [`sky::PRELUDE`], [`post::PRELUDE`], [`sprite::PRELUDE`],
//!   [`text::PRELUDE`]); a shader's kind is its TOML setting.
//! * **Named parameters**: a shader declares `struct Material { .. }` and/or
//!   `struct Instance { .. }`; their layouts are reflected, and you set
//!   fields by name ([`Param`], [`MaterialValues`], [`InstanceValues`]);
//!   they keep their values until changed.
//! * **In an engine**, the `render` module ([`runtime`], [`register`]) adds
//!   a `render` workstream that draws into the window module's window.

mod animated;
mod antialiasing;
mod backend;
mod uploader;
mod camera;
mod context;
pub mod debug;
mod depth;
mod editor_icon;
mod draws;
mod kind_pass;
mod error;
mod frame;
mod id_pass;
mod gpu;
mod instancing;
mod layers;
mod levels;
mod ranges;
mod light;
mod color_pass;
mod hdr_passes;
mod merge_depth;
mod stack;
mod profile;
mod occlusion;
mod params;
pub mod particles;
pub mod post;
pub mod runtime;
mod scene;
mod shader;
pub mod skinned_mesh;
pub mod sky;
pub mod sprite;
pub mod static_mesh;
mod shadow;
mod target;
pub mod terrain;
pub mod text;
pub mod textures;
mod ticks;
mod tonemap;
mod transparent;
mod visibility;

// Re-exports: the crate's public API, flattened so users write
// `okami_visual::GpuUploader` instead of `okami_visual::uploader::GpuUploader`.
pub use animated::{ANIMATED, Animated};
pub use antialiasing::{Antialiasing, AntialiasingSettings, Fxaa, MSAA_SAMPLES};
pub use backend::{
    BackendDelta, Backends, FontBackend, HeightmapBackend, MaterialBackend, MeshBackend, ShaderBackend, SkeletonBackend, TextureBackend,
};
pub use uploader::GpuUploader;
pub use camera::{
    ActiveView, Camera, CullCamera, MAIN_TARGET, PlacedCamera, Presented, Projection, Tonemap, View, active_views, looked_through,
    looked_through_entity,
};
pub use context::{DEPTH_FORMAT, HDR_FORMAT, MAX_TEXTURES, RenderContext};
pub use okami_asset::{BlendMode, TextureFilter, Transform};
pub use editor_icon::{EditorIcon, Icon};
pub use error::RenderError;
pub use debug::{DEBUG_DRAW, DebugDraw, DebugLayer, DebugText, SceneDraw, ScreenLayer, TextPlace};
pub use draws::{DEBUG_DRAWS, DrawList, MESH_DRAWS, PassBundle, SKINNED_DRAWS, SKY_DRAWS, SPRITE_DRAWS, TERRAIN_DRAWS, COVER_DRAWS, TEXT_DRAWS};
pub use debug::{DEBUG_COLOR, DebugBundles, DebugColorPass, DebugRenderer};
pub use frame::{FRAME, Frame, FrameInfo};
pub use gpu::{Gpu, GpuError};
pub use layers::{Layer, LayerCamera, LayerPlace, Layers, MAX_LAYERS, seen_from};
pub use levels::MeshSettings;
pub use ranges::{Fade, VisibleRange};
pub use light::{Ambient, Light, LightKind, MAX_LIGHTS};
pub use depth::{DEPTH, DEPTH_READ, DepthRead, DepthRequest, Surface};
pub use id_pass::{Ask, IdBundles, IdPass, IdRegion, PICK, PICKED, PickRequest, Picked, Picks};
pub use color_pass::{ColorPass, PassDraws, TransparentPass};
pub use hdr_passes::{HDR, HdrImage, HdrPasses, DisplayPasses};
pub use stack::{Below, Clears, DrawnPass, Draws, LayerPass, RenderStack, StackPass};
pub use profile::{Profiles, RenderOptions, RenderProfile, TerrainSettings};
pub use occlusion::{OCCLUSION, OcclusionPass, OcclusionQuality, OcclusionSettings, OcclusionTarget};
pub use shadow::{MAX_CASCADES, SHADOW_MAP_SIZES, ShadowSettings, ShadowTarget};
pub use ticks::{TICKS, Tick};
pub use post::{PostEffect, PostEffects, PostProcess, PostQuery, ViewEffect};
pub use tonemap::{Present, TonemapPass};
pub use visibility::{
    BOUNDS, BOUNDS_DRAW, BoundsTree, Drawn, Everything, MAX_FRUSTUMS, SKINNED_MARGIN, SceneBounds, SeenBy, ShowBounds, Source,
    Sources, VISIBLE, Visibility, VisibilityScratch, VisibilitySettings, Visible, mesh_bounds,
};
pub use params::{Param, ParamInfo, ParamKind, ParamType};
pub use runtime::{Passes, RenderBegin, RenderParallel};
pub use scene::{
    AmbientQuery, CameraQuery, CullCameraQuery, LayerCameraQuery, GlobalsQuery, InstanceValues, LightQuery, MaterialValues, MeshQuery, Pose, PoseQuery, RenderDelta, RenderSceneGlobals,
    CoverQuery, EmitterQuery, RenderSet, SkinnedQuery, SortOffset, SortOffsetQuery, Sky, SkyQuery, SpriteQuery, TerrainQuery, TextQuery, TextString, register_components,
    TimeFrom,
};
pub use shader::{GLOBALS_WGSL, ID_FORMAT, Variant, compose_shader};
pub use skinned_mesh::{
    SKINNED_COLOR, SKINNED_ID, SKINNED_OCCLUSION, SKINNED_SHADOW, SkinnedOcclusion, SkinnedColorPass, SkinnedIdPass, SkinnedPrep, SkinnedRenderer, SkinnedTransparent, SKINNED_TRANSPARENT, SkinnedShadow,
};
pub use sky::{SKY_COLOR, SkyColorPass, SkyPrep, SkyRenderer};
pub use particles::{
    PARTICLE_COLOR, PARTICLE_ID, ParticleBackend, ParticleColorPass, ParticleEmitter, ParticleIdPass, ParticlePrep, ParticleRenderer, ParticleTransparent, PARTICLE_TRANSPARENT,
};
pub use sprite::{SPRITE_COLOR, SPRITE_ID, SpriteColorPass, SpriteIdPass, SpritePrep, SpriteRenderer, SpriteTransparent, SPRITE_TRANSPARENT};
pub use static_mesh::{MESH_COLOR, MESH_ID, MESH_OCCLUSION, MESH_SHADOW, MeshOcclusion, MeshColorPass, MeshIdPass, MeshPrep, MeshRenderer, MeshTransparent, MESH_TRANSPARENT, MeshShadow};
pub use target::{AwaitDisplay, CONTEXT, FrameTarget, FrameTargets, OffscreenTarget, SURFACE, TARGET, TARGETS, Target, TargetMail, WINDOW_IMAGE, Wanted, WindowImage, WindowSurface};
pub use terrain::{
    COVER_COLOR, CoverColorPass, CoverKind, CoverPrep, GroundCover, Grounds, TERRAIN_COLOR, TERRAIN_ID, TERRAIN_OCCLUSION, TERRAIN_SHADOW, TerrainOcclusion, Terrain, TerrainBrush, TerrainColorPass, TerrainIdPass, TerrainPrep, TerrainRenderer, TerrainShadow,
};
pub use textures::{CollectionTexture, DensityTexture, HeightTexture, TextureCollection, WeightTexture};
pub use transparent::{TRANSPARENT, TransparentDraws, TransparentSort};
pub use text::{TEXT_COLOR, TEXT_ID, TextColorPass, TextIdPass, TextPrep, TextRenderer, TextTransparent, TEXT_TRANSPARENT};

/// Make the `render` module available to `config/engine.toml` (see
/// [`runtime`]).
///
/// Also registers the scene's components with the global
/// [`ComponentRegistry`](okami_ecs::ComponentRegistry), so scene files can
/// hold them ([`register_components`]).
pub fn register(registry: &mut okami_engine::Registry) {
    runtime::register(registry);
    let mut components = okami_ecs::ComponentRegistry::global().write().unwrap_or_else(|p| p.into_inner());
    // Twice (a second engine in the process) is fine: the names are taken by these types.
    let _ = register_components(&mut components);
}

// Let downstream crates use exactly our versions of these without adding
// their own dependency (avoids version mismatches).
pub use {okami_asset, okami_geometry, glam, wgpu};
