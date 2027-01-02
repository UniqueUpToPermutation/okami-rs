//! The scene's ambient light (`Ambient`, docs/design/ambient.md): light
//! from every direction alike, and nothing else. Two rows of balls, rough
//! from left (0) to right (1), drawn by `engine:functions/cook_torrance`:
//!
//! * gold metal on top: a smooth metal reflects all of it (a mirror of a
//!   world the same everywhere), a rough one less;
//! * red plastic below: diffused, with a white sheen at the edges, where
//!   Fresnel reflects more.
//!
//! What each reflects is the environment BRDF table's (`okami_env_brdf`):
//! the test checks every ball's middle against it.
//!
//! Run with:   cargo run -p okami-visual --example ambient

mod common;

use common::{Example, Setup, Sim};
use okami_visual::{
    Ambient, Camera, Passes, PlacedCamera, Transform,
    glam::{Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<AmbientExample>();
}

struct AmbientExample;

const GOLD: Vec3 = Vec3::new(1.0, 0.78, 0.34);
const RED: Vec3 = Vec3::new(0.8, 0.08, 0.06);
/// The ambient light: white, colour times intensity.
const AMBIENT: f32 = 0.8;
const ROUGHNESS: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];

/// Ball `i` of a row: where it is (the metal row above the plastic one).
fn ball(i: usize, metal: bool) -> Vec3 {
    Vec3::new((i as f32 - 2.0) * 1.25, if metal { 0.65 } else { -0.65 }, 0.0)
}

fn camera() -> PlacedCamera {
    let lens = Camera { fov_y: 40f32.to_radians(), ..Default::default() };
    PlacedCamera::looking_at(lens, Vec3::new(0.0, 0.0, 6.5), Vec3::ZERO)
}

impl Example for AmbientExample {
    const TITLE: &'static str = "ambient";
    const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let sphere = setup.mesh("ball", MeshData::uv_sphere(0.5, 64, 32));
        let mut materials = Vec::new();
        for metal in [true, false] {
            for (i, &roughness) in ROUGHNESS.iter().enumerate() {
                let metallic = if metal { 1.0f32 } else { 0.0 };
                let name = format!("ball {i} {}", if metal { "metal" } else { "plastic" });
                let material = setup.graph_material(&name, "ambient", move |m| {
                    m.with_param("metallic", metallic).with_param("roughness", roughness)
                });
                materials.push((i, metal, material));
            }
        }

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.02, 0.02, 0.03, 1.0);
        sim.set_camera(camera().camera, camera().eye, Vec3::ZERO);
        let light = sim.spawn();
        sim.set(light, Ambient::new(Vec3::ONE, AMBIENT).with_occlusion(0.0));
        for (i, metal, material) in materials {
            let color = if metal { GOLD } else { RED };
            let entity = sim.spawn();
            sim.set(entity, MeshDraw::new(sphere.clone(), material).with_color(color.extend(1.0)));
            sim.set(entity, Transform::from_translation(ball(i, metal)));
        }
        Self
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/ambient.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use okami_visual::glam::Vec3;

    use super::*;

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<AmbientExample>();
    }

    /// The middle of each ball faces the camera (`n·v` = 1): there it
    /// shows `ambient · (diffuse · (1 − E) + E)`, `E = F0·a + b` from the
    /// table, as the CPU reads it. A table read the wrong way round, or not
    /// bound, would show elsewhere.
    #[test]
    fn each_ball_reflects_what_the_table_says() {
        let image = crate::common::Headless::<AmbientExample>::new().image();
        let view_proj = camera().view_proj(image.width() as f32 / image.height() as f32);
        let srgb = |c: f32| {
            let c = c.clamp(0.0, 1.0);
            let encoded = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
            (encoded * 255.0).round()
        };
        for metal in [true, false] {
            for (i, &roughness) in ROUGHNESS.iter().enumerate() {
                let color = if metal { GOLD } else { RED };
                let (f0, diffuse) = if metal { (color, Vec3::ZERO) } else { (Vec3::splat(0.04), color) };
                let table = okami_asset::env_brdf::lookup(1.0, roughness.max(0.045));
                let reflected = f0 * table.x + Vec3::splat(table.y);
                let expected = (diffuse * (Vec3::ONE - reflected) + reflected) * AMBIENT;

                let clip = view_proj * ball(i, metal).extend(1.0);
                let ndc = clip.truncate() / clip.w;
                let x = ((ndc.x * 0.5 + 0.5) * image.width() as f32) as u32;
                let y = ((0.5 - ndc.y * 0.5) * image.height() as f32) as u32;
                let pixel = image.get_pixel(x, y).0;
                for (channel, want) in expected.to_array().into_iter().enumerate() {
                    let (got, want) = (f32::from(pixel[channel]), srgb(want));
                    assert!(
                        (got - want).abs() <= 4.0,
                        "ball {i} ({}, roughness {roughness}): channel {channel} is {got}, the table says {want}",
                        if metal { "metal" } else { "plastic" }
                    );
                }
            }
        }
    }
}
