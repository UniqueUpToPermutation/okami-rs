//! Text on its own (`TextPrep`, drawn by `ColorPass`): MSDF text in three alignments,
//! across several lines and sizes, one line lit by an instance parameter.
//!
//! Run with:   cargo run -p okami-visual --example text_pass
//!
//! The font (Noto Sans, SIL Open Font License) is built into an atlas at
//! startup by okami-content's font builder. `examples/materials/text_glow.material.toml`
//! reloads when saved.

mod common;

use common::{Example, Setup, Sim};
use okami_ecs::Entity;
use okami_visual::{
    Camera, InstanceValues, Param, Passes, TextString, Transform,
    glam::{Vec3, Vec4},
    text::{TextAlign, TextDraw},
};

fn main() {
    common::run::<TextPassExample>();
}

const FONT: &[u8] = include_bytes!("fonts/NotoSans-Regular.ttf");

struct TextPassExample {
    energy: Param<f32>,
    lit: Entity,
}

impl Example for TextPassExample {
    const TITLE: &'static str = "text pass";
    const PASSES: Passes = Passes { texts: true, ..Passes::NONE };

    fn init(setup: &mut Setup<'_>) -> Self {
        let atlas = okami_content::font::build_atlas(FONT, &Default::default()).unwrap();
        let font = setup.font("Noto Sans", atlas);
        let outlined = setup.graph_material("outlined", "text_glow", |m| {
            m.with_param("outline_color", Vec3::new(0.25, 0.05, 0.15)).with_param("outline_px", 2.5f32)
        });
        let plain = setup.graph_material("plain", "text_glow", |m| m);

        let sim = &mut setup.sim;
        sim.globals().clear_color = Vec4::new(0.05, 0.06, 0.10, 1.0);
        sim.set_camera(Camera::default(), Vec3::new(0.0, 0.0, 6.0), Vec3::ZERO);

        let text = |sim: &mut Sim<'_>, draw: TextDraw, string: &str, at: Vec3| {
            let entity = sim.spawn();
            sim.set(entity, draw);
            sim.set(entity, TextString::new(string));
            sim.set(entity, Transform::from_translation(at));
            entity
        };
        // A title, outlined, centred.
        text(
            sim,
            TextDraw::new(font.clone(), outlined.clone()).with_size(0.9).with_align(TextAlign::Center).with_color(Vec4::new(1.0, 0.85, 0.5, 1.0)),
            "Text pass",
            Vec3::new(0.0, 1.6, 0.0),
        );
        // Three alignments around one vertical line (x = 0), several lines each.
        for (k, (align, label)) in
            [(TextAlign::Left, "left\naligned"), (TextAlign::Center, "centre\naligned"), (TextAlign::Right, "right\naligned")]
                .into_iter()
                .enumerate()
        {
            text(
                sim,
                TextDraw::new(font.clone(), plain.clone()).with_size(0.28).with_align(align),
                label,
                Vec3::new(0.0, 0.9 - 0.85 * k as f32, 0.0),
            );
        }
        // Small print, and a line lit by its `energy` instance value.
        text(
            sim,
            TextDraw::new(font.clone(), plain).with_size(0.18).with_align(TextAlign::Center).with_color(Vec4::splat(0.7)),
            "missing glyphs show as ? : \u{266F}",
            Vec3::new(0.0, -2.2, 0.0),
        );
        let lit = text(
            sim,
            TextDraw::new(font, outlined).with_size(0.3).with_align(TextAlign::Center).with_color(Vec4::new(0.5, 0.9, 1.0, 1.0)),
            "lit by an instance value",
            Vec3::new(0.0, -1.75, 0.0),
        );
        sim.set(lit, InstanceValues::new());
        Self { energy: Param::new("energy"), lit }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let energy = 0.5 + 0.5 * (time as f32 * 2.0).sin();
        sim.get_mut::<InstanceValues>(self.lit).set(self.energy, energy);
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/text_pass.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::TextPassExample>();
    }
}
