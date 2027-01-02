//! Ambient occlusion (`Ambient::occlusion_radius`, docs/design/ssao.md): a
//! courtyard in soft sunlight. Corners, and where things stand on the ground,
//! are darker, in the sun as in the shade: what's near keeps the light from them.
//!
//! Run with:   cargo run -p okami-visual --example occlusion

mod common;

use std::f32::consts::TAU;

use common::{Example, Setup, Sim};
use okami_visual::{
    Ambient, Camera, Light, Passes, ShadowSettings, Transform,
    glam::{Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<Occlusion>();
}

/// How near things keep the light from each other.
const RADIUS: f32 = 0.9;

/// `OPEN`: without it, to compare.
struct Occlusion<const OPEN: bool = false>;

impl<const OPEN: bool> Example for Occlusion<OPEN> {
    const TITLE: &'static str = "ambient occlusion";
    const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 20.0, cascades: 1, map_size: 2048, ..ShadowSettings::DEFAULT };

    fn init(setup: &mut Setup<'_>) -> Self {
        let cube = setup.mesh("cube", MeshData::cube(1.0));
        let ball = setup.mesh("ball", MeshData::uv_sphere(0.5, 64, 32));
        let plaster = setup.graph_material("plaster", "ambient", |m| m.with_param("roughness", 0.9f32));
        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.6, 0.66, 0.72, 1.0);
        sim.set_camera(Camera { fov_y: 0.75, ..Camera::default() }, Vec3::new(4.6, 3.6, 6.6), Vec3::new(-0.2, 0.75, 0.0));
        let sky = sim.spawn();
        let ambient = Ambient { occlusion_strength: 1.0, ..Ambient::new(Vec3::new(0.93, 0.97, 1.0), 0.45) };
        sim.set(sky, ambient.with_occlusion(if OPEN { 0.0 } else { RADIUS }));
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.95, 0.85), 0.9).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.9)));

        let mut put = |mesh: &okami_asset::Resource<okami_asset::Mesh>, at: Vec3, size: Vec3, turn: f32, color: Vec3| {
            let entity = sim.spawn();
            sim.set(entity, MeshDraw::new(mesh.clone(), plaster.clone()).with_color(color.extend(1.0)));
            sim.set(entity, Transform::from_translation(at).with_rotation(Quat::from_rotation_y(turn * TAU)).with_scale(size));
        };
        let (wall, warm, cool) = (Vec3::new(0.75, 0.72, 0.66), Vec3::new(0.75, 0.42, 0.25), Vec3::new(0.35, 0.5, 0.6));
        put(&cube, Vec3::new(0.0, -0.1, 0.0), Vec3::new(9.0, 0.2, 9.0), 0.0, wall);
        put(&cube, Vec3::new(0.0, 1.3, -2.6), Vec3::new(9.0, 2.6, 0.4), 0.0, wall);
        put(&cube, Vec3::new(-3.0, 1.3, 0.0), Vec3::new(0.4, 2.6, 9.0), 0.0, wall);
        // Steps along the back wall.
        for i in 0..4 {
            let height = 0.3 * (4 - i) as f32;
            put(&cube, Vec3::new(-2.5 + 0.55 * i as f32, height / 2.0, -1.8), Vec3::new(0.55, height, 1.2), 0.0, wall);
        }
        // Crates, one on two others.
        put(&cube, Vec3::new(0.9, 0.45, -1.7), Vec3::splat(0.9), 0.01, warm);
        put(&cube, Vec3::new(1.95, 0.45, -1.6), Vec3::splat(0.9), -0.02, warm);
        put(&cube, Vec3::new(1.4, 1.25, -1.65), Vec3::splat(0.7), 0.05, warm);
        // Balls on the ground, touching.
        for (x, z, size) in [(-0.9, 0.7, 1.1), (0.1, 0.95, 0.8), (-0.35, 1.65, 0.6)] {
            put(&ball, Vec3::new(x, size / 2.0, z), Vec3::splat(size), 0.0, cool);
        }
        // Posts close together.
        for i in 0..6 {
            put(&cube, Vec3::new(2.1 + 0.22 * i as f32, 0.4, 0.7), Vec3::new(0.1, 0.8, 0.1), 0.0, wall);
        }
        Self
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/occlusion.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use okami_ecs::{Entity, Parent};
    use okami_visual::{
        Antialiasing, AntialiasingSettings, Below, Layer, LayerCamera, LayerPass, LayerPlace, OcclusionQuality, OcclusionSettings, PlacedCamera,
        Projection, RenderStack, StackPass, VisibleRange,
        glam::{Vec2, Vec3Swizzles},
    };

    use super::*;
    use crate::common::{Headless, assert_golden_image};

    #[test]
    fn matches_golden_image() {
        assert_golden_image("occlusion", &Headless::<Occlusion>::new().image());
        assert_golden_image("occlusion.open", &Headless::<Occlusion<true>>::new().image());
    }

    const MEDIUM: u8 = 0;
    const LOW: u8 = 1;
    const HIGH: u8 = 2;
    const MSAA: u8 = 3;
    const OFF: u8 = 4;
    const FLAT: u8 = 5;
    const SUN: u8 = 6;

    /// A floor and a wall at a right angle, far wider than the radius, white, in white
    /// ambient light alone: seen in `LOOK`'s way.
    struct Corner<const LOOK: u8>;

    /// The corner runs along x, the floor towards +z, the wall up.
    const CORNER_RADIUS: f32 = 1.0;

    fn corner_camera(flat: bool) -> PlacedCamera {
        let lens = Camera { fov_y: 0.8, ..Camera::default() };
        let lens = if flat { Camera { projection: Projection::Orthographic, height: 5.0, ..lens } } else { lens };
        PlacedCamera::looking_at(lens, Vec3::new(0.0, 4.0, 6.0), Vec3::new(0.0, 0.8, 0.8))
    }

    fn slab(setup: &mut Setup<'_>, at: Vec3, size: Vec3) -> Entity {
        let cube = setup.mesh("cube", MeshData::cube(1.0));
        let white = setup.graph_material("white", "ambient", |m| m.with_param("roughness", 1.0f32));
        let entity = setup.sim.spawn();
        setup.sim.set(entity, MeshDraw::new(cube, white));
        setup.sim.set(entity, Transform::from_translation(at).with_scale(size));
        entity
    }

    fn corner(setup: &mut Setup<'_>) {
        slab(setup, Vec3::new(0.0, -0.5, 10.0), Vec3::new(40.0, 1.0, 20.0));
        slab(setup, Vec3::new(0.0, 5.0, -0.5), Vec3::new(40.0, 12.0, 1.0));
    }

    impl<const LOOK: u8> Example for Corner<LOOK> {
        const TITLE: &'static str = "corner";
        const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };
        const ANTIALIASING: AntialiasingSettings = AntialiasingSettings::new(if LOOK == MSAA { Antialiasing::Msaa } else { Antialiasing::None });
        const OCCLUSION: OcclusionSettings = OcclusionSettings {
            quality: match LOOK {
                LOW => OcclusionQuality::Low,
                HIGH => OcclusionQuality::High,
                OFF => OcclusionQuality::Off,
                _ => OcclusionQuality::Medium,
            },
        };

        fn init(setup: &mut Setup<'_>) -> Self {
            corner(setup);
            let sky = setup.sim.spawn();
            let in_the_sun = LOOK == SUN;
            let ambient = Ambient::new(Vec3::ONE, if in_the_sun { 0.0 } else { 0.9 }).with_occlusion(CORNER_RADIUS);
            setup.sim.set(sky, Ambient { occlusion_strength: 1.0, ..ambient });
            if in_the_sun {
                setup.sim.set(sky, Light::directional(Vec3::ONE, 0.9));
                setup.sim.set(sky, Transform::from_rotation(Quat::from_rotation_x(-TAU / 8.0)));
            }
            let camera = setup.sim.spawn();
            setup.sim.set(camera, corner_camera(LOOK == FLAT).camera);
            setup.sim.set(camera, corner_camera(LOOK == FLAT).transform());
            Self
        }

        fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
    }

    fn linear(byte: u8) -> f32 {
        let c = f32::from(byte) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }

    /// The light of `image`, averaged over a few pixels beside where `at` is seen.
    fn light(image: &image::RgbaImage, camera: &PlacedCamera, at: Vec3) -> f32 {
        let clip = camera.view_proj(640.0 / 360.0).project_point3(at).xy();
        let pixel = (clip * Vec2::new(0.5, -0.5) + 0.5) * Vec2::new(640.0, 360.0);
        let around = -3..=3i32;
        let row = around.map(|x| linear(image.get_pixel((pixel.x as i32 + x) as u32, pixel.y as u32)[1]));
        row.sum::<f32>() / 7.0
    }

    /// How open the corner is at each place on its floor, against the same picture with none.
    fn openness<const LOOK: u8>(at: &[f32]) -> Vec<f32> {
        let camera = corner_camera(LOOK == FLAT);
        let (with, without) = (Headless::<Corner<LOOK>>::new().image(), Headless::<Corner<OFF>>::new().image());
        // (White under white ambient light is as bright everywhere.)
        let open = if LOOK == SUN { light(&with, &camera, Vec3::new(0.0, 0.0, 3.0)) } else { light(&without, &corner_camera(false), Vec3::new(0.0, 0.0, 3.0)) };
        at.iter().map(|&z| light(&with, &camera, Vec3::new(0.0, 0.0, z)) / open).collect()
    }

    /// Against a wall with no end, half of the sky is gone, and a radius away from it
    /// none: however it's worked out, and through a lens without perspective too.
    #[test]
    fn a_corner_is_as_dark_as_it_should_be() {
        type Openness = fn(&[f32]) -> Vec<f32>;
        let looks: [(&str, Openness); 6] = [
            ("medium", openness::<MEDIUM>),
            ("low", openness::<LOW>),
            ("high", openness::<HIGH>),
            ("msaa", openness::<MSAA>),
            ("sun", openness::<SUN>),
            ("orthographic", openness::<FLAT>),
        ];
        for (name, openness) in looks {
            let open = openness(&[0.06, 0.3, 0.6, 1.2, 3.0]);
            println!("{name}: {open:.3?}");
            assert!((0.45..0.68).contains(&open[0]), "{name}: {open:?}");
            assert!(open.is_sorted_by(|a, b| *a <= b + 0.01), "lighter further out: {name}: {open:?}");
            assert!(open[3..].iter().all(|o| (o - 1.0).abs() < 0.02), "nothing is near there: {name}: {open:?}");
        }
    }

    /// The corner with more in front of it: glass, a thing in a layer of its
    /// own, a thing half faded out.
    struct InFront<const WHAT: u8>;
    const LAYER: u8 = 0;
    const FADING: u8 = 1;
    const GLASS: u8 = 2;

    /// Its middle, well in front of the corner.
    const FRONT: Vec3 = Vec3::new(0.0, 2.2, 3.2);

    impl<const WHAT: u8> Example for InFront<WHAT> {
        const TITLE: &'static str = "in front";
        const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };

        fn stack() -> RenderStack {
            let weapon = LayerPass { layer: Some("weapon".into()), depth: Below::Clear, ..Default::default() };
            let passes = vec![StackPass::Color(LayerPass::default()), StackPass::Transparent(LayerPass::default()), StackPass::Color(weapon)];
            RenderStack::new(["scene", "weapon"].map(String::from).into(), passes).expect("a stack that can be drawn")
        }

        fn init(setup: &mut Setup<'_>) -> Self {
            Corner::<MEDIUM>::init(setup);
            let thing = slab(setup, FRONT, Vec3::new(1.6, 0.8, 0.02));
            setup.sim.set(thing, Transform { translation: FRONT, scale: Vec3::new(1.6, 0.8, 0.02), rotation: corner_camera(false).transform().rotation });
            match WHAT {
                LAYER => {
                    setup.sim.set(thing, Layer::new("weapon"));
                    // (Seen by a lens of its own, as a gun is.)
                    let lens = setup.sim.spawn();
                    setup.sim.set(lens, corner_camera(false).camera);
                    setup.sim.set(lens, LayerCamera { layer: "weapon".into(), place: LayerPlace::View });
                }
                FADING => {
                    let group = setup.sim.spawn();
                    let away = corner_camera(false).eye.distance(FRONT) * (corner_camera(false).camera.fov_y / 2.0).tan() * 3f32.sqrt();
                    setup.sim.set(group, VisibleRange::new(0.0, away));
                    setup.sim.set(group, Transform::from_translation(FRONT));
                    setup.sim.get_mut::<Transform>(thing).translation = Vec3::ZERO;
                    setup.sim.set(thing, Parent::new(group));
                }
                _ => {
                    let glass = setup.graph_material("glass", "glass", |m| m.with_param("rim", 0.0f32));
                    let mesh = setup.mesh("pane", MeshData::cube(1.0));
                    setup.sim.set(thing, MeshDraw::new(mesh, glass).with_color(Vec4::new(1.0, 1.0, 1.0, 0.0)));
                }
            }
            Self
        }

        fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
    }

    /// What's in front is as bright as the open floor: the corner's darkness isn't on it, nor
    /// round it on what's behind.
    #[test]
    fn whats_in_front_keeps_its_own_light() {
        let camera = corner_camera(false);
        let plain = Headless::<Corner<MEDIUM>>::new().image();
        let open = light(&plain, &camera, Vec3::new(0.0, 0.0, 3.0));
        let layer = Headless::<InFront<LAYER>>::new().image();
        let fading = Headless::<InFront<FADING>>::new().image();
        let glass = Headless::<InFront<GLASS>>::new().image();
        if let Some(dir) = std::env::var_os("OKAMI_PICTURES") {
            for (name, image) in [("plain", &plain), ("layer", &layer), ("fading", &fading), ("glass", &glass)] {
                image.save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
            }
        }
        let on_layer = light(&layer, &camera, FRONT);
        assert!((on_layer / open - 1.0).abs() < 0.02, "{on_layer}, not {open}");
        // Clear glass: what's behind it is as it was.
        for y in [0.9f32, 1.2, 1.5] {
            let (seen, was) = (light(&glass, &camera, Vec3::new(0.0, y, 0.0)), light(&plain, &camera, Vec3::new(0.0, y, 0.0)));
            assert!((seen - was).abs() < 0.02, "through glass {seen}, not {was}");
        }
        // Half there, in a pattern of pixels: each as bright as what it's of.
        // (Above its middle, where the corner isn't behind it.)
        let on_fading = light(&fading, &camera, FRONT + camera.transform().rotation * Vec3::Y * 0.25);
        assert!((on_fading / open - 1.0).abs() < 0.08, "{on_fading}, not {open}");
    }

    /// A 2D scene: a sprite seen flat, an `Ambient` beside it, and a mesh if `MESH`.
    struct Flat<const MESH: bool>;

    impl<const MESH: bool> Example for Flat<MESH> {
        const TITLE: &'static str = "flat";
        const PASSES: Passes = Passes { meshes: true, sprites: true, ..Passes::NONE };

        fn init(setup: &mut Setup<'_>) -> Self {
            let image = setup.texture("white", 1, 1, vec![255; 4]);
            let material = setup.graph_material("sprite", "sprite", move |m| m.with_texture_named("image", image.clone()));
            if MESH {
                slab(setup, Vec3::new(0.0, 0.0, -2.0), Vec3::ONE);
            }
            let sim = &mut setup.sim;
            sim.set_camera(Camera { projection: Projection::Orthographic, height: 5.0, ..Camera::default() }, Vec3::Z * 5.0, Vec3::ZERO);
            let sprite = sim.spawn();
            sim.set(sprite, okami_visual::sprite::SpriteDraw::new(material));
            sim.set(sprite, Ambient::default());
            Self
        }

        fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
    }

    /// Sprites aren't darkened: a scene of them alone doesn't pay for working it out.
    #[test]
    fn a_scene_of_sprites_goes_without() {
        assert!(!Headless::<Flat<false>>::new().occluded());
        assert!(Headless::<Flat<true>>::new().occluded());
    }
}
