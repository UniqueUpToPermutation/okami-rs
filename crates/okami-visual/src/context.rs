//! [`RenderContext`]: what every render block shares once the GPU is open:
//! the GPU, the target's formats, and the bind group and pipeline layouts
//! (GpuUploader builds pipelines with them, the passes bind against them, so
//! they must be the same objects).

use crate::terrain::{LayerArrays, Paint};
use std::sync::Arc;

use okami_asset::{ShaderKind, TextureFilter};
use glam::Mat4;
use wgpu::util::DeviceExt;

use crate::Gpu;

/// The depth buffer's format (one depth buffer, shared by every pass).
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The format the scene is drawn in: linear light, past 1.0 where it's
/// bright. [`TonemapPass`](crate::TonemapPass) turns it into the target's.
pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Number of texture slots in a material (`texture0`..`texture3`).
pub const MAX_TEXTURES: usize = 4;

/// Bind groups by number, per kind (see each kind's `PRELUDE`):
/// 0 globals, 1 material; then, for meshes and sprites, 2 instance params;
/// for skinned meshes, 2 joints and 3 instance params; for terrain, 2 its
/// place and heightmap and 3 instance params; for text, 2 the
/// font and 3 instance params; for an effect (`post`), 2 the picture and 3
/// its own values. The sky has only 0 and 1.
pub(crate) const MATERIAL_GROUP: u32 = 1;

/// Shared by the render blocks (cheap to clone: an `Arc`). Made by the
/// [`Target`](crate::Target) block when the GPU arrives, and handed to the
/// others on its `context` output.
#[derive(Clone)]
pub struct RenderContext(Arc<Inner>);

/// What a [`RenderContext`] holds. Public only so `RenderContext` can
/// deref to it; its fields are the crate's.
#[doc(hidden)]
pub struct Inner {
    pub(crate) gpu: Gpu,
    /// The format the passes draw in ([`HDR_FORMAT`]): every material
    /// pipeline is built for it.
    pub(crate) color_format: wgpu::TextureFormat,
    /// The target's colour format (the window surface's, or the offscreen
    /// texture's): only [`TonemapPass`](crate::TonemapPass) and
    /// [`Present`](crate::Present) write it.
    pub(crate) output_format: wgpu::TextureFormat,
    pub(crate) depth_format: wgpu::TextureFormat,
    /// How many samples a pixel of the picture (and its depth) can have.
    pub(crate) sample_counts: crate::antialiasing::SampleCounts,
    /// `@group(0)`: the frame's globals.
    pub(crate) globals_layout: wgpu::BindGroupLayout,
    /// `@group(1)`: a material's uniform buffer, textures and their samplers.
    pub(crate) material_layout: wgpu::BindGroupLayout,
    /// A storage buffer segment of `struct Instance` blocks.
    pub(crate) instance_params_layout: wgpu::BindGroupLayout,
    /// Skinning matrices (skinned meshes).
    pub(crate) joints_layout: wgpu::BindGroupLayout,
    /// A font's atlas, sampler and info (text).
    pub(crate) font_layout: wgpu::BindGroupLayout,
    /// The picture so far, a sampler and its depth (post effects).
    pub(crate) picture_layout: wgpu::BindGroupLayout,
    /// A terrain's place, its heights, their slopes and a sampler for those.
    pub(crate) terrain_layout: wgpu::BindGroupLayout,
    /// Filters slopes; clamped at the edge.
    pub(crate) slope_sampler: wgpu::Sampler,
    /// A terrain's layers': repeating, seen at a slant.
    pub(crate) layer_sampler: wgpu::Sampler,
    /// Those of a terrain's material without any.
    pub(crate) no_layers: Arc<LayerArrays>,
    /// What's bound where a terrain isn't painted: its numbers and weights.
    pub(crate) no_paint: [wgpu::TextureView; 2],
    /// What moving particles binds: the emitter, its particles, their
    /// sprites, the effect's settings (`particles/step.wgsl`).
    pub(crate) particles_layout: wgpu::BindGroupLayout,
    /// And its effect's tracks (`okami_tracks`).
    pub(crate) particle_tracks_layout: wgpu::BindGroupLayout,
    /// The materials' samplers, which all of them share: smooth, sharp
    /// ([`sampler`](Self::sampler)).
    pub(crate) material_sampler: wgpu::Sampler,
    pub(crate) sharp_sampler: wgpu::Sampler,
    pub(crate) font_sampler: wgpu::Sampler,
    /// A comparison sampler for the shadow map.
    pub(crate) shadow_sampler: wgpu::Sampler,
    /// A 1×1 depth texture in the shadow map's place, for the shadow pass's
    /// own group 0 (a texture can't be drawn into and read in one pass).
    pub(crate) no_shadow_map: wgpu::TextureView,
    /// A 1×1 texture in the occlusion's place, for views and passes without.
    pub(crate) no_occlusion: wgpu::TextureView,
    /// The environment BRDF table (`okami_env_brdf`, group 0) and its
    /// sampler (filtering, clamped).
    pub(crate) env_brdf: wgpu::TextureView,
    pub(crate) env_brdf_sampler: wgpu::Sampler,
    /// Fills a material's empty texture slots.
    pub(crate) white: wgpu::TextureView,
    /// Stands in for a texture that failed to load: magenta and black
    /// squares, impossible to miss (assets.md A14).
    pub(crate) checker: wgpu::TextureView,
    /// Per kind, in [`ShaderKind::ALL`] order.
    pipeline_layouts: [wgpu::PipelineLayout; ShaderKind::ALL.len()],
}

impl std::ops::Deref for RenderContext {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl std::fmt::Debug for RenderContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderContext").field("color_format", &self.color_format).finish_non_exhaustive()
    }
}

/// CPU mirror of `Globals` in [`GLOBALS_WGSL`](crate::GLOBALS_WGSL).
/// `#[repr(C)]` + `Pod` lets bytemuck hand it to the GPU as raw bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct GlobalsUniform {
    pub view_proj: [[f32; 4]; 4],
    pub inv_view_proj: [[f32; 4]; 4],
    pub view: [[f32; 4]; 4],
    pub camera_position: [f32; 4],
    pub resolution: [f32; 2],
    pub time: f32,
    pub delta_time: f32,
}

impl RenderContext {
    /// The shared sampler for a material's texture with `filter`.
    pub(crate) fn sampler(&self, filter: TextureFilter) -> &wgpu::Sampler {
        match filter {
            TextureFilter::Linear => &self.material_sampler,
            TextureFilter::Nearest => &self.sharp_sampler,
        }
    }

    /// Everything shared, for drawing into targets of `output_format`.
    pub fn new(gpu: Gpu, output_format: wgpu::TextureFormat) -> Self {
        let device = &gpu.device;
        let uniform = |binding, visibility, size: Option<wgpu::BufferSize>| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: size,
            },
            count: None,
        };
        let storage = |visibility, size: Option<wgpu::BufferSize>| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: size,
            },
            count: None,
        };
        let texture = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries })
        };
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let fragment = wgpu::ShaderStages::FRAGMENT;

        let globals_layout = layout(
            "okami globals layout",
            &[
                uniform(0, both, wgpu::BufferSize::new(size_of::<GlobalsUniform>() as u64)),
                uniform(1, both, wgpu::BufferSize::new(size_of::<crate::light::LightsUniform>() as u64)),
                uniform(2, both, wgpu::BufferSize::new(size_of::<crate::shadow::ShadowUniform>() as u64)),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: both,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: both,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                texture(5, both),
                sampler(6, both),
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: both,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        );
        let material_layout = layout(
            "material layout",
            &[
                // Sized by each shader's `struct Material`.
                uniform(0, both, None),
                sampler(1, both),
                texture(2, both),
                texture(3, both),
                texture(4, both),
                texture(5, both),
                sampler(6, both),
                sampler(7, both),
                sampler(8, both),
            ],
        );
        // Differs per shader: sized by its `struct Instance`.
        let instance_params_layout = layout("instance params layout", &[storage(both, None)]);
        let joints_layout = layout(
            "skinned joints layout",
            &[storage(wgpu::ShaderStages::VERTEX, wgpu::BufferSize::new(size_of::<Mat4>() as u64))],
        );
        let font_layout = layout("font layout", &[texture(0, fragment), sampler(1, fragment), uniform(2, fragment, None)]);

        let picture_layout = layout(
            "picture layout",
            &[
                texture(0, fragment),
                sampler(1, fragment),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        );

        let fragment = wgpu::ShaderStages::FRAGMENT;
        let array = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let terrain_layout = layout(
            "terrain layout",
            &[
                uniform(0, both, None),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                texture(2, both),
                sampler(3, both),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                texture(5, fragment),
                sampler(6, fragment),
                array(7),
                array(8),
                array(9),
                uniform(10, fragment, None),
            ],
        );

        let compute = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let written = wgpu::BufferBindingType::Storage { read_only: false };
        let given = wgpu::BufferBindingType::Uniform;
        let particles_layout =
            layout("particles layout", &[compute(0, given), compute(1, written), compute(2, written), compute(3, given)]);
        let particle_tracks_layout =
            layout("particle tracks layout", &[compute(0, wgpu::BufferBindingType::Storage { read_only: true })]);

        let material_sampler = |label, magnified| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: magnified,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        };
        let sharp_sampler = material_sampler("material sampler (nearest)", wgpu::FilterMode::Nearest);
        let material_sampler = material_sampler("material sampler", wgpu::FilterMode::Linear);
        let font_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("font sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default() // clamp to edge
        });

        let layer_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("terrain layer sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let no_layers = Arc::new(LayerArrays::new(&gpu, &[], |_| None));
        let no_paint = Paint::none(&gpu);
        let slope_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("terrain slope sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default() // clamp to edge
        });

        // Compares a depth against the shadow map's, filtering the four
        // nearest answers (soft edges); outside it, clamped.
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        // Bound where the shadow map can't be: while it's drawn.
        let no_shadow_map = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no shadow map"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::shadow::SHADOW_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });

        let no_occlusion = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no occlusion"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::occlusion::OCCLUSION_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());

        // Checked in, compiled in: uploaded once, here.
        let size = okami_asset::env_brdf::SIZE as u32;
        let env_brdf = device
            .create_texture_with_data(
                &gpu.queue,
                &wgpu::TextureDescriptor {
                    label: Some("environment BRDF table"),
                    size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rg16Float,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                okami_asset::env_brdf::bytes(),
            )
            .create_view(&Default::default());
        let env_brdf_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("environment BRDF sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default() // clamp to edge
        });

        let white = solid_texture(&gpu, "white", 1, |_, _| [255, 255, 255, 255]);
        let checker = solid_texture(&gpu, "failed texture", 8, |x, y| {
            if (x / 4 + y / 4) % 2 == 0 { [255, 0, 255, 255] } else { [0, 0, 0, 255] }
        });

        let pipeline_layouts = ShaderKind::ALL.map(|kind| {
            let mut groups = vec![Some(&globals_layout), Some(&material_layout)];
            match kind {
                ShaderKind::Sky => {}
                ShaderKind::Mesh | ShaderKind::Sprite => groups.push(Some(&instance_params_layout)),
                ShaderKind::Skinned => groups.extend([Some(&joints_layout), Some(&instance_params_layout)]),
                ShaderKind::Text => groups.extend([Some(&font_layout), Some(&instance_params_layout)]),
                ShaderKind::Terrain => groups.extend([Some(&terrain_layout), Some(&instance_params_layout)]),
                ShaderKind::Post => groups.extend([Some(&picture_layout), Some(&instance_params_layout)]),
            }
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(kind.name()),
                bind_group_layouts: &groups,
                immediate_size: 0,
            })
        });

        let sample_counts = crate::antialiasing::SampleCounts::of(&gpu, [HDR_FORMAT, DEPTH_FORMAT]);
        Self(Arc::new(Inner {
            gpu,
            color_format: HDR_FORMAT,
            output_format,
            depth_format: DEPTH_FORMAT,
            sample_counts,
            globals_layout,
            material_layout,
            instance_params_layout,
            joints_layout,
            font_layout,
            picture_layout,
            terrain_layout,
            slope_sampler,
            layer_sampler,
            no_layers,
            no_paint,
            particles_layout,
            particle_tracks_layout,
            material_sampler,
            sharp_sampler,
            font_sampler,
            shadow_sampler,
            no_shadow_map,
            no_occlusion,
            env_brdf,
            env_brdf_sampler,
            white,
            checker,
            pipeline_layouts,
        }))
    }

    pub fn gpu(&self) -> &Gpu {
        &self.0.gpu
    }

    /// The format the passes draw in ([`HDR_FORMAT`]).
    pub fn color_format(&self) -> wgpu::TextureFormat {
        self.0.color_format
    }

    /// The target's format, which [`TonemapPass`](crate::TonemapPass) or [`Present`](crate::Present) writes.
    pub fn output_format(&self) -> wgpu::TextureFormat {
        self.0.output_format
    }

    /// The pipeline layout of shaders of `kind`.
    pub(crate) fn pipeline_layout(&self, kind: ShaderKind) -> &wgpu::PipelineLayout {
        let index = ShaderKind::ALL.iter().position(|k| *k == kind).expect("ALL lists every kind");
        &self.0.pipeline_layouts[index]
    }
}

/// A small sRGB texture, `size`×`size`, from a function of its texel.
fn solid_texture(gpu: &Gpu, label: &str, size: u32, texel: impl Fn(u32, u32) -> [u8; 4]) -> wgpu::TextureView {
    let pixels: Vec<u8> = (0..size * size).flat_map(|i| texel(i % size, i / size)).collect();
    let texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &pixels,
    );
    texture.create_view(&Default::default())
}
