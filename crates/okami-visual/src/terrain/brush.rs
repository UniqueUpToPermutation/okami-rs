//! [`TerrainBrush`]: what a terrain's textures are turned into on the GPU.

use std::{collections::{HashMap, HashSet}, sync::Arc};

use okami_asset::{AssetKey, heightmap::{HeightPyramid, HeightTree, LevelPart}};
use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_ecs::{Assets, Entity};
use glam::UVec2;
use okami_geometry::Heights;

use super::{Paint, SCULPTED, Sculpted, Stroke, sculpt::{SculptPipelines, Sculptor, Textures}};
use crate::{HeightmapBackend, MaterialBackend, RenderContext, TerrainQuery, TextureCollection, target::CONTEXT};

/// Keeps each terrain's textures on the GPU as its
/// [`TextureCollection`](crate::TextureCollection) is.
///
/// One that's as in its file is drawn from the file's textures, shared by every
/// terrain with it. Changed (a crater), it gets its own, copied on the GPU; then only the
/// **sections** that differ from those it was last made of are sent: their
/// heights at each level of detail and their slopes, with a little of those beside them
/// (docs/design/terrain-brushes.md §3).
///
/// Its paint ([`WeightTexture`](crate::WeightTexture)) likewise: the sections painted since are
/// sent, which of its material's layers each has and how much of them (§5).
///
/// A [`Stroke`] on one is worked out on the GPU (§4), and what it makes mailed
/// back to who put it there ([`SCULPTED`]); once it's over the textures are
/// made of the heights that came back, as those of any other change.
#[derive(Ports, Default)]
pub struct TerrainBrush {
    #[input(requests = CONTEXT)]
    pub context: In<Option<RenderContext>>,
    #[input]
    pub terrains: In<TerrainQuery>,
    #[input]
    pub heightmaps: In<Assets<HeightmapBackend>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[output]
    pub grounds: Out<Grounds>,
    #[outbox(provides = SCULPTED)]
    pub sculpted: Outbox<Sculpted>,
    /// Those that aren't as in their files.
    #[state]
    own: HashMap<Entity, Own>,
    /// Those painted: their weights.
    #[state]
    painted: HashMap<Entity, Paint>,
    /// What's wrong with a terrain's paint, said once.
    #[state]
    said: HashSet<String>,
    #[state]
    pipelines: Option<SculptPipelines>,
}

/// [`TerrainBrush`]'s output: what each terrain is drawn from.
#[derive(Debug, Default)]
pub struct Grounds {
    by_entity: HashMap<Entity, GroundTextures>,
    /// How many sections were sent to the GPU this frame.
    pub sections_sent: usize,
    /// And of paint.
    pub painted_sent: usize,
}

/// What a terrain is drawn from.
#[derive(Debug, Clone)]
pub(crate) struct GroundTextures {
    /// `R16Uint`, a level of detail per mip.
    pub heights: wgpu::TextureView,
    /// `Rg16Float`, with every mip.
    pub slopes: wgpu::TextureView,
    pub tree: Arc<HeightTree>,
    /// Which layers, and how much of each; `None`: it isn't painted.
    pub paint: Option<[wgpu::TextureView; 2]>,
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
    /// Once something's been sculpted.
    sculptor: Option<Sculptor>,
    /// The last stroke that's over: still on the collection for a frame or two.
    finished: Option<u64>,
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
        Self { file, heights, slopes, views, now: of.now.clone(), pyramid: (*of.pyramid).clone(), sculptor: None, finished: None }
    }

    /// Made again where `now` isn't what it's of: how many sections.
    fn follow(&mut self, ctx: &RenderContext, now: &Heights) -> usize {
        // (Of another size: never, by editing; it's drawn as it was.)
        let mut sections = now.changed(&self.now).unwrap_or_default();
        // A stroke given up: what it did is done away with.
        if let Some(sculptor) = self.sculptor.as_mut().filter(|s| s.stroke().is_some()) {
            sections.extend(sculptor.end());
            sections.sort_by_key(UVec2::to_array);
            sections.dedup();
        }
        if sections.is_empty() {
            return 0;
        }
        self.now = now.clone();
        self.write(ctx, &sections);
        sections.len()
    }

    /// The textures made again in `sections` of `now`.
    fn write(&mut self, ctx: &RenderContext, sections: &[UVec2]) {
        let update = self.pyramid.update(&self.now, sections);
        update.heights.iter().for_each(|part| write(ctx, &self.heights, part));
        update.slopes.iter().for_each(|part| write(ctx, &self.slopes, part));
    }

    /// `stroke` followed as far as it has come: whether that made something
    /// new of the heights here, and whether it's over.
    fn sculpt(&mut self, ctx: &RenderContext, pipelines: &SculptPipelines, stroke: &Stroke) -> Option<bool> {
        if self.finished == Some(stroke.id) {
            return None;
        }
        if self.sculptor.is_none() {
            self.sculptor = Sculptor::new(ctx, &self.now, &self.pyramid);
        }
        let Some(sculptor) = &mut self.sculptor else {
            if stroke.done {
                log::error!("render: a heightmap of {} samples is too big to sculpt on this GPU", self.now.size());
                self.finished = Some(stroke.id);
            }
            return stroke.done.then_some(true);
        };
        if sculptor.stroke() != Some(stroke.id) {
            sculptor.begin(ctx, pipelines, stroke.id, &self.now, &self.pyramid);
        }
        let textures = Textures { heights: &self.heights, slopes: &self.slopes };
        sculptor.follow(ctx, pipelines, stroke, &self.pyramid, &textures);
        let back = sculptor.read(ctx, &mut self.now);
        if sculptor.is_settled(stroke) {
            // As rounded to 16 bits, each level made as it would be from its file.
            let touched = sculptor.end();
            self.write(ctx, &touched);
            self.finished = Some(stroke.id);
            return Some(true);
        }
        // For the patches' boxes: how high they get.
        self.pyramid.update(&self.now, &back);
        (!back.is_empty()).then_some(false)
    }

    fn textures(&self) -> GroundTextures {
        let [heights, slopes] = self.views.clone();
        GroundTextures { heights, slopes, tree: self.pyramid.tree().clone(), paint: None }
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

impl TerrainBrush {
    /// What `entity` is painted with, on the GPU as its `textures` have it now.
    fn paint(
        &mut self,
        ctx: &RenderContext,
        entity: Entity,
        textures: &TextureCollection,
        material: Option<&MaterialBackend>,
        sent: &mut usize,
    ) -> Option<[wgpu::TextureView; 2]> {
        let found = textures.weights().and_then(|texture| Some((texture, texture.weights()?)));
        let (Some((texture, now)), Some(material)) = (found, material.filter(|m| !m.layers.names.is_empty())) else {
            self.painted.remove(&entity);
            return None;
        };
        let file = texture.file.path();
        let heights = textures.heights().map(Heights::size);
        if heights.is_some_and(|size| size != now.samples()) {
            let wrong = format!("{file}: {} samples of paint for {} of heights: it isn't drawn", now.samples(), heights.unwrap_or_default());
            self.say(wrong);
            self.painted.remove(&entity);
            return None;
        }
        let (places, unknown) = material.layers.places(&texture.layers);
        for layer in unknown {
            self.say(format!("{file}: painted with `{layer}`, which the terrain's material has no layer of: its first is drawn there"));
        }
        let paint = match self.painted.get_mut(&entity) {
            Some(paint) => paint.follow(ctx.gpu(), now, places.clone()),
            None => None,
        };
        match paint {
            Some(sections) => *sent += sections,
            None => match Paint::new(ctx.gpu(), now, places) {
                Some(paint) => drop(self.painted.insert(entity, paint)),
                None => {
                    self.say(format!("{file}: {} samples of paint are too many for this GPU: it isn't drawn", now.samples()));
                    self.painted.remove(&entity);
                }
            },
        }
        self.painted.get(&entity).map(|paint| paint.views.clone())
    }

    fn say(&mut self, wrong: String) {
        if !self.said.contains(&wrong) {
            log::error!("render: {wrong}");
            self.said.insert(wrong);
        }
    }
}

#[okami_block::block]
impl Block for TerrainBrush {
    fn process(&mut self, io: &Io) {
        let mut grounds = io.write(self.grounds);
        grounds.by_entity.clear();
        (grounds.sections_sent, grounds.painted_sent) = (0, 0);
        let context = io.read(self.context);
        let Some(context) = &*context else { return };
        let (terrains, heightmaps) = (io.read(self.terrains), io.read(self.heightmaps));
        let (terrains, heightmaps) = (terrains.view(), heightmaps.view());
        self.own.retain(|&entity, _| terrains.get(entity).is_some());
        self.painted.retain(|&entity, _| terrains.get(entity).is_some());
        let materials = io.read(self.materials);
        let materials = materials.view();
        for (entity, (terrain, textures, ..)) in terrains.iter() {
            let Some(texture) = textures.height() else { continue };
            let file = texture.file.key();
            let Some(backend) = heightmaps.get(file) else { continue };
            let (now, stroke) = (texture.changed(), texture.stroke.as_ref());
            if now.is_none() && stroke.is_none() {
                self.own.remove(&entity);
                let paint = self.paint(context, entity, textures, materials.get(terrain.material.key()), &mut grounds.painted_sent);
                grounds.by_entity.insert(entity, GroundTextures { paint, ..backend.textures() });
                continue;
            }
            if self.own.get(&entity).is_none_or(|own| own.file != file) {
                self.own.insert(entity, Own::new(context, file, backend));
            }
            let Some(own) = self.own.get_mut(&entity) else { continue };
            // (It begins on what the collection has, whatever stroke is given up for it.)
            let begins = stroke.is_none_or(|s| own.finished != Some(s.id) && own.sculptor.as_ref().and_then(Sculptor::stroke) != Some(s.id));
            if begins {
                grounds.sections_sent += own.follow(context, now.unwrap_or(&backend.now));
            }
            if let Some(stroke) = stroke {
                let pipelines = self.pipelines.get_or_insert_with(|| SculptPipelines::new(context));
                if let Some(done) = own.sculpt(context, pipelines, stroke) {
                    io.send(self.sculpted, Sculpted { terrain: entity, stroke: stroke.id, heights: own.now.clone(), done });
                }
            }
            let ground = own.textures();
            let paint = self.paint(context, entity, textures, materials.get(terrain.material.key()), &mut grounds.painted_sent);
            grounds.by_entity.insert(entity, GroundTextures { paint, ..ground });
        }
    }
}
