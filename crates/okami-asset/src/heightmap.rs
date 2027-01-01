//! [`Heightmap`]: a grid of heights, 16 bits each, that a `Terrain`
//! (okami-visual) stands on (docs/design/terrain.md).
//!
//! The front end holds the heights themselves, shared: the game reads
//! them ([`Heightmap::height`]), as the renderer does for its level of
//! detail. The data is what the renderer draws from: the heights at every
//! level of detail ([`HeightLevel`]), their slopes, and how high and low
//! each patch gets ([`HeightTree`]).
//!
//! **Samples and cells**: a heightmap of 257 × 257 samples has 256 × 256
//! cells, a sample at each corner. Level `l` keeps every `2^l`th sample,
//! each averaged with its neighbours, the last one always at the edge: so
//! a coarse vertex is always where a fine one is, and patches of two
//! levels can meet.

use std::sync::Arc;

use glam::{UVec2, Vec2};
use okami_block::Tag;
use okami_geometry::{Heights, SECTION};

use crate::{
    Asset, ContentPort, LoadRequest, Loaded, Registry, Release, Resource,
    env_brdf::bake::{f16_bits, f16_value},
};

/// Cells along a patch's side, whatever its level: what one draw's grid
/// has (docs/design/terrain.md). A section of [`Heights`] is one of the
/// finest.
pub const PATCH: u32 = SECTION;

/// The widest texture every GPU takes: a heightmap's (padded) must fit.
const MAX_TEXTURE: u32 = 8192;

/// Heights on a grid. See the [module docs](self).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heightmap {
    /// At least 2 each way, 0 the lowest there can be, 65535 the highest.
    heights: Heights,
}

impl Heightmap {
    /// `heights`: `width × height` samples, row after row.
    pub fn new(width: u32, height: u32, heights: Vec<u16>) -> Result<Self, String> {
        if width < 2 || height < 2 {
            return Err(format!("a heightmap needs at least 2 × 2 samples, not {width} × {height}"));
        }
        // (Before the texture's size is worked out, which could overflow.)
        if width.max(height) > MAX_TEXTURE || texture_size(UVec2::new(width, height)).max_element() > MAX_TEXTURE {
            return Err(format!("a heightmap of {width} × {height} samples is too big (about 7900 a side at most)"));
        }
        let wrong = || format!("{} heights for a heightmap of {width} × {height}", heights.len());
        Ok(Self { heights: Heights::new(width, height, &heights).ok_or_else(wrong)? })
    }

    /// Made in code: `height` (0 to 1) at each sample, given where it is
    /// (0 to 1 across and down).
    pub fn from_fn(width: u32, height: u32, mut at: impl FnMut(Vec2) -> f32) -> Result<Self, String> {
        let last = Vec2::new(width.max(2) as f32 - 1.0, height.max(2) as f32 - 1.0);
        let sample = |i: u32| {
            let value = at(Vec2::new((i % width) as f32, (i / width) as f32) / last);
            (value.clamp(0.0, 1.0) * 65535.0).round() as u16
        };
        let heights = (0..width.saturating_mul(height)).map(sample).collect();
        Self::new(width, height, heights)
    }

    /// As the asset at `path`, announced through `port`. If `path` is live,
    /// that heightmap is returned.
    pub fn insert(self, registry: &Registry, port: &ContentPort<Heightmap>, path: &str) -> Resource<Heightmap> {
        if let Some(live) = registry.get(path) {
            return live;
        }
        let data = self.data();
        registry.insert(port, path, self, data)
    }

    /// The heights: a copy shares them.
    pub fn heights(&self) -> &Heights {
        &self.heights
    }

    /// Cells across and down: one fewer than samples.
    pub fn cells(&self) -> UVec2 {
        self.heights.size() - 1
    }

    /// The height, 0 to 1, `at` so many cells across and down
    /// ([`Heights::between`]).
    pub fn height(&self, at: Vec2) -> f32 {
        self.heights.between(at)
    }

    /// What the renderer draws from.
    pub fn data(&self) -> HeightmapData {
        let (pyramid, finest) = HeightPyramid::new(&self.heights);
        let full = texture_size(self.heights.size());
        let levels = (0..pyramid.levels()).map(|level| {
            let (width, height) = (full.x >> level, full.y >> level);
            HeightLevel { width, height, texels: texels(pyramid.level(&self.heights, level), UVec2::ZERO, UVec2::new(width, height)) }
        });
        let levels = levels.collect();
        let slopes = [finest].into_iter().chain(pyramid.slopes.iter().map(|level| level.texels.clone())).collect();
        HeightmapData { levels, slopes, pyramid: Arc::new(pyramid) }
    }
}

/// Levels of detail of so many samples: one patch covers it all at the last.
fn level_count(samples: UVec2) -> u32 {
    let patches = (samples - 1).max_element().div_ceil(PATCH);
    patches.next_power_of_two().trailing_zeros() + 1
}

/// The heights texture's: room at every level for the sample at the
/// far edge (GPUs halve a texture's size per level, rounding down).
fn texture_size(samples: UVec2) -> UVec2 {
    let coarsest = 1 << (level_count(samples) - 1);
    (samples - 1).map(|cells| cells.next_multiple_of(coarsest) + coarsest)
}

/// The texels from `from` up to `to` of a level's texture: past the last
/// sample, it again.
fn texels(heights: &Heights, from: UVec2, to: UVec2) -> Vec<u16> {
    (from.y..to.y).flat_map(|y| (from.x..to.x).map(move |x| heights.get(x, y))).collect()
}

/// A heightmap's smaller levels, their slopes and its [`HeightTree`]: kept
/// to be changed a part at a time ([`update`](Self::update)). A copy shares
/// them with the one it's of.
#[derive(Debug, Clone, PartialEq)]
pub struct HeightPyramid {
    /// From level 1, each half the one before (the first, the heights).
    heights: Vec<Heights>,
    /// From level 1.
    slopes: Vec<Arc<SlopeLevel>>,
    tree: Arc<HeightTree>,
}

/// The slopes at one level: how much the height (0 to 1) changes from a cell
/// to the next, across and down, two 16-bit floats a texel (across in the
/// low bits).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SlopeLevel {
    size: UVec2,
    texels: Vec<u32>,
}

/// Some texels of a level of a texture, row after row, to write there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelPart<T> {
    pub level: u32,
    pub from: UVec2,
    pub size: UVec2,
    pub texels: Vec<T>,
}

/// What [`HeightPyramid::update`] changed: both textures' new texels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeightUpdate {
    pub heights: Vec<LevelPart<u16>>,
    pub slopes: Vec<LevelPart<u32>>,
}

/// From, up to (not with).
type Rect = (UVec2, UVec2);

/// What's made again at one level of a texture ([`HeightPyramid::reach`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelRect {
    pub from: UVec2,
    /// Not with it.
    pub to: UVec2,
    /// The samples the level has.
    pub size: UVec2,
    /// The texels its texture has: past the last sample, it again.
    pub texture: UVec2,
}

/// The samples of a level of `size` made from any of `rect`'s, in the one
/// before. A sample is made from those around it: one reads past each end.
fn smaller((from, to): Rect, size: UVec2) -> Rect {
    (from / 2, (to / 2 + 2).min(size))
}

/// The slopes, of so many `samples`, worked out from any of `rect`'s: from the
/// sample before to the one after.
fn sloping((from, to): Rect, samples: UVec2) -> Rect {
    (from.saturating_sub(UVec2::ONE), (to + 1).min(samples))
}

/// The slopes of a level of `next` that cover any of `rect`'s, in one of `size`.
fn smaller_slopes((from, to): Rect, size: UVec2, next: UVec2) -> Rect {
    let to = UVec2::new((to.x * next.x).div_ceil(size.x), (to.y * next.y).div_ceil(size.y));
    ((from * next / size).saturating_sub(UVec2::ONE), (to + 1).min(next))
}

impl HeightPyramid {
    /// Of `heights`; and their slopes, the finest level's, which aren't kept.
    fn new(heights: &Heights) -> (Self, Vec<u32>) {
        let count = level_count(heights.size());
        let mut levels: Vec<Heights> = Vec::new();
        for _ in 1..count {
            let above = levels.last().unwrap_or(heights);
            let size = half(above.size());
            let samples: Vec<u16> = rows((UVec2::ZERO, size)).map(|at| halved(above, at)).collect();
            levels.extend(Heights::new(size.x, size.y, &samples));
        }
        let finest: Vec<u32> = rows((UVec2::ZERO, heights.size())).map(|at| slope(heights, at)).collect();
        let mut slopes: Vec<Arc<SlopeLevel>> = Vec::new();
        let mut size = heights.size();
        while size != UVec2::ONE {
            let next = (size / 2).max(UVec2::ONE);
            let above = |at: UVec2| slopes.last().map_or_else(|| finest[(at.y * size.x + at.x) as usize], |level| level.get(at));
            let texels = rows((UVec2::ZERO, next)).map(|at| mean(size, next, at, above)).collect();
            slopes.push(Arc::new(SlopeLevel { size: next, texels }));
            size = next;
        }
        let nodes = (0..count).map(|level| {
            let size = (heights.size() - 1).map(|n| n.div_ceil(PATCH << level));
            Nodes { size, ranges: vec![[0; 2]; (size.x * size.y) as usize] }
        });
        let mut tree = HeightTree { cells: heights.size() - 1, levels: nodes.collect() };
        for level in 0..count {
            for node in rows((UVec2::ZERO, tree.size(level))) {
                tree.measure(heights, &levels, level, node);
            }
        }
        (Self { heights: levels, slopes, tree: Arc::new(tree) }, finest)
    }

    /// Levels of detail, the finest with them.
    pub fn levels(&self) -> u32 {
        self.heights.len() as u32 + 1
    }

    pub fn tree(&self) -> &Arc<HeightTree> {
        &self.tree
    }

    /// Level `level`, of the heights it's of.
    fn level<'a>(&'a self, heights: &'a Heights, level: u32) -> &'a Heights {
        if level == 0 { heights } else { &self.heights[level as usize - 1] }
    }

    /// What's to be made again when the samples from `from` up to, not with, `to`
    /// change: at each level of the heights, and of the slopes.
    pub fn reach(&self, from: UVec2, to: UVec2) -> (Vec<LevelRect>, Vec<LevelRect>) {
        let samples = self.tree.cells + 1;
        let full = texture_size(samples);
        let (mut rect, mut size) = ((from, to.min(samples)), samples);
        let heights = (0..self.levels()).map(|level| {
            if level > 0 {
                size = half(size);
                rect = smaller(rect, size);
            }
            LevelRect { from: rect.0, to: rect.1, size, texture: full >> level }
        });
        let heights = heights.collect();
        let (mut rect, mut size) = (sloping((from, to.min(samples)), samples), samples);
        let mut slopes = vec![LevelRect { from: rect.0, to: rect.1, size, texture: size }];
        for level in &self.slopes {
            (rect, size) = (smaller_slopes(rect, size, level.size), level.size);
            slopes.push(LevelRect { from: rect.0, to: rect.1, size, texture: size });
        }
        (heights, slopes)
    }

    /// Made again where `sections` of `heights` (of the size it's of) aren't
    /// what they were: that, and what's beside it, a little of each level.
    /// Gives what to write into the textures.
    pub fn update(&mut self, heights: &Heights, sections: &[UVec2]) -> HeightUpdate {
        let mut out = HeightUpdate::default();
        let samples = heights.size();
        if sections.is_empty() || samples - 1 != self.tree.cells {
            return out;
        }
        let full = texture_size(samples);
        let changed: Vec<Rect> = sections.iter().map(|&s| (s * SECTION, ((s + 1) * SECTION).min(samples))).collect();
        let (mut rects, mut nodes) = (changed.clone(), Vec::new());
        for level in 0..self.levels() {
            if level > 0 {
                let (finer, coarser) = self.heights.split_at_mut(level as usize - 1);
                let above = finer.last().unwrap_or(heights);
                let size = coarser[0].size();
                rects = each(&rects, |rect| smaller(rect, size));
                for &(from, to) in &rects {
                    coarser[0].edit(from, to, |at, _| halved(above, at));
                }
            }
            let (kept, texture) = (self.level(heights, level), full >> level);
            for &(from, to) in &rects {
                // The last sample fills what's past it.
                let to = UVec2::select(to.cmpeq(kept.size()), texture, to);
                out.heights.push(LevelPart { level, from, size: to - from, texels: texels(kept, from, to) });
            }
            // Patches share the samples along their sides.
            nodes.push(each(&rects, |(from, to)| (from.saturating_sub(UVec2::ONE) / PATCH, (to - 1) / PATCH + 1)));
        }
        let tree = Arc::make_mut(&mut self.tree);
        for level in 0..nodes.len() {
            // Its own, and those drawn on their way to a changed part of the next level.
            let next = nodes.get(level + 1).map_or(&[][..], |n| n);
            let within = next.iter().map(|&(from, to)| (from * 2, to * 2));
            for (from, to) in nodes[level].iter().copied().chain(within).collect::<Vec<_>>() {
                for node in rows((from, to.min(tree.size(level as u32)))) {
                    tree.measure(heights, &self.heights, level as u32, node);
                }
            }
        }
        let mut rects = each(&changed, |rect| sloping(rect, samples));
        let mut size = samples;
        for &rect in &rects {
            out.slopes.push(LevelPart { level: 0, from: rect.0, size: rect.1 - rect.0, texels: rows(rect).map(|at| slope(heights, at)).collect() });
        }
        for i in 0..self.slopes.len() {
            let (finer, coarser) = self.slopes.split_at_mut(i);
            let level = Arc::make_mut(&mut coarser[0]);
            let next = level.size;
            rects = each(&rects, |rect| smaller_slopes(rect, size, next));
            let above = |at: UVec2| finer.last().map_or_else(|| slope(heights, at), |level| level.get(at));
            for &rect in &rects {
                let texels: Vec<u32> = rows(rect).map(|at| mean(size, next, at, above)).collect();
                for (at, &texel) in rows(rect).zip(&texels) {
                    level.texels[(at.y * next.x + at.x) as usize] = texel;
                }
                out.slopes.push(LevelPart { level: i as u32 + 1, from: rect.0, size: rect.1 - rect.0, texels });
            }
            size = next;
        }
        out
    }
}

impl SlopeLevel {
    fn get(&self, at: UVec2) -> u32 {
        self.texels[(at.y * self.size.x + at.x) as usize]
    }
}

/// Every place in it, row after row.
fn rows((from, to): Rect) -> impl Iterator<Item = UVec2> {
    (from.y..to.y).flat_map(move |y| (from.x..to.x).map(move |x| UVec2::new(x, y)))
}

/// `f` of each, each once.
fn each(rects: &[Rect], f: impl Fn(Rect) -> Rect) -> Vec<Rect> {
    let mut next: Vec<Rect> = rects.iter().map(|&rect| f(rect)).collect();
    next.sort_by_key(|(from, to)| (from.to_array(), to.to_array()));
    next.dedup();
    next
}

/// Samples of the level after one of `samples`: every other, and the last.
fn half(samples: UVec2) -> UVec2 {
    (samples - 1).map(|cells| cells.div_ceil(2)) + 1
}

/// The sample `at` of the level after `heights`: its own there, averaged with those
/// around it (1 2 1 across, and down).
fn halved(heights: &Heights, at: UVec2) -> u16 {
    let at = (2 * at).min(heights.size() - 1);
    let sample = |x: u32, y: u32| u32::from(heights.get(x, y));
    let across = |y: u32| sample(at.x.saturating_sub(1), y) + 2 * sample(at.x, y) + sample(at.x + 1, y);
    ((across(at.y.saturating_sub(1)) + 2 * across(at.y) + across(at.y + 1) + 8) / 16) as u16
}

/// The slope at a sample.
fn slope(heights: &Heights, at: UVec2) -> u32 {
    let (before, after) = (at.saturating_sub(UVec2::ONE), (at + 1).min(heights.size() - 1));
    let sample = |x: u32, y: u32| f32::from(heights.get(x, y)) / 65535.0;
    packed(Vec2::new(
        (sample(after.x, at.y) - sample(before.x, at.y)) / (after.x - before.x) as f32,
        (sample(at.x, after.y) - sample(at.x, before.y)) / (after.y - before.y) as f32,
    ))
}

/// The slope at texel `at` of a level of `to` texels, after one of `from`:
/// the mean of those it covers there.
fn mean(from: UVec2, to: UVec2, at: UVec2, above: impl Fn(UVec2) -> u32) -> u32 {
    let end = (at + 1) * from;
    let covered = (at * from / to, UVec2::new(end.x.div_ceil(to.x), end.y.div_ceil(to.y)));
    let count = (covered.1 - covered.0).element_product();
    let sum: Vec2 = rows(covered).map(above).map(|s| Vec2::new(f16_value(s as u16), f16_value((s >> 16) as u16))).sum();
    packed(sum / count as f32)
}

fn packed(slope: Vec2) -> u32 {
    u32::from(f16_bits(slope.x)) | u32::from(f16_bits(slope.y)) << 16
}

/// The heights at one level of detail, as a texture's level: the sample at
/// column `x`, row `y` is `x * 2^level`, `y * 2^level` cells from the corner
/// (at the edge, if that's past it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeightLevel {
    pub width: u32,
    pub height: u32,
    pub texels: Vec<u16>,
}

/// What the renderer draws a [`Heightmap`] from.
#[derive(Debug, Clone, PartialEq)]
pub struct HeightmapData {
    /// The finest first, each half the size of the one before.
    pub levels: Vec<HeightLevel>,
    /// The slope at each sample across and down (two 16-bit floats, across in
    /// the low bits, the height's 0 to 1 per cell), then each smaller level, to 1 × 1.
    pub slopes: Vec<Vec<u32>>,
    /// To change both by, and pick patches from.
    pub pyramid: Arc<HeightPyramid>,
}

/// A quadtree over a heightmap: a node at level `l` is a patch of
/// [`PATCH`] cells of `2^l` samples a side, over four of the level below.
/// Each knows the lowest and highest anything drawn in it gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeightTree {
    pub cells: UVec2,
    levels: Vec<Nodes>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Nodes {
    size: UVec2,
    ranges: Vec<[u16; 2]>,
}

impl HeightTree {
    /// `node`'s range worked out again, of `heights` and their `smaller`
    /// levels: those of the level below must be right already.
    fn measure(&mut self, heights: &Heights, smaller: &[Heights], level: u32, node: UVec2) {
        let mut range = [u16::MAX, 0];
        let mut add = |[low, high]: [u16; 2]| range = [range[0].min(low), range[1].max(high)];
        // Its own heights, and those it turns into on its way to
        // the next level.
        let l = level as usize;
        let own = if l == 0 { Some(heights) } else { smaller.get(l - 1) };
        for (samples, side) in [(own, PATCH), (smaller.get(l), PATCH / 2)] {
            let Some(samples) = samples else { continue };
            for at in rows((node * side, (node * side + side + 1).min(samples.size()))) {
                let height = samples.get(at.x, at.y);
                add([height, height]);
            }
        }
        if let Some(below) = l.checked_sub(1).map(|l| &self.levels[l]) {
            for child in [UVec2::ZERO, UVec2::X, UVec2::Y, UVec2::ONE] {
                let child = 2 * node + child;
                if child.cmplt(below.size).all() {
                    add(below.ranges[(child.y * below.size.x + child.x) as usize]);
                }
            }
        }
        let nodes = &mut self.levels[l];
        nodes.ranges[(node.y * nodes.size.x + node.x) as usize] = range;
    }

    /// The coarsest level: one node.
    pub fn top(&self) -> u32 {
        self.levels.len() as u32 - 1
    }

    /// How many nodes `level` has, across and down.
    pub fn size(&self, level: u32) -> UVec2 {
        self.levels[level as usize].size
    }

    /// The lowest and highest in `node` (column, row) of `level`.
    pub fn range(&self, level: u32, node: UVec2) -> [u16; 2] {
        let nodes = &self.levels[level as usize];
        nodes.ranges[(node.y * nodes.size.x + node.x) as usize]
    }

    /// The cells `node` covers: from, to (not past the edge).
    pub fn covers(&self, level: u32, node: UVec2) -> (UVec2, UVec2) {
        let side = PATCH << level;
        (node * side, ((node + 1) * side).min(self.cells))
    }
}

impl Asset for Heightmap {
    type Data = HeightmapData;
    const KIND: &'static str = "heightmap";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::heightmap::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::heightmap::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::heightmap::release");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hills(width: u32, height: u32) -> Heightmap {
        Heightmap::from_fn(width, height, |p| 0.5 + 0.3 * (p.x * 9.0).sin() * (p.y * 7.0).cos() + 0.1 * (p.x * 90.0).sin()).unwrap()
    }

    #[test]
    fn levels_halve_and_keep_the_edge() {
        // Whole patches, a size that's no power of two, and a thin one.
        for (w, h, count) in [(257, 257, 4), (300, 200, 5), (33, 3, 1), (2, 2, 1), (130, 2, 4)] {
            let map = hills(w, h);
            let data = map.data();
            assert_eq!(data.levels.len(), count, "{w}×{h}");
            for (l, level) in data.levels.iter().enumerate() {
                assert_eq!((level.width, level.height), (data.levels[0].width >> l, data.levels[0].height >> l));
                assert_eq!(level.texels.len() as u32, level.width * level.height);
                // The far corner's sample is there.
                let last = map.cells().map(|c| c.div_ceil(1 << l));
                assert!(last.x < level.width && last.y < level.height, "{w}×{h} level {l}");
            }
            let tree = data.pyramid.tree();
            assert_eq!(tree.size(tree.top()), UVec2::ONE);
        }
    }

    /// A slope stays one at every level: averaging moves nothing sideways.
    #[test]
    fn averaging_keeps_a_slope() {
        let map = Heightmap::from_fn(257, 257, |p| p.x).unwrap();
        for (l, level) in map.data().levels.iter().enumerate() {
            for x in 1..256 >> l {
                let (got, want) = (level.texels[x as usize], map.heights.get(x << l, 0));
                assert!(got.abs_diff(want) <= 2, "level {l}, {x}: {got}, not {want}");
            }
        }
    }

    #[test]
    fn a_node_holds_whats_drawn_in_it() {
        let map = hills(300, 200);
        let data = map.data();
        let tree = data.pyramid.tree();
        for level in 0..=tree.top() {
            let size = tree.size(level);
            for node in (0..size.x * size.y).map(|i| UVec2::new(i % size.x, i / size.x)) {
                let [low, high] = tree.range(level, node);
                let (from, to) = tree.covers(level, node);
                assert!(from.cmplt(to).all());
                for y in from.y..=to.y {
                    for x in from.x..=to.x {
                        let h = map.heights.get(x, y);
                        assert!((low..=high).contains(&h), "level {level} {node}: {h} in {low}..={high}");
                    }
                }
            }
        }
    }

    #[test]
    fn heights_between_samples() {
        let map = Heightmap::new(2, 2, vec![0, 65535, 0, 65535]).unwrap();
        assert_eq!(map.height(Vec2::new(0.25, 0.7)), 0.25);
        assert_eq!((map.height(Vec2::splat(-3.0)), map.height(Vec2::splat(9.0))), (0.0, 1.0));
    }

    #[test]
    fn slopes_are_per_cell() {
        let map = Heightmap::from_fn(65, 65, |p| p.y).unwrap();
        let slopes = map.data().slopes;
        assert_eq!(slopes.len(), 7, "65, 32, 16, 8, 4, 2, 1");
        for level in &slopes {
            let [x, z] = [0, 16].map(|bits| f16_value((level[0] >> bits) as u16));
            assert!(x == 0.0 && (z - 1.0 / 64.0).abs() < 1e-4, "{x} {z}");
        }
    }

    /// A change made a part at a time is the same as making all of it again,
    /// in the textures too; and little is written.
    #[test]
    fn a_change_is_as_if_made_anew() {
        for (w, h) in [(257, 257), (300, 200), (33, 3), (2, 2), (130, 2), (258, 97)] {
            let map = hills(w, h);
            let data = map.data();
            let (mut heights, mut pyramid) = (map.heights.clone(), (*data.pyramid).clone());
            let (mut levels, mut slopes) = (data.levels, data.slopes);
            // In the middle, over a section's edge, in each corner that isn't the first.
            for (x, y, radius) in [(w / 2, h / 2, 3), (31, 32, 1), (w - 1, h - 1, 2), (w - 1, 0, 1), (0, h - 1, 40)] {
                let before = heights.clone();
                let from = UVec2::new(x, y).saturating_sub(UVec2::splat(radius));
                heights.edit(from, UVec2::new(x, y) + radius + 1, |at, was| was ^ (at.x * 977 + at.y * 31 + 5) as u16);
                let sections = heights.changed(&before).unwrap();
                let update = pyramid.update(&heights, &sections);
                if (w, radius) == (257, 3) {
                    let written: usize = update.heights.iter().map(|part| part.texels.len()).sum();
                    assert!(written < 257 * 257 / 8, "{written}");
                }
                for part in update.heights {
                    let level = &mut levels[part.level as usize];
                    for (at, texel) in rows((part.from, part.from + part.size)).zip(part.texels) {
                        level.texels[(at.y * level.width + at.x) as usize] = texel;
                    }
                }
                for part in update.slopes {
                    let width = (w >> part.level).max(1);
                    for (at, texel) in rows((part.from, part.from + part.size)).zip(part.texels) {
                        slopes[part.level as usize][(at.y * width + at.x) as usize] = texel;
                    }
                }
                let anew = Heightmap { heights: heights.clone() }.data();
                assert!(pyramid == *anew.pyramid, "{w}×{h} at {x} {y}");
                assert!(levels == anew.levels && slopes == anew.slopes, "{w}×{h} at {x} {y}: the textures");
            }
        }
    }

    #[test]
    fn bad_sizes_are_errors() {
        assert!(Heightmap::new(1, 5, vec![0; 5]).is_err());
        assert!(Heightmap::new(4, 4, vec![0; 15]).is_err());
        assert!(Heightmap::new(8193, 2, vec![0; 8193 * 2]).unwrap_err().contains("too big"));
    }
}
