//! The form controls used everywhere: checkbox, switch,
//! radio, segmented control, text input, combo box, slider and numeric field.
//!
//! All of them read the theme tokens at draw time (so they follow light and dark
//! themes), use the compact sizes (26px inputs, 14px marks) and animate state
//! changes with [`crate::motion`] (hover/press fades, sliding knobs, rotating
//! chevrons). Disabled controls are drawn by a disabled `Ui` (40% opacity).

use std::hash::Hash;
use std::ops::RangeInclusive;
use std::sync::Arc;

use egui::emath::Numeric;
use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Frame, Galley, Id, InnerResponse, Key, Margin, Modifiers,
    Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, TextEdit, TextStyle, Ui, Widget, WidgetInfo, WidgetText,
};

use crate::{motion, theme};

/// Side of checkbox and radio marks.
const MARK: f32 = 14.0;
const LABEL_GAP: f32 = 8.0;
/// Minimum height of a checkbox / radio / switch row.
const ROW: f32 = 22.0;
const SWITCH_W: f32 = 28.0;
const SWITCH_H: f32 = 16.0;
const KNOB: f32 = 12.0;
/// Horizontal padding inside inputs.
const PAD_X: f32 = 8.0;

// ---- shared helpers -----------------------------------------------------------

/// Hover / focus / active progress of a control, each eased 0..1.
struct Fades {
    hover: f32,
    /// Checked, selected, open or focused, depending on the control.
    on: f32,
}

fn fades(ui: &Ui, id: Id, hovered: bool, on: bool, on_time: f32) -> Fades {
    let ctx = ui.ctx();
    Fades {
        hover: motion::toggle(ctx, id.with("kit-hover"), hovered, motion::FAST),
        on: motion::toggle(ctx, id.with("kit-on"), on, on_time),
    }
}

fn label_galley(ui: &Ui, text: WidgetText, wrap_width: f32) -> Arc<Galley> {
    text.into_galley(ui, None, wrap_width.max(24.0), TextStyle::Body)
}

/// Lay out a mark (`mark_w` wide) followed by an optional label; returns the
/// row rect, the response and the label galley.
fn mark_row(ui: &mut Ui, mark_w: f32, text: WidgetText, sense: Sense) -> (Rect, Response, Option<Arc<Galley>>) {
    let galley = (!text.is_empty()).then(|| label_galley(ui, text, ui.available_width() - mark_w - LABEL_GAP));
    let width = mark_w + galley.as_ref().map_or(0.0, |g| LABEL_GAP + g.size().x);
    let row = row_height(ui);
    let height = galley.as_ref().map_or(row, |g| g.size().y.max(row));
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
    (rect, response, galley)
}

/// Row height of marks: 22px, less in tight places (small `interact_size`).
fn row_height(ui: &Ui) -> f32 {
    ui.spacing().interact_size.y.clamp(MARK + 2.0, ROW)
}

/// Center of the mark: vertically centred on the first text line.
fn mark_center(rect: Rect, mark_w: f32, galley: Option<&Arc<Galley>>) -> egui::Pos2 {
    let y = if galley.is_some_and(|g| g.rows.len() > 1) { rect.top() + ROW / 2.0 } else { rect.center().y };
    pos2(rect.left() + mark_w / 2.0, y)
}

fn paint_label(ui: &Ui, rect: Rect, mark_w: f32, galley: Option<Arc<Galley>>) {
    if let Some(g) = galley {
        let y = if g.rows.len() > 1 { rect.top() + (ROW - g.rows[0].height()).max(0.0) / 2.0 } else { rect.center().y - g.size().y / 2.0 };
        ui.painter().galley(pos2(rect.left() + mark_w + LABEL_GAP, y), g, theme::TEXT());
    }
}

/// Keyboard focus ring around `rect`.
fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: f32) {
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect.expand(2.0), radius + 2.0, Stroke::new(1.0, theme::ACCENT()), StrokeKind::Outside);
    }
}

/// A crisp check mark inside `rect` (its 14px box), drawn in `color`.
fn paint_tick(ui: &Ui, rect: Rect, color: Color32) {
    let at = |x: f32, y: f32| rect.min + vec2(x * rect.width(), y * rect.height());
    let points = vec![at(0.25, 0.53), at(0.43, 0.70), at(0.76, 0.33)];
    ui.painter().add(Shape::line(points, Stroke::new(1.75, color)));
}

// ---- checkbox, switch, radio ------------------------------------------------------

/// A 14px rounded checkbox with a clickable label. Checked = accent fill and tick
/// (both fade in); Space toggles it when focused.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, text: impl Into<WidgetText>) -> Response {
    let text: WidgetText = text.into();
    let label = text.text().to_owned();
    let (rect, mut response, galley) = mark_row(ui, MARK, text, Sense::click());
    if response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    let value = *checked;
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, value, &label));
    if ui.is_rect_visible(rect) {
        let f = fades(ui, response.id, response.hovered(), value, motion::FAST);
        let mark = Rect::from_center_size(mark_center(rect, MARK, galley.as_ref()), egui::Vec2::splat(MARK));
        let border = motion::mix(motion::mix(theme::TEXT_MUTED(), theme::TEXT_DIM(), f.hover), theme::ACCENT(), f.on);
        let fill = motion::mix(theme::INPUT_BG(), theme::ACCENT(), f.on);
        ui.painter().rect(mark, 4.0, fill, Stroke::new(1.0, border), StrokeKind::Inside);
        if f.on > 0.0 {
            paint_tick(ui, mark, theme::ON_ACCENT().gamma_multiply(f.on));
        }
        focus_ring(ui, &response, mark, 4.0);
        paint_label(ui, rect, MARK, galley);
    }
    response
}

/// Horizontal knob centre of a switch whose track starts at `left`, at progress `t`.
fn switch_knob_x(left: f32, t: f32) -> f32 {
    let travel = SWITCH_W - 4.0 - KNOB;
    left + 2.0 + KNOB / 2.0 + travel * t.clamp(0.0, 1.0)
}

/// A 28×16 on/off switch with a clickable label; the knob slides (`motion::follow`).
/// Used for "enable X" preferences in the Settings dialog.
pub fn switch(ui: &mut Ui, on: &mut bool, text: impl Into<WidgetText>) -> Response {
    let text: WidgetText = text.into();
    let label = text.text().to_owned();
    let (rect, mut response, galley) = mark_row(ui, SWITCH_W, text, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    let value = *on;
    response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, value, &label));
    if ui.is_rect_visible(rect) {
        let f = fades(ui, response.id, response.hovered(), value, motion::NORMAL);
        let t = motion::follow(ui.ctx(), response.id.with("knob"), if value { 1.0 } else { 0.0 }, motion::NORMAL);
        let center = mark_center(rect, SWITCH_W, galley.as_ref());
        let track = Rect::from_center_size(center, vec2(SWITCH_W, SWITCH_H));
        let off = motion::mix(theme::BORDER_HOVER(), theme::TEXT_MUTED(), f.hover * 0.6);
        let fill = motion::mix(off, theme::ACCENT(), f.on);
        let painter = ui.painter();
        painter.rect_filled(track, SWITCH_H / 2.0, fill);
        let knob = pos2(switch_knob_x(track.left(), t), track.center().y);
        painter.circle_filled(knob, KNOB / 2.0, theme::KNOB());
        focus_ring(ui, &response, track, SWITCH_H / 2.0);
        paint_label(ui, rect, SWITCH_W, galley);
    }
    response
}

/// A 14px radio button; the accent dot fades and grows in when selected.
pub fn radio(ui: &mut Ui, selected: bool, text: impl Into<WidgetText>) -> Response {
    let text: WidgetText = text.into();
    let label = text.text().to_owned();
    let (rect, response, galley) = mark_row(ui, MARK, text, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, selected, &label));
    if ui.is_rect_visible(rect) {
        let f = fades(ui, response.id, response.hovered(), selected, motion::FAST);
        let c = mark_center(rect, MARK, galley.as_ref());
        let border = motion::mix(motion::mix(theme::TEXT_MUTED(), theme::TEXT_DIM(), f.hover), theme::ACCENT(), f.on);
        let painter = ui.painter();
        painter.circle(c, MARK / 2.0 - 0.5, theme::INPUT_BG(), Stroke::new(1.0, border));
        if f.on > 0.0 {
            painter.circle_filled(c, 3.5 * (0.6 + 0.4 * f.on), theme::ACCENT().gamma_multiply(f.on));
        }
        focus_ring(ui, &response, Rect::from_center_size(c, egui::Vec2::splat(MARK)), MARK / 2.0);
        paint_label(ui, rect, MARK, galley);
    }
    response
}

/// A radio button that selects `value` in `current`.
pub fn radio_value<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: impl Into<WidgetText>) -> Response {
    let mut response = radio(ui, *current == value, text);
    if response.clicked() && *current != value {
        *current = value;
        response.mark_changed();
    }
    response
}

/// A row of mutually exclusive options in an input-styled pill; the selected
/// segment's fill slides between options.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, id_salt: impl Hash + std::fmt::Debug, current: &mut T, options: &[(T, &str)]) -> Response {
    let id = ui.make_persistent_id(id_salt);
    let font = FontId::proportional(theme::FONT_BODY);
    let galleys: Vec<Arc<Galley>> = options
        .iter()
        .map(|(_, label)| ui.painter().layout_no_wrap((*label).to_owned(), font.clone(), theme::TEXT()))
        .collect();
    let widths: Vec<f32> = galleys.iter().map(|g| (g.size().x + 20.0).max(44.0)).collect();
    let total = widths.iter().sum::<f32>() + 4.0;
    let (rect, mut response) = ui.allocate_exact_size(vec2(total, theme::BUTTON_H), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(rect, theme::RADIUS_CONTROL, theme::INPUT_BG(), Stroke::new(1.0, theme::BORDER()), StrokeKind::Inside);
    let mut x = rect.left() + 2.0;
    let mut segments = Vec::with_capacity(options.len());
    for w in &widths {
        segments.push(Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(*w, rect.height() - 4.0)));
        x += w;
    }
    if let Some(sel) = options.iter().position(|(v, _)| v == current) {
        let target = segments[sel];
        let left = motion::follow(ui.ctx(), id.with("seg-x"), target.left(), motion::NORMAL);
        let width = motion::follow(ui.ctx(), id.with("seg-w"), target.width(), motion::NORMAL);
        let pill = Rect::from_min_size(pos2(left, target.top()), vec2(width, target.height()));
        painter.rect_filled(pill, (theme::RADIUS_CONTROL - 2) as f32, theme::BG_ACTIVE());
    }
    for (i, ((value, label), galley)) in options.iter().zip(galleys).enumerate() {
        let seg = segments[i];
        let r = ui.interact(seg, id.with(i), Sense::click());
        let selected = value == current;
        let f = fades(ui, r.id, r.hovered(), selected, motion::NORMAL);
        let color = motion::mix(motion::mix(theme::TEXT_DIM(), theme::TEXT(), f.hover), theme::TEXT(), f.on);
        painter.galley(seg.center() - galley.size() / 2.0, galley, color);
        let enabled = ui.is_enabled();
        r.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, selected, *label));
        focus_ring(ui, &r, seg, 4.0);
        if r.clicked() && !selected {
            *current = *value;
            response.mark_changed();
        }
    }
    response
}

// ---- text inputs ------------------------------------------------------------------

/// Fills the placeholder `slot` (reserved before the `TextEdit` was drawn, so the frame ends up
/// behind the text) with the input background and a border that fades to accent on focus.
fn paint_input_frame(ui: &Ui, slot: egui::layers::ShapeIdx, rect: Rect, id: Id, hovered: bool, focused: bool) {
    let f = fades(ui, id, hovered, focused, motion::FAST);
    let stroke = motion::mix(motion::mix(theme::BORDER(), theme::BORDER_HOVER(), f.hover), theme::ACCENT(), f.on);
    ui.painter().set(
        slot,
        egui::epaint::RectShape::new(
            rect,
            CornerRadius::same(theme::RADIUS_CONTROL),
            theme::INPUT_BG(),
            Stroke::new(1.0, stroke),
            StrokeKind::Inside,
        ),
    );
}

/// Shows `edit` in the kit's input frame. egui counts `margin` inside the edit's
/// `desired_width`, so that width is the whole field, padding included.
fn show_input(ui: &mut Ui, edit: TextEdit<'_>, margin: Margin) -> egui::text_edit::TextEditOutput {
    let slot = ui.painter().add(Shape::Noop);
    let output = edit.frame(Frame::NONE.inner_margin(margin)).min_size(vec2(0.0, theme::BUTTON_H)).show(ui);
    let r = &output.response.response;
    paint_input_frame(ui, slot, r.rect, r.id, r.hovered(), r.has_focus());
    output
}

fn input_margin() -> Margin {
    Margin::symmetric(PAD_X as i8, 4)
}

/// A single-line text input: 26px high, input fill, 1px border that turns
/// accent on focus (fading), 8px padding. Configure the `TextEdit` as usual
/// (hint text, width, password); its frame is replaced.
pub fn input(ui: &mut Ui, edit: TextEdit<'_>) -> Response {
    show_input(ui, edit, input_margin()).response.response
}

/// [`input`] for multi-line text.
pub fn input_multiline(ui: &mut Ui, edit: TextEdit<'_>) -> Response {
    show_input(ui, edit, Margin::symmetric(PAD_X as i8, 5)).response.response
}

/// [`input`] returning the full `TextEditOutput` (cursor, galley).
pub fn input_output(ui: &mut Ui, edit: TextEdit<'_>) -> egui::text_edit::TextEditOutput {
    show_input(ui, edit, input_margin())
}

// ---- combo box --------------------------------------------------------------------

/// An input-styled drop-down with a small chevron that turns while it is open;
/// its list is styled like the menus. Fill it with [`combo_value`] / [`combo_item`].
pub struct ComboBox {
    id_salt: Id,
    selected_text: WidgetText,
    /// Width of the closed field in points; `None` uses 180.
    width: Option<f32>,
}

impl ComboBox {
    /// A combo box identified by `id_salt` (combined with the parent `Ui`'s id, like egui's).
    pub fn from_id_salt(id_salt: impl Hash + std::fmt::Debug) -> Self {
        ComboBox {
            id_salt: Id::unique(id_salt),
            selected_text: WidgetText::default(),
            width: None,
        }
    }

    /// Text shown in the closed field, normally the current choice; truncated to fit.
    pub fn selected_text(mut self, text: impl Into<WidgetText>) -> Self {
        self.selected_text = text.into();
        self
    }

    /// Width of the closed field in points (default 180). The list is at least 160 wide.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Draws the field and, while it is open, the list filled by `add_contents` (scrolls past
    /// 320 points). The inner value is `Some` only on frames where the list is open.
    pub fn show_ui<R>(self, ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>> {
        let id = ui.make_persistent_id(self.id_salt);
        let width = self.width.unwrap_or(180.0).max(28.0);
        let (rect, _) = ui.allocate_exact_size(vec2(width, theme::BUTTON_H), Sense::hover());
        let response = ui.interact(rect, id, Sense::click());
        let popup_id = id.with("popup");
        let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
        let text = self.selected_text.text().to_owned();
        response.widget_info(|| WidgetInfo::labeled(Role::ComboBox, ui.is_enabled(), &text));

        if ui.is_rect_visible(rect) {
            let f = fades(ui, id, response.hovered(), open || response.has_focus(), motion::FAST);
            let stroke = motion::mix(motion::mix(theme::BORDER(), theme::BORDER_HOVER(), f.hover), theme::ACCENT(), f.on);
            let painter = ui.painter();
            painter.rect(rect, theme::RADIUS_CONTROL, theme::INPUT_BG(), Stroke::new(1.0, stroke), StrokeKind::Inside);
            let chevron_center = pos2(rect.right() - 13.0, rect.center().y);
            if !self.selected_text.is_empty() {
                let mut job = egui::text::LayoutJob::simple_singleline(text.clone(), FontId::proportional(theme::FONT_BODY), theme::TEXT());
                job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - PAD_X - 26.0).max(8.0));
                let galley = painter.layout_job(job);
                painter.galley(pos2(rect.left() + PAD_X, rect.center().y - galley.size().y / 2.0), galley, theme::TEXT());
            }
            let turn = motion::follow(ui.ctx(), id.with("chevron"), if open { 1.0 } else { 0.0 }, motion::NORMAL);
            paint_chevron_down(painter, chevron_center, turn, motion::mix(theme::TEXT_DIM(), theme::TEXT(), f.hover));
        }

        let inner = egui::Popup::menu(&response)
            .id(popup_id)
            .gap(4.0)
            .width(width.max(160.0))
            .show(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        ui.set_min_width(width.max(160.0) - 8.0);
                        add_contents(ui)
                    })
                    .inner
            })
            .map(|r| r.inner);
        InnerResponse::new(inner, response)
    }
}

/// While a popup (combo list, menu) is open, the mouse wheel only scrolls the popup
/// itself: anything under it would move the popup's anchor, and the popup with it,
/// off its field. Call at the start of each frame, before any UI reads the wheel.
pub fn hold_scroll_under_popups(ctx: &egui::Context) {
    if !egui::Popup::is_any_open(ctx) {
        return;
    }
    let over_popup = ctx
        .pointer_hover_pos()
        .and_then(|pos| ctx.layer_id_at(pos))
        .is_some_and(|layer| layer.order == egui::Order::Foreground && egui::Popup::is_id_open(ctx, layer.id));
    if !over_popup {
        ctx.input_mut(|i| {
            i.smooth_scroll_delta = egui::Vec2::ZERO;
            i.events.retain(|e| !matches!(e, egui::Event::MouseWheel { .. }));
        });
    }
}

/// A 1.5px chevron pointing down, turned by `turn` × 180°.
fn paint_chevron_down(painter: &egui::Painter, center: egui::Pos2, turn: f32, color: Color32) {
    let (sin, cos) = (turn * std::f32::consts::PI).sin_cos();
    let rot = |x: f32, y: f32| center + vec2(x * cos - y * sin, x * sin + y * cos);
    let points = vec![rot(-3.5, -1.5), rot(0.0, 2.0), rot(3.5, -1.5)];
    painter.add(Shape::line(points, Stroke::new(1.5, color)));
}

/// A 24px row of a combo box list (or any list popup): hover fill fades in, the
/// selected row has an accent tick.
pub fn combo_item(ui: &mut Ui, selected: bool, text: impl Into<WidgetText>) -> Response {
    let text: WidgetText = text.into();
    let label = text.text().to_owned();
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Body);
    let width = PAD_X + MARK + 6.0 + galley.size().x + PAD_X;
    let response = ui.allocate_response(vec2(width, theme::ROW_H), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::ListBoxOption, enabled, selected, &label));
    let rect = response.rect;
    if ui.is_rect_visible(rect) {
        let f = fades(ui, response.id, response.hovered() || response.has_focus(), selected, motion::FAST);
        let painter = ui.painter();
        let fill = motion::mix(Color32::TRANSPARENT, theme::BG_HOVER(), f.hover);
        if fill.a() > 0 {
            painter.rect_filled(rect, 4.0, fill);
        }
        if f.on > 0.0 {
            let mark = Rect::from_center_size(pos2(rect.left() + PAD_X + MARK / 2.0, rect.center().y), egui::Vec2::splat(MARK));
            paint_tick(ui, mark, theme::ACCENT().gamma_multiply(f.on));
        }
        let color = if selected { theme::TEXT() } else { motion::mix(theme::TEXT_DIM(), theme::TEXT(), f.hover.max(0.6)) };
        painter.galley(pos2(rect.left() + PAD_X + MARK + 6.0, rect.center().y - galley.size().y / 2.0), galley, color);
    }
    response
}

/// A [`combo_item`] that selects `value` in `current`.
pub fn combo_value<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: impl Into<WidgetText>) -> Response {
    let mut response = combo_item(ui, *current == value, text);
    if response.clicked() && *current != value {
        *current = value;
        response.mark_changed();
    }
    response
}

// ---- numeric field ------------------------------------------------------------------

/// Number of decimals needed to show `step` (0 for whole steps).
fn decimals_for(step: f64) -> usize {
    if step <= 0.0 || step.fract() == 0.0 {
        return 0;
    }
    let mut d = 0;
    let mut s = step;
    while s.fract().abs() > 1e-9 && d < 4 {
        s *= 10.0;
        d += 1;
    }
    d
}

/// Round `value` to the nearest `min + k * step` (unchanged when `step` is 0) and clamp it.
fn snap(value: f64, step: f64, min: f64, max: f64) -> f64 {
    let v = if step > 0.0 { min + ((value - min) / step).round() * step } else { value };
    v.clamp(min, max)
}

/// Parse what was typed into a numeric field (accepts "," as decimal point and spaces).
fn parse_number(text: &str) -> Option<f64> {
    let cleaned: String = text.chars().filter(|c| !c.is_whitespace()).map(|c| if c == ',' { '.' } else { c }).collect();
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// An input-styled numeric field: right-aligned digits, an optional muted suffix,
/// ArrowUp / ArrowDown step the value; out-of-range input is clamped.
pub struct NumberInput<'a, T: Numeric> {
    value: &'a mut T,
    min: f64,
    max: f64,
    /// Arrow-key step.
    step: f64,
    suffix: String,
    /// Whole field width in points; 0 sizes it to fit the widest value plus the suffix.
    width: f32,
    /// Digits after the decimal point; `None` derives them from the type and `step`.
    decimals: Option<usize>,
}

impl<'a, T: Numeric> NumberInput<'a, T> {
    /// A field editing `value` over the full range of `T`, stepping by 1 (integers) or 0.1.
    pub fn new(value: &'a mut T) -> Self {
        NumberInput {
            value,
            min: T::MIN.to_f64(),
            max: T::MAX.to_f64(),
            step: if T::INTEGRAL { 1.0 } else { 0.1 },
            suffix: String::new(),
            width: 0.0,
            decimals: None,
        }
    }

    /// Allowed values; typed input is clamped into it.
    pub fn range<N: Numeric>(mut self, range: RangeInclusive<N>) -> Self {
        self.min = range.start().to_f64();
        self.max = range.end().to_f64();
        self
    }

    /// Step of the arrow keys (ignored when 0).
    pub fn speed(mut self, step: impl Into<f64>) -> Self {
        let step = step.into();
        if step > 0.0 {
            self.step = step;
        }
        self
    }

    /// Unit drawn in muted text inside the right edge (e.g. "px", "lines").
    pub fn suffix(mut self, suffix: impl Into<String>) -> Self {
        self.suffix = suffix.into();
        self
    }

    /// Fixed width of the whole field in points, padding and suffix included.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Digits shown after the decimal point.
    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = Some(decimals);
        self
    }
}

impl<T: Numeric> Widget for NumberInput<'_, T> {
    fn ui(self, ui: &mut Ui) -> Response {
        let decimals = self.decimals.unwrap_or(if T::INTEGRAL { 0 } else { decimals_for(self.step).max(1) });
        let format = |v: f64| format!("{v:.decimals$}");
        let id = ui.next_auto_id().with("number");
        let buffer_id = id.with("buffer");
        let focused = ui.memory(|m| m.has_focus(id));
        let mut text = if focused {
            ui.data(|d| d.get_temp::<String>(buffer_id)).unwrap_or_else(|| format(self.value.to_f64()))
        } else {
            format(self.value.to_f64())
        };
        let font = FontId::proportional(theme::FONT_BODY);
        let suffix_w = if self.suffix.is_empty() {
            0.0
        } else {
            ui.painter().layout_no_wrap(self.suffix.clone(), font.clone(), theme::TEXT_MUTED()).size().x + 4.0
        };
        let digits_w = ui.painter().layout_no_wrap(format(self.max.max(self.min.abs())), font, theme::TEXT()).size().x;
        let width = if self.width > 0.0 { self.width } else { (digits_w + suffix_w + 2.0 * PAD_X + 10.0).clamp(56.0, 220.0) };

        // Arrow keys step the value while focused.
        let mut stepped = 0.0;
        if focused {
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    stepped += 1.0;
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    stepped -= 1.0;
                }
            });
        }
        if stepped != 0.0 {
            let base = parse_number(&text).unwrap_or(self.value.to_f64());
            let v = snap(base + stepped * self.step, self.step, self.min, self.max);
            text = format(v);
        }

        let edit = TextEdit::singleline(&mut text).id(id).desired_width(width);
        let margin = Margin {
            left: PAD_X as i8,
            right: (PAD_X + suffix_w) as i8,
            top: 4,
            bottom: 4,
        };
        let output = show_input(ui, edit.align(Align2::RIGHT_CENTER), margin);
        let mut response = output.response.response;
        if !self.suffix.is_empty() {
            let pos = pos2(response.rect.right() - PAD_X - suffix_w + 4.0, response.rect.center().y);
            ui.painter().text(pos, Align2::LEFT_CENTER, &self.suffix, FontId::proportional(theme::FONT_BODY), theme::TEXT_MUTED());
        }

        let old = self.value.to_f64();
        if response.has_focus() {
            ui.data_mut(|d| d.insert_temp(buffer_id, text.clone()));
            if let Some(v) = parse_number(&text) {
                let v = v.clamp(self.min, self.max);
                if v != old {
                    *self.value = T::from_f64(v);
                }
            }
        } else {
            ui.data_mut(|d| d.remove::<String>(buffer_id));
        }
        if response.lost_focus() {
            // Snap what was typed into range.
            let v = parse_number(&text).map_or(old, |v| v.clamp(self.min, self.max));
            *self.value = T::from_f64(v);
        }
        if self.value.to_f64() != old {
            response.mark_changed();
        }
        response
    }
}

// ---- slider -------------------------------------------------------------------------

/// Horizontal position of a slider knob for `value` on a track spanning `track`.
fn slider_x(track: egui::Rangef, value: f64, min: f64, max: f64) -> f32 {
    let t = if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
    track.min + (track.max - track.min) * t as f32
}

/// A slider with a 4px track (accent up to the knob), a 12px accent knob with a
/// light ring that grows on hover / drag, and an input-styled value box.
pub struct Slider<'a, T: Numeric> {
    value: &'a mut T,
    min: f64,
    max: f64,
    /// Values snap to multiples of this above `min`; 0 means continuous.
    step: f64,
    /// Unit shown in the value box.
    suffix: String,
    /// Track width in points, excluding the value box.
    width: f32,
}

impl<'a, T: Numeric> Slider<'a, T> {
    /// A 160-point slider over `range`; integer types step by 1, floats are continuous.
    pub fn new<N: Numeric>(value: &'a mut T, range: RangeInclusive<N>) -> Self {
        Slider {
            value,
            min: range.start().to_f64(),
            max: range.end().to_f64(),
            step: if T::INTEGRAL { 1.0 } else { 0.0 },
            suffix: String::new(),
            width: 160.0,
        }
    }

    /// Snap dragged, arrowed and typed values to multiples of `step` (0 = continuous; the
    /// arrow keys then move by 1% of the range).
    pub fn step_by(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    /// Unit shown in the value box (e.g. "px").
    pub fn suffix(mut self, suffix: impl Into<String>) -> Self {
        self.suffix = suffix.into();
        self
    }

    /// Track width in points (default 160); the value box is added to its right.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
}

impl<T: Numeric> Widget for Slider<'_, T> {
    fn ui(self, ui: &mut Ui) -> Response {
        let Slider {
            value,
            min,
            max,
            step,
            suffix,
            width,
        } = self;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let id = ui.next_auto_id().with("kit-slider");
            let (rect, _) = ui.allocate_exact_size(vec2(width, theme::BUTTON_H), Sense::hover());
            let mut response = ui.interact(rect, id, Sense::click_and_drag());
            let track = egui::Rangef::new(rect.left() + 7.0, rect.right() - 7.0);
            let old = value.to_f64();
            let mut v = old;
            if let Some(p) = response.interact_pointer_pos()
                && (response.dragged() || response.clicked())
            {
                let t = ((p.x - track.min) / (track.max - track.min)).clamp(0.0, 1.0) as f64;
                v = snap(min + t * (max - min), step, min, max);
            }
            if response.has_focus() {
                let key_step = if step > 0.0 { step } else { (max - min) / 100.0 };
                ui.input_mut(|i| {
                    if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                        v = snap(v + key_step, step, min, max);
                    }
                    if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                        v = snap(v - key_step, step, min, max);
                    }
                });
            }
            if v != old {
                *value = T::from_f64(v);
                response.mark_changed();
            }
            response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), value.to_f64(), ""));
            if ui.is_rect_visible(rect) {
                let grow = motion::toggle(ui.ctx(), id.with("grow"), response.hovered() || response.dragged(), motion::FAST);
                let painter = ui.painter();
                let cy = rect.center().y;
                let x = slider_x(track, value.to_f64(), min, max);
                let rail = Rect::from_min_max(pos2(track.min, cy - 2.0), pos2(track.max, cy + 2.0));
                painter.rect_filled(rail, 2.0, theme::BORDER_HOVER());
                painter.rect_filled(Rect::from_min_max(rail.min, pos2(x, rail.max.y)), 2.0, theme::ACCENT());
                let radius = KNOB / 2.0 + grow;
                painter.circle(pos2(x, cy), radius, theme::ACCENT(), Stroke::new(2.0, theme::KNOB()));
                if response.has_focus() {
                    painter.circle_stroke(pos2(x, cy), radius + 3.0, Stroke::new(1.0, theme::ACCENT()));
                }
            }
            let decimals = if T::INTEGRAL { 0 } else { decimals_for(step).max(1) };
            let mut boxed = value.to_f64();
            let number = ui.add(
                NumberInput::new(&mut boxed)
                    .range(min..=max)
                    .speed(if step > 0.0 { step } else { 1.0 })
                    .decimals(decimals)
                    .suffix(suffix),
            );
            if number.changed() {
                *value = T::from_f64(snap(boxed, step, min, max));
                response.mark_changed();
            }
            response
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_at(pos: egui::Pos2) -> Vec<egui::Event> {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), press(true), press(false)]
    }

    fn frame(ctx: &egui::Context, events: Vec<egui::Event>, f: &mut dyn FnMut(&mut Ui)) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 300.0))),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| f(ui)).drop_without_applying_deltas();
    }

    #[test]
    fn checkbox_toggles_on_click_and_space() {
        let ctx = egui::Context::default();
        let mut checked = false;
        let mut rect = Rect::NOTHING;
        let mut id = Id::NULL;
        frame(&ctx, vec![], &mut |ui| {
            let r = checkbox(ui, &mut checked, "Enable");
            rect = r.rect;
            id = r.id;
        });
        frame(&ctx, click_at(rect.left_center() + vec2(4.0, 0.0)), &mut |ui| {
            checkbox(ui, &mut checked, "Enable");
        });
        assert!(checked, "a click checks it");
        ctx.memory_mut(|m| m.request_focus(id));
        frame(&ctx, vec![], &mut |ui| {
            checkbox(ui, &mut checked, "Enable");
        });
        let space = |pressed| egui::Event::Key {
            key: Key::Space,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(&ctx, vec![space(true), space(false)], &mut |ui| {
            checkbox(ui, &mut checked, "Enable");
        });
        assert!(!checked, "Space toggles the focused checkbox");
    }

    #[test]
    fn an_open_combo_list_keeps_the_page_under_it_from_scrolling() {
        let ctx = egui::Context::default();
        let mut choice = 0;
        let field = std::cell::Cell::new(Rect::NOTHING);
        let mut page = |ui: &mut Ui| {
            hold_scroll_under_popups(ui.ctx());
            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                field.set(ComboBox::from_id_salt("font").selected_text("Font").show_ui(ui, |ui| {
                    for i in 0..3 {
                        combo_value(ui, &mut choice, i, format!("Font {i}"));
                    }
                }).response.rect);
                for i in 0..60 {
                    ui.label(format!("row {i}"));
                }
            });
        };
        let wheel = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: vec2(0.0, -3.0),
                    modifiers: Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                },
            ]
        };
        let wheel_and_settle = |page: &mut dyn FnMut(&mut Ui), pos| {
            frame(&ctx, wheel(pos), page);
            for _ in 0..30 {
                frame(&ctx, vec![], page);
            }
        };
        frame(&ctx, vec![], &mut page);
        let start = field.get();
        frame(&ctx, click_at(start.center()), &mut page);
        frame(&ctx, vec![], &mut page);
        assert!(egui::Popup::is_any_open(&ctx), "the list opened");
        wheel_and_settle(&mut page, pos2(start.center().x, 190.0));
        assert_eq!(field.get(), start, "the page stays put while the list is open");

        egui::Popup::close_all(&ctx);
        wheel_and_settle(&mut page, pos2(start.center().x, 190.0));
        assert!(field.get().top() < start.top(), "with the list closed the wheel scrolls again");
    }

    #[test]
    fn switch_knob_travels_between_ends() {
        assert_eq!(switch_knob_x(0.0, 0.0), 2.0 + KNOB / 2.0);
        assert_eq!(switch_knob_x(0.0, 1.0), SWITCH_W - 2.0 - KNOB / 2.0);
        assert_eq!(switch_knob_x(10.0, 2.0), switch_knob_x(10.0, 1.0));
    }

    #[test]
    fn numbers_parse_snap_and_format() {
        assert_eq!(parse_number(" 1 000 "), Some(1000.0));
        assert_eq!(parse_number("1,25"), Some(1.25));
        assert_eq!(parse_number("abc"), None);
        assert_eq!(snap(1.26, 0.05, 0.75, 2.0), 1.25);
        assert_eq!(snap(9.0, 0.5, 8.0, 32.0), 9.0);
        assert_eq!(snap(99.0, 1.0, 1.0, 10.0), 10.0);
        assert_eq!(decimals_for(0.05), 2);
        assert_eq!(decimals_for(1.0), 0);
        assert_eq!(slider_x(egui::Rangef::new(0.0, 100.0), 5.0, 0.0, 10.0), 50.0);
    }

    #[test]
    fn number_input_clamps_typed_values() {
        let ctx = egui::Context::default();
        let mut port: u16 = 22;
        let mut rect = Rect::NOTHING;
        frame(&ctx, vec![], &mut |ui| {
            rect = ui.add(NumberInput::new(&mut port).range(1..=65535)).rect;
        });
        // Focus the field, select all and type an out-of-range value.
        frame(&ctx, click_at(rect.center()), &mut |ui| {
            ui.add(NumberInput::new(&mut port).range(1..=65535));
        });
        let select_all = egui::Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        };
        frame(&ctx, vec![select_all, egui::Event::Text("99999".into())], &mut |ui| {
            ui.add(NumberInput::new(&mut port).range(1..=65535));
        });
        assert_eq!(port, 65535);
    }

    #[test]
    fn number_input_shows_all_digits_next_to_the_suffix() {
        let ctx = egui::Context::default();
        let mut lines: u32 = 10_000;
        let mut rect = Rect::NOTHING;
        let mut suffix_w = 0.0;
        let mut field = |ui: &mut Ui| {
            rect = ui.add(NumberInput::new(&mut lines).range(100..=1_000_000).suffix("lines")).rect;
            let font = FontId::proportional(theme::FONT_BODY);
            suffix_w = ui.painter().layout_no_wrap("lines".into(), font, theme::TEXT_MUTED()).size().x + 4.0;
        };
        frame(&ctx, vec![], &mut field);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 300.0))),
            ..Default::default()
        };
        let output = ctx.run_ui(input, &mut field);
        let (digits, clip) = output
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                Shape::Text(t) if t.galley.text() == "10000" => Some((t.galley.rect.translate(t.pos.to_vec2()), c.clip_rect)),
                _ => None,
            })
            .expect("the digits are painted");
        assert!(clip.contains_rect(digits), "digits {digits:?} are clipped by {clip:?}");
        let digits_end = rect.right() - PAD_X - suffix_w;
        assert!((digits.right() - digits_end).abs() <= 2.0, "digits end at {} instead of next to the suffix at {digits_end}", digits.right());
        output.drop_without_applying_deltas();
    }

    #[test]
    fn segmented_selects_the_clicked_option() {
        let ctx = egui::Context::default();
        let mut choice = 0;
        let mut rect = Rect::NOTHING;
        frame(&ctx, vec![], &mut |ui| {
            rect = segmented(ui, "seg", &mut choice, &[(0, "Ask"), (1, "Always"), (2, "Never")]).rect;
        });
        frame(&ctx, click_at(pos2(rect.right() - 10.0, rect.center().y)), &mut |ui| {
            segmented(ui, "seg", &mut choice, &[(0, "Ask"), (1, "Always"), (2, "Never")]);
        });
        assert_eq!(choice, 2);
    }
}
