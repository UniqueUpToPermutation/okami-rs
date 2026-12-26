//! Laying a string out as positioned glyph quads, from a font's atlas
//! metrics. (The atlas itself is built ahead of time, by `okami-content`.)
//!
//! Units: glyph metrics are in **ems** (1.0 = the font's em size).
//! `TextDraw::size` scales ems to world units when the text is drawn.

use std::collections::BTreeMap;

use okami_core::Glyph;

use super::TextAlign;

/// What laying text out needs from a font's atlas (the pixels live on the
/// GPU).
#[derive(Debug)]
pub(crate) struct FontLayout {
    glyphs: BTreeMap<char, Glyph>,
    /// Baseline-to-baseline distance, in ems.
    line_height: f32,
}

/// A glyph placed by [`FontLayout::layout`], in ems (y up, first baseline at 0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedGlyph {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    /// Index of the character in the string (counting every `char`).
    pub index: u32,
}

impl FontLayout {
    pub(crate) fn new(glyphs: BTreeMap<char, Glyph>, line_height: f32) -> Self {
        Self { glyphs, line_height }
    }

    /// Lay `text` out in ems: lines split on `\n`, each aligned around x = 0
    /// per `align`; the first baseline is at y = 0, later lines below.
    /// Characters missing from the atlas use `?` if present, else are skipped.
    pub(crate) fn layout(&self, text: &str, align: TextAlign, out: &mut Vec<PlacedGlyph>) {
        out.clear();
        place(&self.glyphs, self.line_height, text, align, |glyph| out.push(glyph));
    }

    /// The box around every glyph `text` draws, in ems (min.xy, max.xy), as
    /// [`layout`](Self::layout) places them: `None` if it draws none.
    pub(crate) fn bounds(&self, text: &str, align: TextAlign) -> Option<[f32; 4]> {
        bounds(&self.glyphs, self.line_height, text, align)
    }
}

/// [`FontLayout::bounds`], of a font's metrics wherever they are.
pub(super) fn bounds(glyphs: &BTreeMap<char, Glyph>, line_height: f32, text: &str, align: TextAlign) -> Option<[f32; 4]> {
    let mut bounds: Option<[f32; 4]> = None;
    place(glyphs, line_height, text, align, |glyph| {
        let r = glyph.rect;
        bounds = Some(match bounds {
            None => r,
            Some(b) => [b[0].min(r[0]), b[1].min(r[1]), b[2].max(r[2]), b[3].max(r[3])],
        });
    });
    bounds
}

/// Each glyph `text` draws, in order (`layout`'s and `bounds`' work,
/// without allocating).
fn place(glyphs: &BTreeMap<char, Glyph>, line_height: f32, text: &str, align: TextAlign, mut out: impl FnMut(PlacedGlyph)) {
    let fallback = glyphs.get(&'?');
    let glyph = |c: char| glyphs.get(&c).or(fallback);

    let mut index = 0u32;
    for (line_number, line) in text.split('\n').enumerate() {
        let width: f32 = line.chars().filter_map(glyph).map(|g| g.advance).sum();
        let mut pen = match align {
            TextAlign::Left => 0.0,
            TextAlign::Center => -width / 2.0,
            TextAlign::Right => -width,
        };
        let baseline = -(line_number as f32) * line_height;
        for c in line.chars() {
            if let Some(g) = glyph(c) {
                if let Some([x0, y0, x1, y1]) = g.plane {
                    out(PlacedGlyph {
                        rect: [pen + x0, baseline + y0, pen + x1, baseline + y1],
                        uv: g.uv,
                        index,
                    });
                }
                pen += g.advance;
            }
            index += 1;
        }
        index += 1; // the '\n'
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up font: `A` and `?` are 0.6 em wide boxes, space is blank.
    fn layout() -> FontLayout {
        let boxed = Glyph { advance: 0.6, plane: Some([0.0, 0.0, 0.6, 0.7]), uv: [0.0, 0.0, 0.1, 0.1] };
        let space = Glyph { advance: 0.25, plane: None, uv: [0.0; 4] };
        FontLayout { glyphs: BTreeMap::from([('A', boxed), ('?', boxed), (' ', space)]), line_height: 1.2 }
    }

    #[test]
    fn lays_out_lines_and_alignment() {
        let font = layout();
        let mut out = Vec::new();

        font.layout("A A", TextAlign::Left, &mut out);
        assert_eq!(out.len(), 2, "the space draws nothing");
        assert_eq!(out[1].index, 2, "indices count every character");
        assert!((out[1].rect[0] - 0.85).abs() < 1e-6, "after A and the space: {:?}", out[1]);

        font.layout("A", TextAlign::Center, &mut out);
        let centre = (out[0].rect[0] + out[0].rect[2]) / 2.0;
        assert!(centre.abs() < 1e-6, "centred around x = 0: {centre}");

        font.layout("A\nA", TextAlign::Left, &mut out);
        assert!((out[1].rect[1] - (out[0].rect[1] - 1.2)).abs() < 1e-6, "second line one line height below");

        font.layout("Ω", TextAlign::Left, &mut out);
        assert_eq!(out.len(), 1, "missing characters fall back to '?'");

        assert_eq!(font.bounds("A\nA", TextAlign::Left), Some([0.0, -1.2, 0.6, 0.7]));
        assert_eq!(font.bounds("  ", TextAlign::Left), None, "blanks draw nothing");
    }
}
