//! [`IdPass`]: which entity is drawn where, drawn only when asked
//! (design/render-passes.md §4).

use std::sync::{Arc, mpsc};

use okami_block::{Block, In, Inbox, Io, Out, Outbox, Ports, Tag};
use okami_ecs::Entity;

use crate::{
    EmitterQuery, ID_FORMAT, MESH_ID, MeshQuery, PARTICLE_ID, SKINNED_ID, SPRITE_ID, SkinnedQuery, SpriteQuery, TERRAIN_ID, TEXT_ID, TerrainQuery, TextQuery,
    draws::{DrawList, PassBundle, Recorded, entity_id, record},
    frame::{FRAME, FrameInfo},
    stack::{Clears, DrawnPass, Draws, runs},
    target::{FrameTargets, TARGET, Wanted},
};

/// The tag of [`Picks`]'s inbox: an asker's outbox requests it.
pub const PICK: Tag<PickRequest> = Tag::named("okami_visual::render::pick");
/// The tag of [`IdPass`]'s answers: an asker's inbox requests it.
pub const PICKED: Tag<Picked> = Tag::named("okami_visual::render::picked");

/// "What's drawn at (`x`, `y`)?": a pixel of the target (from its top
/// left), and how far around it to look (a square `radius` pixels each
/// way: thin things are hard to hit exactly), in the picture of the view
/// whose target is `target` (`None`: the main one's, else the first).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PickRequest {
    pub x: u32,
    pub y: u32,
    pub radius: u32,
    pub target: Option<String>,
}

impl PickRequest {
    /// At (`x`, `y`) of the main target's picture, `radius` pixels round.
    pub fn at(x: u32, y: u32, radius: u32) -> Self {
        Self { x, y, radius, target: None }
    }
}

/// The answer to a [`PickRequest`].
#[derive(Clone, Debug)]
pub struct Picked {
    pub request: PickRequest,
    /// The entity drawn nearest the pixel within the square, if any.
    pub entity: Option<Entity>,
    /// What was read: the square, clipped to the target.
    pub region: IdRegion,
}

/// A rectangle of the ID image: each pixel the drawing entity's index + 1,
/// 0 where nothing is drawn.
#[derive(Clone, Debug, Default)]
pub struct IdRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Row by row, from the top left.
    pub ids: Arc<[u32]>,
}

impl IdRegion {
    /// The ID at the target's pixel (`x`, `y`), 0 outside the region.
    pub fn at(&self, x: u32, y: u32) -> u32 {
        let (Some(dx), Some(dy)) = (x.checked_sub(self.x), y.checked_sub(self.y)) else { return 0 };
        if dx >= self.width || dy >= self.height {
            return 0;
        }
        self.ids[(dy * self.width + dx) as usize]
    }
}

/// A kind's IDs, recorded per camera of the picked view.
#[derive(Clone, Debug, Default)]
pub struct IdBundles {
    opaque: PassBundle,
    blended: PassBundle,
}

impl IdBundles {
    pub(crate) fn record(frame: &FrameInfo, list: &DrawList, view: usize, label: &str) -> Self {
        let of = |draws| record(frame, list, &Recorded { variant: crate::Variant::Id, draws, color_format: ID_FORMAT, into: crate::draws::DrawnInto::Ids, view: Some(view) }, label);
        Self { opaque: of(Draws::Opaque), blended: of(Draws::Blended) }
    }

    fn of(&self, draws: Draws) -> &PassBundle {
        match draws {
            Draws::Opaque => &self.opaque,
            Draws::Blended => &self.blended,
        }
    }
}

/// The tag of [`Picks`]' output: this frame's clicks to answer.
pub(crate) const PICKS: Tag<Vec<PickRequest>> = Tag::named("okami_visual::render::picks");

/// The view picks are answered through: the one drawing into
/// [`MAIN_TARGET`](crate::MAIN_TARGET), else the first.
/// The view the frame's picks are in (they all name one target: [`Picks`]).
pub(crate) fn picked_view(frame: &FrameInfo, picks: &[PickRequest]) -> Option<usize> {
    match picks.first()?.target.as_deref() {
        Some(target) => frame.views.iter().position(|view| view.target == target),
        None => Some(frame.views.iter().position(|view| view.target == crate::MAIN_TARGET).unwrap_or(0)),
    }
}

/// Takes the clicks to answer this frame: the [`PickRequest`]s mailed
/// (inbox `requests`, tag [`PICK`]), output `picks` for the kinds' ID pass
/// sub-blocks (they record only when there are some) and [`IdPass`].
/// Without a frame to draw (no window yet, minimised) they wait for one.
#[derive(Ports, Default)]
pub struct Picks {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    #[inbox(capacity = 16, provides = PICK)]
    pub requests: Inbox<PickRequest>,
    #[output(provides = PICKS)]
    pub picks: Out<Vec<PickRequest>>,
    /// Requests for another target than this frame's picks', for the next.
    #[state]
    waiting: std::collections::VecDeque<PickRequest>,
}

#[okami_block::block]
impl Block for Picks {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let ready = frame.as_ref().is_some_and(|f| !f.views.is_empty()) && !io.read(self.target).is_empty();
        let mut picks = io.write(self.picks);
        picks.clear();
        if !ready {
            return;
        }
        self.waiting.extend(io.receive(self.requests));
        // One target a frame (the ID pass draws one view); a pick for a
        // target no view draws now is dropped, for one not asked for this
        // step (drawn on demand) it waits.
        let views = &frame.as_ref().expect("ready").views;
        let drawn = |pick: &PickRequest| match pick.target.as_deref() {
            Some(target) => views.iter().any(|view| view.target == target),
            None => true,
        };
        let targets = io.read(self.target);
        let asleep = |pick: &PickRequest| {
            pick.target.as_deref().and_then(|name| targets.get(name)).is_some_and(|target| target.wanted == Wanted::No)
        };
        self.waiting.retain(|pick| drawn(pick) || asleep(pick));
        let Some(first) = self.waiting.iter().find(|pick| drawn(pick)).map(|pick| pick.target.clone()) else { return };
        let (now, later): (Vec<_>, Vec<_>) = self.waiting.drain(..).partition(|pick| pick.target == first);
        picks.extend(now);
        self.waiting.extend(later);
    }
}

/// Draws entity IDs, only in a step with a [`PickRequest`] waiting (input
/// `picks`, from [`Picks`]), and answers each with a [`Picked`].
///
/// Each kind's ID pass sub-block ([`MeshIdPass`](crate::MeshIdPass), ...;
/// every kind but the sky and debug drawing) records its draws as a
/// render bundle through the same camera as the picture, so it lines up,
/// but with each material's [`Variant::Id`](crate::Variant::Id): only what
/// covers a pixel (a blended material's fragments below half opacity are
/// left out: a sprite's transparent corners pick what's behind). This
/// block plays them as the project's stack of passes does, each layer
/// through its camera and clearing what its passes clear, so what's seen on
/// top is what's picked, into an [`ID_FORMAT`] image the size of the target,
/// with its own depth buffer; then only the squares asked about are copied
/// back. It waits for them in the same step (a few milliseconds), so the
/// answer is mailed in the step that drew it.
#[derive(Ports, Default)]
pub struct IdPass {
    /// The project's passes, in order.
    stack: Vec<DrawnPass>,
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = TARGET)]
    pub target: In<FrameTargets>,
    #[input(requests = PICKS)]
    pub picks: In<Vec<PickRequest>>,
    #[input(requests = MESH_ID)]
    pub meshes: In<IdBundles>,
    #[input(requests = SKINNED_ID)]
    pub skinned: In<IdBundles>,
    #[input(requests = SPRITE_ID)]
    pub sprites: In<IdBundles>,
    #[input(requests = TEXT_ID)]
    pub texts: In<IdBundles>,
    #[input(requests = PARTICLE_ID)]
    pub particles: In<IdBundles>,
    #[input(requests = TERRAIN_ID)]
    pub terrain: In<IdBundles>,
    /// The drawing entities, to turn an ID back into one.
    #[input]
    pub mesh_draws: In<MeshQuery>,
    #[input]
    pub skinned_draws: In<SkinnedQuery>,
    #[input]
    pub sprite_draws: In<SpriteQuery>,
    #[input]
    pub text_draws: In<TextQuery>,
    #[input]
    pub emitters: In<EmitterQuery>,
    #[input]
    pub terrains: In<TerrainQuery>,
    #[outbox(provides = PICKED)]
    pub picked: Outbox<Picked>,
    /// The ID image and its depth buffer, remade when the target's size
    /// changes.
    #[state]
    images: Option<Images>,
}

/// A request, its square, and the buffer it's copied into (with its
/// padded row length; none for an empty square).
type Read = (PickRequest, IdRegion, Option<(wgpu::Buffer, u32)>);

struct Images {
    size: (u32, u32),
    ids: wgpu::Texture,
    ids_view: wgpu::TextureView,
    depth: wgpu::TextureView,
}

impl IdPass {
    /// Drawing as `stack` does.
    pub fn new(stack: Vec<DrawnPass>) -> Self {
        Self { stack, ..Self::default() }
    }
}

#[okami_block::block]
impl Block for IdPass {
    fn process(&mut self, io: &Io) {
        let (frame, targets) = (io.read(self.frame), io.read(self.target));
        // No frame (no window yet, minimised): requests wait for one.
        let Some(frame) = &*frame else { return };
        let requests: Vec<PickRequest> = io.read(self.picks).clone();
        let Some(picked) = picked_view(frame, &requests) else { return };
        let Some(target) = frame.views.get(picked).and_then(|view| targets.get(&view.target)) else { return };
        let gpu = frame.context.gpu();
        let size = (target.width.max(1), target.height.max(1));
        if self.images.as_ref().is_none_or(|i| i.size != size) {
            self.images = Some(Images::new(&gpu.device, size, frame.context.depth_format));
        }
        let images = self.images.as_ref().expect("made above");

        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami ids") });
        let kinds = [self.meshes, self.skinned, self.sprites, self.particles, self.texts, self.terrain].map(|b| io.read(b));
        let layers = &frame.views[picked].layers;
        let bundles: Vec<Vec<&wgpu::RenderBundle>> = self
            .stack
            .iter()
            .map(|pass| {
                let frustum = layers.get(pass.layer).copied().flatten();
                frustum.into_iter().flat_map(|f| kinds.iter().filter_map(move |kind| kind.of(pass.draws).frustum(f))).collect()
            })
            .collect();
        for run in runs(self.stack.iter().zip(&bundles).map(|(pass, bundles)| (pass.clears, !bundles.is_empty()))) {
            let Clears { color, depth } = run.clears;
            let ids = if color { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load };
            let depth = if depth { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("okami id pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &images.ids_view,
                    depth_slice: None,
                    resolve_target: None,
                    // 0: nothing.
                    ops: wgpu::Operations { load: ids, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &images.depth,
                    depth_ops: Some(wgpu::Operations { load: depth, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.execute_bundles(run.passes.iter().flat_map(|&p| bundles[p].iter().copied()));
        }

        // Each request's square, clipped, copied into a buffer of its own.
        let reads: Vec<Read> = requests
            .into_iter()
            .map(|request| {
                let region = square(&request, size);
                let buffer = (region.width > 0 && region.height > 0).then(|| copy(&gpu.device, &mut encoder, images, &region));
                (request, region, buffer)
            })
            .collect();
        gpu.queue.submit([encoder.finish()]);

        let buffers: Vec<Option<&wgpu::Buffer>> = reads.iter().map(|(_, _, copy)| copy.as_ref().map(|(b, _)| b)).collect();
        let mapped = map_and_wait(&gpu.device, &buffers);

        let (meshes, skinned, sprites, texts) =
            (io.read(self.mesh_draws), io.read(self.skinned_draws), io.read(self.sprite_draws), io.read(self.text_draws));
        let (emitters, terrains) = (io.read(self.emitters), io.read(self.terrains));
        let entity = |id: u32| -> Option<Entity> {
            let matches = |e: &Entity| entity_id(*e) == id;
            (meshes.view().iter().map(|(e, _)| e).find(matches))
                .or_else(|| skinned.view().iter().map(|(e, _)| e).find(matches))
                .or_else(|| sprites.view().iter().map(|(e, _)| e).find(matches))
                .or_else(|| texts.view().iter().map(|(e, _)| e).find(matches))
                .or_else(|| emitters.view().iter().map(|(e, _)| e).find(matches))
                .or_else(|| terrains.view().iter().map(|(e, _)| e).find(matches))
        };
        for (i, (request, mut region, buffer)) in reads.into_iter().enumerate() {
            if let Some((buffer, padded_row)) = buffer.filter(|_| mapped[i]) {
                region.ids = read(&buffer, &region, padded_row);
            }
            let entity = nearest(&region, &request).and_then(entity);
            io.send(self.picked, Picked { request, entity, region });
        }
    }
}

impl Images {
    fn new(device: &wgpu::Device, size: (u32, u32), depth_format: wgpu::TextureFormat) -> Self {
        let texture = |label, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let ids = texture(
            "okami ids",
            ID_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = texture("okami id depth", depth_format, wgpu::TextureUsages::RENDER_ATTACHMENT);
        Self {
            size,
            ids_view: ids.create_view(&Default::default()),
            ids,
            depth: depth.create_view(&Default::default()),
        }
    }
}

/// The square `request` asks about, clipped to a target of `size` (empty,
/// at the pixel, if the pixel is outside).
fn square(request: &PickRequest, (width, height): (u32, u32)) -> IdRegion {
    let (x0, y0) = (request.x.saturating_sub(request.radius), request.y.saturating_sub(request.radius));
    let x1 = request.x.saturating_add(request.radius).saturating_add(1).min(width);
    let y1 = request.y.saturating_add(request.radius).saturating_add(1).min(height);
    IdRegion {
        x: x0,
        y: y0,
        width: x1.saturating_sub(x0),
        height: y1.saturating_sub(y0),
        ids: Arc::from([]),
    }
}

/// Copy `region` of the ID image into a new buffer; its padded row length.
fn copy(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, images: &Images, region: &IdRegion) -> (wgpu::Buffer, u32) {
    // GPU copies need each row to start on a 256-byte boundary.
    let padded_row = (region.width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("okami id readback"),
        size: u64::from(padded_row) * u64::from(region.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &images.ids,
            mip_level: 0,
            origin: wgpu::Origin3d { x: region.x, y: region.y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row),
                rows_per_image: Some(region.height),
            },
        },
        wgpu::Extent3d { width: region.width, height: region.height, depth_or_array_layers: 1 },
    );
    (buffer, padded_row)
}

/// Map `buffers` for reading and wait until each is: which were (a `None`
/// never is).
///
/// `poll` returning doesn't mean the callbacks have run. Every
/// `queue.submit` takes the device's finished mappings too, and calls their
/// callbacks once it has let go of wgpu's locks; so a block submitting on
/// another thread meanwhile (the colour pass) may have taken ours and not
/// called them yet when our `poll` returns. So after it, wait for them.
fn map_and_wait(device: &wgpu::Device, buffers: &[Option<&wgpu::Buffer>]) -> Vec<bool> {
    let (tx, rx) = mpsc::channel();
    for (i, buffer) in buffers.iter().enumerate() {
        if let Some(buffer) = buffer {
            let tx = tx.clone();
            buffer.map_async(wgpu::MapMode::Read, .., move |result| {
                let _ = tx.send((i, result.is_ok()));
            });
        }
    }
    // Ours: with it gone, `rx` ends once every callback has run.
    drop(tx);
    let polled = device.poll(wgpu::PollType::wait_indefinitely());
    if let Err(e) = &polled {
        log::error!("render: picking: {e}");
    }
    let mut mapped = vec![false; buffers.len()];
    // A failed `poll` (the GPU lost) may leave callbacks nobody will call,
    // and a browser calls them only once this returns: take what came.
    let answers: Vec<(usize, bool)> =
        if polled.is_ok() && !cfg!(target_arch = "wasm32") { rx.iter().collect() } else { rx.try_iter().collect() };
    for (i, ok) in answers {
        mapped[i] = ok;
    }
    mapped
}

/// The IDs of a mapped readback `buffer`, without the rows' padding (none
/// if it can't be read).
fn read(buffer: &wgpu::Buffer, region: &IdRegion, padded_row: u32) -> Arc<[u32]> {
    let ids = {
        let bytes = match buffer.get_mapped_range(..) {
            Ok(bytes) => bytes,
            Err(e) => {
                log::error!("render: picking: {e}");
                return Arc::from([]);
            }
        };
        let mut ids = Vec::with_capacity((region.width * region.height) as usize);
        for row in bytes.chunks(padded_row as usize).take(region.height as usize) {
            let row = &row[..(region.width * 4) as usize];
            ids.extend(row.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)));
        }
        ids
    };
    buffer.unmap();
    ids.into()
}

/// The ID nearest the request's pixel in `region` (0s are nothing), the
/// first in reading order on a tie.
fn nearest(region: &IdRegion, request: &PickRequest) -> Option<u32> {
    if region.ids.is_empty() {
        return None;
    }
    let mut best: Option<(u64, u32)> = None;
    for dy in 0..region.height {
        for dx in 0..region.width {
            let id = region.ids[(dy * region.width + dx) as usize];
            if id == 0 {
                continue;
            }
            let (x, y) = (i64::from(region.x + dx), i64::from(region.y + dy));
            let distance = ((x - i64::from(request.x)).pow(2) + (y - i64::from(request.y)).pow(2)) as u64;
            if best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, id));
            }
        }
    }
    best.map(|(_, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(x: u32, y: u32, width: u32, ids: &[u32]) -> IdRegion {
        IdRegion { x, y, width, height: ids.len() as u32 / width, ids: ids.into() }
    }

    #[test]
    fn a_square_is_clipped_to_the_target() {
        let r = square(&PickRequest::at(1, 98, 3), (100, 100));
        assert_eq!((r.x, r.y, r.width, r.height), (0, 95, 5, 5));
        let outside = square(&PickRequest::at(150, 10, 2), (100, 100));
        assert_eq!(outside.width, 0);
    }

    /// While other threads submit (as the colour pass does beside the ID
    /// pass), whose `submit` may take our mappings' callbacks and call them
    /// after our `poll` has returned.
    #[test]
    fn mapping_waits_for_callbacks_another_thread_took() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let gpu = crate::Gpu::new_blocking(crate::Gpu::create_instance(), None).expect("this test needs a GPU adapter");
        let buffer = |usage| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 256, usage, mapped_at_creation: false })
        };
        let source = buffer(wgpu::BufferUsages::COPY_SRC);
        let done = AtomicBool::new(false);
        let missed = std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        gpu.queue.submit([]);
                    }
                });
            }
            let missed = (0..1000)
                .filter(|_| {
                    let read = buffer(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ);
                    let mut encoder = gpu.device.create_command_encoder(&Default::default());
                    encoder.copy_buffer_to_buffer(&source, 0, &read, 0, 256);
                    gpu.queue.submit([encoder.finish()]);
                    map_and_wait(&gpu.device, &[None, Some(&read)]) != [false, true]
                })
                .count();
            done.store(true, Ordering::Relaxed);
            missed
        });
        assert_eq!(missed, 0, "mappings not waited for, of 1000");
    }

    #[test]
    fn the_nearest_id_wins() {
        // 3x3 around (11, 11): 7 in a corner, 5 beside the centre.
        let r = region(10, 10, 3, &[7, 0, 0, 0, 0, 5, 0, 0, 0]);
        let request = PickRequest::at(11, 11, 1);
        assert_eq!(nearest(&r, &request), Some(5));
        assert_eq!(nearest(&region(10, 10, 3, &[0; 9]), &request), None);
        assert_eq!(r.at(10, 10), 7);
        assert_eq!(r.at(9, 10), 0);
    }
}
