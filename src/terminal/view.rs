//! egui widget that renders a terminal grid and turns user input into bytes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions, Grid, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::{COUNT, Colors};
use alacritty_terminal::term::search::Match;
use alacritty_terminal::term::{Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{Color as AColor, CursorShape, NamedColor};
use egui::text::{LayoutJob, TextFormat};
use egui::{
    pos2, vec2, Color32, CornerRadius, CursorIcon, Event, EventFilter, FontId, Id, Key, LayerId,
    Mesh, Modifiers, MouseWheelUnit, Order, PointerButton, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};

use super::find::FindBar;
use super::input::{self, KeyContext, MouseAction, MouseButton};
use super::smooth::{self, CursorGlide, ScrollWake, SmoothScroll};
use super::{boxdraw, highlight, select, Listener, Terminal};
use crate::clipboard::Clipboard;
use crate::config::{HighlightRules, Palette, ScrollbarMode, Settings};
use crate::fonts::term_font;
use crate::{motion, theme};

const SCROLLBAR_WIDTH: f32 = 10.0;
const MULTI_CLICK: Duration = Duration::from_millis(400);
const POINTER_BUTTONS: [PointerButton; 3] =
    [PointerButton::Primary, PointerButton::Middle, PointerButton::Secondary];
const REPORT_BUTTONS: [MouseButton; 3] = [MouseButton::Left, MouseButton::Middle, MouseButton::Right];
/// Keys that must reach the terminal instead of moving egui's keyboard focus.
const FOCUS_FILTER: EventFilter = EventFilter {
    tab: true,
    horizontal_arrows: true,
    vertical_arrows: true,
    escape: true,
};

/// Give keyboard focus back to the terminal after the user clicked one of its own
/// overlays. `request_focus` resets the focus-lock filter, so re-apply it right away.
fn refocus(ui: &Ui, response: &egui::Response) {
    response.request_focus();
    ui.memory_mut(|m| m.set_focus_lock_filter(response.id, FOCUS_FILTER));
}

/// What the cell metrics were measured for: font size, scale, font generation,
/// line height and letter spacing.
type MetricsKey = (u32, u32, u64, u32, u32);

pub struct ViewState {
    font: FontId,
    paint: GridPaint,
    metrics: Option<(MetricsKey, Vec2, f32)>,
    /// Drawn cursor position (smooth cursor).
    glide: CursorGlide,
    /// Wheel scroll position (smooth scrolling) and its pixel shift this frame.
    scroll: SmoothScroll,
    scroll_px: f32,
    /// Output counter seen last frame.
    seen_output: u64,
    find: FindBar,
    /// To wake the UI when the find bar is driven from outside a frame.
    ctx: Option<egui::Context>,
    selecting: bool,
    report_button: Option<MouseButton>,
    last_report_cell: Option<(usize, usize)>,
    last_press: Option<(Instant, Pos2)>,
    click_count: u32,
    wheel_accum: f32,
    menu: Option<(Pos2, u64)>,
    scroll_grab: Option<f32>,
    blink_epoch: Instant,
    pub focus_requested: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        ViewState {
            font: term_font(0.0),
            paint: GridPaint::default(),
            metrics: None,
            glide: CursorGlide::default(),
            scroll: SmoothScroll::default(),
            scroll_px: 0.0,
            seen_output: 0,
            find: FindBar::default(),
            ctx: None,
            selecting: false,
            report_button: None,
            last_report_cell: None,
            last_press: None,
            click_count: 0,
            wheel_accum: 0.0,
            menu: None,
            scroll_grab: None,
            blink_epoch: Instant::now(),
            focus_requested: true,
        }
    }
}

impl ViewState {
    /// Open the find bar ("Find in terminal") and focus its input.
    pub fn open_find(&mut self) {
        self.find.open();
        self.wake();
    }

    /// Jump to the next (or previous) match of the find bar's text ("Find next");
    /// opens the bar when there is nothing to find yet.
    pub fn find_next(&mut self, backwards: bool) {
        self.find.request_step(backwards);
        self.wake();
    }

    /// The find bar is shown.
    pub fn find_open(&self) -> bool {
        self.find.open
    }

    fn wake(&self) {
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
impl ViewState {
    pub(crate) fn debug_scroll_px(&self) -> f32 {
        self.scroll_px
    }

    pub(crate) fn debug_cell(&self) -> Vec2 {
        self.metrics.map_or(Vec2::ZERO, |m| m.1)
    }

    pub(crate) fn debug_find_label(&self) -> Option<String> {
        self.find.search.count_label()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndedKey {
    Close,
    Restart,
    Save,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    SaveOutput,
    ToggleLogging,
    /// Turn output highlighting (`Settings::highlight_output`) on or off everywhere.
    ToggleHighlight,
}

#[derive(Default)]
pub struct ViewOutput {
    /// Bytes the user typed (to be sent to the backend, and to others with MultiExec).
    pub input: Vec<u8>,
    /// Bytes for this terminal only (mouse/wheel reports, focus reports,
    /// alternate-scroll arrows); never broadcast with MultiExec.
    pub local: Vec<u8>,
    /// Text the user wants to paste (the app may confirm multi-line pastes first).
    pub paste: Option<String>,
    pub ended_key: Option<EndedKey>,
    pub interacted: bool,
    pub has_focus: bool,
    pub zoom_steps: i32,
    pub action: Option<MenuAction>,
    pub open_url: Option<String>,
}

pub struct ViewParams<'a> {
    pub settings: &'a Settings,
    pub font_size: f32,
    pub font_generation: u64,
    pub ended: bool,
    pub border: Option<Color32>,
}

fn c32(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

fn index_color(i: usize, colors: &Colors, palette: &Palette) -> Color32 {
    if let Some(rgb) = colors[i] {
        return Color32::from_rgb(rgb.r, rgb.g, rgb.b);
    }
    let bg = c32(palette.background);
    match i {
        0..=258 => c32(palette.indexed(i)),
        // DimBlack ..= DimWhite
        259..=266 => lerp_color(bg, c32(palette.ansi[i - 259]), 0.66),
        267 => c32(palette.foreground),
        268 => lerp_color(bg, c32(palette.foreground), 0.66),
        _ => c32(palette.foreground),
    }
}

fn resolve(color: AColor, colors: &[Color32; COUNT]) -> Color32 {
    match color {
        AColor::Spec(rgb) => Color32::from_rgb(rgb.r, rgb.g, rgb.b),
        AColor::Indexed(i) => colors[i as usize],
        AColor::Named(n) => colors[n as usize],
    }
}

/// Foreground/background of a cell after bold, dim, inverse and hidden attributes.
fn cell_colors(cell: &Cell, colors: &[Color32; COUNT], bold_as_bright: bool) -> (Color32, Color32) {
    let flags = cell.flags;
    let mut fg = cell.fg;
    if bold_as_bright && flags.contains(Flags::BOLD) && !flags.contains(Flags::DIM) {
        fg = match fg {
            AColor::Named(n) if (n as usize) < 8 => AColor::Named(n.to_bright()),
            AColor::Named(NamedColor::Foreground) => AColor::Named(NamedColor::BrightForeground),
            AColor::Indexed(i) if i < 8 => AColor::Indexed(i + 8),
            other => other,
        };
    }
    let mut fg_c = resolve(fg, colors);
    let mut bg_c = resolve(cell.bg, colors);
    if flags.contains(Flags::DIM) {
        fg_c = lerp_color(bg_c, fg_c, 0.66);
    }
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg_c, &mut bg_c);
    }
    if flags.contains(Flags::HIDDEN) {
        fg_c = bg_c;
    }
    (fg_c, bg_c)
}

/// Glyph advance and row height of `font` (points).
fn measure(ctx: &egui::Context, font: &FontId) -> (f32, f32) {
    ctx.fonts_mut(|f| {
        let sample = "M".repeat(100);
        let galley = f.layout_no_wrap(sample, font.clone(), Color32::WHITE);
        let advance = (galley.size().x / 100.0).max(1.0);
        (advance, f.row_height(font).max(1.0))
    })
}

/// Cell size from the font's advance and row height, the line height factor and
/// the extra letter spacing (points); rows are whole physical pixels.
pub(crate) fn cell_size(advance: f32, font_h: f32, ppp: f32, line_height: f32, letter_spacing: f32) -> Vec2 {
    let w = (advance + letter_spacing).max(1.0);
    let h = ((font_h * line_height * ppp).ceil() / ppp).max(1.0);
    vec2(w, h)
}

/// Columns and rows that fit `area` (at least 2 × 1).
pub(crate) fn grid_size(area: Vec2, cell: Vec2) -> (usize, usize) {
    let cols = ((area.x / cell.x).floor() as usize).max(2);
    let rows = ((area.y / cell.y).floor() as usize).max(1);
    (cols, rows)
}

/// The characters of `line`, one per column.
fn line_chars(term: &Term<Listener>, line: Line) -> Vec<char> {
    let grid = term.grid();
    (0..grid.columns()).map(|c| grid[Point::new(line, Column(c))].c).collect()
}

fn in_grid(term: &Term<Listener>, point: Point) -> bool {
    let grid = term.grid();
    grid.columns() > 0
        && point.line >= grid.topmost_line()
        && point.line <= grid.bottommost_line()
        && point.column.0 < grid.columns()
}

/// Most screen rows read as one line for output highlighting. Soft-wrapped output is
/// highlighted as the line it was printed as, so a link or log line split by the wrap
/// still matches, while a huge unbroken line (minified files) stays cheap to scan.
const HIGHLIGHT_MAX_ROWS: i32 = 16;

/// Run output highlighting over grid lines `first..=last` (clamped to the grid) and hand
/// each span to `emit` with the grid line it is on. Rows soft-wrapped into one another
/// are highlighted together and their spans split per row.
fn highlight_rows(grid: &Grid<Cell>, rules: HighlightRules, first: i32, last: i32, mut emit: impl FnMut(i32, highlight::Span)) {
    let cols = grid.columns();
    if cols == 0 {
        return;
    }
    let (top, bottom) = (grid.topmost_line().0, grid.bottommost_line().0);
    let (first, last) = (first.max(top), last.min(bottom));
    let wraps = |line: i32| grid[Line(line)][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
    // Start where the line the first drawn row belongs to starts.
    let mut line = first;
    while line > top && first - line < HIGHLIGHT_MAX_ROWS - 1 && wraps(line - 1) {
        line -= 1;
    }
    let mut text = Vec::new();
    while line <= last {
        let start = line;
        let mut end = line;
        while end < bottom && end - start < HIGHLIGHT_MAX_ROWS - 1 && wraps(end) {
            end += 1;
        }
        text.clear();
        for l in start..=end {
            let row = &grid[Line(l)];
            text.extend((0..cols).map(|c| {
                let cell = &row[Column(c)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) { '\0' } else { cell.c }
            }));
        }
        for span in highlight::find(&text, rules) {
            for l in start.max(first)..=end.min(last) {
                let row_start = (l - start) as usize * cols;
                let (s, e) = (span.start.max(row_start), span.end.min(row_start + cols));
                if s < e {
                    emit(l, highlight::Span { start: s - row_start, end: e - row_start, kind: span.kind });
                }
            }
        }
        line = end + 1;
    }
}

fn url_at(term: &Term<Listener>, point: Point) -> Option<String> {
    if !in_grid(term, point) {
        return None;
    }
    if let Some(link) = term.grid()[point].hyperlink() {
        return Some(link.uri().to_owned());
    }
    let text = line_chars(term, point.line);
    let (start, end) = select::url_span(&text, point.column.0)?;
    Some(text[start..=end].iter().collect())
}

/// Double-click on a plain-text URL selects the whole URL (word separators such
/// as `:` or `=` would otherwise cut it).
fn url_selection(term: &Term<Listener>, point: Point) -> Option<Selection> {
    if !in_grid(term, point) {
        return None;
    }
    let (start, end) = select::url_span(&line_chars(term, point.line), point.column.0)?;
    if point.column.0 < start {
        return None;
    }
    let mut sel = Selection::new(SelectionType::Simple, Point::new(point.line, Column(start)), Side::Left);
    sel.update(Point::new(point.line, Column(end)), Side::Right);
    Some(sel)
}

/// Inputs to the grid paint commands. The scrollbar, search results, cursor
/// overlays, bell and input handling remain live on every frame.
#[derive(PartialEq)]
struct GridStyle {
    metrics: MetricsKey,
    origin: Pos2,
    cols: usize,
    rows: usize,
    offset: i32,
    selection: Option<SelectionRange>,
    block_cursor: Option<(i32, usize)>,
    cursor_color: Color32,
    default_bg: Color32,
    selection_bg: Color32,
    colors: [Color32; COUNT],
    highlight: Option<HighlightRules>,
    bold_as_bright: bool,
}

#[derive(Default)]
struct GridPaint {
    style: Option<GridStyle>,
    atlas: Option<Arc<egui::Galley>>,
    cells: Vec<Cell>,
    backgrounds: Vec<BgRect>,
    powerline: Vec<boxdraw::Powerline>,
    shapes: Vec<Shape>,
}

impl GridPaint {
    /// Output and animations skip the snapshot. For a quiet frame, compare
    /// the actual cells too. Output can arrive between reading the counter
    /// and locking the grid, and the emulator always damages the cursor.
    fn reuse(&mut self, grid: &Grid<Cell>, style: GridStyle, atlas: Option<Arc<egui::Galley>>) -> bool {
        if let Some(atlas) = atlas {
            // Quiet frames never show a partially scrolled row. Only the
            // highlighter reads the preceding row and adjoining soft wraps.
            let mut first = -style.offset;
            let mut last = first + style.rows as i32 - 1;
            if style.highlight.is_some() {
                first = (first - HIGHLIGHT_MAX_ROWS).max(grid.topmost_line().0);
                last = (last + HIGHLIGHT_MAX_ROWS - 1).min(grid.bottommost_line().0);
            }
            let rows = || (first..=last).map(|line| &grid[Line(line)][..]);
            if self.style.as_ref() == Some(&style)
                && self.atlas.as_ref().is_some_and(|old| Arc::ptr_eq(old, &atlas))
                && self.cells.chunks_exact(style.cols).eq(rows())
            {
                return true;
            }
            self.cells.clear();
            for row in rows() {
                self.cells.extend_from_slice(row);
            }
            self.style = Some(style);
            self.atlas = Some(atlas);
        } else {
            self.cells.clear();
            self.style = None;
            self.atlas = None;
        }
        self.backgrounds.clear();
        self.powerline.clear();
        self.shapes.clear();
        false
    }
}

struct BgRect {
    row: i32,
    col: usize,
    cols: usize,
    color: Color32,
}

/// A glyph under a gliding or fading block cursor, redrawn in the cursor's text colour.
#[derive(Clone, Copy)]
struct UnderCursor {
    row: i32,
    col: usize,
    width: usize,
    c: char,
    fg: Color32,
    /// Text colour on the cursor.
    inv: Color32,
    italic: bool,
    bold: bool,
}

/// The cursor as drawn this frame.
struct CursorDraw {
    /// Fractional cell position (x = column, y = row).
    pos: Vec2,
    /// Target cell, for the IME.
    cell: (i32, usize),
    shape: CursorShape,
    wide: bool,
    alpha: f32,
    /// A block drawn on top (gliding or fading) instead of as an inverted cell.
    overlay: bool,
}

struct TextRun {
    row: i32,
    col: usize,
    text: String,
    pending_spaces: usize,
    cells: usize,
    fg: Color32,
    italic: bool,
    underline: bool,
    strike: bool,
    bold: bool,
}

impl TextRun {
    fn same_style(&self, fg: Color32, italic: bool, underline: bool, strike: bool, bold: bool) -> bool {
        self.fg == fg
            && self.italic == italic
            && self.underline == underline
            && self.strike == strike
            && self.bold == bold
    }
}

struct SpecialGlyph {
    row: i32,
    col: usize,
    c: char,
    fg: Color32,
}

fn flush_run(run: Option<TextRun>, runs: &mut Vec<TextRun>) {
    if let Some(r) = run && (!r.text.trim().is_empty() || r.underline || r.strike) {
        runs.push(r);
    }
}

/// Ctrl+C: copy the selection and clear it (so the next Ctrl+C interrupts), like
/// Windows Terminal; without a selection (or with the option off) send ^C.
fn ctrl_c(term: &Terminal, clipboard: &mut Clipboard, settings: &Settings, ended: bool, out: &mut ViewOutput) {
    match term.selection_text() {
        Some(text) if settings.ctrl_c_copies_selection || ended => {
            clipboard.set(&text);
            term.clear_selection();
        }
        _ if !ended => out.input.push(0x03),
        _ => {}
    }
}

pub fn show(
    ui: &mut Ui,
    id: Id,
    term: &mut Terminal,
    state: &mut ViewState,
    params: &ViewParams<'_>,
    clipboard: &mut Clipboard,
) -> ViewOutput {
    let mut out = ViewOutput::default();
    let ctx = ui.ctx().clone();
    let ppp = ctx.pixels_per_point();
    let settings = params.settings;
    state.font.size = params.font_size;
    let font = state.font.clone();

    state.ctx.get_or_insert_with(|| ctx.clone());
    let now = ctx.input(|i| i.time);
    let reduced = motion::reduced();
    let smooth_cursor = settings.smooth_cursor && !reduced;
    let smooth_scroll = settings.smooth_scrolling && !reduced;

    let metrics_key: MetricsKey = (
        params.font_size.to_bits(),
        ppp.to_bits(),
        params.font_generation,
        settings.line_height.to_bits(),
        settings.letter_spacing.to_bits(),
    );
    let (cell, font_row_h) = match state.metrics {
        Some((k, c, h)) if k == metrics_key => (c, h),
        _ => {
            let (advance, font_h) = measure(&ctx, &font);
            let c = cell_size(advance, font_h, ppp, settings.line_height, settings.letter_spacing);
            state.metrics = Some((metrics_key, c, font_h));
            (c, font_h)
        }
    };

    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    let response = ui.interact(rect, id, Sense::click_and_drag());
    // "Never" gives the scrollbar's strip to the text.
    let sb_w = if settings.scrollbar == ScrollbarMode::Never { 0.0 } else { SCROLLBAR_WIDTH };
    let sb_rect = Rect::from_min_max(pos2(rect.right() - sb_w, rect.top()), rect.max);
    let menu_id = id.with("ctx-menu");
    let find_rect = state
        .find
        .open
        .then(|| super::find::bar_rect(Rect::from_min_max(rect.min, pos2(rect.right() - sb_w, rect.bottom()))));

    let pad = settings.padding;
    let text_rect = Rect::from_min_max(
        rect.min + vec2(pad, pad),
        pos2(
            (rect.max.x - pad - sb_w).max(rect.min.x + pad + cell.x * 2.0),
            (rect.max.y - pad).max(rect.min.y + pad + cell.y),
        ),
    );
    let (cols, rows) = grid_size(text_rect.size(), cell);
    if rect.width() > 4.0 * cell.x && rect.height() > 2.0 * cell.y {
        term.resize(cols, rows, cell.x * ppp, cell.y * ppp);
    }
    let cols = term.size.cols;
    let rows = term.size.rows;

    // ------------------------------------------------------- scroll sync
    // Output, pastes and menu actions move the view between frames: new output
    // while scrolled back keeps the same text in view (the animation moves
    // along), anything else jumps.
    let output_now = term.output_count();
    let new_output = output_now.wrapping_sub(state.seen_output);
    state.seen_output = output_now;
    {
        let mut core = term.core.lock();
        if new_output > 0 && settings.scroll_on_output && core.term.grid().display_offset() > 0 {
            core.term.scroll_display(Scroll::Bottom);
        }
        let offset = core.term.grid().display_offset();
        let applied = state.scroll.applied;
        if offset > applied && applied > 0 && new_output > 0 {
            state.scroll.shift(offset - applied);
        } else if offset != applied {
            state.scroll.jump(offset);
        }
    }

    // ---------------------------------------------------------------- focus
    // egui surrenders focus on clicks outside the widget, which includes our own
    // scrollbar and context menu: take it right back for those.
    let (any_press, any_click, hover_pos) =
        ui.input(|i| (i.pointer.any_pressed(), i.pointer.any_click(), i.pointer.hover_pos()));
    let over_scrollbar = ui.rect_contains_pointer(sb_rect);
    let menu_layer = LayerId::new(Order::Foreground, menu_id);
    let over_menu =
        state.menu.is_some() && hover_pos.is_some_and(|p| ctx.layer_id_at(p) == Some(menu_layer));
    // Clicks in the find bar belong to the bar.
    let over_find = find_rect.is_some_and(|r| hover_pos.is_some_and(|p| r.contains(p)));
    let take_focus = (response.hovered() && any_press && !over_find)
        || ((over_scrollbar || over_menu) && (any_press || any_click));
    if take_focus || state.focus_requested {
        response.request_focus();
        if !state.focus_requested {
            out.interacted = true;
        }
        state.focus_requested = false;
    }
    let has_focus = response.has_focus();
    out.has_focus = has_focus;
    if has_focus {
        ui.memory_mut(|m| m.set_focus_lock_filter(id, FOCUS_FILTER));
    }

    let (events, mods, window_focused) = ui.input(|i| (i.events.clone(), i.modifiers, i.focused));
    let mode = {
        let mut core = term.core.lock();
        let focused = has_focus && window_focused;
        if core.term.is_focused != focused {
            core.term.is_focused = focused;
            if core.term.mode().contains(TermMode::FOCUS_IN_OUT) && !params.ended {
                out.local.extend_from_slice(if focused { b"\x1b[I" } else { b"\x1b[O" });
            }
        }
        *core.term.mode()
    };
    let keys = term.key_options();
    let kctx = KeyContext {
        app_cursor: mode.contains(TermMode::APP_CURSOR),
        backspace_ctrl_h: match keys.backspace {
            crate::session::BackspaceKey::Default => settings.backspace_sends_ctrl_h,
            crate::session::BackspaceKey::Del => false,
            crate::session::BackspaceKey::CtrlH => true,
        },
        home_end: keys.home_end,
        function_keys: keys.function_keys,
        delete_sends_del: keys.delete_sends_del,
        enter_sends_crlf: keys.enter_sends_crlf,
        target: term.key_target(),
        ctrl_backspace: settings.ctrl_backspace,
        alt_is_meta: settings.alt_is_meta,
    };

    // ------------------------------------------------------------- keyboard
    // App shortcuts (Settings → Keyboard) were taken out of the input already.
    let menu_open = state.menu.is_some();
    if has_focus {
        // macOS: the character Option typed, already sent as Meta + key.
        let mut skip_text = false;
        for (index, event) in events.iter().enumerate() {
            match event {
                Event::Text(_) if std::mem::take(&mut skip_text) => {}
                Event::Text(text) => {
                    if params.ended {
                        match text.as_str() {
                            "r" | "R" => out.ended_key = Some(EndedKey::Restart),
                            "s" | "S" => out.ended_key = Some(EndedKey::Save),
                            _ => {}
                        }
                    } else {
                        out.input.extend(input::text_to_bytes(text, mods, &kctx));
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    physical_key,
                    ..
                } => {
                    let m = *modifiers;
                    skip_text = false;
                    if menu_open && *key == Key::Escape {
                        // Closes the context menu; must not reach the remote.
                        continue;
                    }
                    // The Control key (on macOS not Cmd, which is for shortcuts).
                    let ctrl_only = m.ctrl && !m.shift && !m.alt && !m.mac_cmd;
                    if ctrl_only && *key == Key::C {
                        ctrl_c(term, clipboard, settings, params.ended, &mut out);
                        continue;
                    }
                    if params.ended {
                        if *key == Key::Enter {
                            out.ended_key = Some(EndedKey::Close);
                        }
                        continue;
                    }
                    if ctrl_only && *key == Key::V && settings.ctrl_v_pastes {
                        out.paste = clipboard.get();
                        continue;
                    }
                    // macOS: Option types characters (å, ∑); as Meta it sends ESC
                    // and the key's own character instead.
                    if crate::keybinds::MAC && m.alt && !m.ctrl && !m.mac_cmd && kctx.alt_is_meta
                        && let Some(c) = input::meta_char(*key, m.shift)
                    {
                        out.input.extend([0x1b, c]);
                        skip_text = true;
                        continue;
                    }
                    // Ctrl+Alt is AltGr on Windows: type the layout's character
                    // (e.g. "@" for Ctrl+Alt+Q on a German keyboard).
                    if m.ctrl && m.alt {
                        if crate::keybinds::text_follows(&events, index) {
                            continue;
                        }
                        if let Some(text) = crate::keylayout::altgr_text(*key, *physical_key, m.shift) {
                            out.input.extend_from_slice(text.as_bytes());
                            continue;
                        }
                    }
                    if let Some(bytes) = input::key_to_bytes(*key, m, &kctx) {
                        out.input.extend(bytes);
                    }
                }
                // Copy/paste events only come from text-field style input (the app
                // turns them into keys for terminals); treat Copy like Ctrl+C.
                Event::Copy => ctrl_c(term, clipboard, settings, params.ended, &mut out),
                // Shift+Delete (with any other modifiers) or Ctrl+X.
                Event::Cut if !params.ended => {
                    if mods.shift {
                        if let Some(bytes) = input::key_to_bytes(Key::Delete, mods, &kctx) {
                            out.input.extend(bytes);
                        }
                    } else {
                        out.input.push(0x18);
                    }
                }
                Event::Paste(text) if !params.ended => out.paste = Some(text.clone()),
                Event::Ime(egui::ImeEvent::Commit(text)) if !params.ended => {
                    out.input.extend_from_slice(text.as_bytes());
                }
                _ => {}
            }
        }
        if !out.input.is_empty() {
            state.blink_epoch = Instant::now();
            if settings.scroll_on_keypress {
                term.core.lock().term.scroll_display(Scroll::Bottom);
            }
        }
    }

    // ---------------------------------------------------------------- mouse
    let hovered = response.hovered() && !over_find;
    let reporting = mode.intersects(TermMode::MOUSE_MODE) && !params.ended;
    let mouse_mode = reporting && !mods.shift;
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let (pointer, pressed, released, down) = ui.input(|i| {
        (
            i.pointer.latest_pos(),
            POINTER_BUTTONS.map(|b| i.pointer.button_pressed(b)),
            POINTER_BUTTONS.map(|b| i.pointer.button_released(b)),
            POINTER_BUTTONS.map(|b| i.pointer.button_down(b)),
        )
    });
    let pointer_moved = events.iter().any(|e| matches!(e, Event::PointerMoved(_)));

    let scroll_px_prev = state.scroll_px;
    let cell_at = |pos: Pos2| -> (usize, usize, Side) {
        let x = (pos.x - text_rect.left()) / cell.x;
        let y = (pos.y - text_rect.top() - scroll_px_prev) / cell.y;
        let col = (x.floor().max(0.0) as usize).min(cols - 1);
        let row = (y.floor().max(0.0) as usize).min(rows - 1);
        let side = if x >= cols as f32 {
            Side::Right
        } else if x < 0.0 || x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (col, row, side)
    };
    // Grid point of a visible cell. Call under the same core lock where the point is
    // used, so new output cannot change the display offset in between.
    let to_point = |t: &Term<Listener>, col: usize, row: usize| {
        Point::new(Line(row as i32 - t.grid().display_offset() as i32), Column(col))
    };

    if hovered {
        ctx.set_cursor_icon(if mouse_mode { CursorIcon::Default } else { CursorIcon::Text });
    }

    if let Some(pos) = pointer {
        let (col, row, side) = cell_at(pos);
        if mouse_mode {
            for (i, b) in REPORT_BUTTONS.iter().enumerate() {
                if pressed[i] && hovered {
                    out.local.extend(input::mouse_report(*b, MouseAction::Press, col, row, mods, sgr));
                    state.report_button = Some(*b);
                    state.last_report_cell = Some((col, row));
                }
            }
            let moved = state.last_report_cell != Some((col, row));
            if let Some(b) = state.report_button {
                let held = REPORT_BUTTONS.iter().position(|x| *x == b).is_some_and(|i| down[i]);
                let drag = mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION);
                if held && drag && moved {
                    out.local.extend(input::mouse_report(b, MouseAction::Drag, col, row, mods, sgr));
                    state.last_report_cell = Some((col, row));
                }
            } else if hovered && pointer_moved && moved && mode.contains(TermMode::MOUSE_MOTION) {
                // Mode 1003: report motion even without a button held.
                let b = MouseButton::NoButton;
                out.local.extend(input::mouse_report(b, MouseAction::Drag, col, row, mods, sgr));
                state.last_report_cell = Some((col, row));
            }
        } else {
            // Selection with the primary button.
            if pressed[0] && hovered {
                let now = Instant::now();
                let multi = state
                    .last_press
                    .is_some_and(|(t, p)| now - t < MULTI_CLICK && p.distance(pos) < 6.0);
                state.click_count = if multi { state.click_count % 3 + 1 } else { 1 };
                state.last_press = Some((now, pos));
                let mut core = term.core.lock();
                let point = to_point(&core.term, col, row);
                // Ctrl+click (Cmd+click on macOS) opens links.
                if mods.command && state.click_count == 1 && let Some(url) = url_at(&core.term, point) {
                    out.open_url = Some(url);
                }
                if out.open_url.is_none() {
                    let mut continue_selecting = true;
                    let ty = match state.click_count {
                        1 if mods.alt => SelectionType::Block,
                        1 => SelectionType::Simple,
                        2 => SelectionType::Semantic,
                        _ => SelectionType::Lines,
                    };
                    let extend = mods.shift && state.click_count == 1 && core.term.selection.is_some();
                    if extend {
                        if let Some(sel) = core.term.selection.as_mut() {
                            sel.update(point, side);
                        }
                    } else if let Some(url) = (ty == SelectionType::Semantic).then(|| url_selection(&core.term, point)).flatten() {
                        // Fixed span: dragging must not shrink it, so it is done (and copied) now.
                        core.term.selection = Some(url);
                        if let Some(text) = core.term.selection_to_string() {
                            if settings.copy_on_select {
                                clipboard.set(&text);
                            }
                            clipboard.set_primary(&text);
                        }
                        continue_selecting = false;
                    } else {
                        core.term.selection = Some(Selection::new(ty, point, side));
                    }
                    state.selecting = continue_selecting;
                }
            }
            if pressed[1] && hovered && !params.ended && settings.middle_click_paste {
                // Linux: the PRIMARY selection (the last text selected anywhere).
                out.paste = clipboard.get_primary();
            }
            if pressed[2] && hovered {
                if settings.right_click_paste && !mods.ctrl && !params.ended {
                    out.paste = clipboard.get();
                } else {
                    state.menu = Some((pos, ctx.cumulative_frame_nr()));
                }
            }
        }
        // Extend the selection while dragging (even if the application enabled
        // mouse reporting mid-drag).
        if state.selecting {
            let mut core = term.core.lock();
            if down[0] {
                // Auto-scroll while dragging above or below the text area.
                if pos.y < text_rect.top() {
                    core.term.scroll_display(Scroll::Delta(1));
                    ctx.request_repaint_after(Duration::from_millis(30));
                } else if pos.y > text_rect.bottom() {
                    core.term.scroll_display(Scroll::Delta(-1));
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
            }
            let point = to_point(&core.term, col, row);
            if let Some(sel) = core.term.selection.as_mut() {
                sel.update(point, side);
            }
        }
    }

    // Releases are handled regardless of the pointer position and the mouse mode, and
    // a button that is no longer down counts as released, so nothing gets stuck.
    if state.selecting && (released[0] || !down[0]) {
        state.selecting = false;
        let mut core = term.core.lock();
        let empty = core.term.selection.as_ref().is_none_or(|s| s.is_empty());
        if empty {
            core.term.selection = None;
        } else if settings.copy_on_select || crate::clipboard::HAS_PRIMARY {
            drop(core);
            if let Some(text) = term.selection_text() {
                if settings.copy_on_select {
                    clipboard.set(&text);
                }
                clipboard.set_primary(&text);
            }
        }
    }
    if let Some(b) = state.report_button {
        let i = REPORT_BUTTONS.iter().position(|x| *x == b);
        if i.is_none_or(|i| released[i] || !down[i]) {
            if reporting {
                let (col, row) = pointer
                    .map(|p| {
                        let (c, r, _) = cell_at(p);
                        (c, r)
                    })
                    .or(state.last_report_cell)
                    .unwrap_or((0, 0));
                out.local.extend(input::mouse_report(b, MouseAction::Release, col, row, mods, sgr));
            }
            state.report_button = None;
        }
    }
    if !mouse_mode && state.report_button.is_none() {
        state.last_report_cell = None;
    }

    // ---------------------------------------------------------------- wheel
    // Keys (Shift+PageUp, typing) and selection auto-scroll moved the view: jump.
    {
        let offset = term.core.lock().term.grid().display_offset();
        if offset != state.scroll.applied {
            state.scroll.jump(offset);
        }
    }
    // `hovered` is false over the scrollbar (a separate widget), so also check the rect.
    if hovered || ui.rect_contains_pointer(rect) {
        for event in &events {
            if let Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } = event
            {
                if modifiers.command {
                    if delta.y > 0.0 {
                        out.zoom_steps += 1;
                    } else if delta.y < 0.0 {
                        out.zoom_steps -= 1;
                    }
                    continue;
                }
                let lines = match unit {
                    MouseWheelUnit::Point => delta.y / cell.y,
                    MouseWheelUnit::Line => delta.y * settings.wheel_scroll_lines as f32,
                    MouseWheelUnit::Page => delta.y * rows as f32,
                };
                // Wheel input the application asked for is sent as whole steps, never animated.
                let to_app = !params.ended
                    && (mode.intersects(TermMode::MOUSE_MODE)
                        || mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL));
                if smooth_scroll && !to_app {
                    let history = term.core.lock().term.grid().history_size();
                    state.scroll.scroll_by(lines, now, history as f32, true);
                    continue;
                }
                state.wheel_accum += lines;
                let n = state.wheel_accum.trunc() as i32;
                state.wheel_accum -= n as f32;
                if n == 0 {
                    continue;
                }
                if mode.intersects(TermMode::MOUSE_MODE) && !params.ended {
                    let (col, row, _) = pointer.map(cell_at).unwrap_or((0, 0, Side::Left));
                    let b = if n > 0 { MouseButton::WheelUp } else { MouseButton::WheelDown };
                    for _ in 0..n.unsigned_abs() {
                        out.local.extend(input::mouse_report(b, MouseAction::Press, col, row, mods, sgr));
                    }
                } else if mode.contains(TermMode::ALT_SCREEN)
                    && mode.contains(TermMode::ALTERNATE_SCROLL)
                    && !params.ended
                {
                    let key = if n > 0 { Key::ArrowUp } else { Key::ArrowDown };
                    for _ in 0..n.unsigned_abs() {
                        if let Some(b) = input::key_to_bytes(key, Modifiers::NONE, &kctx) {
                            out.local.extend(b);
                        }
                    }
                } else {
                    let mut core = term.core.lock();
                    core.term.scroll_display(Scroll::Delta(n));
                    state.scroll.jump(core.term.grid().display_offset());
                }
            }
        }
    }

    // ------------------------------------------------- smooth scroll position
    let (history_now, display_offset) = {
        let mut core = term.core.lock();
        let history = core.term.grid().history_size();
        let (position, wake) = state.scroll.tick(now, history as f32);
        let (offset, px) = smooth::split_position(position, history, cell.y);
        let current = core.term.grid().display_offset();
        if offset != current {
            core.term.scroll_display(Scroll::Delta(offset as i32 - current as i32));
        }
        let applied = core.term.grid().display_offset();
        state.scroll.applied = applied;
        state.scroll_px = if applied == offset { px } else { 0.0 };
        match wake {
            ScrollWake::Idle => {}
            ScrollWake::Now => ctx.request_repaint(),
            ScrollWake::After(s) => ctx.request_repaint_after(Duration::from_secs_f32(s)),
        }
        (history, applied)
    };

    // ------------------------------------------------------------------ find
    let mut find_matches_visible = false;
    if state.find.open {
        let core = term.core.lock();
        let t = &core.term;
        let bottom = Point::new(Line(rows as i32 - 1 - display_offset as i32), Column(cols - 1));
        let signature = (output_now, cols, rows, history_now);
        let prepared = state.find.prepare(t, signature, now, bottom);
        drop(core);
        if let Some(m) = prepared.reveal {
            reveal_match(term, state, &m, rows);
        }
        match prepared.repaint {
            Some(s) if s <= 0.0 => ctx.request_repaint(),
            Some(s) => ctx.request_repaint_after(Duration::from_secs_f32(s)),
            None => {}
        }
        find_matches_visible = state.find.search.active();
    }

    // ------------------------------------------------------- collect content
    let highlight_rules = *term.options.highlight.lock();
    let scroll_px = state.scroll_px;

    // egui invalidates its galley cache whenever the font atlas is replaced.
    // Keep an empty job alive in that cache as an identity check. Eviction or
    // invalidation changes its Arc and forces us to rebuild all glyph UVs.
    let atlas = (new_output == 0 && scroll_px == 0.0)
        .then(|| ctx.fonts_mut(|f| f.layout_job(LayoutJob::default())));
    let paint = &mut state.paint;
    let reused;
    let mut runs: Vec<TextRun> = Vec::new();
    let mut specials: Vec<SpecialGlyph> = Vec::new();
    let mut under: [Option<UnderCursor>; 8] = [None; 8];
    let mut cursor_draw: Option<CursorDraw> = None;
    let history;
    let offset_now;
    let term_bg;
    let cursor_color;
    'collect: {
        let mut core = term.core.lock();
        if let Some(wait) = core.check_sync_timeout() {
            ctx.request_repaint_after(wait);
        }
        // The screen scrolled or was redrawn since the last frame: the cursor jumps.
        let redrawn = matches!(core.term.damage(), TermDamage::Full);
        core.term.reset_damage();
        let t = &core.term;
        history = t.grid().history_size();
        let blinking = t.cursor_style().blinking;
        let content = t.renderable_content();
        let palette = term.palette.lock();
        let background = palette.background;
        let default_bg = c32(background);
        let selection_bg = c32(palette.selection);
        // Resolve the indexed colour cube and dynamic OSC overrides once per frame.
        let colors = std::array::from_fn(|i| index_color(i, content.colors, &palette));
        offset_now = content.display_offset;
        term_bg = colors[NamedColor::Background as usize];
        cursor_color = settings
            .cursor_color
            .map(c32)
            .or_else(|| content.colors[NamedColor::Cursor as usize].map(|c| Color32::from_rgb(c.r, c.g, c.b)))
            .unwrap_or_else(|| c32(palette.cursor));
        drop(palette);
        let cursor = content.cursor;
        let cursor_row = cursor.point.line.0 + content.display_offset as i32;
        let cursor_col = cursor.point.column.0;
        let cursor_visible = cursor.shape != CursorShape::Hidden
            && cursor_row >= 0
            && (cursor_row as usize) < rows
            && !params.ended;
        let cursor_wide = t.grid()[cursor.point].flags.contains(Flags::WIDE_CHAR);
        // Rows and columns under a block cursor that is drawn on top (gliding or fading).
        let mut overlay_span: Option<(i32, i32, i32, i32)> = None;
        let mut block_cursor_here = false;
        if cursor_visible {
            let target = vec2(cursor_col as f32, cursor_row as f32);
            let snap_cursor = !smooth_cursor || redrawn || new_output > smooth::HEAVY_OUTPUT;
            let (pos, moved) = state.glide.update(target, now, snap_cursor);
            if moved {
                // Solid while typing / moving.
                state.blink_epoch = Instant::now();
            }
            let moving = pos != target;
            if moving {
                ctx.request_repaint();
            }
            let alpha = if blinking && has_focus {
                let (alpha, next) = smooth::blink(state.blink_epoch.elapsed().as_secs_f32(), smooth_cursor);
                ctx.request_repaint_after(Duration::from_secs_f32(next));
                alpha
            } else {
                1.0
            };
            let focused_block = has_focus && cursor.shape == CursorShape::Block;
            let overlay = focused_block && (moving || alpha < 1.0);
            block_cursor_here = focused_block && !overlay;
            if overlay && alpha > 0.0 {
                let w = if cursor_wide { 2.0 } else { 1.0 };
                overlay_span = Some((
                    pos.y.floor() as i32,
                    (pos.y + 0.999).floor() as i32,
                    pos.x.floor() as i32,
                    (pos.x + w - 0.001).floor() as i32,
                ));
            }
            cursor_draw = Some(CursorDraw {
                pos,
                cell: (cursor_row, cursor_col),
                shape: cursor.shape,
                wide: cursor_wide,
                alpha,
                overlay,
            });
        }
        let selection = content.selection;
        let offset = content.display_offset as i32;
        // Mid smooth-scroll the line above the view peeks in at the top.
        let extra_line = (scroll_px > 0.0 && offset_now < history).then(|| Line(-offset - 1));
        let style = GridStyle {
            metrics: metrics_key,
            origin: text_rect.min,
            cols,
            rows,
            offset,
            selection,
            block_cursor: block_cursor_here.then_some((cursor_row, cursor_col)),
            cursor_color,
            default_bg,
            selection_bg,
            colors,
            highlight: highlight_rules,
            bold_as_bright: settings.bold_as_bright,
        };
        let atlas = atlas.filter(|_| overlay_span.is_none());
        reused = paint.reuse(t.grid(), style, atlas);
        if reused {
            break 'collect;
        }
        let bgs = &mut paint.backgrounds;
        // Highlighted stretches of each drawn row, from row -1 (the line peeking in).
        let mut highlights: Vec<Vec<highlight::Span>> = vec![Vec::new(); rows + 1];
        if let Some(rules) = highlight_rules {
            highlight_rows(t.grid(), rules, -1 - offset, rows as i32 - 1 - offset, |row, span| {
                if let Some(spans) = usize::try_from(row + offset + 1).ok().and_then(|i| highlights.get_mut(i)) {
                    spans.push(span);
                }
            });
        }
        let highlight_at = |row: i32, col: usize| {
            let spans = highlights.get(usize::try_from(row + 1).ok()?)?;
            spans.iter().find(|s| s.start <= col && col < s.end).map(|s| s.kind)
        };

        let mut current: Option<TextRun> = None;
        let mut visit = |point: Point, cell: &Cell, row: i32| {
            let flags = cell.flags;
            if flags.contains(Flags::WIDE_CHAR_SPACER) {
                return;
            }
            let col = point.column.0;
            let width = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };

            let (mut fg, cell_bg) = cell_colors(cell, &colors, settings.bold_as_bright);
            // Highlights apply only where the program used the default colours.
            let plain = cell.fg == AColor::Named(NamedColor::Foreground)
                && cell.bg == AColor::Named(NamedColor::Background)
                && !flags.intersects(Flags::INVERSE | Flags::HIDDEN | Flags::DIM);
            if plain && let Some(kind) = highlight_at(row, col) {
                fg = colors[kind.ansi_index(background)];
            }
            let mut bg = cell_bg;
            let selected = selection.is_some_and(|s| {
                s.contains(point) || (width == 2 && s.contains(Point::new(point.line, point.column + 1)))
            });
            if selected {
                bg = selection_bg;
            }
            let on_cursor = if cell_bg == cursor_color { default_bg } else { cell_bg };
            if block_cursor_here && row == cursor_row && col == cursor_col {
                fg = on_cursor;
                bg = cursor_color;
            }

            if bg != term_bg {
                match bgs.last_mut() {
                    Some(last) if last.row == row && last.col + last.cols == col && last.color == bg => {
                        last.cols += width;
                    }
                    _ => bgs.push(BgRect { row, col, cols: width, color: bg }),
                }
            }

            let c = cell.c;
            let italic = flags.contains(Flags::ITALIC);
            let underline = flags.intersects(Flags::ALL_UNDERLINES);
            let strike = flags.contains(Flags::STRIKEOUT);
            let bold = flags.contains(Flags::BOLD) && !settings.bold_as_bright;
            let blank = c == ' ' || c == '\t' || c == '\0' || flags.contains(Flags::HIDDEN)
                || flags.contains(Flags::LEADING_WIDE_CHAR_SPACER);

            if let Some((r0, r1, c0, c1)) = overlay_span
                && !blank && row >= r0 && row <= r1 && col as i32 <= c1 && (col + width) as i32 > c0
                && let Some(slot) = under.iter_mut().find(|s| s.is_none())
            {
                *slot = Some(UnderCursor { row, col, width, c, fg, inv: on_cursor, italic, bold });
            }

            if blank && !underline && !strike {
                if let Some(run) = current.as_mut()
                    && run.row == row && run.col + run.cells + run.pending_spaces == col
                {
                    run.pending_spaces += 1;
                    return;
                }
                flush_run(current.take(), &mut runs);
                return;
            }
            let c = if blank { ' ' } else { c };

            if boxdraw::is_special(c) {
                flush_run(current.take(), &mut runs);
                specials.push(SpecialGlyph { row, col, c, fg });
                return;
            }

            let zerowidth = cell.zerowidth();
            let simple = c.is_ascii() && width == 1 && zerowidth.is_none();
            if simple {
                if let Some(run) = current.as_mut() {
                    // Plain spaces must not be absorbed into an underlined/struck run.
                    if run.row == row
                        && run.col + run.cells + run.pending_spaces == col
                        && run.same_style(fg, italic, underline, strike, bold)
                        && (run.pending_spaces == 0 || !(underline || strike))
                    {
                        for _ in 0..run.pending_spaces {
                            run.text.push(' ');
                        }
                        run.cells += run.pending_spaces + 1;
                        run.pending_spaces = 0;
                        run.text.push(c);
                        return;
                    }
                }
                flush_run(current.take(), &mut runs);
                let mut text = String::with_capacity(16);
                text.push(c);
                current = Some(TextRun {
                    row,
                    col,
                    text,
                    pending_spaces: 0,
                    cells: 1,
                    fg,
                    italic,
                    underline,
                    strike,
                    bold,
                });
            } else {
                flush_run(current.take(), &mut runs);
                let mut text = c.to_string();
                if let Some(extra) = zerowidth {
                    text.extend(extra.iter());
                }
                runs.push(TextRun {
                    row,
                    col,
                    text,
                    pending_spaces: 0,
                    cells: width,
                    fg,
                    italic,
                    underline,
                    strike,
                    bold,
                });
            }
        };

        for indexed in content.display_iter {
            let row = indexed.point.line.0 + offset;
            if row >= 0 && (row as usize) < rows {
                visit(indexed.point, indexed.cell, row);
            }
        }
        if let Some(line) = extra_line {
            let grid_row = &t.grid()[line];
            for c in 0..cols.min(t.grid().columns()) {
                visit(Point::new(line, Column(c)), &grid_row[Column(c)], -1);
            }
        }
        flush_run(current.take(), &mut runs);
    }

    // ----------------------------------------------------------------- paint
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, term_bg);
    let snap = |v: f32| (v * ppp).round() / ppp;
    let x_of = |col: usize| text_rect.left() + col as f32 * cell.x;
    let y_of = |row: i32| snap(text_rect.top() + row as f32 * cell.y + scroll_px);
    // Mid smooth-scroll, rows slide under the edges of the text area.
    let grid_painter = if scroll_px > 0.0 {
        let bottom = text_rect.top() + rows as f32 * cell.y;
        painter.with_clip_rect(Rect::from_x_y_ranges(rect.x_range(), text_rect.top()..=bottom).intersect(rect))
    } else {
        painter.clone()
    };
    let gp = &grid_painter;

    gp.extend(paint.backgrounds.iter().map(|b| {
        let r = Rect::from_min_max(pos2(x_of(b.col), y_of(b.row)), pos2(x_of(b.col + b.cols), y_of(b.row + 1)));
        Shape::rect_filled(r, 0.0, b.color)
    }));

    // Find matches, under the text; the current one stronger and outlined.
    if find_matches_visible {
        let k = offset_now as i32;
        let top = Line(-k - i32::from(scroll_px > 0.0));
        let bottom = Line(rows as i32 - 1 - k);
        let highlight = |m: &Match, fill: Color32, stroke: Stroke| {
            for line in m.start().line.max(top).0..=m.end().line.min(bottom).0 {
                let c0 = if line == m.start().line.0 { m.start().column.0 } else { 0 };
                let c1 = if line == m.end().line.0 { m.end().column.0 } else { cols - 1 };
                if c0 >= cols || c0 > c1 {
                    continue;
                }
                let row = line + k;
                let r = Rect::from_min_max(pos2(x_of(c0), y_of(row)), pos2(x_of((c1 + 1).min(cols)), y_of(row + 1)));
                gp.rect_filled(r, 2.0, fill);
                if stroke.width > 0.0 {
                    gp.rect_stroke(r, 2.0, stroke, StrokeKind::Inside);
                }
            }
        };
        let tint = theme::WARN();
        let search = &state.find.search;
        for m in search.visible(top, bottom) {
            highlight(m, tint.gamma_multiply(0.30), Stroke::NONE);
        }
        if let Some(m) = &search.current {
            highlight(m, tint.gamma_multiply(0.65), Stroke::new(1.0, tint));
        }
    }

    // Glyphs are centred in their cells (line height, letter spacing).
    let y_text_off = (cell.y - font_row_h) / 2.0;
    let x_text_off = settings.letter_spacing / 2.0;
    let text_format = |color: Color32, italics: bool| TextFormat {
        font_id: font.clone(),
        color,
        italics,
        extra_letter_spacing: settings.letter_spacing,
        ..Default::default()
    };
    if !reused {
        let shapes = &mut paint.shapes;
        let mut box_mesh = Mesh::default();
        for s in &specials {
            let r = Rect::from_min_max(pos2(x_of(s.col), y_of(s.row)), pos2(x_of(s.col + 1), y_of(s.row + 1)));
            if !boxdraw::draw(|part| paint.powerline.push(part), &mut box_mesh, s.c, r, s.fg, ppp) {
                runs.push(TextRun {
                    row: s.row,
                    col: s.col,
                    text: s.c.to_string(),
                    pending_spaces: 0,
                    cells: 1,
                    fg: s.fg,
                    italic: false,
                    underline: false,
                    strike: false,
                    bold: false,
                });
            }
        }
        if !box_mesh.is_empty() {
            shapes.push(Shape::mesh(box_mesh));
        }

        // Take the font and paint-list locks once for the whole grid.
        shapes.reserve(runs.len());
        gp.fonts_mut(|fonts| {
            for run in runs {
                let line = Stroke::new(1.0, run.fg);
                let format = TextFormat {
                    underline: if run.underline { line } else { Stroke::NONE },
                    strikethrough: if run.strike { line } else { Stroke::NONE },
                    ..text_format(run.fg, run.italic)
                };
                let job = LayoutJob::single_section(run.text, format);
                let galley = fonts.layout_job(job);
                if galley.is_empty() {
                    continue;
                }
                let pos = pos2(x_of(run.col) + x_text_off, y_of(run.row) + y_text_off);
                if run.bold {
                    shapes.push(Shape::galley(pos + vec2(1.0 / ppp, 0.0), galley.clone(), run.fg));
                }
                shapes.push(Shape::galley(pos, galley, run.fg));
            }
        });
    }
    // Powerline diagonals precede the box mesh and text in the paint list.
    let diagonals = paint.powerline.iter().copied().map(boxdraw::Powerline::shape);
    if paint.style.is_some() {
        gp.extend(diagonals.chain(paint.shapes.iter().cloned()));
    } else {
        // Animated and changing frames cannot be reused. Hand their shapes
        // to egui directly while retaining the vector capacity for next time.
        gp.extend(diagonals.chain(paint.shapes.drain(..)));
    }

    // Cursor. A resting, fully shown block cursor with focus was drawn as an
    // inverted cell; a gliding or fading one is drawn on top, with the glyphs
    // under it redrawn in the cursor's text colour.
    if let Some(cur) = &cursor_draw {
        let w = if cur.wide { 2 } else { 1 };
        let xf = |c: f32| snap(text_rect.left() + c * cell.x);
        let yf = |r: f32| snap(text_rect.top() + r * cell.y + scroll_px);
        let r = Rect::from_min_max(pos2(xf(cur.pos.x), yf(cur.pos.y)), pos2(xf(cur.pos.x + w as f32), yf(cur.pos.y + 1.0)));
        let thick = (settings.cursor_thickness * ppp).round().max(1.0) / ppp;
        let color = cursor_color.gamma_multiply(cur.alpha);
        if !has_focus || cur.shape == CursorShape::HollowBlock {
            gp.rect_stroke(r.shrink(0.5), 0.0, Stroke::new(1.0, cursor_color), StrokeKind::Inside);
        } else if cur.alpha > 0.0 {
            match cur.shape {
                CursorShape::Underline => {
                    gp.rect_filled(Rect::from_min_max(pos2(r.left(), r.bottom() - thick), r.max), 0.0, color);
                }
                CursorShape::Beam => {
                    gp.rect_filled(Rect::from_min_max(r.min, pos2(r.left() + thick, r.bottom())), 0.0, color);
                }
                CursorShape::Block if cur.overlay => {
                    gp.rect_filled(r, 0.0, color);
                    let clip = gp.with_clip_rect(r.intersect(gp.clip_rect()));
                    let mut mesh = Mesh::default();
                    for u in under.iter().flatten() {
                        let glyph = lerp_color(u.fg, u.inv, cur.alpha);
                        let cell_r = Rect::from_min_max(
                            pos2(x_of(u.col), y_of(u.row)),
                            pos2(x_of(u.col + u.width), y_of(u.row + 1)),
                        );
                        if boxdraw::is_special(u.c) {
                            let emit = |part: boxdraw::Powerline| { clip.add(part.shape()); };
                            if boxdraw::draw(emit, &mut mesh, u.c, cell_r, glyph, ppp) {
                                continue;
                            }
                        }
                        let galley = clip.layout_job(LayoutJob::single_section(u.c.to_string(), text_format(glyph, u.italic)));
                        let pos = pos2(x_of(u.col) + x_text_off, y_of(u.row) + y_text_off);
                        if u.bold {
                            clip.galley(pos + vec2(1.0 / ppp, 0.0), galley.clone(), glyph);
                        }
                        clip.galley(pos, galley, glyph);
                    }
                    if !mesh.is_empty() {
                        clip.add(Shape::mesh(mesh));
                    }
                }
                _ => {}
            }
        }
        if has_focus {
            let (row, col) = cur.cell;
            let cursor_rect = Rect::from_min_max(pos2(x_of(col), y_of(row)), pos2(x_of(col + w), y_of(row + 1)));
            ctx.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Terminal,
                    rect,
                    cursor_rect,
                    should_interrupt_composition: false,
                });
            });
        }
    }

    // Scrollbar: "Auto" shows it while scrolled back or hovered (fading), "Always" always.
    if settings.scrollbar != ScrollbarMode::Never && history > 0 {
        let position = (offset_now as f32 + scroll_px / cell.y).min(history as f32);
        let total = (history + rows) as f32;
        let track_h = sb_rect.height();
        let thumb_h = (track_h * rows as f32 / total).clamp(20.0_f32.min(track_h), track_h);
        let frac = 1.0 - position / history as f32;
        let thumb_top = sb_rect.top() + (track_h - thumb_h) * frac;
        let thumb = Rect::from_min_size(pos2(sb_rect.left() + 2.0, thumb_top), vec2(SCROLLBAR_WIDTH - 4.0, thumb_h));
        let sb_resp = ui.interact(sb_rect, id.with("scrollbar"), Sense::click_and_drag());
        if sb_resp.drag_started() && let Some(p) = sb_resp.interact_pointer_pos() {
            // The whole track width counts; only the vertical position matters.
            let on_thumb = p.y >= thumb.top() && p.y <= thumb.bottom();
            state.scroll_grab = Some(if on_thumb { p.y - thumb_top } else { thumb_h / 2.0 });
        }
        if (sb_resp.dragged() || sb_resp.clicked()) && let Some(p) = sb_resp.interact_pointer_pos() {
            let grab = state.scroll_grab.unwrap_or(thumb_h / 2.0);
            let range = (track_h - thumb_h).max(1.0);
            let f = ((p.y - grab - sb_rect.top()) / range).clamp(0.0, 1.0);
            let mut core = term.core.lock();
            let grid = core.term.grid();
            let target = ((1.0 - f) * grid.history_size() as f32).round() as i32;
            let current = grid.display_offset() as i32;
            core.term.scroll_display(Scroll::Delta(target - current));
            state.scroll.jump(core.term.grid().display_offset());
        }
        if sb_resp.clicked() || sb_resp.drag_stopped() {
            refocus(ui, &response);
        }
        if sb_resp.drag_stopped() {
            state.scroll_grab = None;
        }
        let active = sb_resp.hovered() || sb_resp.dragged();
        let shown = match settings.scrollbar {
            ScrollbarMode::Auto => motion::toggle(&ctx, id.with("scrollbar-shown"), active || position > 0.0, motion::NORMAL),
            _ => 1.0,
        };
        let alpha = if active { 0.63 } else if position > 0.0 { 0.43 } else { 0.24 };
        if shown > 0.0 {
            painter.rect_filled(thumb, CornerRadius::same(3), theme::TEXT().gamma_multiply(alpha * shown));
        }
    }

    // Visual bell: a faint flash that fades out.
    if settings.visual_bell && let Some(t) = term.events.lock().bell_at {
        let age = t.elapsed().as_secs_f32();
        if age < motion::NORMAL {
            let fade = if reduced { 1.0 } else { 1.0 - motion::ease(age / motion::NORMAL) };
            let flash = if theme::is_dark() { Color32::WHITE } else { Color32::BLACK };
            painter.rect_filled(rect, 0.0, flash.gamma_multiply(0.10 * fade));
            if reduced {
                ctx.request_repaint_after(Duration::from_secs_f32(motion::NORMAL - age));
            } else {
                ctx.request_repaint();
            }
        }
    }

    if let Some(color) = params.border {
        painter.rect_stroke(rect.shrink(1.0), 0.0, Stroke::new(2.0, color), StrokeKind::Inside);
    }

    // Find bar, on top of the terminal.
    if state.find.open {
        let area = Rect::from_min_max(rect.min, pos2(rect.right() - sb_w, rect.bottom()));
        let bar = state.find.bar(ui, area, id.with("find"));
        if bar.closed {
            refocus(ui, &response);
        }
        if bar.changed {
            ctx.request_repaint();
        }
    }

    // Context menu.
    if let Some((pos, opened_frame)) = state.menu {
        let mut open_find = false;
        let area = egui::Area::new(menu_id)
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(&ctx, |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_min_width(190.0);
                    let has_sel = term.selection_text().is_some();
                    let mut close = false;
                    if ui.add_enabled(has_sel, egui::Button::new("📋  Copy")).clicked() {
                        if let Some(text) = term.selection_text() {
                            clipboard.set(&text);
                        }
                        close = true;
                    }
                    if ui.add_enabled(!params.ended, egui::Button::new("📥  Paste")).clicked() {
                        out.paste = clipboard.get();
                        close = true;
                    }
                    if ui.button("☑  Select all").clicked() {
                        term.select_all();
                        close = true;
                    }
                    if ui.button("🔍  Find…").clicked() {
                        open_find = true;
                        close = true;
                    }
                    ui.separator();
                    if ui.button("🧹  Clear scrollback").clicked() {
                        term.clear_scrollback();
                        close = true;
                    }
                    if ui.button("🔄  Reset terminal").clicked() {
                        term.reset();
                        close = true;
                    }
                    ui.separator();
                    if ui.button("💾  Save terminal output…").clicked() {
                        out.action = Some(MenuAction::SaveOutput);
                        close = true;
                    }
                    let log_label = if term.is_logging() { "⏹  Stop logging" } else { "📝  Log output to file…" };
                    if ui.button(log_label).clicked() {
                        out.action = Some(MenuAction::ToggleLogging);
                        close = true;
                    }
                    let highlight_label =
                        if params.settings.highlight_output { "🎨  Stop highlighting output" } else { "🎨  Highlight output" };
                    if ui.button(highlight_label).clicked() {
                        out.action = Some(MenuAction::ToggleHighlight);
                        close = true;
                    }
                    close
                })
                .inner
            });
        let clicked_outside = ctx.cumulative_frame_nr() > opened_frame
            && ui.input(|i| i.pointer.any_pressed())
            && !area.response.contains_pointer();
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        let chosen = area.inner;
        if chosen || clicked_outside || escape {
            state.menu = None;
            // Clicking the menu took keyboard focus away; give it back unless the
            // click outside landed on another widget that wants it.
            let other_focused = ctx.memory(|m| m.focused().is_some_and(|f| f != id));
            if chosen || escape || !other_focused {
                refocus(ui, &response);
            }
        }
        if open_find {
            state.find.open();
            ctx.request_repaint();
        }
    }

    out
}

/// Scroll so that match `m` is in view (centred when it was off screen).
fn reveal_match(term: &Terminal, state: &mut ViewState, m: &Match, rows: usize) {
    let mut core = term.core.lock();
    let offset = core.term.grid().display_offset() as i32;
    let history = core.term.grid().history_size() as i32;
    let top = -offset;
    let bottom = top + rows as i32 - 1;
    if m.start().line.0 >= top && m.end().line.0 <= bottom {
        return;
    }
    let target = (rows as i32 / 2 - m.start().line.0).clamp(0, history);
    core.term.scroll_display(Scroll::Delta(target - offset));
    state.scroll.jump(core.term.grid().display_offset());
    state.scroll_px = 0.0;
}
