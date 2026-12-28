//! Culling (docs/design/visibility.md): a field of 24 × 24 pillars on a
//! floor, 100 units across, seen from a camera in its middle, a sun
//! casting their shadows in 4 cascades. The camera sees a wedge of the
//! field; each pass draws only what its view sees (the camera's colour and
//! ID passes, each cascade's shadow map). Every fourth pillar turns, so
//! boxes move in the tree every frame. Above some pillars float sprites
//! (fixed ones spinning, upright and camera-facing billboards) and
//! numbers (text), culled the same way.
//!
//! `CullingExample<CULL, BOUNDS, TREE>`: culling on or off
//! (`VisibilitySettings`; the picture is the same), each thing's box drawn
//! or not (`show_bounds`), the tree of them too (`show_tree`). The tests compare the picture with culling on and off,
//! count what the camera's pass draws, and keep a picture of the boxes
//! and one of the tree (`examples/golden/culling.{bounds,tree}.png`).
//!
//! Run with:   cargo run -p okami-visual --example culling

mod common;
mod field;

use common::{Example, Setup, Sim};
use field::Field;
use okami_visual::{
    Camera, Light, Passes, ShadowSettings, Transform, VisibilitySettings,
    glam::{Quat, Vec3, Vec4},
};

fn main() {
    common::run::<CullingExample>();
}

struct CullingExample<const CULL: bool = true, const BOUNDS: bool = false, const TREE: bool = false> {
    field: Field,
}

impl<const CULL: bool, const BOUNDS: bool, const TREE: bool> Example for CullingExample<CULL, BOUNDS, TREE> {
    const TITLE: &'static str = "culling";
    const PASSES: Passes = Passes { meshes: true, sprites: true, texts: true, debug: true, ..Passes::NONE };
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 60.0, cascades: 4, ..ShadowSettings::DEFAULT };
    const VISIBILITY: VisibilitySettings = VisibilitySettings { cull: CULL, show_bounds: BOUNDS, show_tree: TREE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let field = Field::new(setup);
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.35, 0.45, 0.6, 1.0);
        // In the middle of the field, looking towards one side: most of it
        // is behind or beside the camera.
        sim.set_camera(Camera::default(), Vec3::new(0.0, 3.5, 0.0), Vec3::new(20.0, 0.5, -8.0));
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.92, 0.8), 1.4).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(-0.6) * Quat::from_rotation_x(-0.7)));
        Self { field }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        self.field.animate(time, sim);
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/culling.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use crate::common::{Headless, assert_golden_image};
    /// The one view's camera frustum (`FrameInfo::frustums`).
    const MAIN_VIEW: usize = 0;

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::CullingExample>();
    }

    /// Each thing's box drawn over the scene (`show_bounds`).
    #[test]
    fn bounds_match_golden_image() {
        assert_golden_image("culling.bounds", &Headless::<crate::CullingExample<true, true>>::new().image());
    }

    /// The tree drawn over the scene (`show_tree`).
    #[test]
    fn tree_matches_golden_image() {
        assert_golden_image("culling.tree", &Headless::<crate::CullingExample<true, false, true>>::new().image());
    }

    /// Culling only leaves out what nobody would see: the picture with it
    /// off is the same.
    #[test]
    fn culling_off_draws_the_same_picture() {
        let culled = Headless::<crate::CullingExample<true>>::new().image();
        let everything = Headless::<crate::CullingExample<false>>::new().image();
        let different = culled.pixels().zip(everything.pixels()).filter(|(a, b)| a != b).count();
        assert_eq!(different, 0, "{different} pixels differ");
    }

    /// The camera's pass draws what the camera sees: every mesh, sprite
    /// and text it sees, and far fewer than there are.
    #[test]
    fn the_camera_draws_only_what_it_sees() {
        let headless = Headless::<crate::CullingExample>::new();
        let x = &headless.example().field;
        let visible = headless.visible();
        let all = 1 + x.pillars.len();
        assert_eq!(headless.bounds_len(), all + x.sprites.len() + x.labels.len(), "everything drawn has a box");
        let seen = x.pillars.iter().chain([&x.floor]).filter(|&&e| visible.sees(MAIN_VIEW, e)).count();
        let drawn = headless.mesh_instances(MAIN_VIEW) as usize;
        assert_eq!(drawn, seen, "the camera's pass draws what it sees");
        assert!(drawn > 20 && drawn < all / 2, "{drawn} of {all} drawn");

        let sprites = x.sprites.iter().filter(|&&e| visible.sees(MAIN_VIEW, e)).count();
        assert_eq!(headless.sprite_instances() as usize, sprites, "the sprites it sees");
        assert!(sprites > 3 && sprites < x.sprites.len() / 2, "{sprites} of {} sprites drawn", x.sprites.len());
        let labels = x.labels.iter().filter(|&&e| visible.sees(MAIN_VIEW, e)).count();
        assert!(labels > 3 && labels < x.labels.len() / 2, "{labels} of {} labels seen", x.labels.len());

        let everything = Headless::<crate::CullingExample<false>>::new();
        assert_eq!(everything.mesh_instances(MAIN_VIEW) as usize, all, "culling off: all of them");
        assert_eq!(everything.sprite_instances() as usize, x.sprites.len());
        assert!(everything.glyph_instances() > headless.glyph_instances(), "culling off: more glyphs drawn");
    }
}
