//! [`TextPrep`]: the texts' draws, for every pass.

use okami_asset::{AssetKey, ShaderKind};
use glam::{Mat4, Vec2};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::Assets;

use super::font::PlacedGlyph;
use crate::{
    FontBackend, MaterialBackend, SortOffsetQuery, TextQuery,
    backend::Look,
    draws::{DrawList, TEXT_DRAWS},
    frame::{FRAME, FrameInfo},
    visibility::{VISIBLE, Visible},
    instancing::{BatchKey, InstanceBatches, InstanceData, SortPoint},
};

/// Bind group of the font (atlas, sampler, info).
const FONT_GROUP: u32 = 2;
/// Bind group of the per-instance parameter segment (`instances`).
const INSTANCE_PARAMS_GROUP: u32 = 3;

/// Matches `GlyphIn` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GlyphRaw {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    rect: [f32; 4],
    uv: [f32; 4],
    index: u32,
    param_slot: u32,
    entity: u32,
}

impl InstanceData for GlyphRaw {
    fn set_param_slot(&mut self, slot: u32) {
        self.param_slot = slot;
    }
}

const GLYPH_ATTRIBUTES: [wgpu::VertexAttribute; 10] = wgpu::vertex_attr_array![
    0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, // model matrix columns
    4 => Float32x4, // color
    5 => Float32x4, // rect
    6 => Float32x4, // uv_rect
    7 => Uint32,    // index
    8 => Uint32,    // param_slot
    9 => Uint32,    // entity
];

/// The vertex buffers of `text` pipelines: one instance per glyph.
pub(crate) const VERTEX_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 1] =
    [Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<GlyphRaw>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &GLYPH_ATTRIBUTES,
    })];

struct Buffers {
    instances: InstanceBatches<AssetKey, AssetKey, GlyphRaw>,
    glyphs: Vec<PlacedGlyph>,
}

/// Gets the scene's text (crisp at any size: MSDF fonts) ready to draw,
/// once a frame, for every pass that draws it.
///
/// The scene's texts ([`TextDraw`](super::TextDraw) plus
/// [`TextString`](crate::TextString)): laid out fresh each frame, one
/// instanced quad per glyph, batched by material and font. Output `list`
/// (tag [`TEXT_DRAWS`]). Texts whose font or material has no backend yet,
/// or whose material isn't of kind `text`, are skipped.
#[derive(Ports, Default)]
pub struct TextPrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = VISIBLE)]
    pub visible: In<Visible>,
    #[input]
    pub draws: In<TextQuery>,
    #[input]
    pub fonts: In<Assets<FontBackend>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    /// What's moved in the transparent pass's order.
    #[input]
    pub offsets: In<SortOffsetQuery>,
    #[output(provides = TEXT_DRAWS)]
    pub list: Out<DrawList>,
    #[state]
    buffers: Option<Buffers>,
}

#[okami_block::block]
impl Block for TextPrep {
    fn process(&mut self, io: &Io) {
        let mut list = io.write(self.list);
        list.clear();
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        let context = &frame.context;
        let b = self.buffers.get_or_insert_with(|| Buffers {
            instances: InstanceBatches::new(&context.gpu().device, "glyph instances", context.instance_params_layout.clone()),
            glyphs: Vec::new(),
        });
        b.instances.clear();
        let (draws, fonts, materials) = (io.read(self.draws), io.read(self.fonts), io.read(self.materials));
        let (fonts, materials) = (fonts.view(), materials.view());
        let visible = io.read(self.visible);
        let offsets = io.read(self.offsets);
        let offsets = offsets.view();
        let view = draws.view();
        for &entity in draws.entities() {
            // Text is drawn by the cameras' passes only.
            let seen = visible.any(entity) & frame.camera_frustums();
            if seen == 0 {
                continue;
            }
            let Some((draw, string, transform, values)) = view.get(entity) else { continue };
            let (font_key, material_key) = (draw.font.key(), draw.material.key());
            let Some(material) = materials.get(material_key).filter(|m| m.kind == ShaderKind::Text) else {
                continue;
            };
            let Some(font) = fonts.get(font_key) else { continue };
            let values = values.as_ref().map_or(&[][..], |v| &v.0[..]);
            let world = transform.map_or(Mat4::IDENTITY, |w| w.matrix());
            let model = world.to_cols_array_2d();

            // The string is laid out fresh each frame (cheap for short text).
            font.layout.layout(string.as_str(), draw.align, &mut b.glyphs);
            // All its glyphs as one thing: the middle of the box around them.
            let (mut low, mut high) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
            for glyph in &b.glyphs {
                let [x0, y0, x1, y1] = glyph.rect;
                (low, high) = (low.min(Vec2::new(x0, y0)), high.max(Vec2::new(x1, y1)));
            }
            let middle = ((low + high) * 0.5 * draw.size).extend(0.0);
            let at = SortPoint { center: world.transform_point3(middle), towards_camera: offsets.get(entity).map_or(0.0, |(o,)| o.towards_camera) };
            visible.drawn(entity, seen, material.pipelines.fades(), |fade, seen| for glyph in &b.glyphs {
                let key = BatchKey { blended: material.blended(), shader: material.shader, material: material_key, look: Look::of(fade, false), mesh: font_key };
                let instance = GlyphRaw {
                    model,
                    color: draw.color.to_array(),
                    rect: glyph.rect.map(|v| v * draw.size),
                    uv: glyph.uv,
                    index: glyph.index,
                    param_slot: 0, // assigned in upload
                    entity: crate::draws::faded_id(entity, fade),
                };
                // Every glyph of this draw gets the same Instance values.
                b.instances.push(key, at, instance, seen, |out| material.pack_instance(values, out));
            });
        }
        b.instances.upload(frame);
        if b.instances.batches().is_empty() {
            return;
        }

        list.vertex_buffer(0, b.instances.instance_buffer());
        let mut current: Option<BatchKey<AssetKey, AssetKey>> = None;
        for batch in b.instances.batches() {
            let key = batch.key;
            // Lookups can't fail: the loop above skipped what's missing.
            let (material, font) = (materials.get(key.material).unwrap(), fonts.get(key.mesh).unwrap());
            if current.is_none_or(|c| c.shader != key.shader) {
                list.bind_group(INSTANCE_PARAMS_GROUP, b.instances.segment(batch.segment));
            }
            if current.is_none_or(|c| (c.material, c.look) != (key.material, key.look)) {
                list.pipeline(material.pipelines.of(key.look));
                list.bind_group(1, &material.bind_group);
            }
            if current.is_none_or(|c| c.mesh != key.mesh) {
                list.bind_group(FONT_GROUP, &font.bind_group);
            }
            current = Some(key);
            list.draw(0..6, batch.instances.clone()); // one quad per glyph
        }
        b.instances.list_blended(&mut list);
    }
}
