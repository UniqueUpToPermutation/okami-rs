//! [`ParticlePrep`]: the particles moved on the GPU, and their draws.

use std::collections::HashMap;

use glam::{Mat4, Vec3};
use okami_asset::ShaderKind;
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Assets, Entity, ParentQuery};

use super::ParticleEmitter;
use crate::{
    EmitterQuery, GlobalsQuery, MaterialBackend, RenderContext,
    draws::DrawList,
    frame::{FRAME, FrameInfo},
    instancing::ViewRanges,
    sprite::INSTANCE_SIZE,
    visibility::{VISIBLE, Visible},
};

/// The tag of [`ParticlePrep`]'s draws.
pub const PARTICLE_DRAWS: Tag<DrawList> = Tag::named("okami_visual::render::draws::particle");

/// The most particles one emitter has at once: past it, the oldest go.
pub const MAX_PARTICLES: u32 = 65536;

/// The longest a frame moves them, in seconds: after a pause they go on,
/// instead of leaping.
const LONGEST_STEP: f32 = 0.1;

/// `Emitter` in `step.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct EmitterUniform {
    world: [[f32; 4]; 4],
    before: [f32; 3],
    dt: f32,
    gravity: [f32; 3],
    time: f32,
    color: [f32; 4],
    end_color: [f32; 4],
    lifetime: [f32; 2],
    speed: [f32; 2],
    size: [f32; 2],
    cos_spread: f32,
    radius: f32,
    drag: f32,
    turbulence: f32,
    turbulence_scale: f32,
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

/// `Particle` in `step.wgsl`.
const PARTICLE_SIZE: u64 = 32;

/// Gets the scene's particles (sparks, smoke, dust) ready to draw, once a
/// frame: says how many each emitter gives off, and has the GPU move them.
///
/// Per [`ParticleEmitter`]: a ring of slots in a buffer on the GPU, enough
/// for its rate and longest life. Births take the next slots (the oldest
/// particles'), so there's no list of free ones to keep. One compute pass
/// (`step.wgsl`) sets up the newborn, moves the rest and writes each as a
/// sprite's instance, drawn with the emitter's `sprite` material, oldest
/// first; the emitters blended ones last, back to front. Output `list`
/// (tag [`PARTICLE_DRAWS`]). They move by their scene's time: not at all
/// while it stands. Emitters whose material has no backend yet wait for it.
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
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[output(provides = PARTICLE_DRAWS)]
    pub list: Out<DrawList>,
    #[state]
    pipeline: Option<Pipeline>,
    /// Each emitter's particles. Only a picture: nothing of the game's.
    #[state]
    emissions: HashMap<Entity, Emission>,
    /// How many emitters there were: each one's seed. (Not its entity's
    /// index, which depends on what else the program made.)
    #[state]
    seeds: u32,
}

struct Pipeline {
    layout: wgpu::BindGroupLayout,
    step: wgpu::ComputePipeline,
}

impl Pipeline {
    fn new(device: &wgpu::Device) -> Self {
        let buffer = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let written = wgpu::BufferBindingType::Storage { read_only: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particles"),
            entries: &[buffer(0, wgpu::BufferBindingType::Uniform), buffer(1, written), buffer(2, written)],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particles"),
            source: wgpu::ShaderSource::Wgsl(include_str!("step.wgsl").into()),
        });
        let step = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("particles"),
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("particles"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            })),
            module: &module,
            entry_point: Some("step_particles"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { layout, step }
    }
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
    /// The slots `emitter` needs, so that none goes before its time.
    fn needed(emitter: &ParticleEmitter) -> u32 {
        let steady = emitter.rate.max(0.0) * longest(emitter);
        // (`as` keeps to what a u32 holds, whatever a file says.)
        ((steady * 1.1) as u32).saturating_add(emitter.burst).saturating_add(16).clamp(64, MAX_PARTICLES).next_power_of_two()
    }

    fn step(&mut self, emitter: &ParticleEmitter, dt: f32) -> Born {
        let burst = if self.burst { 0 } else { emitter.burst.min(self.capacity) };
        self.burst = true;
        self.owed += emitter.rate.max(0.0) * dt;
        let steady = (self.owed as u32).min(self.capacity - burst);
        self.owed = self.owed.fract();
        let born = Born { first: self.next, count: burst + steady, burst, number: self.number };
        self.next = (self.next + born.count) % self.capacity;
        self.number = self.number.wrapping_add(born.count);
        self.alive = if born.count > 0 { longest(emitter) } else { (self.alive - dt).max(0.0) };
        born
    }
}

/// The longest one of `emitter`'s may live.
fn longest(emitter: &ParticleEmitter) -> f32 {
    emitter.lifetime[0].max(emitter.lifetime[1]).max(0.0)
}

/// One emitter's particles, on the GPU.
struct Emission {
    seed: u32,
    births: Births,
    /// Its scene's time and its place, a frame ago.
    last: Option<(f64, Vec3)>,
    uniform: wgpu::Buffer,
    sprites: wgpu::Buffer,
    step: wgpu::BindGroup,
    /// The material's `struct Instance`: one, for all of them.
    params: wgpu::Buffer,
    params_group: wgpu::BindGroup,
}

impl Emission {
    fn new(context: &RenderContext, pipeline: &Pipeline, capacity: u32, params: &[u8]) -> Self {
        let device = &context.gpu().device;
        let buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
        };
        // (New buffers are all 0: particles never born.)
        let storage = wgpu::BufferUsages::STORAGE;
        let particles = buffer("particles", u64::from(capacity) * PARTICLE_SIZE, storage);
        let sprites =
            buffer("particle instances", u64::from(capacity) * INSTANCE_SIZE, storage | wgpu::BufferUsages::VERTEX);
        let uniform = buffer(
            "particle emitter",
            size_of::<EmitterUniform>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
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
            seed: 0,
            births: Births { capacity, ..Births::default() },
            last: None,
            step: group("particles", &pipeline.layout, &[&uniform, &particles, &sprites]),
            params_group: group("particle parameters", &context.instance_params_layout, &[&params]),
            uniform,
            sprites,
            params,
        }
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
        let pipeline = self.pipeline.get_or_insert_with(|| Pipeline::new(&gpu.device));
        let (globals, parents, materials) = (io.read(self.globals), io.read(self.parents), io.read(self.materials));
        let (globals, parents, materials) = (globals.view(), parents.view(), materials.view());
        let visible = io.read(self.visible);

        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("particles") });
        let mut pass =
            encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("particles"), timestamp_writes: None });
        pass.set_pipeline(&pipeline.step);
        // Those to draw: blended, how far away, whose, in which frustums.
        let mut drawn = Vec::new();
        let mut params = Vec::new();
        for (entity, (emitter, transform, values)) in emitters.iter() {
            let Some(material) = materials.get(emitter.material.key()).filter(|m| m.kind == ShaderKind::Sprite) else {
                continue;
            };
            params.clear();
            material.pack_instance(values.as_ref().map_or(&[][..], |v| &v.0[..]), &mut params);
            params.resize(params.len().max(16).next_multiple_of(16), 0); // a buffer isn't empty

            // More slots, or another material's parameters: begun again (its burst isn't given twice).
            let needed = Births::needed(emitter);
            let fits = |e: &Emission| e.births.capacity >= needed && e.params.size() == params.len() as u64;
            let mut begun = None;
            if let Some(old) = self.emissions.get(&entity).filter(|e| !fits(e)) {
                begun = Some((old.seed, old.births.burst, old.births.number, old.last));
                self.emissions.remove(&entity);
            }
            let emission = self.emissions.entry(entity).or_insert_with(|| {
                let mut new = Emission::new(context, pipeline, needed, &params);
                match begun {
                    Some((seed, burst, number, last)) => {
                        (new.seed, new.births.burst, new.births.number, new.last) = (seed, burst, number, last);
                    }
                    None => {
                        self.seeds = self.seeds.wrapping_add(1);
                        new.seed = self.seeds;
                    }
                }
                new
            });

            let world = transform.map_or(Mat4::IDENTITY, |w| w.matrix());
            let place = world.w_axis.truncate();
            let scene = globals.get(parents.scene_of(entity)).or_else(|| globals.iter().next().map(|(_, found)| found));
            let time = scene.map_or(0.0, |(scene, _)| scene.time);
            let (before, place_before) = emission.last.replace((time, place)).unwrap_or((time, place));
            // (Back in time, a client put right by its host: they stand still.)
            let dt = ((time - before) as f32).clamp(0.0, LONGEST_STEP);
            let born = emission.births.step(emitter, dt);
            if emission.births.alive <= 0.0 {
                continue; // all gone
            }
            gpu.queue.write_buffer(&emission.params, 0, &params);
            let uniform = EmitterUniform {
                world: world.to_cols_array_2d(),
                before: place_before.to_array(),
                dt,
                gravity: emitter.gravity.to_array(),
                // Kept small: a sine of a big f32 is rough.
                time: (time % 3600.0) as f32,
                color: emitter.color.to_array(),
                end_color: emitter.end_color.to_array(),
                lifetime: emitter.lifetime,
                speed: emitter.speed,
                size: emitter.size,
                cos_spread: emitter.spread.clamp(0.0, 180.0).to_radians().cos(),
                radius: emitter.radius,
                drag: emitter.drag,
                turbulence: emitter.turbulence,
                turbulence_scale: emitter.turbulence_scale,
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
            pass.set_bind_group(0, &emission.step, &[]);
            pass.dispatch_workgroups(emission.births.capacity.div_ceil(64), 1, 1);

            let seen = visible.mask(entity) & frame.camera_frustums();
            if seen != 0 {
                let camera = frame.views[frame.frustums[seen.trailing_zeros() as usize].view].view;
                drawn.push((material.blended(), camera.transform_point3(place).z, entity, seen, material));
            }
        }
        drop(pass);
        // Before any pass that draws them: they wait for `list`.
        gpu.queue.submit([encoder.finish()]);

        // Opaque ones, then the blended, the farthest (lowest z) first.
        drawn.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        for (_, _, entity, seen, material) in drawn {
            let emission = &self.emissions[&entity];
            list.pipeline(&material.pipelines);
            list.bind_group(1, &material.bind_group);
            list.bind_group(2, &emission.params_group);
            list.vertex_buffer(0, &emission.sprites);
            // Round the ring from the oldest.
            let Births { next, capacity, .. } = emission.births;
            for part in [next..capacity, 0..next] {
                let mut ranges = ViewRanges::default();
                (0..frame.frustums.len()).filter(|f| seen & (1 << f) != 0).for_each(|f| ranges.set(f, part.clone()));
                list.draw(0..6, ranges);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_asset::{ContentPort, Material, Registry};

    fn emitter() -> ParticleEmitter {
        let registry = Registry::new();
        let port = ContentPort::<Material>::from_fn(|_| {});
        ParticleEmitter::new(registry.load(&port, "a.material"))
    }

    #[test]
    fn a_stream_keeps_its_rate_whatever_the_frame_rate() {
        let emitter = ParticleEmitter { rate: 50.0, ..emitter() };
        for fps in [24, 60, 144] {
            let mut births = Births { capacity: Births::needed(&emitter), ..Births::default() };
            for _ in 0..fps * 2 {
                births.step(&emitter, 1.0 / fps as f32);
            }
            assert!((99..=100).contains(&births.number), "{} at {fps}", births.number);
        }
    }

    #[test]
    fn a_burst_comes_once_and_is_over_after_its_life() {
        let emitter = ParticleEmitter { rate: 0.0, burst: 30, lifetime: [0.2, 0.5], ..emitter() };
        let mut births = Births { capacity: 64, next: 50, ..Births::default() };
        // Even in a frame that takes no time; round the end of the ring.
        assert_eq!(births.step(&emitter, 0.0), Born { first: 50, count: 30, burst: 30, number: 0 });
        assert_eq!((births.next, births.alive), (16, 0.5));
        assert_eq!(births.step(&emitter, 0.1).count, 0);
        for _ in 0..5 {
            births.step(&emitter, 0.1);
        }
        assert_eq!(births.alive, 0.0);
    }

    #[test]
    fn whatever_a_file_says_the_slots_are_enough_or_the_most() {
        let needed = |rate, burst, life| Births::needed(&ParticleEmitter { rate, burst, lifetime: [0.0, life], ..emitter() });
        assert_eq!(needed(0.0, 0, 1.0), 64);
        assert!(needed(1000.0, 0, 2.0) >= 2000);
        for (rate, burst, life) in [(f32::MAX, 0, 1.0), (1.0, u32::MAX, 1.0), (1.0, 0, f32::INFINITY)] {
            assert_eq!(needed(rate, burst, life), MAX_PARTICLES);
        }
        assert_eq!(needed(f32::NAN, 0, f32::NAN), 64);
        assert_eq!(needed(-5.0, 0, -1.0), 64);
        // More than it holds in a frame: as many as there are slots.
        let emitter = ParticleEmitter { rate: 1e9, burst: 100, ..emitter() };
        assert_eq!(Births { capacity: 64, ..Births::default() }.step(&emitter, 0.1).count, 64);
    }
}
