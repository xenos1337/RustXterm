//! In-app modal dialogs (see DESIGN.md): a centered `BG_ELEVATED` card over a
//! darkened scrim that covers the whole window and blocks input to the app behind.
//!
//! The scrim lives on its own layer (it fades in, unscaled) and the card on a
//! sublayer right above it, which slides and pops in (`motion::pop_in`). The scrim is a
//! plain layer rather than an `Area`, so it blocks input from the frame right
//! after it first appears (an `Area` would sit out a sizing pass first).

use egui::emath::TSTransform;
use egui::{
    Align, Align2, Area, AreaState, Context, Frame, Id, Key, LayerId, Layout, Margin, Order, Rect, RichText,
    Sense, Shadow, Stroke, Ui, UiBuilder, Vec2,
};

use super::{widgets, EscapeToCancel};
use crate::{motion, theme};

/// Padding inside the dialog card.
const PADDING: f32 = 16.0;
/// Largest share of the window a dialog may cover.
const MAX_SCREEN_FRACTION: f32 = 0.9;

/// How big a dialog is.
#[derive(Clone, Copy)]
pub enum Size {
    /// A fixed card size (editors), clamped to the window.
    Fixed(Vec2),
    /// This content width; the height follows the content (scrolling past the window).
    Fit(f32),
}

/// What happens on a click on the scrim around the dialog.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Backdrop {
    /// Closes the dialog like Cancel (confirmations, information).
    Cancels,
    /// Ignored (editors, where a stray click must not lose the user's input).
    Ignored,
}

/// What a dialog's contents know about the frame they are drawn in.
#[derive(Clone, Copy)]
pub struct DialogFrame {
    /// The first frame the dialog is shown (e.g. to focus its first field).
    pub first: bool,
}

pub struct Shown<R> {
    pub inner: R,
    /// The user dismissed the dialog: its close button, Escape or (if allowed) the scrim.
    pub cancelled: bool,
}

/// The layers of the dialog `key`: (scrim, card).
fn layers(key: &str) -> (LayerId, LayerId) {
    let id = Id::unique(("rustxterm-modal", key));
    (LayerId::new(Order::Foreground, id.with("scrim")), LayerId::new(Order::Foreground, id.with("card")))
}

/// Show a modal dialog with a title row; call it every frame while the dialog is open.
/// Escape cancels it unless it closes a popup (e.g. a combo box list) first. Closing
/// is instant: just stop calling this.
pub fn show<R>(
    ctx: &Context,
    key: &str,
    title: &str,
    size: Size,
    backdrop: Backdrop,
    contents: impl FnOnce(&mut Ui, DialogFrame) -> R,
) -> Shown<R> {
    let (scrim_layer, card_layer) = layers(key);
    let first = opened_now(ctx, card_layer.id);
    let screen = ctx.content_rect();
    let max = screen.size() * MAX_SCREEN_FRACTION - Vec2::splat(2.0 * PADDING);
    let escape = EscapeToCancel::before_show(ctx);
    // The topmost dialog of the previous frame (a new first dialog counts as topmost).
    let on_top = ctx.memory(|m| m.top_modal_layer()).is_none_or(|top| top == scrim_layer);

    let scrim_clicked = scrim(ctx, scrim_layer, screen, first);
    ctx.set_sublayer(scrim_layer, card_layer);
    let opacity = motion::pop_in(ctx, card_layer.id.with("pop"), card_layer, screen.center());
    remember_shown(ctx, card_layer);

    let frame = Frame::new()
        .fill(theme::BG_ELEVATED())
        .stroke(Stroke::new(1.0, theme::BORDER()))
        .corner_radius(theme::RADIUS_DIALOG)
        .inner_margin(Margin::same(PADDING as i8))
        .shadow(Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: theme::shadow_color(true),
        });
    let (inner, close) = Area::new(card_layer.id)
        .kind(egui::UiKind::Modal)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .movable(false)
        .show(ctx, |ui| {
            ui.multiply_opacity(opacity);
            frame
                .show(ui, |ui| {
                    widgets::apply_dialog_style(ui.style_mut());
                    match size {
                        Size::Fixed(size) => {
                            let size = (size - Vec2::splat(2.0 * PADDING)).min(max);
                            ui.set_width(size.x);
                            ui.set_height(size.y);
                        }
                        Size::Fit(width) => {
                            ui.set_width(width.min(max.x));
                            ui.set_max_height(max.y);
                        }
                    }
                    let close = title_row(ui, title);
                    (contents(ui, DialogFrame { first }), close)
                })
                .inner
        })
        .inner;
    let escaped = on_top && escape.cancels(ctx, card_layer);
    let backdrop_clicked = backdrop == Backdrop::Cancels && scrim_clicked;
    Shown {
        inner,
        cancelled: close || escaped || backdrop_clicked,
    }
}

/// The darkened, input-blocking backdrop of a dialog. Returns whether it was clicked.
fn scrim(ctx: &Context, layer: LayerId, screen: Rect, first: bool) -> bool {
    if first {
        // Above the app (and its open popups) and any dialog already open.
        ctx.move_to_top(layer);
    }
    ctx.memory_mut(|m| {
        // Found by hover and scroll hit tests, like an `Area`, but interactable at once.
        m.areas_mut().set_state(
            layer,
            AreaState {
                pivot_pos: Some(screen.min),
                pivot: Align2::LEFT_TOP,
                size: Some(screen.size()),
                interactable: true,
                last_became_visible_at: None,
            },
        );
        // Keyboard focus stays in this dialog (and the layers above it).
        m.set_modal_layer(layer);
    });
    motion::claim(ctx, layer);
    let t = motion::ease(motion::appear(ctx, layer.id, motion::NORMAL));
    ctx.layer_painter(layer).rect_filled(screen, 0.0, theme::scrim(t));
    let ui = Ui::new(ctx.clone(), layer.id, UiBuilder::new().layer_id(layer).max_rect(screen));
    ui.interact(screen, layer.id.with("block"), Sense::click_and_drag()).clicked()
}

fn shown_key() -> Id {
    Id::unique("rustxterm-modal-cards")
}

/// Note that `card` was shown this frame (see [`end_frame`]).
fn remember_shown(ctx: &Context, card: LayerId) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        let shown: &mut Vec<(LayerId, u64)> = d.get_temp_mut_or_default(shown_key());
        shown.retain(|(layer, _)| *layer != card);
        shown.push((card, frame));
    });
}

/// Call once per frame after all dialogs: a dialog closed while it was still
/// popping in gets its card layer's scale reset.
pub fn end_frame(ctx: &Context) {
    let frame = ctx.cumulative_frame_nr();
    let closed: Vec<LayerId> = ctx.data_mut(|d| {
        let shown: &mut Vec<(LayerId, u64)> = d.get_temp_mut_or_default(shown_key());
        let closed = shown.iter().filter(|(_, at)| *at < frame).map(|(layer, _)| *layer).collect();
        shown.retain(|(_, at)| *at == frame);
        closed
    });
    for layer in closed {
        ctx.set_transform_layer(layer, TSTransform::IDENTITY);
    }
}
/// Title (15px semibold) with a ghost close button on the right. Returns whether it was clicked.
fn title_row(ui: &mut Ui, title: &str) -> bool {
    let close = ui
        .horizontal(|ui| {
            ui.label(RichText::new(title).size(15.0).strong().color(theme::TEXT()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| widgets::close_button(ui).clicked())
                .inner
        })
        .inner;
    ui.add_space(2.0);
    close
}

/// Whether the dialog `id` opens this frame (was not shown the frame before).
fn opened_now(ctx: &Context, id: Id) -> bool {
    let frame = ctx.cumulative_frame_nr();
    let key = id.with("frames");
    let (opened, last) = ctx.data(|d| d.get_temp::<(u64, u64)>(key)).unwrap_or((frame, frame));
    let opened = if last + 1 < frame { frame } else { opened };
    ctx.data_mut(|d| d.insert_temp(key, (opened, frame)));
    opened == frame
}

/// Whether Enter was pressed for the dialog's default action (not the Enter that opened it).
fn enter_pressed(ui: &Ui, frame: DialogFrame) -> bool {
    !frame.first && !egui::Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(Key::Enter))
}

/// A dialog asking for one line of text, which starts out selected.
/// `Some(true)`: OK (button or Enter), `Some(false)`: cancelled, `None`: still open.
pub fn prompt(ctx: &Context, key: &str, title: &str, label: &str, value: &mut String, ok_label: &str) -> Option<bool> {
    let shown = show(ctx, key, title, Size::Fit(380.0), Backdrop::Ignored, |ui, frame| {
        ui.label(RichText::new(label).color(theme::TEXT_DIM()));
        let mut edit = crate::ui_kit::input_output(ui, egui::TextEdit::singleline(&mut *value).desired_width(f32::INFINITY));
        if frame.first {
            edit.response.request_focus();
            let all = egui::text_selection::CCursorRange::select_all_str(value);
            edit.state.cursor.set_char_range(Some(all));
            edit.state.store(ui.ctx(), edit.response.id);
        }
        let enter = edit.response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let mut result = enter.then_some(true);
        widgets::footer(ui, |ui| {
            if widgets::cancel_button(ui).clicked() {
                result = Some(false);
            }
            if widgets::primary_button(ui, ok_label).clicked() {
                result = Some(true);
            }
        });
        result
    });
    if shown.cancelled { Some(false) } else { shown.inner }
}

/// A Yes/No style confirmation. `danger` styles the confirm button as destructive.
/// `Some(true)`: confirmed (button or Enter), `Some(false)`: cancelled, `None`: still open.
pub fn confirm(ctx: &Context, key: &str, title: &str, text: &str, confirm_label: &str, danger: bool) -> Option<bool> {
    let shown = show(ctx, key, title, Size::Fit(420.0), Backdrop::Cancels, |ui, frame| {
        ui.label(RichText::new(text).color(theme::TEXT_DIM()));
        let mut result = None;
        widgets::footer(ui, |ui| {
            let cancel = widgets::cancel_button(ui);
            if cancel.clicked() {
                result = Some(false);
            }
            let ok = if danger {
                widgets::danger_button(ui, confirm_label)
            } else {
                widgets::primary_button(ui, confirm_label)
            };
            if frame.first {
                ok.request_focus();
            }
            if ok.clicked() || (enter_pressed(ui, frame) && !cancel.has_focus()) {
                result = Some(true);
            }
        });
        result
    });
    if shown.cancelled { Some(false) } else { shown.inner }
}

/// A dialog showing information, closed with OK, Enter, Escape, its close button
/// or a click on the scrim. Returns `true` once it is closed.
pub fn info(ctx: &Context, key: &str, title: &str, width: f32, add: impl FnOnce(&mut Ui)) -> bool {
    let shown = show(ctx, key, title, Size::Fit(width), Backdrop::Cancels, |ui, frame| {
        let max_height = ui.available_height() - 64.0;
        egui::ScrollArea::vertical()
            .max_height(max_height)
            .auto_shrink([false, true])
            .show(ui, add);
        widgets::footer(ui, |ui| {
            let ok = widgets::primary_button(ui, "OK");
            if frame.first {
                ok.request_focus();
            }
            ok.clicked() || enter_pressed(ui, frame)
        })
    });
    shown.cancelled || shown.inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::test_util::{input, key};
    use egui::{pos2, Event, Modifiers, PointerButton, Pos2, RawInput};

    fn click_events(pos: Pos2) -> [Vec<Event>; 2] {
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        [vec![Event::PointerMoved(pos), button(true)], vec![button(false)]]
    }

    /// One frame with a button behind the dialog (drawn first, like the app);
    /// returns (dialog result, button clicked).
    fn frame_with(
        ctx: &Context,
        raw: RawInput,
        dialog: &mut dyn FnMut(&Context) -> Option<bool>,
    ) -> (Option<bool>, bool) {
        let mut out = (None, false);
        ctx.run_ui(raw, |ui| {
            let behind = ui.put(Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(60.0, 30.0)), egui::Button::new("behind"));
            out = (dialog(ui.ctx()), behind.clicked());
            end_frame(ui.ctx());
        })
        .drop_without_applying_deltas();
        out
    }

    fn frame(ctx: &Context, events: Vec<Event>, dialog: &mut dyn FnMut(&Context) -> Option<bool>) -> (Option<bool>, bool) {
        frame_with(ctx, input(events), dialog)
    }

    fn confirmation(ctx: &Context) -> Option<bool> {
        confirm(ctx, "test-confirm", "Delete?", "It will be gone.", "Delete", true)
    }

    fn editor(ctx: &Context) -> Option<bool> {
        let shown = show(ctx, "test-editor", "Editor", Size::Fixed(egui::vec2(400.0, 300.0)), Backdrop::Ignored, |_, _| None);
        if shown.cancelled { Some(false) } else { shown.inner }
    }

    #[test]
    fn the_app_is_blocked_from_the_first_frame_of_a_dialog() {
        let ctx = Context::default();
        let mut dialog = editor;
        // The dialog opens in this frame; the very next click must not reach the app.
        assert_eq!(frame(&ctx, vec![], &mut dialog), (None, false));
        let [press, release] = click_events(pos2(10.0, 10.0));
        assert_eq!(frame(&ctx, press, &mut dialog), (None, false));
        assert_eq!(frame(&ctx, release, &mut dialog), (None, false), "click went through the scrim");
        assert_eq!(frame(&ctx, vec![key(Key::Escape)], &mut dialog).0, Some(false));
    }

    #[test]
    fn scrim_click_cancels_a_confirmation_and_never_reaches_the_app() {
        let ctx = Context::default();
        let mut dialog = confirmation;
        assert_eq!(frame(&ctx, vec![], &mut dialog), (None, false));
        let [press, release] = click_events(pos2(10.0, 10.0));
        frame(&ctx, press, &mut dialog);
        assert_eq!(frame(&ctx, release, &mut dialog), (Some(false), false));
    }

    #[test]
    fn enter_confirms_but_not_in_the_frame_the_dialog_opens() {
        let ctx = Context::default();
        let mut dialog = confirmation;
        assert_eq!(frame(&ctx, vec![key(Key::Enter)], &mut dialog).0, None);
        assert_eq!(frame(&ctx, vec![key(Key::Enter)], &mut dialog).0, Some(true));
    }

    #[test]
    fn the_editor_card_is_clamped_to_the_window() {
        let ctx = Context::default();
        let mut rect = None;
        ctx.run_ui(input(vec![]), |ui| {
            let size = Size::Fixed(egui::vec2(4000.0, 3000.0));
            show(ui.ctx(), "test-huge", "Huge", size, Backdrop::Ignored, |ui, _| rect = Some(ui.max_rect()));
        })
        .drop_without_applying_deltas();
        let rect = rect.expect("contents shown");
        assert!(rect.width() <= 1280.0 * MAX_SCREEN_FRACTION && rect.height() <= 900.0 * MAX_SCREEN_FRACTION);
    }

    /// The editor's card layer transform after frames at these times (`None` = identity).
    fn card_transforms(times: &[f64]) -> Vec<Option<TSTransform>> {
        let ctx = Context::default();
        let (_, card) = layers("test-editor");
        let mut dialog = editor;
        times
            .iter()
            .map(|&time| {
                frame_with(&ctx, RawInput { time: Some(time), ..input(vec![]) }, &mut dialog);
                ctx.layer_transform_to_global(card)
            })
            .collect()
    }

    #[test]
    fn the_card_slides_and_pops_in_smoothly_and_settles_at_identity() {
        let times = [0.0, 0.03, 0.06, 0.1, 0.14, 0.17, 0.25, 0.3];
        // `motion::reduced()` is global: retry if another test switched it on meanwhile.
        let transforms = (0..3)
            .map(|_| card_transforms(&times))
            .find(|s| s[0].is_some())
            .expect("the card never animated");
        let first = transforms[0].unwrap();
        assert!((first.scaling - motion::MODAL_START_SCALE).abs() < 1e-4, "starts at 0.97: {transforms:?}");
        // Starts slightly below its place (the screen centre maps below itself).
        let centre = egui::vec2(640.0, 450.0);
        let start_offset = (first.translation + centre * first.scaling - centre).y;
        assert!((start_offset - motion::MODAL_RISE).abs() < 0.5, "slides up 8px: {start_offset}");
        let scales: Vec<f32> = transforms.iter().map(|t| t.map_or(1.0, |t| t.scaling)).collect();
        assert!(scales.windows(2).all(|w| w[1] >= w[0]) && scales.iter().all(|s| *s <= 1.0), "{scales:?}");
        assert_eq!(transforms[transforms.len() - 2..], [None, None], "identity once settled: {transforms:?}");
    }
    #[test]
    fn closing_mid_animation_resets_the_card_transform() {
        let ctx = Context::default();
        let (_, card) = layers("test-editor");
        let mut dialog = editor;
        frame_with(&ctx, RawInput { time: Some(0.0), ..input(vec![]) }, &mut dialog);
        let mut closed = |_: &Context| None;
        frame_with(&ctx, RawInput { time: Some(0.02), ..input(vec![]) }, &mut closed);
        assert_eq!(ctx.layer_transform_to_global(card), None);
    }
}