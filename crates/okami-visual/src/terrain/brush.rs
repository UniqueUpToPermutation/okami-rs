//! [`TerrainBrush`]: what a terrain's textures are turned into on the GPU.

use std::{collections::HashMap, sync::Arc};

use okami_asset::{AssetKey, heightmap::{HeightPyramid, HeightTree, LevelPart}};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Assets, Entity};
use okami_geometry::Heights;

use crate::{HeightmapBackend, RenderContext, TerrainQuery, target::CONTEXT};

/// Keeps each terrain's textures on the GPU as its
/// [`TextureCollection`](crate::TextureCollection) is.
///
/// One that's as in its file is drawn from the file's textures, shared by every
/// terrain with it. Changed (a crater), it gets its own, copied on the GPU; then only the
/// **sections** that differ from those it was last made of are sent: their
/// heights at each level of detail and their slopes, with a little of those beside them
/// (docs/design/terrain-brushes.md §3).
#[derive(Ports, Default)]
pub struct TerrainBrush {
    #[input(requests = CONTEXT)]
    pub context: In<Option<RenderContext>>,
    #[input]
    pub terrains: In<TerrainQuery>,
    #[input]
    pub heightmaps: In<Assets<HeightmapBackend>>,
    #[output]
    pub grounds: Out<Grounds>,
    /// Those that aren't as in their files.
    #[state]
    own: HashMap<Entity, Own>,
}

/// [`TerrainBrush`]'s output: what each terrain is drawn from.
#[derive(Debug, Default)]
pub struct Grounds {
    by_entity: HashMap<Entity, GroundTextures>,
    /// How many sections were sent to the GPU this frame.
    pub sections_sent: usize,
}

/// What a terrain is drawn from.
#[derive(Debug, Clone)]
pub(crate) struct GroundTextures {
    /// `R16Uint`, a level of detail per mip.
    pub heights: wgpu::TextureView,
    /// `Rg16Float`, with every mip.
    pub slopes: wgpu::TextureView,
    pub tree: Arc<HeightTree>,
}

impl Grounds {
    pub(crate) fn get(&self, terrain: Entity) -> Option<&GroundTextures> {
        self.by_entity.get(&terrain)
    }
}

struct Own {
    /// The file they were copied from.
    file: AssetKey,
    heights: wgpu::Texture,
    slopes: wgpu::Texture,
    views: [wgpu::TextureView; 2],
    /// What the textures are of.
    now: Heights,
    pyramid: HeightPyramid,
}

impl Own {
    fn new(ctx: &RenderContext, file: AssetKey, of: &HeightmapBackend) -> Self {
        let gpu = ctx.gpu();
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami terrain copy") });
        let mut copy = |from: &wgpu::Texture, label| {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: from.size(),
                mip_level_count: from.mip_level_count(),
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: from.format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            for mip_level in 0..from.mip_level_count() {
                let at = |texture| wgpu::TexelCopyTextureInfo { texture, mip_level, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All };
                encoder.copy_texture_to_texture(at(from), at(&texture), from.size().mip_level_size(mip_level, wgpu::TextureDimension::D2));
            }
            texture
        };
        let (heights, slopes) = (copy(&of.heights, "own heights"), copy(&of.slopes, "own slopes"));
        // Now: what's written next is written before what's submitted after it.
        gpu.queue.submit([encoder.finish()]);
        let views = [&heights, &slopes].map(|texture| texture.create_view(&Default::default()));
        Self { file, heights, slopes, views, now: of.now.clone(), pyramid: (*of.pyramid).clone() }
    }

    /// Made again where `now` isn't what it's of: how many sections.
    fn follow(&mut self, ctx: &RenderContext, now: &Heights) -> usize {
        // (Of another size: never, by editing; it's drawn as it was.)
        let sections = now.changed(&self.now).unwrap_or_default();
        if sections.is_empty() {
            return 0;
        }
        let update = self.pyramid.update(now, &sections);
        update.heights.iter().for_each(|part| write(ctx, &self.heights, part));
        update.slopes.iter().for_each(|part| write(ctx, &self.slopes, part));
        self.now = now.clone();
        sections.len()
    }

    fn textures(&self) -> GroundTextures {
        let [heights, slopes] = self.views.clone();
        GroundTextures { heights, slopes, tree: self.pyramid.tree().clone() }
    }
}

fn write<T: bytemuck::Pod>(ctx: &RenderContext, texture: &wgpu::Texture, part: &LevelPart<T>) {
    let size = wgpu::Extent3d { width: part.size.x, height: part.size.y, depth_or_array_layers: 1 };
    let origin = wgpu::Origin3d { x: part.from.x, y: part.from.y, z: 0 };
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(part.size.x * size_of::<T>() as u32),
        rows_per_image: None,
    };
    let to = wgpu::TexelCopyTextureInfo { texture, mip_level: part.level, origin, aspect: wgpu::TextureAspect::All };
    ctx.gpu().queue.write_texture(to, bytemuck::cast_slice(&part.texels), layout, size);
}

#[okami_block::block]
impl Block for TerrainBrush {
    fn process(&mut self, io: &Io) {
        let mut grounds = io.write(self.grounds);
        grounds.by_entity.clear();
        grounds.sections_sent = 0;
        let context = io.read(self.context);
        let Some(context) = &*context else { return };
        let (terrains, heightmaps) = (io.read(self.terrains), io.read(self.heightmaps));
        let (terrains, heightmaps) = (terrains.view(), heightmaps.view());
        self.own.retain(|&entity, _| terrains.get(entity).is_some());
        for (entity, (_, textures, ..)) in terrains.iter() {
            let Some(texture) = textures.height() else { continue };
            let file = texture.file.key();
            let Some(backend) = heightmaps.get(file) else { continue };
            let Some(now) = texture.changed() else {
                self.own.remove(&entity);
                grounds.by_entity.insert(entity, backend.textures());
                continue;
            };
            if self.own.get(&entity).is_none_or(|own| own.file != file) {
                self.own.insert(entity, Own::new(context, file, backend));
            }
            let Some(own) = self.own.get_mut(&entity) else { continue };
            grounds.sections_sent += own.follow(context, now);
            grounds.by_entity.insert(entity, own.textures());
        }
    }
}
