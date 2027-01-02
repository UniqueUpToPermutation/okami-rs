//! What the settings pages are built of (docs/design/settings-look.md): a page's
//! [`header`], [`section`]s, [`card`]s, and [`Form`] rows, whose names and
//! controls line up in two columns all down the page. What explains something
//! is in a tooltip ([`info`]), and what's seldom used shows on hovering its
//! row ([`Hovered`]).

use egui::{Align, Button, Color32, Frame, Label, Layout, Margin, Rect, Response, RichText, Sense, Ui, UiBuilder, vec2};
use okami_ui::{NumberLook, icons};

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

/// A [`card`] that can be clicked wherever no control of its takes the click;
/// labels don't, so it's the whole of it that has a right-click menu.
pub(crate) fn clickable_card<R>(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, contents: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    ui.scope_builder(UiBuilder::new().id_salt(id).sense(Sense::click()), |ui| {
        ui.style_mut().interaction.selectable_labels = false;
        card(ui, contents)
    })
}

/// One of a view's tabs, a line of VS Code's blue under the one shown:
/// whether it was clicked.
pub(crate) fn tab(ui: &mut Ui, shown: bool, icon: char, text: &str, color: Option<Color32>) -> Response {
    let visuals = ui.visuals();
    let color = color.unwrap_or(if shown { visuals.strong_text_color() } else { visuals.text_color() });
    let button = Button::new(RichText::new(format!("{icon} {text}")).color(color)).frame(false).min_size(vec2(0.0, 26.0));
    let response = ui.add(button);
    if shown {
        let (rect, blue) = (response.rect, okami_ui::accent(ui.visuals()).0);
        let line = Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom());
        ui.painter().rect_filled(line, 1.0, blue);
    }
    response
}

/// How wide a [`chevron`] is.
pub(crate) const CHEVRON: f32 = 14.0;

/// Whether what's below a heading is shown.
pub(crate) fn chevron(ui: &mut Ui, open: bool) {
    let icon = RichText::new(if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT }).weak();
    ui.add_sized([CHEVRON, CHEVRON], Label::new(icon).selectable(false));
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
        Self::tall(ui, id, ui.spacing().interact_size.y)
    }

    /// One `height` tall.
    pub fn tall(ui: &Ui, id: impl std::hash::Hash + std::fmt::Debug, height: f32) -> Self {
        Self::at(ui, id, Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height)))
    }

    fn at(ui: &Ui, id: impl std::hash::Hash + std::fmt::Debug, rect: Rect) -> Self {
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

    /// The × that removes it, and the same in the row's right-click menu.
    pub fn remove(&self, ui: &mut Ui, tip: &str) -> bool {
        let clicked = self.button(ui, icons::CLOSE, true, tip);
        let mut picked = false;
        self.row.context_menu(|ui| picked = ui.button("Remove").clicked());
        clicked || picked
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
        Self::share(ui, 0.36)
    }

    /// With names that have this share of the width.
    pub fn share(ui: &Ui, names: f32) -> Self {
        Self { controls: ui.cursor().left() + (ui.available_width() * names).clamp(90.0, 180.0) }
    }

    /// How wide the names' column is in `ui`.
    pub fn names(&self, ui: &Ui) -> f32 {
        (self.controls - ui.cursor().left()).max(0.0)
    }

    /// A row: `name` (`indent` levels in), then `control`, given the rest of the width.
    pub fn row<R>(&self, ui: &mut Ui, indent: f32, name: impl FnOnce(&mut Ui), control: impl FnOnce(&mut Ui) -> R) -> R {
        self.tall(ui, indent, ui.spacing().interact_size.y, name, control)
    }

    /// A row whose name is in the middle of `height`, beside a taller control.
    pub fn tall<R>(&self, ui: &mut Ui, indent: f32, height: f32, name: impl FnOnce(&mut Ui), control: impl FnOnce(&mut Ui) -> R) -> R {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(indent * INDENT);
            let size = vec2(self.names(ui), height);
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

/// A + whose popup has a field to type a new thing's name in (`typed`); the
/// name once it's added. `problem` says why it can't be that, if it can't.
pub(crate) fn add_named(ui: &mut Ui, tip: &str, hint: &str, typed: &mut String, problem: impl FnOnce(&str) -> Option<String>) -> Option<String> {
    let button = icon_button(ui, icons::ADD, None).on_hover_text(tip);
    let popup = egui::Popup::from_toggle_button_response(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let added = popup.show(|ui| {
        ui.horizontal(|ui| {
            let field = ui.add(egui::TextEdit::singleline(typed).hint_text(hint).desired_width(140.0));
            if button.clicked() {
                field.request_focus();
            }
            let name = typed.trim().to_owned();
            let problem = problem(&name);
            let good = problem.is_none();
            let add = ui.add_enabled(good, Button::new("Add")).on_disabled_hover_text(problem.unwrap_or_default());
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            (good && (add.clicked() || entered)).then(|| {
                typed.clear();
                ui.close();
                name
            })
        })
        .inner
    });
    added?.inner
}

/// The number being typed or dragged, until it's let go: whose, and what it's at.
#[derive(Default)]
pub(crate) struct Dragged(Option<(String, f64)>);

impl Dragged {
    /// A number to drag or type; what it's become once it's let go (one edit,
    /// and one undo, not one a pixel). `id` says whose it is.
    pub fn number(&mut self, ui: &mut Ui, id: &str, now: f64, range: std::ops::RangeInclusive<f64>, look: NumberLook) -> Option<f64> {
        let mut value = self.0.as_ref().filter(|(of, _)| of == id).map_or(now, |(_, value)| *value);
        let moved = okami_ui::number_slider(ui, &mut value, range, look);
        if moved.changed {
            self.0 = Some((id.to_owned(), value));
        }
        if moved.held || self.0.as_ref().is_none_or(|(of, _)| of != id) {
            return None;
        }
        let (_, value) = self.0.take()?;
        (value != now).then_some(value)
    }
}

/// Rows of checkboxes under headings that are said once. What's wider than
/// the page scrolls sideways.
pub(crate) struct Table {
    names: f32,
    columns: Vec<f32>,
    width: f32,
}

impl Table {
    /// `columns`: each one's heading, and what hovering it says.
    pub fn show(ui: &mut Ui, id: &str, form: Form, columns: &[(&str, &str)], rows: impl FnOnce(&mut Ui, &Self)) {
        let heading = |name: &str| RichText::new(name).size(SMALL).weak();
        let font = egui::FontId::proportional(SMALL);
        let wide = |name: &str| ui.painter().layout_no_wrap(name.to_owned(), font.clone(), Color32::WHITE).size().x;
        let widths: Vec<f32> = columns.iter().map(|(name, _)| (wide(name) + 14.0).max(30.0)).collect();
        let names = form.names(ui);
        let button = ui.spacing().interact_size.y + 6.0;
        let width = (names + widths.iter().sum::<f32>() + button).max(ui.available_width());
        let table = Self { names, columns: widths, width };
        egui::ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let (rect, _) = ui.allocate_exact_size(vec2(width, ui.spacing().interact_size.y), Sense::hover());
            for (i, (name, tip)) in columns.iter().enumerate() {
                let label = ui.put(table.cell(rect, i), Label::new(heading(name)).selectable(false));
                if !tip.is_empty() {
                    label.on_hover_text(*tip);
                }
            }
            rows(ui, &table);
        });
    }

    fn cell(&self, row: Rect, column: usize) -> Rect {
        let left = row.left() + self.names + self.columns[..column].iter().sum::<f32>();
        Rect::from_min_max(egui::pos2(left, row.top()), egui::pos2(left + self.columns[column], row.bottom()))
    }

    /// A row: its `name`, a `check` in each column that has one, and at its `end` what shows on hovering it.
    pub fn row(
        &self,
        ui: &mut Ui,
        id: &str,
        name: impl FnOnce(&mut Ui),
        mut check: impl FnMut(&mut Ui, usize),
        end: impl FnOnce(&mut Ui, &Hovered),
    ) {
        let (rect, _) = ui.allocate_exact_size(vec2(self.width, ui.spacing().interact_size.y + 4.0), Sense::hover());
        let hovered = Hovered::at(ui, ("row", id), rect);
        if hovered.on {
            ui.painter().rect_filled(rect, 4.0, ui.visuals().text_color().gamma_multiply(0.06));
        }
        let place = |part: usize, rect: Rect, layout: Layout| UiBuilder::new().id_salt((id, part)).max_rect(rect).layout(layout);
        let names = rect.with_max_x(rect.left() + self.names);
        name(&mut ui.new_child(place(0, names, Layout::left_to_right(Align::Center))));
        for i in 0..self.columns.len() {
            // (A checkbox is its box, at the left of where it's put.)
            let box_ = Rect::from_center_size(self.cell(rect, i).center(), vec2(ui.spacing().icon_width, rect.height()));
            check(&mut ui.new_child(place(i + 1, box_, Layout::left_to_right(Align::Center))), i);
        }
        end(&mut ui.new_child(place(self.columns.len() + 1, rect, Layout::right_to_left(Align::Center))), &hovered);
    }
}
