//! Culling seen from outside (docs/design/visibility.md): the `culling`
//! example's field drawn from high above, but culled through a
//! [`CullCamera`] standing in its middle and slowly turning around. Only
//! what that camera sees is drawn: a wedge of pillars, sprites and numbers
//! sweeping round the field, inside its frustum (drawn in orange by the
//! renderer's `ShowBounds`). Everything else is still in the scene, only
//! not drawn.
//!
//! The tests keep a picture of it and check that what's drawn is what
//! the culling camera sees, not what the drawing camera sees.
//!
//! Run with:   cargo run -p okami-visual --example cull_camera

mod common;
mod field;

use common::{Example, Setup, Sim};
use field::Field;
use okami_ecs::Entity;
use okami_visual::{
    Camera, CullCamera, Light, Passes, PlacedCamera, Transform,
    glam::{Quat, Vec3, Vec4},
};

fn main() {
    common::run::<CullCameraExample>();
}

/// The culling camera's eye: in the middle of the field, at eye height.
const EYE: Vec3 = Vec3::new(0.0, 3.0, 0.0);

// `field` is read by the tests only.
#[cfg_attr(not(test), allow(dead_code))]
struct CullCameraExample {
    field: Field,
    /// The entity with the `CullCamera`.
    culler: Entity,
}

/// The culling camera at `time`: looking out from [`EYE`], turning once
/// every 40 seconds, seeing 40 units far.
fn cull_camera(time: f64) -> PlacedCamera {
    let angle = time as f32 * std::f32::consts::TAU / 40.0 + 0.6;
    let target = EYE + Vec3::new(angle.cos(), -0.1, -angle.sin()) * 10.0;
    let lens = Camera { fov_y: 50f32.to_radians(), near: 0.5, far: 40.0, ..Default::default() };
    PlacedCamera::looking_at(lens, EYE, target)
}

impl Example for CullCameraExample {
    const TITLE: &'static str = "cull camera";
    const PASSES: Passes = Passes { meshes: true, sprites: true, texts: true, debug: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let field = Field::new(setup);
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.35, 0.45, 0.6, 1.0);
        // High above, looking down over the middle of the field.
        sim.set_camera(Camera { far: 300.0, ..Default::default() }, Vec3::new(-6.0, 46.0, 22.0), Vec3::new(6.0, 0.0, -10.0));
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.92, 0.8), 1.4));
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(-0.6) * Quat::from_rotation_x(-0.7)));
        let culler = sim.spawn();
        sim.set(culler, CullCamera(cull_camera(0.0).camera));
        sim.set(culler, cull_camera(0.0).transform());
        Self { field, culler }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        self.field.animate(time, sim);
        *sim.get_mut::<Transform>(self.culler) = cull_camera(time).transform();
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/cull_camera.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use crate::common::{Example, Headless};
    use okami_visual::glam::Vec3;
    /// The one view's camera frustum (`FrameInfo::frustums`).
    const MAIN_VIEW: usize = 0;

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::CullCameraExample>();
    }

    /// The camera's passes draw what the culling camera sees: the pillars
    /// in front of it, not those behind it, though the drawing camera sees
    /// the whole field.
    #[test]
    fn what_is_drawn_is_what_the_cull_camera_sees() {
        let headless = Headless::<crate::CullCameraExample>::new();
        let field = &headless.example().field;
        let visible = headless.visible();
        let seen: Vec<_> = field.pillars.iter().filter(|&&e| visible.sees(MAIN_VIEW, e)).collect();
        assert_eq!(headless.mesh_instances(MAIN_VIEW) as usize, seen.len() + 1, "the pillars it sees and the floor");
        assert!(seen.len() > 10 && seen.len() < field.pillars.len() / 4, "{} of {} pillars", seen.len(), field.pillars.len());

        // The pillars nearest the points 15 units ahead of it and behind it.
        let camera = crate::cull_camera(crate::CullCameraExample::GOLDEN_TIME);
        let ahead = camera.forward().with_y(0.0).normalize();
        let nearest = |to: Vec3| {
            let (i, _) = field.places.iter().enumerate().min_by(|a, b| a.1.distance(to).total_cmp(&b.1.distance(to))).unwrap();
            field.pillars[i]
        };
        assert!(visible.sees(MAIN_VIEW, nearest(camera.eye + ahead * 15.0)), "in front of it: drawn");
        assert!(!visible.sees(MAIN_VIEW, nearest(camera.eye - ahead * 15.0)), "behind it: not drawn");
    }
}
