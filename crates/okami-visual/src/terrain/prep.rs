//! [`TerrainPrep`]: the terrains' patches, for every pass.

use std::{collections::{HashMap, HashSet}, sync::Arc};

use glam::{Mat4, Vec3, Vec3Swizzles};
use okami_asset::{AssetKey, ShaderKind, heightmap::{HeightTree, PATCH}};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Assets, Entity};
use wgpu::util::DeviceExt;

use super::{LayerArrays, GroundTextures, Grounds, patches::{Ground, Patch, select}};
use crate::{
    MaterialBackend, RenderContext, TerrainQuery, VISIBLE, Visible,
    backend::Look,
    draws::{DrawList, TERRAIN_DRAWS},
    frame::{FRAME, FrameInfo},
    instancing::{BatchKey, InstanceBatches, InstanceData, SortPoint},
};

/// Bind group of a terrain's place and heightmap.
const TERRAIN_GROUP: u32 = 2;
/// Bind group of the per-instance parameter segment (`instances`).
const INSTANCE_PARAMS_GROUP: u32 = 3;

/// Matches `PatchIn` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PatchRaw {
    origin: [u32; 2],
    level: u32,
    eye: [f32; 3],
    morph: [f32; 2],
    param_slot: u32,
    entity: u32,
}

impl InstanceData for PatchRaw {
    fn set_param_slot(&mut self, slot: u32) {
        self.param_slot = slot;
    }
}

const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 6] =
    wgpu::vertex_attr_array![0 => Uint32x2, 1 => Uint32, 2 => Float32x3, 3 => Float32x2, 4 => Uint32, 5 => Uint32];

/// The vertex buffers of `terrain` pipelines: the patches alone, a vertex's
/// place in its patch comes from its number.
pub(crate) const VERTEX_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 1] = [Some(wgpu::VertexBufferLayout {
    array_stride: size_of::<PatchRaw>() as u64,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &INSTANCE_ATTRIBUTES,
})];

/// Matches `OkamiTerrain` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct TerrainUniform {
    model: Mat4,
    normals: Mat4,
    cells: [f32; 2],
    cell: [f32; 2],
    height: f32,
    _pad: [f32; 3],
}

impl TerrainUniform {
    fn new(ground: &Ground, tree: &HeightTree) -> Self {
        let cells = tree.cells.as_vec2();
        Self {
            model: ground.world,
            normals: ground.world.inverse().transpose(),
            cells: cells.to_array(),
            cell: (ground.size.xz() / cells).to_array(),
            height: ground.size.y,
            _pad: [0.0; 3],
        }
    }
}

/// Gets the scene's ground ready to draw, once a frame, for every pass that
/// draws it: which patches of each terrain a camera (or a shadow map) sees, and how fine.
///
/// The scene's [`Terrain`](super::Terrain)s: for each frustum that sees one
/// ([`Visible`](crate::Visible)), its quadtree walked from the whole down
/// (docs/design/terrain.md §2): what's outside the frustum is left
/// out, what's near the camera is split into finer patches (a shadow map's as
/// for its view's camera: the ground casts shadows as it's drawn). Each patch is
/// one instance of the same flat grid; the vertex shader lays it over the
/// heights, in the textures [`TerrainBrush`](super::TerrainBrush) keeps. Listed as draws for the passes (output `list`, linked by
/// [`TerrainRenderer`](super::TerrainRenderer)). A terrain whose heights
/// or material has no backend yet, or whose material isn't of kind
/// `terrain` or is blended, is skipped.
#[derive(Ports, Default)]
pub struct TerrainPrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub terrains: In<TerrainQuery>,
    #[input]
    pub grounds: In<Grounds>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[input(requests = VISIBLE)]
    pub visible: In<Visible>,
    #[output(provides = TERRAIN_DRAWS)]
    pub list: Out<DrawList>,
    /// This frame's patches (buffers reused from frame to frame).
    #[state]
    instances: Option<InstanceBatches<AssetKey, Entity, PatchRaw>>,
    /// The grid every patch is, as triangles.
    #[state]
    grid: Option<wgpu::Buffer>,
    /// Each terrain's place and heightmap, bound.
    #[state]
    bound: HashMap<Entity, GroundGpu>,
    #[state]
    patches: Vec<Patch>,
    /// Blended materials, said once each.
    #[state]
    blended: HashSet<AssetKey>,
}

struct GroundGpu {
    uniform: TerrainUniform,
    buffer: wgpu::Buffer,
    /// The heights and paint bound.
    views: [wgpu::TextureView; 3],
    /// The material's layers bound.
    layers: Arc<LayerArrays>,
    bind_group: wgpu::BindGroup,
}

impl GroundGpu {
    fn views(ctx: &RenderContext, textures: &GroundTextures) -> [wgpu::TextureView; 3] {
        let [numbers, weights] = textures.paint.clone().unwrap_or_else(|| ctx.no_paint.clone());
        [textures.heights.clone(), numbers, weights]
    }

    fn new(ctx: &RenderContext, uniform: TerrainUniform, textures: &GroundTextures, layers: &Arc<LayerArrays>) -> Self {
        let views = Self::views(ctx, textures);
        let view = |binding, view| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(view) };
        let device = &ctx.gpu().device;
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("terrain"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain"),
            layout: &ctx.terrain_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                view(1, &textures.heights),
                view(2, &textures.slopes),
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&ctx.slope_sampler) },
                view(4, &views[1]),
                view(5, &views[2]),
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&ctx.layer_sampler) },
                view(7, &layers.views[0]),
                view(8, &layers.views[1]),
                view(9, &layers.views[2]),
                wgpu::BindGroupEntry { binding: 10, resource: layers.scales.as_entire_binding() },
            ],
        });
        Self { uniform, buffer, views, layers: layers.clone(), bind_group }
    }
}

#[okami_block::block]
impl Block for TerrainPrep {
    fn process(&mut self, io: &Io) {
        let mut list = io.write(self.list);
        list.clear();
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        let context = &frame.context;
        let terrains = io.read(self.terrains);
        let terrains = terrains.view();
        self.bound.retain(|&entity, _| terrains.get(entity).is_some());
        let device = &context.gpu().device;
        let instances = self
            .instances
            .get_or_insert_with(|| InstanceBatches::new(device, "terrain patches", context.instance_params_layout.clone()));
        instances.clear();
        let (grounds, materials) = (io.read(self.grounds), io.read(self.materials));
        let materials = materials.view();
        let visible = io.read(self.visible);
        for (entity, (terrain, _, transform, values)) in terrains.iter() {
            let seen = visible.mask(entity);
            if seen & frame.all_frustums() == 0 {
                continue;
            }
            let material_key = terrain.material.key();
            let Some(material) = materials.get(material_key).filter(|m| m.kind == ShaderKind::Terrain) else { continue };
            if material.blended() {
                if self.blended.insert(material_key) {
                    log::warn!("render: {}: a terrain's material can't be blended: it isn't drawn", terrain.material.path());
                }
                continue;
            }
            let Some(textures) = grounds.get(entity) else { continue };
            let ground = terrain.ground(transform.map_or(Mat4::IDENTITY, |w| w.matrix()));
            let values = values.as_ref().map_or(&[][..], |v| &v.0[..]);
            let key = BatchKey { blended: false, shader: material.shader, material: material_key, look: Look::Plain, mesh: entity };
            for f in (0..frame.frustums.len()).filter(|f| seen & (1 << f) != 0) {
                let camera = &frame.frustums[f];
                // Its own place, whatever it's culled from; for a shadow map,
                // the camera's that sees the shadows, so that what casts them is
                // the ground drawn, vertex for vertex, not one that sticks out
                // of it here and there.
                let from = if camera.cascade.is_some() { &frame.frustums[frame.seen_from(camera.view, seen)] } else { camera };
                let Some(eye) = ground.eye(&textures.tree, from.to_view.inverse().transform_point3(Vec3::ZERO)) else { continue };
                self.patches.clear();
                let frustum = frame.visibility.cull.then_some(&camera.frustum);
                let detail = terrain.detail * frame.views[camera.view].terrain.detail;
                select(&textures.tree, &ground, eye, detail, frustum, &mut self.patches);
                for patch in &self.patches {
                    let raw = PatchRaw {
                        origin: (patch.node * PATCH).to_array(),
                        level: patch.level,
                        eye: eye.to_array(),
                        morph: patch.morph,
                        param_slot: 0, // assigned in upload
                        entity: crate::draws::entity_id(entity),
                    };
                    instances.push(key, SortPoint::default(), raw, 1 << f, |out| material.pack_instance(values, out));
                }
            }
            let uniform = TerrainUniform::new(&ground, &textures.tree);
            match self.bound.get_mut(&entity) {
                Some(gpu) if gpu.views == GroundGpu::views(context, textures) && Arc::ptr_eq(&gpu.layers, &material.layers) => {
                    if gpu.uniform != uniform {
                        context.gpu().queue.write_buffer(&gpu.buffer, 0, bytemuck::bytes_of(&uniform));
                        gpu.uniform = uniform;
                    }
                }
                _ => drop(self.bound.insert(entity, GroundGpu::new(context, uniform, textures, &material.layers))),
            }
        }
        instances.upload(frame);
        if instances.batches().is_empty() {
            return;
        }

        list.vertex_buffer(0, instances.instance_buffer());
        list.index_buffer(self.grid.get_or_insert_with(|| grid(device)));
        for batch in instances.batches() {
            // Lookups can't fail: the loop above skipped what's missing.
            let material = materials.get(batch.key.material).unwrap();
            list.pipeline(&material.pipelines);
            list.bind_group(1, &material.bind_group);
            list.bind_group(TERRAIN_GROUP, &self.bound[&batch.key.mesh].bind_group);
            list.bind_group(INSTANCE_PARAMS_GROUP, instances.segment(batch.segment));
            list.draw_indexed(0..PATCH * PATCH * 6, batch.instances.clone());
        }
    }
}

/// A patch's triangles, facing up, every quad cut the same way: so a patch
/// that has slid onto the next level is cut as that level's is.
fn grid(device: &wgpu::Device) -> wgpu::Buffer {
    let side = PATCH + 1;
    let quad = |x: u32, z: u32| {
        let at = z * side + x;
        [at, at + side, at + 1, at + 1, at + side, at + side + 1]
    };
    let indices: Vec<u32> = (0..PATCH).flat_map(|z| (0..PATCH).flat_map(move |x| quad(x, z))).collect();
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("terrain patch"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    })
}
