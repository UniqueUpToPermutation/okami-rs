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

use crate::{Asset, ContentPort, LoadRequest, Loaded, Registry, Release, Resource, env_brdf::bake::f16_bits};

/// Cells along a patch's side, whatever its level: what one draw's grid
/// has (docs/design/terrain.md).
pub const PATCH: u32 = 32;

/// The widest texture every GPU takes: a heightmap's (padded) must fit.
const MAX_TEXTURE: u32 = 8192;

/// Heights on a grid. See the [module docs](self).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heightmap {
    /// Samples across (x) and down (z), at least 2 each.
    pub width: u32,
    pub height: u32,
    /// Row after row, 0 the lowest there can be, 65535 the highest.
    heights: Arc<[u16]>,
}

impl Heightmap {
    /// `heights`: `width × height` samples, row after row.
    pub fn new(width: u32, height: u32, heights: Vec<u16>) -> Result<Self, String> {
        if width < 2 || height < 2 {
            return Err(format!("a heightmap needs at least 2 × 2 samples, not {width} × {height}"));
        }
        if heights.len() != width as usize * height as usize {
            return Err(format!("{} heights for a heightmap of {width} × {height}", heights.len()));
        }
        let map = Self { width, height, heights: heights.into() };
        let size = map.texture_size();
        if size.max_element() > MAX_TEXTURE {
            return Err(format!("a heightmap of {width} × {height} samples is too big (about 7900 a side at most)"));
        }
        Ok(map)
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

    pub fn heights(&self) -> &[u16] {
        &self.heights
    }

    /// The heights, shared rather than copied: what a collider holds.
    pub fn shared_heights(&self) -> Arc<[u16]> {
        self.heights.clone()
    }

    /// Cells across and down: one fewer than samples.
    pub fn cells(&self) -> UVec2 {
        UVec2::new(self.width - 1, self.height - 1)
    }

    /// The height, 0 to 1, `at` so many cells across and down (between the
    /// four samples around it; past the edge, the edge's).
    pub fn height(&self, at: Vec2) -> f32 {
        let at = at.max(Vec2::ZERO).min(self.cells().as_vec2());
        let cell = at.as_uvec2().min(self.cells() - 1);
        let part = at - cell.as_vec2();
        let sample = |x: u32, y: u32| f32::from(self.heights[((cell.y + y) * self.width + cell.x + x) as usize]);
        let row = |y| sample(0, y) + (sample(1, y) - sample(0, y)) * part.x;
        (row(0) + (row(1) - row(0)) * part.y) / 65535.0
    }

    /// Levels of detail: one patch covers it all at the last.
    fn level_count(&self) -> u32 {
        let patches = self.cells().max_element().div_ceil(PATCH);
        patches.next_power_of_two().trailing_zeros() + 1
    }

    /// The heights texture's: room at every level for the sample at the
    /// far edge (GPUs halve a texture's size per level, rounding down).
    fn texture_size(&self) -> UVec2 {
        let coarsest = 1 << (self.level_count() - 1);
        let pad = |n: u32| n.next_multiple_of(coarsest) + coarsest;
        UVec2::new(pad(self.cells().x), pad(self.cells().y))
    }

    /// What the renderer draws from.
    pub fn data(&self) -> HeightmapData {
        let levels = self.levels();
        let tree = Arc::new(HeightTree::new(self.cells(), &levels));
        HeightmapData { levels, slopes: self.slopes(), tree }
    }

    fn levels(&self) -> Vec<HeightLevel> {
        let full = self.texture_size();
        let mut kept: Vec<u16> = self.heights.to_vec();
        let mut samples = UVec2::new(self.width, self.height);
        let mut levels = Vec::new();
        for level in 0..self.level_count() {
            if level > 0 {
                (samples, kept) = halved(samples, &kept);
            }
            let size = full >> level;
            // Past the last sample: it again.
            let texels = (0..size.x * size.y)
                .map(|i| {
                    let at = UVec2::new(i % size.x, i / size.x).min(samples - 1);
                    kept[(at.y * samples.x + at.x) as usize]
                })
                .collect();
            levels.push(HeightLevel { width: size.x, height: size.y, texels });
        }
        levels
    }

    /// How much the height (0 to 1) changes from a cell to the next, across
    /// and down, at each sample, then each smaller level.
    fn slopes(&self) -> Vec<Vec<u8>> {
        let (w, h) = (self.width as usize, self.height as usize);
        let sample = |x: usize, y: usize| f32::from(self.heights[y * w + x]) / 65535.0;
        let mut size = (w, h);
        let mut slopes: Vec<Vec2> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let (left, right) = (x.saturating_sub(1), (x + 1).min(w - 1));
                let (up, down) = (y.saturating_sub(1), (y + 1).min(h - 1));
                Vec2::new(
                    (sample(right, y) - sample(left, y)) / (right - left) as f32,
                    (sample(x, down) - sample(x, up)) / (down - up) as f32,
                )
            })
            .collect();
        let mut levels = Vec::new();
        loop {
            let bytes = slopes.iter().flat_map(|s| [s.x, s.y]).flat_map(|v| f16_bits(v).to_le_bytes()).collect();
            levels.push(bytes);
            if size == (1, 1) {
                return levels;
            }
            let next = ((size.0 / 2).max(1), (size.1 / 2).max(1));
            // Each texel, the mean of those it covers.
            slopes = (0..next.0 * next.1)
                .map(|i| {
                    let (x, y) = (i % next.0, i / next.0);
                    let covered = |at: usize, from: usize, to: usize| at * from / to..((at + 1) * from).div_ceil(to);
                    let (xs, ys) = (covered(x, size.0, next.0), covered(y, size.1, next.1));
                    let count = (xs.len() * ys.len()) as f32;
                    ys.flat_map(|y| xs.clone().map(move |x| (x, y))).map(|(x, y)| slopes[y * size.0 + x]).sum::<Vec2>() / count
                })
                .collect();
            size = next;
        }
    }
}

/// Every other sample of `heights`, and the last, each averaged with those
/// around it (1 2 1 across, and down).
fn halved(samples: UVec2, heights: &[u16]) -> (UVec2, Vec<u16>) {
    let size = (samples - 1).map(|cells| cells.div_ceil(2)) + 1;
    let at = |x: u32, y: u32| u32::from(heights[(y.min(samples.y - 1) * samples.x + x.min(samples.x - 1)) as usize]);
    let across = |x: u32, y: u32| at(x.saturating_sub(1), y) + 2 * at(x, y) + at(x + 1, y);
    let halved = (0..size.x * size.y)
        .map(|i| {
            let at = (2 * UVec2::new(i % size.x, i / size.x)).min(samples - 1);
            let sum = across(at.x, at.y.saturating_sub(1)) + 2 * across(at.x, at.y) + across(at.x, (at.y + 1).min(samples.y - 1));
            ((sum + 8) / 16) as u16
        })
        .collect();
    (size, halved)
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
    /// The slope at each sample across and down (two 16-bit floats, the
    /// height's 0 to 1 per cell), then each smaller level, to 1 × 1.
    pub slopes: Vec<Vec<u8>>,
    pub tree: Arc<HeightTree>,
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
    fn new(cells: UVec2, heights: &[HeightLevel]) -> Self {
        let mut levels: Vec<Nodes> = Vec::new();
        for level in 0..heights.len() {
            let size = cells.map(|n| n.div_ceil(PATCH << level));
            let ranges = (0..size.x * size.y)
                .map(|i| {
                    let node = UVec2::new(i % size.x, i / size.x);
                    let mut range = [u16::MAX, 0];
                    let mut add = |[low, high]: [u16; 2]| range = [range[0].min(low), range[1].max(high)];
                    // Its own heights, and those it turns into on its way to
                    // the next level.
                    for (texels, side) in [(Some(&heights[level]), PATCH), (heights.get(level + 1), PATCH / 2)] {
                        let Some(texels) = texels else { continue };
                        let first = node * side;
                        for y in first.y..=(first.y + side).min(texels.height - 1) {
                            let row = (y * texels.width) as usize;
                            let (from, to) = (first.x as usize, (first.x + side).min(texels.width - 1) as usize);
                            texels.texels[row + from..=row + to].iter().for_each(|&h| add([h, h]));
                        }
                    }
                    if let Some(below) = levels.last() {
                        for child in [UVec2::ZERO, UVec2::X, UVec2::Y, UVec2::ONE] {
                            let child = 2 * node + child;
                            if child.cmplt(below.size).all() {
                                add(below.ranges[(child.y * below.size.x + child.x) as usize]);
                            }
                        }
                    }
                    range
                })
                .collect();
            levels.push(Nodes { size, ranges });
        }
        Self { cells, levels }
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
            assert_eq!(data.tree.size(data.tree.top()), UVec2::ONE);
        }
    }

    /// A slope stays one at every level: averaging moves nothing sideways.
    #[test]
    fn averaging_keeps_a_slope() {
        let map = Heightmap::from_fn(257, 257, |p| p.x).unwrap();
        for (l, level) in map.data().levels.iter().enumerate() {
            for x in 1..256 >> l {
                let (got, want) = (level.texels[x as usize], map.heights[(x << l) as usize]);
                assert!(got.abs_diff(want) <= 2, "level {l}, {x}: {got}, not {want}");
            }
        }
    }

    #[test]
    fn a_node_holds_whats_drawn_in_it() {
        let map = hills(300, 200);
        let data = map.data();
        let tree = &data.tree;
        for level in 0..=tree.top() {
            let size = tree.size(level);
            for node in (0..size.x * size.y).map(|i| UVec2::new(i % size.x, i / size.x)) {
                let [low, high] = tree.range(level, node);
                let (from, to) = tree.covers(level, node);
                assert!(from.cmplt(to).all());
                for y in from.y..=to.y {
                    for x in from.x..=to.x {
                        let h = map.heights[(y * map.width + x) as usize];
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
            let [x, z] = [0, 2].map(|i| crate::env_brdf::bake::f16_value(u16::from_le_bytes([level[i], level[i + 1]])));
            assert!(x == 0.0 && (z - 1.0 / 64.0).abs() < 1e-4, "{x} {z}");
        }
    }

    #[test]
    fn bad_sizes_are_errors() {
        assert!(Heightmap::new(1, 5, vec![0; 5]).is_err());
        assert!(Heightmap::new(4, 4, vec![0; 15]).is_err());
        assert!(Heightmap::new(8193, 2, vec![0; 8193 * 2]).unwrap_err().contains("too big"));
    }
}
