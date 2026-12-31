//! Text: strings drawn in the scene as one quad per glyph, shaded from a
//! multi-channel signed distance field (MSDF) atlas.
//!
//! An MSDF atlas stores, per texel, the distance to the glyph's outline
//! (in three channels, which keeps corners sharp). The shader turns that
//! distance into coverage, so text stays crisp at any size and angle, and
//! outlines, glows and weights are shader maths.
//!
//! * A font ([`okami_asset::Font`]) is an atlas built ahead of time by
//!   `okami-content` (its font importer, or `okami_content::font::build_atlas`);
//!   [`GpuUploader`](crate::GpuUploader) uploads it when it loads.
//! * Text shaders are written against [`PRELUDE`]; materials and named
//!   parameters work as for meshes.
//! * An object's text is a [`TextDraw`] (how it looks,
//!   a component) and its string ([`TextString`](crate::TextString)),
//!   laid out each frame.
//!
//! Layout is simple: lines split on `\n`, aligned per [`TextAlign`], no
//! kerning or complex-script shaping (yet).

mod font;
mod prep;
mod renderer;

use okami_asset::{Font, Material, Resource};
use glam::{Vec3, Vec4};
use okami_geometry::Aabb;

pub use okami_core::{FontAtlas, Glyph};
pub(crate) use font::{FontLayout, PlacedGlyph};
pub(crate) use prep::VERTEX_BUFFERS;
pub use prep::TextPrep;
pub use renderer::{TEXT_COLOR, TEXT_ID, TextColorPass, TextIdPass, TextRenderer, TEXT_TRANSPARENT, TextTransparent};

/// The WGSL contract prepended to every text shader (after the globals and
/// material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// The default vertex stage (`vertex.wgsl`): `struct VsOut` and `vs_main`,
/// added to a shader that has no `vs_main` of its own (a material without
/// a vertex graph).
pub const DEFAULT_VERTEX: &str = include_str!("vertex.wgsl");

/// Horizontal alignment of each line around the text's origin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// How an object's text looks (a component of the scene); what it says is
/// its [`TextString`](crate::TextString).
/// The object's transform places it: the origin is the first line's
/// baseline, at the alignment point; text runs along +X with +Y up. Its
/// glyphs reach the shader as `GlyphIn` (see [`PRELUDE`]). Drawn once its
/// font and material have backends.
///
/// In a scene file: `[entity.TextDraw]` with `font`, `material` (paths),
/// `color` (white), `size` (1) and `align` (`"left"`, `"center"`,
/// `"right"`).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(deny_unknown_fields)]
pub struct TextDraw {
    pub font: Resource<Font>,
    /// Its shader must be of kind `text`.
    pub material: Resource<Material>,
    #[serde(default = "crate::scene::white")]
    pub color: Vec4,
    /// Height of one em, in world units.
    #[serde(default = "one")]
    pub size: f32,
    #[serde(default)]
    pub align: TextAlign,
}

fn one() -> f32 {
    1.0
}

impl TextDraw {
    pub fn new(font: Resource<Font>, material: Resource<Material>) -> Self {
        Self { font, material, color: Vec4::ONE, size: 1.0, align: TextAlign::Left }
    }

    /// The box around every glyph of `text` as this draws it, before its
    /// transform (in its XY plane, flat). `None` until its font is loaded,
    /// or if it draws nothing.
    pub fn local_bounds(&self, text: &str) -> Option<Aabb> {
        let font = self.font.get()?;
        let [x0, y0, x1, y1] = font::bounds(&font.glyphs, font.line_height, text, self.align)?;
        Some(Aabb::new(Vec3::new(x0, y0, 0.0) * self.size, Vec3::new(x1, y1, 0.0) * self.size))
    }

    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
    pub fn with_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
    pub fn with_align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }
}
