//! A block's doc comment (Markdown, as `#[derive(Ports)]` captured it from
//! its `///` lines), drawn near the top of the details: the subset doc
//! comments use.
//!
//! - Paragraphs: lines joined (doc comments wrap at ~75 columns; the view
//!   wraps them again at its own width), blank lines between.
//! - Lists: `- `, `* ` and `1. ` items; indented lines continue an item.
//! - Fenced code (```` ``` ````): kept as written, in monospace (diagrams).
//! - Headings (`# `), shown strong.
//! - Inline: `` `code` `` in monospace, `**strong**`, `*em*`/`_em_`; links
//!   (`[text](target)`, `[text]`, rustdoc's intra-doc links) show their
//!   text only: their targets are Rust paths, not places to go.

use egui::{FontId, TextFormat, Ui, text::LayoutJob};

/// A piece of the text, before drawing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Part {
    Heading(String),
    Paragraph(String),
    /// A list item: its marker (`•`, `1.`) and text.
    Item(String, String),
    Code(String),
}

/// Split `doc` into its parts.
pub(crate) fn parts(doc: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    // What's being gathered: a paragraph's or an item's lines.
    let mut open: Option<Part> = None;
    let mut fence: Option<Vec<&str>> = None;
    let close = |open: &mut Option<Part>, parts: &mut Vec<Part>| {
        if let Some(part) = open.take() {
            parts.push(part);
        }
    };
    for line in doc.lines() {
        let trimmed = line.trim();
        if let Some(code) = &mut fence {
            if trimmed.starts_with("```") {
                parts.push(Part::Code(code.join("\n")));
                fence = None;
            } else {
                code.push(line);
            }
            continue;
        }
        if trimmed.starts_with("```") {
            close(&mut open, &mut parts);
            fence = Some(Vec::new());
        } else if trimmed.is_empty() {
            close(&mut open, &mut parts);
        } else if let Some(heading) = trimmed.strip_prefix('#').map(|h| h.trim_start_matches('#').trim()) {
            close(&mut open, &mut parts);
            parts.push(Part::Heading(heading.to_owned()));
        } else if let Some((marker, text)) = item(line) {
            close(&mut open, &mut parts);
            open = Some(Part::Item(marker, text.to_owned()));
        } else {
            match &mut open {
                Some(Part::Paragraph(text) | Part::Item(_, text)) => {
                    text.push(' ');
                    text.push_str(trimmed);
                }
                _ => open = Some(Part::Paragraph(trimmed.to_owned())),
            }
        }
    }
    close(&mut open, &mut parts);
    if let Some(code) = fence {
        parts.push(Part::Code(code.join("\n")));
    }
    parts
}

/// A list item's marker and text, if `line` starts one (at most a little
/// indented: deeper is a continuation).
fn item(line: &str) -> Option<(String, &str)> {
    let indent = line.len() - line.trim_start().len();
    if indent > 3 {
        return None;
    }
    let line = line.trim_start();
    if let Some(text) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some(("•".to_owned(), text.trim()));
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let rest = &line[digits..];
    if digits > 0 && (rest.starts_with(". ") || rest.starts_with(") ")) {
        return Some((format!("{}.", &line[..digits]), rest[2..].trim()));
    }
    None
}

/// A span of inline text and how it looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Style {
    Plain,
    Code,
    Strong,
    Emphasis,
}

/// `text`'s inline spans: code, strong, emphasis; links reduced to their
/// text.
pub(crate) fn spans(text: &str) -> Vec<(Style, String)> {
    let mut spans: Vec<(Style, String)> = Vec::new();
    let mut push = |style: Style, s: &str| {
        if s.is_empty() {
            return;
        }
        match spans.last_mut() {
            Some((last, text)) if *last == style => text.push_str(s),
            _ => spans.push((style, s.to_owned())),
        }
    };
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut plain = String::new();
    // Emphasis and strong may wrap code and links: the style to give plain
    // text now.
    let mut style = Style::Plain;
    while i < chars.len() {
        let c = chars[i];
        let rest: String = chars[i..].iter().collect();
        if c == '`' {
            if let Some(end) = chars[i + 1..].iter().position(|&c| c == '`') {
                push(style, &std::mem::take(&mut plain));
                let code: String = chars[i + 1..i + 1 + end].iter().collect();
                push(Style::Code, &code);
                i += end + 2;
                continue;
            }
        } else if rest.starts_with("**") {
            push(style, &std::mem::take(&mut plain));
            style = if style == Style::Strong { Style::Plain } else { Style::Strong };
            i += 2;
            continue;
        } else if (c == '*' || c == '_') && emphasis_edge(&chars, i) {
            push(style, &std::mem::take(&mut plain));
            style = if style == Style::Emphasis { Style::Plain } else { Style::Emphasis };
            i += 1;
            continue;
        } else if c == '[' {
            // `[text](target)` or `[text]`: the text, its own spans kept.
            if let Some(close) = matching(&chars, i, '[', ']') {
                let inner: String = chars[i + 1..close].iter().collect();
                let mut next = close + 1;
                if chars.get(next) == Some(&'(')
                    && let Some(end) = matching(&chars, next, '(', ')')
                {
                    next = end + 1;
                } else if chars.get(next) == Some(&'[')
                    && let Some(end) = matching(&chars, next, '[', ']')
                {
                    next = end + 1; // `[text][target]`
                }
                push(style, &std::mem::take(&mut plain));
                for (s, t) in spans_of(&inner, style) {
                    push(s, &t);
                }
                i = next;
                continue;
            }
        }
        plain.push(c);
        i += 1;
    }
    push(style, &plain);
    spans
}

/// [`spans`] inside a link, plain parts taking the surrounding `style`.
fn spans_of(text: &str, style: Style) -> Vec<(Style, String)> {
    spans(text).into_iter().map(|(s, t)| (if s == Style::Plain { style } else { s }, t)).collect()
}

/// Whether the `*` or `_` at `i` opens or closes emphasis: not inside a
/// word (`snake_case`, `a*b`).
fn emphasis_edge(chars: &[char], i: usize) -> bool {
    let before = i.checked_sub(1).map(|j| chars[j]);
    let after = chars.get(i + 1).copied();
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    // Opening: after a non-word, before a non-space; closing: the reverse.
    (!word(before) && !space(after)) || (!space(before) && !word(after))
}

/// Where the bracket opened at `open` closes, if it does.
fn matching(chars: &[char], open: usize, left: char, right: char) -> Option<usize> {
    let mut depth = 0;
    for (j, &c) in chars.iter().enumerate().skip(open) {
        if c == left {
            depth += 1;
        } else if c == right {
            depth -= 1;
            if depth == 0 {
                return Some(j);
            }
        }
    }
    None
}

/// The width text starting at the cursor may take: up to the right edge of
/// what's visible (a scroll area's viewport, the panel), not the `ui`'s
/// available width, which wide content above (a long ID, a table) can
/// stretch past the edge. Never less than a word or so.
fn visible_width(ui: &Ui) -> f32 {
    let right = ui.clip_rect().right().min(ui.max_rect().right());
    (right - ui.cursor().left() - 4.0).max(40.0)
}

/// Lay `job` out at `width` and add it as it is: a `Label` given a
/// `LayoutJob` decides for itself whether to wrap, and in a horizontal
/// layout (a list item) it doesn't.
fn wrapped(ui: &mut Ui, mut job: LayoutJob, width: f32) {
    job.wrap.max_width = width;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    ui.label(galley);
}

/// The first of `doc`'s parts, about `length` characters' worth (at least
/// one, whole), and whether that's not all.
fn opening(doc: &str, length: usize) -> (Vec<Part>, bool) {
    let mut parts = parts(doc);
    let all = parts.len();
    let mut taken = 0;
    let fits = parts.iter().take_while(|part| {
        let (Part::Heading(text) | Part::Paragraph(text) | Part::Item(_, text) | Part::Code(text)) = part;
        let first = taken == 0;
        taken += text.chars().count();
        first || taken <= length
    });
    let mut keep = fits.count();
    // Not a heading with nothing under it.
    while keep > 1 && keep < all && matches!(parts[keep - 1], Part::Heading(_)) {
        keep -= 1;
    }
    parts.truncate(keep);
    (parts, keep < all)
}

/// Draw how `doc` begins, for a tooltip; `true` if there's more of it.
pub(crate) fn show_opening(ui: &mut Ui, doc: &str) -> bool {
    let (parts, more) = opening(doc, 600);
    show_parts(ui, parts);
    more
}

/// Draw `doc` (see the [module docs](self)), wrapping at the visible
/// width.
pub(crate) fn show(ui: &mut Ui, doc: &str) {
    show_parts(ui, parts(doc));
}

fn show_parts(ui: &mut Ui, parts: Vec<Part>) {
    let body = egui::TextStyle::Body.resolve(ui.style());
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let color = ui.visuals().text_color();
    let strong = ui.visuals().strong_text_color();
    let code_bg = ui.visuals().code_bg_color;
    let inline = |text: &str| {
        let mut job = LayoutJob::default();
        for (style, span) in spans(text) {
            let format = match style {
                Style::Plain => TextFormat::simple(body.clone(), color),
                Style::Strong => TextFormat::simple(body.clone(), strong),
                Style::Emphasis => TextFormat { italics: true, ..TextFormat::simple(body.clone(), color) },
                Style::Code => TextFormat { background: code_bg, ..TextFormat::simple(mono.clone(), color) },
            };
            job.append(&span, 0.0, format);
        }
        job
    };
    for part in parts {
        match part {
            Part::Heading(text) => {
                ui.add_space(4.0);
                let job = LayoutJob::simple(text, body.clone(), strong, 0.0);
                wrapped(ui, job, visible_width(ui));
            }
            Part::Paragraph(text) => {
                wrapped(ui, inline(&text), visible_width(ui));
            }
            Part::Item(marker, text) => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add_space(6.0);
                    ui.label(marker);
                    wrapped(ui, inline(&text), visible_width(ui));
                });
            }
            Part::Code(code) => {
                egui::Frame::new().fill(code_bg).inner_margin(6.0).corner_radius(4.0).show(ui, |ui| {
                    // Diagrams keep their lines: scroll sideways if wide.
                    egui::ScrollArea::horizontal().id_salt(code.as_ptr()).show(ui, |ui| {
                        ui.label(egui::RichText::new(code).font(FontId::monospace(mono.size)).color(color));
                    });
                });
            }
        }
        ui.add_space(4.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_lists_and_code_come_apart() {
        let doc = "Waits for mail, then sorts it\nfor the blocks.\n\n- one\n  continued\n- two\n1. first\n\n```text\n a ──▶ b\n```\n# Notes\nlast";
        assert_eq!(
            parts(doc),
            [
                Part::Paragraph("Waits for mail, then sorts it for the blocks.".into()),
                Part::Item("•".into(), "one continued".into()),
                Part::Item("•".into(), "two".into()),
                Part::Item("1.".into(), "first".into()),
                Part::Code(" a ──▶ b".into()),
                Part::Heading("Notes".into()),
                Part::Paragraph("last".into()),
            ]
        );
    }

    #[test]
    fn an_opening_is_whole_parts_and_says_if_theres_more() {
        assert_eq!(opening("Short.", 3), (vec![Part::Paragraph("Short.".into())], false), "at least one, whole");
        let doc = "One.\n\n- two\n- three\n\n# Four\nfive";
        assert_eq!(opening(doc, 100).0.len(), 5);
        let (parts, more) = opening(doc, 16);
        assert!(more && parts.len() == 3, "the heading isn't left alone: {parts:?}");
        assert_eq!(opening("", 10), (vec![], false));
    }

    /// In a narrow view, below something wider than it (a long ID), every
    /// line of the text, list items included, stays inside the view.
    #[test]
    fn text_wraps_to_the_visible_width() {
        let doc = "A paragraph long enough to need several lines in a narrow view.\n\n\
                   - A list item long enough to need several lines too, at this width.\n\n\
                   # A heading that is also rather long for the view";
        let ctx = egui::Context::default();
        let width = 200.0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0))),
            ..Default::default()
        };
        let mut drawn = egui::Rect::NOTHING;
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.add(egui::Label::new("0123456789abcdef-0123456789abcdef-0123456789abcdef").extend());
                    drawn = ui.scope(|ui| show(ui, doc)).response.rect;
                });
            });
        });
        output.textures_delta.clear();
        assert!(drawn.is_positive(), "drew nothing");
        assert!(drawn.right() <= width, "text runs to {} in a view {width} wide", drawn.right());
        assert!(drawn.height() > 100.0, "the text should have wrapped onto several lines: {drawn:?}");
    }

    #[test]
    fn links_show_their_text_and_code_stays_code() {
        let spans = spans("Sends through [`Io::blocking`](crate::Io::blocking), see [the docs] and **this** *now*: snake_case.");
        assert_eq!(
            spans,
            [
                (Style::Plain, "Sends through ".into()),
                (Style::Code, "Io::blocking".into()),
                (Style::Plain, ", see the docs and ".into()),
                (Style::Strong, "this".into()),
                (Style::Plain, " ".into()),
                (Style::Emphasis, "now".into()),
                (Style::Plain, ": snake_case.".into()),
            ]
        );
    }
}
