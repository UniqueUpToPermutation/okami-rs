//! Which patches of a terrain a camera needs, and how fine each
//! (docs/design/terrain.md §2): plain functions, no GPU.

use glam::{Mat4, UVec2, Vec2, Vec3, Vec3Swizzles};
use okami_asset::heightmap::{HeightTree, PATCH};
use okami_geometry::{Aabb, Containment, Frustum};

/// How far the finest level reaches, in patches of its size (times
/// [`Terrain::detail`](super::Terrain::detail)); each level, twice as far
/// as the one below. At least 4.8, or a patch could be beside one two levels
/// coarser, or still be sliding where it meets a coarser one: a crack.
const REACH: f32 = 5.0;

/// The part of its reach where a level begins to turn into the next, and
/// where it has: a little before the end, for rounding.
const MORPH: [f32; 2] = [0.8, 0.98];

/// A patch to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Patch {
    pub level: u32,
    /// Column and row among its level's.
    pub node: UVec2,
    /// How far from the eye, in cells, it begins to turn into the next
    /// level, and has.
    pub morph: [f32; 2],
}

/// Where a heightmap is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ground {
    pub world: Mat4,
    /// Its whole size, before `world`: across, highest, down.
    pub size: Vec3,
}

impl Ground {
    /// A node's box, before `world`.
    fn node(&self, tree: &HeightTree, level: u32, node: UVec2) -> Aabb {
        let [low, high] = self.heights(tree.range(level, node));
        let (from, to) = tree.covers(level, node);
        let place = |at: UVec2| (at.as_vec2() / tree.cells.as_vec2() - 0.5) * self.size.xz();
        let (from, to) = (place(from), place(to));
        Aabb::new(Vec3::new(from.x, low, from.y), Vec3::new(to.x, high, to.y))
    }

    fn heights(&self, range: [u16; 2]) -> [f32; 2] {
        range.map(|h| f32::from(h) / 65535.0 * self.size.y)
    }

    /// Its box, before `world`, its lowest and highest being `range`.
    pub fn within(&self, range: [u16; 2]) -> Aabb {
        let ([low, high], half) = (self.heights(range), self.size.xz() / 2.0);
        Aabb::new(Vec3::new(-half.x, low, -half.y), Vec3::new(half.x, high, half.y))
    }

    /// Its box, before `world`.
    pub fn bounds(&self, tree: &HeightTree) -> Aabb {
        self.node(tree, tree.top(), UVec2::ZERO)
    }

    /// `eye` (in the world) as distances are measured from it: cells
    /// across, how far above the highest ground or below the lowest (in
    /// cells), cells down. `None`: it's scaled to nothing.
    ///
    /// Not how far above the ground under it: a cliff at eye level can be
    /// next to a deep valley.
    pub fn eye(&self, tree: &HeightTree, eye: Vec3) -> Option<Vec3> {
        let back = self.world.inverse();
        let local = back.transform_point3(eye);
        let cell = self.size.xz() / tree.cells.as_vec2();
        let bounds = self.bounds(tree);
        let over = (local.y - bounds.max.y).max(bounds.min.y - local.y).max(0.0);
        let scale = |axis: Vec3| self.world.transform_vector3(axis).length();
        let across = (scale(Vec3::X) * cell.x + scale(Vec3::Z) * cell.y) / 2.0;
        let at = local.xz() / cell + tree.cells.as_vec2() / 2.0;
        let eye = Vec3::new(at.x, over * scale(Vec3::Y) / across, at.y);
        eye.is_finite().then_some(eye)
    }
}

/// How far level `level` reaches from the eye, in cells.
fn reach(level: u32, detail: f32) -> f32 {
    REACH * detail * (PATCH << level) as f32
}

/// The patches covering what `frustum` sees of the ground (all of it,
/// without one), each part once: from `eye` ([`Ground::eye`]) out, coarser
/// and coarser.
pub(crate) fn select(tree: &HeightTree, ground: &Ground, eye: Vec3, detail: f32, frustum: Option<&Frustum>, patches: &mut Vec<Patch>) {
    let seen = Select { tree, ground, eye, detail: if detail.is_finite() { detail.max(1.0) } else { 1.0 } };
    seen.visit(tree.top(), UVec2::ZERO, frustum, patches);
}

struct Select<'a> {
    tree: &'a HeightTree,
    ground: &'a Ground,
    eye: Vec3,
    detail: f32,
}

impl Select<'_> {
    fn visit(&self, level: u32, node: UVec2, mut frustum: Option<&Frustum>, patches: &mut Vec<Patch>) {
        if let Some(planes) = frustum {
            match planes.test(self.ground.node(self.tree, level, node).transformed(self.ground.world)) {
                Containment::Outside => return,
                // So is everything in it.
                Containment::Inside => frustum = None,
                Containment::Intersects => {}
            }
        }
        let (from, to) = self.tree.covers(level, node);
        let (at, over) = (Vec2::new(self.eye.x, self.eye.z), self.eye.y);
        let nearest = at.clamp(from.as_vec2(), to.as_vec2());
        // All four children, or none: those out of the finer level's reach
        // have slid all the way, and are the coarser patch.
        if level > 0 && nearest.distance(at).hypot(over) < reach(level - 1, self.detail) {
            let below = self.tree.size(level - 1);
            for child in [UVec2::ZERO, UVec2::X, UVec2::Y, UVec2::ONE] {
                let child = 2 * node + child;
                if child.cmplt(below).all() {
                    self.visit(level - 1, child, frustum, patches);
                }
            }
            return;
        }
        // The coarsest has nothing to turn into.
        let morph = if level == self.tree.top() { [1e30, 2e30] } else { MORPH.map(|part| part * reach(level, self.detail)) };
        patches.push(Patch { level, node, morph });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use okami_asset::Heightmap;

    use super::*;

    fn hills(width: u32, height: u32) -> Heightmap {
        Heightmap::from_fn(width, height, |p| 0.5 + 0.3 * (p.x * 17.0).sin() * (p.y * 13.0).cos() + 0.15 * (p.x * 190.0).sin()).unwrap()
    }

    const GROUND: Ground = Ground { world: Mat4::IDENTITY, size: Vec3::new(1000.0, 80.0, 1000.0) };

    fn eyes() -> impl Iterator<Item = Vec3> {
        let at = [-900.0, -480.0, -13.7, 0.0, 211.3, 499.0];
        at.into_iter().flat_map(move |x| at.into_iter().flat_map(move |z| [10.0, 300.0, 2000.0].map(|y| Vec3::new(x, y, z))))
    }

    #[test]
    fn every_cell_is_drawn_once() {
        for (w, h) in [(1025, 1025), (700, 301), (33, 33), (2, 90)] {
            let tree = hills(w, h).data().pyramid.tree().clone();
            for eye in eyes() {
                let eye = GROUND.eye(&tree, eye).unwrap();
                let mut patches = Vec::new();
                select(&tree, &GROUND, eye, 1.0, None, &mut patches);
                let mut drawn = vec![0u8; (tree.cells.x * tree.cells.y) as usize];
                for patch in &patches {
                    let (from, to) = tree.covers(patch.level, patch.node);
                    (from.y..to.y).for_each(|y| (from.x..to.x).for_each(|x| drawn[(y * tree.cells.x + x) as usize] += 1));
                }
                assert!(drawn.iter().all(|&n| n == 1), "{w}×{h} from {eye}");
            }
        }
    }

    /// What `terrain_point` (prelude.wgsl) does, in cells and height.
    fn point(data: &okami_asset::HeightmapData, patch: &Patch, eye: Vec3, at: UVec2) -> Vec3 {
        let cells = data.pyramid.tree().cells.as_vec2();
        let place = |at: UVec2, level: u32| (at << level).as_vec2().min(cells);
        let height = |at: UVec2, level: u32| {
            let texels = &data.levels[(level as usize).min(data.levels.len() - 1)];
            let at = at.min(UVec2::new(texels.width, texels.height) - 1);
            f32::from(texels.texels[(at.y * texels.width + at.x) as usize])
        };
        let fine = place(at, patch.level);
        let away = Vec3::new(fine.x - eye.x, eye.y, fine.y - eye.z).length();
        let slid = ((away - patch.morph[0]) / (patch.morph[1] - patch.morph[0])).clamp(0.0, 1.0);
        let coarse = place(at / 2, patch.level + 1);
        let xz = fine * (1.0 - slid) + coarse * slid;
        let y = height(at, patch.level) * (1.0 - slid) + height(at / 2, patch.level + 1) * slid;
        Vec3::new(xz.x, y, xz.y)
    }

    /// No cracks: the vertices a patch has along each of its sides are, as a
    /// set, the ones whatever is on the other side has there.
    #[test]
    fn neighbours_share_their_edges() {
        for (w, h) in [(1025, 1025), (700, 301)] {
            let data = hills(w, h).data();
            let tree = data.pyramid.tree();
            for eye in eyes() {
                let eye = GROUND.eye(tree, eye).unwrap();
                let mut patches = Vec::new();
                select(tree, &GROUND, eye, 1.0, None, &mut patches);
                // By cell of the finest patches: whose it is.
                let mut owner = HashMap::new();
                for (i, patch) in patches.iter().enumerate() {
                    let first = patch.node << patch.level;
                    for y in 0..1 << patch.level {
                        owner.extend((0..1 << patch.level).map(|x| (first + UVec2::new(x, y), i)));
                    }
                }
                // A side's vertices, as lines from one to the next, without
                // those of no length.
                let side = |patch: &Patch, across: bool, last: bool, from: u32, to: u32| {
                    let line = (0..=PATCH).map(|i| {
                        let edge = if last { PATCH } else { 0 };
                        let at = patch.node * PATCH + if across { UVec2::new(i, edge) } else { UVec2::new(edge, i) };
                        (at << patch.level, at)
                    });
                    let along = |at: UVec2| if across { at.x } else { at.y };
                    let mut points: Vec<Vec3> =
                        line.filter(|(cell, _)| (from..=to).contains(&along(*cell))).map(|(_, at)| point(&data, patch, eye, at)).collect();
                    points.dedup();
                    points
                };
                for (&cell, &i) in &owner {
                    for (step, across) in [(UVec2::X, false), (UVec2::Y, true)] {
                        let Some(&j) = owner.get(&(cell + step)) else { continue };
                        if i == j || (cell + step).cmpge(tree.size(0)).any() {
                            continue;
                        }
                        let (a, b) = (&patches[i], &patches[j]);
                        assert!(a.level.abs_diff(b.level) <= 1, "{a:?} beside {b:?}, from {eye}");
                        let from = if across { cell.x } else { cell.y } * PATCH;
                        let (a, b) = (side(a, across, true, from, from + PATCH), side(b, across, false, from, from + PATCH));
                        assert_eq!(a, b, "from {eye}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_whats_seen_and_as_fine_as_it_is_near() {
        let tree = hills(1025, 1025).data().pyramid.tree().clone();
        let eye = Vec3::new(0.0, 60.0, 100.0);
        let at = GROUND.eye(&tree, eye).unwrap();
        let mut all = Vec::new();
        select(&tree, &GROUND, at, 1.0, None, &mut all);
        assert!(all.len() < 400, "{} of 1024 patches of the finest", all.len());
        let look = |to: Vec3| {
            let projection = glam::camera::rh::proj::directx::perspective(1.0, 1.6, 0.1, 5000.0);
            Frustum::from_view_proj(projection * glam::camera::rh::view::look_at_mat4(eye, to, Vec3::Y))
        };
        let count = |frustum: &Frustum, detail| {
            let mut patches = Vec::new();
            select(&tree, &GROUND, at, detail, Some(frustum), &mut patches);
            patches.len()
        };
        let ahead = count(&look(Vec3::new(0.0, 40.0, 0.0)), 1.0);
        assert!(ahead > 0 && ahead < all.len() / 2, "{ahead} of {}", all.len());
        assert_eq!(count(&look(Vec3::new(0.0, 900.0, 99.0)), 1.0), 0, "nothing in the sky");
        assert!(count(&look(Vec3::ZERO), 2.0) > count(&look(Vec3::ZERO), 1.0));
        // Nonsense changes nothing.
        assert_eq!(count(&look(Vec3::ZERO), f32::NAN), count(&look(Vec3::ZERO), 0.1));
        assert!(Ground { world: Mat4::ZERO, ..GROUND }.eye(&tree, eye).is_none());
    }
}
