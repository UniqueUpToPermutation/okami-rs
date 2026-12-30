//! Passes after `post` (docs/design/render-stack.md §5): a **HUD** drawn in
//! the screen's own colours, over a scene whose exposure swings.
//!
//! The scene (patches of light from 1/16 to 64, a lit cube) goes through the
//! camera's exposure and tone mapping; the HUD (a see-through panel, its bar,
//! text, a cube for an icon) is in the layer `hud`, whose passes come after
//! `post`: it looks the same however bright the scene is. The scene's
//! depth is cleared first, so nothing in it hides the HUD.
//!
//! Run with:   cargo run -p okami-visual --example hud

mod common;

use common::{Example, Setup, Sim};
use okami_visual::{
    Below, BlendMode, Camera, Layer, LayerCamera, LayerPass, LayerPlace, Light, Passes, Projection, RenderStack, SceneDraw, StackPass, TextString,
    Tonemap, Transform,
    glam::{Quat, Vec2, Vec3, Vec4},
    okami_asset::mesh::MeshData,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    text::{TextAlign, TextDraw},
};

fn main() {
    common::run::<HudExample<SWINGING>>();
}

const FONT: &[u8] = include_bytes!("fonts/NotoSans-Regular.ttf");

/// The exposure goes up and down (the window).
const SWINGING: i32 = i32::MAX;

/// The health bar's colour: linear, and shown as it is.
const BAR: Vec4 = Vec4::new(0.9, 0.1, 0.05, 1.0);
/// The HUD's own camera sees 16 × 9 units round here, far from the scene.
const HUD: Vec3 = Vec3::new(0.0, -100.0, 0.0);

/// The scene exposed by `EXPOSURE` stops, into an sRGB target (or a plain
/// one: `LINEAR`, whose colours are encoded as they're brought to it).
/// Without `HUD_THERE`, nothing is in the HUD's layer.
struct HudExample<const EXPOSURE: i32, const LINEAR: bool = false, const HUD_THERE: bool = true>;

impl<const EXPOSURE: i32, const LINEAR: bool, const HUD_THERE: bool> HudExample<EXPOSURE, LINEAR, HUD_THERE> {
    fn look(sim: &mut Sim<'_>, exposure: f32) {
        // (The gamma isn't the HUD's either.)
        let camera = Camera { tonemap: Tonemap::Aces, exposure, gamma: 1.2, ..Camera::default() };
        sim.set_camera(camera, Vec3::ZERO, Vec3::NEG_Z);
    }
}

impl<const EXPOSURE: i32, const LINEAR: bool, const HUD_THERE: bool> Example for HudExample<EXPOSURE, LINEAR, HUD_THERE> {
    const TITLE: &'static str = "a HUD after tone mapping";
    const PASSES: Passes = Passes::ALL;
    const TARGET_FORMAT: wgpu::TextureFormat =
        if LINEAR { wgpu::TextureFormat::Rgba8Unorm } else { wgpu::TextureFormat::Rgba8UnormSrgb };

    fn stack() -> RenderStack {
        let hud = |depth| LayerPass { layer: Some("hud".into()), depth, ..Default::default() };
        let passes = vec![
            StackPass::Color(LayerPass::default()),
            StackPass::Transparent(LayerPass::default()),
            StackPass::Post {},
            StackPass::Color(hud(Below::Clear)),
            StackPass::Transparent(hud(Below::Keep)),
        ];
        RenderStack::new(["scene", "hud"].map(String::from).into(), passes).expect("a stack that can be drawn")
    }

    fn init(setup: &mut Setup<'_>) -> Self {
        let sky = setup.graph_material("hdr ramp", "hdr_ramp", |m| m);
        let white = setup.texture("white", 1, 1, vec![255; 4]);
        let plain = setup.graph_material("plain", "sprite", move |m| m.with_blend(BlendMode::Alpha).with_texture_named("image", white.clone()));
        let cube = setup.mesh("cube", MeshData::cube(1.0));
        let lit = setup.graph_material("lit", "lights", |m| m);
        let atlas = okami_content::font::build_atlas(FONT, &Default::default()).unwrap();
        let font = setup.font("Noto Sans", atlas);
        let letters = setup.graph_material("text", "text_glow", |m| m);

        setup.sim.set_sky(sky);
        let sim = &mut setup.sim;
        Self::look(sim, if EXPOSURE == SWINGING { 0.0 } else { EXPOSURE as f32 });
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::ONE, 1.0));
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(0.6) * Quat::from_rotation_x(-0.7)));
        // Close up: the HUD is over it, not in it.
        let block = sim.spawn();
        sim.set(block, Transform::from_translation(Vec3::new(-0.6, -0.4, -1.8)).with_rotation(Quat::from_rotation_y(0.5)));
        sim.set(block, MeshDraw::new(cube.clone(), lit.clone()).with_color(Vec4::new(0.3, 0.5, 0.9, 1.0)));
        if !HUD_THERE {
            return Self;
        }

        let camera = sim.spawn();
        sim.set(camera, Camera { projection: Projection::Orthographic, height: 9.0, ..Camera::default() });
        sim.set(camera, Transform::from_translation(HUD + Vec3::Z * 10.0));
        sim.set(camera, LayerCamera { layer: "hud".into(), place: LayerPlace::Entity });
        let mut put = |at: Vec3| {
            let entity = sim.spawn();
            sim.set(entity, Layer::new("hud"));
            sim.set(entity, Transform::from_translation(HUD + at));
            entity
        };
        let [panel, bar, text, icon] = [
            Vec3::new(-3.4, -3.2, 0.0),
            Vec3::new(-2.8, -3.6, 1.0),
            Vec3::new(-5.4, -3.0, 1.0),
            Vec3::new(-6.6, -3.2, 2.0),
        ]
        .map(&mut put);
        let sprite = |size, color| SpriteDraw::new(plain.clone()).with_size(size).with_color(color);
        sim.set(panel, sprite(Vec2::new(8.2, 1.9), Vec4::new(0.02, 0.03, 0.05, 0.75)));
        sim.set(bar, sprite(Vec2::new(5.2, 0.5), BAR));
        sim.set(text, TextDraw::new(font, letters).with_size(0.8).with_align(TextAlign::Left));
        sim.set(text, TextString::new("Health 72"));
        sim.set(icon, Transform { rotation: Quat::from_rotation_y(0.6) * Quat::from_rotation_x(0.5), ..Transform::from_translation(HUD + Vec3::new(-6.6, -3.2, 2.0)) });
        sim.set(icon, MeshDraw::new(cube, lit).with_color(Vec4::new(0.9, 0.7, 0.2, 1.0)));
        Self
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        if EXPOSURE == SWINGING {
            Self::look(sim, (time.sin() * 4.0) as f32);
        }
    }

    /// On top of everything, the HUD too: the gizmo's place.
    fn debug(&mut self, _time: f64, draw: &mut SceneDraw) {
        draw.on_top.line_width(Vec3::new(-1.6, -0.75, -1.5), Vec3::new(1.6, -0.2, -1.5), 3.0, Vec4::new(0.0, 1.0, 0.0, 1.0));
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/hud.<name>.png` (see `common::assert_golden_image`).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{Headless, assert_golden_image};

    #[test]
    fn matches_golden_images() {
        assert_golden_image("hud.dark", &Headless::<HudExample<-3>>::new().image());
        assert_golden_image("hud.bright", &Headless::<HudExample<3>>::new().image());
    }

    /// What's opaque in the HUD (and the line over it) is the same to the
    /// bit, the bar just the colour asked for; the scene isn't.
    #[test]
    fn exposure_doesnt_touch_the_hud() {
        let (dark, bright) = (Headless::<HudExample<-3>>::new().image(), Headless::<HudExample<3>>::new().image());
        let pixel = |x: f32, y: f32| ((320.0 + x * 40.0) as u32, (180.0 - y * 40.0) as u32);
        let srgb = |c: f32| ((1.055 * c.powf(1.0 / 2.4) - 0.055) * 255.0).round() as u8;
        let (x, y) = pixel(-2.8, -3.6);
        let bar = dark.get_pixel(x, y).0;
        for (got, want) in bar.iter().zip([srgb(BAR.x), srgb(BAR.y), srgb(BAR.z)]) {
            assert!(got.abs_diff(want) <= 1, "the bar is {bar:?}");
        }
        assert_eq!(bar, bright.get_pixel(x, y).0);
        let (x, y) = pixel(-6.6, -3.2);
        assert_eq!(dark.get_pixel(x, y), bright.get_pixel(x, y), "the icon");
        // (Its soft edges blend with the scene behind.)
        let line = [0, 255, 0, 255];
        let green = dark.pixels().zip(bright.pixels()).filter(|(d, b)| d.0 == line && b.0 == line).count();
        assert!(green > 1000, "the line on top: {green}");
        let (x, y) = pixel(-3.0, 1.0);
        assert_ne!(dark.get_pixel(x, y), bright.get_pixel(x, y), "the scene");
    }

    /// A target that isn't sRGB (some windows, the browser's): the same picture.
    #[test]
    fn a_plain_target_shows_the_same() {
        assert_golden_image("hud.dark", &Headless::<HudExample<-3, true>>::new().image());
    }

    /// Nothing in the layer: tone mapped straight into the target, as in a
    /// project without such passes.
    #[test]
    fn nothing_after_post_goes_straight_to_the_target() {
        assert_golden_image("hud.none", &Headless::<HudExample<0, false, false>>::new().image());
    }

    /// Picking follows the stack past `post`.
    #[test]
    fn the_hud_is_picked_over_the_scene() {
        let mut headless = Headless::<HudExample<0>>::new();
        let icon = headless.pick(320 - 264, 180 + 128, 0).entity;
        let block = headless.pick(200, 220, 0).entity;
        assert!(icon.is_some() && block.is_some() && icon != block, "{icon:?} {block:?}");
    }
}
