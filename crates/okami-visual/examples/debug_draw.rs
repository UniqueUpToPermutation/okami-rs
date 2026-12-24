//! Immediate-mode debug drawing (design/debug-draw.md): points, lines and
//! triangles drawn for one frame only, sent again every frame, beside a
//! lit cube and sphere drawn by the static mesh pass:
//!
//! * a grid on the floor and the world's axes, depth-tested: the cube
//!   hides what's behind it;
//! * a wire sphere round the ball, and a box round the spinning cube with
//!   its own axes, the box drawn on top (seen through the cube);
//! * points of several sizes, lines of several widths;
//! * see-through triangles (a fan), one cutting into the cube;
//! * a line from behind the camera to the far side (clipped at the near
//!   plane, not flipped).
//!
//! Run with:   cargo run -p okami-visual --example debug_draw

mod common;

use std::f32::consts::TAU;

use common::{Example, Setup, Sim};
use okami_ecs::Entity;
use okami_visual::{
    Camera, Passes, SceneDraw, Transform,
    glam::{Mat4, Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<DebugDrawExample>();
}

struct DebugDrawExample {
    cube: Entity,
}

const CAMERA_EYE: Vec3 = Vec3::new(3.5, 3.0, 5.5);
const BALL: Vec3 = Vec3::new(-1.3, 0.8, 0.0);

/// The cube's place at `time`: turning on the spot.
fn cube_transform(time: f64) -> Transform {
    Transform::from_translation(Vec3::new(1.2, 0.5, 0.2)).with_rotation(Quat::from_rotation_y(time as f32 * 0.6 + 0.3))
}

impl Example for DebugDrawExample {
    const TITLE: &'static str = "debug draw";
    const PASSES: Passes = Passes { meshes: true, debug: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let checker = setup.texture("checker", 64, 64, common::checkerboard(64, 8));
        let lit = setup.graph_material("lit", "lit", move |m| m.with_texture_named("albedo", checker.clone()));
        let cube_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let ball_mesh = setup.mesh("ball", MeshData::uv_sphere(0.6, 32, 16));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.05, 0.05, 0.07, 1.0);
        sim.set_camera(Camera::default(), CAMERA_EYE, Vec3::new(0.0, 0.4, 0.0));

        let cube = sim.spawn();
        sim.set(cube, MeshDraw::new(cube_mesh, lit.clone()).with_color(Vec4::new(0.9, 0.75, 0.55, 1.0)));
        let ball = sim.spawn();
        sim.set(ball, MeshDraw::new(ball_mesh, lit).with_color(Vec4::new(0.55, 0.7, 0.95, 1.0)));
        sim.set(ball, Transform::from_translation(BALL));
        Self { cube }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        sim.set(self.cube, cube_transform(time));
    }

    fn debug(&mut self, time: f64, draw: &mut SceneDraw) {
        let t = time as f32;
        let grey = Vec4::new(0.45, 0.45, 0.5, 1.0);
        draw.grid(Vec3::ZERO, 8, 0.5, grey).axes(Mat4::IDENTITY, 1.5);

        // The ball's bounds, and a ring orbiting it.
        draw.sphere(BALL, 0.75, Vec4::new(0.3, 0.9, 1.0, 1.0));
        let ring = Vec3::new(1.0, 1.0, 0.0).normalize();
        draw.circle(BALL, ring, 1.0, Vec4::new(1.0, 0.85, 0.2, 1.0));

        // The cube: its axes depth-tested, its box on top (seen through it).
        let cube = cube_transform(time).to_matrix();
        draw.axes(cube, 0.9);
        draw.on_top.box_lines(cube, Vec4::new(1.0, 0.3, 0.8, 1.0));

        // Points growing along a row, lines thickening beside them.
        for i in 0..6 {
            let x = -1.8 + i as f32 * 0.4;
            let hue = Vec4::new(1.0 - i as f32 * 0.15, 0.4 + i as f32 * 0.1, 0.3, 1.0);
            draw.point(Vec3::new(x, 0.05, 1.8), 3.0 + i as f32 * 3.0, hue);
            draw.line_width(Vec3::new(x, 0.0, 2.3), Vec3::new(x + 0.3, 0.0, 2.9), 1.0 + i as f32 * 1.5, hue);
        }

        // A see-through fan, one blade through the cube.
        let center = Vec3::new(0.3, 1.2, -0.6);
        for i in 0..5 {
            let a = t * 0.4 + i as f32 * TAU / 5.0;
            let b = a + TAU / 10.0;
            let at = |angle: f32| center + Vec3::new(angle.cos(), 0.0, angle.sin()) * 1.4;
            let alpha = 0.25 + 0.1 * i as f32;
            draw.triangle(center, at(a), at(b), Vec4::new(0.3, 1.0, 0.5, alpha));
        }

        // From behind the camera through the scene: clipped at the near plane.
        draw.line_width(CAMERA_EYE + Vec3::new(0.3, -0.6, 2.0), Vec3::new(-2.0, 0.0, -2.0), 3.0, Vec4::new(1.0, 1.0, 1.0, 1.0));
        // Text-less labels: a few on-top points where the axes end.
        draw.on_top.point(Vec3::X * 1.5, 8.0, Vec4::new(1.0, 0.2, 0.2, 1.0));
        draw.on_top.point(Vec3::Y * 1.5, 8.0, Vec4::new(0.2, 1.0, 0.2, 1.0));
        draw.on_top.point(Vec3::Z * 1.5, 8.0, Vec4::new(0.2, 0.4, 1.0, 1.0));
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/debug_draw.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::DebugDrawExample>();
    }
}
