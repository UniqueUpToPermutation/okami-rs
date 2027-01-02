//! Ground cover: grass, flowers, pebbles, growing on a terrain
//! (docs/design/terrain-brushes.md §6).
//!
//! [`GroundCover`] says what grows, and on which of the ground's layers; the terrain's
//! [`DensityTexture`](crate::DensityTexture) where there's more or less of it.
//! Nothing is kept per plant: a compute shader (`cover.wgsl`) works out every frame where those
//! near a camera stand, always the same way, and how many there are.

use std::collections::{HashMap, HashSet};

use glam::{Mat4, UVec2, Vec2, Vec3, Vec4};
use okami_asset::{AssetKey, Density, Material, Mesh, Resource, ShaderKind, UNPAINTED};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Assets, Component, Entity};
use okami_geometry::{Heights, SECTION};
use wgpu::util::DeviceExt;

use super::{GroundTextures, Grounds};
use crate::{
    CoverQuery, MaterialBackend, MeshBackend, RenderContext, TextureCollection, VISIBLE, Visible,
    draws::{COVER_DRAWS, Counted, DrawList},
    frame::{FRAME, FrameInfo},
    kind_pass::color_pass,
    static_mesh::INSTANCE_SIZE,
};

color_pass!(CoverColorPass, COVER_COLOR, "cover", "what grows on the ground");

/// What grows on the [`Terrain`](crate::Terrain) beside it:
///
/// ```toml
/// [[entity.GroundCover.kinds]]
/// name = "grass"
/// mesh = "#plants.tuft"
/// material = "#plants.grass"
/// grows_on = ["grass", "moss"]
/// spacing = 0.4
/// distance = 50.0
/// ```
///
/// Each kind grows by itself on some of the terrain's material's layers,
/// and where it's painted ([`DensityTexture`](crate::DensityTexture)). Like particles it's only a picture: nothing
/// collides with it, a click goes through it to the ground, and it casts no shadows.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct GroundCover {
    #[serde(default)]
    pub kinds: Vec<CoverKind>,
}

impl Component for GroundCover {}

/// One kind of plant (or pebble) of a [`GroundCover`].
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoverKind {
    /// What it's painted by.
    pub name: String,
    /// Standing on its origin, up along y.
    pub mesh: Resource<Mesh>,
    /// Its shader must be of kind `mesh`; a blended one isn't drawn.
    pub material: Resource<Material>,
    /// The layers of the terrain's material it grows on by itself, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grows_on: Vec<String>,
    /// Kinds of one group take each other's place (tall grass, short grass): planting one in the
    /// editor takes as much of the others away. Of none: it grows among anything.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// How far apart they are where as many as can be grow, in metres.
    #[serde(default = "one")]
    pub spacing: f32,
    /// The smallest and the largest, 1 as the mesh is.
    #[serde(default = "sizes")]
    pub size: Vec2,
    /// How far from the camera the last of them are: they thin out from half of it on.
    /// At most [`MOST_ACROSS`] spacings.
    #[serde(default = "distance")]
    pub distance: f32,
    /// None grow where the ground is steeper, in degrees.
    #[serde(default = "steepest")]
    pub steepest: f32,
    /// How far they lean with the slope: 0 upright, 1 as the ground does.
    #[serde(default)]
    pub lean: f32,
    /// Multiplied with the material's colour, as a mesh's.
    #[serde(default = "crate::scene::white")]
    pub color: Vec4,
}

fn one() -> f32 {
    1.0
}

fn sizes() -> Vec2 {
    Vec2::new(0.8, 1.2)
}

fn distance() -> f32 {
    40.0
}

fn steepest() -> f32 {
    45.0
}

/// How many spacings a kind's `distance` is at most: what the GPU has to go through, and room for, each frame.
pub const MOST_ACROSS: f32 = 256.0;

impl CoverKind {
    pub fn new(name: impl Into<String>, mesh: Resource<Mesh>, material: Resource<Material>) -> Self {
        Self {
            name: name.into(),
            mesh,
            material,
            grows_on: Vec::new(),
            group: String::new(),
            spacing: one(),
            size: sizes(),
            distance: distance(),
            steepest: steepest(),
            lean: 0.0,
            color: Vec4::ONE,
        }
    }

    pub fn growing_on(mut self, layers: &[&str]) -> Self {
        self.grows_on = layers.iter().map(|l| (*l).to_owned()).collect();
        self
    }

    /// `spacing` metres apart, as far as `distance`.
    pub fn spread(mut self, spacing: f32, distance: f32) -> Self {
        (self.spacing, self.distance) = (spacing, distance);
        self
    }

    /// How far apart, and how far from the eye, whatever a file says.
    fn reach(&self) -> (f32, f32) {
        let spacing = if self.spacing.is_finite() { self.spacing.max(0.02) } else { 1.0 };
        (spacing, self.distance.max(0.0).min(spacing * MOST_ACROSS))
    }
}

/// `Cover` in `cover.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CoverUniform {
    model: Mat4,
    /// The frustum's, inwards.
    planes: [Vec4; 6],
    color: Vec4,
    /// In the terrain's space, as all that follows.
    eye: Vec3,
    reach: f32,
    size: Vec2,
    sizes: Vec2,
    /// The first cell looked at.
    from: [i32; 2],
    height: f32,
    spacing: f32,
    /// A bit for each layer it grows on.
    layers: u32,
    /// Its plane in the density; `u32::MAX`: none.
    plane: u32,
    seed: u32,
    entity: u32,
    /// How flat the ground has to be: its normal's y.
    flat: f32,
    lean: f32,
    /// How far from its foot a plant goes, in the world, at size 1.
    radius: f32,
    _pad: f32,
    /// The ground's, across and down (its texture has more texels).
    cells: Vec2,
    _end: Vec2,
}

/// Cells a side of a workgroup.
const GROUP: u32 = 8;

struct Pipeline {
    layout: wgpu::BindGroupLayout,
    place: wgpu::ComputePipeline,
}

impl Pipeline {
    fn new(ctx: &RenderContext) -> Self {
        let device = &ctx.gpu().device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ground cover"),
            source: wgpu::ShaderSource::Wgsl(include_str!("cover.wgsl").into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty, count: None };
        let buffer = |binding, ty| entry(binding, wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None });
        let texture = |binding, sample_type, view_dimension| {
            entry(binding, wgpu::BindingType::Texture { sample_type, view_dimension, multisampled: false })
        };
        let (flat, whole) = (wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Uint);
        let written = wgpu::BufferBindingType::Storage { read_only: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ground cover"),
            entries: &[
                buffer(0, wgpu::BufferBindingType::Uniform),
                buffer(1, written),
                buffer(2, written),
                texture(3, whole, flat),
                texture(4, whole, flat),
                texture(5, wgpu::TextureSampleType::Float { filterable: false }, flat),
                texture(6, whole, wgpu::TextureViewDimension::D2Array),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ground cover"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let place = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("place"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("place"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { layout, place }
    }
}

/// A terrain's painted plants on the GPU: a layer a plane.
struct Sown {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    now: Density,
}

impl Sown {
    /// `None`: too big for this GPU.
    fn new(ctx: &RenderContext, now: &Density) -> Option<Self> {
        let (device, size) = (&ctx.gpu().device, now.samples());
        let layers = now.planes().len().max(1) as u32;
        if size.max_element() > device.limits().max_texture_dimension_2d || layers > device.limits().max_texture_array_layers {
            return None;
        }
        let texture = Self::texture(device, size, layers);
        let sown = Self { view: Self::view(&texture), texture, now: now.clone() };
        for (z, plane) in now.planes().iter().enumerate() {
            sown.write(ctx, z, plane, UVec2::ZERO, size);
        }
        Some(sown)
    }

    /// Nothing painted.
    fn none(ctx: &RenderContext) -> wgpu::TextureView {
        Self::view(&Self::texture(&ctx.gpu().device, UVec2::ONE, 1))
    }

    fn texture(device: &wgpu::Device, size: UVec2, layers: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ground cover density"),
            size: wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: layers },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R16Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    fn view(texture: &wgpu::Texture) -> wgpu::TextureView {
        texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
    }

    /// The samples from `from` up to, not with, `to` of plane `z`.
    fn write(&self, ctx: &RenderContext, z: usize, plane: &Heights, from: UVec2, to: UVec2) {
        let texels: Vec<u16> = (from.y..to.y).flat_map(|y| (from.x..to.x).map(move |x| plane.get(x, y))).collect();
        let size = to - from;
        ctx.gpu().queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: from.x, y: from.y, z: z as u32 },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&texels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.x * 2), rows_per_image: None },
            wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
        );
    }

    /// Sends the sections that aren't as they were: how many. `None`: it's to be made anew.
    fn follow(&mut self, ctx: &RenderContext, now: &Density) -> Option<usize> {
        let changed = now.changed(&self.now)?;
        for (plane, section) in &changed {
            let from = section * SECTION;
            self.write(ctx, *plane, &now.planes()[*plane], from, (from + SECTION).min(now.samples()));
        }
        self.now = now.clone();
        Some(changed.len())
    }
}

/// One kind's plants in one camera's sight.
struct Patch {
    /// How many there's room for.
    capacity: u64,
    uniform: wgpu::Buffer,
    counted: Counted,
    /// What's bound: the ground's, the density's.
    views: [wgpu::TextureView; 4],
    group: wgpu::BindGroup,
    /// Drawn this frame.
    used: bool,
}

impl Patch {
    fn new(ctx: &RenderContext, layout: &wgpu::BindGroupLayout, capacity: u64, views: [wgpu::TextureView; 4]) -> Self {
        let device = &ctx.gpu().device;
        let buffer = |label, size, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false });
        let (storage, sent) = (wgpu::BufferUsages::STORAGE, wgpu::BufferUsages::COPY_DST);
        let uniform = buffer("ground cover", size_of::<CoverUniform>() as u64, wgpu::BufferUsages::UNIFORM | sent);
        let counted = Counted {
            instances: buffer("ground cover instances", capacity * INSTANCE_SIZE, storage | wgpu::BufferUsages::VERTEX),
            arguments: buffer("ground cover count", 20, storage | sent | wgpu::BufferUsages::INDIRECT),
        };
        let view = |binding: usize| wgpu::BindGroupEntry { binding: binding as u32, resource: wgpu::BindingResource::TextureView(&views[binding - 3]) };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground cover"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: counted.arguments.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: counted.instances.as_entire_binding() },
                view(3),
                view(4),
                view(5),
                view(6),
            ],
        });
        Self { capacity, uniform, counted, views, group, used: true }
    }
}

/// Gets what grows on the scene's ground ready to draw, once a frame.
///
/// For each kind of each [`GroundCover`] and each camera that sees its terrain, one compute dispatch
/// goes through the cells (`spacing` across) around the camera. Each has
/// a plant or not, by a hash of which cell it is, the ground's layers there
/// (`grows_on`) and the density painted ([`DensityTexture`](crate::DensityTexture), kept on the GPU, the sections
/// changed sent). Those there are and in sight are written as a mesh's instances,
/// standing on the heights [`TerrainBrush`](super::TerrainBrush) keeps (so sculpted ground takes them along), and counted:
/// one indirect draw each. Output `list`.
#[derive(Ports, Default)]
pub struct CoverPrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub covers: In<CoverQuery>,
    #[input]
    pub grounds: In<Grounds>,
    #[input]
    pub meshes: In<Assets<MeshBackend>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[input(requests = VISIBLE)]
    pub visible: In<Visible>,
    #[output(provides = COVER_DRAWS)]
    pub list: Out<DrawList>,
    /// How many sections of density were sent to the GPU this frame.
    #[output]
    pub sent: Out<usize>,
    #[state]
    pipeline: Option<Pipeline>,
    #[state]
    sown: HashMap<Entity, Sown>,
    /// In place of a density there isn't.
    #[state]
    none: Option<wgpu::TextureView>,
    /// By terrain, kind and frustum.
    #[state]
    patches: HashMap<(Entity, usize, usize), Patch>,
    /// Each material's `struct Instance`, as it is by itself: one for all its plants.
    #[state]
    params: HashMap<AssetKey, (Vec<u8>, wgpu::BindGroup)>,
    /// What's wrong, said once.
    #[state]
    said: HashSet<String>,
}

impl CoverPrep {
    /// The density painted on `entity`, as it is now.
    fn sow(&mut self, ctx: &RenderContext, entity: Entity, textures: &TextureCollection, sent: &mut usize) -> wgpu::TextureView {
        let density = textures.density().and_then(|t| Some((t, t.density()?)));
        let heights = textures.heights().map(Heights::size);
        let fits = density.filter(|(texture, density)| {
            let fits = heights.is_none_or(|size| size == density.samples());
            if !fits {
                self.say(format!("{}: {} samples of plants for {} of heights: they're left out", texture.file.path(), density.samples(), heights.unwrap_or_default()));
            }
            fits
        });
        if let Some((texture, density)) = fits {
            match self.sown.get_mut(&entity).and_then(|sown| sown.follow(ctx, density)) {
                Some(sections) => *sent += sections,
                None => match Sown::new(ctx, density) {
                    Some(sown) => drop(self.sown.insert(entity, sown)),
                    None => {
                        self.sown.remove(&entity);
                        self.say(format!("{}: {} samples are too many for this GPU: it's left out", texture.file.path(), density.samples()));
                    }
                },
            }
        } else {
            self.sown.remove(&entity);
        }
        match self.sown.get(&entity) {
            Some(sown) => sown.view.clone(),
            None => self.none.get_or_insert_with(|| Sown::none(ctx)).clone(),
        }
    }

    fn say(&mut self, wrong: String) {
        if !self.said.contains(&wrong) {
            log::warn!("render: {wrong}");
            self.said.insert(wrong);
        }
    }

    fn views(ctx: &RenderContext, ground: &GroundTextures, density: &wgpu::TextureView) -> [wgpu::TextureView; 4] {
        let [numbers, weights] = ground.paint.clone().unwrap_or_else(|| ctx.no_paint.clone());
        [ground.heights.clone(), numbers, weights, density.clone()]
    }

    /// The parameters of `material`'s instances, bound.
    fn params(&mut self, ctx: &RenderContext, key: AssetKey, material: &MaterialBackend) -> wgpu::BindGroup {
        let mut bytes = Vec::new();
        material.pack_instance(&[], &mut bytes);
        bytes.resize(bytes.len().max(16).next_multiple_of(16), 0); // (a buffer isn't empty)
        if let Some((was, group)) = self.params.get(&key) && *was == bytes {
            return group.clone();
        }
        let device = &ctx.gpu().device;
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ground cover parameters"),
            contents: &bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground cover parameters"),
            layout: &ctx.instance_params_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        self.params.insert(key, (bytes, group.clone()));
        group
    }
}

#[okami_block::block]
impl Block for CoverPrep {
    fn process(&mut self, io: &Io) {
        let (mut list, mut sent) = (io.write(self.list), io.write(self.sent));
        list.clear();
        *sent = 0;
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        let covers = io.read(self.covers);
        let covers = covers.view();
        self.sown.retain(|&entity, _| covers.get(entity).is_some());
        if covers.iter().next().is_none() {
            self.patches.clear();
            self.params.clear();
            return;
        }
        self.patches.values_mut().for_each(|patch| patch.used = false);
        let ctx = &frame.context;
        let gpu = ctx.gpu();
        let (grounds, meshes, materials) = (io.read(self.grounds), io.read(self.meshes), io.read(self.materials));
        let (meshes, materials) = (meshes.view(), materials.view());
        let visible = io.read(self.visible);
        let pipeline = self.pipeline.take().unwrap_or_else(|| Pipeline::new(ctx));
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ground cover") });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ground cover"), timestamp_writes: None });
        pass.set_pipeline(&pipeline.place);
        for (entity, (cover, terrain, textures, transform)) in covers.iter() {
            let Some(textures_now) = grounds.get(entity) else { continue };
            let density = self.sow(ctx, entity, textures, &mut sent);
            let seen = visible.mask(entity) & frame.camera_frustums();
            let layers = materials.get(terrain.material.key()).map(|m| &m.layers.names[..]).unwrap_or_default();
            let ground = terrain.ground(transform.map_or(Mat4::IDENTITY, |w| w.matrix()));
            let inverse = ground.world.inverse();
            // (Distances are the world's, the cells the terrain's.)
            let scale = ground.world.x_axis.truncate().length().min(ground.world.z_axis.truncate().length());
            if seen == 0 || !inverse.is_finite() || scale <= 0.0 {
                continue;
            }
            for (number, kind) in cover.kinds.iter().enumerate() {
                let Some(mesh) = meshes.get(kind.mesh.key()).filter(|m| !m.skinned) else { continue };
                let Some(material) = materials.get(kind.material.key()).filter(|m| m.kind == ShaderKind::Mesh) else { continue };
                if material.blended() {
                    self.say(format!("{}: what grows on the ground can't be blended: `{}` isn't drawn", kind.material.path(), kind.name));
                    continue;
                }
                let (spacing, reach) = kind.reach();
                let (spacing, reach) = (spacing / scale, reach / scale);
                let across = (reach / spacing).ceil();
                // Every cell a circle of this radius is in.
                let capacity = (std::f32::consts::PI * (across + 1.5) * (across + 1.5)).ceil() as u64;
                let grows = |(i, name): (usize, &String)| if kind.grows_on.contains(name) { 1u32.checked_shl(i as u32).unwrap_or(0) } else { 0 };
                let plane = textures.density().and_then(|t| {
                    let plane = t.kinds.iter().position(|k| *k == kind.name)?;
                    self.sown.get(&entity).filter(|sown| plane < sown.now.planes().len()).map(|_| plane as u32)
                });
                let grown = layers.iter().enumerate().map(grows).fold(0, |all, bit| all | bit);
                if grown == 0 && plane.is_none() {
                    continue;
                }
                let corner = mesh.bounds.min.abs().max(mesh.bounds.max.abs());
                let mut frustums = Vec::new();
                for f in frame.cameras().filter(|f| seen & (1 << f) != 0) {
                    let camera = &frame.frustums[f];
                    let eye = inverse.transform_point3(camera.to_view.inverse().transform_point3(Vec3::ZERO));
                    let size = terrain.size;
                    let over = Vec2::new(eye.x, eye.z) - Vec2::new(eye.x, eye.z).clamp(size * -0.5, size * 0.5);
                    if !eye.is_finite() || over.length() > reach {
                        continue;
                    }
                    let from = ((Vec2::new(eye.x, eye.z) + size * 0.5 - reach) / spacing).floor();
                    let uniform = CoverUniform {
                        model: ground.world,
                        planes: if frame.visibility.cull { *camera.frustum.planes() } else { [Vec4::ZERO; 6] },
                        color: kind.color,
                        eye,
                        reach,
                        size,
                        sizes: kind.size,
                        from: from.as_ivec2().to_array(),
                        height: terrain.height,
                        spacing,
                        layers: grown,
                        plane: plane.unwrap_or(u32::MAX),
                        // (Kinds aren't where others are. By place, so that the same scene is the same picture.)
                        seed: number as u32 + 1,
                        entity: crate::draws::entity_id(entity),
                        flat: kind.steepest.clamp(0.0, 90.0).to_radians().cos(),
                        lean: kind.lean.clamp(0.0, 1.0),
                        radius: corner.length() * ground.world.to_scale_rotation_translation().0.abs().max_element(),
                        _pad: 0.0,
                        cells: textures_now.tree.cells.as_vec2(),
                        _end: Vec2::ZERO,
                    };
                    let views = Self::views(ctx, textures_now, &density);
                    let key = (entity, number, f);
                    if self.patches.get(&key).is_none_or(|p| p.capacity < capacity || p.views != views) {
                        self.patches.insert(key, Patch::new(ctx, &pipeline.layout, capacity, views));
                    }
                    let Some(patch) = self.patches.get_mut(&key) else { continue };
                    patch.used = true;
                    gpu.queue.write_buffer(&patch.uniform, 0, bytemuck::bytes_of(&uniform));
                    // (Of how many: none yet.)
                    gpu.queue.write_buffer(&patch.counted.arguments, 0, bytemuck::cast_slice(&[mesh.index_count, 0, 0, 0, 0]));
                    pass.set_bind_group(0, &patch.group, &[]);
                    let groups = (2 * across as u32 + 2).div_ceil(GROUP);
                    pass.dispatch_workgroups(groups, groups, 1);
                    frustums.push((f, patch.counted.clone()));
                }
                if frustums.is_empty() {
                    continue;
                }
                list.pipeline(&material.pipelines);
                list.bind_group(1, &material.bind_group);
                list.bind_group(2, &self.params(ctx, kind.material.key(), material));
                list.vertex_buffer(0, &mesh.vertex_buffer);
                list.index_buffer(&mesh.index_buffer);
                list.draw_counted(frustums);
            }
        }
        drop(pass);
        gpu.queue.submit([encoder.finish()]);
        self.patches.retain(|_, patch| patch.used);
        self.pipeline = Some(pipeline);
    }
}

const _: () = assert!(UNPAINTED == 32768, "cover.wgsl has it too");
