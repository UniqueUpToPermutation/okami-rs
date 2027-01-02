//! Cascaded shadows: a row of pillars running 50 units away from a low
//! camera, a low sun casting their shadows across a long floor. Shadows
//! reach 60 units from the camera, in 4 cascades (the render settings,
//! `SHADOWS`: a project's `[shadows]` in `config/render.toml`): a shadow map per
//! slice of the view, the near ones small (sharp shadows at your feet), the
//! far ones large. The tests draw it with 4 cascades and with 1 (one map
//! over the whole distance: the near shadows blurred and blocky), to
//! compare: `examples/golden/shadow_cascades.png` and
//! `shadow_cascades.one.png`.
//!
//! `CascadesExample<N>` is the example with `N` cascades: a const generic,
//! so each test names its own version (see `tonemap_pass.rs`). With `ASKS`,
//! its scene asks for a render profile (docs/design/profiles.md) after
//! half a second: one cascade, in place of the project's.
//!
//! `Blending` (tests only) is a trellis overhead, its bars' shadows running
//! away from the camera through every cascade: without `ShadowSettings::blend`
//! a line shows across them where each coarser map takes over.
//!
//! Run with:   cargo run -p okami-visual --example shadow_cascades

mod common;

use common::{Example, Setup, Sim};
use okami_ecs::Entity;
use okami_visual::{
    Camera, Light, Passes, Profiles, RenderOptions, RenderProfile, ShadowSettings, Transform,
    glam::{Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<CascadesExample>();
}

// Its entities are read by the tests only.
#[cfg_attr(not(test), allow(dead_code))]
struct CascadesExample<const N: u32 = 4, const ASKS: bool = false> {
    floor: Entity,
    /// From beside the camera to 50 units away.
    pillars: Vec<Entity>,
    /// Near the camera.
    balls: Vec<Entity>,
}

impl<const N: u32, const ASKS: bool> Example for CascadesExample<N, ASKS> {
    const TITLE: &'static str = "shadow cascades";
    const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };
    // One cascade keeps the old default map size, 2048 (owner's pick):
    // at 1024, stretched over the whole distance, the shadows near the
    // camera lose touch with what casts them.
    const SHADOWS: ShadowSettings = ShadowSettings {
        distance: 60.0,
        cascades: N,
        map_size: if N == 1 { 2048 } else { ShadowSettings::DEFAULT.map_size },
        ..ShadowSettings::DEFAULT
    };

    // Its settings are switched while it runs: drawn before and after.
    const GOLDEN_DRAWS_ALL: bool = ASKS;

    fn profiles() -> Profiles {
        let shadows = ShadowSettings { cascades: 1, map_size: 2048, ..Self::SHADOWS };
        Profiles::new([("one".to_owned(), RenderOptions { shadows, ..RenderOptions::default() }, false)])
    }

    fn init(setup: &mut Setup<'_>) -> Self {
        let floor_mesh = setup.mesh("floor", MeshData::quad(120.0));
        let cube_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let ball_mesh = setup.mesh("ball", MeshData::uv_sphere(0.35, 32, 16));
        let flat = setup.graph_material("flat", "lights", |m| m.with_param("bumps", 0.0f32));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.35, 0.45, 0.6, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(1.5, 1.6, 4.0), Vec3::new(-0.5, 0.6, -6.0));

        let floor = sim.spawn();
        sim.set(floor, MeshDraw::new(floor_mesh, flat.clone()).with_color(Vec4::new(0.8, 0.78, 0.72, 1.0)));
        sim.set(floor, Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)));

        // Pillars every 4 units, from beside the camera to 50 away.
        let mut pillars = Vec::new();
        for i in 0..13 {
            let pillar = sim.spawn();
            pillars.push(pillar);
            let z = 1.0 - 4.0 * i as f32;
            sim.set(pillar, MeshDraw::new(cube_mesh.clone(), flat.clone()).with_color(Vec4::new(0.55, 0.65, 0.8, 1.0)));
            sim.set(pillar, Transform::from_translation(Vec3::new(-1.5, 1.5, z)).with_scale(Vec3::new(0.4, 3.0, 0.4)));
        }
        // Small things near the camera: their shadows show the near map's detail.
        let mut balls = Vec::new();
        for (i, x) in [1.2f32, 0.4, -0.4].into_iter().enumerate() {
            let ball = sim.spawn();
            balls.push(ball);
            sim.set(ball, MeshDraw::new(ball_mesh.clone(), flat.clone()).with_color(Vec4::new(0.9, 0.45, 0.35, 1.0)));
            sim.set(ball, Transform::from_translation(Vec3::new(x, 0.35, 0.8 - i as f32 * 0.9)));
        }

        // A low sun from the left, so the pillars' shadows fall across the
        // floor in front of the camera. (From the right, the `lights`
        // material's fixed tilt of its normals turns the floor away from it.)
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.92, 0.8), 1.4).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(-1.2) * Quat::from_rotation_x(-0.45)));
        Self { floor, pillars, balls }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        if ASKS {
            sim.set(self.floor, RenderProfile::new(if time < 0.5 { "" } else { "one" }));
        }
    }
}

/// A trellis's shadows, running from the camera through every cascade.
#[cfg(test)]
struct Blending;

#[cfg(test)]
impl Example for Blending {
    const TITLE: &'static str = "blending cascades";
    const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 60.0, ..ShadowSettings::DEFAULT };

    fn init(setup: &mut Setup<'_>) -> Self {
        let floor_mesh = setup.mesh("floor", MeshData::quad(160.0));
        let bar_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let flat = setup.graph_material("flat", "lights", |m| m.with_param("bumps", 0.0f32));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.35, 0.45, 0.6, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 2.2, 6.0), Vec3::new(0.0, 0.0, -2.0));

        let floor = sim.spawn();
        sim.set(floor, MeshDraw::new(floor_mesh, flat.clone()).with_color(Vec4::new(0.8, 0.78, 0.72, 1.0)));
        sim.set(floor, Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)));
        for i in -14..=14 {
            let bar = sim.spawn();
            let at = Transform::from_translation(Vec3::new(i as f32 * 0.45, 4.5, -10.0));
            sim.set(bar, MeshDraw::new(bar_mesh.clone(), flat.clone()));
            sim.set(bar, at.with_rotation(Quat::from_rotation_y(0.12)).with_scale(Vec3::new(0.1, 0.1, 70.0)));
        }
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.92, 0.8), 1.4).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(-0.5) * Quat::from_rotation_x(-1.0)));
        Self
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/shadow_cascades.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use crate::common::{Headless, assert_golden_image};

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::CascadesExample>();
    }

    /// One cascade over the whole distance, for comparison.
    #[test]
    fn one_cascade_matches_golden_image() {
        assert_golden_image("shadow_cascades.one", &Headless::<crate::CascadesExample<1>>::new().image());
    }

    /// No line across the shadows where a coarser map takes over.
    #[test]
    fn blending_matches_golden_image() {
        assert_golden_image("shadow_cascades.blend", &Headless::<crate::Blending>::new().image());
    }

    /// The project's 4 cascades, then the profile's one: the same picture as
    /// if the project had one.
    #[test]
    fn a_scene_asks_for_a_profile_while_it_runs() {
        let headless = Headless::<crate::CascadesExample<4, true>>::new();
        assert_eq!(headless.visible().frustums(), 2);
        assert_golden_image("shadow_cascades.one", &headless.image());
    }

    /// Every mesh has a box; each view (the camera, then the 4 cascades,
    /// near to far) sees what's in it. The camera sees every pillar, the
    /// balls and the floor; the near cascade the balls and the nearest
    /// pillars, not the far ones; the far cascade the last pillar, 50 units
    /// away. (The far cascade sees the balls too: its map is fitted around
    /// a sphere of its slice, 60 units across, reaching back towards the
    /// light, so it covers the camera's feet as well.)
    #[test]
    fn each_view_sees_its_part_of_the_scene() {
        // The one view's frustums: its camera's, then its cascades'.
        const MAIN_VIEW: usize = 0;
        let cascade_view = |i: usize| 1 + i;
        let headless = Headless::<crate::CascadesExample>::new();
        let x = headless.example();
        let visible = headless.visible();
        assert_eq!(headless.bounds_len(), 1 + 13 + 3);
        assert_eq!(visible.frustums(), 1 + 4);
        for view in 0..5 {
            assert!(visible.sees(view, x.floor), "view {view} sees the floor");
        }
        for &ball in &x.balls {
            assert!(visible.sees(MAIN_VIEW, ball) && visible.sees(cascade_view(0), ball), "a ball");
        }
        for (i, &pillar) in x.pillars.iter().enumerate() {
            assert!(visible.sees(MAIN_VIEW, pillar), "the camera sees pillar {i}");
            assert_eq!(visible.sees(cascade_view(0), pillar), i < 2, "the near cascade and pillar {i}");
        }
        let last = *x.pillars.last().unwrap();
        assert!(visible.sees(cascade_view(3), last), "the far cascade sees the far pillar");
        assert!(!visible.sees(cascade_view(1), last), "the second cascade doesn't");
    }

    /// One cascade: two views.
    #[test]
    fn one_cascade_is_one_more_view() {
        assert_eq!(Headless::<crate::CascadesExample<1>>::new().visible().frustums(), 2);
    }
}
