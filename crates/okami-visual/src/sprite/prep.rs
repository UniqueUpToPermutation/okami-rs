//! [`SpritePrep`]: the sprites' draws, for every pass.

use okami_asset::{AssetKey, ShaderKind};
use glam::Mat4;
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Assets, Query};

use super::SpriteDraw;
use crate::{
    MaterialBackend, SortOffsetQuery, SpriteQuery, VisibleRange,
    backend::Look,
    draws::{DrawList, SPRITE_DRAWS},
    frame::{FRAME, FrameInfo},
    levels::CARD_TINT,
    visibility::{VISIBLE, Visible},
    instancing::{BatchKey, InstanceBatches, InstanceData, SortPoint},
};

/// Bind group of the per-instance parameter segment (`instances`).
const INSTANCE_PARAMS_GROUP: u32 = 2;

/// Matches `SpriteIn` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SpriteRaw {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    uv_rect: [f32; 4],
    size_anchor: [f32; 4],
    spin: f32,
    billboard: u32,
    param_slot: u32,
    entity: u32,
}

impl InstanceData for SpriteRaw {
    fn set_param_slot(&mut self, slot: u32) {
        self.param_slot = slot;
    }
}

impl SpriteRaw {
    fn new(d: &SpriteDraw, model: Mat4, entity: u32) -> Self {
        Self {
            model: model.to_cols_array_2d(),
            color: d.color.to_array(),
            uv_rect: d.uv_rect,
            size_anchor: [d.size.x, d.size.y, d.anchor.x, d.anchor.y],
            spin: d.spin,
            billboard: d.billboard.index() | d.views.count() << 8 | u32::from(d.top) << 16,
            param_slot: 0, // assigned in upload
            entity,
        }
    }
}

/// One sprite's instance, in bytes (particles write theirs on the GPU).
pub(crate) const INSTANCE_SIZE: u64 = size_of::<SpriteRaw>() as u64;

const SPRITE_ATTRIBUTES: [wgpu::VertexAttribute; 11] = wgpu::vertex_attr_array![
    0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, // model matrix columns
    4 => Float32x4, // color
    5 => Float32x4, // uv_rect
    6 => Float32x4, // size_anchor
    7 => Float32,   // spin
    8 => Uint32,    // billboard
    9 => Uint32,    // param_slot
    10 => Uint32,   // entity
];

/// The vertex buffers of `sprite` pipelines: per instance only (the quad's
/// corners come from the vertex index).
pub(crate) const VERTEX_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 1] =
    [Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<SpriteRaw>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &SPRITE_ATTRIBUTES,
    })];

/// Gets the scene's flat images placed in the world (sprites, and
/// billboards that face the camera) ready to draw, once a frame, for every
/// pass that draws them.
///
/// The scene's [`SpriteDraw`]s: one instanced quad each, batched by
/// material, the blended ones back to front too, for each camera. Output `list` (tag [`SPRITE_DRAWS`]). Sprites
/// whose material has no backend yet, or isn't of kind `sprite`, are
/// skipped.
#[derive(Ports, Default)]
pub struct SpritePrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = VISIBLE)]
    pub visible: In<Visible>,
    #[input]
    pub draws: In<SpriteQuery>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    /// What's moved in the transparent pass's order.
    #[input]
    pub offsets: In<SortOffsetQuery>,
    #[input]
    pub ranges: In<Query<(VisibleRange,)>>,
    #[output(provides = SPRITE_DRAWS)]
    pub list: Out<DrawList>,
    #[state]
    instances: Option<InstanceBatches<AssetKey, (), SpriteRaw>>,
}

#[okami_block::block]
impl Block for SpritePrep {
    fn process(&mut self, io: &Io) {
        let mut list = io.write(self.list);
        list.clear();
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        let context = &frame.context;
        let instances = self.instances.get_or_insert_with(|| {
            InstanceBatches::new(&context.gpu().device, "sprite instances", context.instance_params_layout.clone())
        });
        instances.clear();
        let (draws, materials) = (io.read(self.draws), io.read(self.materials));
        let materials = materials.view();
        let visible = io.read(self.visible);
        let offsets = io.read(self.offsets);
        let offsets = offsets.view();
        let ranges = io.read(self.ranges);
        let ranges = ranges.view();
        let view = draws.view();
        for &entity in draws.entities() {
            // Sprites are drawn by the cameras' passes only.
            let seen = visible.any(entity) & frame.camera_frustums();
            if seen == 0 {
                continue;
            }
            let Some((draw, transform, values)) = view.get(entity) else { continue };
            let material_key = draw.material.key();
            let Some(material) = materials.get(material_key).filter(|m| m.kind == ShaderKind::Sprite) else {
                continue;
            };
            let values = values.as_ref().map_or(&[][..], |v| &v.0[..]);
            let world = transform.map_or(Mat4::IDENTITY, |w| w.matrix());
            let at = SortPoint { center: draw.world_bounds(world).center(), towards_camera: offsets.get(entity).map_or(0.0, |(o,)| o.towards_camera) };
            // (*Mesh levels*: a card in place of something nearer, in its own colour.)
            let card = || ranges.get(entity).is_some_and(|(range,)| range.from > 0.0);
            let tint = (frame.show_levels && material.pipelines.tints() && card()).then_some(CARD_TINT);
            visible.drawn(entity, seen, material.pipelines.fades(), |fade, seen| {
                let key = BatchKey { blended: material.blended(), shader: material.shader, material: material_key, look: Look::of(fade, tint.is_some()), mesh: () };
                let mut instance = SpriteRaw::new(&draw, world, crate::draws::faded_id(entity, fade));
                if let Some(tint) = tint {
                    instance.color = tint.to_array();
                }
                instances.push(key, at, instance, seen, |out| material.pack_instance(values, out));
            });
        }
        instances.upload(frame);
        if instances.batches().is_empty() {
            return;
        }

        list.vertex_buffer(0, instances.instance_buffer());
        let mut current: Option<BatchKey<AssetKey, ()>> = None;
        for batch in instances.batches() {
            let key = batch.key;
            let material = materials.get(key.material).unwrap(); // the loop above skipped what's missing
            if current.is_none_or(|c| c.shader != key.shader) {
                list.bind_group(INSTANCE_PARAMS_GROUP, instances.segment(batch.segment));
            }
            if current.is_none_or(|c| (c.material, c.look) != (key.material, key.look)) {
                list.pipeline(material.pipelines.of(key.look));
                list.bind_group(1, &material.bind_group);
            }
            current = Some(key);
            list.draw(0..6, batch.instances.clone()); // one quad per sprite
        }
        instances.list_blended(&mut list);
    }
}
