//! [`DebugPrep`]: this frame's debug drawing on the GPU, listed for the
//! colour pass.

use okami_block::{Block, In, Io, Out, Ports};

use super::{
    DEBUG_FRAME, DebugDraw, DebugLayer, DebugText, LineRaw, PointRaw, Scope, TextPlace, VertexRaw,
    font::{ASCENT, DESCENT, DebugFont},
};
use crate::{
    RenderContext,
    draws::{DEBUG_DRAWS, DrawList, FixedPipeline},
    instancing::ViewRanges,
    frame::{FRAME, FrameInfo},
    shader::{GLOBALS_WGSL, capture_errors},
    text::{FontLayout, PlacedGlyph, TextAlign},
    uploader::font_bind_group,
};

const SHADER: &str = include_str!("debug.wgsl");
const TEXT_SHADER: &str = include_str!("text.wgsl");

/// The whole shader, as wgpu gets it.
fn source() -> String {
    format!("{GLOBALS_WGSL}\n{SHADER}\n{TEXT_SHADER}")
}

/// How far above its point a label is (pixels), clear of a dot there.
const LABEL_GAP: f32 = 6.0;

/// A letter of debug text, for `text.wgsl`'s `GlyphIn`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct GlyphRaw {
    position: [f32; 3],
    kind: u32,
    right: [f32; 3],
    _pad: f32,
    up: [f32; 3],
    _pad2: f32,
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
}

const GLYPH_ATTRIBUTES: [wgpu::VertexAttribute; 7] = [
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 }, // position
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 12, shader_location: 1 },   // kind
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 16, shader_location: 2 }, // right
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 32, shader_location: 3 }, // up
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 48, shader_location: 4 }, // rect
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 64, shader_location: 5 }, // uv
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 80, shader_location: 6 }, // color
];

/// `text`'s letters, added to `out`. `placed` is room to lay it out in.
fn glyphs(text: &DebugText, font: &FontLayout, line_height: f32, placed: &mut Vec<PlacedGlyph>, out: &mut Vec<GlyphRaw>) {
    let none = [0.0; 3];
    // (kind, position, right, up, size, moved by)
    let (kind, position, right, up, size, by) = match text.place {
        TextPlace::Label { at, size } => {
            let lower_lines = text.text.matches('\n').count() as f32 * line_height;
            (0, at.to_array(), none, none, size, (lower_lines + DESCENT) * size + LABEL_GAP)
        }
        TextPlace::World { transform, size } => {
            let axis = |v: glam::Vec4| v.truncate().to_array();
            (1, axis(transform.w_axis), axis(transform.x_axis), axis(transform.y_axis), size, 0.0)
        }
        TextPlace::Screen { at, size } => (2, [at.x, at.y, 0.0], none, none, size, -ASCENT * size),
    };
    let align = if kind == 0 { TextAlign::Center } else { TextAlign::Left };
    font.layout(&text.text, align, placed);
    out.extend(placed.iter().map(|glyph| {
        let [x0, y0, x1, y1] = glyph.rect.map(|v| v * size);
        let rect = [x0, y0 + by, x1, y1 + by];
        GlyphRaw { position, kind, right, _pad: 0.0, up, _pad2: 0.0, rect, uv: glyph.uv, color: text.color.to_array() }
    }));
}

const TRIANGLE_ATTRIBUTES: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
const LINE_ATTRIBUTES: [wgpu::VertexAttribute; 4] = [
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 }, // a
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 12, shader_location: 1 },   // width
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 16, shader_location: 2 }, // b
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 32, shader_location: 3 }, // color
];
const POINT_ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x4];

/// The debug drawing this frame shows ([`AwaitDebugDraw`](super::AwaitDebugDraw)'s):
/// its points, lines, triangles and text uploaded, listed for its colour pass sub-block (outputs `list`,
/// depth-tested, and `on_top`, linked by [`DebugRenderer`](super::DebugRenderer));
/// [`HdrPasses`](crate::HdrPasses) draws the first after what's in its layer, the second over everything.
/// In each, triangles, then lines, then points, then text; last of all, the text on the screen. Blended by
/// their alpha, writing no depth. Shaders of the renderer's own, not
/// materials; not in the ID pass (nothing to pick).
#[derive(Ports, Default)]
pub struct DebugPrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = DEBUG_FRAME)]
    pub draw: In<DebugDraw>,
    /// The renderer's own: the bounds tree, when shown.
    #[input(requests = crate::BOUNDS_DRAW)]
    pub bounds: In<DebugDraw>,
    #[output(provides = DEBUG_DRAWS)]
    pub list: Out<DrawList>,
    #[output]
    pub on_top: Out<DrawList>,
    /// Made with the first frame that draws something (for its target's formats).
    #[state]
    pipelines: Option<Pipelines>,
    /// Points, lines, triangle vertices, letters: every layer, each buffer grown as
    /// needed (and kept).
    #[state]
    buffers: [Option<(wgpu::Buffer, u64)>; 4],
}

/// A shape's pipelines: depth-tested, on top.
struct Pipelines {
    formats: (wgpu::TextureFormat, wgpu::TextureFormat),
    shader: PipelineShader,
    points: [FixedPipeline; 2],
    lines: [FixedPipeline; 2],
    triangles: [FixedPipeline; 2],
    texts: [FixedPipeline; 2],
    /// Debug text's font: to lay it out, and its atlas (group 1).
    font: FontLayout,
    line_height: f32,
    atlas: wgpu::BindGroup,
}

#[okami_block::block]
impl Block for DebugPrep {
    fn process(&mut self, io: &Io) {
        let mut lists = [io.write(self.list), io.write(self.on_top)];
        lists.iter_mut().for_each(|list| list.clear());
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        let (draw, bounds) = (io.read(self.draw), io.read(self.bounds));
        if draw.is_empty() && bounds.is_empty() {
            return;
        }
        let context = &frame.context;
        let formats = (context.color_format, context.depth_format);
        if self.pipelines.as_ref().is_none_or(|p| p.formats != formats) {
            match Pipelines::new(context) {
                Ok(pipelines) => self.pipelines = Some(pipelines),
                Err(e) => {
                    log::error!("render: debug drawing: {e}");
                    return;
                }
            }
        }
        let pipelines = self.pipelines.as_mut().expect("made above");
        // Those for images with one sample a pixel, with several: made when
        // a view first has such a one.
        let several = |view: &crate::frame::FrameView| view.antialiasing.samples() > 1;
        for (wanted, samples) in
            [(frame.views.iter().any(|v| !several(v) || v.display), 1), (frame.views.iter().any(several), crate::MSAA_SAMPLES)]
        {
            if let Err(e) = if wanted { pipelines.make(context, samples) } else { Ok(()) } {
                log::error!("render: debug drawing: {e}");
                return;
            }
        }
        let pipelines = &*pipelines;

        // Depth-tested, then on top: the sim's and the renderer's each,
        // each scene's (drawn by its views, and those of the whole world).
        let layers: Vec<(&Scope, &DebugLayer, usize)> = [false, true]
            .into_iter()
            .flat_map(|top| draw.scoped(top).chain(bounds.scoped(top)).map(move |(scope, layer)| (scope, layer, usize::from(top))))
            .collect();
        // The letters: each layer's, then each scene's on the screen; with
        // the scene each run of them is, and its pipeline.
        let (mut letters, mut runs, mut placed) = (Vec::new(), Vec::new(), Vec::new());
        let on_screen = draw.on_screen().chain(bounds.on_screen()).map(|(scene, screen)| (scene, &*screen.texts, 1));
        for (scene, texts, on_top) in layers.iter().map(|&(scene, l, on_top)| (scene, &*l.texts, on_top)).chain(on_screen) {
            let start = letters.len() as u32;
            for text in texts {
                glyphs(text, &pipelines.font, pipelines.line_height, &mut placed, &mut letters);
            }
            runs.push((scene, start..letters.len() as u32, on_top));
        }
        let gpu = context.gpu();
        let mut upload = |slot: usize, bytes: Vec<u8>| -> Option<wgpu::Buffer> {
            if bytes.is_empty() {
                return None;
            }
            let size = bytes.len() as u64;
            let buffer = &mut self.buffers[slot];
            if buffer.as_ref().is_none_or(|(_, capacity)| *capacity < size) {
                let capacity = size.next_power_of_two();
                let made = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("okami debug drawing"),
                    size: capacity,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                *buffer = Some((made, capacity));
            }
            let (buffer, _) = buffer.as_ref().expect("made above");
            gpu.queue.write_buffer(buffer, 0, &bytes);
            Some(buffer.clone())
        };
        let points = upload(0, layers.iter().flat_map(|(_, l, _)| bytemuck::cast_slice::<PointRaw, u8>(&l.points).to_vec()).collect());
        let lines = upload(1, layers.iter().flat_map(|(_, l, _)| bytemuck::cast_slice::<LineRaw, u8>(&l.lines).to_vec()).collect());
        let vertices =
            upload(2, layers.iter().flat_map(|(_, l, _)| bytemuck::cast_slice::<VertexRaw, u8>(&l.vertices).to_vec()).collect());
        let letters = upload(3, bytemuck::cast_slice(&letters).to_vec());

        // A layer's instances `range` in the views that draw it: those
        // showing its scene, or the whole world, through its layer's camera.
        let in_views = |scope: &Scope, range: std::ops::Range<u32>| -> ViewRanges {
            let mut ranges = ViewRanges::default();
            let drawn_by = |view: &&crate::frame::FrameView| {
                view.scene.is_none_or(|s| s == scope.scene) && scope.target.as_ref().is_none_or(|target| *target == view.target)
            };
            for view in frame.views.iter().filter(drawn_by) {
                // (One nothing is in: nothing to draw it over.)
                if let Some(frustum) = view.layers.get(frame.layers.index(&scope.layer).unwrap_or(0)).copied().flatten() {
                    ranges.set(frustum, range.clone());
                }
            }
            ranges
        };
        // Each layer's range in each buffer.
        let mut starts = [0u32; 3];
        let text = |list: &mut DrawList, (scope, range, on_top): &(&Scope, std::ops::Range<u32>, usize)| {
            if let Some(buffer) = letters.as_ref().filter(|_| !range.is_empty()) {
                list.fixed_pipeline(&pipelines.texts[*on_top]);
                list.bind_group(1, &pipelines.atlas);
                list.vertex_buffer(0, buffer);
                list.draw(0..6, in_views(scope, range.clone()));
            }
        };
        for (i, &(scene, layer, on_top)) in layers.iter().enumerate() {
            let list = &mut lists[on_top];
            let (p, l, v) = (layer.points.len() as u32, layer.lines.len() as u32, layer.vertices.len() as u32);
            if let Some(buffer) = vertices.as_ref().filter(|_| v > 0) {
                list.fixed_pipeline(&pipelines.triangles[on_top]);
                list.vertex_buffer(0, buffer);
                list.draw(starts[2]..starts[2] + v, in_views(scene, 0..1));
            }
            if let Some(buffer) = lines.as_ref().filter(|_| l > 0) {
                list.fixed_pipeline(&pipelines.lines[on_top]);
                list.vertex_buffer(0, buffer);
                list.draw(0..6, in_views(scene, starts[1]..starts[1] + l));
            }
            if let Some(buffer) = points.as_ref().filter(|_| p > 0) {
                list.fixed_pipeline(&pipelines.points[on_top]);
                list.vertex_buffer(0, buffer);
                list.draw(0..6, in_views(scene, starts[0]..starts[0] + p));
            }
            text(list, &runs[i]);
            starts = [starts[0] + p, starts[1] + l, starts[2] + v];
        }
        runs[layers.len()..].iter().for_each(|run| text(&mut lists[1], run));
    }
}

/// What every shape's pipelines are made from.
struct PipelineShader {
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    text_layout: wgpu::PipelineLayout,
}

const LABEL: &str = "okami debug drawing";

impl Pipelines {
    fn new(context: &RenderContext) -> Result<Self, crate::RenderError> {
        let device = &context.gpu().device;
        let label = LABEL;
        let source = source();
        let module = capture_errors(device, label, || {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.as_str().into()),
            })
        })?;
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&context.globals_layout)],
            immediate_size: 0,
        });
        let text_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("okami debug text"),
            bind_group_layouts: &[Some(&context.globals_layout), Some(&context.font_layout)],
            immediate_size: 0,
        });
        let font = DebugFont::load().ok_or_else(|| crate::RenderError::ShaderCompile { label: label.into(), message: "its font is damaged".into() })?;
        let atlas = font_bind_group(context, (font.width, font.height), wgpu::TextureFormat::R8Unorm, font.pixels, font.px_range);
        Ok(Self {
            formats: (context.color_format, context.depth_format),
            shader: PipelineShader { module, layout, text_layout },
            points: Default::default(),
            lines: Default::default(),
            triangles: Default::default(),
            texts: Default::default(),
            line_height: font.line_height,
            font: font.layout(),
            atlas,
        })
    }

    /// Those drawing into an image with `samples` samples a pixel, unless
    /// they're there.
    fn make(&mut self, context: &RenderContext, samples: u32) -> Result<(), crate::RenderError> {
        if self.points[0].get(samples).is_some() {
            return Ok(());
        }
        let device = &context.gpu().device;
        let label = LABEL;
        let PipelineShader { module, layout, text_layout } = &self.shader;
        let make = |entry: &str, buffer: wgpu::VertexBufferLayout<'_>, on_top: bool| {
            capture_errors(device, label, || {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(if entry == "text_vs" { text_layout } else { layout }),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        buffers: &[Some(buffer.clone())],
                    },
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    // Hidden by what's in front (unless on top); writes no
                    // depth: blended, and nothing should hide behind it.
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: context.depth_format,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(if on_top {
                            wgpu::CompareFunction::Always
                        } else {
                            wgpu::CompareFunction::LessEqual
                        }),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some(if entry == "text_vs" { "text_fs" } else { "debug_fs" }),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: context.color_format,
                            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            })
        };
        let instanced = |stride: usize, attributes: &'static [wgpu::VertexAttribute]| wgpu::VertexBufferLayout {
            array_stride: stride as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes,
        };
        let triangles = wgpu::VertexBufferLayout {
            array_stride: size_of::<VertexRaw>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &TRIANGLE_ATTRIBUTES,
        };
        let shapes = [
            ("point_vs", instanced(size_of::<PointRaw>(), &POINT_ATTRIBUTES), &mut self.points),
            ("line_vs", instanced(size_of::<LineRaw>(), &LINE_ATTRIBUTES), &mut self.lines),
            ("triangle_vs", triangles, &mut self.triangles),
            ("text_vs", instanced(size_of::<GlyphRaw>(), &GLYPH_ATTRIBUTES), &mut self.texts),
        ];
        for (entry, buffer, pipelines) in shapes {
            for (pipeline, on_top) in pipelines.iter_mut().zip([false, true]) {
                *pipeline.get_mut(samples) = Some(make(entry, buffer.clone(), on_top)?);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use wgpu::naga;

    use super::*;

    /// The shader parses and validates, and its inputs match the attribute
    /// layouts above (location, format, offset inside the stride).
    #[test]
    fn shader_validates() {
        let source = source();
        let module = naga::front::wgsl::parse_str(&source).map_err(|e| e.emit_to_string(&source)).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .map_err(|e| e.emit_to_string(&source))
            .unwrap();
        for (entry, attributes, stride) in [
            ("point_vs", &POINT_ATTRIBUTES[..], size_of::<PointRaw>()),
            ("line_vs", &LINE_ATTRIBUTES[..], size_of::<LineRaw>()),
            ("triangle_vs", &TRIANGLE_ATTRIBUTES[..], size_of::<VertexRaw>()),
            ("text_vs", &GLYPH_ATTRIBUTES[..], size_of::<GlyphRaw>()),
        ] {
            assert!(module.entry_points.iter().any(|e| e.name == entry), "{entry}");
            for a in attributes {
                assert!(a.offset as usize + a.format.size() as usize <= stride, "{entry} @{}", a.shader_location);
            }
        }
    }

    /// A label is above its point and centred on it, every line of it; text
    /// on the screen is below and right of its place.
    #[test]
    fn text_is_where_it_says() {
        let font = DebugFont::load().unwrap();
        let quads = |place: TextPlace, text: &str| {
            let (mut placed, mut out) = (Vec::new(), Vec::new());
            glyphs(&DebugText { text: text.into(), place, color: glam::Vec4::ONE }, &font.layout(), font.line_height, &mut placed, &mut out);
            out
        };
        // (A quad reaches the distance range past its letter.)
        let margin = 16.0 * 5.0 / 24.0 + 0.5;
        let label = quads(TextPlace::Label { at: glam::Vec3::X, size: 16.0 }, "gap\ngap");
        assert_eq!(label.len(), 6);
        assert!(label.iter().all(|g| g.position == [1.0, 0.0, 0.0] && g.rect[1] > LABEL_GAP - margin), "{label:?}");
        let (left, right) = (label[0].rect[0], label[2].rect[2]);
        assert!((left + right).abs() < 2.0, "centred: {left} to {right}");
        let screen = quads(TextPlace::Screen { at: glam::Vec2::new(8.0, 4.0), size: 16.0 }, "Ép");
        assert!(screen.iter().all(|g| g.rect[0] > -margin && g.rect[3] < margin), "{screen:?}");
    }
}
