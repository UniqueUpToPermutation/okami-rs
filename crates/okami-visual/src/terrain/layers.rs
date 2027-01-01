//! What a terrain's painted ground is drawn with (docs/design/terrain-brushes.md §5): its
//! material's layers ([`LayerArrays`]), and how much of each is where ([`Paint`]).

use okami_asset::{GroundLayerData, MAX_LAYERS, WEIGHTS_SIDE, Weights};
use glam::UVec2;
use wgpu::util::DeviceExt;

use crate::{Gpu, backend::TextureBackend};

/// A material's layers' textures, one array of textures a sort (colours, normals,
/// surfaces), a layer's each at its place in the list. A material without layers has one, white.
#[derive(Debug, Clone)]
pub(crate) struct LayerArrays {
    pub names: Vec<String>,
    pub views: [wgpu::TextureView; 3],
    /// How far each goes before it repeats.
    pub scales: wgpu::Buffer,
}

/// Where a layer has no texture of its own: of each sort.
const PLAIN: [[u8; 4]; 3] = [[255; 4], [128, 128, 255, 255], [230, 255, 128, 255]];
/// In place of one that can't be there.
const MISSING: [u8; 4] = [255, 0, 255, 255];

const FORMATS: [(&str, wgpu::TextureFormat); 3] = [
    ("color", wgpu::TextureFormat::Rgba8UnormSrgb),
    ("normal", wgpu::TextureFormat::Rgba8Unorm),
    ("surface", wgpu::TextureFormat::Rgba8Unorm),
];

impl LayerArrays {
    /// Of `layers`, each's textures given by `texture`. What can't be used is said, and magenta.
    pub fn new(gpu: &Gpu, layers: &[GroundLayerData], texture: impl Fn(okami_asset::AssetKey) -> Option<TextureBackend>) -> Self {
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami ground layers") });
        let views = std::array::from_fn(|sort| {
            let (what, format) = FORMATS[sort];
            let found: Vec<Option<TextureBackend>> = layers.iter().map(|l| l.textures[sort].and_then(&texture)).collect();
            // All as the first that loaded.
            let first = found.iter().flatten().find(|t| !t.failed && t.view.texture().format() == format).map(|t| t.view.texture().clone());
            let (size, mips) = first.map_or((UVec2::ONE, 1), |t| (UVec2::new(t.width(), t.height()), t.mip_level_count()));
            let array = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(what),
                size: wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: layers.len().max(1) as u32 },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let at = |mip_level, z| wgpu::TexelCopyTextureInfo {
                texture: &array,
                mip_level,
                origin: wgpu::Origin3d { x: 0, y: 0, z },
                aspect: wgpu::TextureAspect::All,
            };
            let level = |mip: u32| wgpu::Extent3d { width: (size.x >> mip).max(1), height: (size.y >> mip).max(1), depth_or_array_layers: 1 };
            let fill = |z: u32, texel: [u8; 4]| {
                for mip in 0..mips {
                    let size = level(mip);
                    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.width * 4), rows_per_image: None };
                    gpu.queue.write_texture(at(mip, z), &texel.repeat((size.width * size.height) as usize), layout, size);
                }
            };
            if layers.is_empty() {
                fill(0, PLAIN[sort]);
            }
            for (z, (layer, found)) in layers.iter().zip(&found).enumerate() {
                let z = z as u32;
                let Some(found) = found else {
                    fill(z, PLAIN[sort]);
                    continue;
                };
                let from = found.view.texture();
                let wrong = if found.failed {
                    Some("it didn't load".to_owned())
                } else if from.format() != format {
                    Some(format!("a layer's {what} is {}", if format.is_srgb() { "colour (`srgb = true`)" } else { "data, not colour (`srgb = false`)" }))
                } else if (from.width(), from.height(), from.mip_level_count()) != (size.x, size.y, mips) {
                    Some(format!(
                        "it's {} × {} with {} mips, the other layers' are {} × {} with {mips}: they have to be alike",
                        from.width(), from.height(), from.mip_level_count(), size.x, size.y
                    ))
                } else {
                    None
                };
                if let Some(wrong) = wrong {
                    log::error!("render: layer `{}`'s {what}: {wrong} (drawn magenta)", layer.name);
                    fill(z, MISSING);
                    continue;
                }
                for mip_level in 0..mips {
                    let copied = wgpu::TexelCopyTextureInfo { texture: from, mip_level, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All };
                    encoder.copy_texture_to_texture(copied, at(mip_level, z), level(mip_level));
                }
            }
            array.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
        });
        gpu.queue.submit([encoder.finish()]);
        let mut scales = [1.0f32; MAX_LAYERS];
        scales.iter_mut().zip(layers).for_each(|(scale, layer)| *scale = layer.scale);
        let scales = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ground layers' scales"),
            contents: bytemuck::bytes_of(&scales),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        Self { names: layers.iter().map(|l| l.name.clone()).collect(), views, scales }
    }

    /// What each number of a terrain's paint is among them: `layers[n - 1]`'s place for `n`, the
    /// first's for what has none (and its name, in the second).
    pub fn places<'a>(&self, layers: &'a [String]) -> (Vec<u8>, Vec<&'a str>) {
        let mut places = vec![0];
        let mut unknown = Vec::new();
        for layer in layers.iter().take(255) {
            let place = self.names.iter().position(|name| name == layer);
            if place.is_none() {
                unknown.push(layer.as_str());
            }
            places.push(place.unwrap_or(0) as u8);
        }
        (places, unknown)
    }
}

/// A terrain's [`Weights`] on the GPU.
#[derive(Debug)]
pub(crate) struct Paint {
    /// `Rgba8Uint`, a texel a section: which of the material's layers its four are.
    numbers: wgpu::Texture,
    /// `Rgba8Unorm`: each section's samples, its borders' too, so that what's read between
    /// samples is never another section's, whose four may be others.
    weights: wgpu::Texture,
    pub views: [wgpu::TextureView; 2],
    now: Weights,
    places: Vec<u8>,
}

impl Paint {
    /// `None`: too big for this GPU.
    pub fn new(gpu: &Gpu, now: &Weights, places: Vec<u8>) -> Option<Self> {
        let (sections, side) = (now.sections(), WEIGHTS_SIDE as usize);
        let size = sections * WEIGHTS_SIDE;
        if size.max_element() > gpu.device.limits().max_texture_dimension_2d {
            return None;
        }
        let mut texels = vec![[0u8; 4]; size.element_product() as usize];
        for y in 0..sections.y {
            for x in 0..sections.x {
                let from = (y as usize * side) * size.x as usize + x as usize * side;
                for (row, weights) in now.section(UVec2::new(x, y)).weights.chunks(side).enumerate() {
                    let at = from + row * size.x as usize;
                    texels[at..at + side].copy_from_slice(weights);
                }
            }
        }
        let numbers: Vec<[u8; 4]> =
            (0..sections.y).flat_map(|y| (0..sections.x).map(move |x| UVec2::new(x, y))).map(|at| resolved(now, at, &places)).collect();
        let (numbers, weights) = (
            texture(gpu, "ground numbers", sections, wgpu::TextureFormat::Rgba8Uint, &numbers),
            texture(gpu, "ground weights", size, wgpu::TextureFormat::Rgba8Unorm, &texels),
        );
        let views = [&numbers, &weights].map(|t| t.create_view(&Default::default()));
        Some(Self { numbers, weights, views, now: now.clone(), places })
    }

    /// The first layer everywhere: where there's no paint.
    pub fn none(gpu: &Gpu) -> [wgpu::TextureView; 2] {
        [
            texture(gpu, "no numbers", UVec2::ONE, wgpu::TextureFormat::Rgba8Uint, &[[0; 4]]),
            texture(gpu, "no weights", UVec2::ONE, wgpu::TextureFormat::Rgba8Unorm, &[[255, 0, 0, 0]]),
        ]
        .map(|t| t.create_view(&Default::default()))
    }

    /// Sends the sections that aren't as they were: how many. `None`: it's another size, to be made anew.
    pub fn follow(&mut self, gpu: &Gpu, now: &Weights, places: Vec<u8>) -> Option<usize> {
        let changed = now.changed(&self.now)?;
        for &at in &changed {
            write(gpu, &self.weights, at * WEIGHTS_SIDE, UVec2::splat(WEIGHTS_SIDE), &now.section(at).weights);
        }
        if self.places != places {
            let sections = now.sections();
            for at in (0..sections.y).flat_map(|y| (0..sections.x).map(move |x| UVec2::new(x, y))) {
                write(gpu, &self.numbers, at, UVec2::ONE, &[resolved(now, at, &places)]);
            }
            self.places = places;
        } else {
            for &at in &changed {
                write(gpu, &self.numbers, at, UVec2::ONE, &[resolved(now, at, &self.places)]);
            }
        }
        self.now = now.clone();
        Some(changed.len())
    }
}

/// Which of the material's layers section `at`'s four are.
fn resolved(weights: &Weights, at: UVec2, places: &[u8]) -> [u8; 4] {
    weights.section(at).numbers.map(|n| places.get(usize::from(n)).copied().unwrap_or(0))
}

fn texture(gpu: &Gpu, label: &str, size: UVec2, format: wgpu::TextureFormat, texels: &[[u8; 4]]) -> wgpu::Texture {
    gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        bytemuck::cast_slice(texels),
    )
}

fn write(gpu: &Gpu, texture: &wgpu::Texture, from: UVec2, size: UVec2, texels: &[[u8; 4]]) {
    let to = wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgpu::Origin3d { x: from.x, y: from.y, z: 0 },
        aspect: wgpu::TextureAspect::All,
    };
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.x * 4), rows_per_image: None };
    let size = wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 };
    gpu.queue.write_texture(to, bytemuck::cast_slice(texels), layout, size);
}
