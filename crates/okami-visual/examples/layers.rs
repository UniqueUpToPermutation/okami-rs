//! Layers (docs/design/render-stack.md §2, §3): a first person's **gun**
//! pushed into a wall and all there all the same, its layer's passes clearing
//! the depth below them; and a **HUD** that stays put on the screen.
//!
//! * The gun is under the camera, in the layer `weapon` with all its parts (a
//!   glow at its muzzle too), seen through a narrower lens of its own
//!   (`LayerCamera`, `place = "view"`). It gets the scene's shadows and casts
//!   none.
//! * The HUD is somewhere else altogether, in the layer `hud`, seen by an
//!   orthographic camera beside it (`place = "entity"`).
//! * A debug line runs across the wall, behind the gun: it's the scene's.
//!
//! Run with:   cargo run -p okami-visual --example layers

mod common;

use common::{Example, Setup, Sim, soft_dot_pixels};
use okami_ecs::{Entity, Parent};
use okami_visual::{
    Below, BlendMode, Camera, Layer, LayerCamera, LayerPass, LayerPlace, Light, PlacedCamera, Projection, RenderStack, SceneDraw, ShadowSettings,
    StackPass, TextString, Transform,
    glam::{Quat, Vec2, Vec3, Vec4},
    okami_asset::mesh::MeshData,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    text::{TextAlign, TextDraw},
};

fn main() {
    common::run::<LayersExample>();
}

const FONT: &[u8] = include_bytes!("fonts/NotoSans-Regular.ttf");

const EYE: Vec3 = Vec3::new(0.0, 1.6, 3.0);
const TARGET: Vec3 = Vec3::new(0.0, 1.3, 0.0);
/// The gun's lens.
const GUN_LENS: Camera = Camera { fov_y: 0.7, near: 0.01, ..LENS };
const LENS: Camera = Camera {
    fov_y: 1.1,
    near: 0.1,
    far: 60.0,
    exposure: 0.0,
    tonemap: okami_visual::Tonemap::None,
    gamma: 1.0,
    projection: Projection::Perspective,
    height: 10.0,
    width: 0.0,
};
/// The barrel's far end, from the camera: well inside the wall.
const MUZZLE: Vec3 = Vec3::new(0.18, -0.12, -3.2);

// (Its tests read the rest.)
#[cfg_attr(not(test), allow(dead_code))]
struct LayersExample {
    gun: Entity,
    barrel: Entity,
    wall: Entity,
    hud: Entity,
}

impl Example for LayersExample {
    const TITLE: &'static str = "layers";
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 16.0, ..ShadowSettings::DEFAULT };

    fn stack() -> RenderStack {
        let layer = |name: &str, depth| LayerPass { layer: Some(name.into()), depth, ..Default::default() };
        let passes = vec![
            StackPass::Color(LayerPass::default()),
            StackPass::Transparent(LayerPass::default()),
            StackPass::Color(layer("weapon", Below::Clear)),
            StackPass::Transparent(layer("weapon", Below::Keep)),
            StackPass::Transparent(layer("hud", Below::Clear)),
        ];
        RenderStack::new(["scene", "weapon", "hud"].map(String::from).into(), passes).expect("a stack that can be drawn")
    }

    fn init(setup: &mut Setup<'_>) -> Self {
        let (w, h, dot) = soft_dot_pixels(64);
        let dot = setup.texture("soft dot", w, h, dot);
        let cube = setup.mesh("cube", MeshData::cube(1.0));
        let lit = setup.graph_material("lit", "lights", |m| m);
        let glow = setup.graph_material("glow", "sprite", move |m| {
            m.with_blend(BlendMode::Additive).with_texture_named("image", dot.clone())
        });
        let atlas = okami_content::font::build_atlas(FONT, &Default::default()).unwrap();
        let font = setup.font("Noto Sans", atlas);
        let letters = setup.graph_material("text", "text_glow", |m| m);

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.05, 0.07, 0.1, 1.0);
        let camera = sim.spawn();
        sim.set(camera, LENS);
        sim.set(camera, Transform::looking_at(EYE, TARGET));

        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.95, 0.85), 1.6).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.8)));
        let fill = sim.spawn();
        sim.set(fill, Light::directional(Vec3::new(0.5, 0.6, 1.0), 0.5));
        sim.set(fill, Transform::from_rotation(Quat::from_rotation_y(-0.9) * Quat::from_rotation_x(-0.4)));

        let slab = |sim: &mut Sim<'_>, parent: Option<Entity>, at: Vec3, size: Vec3, color: Vec3| {
            let entity = sim.spawn();
            if let Some(parent) = parent {
                sim.set(entity, Parent::new(parent));
            }
            sim.set(entity, Transform::from_translation(at).with_scale(size));
            sim.set(entity, MeshDraw::new(cube.clone(), lit.clone()).with_color(color.extend(1.0)));
            entity
        };
        slab(sim, None, Vec3::new(0.0, -0.1, 0.0), Vec3::new(12.0, 0.2, 12.0), Vec3::new(0.45, 0.45, 0.5));
        let wall = slab(sim, None, Vec3::new(0.6, 1.25, 0.4), Vec3::new(2.6, 2.5, 0.4), Vec3::new(0.75, 0.55, 0.4));
        slab(sim, None, Vec3::new(1.7, 1.5, 2.2), Vec3::new(0.3, 3.0, 0.3), Vec3::new(0.5, 0.7, 0.5));

        let gun = sim.spawn();
        sim.set(gun, Parent::new(camera));
        sim.set(gun, Transform::IDENTITY);
        sim.set(gun, Layer::new("weapon"));
        let steel = Vec3::new(0.6, 0.65, 0.75);
        let barrel = slab(sim, Some(gun), MUZZLE.with_z(MUZZLE.z * 0.5 - 0.3), Vec3::new(0.07, 0.07, -MUZZLE.z - 0.6), steel);
        slab(sim, Some(gun), MUZZLE.with_z(-0.9) - Vec3::Y * 0.09, Vec3::new(0.09, 0.14, 0.5), steel * 0.5);
        let muzzle = sim.spawn();
        sim.set(muzzle, Parent::new(gun));
        sim.set(muzzle, Transform::from_translation(MUZZLE));
        sim.set(muzzle, SpriteDraw::new(glow).with_size(Vec2::splat(0.5)).with_color(Vec4::new(1.0, 0.6, 0.2, 1.0)));
        let gun_lens = sim.spawn();
        sim.set(gun_lens, GUN_LENS);
        sim.set(gun_lens, LayerCamera { layer: "weapon".into(), place: LayerPlace::View });

        // Under the floor: only its own camera sees it.
        let far_off = Vec3::new(0.0, -50.0, 0.0);
        let hud_camera = sim.spawn();
        sim.set(hud_camera, Camera { projection: Projection::Orthographic, height: 10.0, ..Camera::default() });
        sim.set(hud_camera, Transform::from_translation(far_off + Vec3::Z * 5.0));
        sim.set(hud_camera, LayerCamera { layer: "hud".into(), place: LayerPlace::Entity });
        let hud = sim.spawn();
        sim.set(hud, Transform::from_translation(far_off + Vec3::new(-8.4, -4.4, 0.0)));
        sim.set(hud, Layer::new("hud"));
        sim.set(hud, TextDraw::new(font, letters).with_size(1.6).with_align(TextAlign::Left));
        sim.set(hud, TextString::new("30 / 90"));
        Self { gun, barrel, wall, hud }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        // A little sway.
        let sway = Vec3::new((time * 1.3).sin() as f32, (time * 2.6).sin() as f32, 0.0) * 0.01;
        sim.get_mut::<Transform>(self.gun).translation = sway;
    }

    fn debug(&mut self, _time: f64, draw: &mut SceneDraw) {
        draw.line_width(Vec3::new(-1.5, 1.0, 0.65), Vec3::new(2.5, 1.0, 0.65), 4.0, Vec4::new(0.2, 1.0, 0.4, 1.0));
    }
}

/// Where the layer `weapon` is seen from.
#[cfg_attr(not(test), allow(dead_code))]
fn gun_camera() -> PlacedCamera {
    PlacedCamera::looking_at(GUN_LENS, EYE, TARGET)
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/layers.png` (see `common::assert_golden`), then picks.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Headless;

    /// The frustums, in order: a camera per layer, then the cascades.
    const SCENE: usize = 0;
    const WEAPON: usize = 1;
    const HUD: usize = 2;
    const CASCADES: std::ops::RangeInclusive<usize> = 3..=6;

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<LayersExample>();
    }

    /// Each layer's camera sees its own, and the gun casts no shadow.
    #[test]
    fn layers_are_seen_by_their_cameras() {
        let headless = Headless::<LayersExample>::new();
        let LayersExample { barrel, wall, hud, .. } = *headless.example();
        let visible = headless.visible();
        assert_eq!(visible.frustums(), CASCADES.end() + 1);
        for (entity, seen_by) in [(wall, SCENE), (barrel, WEAPON), (hud, HUD)] {
            let cameras: Vec<_> = (SCENE..=HUD).filter(|&f| visible.sees(f, entity)).collect();
            assert_eq!(cameras, [seen_by]);
        }
        let casts = |entity| CASCADES.into_iter().any(|f| visible.sees(f, entity));
        assert!(casts(wall));
        assert!(!casts(barrel), "only the first layer casts, unless the project says");
    }

    /// What's seen on top is what's picked: the barrel, where it's inside
    /// the wall.
    #[test]
    fn the_gun_is_picked_through_the_wall() {
        let mut headless = Headless::<LayersExample>::new();
        let LayersExample { barrel, wall, .. } = *headless.example();
        let mut at = |from: &PlacedCamera, p: Vec3| {
            let clip = from.view_proj(640.0 / 360.0).project_point3(p);
            let (x, y) = ((clip.x + 1.0) * 320.0, (1.0 - clip.y) * 180.0);
            headless.pick(x as u32, y as u32, 0).entity
        };
        let camera = gun_camera();
        let inside = camera.transform().to_matrix().transform_point3(MUZZLE.with_z(-2.55));
        assert!(inside.z < 0.6 && inside.z > 0.2, "inside the wall: {inside}");
        assert_eq!(at(&camera, inside), Some(barrel));
        assert_eq!(at(&PlacedCamera { camera: LENS, ..camera }, Vec3::new(-0.4, 2.0, 0.6)), Some(wall));
    }

    /// Depth is cleared before the gun is drawn, and it has a camera of its own:
    /// each surface is still where it is in the world.
    #[test]
    fn depths_are_through_each_layers_camera() {
        let mut headless = Headless::<LayersExample>::new();
        let LayersExample { barrel, wall, .. } = *headless.example();
        let camera = gun_camera();
        let mut at = |from: &PlacedCamera, p: Vec3| {
            let clip = from.view_proj(640.0 / 360.0).project_point3(p);
            let (x, y) = ((clip.x + 1.0) * 320.0, (1.0 - clip.y) * 180.0);
            headless.depth(x as u32, y as u32, 0).surface.expect("something there")
        };
        let inside = camera.transform().to_matrix().transform_point3(MUZZLE.with_z(-2.55));
        let on_barrel = at(&camera, inside);
        assert_eq!(on_barrel.entity, barrel);
        // Its near skin, on the way to the point inside it.
        let (seen, way) = (on_barrel.point - EYE, inside - EYE);
        assert!(seen.reject_from(way).length() < 0.02, "{}, not on the way to {inside}", on_barrel.point);
        assert!((0.5..1.0).contains(&(seen.length() / way.length())), "{} of {}", seen.length(), way.length());
        let on_face = Vec3::new(-0.4, 2.0, 0.6);
        let on_wall = at(&PlacedCamera { camera: LENS, ..camera }, on_face);
        assert_eq!(on_wall.entity, wall);
        assert!(on_wall.point.distance(on_face) < 0.05, "{}, not {on_face}", on_wall.point);
    }
}
