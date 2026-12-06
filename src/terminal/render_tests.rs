//! Headless tests of the terminal look & feel: cell metrics, smooth scrolling,
//! word selection, copying, the find bar and idle repaints.

use std::time::Duration;

use egui::{pos2, vec2, Event, FullOutput, Id, Modifiers, PointerButton, RawInput, Rect, ViewportId};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use super::view::{self, ViewOutput, ViewParams, ViewState};
use super::{BackendCmd, Terminal};
use crate::clipboard::Clipboard;
use crate::config::Settings;

struct Harness {
    ctx: egui::Context,
    term: Terminal,
    state: ViewState,
    rx: UnboundedReceiver<BackendCmd>,
    time: f64,
}

impl Harness {
    fn new(settings: &Settings) -> Harness {
        let ctx = egui::Context::default();
        crate::fonts::install_fonts(&ctx, &settings.font_name);
        let term = Terminal::new(&ctx, settings);
        let (tx, rx) = unbounded_channel();
        term.set_backend(Some(tx));
        let mut h = Harness { ctx, term, state: ViewState::default(), rx, time: 0.0 };
        h.frame(settings, vec![]);
        h.frame(settings, vec![]);
        h
    }

    /// One 60 fps frame of an 800x600 focused window; returns the view output and egui's.
    fn frame_full(&mut self, settings: &Settings, events: Vec<Event>) -> (ViewOutput, FullOutput) {
        self.time += 1.0 / 60.0;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            focused: true,
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut result = None;
        let mut clipboard = Clipboard::new();
        let params = ViewParams { settings, font_size: 14.0, font_generation: 1, ended: false, border: None };
        let (term, state) = (&mut self.term, &mut self.state);
        let mut full = self.ctx.run_ui(raw, |ui| {
            result = Some(view::show(ui, Id::unique("render-test-term"), term, state, &params, &mut clipboard));
        });
        full.textures_delta.clear();
        (result.unwrap(), full)
    }

    fn frame(&mut self, settings: &Settings, events: Vec<Event>) -> ViewOutput {
        self.frame_full(settings, events).0
    }

    fn offset(&self) -> usize {
        self.term.core.lock().term.grid().display_offset()
    }

    fn feed(&self, text: &str) {
        self.term.feeder().feed(text.replace('\n', "\r\n").as_bytes());
    }
}

fn wheel(lines: f32) -> Event {
    Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, lines),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    }
}

fn repaint_delay(full: &FullOutput) -> Duration {
    full.viewport_output.get(&ViewportId::ROOT).map_or(Duration::MAX, |v| v.repaint_delay)
}

#[test]
fn line_height_and_letter_spacing_change_the_grid_and_the_reported_pixels() {
    let base = Settings::default();
    let mut h = Harness::new(&base);
    let (cols, rows) = (h.term.size.cols, h.term.size.rows);
    let tall = Settings { line_height: 2.0, ..base.clone() };
    h.frame(&tall, vec![]);
    let (tcols, trows) = (h.term.size.cols, h.term.size.rows);
    assert_eq!(tcols, cols, "line height keeps the columns");
    assert!(trows * 2 <= rows + 1 && trows * 2 + 2 >= rows, "{rows} rows -> {trows}");
    let wide = Settings { letter_spacing: 4.0, ..base.clone() };
    h.frame(&wide, vec![]);
    assert!(h.term.size.cols < cols, "letter spacing fits fewer columns: {cols} -> {}", h.term.size.cols);
    assert_eq!(h.term.size.rows, rows);

    // The size sent to the server matches the grid and the cell metrics.
    let resizes: Vec<_> = std::iter::from_fn(|| h.rx.try_recv().ok())
        .filter_map(|c| match c {
            BackendCmd::Resize { cols, rows, pixel_width, pixel_height } => Some((cols, rows, pixel_width, pixel_height)),
            _ => None,
        })
        .collect();
    let (c, r, pw, ph) = *resizes.last().unwrap();
    assert_eq!((c as usize, r as usize), (h.term.size.cols, h.term.size.rows));
    assert_eq!(pw % c, 0, "pixel width is cols × cell width");
    assert_eq!(ph % r, 0);
    let (_, _, _, tall_ph) = resizes.iter().find(|x| x.1 as usize == trows).copied().unwrap();
    assert!(tall_ph / trows as u16 > ph / r, "taller cells report taller pixels");
}

#[test]
fn cell_metrics_math() {
    let cell = view::cell_size(8.0, 16.0, 1.0, 1.0, 0.0);
    assert_eq!(cell, vec2(8.0, 16.0));
    let cell = view::cell_size(8.0, 16.0, 1.25, 1.5, 2.0);
    assert_eq!(cell.x, 10.0);
    assert_eq!(cell.y * 1.25, (16.0f32 * 1.5 * 1.25).ceil(), "rows are whole physical pixels");
    assert_eq!(view::cell_size(8.0, 16.0, 1.0, 1.0, -20.0).x, 1.0, "never collapses");
    assert_eq!(view::grid_size(vec2(800.0, 600.0), vec2(10.0, 20.0)), (80, 30));
    assert_eq!(view::grid_size(vec2(805.0, 619.0), vec2(10.0, 20.0)), (80, 30));
    assert_eq!(view::grid_size(vec2(5.0, 5.0), vec2(10.0, 20.0)), (2, 1));
}

#[test]
fn smooth_wheel_scroll_animates_and_rests_on_whole_lines() {
    let settings = Settings::default();
    let mut h = Harness::new(&settings);
    for i in 0..300 {
        h.feed(&format!("line {i}\n"));
    }
    h.frame(&settings, vec![Event::PointerMoved(pos2(300.0, 300.0))]);
    h.frame(&settings, vec![wheel(2.0)]);
    let mut offsets = vec![h.offset()];
    let mut partial = false;
    for _ in 0..30 {
        let (_, full) = h.frame_full(&settings, vec![]);
        offsets.push(h.offset());
        partial |= h.state_scroll_px() > 0.0;
        if repaint_delay(&full) == Duration::MAX {
            break;
        }
    }
    let lines = 2 * settings.wheel_scroll_lines as usize;
    assert_eq!(*offsets.last().unwrap(), lines, "{offsets:?}");
    assert!(offsets.windows(2).all(|w| w[1] >= w[0]));
    assert!(offsets.iter().filter(|o| **o > 0 && **o < lines).count() >= 2, "passes through: {offsets:?}");
    assert!(partial, "sub-line pixel offsets while moving");
    assert_eq!(h.state_scroll_px(), 0.0, "no partial line at rest");

    // Without smooth scrolling the wheel jumps right away.
    let instant = Settings { smooth_scrolling: false, ..settings.clone() };
    h.frame(&instant, vec![wheel(1.0)]);
    assert_eq!(h.offset(), lines + instant.wheel_scroll_lines as usize);

    // Typing jumps back to the bottom (scroll on keypress).
    h.frame(&settings, vec![Event::Text("x".into())]);
    assert_eq!(h.offset(), 0);
}

#[test]
fn wheel_goes_to_the_application_without_animation() {
    let settings = Settings::default();
    let mut h = Harness::new(&settings);
    for i in 0..100 {
        h.feed(&format!("line {i}\n"));
    }
    h.feed("\x1b[?1000h\x1b[?1006h");
    h.frame(&settings, vec![Event::PointerMoved(pos2(300.0, 300.0))]);
    let out = h.frame(&settings, vec![wheel(1.0)]);
    assert_eq!(String::from_utf8_lossy(&out.local).matches("\x1b[<64;").count(), 3);
    assert_eq!(h.offset(), 0);
}

#[test]
fn scroll_on_output_and_new_output_keep_the_view() {
    let settings = Settings { smooth_scrolling: false, ..Settings::default() };
    let mut h = Harness::new(&settings);
    for i in 0..100 {
        h.feed(&format!("line {i}\n"));
    }
    h.frame(&settings, vec![Event::PointerMoved(pos2(300.0, 300.0))]);
    h.frame(&settings, vec![wheel(2.0)]);
    assert_eq!(h.offset(), 6);
    h.feed("more\n");
    h.frame(&settings, vec![]);
    assert_eq!(h.offset(), 7, "the view stays on the same text");
    let follow = Settings { scroll_on_output: true, ..settings.clone() };
    h.feed("again\n");
    h.frame(&follow, vec![]);
    assert_eq!(h.offset(), 0, "scroll on output jumps to the bottom");
}

fn double_click(h: &mut Harness, settings: &Settings, col: usize) {
    // The text starts at the padding; cells are measured by the view.
    let cell_w = h.cell_width();
    let click = |p| {
        [true, false].map(|pressed| Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE })
    };
    // A click far away first, so this is never counted as a triple click.
    let away = pos2(700.0, 500.0);
    h.frame(settings, vec![Event::PointerMoved(away)]);
    for e in click(away) {
        h.frame(settings, vec![e]);
    }
    let p = pos2(settings.padding + (col as f32 + 0.5) * cell_w, settings.padding + 4.0);
    h.frame(settings, vec![Event::PointerMoved(p)]);
    for _ in 0..2 {
        h.frame(settings, vec![Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        h.frame(settings, vec![Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
    }
}

#[test]
fn double_click_uses_the_word_separators_and_selects_urls() {
    let settings = Settings { copy_on_select: false, ..Settings::default() };
    let mut h = Harness::new(&settings);
    h.feed("path/to/file.txt key=value https://example.com:8080/a?b=c, done");
    double_click(&mut h, &settings, 9);
    assert_eq!(h.term.selection_text().as_deref(), Some("path/to/file.txt"));

    let slash = Settings { word_separators: format!("{}/", crate::config::DEFAULT_WORD_SEPARATORS), ..settings.clone() };
    h.term.apply_settings(&slash);
    double_click(&mut h, &slash, 9);
    assert_eq!(h.term.selection_text().as_deref(), Some("file.txt"));
    double_click(&mut h, &slash, 21);
    assert_eq!(h.term.selection_text().as_deref(), Some("value"), "= separates");

    // A URL is selected whole even though ':' and '=' are separators.
    double_click(&mut h, &slash, 33);
    assert_eq!(h.term.selection_text().as_deref(), Some("https://example.com:8080/a?b=c"));
}

#[test]
fn copy_trims_trailing_whitespace_when_set() {
    use alacritty_terminal::index::{Column, Line, Point, Side};
    use alacritty_terminal::selection::{Selection, SelectionType};
    let settings = Settings::default();
    let h = Harness::new(&settings);
    h.feed("foo   bar\nbaz   qux");
    // A selection that ends inside a run of spaces keeps them (alacritty only
    // drops spaces at the very end of a line).
    let select = |end: Point| {
        let mut sel = Selection::new(SelectionType::Simple, Point::new(Line(0), Column(0)), Side::Left);
        sel.update(end, Side::Right);
        h.term.core.lock().term.selection = Some(sel);
    };
    select(Point::new(Line(1), Column(5)));
    assert_eq!(h.term.selection_text().as_deref(), Some("foo   bar\nbaz"));
    select(Point::new(Line(0), Column(4)));
    assert_eq!(h.term.selection_text().as_deref(), Some("foo"));
    h.term.apply_settings(&Settings { trim_trailing_whitespace: false, ..settings });
    assert_eq!(h.term.selection_text().as_deref(), Some("foo  "));
    select(Point::new(Line(1), Column(5)));
    assert_eq!(h.term.selection_text().as_deref(), Some("foo   bar\nbaz   "));
}

#[test]
fn find_bar_highlights_steps_and_closes() {
    let settings = Settings::default();
    let mut h = Harness::new(&settings);
    for i in 0..200 {
        h.feed(&format!("row {i} {}\n", if i % 50 == 0 { "needle" } else { "hay" }));
    }
    h.state.open_find();
    h.frame(&settings, vec![]);
    assert!(h.state.find_open());
    let out = h.frame(&settings, vec![Event::Text("needle".into())]);
    assert!(out.input.is_empty(), "typing in the find bar never reaches the terminal");
    for _ in 0..3 {
        h.frame(&settings, vec![]);
    }
    assert_eq!(h.find_label().as_deref(), Some("4 / 4"));
    // F3 / Shift+F3 (bound by the app) wrap around; the view follows the match.
    h.state.find_next(false);
    h.frame(&settings, vec![]);
    assert_eq!(h.find_label().as_deref(), Some("1 / 4"));
    assert!(h.offset() > 0, "scrolled to the match in the scrollback");
    h.state.find_next(true);
    h.frame(&settings, vec![]);
    assert_eq!(h.find_label().as_deref(), Some("4 / 4"));
    // Escape in the input closes the bar and gives the terminal its keys back.
    let escape = Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    h.frame(&settings, vec![escape]);
    assert!(!h.state.find_open());
    h.frame(&settings, vec![]);
    let out = h.frame(&settings, vec![Event::Text("z".into())]);
    assert_eq!(out.input, b"z");
}

#[test]
fn idle_terminal_requests_no_repaints() {
    let settings = Settings::default();
    let mut h = Harness::new(&settings);
    h.feed("hello");
    for _ in 0..10 {
        h.frame(&settings, vec![]);
    }
    let (_, full) = h.frame_full(&settings, vec![]);
    assert_eq!(repaint_delay(&full), Duration::MAX, "idle = no repaints");

    // Typing glides the cursor for a few frames, then stops repainting.
    let (_, full) = h.frame_full(&settings, vec![]);
    assert_eq!(repaint_delay(&full), Duration::MAX);
    h.feed("!");
    let (_, full) = h.frame_full(&settings, vec![]);
    assert_eq!(repaint_delay(&full), Duration::ZERO, "the glide animates");
    for _ in 0..10 {
        h.frame(&settings, vec![]);
    }
    let (_, full) = h.frame_full(&settings, vec![]);
    assert_eq!(repaint_delay(&full), Duration::MAX);

    // A blinking cursor wakes up only for its next change, not every frame.
    let blink = Settings { cursor_blink: true, ..settings.clone() };
    h.term.apply_settings(&blink);
    let (_, full) = h.frame_full(&blink, vec![]);
    let d = repaint_delay(&full);
    assert!(d > Duration::from_millis(100) && d <= Duration::from_millis(530), "{d:?}");
}

/// The colour of each piece of text drawn in `full`.
fn text_colors(full: &FullOutput) -> Vec<(String, egui::Color32)> {
    full.shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.galley.job.sections[0].format.color)),
            _ => None,
        })
        .collect()
}

#[test]
fn new_colours_show_on_the_next_frame() {
    let settings = Settings::default();
    let mut h = Harness::new(&settings);
    let mut changed = settings.clone();
    changed.palette.background = [1, 2, 3];
    assert!(h.term.apply_colors(&changed));
    assert!(!h.term.apply_colors(&changed), "same colours: no change");
    let (_, full) = h.frame_full(&settings, vec![]);
    let bg = egui::Color32::from_rgb(1, 2, 3);
    assert!(full.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == bg)));
    assert!(h.term.apply_colors(&Settings { highlight_output: false, ..changed }));
}

#[test]
fn a_web_log_line_is_highlighted_across_its_wrap() {
    let settings = Settings::default();
    let mut h = Harness::new(&settings);
    let cols = alacritty_terminal::grid::Dimensions::columns(&h.term.core.lock().term);
    // Made-up data: a documentation address (RFC 5737) and example.com (RFC 2606).
    let url = "https://example.com/blog/2026/10/how-terminals-wrap-long-lines.html";
    let request = r#"203.0.113.42 - - "GET /images/logo.png HTTP/1.1" 404 512"#;
    // Pad so that the link starts 10 columns before the end of the row and wraps.
    let pad = " ".repeat(cols.saturating_sub(10 + request.len() + 2).max(1));
    h.feed(&format!(r#"{request}{pad} "{url}" "Mozilla/5.0""#));
    let colors = text_colors(&h.frame_full(&settings, vec![]).1);
    let color_of = |text: &str| colors.iter().find(|(t, _)| t == text).map(|(_, c)| *c);
    let ansi = |i: usize| egui::Color32::from_rgb(settings.palette.ansi[i][0], settings.palette.ansi[i][1], settings.palette.ansi[i][2]);
    assert_eq!(color_of("203.0.113.42"), Some(ansi(13)), "{colors:?}");
    assert_eq!(color_of("GET"), Some(ansi(14)), "{colors:?}");
    assert_eq!(color_of("404"), Some(ansi(11)), "{colors:?}");
    // Both rows of the wrapped link, including the part that has no "https://" of its own.
    let wrap = request.len() + pad.len() + 2;
    assert!(wrap < cols && cols - wrap < url.len(), "the link should wrap: {cols} columns");
    let (first_row, second_row) = url.split_at(cols - wrap);
    assert_eq!(color_of(first_row), Some(ansi(12)), "{colors:?}");
    assert_eq!(color_of(second_row), Some(ansi(12)), "{colors:?}");
}

#[test]
fn keywords_are_coloured_unless_the_program_coloured_them() {
    let settings = Settings::default();
    let mut h = Harness::new(&settings);
    h.feed("build failed, tests ok\n\x1b[35mmagenta error\x1b[0m");
    let (_, full) = h.frame_full(&settings, vec![]);
    let colors = text_colors(&full);
    let color_of = |text: &str| colors.iter().find(|(t, _)| t == text).map(|(_, c)| *c);
    let ansi = |i: usize| egui::Color32::from_rgb(settings.palette.ansi[i][0], settings.palette.ansi[i][1], settings.palette.ansi[i][2]);
    assert_eq!(color_of("failed"), Some(ansi(9)), "{colors:?}");
    assert_eq!(color_of("ok"), Some(ansi(10)), "{colors:?}");
    assert_eq!(color_of("magenta error"), Some(ansi(5)), "{colors:?}");

    // Turned off, the whole line is one run in the default colour.
    let off = Settings { highlight_output: false, ..settings };
    h.term.apply_colors(&off);
    let colors = text_colors(&h.frame_full(&off, vec![]).1);
    assert!(colors.iter().any(|(t, _)| t == "build failed, tests ok"), "{colors:?}");
}

impl Harness {
    fn state_scroll_px(&self) -> f32 {
        self.state.debug_scroll_px()
    }

    fn cell_width(&self) -> f32 {
        self.state.debug_cell().x
    }

    fn find_label(&self) -> Option<String> {
        self.state.debug_find_label()
    }
}
