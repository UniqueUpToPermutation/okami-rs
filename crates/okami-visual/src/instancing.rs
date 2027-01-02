//! Sorting draws into instanced batches, shared by the instanced passes
//! (meshes, skinned meshes, sprites, text).
//!
//! Each frame a pass pushes one `(key, instance, parameter block)`
//! per draw. `upload` sorts them so that draws with the same shader,
//! material and mesh are adjacent, merges each run into one batch (one
//! instanced draw call), and writes two GPU buffers:
//!
//! * the **instance vertex buffer**: fixed per-instance data (transform,
//!   colour, ...) with the same layout for every shader;
//! * the **parameter storage buffer**: each instance's `struct Instance`
//!   block. Shaders declare different structs (different strides), so the
//!   buffer is split into one *segment* per shader, each starting at an
//!   aligned offset with its own bind group. An instance's `param_slot` is
//!   its index within its shader's segment.
//!
//! **Blended draws back to front** (docs/design/render-stack.md §4): what
//! the camera sees of them is written once more after those sections, per
//! camera, the farthest first ([`list_blended`](InstanceBatches::list_blended)
//! says where each stretch is, for `TransparentSort` to merge with the other
//! kinds'). The batches above stay grouped, for passes that don't mind the
//! order (shadows, IDs).
//!
//! **Views** (docs/design/visibility.md): each instance says which views
//! see it (a mask from `Visible`). The instance buffer holds a section per
//! view, each with every batch's instances that view sees, in the same
//! order; a batch has an instance range per view ([`ViewRanges`]), and a
//! pass draws its view's. An instance seen by several views is copied
//! into each section, its parameter block written once (the copies share
//! its slot). When every instance is seen by every view (sprites, text:
//! not culled), there's one section, shared.

use std::{cmp::Ordering, ops::Range};

use glam::Vec3;
use crate::backend::Look;
use okami_asset::AssetKey;

use crate::{
    MAX_FRUSTUMS,
    draws::{BlendedRun, DrawList},
    frame::FrameInfo,
};

/// A draw's instances in each frustum's section (the same for every
/// frustum when nothing was culled): `get(f)` is the range a pass drawing
/// frustum `f` draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ViewRanges {
    /// Per frustum; empty when `shared` holds for all.
    per: Vec<Range<u32>>,
    shared: Option<Range<u32>>,
}

impl ViewRanges {
    pub(crate) fn get(&self, view: usize) -> Range<u32> {
        match &self.shared {
            Some(range) => range.clone(),
            None => self.per.get(view).cloned().unwrap_or_default(),
        }
    }

    /// Frustum `view`'s range, the others before it empty if not set.
    pub(crate) fn set(&mut self, view: usize, range: Range<u32>) {
        if self.per.len() <= view {
            self.per.resize(view + 1, 0..0);
        }
        self.per[view] = range;
    }
}

/// The same instances in every frustum.
impl From<Range<u32>> for ViewRanges {
    fn from(range: Range<u32>) -> Self {
        Self { per: Vec::new(), shared: Some(range) }
    }
}

/// Draw order: opaque before blended, then grouped by shader -> material -> mesh to minimise GPU state changes.
/// `derive(Ord)` compares fields top to bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct BatchKey<S, M> {
    pub blended: bool,
    pub shader: S,
    pub material: AssetKey,
    /// By which of the material's pipelines ([`Pipelines::of`](crate::backend::Pipelines::of)).
    pub look: Look,
    pub mesh: M,
}

pub(crate) struct Batch<S, M> {
    pub key: BatchKey<S, M>,
    /// Its instances in each view's section.
    pub instances: ViewRanges,
    /// Its entries (sorted), in `InstanceBatches::entries`.
    entries: Range<usize>,
    /// Index into [`InstanceBatches::segments`]: bind it before drawing.
    pub segment: usize,
}

/// GPU instance data that carries a slot into its shader's parameter segment.
pub(crate) trait InstanceData: bytemuck::Pod {
    fn set_param_slot(&mut self, slot: u32);
}

/// Where a blended thing is for sorting (nothing, for an opaque one).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SortPoint {
    /// The middle of its box, in world space.
    pub center: Vec3,
    /// Its [`SortOffset`](crate::SortOffset).
    pub towards_camera: f32,
}

impl SortPoint {
    /// How far in front of the camera of `frustum` it counts as.
    pub(crate) fn depth(&self, frame: &FrameInfo, frustum: usize) -> f32 {
        -frame.frustums[frustum].to_view.transform_point3(self.center).z - self.towards_camera
    }
}

struct Entry<S, M, I> {
    key: BatchKey<S, M>,
    /// Where it's sorted by, if blended.
    at: SortPoint,
    instance: I,
    /// The frustums that see it, a bit each.
    views: u64,
    /// This instance's parameter block, in `InstanceBatches::blocks`.
    block: Range<usize>,
}

/// `S` = shader key, `M` = mesh key (or `()`), `I` = GPU instance struct.
pub(crate) struct InstanceBatches<S, M, I> {
    label: &'static str,
    entries: Vec<Entry<S, M, I>>,
    blocks: Vec<u8>,

    staging: Vec<I>,
    params: Vec<u8>,
    batches: Vec<Batch<S, M>>,
    segment_ranges: Vec<Range<usize>>,
    segments: Vec<wgpu::BindGroup>,
    /// What each camera sees of the blended entries, back to front (`batch`
    /// among all of `batches`).
    runs: Vec<BlendedRun>,
    /// Reused: a camera's blended entries, how far each is.
    order: Vec<(f32, usize)>,
    /// Each sorted entry's segment, and its slot in it.
    slots: Vec<(usize, u32)>,
    /// The sorted entries by shader, as the segments have them.
    by_shader: Vec<usize>,

    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    param_buffer: wgpu::Buffer,
    param_capacity: usize,
    params_layout: wgpu::BindGroupLayout,
    /// `min_storage_buffer_offset_alignment`: where segments may start.
    alignment: usize,
}

impl<S: Ord + Copy, M: Ord + Copy, I: InstanceData> InstanceBatches<S, M, I> {
    /// `params_layout`: the context's `instance_params_layout` (the
    /// pipelines are built against it).
    pub(crate) fn new(device: &wgpu::Device, label: &'static str, params_layout: wgpu::BindGroupLayout) -> Self {
        let instance_capacity = 256;
        let param_capacity = 64 * 1024;
        Self {
            label,
            entries: Vec::new(),
            blocks: Vec::new(),
            staging: Vec::new(),
            params: Vec::new(),
            batches: Vec::new(),
            segment_ranges: Vec::new(),
            segments: Vec::new(),
            runs: Vec::new(),
            order: Vec::new(),
            slots: Vec::new(),
            by_shader: Vec::new(),
            instance_buffer: create_buffer(device, label, instance_capacity * size_of::<I>(), wgpu::BufferUsages::VERTEX),
            instance_capacity,
            param_buffer: create_buffer(device, label, param_capacity, wgpu::BufferUsages::STORAGE),
            param_capacity,
            params_layout,
            alignment: device.limits().min_storage_buffer_offset_alignment as usize,
        }
    }

    /// Start a new frame.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.blocks.clear();
    }

    /// Queue one instance seen by the views in `views` (a bit each; none:
    /// it isn't queued). `write_block` appends its parameter block (the
    /// shader's `struct Instance`, `size` bytes) to the given buffer.
    /// `at`: where a blended one is sorted by.
    pub(crate) fn push(
        &mut self,
        key: BatchKey<S, M>,
        at: SortPoint,
        instance: I,
        views: u64,
        write_block: impl FnOnce(&mut Vec<u8>),
    ) {
        if views == 0 {
            return;
        }
        let start = self.blocks.len();
        write_block(&mut self.blocks);
        self.entries.push(Entry { key, at, instance, views, block: start..self.blocks.len() });
    }

    /// Sort, merge into batches, lay out parameter segments and a section
    /// of instances per frustum of `frame` (one, shared, if every instance
    /// is seen by all of them) and one per camera of the blended ones back to
    /// front, and upload.
    pub(crate) fn upload(&mut self, frame: &FrameInfo) {
        let gpu = frame.context.gpu();
        // (A stable sort: equals stay as pushed.)
        self.entries.sort_by_key(|e| e.key);

        self.staging.clear();
        self.params.clear();
        self.batches.clear();
        self.segment_ranges.clear();
        self.runs.clear();

        // Parameter segments: each shader's entries together, wherever
        // they're drawn.
        self.by_shader.clear();
        self.by_shader.extend(0..self.entries.len());
        self.by_shader.sort_by_key(|&i| self.entries[i].key.shader);
        self.slots.clear();
        self.slots.resize(self.entries.len(), (0, 0));
        let mut segment_shader = None;
        let mut slot = 0;
        for &i in &self.by_shader {
            let entry = &self.entries[i];
            if segment_shader != Some(entry.key.shader) {
                segment_shader = Some(entry.key.shader);
                slot = 0;
                let start = self.params.len().next_multiple_of(self.alignment);
                self.params.resize(start, 0);
                self.segment_ranges.push(start..start);
            }
            self.params.extend_from_slice(&self.blocks[entry.block.clone()]);
            self.segment_ranges.last_mut().unwrap().end = self.params.len();
            self.slots[i] = (self.segment_ranges.len() - 1, slot);
            slot += 1;
        }

        // Batches: runs of entries drawn alike.
        for (i, entry) in self.entries.iter().enumerate() {
            match self.batches.last_mut() {
                Some(batch) if batch.key == entry.key => batch.entries.end = i + 1,
                _ => self.batches.push(Batch {
                    key: entry.key,
                    instances: ViewRanges::default(),
                    entries: i..i + 1,
                    segment: self.slots[i].0,
                }),
            }
        }

        // The instances, a section per view (in batch order in each).
        let views = frame.frustums.len().clamp(1, MAX_FRUSTUMS);
        let wanted = crate::frame::bits(views);
        let shared = self.entries.iter().all(|e| e.views & wanted == wanted);
        for view in 0..if shared { 1 } else { views } {
            for batch in &mut self.batches {
                let start = self.staging.len() as u32;
                for i in batch.entries.clone() {
                    let entry = &self.entries[i];
                    if shared || entry.views & (1 << view) != 0 {
                        let mut instance = entry.instance;
                        instance.set_param_slot(self.slots[i].1);
                        self.staging.push(instance);
                    }
                }
                let range = start..self.staging.len() as u32;
                if shared {
                    batch.instances = range.into();
                } else {
                    batch.instances.set(view, range);
                }
            }
        }

        // The blended ones again, per camera, back to front.
        if self.batches.last().is_some_and(|b| b.key.blended) {
            for frustum in frame.cameras() {
                self.add_back_to_front(frame, frustum);
            }
        }

        self.segments.clear();
        if self.staging.is_empty() {
            return;
        }

        let device = &gpu.device;
        if self.staging.len() > self.instance_capacity {
            self.instance_capacity = self.staging.len().next_power_of_two();
            self.instance_buffer = create_buffer(
                device,
                self.label,
                self.instance_capacity * size_of::<I>(),
                wgpu::BufferUsages::VERTEX,
            );
        }
        if self.params.len() > self.param_capacity {
            self.param_capacity = self.params.len().next_power_of_two();
            self.param_buffer = create_buffer(device, self.label, self.param_capacity, wgpu::BufferUsages::STORAGE);
        }
        gpu.queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(&self.staging));
        gpu.queue.write_buffer(&self.param_buffer, 0, &self.params);

        // One small bind group per shader segment per frame.
        for range in &self.segment_ranges {
            self.segments.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(self.label),
                layout: &self.params_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.param_buffer,
                        offset: range.start as u64,
                        size: wgpu::BufferSize::new(range.len() as u64),
                    }),
                }],
            }));
        }
    }

    /// The section of `frustum` (a camera's): the blended entries it sees,
    /// the farthest first, equals in batch order.
    fn add_back_to_front(&mut self, frame: &FrameInfo, frustum: usize) {
        self.order.clear();
        let first = self.batches.iter().find(|b| b.key.blended).map_or(self.entries.len(), |b| b.entries.start);
        for (i, entry) in self.entries.iter().enumerate().skip(first) {
            if entry.views & (1 << frustum) != 0 {
                self.order.push((entry.at.depth(frame, frustum), i));
            }
        }
        self.order.sort_by(|a, b| farthest_first(a.0, b.0));
        for &(depth, i) in &self.order {
            let at = self.staging.len() as u32;
            let mut instance = self.entries[i].instance;
            instance.set_param_slot(self.slots[i].1);
            self.staging.push(instance);
            match self.runs.last_mut() {
                // (A text's glyphs, a flat scene's sprites.)
                Some(run)
                    if run.frustum == frustum
                        && run.depth.total_cmp(&depth).is_eq()
                        && self.batches[run.batch].entries.contains(&i) =>
                {
                    run.instances.end = at + 1;
                }
                _ => {
                    let batch = self.batches.partition_point(|b| b.entries.end <= i);
                    self.runs.push(BlendedRun { frustum, depth, batch, instances: at..at + 1 });
                }
            }
        }
    }

    /// Say in `list`, once every batch was drawn into it, in order, what the
    /// cameras see of the blended ones, back to front.
    pub(crate) fn list_blended(&self, list: &mut DrawList) {
        let opaque = self.batches.partition_point(|b| !b.key.blended);
        for run in &self.runs {
            list.blended_run(run.frustum, run.depth, run.batch - opaque, run.instances.clone());
        }
    }

    pub(crate) fn batches(&self) -> &[Batch<S, M>] {
        &self.batches
    }

    pub(crate) fn segment(&self, index: usize) -> &wgpu::BindGroup {
        &self.segments[index]
    }

    pub(crate) fn instance_buffer(&self) -> &wgpu::Buffer {
        &self.instance_buffer
    }
}

/// The order of blended things by how far they are.
pub(crate) fn farthest_first(a: f32, b: f32) -> Ordering {
    b.total_cmp(&a)
}

fn create_buffer(device: &wgpu::Device, label: &str, size: usize, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size as u64,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
