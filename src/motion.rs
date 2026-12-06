//! Motion: short, subtle animations shared by the whole UI (DESIGN.md "Motion").
//!
//! Every animation uses the same smooth ease-in-out curve ([`ease`]). Values
//! are computed from timestamps, and a repaint is requested only while an
//! animation is still running, so an idle window never redraws continuously.
//! Terminal cell contents never animate; only the cursor and wheel scrolling
//! may (opt-out settings, see `terminal::smooth`).

use std::sync::atomic::{AtomicBool, Ordering};

use egui::emath::TSTransform;
use egui::{vec2, Color32, Context, Id, LayerId, Order, Pos2};

/// Hover / press colour fades.
pub const FAST: f32 = 0.10;
/// Fades, popovers, toasts, indicators.
pub const NORMAL: f32 = 0.16;
/// Dialog slide + pop-in.
pub const MODAL: f32 = 0.20;
/// Longest terminal cursor glide (smooth typing): short enough to never feel laggy.
pub const CURSOR: f32 = 0.08;
/// Dialogs start this small and this far below their place.
pub const MODAL_START_SCALE: f32 = 0.97;
pub const MODAL_RISE: f32 = 8.0;
/// Popups (menus, dropdowns, suggestion lists) start this small and this far above their place.
pub const POPUP_START_SCALE: f32 = 0.98;
pub const POPUP_DROP: f32 = 4.0;
/// Toasts rise this many points while fading in.
pub const TOAST_RISE: f32 = 6.0;

static REDUCED: AtomicBool = AtomicBool::new(false);

/// Turn all animations off (Settings → "Reduce motion").
pub fn set_reduced_motion(on: bool) {
    REDUCED.store(on, Ordering::Relaxed);
}

pub fn reduced() -> bool {
    REDUCED.load(Ordering::Relaxed)
}

fn duration(time: f32) -> f32 {
    if reduced() { 0.0 } else { time }
}

/// The one easing curve: smooth ease-in-out (sine), like CSS `ease-in-out`.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    0.5 - 0.5 * (std::f32::consts::PI * t).cos()
}

/// 0 → 1 while `on` is true, back to 0 when false.
pub fn toggle(ctx: &Context, id: Id, on: bool, time: f32) -> f32 {
    ctx.animate_bool_with_time_and_easing(id, on, duration(time), ease)
}

#[derive(Clone, Copy)]
struct Follow {
    from: f32,
    to: f32,
    start: f64,
}

impl Follow {
    fn value(&self, now: f64, time: f32) -> (f32, bool) {
        let t = if time <= 0.0 { 1.0 } else { ((now - self.start) as f32 / time).clamp(0.0, 1.0) };
        (self.from + (self.to - self.from) * ease(t), t >= 1.0)
    }
}

/// Smoothly follow a changing value (indicator positions, widths, angles).
/// Starts at the first target without animating.
pub fn follow(ctx: &Context, id: Id, target: f32, time: f32) -> f32 {
    let time = duration(time);
    let now = ctx.input(|i| i.time);
    let key = id.with("motion-follow");
    let state = ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_insert_with(key, || Follow { from: target, to: target, start: now });
        if s.to != target {
            // Retarget from wherever the value is now.
            let (current, _) = s.value(now, time);
            *s = Follow { from: current, to: target, start: now };
        }
        *s
    });
    let (value, done) = state.value(now, time);
    if !done {
        ctx.request_repaint();
    }
    value
}

/// Blend `from` → `to` by `t` (0..=1).
pub fn mix(from: Color32, to: Color32, t: f32) -> Color32 {
    from.lerp_to_gamma(to, t.clamp(0.0, 1.0))
}

/// A colour that fades between `idle` and `hot` as `hot_now` changes (hover, press, selection).
pub fn fade_color(ctx: &Context, id: Id, hot_now: bool, idle: Color32, hot: Color32) -> Color32 {
    mix(idle, hot, toggle(ctx, id, hot_now, FAST))
}

/// Linear 0 → 1 progress since `id` started being shown. Call it every frame
/// while the element is visible; after a frame without a call, the next
/// appearance animates again. Requests repaints only while running.
pub fn appear(ctx: &Context, id: Id, time: f32) -> f32 {
    let time = duration(time);
    if time <= 0.0 {
        return 1.0;
    }
    let now = ctx.input(|i| i.time);
    let frame = ctx.cumulative_frame_nr();
    let key = id.with("motion-appear");
    let start = ctx.data_mut(|d| {
        let entry = d.get_temp_mut_or_insert_with(key, || (now, frame));
        // Not shown last frame: this is a new appearance.
        if frame > entry.1 + 1 {
            *entry = (now, frame);
        } else {
            entry.1 = frame;
        }
        entry.0
    });
    let t = ((now - start) as f32 / time).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    t
}

/// Opacity of a fading-in element at linear progress `t` (done a bit before the movement).
pub fn fade_in(t: f32) -> f32 {
    ease(t / 0.8)
}

/// Vertical offset for a toast rising into place at progress `t`.
pub fn rise(t: f32) -> f32 {
    TOAST_RISE * (1.0 - ease(t))
}

/// Scale and vertical offset of a dialog sliding/popping in at progress `t`.
pub fn modal_motion(t: f32) -> (f32, f32) {
    let e = ease(t);
    (MODAL_START_SCALE + (1.0 - MODAL_START_SCALE) * e, MODAL_RISE * (1.0 - e))
}

/// Scale and vertical offset of a popup sliding/popping in at progress `t`.
pub fn popup_motion(t: f32) -> (f32, f32) {
    let e = ease(t);
    (POPUP_START_SCALE + (1.0 - POPUP_START_SCALE) * e, -POPUP_DROP * (1.0 - e))
}

/// Scale by `scale` about `origin`, then move down by `dy`.
fn transform(origin: Pos2, scale: f32, dy: f32) -> TSTransform {
    if scale == 1.0 && dy == 0.0 {
        TSTransform::IDENTITY
    } else {
        TSTransform::new(origin.to_vec2() * (1.0 - scale) + vec2(0.0, dy), scale)
    }
}

fn claims_key() -> Id {
    Id::unique("motion-claimed-layers")
}

/// Mark `layer` as animated by its owner this frame, so [`animate_popups`] leaves it alone.
pub fn claim(ctx: &Context, layer: LayerId) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        let claimed: &mut Vec<(LayerId, u64)> = d.get_temp_mut_or_default(claims_key());
        claimed.retain(|(l, at)| *l != layer && *at + 1 >= frame);
        claimed.push((layer, frame));
    });
}

/// Slide + pop a dialog in: transforms the dialog's own `layer` about `center`
/// and returns the opacity for its content. Draw the backdrop on another layer.
pub fn pop_in(ctx: &Context, id: Id, layer: LayerId, center: Pos2) -> f32 {
    claim(ctx, layer);
    let t = appear(ctx, id, MODAL);
    let (scale, dy) = if t >= 1.0 { (1.0, 0.0) } else { modal_motion(t) };
    ctx.set_transform_layer(layer, transform(center, scale, dy));
    fade_in(t)
}

/// Slide + pop in every popup shown this frame (menus, context menus, combo
/// boxes, suggestion lists): call once per frame after all UI is drawn. Their
/// fade comes from egui (`style.animation_time`).
pub fn animate_popups(ctx: &Context) {
    let frame = ctx.cumulative_frame_nr();
    let claimed: Vec<LayerId> = ctx
        .data(|d| d.get_temp::<Vec<(LayerId, u64)>>(claims_key()))
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, at)| *at == frame)
        .map(|(layer, _)| layer)
        .collect();
    let popups: Vec<(LayerId, egui::Rect)> = ctx.memory(|m| {
        m.layer_ids()
            .filter(|l| l.order == Order::Foreground && m.areas().is_visible(l) && !claimed.contains(l))
            .filter_map(|l| m.area_rect(l.id).map(|r| (l, r)))
            .collect()
    });
    for (layer, rect) in popups {
        let t = appear(ctx, layer.id.with("motion-popup"), NORMAL);
        let (scale, dy) = if t >= 1.0 { (1.0, 0.0) } else { popup_motion(t) };
        ctx.set_transform_layer(layer, transform(rect.center_top(), scale, dy));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(f: impl Fn(f32) -> f32) -> Vec<f32> {
        (0..=1000).map(|i| f(i as f32 / 1000.0)).collect()
    }

    #[test]
    fn ease_is_a_smooth_symmetric_in_out_curve() {
        assert_eq!(ease(0.0), 0.0);
        assert!((ease(1.0) - 1.0).abs() < 1e-6);
        assert!((ease(0.5) - 0.5).abs() < 1e-6);
        // Slow at both ends, fastest in the middle.
        assert!(ease(0.1) < 0.1 && ease(0.9) > 0.9);
        let v = samples(ease);
        assert!(v.windows(2).all(|w| w[1] >= w[0]), "monotonic");
        assert!((ease(0.25) + ease(0.75) - 1.0).abs() < 1e-6, "symmetric");
    }

    #[test]
    fn dialogs_and_popups_move_subtly_without_overshoot() {
        let (s0, dy0) = modal_motion(0.0);
        assert_eq!((s0, dy0), (MODAL_START_SCALE, MODAL_RISE));
        let (s1, dy1) = modal_motion(1.0);
        assert!((s1 - 1.0).abs() < 1e-6 && dy1.abs() < 1e-4);
        assert!(samples(|t| modal_motion(t).0).iter().all(|s| *s <= 1.0 + 1e-6), "never overshoots");
        let (p0, pdy0) = popup_motion(0.0);
        assert_eq!((p0, pdy0), (POPUP_START_SCALE, -POPUP_DROP));
        const { assert!(MODAL_START_SCALE >= 0.95 && MODAL_RISE <= 10.0 && POPUP_DROP <= 6.0, "subtle") };
    }

    #[test]
    fn fades_and_rise_reach_their_end_values() {
        assert_eq!(fade_in(0.0), 0.0);
        assert!((fade_in(0.8) - 1.0).abs() < 1e-6);
        assert!((fade_in(1.0) - 1.0).abs() < 1e-6);
        assert_eq!(rise(0.0), TOAST_RISE);
        assert!(rise(1.0).abs() < 1e-4);
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 1.0), Color32::WHITE);
    }

    fn frame(ctx: &Context, time: f64, f: &mut dyn FnMut(&Context)) {
        let raw = egui::RawInput { time: Some(time), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| f(ui.ctx()));
        out.textures_delta.clear();
    }

    #[test]
    fn follow_eases_to_a_new_target() {
        let ctx = Context::default();
        let id = Id::unique("follow-test");
        let mut v = 0.0;
        frame(&ctx, 0.0, &mut |c| v = follow(c, id, 10.0, 0.2));
        assert_eq!(v, 10.0, "starts at the first target");
        frame(&ctx, 1.0, &mut |c| v = follow(c, id, 20.0, 0.2));
        assert_eq!(v, 10.0);
        frame(&ctx, 1.1, &mut |c| v = follow(c, id, 20.0, 0.2));
        assert!((v - 15.0).abs() < 0.01, "halfway at half time: {v}");
        frame(&ctx, 1.3, &mut |c| v = follow(c, id, 20.0, 0.2));
        assert_eq!(v, 20.0);
    }

    #[test]
    fn appear_restarts_after_a_hidden_frame_and_reduced_motion_skips() {
        let ctx = Context::default();
        let id = Id::unique("motion-test");
        let mut first = 1.0;
        frame(&ctx, 0.0, &mut |c| first = appear(c, id, 0.2));
        assert!(first < 1.0);
        set_reduced_motion(true);
        let mut done = 0.0;
        frame(&ctx, 0.01, &mut |c| done = appear(c, id, 0.2));
        set_reduced_motion(false);
        assert_eq!(done, 1.0);
    }

    #[test]
    fn popups_slide_in_and_end_at_identity() {
        let ctx = Context::default();
        let popup = Id::unique("popup-test");
        let mut show = |c: &Context| {
            egui::Area::new(popup).order(Order::Foreground).fixed_pos(egui::pos2(100.0, 100.0)).show(c, |ui| {
                ui.label("menu item");
            });
            animate_popups(c);
        };
        let layer = LayerId::new(Order::Foreground, popup);
        let mut transforms = Vec::new();
        for (i, time) in [0.0, 0.016, 0.05, 0.1, 0.3, 0.4].into_iter().enumerate() {
            frame(&ctx, time, &mut show);
            if i > 0 {
                transforms.push(ctx.layer_transform_to_global(layer));
            }
        }
        let moving = transforms.iter().flatten().find(|t| t.scaling < 1.0);
        assert!(moving.is_some_and(|t| t.scaling >= POPUP_START_SCALE), "{transforms:?}");
        assert_eq!(transforms.last().unwrap(), &None, "identity once settled: {transforms:?}");
    }
}
