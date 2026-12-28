//! The scene's lights (`Light` components, materials.md §6) and mesh
//! tangents (§8), drawn by the static mesh pass with a material graph
//! (`examples/materials/lights.material.toml`, a `for_each` over the
//! lights; it reloads when saved):
//!
//! * a floor, a ball and a cube, with ridges across their `u` direction
//!   (lit along their tangents: wrong tangents would light them wrongly);
//! * a dim blue-white sun, pointing down and away;
//! * three coloured point lights circling the ball, each fading out by
//!   its `range`.
//!
//! Run with:   cargo run -p okami-visual --example lights

mod common;

use common::{Example, Setup, Sim};
use okami_ecs::Entity;
use okami_visual::{
    Camera, Light, Passes, Transform,
    glam::{Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<LightsExample>();
}

struct LightsExample {
    lamps: Vec<Entity>,
    cube: Entity,
}

const LAMPS: [Vec3; 3] = [Vec3::new(1.0, 0.25, 0.2), Vec3::new(0.2, 1.0, 0.35), Vec3::new(0.3, 0.45, 1.0)];

impl Example for LightsExample {
    const TITLE: &'static str = "lights";
    const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let floor_mesh = setup.mesh("floor", MeshData::quad(8.0));
        let ball_mesh = setup.mesh("ball", MeshData::uv_sphere(1.0, 64, 32));
        let cube_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let floor_material = setup.graph_material("floor", "lights", |m| m.with_param("bumps", 8.0f32));
        let bumpy = setup.graph_material("bumpy", "lights", |m| m.with_param("bumps", 3.0f32));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.01, 0.01, 0.02, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 3.2, 6.0), Vec3::new(0.0, 0.6, 0.0));

        let floor = sim.spawn();
        sim.set(floor, MeshDraw::new(floor_mesh, floor_material).with_color(Vec4::new(0.8, 0.8, 0.8, 1.0)));
        sim.set(floor, Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)));

        let ball = sim.spawn();
        sim.set(ball, MeshDraw::new(ball_mesh, bumpy.clone()));
        sim.set(ball, Transform::from_translation(Vec3::new(-0.8, 1.0, 0.0)));

        let cube = sim.spawn();
        sim.set(cube, MeshDraw::new(cube_mesh, bumpy).with_color(Vec4::new(1.0, 0.85, 0.6, 1.0)));

        // The sun: -Z turned to point down and away from the camera.
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(0.6, 0.7, 1.0), 0.35));
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_x(-1.0)));

        let lamps = LAMPS
            .iter()
            .map(|&color| {
                let lamp = sim.spawn();
                sim.set(lamp, Light::point(color, 4.0, 5.0));
                lamp
            })
            .collect();
        Self { lamps, cube }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let t = time as f32;
        for (i, &lamp) in self.lamps.iter().enumerate() {
            let angle = t * 0.8 + i as f32 * std::f32::consts::TAU / 3.0;
            sim.set(lamp, Transform::from_translation(Vec3::new(angle.cos() * 2.2, 1.4, angle.sin() * 2.2)));
        }
        sim.set(
            self.cube,
            Transform::from_translation(Vec3::new(1.4, 0.5, 0.6)).with_rotation(Quat::from_rotation_y(t * 0.5 + 0.4)),
        );
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/lights.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::LightsExample>();
    }
}
