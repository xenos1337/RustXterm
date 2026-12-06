//! Find in terminal: a search over the screen and the scrollback (alacritty's
//! regex search) and the compact find bar shown at the terminal's top-right.
//! Matches are collected in chunks within a per-frame time budget, so even a
//! huge scrollback never stalls a frame.

use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Id, Key, Layout, Modifiers, Painter, Rect, Response,
    Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder,
};

use crate::{motion, theme, ui_kit};

/// Matches kept for highlighting and counting; past this the count shows "N+".
pub const MAX_MATCHES: usize = 10_000;
/// Lines searched per chunk (a chunk always ends at the end of a logical line).
const CHUNK_LINES: i32 = 2_000;
/// Time spent per frame collecting matches.
const SCAN_BUDGET: Duration = Duration::from_millis(4);
/// While output arrives, matches are recomputed at most this often (s).
const RESCAN_INTERVAL: f64 = 0.25;
/// Find bar size.
pub const BAR_W: f32 = 384.0;
pub const BAR_H: f32 = 34.0;
const BUTTON: f32 = 24.0;
const COUNT_W: f32 = 66.0;

/// Characters that are special in a regex (`regex_syntax::is_meta_character`).
const META: &str = "\\.+*?()|[]{}^$#&-~";

/// The regex for `query`: escaped unless `regex`, with an explicit case flag
/// (alacritty would otherwise use "smart case").
pub fn pattern(query: &str, case_sensitive: bool, regex: bool) -> String {
    let mut p = String::with_capacity(query.len() * 2 + 5);
    p.push_str(if case_sensitive { "(?-i)" } else { "(?i)" });
    if regex {
        p.push_str(query);
    } else {
        for c in query.chars() {
            if META.contains(c) {
                p.push('\\');
            }
            p.push(c);
        }
    }
    p
}

/// `point` moved inside the grid (stale points after output, a resize or a clear).
fn clamp_point<T>(term: &Term<T>, point: Point) -> Point {
    let line = point.line.max(term.topmost_line()).min(term.bottommost_line());
    Point::new(line, point.column.min(term.last_column()))
}

/// The search: query, options and the matches found in the buffer.
#[derive(Default)]
pub struct Search {
    pub query: String,
    pub case_sensitive: bool,
    pub regex: bool,
    compiled: Option<RegexSearch>,
    compiled_for: Option<(String, bool, bool)>,
    /// The query is not a valid regular expression.
    pub invalid: bool,
    /// Matches in the buffer, top to bottom (at most [`MAX_MATCHES`]).
    pub matches: Vec<Match>,
    /// More than [`MAX_MATCHES`] matches exist.
    pub capped: bool,
    /// Next line to collect matches from (`None` = done).
    scan: Option<Line>,
    /// The emphasised match.
    pub current: Option<Match>,
}

impl Search {
    /// Compile the query if it or an option changed; returns whether it did.
    pub fn update_pattern(&mut self) -> bool {
        let key = (self.query.clone(), self.case_sensitive, self.regex);
        if self.compiled_for.as_ref() == Some(&key) {
            return false;
        }
        self.compiled = None;
        self.invalid = false;
        if !self.query.is_empty() {
            match RegexSearch::new(&pattern(&self.query, self.case_sensitive, self.regex)) {
                Ok(r) => self.compiled = Some(r),
                Err(_) => self.invalid = true,
            }
        }
        self.compiled_for = Some(key);
        self.matches.clear();
        self.capped = false;
        self.scan = self.compiled.as_ref().map(|_| Line(i32::MIN));
        true
    }

    pub fn active(&self) -> bool {
        self.compiled.is_some()
    }

    /// Collect the matches again (the content changed); the current match is
    /// re-anchored once the scan completes.
    pub fn rescan(&mut self) {
        self.matches.clear();
        self.capped = false;
        self.scan = self.compiled.as_ref().map(|_| Line(i32::MIN));
    }

    pub fn scanning(&self) -> bool {
        self.scan.is_some()
    }

    /// Collect matches for up to `budget`; returns true once all are found.
    pub fn scan<T>(&mut self, term: &Term<T>, budget: Duration) -> bool {
        let (Some(regex), Some(from)) = (self.compiled.as_mut(), self.scan) else {
            self.scan = None;
            return true;
        };
        let started = Instant::now();
        let bottom = term.bottommost_line();
        let last = term.last_column();
        let mut line = from.max(term.topmost_line());
        let mut next = None;
        'chunks: while line <= bottom {
            let chunk_end = Line(line.0.saturating_add(CHUNK_LINES - 1).min(bottom.0));
            let end = term.line_search_right(Point::new(chunk_end, last));
            for m in RegexIter::new(Point::new(line, Column(0)), end, Direction::Right, term, &mut *regex) {
                if self.matches.len() >= MAX_MATCHES {
                    self.capped = true;
                    break 'chunks;
                }
                self.matches.push(m);
            }
            line = end.line + 1;
            if line <= bottom && started.elapsed() >= budget {
                next = Some(line);
                break;
            }
        }
        self.scan = next;
        if next.is_some() {
            return false;
        }
        self.reanchor();
        true
    }

    /// After a rescan, point the current match at the found match nearest to where it was.
    fn reanchor(&mut self) {
        let Some(cur) = self.current.clone() else { return };
        if self.matches.is_empty() {
            self.current = None;
            return;
        }
        if self.matches.binary_search_by(|m| m.start().cmp(cur.start())).is_err() {
            let i = self.matches.partition_point(|m| m.start() < cur.start());
            self.current = Some(self.matches[i.min(self.matches.len() - 1)].clone());
        }
    }

    /// 1-based position of the current match among all matches, once known.
    pub fn index(&self) -> Option<usize> {
        let cur = self.current.as_ref()?;
        if self.scanning() {
            return None;
        }
        self.matches.binary_search_by(|m| m.start().cmp(cur.start())).ok().map(|i| i + 1)
    }

    /// Select the first match for a new query: the old match if it still
    /// matches there, else the nearest one at or above `bottom` (the newest
    /// output in view), wrapping around.
    pub fn select_initial<T>(&mut self, term: &Term<T>, bottom: Point) -> Option<Match> {
        let old = self.current.take();
        if !self.scanning() && !self.capped {
            let n = self.matches.len();
            if n == 0 {
                return None;
            }
            let i = match &old {
                Some(old) => {
                    let i = self.matches.partition_point(|m| m.start() < old.start());
                    if i < n { i } else { 0 }
                }
                None => self.matches.partition_point(|m| *m.start() <= bottom).checked_sub(1).unwrap_or(n - 1),
            };
            self.current = Some(self.matches[i].clone());
            return self.current.clone();
        }
        let regex = self.compiled.as_mut()?;
        let found = match old {
            Some(old) => {
                let origin = clamp_point(term, *old.start());
                term.search_next(regex, origin, Direction::Right, Side::Left, None)
            }
            None => term.search_next(regex, clamp_point(term, bottom), Direction::Left, Side::Left, None),
        };
        self.current = found.clone();
        found
    }

    /// Move to the next (or previous) match, wrapping around the buffer.
    pub fn step<T>(&mut self, term: &Term<T>, backwards: bool, bottom: Point) -> Option<Match> {
        if self.current.is_none() {
            return self.select_initial(term, bottom);
        }
        let cur = self.current.clone()?;
        if !self.scanning() && !self.capped && !self.matches.is_empty()
            && let Ok(i) = self.matches.binary_search_by(|m| m.start().cmp(cur.start()))
        {
            let n = self.matches.len();
            let j = if backwards { (i + n - 1) % n } else { (i + 1) % n };
            self.current = Some(self.matches[j].clone());
            return self.current.clone();
        }
        let regex = self.compiled.as_mut()?;
        let start = clamp_point(term, *cur.start());
        let found = if backwards {
            let origin = start.sub(term, Boundary::None, 1);
            term.search_next(regex, origin, Direction::Left, Side::Left, None)
        } else {
            let origin = start.add(term, Boundary::None, 1);
            term.search_next(regex, origin, Direction::Right, Side::Left, None)
        };
        if found.is_some() {
            self.current = found;
        }
        self.current.clone()
    }

    /// Matches overlapping lines `top..=bottom` other than the current one.
    pub fn visible(&self, top: Line, bottom: Line) -> impl Iterator<Item = &Match> {
        let first = self.matches.partition_point(|m| m.end().line < top);
        let current = self.current.as_ref();
        self.matches[first..]
            .iter()
            .take_while(move |m| m.start().line <= bottom)
            .filter(move |m| Some(*m) != current)
    }

    /// "3 / 17", "17+", "No results", "Invalid".
    pub fn count_label(&self) -> Option<String> {
        if self.invalid {
            return Some("Invalid".into());
        }
        if !self.active() {
            return None;
        }
        let total = self.matches.len();
        if self.scanning() {
            return Some(format!("{total}…"));
        }
        if total == 0 && self.current.is_none() {
            return Some("No results".into());
        }
        let plus = if self.capped { "+" } else { "" };
        Some(match self.index() {
            Some(i) => format!("{i} / {total}{plus}"),
            None => format!("{total}{plus}"),
        })
    }
}

/// What the view has to do after [`FindBar::prepare`].
#[derive(Default)]
pub struct Prepared {
    /// Scroll so this match is visible.
    pub reveal: Option<Match>,
    /// Repaint after this many seconds (0 = right away).
    pub repaint: Option<f32>,
}

/// What the user did in the find bar this frame.
#[derive(Default)]
pub struct BarOutput {
    /// Closed (Escape / close button): give the terminal its focus back.
    pub closed: bool,
    /// The query or an option changed, or a step was asked for: repaint.
    pub changed: bool,
}

/// Find bar state, kept per terminal.
#[derive(Default)]
pub struct FindBar {
    pub search: Search,
    pub open: bool,
    /// Give the input focus and select its text next frame.
    focus_input: bool,
    /// Steps asked for (F3 / Shift+F3, Enter, the arrow buttons): `true` = backwards.
    pending_step: Option<bool>,
    /// A new query needs its first match picked.
    pick_initial: bool,
    /// Output / grid signature the matches were collected for, and when.
    scanned_for: (u64, usize, usize, usize),
    scanned_at: f64,
    /// The input had keyboard focus last frame (egui drops it before Escape is seen).
    input_had_focus: bool,
}

impl FindBar {
    pub fn open(&mut self) {
        self.open = true;
        self.focus_input = true;
    }

    /// Find next / previous; opens the bar (focusing the input) when there is nothing to find yet.
    pub fn request_step(&mut self, backwards: bool) {
        if self.search.query.is_empty() {
            self.open();
        } else {
            self.open = true;
            self.pending_step = Some(backwards);
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.pending_step = None;
        self.search.current = None;
        self.search.matches = Vec::new();
        self.search.scan = None;
        // Search again (and pick a first match) when reopened.
        self.search.compiled_for = None;
    }

    /// Per-frame search work, before the terminal is drawn. `signature` changes
    /// with the content (output counter, grid size, scrollback size); `bottom`
    /// is the last visible cell.
    pub fn prepare<T>(&mut self, term: &Term<T>, signature: (u64, usize, usize, usize), now: f64, bottom: Point) -> Prepared {
        let mut out = Prepared::default();
        if !self.open {
            return out;
        }
        if self.search.update_pattern() {
            self.scanned_for = signature;
            self.scanned_at = now;
            self.pick_initial = self.search.active();
            if !self.search.active() {
                self.search.current = None;
            }
        } else if signature != self.scanned_for && self.search.active() {
            let wait = RESCAN_INTERVAL - (now - self.scanned_at);
            if wait <= 0.0 {
                self.scanned_for = signature;
                self.scanned_at = now;
                self.search.rescan();
            } else {
                out.repaint = Some(wait as f32);
            }
        }
        if !self.search.scan(term, SCAN_BUDGET) {
            out.repaint = Some(0.0);
        }
        let step = self.pending_step.take();
        if std::mem::take(&mut self.pick_initial) {
            // The first match of a new (or reopened) search; a pending F3 lands here too.
            out.reveal = self.search.select_initial(term, bottom);
        } else if let Some(back) = step && self.search.active() {
            out.reveal = self.search.step(term, back, bottom);
        }
        out
    }

    /// Draw the bar at the top-right of `area` (on top of the terminal) and handle its input.
    pub fn bar(&mut self, ui: &mut Ui, area: Rect, id: Id) -> BarOutput {
        let mut out = BarOutput::default();
        let ctx = ui.ctx().clone();
        let t = motion::appear(&ctx, id.with("find-appear"), motion::NORMAL);
        let (_, dy) = motion::popup_motion(t);
        let alpha = motion::fade_in(t);
        let rect = bar_rect(area).translate(vec2(0.0, if t >= 1.0 { 0.0 } else { dy }));
        // Clicks on the bar's padding must not reach the terminal underneath.
        ui.interact(rect, id.with("find-bg"), Sense::click());

        let mut painter = ui.painter_at(rect.expand(16.0));
        painter.multiply_opacity(alpha);
        let radius = CornerRadius::same(theme::RADIUS_CARD);
        painter.add(ui.style().visuals.popup_shadow.as_shape(rect, radius));
        painter.rect(rect, radius, theme::BG_ELEVATED(), Stroke::new(1.0, theme::BORDER()), StrokeKind::Inside);

        let input_id = id.with("find-input");
        let had_focus = std::mem::replace(&mut self.input_had_focus, false);
        let (escape, enter, shift) = ui.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter), i.modifiers.shift));
        if had_focus && escape {
            self.close();
            out.closed = true;
            return out;
        }
        if ctx.memory(|m| m.has_focus(input_id)) && enter {
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            self.pending_step = Some(shift);
            out.changed = true;
        }
        if std::mem::take(&mut self.focus_input) {
            ctx.memory_mut(|m| m.request_focus(input_id));
            let mut state = egui::text_edit::TextEditState::load(&ctx, input_id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str(&self.search.query)));
            state.store(&ctx, input_id);
        }

        let inner = rect.shrink2(vec2(5.0, 4.0));
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt(id.with("find-bar"))
                .max_rect(inner)
                .layout(Layout::left_to_right(Align::Center)),
        );
        child.multiply_opacity(alpha);
        child.spacing_mut().item_spacing.x = 2.0;
        let fixed = COUNT_W + 5.0 * BUTTON + 8.0 * child.spacing().item_spacing.x + 6.0;
        let input_w = (inner.width() - fixed).max(60.0);
        let before = (self.search.query.clone(), self.search.case_sensitive, self.search.regex);

        let edit = TextEdit::singleline(&mut self.search.query)
            .id(input_id)
            .hint_text("Find")
            .desired_width(input_w)
            .return_key(None);
        let input = ui_kit::input(&mut child, edit);
        if self.search.invalid {
            child.painter().rect_stroke(input.rect, theme::RADIUS_CONTROL, Stroke::new(1.0, theme::BAD()), StrokeKind::Inside);
        }
        self.input_had_focus = input.has_focus();

        let (count_rect, _) = child.allocate_exact_size(vec2(COUNT_W, BUTTON), Sense::hover());
        if let Some(label) = self.search.count_label() {
            let none = self.search.invalid || (self.search.matches.is_empty() && !self.search.scanning());
            let color = if none { theme::BAD() } else { theme::TEXT_DIM() };
            child.painter().text(
                count_rect.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(theme::FONT_SMALL),
                color,
            );
        }

        let case = self.search.case_sensitive;
        if bar_button(&mut child, case, |p, r, c| glyph_text(p, r, "Aa", FontId::proportional(12.0), c))
            .on_hover_text("Match case")
            .clicked()
        {
            self.search.case_sensitive = !case;
        }
        let regex = self.search.regex;
        if bar_button(&mut child, regex, |p, r, c| glyph_text(p, r, ".*", FontId::monospace(12.0), c))
            .on_hover_text("Regular expression")
            .clicked()
        {
            self.search.regex = !regex;
        }
        child.add_space(4.0);
        if bar_button(&mut child, false, |p, r, c| chevron(p, r.center(), -1.0, c))
            .on_hover_text("Previous match (Shift+Enter)")
            .clicked()
        {
            self.pending_step = Some(true);
            out.changed = true;
        }
        if bar_button(&mut child, false, |p, r, c| chevron(p, r.center(), 1.0, c))
            .on_hover_text("Next match (Enter)")
            .clicked()
        {
            self.pending_step = Some(false);
            out.changed = true;
        }
        if bar_button(&mut child, false, |p, r, c| cross(p, r.center(), c))
            .on_hover_text("Close (Escape)")
            .clicked()
        {
            self.close();
            out.closed = true;
            return out;
        }
        if before != (self.search.query.clone(), self.search.case_sensitive, self.search.regex) {
            out.changed = true;
        }
        // Clicking a button keeps typing in the input.
        if out.changed && !input.has_focus() {
            ctx.memory_mut(|m| m.request_focus(input_id));
        }
        out
    }
}

/// Where the find bar goes inside `area` (the terminal minus its scrollbar).
pub fn bar_rect(area: Rect) -> Rect {
    let w = BAR_W.min(area.width() - 16.0).max(160.0);
    Rect::from_min_size(pos2(area.right() - 8.0 - w, area.top() + 8.0), vec2(w, BAR_H))
}

/// A 24px icon button of the find bar; `on` = toggled (accent).
fn bar_button(ui: &mut Ui, on: bool, paint: impl FnOnce(&Painter, Rect, Color32)) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(BUTTON, BUTTON), Sense::click());
    let ctx = ui.ctx();
    let hovered = response.hovered();
    let hover_fill = motion::fade_color(ctx, response.id.with("fill"), hovered, Color32::TRANSPARENT, theme::BG_HOVER());
    let fill = motion::mix(hover_fill, theme::BG_ACTIVE(), motion::toggle(ctx, response.id.with("on"), on, motion::FAST));
    let idle = motion::fade_color(ctx, response.id.with("fg"), hovered, theme::TEXT_DIM(), theme::TEXT());
    let color = motion::mix(idle, theme::ACCENT(), motion::toggle(ctx, response.id.with("on-fg"), on, motion::FAST));
    let painter = ui.painter();
    if fill.a() > 0 {
        painter.rect_filled(rect, 4.0, fill);
    }
    paint(painter, rect, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn glyph_text(painter: &Painter, rect: Rect, text: &str, font: FontId, color: Color32) {
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, color);
}

/// A 1.5px chevron pointing up (`dir` = -1) or down (1).
fn chevron(painter: &Painter, c: egui::Pos2, dir: f32, color: Color32) {
    let points = vec![c + vec2(-4.0, -2.0 * dir), c + vec2(0.0, 2.0 * dir), c + vec2(4.0, -2.0 * dir)];
    painter.add(Shape::line(points, Stroke::new(1.5, color)));
}

fn cross(painter: &Painter, c: egui::Pos2, color: Color32) {
    let s = Stroke::new(1.5, color);
    painter.line_segment([c + vec2(-3.5, -3.5), c + vec2(3.5, 3.5)], s);
    painter.line_segment([c + vec2(3.5, -3.5), c + vec2(-3.5, 3.5)], s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;
    use crate::terminal::Terminal;

    fn term_with(text: &str) -> Terminal {
        let ctx = egui::Context::default();
        let mut term = Terminal::new(&ctx, &Settings::default());
        term.resize(40, 5, 8.0, 16.0);
        term.feeder().feed(text.replace('\n', "\r\n").as_bytes());
        term
    }

    fn search(term: &Terminal, query: &str, case: bool, regex: bool) -> Search {
        let mut s = Search { query: query.into(), case_sensitive: case, regex, ..Default::default() };
        s.update_pattern();
        let core = term.core.lock();
        assert!(s.scan(&core.term, Duration::from_secs(5)));
        s
    }

    fn bottom(term: &Terminal) -> Point {
        let core = term.core.lock();
        Point::new(core.term.bottommost_line(), core.term.last_column())
    }

    #[test]
    fn patterns_escape_literals_and_set_case() {
        assert_eq!(pattern("a.b", false, false), r"(?i)a\.b");
        assert_eq!(pattern("C:\\x (1)", true, false), r"(?-i)C:\\x \(1\)");
        assert_eq!(pattern("a.b", true, true), "(?-i)a.b");
    }

    #[test]
    fn case_and_regex_options() {
        let text = "Error one\nerror two\nERROR three\nwarning 42\nerr.or\n";
        let term = term_with(&format!("{}{text}", "filler\n".repeat(20)));
        assert_eq!(search(&term, "error", false, false).matches.len(), 3);
        assert_eq!(search(&term, "error", true, false).matches.len(), 1);
        assert_eq!(search(&term, "Error", true, false).matches.len(), 1);
        assert_eq!(search(&term, "err.or", false, false).matches.len(), 1, "literal dot");
        assert_eq!(search(&term, "r+or", false, false).matches.len(), 0, "literal plus");
        assert_eq!(search(&term, "r+or", false, true).matches.len(), 3, "regex");
        assert_eq!(search(&term, "e.r.or", false, true).matches.len(), 1, "regex dot");
        assert_eq!(search(&term, r"\d+", false, true).matches.len(), 1);
        let bad = search(&term, "(", false, true);
        assert!(bad.invalid && !bad.active() && bad.count_label().as_deref() == Some("Invalid"));
        assert_eq!(search(&term, "nothing", false, false).count_label().as_deref(), Some("No results"));
        // The scrollback is searched too.
        assert_eq!(search(&term, "filler", false, false).matches.len(), 20);
    }

    #[test]
    fn next_and_previous_wrap_and_count() {
        let term = term_with("foo 1\nbar\nfoo 2\nfoo 3\nbaz\nend");
        let mut s = search(&term, "foo", false, false);
        assert_eq!(s.matches.len(), 3);
        let b = bottom(&term);
        let core = term.core.lock();
        // The first match is the newest one at or above the bottom.
        let first = s.select_initial(&core.term, b).unwrap();
        assert_eq!(first, s.matches[2]);
        assert_eq!(s.count_label().as_deref(), Some("3 / 3"));
        s.step(&core.term, false, b);
        assert_eq!(s.count_label().as_deref(), Some("1 / 3"), "next wraps to the top");
        s.step(&core.term, true, b);
        assert_eq!(s.index(), Some(3), "previous wraps to the bottom");
        s.step(&core.term, true, b);
        s.step(&core.term, true, b);
        assert_eq!(s.index(), Some(1));
    }

    #[test]
    fn stepping_without_the_cache_uses_alacritty_search() {
        let term = term_with("foo 1\nbar\nfoo 2\nfoo 3\nbaz\nend");
        let mut s = search(&term, "foo", false, false);
        let b = bottom(&term);
        let core = term.core.lock();
        let all = s.matches.clone();
        // Pretend the matches were capped: navigation still walks and wraps.
        s.capped = true;
        assert_eq!(s.select_initial(&core.term, b).unwrap(), all[2]);
        assert_eq!(s.step(&core.term, false, b).unwrap(), all[0]);
        assert_eq!(s.step(&core.term, false, b).unwrap(), all[1]);
        assert_eq!(s.step(&core.term, true, b).unwrap(), all[0]);
        assert_eq!(s.step(&core.term, true, b).unwrap(), all[2]);
    }

    #[test]
    fn scanning_in_chunks_finds_everything() {
        let lines: String = (0..5000).map(|i| format!("line {i} {}\n", if i % 7 == 0 { "hit" } else { "" })).collect();
        let term = term_with(&lines);
        let mut s = Search { query: "hit".into(), ..Default::default() };
        s.update_pattern();
        let core = term.core.lock();
        let mut rounds = 0;
        while !s.scan(&core.term, Duration::ZERO) {
            rounds += 1;
        }
        assert!(rounds >= 1, "zero budget splits the work");
        assert_eq!(s.matches.len(), (0..5000).filter(|i| i % 7 == 0).count());
        assert!(s.matches.windows(2).all(|w| w[0].start() < w[1].start()), "sorted top to bottom");
        let top = s.matches[0].start().line;
        assert_eq!(s.visible(top, top + 6).count(), 1);
    }
}
