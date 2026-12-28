//! Skinned meshes on their own (`SkinnedPrep`, drawn by `ColorPass`): three tubes on the
//! same chain skeleton. The left one is in its rest pose (undeformed:
//! skinning with the rest pose is the identity); the others bend, one
//! joint at a time, in two different poses.
//!
//! Run with:   cargo run -p okami-visual --example skinned_pass
//!
//! `examples/materials/skinned_lit.material.toml` reloads when saved.

mod common;

use common::{Example, Setup, Sim, hue};
use okami_ecs::Entity;
use okami_visual::{
    Camera, Passes, Pose, Transform,
    okami_asset::Skeleton,
    glam::{Quat, Vec3, Vec4},
    skinned_mesh::{SkinnedDraw, SkinnedMeshData},
};

fn main() {
    common::run::<SkinnedPassExample>();
}

const JOINTS: usize = 8;
const LENGTH: f32 = 2.8;

struct SkinnedPassExample {
    rest_pose: Vec<Transform>,
    /// The two that bend.
    bending: [Entity; 2],
}

impl Example for SkinnedPassExample {
    const TITLE: &'static str = "skinned pass";
    const PASSES: Passes = Passes { skinned: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let chain = Skeleton::chain(JOINTS, LENGTH);
        let rest_pose = chain.rest_pose.clone();
        let mesh = setup.mesh("tube", SkinnedMeshData::tube(0.2, LENGTH, 16, 32, JOINTS));
        let skeleton = setup.skeleton("chain", chain);
        let material = setup.graph_material("tube", "skinned_lit", |m| m);

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.03, 0.03, 0.05, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 1.6, 6.5), Vec3::new(0.0, 1.3, 0.0));
        let mut tubes = (0..3).map(|i| {
            let entity = sim.spawn();
            let color = hue(i as f32 / 3.0) * 0.7 + Vec4::splat(0.3);
            sim.set(entity, SkinnedDraw::new(mesh.clone(), skeleton.clone(), material.clone()).with_color(color));
            sim.set(entity, Transform::from_translation(Vec3::new(-2.2 + [0.0, 1.5, 4.4][i], 0.0, 0.0)));
            sim.set(entity, Pose::new(Vec::with_capacity(JOINTS)));
            entity
        });
        let _rest = tubes.next(); // no pose: the rest pose
        let bending = [tubes.next().unwrap(), tubes.next().unwrap()];
        Self { rest_pose, bending }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let t = time as f32;
        for (k, &tube) in self.bending.iter().enumerate() {
            let pose = sim.get_mut::<Pose>(tube).joints_mut();
            pose.clear();
            for (j, rest) in self.rest_pose.iter().enumerate() {
                let j = j as f32;
                // The middle tube curls to the right; the right one sways
                // forwards and back, tapering.
                let (rotation, scale) = if k == 0 {
                    (Quat::from_rotation_z(-0.12 - 0.04 * (t * 1.5 - j * 0.5).sin()), 1.0)
                } else {
                    (Quat::from_rotation_x(0.2 * (t * 1.2 - j * 0.6).sin()), if j == 0.0 { 1.0 } else { 0.93 })
                };
                pose.push(rest.with_rotation(rotation).with_uniform_scale(scale));
            }
        }
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/skinned_pass.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::SkinnedPassExample>();
    }
}
