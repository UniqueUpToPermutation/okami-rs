//! [`ParticleBackend`]: an effect's compute shader on the GPU.

use std::sync::Arc;

use okami_asset::{AssetKey, ParticleSystemData};
use okami_ecs::Component;
use wgpu::util::DeviceExt;

use crate::{
    RenderContext, RenderError,
    params::{ParamLayout, ParamName, ParamValue},
    shader,
};

/// A particle system on the GPU: the compute pipeline of its functions and
/// `step.wgsl`, and what packing its settings needs. Made by
/// [`GpuUploader`](crate::GpuUploader).
#[derive(Debug, Clone)]
pub struct ParticleBackend {
    /// What draws them.
    pub material: AssetKey,
    pub rate: f32,
    pub burst: u32,
    pub lifetime: [f32; 2],
    pub(super) pipeline: wgpu::ComputePipeline,
    /// Its tracks (group 1): the effect's, the same for every emitter.
    pub(super) tracks: wgpu::BindGroup,
    /// Its `struct OkamiValues`.
    layout: Arc<ParamLayout>,
    default_bytes: Arc<Vec<u8>>,
    /// Setting → its field.
    names: Arc<Vec<(ParamName, ParamName)>>,
}

impl Component for ParticleBackend {}

impl ParticleBackend {
    /// An emitter's settings: the defaults, overwritten by `values`.
    pub(super) fn pack(&self, values: &[(ParamName, ParamValue)], out: &mut Vec<u8>) {
        out.clone_from(&self.default_bytes);
        for (name, value) in values {
            if let Some((_, field)) = self.names.iter().find(|(n, _)| n == name) {
                self.layout.write(out, *field, value);
            }
        }
    }
}

/// The compute shader of an effect whose functions are `source`.
fn compose(source: &str) -> String {
    format!("{source}{}", include_str!("step.wgsl"))
}

pub(crate) fn particle_backend(ctx: &RenderContext, label: &str, data: &ParticleSystemData) -> Result<ParticleBackend, RenderError> {
    let source = compose(&data.source);
    let layout = ParamLayout::reflect(&source, 0, 3)
        .map_err(|message| RenderError::ShaderParams { label: label.to_owned(), message })?;
    #[cfg(target_arch = "wasm32")]
    shader::check_source(label, &source)?;
    let device = &ctx.gpu().device;
    let pipeline = shader::capture_errors(device, label, || {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.as_str().into()),
        });
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("particles"),
                bind_group_layouts: &[Some(&ctx.particles_layout), Some(&ctx.particle_tracks_layout)],
                immediate_size: 0,
            })),
            module: &module,
            entry_point: Some("step_particles"),
            compilation_options: Default::default(),
            cache: None,
        })
    })?;
    let mut default_bytes = vec![0; (layout.size as usize).next_multiple_of(16).max(16)];
    let mut names = Vec::new();
    for (name, field, value) in &data.values {
        let field = ParamName::intern(field);
        layout.write(&mut default_bytes, field, &ParamValue::from(*value));
        names.push((ParamName::intern(name), field));
    }
    Ok(ParticleBackend {
        material: data.material,
        rate: data.rate,
        burst: data.burst,
        lifetime: data.lifetime,
        pipeline,
        tracks: tracks_group(ctx, &data.tracks),
        layout: Arc::new(layout),
        default_bytes: Arc::new(default_bytes),
        names: Arc::new(names),
    })
}

/// `tracks` for the shader (group 1).
fn tracks_group(ctx: &RenderContext, tracks: &[[f32; 4]]) -> wgpu::BindGroup {
    let device = &ctx.gpu().device;
    let none = [[0.0f32; 4]]; // a buffer isn't empty
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("particle tracks"),
        contents: bytemuck::cast_slice(if tracks.is_empty() { &none } else { tracks }),
        usage: wgpu::BufferUsages::STORAGE,
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("particle tracks"),
        layout: &ctx.particle_tracks_layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
    })
}

#[cfg(test)]
mod tests {
    use okami_asset::graph::{FunctionSource, FunctionText, ParticlesOutput, compile_particles};

    struct EngineOnly;
    impl FunctionSource for EngineOnly {
        fn read(&self, path: &str) -> Result<FunctionText, String> {
            Err(format!("no {path}"))
        }
    }

    /// What the build makes and `step.wgsl` go together, as the GPU's
    /// compiler sees them.
    #[test]
    fn the_engines_effect_makes_a_shader() {
        let made = compile_particles(&ParticlesOutput::default(), &[], &EngineOnly).unwrap();
        let source = super::compose(&made.wgsl);
        crate::shader::check_source("particles", &source).unwrap();
        let layout = crate::params::ParamLayout::reflect(&source, 0, 3).unwrap();
        assert_eq!(layout.infos().len(), made.values.len());
    }

    /// Said, not a panic (GpuUploader logs it and keeps the last good one).
    #[test]
    fn a_broken_effect_is_an_error() {
        use crate::{Gpu, RenderContext};
        let gpu = Gpu::new_blocking(Gpu::create_instance(), None).expect("this test needs a GPU adapter");
        let ctx = RenderContext::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
        let made = compile_particles(&ParticlesOutput::default(), &[], &EngineOnly).unwrap();
        let material = okami_asset::Registry::new()
            .load(&okami_asset::ContentPort::<okami_asset::Material>::from_fn(|_| {}), "a.material")
            .key();
        let data = |source: String| okami_asset::ParticleSystemData { source, material, rate: 1.0, burst: 0, lifetime: [1.0, 1.0], values: Vec::new(), tracks: Vec::new() };
        super::particle_backend(&ctx, "good", &data(made.wgsl.clone())).unwrap();
        for broken in ["not wgsl".to_owned(), made.wgsl.replace("fn okami_update(", "fn okami_other(")] {
            assert!(super::particle_backend(&ctx, "broken", &data(broken)).is_err());
        }
    }
}
