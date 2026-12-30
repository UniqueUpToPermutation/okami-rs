//! [`DebugPrep`]: this frame's debug drawing on the GPU, listed for the
//! colour pass.

use okami_block::{Block, In, Io, Out, Ports};

use super::{DEBUG_FRAME, DebugDraw, DebugLayer, LineRaw, PointRaw, Scope, VertexRaw};
use crate::{
    RenderContext,
    draws::{DEBUG_DRAWS, DrawList},
    instancing::ViewRanges,
    frame::{FRAME, FrameInfo},
    shader::{GLOBALS_WGSL, capture_errors},
};

const SHADER: &str = include_str!("debug.wgsl");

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
/// its points, lines and triangles uploaded, listed for its colour pass sub-block (outputs `list`,
/// depth-tested, and `on_top`, linked by [`DebugRenderer`](super::DebugRenderer));
/// [`HdrPasses`](crate::HdrPasses) draws the first after what's in its layer, the second over everything. In each, triangles, then lines, then points. Blended by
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
    /// Made with the first frame (for its target's formats).
    #[state]
    pipelines: Option<Pipelines>,
    /// Points, lines, triangle vertices: both layers, each buffer grown as
    /// needed (and kept).
    #[state]
    buffers: [Option<(wgpu::Buffer, u64)>; 3],
}

/// A shape's pipelines: depth-tested, on top.
struct Pipelines {
    formats: (wgpu::TextureFormat, wgpu::TextureFormat),
    points: [wgpu::RenderPipeline; 2],
    lines: [wgpu::RenderPipeline; 2],
    triangles: [wgpu::RenderPipeline; 2],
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
        let pipelines = self.pipelines.as_ref().expect("made above");

        // Depth-tested, then on top: the sim's and the renderer's each,
        // each scene's (drawn by its views, and those of the whole world).
        let layers: Vec<(&Scope, &DebugLayer, usize)> = [false, true]
            .into_iter()
            .flat_map(|top| draw.scoped(top).chain(bounds.scoped(top)).map(move |(scope, layer)| (scope, layer, usize::from(top))))
            .collect();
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

        // A layer's instances `range` in the views that draw it: those
        // showing its scene, or the whole world, through its layer's camera.
        let in_views = |scope: &Scope, range: std::ops::Range<u32>| -> ViewRanges {
            let mut ranges = ViewRanges::default();
            for view in frame.views.iter().filter(|view| view.scene.is_none_or(|s| s == scope.scene)) {
                // (One nothing is in: nothing to draw it over.)
                if let Some(frustum) = view.layers.get(frame.layers.index(&scope.layer).unwrap_or(0)).copied().flatten() {
                    ranges.set(frustum, range.clone());
                }
            }
            ranges
        };
        // Each layer's range in each buffer.
        let mut starts = [0u32; 3];
        for &(scene, layer, on_top) in &layers {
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
            starts = [starts[0] + p, starts[1] + l, starts[2] + v];
        }
    }
}

impl Pipelines {
    fn new(context: &RenderContext) -> Result<Self, crate::RenderError> {
        let device = &context.gpu().device;
        let label = "okami debug drawing";
        let source = format!("{GLOBALS_WGSL}\n{SHADER}");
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
        let make = |entry: &str, buffer: wgpu::VertexBufferLayout<'_>, on_top: bool| {
            capture_errors(device, label, || {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &module,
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
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("debug_fs"),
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
        let both = |entry: &str, buffer: wgpu::VertexBufferLayout<'_>| -> Result<[wgpu::RenderPipeline; 2], crate::RenderError> {
            Ok([make(entry, buffer.clone(), false)?, make(entry, buffer, true)?])
        };
        Ok(Self {
            formats: (context.color_format, context.depth_format),
            points: both("point_vs", instanced(size_of::<PointRaw>(), &POINT_ATTRIBUTES))?,
            lines: both("line_vs", instanced(size_of::<LineRaw>(), &LINE_ATTRIBUTES))?,
            triangles: both("triangle_vs", triangles)?,
        })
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
        let source = format!("{GLOBALS_WGSL}\n{SHADER}");
        let module = naga::front::wgsl::parse_str(&source).map_err(|e| e.emit_to_string(&source)).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .map_err(|e| e.emit_to_string(&source))
            .unwrap();
        for (entry, attributes, stride) in [
            ("point_vs", &POINT_ATTRIBUTES[..], size_of::<PointRaw>()),
            ("line_vs", &LINE_ATTRIBUTES[..], size_of::<LineRaw>()),
            ("triangle_vs", &TRIANGLE_ATTRIBUTES[..], size_of::<VertexRaw>()),
        ] {
            assert!(module.entry_points.iter().any(|e| e.name == entry), "{entry}");
            for a in attributes {
                assert!(a.offset as usize + a.format.size() as usize <= stride, "{entry} @{}", a.shader_location);
            }
        }
    }
}
