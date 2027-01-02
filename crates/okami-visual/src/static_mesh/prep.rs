//! [`MeshPrep`]: the static meshes' draws, for every pass.

use okami_asset::{AssetKey, ShaderKind};
use glam::Mat4;
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::Assets;

use super::Vertex;
use crate::{
    MaterialBackend, MeshBackend, MeshQuery, SortOffsetQuery, VISIBLE, Visible,
    draws::{DrawList, MESH_DRAWS},
    frame::{FRAME, FrameInfo},
    backend::Look,
    levels::{LEVEL_TINTS, Lenses},
    instancing::{BatchKey, InstanceBatches, InstanceData, SortPoint},
};

/// Bind group of the per-instance parameter segment (`instances`).
const INSTANCE_PARAMS_GROUP: u32 = 2;

/// A mesh, and which of its levels of detail.
type Level = (AssetKey, u8);

/// Matches the fixed part of `InstanceIn` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    param_slot: u32,
    entity: u32,
}

/// An instance's bytes (`Plant` in `terrain/cover.wgsl` is one too).
pub(crate) const INSTANCE_SIZE: u64 = size_of::<InstanceRaw>() as u64;

impl InstanceData for InstanceRaw {
    fn set_param_slot(&mut self, slot: u32) {
        self.param_slot = slot;
    }
}

const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    0 => Float32x3, // position
    1 => Float32x3, // normal
    2 => Float32x2, // uv
    3 => Float32x4, // tangent
];

const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
    4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, // model matrix columns
    8 => Float32x4, // color
    9 => Uint32,    // param_slot
    10 => Uint32,   // entity
];

/// The vertex buffers of `mesh` pipelines.
pub(crate) const VERTEX_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 2] = [
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRIBUTES,
    }),
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<InstanceRaw>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_ATTRIBUTES,
    }),
];

/// Gets the scene's solid 3D objects (meshes that don't bend) ready to
/// draw, once a frame, for every pass that draws them.
///
/// The scene's [`MeshDraw`](super::MeshDraw)s: instanced, batched by
/// material and mesh (opaque first), uploaded, and listed as draws for
/// the passes (output `list`, linked by [`MeshRenderer`](super::MeshRenderer)
/// to its pass sub-blocks). Draws whose mesh or material has no backend yet, or
/// whose material isn't of kind `mesh`, are skipped, and so are those no
/// view sees ([`Visible`](crate::Visible)): each view (the camera, each
/// shadow cascade) gets the instances it sees.
#[derive(Ports, Default)]
pub struct MeshPrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub draws: In<MeshQuery>,
    #[input]
    pub meshes: In<Assets<MeshBackend>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    /// What's moved in the transparent pass's order.
    #[input]
    pub offsets: In<SortOffsetQuery>,
    #[input(requests = VISIBLE)]
    pub visible: In<Visible>,
    #[output(provides = MESH_DRAWS)]
    pub list: Out<DrawList>,
    /// This frame's instances (buffers reused from frame to frame).
    #[state]
    instances: Option<InstanceBatches<AssetKey, Level, InstanceRaw>>,
}

#[okami_block::block]
impl Block for MeshPrep {
    fn process(&mut self, io: &Io) {
        let mut list = io.write(self.list);
        list.clear();
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        let context = &frame.context;
        let instances = self.instances.get_or_insert_with(|| {
            InstanceBatches::new(&context.gpu().device, "static mesh instances", context.instance_params_layout.clone())
        });
        instances.clear();
        let (draws, meshes, materials) = (io.read(self.draws), io.read(self.meshes), io.read(self.materials));
        let (meshes, materials) = (meshes.view(), materials.view());
        let visible = io.read(self.visible);
        let offsets = io.read(self.offsets);
        let offsets = offsets.view();
        let wanted = frame.all_frustums();
        let lenses = Lenses::new(frame);
        let view = draws.view();
        for &entity in draws.entities() {
            let seen = visible.any(entity) & wanted;
            if seen == 0 {
                continue;
            }
            let Some((draw, transform, values)) = view.get(entity) else { continue };
            let (mesh_key, material_key) = (draw.mesh.key(), draw.material.key());
            let Some(material) = materials.get(material_key).filter(|m| m.kind == ShaderKind::Mesh) else { continue };
            let Some(mesh) = meshes.get(mesh_key).filter(|m| !m.skinned) else { continue };
            let values = values.as_ref().map_or(&[][..], |v| &v.0[..]);
            let world = transform.map_or(Mat4::IDENTITY, |w| w.matrix());
            let at = SortPoint { center: world.transform_point3(mesh.bounds.center()), towards_camera: offsets.get(entity).map_or(0.0, |(o,)| o.towards_camera) };
            let instance = InstanceRaw {
                model: world.to_cols_array_2d(),
                color: draw.color.to_array(),
                param_slot: 0, // assigned in upload
                entity: crate::draws::entity_id(entity),
            };
            // (*Mesh levels*: each in its level's colour.)
            let tint = frame.show_levels && material.pipelines.tints();
            // Once for each fade and level of detail its frustums want: nearly always one.
            visible.drawn(entity, wanted, material.pipelines.fades(), |fade, seen| {
                let instance = InstanceRaw { entity: crate::draws::faded_id(entity, fade), ..instance };
                lenses.choose(mesh, world, seen, |level, frustums| {
                    let color = if tint { LEVEL_TINTS[usize::from(level)].to_array() } else { instance.color };
                    let instance = InstanceRaw { color, ..instance };
                    let key = BatchKey {
                        blended: material.blended(),
                        shader: material.shader,
                        material: material_key,
                        look: Look::of(fade, tint),
                        mesh: (mesh_key, level),
                    };
                    instances.push(key, at, instance, frustums, |out| material.pack_instance(values, out));
                });
            });
        }
        instances.upload(frame);
        if instances.batches().is_empty() {
            return;
        }

        list.vertex_buffer(1, instances.instance_buffer());
        let mut current: Option<BatchKey<AssetKey, Level>> = None;
        for batch in instances.batches() {
            let key = batch.key;
            // Lookups can't fail: the loop above skipped what's missing,
            // and the world doesn't change during the step.
            let (material, mesh) = (&materials.get(key.material).unwrap(), meshes.get(key.mesh.0).unwrap());
            if current.is_none_or(|c| c.shader != key.shader) {
                list.bind_group(INSTANCE_PARAMS_GROUP, instances.segment(batch.segment));
            }
            if current.is_none_or(|c| (c.material, c.look) != (key.material, key.look)) {
                list.pipeline(material.pipelines.of(key.look));
                list.bind_group(1, &material.bind_group);
            }
            if current.is_none_or(|c| c.mesh.0 != key.mesh.0) {
                list.vertex_buffer(0, &mesh.vertex_buffer);
                list.index_buffer(&mesh.index_buffer);
            }
            current = Some(key);
            list.draw_indexed(mesh.levels[usize::from(key.mesh.1)].indices.clone(), batch.instances.clone());
        }
        instances.list_blended(&mut list);
    }
}
