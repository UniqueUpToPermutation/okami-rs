//! What the settings pages are built of (docs/design/settings-look.md): a page's
//! [`header`], [`section`]s, [`card`]s, and [`Form`] rows, whose names and
//! controls line up in two columns all down the page. What explains something
//! is in a tooltip ([`info`]), and what's seldom used shows on hovering its
//! row ([`Hovered`]).

use egui::{Align, Button, Color32, Frame, Label, Layout, Margin, Rect, Response, RichText, Sense, Ui, UiBuilder, vec2};
use okami_ui::icons;

/// How far in each level of a card's rows is.
pub(crate) const INDENT: f32 = 16.0;
/// The size of what's said in passing.
const SMALL: f32 = 11.0;

/// A page's: what it is, and below it, smaller, whose and which file.
pub(crate) struct Header<'a> {
    pub icon: Option<char>,
    pub title: &'a str,
    pub about: String,
    /// Said on hovering an ⓘ by the title.
    pub info: Option<&'a str>,
    /// When an edit counts: a few words, and the whole of it on hovering them.
    pub when: Option<(&'a str, &'a str)>,
}

pub(crate) fn header(ui: &mut Ui, header: &Header<'_>) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if let Some(icon) = header.icon {
            ui.label(RichText::new(icon).size(18.0));
        }
        ui.label(RichText::new(header.title).size(18.0).strong());
        if let Some(text) = header.info {
            info(ui, text);
        }
        if let Some((when, whole)) = header.when {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{} {when}", icons::REFRESH)).size(SMALL).weak()).on_hover_text(whole);
            });
        }
    });
    ui.add(Label::new(RichText::new(&header.about).size(SMALL).weak()).truncate()).on_hover_text(&header.about);
}

/// An ⓘ that says `text`.
pub(crate) fn info(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(icons::INFO).weak()).selectable(false)).on_hover_text(text);
}

/// A section's heading, with `end` (an add button) at its right.
pub(crate) fn section<R>(ui: &mut Ui, title: &str, about: Option<&str>, end: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(16.0);
    let shown = ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(14.0).strong());
        if let Some(about) = about {
            info(ui, about);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), end).inner
    });
    ui.add_space(2.0);
    shown.inner
}

/// Things that belong together, on a shade of their own.
pub(crate) fn card<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    // (Of the text's colour: it shows in a light theme as in a dark one.)
    let fill = ui.visuals().text_color().gamma_multiply(0.06);
    let frame = Frame::new().fill(fill).corner_radius(6).inner_margin(Margin::symmetric(10, 8));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        contents(ui)
    })
    .inner
}

/// A button that's only its icon.
pub(crate) fn icon_button(ui: &mut Ui, icon: char, color: Option<Color32>) -> Response {
    let text = RichText::new(icon).color(color.unwrap_or(ui.visuals().text_color()));
    let size = ui.spacing().interact_size.y;
    ui.add(Button::new(text).frame_when_inactive(false).min_size(vec2(size, size)))
}

/// The row about to be drawn: whether the pointer's on it, and a click on
/// any of it that no control takes.
pub(crate) struct Hovered {
    pub on: bool,
    pub row: Response,
}

impl Hovered {
    pub fn next(ui: &Ui, id: impl std::hash::Hash + std::fmt::Debug) -> Self {
        let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        let rect = Rect::from_min_size(ui.cursor().min, size);
        // (A menu opened from it covers it.)
        let row = ui.interact(rect, ui.scope_id().with(id), Sense::click());
        Self { on: ui.rect_contains_pointer(rect) || row.context_menu_opened(), row }
    }

    /// An icon button that's there only while the row is hovered; its place is kept.
    pub fn button(&self, ui: &mut Ui, icon: char, enabled: bool, tip: &str) -> bool {
        let builder = if self.on { UiBuilder::new() } else { UiBuilder::new().invisible() };
        let button = ui.scope_builder(builder, |ui| ui.add_enabled_ui(enabled, |ui| icon_button(ui, icon, None)).inner);
        button.inner.on_hover_text(tip).clicked()
    }
}

/// Two columns, the same for every row of a page whatever it's in: names, and
/// their controls up to the right edge.
#[derive(Clone, Copy)]
pub(crate) struct Form {
    /// Where the controls start.
    controls: f32,
}

impl Form {
    /// For what's drawn in `ui` from here.
    pub fn new(ui: &Ui) -> Self {
        Self { controls: ui.cursor().left() + (ui.available_width() * 0.36).clamp(90.0, 180.0) }
    }

    /// A row: `name` (`indent` levels in), then `control`, given the rest of the width.
    pub fn row<R>(&self, ui: &mut Ui, indent: f32, name: impl FnOnce(&mut Ui), control: impl FnOnce(&mut Ui) -> R) -> R {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(indent * INDENT);
            let size = vec2((self.controls - ui.cursor().left()).max(0.0), ui.spacing().interact_size.y);
            let room = Rect::from_min_size(ui.cursor().min, size);
            // (The controls start there however long the name is.)
            name(&mut ui.new_child(UiBuilder::new().max_rect(room).layout(Layout::left_to_right(Align::Center))));
            ui.advance_cursor_after_rect(room);
            control(ui)
        })
        .inner
    }
}

/// A setting's name; weak: it's not set here.
pub(crate) fn name(ui: &mut Ui, text: &str, tip: &str, weak: bool) {
    let text = RichText::new(text);
    let label = ui.add(Label::new(if weak { text.weak() } else { text }).truncate());
    if !tip.is_empty() {
        label.on_hover_text(tip);
    }
}
