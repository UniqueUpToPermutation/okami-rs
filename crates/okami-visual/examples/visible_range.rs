//! Visible ranges (docs/design/lod.md §6): a wood whose trees are meshes near
//! by (a trunk and two cones) and one flat card each from 28 metres on. Each is a
//! `VisibleRange` beside the other, under the tree they're both of, and between 26.6
//! and 29.4 metres one fades into the other, sharing out its pixels.
//!
//! Run with:   cargo run -p okami-visual --example visible_range

mod common;

use std::f32::consts::TAU;

use common::{Example, Setup, Sim, tree_pixels};
use okami_asset::{Material, Mesh, Resource};
use okami_ecs::{Entity, Parent};
use okami_visual::{
    Ambient, Camera, Light, Passes, ShadowSettings, Transform, VisibleRange,
    glam::{Quat, Vec2, Vec3, Vec4},
    sprite::{Billboard, SpriteDraw},
    static_mesh::{MeshData, MeshDraw, Vertex},
};

/// Trees on each side, and how far apart.
const SIDE: usize = 24;
const SPACING: f32 = 3.5;
/// Where a tree becomes a card.
const SWAP: f32 = 28.0;
/// The cards, to see which they are.
const RED: Vec4 = Vec4::new(40.0, 0.1, 0.3, 1.0);

fn main() {
    common::run::<VisibleRangeExample>();
}

/// `TINTED`: the cards red, to see which they are.
// (Its tests read the trees.)
#[cfg_attr(not(test), allow(dead_code))]
struct VisibleRangeExample<const TINTED: bool = false> {
    trees: Vec<Tree>,
}

#[cfg_attr(not(test), allow(dead_code))]
struct Tree {
    near: Vec<Entity>,
    card: Entity,
}

impl<const TINTED: bool> Example for VisibleRangeExample<TINTED> {
    const TITLE: &'static str = "visible ranges";
    const PASSES: Passes = Passes { meshes: true, sprites: true, ..Passes::NONE };
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 60.0, cascades: 3, map_size: 2048, ..ShadowSettings::DEFAULT };

    fn init(setup: &mut Setup<'_>) -> Self {
        let kit = Kit::new(setup, if TINTED { RED } else { Vec4::ONE });
        let sim = &mut setup.sim;
        let corner = SIDE as f32 * SPACING / 2.0;
        sim.set_camera(Camera::default(), Vec3::new(0.0, 7.0, corner + 4.0), Vec3::new(0.0, 0.0, corner - 18.0));
        let trees = (0..SIDE * SIDE)
            .map(|i| {
                // Off the grid a little, by golden ratios.
                let off = |by: f32| (i as f32 * by).fract() * 1.8 - 0.9;
                let at = Vec3::new((i % SIDE) as f32 * SPACING - corner + off(0.618), 0.0, (i / SIDE) as f32 * SPACING - corner + off(0.755));
                kit.tree(sim, at, SWAP)
            })
            .collect();
        Self { trees }
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// What trees are made of, and the light and ground they stand in.
struct Kit {
    card: Resource<Material>,
    plain: Resource<Material>,
    trunk: Resource<Mesh>,
    cones: [Resource<Mesh>; 2],
    /// The cards'.
    tint: Vec4,
}

impl Kit {
    fn new(setup: &mut Setup<'_>, tint: Vec4) -> Self {
        let (w, h, picture) = tree_pixels(128, 256);
        let picture = setup.texture("tree", w, h, picture);
        let card = setup.graph_material("card", "sprite", move |m| m.with_texture_named("image", picture.clone()).with_param("cutoff", 0.5f32));
        let plain = setup.graph_material("plain", "lights", |m| m.with_param("bumps", 0.0f32));
        let floor = setup.mesh("floor", MeshData::quad(200.0));
        let trunk = setup.mesh("trunk", MeshData::cube(1.0));
        // As `tree_pixels` draws them: a tree 4 high.
        let cones = [setup.mesh("skirt", cone(0.92, 2.2)), setup.mesh("crown", cone(0.72, 2.08))];

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.55, 0.68, 0.8, 1.0);
        let ground = sim.spawn();
        sim.set(ground, MeshDraw::new(floor, plain.clone()).with_color(Vec4::new(0.3, 0.38, 0.2, 1.0)));
        sim.set(ground, Transform::from_rotation(Quat::from_rotation_x(-TAU / 4.0)));
        let sun = sim.spawn();
        sim.set(sun, Light::directional(Vec3::new(1.0, 0.94, 0.85), 2.0).with_shadows());
        sim.set(sun, Transform::from_rotation(Quat::from_rotation_y(0.9) * Quat::from_rotation_x(-0.8)));
        let sky = sim.spawn();
        sim.set(sky, Ambient::new(Vec3::new(0.6, 0.75, 1.0), 0.5).with_occlusion(0.0));
        Self { card, plain, trunk, cones, tint }
    }

    /// A tree at `at`: meshes up to `swap` metres away, then a card.
    fn tree(&self, sim: &mut Sim<'_>, at: Vec3, swap: f32) -> Tree {
        let tree = sim.spawn();
        sim.set(tree, Transform::from_translation(at));
        let near = sim.spawn();
        sim.set(near, Parent::new(tree));
        sim.set(near, VisibleRange::new(0.0, swap));
        let mut part = |mesh, color, place| {
            let entity = sim.spawn();
            sim.set(entity, Parent::new(near));
            sim.set(entity, MeshDraw::new(mesh, self.plain.clone()).with_color(color));
            sim.set(entity, place);
            entity
        };
        let green = Vec4::new(0.01, 0.17, 0.03, 1.0);
        let parts = vec![
            part(self.trunk.clone(), Vec4::new(0.2, 0.11, 0.06, 1.0), Transform::from_translation(Vec3::Y * 0.5).with_scale(Vec3::new(0.28, 1.0, 0.28))),
            part(self.cones[0].clone(), green, Transform::from_translation(Vec3::Y * 0.6)),
            part(self.cones[1].clone(), green, Transform::from_translation(Vec3::Y * 1.8)),
        ];
        let far = sim.spawn();
        sim.set(far, Parent::new(tree));
        sim.set(far, VisibleRange::new(swap, 0.0));
        let draw = SpriteDraw::new(self.card.clone()).with_size(Vec2::new(2.0, 4.0)).with_anchor(Vec2::new(0.5, 0.0));
        sim.set(far, draw.with_billboard(Billboard::Upright).with_color(self.tint));
        sim.set(far, Transform::IDENTITY);
        Tree { near: parts, card: far }
    }
}

/// A cone standing on y = 0, without its underside.
fn cone(radius: f32, height: f32) -> MeshData {
    const AROUND: u32 = 24;
    let mut mesh = MeshData::default();
    for i in 0..=AROUND {
        let (sin, cos) = (i as f32 / AROUND as f32 * TAU).sin_cos();
        let normal = Vec3::new(cos * height, radius, sin * height).normalize();
        for (at, v) in [(Vec3::new(cos * radius, 0.0, sin * radius), 1.0), (Vec3::Y * height, 0.0)] {
            mesh.vertices.push(Vertex::new(at, normal, Vec2::new(i as f32 / AROUND as f32, v)));
        }
    }
    for i in 0..AROUND {
        mesh.indices.extend([2 * i, 2 * i + 1, 2 * i + 2]);
    }
    mesh.compute_tangents();
    mesh
}

/// Close by, seven trees from before the swap to after it, left to right, each a
/// sixth of the way further: the same distance away, but each
/// swapping a little nearer than the one before.
#[cfg(test)]
struct Fading<const TINTED: bool>;

#[cfg(test)]
impl<const TINTED: bool> Example for Fading<TINTED> {
    const TITLE: &'static str = "fading";
    const PASSES: Passes = VisibleRangeExample::<TINTED>::PASSES;
    const SHADOWS: ShadowSettings = ShadowSettings { distance: 30.0, cascades: 1, map_size: 2048, ..ShadowSettings::DEFAULT };

    fn init(setup: &mut Setup<'_>) -> Self {
        let kit = Kit::new(setup, if TINTED { RED } else { Vec4::ONE });
        let eye = Vec3::new(0.0, 3.2, 11.0);
        setup.sim.set_camera(Camera::default(), eye, Vec3::new(0.0, 1.4, 0.0));
        for i in 0..7 {
            let at = Vec3::new((i as f32 - 3.0) * 2.4, 0.0, 0.0);
            let fade = VisibleRange::default().fade;
            // (How far through a lens of 60° it'd be.)
            let away = eye.distance(at) * (Camera::default().fov_y / 2.0).tan() * 3f32.sqrt();
            kit.tree(&mut setup.sim, at, away / (1.0 + (i as f32 / 6.0 - 0.5) * fade));
        }
        Self
    }

    fn simulate(&mut self, _time: f64, _sim: &mut Sim<'_>) {}
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/visible_range.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    use crate::{Fading, VisibleRangeExample, common::{Headless, assert_golden_image}};

    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<VisibleRangeExample>();
    }

    /// The cards red: where the swap is.
    #[test]
    fn the_swap_matches_golden_image() {
        assert_golden_image("visible_range.tinted", &Headless::<VisibleRangeExample<true>>::new().image());
    }

    /// A tree on its way to being a card, step by step, its shadow going with it.
    #[test]
    fn fading_matches_golden_image() {
        assert_golden_image("visible_range.fading", &Headless::<Fading<false>>::new().image());
        assert_golden_image("visible_range.fading.tinted", &Headless::<Fading<true>>::new().image());
    }

    /// Every tree is mostly one or the other, never both or neither, and the same in
    /// its shadow as in the picture; a few are both, in part.
    #[test]
    fn a_tree_is_mostly_one_thing() {
        let headless = Headless::<VisibleRangeExample>::new();
        let visible = headless.visible();
        let (mut meshes, mut cards, mut fading) = (0, 0, 0);
        for tree in &headless.example().trees {
            let near = tree.near.iter().fold(0, |mask, &e| mask | visible.mask(e));
            let card = visible.mask(tree.card);
            assert!(near == 0 || card == 0, "both: {near:b}, {card:b}");
            meshes += usize::from(near & 1 != 0);
            cards += usize::from(card & 1 != 0);
            fading += usize::from(visible.any(tree.near[0]) & visible.any(tree.card) & 1 != 0);
        }
        assert!((3..60).contains(&fading), "{fading} trees are fading");
        assert!(meshes > 20 && cards > 100, "{meshes} trees of meshes, {cards} cards seen");
        let any_of_a_card = headless.example().trees.iter().filter(|t| visible.any(t.card) & 1 != 0).count();
        assert_eq!(headless.sprite_instances() as usize, any_of_a_card);
    }
}
