//! [`TransparentSort`]: the blended draws of every kind, back to front
//! (docs/design/render-stack.md §4).
//!
//! Blended things write no depth, so what's behind must be drawn first,
//! whatever kind it is. Each kind hands over its own already in order
//! ([`TransparentDraws`]); here they are merged, and recorded as one bundle
//! per camera, which its layer's transparent pass plays after everything opaque.
//!
//! They're sorted as wholes, by the middle of each one's box: how far it is
//! along the way the camera looks (not from its eye: this is right for what
//! faces the camera, and for orthographic cameras). Two crossing each other,
//! or one over itself, aren't told apart.

use std::ops::Range;

use okami_block::{Block, In, Io, Out, Ports, Tag};

use crate::{
    MESH_TRANSPARENT, PARTICLE_TRANSPARENT, SKINNED_TRANSPARENT, SPRITE_TRANSPARENT, TEXT_TRANSPARENT,
    draws::{BlendedBatch, BlendedRun, DrawList, Elements, PassBundle},
    frame::{FRAME, FrameInfo},
    instancing::farthest_first,
};

/// The tag of [`TransparentSort`]'s bundle: the colour pass plays it.
pub const TRANSPARENT: Tag<PassBundle> = Tag::named("okami_visual::render::color::transparent");

/// A kind's blended draws this frame, for [`TransparentSort`].
#[derive(Clone, Debug, Default)]
pub struct TransparentDraws {
    batches: Vec<BlendedBatch>,
    /// By frustum: the instances its camera sees, the farthest first.
    frustums: Vec<Vec<BlendedRun>>,
}

impl TransparentDraws {
    /// What `list` has of them, for `frame`'s cameras (keeping its memory).
    pub(crate) fn set(&mut self, frame: Option<&FrameInfo>, list: &DrawList) {
        self.batches.clear();
        self.batches.extend_from_slice(list.blended());
        self.frustums.resize_with(frame.map_or(0, |f| f.frustums.len()), Vec::new);
        self.frustums.iter_mut().for_each(Vec::clear);
        // (Meshes in a wireframe view are drawn with the opaque ones, as edges.)
        let wireframe = |frustum: usize| frame.is_some_and(|f| f.frustums.get(frustum).is_some_and(|at| f.views[at.view].wireframe));
        for run in list.runs().iter().filter(|run| !(wireframe(run.frustum) && list.blended()[run.batch].bound.wired())) {
            if let Some(runs) = self.frustums.get_mut(run.frustum) {
                runs.push(run.clone());
            }
        }
    }

    fn frustum(&self, frustum: usize) -> &[BlendedRun] {
        self.frustums.get(frustum).map_or(&[], Vec::as_slice)
    }
}

/// One draw call of the sorted order.
#[derive(Clone, Debug, PartialEq)]
struct Sorted {
    /// Whose, and which of its batches.
    kind: usize,
    batch: usize,
    instances: Range<u32>,
}

/// Merge the kinds' runs (each the farthest first) into `out`, the farthest
/// first; equally far ones stay in the order of the kinds, so a flat 2D
/// scene draws as it always did. Neighbours of one batch, one after the
/// other in its instances too, become one draw.
fn merge(kinds: &[&[BlendedRun]], order: &mut Vec<(usize, usize)>, out: &mut Vec<Sorted>) {
    order.clear();
    order.extend(kinds.iter().enumerate().flat_map(|(k, runs)| (0..runs.len()).map(move |i| (k, i))));
    // Stable, and quick on what is a few sorted stretches already.
    order.sort_by(|a, b| farthest_first(kinds[a.0][a.1].depth, kinds[b.0][b.1].depth));
    out.clear();
    for &(kind, i) in &*order {
        let run = &kinds[kind][i];
        match out.last_mut() {
            Some(last) if (last.kind, last.batch) == (kind, run.batch) && last.instances.end == run.instances.start => {
                last.instances.end = run.instances.end;
            }
            _ => out.push(Sorted { kind, batch: run.batch, instances: run.instances.clone() }),
        }
    }
}

/// Puts everything see-through in order, the farthest first, whatever kind
/// it is (glass, smoke, glowing sprites, soft-edged text), so what's behind
/// shows through what's before it.
///
/// In Parallel, once each kind's transparent pass sub-block
/// ([`MeshTransparent`](crate::MeshTransparent), ...) has handed over its
/// blended draws: merges them per camera (each view's, each of its layers'), by how far the middle of each is
/// from it ([`SortOffset`](crate::SortOffset) moves one), and
/// records them as a render bundle each. Output `bundle` (tag
/// [`TRANSPARENT`]): the stack's [`TransparentPass`](crate::TransparentPass) comes after the
/// opaque ones, so nothing opaque is drawn over what's in front of it.
#[derive(Ports, Default)]
pub struct TransparentSort {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = MESH_TRANSPARENT)]
    pub meshes: In<TransparentDraws>,
    #[input(requests = SKINNED_TRANSPARENT)]
    pub skinned: In<TransparentDraws>,
    #[input(requests = SPRITE_TRANSPARENT)]
    pub sprites: In<TransparentDraws>,
    #[input(requests = PARTICLE_TRANSPARENT)]
    pub particles: In<TransparentDraws>,
    #[input(requests = TEXT_TRANSPARENT)]
    pub texts: In<TransparentDraws>,
    #[output(provides = TRANSPARENT)]
    pub bundle: Out<PassBundle>,
    /// Reused each frame.
    #[state]
    order: Vec<(usize, usize)>,
    #[state]
    sorted: Vec<Sorted>,
}

#[okami_block::block]
impl Block for TransparentSort {
    fn process(&mut self, io: &Io) {
        let mut out = io.write(self.bundle);
        out.frustums.clear();
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        // Equally far ones are drawn in this order.
        let kinds = [self.meshes, self.skinned, self.sprites, self.particles, self.texts].map(|k| io.read(k));
        for (f, frustum) in frame.frustums.iter().enumerate() {
            // (None in a shadow cascade's.)
            let runs = kinds.each_ref().map(|k| k.frustum(f));
            merge(&runs, &mut self.order, &mut self.sorted);
            if self.sorted.is_empty() {
                out.frustums.push(None);
                continue;
            }
            let samples = frame.samples(f, crate::Draws::Blended);
            let mut encoder = crate::draws::bundle_encoder(&frame.context, frame.context.color_format, samples, "okami transparent");
            encoder.set_bind_group(0, Some(&frustum.globals), &[]);
            let mut last = None;
            for draw in &self.sorted {
                let batch = &kinds[draw.kind].batches[draw.batch];
                batch.bound.bind(&mut encoder, last, samples);
                last = Some(&batch.bound);
                match &batch.elements {
                    Elements::Indices(indices) => encoder.draw_indexed(indices.clone(), 0, draw.instances.clone()),
                    Elements::Vertices(vertices) => encoder.draw(vertices.clone(), draw.instances.clone()),
                }
            }
            out.frustums.push(Some(encoder.finish(&wgpu::RenderBundleDescriptor { label: Some("okami transparent") })));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(depth: f32, batch: usize, instances: Range<u32>) -> BlendedRun {
        BlendedRun { frustum: 0, depth, batch, instances }
    }

    fn merged(kinds: &[&[BlendedRun]]) -> Vec<(usize, usize, Range<u32>)> {
        let (mut order, mut out) = (vec![(9, 9)], vec![Sorted { kind: 9, batch: 9, instances: 0..1 }]);
        merge(kinds, &mut order, &mut out);
        out.into_iter().map(|s| (s.kind, s.batch, s.instances)).collect()
    }

    #[test]
    fn kinds_are_drawn_between_each_other_the_farthest_first() {
        let glass = [run(9.0, 0, 0..1), run(2.0, 0, 1..2)];
        let smoke = [run(5.0, 0, 0..64), run(-1.0, 1, 0..64)];
        assert_eq!(merged(&[&glass, &smoke]), [(0, 0, 0..1), (1, 0, 0..64), (0, 0, 1..2), (1, 1, 0..64)]);
        assert_eq!(merged(&[&[], &[]]), []);
    }

    #[test]
    fn neighbours_of_a_batch_are_one_draw() {
        let trees = [run(9.0, 0, 0..1), run(8.0, 0, 1..2), run(7.0, 1, 2..3), run(6.0, 0, 3..4), run(1.0, 0, 4..5)];
        assert_eq!(merged(&[&trees]), [(0, 0, 0..2), (0, 1, 2..3), (0, 0, 3..5)]);
        // Another kind's between two parts them.
        assert_eq!(merged(&[&trees[..2], &[run(8.5, 0, 0..1)]]), [(0, 0, 0..1), (1, 0, 0..1), (0, 0, 1..2)]);
    }

    /// A flat scene: everything as far, drawn by kind, each kind's as given.
    #[test]
    fn equally_far_ones_keep_the_order_of_the_kinds() {
        let sprites = [run(10.0, 0, 0..5), run(10.0, 1, 5..6)];
        let texts = [run(10.0, 0, 0..20)];
        assert_eq!(merged(&[&sprites, &texts]), [(0, 0, 0..5), (0, 1, 5..6), (1, 0, 0..20)]);
    }

    /// Whatever a scene says, sorting doesn't panic.
    #[test]
    fn places_that_are_no_number_are_sorted_somewhere() {
        let odd = [run(f32::NAN, 0, 0..1), run(f32::INFINITY, 0, 5..6), run(-f32::NAN, 0, 9..10)];
        assert_eq!(merged(&[&odd, &[run(0.0, 0, 0..1)]]).len(), 4);
    }
}
