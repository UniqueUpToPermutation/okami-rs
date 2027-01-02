//! [`SkinnedPrep`]: the skinned meshes' draws, for every pass.

use okami_asset::{AssetKey, ShaderKind};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Assets, Entity};
use glam::Mat4;
use std::collections::HashMap;

use super::SkinnedVertex;
use crate::{
    Gpu, MaterialBackend, MeshBackend, Pose, PoseQuery, SkeletonBackend, SkinnedQuery, SortOffsetQuery, VISIBLE, Visible,
    draws::{DrawList, SKINNED_DRAWS},
    frame::{FRAME, FrameInfo},
    backend::Look,
    levels::{LEVEL_TINTS, Lenses},
    instancing::{BatchKey, InstanceBatches, InstanceData, SortPoint},
};

/// Bind group of the joint matrices.
const JOINTS_GROUP: u32 = 2;
/// Bind group of the per-instance parameter segment (`instances`).
const INSTANCE_PARAMS_GROUP: u32 = 3;

/// A mesh, and which of its levels of detail.
type Level = (AssetKey, u8);

/// Matches the fixed part of `InstanceIn` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    joint_offset: u32,
    param_slot: u32,
    entity: u32,
}

impl InstanceData for InstanceRaw {
    fn set_param_slot(&mut self, slot: u32) {
        self.param_slot = slot;
    }
}

const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
    0 => Float32x3, // position
    1 => Float32x3, // normal
    2 => Float32x2, // uv
    3 => Float32x4, // tangent
    4 => Uint16x4,  // joints (vec4<u32> in WGSL)
    5 => Float32x4, // weights
];

const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
    6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4, // model matrix columns
    10 => Float32x4, // color
    11 => Uint32,    // joint_offset
    12 => Uint32,    // param_slot
    13 => Uint32,    // entity
];

/// The vertex buffers of `skinned` pipelines.
pub(crate) const VERTEX_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 2] = [
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<SkinnedVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRIBUTES,
    }),
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<InstanceRaw>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_ATTRIBUTES,
    }),
];

/// All instances' skinning matrices for one frame, in a storage buffer.
struct JointBuffer {
    layout: wgpu::BindGroupLayout,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// In matrices.
    capacity: usize,
}

impl JointBuffer {
    fn new(device: &wgpu::Device, layout: wgpu::BindGroupLayout) -> Self {
        let capacity = 256;
        let (buffer, bind_group) = Self::create(device, &layout, capacity);
        Self { layout, buffer, bind_group, capacity }
    }

    fn create(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, capacity: usize) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("skinned joint matrices"),
            size: (capacity * size_of::<Mat4>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("skinned joint matrices"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        (buffer, bind_group)
    }

    fn upload(&mut self, gpu: &Gpu, matrices: &[Mat4]) {
        if matrices.is_empty() {
            return;
        }
        if matrices.len() > self.capacity {
            // The bind group points at the old buffer, so it is rebuilt too.
            self.capacity = matrices.len().next_power_of_two();
            (self.buffer, self.bind_group) = Self::create(&gpu.device, &self.layout, self.capacity);
        }
        gpu.queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(matrices));
    }
}

/// What the block keeps from frame to frame: buffers and scratch space.
struct Buffers {
    instances: InstanceBatches<AssetKey, Level, InstanceRaw>,
    joints: JointBuffer,
    joint_matrices: Vec<Mat4>,
    model_space: Vec<Mat4>,
    /// Where the matrices of a skeleton in an entity's pose begin: meshes worn
    /// together share them.
    offsets: HashMap<(Option<Entity>, AssetKey), u32>,
}

/// Gets the scene's bending 3D objects (meshes with a skeleton, posed by
/// the game: tentacles, characters) ready to draw, once a frame, for every
/// pass that draws them.
///
/// The scene's [`SkinnedDraw`](super::SkinnedDraw)s in their
/// [`Pose`](crate::Pose)s (their own, or the nearest above them): the skinning
/// matrices computed here (one per joint; once for the meshes sharing a pose
/// and a skeleton) and uploaded together, then instanced and batched like
/// [`MeshPrep`](crate::MeshPrep). Output `list` (tag [`SKINNED_DRAWS`]).
/// Draws missing a backend, or whose material isn't of kind `skinned`, are
/// skipped, and so are those no view sees ([`Visible`](crate::Visible):
/// they aren't skinned either); each view gets the instances it sees.
#[derive(Ports, Default)]
pub struct SkinnedPrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub draws: In<SkinnedQuery>,
    #[input]
    pub poses: In<PoseQuery>,
    #[input]
    pub meshes: In<Assets<MeshBackend>>,
    #[input]
    pub skeletons: In<Assets<SkeletonBackend>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    /// What's moved in the transparent pass's order.
    #[input]
    pub offsets: In<SortOffsetQuery>,
    #[input(requests = VISIBLE)]
    pub visible: In<Visible>,
    #[output(provides = SKINNED_DRAWS)]
    pub list: Out<DrawList>,
    #[state]
    buffers: Option<Buffers>,
}

#[okami_block::block]
impl Block for SkinnedPrep {
    fn process(&mut self, io: &Io) {
        let mut list = io.write(self.list);
        list.clear();
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        let context = &frame.context;
        let b = self.buffers.get_or_insert_with(|| {
            let device = &context.gpu().device;
            Buffers {
                instances: InstanceBatches::new(device, "skinned mesh instances", context.instance_params_layout.clone()),
                joints: JointBuffer::new(device, context.joints_layout.clone()),
                joint_matrices: Vec::new(),
                model_space: Vec::new(),
                offsets: HashMap::new(),
            }
        });
        b.instances.clear();
        b.joint_matrices.clear();
        b.offsets.clear();

        let (draws, meshes, skeletons, materials) =
            (io.read(self.draws), io.read(self.meshes), io.read(self.skeletons), io.read(self.materials));
        let (meshes, skeletons, materials) = (meshes.view(), skeletons.view(), materials.view());
        let visible = io.read(self.visible);
        let offsets = io.read(self.offsets);
        let offsets = offsets.view();
        let wanted = frame.all_frustums();
        let lenses = Lenses::new(frame);
        let poses = io.read(self.poses);
        let poses = poses.view();
        let view = draws.view();
        for &entity in draws.entities() {
            let seen = visible.any(entity) & wanted;
            if seen == 0 {
                continue;
            }
            let Some((draw, transform, values)) = view.get(entity) else { continue };
            let (mesh_key, material_key) = (draw.mesh.key(), draw.material.key());
            let Some(material) = materials.get(material_key).filter(|m| m.kind == ShaderKind::Skinned) else {
                continue;
            };
            let Some(skeleton) = skeletons.get(draw.skeleton.key()) else { continue };
            let Some(mesh) = meshes.get(mesh_key).filter(|m| m.skinned) else { continue };

            let posed = view.world().and_then(|w| w.marked_by::<Pose>(entity));
            let joint_offset = *b.offsets.entry((posed, draw.skeleton.key())).or_insert_with(|| {
                let offset = b.joint_matrices.len() as u32;
                let pose = posed.and_then(|e| poses.get(e));
                let pose = pose.as_ref().map_or(&[][..], |(p,)| p.joints());
                skeleton.skeleton.skinning_matrices(pose, &mut b.model_space, &mut b.joint_matrices);
                offset
            });
            let values = values.as_ref().map_or(&[][..], |v| &v.0[..]);
            let world = transform.map_or(Mat4::IDENTITY, |w| w.matrix());
            // (Its rest pose's middle, as its culling box.)
            let at = SortPoint { center: world.transform_point3(mesh.bounds.center()), towards_camera: offsets.get(entity).map_or(0.0, |(o,)| o.towards_camera) };
            let instance = InstanceRaw {
                model: world.to_cols_array_2d(),
                color: draw.color.to_array(),
                joint_offset,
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
                    b.instances.push(key, at, instance, frustums, |out| material.pack_instance(values, out));
                });
            });
        }
        b.instances.upload(frame);
        b.joints.upload(context.gpu(), &b.joint_matrices);
        if b.instances.batches().is_empty() {
            return;
        }

        list.bind_group(JOINTS_GROUP, &b.joints.bind_group);
        list.vertex_buffer(1, b.instances.instance_buffer());
        let mut current: Option<BatchKey<AssetKey, Level>> = None;
        for batch in b.instances.batches() {
            let key = batch.key;
            // Lookups can't fail: the loop above skipped what's missing.
            let (material, mesh) = (materials.get(key.material).unwrap(), meshes.get(key.mesh.0).unwrap());
            if current.is_none_or(|c| c.shader != key.shader) {
                list.bind_group(INSTANCE_PARAMS_GROUP, b.instances.segment(batch.segment));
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
        b.instances.list_blended(&mut list);
    }
}
