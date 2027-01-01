//! [`Ground`]: a terrain's surface, as what's on it asks of it.

use glam::{Vec2, Vec3};
use okami_geometry::Heights;
use okami_visual::{TextureCollection, terrain::Terrain};

/// A terrain's surface, in its entity's space. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Ground {
    heights: Heights,
    size: Vec3,
}

impl Ground {
    /// None: its heights haven't loaded, or it has no size.
    pub fn new(terrain: &Terrain, textures: &TextureCollection) -> Option<Self> {
        let size = Vec3::new(terrain.size.x, terrain.height, terrain.size.y);
        Self::of(textures.heights()?.clone(), size)
    }

    /// `heights` over `size` (y: how high the highest can be).
    pub fn of(heights: Heights, size: Vec3) -> Option<Self> {
        (size.is_finite() && size.x > 0.0 && size.z > 0.0).then_some(Self { heights, size })
    }

    /// Cells a metre, across and down.
    fn per_metre(&self) -> Vec2 {
        (self.heights.size() - 1).as_vec2() / Vec2::new(self.size.x, self.size.z)
    }

    /// Its height at `at` (x and z); past its edge, its edge's.
    pub fn height(&self, at: Vec2) -> f32 {
        let middle = (self.heights.size() - 1).as_vec2() * 0.5;
        self.heights.between(at * self.per_metre() + middle) * self.size.y
    }

    /// Which way it faces at `at`, unit length: over a cell each way.
    pub fn normal(&self, at: Vec2) -> Vec3 {
        let step = self.per_metre().max(Vec2::splat(1e-6)).recip();
        let rise = |by: Vec2| self.height(at - by) - self.height(at + by);
        Vec3::new(rise(Vec2::X * step.x) / (2.0 * step.x), 1.0, rise(Vec2::Y * step.y) / (2.0 * step.y)).normalize_or(Vec3::Y)
    }

    /// Whether `at` is over it.
    pub fn has(&self, at: Vec2) -> bool {
        at.abs().cmple(Vec2::new(self.size.x, self.size.z) * 0.5).all()
    }
}

/// (Quick: what's shared isn't compared.)
impl PartialEq for Ground {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size && self.heights == other.heights
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slope_has_its_height_and_faces_away_from_it() {
        // Up along x: 0 to 1 over four cells.
        let row = [0u16, 16384, 32768, 49151, 65535];
        let heights = Heights::new(5, 3, &row.repeat(3)).unwrap();
        let ground = Ground { heights, size: Vec3::new(8.0, 4.0, 2.0) };
        assert!((ground.height(Vec2::ZERO) - 2.0).abs() < 1e-3);
        assert!((ground.height(Vec2::new(1.0, 0.3)) - 2.5).abs() < 1e-3);
        assert!(ground.normal(Vec2::ZERO).distance(Vec3::new(-0.5, 1.0, 0.0).normalize()) < 1e-3);
        assert!(ground.has(Vec2::new(4.0, -1.0)) && !ground.has(Vec2::new(4.1, 0.0)));
    }
}
