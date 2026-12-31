//! Terrain (`TerrainRenderer`; docs/design/terrain.md): two kilometres of
//! hills on a heightmap, drawn in patches of 32 × 32 quads, finer near the
//! camera, only those it sees. The camera flies low over them. Posts stand
//! on the ground every 100 metres: their heights are read from the same
//! heightmap (`Heightmap::height`). The material, grass, rock and snow by
//! slope and height, is `examples/materials/ground.material.toml`.
//!
//! Run with:   cargo run -p okami-visual --example terrain

mod common;

use common::{Example, Setup, Sim};
use okami_visual::{
    Ambient, Camera, Light, Transform,
    glam::{Quat, Vec2, Vec3, Vec4},
    okami_asset::{Heightmap, functions::engine::fbm},
    static_mesh::{MeshData, MeshDraw},
    terrain::Terrain,
};

fn main() {
    common::run::<TerrainExample>();
}

const SIZE: Vec2 = Vec2::splat(2048.0);
const HEIGHT: f32 = 260.0;

/// Hills, rougher the higher they are.
fn hills(samples: u32) -> Heightmap {
    let height = |at: Vec2| {
        let broad = fbm(at * 5.0, 0.45, 2.0).value;
        let ridges = 1.0 - fbm(at * 9.0 + 40.0, 0.5, 2.1).gradient.abs() * 1.6;
        let high = ((broad - 0.35) * 2.2).clamp(0.0, 1.0);
        0.1 + 0.25 * broad + 0.6 * high * high * ridges
    };
    Heightmap::from_fn(samples, samples, height).expect("a size a heightmap can be")
}

/// How high the ground is at `at` (x, z), as `Terrain` stands it.
fn ground(map: &Heightmap, at: Vec2) -> f32 {
    map.height((at / SIZE + 0.5) * map.cells().as_vec2()) * HEIGHT
}

struct TerrainExample {
    map: Heightmap,
}

impl Example for TerrainExample {
    const TITLE: &'static str = "terrain";

    fn init(setup: &mut Setup<'_>) -> Self {
        let map = hills(1025);
        let heights = setup.heightmap("hills", map.clone());
        let material = setup.graph_material("ground", "ground", |m| m);
        let post_mesh = setup.mesh("post", MeshData::cube(1.0));
        let wood = setup.graph_material("wood", "lights", |m| m.with_param("bumps", 0.0f32));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.45, 0.62, 0.85, 1.0);
        let land = sim.spawn();
        sim.set(land, Terrain::new(heights, material, SIZE, HEIGHT));

        for i in 0..400 {
            let at = (Vec2::new((i % 20) as f32, (i / 20) as f32) - 9.5) * 100.0;
            let post = sim.spawn();
            sim.set(post, MeshDraw::new(post_mesh.clone(), wood.clone()).with_color(Vec4::new(0.9, 0.35, 0.1, 1.0)));
            let foot = Vec3::new(at.x, ground(&map, at), at.y);
            sim.set(post, Transform::from_translation(foot + Vec3::Y * 4.0).with_scale(Vec3::new(1.0, 10.0, 1.0)));
        }

        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.93, 0.82), 1.5));
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(1.0) * Quat::from_rotation_x(-0.6)));
        sim.set(sun, Ambient { color: Vec3::new(0.6, 0.75, 1.0), intensity: 0.35 });
        Self { map }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        // Round the middle, 25 metres over what's below.
        let angle = time as f32 * 0.05;
        let around = |angle: f32| Vec2::new(angle.cos(), angle.sin()) * 600.0;
        let (at, ahead) = (around(angle), around(angle + 0.3));
        let eye = Vec3::new(at.x, ground(&self.map, at) + 25.0, at.y);
        let camera = Camera { far: 4000.0, ..Camera::default() };
        sim.set_camera(camera, eye, Vec3::new(ahead.x, eye.y - 20.0, ahead.y));
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/terrain.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Headless;

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<TerrainExample>();
    }

    /// Of the thousand patches as fine as those near the camera, it draws
    /// few: coarser ones far away, none behind it.
    #[test]
    fn draws_only_the_patches_it_sees() {
        let patches = Headless::<TerrainExample>::new().terrain_patches();
        assert!((10..150).contains(&patches), "{patches}");
    }

    /// Straight down at rough ground on magenta, `OVER` metres up: through a
    /// crack, or a triangle the wrong way round, it would show.
    struct Down<const OVER: u32>;

    impl<const OVER: u32> Example for Down<OVER> {
        const TITLE: &'static str = "down";

        fn init(setup: &mut Setup<'_>) -> Self {
            // Rough enough that levels differ a lot; no power of two.
            let rough = |at: Vec2| fbm(at * 150.0, 0.7, 2.0).value;
            let map = setup.heightmap("rough", Heightmap::from_fn(1300, 1100, rough).unwrap());
            let material = setup.graph_material("ground", "ground", |m| m);
            let sim = &mut setup.sim;
            sim.globals().clear_color = Vec4::new(1.0, 0.0, 1.0, 1.0);
            let land = sim.spawn();
            sim.set(land, Terrain::new(map, material, Vec2::new(1300.0, 1100.0), 60.0));
            // Turned: its edges and rows aren't the picture's.
            sim.set(land, Transform::from_rotation(Quat::from_rotation_y(0.4)));
            sim.set(land, Ambient { color: Vec3::ONE, intensity: 1.0 });
            Self
        }

        fn simulate(&mut self, _time: f64, sim: &mut Sim<'_>) {
            sim.set_camera(Camera { far: 4000.0, ..Camera::default() }, Vec3::new(7.3, OVER as f32, 0.0), Vec3::new(0.0, 0.0, -3.1));
        }
    }

    fn assert_whole<const OVER: u32>() {
        let drawn = Headless::<Down<OVER>>::new();
        let magenta = drawn.image().pixels().filter(|p| p[0] > 200 && p[1] < 60 && p[2] > 200).count();
        assert_eq!(magenta, 0, "from {OVER}");
        assert!(drawn.terrain_patches() > 8);
    }

    #[test]
    fn there_are_no_cracks() {
        // Levels meet in the picture: 160 cells from the camera (it's 60 lower
        // than this over the highest ground), then 320.
        assert_whole::<210>();
        assert_whole::<350>();
    }
}
