//! Smooth edges (docs/design/antialiasing.md): the same scene without, with
//! **FXAA** (edges found in the finished picture) and with **MSAA** (four
//! samples a pixel).
//!
//! Everything in it is hard to draw without stairs: cubes and a fence turned
//! a little, posts a pixel or two wide far off, a pane of glass in front, lines of
//! debug drawing behind and over it all. In the window the three take turns,
//! two seconds each: a render profile each, which the scene asks for in turn.
//!
//! Run with:   cargo run -p okami-visual --example antialiasing

mod common;

use common::{Example, Setup, Sim};
use okami_ecs::Entity;
use okami_visual::{
    Antialiasing, BlendMode, Camera, Light, Profiles, RenderOptions, RenderProfile, SceneDraw, Transform,
    glam::{Quat, Vec3, Vec4},
    okami_asset::mesh::MeshData,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
};

fn main() {
    common::run::<AntialiasingExample<IN_TURN>>();
}

/// By [`Antialiasing::ALL`]'s order, or each in turn.
const IN_TURN: usize = 3;

struct AntialiasingExample<const MODE: usize> {
    scene: Entity,
}

impl<const MODE: usize> Example for AntialiasingExample<MODE> {
    const TITLE: &'static str = "antialiasing: none, FXAA, MSAA";
    const ANTIALIASING: Antialiasing = if MODE == IN_TURN { Antialiasing::None } else { Antialiasing::ALL[MODE] };
    // Its settings are switched while it runs: drawn before and after.
    const GOLDEN_DRAWS_ALL: bool = MODE == IN_TURN;

    fn profiles() -> Profiles {
        let profile = |mode: Antialiasing| {
            let table = toml::from_str(&format!("[antialiasing]\nmode = \"{}\"\n", mode.name())).unwrap();
            (mode.name().to_owned(), table)
        };
        Profiles::new(&RenderOptions::default(), &Antialiasing::ALL.map(profile).into()).unwrap()
    }

    fn init(setup: &mut Setup<'_>) -> Self {
        let cube = setup.mesh("cube", MeshData::cube(1.0));
        let flat = setup.graph_material("flat", "lights", |m| m.with_param("bumps", 0.0f32));
        let white = setup.texture("white", 1, 1, vec![255; 4]);
        let glass = setup.graph_material("glass", "sprite", move |m| m.with_blend(BlendMode::Alpha).with_texture_named("image", white.clone()));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.55, 0.65, 0.8, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 1.2, 5.0), Vec3::new(0.0, 0.8, 0.0));
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::ONE, 1.2));
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(0.6) * Quat::from_rotation_x(-0.8)));

        let mut slab = |at: Vec3, turned: Quat, size: Vec3, color: Vec3| {
            let entity = sim.spawn();
            sim.set(entity, Transform { translation: at, rotation: turned, scale: size });
            sim.set(entity, MeshDraw::new(cube.clone(), flat.clone()).with_color(color.extend(1.0)));
        };
        let dark = Vec3::new(0.12, 0.1, 0.1);
        slab(Vec3::new(-1.6, 0.9, 0.0), Quat::from_rotation_z(0.12) * Quat::from_rotation_y(0.5), Vec3::splat(1.3), Vec3::new(0.85, 0.3, 0.2));
        slab(Vec3::new(0.3, 0.7, 0.8), Quat::from_rotation_z(-0.35) * Quat::from_rotation_y(0.9), Vec3::splat(0.9), Vec3::new(0.9, 0.85, 0.7));
        for k in 0..9 {
            let along = k as f32;
            slab(Vec3::new(1.2 + 0.3 * along, 1.0, -0.6 * along), Quat::from_rotation_z(0.06), Vec3::new(0.05, 2.0, 0.05), dark);
        }
        for up in [0.5, 1.5] {
            slab(Vec3::new(2.4, up, -2.4), Quat::from_rotation_y(0.6f32.atan2(0.3)), Vec3::new(5.6, 0.06, 0.04), dark);
        }
        let pane = sim.spawn();
        sim.set(pane, Transform::from_translation(Vec3::new(-0.6, 1.3, 1.6)).with_rotation(Quat::from_rotation_z(0.2)));
        sim.set(pane, SpriteDraw::new(glass).with_color(Vec4::new(0.1, 0.35, 0.3, 0.5)));
        let scene = sim.spawn();
        sim.set(scene, RenderProfile::default());
        Self { scene }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        if MODE == IN_TURN {
            // (At the golden image's time, the last.)
            let turn = if cfg!(test) { time * 2.5 } else { time / 2.0 };
            let mode = Antialiasing::ALL[turn as usize % Antialiasing::ALL.len()];
            sim.set(self.scene, RenderProfile::new(mode.name()));
        }
    }

    fn debug(&mut self, _time: f64, draw: &mut SceneDraw) {
        let yellow = Vec4::new(1.0, 0.8, 0.0, 1.0);
        draw.depth_tested.line_width(Vec3::new(-3.0, 0.3, -0.3), Vec3::new(3.0, 1.0, -0.3), 2.0, yellow);
        draw.on_top.line_width(Vec3::new(-3.0, 2.2, 0.0), Vec3::new(3.0, 2.6, 0.0), 3.0, Vec4::new(0.0, 1.0, 0.0, 1.0));
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/antialiasing.<mode>.png` (see `common::assert_golden_image`).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{Headless, assert_golden_image};
    use image::{Rgba, RgbaImage};

    fn drawn<const MODE: usize>() -> RgbaImage {
        Headless::<AntialiasingExample<MODE>>::new().image()
    }

    #[test]
    fn matches_golden_images() {
        assert_golden_image("antialiasing.none", &drawn::<0>());
        assert_golden_image("antialiasing.fxaa", &drawn::<1>());
        assert_golden_image("antialiasing.msaa", &drawn::<2>());
    }

    /// Only edges change, and there's less of a step across them.
    #[test]
    fn only_edges_change() {
        let none = drawn::<0>();
        let off = |a: &Rgba<u8>, b: &Rgba<u8>| a.0.iter().zip(b.0).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
        for (mode, smooth) in [("fxaa", drawn::<1>()), ("msaa", drawn::<2>())] {
            let mut changed = 0;
            for (x, y, was) in none.enumerate_pixels() {
                if off(was, smooth.get_pixel(x, y)) <= 3 {
                    continue;
                }
                changed += 1;
                let round = (y.saturating_sub(2)..(y + 3).min(none.height()))
                    .flat_map(|y| (x.saturating_sub(2)..(x + 3).min(none.width())).map(move |x| (x, y)));
                let most = round.map(|(x, y)| off(was, none.get_pixel(x, y))).max();
                assert!(most > Some(3), "{mode}: {x}, {y} is beside no edge");
            }
            assert!((1_500..25_000).contains(&changed), "{mode}: {changed} pixels changed");
        }
    }

    /// Switched while it runs, each leaves nothing of itself behind.
    #[test]
    fn a_profile_switches_it() {
        assert_eq!(drawn::<IN_TURN>(), drawn::<2>());
    }
}
