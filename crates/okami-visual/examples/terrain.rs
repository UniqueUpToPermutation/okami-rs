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
use okami_ecs::Entity;
use okami_visual::{
    Ambient, Camera, Light, ShadowSettings, TextureCollection, Transform,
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
    // Read by the tests only.
    #[cfg_attr(not(test), allow(dead_code))]
    land: Entity,
    #[cfg_attr(not(test), allow(dead_code))]
    posts: Vec<Entity>,
}

impl Example for TerrainExample {
    const TITLE: &'static str = "terrain";
    // Far enough for the hills' own.
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 900.0, cascades: 4, map_size: 2048, layers: None };

    fn init(setup: &mut Setup<'_>) -> Self {
        let map = hills(1025);
        let heights = setup.heightmap("hills", map.clone());
        let material = setup.graph_material("ground", "ground", |m| m);
        let post_mesh = setup.mesh("post", MeshData::cube(1.0));
        let wood = setup.graph_material("wood", "lights", |m| m.with_param("bumps", 0.0f32));

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.45, 0.62, 0.85, 1.0);
        let land = sim.spawn();
        sim.set(land, TextureCollection::of_heights(heights));
        sim.set(land, Terrain::new(material, SIZE, HEIGHT));

        let mut posts = Vec::new();
        for i in 0..400 {
            let at = (Vec2::new((i % 20) as f32, (i / 20) as f32) - 9.5) * 100.0;
            let post = sim.spawn();
            posts.push(post);
            sim.set(post, MeshDraw::new(post_mesh.clone(), wood.clone()).with_color(Vec4::new(0.9, 0.35, 0.1, 1.0)));
            let foot = Vec3::new(at.x, ground(&map, at), at.y);
            sim.set(post, Transform::from_translation(foot + Vec3::Y * 4.0).with_scale(Vec3::new(1.0, 10.0, 1.0)));
        }

        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.93, 0.82), 1.5).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(1.0) * Quat::from_rotation_x(-0.6)));
        sim.set(sun, Ambient { color: Vec3::new(0.6, 0.75, 1.0), intensity: 0.35 });
        Self { map, land, posts }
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
    use okami_visual::glam::UVec2;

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
            sim.set(land, TextureCollection::of_heights(map));
            sim.set(land, Terrain::new(material, Vec2::new(1300.0, 1100.0), 60.0));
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

    /// A click on the ground picks the terrain, on a post the post, on the sky nothing.
    #[test]
    fn a_click_picks_the_ground() {
        let h = &mut Headless::<TerrainExample>::new();
        let (land, posts) = (h.example().land, h.example().posts.clone());
        assert_eq!(h.pick(320, 300, 0).entity, Some(land));
        assert_eq!(h.pick(320, 10, 0).entity, None);
        // The post in the middle of the picture.
        let post = h.pick(380, 152, 0).entity.expect("a post");
        assert!(posts.contains(&post));
    }

    /// Ground under a sun `UP` degrees high, that casts shadows if `CASTS`:
    /// bumps, or if `RIDGE` a wall across the middle, a slab floating behind it.
    struct Sunlit<const UP: i32, const CASTS: bool, const RIDGE: bool>;

    impl<const UP: i32, const CASTS: bool, const RIDGE: bool> Example for Sunlit<UP, CASTS, RIDGE> {
        const TITLE: &'static str = "sunlit";
        const SHADOWS: ShadowSettings = ShadowSettings { distance: 500.0, cascades: 4, map_size: 2048, layers: None };

        fn init(setup: &mut Setup<'_>) -> Self {
            let shape = |at: Vec2| {
                if !RIDGE {
                    // Bumps 7 metres apart: far away, coarser patches have
                    // others. None steep enough to shade the next at 60°.
                    return 0.1 + 0.017 * (at.x * 538.0).sin() * (at.y * 480.0).cos();
                }
                let rolling = 0.1 + 0.05 * (at.x * 25.0).sin() * (at.y * 21.0).cos();
                let ridge = 1.0 - ((at.y - 0.5).abs() * 20.0).min(1.0);
                rolling + 0.8 * ridge * ridge * (3.0 - 2.0 * ridge)
            };
            let map = setup.heightmap("shape", Heightmap::from_fn(513, 513, shape).unwrap());
            let material = setup.graph_material("ground", "ground", |m| m);
            let slab = setup.mesh("slab", MeshData::cube(1.0));
            let plain = setup.graph_material("plain", "lights", |m| m.with_param("bumps", 0.0f32));
            let sim = &mut setup.sim;
            let land = sim.spawn();
            sim.set(land, TextureCollection::of_heights(map));
            sim.set(land, Terrain::new(material, Vec2::splat(600.0), 60.0));
            if RIDGE {
                // Its top is lower than the ridge's.
                let behind = sim.spawn();
                sim.set(behind, MeshDraw::new(slab, plain));
                sim.set(behind, Transform::from_translation(Vec3::new(0.0, 15.0, 60.0)).with_scale(Vec3::new(30.0, 1.0, 30.0)));
            }
            let sun = sim.spawn();
            let light = Light::directional(Vec3::ONE, 1.5);
            sim.set(sun, if CASTS { light.with_shadows() } else { light });
            // It shines towards +Z, from behind the ridge.
            let turn = Quat::from_rotation_y(std::f32::consts::PI) * Quat::from_rotation_x(-(UP as f32).to_radians());
            sim.set(sun, Transform::from_rotation(turn));
            sim.set(sun, Ambient { color: Vec3::ONE, intensity: 0.2 });
            Self
        }

        fn simulate(&mut self, _time: f64, sim: &mut Sim<'_>) {
            sim.set_camera(Camera { far: 4000.0, ..Camera::default() }, Vec3::new(0.0, 70.0, 180.0), Vec3::new(0.0, 5.0, 60.0));
        }
    }

    /// A crater in rough ground, seen from `FROM` metres away: dug in the last frame
    /// if `DUG`, else there from the start, in the file.
    struct Crater<const DUG: bool, const FROM: u32> {
        land: Entity,
    }

    /// Round, over the corner where four sections meet.
    fn crater(at: UVec2, was: u16) -> u16 {
        let out = (at.as_vec2() - Vec2::new(258.0, 255.0)).length() / 12.0;
        if out < 1.0 { (f32::from(was) * (0.3 + 0.7 * out * out)) as u16 } else { was }
    }

    impl<const DUG: bool, const FROM: u32> Example for Crater<DUG, FROM> {
        const TITLE: &'static str = "crater";
        const GOLDEN_TIME: f64 = 3.0 / 60.0;
        const GOLDEN_DRAWS_ALL: bool = true;

        fn init(setup: &mut Setup<'_>) -> Self {
            let rough = |at: Vec2| 0.5 + 0.4 * fbm(at * 30.0, 0.5, 2.0).value;
            let map = Heightmap::from_fn(513, 449, rough).unwrap();
            let heights = map.heights().iter().enumerate().map(|(i, was)| crater(UVec2::new(i as u32 % 513, i as u32 / 513), was));
            let dug = Heightmap::new(513, 449, heights.collect()).unwrap();
            let map = setup.heightmap("land", if DUG { map } else { dug });
            let material = setup.graph_material("ground", "ground", |m| m);
            let sim = &mut setup.sim;
            let land = sim.spawn();
            sim.set(land, TextureCollection::of_heights(map.clone()));
            sim.set(land, Terrain::new(material.clone(), Vec2::new(512.0, 448.0), 60.0));
            // Another of the same file, which stays as it is.
            let other = sim.spawn();
            sim.set(other, TextureCollection::of_heights(map));
            sim.set(other, Terrain::new(material, Vec2::new(512.0, 448.0), 60.0));
            sim.set(other, Transform::from_translation(Vec3::X * 2000.0));
            let sun = sim.spawn();
            sim.set(sun, Light::directional(Vec3::ONE, 1.5));
            sim.set(sun, Transform::from_rotation(Quat::from_rotation_x(-0.7)));
            sim.set(sun, Ambient { color: Vec3::ONE, intensity: 0.3 });
            Self { land }
        }

        fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
            let from = Vec3::new(0.3, 0.8, 0.5) * FROM as f32;
            sim.set_camera(Camera { far: 4000.0, ..Camera::default() }, Vec3::new(2.0, 20.0, 31.0) + from, Vec3::new(2.0, 20.0, 31.0));
            if DUG && time == Self::GOLDEN_TIME {
                let textures = sim.get_mut::<TextureCollection>(self.land);
                assert!(textures.edit_heights(UVec2::new(240, 240), UVec2::new(280, 280), crater));
            }
        }
    }

    fn assert_crater<const FROM: u32>() {
        let (dug, there) = (Headless::<Crater<true, FROM>>::new(), Headless::<Crater<false, FROM>>::new());
        // Only where it is, of the 224 there are.
        assert_eq!((dug.sections_sent(), there.sections_sent()), (4, 0));
        assert!(dug.image() == there.image(), "from {FROM}");
    }

    /// Ground changed while it's drawn is as if its file had been so, near and, in its
    /// coarser levels, far; only the sections changed are sent.
    #[test]
    fn a_crater_is_drawn() {
        assert_crater::<60>();
        assert_crater::<900>();
    }

    fn brightness<E: Example>() -> Vec<f32> {
        Headless::<E>::new().image().pixels().map(|p| p.0[..3].iter().map(|&c| f32::from(c)).sum::<f32>() / 3.0).collect()
    }

    /// The ground doesn't shade itself where nothing is in the way: what's
    /// drawn into the shadow maps is what's in the picture.
    #[test]
    fn sunlit_ground_has_no_specks_of_shadow() {
        let (with, without) = (brightness::<Sunlit<60, true, false>>(), brightness::<Sunlit<60, false, false>>());
        let darker = with.iter().zip(&without).filter(|(a, b)| **a < **b - 4.0).count();
        assert!(darker < with.len() / 2000, "{darker} of {} pixels", with.len());
    }

    /// A ridge shades the ground behind it, and what stands there.
    #[test]
    fn a_ridge_casts_a_shadow() {
        let (with, without) = (brightness::<Sunlit<20, true, true>>(), brightness::<Sunlit<20, false, true>>());
        let at = |image: &[f32], x: usize, y: usize| image[y * 640 + x];
        for (x, y, what) in [(320, 180, "the slab"), (60, 180, "the ground")] {
            assert!(at(&with, x, y) < at(&without, x, y) * 0.6, "{what}: {} of {}", at(&with, x, y), at(&without, x, y));
        }
    }
}
