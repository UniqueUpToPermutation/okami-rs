//! Strokes on a terrain's heights, on the GPU (`sculpt.wgsl`;
//! docs/design/terrain-brushes.md §4): dabs in, textures changed in the same
//! frame, and the heights read back a frame or so later, without waiting.

use std::{
    collections::{BTreeSet, VecDeque},
    sync::{Arc, atomic::{AtomicU8, Ordering}},
};

use bytemuck::{Pod, Zeroable};
use glam::{UVec2, Vec2};
use okami_asset::heightmap::{HeightPyramid, LevelRect};
use okami_block::Tag;
use okami_ecs::Entity;
use okami_geometry::{Heights, SECTION};
use wgpu::util::DeviceExt;

use crate::RenderContext;

/// Where [`TerrainBrush`](super::TerrainBrush) mails what strokes made.
pub const SCULPTED: Tag<Sculpted> = Tag::named("okami_visual::sculpted");

/// What a [`Stroke`]'s dabs do to the ground under them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SculptTool {
    /// Up by the dab's `amount` (down, under 0).
    #[default]
    Raise,
    /// Towards `level`, by the part `amount` of the way.
    Flatten,
    /// Towards the mean of what's around, by the part `amount` of the way.
    Smooth,
    /// Up and down by up to `amount`, in bumps smaller than the dab.
    Noise,
    /// Worn by rain running off: `amount` is how much of the ground water can carry (1 to 6, say),
    /// `level` how much height is as far as from one sample to the next (slopes matter to water).
    Erode,
}

/// One touch of a brush. Heights are as samples have them: 0 to 65535.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dab {
    /// In samples from the heightmap's first corner.
    pub middle: Vec2,
    /// In samples across and down (a terrain's cells needn't be square).
    pub radius: Vec2,
    /// How much of it fades out, from its edge: 0 none, 1 all of it.
    pub softness: f32,
    pub amount: f32,
    pub level: f32,
}

/// A brush pulled over the heights, as far as it has come: put on a
/// [`CollectionTexture`](crate::CollectionTexture), which stays as it is;
/// what the stroke makes of it comes back as [`Sculpted`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    /// Every stroke's own.
    pub id: u64,
    pub tool: SculptTool,
    /// All since it began, in order: more are added at the end.
    pub dabs: Arc<Vec<Dab>>,
    /// No more will come.
    pub done: bool,
}

/// What a [`Stroke`] has made of its terrain's heights so far.
#[derive(Debug, Clone)]
pub struct Sculpted {
    pub terrain: Entity,
    pub stroke: u64,
    /// Sharing the sections it hasn't touched with those it began on.
    pub heights: Heights,
    /// That's all of it.
    pub done: bool,
}

/// How many bytes apart `Job`s are: any GPU's uniform offsets are a multiple.
const JOB: usize = 256;

/// `struct Job` in `sculpt.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct Job {
    start: [u32; 2],
    size: [u32; 2],
    write_base: u32,
    write_stride: u32,
    write_size: [u32; 2],
    read_base: u32,
    read_stride: u32,
    read_size: [u32; 2],
    middle: [f32; 2],
    radius: [f32; 2],
    tool: u32,
    softness: f32,
    amount: f32,
    level: f32,
    /// Of an erosion's rounds, this one; and what makes its rain another's.
    round: u32,
    seed: u32,
}

/// How long the rain of a dab of [`SculptTool::Erode`] runs: each round a sample further.
const ROUNDS: u32 = 16;
/// The widest it can be, in samples: what it needs to know of each has to fit in a buffer
/// (128 MiB, on any GPU).
const MOST_ERODED: f32 = 1000.0;
/// `FIELDS` in `sculpt.wgsl`, in bytes.
const FLOW: u64 = 8 * 4;

/// The compute shaders, made the first time something is sculpted.
pub(super) struct SculptPipelines {
    layout: wgpu::BindGroupLayout,
    dab: wgpu::ComputePipeline,
    shrink: wgpu::ComputePipeline,
    slope: wgpu::ComputePipeline,
    shrink_slopes: wgpu::ComputePipeline,
    round_off: wgpu::ComputePipeline,
    rain: wgpu::ComputePipeline,
    run_off: wgpu::ComputePipeline,
    carry: wgpu::ComputePipeline,
    settle: wgpu::ComputePipeline,
    drop_rest: wgpu::ComputePipeline,
}

impl SculptPipelines {
    pub fn new(ctx: &RenderContext) -> Self {
        let device = &ctx.gpu().device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sculpt"),
            source: wgpu::ShaderSource::Wgsl(include_str!("sculpt.wgsl").into()),
        });
        let entry = |binding, ty, has_dynamic_offset| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset, min_binding_size: None },
            count: None,
        };
        let storage = |binding| entry(binding, wgpu::BufferBindingType::Storage { read_only: false }, false);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sculpt"),
            entries: &[entry(0, wgpu::BufferBindingType::Uniform, true), storage(1), storage(2), storage(3), storage(4), storage(5)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sculpt"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |name| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(name),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            dab: pipeline("dab"),
            shrink: pipeline("shrink"),
            slope: pipeline("slope"),
            shrink_slopes: pipeline("shrink_slopes"),
            round_off: pipeline("round_off"),
            rain: pipeline("rain"),
            run_off: pipeline("run_off"),
            carry: pipeline("carry"),
            settle: pipeline("settle"),
            drop_rest: pipeline("drop_rest"),
            layout,
        }
    }
}

/// Where a level is in a buffer of them all.
#[derive(Debug, Clone, Copy)]
struct Place {
    base: u32,
    stride: u32,
    /// Samples it has.
    size: UVec2,
}

/// The places of levels of `sizes`, `(what each has, what's kept for it)`, rows a multiple
/// of `align` long; and how long the buffer is.
fn places(sizes: impl Iterator<Item = (UVec2, UVec2)>, align: u32) -> (Vec<Place>, u64) {
    let mut end = 0;
    let places = sizes.map(|(size, kept)| {
        let place = Place { base: end, stride: kept.x.next_multiple_of(align), size };
        end += place.stride * kept.y;
        place
    });
    (places.collect(), u64::from(end))
}

/// Heights on their way back.
struct Reading {
    buffer: wgpu::Buffer,
    /// The samples it has: whole rows, of which those changed.
    rect: (UVec2, UVec2),
    /// [`WAITING`], [`READY`] or [`LOST`].
    state: Arc<AtomicU8>,
}

const WAITING: u8 = 0;
const READY: u8 = 1;
const LOST: u8 = 2;

/// A heightmap in buffers its strokes are worked out in, kept from one stroke to the next.
pub(super) struct Sculptor {
    heights: wgpu::Buffer,
    before: wgpu::Buffer,
    slopes: wgpu::Buffer,
    rounded: wgpu::Buffer,
    /// The water of an erosion's dab, as big as the widest so far.
    flow: wgpu::Buffer,
    height_places: Vec<Place>,
    slope_places: Vec<Place>,
    rounded_places: Vec<Place>,
    /// What the finest level in `heights` is of, but for `stale`.
    of: Heights,
    /// The sections the stroke has changed.
    touched: BTreeSet<[u32; 2]>,
    stroke: Option<u64>,
    /// Of its dabs, those done.
    done: usize,
    reading: VecDeque<Reading>,
}

/// The heights texture, and the slopes'.
pub(super) struct Textures<'a> {
    pub heights: &'a wgpu::Texture,
    pub slopes: &'a wgpu::Texture,
}

impl Sculptor {
    /// `None`: bigger than a shader can have in one buffer here.
    pub fn new(ctx: &RenderContext, heights: &Heights, pyramid: &HeightPyramid) -> Option<Self> {
        let device = &ctx.gpu().device;
        let (levels, slope_levels) = pyramid.reach(UVec2::ZERO, heights.size());
        let (height_places, height_count) = places(levels.iter().map(|l| (l.size, l.size)), 1);
        // Rows as a texture is copied from: a multiple of 256 bytes.
        let (slope_places, slope_count) = places(slope_levels.iter().map(|l| (l.size, l.size)), 64);
        let (rounded_places, rounded_count) = places(levels.iter().map(|l| (l.size, l.texture)), 128);
        let limits = device.limits();
        let most = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        if height_count.max(slope_count) * 4 > most {
            return None;
        }
        let buffer = |label, bytes, usage| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes, usage: usage | wgpu::BufferUsages::STORAGE, mapped_at_creation: false })
        };
        let (from, to) = (wgpu::BufferUsages::COPY_SRC, wgpu::BufferUsages::COPY_DST);
        let sculptor = Self {
            heights: buffer("sculpted heights", height_count * 4, from | to),
            before: buffer("heights before", u64::from(heights.size().element_product()) * 4, to),
            slopes: buffer("sculpted slopes", slope_count * 4, from),
            rounded: buffer("heights to copy", rounded_count * 2, from),
            flow: flow(device, 1),
            height_places,
            slope_places,
            rounded_places,
            of: heights.clone(),
            touched: BTreeSet::new(),
            stroke: None,
            done: 0,
            reading: VecDeque::new(),
        };
        let all: Vec<f32> = heights.iter().map(f32::from).collect();
        ctx.gpu().queue.write_buffer(&sculptor.heights, 0, bytemuck::cast_slice(&all));
        Some(sculptor)
    }

    pub fn stroke(&self) -> Option<u64> {
        self.stroke
    }

    /// `stroke` begins, on `heights`.
    pub fn begin(&mut self, ctx: &RenderContext, pipelines: &SculptPipelines, stroke: u64, heights: &Heights, pyramid: &HeightPyramid) {
        let mut sections = std::mem::take(&mut self.touched);
        sections.extend(heights.changed(&self.of).unwrap_or_default().iter().map(UVec2::to_array));
        let samples = heights.size();
        for from in sections.into_iter().map(|s| UVec2::from(s) * SECTION) {
            let to = (from + SECTION).min(samples);
            for y in from.y..to.y {
                let row: Vec<f32> = (from.x..to.x).map(|x| f32::from(heights.get(x, y))).collect();
                let at = u64::from(y * samples.x + from.x) * 4;
                ctx.gpu().queue.write_buffer(&self.heights, at, bytemuck::cast_slice(&row));
            }
        }
        self.of = heights.clone();
        (self.stroke, self.done) = (Some(stroke), 0);
        self.reading.clear();
        // The smaller levels and the slopes of all of it: quick, there.
        let (levels, slopes) = pyramid.reach(UVec2::ZERO, samples);
        let mut work = Work::default();
        self.derive(pipelines, &levels, &slopes, &mut work);
        work.submit(ctx, pipelines, self, |_| {});
    }

    /// The stroke is over, or was given up: the sections it changed.
    pub fn end(&mut self) -> Vec<UVec2> {
        self.stroke = None;
        self.reading.clear();
        // (Kept in `touched`: here they aren't as rounded.)
        self.touched.iter().copied().map(UVec2::from).collect()
    }

    /// Whether every dab of `stroke` is done, and its heights back.
    pub fn is_settled(&self, stroke: &Stroke) -> bool {
        stroke.done && self.done >= stroke.dabs.len() && self.reading.is_empty()
    }

    /// Does what `stroke` has come to since: the textures changed this frame,
    /// the heights on their way back.
    pub fn follow(&mut self, ctx: &RenderContext, pipelines: &SculptPipelines, stroke: &Stroke, pyramid: &HeightPyramid, textures: &Textures) {
        let samples = self.of.size();
        let place = self.height_places[0];
        let (mut work, mut changed) = (Work::default(), None::<(UVec2, UVec2)>);
        for (i, dab) in stroke.dabs.iter().enumerate().skip(self.done) {
            let erodes = stroke.tool == SculptTool::Erode;
            let radius = dab.radius.max(Vec2::splat(0.5)).min(Vec2::splat(if erodes { MOST_ERODED } else { f32::INFINITY }));
            // (Water runs off a little further.)
            let reach = if erodes { radius + 2.0 } else { radius };
            let (low, high) = ((dab.middle - reach).ceil(), (dab.middle + reach).floor() + 1.0);
            // (What isn't a number is no dab.)
            if !(low.is_finite() && high.is_finite()) || high.cmple(Vec2::ZERO).any() || low.cmpge(samples.as_vec2()).any() {
                continue;
            }
            let (from, to) = (low.max(Vec2::ZERO).as_uvec2(), high.as_uvec2().min(samples));
            if !from.cmplt(to).all() {
                continue;
            }
            // The wider the tip, the more of what's around a point it's smoothed with.
            let times = if stroke.tool == SculptTool::Smooth { (radius.max_element() / 6.0).ceil().clamp(1.0, 16.0) as u32 } else { 1 };
            if erodes {
                let bytes = u64::from((to - from).element_product()) * FLOW;
                if self.flow.size() < bytes {
                    self.flow = flow(&ctx.gpu().device, bytes);
                }
                let job = Job {
                    middle: dab.middle.to_array(),
                    radius: radius.to_array(),
                    softness: dab.softness.clamp(0.0, 1.0),
                    amount: dab.amount,
                    level: dab.level.max(1e-3),
                    seed: (stroke.id as u32).wrapping_mul(7919).wrapping_add(i as u32),
                    ..job(from, to, place, place)
                };
                work.run(&pipelines.rain, job);
                for round in 1..=ROUNDS {
                    let job = Job { round, ..job };
                    work.run(&pipelines.run_off, job);
                    work.run(&pipelines.carry, job);
                    work.run(&pipelines.settle, job);
                }
                work.run(&pipelines.drop_rest, job);
                changed = Some(changed.map_or((from, to), |(a, b)| (a.min(from), b.max(to))));
                continue;
            }
            for _ in 0..times {
                if stroke.tool == SculptTool::Smooth {
                    let rows = (from.y.saturating_sub(1), (to.y + 1).min(samples.y));
                    work.steps.push(Step::KeepRows(rows.0, rows.1));
                }
                let job = Job {
                    middle: dab.middle.to_array(),
                    radius: radius.to_array(),
                    tool: stroke.tool as u32,
                    softness: dab.softness.clamp(0.0, 1.0),
                    amount: dab.amount,
                    level: dab.level,
                    ..job(from, to, place, place)
                };
                work.run(&pipelines.dab, job);
            }
            changed = Some(changed.map_or((from, to), |(a, b)| (a.min(from), b.max(to))));
        }
        self.done = stroke.dabs.len();
        let Some((from, to)) = changed else { return };
        let last = (to - 1) / SECTION;
        for y in from.y / SECTION..=last.y {
            self.touched.extend((from.x / SECTION..=last.x).map(|x| [x, y]));
        }
        let (levels, slopes) = pyramid.reach(from, to);
        self.derive(pipelines, &levels, &slopes, &mut work);
        for (level, rect) in levels.iter().enumerate() {
            // Two at a time, from an even one.
            let (from, to) = filled(rect);
            let pairs = UVec2::new((to.x - (from.x & !1)).div_ceil(2), to.y - from.y);
            let start = UVec2::new(from.x & !1, from.y);
            let job = job(start, start + pairs, self.rounded_places[level], self.height_places[level]);
            work.run(&pipelines.round_off, job);
        }

        let place = self.rounded_places[0];
        let bytes = |rows: u32| u64::from(rows * place.stride) * 2;
        let buffer = ctx.gpu().device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("heights coming back"),
            size: bytes(to.y - from.y),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        work.submit(ctx, pipelines, self, |encoder| {
            for (level, rect) in levels.iter().enumerate() {
                copy(encoder, (&self.rounded, self.rounded_places[level], 2), textures.heights, level, filled(rect));
            }
            for (level, rect) in slopes.iter().enumerate() {
                copy(encoder, (&self.slopes, self.slope_places[level], 4), textures.slopes, level, (rect.from, rect.to));
            }
            encoder.copy_buffer_to_buffer(&self.rounded, bytes(from.y), &buffer, 0, bytes(to.y - from.y));
        });
        let state = Arc::new(AtomicU8::new(WAITING));
        let told = state.clone();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            told.store(if result.is_ok() { READY } else { LOST }, Ordering::Release);
        });
        self.reading.push_back(Reading { buffer, rect: (from, to), state });
    }

    /// The heights that have come back, put into `heights`: the sections they're in.
    pub fn read(&mut self, ctx: &RenderContext, heights: &mut Heights) -> Vec<UVec2> {
        if self.reading.is_empty() {
            return Vec::new();
        }
        // (Not waiting: takes those that are done.)
        if let Err(err) = ctx.gpu().device.poll(wgpu::PollType::Poll) {
            log::error!("render: sculpting: {err}");
        }
        let before = heights.clone();
        let place = self.rounded_places[0];
        // In order: a later one may have the same samples.
        while let Some(first) = self.reading.front() {
            match first.state.load(Ordering::Acquire) {
                WAITING => break,
                READY => {
                    let (from, to) = first.rect;
                    match first.buffer.get_mapped_range(..) {
                        Ok(bytes) => heights.edit(from, to, |at, was| {
                            let i = (((at.y - from.y) * place.stride + at.x) * 2) as usize;
                            bytes.get(i..i + 2).map_or(was, |b| u16::from_le_bytes([b[0], b[1]]))
                        }),
                        Err(err) => log::error!("render: sculpting: {err}"),
                    }
                }
                _ => log::error!("render: sculpting: heights couldn't be read back"),
            }
            self.reading.pop_front();
        }
        heights.changed(&before).unwrap_or_default()
    }

    /// What's made of the finest heights, made again in `levels` and `slopes`.
    fn derive<'p>(&self, pipelines: &'p SculptPipelines, levels: &[LevelRect], slopes: &[LevelRect], work: &mut Work<'p>) {
        for level in 1..levels.len() {
            let LevelRect { from, to, .. } = levels[level];
            work.run(&pipelines.shrink, job(from, to, self.height_places[level], self.height_places[level - 1]));
        }
        for level in 0..slopes.len() {
            let LevelRect { from, to, .. } = slopes[level];
            match level.checked_sub(1) {
                None => work.run(&pipelines.slope, job(from, to, self.slope_places[0], self.height_places[0])),
                Some(above) => work.run(&pipelines.shrink_slopes, job(from, to, self.slope_places[level], self.slope_places[above])),
            }
        }
    }
}

fn flow(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    let size = bytes.max(FLOW);
    device.create_buffer(&wgpu::BufferDescriptor { label: Some("water"), size, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false })
}

/// `rect`'s texels: the last sample fills what's past it.
fn filled(rect: &LevelRect) -> (UVec2, UVec2) {
    (rect.from, UVec2::select(rect.to.cmpeq(rect.size), rect.texture, rect.to))
}

fn job(from: UVec2, to: UVec2, write: Place, read: Place) -> Job {
    Job {
        start: from.to_array(),
        size: (to - from).to_array(),
        write_base: write.base,
        write_stride: write.stride,
        write_size: write.size.to_array(),
        read_base: read.base,
        read_stride: read.stride,
        read_size: read.size.to_array(),
        ..Job::default()
    }
}

/// `rect` of `level` from a buffer of texels of `bytes` each into `texture`.
fn copy(encoder: &mut wgpu::CommandEncoder, (buffer, place, bytes): (&wgpu::Buffer, Place, u32), texture: &wgpu::Texture, level: usize, (from, to): (UVec2, UVec2)) {
    let layout = wgpu::TexelCopyBufferLayout {
        offset: u64::from(place.base + from.y * place.stride + from.x) * u64::from(bytes),
        bytes_per_row: Some(place.stride * bytes),
        rows_per_image: None,
    };
    let origin = wgpu::Origin3d { x: from.x, y: from.y, z: 0 };
    let size = wgpu::Extent3d { width: to.x - from.x, height: to.y - from.y, depth_or_array_layers: 1 };
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo { buffer, layout },
        wgpu::TexelCopyTextureInfo { texture, mip_level: level as u32, origin, aspect: wgpu::TextureAspect::All },
        size,
    );
}

/// What the GPU is asked to do, in order.
#[derive(Default)]
struct Work<'p> {
    jobs: Vec<u8>,
    steps: Vec<Step<'p>>,
}

enum Step<'p> {
    /// The next job.
    Run(&'p wgpu::ComputePipeline),
    /// The finest level's rows from one up to another, copied to look at while they change.
    KeepRows(u32, u32),
}

impl<'p> Work<'p> {
    fn run(&mut self, pipeline: &'p wgpu::ComputePipeline, job: Job) {
        self.jobs.extend_from_slice(bytemuck::bytes_of(&job));
        self.jobs.resize(self.jobs.len().next_multiple_of(JOB), 0);
        self.steps.push(Step::Run(pipeline));
    }

    /// Sends it off, and `then` after it.
    fn submit(self, ctx: &RenderContext, pipelines: &SculptPipelines, on: &Sculptor, then: impl FnOnce(&mut wgpu::CommandEncoder)) {
        let gpu = ctx.gpu();
        let jobs = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sculpt jobs"),
            contents: &self.jobs,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let one = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &jobs,
            offset: 0,
            size: wgpu::BufferSize::new(size_of::<Job>() as u64),
        });
        fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry { binding, resource: buffer.as_entire_binding() }
        }
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sculpt"),
            layout: &pipelines.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: one },
                entry(1, &on.heights),
                entry(2, &on.before),
                entry(3, &on.slopes),
                entry(4, &on.rounded),
                entry(5, &on.flow),
            ],
        });
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("sculpt") });
        let (mut next, mut steps) = (0, self.steps.as_slice());
        while let Some(first) = steps.first() {
            if let Step::KeepRows(from, to) = *first {
                let row = u64::from(on.height_places[0].stride) * 4;
                let at = u64::from(from) * row;
                encoder.copy_buffer_to_buffer(&on.heights, at, &on.before, at, u64::from(to - from) * row);
                steps = &steps[1..];
                continue;
            }
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("sculpt"), timestamp_writes: None });
            while let Some(Step::Run(pipeline)) = steps.first() {
                let job: Job = bytemuck::pod_read_unaligned(&self.jobs[next * JOB..][..size_of::<Job>()]);
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &group, &[(next * JOB) as u32]);
                pass.dispatch_workgroups(job.size[0].div_ceil(8), job.size[1].div_ceil(8), 1);
                next += 1;
                steps = &steps[1..];
            }
        }
        then(&mut encoder);
        // Before the frame that's drawn from it.
        gpu.queue.submit([encoder.finish()]);
    }
}
