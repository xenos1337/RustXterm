//! Building blocks of the dialogs (see DESIGN.md): flat `BG_ELEVATED` cards,
//! hairline separators, small uppercase section titles, compact 26px controls.
//! Hover and press colours fade (`motion::FAST`); the tab underline slides.

use egui::text::{LayoutJob, TextFormat};
use egui::{
    vec2, Align, Button, Color32, CornerRadius, FontFamily, FontId, Id, Layout, Rect, Response, RichText, Sense,
    Stroke, Style, TextStyle, Ui,
};

use crate::{motion, theme};

/// Height of buttons and inputs.
pub const CONTROL_HEIGHT: f32 = theme::BUTTON_H;
/// Height of the dialog tabs and icon buttons.
pub const TAB_HEIGHT: f32 = theme::ICON_BUTTON_H;
const FOOTER_HEIGHT: f32 = CONTROL_HEIGHT;
const BUTTON_MIN_WIDTH: f32 = 80.0;

/// Widget styling of dialogs.
pub fn apply_dialog_style(style: &mut Style) {
    style.text_styles = [
        (TextStyle::Small, FontId::new(theme::FONT_SMALL, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(theme::FONT_BODY, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(theme::FONT_BODY, FontFamily::Proportional)),
        (TextStyle::Heading, FontId::new(15.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(theme::FONT_BODY, FontFamily::Monospace)),
    ]
    .into();
    let v = &mut style.visuals;
    v.panel_fill = theme::BG_ELEVATED();
    v.window_fill = theme::BG_ELEVATED();
    v.extreme_bg_color = theme::INPUT_BG();
    v.text_edit_bg_color = Some(theme::INPUT_BG());
    v.selection.bg_fill = theme::selection_fill();
    v.selection.stroke = Stroke::new(1.0, theme::ACCENT());
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, theme::BORDER());
    w.noninteractive.fg_stroke = Stroke::new(1.0, theme::TEXT());
    w.inactive.bg_fill = theme::INPUT_BG();
    w.inactive.weak_bg_fill = theme::BG_ELEVATED();
    w.inactive.bg_stroke = Stroke::new(1.0, theme::BORDER());
    w.inactive.fg_stroke = Stroke::new(1.0, theme::TEXT());
    w.hovered.bg_fill = theme::BG_HOVER();
    w.hovered.weak_bg_fill = theme::BG_HOVER();
    w.hovered.bg_stroke = Stroke::new(1.0, theme::BORDER_HOVER());
    w.hovered.fg_stroke = Stroke::new(1.0, theme::TEXT());
    w.active.bg_fill = theme::BG_ACTIVE();
    w.active.weak_bg_fill = theme::BG_ACTIVE();
    w.active.bg_stroke = Stroke::new(1.0, theme::ACCENT());
    w.active.fg_stroke = Stroke::new(1.0, theme::TEXT());
    w.open.bg_fill = theme::BG_HOVER();
    w.open.weak_bg_fill = theme::BG_HOVER();
    w.open.bg_stroke = Stroke::new(1.0, theme::BORDER());
    for wv in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        wv.corner_radius = CornerRadius::same(theme::RADIUS_CONTROL);
        wv.expansion = 0.0;
    }
    style.spacing.interact_size.y = CONTROL_HEIGHT;
    style.spacing.button_padding = vec2(10.0, 3.0);
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.icon_width = 14.0;
    style.spacing.icon_width_inner = 8.0;
}

/// How hovered / pressed the button-like widget `id` is, each fading 0..1
/// (`motion::FAST`). Uses last frame's pointer state, so call it before drawing.
#[derive(Clone, Copy)]
pub struct PointerFade {
    hover: f32,
    press: f32,
}

impl PointerFade {
    pub fn of(ui: &Ui, id: Id) -> Self {
        let ctx = ui.ctx();
        let response = ctx.read_response(id);
        let hovered = response.as_ref().is_some_and(|r| r.hovered());
        let pressed = response.as_ref().is_some_and(|r| r.is_pointer_button_down_on());
        PointerFade {
            hover: motion::toggle(ctx, id.with("hover-fade"), hovered, motion::FAST),
            press: motion::toggle(ctx, id.with("press-fade"), pressed, motion::FAST),
        }
    }

    /// The colour for the current state.
    pub fn color(self, idle: Color32, hovered: Color32, pressed: Color32) -> Color32 {
        motion::mix(motion::mix(idle, hovered, self.hover), pressed, self.press)
    }
}

/// A small uppercase section title in `TEXT_MUTED`.
pub fn section_title(ui: &mut Ui, title: &str) {
    let mut job = LayoutJob::default();
    job.append(
        &title.to_uppercase(),
        0.0,
        TextFormat {
            font_id: FontId::proportional(theme::FONT_SECTION),
            color: theme::TEXT_MUTED(),
            extra_letter_spacing: 0.7,
            ..Default::default()
        },
    );
    ui.label(job);
}

/// A 1px `BORDER` line across the dialog, with 8px of space above and below.
pub fn hairline(ui: &mut Ui) {
    let spacing = ui.spacing().item_spacing.y;
    ui.add_space(8.0 - spacing);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, theme::BORDER()));
    ui.add_space(8.0 - spacing);
}

/// A row of pill tabs: the active one is `BG_ACTIVE`, with an accent underline
/// that slides to the newly selected tab.
pub fn tab_strip<T: PartialEq + Copy>(ui: &mut Ui, current: &mut T, tabs: &[(T, String)]) {
    let strip = ui.scope_id().with("tab-strip");
    let mut selected_rect = None;
    let response = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (i, (tab, label)) in tabs.iter().enumerate() {
            let selected = *current == *tab;
            let response = tab_button(ui, strip.with(i), label, selected);
            if response.clicked() {
                *current = *tab;
            }
            if selected {
                selected_rect = Some(response.rect);
            }
        }
    });
    if let Some(rect) = selected_rect {
        let ctx = ui.ctx();
        let left = motion::follow(ctx, strip.with("underline-left"), rect.left() + 10.0, motion::NORMAL);
        let right = motion::follow(ctx, strip.with("underline-right"), rect.right() - 10.0, motion::NORMAL);
        let bottom = response.response.rect.bottom();
        let underline = Rect::from_min_max(egui::pos2(left, bottom - 2.0), egui::pos2(right, bottom));
        ui.painter().rect_filled(underline, CornerRadius::same(1), theme::ACCENT());
    }
}

fn tab_button(ui: &mut Ui, id: Id, label: &str, selected: bool) -> Response {
    let ctx = ui.ctx().clone();
    let hovered = ctx.read_response(id).is_some_and(|r| r.hovered());
    let hover_fill = motion::fade_color(&ctx, id.with("hover"), hovered, Color32::TRANSPARENT, theme::BG_HOVER());
    let fill = motion::fade_color(&ctx, id.with("selected"), selected, hover_fill, theme::BG_ACTIVE());
    let text = motion::fade_color(&ctx, id.with("text"), selected || hovered, theme::TEXT_DIM(), theme::TEXT());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(theme::FONT_BODY), text);
    let size = vec2(galley.size().x + 20.0, TAB_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let response = ui.interact(rect, id, Sense::click());
    ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_TAB), fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, text);
    response
}

/// The page under a [`tab_strip`]: `height` tall, scrolling if needed.
pub fn tab_body<R>(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
        ui.set_height(height);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                add(ui)
            })
            .inner
    })
    .inner
}

/// Height of a [`tab_body`] that uses up the space left above the [`footer`].
pub fn tab_body_height(ui: &Ui) -> f32 {
    let spacing = ui.spacing().item_spacing.y;
    // The footer, its hairline and the gaps around them.
    let chrome = FOOTER_HEIGHT + 17.0 + 2.0 * spacing;
    (ui.available_height() - chrome).max(96.0)
}

/// The button row at the bottom of a dialog, under a hairline and filled from
/// the right: add the rightmost button (Cancel) first.
pub fn footer<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    hairline(ui);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), FOOTER_HEIGHT),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            add(ui)
        },
    )
    .inner
}

/// A filled button whose colour brightens on hover and dims while pressed.
fn filled_button(ui: &mut Ui, label: &str, base: Color32) -> Response {
    let fade = PointerFade::of(ui, ui.next_auto_id());
    let fill = fade.color(base, theme::hover_tint(base), theme::press_tint(base));
    ui.add(
        Button::new(RichText::new(label).color(theme::ON_ACCENT()).strong())
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(theme::RADIUS_CONTROL)
            .min_size(vec2(BUTTON_MIN_WIDTH, CONTROL_HEIGHT)),
    )
}

/// The default action: `ACCENT` fill with dark text.
pub fn primary_button(ui: &mut Ui, label: &str) -> Response {
    filled_button(ui, label, theme::ACCENT())
}

/// A destructive default action (delete, exit): `BAD` fill with dark text.
pub fn danger_button(ui: &mut Ui, label: &str) -> Response {
    filled_button(ui, label, theme::BAD())
}

/// Any other action: `BG_ELEVATED` fill with a hairline border.
pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    let fade = PointerFade::of(ui, ui.next_auto_id());
    let fill = fade.color(theme::BG_ELEVATED(), theme::BG_HOVER(), theme::BG_ACTIVE());
    let border = fade.color(theme::BORDER(), theme::TEXT_MUTED(), theme::TEXT_MUTED());
    ui.add(
        Button::new(RichText::new(label).color(theme::TEXT()))
            .fill(fill)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(theme::RADIUS_CONTROL)
            .min_size(vec2(BUTTON_MIN_WIDTH, CONTROL_HEIGHT)),
    )
}

pub fn cancel_button(ui: &mut Ui) -> Response {
    secondary_button(ui, "Cancel")
}

/// The ghost close (X) button of a dialog's title row.
pub fn close_button(ui: &mut Ui) -> Response {
    let id = ui.scope_id().with("dialog-close");
    let fade = PointerFade::of(ui, id);
    let fill = fade.color(Color32::TRANSPARENT, theme::BG_HOVER(), theme::BG_ACTIVE());
    let icon_color = fade.color(theme::TEXT_DIM(), theme::TEXT(), theme::TEXT());
    let (rect, _) = ui.allocate_exact_size(vec2(TAB_HEIGHT, TAB_HEIGHT), Sense::hover());
    let response = ui.interact(rect, id, Sense::click()).on_hover_text("Close");
    ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_CONTROL), fill);
    let icon = Rect::from_center_size(rect.center(), egui::Vec2::splat(theme::ICON_SMALL));
    crate::icons::paint_tinted(ui.painter(), crate::icons::Icon::Close, icon, icon_color);
    response
}
