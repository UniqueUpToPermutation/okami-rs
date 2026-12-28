//! Shadows (`MeshShadow`, each mesh kind's shadow sub-block, then read by
//! every lit shader): a low sun casting a floor's worth of shadows from a
//! ball, a pillar and a turning cube, and a point light circling them that
//! casts none (only the sun's light is held back). The material is
//! `examples/materials/lights.material.toml`, unchanged: its lights'
//! attenuation brings the shadows in.
//!
//! Run with:   cargo run -p okami-visual --example shadow_pass

mod common;

use common::{Example, Setup, Sim};
use okami_ecs::Entity;
use okami_visual::{
    Camera, Light, Passes, ShadowSettings, Transform,
    glam::{Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<ShadowExample>();
}

struct ShadowExample {
    cube: Entity,
    lamp: Entity,
}

impl Example for ShadowExample {
    const TITLE: &'static str = "shadows";
    const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 16.0, ..ShadowSettings::DEFAULT };

    fn init(setup: &mut Setup<'_>) -> Self {
        let floor_mesh = setup.mesh("floor", MeshData::quad(10.0));
        let ball_mesh = setup.mesh("ball", MeshData::uv_sphere(0.7, 48, 24));
        let cube_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let flat = setup.graph_material("flat", "lights", |m| m.with_param("bumps", 0.0f32));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.02, 0.02, 0.03, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 4.5, 7.0), Vec3::new(0.0, 0.5, 0.0));

        let floor = sim.spawn();
        sim.set(floor, MeshDraw::new(floor_mesh, flat.clone()).with_color(Vec4::new(0.85, 0.85, 0.85, 1.0)));
        sim.set(floor, Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)));

        let ball = sim.spawn();
        sim.set(ball, MeshDraw::new(ball_mesh, flat.clone()).with_color(Vec4::new(0.9, 0.5, 0.4, 1.0)));
        sim.set(ball, Transform::from_translation(Vec3::new(-1.6, 0.7, 0.4)));

        let pillar = sim.spawn();
        sim.set(pillar, MeshDraw::new(cube_mesh.clone(), flat.clone()).with_color(Vec4::new(0.5, 0.7, 0.9, 1.0)));
        sim.set(pillar, Transform::from_translation(Vec3::new(0.2, 1.25, -1.2)).with_scale(Vec3::new(0.5, 2.5, 0.5)));

        let cube = sim.spawn();
        sim.set(cube, MeshDraw::new(cube_mesh, flat).with_color(Vec4::new(1.0, 0.85, 0.5, 1.0)));

        // A low sun from the back left, casting shadows (up to 16 units from
        // the camera: `SHADOWS`).
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.95, 0.85), 1.2).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(-0.7) * Quat::from_rotation_x(-0.6)));

        let lamp = sim.spawn();
        sim.set(lamp, Light::point(Vec3::new(0.3, 0.5, 1.0), 3.0, 5.0));
        Self { cube, lamp }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let t = time as f32;
        sim.set(
            self.cube,
            Transform::from_translation(Vec3::new(1.6, 0.6, 0.8)).with_rotation(Quat::from_rotation_y(t * 0.6 + 0.3)),
        );
        let angle = t * 0.7;
        sim.set(self.lamp, Transform::from_translation(Vec3::new(angle.cos() * 2.5, 1.2, angle.sin() * 2.5)));
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/shadow_pass.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::ShadowExample>();
    }
}
