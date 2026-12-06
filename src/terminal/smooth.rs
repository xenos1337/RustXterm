//! Smooth terminal motion (settings "Smooth cursor" and "Smooth scrolling"):
//! the cursor glides to its new cell, a blinking cursor fades instead of
//! toggling, and wheel scrolling eases through the scrollback by sub-line
//! offsets. Everything is timestamp math on the one `motion::ease` curve, so
//! it is unit-tested here; cell contents never animate.

use egui::Vec2;

use crate::motion;

/// Output larger than this between two frames is "heavy": the cursor snaps.
/// (PSReadLine re-renders the whole line with colours and its prediction on
/// every key: 50–350 bytes per keystroke in practice.)
pub const HEAVY_OUTPUT: u64 = 4096;
/// When the cursor also changes row, it glides only this many columns sideways
/// (`j`/`k` in vim, a new prompt one line down); a line wrap or a jump to a
/// far column snaps.
pub const MAX_DIAGONAL: f32 = 8.0;
/// Half a blink period (s): the cursor is shown, then hidden, this long each.
pub const BLINK_HALF: f32 = 0.53;
/// Repaint interval while a blink fade runs (caps those frames at ~30 fps).
pub const BLINK_FADE_FRAME: f32 = 1.0 / 30.0;
/// A fractional (touchpad) scroll position settles on a whole line after this pause (s).
pub const SCROLL_SETTLE: f32 = 0.12;

/// Whether a cursor move from cell `from` to cell `to` (x = column, y = row)
/// glides: along a row any distance (typing, Backspace, Home/End, completion),
/// to an adjacent row only with a small sideways step. Anything else would sweep
/// across the screen, so it snaps.
pub fn glides(from: Vec2, to: Vec2) -> bool {
    let dx = (to.x - from.x).abs();
    let dy = (to.y - from.y).abs();
    dy == 0.0 || (dy <= 1.0 && dx <= MAX_DIAGONAL)
}

/// The cursor's drawn position, gliding between cells.
#[derive(Clone, Debug, Default)]
pub struct CursorGlide {
    /// Cell the cursor is heading to (`None` until the first frame).
    target: Option<Vec2>,
    from: Vec2,
    start: f64,
    duration: f32,
    /// When the target last changed.
    changed_at: f64,
}

impl CursorGlide {
    /// Feed this frame's cursor cell at time `now` (s). `snap` jumps instead of
    /// gliding (motion off, the screen scrolled or was redrawn, heavy output).
    /// Returns where to draw the cursor (fractional cells) and whether it moved.
    pub fn update(&mut self, target: Vec2, now: f64, snap: bool) -> (Vec2, bool) {
        let mut changed = false;
        match self.target {
            Some(prev) if prev != target => {
                let current = self.position(now);
                if snap || !glides(prev, target) {
                    self.duration = 0.0;
                } else {
                    // Back-to-back moves (key repeat, fast typing) get shorter glides,
                    // so the cursor never falls behind the text.
                    self.from = current;
                    self.duration = ((now - self.changed_at) as f32).clamp(0.0, motion::CURSOR);
                }
                self.start = now;
                self.changed_at = now;
                self.target = Some(target);
                changed = true;
            }
            None => {
                self.target = Some(target);
                self.duration = 0.0;
                self.changed_at = now;
            }
            _ => {}
        }
        (self.position(now), changed)
    }

    /// Where the cursor is drawn at `now`.
    pub fn position(&self, now: f64) -> Vec2 {
        let Some(to) = self.target else { return self.from };
        if self.duration <= 0.0 {
            return to;
        }
        let t = (now - self.start) as f32 / self.duration;
        if t >= 1.0 {
            return to;
        }
        self.from + (to - self.from) * motion::ease(t)
    }
}

/// Opacity of a blinking cursor `elapsed` s after it last moved or the user
/// typed, and the seconds until it next changes (when to repaint). With `fade`
/// it eases out and back in (`motion::NORMAL` each) instead of toggling.
pub fn blink(elapsed: f32, fade: bool) -> (f32, f32) {
    let period = 2.0 * BLINK_HALF;
    let p = elapsed.max(0.0) % period;
    let (alpha, next) = if p < BLINK_HALF {
        (1.0, BLINK_HALF - p)
    } else if !fade {
        (0.0, period - p)
    } else {
        let f = motion::NORMAL;
        if p < BLINK_HALF + f {
            (1.0 - motion::ease((p - BLINK_HALF) / f), BLINK_FADE_FRAME.min(BLINK_HALF + f - p))
        } else if p < period - f {
            (0.0, period - f - p)
        } else {
            (motion::ease((p - (period - f)) / f), BLINK_FADE_FRAME.min(period - p))
        }
    };
    (alpha, next.max(0.001))
}

/// What a [`SmoothScroll`] needs next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollWake {
    /// At rest on a whole line.
    Idle,
    /// Animating: repaint now.
    Now,
    /// Waiting for touchpad input to pause before settling: repaint after this many s.
    After(f32),
}

/// Scroll position in lines above the bottom (the display offset plus a
/// fraction), easing towards where the wheel / touchpad asked to be.
#[derive(Clone, Debug, Default)]
pub struct SmoothScroll {
    from: f32,
    to: f32,
    start: f64,
    duration: f32,
    last_input: f64,
    /// Display offset last applied to the terminal.
    pub applied: usize,
}

impl SmoothScroll {
    pub fn position(&self, now: f64) -> f32 {
        if self.duration <= 0.0 {
            return self.to;
        }
        let t = (now - self.start) as f32 / self.duration;
        if t >= 1.0 {
            return self.to;
        }
        self.from + (self.to - self.from) * motion::ease(t)
    }

    /// Show `offset` right away (keyboard, scrollbar, find, jump to the bottom).
    pub fn jump(&mut self, offset: usize) {
        self.from = offset as f32;
        self.to = offset as f32;
        self.duration = 0.0;
        self.applied = offset;
    }

    /// New output pushed `lines` into the scrollback while scrolled back: the
    /// view stays on the same text, so the animation moves along.
    pub fn shift(&mut self, lines: usize) {
        self.from += lines as f32;
        self.to += lines as f32;
        self.applied += lines;
    }

    /// Scroll by `lines` (positive = up into the scrollback, may be fractional),
    /// clamped to `0..=max`. `animate` = ease there, otherwise jump.
    pub fn scroll_by(&mut self, lines: f32, now: f64, max: f32, animate: bool) {
        let current = self.position(now);
        self.to = (self.to + lines).clamp(0.0, max);
        self.from = current;
        self.start = now;
        // Back-to-back events (a fast wheel spin, touchpad samples) get shorter
        // glides, so scrolling keeps up with the input instead of trailing it.
        self.duration = if animate { ((now - self.last_input) as f32).clamp(0.0, motion::FAST) } else { 0.0 };
        self.last_input = now;
    }

    /// Advance to `now` with `max` lines of scrollback: settles a fractional
    /// position on the nearest whole line once input paused. Returns the
    /// position to show and what to do next.
    pub fn tick(&mut self, now: f64, max: f32) -> (f32, ScrollWake) {
        if self.to > max || self.from > max {
            let p = self.position(now).min(max);
            self.from = p;
            self.to = self.to.min(max);
        }
        if self.to.fract() != 0.0 {
            let idle = (now - self.last_input) as f32;
            if idle >= SCROLL_SETTLE {
                let current = self.position(now);
                self.from = current;
                self.to = self.to.round().clamp(0.0, max);
                self.start = now;
                self.duration = motion::FAST;
            } else {
                let p = self.position(now);
                let wake = if p != self.to { ScrollWake::Now } else { ScrollWake::After(SCROLL_SETTLE - idle) };
                return (p.clamp(0.0, max), wake);
            }
        }
        let p = self.position(now).clamp(0.0, max);
        (p, if p != self.to { ScrollWake::Now } else { ScrollWake::Idle })
    }
}

/// Split a scroll position into the display offset to apply and the pixel
/// shift of the content (`cell_h` per line): content moves down by the
/// fraction, revealing part of the line above the offset.
pub fn split_position(position: f32, max: usize, cell_h: f32) -> (usize, f32) {
    let p = position.clamp(0.0, max as f32);
    let offset = (p.floor() as usize).min(max);
    let frac = if offset >= max { 0.0 } else { p - offset as f32 };
    (offset, frac * cell_h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    #[test]
    fn typing_glides_and_big_jumps_snap() {
        assert!(glides(vec2(4.0, 3.0), vec2(5.0, 3.0)), "one cell to the right");
        assert!(glides(vec2(40.0, 3.0), vec2(2.0, 3.0)), "Home on the same row");
        assert!(glides(vec2(10.0, 3.0), vec2(10.0, 4.0)), "vim j");
        assert!(glides(vec2(8.0, 3.0), vec2(8.0, 4.0)), "a new prompt one line down");
        assert!(!glides(vec2(79.0, 3.0), vec2(1.0, 4.0)), "line wrap");
        assert!(!glides(vec2(30.0, 3.0), vec2(0.0, 9.0)), "command output");
        assert!(!glides(vec2(3.0, 0.0), vec2(3.0, 2.0)), "two rows");
    }

    #[test]
    fn cursor_glides_with_the_ease_curve_and_snaps_on_big_jumps() {
        let mut g = CursorGlide::default();
        let (p, moved) = g.update(vec2(5.0, 2.0), 10.0, false);
        assert_eq!(p, vec2(5.0, 2.0), "the first position is not animated");
        assert!(!moved);

        // One cell to the right: eases over motion::CURSOR.
        let (p, moved) = g.update(vec2(6.0, 2.0), 11.0, false);
        assert!(moved && p == vec2(5.0, 2.0));
        let half = g.position(11.0 + motion::CURSOR as f64 / 2.0);
        assert!((half.x - 5.5).abs() < 1e-3 && half.y == 2.0, "{half:?}");
        let early = g.position(11.0 + motion::CURSOR as f64 * 0.1);
        assert!(early.x - 5.0 < 0.1, "slow start (ease-in): {early:?}");
        assert!(g.position(11.01) != vec2(6.0, 2.0), "still moving");
        assert_eq!(g.position(11.0 + motion::CURSOR as f64), vec2(6.0, 2.0));
        assert_eq!(g.position(11.2), vec2(6.0, 2.0));

        // A short step to the next row glides; a line wrap snaps, and so does
        // anything while `snap` is set.
        let (p, _) = g.update(vec2(4.0, 3.0), 12.0, false);
        assert_eq!(p, vec2(6.0, 2.0), "starts gliding diagonally");
        let (p, _) = g.update(vec2(79.0, 3.0), 13.0, false);
        assert_eq!(p, vec2(4.0, 3.0), "far along the same row still glides");
        let (p, _) = g.update(vec2(0.0, 4.0), 14.0, false);
        assert_eq!(p, vec2(0.0, 4.0), "line wrap");
        let (p, _) = g.update(vec2(1.0, 4.0), 15.0, true);
        assert_eq!(p, vec2(1.0, 4.0));
        let (p, _) = g.update(vec2(9.0, 12.0), 14.0, false);
        assert_eq!(p, vec2(9.0, 12.0), "jump to another line");
    }

    #[test]
    fn fast_typing_never_lags_more_than_a_cell() {
        let mut g = CursorGlide::default();
        g.update(vec2(0.0, 0.0), 0.0, false);
        // Key repeat at ~30 cps with 60 fps frames.
        let mut t = 1.0;
        for i in 1..=60 {
            let target = vec2(i as f32, 0.0);
            g.update(target, t, false);
            for f in 0..2 {
                let p = g.position(t + f as f64 / 60.0);
                // The first repeat interrupts a full-length glide; after that the
                // glides shrink to the repeat interval.
                let max_lag = if i <= 2 { 2.0 } else { 1.0 };
                assert!(target.x - p.x <= max_lag + 1e-4, "lag at step {i}: {p:?}");
            }
            t += 1.0 / 30.0;
        }
        assert_eq!(g.position(t + 1.0), vec2(60.0, 0.0));
    }

    #[test]
    fn retargeting_mid_glide_starts_from_the_drawn_position() {
        let mut g = CursorGlide::default();
        g.update(vec2(0.0, 0.0), 0.0, false);
        g.update(vec2(1.0, 0.0), 1.0, false);
        let mid = g.position(1.04);
        let (p, _) = g.update(vec2(2.0, 0.0), 1.04, false);
        assert!((p.x - mid.x).abs() < 1e-5, "no jump when the target changes: {p:?} vs {mid:?}");
    }

    #[test]
    fn blink_fades_out_and_in_and_is_solid_after_typing() {
        assert_eq!(blink(0.0, true).0, 1.0, "solid right after typing");
        assert_eq!(blink(0.3, true).0, 1.0);
        let mid_out = blink(BLINK_HALF + motion::NORMAL / 2.0, true).0;
        assert!((mid_out - 0.5).abs() < 1e-3, "{mid_out}");
        assert_eq!(blink(BLINK_HALF + motion::NORMAL + 0.01, true).0, 0.0);
        let mid_in = blink(2.0 * BLINK_HALF - motion::NORMAL / 2.0, true).0;
        assert!((mid_in - 0.5).abs() < 1e-3, "{mid_in}");
        assert_eq!(blink(2.0 * BLINK_HALF + 0.1, true).0, 1.0, "next period");
        // Hard toggle without fades.
        assert_eq!(blink(BLINK_HALF + 0.01, false).0, 0.0);
        // Repaints: none until the fade starts, then capped at ~30 fps.
        assert!((blink(0.1, true).1 - (BLINK_HALF - 0.1)).abs() < 1e-5);
        assert!(blink(BLINK_HALF + 0.01, true).1 <= BLINK_FADE_FRAME + 1e-6);
        assert!(blink(BLINK_HALF + 0.01, true).1 >= BLINK_FADE_FRAME - 1e-6);
    }

    #[test]
    fn blinking_repaints_only_a_few_times_per_period() {
        let count = |fade: bool| {
            let (mut t, mut frames) = (0.0f32, 0);
            while t < 10.0 * BLINK_HALF {
                t += blink(t, fade).1;
                frames += 1;
            }
            frames as f32 / 5.0
        };
        let (hard, faded) = (count(false), count(true));
        assert!(hard <= 2.5, "hard toggle: {hard} repaints per period");
        assert!(faded <= 15.0, "fades: {faded} repaints per period");
    }

    /// Run frames at 60 fps until the scroll position rests; returns the positions seen.
    fn run(s: &mut SmoothScroll, now: &mut f64, max: f32) -> Vec<f32> {
        let mut seen = Vec::new();
        for _ in 0..200 {
            let (p, wake) = s.tick(*now, max);
            seen.push(p);
            if wake == ScrollWake::Idle {
                return seen;
            }
            *now += 1.0 / 60.0;
        }
        panic!("never settled: {seen:?}");
    }

    #[test]
    fn wheel_scroll_eases_and_rests_on_whole_lines() {
        let mut s = SmoothScroll::default();
        let mut now = 5.0;
        s.scroll_by(3.0, now, 100.0, true);
        let seen = run(&mut s, &mut now, 100.0);
        assert!(seen.len() > 3, "animates over several frames: {seen:?}");
        assert!(seen.windows(2).all(|w| w[1] >= w[0]), "monotonic: {seen:?}");
        assert!(seen.iter().any(|p| p.fract() != 0.0), "passes through sub-line offsets");
        assert_eq!(*seen.last().unwrap(), 3.0);
        assert_eq!(split_position(3.0, 100, 18.0), (3, 0.0), "no partial line at rest");

        // Clamped at the top of the scrollback and at the bottom.
        s.scroll_by(500.0, now, 100.0, true);
        assert_eq!(*run(&mut s, &mut now, 100.0).last().unwrap(), 100.0);
        s.scroll_by(-1000.0, now, 100.0, true);
        assert_eq!(*run(&mut s, &mut now, 100.0).last().unwrap(), 0.0);
    }

    #[test]
    fn touchpad_scroll_follows_then_settles_on_a_line() {
        let mut s = SmoothScroll::default();
        let mut now = 1.0;
        // Precise deltas every 8 ms add up to 2.35 lines.
        for _ in 0..47 {
            s.scroll_by(0.05, now, 50.0, true);
            let (p, wake) = s.tick(now, 50.0);
            assert!(wake != ScrollWake::Idle);
            assert!(p <= s.to + 1e-4);
            now += 0.008;
        }
        let (p, wake) = s.tick(now, 50.0);
        assert!((p - 2.35).abs() < 0.05, "follows the fingers: {p}");
        assert!(matches!(wake, ScrollWake::After(d) if d > 0.0 && d <= SCROLL_SETTLE), "{wake:?}");
        now += SCROLL_SETTLE as f64;
        let seen = run(&mut s, &mut now, 50.0);
        assert_eq!(*seen.last().unwrap(), 2.0, "rounds to the nearest line: {seen:?}");
        let (offset, px) = split_position(*seen.last().unwrap(), 50, 18.0);
        assert_eq!((offset, px), (2, 0.0));
    }

    #[test]
    fn split_position_reveals_the_line_above() {
        assert_eq!(split_position(0.5, 10, 20.0), (0, 10.0));
        assert_eq!(split_position(2.25, 10, 20.0), (2, 5.0));
        assert_eq!(split_position(10.0, 10, 20.0), (10, 0.0));
        assert_eq!(split_position(12.0, 10, 20.0), (10, 0.0), "clamped");
        assert_eq!(split_position(-1.0, 10, 20.0), (0, 0.0));
    }

    #[test]
    fn output_shifts_and_jumps_keep_the_state_consistent() {
        let mut s = SmoothScroll::default();
        s.scroll_by(4.0, 0.0, 100.0, true);
        s.applied = 2;
        s.shift(3);
        assert_eq!(s.applied, 5);
        assert_eq!(s.position(10.0), 7.0);
        s.jump(0);
        assert_eq!((s.position(10.0), s.applied), (0.0, 0));
    }
}
