//! Static meshes on their own (`MeshPrep`, drawn by `ColorPass`), and the GPU uploader's
//! materials:
//!
//! * a row of **opaque** textured cubes (`materials/lit.material.toml`, a checkerboard made
//!   in code), and one whose texture **failed to load** (a missing file):
//!   drawn with the magenta/black checker, impossible to miss;
//! * a sphere with **material parameters** (`materials/wobble.material.toml`: glow colour
//!   and wobble, set by name every frame);
//! * **alpha-blended**, double-sided glass cubes (`materials/glass.material.toml`:
//!   opacity from the instance colour, more edge-on);
//! * **additive** sparks with **instance parameters** (`materials/note_spark.material.toml`:
//!   tint and energy per spark, from one material).
//!
//! Run with:   cargo run -p okami-visual --example mesh_pass
//!
//! The material graphs in `examples/materials/` reload when saved.
//!
//! Shaders in `examples/shaders/` reload when saved.

mod common;

use common::{Example, Setup, Sim, checkerboard, hue};
use okami_ecs::Entity;
use okami_visual::{
    Camera, InstanceValues, Param, Passes, Transform,
    okami_asset::{Material, Resource},
    glam::{Quat, Vec3, Vec4},
    static_mesh::{MeshData, MeshDraw},
};

fn main() {
    common::run::<MeshPassExample>();
}

const SPARKS: usize = 9;

struct MeshPassExample {
    cubes: Vec<Entity>,
    blob: Resource<Material>,
    glow_color: Param<Vec3>,
    wobble: Param<f32>,
    sparks: Vec<Entity>,
    energy: Param<f32>,
}

impl Example for MeshPassExample {
    const TITLE: &'static str = "mesh pass";
    const PASSES: Passes = Passes { meshes: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let checker = setup.texture("checker", 64, 64, checkerboard(64, 8));
        let missing = setup.load_texture("missing.png"); // no such file: the checker
        let cube = setup.mesh("cube", MeshData::cube(0.8));
        let sphere = setup.mesh("sphere", MeshData::uv_sphere(1.0, 48, 24));
        let ball = setup.mesh("ball", MeshData::uv_sphere(1.0, 16, 8));

        // One graph, two materials: a texture each, by its parameter's name.
        let textured =
            setup.graph_material("textured", "lit", move |m| m.with_texture_named("albedo", checker.clone()));
        let failed =
            setup.graph_material("failed", "lit", move |m| m.with_texture_named("albedo", missing.clone()));
        let blob = setup.graph_material("blob", "wobble", |m| m);
        let see_through = setup.graph_material("glass", "glass", |m| m);
        let sparks_material = setup.graph_material("sparks", "note_spark", |m| m);

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.02, 0.02, 0.04, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 2.4, 5.6), Vec3::new(0.0, 0.6, 0.0));

        // Back row: opaque cubes; the last one's texture failed.
        let cubes = (0..5)
            .map(|i| {
                let entity = sim.spawn();
                let material = if i == 4 { failed.clone() } else { textured.clone() };
                let color = if i == 4 { Vec4::ONE } else { hue(i as f32 / 5.0) * 0.6 + Vec4::splat(0.4) };
                sim.set(entity, MeshDraw::new(cube.clone(), material).with_color(color));
                entity
            })
            .collect();

        // Centre: the wobbling sphere.
        let blob_entity = sim.spawn();
        sim.set(blob_entity, MeshDraw::new(sphere, blob.clone()));
        sim.set(blob_entity, Transform::from_translation(Vec3::new(0.0, 0.8, 0.0)));

        // Front: glass cubes of rising opacity, in front of the sphere.
        for i in 0..3 {
            let entity = sim.spawn();
            let opacity = 0.2 + 0.25 * i as f32;
            sim.set(entity, MeshDraw::new(cube.clone(), see_through.clone()).with_color(Vec4::new(0.6, 0.85, 1.0, opacity)));
            sim.set(
                entity,
                Transform::from_translation(Vec3::new(-1.6 + 1.6 * i as f32, 0.5, 2.2))
                    .with_rotation(Quat::from_rotation_y(0.6)),
            );
        }

        // A ring of sparks: one material, a tint each.
        let tint = Param::<Vec3>::new("tint");
        let sparks = (0..SPARKS)
            .map(|i| {
                let entity = sim.spawn();
                sim.set(entity, MeshDraw::new(ball.clone(), sparks_material.clone()));
                sim.set(entity, InstanceValues::new().with(tint, hue(i as f32 / SPARKS as f32).truncate()));
                entity
            })
            .collect();

        Self { cubes, blob, glow_color: Param::new("glow_color"), wobble: Param::new("wobble"), sparks, energy: Param::new("energy") }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let t = time as f32;
        for (i, &cube) in self.cubes.iter().enumerate() {
            let transform = Transform::from_translation(Vec3::new(-3.2 + 1.6 * i as f32, 0.4, -1.8))
                .with_rotation(Quat::from_rotation_y(t * 0.7 + i as f32) * Quat::from_rotation_x(0.4));
            sim.set(cube, transform);
        }

        let materials = sim.materials();
        materials.set(&self.blob, self.glow_color, hue(0.6 + t * 0.05).truncate());
        materials.set(&self.blob, self.wobble, 0.1 + 0.05 * (t * 1.3).sin());

        for (i, &spark) in self.sparks.iter().enumerate() {
            let f = i as f32 / SPARKS as f32;
            let angle = f * std::f32::consts::TAU + t * 0.5;
            let energy = 0.4 + 0.6 * (t * 2.0 + f * 7.0).sin().abs();
            sim.set(
                spark,
                Transform::from_translation(Vec3::new(angle.cos() * 2.0, 1.9 + 0.2 * (t + f * 5.0).sin(), angle.sin() * 1.2))
                    .with_uniform_scale(0.12 + 0.1 * energy),
            );
            sim.get_mut::<InstanceValues>(spark).set(self.energy, energy);
        }
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/mesh_pass.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::MeshPassExample>();
    }
}
