//! [`ParticlePrep`]: the particles moved on the GPU, and their draws.

use std::collections::HashMap;

use glam::{Mat4, Vec3};
use okami_asset::{AssetKey, ShaderKind};
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Assets, Disabled, Entity, ParentQuery, Query};

use super::ParticleBackend;
use crate::{
    EmitterQuery, GlobalsQuery, MaterialBackend, RenderContext, SortOffsetQuery,
    draws::DrawList,
    TimeFrom,
    frame::{FRAME, FrameInfo, LONGEST_STEP},
    instancing::{SortPoint, ViewRanges, farthest_first},
    sprite::INSTANCE_SIZE,
    visibility::{VISIBLE, Visible},
};

/// The tag of [`ParticlePrep`]'s draws.
pub const PARTICLE_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::particle");

/// The most particles one emitter has at once: past it, the oldest go.
pub const MAX_PARTICLES: u32 = 65536;

/// How long after an effect that's only a burst it comes again, on the
/// renderer's clock.
const REST: f32 = 0.5;

/// `Emitter` in `step.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct EmitterUniform {
    world: [[f32; 4]; 4],
    before: [f32; 3],
    dt: f32,
    lifetime: [f32; 2],
    time: f32,
    scale: f32,
    first: u32,
    births: u32,
    burst: u32,
    capacity: u32,
    number: u32,
    entity: u32,
    seed: u32,
    pad: u32,
}

/// `Particle` (okami-asset, `content/particles/helpers.wgsl`).
const PARTICLE_SIZE: u64 = 64;

/// Gets the scene's particles (sparks, smoke, dust) ready to draw, once a
/// frame: says how many each emitter gives off, and has the GPU move them.
///
/// Per [`ParticleEmitter`]: a ring of slots in a buffer on the GPU, enough
/// for its rate and longest life. Births take the next slots (the oldest
/// particles'), so there's no list of free ones to keep. One compute pass
/// runs each effect's shader (its `start` and `update`, `step.wgsl`): it sets
/// up the newborn, moves the rest and writes each as a sprite's instance,
/// drawn with the effect's `sprite` material, oldest first; blended emitters
/// as wholes, back to front for each camera. Output `list`
/// (tag [`PARTICLE_DRAWS`]). They move by their scene's time: not at all
/// while it stands; or by the renderer's own clock
/// ([`TimeFrom::Renderer`]: a scene being edited), where an effect that is
/// only a burst comes again. Emitters whose effect or material has no backend yet wait for it.
/// So do those of a scene that isn't drawn (its root [`Disabled`]).
/// What's disabled (not its scene, itself) gives off none, and those there are stand still.
/// They aren't culled by the camera.
#[derive(Ports, Default)]
pub struct ParticlePrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = VISIBLE)]
    pub visible: In<Visible>,
    #[input]
    pub emitters: In<EmitterQuery>,
    /// Each scene's time.
    #[input]
    pub globals: In<GlobalsQuery>,
    #[input]
    pub parents: In<ParentQuery>,
    /// The scenes not drawn, by their roots.
    #[input]
    pub disabled: In<Query<(Disabled,)>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[input]
    pub systems: In<Assets<ParticleBackend>>,
    /// What's moved in the transparent pass's order.
    #[input]
    pub offsets: In<SortOffsetQuery>,
    #[output(provides = PARTICLE_DRAWS)]
    pub list: Out<DrawList>,
    /// Each emitter's particles. Only a picture: nothing of the game's.
    #[state]
    emissions: HashMap<Entity, Emission>,
    /// How many emitters there were: each one's seed. (Not its entity's
    /// index, which depends on what else the program made.)
    #[state]
    seeds: u32,
}

/// What an emitter gives off, when and for how long.
#[derive(Debug, Clone, Copy)]
struct Gives {
    rate: f32,
    burst: u32,
    lifetime: [f32; 2],
}

/// How many are born when: an emitter's bookkeeping, apart from the GPU.
#[derive(Debug, Default, PartialEq)]
struct Births {
    /// Slots there are.
    capacity: u32,
    /// The slot the next one takes (the oldest's).
    next: u32,
    /// How many were ever born (wrapping): their numbers, which their
    /// randomness comes from.
    number: u32,
    /// The part of a particle still owed by the rate.
    owed: f32,
    /// The burst was given.
    burst: bool,
    /// For how long some may still live, in seconds.
    alive: f32,
    /// For how long there have been none.
    none: f32,
}

/// A frame's births: `count` in the slots from `first`, of them `burst` at once.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Born {
    first: u32,
    count: u32,
    burst: u32,
    number: u32,
}

impl Births {
    /// The slots needed, so that none goes before its time.
    fn needed(gives: &Gives) -> u32 {
        let steady = gives.rate.max(0.0) * longest(gives);
        // (`as` keeps to what a u32 holds, whatever a file says.)
        ((steady * 1.1) as u32).saturating_add(gives.burst).saturating_add(16).clamp(64, MAX_PARTICLES).next_power_of_two()
    }

    /// Nobody born, and no time passed.
    fn pause(&self) -> Born {
        Born { first: self.next, count: 0, burst: 0, number: self.number }
    }

    fn step(&mut self, gives: &Gives, dt: f32) -> Born {
        let burst = if self.burst { 0 } else { gives.burst.min(self.capacity) };
        self.burst = true;
        self.owed += gives.rate.max(0.0) * dt;
        let steady = (self.owed as u32).min(self.capacity - burst);
        self.owed = self.owed.fract();
        let born = Born { first: self.next, count: burst + steady, burst, number: self.number };
        self.next = (self.next + born.count) % self.capacity;
        self.number = self.number.wrapping_add(born.count);
        self.alive = if born.count > 0 { longest(gives) } else { (self.alive - dt).max(0.0) };
        self.none = if self.alive > 0.0 { 0.0 } else { self.none + dt };
        born
    }

    /// The slots in order, from the oldest's: the end of the ring, its start.
    fn ring(&self) -> [std::ops::Range<u32>; 2] {
        [self.next..self.capacity, 0..self.next]
    }

    /// The same births in `capacity` slots (no fewer), the ring copied to
    /// their start from the oldest on: the next takes the slot after.
    fn moved(self, capacity: u32) -> Self {
        Self { next: self.capacity % capacity, capacity, ..self }
    }

    /// An effect that's only a burst, over for a while: the next step gives
    /// it again.
    fn repeat(&mut self, gives: &Gives) {
        if gives.rate <= 0.0 && self.none >= REST {
            self.burst = false;
        }
    }
}

/// The longest one may live.
fn longest(gives: &Gives) -> f32 {
    gives.lifetime[0].max(gives.lifetime[1]).max(0.0)
}

/// One emitter's particles, on the GPU.
struct Emission {
    /// Its effect.
    system: AssetKey,
    seed: u32,
    births: Births,
    /// Its scene's time and its place, a frame ago.
    last: Option<(f64, Vec3)>,
    uniform: wgpu::Buffer,
    particles: wgpu::Buffer,
    sprites: wgpu::Buffer,
    step: wgpu::BindGroup,
    /// The effect's settings (`struct OkamiValues`).
    values: wgpu::Buffer,
    /// The material's `struct Instance`: one, for all of them.
    params: wgpu::Buffer,
    params_group: wgpu::BindGroup,
}

impl Emission {
    fn new(context: &RenderContext, system: AssetKey, capacity: u32, params: &[u8], values: &[u8]) -> Self {
        let device = &context.gpu().device;
        let buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
        };
        // (New buffers are all 0: particles never born.)
        let storage = wgpu::BufferUsages::STORAGE;
        let copied = wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST; // `refit`
        let particles = buffer("particles", u64::from(capacity) * PARTICLE_SIZE, storage | copied);
        let sprites =
            buffer("particle instances", u64::from(capacity) * INSTANCE_SIZE, storage | wgpu::BufferUsages::VERTEX);
        let uniform = buffer(
            "particle emitter",
            size_of::<EmitterUniform>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let settings = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let values = buffer("particle settings", values.len() as u64, settings);
        let params = buffer("particle parameters", params.len() as u64, storage | wgpu::BufferUsages::COPY_DST);
        let group = |label, layout, buffers: &[&wgpu::Buffer]| {
            let entries: Vec<_> = buffers
                .iter()
                .enumerate()
                .map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries: &entries })
        };
        Self {
            system,
            seed: 0,
            births: Births { capacity, ..Births::default() },
            last: None,
            step: group("particles", &context.particles_layout, &[&uniform, &particles, &sprites, &values]),
            params_group: group("particle parameters", &context.instance_params_layout, &[&params]),
            uniform,
            particles,
            values,
            sprites,
            params,
        }
    }

    /// Whether it has the slots and the room for settings of these sizes.
    fn fits(&self, needed: u32, params: &[u8], values: &[u8]) -> bool {
        self.births.capacity >= needed && self.params.size() == params.len() as u64 && self.values.size() == values.len() as u64
    }

    /// New buffers that fit, the particles there are copied over (by
    /// `encoder`): a change of settings doesn't begin them again.
    fn refit(&mut self, context: &RenderContext, encoder: &mut wgpu::CommandEncoder, needed: u32, params: &[u8], values: &[u8]) {
        let capacity = self.births.capacity.max(needed);
        let new = Self::new(context, self.system, capacity, params, values);
        let mut to = 0;
        for slots in self.births.ring() {
            let size = slots.len() as u64 * PARTICLE_SIZE;
            if size > 0 {
                encoder.copy_buffer_to_buffer(&self.particles, u64::from(slots.start) * PARTICLE_SIZE, &new.particles, to, size);
                to += size;
            }
        }
        let births = std::mem::take(&mut self.births).moved(capacity);
        *self = Self { seed: self.seed, births, last: self.last, ..new };
    }
}

#[okami_block::block]
impl Block for ParticlePrep {
    fn process(&mut self, io: &Io) {
        let mut list = io.write(self.list);
        list.clear();
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        let emitters = io.read(self.emitters);
        let emitters = emitters.view();
        self.emissions.retain(|&entity, _| emitters.get(entity).is_some());
        if emitters.iter().next().is_none() {
            return;
        }
        let context = &frame.context;
        let gpu = context.gpu();
        let (globals, parents) = (io.read(self.globals), io.read(self.parents));
        let (materials, systems) = (io.read(self.materials), io.read(self.systems));
        let systems = systems.view();
        let (globals, parents, materials) = (globals.view(), parents.view(), materials.view());
        let visible = io.read(self.visible);
        let offsets = io.read(self.offsets);
        let offsets = offsets.view();

        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("particles") });
        let mut pass =
            encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("particles"), timestamp_writes: None });
        // Particles copied into bigger rings, before the pass moves them.
        let mut copies: Option<wgpu::CommandEncoder> = None;
        // Those to draw: blended, where, whose, in which frustums.
        let mut drawn = Vec::new();
        let (mut params, mut settings) = (Vec::new(), Vec::new());
        let disabled = io.read(self.disabled);
        let disabled = disabled.view();
        for (entity, (emitter, transform, values)) in emitters.iter() {
            // Not drawn: nothing begun either.
            if disabled.get(parents.scene_of(entity)).is_some() {
                continue;
            }
            let Some(system) = systems.get(emitter.particles.key()) else { continue };
            let Some(material) = materials.get(system.material).filter(|m| m.kind == ShaderKind::Sprite) else {
                continue;
            };
            let gives = Gives { rate: emitter.rate.unwrap_or(system.rate), burst: system.burst, lifetime: system.lifetime };
            // Both get the emitter's own, and its entity's (which may
            // change as the game goes, shown between its steps).
            let mut own = emitter.values.0.clone();
            own.extend(values.iter().flat_map(|v| v.0.iter().copied()));
            system.pack(&own, &mut settings);
            params.clear();
            material.pack_instance(&own, &mut params);
            params.resize(params.len().max(16).next_multiple_of(16), 0); // a buffer isn't empty

            let needed = Births::needed(&gives);
            let world = transform.map_or(Mat4::IDENTITY, |w| w.matrix());
            let place = world.w_axis.truncate();
            let scene = globals.get(parents.scene_of(entity)).or_else(|| globals.iter().next().map(|(_, found)| found));
            let time = scene.as_ref().map_or(0.0, |(scene, _)| frame.time(scene));
            let live = scene.is_some_and(|(scene, _)| scene.time_from == TimeFrom::Renderer);
            // Another effect: its own particles, from none.
            if self.emissions.get(&entity).is_some_and(|e| e.system != emitter.particles.key()) {
                self.emissions.remove(&entity);
            }
            let emission = self.emissions.entry(entity).or_insert_with(|| {
                let mut new = Emission::new(context, emitter.particles.key(), needed, &params, &settings);
                self.seeds = self.seeds.wrapping_add(1);
                new.seed = self.seeds;
                new
            });
            // Its rate needs more slots, or its effect has other settings now.
            if !emission.fits(needed, &params, &settings) {
                let copies = copies.get_or_insert_with(|| {
                    gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("particles kept") })
                });
                emission.refit(context, copies, needed, &params, &settings);
            }

            let (before, place_before) = emission.last.replace((time, place)).unwrap_or((time, place));
            // (Back in time, a client put right by its host: they stand still.)
            let disabled = parents.world().is_some_and(|w| w.is_disabled(entity));
            let dt = if disabled { 0.0 } else { ((time - before) as f32).clamp(0.0, LONGEST_STEP) };
            if live && !disabled {
                emission.births.repeat(&gives);
            }
            let born = if disabled { emission.births.pause() } else { emission.births.step(&gives, dt) };
            if emission.births.alive <= 0.0 {
                continue; // all gone
            }
            gpu.queue.write_buffer(&emission.params, 0, &params);
            gpu.queue.write_buffer(&emission.values, 0, &settings);
            let uniform = EmitterUniform {
                world: world.to_cols_array_2d(),
                before: place_before.to_array(),
                dt,
                lifetime: gives.lifetime,
                // Kept small: a sine of a big f32 is rough.
                time: (time % 3600.0) as f32,
                scale: world.y_axis.truncate().length(),
                first: born.first,
                births: born.count,
                burst: born.burst,
                capacity: emission.births.capacity,
                number: born.number,
                entity: crate::draws::entity_id(entity),
                seed: emission.seed,
                pad: 0,
            };
            gpu.queue.write_buffer(&emission.uniform, 0, bytemuck::bytes_of(&uniform));
            pass.set_pipeline(&system.pipeline);
            pass.set_bind_group(0, &emission.step, &[]);
            pass.set_bind_group(1, &system.tracks, &[]);
            pass.dispatch_workgroups(emission.births.capacity.div_ceil(64), 1, 1);

            let seen = visible.mask(entity) & frame.camera_frustums();
            if seen != 0 {
                let at = SortPoint { center: place, towards_camera: offsets.get(entity).map_or(0.0, |(o,)| o.towards_camera) };
                drawn.push((material.blended(), at, entity, seen, material));
            }
        }
        drop(pass);
        // Before any pass that draws them: they wait for `list`.
        gpu.queue.submit(copies.into_iter().chain([encoder]).map(wgpu::CommandEncoder::finish));

        drawn.sort_by_key(|&(blended, _, entity, ..)| (blended, entity)); // the same order every frame
        // The blended ones' draws, for each camera: where, which, its instances.
        let mut rings = Vec::new();
        for (blended, at, entity, seen, material) in drawn {
            let emission = &self.emissions[&entity];
            list.pipeline(&material.pipelines);
            list.bind_group(1, &material.bind_group);
            list.bind_group(2, &emission.params_group);
            list.vertex_buffer(0, &emission.sprites);
            // Round the ring from the oldest.
            for part in emission.births.ring() {
                let mut ranges = ViewRanges::default();
                (0..frame.frustums.len()).filter(|f| seen & (1 << f) != 0).for_each(|f| ranges.set(f, part.clone()));
                list.draw(0..6, ranges);
                if blended {
                    rings.push((at, seen, part));
                }
            }
        }
        let mut order = Vec::new();
        for frustum in frame.cameras() {
            order.clear();
            let sees = rings.iter().enumerate().filter(|(_, (_, seen, _))| seen & (1 << frustum) != 0);
            order.extend(sees.map(|(i, (at, ..))| (at.depth(frame, frustum), i)));
            order.sort_by(|a, b| farthest_first(a.0, b.0));
            for &(depth, i) in &order {
                list.blended_run(frustum, depth, i, rings[i].2.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STREAM: Gives = Gives { rate: 20.0, burst: 0, lifetime: [1.0, 2.0] };

    #[test]
    fn a_stream_keeps_its_rate_whatever_the_frame_rate() {
        let gives = Gives { rate: 50.0, ..STREAM };
        for fps in [24, 60, 144] {
            let mut births = Births { capacity: Births::needed(&gives), ..Births::default() };
            for _ in 0..fps * 2 {
                births.step(&gives, 1.0 / fps as f32);
            }
            assert!((99..=100).contains(&births.number), "{} at {fps}", births.number);
        }
    }

    #[test]
    fn a_burst_comes_once_and_is_over_after_its_life() {
        let gives = Gives { rate: 0.0, burst: 30, lifetime: [0.2, 0.5] };
        let mut births = Births { capacity: 64, next: 50, ..Births::default() };
        // Even in a frame that takes no time; round the end of the ring.
        assert_eq!(births.step(&gives, 0.0), Born { first: 50, count: 30, burst: 30, number: 0 });
        assert_eq!((births.next, births.alive), (16, 0.5));
        assert_eq!(births.step(&gives, 0.1).count, 0);
        for _ in 0..5 {
            births.step(&gives, 0.1);
        }
        assert_eq!(births.alive, 0.0);
    }

    #[test]
    fn a_bigger_ring_goes_on_after_the_newest() {
        let births = Births { capacity: 64, next: 10, number: 74, owed: 0.5, burst: true, alive: 1.0, none: 0.0 };
        assert_eq!(births.ring(), [10..64, 0..10], "the oldest first");
        let mut births = births.moved(128);
        assert_eq!((births.next, births.capacity, births.number, births.burst), (64, 128, 74, true));
        // Not begun again: no burst, what was owed still is.
        let born = births.step(&Gives { rate: 10.0, burst: 5, ..STREAM }, 0.05);
        assert_eq!(born, Born { first: 64, count: 1, burst: 0, number: 74 });
        // As many slots (only the settings' size changed): round to the oldest.
        assert_eq!(Births { capacity: 64, next: 10, ..Births::default() }.moved(64).next, 0);
    }

    #[test]
    fn a_burst_looked_at_comes_again() {
        let gives = Gives { rate: 0.0, burst: 30, lifetime: [0.2, 0.5] };
        let bursts = |gives: &Gives| {
            let mut births = Births { capacity: 64, ..Births::default() };
            let step = |_| {
                births.repeat(gives);
                births.step(gives, 0.1).burst
            };
            (0..25).map(step).filter(|&n| n > 0).count()
        };
        // Half a second of life, half of rest.
        assert_eq!(bursts(&gives), 3);
        assert_eq!(bursts(&Gives { rate: 5.0, ..gives }), 1, "one that streams too doesn't");
    }

    #[test]
    fn whatever_a_file_says_the_slots_are_enough_or_the_most() {
        let needed = |rate, burst, life| Births::needed(&Gives { rate, burst, lifetime: [0.0, life] });
        assert_eq!(needed(0.0, 0, 1.0), 64);
        assert!(needed(1000.0, 0, 2.0) >= 2000);
        for (rate, burst, life) in [(f32::MAX, 0, 1.0), (1.0, u32::MAX, 1.0), (1.0, 0, f32::INFINITY)] {
            assert_eq!(needed(rate, burst, life), MAX_PARTICLES);
        }
        assert_eq!(needed(f32::NAN, 0, f32::NAN), 64);
        assert_eq!(needed(-5.0, 0, -1.0), 64);
        // More than it holds in a frame: as many as there are slots.
        let gives = Gives { rate: 1e9, burst: 100, ..STREAM };
        assert_eq!(Births { capacity: 64, ..Births::default() }.step(&gives, 0.1).count, 64);
    }
}
