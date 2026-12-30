//! Debug text (design/debug-draw.md), drawn for one frame only like the
//! rest of debug drawing, in the renderer's own font:
//!
//! * a label over the ball, following it, and one per corner of the cube's
//!   floor: the same size however far, facing the camera;
//! * two labels behind the cube, one hidden by it, one on top;
//! * a sign lying on the floor, and one standing, at world sizes;
//! * lines of text on the screen, their columns lined up, over a bright
//!   square (each letter has a dark edge).
//!
//! Run with:   cargo run -p okami-visual --example debug_text

mod common;

use common::{Example, Setup, Sim};
use okami_ecs::Entity;
use okami_visual::{
    Camera, Passes, SceneDraw, Transform,
    glam::{Mat4, Quat, Vec2, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<DebugTextExample>();
}

struct DebugTextExample {
    ball: Entity,
}

/// The ball's place at `time`: rolling to and fro.
fn ball_at(time: f64) -> Vec3 {
    Vec3::new(-1.6, 0.4, (time * 0.8).sin() as f32 * 1.2)
}

impl Example for DebugTextExample {
    const TITLE: &'static str = "debug text";
    const PASSES: Passes = Passes { meshes: true, debug: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let checker = setup.texture("checker", 64, 64, common::checkerboard(64, 8));
        let lit = setup.graph_material("lit", "lit", move |m| m.with_texture_named("albedo", checker.clone()));
        let cube_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let ball_mesh = setup.mesh("ball", MeshData::uv_sphere(0.4, 32, 16));
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.05, 0.05, 0.07, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.6, 2.6, 5.5), Vec3::new(0.0, 0.5, 0.0));
        let cube = sim.spawn();
        sim.set(cube, MeshDraw::new(cube_mesh, lit.clone()).with_color(Vec4::new(0.9, 0.75, 0.55, 1.0)));
        sim.set(cube, Transform::from_translation(Vec3::new(0.6, 0.5, 0.0)));
        let ball = sim.spawn();
        sim.set(ball, MeshDraw::new(ball_mesh, lit).with_color(Vec4::new(0.55, 0.7, 0.95, 1.0)));
        Self { ball }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        sim.set(self.ball, Transform::from_translation(ball_at(time)));
    }

    fn debug(&mut self, time: f64, draw: &mut SceneDraw) {
        let (white, yellow, pink) = (Vec4::ONE, Vec4::new(1.0, 0.85, 0.2, 1.0), Vec4::new(1.0, 0.3, 0.8, 1.0));
        draw.grid(Vec3::ZERO, 8, 0.5, Vec4::new(0.3, 0.3, 0.35, 1.0));

        let ball = ball_at(time);
        draw.text(ball + Vec3::Y * 0.4, format!("ball\nz = {:.2}", ball.z), yellow);
        for (x, z) in [(-2.0, -2.0), (2.0, -2.0), (2.0, 2.0), (-2.0, 2.0)] {
            let at = Vec3::new(x, 0.0, z);
            draw.point(at, 8.0, white).text_size(at, 13.0, format!("({x}, {z})"), white);
        }

        // Behind the cube.
        draw.text(Vec3::new(0.4, 0.3, -0.8), "hidden", pink);
        draw.on_top.text(Vec3::new(0.4, 0.3, -0.8), "on top", pink);

        // On the floor, and standing.
        let floor = Mat4::from_rotation_translation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2), Vec3::new(-1.0, 0.0, 1.6));
        draw.text_in_world(floor, 0.5, "in world", Vec4::new(0.3, 1.0, 0.5, 1.0));
        let standing = Mat4::from_rotation_translation(Quat::from_rotation_y(-0.5), Vec3::new(1.5, 0.2, 0.3));
        draw.text_in_world(standing, 0.3, "a sign,\ntwo lines", Vec4::new(0.3, 0.9, 1.0, 1.0));

        // On the screen, over a bright square.
        draw.on_top.square(Vec3::new(-3.0, 2.95, -1.0), 90.0, Vec4::ONE);
        let rows = format!("time  {time:>8.3} s\nspeed {:>8.3} m/s\nangle {:>8.1}°", 0.8, -12.5);
        draw.screen.text(Vec2::new(8.0, 8.0), rows, white);
        draw.screen.text_size(Vec2::new(8.0, 320.0), 28.0, "on the screen ± µ ≤ →", yellow);
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/debug_text.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::DebugTextExample>();
    }
}
