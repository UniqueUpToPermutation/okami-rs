//! Painted ground (docs/design/terrain-brushes.md §5): a terrain whose
//! material has six layers, each with its own textures, painted in code as
//! the scene editor's brush would: a path of dirt and sand, rock, moss and snow
//! on grass. Each section of 32 × 32 cells has at most four of them; where sections with other fours
//! meet nothing shows. The material is `examples/materials/painted.material.toml`.
//!
//! Run with:   cargo run -p okami-visual --example terrain_paint

mod common;

use common::{Example, Setup, Sim};
use okami_visual::{
    Ambient, Camera, Light, TextureCollection, Transform, WeightTexture,
    glam::{Quat, Vec2, Vec3, Vec4},
    okami_asset::{Heightmap, Tip, Weights, functions::engine::fbm},
    terrain::Terrain,
};

fn main() {
    common::run::<TerrainPaint>();
}

/// Cells of a metre.
const SIDE: u32 = 192;
const HEIGHT: f32 = 30.0;

/// What the paint's numbers are, from 1: not in the material's order.
const LAYERS: [&str; 6] = ["grass", "snow", "moss", "dirt", "rock", "sand"];

fn number(layer: &str) -> u8 {
    1 + LAYERS.iter().position(|l| *l == layer).expect("one of them") as u8
}

/// As the editor's brush: a dab every metre from `from` to `to`.
fn stroke(weights: &mut Weights, layer: &str, from: Vec2, to: Vec2, radius: f32, softness: f32) {
    let steps = from.distance(to).ceil().max(1.0);
    for i in 0..=steps as u32 {
        let tip = Tip { middle: from.lerp(to, i as f32 / steps), radius: Vec2::splat(radius), softness };
        weights.paint(&tip, number(layer), 0.25);
    }
}

fn painted(map: &Heightmap) -> Weights {
    let mut weights = Weights::new(map.heights().size()).expect("a size it can be");
    for (x, y, r) in [(36.0, 52.0, 17.0), (140.0, 70.0, 19.0)] {
        stroke(&mut weights, "rock", Vec2::new(x, y), Vec2::new(x + 12.0, y + 4.0), r, 0.6);
        stroke(&mut weights, "snow", Vec2::new(x + 4.0, y), Vec2::new(x + 8.0, y + 2.0), r * 0.5, 0.8);
    }
    for (x, y) in [(20.0, 120.0), (150.0, 140.0), (110.0, 20.0), (104.0, 110.0)] {
        stroke(&mut weights, "moss", Vec2::new(x, y), Vec2::new(x + 15.0, y), 12.0, 1.0);
    }
    let path = [(84.0, 192.0), (72.0, 150.0), (88.0, 118.0), (74.0, 80.0), (80.0, 0.0)].map(Vec2::from);
    for to in path.windows(2) {
        stroke(&mut weights, "sand", to[0], to[1], 6.0, 0.7);
        stroke(&mut weights, "dirt", to[0], to[1], 3.5, 0.5);
    }
    weights
}

struct TerrainPaint;

impl Example for TerrainPaint {
    const TITLE: &'static str = "terrain_paint";

    fn init(setup: &mut Setup<'_>) -> Self {
        let hills = |at: Vec2| {
            let hill = |x: f32, y: f32| (1.0 - (at - Vec2::new(x, y)).length() * 5.0).max(0.0);
            let round = |h: f32| h * h * (3.0 - 2.0 * h);
            0.15 + 0.1 * fbm(at * 9.0, 0.45, 2.0).value + 0.55 * round(hill(0.22, 0.28)) + 0.4 * round(hill(0.76, 0.37))
        };
        let map = Heightmap::from_fn(SIDE + 1, SIDE + 1, hills).expect("a size a heightmap can be");
        let weights = setup.weights("paint", painted(&map));
        let heights = setup.heightmap("hills", map);
        let material = setup.graph_material("ground", "painted", |m| m);
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.45, 0.62, 0.85, 1.0);
        let land = sim.spawn();
        sim.set(land, TextureCollection::of_heights(heights).with_weights(WeightTexture::new(weights, LAYERS.map(String::from).into())));
        sim.set(land, Terrain::new(material, Vec2::splat(SIDE as f32), HEIGHT));
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.95, 0.85), 2.2).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(0.9) * Quat::from_rotation_x(-0.7)));
        sim.set(sun, Ambient::new(Vec3::new(0.7, 0.8, 1.0), 0.5).with_occlusion(0.0));
        Self
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let angle = time as f32 * 0.1;
        let eye = Vec3::new(angle.sin() * 92.0, 46.0, angle.cos() * 92.0);
        sim.set_camera(Camera { far: 1000.0, ..Camera::default() }, eye, Vec3::new(0.0, 2.0, 0.0));
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/terrain_paint.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use okami_ecs::Entity;
    use okami_visual::glam::UVec2;

    use super::*;
    use crate::common::Headless;

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<TerrainPaint>();
    }

    /// Flat ground seen from above, many sections meeting in the picture, with paint across
    /// their borders. If `SAME`, all begin with the same four layers; else each had others before, all
    /// painted over again, so that the fours differ, and are in another order.
    struct Meeting<const SAME: bool>;

    fn meeting(same: bool) -> Weights {
        let mut weights = Weights::new(UVec2::splat(65)).unwrap();
        if !same {
            for i in 0..64 {
                let middle = Vec2::new((i % 8) as f32, (i / 8) as f32) * 8.0 + 4.0;
                for turn in 0..3 {
                    // (Beside each other: one wholly painted over would give up its place.)
                    let middle = middle + Vec2::X * (turn as f32 - 1.0) * 2.0;
                    weights.paint(&Tip { middle, radius: Vec2::splat(0.9), softness: 0.0 }, 2 + ((i + i / 8 + turn) % 5) as u8, 1.0);
                }
            }
            weights.paint(&Tip { middle: Vec2::splat(32.0), radius: Vec2::splat(99.0), softness: 0.0 }, number("grass"), 1.0);
        }
        stroke(&mut weights, "dirt", Vec2::new(25.0, 29.0), Vec2::new(40.0, 36.0), 5.0, 1.0);
        stroke(&mut weights, "sand", Vec2::new(38.0, 26.0), Vec2::new(28.0, 39.0), 4.0, 0.8);
        weights
    }

    impl<const SAME: bool> Example for Meeting<SAME> {
        const TITLE: &'static str = "meeting";

        fn init(setup: &mut Setup<'_>) -> Self {
            let heights = setup.heightmap("flat", Heightmap::from_fn(65, 65, |_| 0.0).unwrap());
            let weights = setup.weights("paint", meeting(SAME));
            let material = setup.graph_material("ground", "painted", |m| m);
            let sim = &mut setup.sim;
            let land = sim.spawn();
            sim.set(land, TextureCollection::of_heights(heights).with_weights(WeightTexture::new(weights, LAYERS.map(String::from).into())));
            sim.set(land, Terrain::new(material, Vec2::splat(64.0), 1.0));
            let sun = sim.spawn();
            sim.set(sun, Light::directional(Vec3::ONE, 2.0));
            sim.set(sun, Transform::from_rotation(Quat::from_rotation_x(-0.9)));
            sim.set(sun, Ambient::new(Vec3::ONE, 0.5).with_occlusion(0.0));
            Self
        }

        fn simulate(&mut self, _time: f64, sim: &mut Sim<'_>) {
            sim.set_camera(Camera::default(), Vec3::new(0.01, 16.0, 0.0), Vec3::ZERO);
        }
    }

    /// Where sections with different fours meet, the picture is that of sections with the same four.
    #[test]
    fn sections_of_other_layers_meet_without_a_seam() {
        let (same, other) = (meeting(true), meeting(false));
        // Those the paint is over, each beside the next.
        let fours: Vec<[u8; 4]> = (2..6).map(|x| other.section(UVec2::new(x, 4)).numbers).collect();
        assert!(fours.windows(2).all(|f| f[0] != f[1]), "{fours:?}");
        assert!((0..65).all(|y| (0..65).all(|x| (1..=6).all(|n| same.weight(UVec2::new(x, y), n) == other.weight(UVec2::new(x, y), n)))));
        let (same, other) = (Headless::<Meeting<true>>::new(), Headless::<Meeting<false>>::new());
        let (same, other) = (same.image(), other.image());
        let most = same.pixels().zip(other.pixels()).flat_map(|(a, b)| (0..3).map(move |c| a[c].abs_diff(b[c]))).max();
        assert!(most.unwrap() <= 1, "{most:?}");
        let colours: std::collections::HashSet<[u8; 3]> = same.pixels().map(|p| [p[0] / 32, p[1] / 32, p[2] / 32]).collect();
        assert!(colours.len() > 8, "there's something to see");
    }

    /// Ground painted in the last frame if `LATE`, else from the start, by its file.
    struct Late<const LATE: bool> {
        land: Entity,
    }

    impl<const LATE: bool> Example for Late<LATE> {
        const TITLE: &'static str = "late";
        const GOLDEN_TIME: f64 = 3.0 / 60.0;
        const GOLDEN_DRAWS_ALL: bool = true;

        fn init(setup: &mut Setup<'_>) -> Self {
            let heights = setup.heightmap("flat", Heightmap::from_fn(129, 97, |_| 0.0).unwrap());
            let mut weights = Weights::new(UVec2::new(129, 97)).unwrap();
            if !LATE {
                Self::paint(&mut weights);
            }
            let weights = setup.weights("paint", weights);
            let material = setup.graph_material("ground", "painted", |m| m);
            let sim = &mut setup.sim;
            let land = sim.spawn();
            sim.set(land, TextureCollection::of_heights(heights).with_weights(WeightTexture::new(weights, LAYERS.map(String::from).into())));
            sim.set(land, Terrain::new(material, Vec2::new(128.0, 96.0), 1.0));
            sim.set(land, Ambient::new(Vec3::ONE, 1.0).with_occlusion(0.0));
            Self { land }
        }

        fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
            sim.set_camera(Camera::default(), Vec3::new(0.01, 90.0, 0.0), Vec3::ZERO);
            if LATE && time == Self::GOLDEN_TIME {
                let texture = sim.get_mut::<TextureCollection>(self.land).weights_mut().unwrap();
                let mut weights = texture.weights().unwrap().clone();
                Self::paint(&mut weights);
                texture.set_changed(Some(weights));
            }
        }
    }

    impl<const LATE: bool> Late<LATE> {
        fn paint(weights: &mut Weights) {
            stroke(weights, "rock", Vec2::new(40.0, 40.0), Vec2::new(60.0, 40.0), 9.0, 0.5);
        }
    }

    #[test]
    fn what_is_painted_is_sent_and_no_more() {
        let (late, there) = (Headless::<Late<true>>::new(), Headless::<Late<false>>::new());
        let bare = Weights::new(UVec2::new(129, 97)).unwrap();
        let mut painted = bare.clone();
        Late::<true>::paint(&mut painted);
        let changed = painted.changed(&bare).unwrap().len();
        assert!((12..30).contains(&changed), "{changed} of 192");
        assert_eq!((late.painted_sent(), there.painted_sent()), (changed, 0));
        assert!(late.image() == there.image());
    }
}
