//! [`Animated`]: which views go on changing by themselves.

use okami_asset::AssetKey;
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Assets, Entity};

use crate::{
    CoverQuery, EmitterQuery, MaterialBackend, MeshQuery, SkinnedQuery, SpriteQuery, TerrainQuery, TextQuery,
    frame::{FRAME, FrameInfo, bits},
    particles::ParticleBackend,
    visibility::{VISIBLE, Visible},
};

/// The tag of [`Animated`]'s output: the targets of those views.
pub const ANIMATED: Tag<Vec<String>> = Tag::named("okami_visual::render::animated");

/// Says which pictures would be another one a moment later though nothing
/// in the scene changes: whoever draws only when something changed (the
/// scene editor) goes on drawing those.
///
/// Of the views whose scene runs on the renderer's clock
/// ([`TimeFrom::Renderer`](crate::TimeFrom)): those with an emitter whose
/// effect is loaded, or that see something (or a sky, or have an effect
/// over the picture) drawn with a material reading the time. Output `targets` (tag [`ANIMATED`]): their names.
/// Without such a scene (a game) it does nothing.
#[derive(Ports, Default)]
pub struct Animated {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = VISIBLE)]
    pub visible: In<Visible>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[input]
    pub effects: In<Assets<ParticleBackend>>,
    #[input]
    pub meshes: In<MeshQuery>,
    #[input]
    pub skinned: In<SkinnedQuery>,
    #[input]
    pub sprites: In<SpriteQuery>,
    #[input]
    pub texts: In<TextQuery>,
    #[input]
    pub terrains: In<TerrainQuery>,
    #[input]
    pub covers: In<CoverQuery>,
    #[input]
    pub emitters: In<EmitterQuery>,
    #[output(provides = ANIMATED)]
    pub targets: Out<Vec<String>>,
}

#[okami_block::block]
impl Block for Animated {
    fn process(&mut self, io: &Io) {
        let mut targets = io.write(self.targets);
        targets.clear();
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        // The frustums (shadows' too) of the views that could be.
        let live = (0..frame.frustums.len())
            .filter(|&f| frame.views[frame.frustums[f].view].live)
            .fold(0u64, |mask, f| mask | 1 << f);
        if live == 0 {
            return;
        }
        let (visible, materials, effects) = (io.read(self.visible), io.read(self.materials), io.read(self.effects));
        let (materials, effects) = (materials.view(), effects.view());
        let reads_time = |key: AssetKey| materials.get(key).is_some_and(|m| m.reads_time);
        let mut seen = 0u64;
        let mut draw = |entity: Entity, moves: bool| {
            if moves {
                seen |= visible.mask(entity);
            }
        };
        for (e, (d, ..)) in io.read(self.meshes).view().iter() {
            draw(e, reads_time(d.material.key()));
        }
        for (e, (d, ..)) in io.read(self.skinned).view().iter() {
            draw(e, reads_time(d.material.key()));
        }
        for (e, (d, ..)) in io.read(self.sprites).view().iter() {
            draw(e, reads_time(d.material.key()));
        }
        for (e, (d, ..)) in io.read(self.texts).view().iter() {
            draw(e, reads_time(d.material.key()));
        }
        for (e, (d, ..)) in io.read(self.terrains).view().iter() {
            draw(e, reads_time(d.material.key()));
        }
        for (e, (cover, ..)) in io.read(self.covers).view().iter() {
            draw(e, cover.kinds.iter().any(|kind| reads_time(kind.material.key())));
        }
        // (Particles aren't culled: an emitter's mask is its scene's views.)
        for (e, (emitter, ..)) in io.read(self.emitters).view().iter() {
            draw(e, effects.get(emitter.particles.key()).is_some());
        }
        let seen = seen & live & bits(frame.frustums.len());
        for (v, view) in frame.views.iter().enumerate().filter(|(_, view)| view.live) {
            let sees = (0..frame.frustums.len()).any(|f| frame.frustums[f].view == v && seen & (1 << f) != 0);
            if sees || view.sky.is_some_and(reads_time) || view.effects.iter().any(|e| reads_time(e.material)) {
                targets.push(view.target.clone());
            }
        }
    }
}
