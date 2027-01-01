//! The ID pass (`IdPass`): which entity is drawn at each pixel, drawn only
//! when asked (design/render-passes.md). A lit cube, a sphere behind a
//! soft glow (a blended sprite: only its bright middle, over half opaque,
//! is there to pick; around it the sphere behind is), a cut-out tree (its
//! gaps pick nothing), a glass cube (opaque only seen edge-on: its edges
//! pick it, its middle what's behind), and text.
//!
//! Run with:   cargo run -p okami-visual --example id_pass
//!
//! The window shows the picture; the tests pick in it, and draw the whole
//! ID image (`examples/golden/id_pass.ids.png`: a colour per entity).

mod common;

use common::{Example, Setup, Sim, hue, soft_dot_pixels, tree_pixels};
use okami_ecs::Entity;
use okami_visual::{
    BlendMode, Camera, TextString, Transform,
    okami_asset::mesh::MeshData,
    glam::{Quat, Vec2, Vec3, Vec4},
    sprite::{Billboard, SpriteDraw},
    static_mesh::MeshDraw,
    text::{TextAlign, TextDraw},
};

fn main() {
    common::run::<IdPassExample>();
}

const FONT: &[u8] = include_bytes!("fonts/NotoSans-Regular.ttf");

const EYE: Vec3 = Vec3::new(0.0, 1.4, 6.0);
const TARGET: Vec3 = Vec3::new(0.0, 0.6, 0.0);
const CAMERA: Camera = Camera {
    fov_y: 0.8,
    near: 0.1,
    far: 100.0,
    exposure: 0.0,
    tonemap: okami_visual::Tonemap::None,
    gamma: 1.0,
    projection: okami_visual::Projection::Perspective,
    height: 10.0,
    width: 0.0,
};

// Its entities are read by the tests, to check what's picked.
#[cfg_attr(not(test), allow(dead_code))]
struct IdPassExample {
    cube: Entity,
    sphere: Entity,
    glow: Entity,
    tree: Entity,
    glass: Entity,
    text: Entity,
}

/// Where the example puts things.
const CUBE_AT: Vec3 = Vec3::new(-2.0, 0.6, 0.0);
const SPHERE_AT: Vec3 = Vec3::new(0.3, 0.7, -1.2);
const GLOW_AT: Vec3 = Vec3::new(0.3, 0.7, 0.8);
const GLOW_SIZE: f32 = 2.2;
const TREE_AT: Vec3 = Vec3::new(2.3, 0.0, -0.4);
const GLASS_AT: Vec3 = Vec3::new(-1.6, 0.5, 1.6);
const TEXT_AT: Vec3 = Vec3::new(0.0, 2.2, 0.0);

impl Example for IdPassExample {
    const TITLE: &'static str = "id pass";

    fn init(setup: &mut Setup<'_>) -> Self {
        let checker = setup.texture("checker", 64, 64, common::checkerboard(64, 8));
        let (w, h, dot) = soft_dot_pixels(64);
        let dot = setup.texture("soft dot", w, h, dot);
        let (w, h, tree_image) = tree_pixels(64, 128);
        let tree_image = setup.texture("tree", w, h, tree_image);
        let cube_mesh = setup.mesh("cube", MeshData::cube(1.0));
        let sphere_mesh = setup.mesh("sphere", MeshData::uv_sphere(0.8, 32, 16));
        let atlas = okami_content::font::build_atlas(FONT, &Default::default()).unwrap();
        let font = setup.font("Noto Sans", atlas);

        let lit = setup.graph_material("lit", "lit", move |m| m.with_texture_named("albedo", checker.clone()));
        let glass = setup.graph_material("glass", "glass", |m| m);
        let glow = setup.graph_material("glow", "sprite", move |m| {
            m.with_blend(BlendMode::Alpha).with_texture_named("image", dot.clone()).with_param("emissive", 0.5f32)
        });
        let cut_out = setup.graph_material("tree", "sprite", move |m| {
            m.with_texture_named("image", tree_image.clone()).with_param("cutoff", 0.5f32)
        });
        let text_material = setup.graph_material("text", "text_glow", |m| m);

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.03, 0.03, 0.05, 1.0);
        sim.set_camera(CAMERA, EYE, TARGET);
        let place = |sim: &mut Sim<'_>, transform: Transform| {
            let entity = sim.spawn();
            sim.set(entity, transform);
            entity
        };

        let cube = place(sim, Transform::from_translation(CUBE_AT).with_rotation(Quat::from_rotation_y(0.5)));
        sim.set(cube, MeshDraw::new(cube_mesh.clone(), lit.clone()).with_color(hue(0.1) * 0.5 + Vec4::splat(0.5)));
        let sphere = place(sim, Transform::from_translation(SPHERE_AT));
        sim.set(sphere, MeshDraw::new(sphere_mesh, lit).with_color(hue(0.6) * 0.5 + Vec4::splat(0.5)));
        let glow_entity = place(sim, Transform::from_translation(GLOW_AT));
        sim.set(
            glow_entity,
            SpriteDraw::new(glow).with_billboard(Billboard::Camera).with_size(Vec2::splat(GLOW_SIZE)).with_color(Vec4::new(1.0, 0.7, 0.3, 1.0)),
        );
        let tree = place(sim, Transform::from_translation(TREE_AT));
        sim.set(
            tree,
            SpriteDraw::new(cut_out).with_billboard(Billboard::Upright).with_anchor(Vec2::new(0.5, 0.0)).with_size(Vec2::new(1.1, 2.2)),
        );
        let glass_entity = place(sim, Transform::from_translation(GLASS_AT).with_rotation(Quat::from_rotation_y(0.3)));
        sim.set(glass_entity, MeshDraw::new(cube_mesh, glass).with_color(Vec4::new(0.6, 0.85, 1.0, 0.3)));
        let text = place(sim, Transform::from_translation(TEXT_AT));
        sim.set(text, TextDraw::new(font, text_material).with_size(0.6).with_align(TextAlign::Center));
        sim.set(text, TextString::new("pick me"));

        Self { cube, sphere, glow: glow_entity, tree, glass: glass_entity, text }
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/id_pass.png` (see `common::assert_golden`), then picks.
#[cfg(test)]
mod tests {
    use okami_visual::{PlacedCamera, glam::Vec3};

    use crate::common::{Headless, assert_golden_image};

    /// The pixel `at` is drawn at (the golden images are 640x360).
    fn pixel(at: Vec3) -> (u32, u32) {
        let clip = PlacedCamera::looking_at(crate::CAMERA, crate::EYE, crate::TARGET).view_proj(640.0 / 360.0).project_point3(at);
        (((clip.x + 1.0) * 0.5 * 640.0) as u32, ((1.0 - clip.y) * 0.5 * 360.0) as u32)
    }

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::IdPassExample>();
    }

    /// The whole ID image, a colour per entity: compare it with the
    /// picture to see what a click there picks.
    #[test]
    fn ids_match_golden_image() {
        let mut headless = Headless::<crate::IdPassExample>::new();
        assert_golden_image("id_pass.ids", &headless.ids_image());
    }

    /// Ask about the pixel `at` is drawn at.
    fn pick(headless: &mut Headless<crate::IdPassExample>, at: Vec3, radius: u32) -> okami_visual::Picked {
        let (x, y) = pixel(at);
        headless.pick(x, y, radius)
    }

    #[test]
    fn a_click_picks_what_is_drawn_there() {
        let h = &mut Headless::<crate::IdPassExample>::new();
        let x = h.example();
        let (cube, sphere, glow, tree, glass, text) = (x.cube, x.sphere, x.glow, x.tree, x.glass, x.text);
        let mut at = |p: Vec3, radius: u32| pick(h, p, radius).entity;
        assert_eq!(at(crate::CUBE_AT, 0), Some(cube), "the cube");
        assert_eq!(at(crate::GLOW_AT, 0), Some(glow), "the glow's bright middle");
        // The sphere's top, behind the glow's faint edge.
        assert_eq!(at(crate::SPHERE_AT + Vec3::new(0.0, 0.6, 0.0), 0), Some(sphere), "the glow's edge, over the sphere");
        assert_eq!(at(crate::TREE_AT + Vec3::new(0.0, 1.0, 0.0), 0), Some(tree), "the tree");
        // Beside the tree's trunk, under its branches: cut out.
        assert_eq!(at(crate::TREE_AT + Vec3::new(0.3, 0.1, 0.0), 0), None, "a gap in the tree");
        // The glass's faint middle is left out: the cube behind it.
        assert_eq!(at(crate::GLASS_AT, 0), Some(cube), "glass under half opacity");
        assert_eq!(at(crate::TEXT_AT + Vec3::new(0.0, 0.2, 0.0), 6), Some(text), "the text, near enough");
        assert_eq!(at(Vec3::new(0.0, -3.0, 0.0), 0), None, "nothing");
        // The glass's edges, seen edge-on, are opaque enough: somewhere
        // around its middle (an ID is the entity's index + 1).
        let around = pick(h, crate::GLASS_AT, 80).region;
        assert!(around.ids.contains(&(glass.index() + 1)), "the glass's edges");
    }

    /// What's asked about a pixel's depth is where the surface is: the
    /// cube's near side, the sphere's top (not the glow's faint edge over it).
    #[test]
    fn a_depth_is_where_the_surface_is() {
        let h = &mut Headless::<crate::IdPassExample>::new();
        let (cube, sphere) = (h.example().cube, h.example().sphere);
        let camera = PlacedCamera::looking_at(crate::CAMERA, crate::EYE, crate::TARGET);
        let mut at = |p: Vec3| {
            let (x, y) = pixel(p);
            h.depth(x, y, 0).surface
        };
        let on_cube = at(crate::CUBE_AT).expect("the cube");
        assert_eq!(on_cube.entity, cube);
        let from_middle = on_cube.point.distance(crate::CUBE_AT);
        assert!((0.49..=0.87).contains(&from_middle), "on its side: {from_middle} from its middle");
        assert!(on_cube.point.distance(crate::EYE) < crate::CUBE_AT.distance(crate::EYE), "the near one");
        let ahead = (on_cube.point - crate::EYE).dot(camera.forward());
        assert!((on_cube.distance - ahead).abs() < 1e-2, "{} or {ahead}", on_cube.distance);
        let on_sphere = at(crate::SPHERE_AT + Vec3::new(0.0, 0.6, 0.0)).expect("the sphere");
        assert_eq!(on_sphere.entity, sphere);
        assert!((on_sphere.point.distance(crate::SPHERE_AT) - 0.8).abs() < 0.01, "{}", on_sphere.point);
        assert_eq!(at(Vec3::new(0.0, -3.0, 0.0)), None, "nothing there");
    }
}
