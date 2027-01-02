//! Levels of detail (docs/design/lod.md): 30 × 30 knots of 24,576
//! triangles, seen from above one corner, their shadows in 4 cascades. Each is
//! drawn as the simplest version that's less than a pixel off where it is,
//! its shadow as the same one.
//!
//! `LodExample<LEVELS>`: with them, or every mesh as it is. The tests compare the two
//! pictures and count what's drawn.
//!
//! Run with:   cargo run -p okami-visual --example lod

mod common;

use std::f32::consts::TAU;

use common::{Example, Setup, Sim, hue};
use okami_asset::mesh::MeshGeometry;
use okami_visual::{
    Ambient, Camera, Light, MeshSettings, Passes, ShadowSettings, Transform,
    glam::{Quat, Vec2, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw, Vertex},
};

/// Knots on each side.
const SIDE: usize = 30;
const SPACING: f32 = 3.0;

fn main() {
    common::run::<LodExample>();
}

struct LodExample<const LEVELS: bool = true>;

impl<const LEVELS: bool> Example for LodExample<LEVELS> {
    const TITLE: &'static str = "levels of detail";
    const PASSES: Passes = Passes { meshes: true, debug: true, ..Passes::NONE };
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 90.0, cascades: 4, map_size: 2048, ..ShadowSettings::DEFAULT };
    const MESHES: MeshSettings = if LEVELS { MeshSettings { detail: 1.0, smallest: 1.0 } } else { MeshSettings::EVERYTHING };

    fn init(setup: &mut Setup<'_>) -> Self {
        // (Content gets its levels as it's built; a mesh made in code, if it asks.)
        let knot = setup.mesh("knot", MeshGeometry::from(knot(384, 32)).with_levels());
        let floor = setup.mesh("floor", MeshData::quad(SIDE as f32 * SPACING + 40.0));
        let material = setup.graph_material("plain", "lights", |m| m.with_param("bumps", 0.0f32));
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.45, 0.55, 0.7, 1.0);
        let corner = SIDE as f32 * SPACING / 2.0;
        sim.set_camera(Camera::default(), Vec3::new(-corner - 1.0, 4.5, corner + 1.0), Vec3::new(-corner + 14.0, 0.0, corner - 14.0));

        let ground = sim.spawn();
        sim.set(ground, MeshDraw::new(floor, material.clone()).with_color(Vec4::new(0.5, 0.5, 0.52, 1.0)));
        sim.set(ground, Transform::from_rotation(Quat::from_rotation_x(-TAU / 4.0)));
        for i in 0..SIDE * SIDE {
            let (x, z) = (i % SIDE, i / SIDE);
            let at = Vec3::new(x as f32, 0.0, z as f32) * SPACING - Vec3::new(corner, -1.25, corner);
            let entity = sim.spawn();
            sim.set(entity, MeshDraw::new(knot.clone(), material.clone()).with_color(hue((x + z) as f32 / (2 * SIDE) as f32)));
            sim.set(entity, Transform::from_translation(at).with_rotation(Quat::from_rotation_y(i as f32 * 2.4)));
        }
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.94, 0.85), 2.2).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(0.9) * Quat::from_rotation_x(-0.8)));
        let sky = sim.spawn();
        sim.set(sky, Ambient::new(Vec3::new(0.6, 0.75, 1.0), 0.35).with_occlusion(0.0));
        Self
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// A trefoil knot about 2.4 high, a tube `along` by `around` quads.
///
/// The same to the last bit on every system: a vertex a rounding error off is enough for its
/// levels to be made of other triangles, and the picture to differ in 3% of its pixels. `f32::sin`
/// is each system's own, and may differ in the last bit; an `f64`'s, rounded, doesn't.
fn knot(along: u32, around: u32) -> MeshData {
    let (sin, cos) = (|a: f32| f64::from(a).sin() as f32, |a: f32| f64::from(a).cos() as f32);
    let middle = |t: f32| Vec3::new(sin(t) + 2.0 * sin(2.0 * t), cos(t) - 2.0 * cos(2.0 * t), -sin(3.0 * t)) * 0.38;
    let mut mesh = MeshData::default();
    for i in 0..=along {
        let t = i as f32 / along as f32 * TAU;
        let at = middle(t);
        let ahead = (middle(t + 0.001) - middle(t - 0.001)).normalize();
        // (Never along the tube: it winds round the z axis.)
        let side = ahead.cross(Vec3::Z).normalize();
        let up = side.cross(ahead);
        for j in 0..=around {
            let a = j as f32 / around as f32 * TAU;
            let normal = side * cos(a) + up * sin(a);
            mesh.vertices.push(Vertex::new(at + normal * 0.26, normal, Vec2::new(i as f32 / along as f32 * 8.0, j as f32 / around as f32)));
        }
    }
    for i in 0..along {
        for j in 0..around {
            let a = i * (around + 1) + j;
            let b = a + around + 1;
            mesh.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    mesh.compute_tangents();
    mesh
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/lod.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use crate::{LodExample, common::Headless};

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<LodExample>();
    }

    /// The same picture, shadows and all, from a small part of the triangles.
    #[test]
    fn levels_draw_the_same_picture_from_far_fewer_triangles() {
        let (levels, whole) = (Headless::<LodExample>::new(), Headless::<LodExample<false>>::new());
        // The camera, and its four cascades.
        for view in 0..5 {
            let (few, all) = (levels.mesh_triangles(view), whole.mesh_triangles(view));
            assert!(few * 10 < all, "frustum {view}: {few} of {all} triangles");
            assert!(few > 0);
        }
        let (a, b) = (levels.image(), whole.image());
        // What levels promise is less than a pixel, so each pixel has to be between
        // the darkest and lightest of those around it in the other picture.
        let (width, height) = a.dimensions();
        let moved = |x: u32, y: u32| {
            let around = (y.saturating_sub(1)..(y + 2).min(height)).flat_map(|y| (x.saturating_sub(1)..(x + 2).min(width)).map(move |x| (x, y)));
            let (low, high) = around.fold(([255; 3], [0; 3]), |(low, high): ([u8; 3], [u8; 3]), (x, y)| {
                let p = b.get_pixel(x, y);
                (std::array::from_fn(|c| low[c].min(p[c])), std::array::from_fn(|c| high[c].max(p[c])))
            });
            let p = a.get_pixel(x, y);
            (0..3).any(|c| p[c] < low[c].saturating_sub(16) || p[c] > high[c].saturating_add(16))
        };
        let moved = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).filter(|&(x, y)| moved(x, y)).count() as f32 / (width * height) as f32;
        println!("{} of {} triangles; {moved} moved", levels.mesh_triangles(0), whole.mesh_triangles(0));
        assert!(moved < 0.005, "{moved} of the pixels are more than a pixel off");
    }
}
