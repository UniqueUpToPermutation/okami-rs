//! [`Scene2D`]: the mark of a 2D scene (docs/design/2d.md §3).

use okami_ecs::Component;
use serde::{Deserialize, Serialize};

/// On a scene file's top entity: the scene is 2D. Its cameras look down
/// −Z, orthographic; its grids are `PixelGrid`s in the XY plane. The
/// scene editor views it flat (panning along X and Y, zooming), and the
/// game may read it (to snap to whole art pixels, say).
///
/// ```toml
/// [[entity]]
/// name = "level"
/// [entity.Scene2D]
/// pixels_per_unit = 16        # art pixels in a world unit (a cell)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene2D {
    /// How many art pixels a world unit is (a 16 × 16 sprite fills a 1 × 1 cell).
    #[serde(default = "sixteen")]
    pub pixels_per_unit: f32,
}

fn sixteen() -> f32 {
    16.0
}

impl Default for Scene2D {
    fn default() -> Self {
        Self { pixels_per_unit: sixteen() }
    }
}

impl Component for Scene2D {}

impl Scene2D {
    /// `x` (world units) snapped to the nearest whole art pixel.
    pub fn snap(&self, x: f32) -> f32 {
        let ppu = self.pixels_per_unit.max(f32::EPSILON);
        (x * ppu).round() / ppu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_with_its_default_and_snaps_to_art_pixels() {
        let scene: Scene2D = toml::from_str("").unwrap();
        assert_eq!(scene, Scene2D::default());
        let scene: Scene2D = toml::from_str("pixels_per_unit = 8").unwrap();
        assert_eq!(scene.snap(1.06), 1.0);
        assert_eq!(scene.snap(1.07), 1.125);
        assert!(toml::from_str::<Scene2D>("pixels = 8").is_err(), "unknown fields are refused");
    }
}
