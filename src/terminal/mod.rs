//! Terminal emulation on top of `alacritty_terminal`: the shared emulator state, the
//! [`Feeder`] backends write output into, and the egui widget in [`view`].

pub mod boxdraw;
mod clipboard;
pub mod find;
pub mod highlight;
// Probes of Windows shells behind ConPTY.
#[cfg(all(test, windows))]
mod glide_probe;
pub mod input;
#[cfg(all(test, windows))]
mod keys_e2e;
#[cfg(test)]
mod render_tests;
mod select;
pub mod smooth;
#[cfg(test)]
mod tests;
pub mod view;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::{Config as TermConfig, Osc52, Term};
use alacritty_terminal::vte::ansi::{
    ClearMode, CursorShape, CursorStyle, Handler, Processor, Rgb, StdSyncHandler,
};
use parking_lot::Mutex;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

use self::clipboard::Clipboard;
use crate::config::{CursorStyleSetting, HighlightRules, Palette, RemoteClipboard, Settings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermSize {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// Commands sent from the UI to a connection backend.
#[derive(Debug, Clone)]
pub enum BackendCmd {
    Input(Vec<u8>),
    Resize {
        cols: u16,
        rows: u16,
        pixel_width: u16,
        pixel_height: u16,
    },
    Close,
}

/// Terminal events collected for the UI thread.
#[derive(Default)]
pub struct TermEvents {
    pub title: Option<String>,
    pub bell_at: Option<Instant>,
    /// Last time the bell sound played (a burst of BELs beeps once).
    beeped_at: Option<Instant>,
    clipboard_policy: RemoteClipboard,
    clipboard: Clipboard,
}

/// Settings used off the UI thread (the listener) or by the copy helpers.
#[derive(Default)]
struct SharedOptions {
    bell_sound: AtomicBool,
    trim_copy: AtomicBool,
    /// Output highlighting, `None` when off (set with the palette, see [`Terminal::apply_colors`]).
    highlight: Mutex<Option<HighlightRules>>,
}

impl SharedOptions {
    fn apply(&self, settings: &Settings) {
        self.bell_sound.store(settings.bell_sound, Ordering::Relaxed);
        self.trim_copy.store(settings.trim_trailing_whitespace, Ordering::Relaxed);
        *self.highlight.lock() = settings.highlight_rules();
    }
}

/// Shortest gap between two bell sounds.
const BEEP_GAP: Duration = Duration::from_millis(150);

fn beep() {
    #[cfg(windows)]
    // SAFETY: MessageBeep only queues the default system sound; it takes no pointers.
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(windows_sys::Win32::UI::WindowsAndMessaging::MB_OK);
    }
}

#[derive(Clone)]
pub struct Listener {
    backend: Arc<Mutex<Option<UnboundedSender<BackendCmd>>>>,
    events: Arc<Mutex<TermEvents>>,
    palette: Arc<Mutex<Palette>>,
    window_size: Arc<Mutex<WindowSize>>,
    options: Arc<SharedOptions>,
}

impl Listener {
    fn reply(&self, text: String) {
        if let Some(tx) = self.backend.lock().as_ref() {
            let _ = tx.send(BackendCmd::Input(text.into_bytes()));
        }
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::PtyWrite(text) => self.reply(text),
            TermEvent::Title(title) => self.events.lock().title = Some(title),
            TermEvent::ResetTitle => self.events.lock().title = None,
            TermEvent::ClipboardStore(_, text) => self.events.lock().clipboard.store(text),
            TermEvent::Bell => {
                let now = Instant::now();
                let mut events = self.events.lock();
                events.bell_at = Some(now);
                if self.options.bell_sound.load(Ordering::Relaxed)
                    && events.beeped_at.is_none_or(|t| now - t >= BEEP_GAP)
                {
                    events.beeped_at = Some(now);
                    drop(events);
                    beep();
                }
            }
            TermEvent::ColorRequest(index, format) => {
                let c = self.palette.lock().indexed(index);
                self.reply(format(Rgb {
                    r: c[0],
                    g: c[1],
                    b: c[2],
                }));
            }
            TermEvent::TextAreaSizeRequest(format) => {
                let size = *self.window_size.lock();
                self.reply(format(size));
            }
            _ => {}
        }
    }
}

pub struct TermCore {
    pub term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
}

impl TermCore {
    fn advance(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    /// Flush an expired synchronized update. Returns the time until the next check, if any.
    pub fn check_sync_timeout(&mut self) -> Option<Duration> {
        let deadline = self.parser.sync_timeout().sync_timeout()?;
        let now = Instant::now();
        if now >= deadline {
            self.parser.stop_sync(&mut self.term);
            None
        } else {
            Some(deadline - now)
        }
    }
}

/// Cloneable handle used by backends to push output into the terminal.
#[derive(Clone)]
pub struct Feeder {
    events: Arc<Mutex<TermEvents>>,
    core: Arc<Mutex<TermCore>>,
    ctx: egui::Context,
    activity: Arc<AtomicBool>,
    log: Arc<Mutex<Option<std::fs::File>>>,
    /// Cleared when the session is restarted so a stale backend can no longer write.
    gate: Arc<AtomicBool>,
    output: Arc<AtomicU64>,
}

impl Feeder {
    /// Advance the emulator, flushing expired synchronized updates so they
    /// time out even when the tab is not being rendered.
    fn advance(&self, bytes: &[u8]) -> bool {
        let wait = {
            let mut core = self.core.lock();
            // Check under the same lock as new_gate so an old backend cannot
            // finish an escape sequence in the next session.
            if !self.gate.load(Ordering::Relaxed) {
                return false;
            }
            core.check_sync_timeout();
            core.advance(bytes);
            core.check_sync_timeout()
        };
        self.output.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        self.ctx.request_repaint();
        if let Some(wait) = wait {
            self.ctx.request_repaint_after(wait);
        }
        true
    }

    pub fn feed(&self, bytes: &[u8]) {
        if bytes.is_empty() || !self.gate.load(Ordering::Relaxed) || !self.advance(bytes) {
            return;
        }
        if let Some(file) = self.log.lock().as_mut() {
            let _ = file.write_all(bytes);
        }
        self.activity.store(true, Ordering::Relaxed);
    }

    /// Ask the UI to run a frame (e.g. to show a backend's question).
    pub fn wake(&self) {
        self.ctx.request_repaint();
    }

    /// Print local (informational) text; `\n` becomes CR LF.
    pub fn print(&self, text: &str) {
        if !self.gate.load(Ordering::Relaxed) {
            return;
        }
        let mut out = String::with_capacity(text.len() + 16);
        let mut prev = '\0';
        for c in text.chars() {
            if c == '\n' && prev != '\r' {
                out.push('\r');
            }
            out.push(c);
            prev = c;
        }
        self.advance(out.as_bytes());
    }
}

pub struct Terminal {
    pub core: Arc<Mutex<TermCore>>,
    pub events: Arc<Mutex<TermEvents>>,
    pub palette: Arc<Mutex<Palette>>,
    backend: Arc<Mutex<Option<UnboundedSender<BackendCmd>>>>,
    window_size: Arc<Mutex<WindowSize>>,
    pub activity: Arc<AtomicBool>,
    log: Arc<Mutex<Option<std::fs::File>>>,
    gate: Mutex<Arc<AtomicBool>>,
    /// Keyboard compatibility profile of the session shown in this terminal.
    keys: Mutex<crate::session::TerminalOptions>,
    /// Who reads the keys (decides what Ctrl+Backspace sends).
    key_target: Mutex<input::KeyTarget>,
    pub size: TermSize,
    ctx: egui::Context,
    /// Bytes of output fed so far (the view snaps the cursor on heavy output).
    output: Arc<AtomicU64>,
    options: Arc<SharedOptions>,
}

fn term_config(settings: &Settings) -> TermConfig {
    let shape = match settings.cursor_style {
        CursorStyleSetting::Block => CursorShape::Block,
        CursorStyleSetting::Underline => CursorShape::Underline,
        CursorStyleSetting::Beam => CursorShape::Beam,
    };
    TermConfig {
        scrolling_history: settings.scrollback_lines,
        osc52: if settings.remote_clipboard == RemoteClipboard::Block { Osc52::Disabled } else { Osc52::OnlyCopy },
        default_cursor_style: CursorStyle {
            shape,
            blinking: settings.cursor_blink,
        },
        semantic_escape_chars: select::semantic_chars(&settings.word_separators),
        ..TermConfig::default()
    }
}

impl Terminal {
    pub fn new(ctx: &egui::Context, settings: &Settings) -> Self {
        let size = TermSize { cols: 80, rows: 24 };
        let backend = Arc::new(Mutex::new(None));
        let events = Arc::new(Mutex::new(TermEvents {
            clipboard_policy: settings.remote_clipboard,
            clipboard: settings.remote_clipboard.into(),
            ..Default::default()
        }));
        let palette = Arc::new(Mutex::new(settings.palette.clone()));
        let window_size = Arc::new(Mutex::new(WindowSize {
            num_lines: 24,
            num_cols: 80,
            cell_width: 8,
            cell_height: 16,
        }));
        let options = Arc::new(SharedOptions::default());
        options.apply(settings);
        let listener = Listener {
            backend: backend.clone(),
            events: events.clone(),
            palette: palette.clone(),
            window_size: window_size.clone(),
            options: options.clone(),
        };
        let term = Term::new(term_config(settings), &size, listener);
        Terminal {
            core: Arc::new(Mutex::new(TermCore {
                term,
                parser: Processor::<StdSyncHandler>::new(),
            })),
            events,
            palette,
            backend,
            window_size,
            activity: Arc::new(AtomicBool::new(false)),
            log: Arc::new(Mutex::new(None)),
            gate: Mutex::new(Arc::new(AtomicBool::new(true))),
            keys: Mutex::new(crate::session::TerminalOptions::default()),
            key_target: Mutex::new(input::KeyTarget::default()),
            size,
            ctx: ctx.clone(),
            output: Arc::new(AtomicU64::new(0)),
            options,
        }
    }

    /// Bytes of output received so far.
    pub fn output_count(&self) -> u64 {
        self.output.load(Ordering::Relaxed)
    }

    pub fn feeder(&self) -> Feeder {
        Feeder {
            events: self.events.clone(),
            core: self.core.clone(),
            ctx: self.ctx.clone(),
            activity: self.activity.clone(),
            log: self.log.clone(),
            gate: self.gate.lock().clone(),
            output: self.output.clone(),
        }
    }

    pub fn set_key_options(&self, options: crate::session::TerminalOptions) {
        *self.keys.lock() = options;
    }

    pub fn key_options(&self) -> crate::session::TerminalOptions {
        self.keys.lock().clone()
    }

    pub fn set_key_target(&self, target: input::KeyTarget) {
        *self.key_target.lock() = target;
    }

    pub fn key_target(&self) -> input::KeyTarget {
        *self.key_target.lock()
    }

    /// Live grid/pixel size, shared with backends so they always report the
    /// current window size (e.g. in the SSH PTY request).
    pub fn size_handle(&self) -> Arc<Mutex<WindowSize>> {
        self.window_size.clone()
    }

    /// Invalidate all feeders handed out so far (used when restarting a session).
    pub fn new_gate(&self) {
        let mut core = self.core.lock();
        let mut gate = self.gate.lock();
        gate.store(false, Ordering::Relaxed);
        // Keep synchronized output, but discard unfinished escape sequences.
        let TermCore { parser, term } = &mut *core;
        if parser.sync_bytes_count() > 0 {
            parser.stop_sync(term);
        }
        *parser = Processor::<StdSyncHandler>::new();
        let mut events = self.events.lock();
        events.clipboard = events.clipboard_policy.into();
        *gate = Arc::new(AtomicBool::new(true));
    }

    pub fn set_backend(&self, tx: Option<UnboundedSender<BackendCmd>>) {
        if tx.is_none() {
            self.events.lock().clipboard = Clipboard::Disconnected;
        }
        *self.backend.lock() = tx;
    }

    pub fn send(&self, cmd: BackendCmd) -> bool {
        match self.backend.lock().as_ref() {
            Some(tx) => tx.send(cmd).is_ok(),
            None => false,
        }
    }

    pub fn send_input(&self, bytes: Vec<u8>) -> bool {
        if bytes.is_empty() {
            return true;
        }
        self.send(BackendCmd::Input(bytes))
    }

    /// Clipboard text encoded for this terminal (bracketed paste aware).
    pub fn paste_bytes(&self, text: &str) -> Vec<u8> {
        let mut core = self.core.lock();
        let bracketed = core
            .term
            .mode()
            .contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE);
        core.term.scroll_display(Scroll::Bottom);
        input::paste_bytes(text, bracketed)
    }

    pub fn start_logging(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = crate::util::private_append(path, false)?;
        *self.log.lock() = Some(file);
        Ok(())
    }

    pub fn stop_logging(&self) {
        *self.log.lock() = None;
    }

    pub fn is_logging(&self) -> bool {
        self.log.lock().is_some()
    }

    /// Resize the emulator grid (cell size in physical pixels); returns true
    /// when the grid or pixel size actually changed.
    pub fn resize(&mut self, cols: usize, rows: usize, cell_w: f32, cell_h: f32) -> bool {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let new = TermSize { cols, rows };
        let window = WindowSize {
            num_lines: rows.min(u16::MAX as usize) as u16,
            num_cols: cols.min(u16::MAX as usize) as u16,
            cell_width: cell_w.round().clamp(1.0, 1024.0) as u16,
            cell_height: cell_h.round().clamp(1.0, 1024.0) as u16,
        };
        {
            let mut current = self.window_size.lock();
            let same_cells =
                current.cell_width == window.cell_width && current.cell_height == window.cell_height;
            if new == self.size && same_cells {
                return false;
            }
            *current = window;
        }
        if new != self.size {
            self.size = new;
            self.core.lock().term.resize(new);
        }
        // Same numbers as the PTY request and alacritty's own size reports.
        self.send(BackendCmd::Resize {
            cols: window.num_cols,
            rows: window.num_lines,
            pixel_width: u32::from(window.num_cols).saturating_mul(u32::from(window.cell_width)).min(u16::MAX as u32) as u16,
            pixel_height: u32::from(window.num_lines).saturating_mul(u32::from(window.cell_height)).min(u16::MAX as u32) as u16,
        });
        true
    }

    /// Switch to the palette and output highlighting of `settings`; returns whether
    /// anything changed (shown from the next frame).
    pub fn apply_colors(&self, settings: &Settings) -> bool {
        let rules = settings.highlight_rules();
        let mut changed = std::mem::replace(&mut *self.options.highlight.lock(), rules) != rules;
        let mut palette = self.palette.lock();
        if *palette != settings.palette {
            *palette = settings.palette.clone();
            changed = true;
        }
        changed
    }

    pub fn apply_settings(&self, settings: &Settings) {
        self.apply_colors(settings);
        self.options.apply(settings);
        let mut core = self.core.lock();
        core.term.set_options(term_config(settings));
        let mut events = self.events.lock();
        if events.clipboard_policy != settings.remote_clipboard {
            events.clipboard_policy = settings.remote_clipboard;
            if !matches!(events.clipboard, Clipboard::Disconnected) {
                events.clipboard = settings.remote_clipboard.into();
            }
        }
    }

    /// The selected text as copied (trailing whitespace trimmed if set).
    pub fn selection_text(&self) -> Option<String> {
        let text = self.core.lock().term.selection_to_string()?;
        let text = if self.options.trim_copy.load(Ordering::Relaxed) {
            select::trim_trailing_whitespace(&text)
        } else {
            text
        };
        Some(text).filter(|s| !s.is_empty())
    }

    pub fn select_all(&self) {
        use alacritty_terminal::index::{Column, Point, Side};
        use alacritty_terminal::selection::{Selection, SelectionType};
        let mut core = self.core.lock();
        let term = &mut core.term;
        let top = term.grid().topmost_line();
        let bottom = term.grid().bottommost_line();
        let last_col = term.grid().last_column();
        let mut sel = Selection::new(SelectionType::Simple, Point::new(top, Column(0)), Side::Left);
        sel.update(Point::new(bottom, last_col), Side::Right);
        term.selection = Some(sel);
    }

    pub fn clear_selection(&self) {
        self.core.lock().term.selection = None;
    }

    /// Flush an expired synchronized update (DECSET 2026). Call every frame for
    /// every terminal; returns the time until the next check, if one is pending.
    pub fn poll_sync(&self) -> Option<Duration> {
        self.core.lock().check_sync_timeout()
    }

    pub fn clear_scrollback(&self) {
        let mut core = self.core.lock();
        core.term.clear_screen(ClearMode::Saved);
        core.term.scroll_display(Scroll::Bottom);
    }

    /// Reset the terminal to a pristine state (like RIS) and clear history.
    pub fn reset(&self) {
        let mut core = self.core.lock();
        core.parser = Processor::<StdSyncHandler>::new();
        core.term.reset_state();
        core.term.clear_screen(ClearMode::Saved);
        drop(core);
        self.ctx.request_repaint();
    }

    /// Plain-text dump of the whole buffer (scrollback + screen).
    pub fn buffer_text(&self) -> String {
        use alacritty_terminal::index::{Column, Point};
        let core = self.core.lock();
        let term = &core.term;
        let top = term.grid().topmost_line();
        let bottom = term.grid().bottommost_line();
        let last = term.grid().last_column();
        let text = term.bounds_to_string(Point::new(top, Column(0)), Point::new(bottom, last));
        let mut lines: Vec<&str> = text.lines().collect();
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        lines
            .iter()
            .map(|l| l.trim_end())
            .collect::<Vec<_>>()
            .join("\r\n")
    }

    pub fn take_title(&self) -> Option<String> {
        self.events.lock().title.clone()
    }
}
