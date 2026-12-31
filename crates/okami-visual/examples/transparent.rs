//! Transparent things of every kind, drawn back to front together
//! (`TransparentSort`, docs/design/render-stack.md §4), whichever block
//! prepared them:
//!
//! * left: **smoke** (particles) between two panes of glass (meshes);
//! * middle left: a solid **tube** (a skinned mesh) behind a pane: seen
//!   through it, not over it;
//! * middle right: glass, a **glow** (a sprite), glass, **text**, glass, each
//!   nearer than the last;
//! * right: a large **floor** of glass whose middle is nearer than the glow
//!   over its far end: a `SortOffset` has it drawn first all the same.
//!
//! Two cameras look at it, one from behind (only drawn by the test): what's
//! farthest for one is nearest for the other, in the same frame.
//!
//! Run with:   cargo run -p okami-visual --example transparent

mod common;

use common::{Example, Setup, Sim, soft_dot_pixels};
use okami_visual::{
    Below, BlendMode, Camera, LayerPass, ParticleEmitter, RenderStack, SortOffset, StackPass, TextString, Transform, View,
    glam::{Vec2, Vec3, Vec4},
    okami_asset::{Skeleton, mesh::MeshData},
    skinned_mesh::{SkinnedDraw, SkinnedMeshData},
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    text::{TextAlign, TextDraw},
};

fn main() {
    common::run::<TransparentExample>();
}

const FONT: &[u8] = include_bytes!("fonts/NotoSans-Regular.ttf");

/// The target of the camera behind.
const BEHIND: &str = "behind";

const RED: Vec4 = Vec4::new(1.0, 0.25, 0.2, 0.45);
const GREEN: Vec4 = Vec4::new(0.3, 1.0, 0.35, 0.45);
const BLUE: Vec4 = Vec4::new(0.25, 0.45, 1.0, 0.45);

/// `CLEAR`: the transparent pass clears the depth below it, so what's blended
/// shows through what's solid.
struct TransparentExample<const CLEAR: bool = false>;

impl<const CLEAR: bool> Example for TransparentExample<CLEAR> {
    const TITLE: &'static str = "transparent";
    const GOLDEN_TIME: f64 = 2.0;
    const GOLDEN_DRAWS_ALL: bool = true;

    fn stack() -> RenderStack {
        let depth = if CLEAR { Below::Clear } else { Below::Keep };
        let passes = vec![StackPass::Color(LayerPass::default()), StackPass::Transparent(LayerPass { depth, ..Default::default() })];
        RenderStack::new(vec!["scene".into()], passes).expect("a stack that can be drawn")
    }

    fn init(setup: &mut Setup<'_>) -> Self {
        let (w, h, dot) = soft_dot_pixels(64);
        let dot = setup.texture("soft dot", w, h, dot);
        let cube = setup.mesh("cube", MeshData::cube(1.0));
        let tube = setup.mesh("tube", SkinnedMeshData::tube(0.25, 1.8, 16, 32, 4));
        let skeleton = setup.skeleton("chain", Skeleton::chain(4, 1.8));
        let atlas = okami_content::font::build_atlas(FONT, &Default::default()).unwrap();
        let font = setup.font("Noto Sans", atlas);
        let smoke = setup.particles("smoke");
        let glass = setup.graph_material("glass", "glass", |m| m);
        let solid = setup.graph_material("tube", "skinned_lit", |m| m);
        let letters = setup.graph_material("text", "text_glow", |m| m);
        let glow = setup.graph_material("glow", "sprite", move |m| {
            m.with_blend(BlendMode::Alpha).with_texture_named("image", dot.clone())
        });

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.03, 0.03, 0.05, 1.0);
        let target = Vec3::new(0.0, 0.9, 0.0);
        for (z, view) in [(6.5, View::default()), (-6.5, View { target: BEHIND.into(), ..View::default() })] {
            let camera = sim.spawn();
            sim.set(camera, Camera { fov_y: 0.6, ..Camera::default() });
            sim.set(camera, Transform::looking_at(Vec3::new(0.0, 1.5, z), target));
            sim.set(camera, view);
        }

        let place = |sim: &mut Sim<'_>, at: Vec3, scale: Vec3| {
            let entity = sim.spawn();
            sim.set(entity, Transform::from_translation(at).with_scale(scale));
            entity
        };
        // Panes don't cover each other wholly, so each shows alone too.
        let pane = |sim: &mut Sim<'_>, at: Vec3, color: Vec4| {
            let entity = place(sim, at, Vec3::new(0.9, 1.3, 0.04));
            sim.set(entity, MeshDraw::new(cube.clone(), glass.clone()).with_color(color));
        };
        pane(sim, Vec3::new(-2.6, 0.9, -0.8), BLUE);
        pane(sim, Vec3::new(-2.3, 0.7, 0.8), RED);
        let emitter = place(sim, Vec3::new(-2.45, 0.1, 0.0), Vec3::ONE);
        sim.set(emitter, ParticleEmitter::new(smoke));

        pane(sim, Vec3::new(-0.8, 0.8, 0.6), GREEN);
        let tube_at = place(sim, Vec3::new(-0.95, 0.0, -0.2), Vec3::ONE);
        sim.set(tube_at, SkinnedDraw::new(tube, skeleton, solid).with_color(Vec4::new(1.0, 0.8, 0.4, 1.0)));

        pane(sim, Vec3::new(0.6, 1.1, -0.9), BLUE);
        let between = place(sim, Vec3::new(0.75, 1.0, -0.5), Vec3::ONE);
        sim.set(between, SpriteDraw::new(glow.clone()).with_size(Vec2::splat(1.4)).with_color(Vec4::new(1.0, 0.9, 0.3, 1.0)));
        pane(sim, Vec3::new(0.85, 0.9, 0.0), GREEN);
        let text = place(sim, Vec3::new(0.85, 0.7, 0.4), Vec3::ONE);
        sim.set(text, TextDraw::new(font, letters).with_size(0.5).with_align(TextAlign::Center));
        sim.set(text, TextString::new("glass"));
        pane(sim, Vec3::new(1.1, 0.7, 0.8), RED);

        let floor = place(sim, Vec3::new(2.5, 0.0, 0.0), Vec3::new(1.2, 0.04, 4.0));
        sim.set(floor, MeshDraw::new(cube, glass).with_color(BLUE));
        sim.set(floor, SortOffset { towards_camera: -4.0 });
        let above = place(sim, Vec3::new(2.5, 0.25, -1.2), Vec3::ONE);
        sim.set(above, SpriteDraw::new(glow).with_size(Vec2::splat(1.2)).with_color(Vec4::new(1.0, 0.5, 0.2, 1.0)));
        Self
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/transparent.png` (see `common::assert_golden`), and what
/// the camera behind sees with `transparent.behind.png`, drawn in the same
/// frames.
#[cfg(test)]
mod tests {
    use crate::{BEHIND, TransparentExample, common::{Headless, assert_golden_image}};

    #[test]
    fn matches_golden_images() {
        let headless = Headless::<TransparentExample>::with_target(BEHIND);
        assert_golden_image("transparent", &headless.image());
        assert_golden_image("transparent.behind", &headless.named_image());
    }

    /// The stack is the project's: with the transparent pass clearing depth,
    /// the pane behind the tube is drawn over it.
    #[test]
    fn a_pass_clears_the_depth_below_it() {
        let headless = Headless::<TransparentExample<true>>::with_target(BEHIND);
        assert_golden_image("transparent.clear_depth", &headless.named_image());
    }
}
