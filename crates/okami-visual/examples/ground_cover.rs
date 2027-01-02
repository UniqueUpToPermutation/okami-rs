//! What grows on a terrain (docs/design/terrain-brushes.md §6): grass where its
//! paint is grass, pebbles on the path and the rock, and flowers only where they're painted. A
//! compute shader places them around the camera each frame; nothing is kept per plant.
//! The grass is `examples/materials/grass.material.toml`, on the mesh `MeshData::tuft` makes.
//!
//! Run with:   cargo run -p okami-visual --example ground_cover

mod common;

use common::{Example, Setup, Sim};
use okami_visual::{
    Ambient, Camera, CoverKind, DensityTexture, GroundCover, Light, TextureCollection, Transform, WeightTexture,
    glam::{Quat, UVec2, Vec2, Vec3, Vec4},
    okami_asset::{Density, Heightmap, Tip, Weights, functions::engine::fbm},
    static_mesh::MeshData,
    terrain::Terrain,
};

fn main() {
    common::run::<Cover>();
}

/// Cells of a metre.
const SIDE: u32 = 128;
const HEIGHT: f32 = 20.0;
const LAYERS: [&str; 3] = ["grass", "dirt", "rock"];

fn stroke(from: Vec2, to: Vec2, radius: f32, mut dab: impl FnMut(&Tip)) {
    let steps = from.distance(to).ceil().max(1.0);
    for i in 0..=steps as u32 {
        dab(&Tip { middle: from.lerp(to, i as f32 / steps), radius: Vec2::splat(radius), softness: 0.6 });
    }
}

fn hills(at: Vec2) -> f32 {
    let hill = (1.0 - (at - Vec2::new(0.3, 0.3)).length() * 4.0).max(0.0);
    0.1 + 0.25 * fbm(at * 6.0, 0.4, 2.0).value + 0.6 * hill * hill * (3.0 - 2.0 * hill)
}

struct Cover;

impl Example for Cover {
    const TITLE: &'static str = "ground_cover";

    fn init(setup: &mut Setup<'_>) -> Self {
        let samples = UVec2::splat(SIDE + 1);
        let mut weights = Weights::new(samples).expect("a size it can be");
        stroke(Vec2::new(70.0, 128.0), Vec2::new(78.0, 0.0), 3.5, |tip| _ = weights.paint(tip, 2, 0.5));
        stroke(Vec2::new(34.0, 38.0), Vec2::new(44.0, 40.0), 12.0, |tip| _ = weights.paint(tip, 3, 0.5));
        let mut density = Density::new(samples).expect("a size it can be");
        for (x, y) in [(60.0, 92.0), (84.0, 88.0), (58.0, 70.0)] {
            stroke(Vec2::new(x, y), Vec2::new(x + 5.0, y - 3.0), 5.0, |tip| _ = density.paint(0, tip, 0.1));
        }
        // No grass right where the flowers stand closest, and a clearing.
        stroke(Vec2::new(90.0, 104.0), Vec2::new(94.0, 100.0), 4.0, |tip| _ = density.paint(1, tip, -0.5));

        let heights = setup.heightmap("hills", Heightmap::from_fn(SIDE + 1, SIDE + 1, hills).expect("a size a heightmap can be"));
        let weights = setup.weights("paint", weights);
        let density = setup.density("plants", density);
        let ground = setup.graph_material("ground", "painted", |m| m);
        let grass = setup.graph_material("grass", "grass", |m| m);
        let stone = setup.graph_material("stone", "pebble", |m| m);
        let tuft = setup.mesh("tuft", MeshData::tuft(0.55, 0.045, 0.3, 11, 1));
        let pebble = setup.mesh("pebble", MeshData::uv_sphere(0.09, 7, 4));
        let flower = setup.mesh("flower", MeshData::uv_sphere(0.07, 6, 4).raised(0.5));
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.45, 0.62, 0.85, 1.0);
        let land = sim.spawn();
        let collection = TextureCollection::of_heights(heights)
            .with_weights(WeightTexture::new(weights, LAYERS.map(String::from).into()))
            .with_density(DensityTexture::new(density, vec!["flowers".into(), "grass".into()]));
        sim.set(land, collection);
        sim.set(land, Terrain::new(ground, Vec2::splat(SIDE as f32), HEIGHT));
        let pebbles = CoverKind {
            size: Vec2::new(0.3, 1.2),
            steepest: 90.0,
            lean: 1.0,
            color: Vec4::new(0.11, 0.1, 0.09, 1.0),
            ..CoverKind::new("pebbles", pebble, stone.clone()).growing_on(&["dirt", "rock"]).spread(0.45, 50.0)
        };
        let flowers = CoverKind { color: Vec4::new(0.85, 0.2, 0.15, 1.0), ..CoverKind::new("flowers", flower, stone).spread(0.35, 60.0) };
        let kinds = vec![CoverKind::new("grass", tuft, grass).growing_on(&["grass"]).spread(0.3, 55.0), pebbles, flowers];
        sim.set(land, GroundCover { kinds });
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.95, 0.85), 2.2).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(0.9) * Quat::from_rotation_x(-0.7)));
        sim.set(sun, Ambient::new(Vec3::new(0.7, 0.8, 1.0), 0.5).with_occlusion(0.0));
        Self
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let at = Vec2::new(73.0, 112.0 - time as f32 * 1.5);
        let ground = hills(at / SIDE as f32) * HEIGHT;
        let eye = Vec3::new(at.x - 64.0, ground + 2.4, at.y - 64.0);
        sim.set_camera(Camera { far: 500.0, ..Camera::default() }, eye, eye + Vec3::new(0.0, -0.22, -1.0));
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/ground_cover.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use okami_ecs::Entity;

    use super::*;
    use crate::common::Headless;

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<Cover>();
    }

    const PAINTED: u8 = 0;
    const BARE: u8 = 1;
    const RAISED: u8 = 2;
    const FLAT: u8 = 3;

    /// White pebbles on flat black ground, seen from above: `NOW` what's done to it in the last
    /// frame; or if `FILE`, the same from the start.
    struct Field<const NOW: u8, const FILE: bool> {
        land: Entity,
    }

    fn change(now: u8, collection: &mut TextureCollection) {
        let middle = Vec2::new(40.0, 32.0);
        match now {
            PAINTED => {
                let texture = collection.density_mut().unwrap();
                let mut density = texture.density().unwrap().clone();
                density.paint(0, &Tip { middle, radius: Vec2::splat(6.0), softness: 0.0 }, 1.0);
                texture.set_changed(Some(density));
            }
            RAISED => _ = collection.edit_heights(UVec2::new(0, 0), UVec2::new(33, 65), |_, _| 30000),
            _ => {}
        }
    }

    impl<const NOW: u8, const FILE: bool> Example for Field<NOW, FILE> {
        const TITLE: &'static str = "field";
        const GOLDEN_TIME: f64 = 3.0 / 60.0;
        const GOLDEN_DRAWS_ALL: bool = true;

        fn init(setup: &mut Setup<'_>) -> Self {
            let heights = setup.heightmap("flat", Heightmap::from_fn(65, 65, |_| 0.0).unwrap());
            let density = setup.density("plants", {
                let mut density = Density::new(UVec2::splat(65)).unwrap();
                density.paint(0, &Tip { middle: Vec2::ZERO, radius: Vec2::ONE, softness: 0.0 }, 0.0);
                if NOW == RAISED || NOW == FLAT {
                    density.paint(0, &Tip { middle: Vec2::splat(32.0), radius: Vec2::splat(99.0), softness: 0.0 }, 1.0);
                }
                density
            });
            let ground = setup.graph_material("ground", "painted", |m| m);
            let stone = setup.graph_material("stone", "pebble", |m| m);
            let pebble = setup.mesh("pebble", MeshData::uv_sphere(0.3, 7, 4));
            let sim = &mut setup.sim;
            let land = sim.spawn();
            let mut collection = TextureCollection::of_heights(heights).with_density(DensityTexture::new(density, vec!["pebbles".into()]));
            if FILE {
                change(NOW, &mut collection);
            }
            sim.set(land, collection);
            sim.set(land, Terrain::new(ground, Vec2::splat(64.0), 10.0));
            sim.set(land, GroundCover { kinds: vec![CoverKind { color: Vec4::splat(9.0), ..CoverKind::new("pebbles", pebble, stone) }] });
            sim.set(land, Ambient::new(Vec3::ONE, 1.0).with_occlusion(0.0));
            Self { land }
        }

        fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
            sim.set_camera(Camera::default(), Vec3::new(0.01, 30.0, 0.0), Vec3::ZERO);
            if !FILE && time == Self::GOLDEN_TIME {
                change(NOW, sim.get_mut::<TextureCollection>(self.land));
            }
        }
    }

    /// Of a picture, its pebbles' pixels: where they are on the ground (+x is down in it).
    fn pebbles<E: Example>(field: &Headless<E>) -> Vec<Vec2> {
        let image = field.image();
        let (width, height) = image.dimensions();
        let seen = image.enumerate_pixels().filter(|(.., p)| p[0] > 200 && p[1] > 200 && p[2] > 200);
        seen.map(|(x, y, _)| Vec2::new(y as f32 / height as f32 - 0.5, (width as f32 * 0.5 - x as f32) / height as f32)).collect()
    }

    #[test]
    fn they_grow_where_they_are_painted_and_only_what_changed_is_sent() {
        assert!(pebbles(&Headless::<Field<BARE, false>>::new()).is_empty(), "on no layer, and not painted");
        let (now, there) = (Headless::<Field<PAINTED, false>>::new(), Headless::<Field<PAINTED, true>>::new());
        assert_eq!((now.plants_sent(), there.plants_sent()), (2, 0), "the sections under the brush: of 9");
        assert!(now.image() == there.image(), "the same ones, whenever it was painted");
        let seen = pebbles(&now);
        assert!(seen.len() > 200, "{}", seen.len());
        // 8 m along +x from the middle, 6 m round.
        let middle = seen.iter().sum::<Vec2>() / seen.len() as f32;
        let most = seen.iter().map(|p| p.distance(middle)).fold(0.0, f32::max);
        assert!(middle.x > 0.15 && middle.y.abs() < 0.05 && most < middle.x, "{middle} {most}");
    }

    #[test]
    fn ground_raised_takes_them_along() {
        let (now, there) = (Headless::<Field<RAISED, false>>::new(), Headless::<Field<RAISED, true>>::new());
        assert!(now.image() == there.image());
        // The left half is: nearer the camera, everything there is elsewhere in the picture.
        let flat = Headless::<Field<FLAT, false>>::new();
        let side = |field: &[Vec2], left: bool| field.iter().copied().filter(|p| if left { p.x < -0.05 } else { p.x > 0.15 }).collect::<Vec<_>>();
        let (raised, flat) = (pebbles(&now), pebbles(&flat));
        assert!(!side(&flat, true).is_empty() && side(&raised, true) != side(&flat, true));
        assert!(!side(&flat, false).is_empty() && side(&raised, false) == side(&flat, false));
    }
}
