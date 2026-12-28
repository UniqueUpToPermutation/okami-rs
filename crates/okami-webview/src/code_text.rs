//! Code to read, coloured: material functions (WGSL, or the engine's Rust)
//! and generated shaders. One reader for both languages, alike enough that
//! telling words apart is all it takes; the colours are VS Code's own
//! default ones, for its light and dark themes.

use std::ops::Range;

use egui::{Color32, FontId, TextFormat, TextStyle, Ui, Visuals, text::LayoutJob};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    Comment,
    Keyword,
    Type,
    Function,
    Number,
    /// `@location`, `#[default]`.
    Attribute,
}

const KEYWORDS: &[&str] = &[
    "alias", "as", "break", "case", "const", "const_assert", "continue", "continuing", "default", "diagnostic", "discard", "else",
    "enable", "false", "fn", "for", "if", "impl", "in", "let", "loop", "mod", "mut", "override", "pub", "requires", "return",
    "self", "static", "struct", "switch", "true", "use", "var", "while",
];

/// Types with small letters. (One that starts with a capital is a type too.)
const TYPES: &[&str] = &["array", "atomic", "bool", "f16", "f32", "i32", "ptr", "sampler", "sampler_comparison", "u32"];

/// `code` as a label's text: selectable, the same characters.
pub fn code(ui: &Ui, code: &str) -> egui::Label {
    let font = TextStyle::Monospace.resolve(ui.style());
    egui::Label::new(layout(code, font, ui.visuals())).selectable(true)
}

/// As [`code`], with places in it to click (`places`: their bytes, in
/// order), one of them `picked`: the place clicked or double-clicked now.
pub fn code_to_pick(ui: &mut Ui, text: &str, places: &[Range<usize>], picked: Option<usize>) -> Option<(usize, egui::Response)> {
    let label = code(ui, text).wrap_mode(egui::TextWrapMode::Extend).sense(egui::Sense::click());
    let (origin, galley, response) = label.layout_in_ui(ui);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    let chars = |byte: usize| egui::text::CCursor::new(text.get(..byte).map_or(0, |t| t.chars().count()));
    let place = |i: usize| {
        let from = galley.pos_from_cursor(chars(places[i].start));
        let to = galley.pos_from_cursor(chars(places[i].end));
        from.union(to).translate(origin.to_vec2())
    };
    if let Some(picked) = picked.filter(|p| *p < places.len()) {
        ui.painter().rect_filled(place(picked).expand2(egui::vec2(2.0, 0.0)), 3.0, ui.visuals().selection.bg_fill);
    }
    let under = response.hover_pos().or(response.interact_pointer_pos()).and_then(|pointer| {
        let at = galley.cursor_from_pos(pointer - origin).index.0;
        let byte = text.char_indices().nth(at).map_or(text.len(), |(b, _)| b);
        let i = places.partition_point(|p| p.end < byte);
        // (Between two names a letter apart, it may be the next one.)
        (i..places.len().min(i + 2)).find(|i| place(*i).contains(pointer))
    });
    if let Some(i) = under {
        let place = place(i);
        ui.painter().hline(place.x_range(), place.bottom(), egui::Stroke::new(1.0, ui.visuals().text_color()));
    }
    let color = ui.visuals().text_color();
    egui::text_selection::LabelSelectionState::label_text_selection(ui, &response, origin, galley, color, egui::Stroke::NONE);
    let i = under?;
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    (response.clicked() || response.double_clicked()).then_some((i, response))
}

fn layout(code: &str, font: FontId, visuals: &Visuals) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (kind, text) in parts(code) {
        job.append(text, 0.0, TextFormat::simple(font.clone(), color(kind, visuals)));
    }
    job
}

fn color(kind: Kind, visuals: &Visuals) -> Color32 {
    let (dark, light) = match kind {
        Kind::Plain => return visuals.text_color(),
        Kind::Comment => (0x6A9955, 0x008000),
        Kind::Keyword => (0x569CD6, 0x0000FF),
        Kind::Type => (0x4EC9B0, 0x267F99),
        Kind::Function => (0xDCDCAA, 0x795E26),
        Kind::Number => (0xB5CEA8, 0x098658),
        Kind::Attribute => (0xC586C0, 0xAF00DB),
    };
    let [_, r, g, b] = u32::to_be_bytes(if visuals.dark_mode { dark } else { light });
    Color32::from_rgb(r, g, b)
}

/// `code` cut up by kind: all of it, in order.
fn parts(code: &str) -> Vec<(Kind, &str)> {
    let mut out: Vec<(Kind, &str)> = Vec::new();
    let mut plain = 0; // where the text not cut yet starts
    let mut i = 0;
    while let Some(c) = code[i..].chars().next() {
        let rest = &code[i..];
        let (kind, len) = if rest.starts_with("//") {
            (Kind::Comment, rest.find('\n').unwrap_or(rest.len()))
        } else if rest.starts_with("/*") {
            (Kind::Comment, block_comment(rest))
        } else if c.is_ascii_digit() {
            (Kind::Number, number(rest))
        } else if c.is_alphabetic() || c == '_' {
            let len = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
            (word(&code[..i], &rest[..len], &rest[len..]), len)
        } else {
            (Kind::Plain, c.len_utf8())
        };
        if kind != Kind::Plain {
            if plain < i {
                out.push((Kind::Plain, &code[plain..i]));
            }
            out.push((kind, &rest[..len]));
            plain = i + len;
        }
        i += len;
    }
    if plain < code.len() {
        out.push((Kind::Plain, &code[plain..]));
    }
    out
}

fn word(before: &str, word: &str, after: &str) -> Kind {
    if before.ends_with('@') || before.ends_with("#[") {
        return Kind::Attribute;
    }
    // A field, whatever it's called (but not after a range's `..`).
    if before.ends_with('.') && !before.ends_with("..") {
        return Kind::Plain;
    }
    // Generated shaders have a parameter called `in`.
    if KEYWORDS.contains(&word) && !(word == "in" && after.starts_with(['.', ':'])) {
        return Kind::Keyword;
    }
    let vector = |w: &str| w.strip_prefix("vec").or(w.strip_prefix("mat")).is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()));
    let named = word.starts_with(char::is_uppercase) && word.contains(char::is_lowercase);
    // `Vec2` too: a capital, then a small letter.
    if TYPES.contains(&word) || vector(word) || word.starts_with("texture_") || named {
        return Kind::Type;
    }
    if after.starts_with('(') { Kind::Function } else { Kind::Plain }
}

/// How long the number `text` starts with is: `1.0`, `0x1Fu`, `1e-5`, but
/// `0` of `0..5`.
fn number(text: &str) -> usize {
    let bytes = text.as_bytes();
    let hex = text.starts_with("0x");
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let sign = matches!(b, b'+' | b'-') && !hex && i > 0 && matches!(bytes[i - 1], b'e' | b'E');
        let point = b == b'.' && bytes.get(i + 1).is_none_or(|next| *next != b'.' && !next.is_ascii_alphabetic());
        if !(b.is_ascii_alphanumeric() || b == b'_' || sign || point) {
            break;
        }
        i += 1;
    }
    i
}

/// How long the `/* */` `text` starts with is, those inside it too.
fn block_comment(text: &str) -> usize {
    let (mut depth, mut i) = (0usize, 0);
    while i < text.len() {
        match text.as_bytes().get(i..i + 2) {
            Some(b"/*") => (depth, i) = (depth + 1, i + 2),
            Some(b"*/") => (depth, i) = (depth - 1, i + 2),
            _ => i += 1,
        }
        if depth == 0 {
            return i;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_of(code: &str, what: &str) -> Kind {
        parts(code).into_iter().find(|(_, text)| *text == what).unwrap_or_else(|| panic!("`{what}` in {:?}", parts(code))).0
    }

    #[test]
    fn words_are_told_apart() {
        let wgsl = "// light\nfn glow(n: vec3<f32>) -> Glow {  //= x\n    let d = dot(n.xy, in.uv) * 1.5e-3; /* a /* b */ c */\n@location(0) x: f32";
        assert_eq!(kind_of(wgsl, "// light"), Kind::Comment);
        assert_eq!(kind_of(wgsl, "/* a /* b */ c */"), Kind::Comment);
        for (what, kind) in [
            ("fn", Kind::Keyword),
            ("let", Kind::Keyword),
            ("glow", Kind::Function),
            ("dot", Kind::Function),
            ("vec3", Kind::Type),
            ("Glow", Kind::Type),
            ("1.5e-3", Kind::Number),
            ("location", Kind::Attribute),
        ] {
            assert_eq!(kind_of(wgsl, what), kind, "{what}");
        }
        assert!(!parts(wgsl).iter().any(|(_, t)| *t == "in"), "a parameter here, not the keyword");

        let rust = "for i in 0..5 { v.min(#[default(uv)] TAU) }";
        assert_eq!(kind_of(rust, "in"), Kind::Keyword);
        assert_eq!((kind_of(rust, "0"), kind_of(rust, "5")), (Kind::Number, Kind::Number));
        assert_eq!(kind_of(rust, "default"), Kind::Attribute);
    }

    /// A click on a name that can be picked gives that one, past letters of
    /// several bytes too; beside it, nothing.
    #[test]
    fn a_name_is_picked_where_its_clicked() {
        let text = "let é = 1.0;\nlet deep = é * 2.0;";
        let places: Vec<Range<usize>> = text.match_indices("é").chain(text.match_indices("deep")).map(|(i, m)| i..i + m.len()).collect();
        let mut places = places;
        places.sort_by_key(|p| p.start);
        let ctx = egui::Context::default();
        let click = |at: egui::Pos2| {
            let mut got = None;
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            for events in [vec![], vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]] {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0))),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    got = got.take().or(code_to_pick(ui, text, &places, None).map(|(i, _)| i));
                });
                out.textures_delta.clear();
            }
            got
        };
        // Where each letter is: monospace, so by its column.
        let (mut wide, mut high) = (0.0, 0.0);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let font = TextStyle::Monospace.resolve(ui.style());
            let galley = ui.painter().layout_no_wrap("m\nm".into(), font, Color32::WHITE);
            (wide, high) = (galley.size().x, galley.size().y / 2.0);
        });
        out.textures_delta.clear();
        let at = |line: f32, column: f32| egui::pos2((column + 0.5) * wide, (line + 0.5) * high);
        assert_eq!(click(at(0.0, 4.0)), Some(0));
        assert_eq!(click(at(1.0, 4.0)), Some(1), "its first letter");
        assert_eq!(click(at(1.0, 7.0)), Some(1), "its last");
        assert_eq!(click(at(1.0, 11.0)), Some(2));
        assert_eq!(click(at(1.0, 1.0)), None, "`let`");
        assert_eq!(click(at(1.0, 9.0)), None, "`=`");
    }

    /// Selecting and copying gives the code itself, however odd it is.
    #[test]
    fn nothing_is_lost() {
        for code in ["", "é // ü\n\t1.", "/* never closed", "/*/", "a../b 0x1Fu 1..2 @ #[", "x\r\n\r\n}"] {
            assert_eq!(parts(code).iter().map(|(_, t)| *t).collect::<String>(), code);
            assert_eq!(layout(code, FontId::monospace(12.0), &Visuals::dark()).text, code);
        }
    }
}
