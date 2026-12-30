//! Debug text's font: Hack (`third_party/hack`), a monospace, so columns
//! line up. Built into the renderer, so debug text needs no content: its
//! atlas is baked ahead of time into `font.bin` by this file's
//! `bake_the_font` test (only the file ships, not the font or its builder).
//!
//! `font.bin`, little-endian: the atlas's width and height, how many
//! glyphs (`u32`), its distance range and line height (`f32`), then each
//! glyph's character, advance, quad and texture coordinates (`Glyph`; a
//! blank one's quad is all zeros), then the distances, a byte per texel.

use std::collections::BTreeMap;

use okami_core::Glyph;

use crate::text::FontLayout;

const BAKED: &[u8] = include_bytes!("font.bin");
const HEADER: usize = 5 * 4;
const GLYPH: usize = 10 * 4;

/// How far above the first baseline the tallest letters reach, and how far
/// below the last one the lowest do (ems).
pub(super) const ASCENT: f32 = 0.93;
pub(super) const DESCENT: f32 = 0.24;

pub(super) struct DebugFont {
    pub width: u32,
    pub height: u32,
    pub px_range: f32,
    pub line_height: f32,
    pub glyphs: BTreeMap<char, Glyph>,
    /// A distance per texel, rows top-down.
    pub pixels: &'static [u8],
}

impl DebugFont {
    /// `None`: the file is damaged (a test reads it, so never in a build
    /// that passed).
    pub fn load() -> Option<Self> {
        Self::read(BAKED)
    }

    fn read(bytes: &'static [u8]) -> Option<Self> {
        let word = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let float = |at: usize| word(at).map(f32::from_bits);
        let (width, height, count) = (word(0)?, word(4)?, word(8)? as usize);
        let mut glyphs = BTreeMap::new();
        for i in 0..count {
            let at = HEADER + i * GLYPH;
            let four = |at: usize| Some([float(at)?, float(at + 4)?, float(at + 8)?, float(at + 12)?]);
            let plane = four(at + 8)?;
            let glyph = Glyph { advance: float(at + 4)?, plane: (plane != [0.0; 4]).then_some(plane), uv: four(at + 24)? };
            glyphs.insert(char::from_u32(word(at)?)?, glyph);
        }
        let pixels = bytes.get(HEADER + count * GLYPH..)?;
        (pixels.len() == width as usize * height as usize).then_some(())?;
        Some(Self { width, height, px_range: float(12)?, line_height: float(16)?, glyphs, pixels })
    }

    pub fn layout(&self) -> FontLayout {
        FontLayout::new(self.glyphs.clone(), self.line_height)
    }
}

#[cfg(test)]
mod tests {
    use okami_content::font::{FontParams, build_atlas};

    use super::*;

    const HACK: &[u8] = include_bytes!("../../../../third_party/hack/Hack-Regular.ttf");

    /// The font as `font.bin` has it.
    fn bake() -> Vec<u8> {
        let more = "±×÷µ²³←→↑↓≤≥≠≈∞ΔΣπθ√";
        let params = FontParams { glyph_px: 24.0, range_px: 5.0, chars: FontParams::default().chars + more };
        let atlas = build_atlas(HACK, &params).unwrap();
        let mut out = Vec::new();
        for n in [atlas.width, atlas.height, atlas.glyphs.len() as u32, atlas.px_range.to_bits(), atlas.line_height.to_bits()] {
            out.extend(n.to_le_bytes());
        }
        for (c, glyph) in &atlas.glyphs {
            out.extend((*c as u32).to_le_bytes());
            out.extend(glyph.advance.to_le_bytes());
            glyph.plane.unwrap_or_default().iter().chain(&glyph.uv).for_each(|v| out.extend(v.to_le_bytes()));
        }
        // One distance of the three: corners a little rounder, a quarter
        // of the size.
        out.extend(atlas.pixels.as_chunks::<4>().0.iter().map(|p| p[0].min(p[1]).max(p[0].max(p[1]).min(p[2]))));
        out
    }

    /// Writes `font.bin` again (after changing `bake`):
    /// `cargo test -p okami-visual bake_the_font -- --ignored`.
    #[test]
    #[ignore = "writes src/debug/font.bin"]
    fn bake_the_font() {
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/src/debug/font.bin"), bake()).unwrap();
    }

    #[test]
    fn the_baked_font_is_whole_and_current() {
        let font = DebugFont::load().expect("font.bin reads");
        assert!((' '..='~').all(|c| font.glyphs.contains_key(&c)), "all of ASCII");
        let width = font.glyphs[&'0'].advance;
        assert!(font.glyphs.values().all(|g| (g.advance - width).abs() < 1e-4), "a monospace");
        // (Another machine's arithmetic may round a distance otherwise.)
        let fresh = bake();
        assert_eq!(fresh.len(), BAKED.len(), "bake it again: see bake_the_font");
        let texels = BAKED.len() - font.pixels.len();
        assert!(fresh[texels..].iter().zip(font.pixels).all(|(a, b)| a.abs_diff(*b) <= 2), "bake it again: see bake_the_font");
    }
}
