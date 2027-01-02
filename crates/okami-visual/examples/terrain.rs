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
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 900.0, cascades: 4, map_size: 2048, ..ShadowSettings::DEFAULT };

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
        sim.set(sun, Ambient::new(Vec3::new(0.6, 0.75, 1.0), 0.35).with_occlusion(0.0));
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
    use std::sync::Arc;

    use okami_geometry::Heights;
    use okami_visual::{glam::UVec2, okami_asset::Resource, terrain::{Dab, SculptTool, Stroke}};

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
            sim.set(land, Ambient::new(Vec3::ONE, 1.0).with_occlusion(0.0));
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
        const SHADOWS: ShadowSettings = ShadowSettings { distance: 500.0, cascades: 4, map_size: 2048, ..ShadowSettings::DEFAULT };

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
            sim.set(sun, Ambient::new(Vec3::ONE, 0.2).with_occlusion(0.0));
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
            sim.set(sun, Ambient::new(Vec3::ONE, 0.3).with_occlusion(0.0));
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

    /// Ground `strokes` are made on, seen from `FROM` metres away; `map` is its file.
    struct Sculpted<const FROM: u32> {
        land: Entity,
        file: Resource<Heightmap>,
        stroke: Option<Stroke>,
        changed: Option<Heights>,
    }

    thread_local! {
        /// What [`Sculpted`]'s file holds (`None`: rough ground).
        static FILE: std::cell::RefCell<Option<Heights>> = const { std::cell::RefCell::new(None) };
    }

    const SAMPLES: (u32, u32) = (513, 449);

    fn rough_ground() -> Heightmap {
        Heightmap::from_fn(SAMPLES.0, SAMPLES.1, |at| 0.5 + 0.3 * fbm(at * 30.0, 0.5, 2.0).value).unwrap()
    }

    impl<const FROM: u32> Example for Sculpted<FROM> {
        const TITLE: &'static str = "sculpted";
        const GOLDEN_TIME: f64 = 0.0;

        fn init(setup: &mut Setup<'_>) -> Self {
            let file = FILE.with_borrow(|file| file.as_ref().map(|h| Heightmap::new(SAMPLES.0, SAMPLES.1, h.iter().collect()).unwrap()));
            let map = setup.heightmap("land", file.unwrap_or_else(rough_ground));
            let material = setup.graph_material("ground", "ground", |m| m);
            let sim = &mut setup.sim;
            let land = sim.spawn();
            sim.set(land, TextureCollection::of_heights(map.clone()));
            sim.set(land, Terrain::new(material, Vec2::new(512.0, 448.0), 60.0));
            let sun = sim.spawn();
            sim.set(sun, Light::directional(Vec3::ONE, 1.5));
            sim.set(sun, Transform::from_rotation(Quat::from_rotation_x(-0.7)));
            sim.set(sun, Ambient::new(Vec3::ONE, 0.3).with_occlusion(0.0));
            Self { land, file: map, stroke: None, changed: None }
        }

        fn simulate(&mut self, _time: f64, sim: &mut Sim<'_>) {
            let from = Vec3::new(0.3, 0.8, 0.5) * FROM as f32;
            sim.set_camera(Camera { far: 4000.0, ..Camera::default() }, Vec3::new(2.0, 30.0, 31.0) + from, Vec3::new(2.0, 30.0, 31.0));
            let texture = sim.get_mut::<TextureCollection>(self.land).height_mut().unwrap();
            texture.set_changed(self.changed.clone());
            texture.stroke = self.stroke.clone();
        }
    }

    /// Dabs from one corner of sections to beyond the next.
    fn dabs(amount: f32, level: f32) -> Vec<Dab> {
        let middle = |i: u32| Vec2::new(250.0 + 4.0 * i as f32, 255.0);
        (0..6).map(|i| Dab { middle: middle(i), radius: Vec2::new(20.0, 16.0), softness: 0.7, amount, level }).collect()
    }

    /// A stroke made over some frames: what came of it, and the picture just
    /// before it's over.
    fn sculpt<const FROM: u32>(h: &mut Headless<Sculpted<FROM>>, id: u64, tool: SculptTool, dabs: &[Dab]) -> (Heights, image::RgbaImage) {
        let stroke = |n: usize, done| Stroke { id, tool, dabs: Arc::new(dabs[..n].to_vec()), done };
        for n in 1..=dabs.len() {
            for made in h.next_frame(|e| e.stroke = Some(stroke(n, false))) {
                assert!(made.stroke == id && !made.done);
            }
        }
        let image = h.image();
        for _ in 0..200 {
            let made = h.next_frame(|e| e.stroke = Some(stroke(dabs.len(), true)));
            if let Some(last) = made.into_iter().find(|m| m.done) {
                // Taken: as the editor does.
                h.next_frame(|e| (e.stroke, e.changed) = (None, Some(last.heights.clone())));
                assert_eq!(h.sections_sent(), 0, "what came from the GPU isn't sent back");
                return (last.heights, image);
            }
        }
        panic!("it's never over");
    }

    /// The most any channel of any pixel differs by, and how many pixels do by over 2.
    fn difference(a: &image::RgbaImage, b: &image::RgbaImage) -> (u8, usize) {
        let each = a.pixels().zip(b.pixels()).map(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap());
        each.fold((0, 0), |(most, count), d| (most.max(d), count + usize::from(d > 2)))
    }

    /// `h`'s picture is, to the last bit, the one of the heights in [`FILE`]: that one. If
    /// not, says by how much, and whether each, drawn again, is what it was: the ground
    /// differs, or a GPU doesn't draw the same twice.
    fn assert_as_its_file<const FROM: u32>(h: &mut Headless<Sculpted<FROM>>, what: &str) -> image::RgbaImage {
        let new = || Headless::<Sculpted<FROM>>::new().image();
        let (now, there) = (h.image(), new());
        if now != there {
            h.next_frame(|_| {});
            let (again, there_again) = (h.image(), new());
            panic!(
                "{what}, from {FROM}: (most, pixels over 2) {:?}, {} pixels at all; drawn again {:?}, its own again {}, the file's again {}",
                difference(&now, &there),
                now.pixels().zip(there.pixels()).filter(|(a, b)| a != b).count(),
                difference(&again, &there_again),
                if again == now { "the same" } else { "another" },
                if there_again == there { "the same" } else { "another" },
            );
        }
        there
    }

    fn assert_sculpted<const FROM: u32>() {
        FILE.set(None);
        let h = &mut Headless::<Sculpted<FROM>>::new();
        let before = h.example().file.get().unwrap().heights().clone();
        let (raised, while_raising) = sculpt(h, 1, SculptTool::Raise, &dabs(900.0, 0.0));
        // Only the sections it's in are others: 230 to 290 by 239 to 271.
        assert_eq!(raised.changed(&before).unwrap(), [(7, 7), (8, 7), (9, 7), (7, 8), (8, 8), (9, 8)].map(|(x, y)| UVec2::new(x, y)));
        // All of it in the middle; nothing past the edge.
        assert!(raised.get(260, 255) > before.get(260, 255) + 3000);
        assert_eq!((raised.get(229, 255), raised.get(260, 272)), (before.get(229, 255), before.get(260, 272)));

        // As it's drawn while it goes, from what the shaders made, and as it
        // is from a file of those heights: the same but for rounding.
        FILE.set(Some(raised.clone()));
        let there = assert_as_its_file(h, "raised");
        let (most, many) = difference(&while_raising, &there);
        assert!(most <= 24 && many < 400, "{most}, {many} pixels, from {FROM}");

        // The others, on top of it.
        let (flat, _) = sculpt(h, 2, SculptTool::Flatten, &dabs(0.9, 30_000.0));
        assert!((29_900..=30_100).contains(&flat.get(260, 255)), "{}", flat.get(260, 255));
        let (rough, _) = sculpt(h, 3, SculptTool::Noise, &dabs(800.0, 0.0));
        let around = |h: &Heights| -> u32 { (250..270).map(|x| u32::from(h.get(x, 255).abs_diff(h.get(x + 1, 255)))).sum() };
        assert!(around(&rough) > around(&flat) + 2000, "{} {}", around(&rough), around(&flat));
        let (smooth, _) = sculpt(h, 4, SculptTool::Smooth, &dabs(1.0, 0.0));
        assert!(around(&smooth) * 4 < around(&rough) * 3, "{} {}", around(&smooth), around(&rough));
        // Rain: some of the slope goes, some is left further down, none of it far up or down.
        let (bare, _) = sculpt(h, 6, SculptTool::Erode, &dabs(4.0, 200.0));
        let differ = |by: fn(u16, u16) -> bool| bare.iter().zip(smooth.iter()).filter(|(now, was)| by(*now, *was)).count();
        assert!(differ(|now, was| now < was) > 300 && differ(|now, was| now > was) > 50, "{} lower, {} higher", differ(|a, b| a < b), differ(|a, b| a > b));
        assert!(bare.iter().zip(smooth.iter()).all(|(now, was)| now.abs_diff(was) < 200 * 16), "no needles");
        FILE.set(Some(bare));
        assert_as_its_file(h, "after them all");

        // Undone: as at the start. One given up leaves nothing of it.
        h.next_frame(|e| e.changed = None);
        h.next_frame(|e| e.stroke = Some(Stroke { id: 5, tool: SculptTool::Raise, dabs: Arc::new(dabs(5000.0, 0.0)), done: false }));
        FILE.set(None);
        let first = Headless::<Sculpted<FROM>>::new().image();
        assert!(h.image() != first);
        h.next_frame(|e| (e.stroke, e.changed) = (None, Some(before.clone())));
        assert!(h.image() == first, "given up");
    }

    /// Strokes are worked out on the GPU and come back: what's drawn after is
    /// what a file of those heights would be, near and in its coarser levels.
    #[test]
    fn strokes_sculpt_the_ground() {
        assert_sculpted::<60>();
        assert_sculpted::<900>();
    }

    /// One over the heightmap's corner, and nonsense.
    #[test]
    fn strokes_past_the_edge_do_no_harm() {
        FILE.set(None);
        let h = &mut Headless::<Sculpted<60>>::new();
        let dab = |middle, radius| Dab { middle, radius: Vec2::splat(radius), softness: 0.5, amount: 70_000.0, level: 0.0 };
        let at = Vec2::new(SAMPLES.0 as f32, SAMPLES.1 as f32);
        let dabs = [dab(at, 10.0), dab(Vec2::splat(-50.0), 10.0), dab(Vec2::NAN, 10.0), dab(at, f32::INFINITY), dab(Vec2::ZERO, 0.0)];
        let (heights, _) = sculpt(h, 1, SculptTool::Raise, &dabs);
        assert_eq!((heights.get(SAMPLES.0 - 1, SAMPLES.1 - 1), heights.get(0, 0)), (65535, 65535));
        assert_eq!(heights.get(100, 100), rough_ground().heights().get(100, 100));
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

    /// The hills from above, in a wireframe view.
    struct Wire;

    impl Example for Wire {
        const TITLE: &'static str = "wire";

        fn init(setup: &mut Setup<'_>) -> Self {
            TerrainExample::init(setup);
            let camera = setup.sim.spawn();
            setup.sim.set(camera, Camera { far: 4000.0, ..Camera::default() });
            setup.sim.set(camera, Transform::looking_at(Vec3::new(0.0, 200.0, 60.0), Vec3::ZERO));
            setup.sim.set(camera, okami_visual::View { wireframe: true, ..Default::default() });
            Self
        }

        fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
    }

    /// Its triangles' edges, the background between them.
    #[test]
    fn a_wireframe_view_shows_its_triangles() {
        let drawn = Headless::<Wire>::new();
        assert!(drawn.terrain_patches() > 0);
        let image = drawn.image();
        if let Ok(folder) = std::env::var("OKAMI_KEEP") {
            image.save(format!("{folder}/terrain_wire.png")).unwrap();
        }
        // Close by, in the lower half: cells of some pixels.
        let near = image.rows().skip(240).flatten();
        let (lit, all) = near.fold((0, 0), |(lit, all), p| (lit + u32::from(p[2] > 60), all + 1));
        assert!((all / 20..all * 3 / 4).contains(&lit), "{lit} of {all} pixels are edges");
    }
}
