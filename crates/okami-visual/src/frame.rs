//! [`Frame`]: what every block of a frame shares.

use std::collections::{HashMap, HashSet};

use bytemuck::Zeroable as _;
use okami_asset::AssetKey;
use okami_block::{Block, In, Inbox, Io, Out, Ports, Tag};
use okami_core::Instant;
use okami_ecs::{Assets, EvenDisabled, Query, WorldTransform};
use okami_engine::visualizers::{self, VISUALIZERS, Visualizers};
use glam::Vec4;
use wgpu::util::DeviceExt;

use crate::{
    AmbientQuery, Camera, CameraQuery, CullCameraQuery, GlobalsQuery, LayerCameraQuery, LayerPlace, Layers, LightQuery, MaterialBackend, PlacedCamera, RenderContext, RenderSceneGlobals, RenderStack, SkyQuery, TimeFrom,
    context::GlobalsUniform,
    light::LightsUniform,
    skinned_mesh::SkinnedDraw,
    static_mesh::MeshDraw,
    terrain::Terrain,
    shadow::{MAX_CASCADES, SHADOW_FORMAT, ShadowSettings, ShadowTarget, ShadowUniform, cascades, clear_shadow},
    runtime::{LiveRenderSettings, RENDER_SETTINGS},
    target::{CONTEXT, FrameTargets, TARGET, Wanted},
};

/// The tag of [`Frame`]'s output: every prep block and pass requests it.
pub const FRAME: Tag<Option<FrameInfo>> = Tag::named("okami_visual::render::frame");

/// This frame, as the prep blocks and passes need it: every active view
/// (docs/design/scene-forest.md), and every view's frustums in one list.
/// `None` on [`Frame`]'s output while there's nothing to draw into.
#[derive(Clone, Debug)]
pub struct FrameInfo {
    pub(crate) context: RenderContext,
    /// How visibility works (culling on or off, the tree drawn).
    pub visibility: crate::VisibilitySettings,
    /// The views drawn this frame, in order.
    pub views: Vec<FrameView>,
    /// What each frustum sees is worked out by [`Visibility`](crate::Visibility):
    /// each view's camera, those of its other layers, then its shadow
    /// cascades, view after view (at
    /// most [`MAX_FRUSTUMS`](crate::MAX_FRUSTUMS)). An instance section
    /// per frustum; a pass draws its frustum's.
    pub frustums: Vec<FrustumInfo>,
    /// The project's layers.
    pub layers: Layers,
    /// What the project's stack draws after `post`.
    pub(crate) after_post: AfterPost,
    /// The renderer's own clock, in seconds: what scenes marked
    /// [`TimeFrom::Renderer`] go by.
    pub(crate) clock: f64,
    /// VS Code's *Mesh levels* is on: each mesh is drawn in its level's colour.
    pub(crate) show_levels: bool,
}

/// What a project's stack of passes draws once the picture is tone mapped: a
/// bit per layer. That picture has one sample a pixel, whatever the
/// antialiasing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct AfterPost {
    opaque: u64,
    blended: u64,
    /// The layer's last pass is there: its debug drawing with it.
    debug: u64,
    /// The layers no pass draws: their debug drawing comes at the very end.
    undrawn: u64,
}

impl AfterPost {
    fn new(stack: &RenderStack) -> Self {
        let mut after = Self { undrawn: bits(stack.layers().len()), ..Self::default() };
        for pass in stack.drawn() {
            let layer = 1 << pass.layer;
            let there = if pass.display { layer } else { 0 };
            match pass.draws {
                crate::Draws::Opaque => after.opaque |= there,
                crate::Draws::Blended => after.blended |= there,
            }
            after.debug = after.debug & !layer | there;
            after.undrawn &= !layer;
        }
        after
    }
}

impl FrameInfo {
    /// How many samples a pixel has where a layer's `draws` are drawn, seen
    /// by the camera of `frustum`.
    pub(crate) fn samples(&self, frustum: usize, draws: crate::Draws) -> u32 {
        let after = match draws {
            crate::Draws::Opaque => self.after_post.opaque,
            crate::Draws::Blended => self.after_post.blended,
        };
        self.samples_unless(frustum, self.frustums[frustum].layers & after != 0)
    }

    /// Where its debug drawing is: right after its last pass, or `on_top` of
    /// everything.
    pub(crate) fn debug_samples(&self, frustum: usize, on_top: bool) -> u32 {
        let info = &self.frustums[frustum];
        let at_the_end = on_top || info.layers & self.after_post.undrawn != 0;
        let after = if at_the_end { self.views[info.view].display } else { info.layers & self.after_post.debug != 0 };
        self.samples_unless(frustum, after)
    }

    fn samples_unless(&self, frustum: usize, after_post: bool) -> u32 {
        if after_post { 1 } else { self.views[self.frustums[frustum].view].samples }
    }

    /// The time a scene with `globals` is at, for materials and particles.
    pub(crate) fn time(&self, globals: &RenderSceneGlobals) -> f64 {
        time_of(globals, self.clock)
    }

    /// Every frustum's bit.
    pub fn all_frustums(&self) -> u64 {
        bits(self.frustums.len())
    }

    /// The cameras' frustums (each view's, each of its layers'; not the
    /// cascades'): what kinds that cast no shadows draw in.
    pub fn camera_frustums(&self) -> u64 {
        self.cameras().fold(0, |mask, frustum| mask | 1 << frustum)
    }

    /// The camera (its frustum's index) of view `view` that something seen by the frustums `seen`
    /// is drawn through: its layer's; the view's own if none of them sees it
    /// (it only casts shadows into the picture).
    pub(crate) fn seen_from(&self, view: usize, seen: u64) -> usize {
        let its = self.cameras().find(|&f| self.frustums[f].view == view && seen & (1 << f) != 0);
        its.unwrap_or(self.views[view].frustum)
    }

    /// Those, by index.
    pub(crate) fn cameras(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.frustums.len()).filter(|&f| self.frustums[f].cascade.is_none())
    }
}

/// The longest a frame moves the renderer's own clock, in seconds: after a
/// while without drawing it goes on, instead of leaping.
pub(crate) const LONGEST_STEP: f32 = 0.1;

/// A wireframe view's background, whatever its scene's.
const WIREFRAME_CLEAR: Vec4 = Vec4::new(0.012, 0.013, 0.016, 1.0);

/// The time of a scene with `globals`, the renderer's clock at `clock`.
fn time_of(globals: &RenderSceneGlobals, clock: f64) -> f64 {
    match globals.time_from {
        TimeFrom::Scene => globals.time,
        TimeFrom::Renderer => clock,
    }
}

/// The first `n` bits.
pub(crate) fn bits(n: usize) -> u64 {
    if n >= 64 { u64::MAX } else { (1 << n) - 1 }
}

/// One frustum of the frame ([`FrameInfo::frustums`]).
#[derive(Clone, Debug)]
pub struct FrustumInfo {
    pub frustum: okami_geometry::Frustum,
    /// The view it's for ([`FrameInfo::views`]).
    pub view: usize,
    /// Which of its shadow cascades (`None`: a camera's).
    pub cascade: Option<usize>,
    /// The layers seen in it, a bit each: a camera's one, those casting
    /// shadows.
    pub layers: u64,
    /// World space -> its view space (it looks along -Z).
    pub to_view: glam::Mat4,
    /// Its view space -> clip space: its lens.
    pub projection: glam::Mat4,
    /// Group 0 through it: its globals, its scene's lights and shadow maps.
    pub(crate) globals: wgpu::BindGroup,
}

/// One view of the frame: a camera, drawn into its target.
#[derive(Clone, Debug)]
pub struct FrameView {
    /// Its target's name ([`FrameTargets`](crate::FrameTargets)).
    pub target: String,
    pub width: u32,
    pub height: u32,
    /// The scene it shows, by its root (`None`: the whole world).
    pub scene: Option<okami_ecs::Entity>,
    /// Its scene goes by the renderer's clock ([`TimeFrom::Renderer`]).
    pub live: bool,
    /// Its meshes are drawn as edges ([`View::wireframe`](crate::View)).
    pub wireframe: bool,
    /// Its scene's sky material, if it has one.
    pub sky: Option<AssetKey>,
    /// Its scene's background.
    pub clear_color: Vec4,
    /// Its camera's exposure, curve and gamma ([`Camera`]): the tone
    /// mapping pass's settings.
    pub exposure: f32,
    pub tonemap: crate::Tonemap,
    pub gamma: f32,
    /// Its camera's post-processing, in order ([`PostProcess`](crate::PostProcess)).
    pub effects: Vec<crate::ViewEffect>,
    /// Whether something is drawn once it's tone mapped: a pass after `post`
    /// with something in its layer, an effect, or what's over everything (the
    /// editor's gizmo) where there are effects, for them to leave alone; or
    /// its edges are smoothed there (FXAA). Tone
    /// mapping then leaves the target to [`Present`](crate::Present), after them.
    pub display: bool,
    /// How terrain is drawn in it: its scene's profile's.
    pub terrain: crate::TerrainSettings,
    /// How meshes are: its scene's profile's.
    pub meshes: crate::MeshSettings,
    /// How its edges are smoothed: its scene's profile's.
    pub antialiasing: crate::Antialiasing,
    /// How many samples a pixel of its HDR picture is drawn with: 1 but with
    /// MSAA, then as many as its settings ask for and the GPU has.
    pub samples: u32,
    /// Its shadow maps, when a light of its scene casts shadows.
    pub shadow: Option<ShadowTarget>,
    /// Its ambient occlusion, when its scene asks for it.
    pub occlusion: Option<crate::OcclusionTarget>,
    /// Its camera's frustum ([`FrameInfo::frustums`]): the first layer's.
    pub frustum: usize,
    /// Each layer's frustum, by layer ([`FrameInfo::layers`]): a camera's
    /// ([`LayerCamera`](crate::LayerCamera)), or the view's own. `None`:
    /// nothing in its scene is in that layer, or no pass draws it.
    pub layers: Vec<Option<usize>>,
    /// When its scene has a [`CullCamera`](crate::CullCamera): its entity
    /// and `view_proj`, which the camera's frustum is instead of the
    /// camera's.
    pub cull_camera: Option<(okami_ecs::Entity, glam::Mat4)>,
}

/// Prepares what every block of this frame shares: where the camera is, the
/// time, the lights and each material's current values, uploaded to the
/// GPU once so every pass can read them.
///
/// The frame's shared part, in Parallel before the prep blocks: the globals
/// (time, camera, target size) and the lights ([`Light`](crate::Light))
/// uploaded, and every material's `struct
/// Material` packed (its defaults, then the scene's
/// [`MaterialValues`](crate::MaterialValues)) and uploaded if it changed.
/// Output `frame` (tag [`FRAME`]).
///
/// Each view has a camera per layer of the project's that something in its
/// scene is in ([`Layer`](crate::Layer)): the view's own, or the layer's
/// ([`LayerCamera`](crate::LayerCamera)).
#[derive(Ports, Default)]
pub struct Frame {
    #[input(requests = CONTEXT)]
    pub context: In<Option<RenderContext>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    #[input]
    pub globals: In<GlobalsQuery>,
    #[input]
    pub cameras: In<CameraQuery>,
    #[input]
    pub cull_cameras: In<CullCameraQuery>,
    /// Layers' own cameras.
    #[input]
    pub layer_cameras: In<LayerCameraQuery>,
    /// Scenes switched off: their views aren't drawn.
    #[input]
    pub disabled: In<okami_ecs::Query<(okami_ecs::Disabled,)>>,
    /// Post-processing.
    #[input]
    pub posts: In<crate::PostQuery>,
    /// Which scene each entity is in: a view draws its scene's.
    #[input]
    pub parents: In<okami_ecs::ParentQuery>,
    /// Which of the project's profiles each scene asks for.
    #[input]
    pub profiles: In<crate::scene::ProfileQuery>,
    #[input]
    pub skies: In<SkyQuery>,
    #[input]
    pub lights: In<LightQuery>,
    #[input]
    pub ambients: In<AmbientQuery>,
    /// Is there anything in a scene for ambient occlusion to darken? One of
    /// sprites alone (a 2D one) has none, and goes without.
    #[input]
    pub meshes: In<Query<EvenDisabled<(MeshDraw,)>>>,
    #[input]
    pub skinned: In<Query<EvenDisabled<(SkinnedDraw,)>>>,
    #[input]
    pub grounds: In<Query<EvenDisabled<(Terrain,)>>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    /// New settings, while running (tag [`RENDER_SETTINGS`]): the newest
    /// is used from this step on.
    #[inbox(provides = RENDER_SETTINGS)]
    pub settings: Inbox<LiveRenderSettings>,
    #[inbox(requests = VISUALIZERS)]
    pub chosen: Inbox<Visualizers>,
    #[output(provides = FRAME)]
    pub frame: Out<Option<FrameInfo>>,
    /// The project's settings a scene is drawn with, and its profiles.
    live: LiveRenderSettings,
    /// The project's layers, and those a pass of its stack draws (a bit each).
    layers: Layers,
    drawn: u64,
    /// Those one after `post` does.
    display: u64,
    after_post: AfterPost,
    /// Layers the scene names that the project hasn't got, said once each.
    #[state]
    unknown: HashSet<String>,
    /// The profiles, likewise.
    #[state]
    told_profiles: HashSet<String>,
    /// The numbers of MSAA samples this GPU hasn't got, likewise.
    #[state]
    missing_samples: HashSet<u32>,
    /// The [`PostProcess`](crate::PostProcess)es that aren't used, said once each.
    #[state]
    ignored: HashSet<okami_ecs::Entity>,
    /// Wireframes were asked of a GPU that can't draw them, said once.
    #[state]
    said_no_wireframe: bool,
    #[state]
    show_levels: bool,
    /// How visibility works, given once.
    visibility: crate::VisibilitySettings,
    /// The renderer's own clock, and when it was last moved on.
    #[state]
    clock: (f64, Option<Instant>),
    #[state]
    state: Option<FrameState>,
}

impl Frame {
    /// A frame block with the project's settings that can change while
    /// running (shadows, terrain, profiles), how it culls, and the project's stack: its layers.
    pub fn with_settings(settings: LiveRenderSettings, visibility: crate::VisibilitySettings, stack: &RenderStack) -> Self {
        let passes = stack.drawn();
        let mask = |of: &dyn Fn(&crate::DrawnPass) -> bool| passes.iter().filter(|p| of(p)).fold(0, |mask, pass| mask | 1 << pass.layer);
        let (drawn, display) = (mask(&|_| true), mask(&|pass| pass.display));
        Self { live: settings, visibility, layers: stack.layers().into(), drawn, display, after_post: AfterPost::new(stack), ..Self::default() }
    }

    /// The layers something in the scene is in (but the first), with the
    /// scenes' roots; one the project hasn't got is said, once.
    fn named_layers(&mut self, world: &okami_ecs::World) -> Vec<(usize, okami_ecs::Entity)> {
        let mut named = Vec::new();
        for (entity, layer) in world.storage::<crate::Layer>().iter().flat_map(|layers| layers.iter()) {
            match self.layers.index(&layer.name) {
                Some(0) => {}
                Some(layer) if self.drawn & (1 << layer) != 0 => named.push((layer, world.scene_of(entity))),
                Some(_) => {}
                None => self.say_unknown(&layer.name),
            }
        }
        for (_, camera) in world.storage::<crate::LayerCamera>().iter().flat_map(|cameras| cameras.iter()) {
            if self.layers.index(&camera.layer).is_none() {
                self.say_unknown(&camera.layer);
            }
        }
        named.sort_unstable();
        named.dedup();
        named
    }

    fn say_unknown(&mut self, name: &str) {
        if !name.is_empty() && self.unknown.insert(name.to_owned()) {
            log::warn!("render: the scene names a layer {name:?} that isn't in `layers` in `config/render.toml`: drawn as the first one");
        }
    }
}

/// What the frame keeps between frames: each view's GPU state (by its
/// target), and the materials' uploads.
struct FrameState {
    views: HashMap<String, ViewGpu>,
    /// What each material's buffer holds, to skip redundant uploads.
    uploaded: HashMap<AssetKey, Vec<u8>>,
    scratch: Vec<u8>,
}

/// One view's GPU state: its camera's globals, its scene's lights, its
/// shadow maps.
struct ViewGpu {
    buffer: wgpu::Buffer,
    lights: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// What the shaders read about the shadow maps (bound with them, all
    /// their layers, in `bind_group`).
    shadow: wgpu::Buffer,
    /// Each shadow map's size, kept to what the GPU allows.
    map_size: u32,
    /// Per cascade: its layer, its light camera, and the shadow pass's
    /// group 0 through it.
    shadow_layers: Vec<wgpu::TextureView>,
    shadow_globals: Vec<wgpu::Buffer>,
    shadow_bind_groups: Vec<wgpu::BindGroup>,
    /// All the maps' layers, as shaders read them.
    shadow_map: wgpu::TextureView,
    /// What a layer without shadows has in `shadow`'s place: no cascades.
    no_shadow: wgpu::Buffer,
    /// While its scene asks for it: bound in `bind_group`.
    occlusion: Option<crate::occlusion::OcclusionGpu>,
    /// By layer: the globals of its own camera, once it has had one.
    layers: HashMap<usize, LayerGpu>,
    last_time: Option<f64>,
}

/// A layer's own camera's globals, and group 0 through it: with the view's
/// shadows, and with none.
struct LayerGpu {
    buffer: wgpu::Buffer,
    shadowed: wgpu::BindGroup,
    unshadowed: wgpu::BindGroup,
}

impl ViewGpu {
    /// Group 0 through `globals`, reading `shadow` and `map`.
    fn group(
        context: &RenderContext,
        label: &str,
        globals: &wgpu::Buffer,
        lights: &wgpu::Buffer,
        shadow: &wgpu::Buffer,
        map: &wgpu::TextureView,
        occlusion: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        context.gpu().device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &context.globals_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: lights.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: shadow.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(map) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&context.shadow_sampler) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&context.env_brdf) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&context.env_brdf_sampler) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(occlusion) },
            ],
        })
    }

    /// `uniform` as the globals of `layer`'s own camera; group 0 through it.
    fn layer(&mut self, context: &RenderContext, layer: usize, uniform: &GlobalsUniform, shadows: bool) -> wgpu::BindGroup {
        let gpu = self.layers.entry(layer).or_insert_with(|| {
            let buffer = context.gpu().device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("okami layer globals"),
                size: size_of::<GlobalsUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = |shadow, map| Self::group(context, "okami layer globals", &buffer, &self.lights, shadow, map, &context.no_occlusion);
            LayerGpu {
                shadowed: group(&self.shadow, &self.shadow_map),
                unshadowed: group(&self.no_shadow, &context.no_shadow_map),
                buffer,
            }
        });
        context.gpu().queue.write_buffer(&gpu.buffer, 0, bytemuck::bytes_of(uniform));
        if shadows { gpu.shadowed.clone() } else { gpu.unshadowed.clone() }
    }

    /// Its ambient occlusion for this frame, `size` the picture's, or none.
    fn occlusion(
        &mut self,
        context: &RenderContext,
        size: (u32, u32),
        lens: &glam::Mat4,
        wanted: Option<crate::occlusion::Wanted>,
    ) -> Option<crate::OcclusionTarget> {
        let another = match wanted {
            Some(wanted) => crate::occlusion::OcclusionGpu::ready(&mut self.occlusion, context, size, lens, wanted),
            None => self.occlusion.take().is_some(),
        };
        let target = self.occlusion.as_ref().map(|gpu| gpu.target().clone());
        if another {
            let read = target.as_ref().map_or(&context.no_occlusion, |target| target.result());
            self.bind_group = Self::group(context, "okami globals", &self.buffer, &self.lights, &self.shadow, &self.shadow_map, read);
        }
        target
    }

    fn new(context: &RenderContext, map_size: u32) -> Self {
        let device = &context.gpu().device;
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("okami globals"),
            contents: bytemuck::bytes_of(&GlobalsUniform::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let lights = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("okami lights"),
            contents: bytemuck::bytes_of(&LightsUniform::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let uniform = |label, contents: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            })
        };
        let shadow = uniform("okami shadow", bytemuck::bytes_of(&ShadowUniform::zeroed()));
        let shadow_globals: Vec<wgpu::Buffer> = (0..MAX_CASCADES)
            .map(|_| uniform("okami shadow globals", bytemuck::bytes_of(&GlobalsUniform::zeroed())))
            .collect();
        let shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("okami shadow maps"),
            size: wgpu::Extent3d {
                width: map_size,
                height: map_size,
                depth_or_array_layers: MAX_CASCADES as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_map = shadow_texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let shadow_layers = (0..MAX_CASCADES as u32)
            .map(|layer| {
                shadow_texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("okami shadow cascade"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        // Group 0 for the passes (`globals`, the scene's camera) and for the
        // shadow pass (`light`, its camera, the stand-in map).
        let group = |label: &str, globals: &wgpu::Buffer, map: &wgpu::TextureView| {
            Self::group(context, label, globals, &lights, &shadow, map, &context.no_occlusion)
        };
        let bind_group = group("okami globals", &buffer, &shadow_map);
        let shadow_bind_groups =
            shadow_globals.iter().map(|globals| group("okami shadow globals", globals, &context.no_shadow_map)).collect();
        Self {
            buffer,
            lights,
            bind_group,
            map_size,
            shadow,
            shadow_layers,
            shadow_globals,
            shadow_bind_groups,
            shadow_map,
            no_shadow: uniform("okami no shadow", bytemuck::bytes_of(&ShadowUniform::zeroed())),
            occlusion: None,
            layers: HashMap::new(),
            last_time: None,
        }
    }
}

#[okami_block::block]
impl Block for Frame {
    fn process(&mut self, io: &Io) {
        let (context, targets) = (io.read(self.context), io.read(self.target));
        let Some(context) = &*context else {
            *io.write(self.frame) = None;
            return;
        };
        if targets.is_empty() {
            *io.write(self.frame) = None;
            return;
        }
        if let Some(chosen) = io.receive(self.chosen).last() {
            self.show_levels = chosen.has(visualizers::MESH_LEVELS);
        }
        if let Some(settings) = io.receive(self.settings).last() {
            self.live = settings;
            // Another set of profiles: those still missing are said again.
            self.told_profiles.clear();
        }
        let now = Instant::now();
        let since = self.clock.1.replace(now).map_or(0.0, |last| now.duration_since(last).as_secs_f64());
        self.clock.0 += since.min(f64::from(LONGEST_STEP));
        let clock = self.clock.0;
        let named = {
            let parents = io.read(self.parents);
            parents.view().world().map(|world| self.named_layers(world)).unwrap_or_default()
        };
        let state = self.state.get_or_insert_with(|| FrameState {
            views: HashMap::new(),
            uploaded: HashMap::new(),
            scratch: Vec::new(),
        });
        let queue = &context.gpu().queue;

        // Every active view (docs/design/scene-forest.md): each its camera,
        // and its scene's globals, sky, lights and ambient light.
        let parents = io.read(self.parents);
        let parents = parents.view();
        let scene_cameras = io.read(self.cameras);
        let active = crate::active_views(&scene_cameras, &parents, &io.read(self.disabled).view());
        let layer_cameras = io.read(self.layer_cameras);
        let layer_cameras = layer_cameras.view();
        let (globals, skies, lights, ambients, cull_cameras) = (
            io.read(self.globals),
            io.read(self.skies),
            io.read(self.lights),
            io.read(self.ambients),
            io.read(self.cull_cameras),
        );
        let (meshes, skinned, grounds) = (io.read(self.meshes), io.read(self.skinned), io.read(self.grounds));
        let (meshes, skinned, grounds) = (meshes.view(), skinned.view(), grounds.view());
        let profiles = io.read(self.profiles);
        let profiles = profiles.view();
        let (globals, skies, lights, ambients, cull_cameras) =
            (globals.view(), skies.view(), lights.view(), ambients.view(), cull_cameras.view());
        let placed = |camera: &Camera, world: Option<&WorldTransform>| {
            PlacedCamera::new(*camera, world.map_or(glam::Mat4::IDENTITY, |w| w.matrix()))
        };
        let posts = io.read(self.posts);
        let mut ignored = Vec::new();
        let mut views = Vec::new();
        let mut frustums = Vec::new();
        // The material values of every scene drawn (one buffer per
        // material, so of two scenes setting one's field, the first view's
        // counts).
        let mut values = Vec::new();
        for active in active {
            let Some(target) = targets.get(&active.target).filter(|target| target.wanted != Wanted::No) else { continue };
            let in_scene = |e: okami_ecs::Entity| active.scene.is_none_or(|root| parents.scene_of(e) == root);
            // The settings its scene asks for (docs/design/profiles.md).
            let profile = profiles.iter().find(|&(e, _)| in_scene(e)).map(|(_, (profile,))| profile.name.as_str()).filter(|name| !name.is_empty());
            let options = match profile {
                Some(name) => {
                    let found = self.live.profiles.get(name);
                    if (found.is_none() || self.live.profiles.has_more(name)) && !self.told_profiles.contains(name) {
                        self.told_profiles.insert(name.to_owned());
                        match found {
                            None => log::warn!("render: no profile \"{name}\" (config/profiles/render/{name}.toml): the project's own settings are used"),
                            Some(_) => log::warn!("render: a scene asking for profile \"{name}\" gets its `shadows`, `terrain`, `meshes`, `antialiasing` and `occlusion`; the rest counts if the project starts with it ([profiles] in config/engine.toml)"),
                        }
                    }
                    found.unwrap_or(&self.live.options)
                }
                None => &self.live.options,
            };
            // Which layers' things are in the shadow maps: the first's, unless they say.
            let casting = options.shadows.layers.as_ref().map_or(1, |names| self.layers.mask(names));
            let cascades_wanted = (options.shadows.cascades as usize).min(MAX_CASCADES);
            // The layers something in its scene is in, after the first.
            let mut others: Vec<usize> =
                named.iter().filter(|(_, scene)| active.scene.is_none_or(|root| root == *scene)).map(|(layer, _)| *layer).collect();
            others.dedup();
            if frustums.len() + 1 + others.len() + cascades_wanted > crate::MAX_FRUSTUMS {
                log::warn!("render: more views than {} frustums: {:?} isn't drawn", crate::MAX_FRUSTUMS, active.target);
                continue;
            }
            let map = map_size(&options.shadows, context);
            let gpu = state.views.entry(active.target.clone()).or_insert_with(|| ViewGpu::new(context, map));
            if gpu.map_size != map {
                // The maps, and what binds them, made again.
                *gpu = ViewGpu { last_time: gpu.last_time, ..ViewGpu::new(context, map) };
            }

            // Its scene's values: on its root (showing the whole world, the
            // first entity with globals).
            let found = match active.scene {
                Some(root) => globals.get(root),
                None => globals.iter().next().map(|(_, found)| found),
            };
            let (scene, scene_values) = match found {
                Some((scene, scene_values)) => (scene.into_owned(), scene_values),
                None => (RenderSceneGlobals::default(), None),
            };
            values.extend(scene_values);
            let time = time_of(&scene, clock);
            let delta_time = gpu.last_time.map_or(0.0, |last| (time - last).max(0.0));
            gpu.last_time = Some(time);
            let aspect = target.width as f32 / target.height.max(1) as f32;
            let camera = active.placed;
            let is_hidden = |e| parents.world().is_some_and(|w| w.is_hidden(e));
            let wireframe = active.wireframe && context.gpu().draws_wireframes();
            if active.wireframe && !wireframe && !std::mem::replace(&mut self.said_no_wireframe, true) {
                log::warn!("render: this GPU can't draw wireframes: drawn as always");
            }
            let sky = skies.iter().find(|&(e, _)| in_scene(e) && !is_hidden(e)).map(|(_, (sky,))| sky.material.key()).filter(|_| !wireframe);
            let view = camera.view();
            let view_proj = camera.view_proj(aspect);
            let globals_of = |camera: &PlacedCamera| {
                let view_proj = camera.view_proj(aspect);
                GlobalsUniform {
                    view_proj: view_proj.to_cols_array_2d(),
                    inv_view_proj: view_proj.inverse().to_cols_array_2d(),
                    view: camera.view().to_cols_array_2d(),
                    camera_position: camera.eye.extend(1.0).to_array(),
                    resolution: [target.width as f32, target.height as f32],
                    time: time as f32,
                    delta_time: delta_time as f32,
                }
            };
            let uniform = globals_of(&camera);
            queue.write_buffer(&gpu.buffer, 0, bytemuck::bytes_of(&uniform));
            let (mut packed, caster) = LightsUniform::pack(
                lights
                    .iter()
                    // A hidden light doesn't light (csg.md §9: what's hidden isn't drawn).
                    .filter(|&(e, _)| in_scene(e) && !is_hidden(e))
                    .map(|(_, (light, world))| (light, world.map_or(glam::Mat4::IDENTITY, |w| w.matrix()))),
            );
            let ambient = ambients.iter().find(|&(e, _)| in_scene(e) && !is_hidden(e)).map(|(_, (ambient,))| *ambient);
            // (One with lights that are hidden has lights: it's meant to be dark.)
            let unlit = !lights.iter().any(|(e, _)| in_scene(e)) && !ambients.iter().any(|(e, _)| in_scene(e));
            if unlit && globals.iter().any(|(e, (g, _))| in_scene(e) && g.preview_lights) {
                packed = LightsUniform::pack(crate::light::preview_lights().iter().map(|(light, world)| (light, *world))).0;
                packed.ambient = crate::Ambient::default().radiance().to_array();
            }
            if let Some(ambient) = ambient {
                packed.ambient = ambient.radiance().to_array();
            }
            let wanted = ambient.and_then(|ambient| ambient.occlusion(options.occlusion.quality)).filter(|_| !wireframe);
            let solid = || {
                meshes.iter().any(|(e, _)| in_scene(e)) || skinned.iter().any(|(e, _)| in_scene(e)) || grounds.iter().any(|(e, _)| in_scene(e))
            };
            let wanted = wanted.filter(|_| solid());
            let lens = camera.camera.projection(aspect);
            let occlusion = gpu.occlusion(context, (target.width, target.height), &lens, wanted);
            queue.write_buffer(&gpu.lights, 0, bytemuck::bytes_of(&packed));

            // Its camera's frustum (through its scene's `CullCamera`, if it
            // has one), then its casting light's cameras, one per slice of
            // the camera's view: the shadow pass draws through them, shaders
            // read the maps through them.
            let cull_camera =
                cull_cameras.iter().find(|&(e, _)| in_scene(e)).map(|(e, (c, world))| (e, placed(&c.0, world.as_deref()).view_proj(aspect)));
            let index = views.len();
            let frustum = frustums.len();
            frustums.push(FrustumInfo {
                frustum: okami_geometry::Frustum::from_view_proj(cull_camera.map_or(view_proj, |(_, v)| v)),
                view: index,
                cascade: None,
                layers: 1,
                to_view: view,
                projection: camera.camera.projection(aspect),
                globals: gpu.bind_group.clone(),
            });
            // Its other layers': through their own camera, else through the view's.
            let mut layers = vec![None; self.layers.len()];
            layers[0] = Some(frustum);
            for layer in others {
                layers[layer] = Some(frustums.len());
                let own = self.layers.camera(layer, &layer_cameras, in_scene, &camera);
                frustums.push(match own {
                    Some((camera, place)) => FrustumInfo {
                        frustum: okami_geometry::Frustum::from_view_proj(camera.view_proj(aspect)),
                        view: index,
                        cascade: None,
                        layers: 1 << layer,
                        to_view: camera.view(),
                        projection: camera.camera.projection(aspect),
                        globals: gpu.layer(context, layer, &globals_of(&camera), place == LayerPlace::View),
                    },
                    None => FrustumInfo { layers: 1 << layer, ..frustums[frustum].clone() },
                });
            }
            let shadow = caster.map(|(_, world)| {
                let settings = ShadowSettings { map_size: gpu.map_size, ..options.shadows.clone() };
                let cascades = cascades(&settings, world, &camera, aspect);
                queue.write_buffer(&gpu.shadow, 0, bytemuck::bytes_of(&ShadowUniform::new(&cascades, gpu.map_size)));
                let mut drawn = Vec::with_capacity(cascades.len());
                for (i, (cascade, buffer)) in cascades.iter().zip(&gpu.shadow_globals).enumerate() {
                    let light_globals = GlobalsUniform {
                        view_proj: cascade.view_proj.to_cols_array_2d(),
                        inv_view_proj: cascade.view_proj.inverse().to_cols_array_2d(),
                        view: cascade.view.to_cols_array_2d(),
                        camera_position: cascade.view.inverse().w_axis.to_array(),
                        resolution: [gpu.map_size as f32; 2],
                        ..uniform
                    };
                    queue.write_buffer(buffer, 0, bytemuck::bytes_of(&light_globals));
                    drawn.push((gpu.shadow_layers[i].clone(), frustums.len()));
                    frustums.push(FrustumInfo {
                        frustum: okami_geometry::Frustum::from_view_proj(cascade.view_proj),
                        view: index,
                        cascade: Some(i),
                        layers: casting,
                        to_view: cascade.view,
                        projection: cascade.view_proj * cascade.view.inverse(),
                        globals: gpu.shadow_bind_groups[i].clone(),
                    });
                }
                // Submitted before any kind's shadow (they wait for this frame).
                clear_shadow(context.gpu(), &gpu.shadow_layers[..cascades.len()]);
                ShadowTarget { cascades: drawn }
            });
            // A camera from elsewhere (the editor's): the scene's camera's.
            let effects = active.camera.filter(|_| !wireframe).zip(parents.world()).map(|(camera, world)| {
                let elsewhere = active.scene.is_some_and(|root| world.scene_of(camera) != root);
                let camera = if elsewhere { scene_camera(&scene_cameras, in_scene).unwrap_or(camera) } else { camera };
                crate::post::effects_of(&posts, world, camera, &mut ignored)
            });
            let effects = effects.unwrap_or_default();
            let crate::AntialiasingSettings { mode: antialiasing, samples: wanted } = options.antialiasing;
            let samples = if antialiasing == crate::Antialiasing::Msaa { context.sample_counts.nearest(wanted) } else { 1 };
            if samples != wanted && samples > 1 && self.missing_samples.insert(wanted) {
                log::warn!("render: this GPU has no MSAA with {wanted} samples a pixel: drawn with {samples}");
            }
            // Edges are as bright whatever the camera's exposure and curve.
            let look = if wireframe { Camera::default() } else { camera.camera };
            views.push(FrameView {
                wireframe,
                target: active.target,
                width: target.width,
                height: target.height,
                scene: active.scene,
                live: scene.time_from == TimeFrom::Renderer,
                sky,
                clear_color: if wireframe { WIREFRAME_CLEAR } else { scene.clear_color },
                exposure: look.exposure,
                tonemap: look.tonemap,
                gamma: look.gamma,
                display: !effects.is_empty() || antialiasing == crate::Antialiasing::Fxaa || layers.iter().enumerate().any(|(layer, seen)| seen.is_some() && self.display & (1 << layer) != 0),
                effects,
                terrain: options.terrain,
                meshes: options.meshes,
                antialiasing,
                samples,
                shadow,
                occlusion,
                frustum,
                layers,
                cull_camera,
            });
        }
        for entity in ignored {
            if self.ignored.insert(entity) {
                log::warn!("render: a camera has more than one `PostProcess`: only the nearest is used, not {entity:?}'s");
            }
        }
        // Targets gone: their views' GPU state with them.
        state.views.retain(|name, _| targets.get(name).is_some());

        // Materials: defaults, then what the scene set; uploaded if changed.
        let materials = io.read(self.materials);
        let materials = materials.view();
        state.uploaded.retain(|key, _| materials.contains(*key));
        for (key, material) in materials.iter() {
            // The last one packed wins: the first view's.
            let set = values.iter().rev().flat_map(|v| v.0.iter()).filter(|((m, _), _)| *m == key);
            material.pack(set.map(|((_, name), value)| (*name, value)), &mut state.scratch);
            let uploaded = state.uploaded.entry(key).or_default();
            if *uploaded != state.scratch {
                queue.write_buffer(&material.buffer, 0, &state.scratch);
                uploaded.clone_from(&state.scratch);
            }
        }

        *io.write(self.frame) = Some(FrameInfo { context: context.clone(), visibility: self.visibility, views, frustums, layers: self.layers.clone(), after_post: self.after_post, clock, show_levels: self.show_levels });
    }
}

/// The camera a scene is seen through: the one
/// [`Presented`](crate::Presented), else the first of its cameras with a
/// [`View`](crate::View), else its first.
fn scene_camera(cameras: &CameraQuery, in_scene: impl Fn(okami_ecs::Entity) -> bool) -> Option<okami_ecs::Entity> {
    let cameras = cameras.view();
    let played = |e| !cameras.world().is_some_and(|w| w.is_unplayed(e));
    // The first of the highest (`min_by_key` keeps the first of equals).
    let its = cameras.iter().filter(|&(e, _)| in_scene(e) && played(e));
    its.min_by_key(|(_, (_, _, view, presented, _))| (presented.is_none(), view.is_none())).map(|(e, _)| e)
}

/// The shadow maps' size `shadows` asks for, kept to 256..8192 and what the
/// GPU allows.
fn map_size(shadows: &ShadowSettings, context: &RenderContext) -> u32 {
    let most = context.gpu().device.limits().max_texture_dimension_2d.min(8192);
    shadows.map_size.clamp(256, most.max(256))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LayerPass, StackPass};

    /// Each thing is drawn with as many samples a pixel as the picture it's
    /// played into has: what's after `post` with one.
    #[test]
    fn what_comes_after_post_is_known_by_layer() {
        let of = |layer: &str| LayerPass { layer: Some(layer.into()), ..LayerPass::default() };
        let passes = vec![
            StackPass::Color(of("scene")),
            StackPass::Color(of("marks")),
            StackPass::Post {},
            StackPass::Transparent(of("marks")),
            StackPass::Color(of("hud")),
        ];
        let stack = RenderStack::new(["scene", "marks", "hud", "nowhere"].map(String::from).into(), passes).unwrap();
        assert_eq!(AfterPost::new(&stack), AfterPost { opaque: 0b0100, blended: 0b0010, debug: 0b0110, undrawn: 0b1000 });
        assert_eq!(AfterPost::new(&RenderStack::default()), AfterPost::default());
    }
}
