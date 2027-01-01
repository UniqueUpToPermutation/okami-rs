//! Post-processing (docs/design/render-stack.md §5): **effects** over the
//! picture, from a `PostProcess` on an entity under the camera.
//!
//! * Fog, before tone mapping: it reads how far away each pixel is.
//! * A vignette, after it: over the screen's colours.
//!
//! A gun (`GUN`, in the tests' pictures and the window) is in a layer of its own that
//! clears the depth: the fog reads the street's distance behind it all the
//! same, and the gun's own on the gun.
//!
//! What comes after `post` (the white square of a HUD) and debug drawing on
//! top (the green line) are left alone. In the window the fog comes and goes:
//! `InstanceValues` beside the `PostProcess`, as a game would.
//!
//! Run with:   cargo run -p okami-visual --example post

mod common;

use common::{Example, Setup, Sim};
use okami_ecs::{Entity, Parent};
use okami_visual::{
    Antialiasing, AntialiasingSettings, Below, BlendMode, Camera, InstanceValues, Layer, LayerCamera, LayerPass, LayerPlace, Light, Param, PostEffect, PostProcess, Projection,
    RenderStack, SceneDraw, StackPass, Tonemap, Transform,
    glam::{Quat, Vec2, Vec3, Vec4},
    okami_asset::mesh::MeshData,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
};

fn main() {
    common::run::<PostExample<{ FOG | VIGNETTE | GUN | COMES_AND_GOES }>>();
}

const FOG: u8 = 1;
const VIGNETTE: u8 = 2;
const COMES_AND_GOES: u8 = 4;
/// An effect that isn't one: a mesh's material.
const WRONG: u8 = 8;
/// A gun under the camera, drawn over the pillar it passes.
const GUN: u8 = 16;
/// The gun as wide as the scene's lens would show it.
const AS_WIDE: u8 = 32;
/// The gun in the scene's own layer.
const IN_SCENE: u8 = 64;
/// Drawn with MSAA.
const MSAA: u8 = 128;

/// With the effects in the bits of `WITH`.
struct PostExample<const WITH: u8> {
    post: Entity,
}

impl<const WITH: u8> Example for PostExample<WITH> {
    const TITLE: &'static str = "post-processing";
    const ANTIALIASING: AntialiasingSettings =
        AntialiasingSettings::new(if WITH & MSAA != 0 { Antialiasing::Msaa } else { Antialiasing::None });

    fn stack() -> RenderStack {
        let over = |layer: &str| LayerPass { layer: Some(layer.into()), depth: Below::Clear, ..Default::default() };
        let passes = vec![
            StackPass::Color(LayerPass::default()),
            StackPass::Transparent(LayerPass::default()),
            StackPass::Color(over("weapon")),
            StackPass::Post {},
            StackPass::Transparent(over("hud")),
        ];
        RenderStack::new(["scene", "weapon", "hud"].map(String::from).into(), passes).expect("a stack that can be drawn")
    }

    fn init(setup: &mut Setup<'_>) -> Self {
        let cube = setup.mesh("cube", MeshData::cube(1.0));
        let lit = setup.graph_material("lit", "lights", |m| m);
        let white = setup.texture("white", 1, 1, vec![255; 4]);
        let plain = setup.graph_material("plain", "sprite", move |m| m.with_blend(BlendMode::Alpha).with_texture_named("image", white.clone()));
        let fog = setup.graph_material("fog", "fog", |m| m);
        let vignette = setup.graph_material("vignette", "vignette", |m| m);

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.2, 0.4, 0.8, 1.0);
        let camera = sim.spawn();
        sim.set(camera, Camera { tonemap: Tonemap::Aces, far: 80.0, ..Camera::default() });
        sim.set(camera, Transform::looking_at(Vec3::new(0.0, 2.0, 6.0), Vec3::new(0.0, 1.0, 0.0)));
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.95, 0.85), 1.4));
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.8)));
        let mut slab = |at: Vec3, size: Vec3, color: Vec3| {
            let entity = sim.spawn();
            sim.set(entity, Transform::from_translation(at).with_scale(size));
            sim.set(entity, MeshDraw::new(cube.clone(), lit.clone()).with_color(color.extend(1.0)));
        };
        slab(Vec3::new(0.0, -0.1, -20.0), Vec3::new(12.0, 0.2, 60.0), Vec3::new(0.45, 0.45, 0.5));
        for k in 0..8 {
            for side in [-1.0, 1.0] {
                slab(Vec3::new(side * 2.5, 1.5, 1.0 - 4.0 * k as f32), Vec3::new(0.6, 3.0, 0.6), Vec3::new(0.8, 0.35, 0.2));
            }
        }

        if WITH & GUN != 0 {
            let gun = sim.spawn();
            sim.set(gun, Parent::new(camera));
            if WITH & IN_SCENE == 0 {
                sim.set(gun, Layer::new("weapon"));
            }
            sim.set(gun, Transform::from_translation(Vec3::new(0.62, -0.35, -3.2)).with_scale(Vec3::new(0.16, 0.16, 5.0)));
            sim.set(gun, MeshDraw::new(cube.clone(), lit.clone()).with_color(Vec4::new(0.5, 0.6, 0.9, 1.0)));
            let lens = sim.spawn();
            let fov_y = if WITH & AS_WIDE != 0 { Camera::default().fov_y } else { 0.7 };
            sim.set(lens, Camera { fov_y, near: 0.01, far: 20.0, ..Camera::default() });
            sim.set(lens, LayerCamera { layer: "weapon".into(), place: LayerPlace::View });
        }

        // The effects: an entity under the camera.
        let post = sim.spawn();
        sim.set(post, Parent::new(camera));
        let mut effects = Vec::new();
        if WITH & WRONG != 0 {
            effects.push(PostEffect::new(lit));
        }
        if WITH & VIGNETTE != 0 {
            // (Listed first: it's after tone mapping all the same.)
            effects.push(PostEffect::after_tonemap(vignette).with_values(InstanceValues::new().with(Param::<f32>::new("strength"), 0.9)));
        }
        if WITH & FOG != 0 {
            effects.push(PostEffect::new(fog));
        }
        sim.set(post, PostProcess { effects });

        let hud = sim.spawn();
        sim.set(hud, Camera { projection: Projection::Orthographic, height: 9.0, ..Camera::default() });
        let far_off = Vec3::new(0.0, -100.0, 0.0);
        sim.set(hud, Transform::from_translation(far_off + Vec3::Z * 10.0));
        sim.set(hud, LayerCamera { layer: "hud".into(), place: LayerPlace::Entity });
        let square = sim.spawn();
        sim.set(square, Layer::new("hud"));
        sim.set(square, Transform::from_translation(far_off + Vec3::new(-7.2, -3.7, 0.0)));
        sim.set(square, SpriteDraw::new(plain).with_size(Vec2::ONE));
        Self { post }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        if WITH & COMES_AND_GOES != 0 {
            let density = 0.08 * (1.0 - time.cos() as f32);
            sim.set(self.post, InstanceValues::new().with(Param::<f32>::new("density"), density));
        }
    }

    fn debug(&mut self, _time: f64, draw: &mut SceneDraw) {
        draw.on_top.line_width(Vec3::new(4.0, 0.0, -2.0), Vec3::new(4.0, 4.0, -2.0), 3.0, Vec4::new(0.0, 1.0, 0.0, 1.0));
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/post.<name>.png` (see `common::assert_golden_image`).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{Headless, assert_golden_image};
    use image::RgbaImage;

    fn drawn<const WITH: u8>() -> RgbaImage {
        Headless::<PostExample<WITH>>::new().image()
    }

    #[test]
    fn matches_golden_images() {
        assert_golden_image("post.none", &drawn::<0>());
        assert_golden_image("post", &drawn::<{ FOG | VIGNETTE }>());
    }

    /// The HUD and the line over everything are the same to the bit; the
    /// far end of the scene is fogged, its corners dark.
    #[test]
    fn effects_leave_whats_after_them_alone() {
        let (plain, both) = (drawn::<0>(), drawn::<{ FOG | VIGNETTE }>());
        let hud = (320 - 288, 180 + 148);
        assert_eq!(plain.get_pixel(hud.0, hud.1).0, [255; 4]);
        assert_eq!(both.get_pixel(hud.0, hud.1).0, [255; 4]);
        let line = [0, 255, 0, 255];
        let green = plain.pixels().zip(both.pixels()).filter(|(a, b)| a.0 == line && b.0 == line).count();
        assert!(green > 300, "the line on top: {green}");
        let light = |image: &RgbaImage, x, y| image.get_pixel(x, y).0[..3].iter().map(|&c| i32::from(c)).sum::<i32>();
        assert!(light(&both, 2, 2) < light(&plain, 2, 2) / 2, "a corner");
    }

    /// A gun over the scene, its layer clearing the depth: round it the fog is
    /// what it is without a gun, to the bit.
    #[test]
    fn the_fog_knows_how_far_it_is_behind_the_gun() {
        let (plain, plain_gun) = (drawn::<0>(), drawn::<GUN>());
        let (fog, fog_gun) = (drawn::<FOG>(), drawn::<{ FOG | GUN }>());
        assert_golden_image("post.gun", &fog_gun);
        let mut round = 0;
        for (x, y, gun) in plain_gun.enumerate_pixels() {
            if gun == plain.get_pixel(x, y) {
                assert_eq!(fog.get_pixel(x, y), fog_gun.get_pixel(x, y), "behind the gun, at {x}, {y}");
                round += 1;
            }
        }
        assert!((200_000..229_000).contains(&round), "{round} pixels round the gun");
    }

    /// The gun itself is fogged as anything that far away is: seen through a
    /// lens of its layer's that only cuts off elsewhere (`near`, `far`), as
    /// the same gun in the scene's layer.
    #[test]
    fn the_gun_is_fogged_by_its_own_distance() {
        let (layer, scene) = (drawn::<{ FOG | GUN | AS_WIDE }>(), drawn::<{ FOG | GUN | IN_SCENE }>());
        let off = |a: &image::Rgba<u8>, b: &image::Rgba<u8>| a.0.iter().zip(b.0).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
        let most = layer.pixels().zip(scene.pixels()).map(|(a, b)| off(a, b)).max();
        assert!(most <= Some(2), "{most:?}");
        let without = drawn::<FOG>();
        assert!(layer.pixels().zip(without.pixels()).filter(|(a, b)| a != b).count() > 5_000, "the gun is there");
    }

    /// With MSAA the effects read the depth of what's seen all the same, the
    /// gun's and the scene's: the picture differs along edges only. The HUD
    /// and the line over everything, drawn after, are the same to the bit.
    #[test]
    fn effects_read_the_depth_with_msaa() {
        let (one, many) = (drawn::<{ FOG | GUN }>(), drawn::<{ FOG | GUN | MSAA }>());
        let off = |a: &image::Rgba<u8>, b: &image::Rgba<u8>| a.0.iter().zip(b.0).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
        let mut changed = 0;
        for (x, y, was) in one.enumerate_pixels() {
            if off(was, many.get_pixel(x, y)) <= 3 {
                continue;
            }
            changed += 1;
            let round = (y.saturating_sub(2)..(y + 3).min(one.height())).flat_map(|y| (x.saturating_sub(2)..(x + 3).min(one.width())).map(move |x| (x, y)));
            assert!(round.map(|(x, y)| off(was, one.get_pixel(x, y))).max() > Some(3), "{x}, {y} is beside no edge");
        }
        assert!((500..15_000).contains(&changed), "{changed} pixels changed");
        for bits in [[255; 4], [0, 255, 0, 255]] {
            let same = one.pixels().zip(many.pixels()).filter(|(a, _)| a.0 == bits).all(|(a, b)| a == b);
            assert!(same, "what's after `post` is drawn as without");
        }
    }

    /// The vignette alone, then the fog alone: each changes the picture;
    /// one that can't be (a mesh's material) changes nothing.
    #[test]
    fn each_does_its_part() {
        let (plain, fog, vignette) = (drawn::<0>(), drawn::<FOG>(), drawn::<VIGNETTE>());
        let middle = |image: &RgbaImage| *image.get_pixel(320, 100);
        assert_eq!(middle(&plain), middle(&vignette), "the middle isn't darkened");
        assert_ne!(middle(&plain), middle(&fog));
        assert_eq!(plain, drawn::<WRONG>());
    }
}
