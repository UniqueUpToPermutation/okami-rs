//! Drop-downs and menus as VS Code draws its own: a drop-down is a flat field
//! with a thin chevron, a menu a bordered panel whose rows light up whole in
//! blue under the pointer.
//!
//! egui asks a *style provider* how each button looks, telling it where the
//! button is. Ours answers for the ones in a menu and for [`drop_down`]s, so
//! every menu looks alike without its code saying anything.

use egui::{
    Align2, Button, Color32, ComboBox, Context, CornerRadius, FontId, Id, InnerResponse, Margin, RichText, Shadow, Stroke, Theme, Ui, UiKind, Vec2, Visuals,
    class::HasClasses as _,
    containers::menu::SubMenuButton,
    theme::{DefaultStyle, StyleProvider},
    widget_style::{ButtonStyle, SeparatorStyle, StyleArgs, TextEditStyle, WidgetState},
};

use crate::icons;

/// Marks a [`drop_down`], so that it's drawn as a field and not as a button.
const DROP_DOWN: &str = "okami::drop_down";
/// A row's height, without the gap between rows.
const ROW: f32 = 21.0;
/// The narrowest a menu's rows get.
const NARROWEST: f32 = 120.0;

/// The colours of VS Code's own themes (Dark Modern and Light Modern).
struct Colors {
    menu: Color32,
    border: Color32,
    /// The row under the pointer, and the edge of an open drop-down.
    accent: Color32,
    on_accent: Color32,
    /// The row that is the current choice.
    chosen: Color32,
    field: Color32,
    field_edge: Color32,
    shadow: Color32,
}

impl Colors {
    fn of(visuals: &Visuals) -> Self {
        let gray = Color32::from_gray;
        if visuals.dark_mode {
            Self {
                menu: gray(0x1f),
                border: gray(0x45),
                accent: Color32::from_rgb(0x00, 0x78, 0xd4),
                on_accent: Color32::WHITE,
                chosen: gray(0x37),
                field: gray(0x31),
                field_edge: gray(0x3c),
                shadow: Color32::from_black_alpha(0x5c),
            }
        } else {
            Self {
                menu: Color32::WHITE,
                border: gray(0xce),
                accent: Color32::from_rgb(0x00, 0x5f, 0xb8),
                on_accent: Color32::WHITE,
                chosen: gray(0xe8),
                field: Color32::WHITE,
                field_edge: gray(0xce),
                shadow: Color32::from_black_alpha(0x29),
            }
        }
    }
}

/// Make every menu and drop-down of `ctx` look so. Cheap to call every frame.
pub(crate) fn install(ctx: &Context) {
    let done = Id::unique("okami menus");
    if ctx.data_mut(|data| std::mem::replace(data.get_temp_mut_or_default::<bool>(done), true)) {
        return;
    }
    ctx.add_widget_theme::<ButtonStyle>(MenuLook);
    ctx.add_widget_theme::<SeparatorStyle>(MenuLook);
    ctx.add_widget_theme::<TextEditStyle>(MenuLook);
    for theme in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(theme, |style| {
            let colors = Colors::of(&style.visuals);
            style.visuals.window_fill = colors.menu;
            style.visuals.window_stroke = Stroke::new(1.0, colors.border);
            style.visuals.menu_corner_radius = CornerRadius::same(5);
            style.visuals.popup_shadow = Shadow { offset: [0, 2], blur: 8, spread: 0, color: colors.shadow };
            style.spacing.menu_margin = Margin::same(4);
            style.spacing.combo_height = 320.0;
        });
    }
}

/// VS Code's blue, for what's chosen or the main button, and the colour of
/// text on it.
pub fn accent(visuals: &Visuals) -> (Color32, Color32) {
    let colors = Colors::of(visuals);
    (colors.accent, colors.on_accent)
}

/// A drop-down to pick one of a few things: a [`ComboBox`] that looks like
/// VS Code's.
pub fn drop_down(id_salt: impl egui::AsIdSalt) -> ComboBox<'static> {
    ComboBox::from_id_salt(id_salt).with_class(DROP_DOWN).icon(|ui, rect, visuals, _open| {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icons::CHEVRON_DOWN, FontId::proportional(13.0), visuals.text_color());
    })
}

/// In a menu, a row opening another at its side.
pub fn submenu<R>(ui: &mut Ui, text: impl Into<String>, contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>> {
    let button = Button::new(text.into()).right_text(RichText::new(icons::CHEVRON_RIGHT));
    let (response, inner) = SubMenuButton::from_button(button).ui(ui, contents);
    InnerResponse::new(inner.map(|i| i.inner), response)
}

struct MenuLook;

fn in_menu(args: &StyleArgs<'_>) -> bool {
    args.stack.contained_in(UiKind::Menu)
}

impl StyleProvider<ButtonStyle> for MenuLook {
    fn style(&mut self, args: &StyleArgs<'_>) -> ButtonStyle {
        let mut look: ButtonStyle = DefaultStyle.style(args);
        let colors = Colors::of(&args.style.visuals);
        let pointed = matches!(args.state, WidgetState::Hovered | WidgetState::Active);
        let layout = &mut look.atom_layout;
        if args.classes.has_class(DROP_DOWN) {
            let edge = if args.classes.has_class(&ComboBox::CLASS_OPEN) {
                colors.accent
            } else if pointed {
                args.style.visuals.weak_text_color()
            } else {
                colors.field_edge
            };
            layout.frame.fill = colors.field;
            layout.frame.corner_radius = CornerRadius::same(4);
            layout.frame.stroke = Stroke::new(1.0, edge);
            // (The edge is part of its size.)
            layout.frame.inner_margin = Margin::symmetric(7, 1);
            layout.frame.outer_margin = Margin::ZERO;
            return look;
        }
        // An icon in a menu that asked for no frame keeps to that.
        if !in_menu(args) || args.classes.has_class(&Button::CLASS_NO_FRAME) {
            return look;
        }
        // Side by side (Get and Set after a variable's name, a number to drag)
        // they're small buttons, and not the menu's rows.
        if !args.stack.layout_direction.is_vertical() {
            let widgets = &args.style.visuals.widgets;
            layout.frame.fill = if pointed { widgets.hovered.weak_bg_fill } else { colors.field };
            layout.frame.stroke = Stroke::new(1.0, colors.field_edge);
            layout.frame.corner_radius = CornerRadius::same(3);
            layout.frame.inner_margin = Margin::symmetric(6, 1);
            layout.frame.outer_margin = Margin::ZERO;
            return look;
        }
        // (egui says that a row's own menu is open only by these colours.)
        let widgets = &args.style.visuals.widgets;
        let open = args.state == WidgetState::Inactive && widgets.inactive == widgets.open;
        let (fill, text) = if pointed || open {
            (colors.accent, colors.on_accent)
        } else if args.classes.has_class(&Button::CLASS_SELECTED) {
            (colors.chosen, args.style.visuals.strong_text_color())
        } else {
            (Color32::TRANSPARENT, layout.text_style.color)
        };
        layout.frame.fill = fill;
        layout.frame.stroke = Stroke::NONE;
        layout.frame.corner_radius = CornerRadius::same(3);
        layout.frame.inner_margin = Margin::symmetric(10, 1);
        layout.frame.outer_margin = Margin::ZERO;
        layout.text_style.color = text;
        layout.min_size = Vec2::new(NARROWEST, ROW);
        look
    }
}

/// A field to type in, in a menu: egui takes its edge and its room away there.
impl StyleProvider<TextEditStyle> for MenuLook {
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let mut look: TextEditStyle = DefaultStyle.style(args);
        if in_menu(args) {
            let colors = Colors::of(&args.style.visuals);
            let edge = if args.state == WidgetState::Active { colors.accent } else { colors.field_edge };
            let frame = &mut look.atom_layout.frame;
            frame.fill = colors.field;
            frame.stroke = Stroke::new(1.0, edge);
            frame.corner_radius = CornerRadius::same(3);
            frame.inner_margin = Margin::symmetric(6, 2);
            frame.outer_margin = Margin::ZERO;
        }
        look
    }
}

impl StyleProvider<SeparatorStyle> for MenuLook {
    fn style(&mut self, args: &StyleArgs<'_>) -> SeparatorStyle {
        let mut look: SeparatorStyle = DefaultStyle.style(args);
        if in_menu(args) {
            look.spacing = 3.0;
            look.stroke = Stroke::new(1.0, Colors::of(&args.style.visuals).border);
        }
        look
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row in a menu lights up whole under the pointer; a button outside one doesn't.
    #[test]
    fn a_menus_row_under_the_pointer_is_lit() {
        let ctx = Context::default();
        icons::install(&ctx);
        let accent = Colors::of(&ctx.style_of(Theme::Dark).visuals).accent;
        let mut at = egui::Pos2::ZERO;
        let mut lit = |menu: bool| {
            let mut drawn = false;
            for _ in 0..4 {
                let input = egui::RawInput { events: vec![egui::Event::PointerMoved(at)], ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    ui.ctx().set_theme(Theme::Dark);
                    let kind = if menu { UiKind::Menu } else { UiKind::Frame };
                    ui.scope_builder(egui::UiBuilder::new().ui_stack_info(egui::UiStackInfo::new(kind)), |ui| {
                        at = ui.button("Delete").rect.center();
                    });
                });
                output.textures_delta.clear();
                drawn = output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == accent));
            }
            drawn
        };
        assert!(lit(true));
        assert!(!lit(false));
    }
}
