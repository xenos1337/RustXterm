//! Keyboard shortcuts (Settings → Keyboard): at the start of every frame the keys
//! bound to a command are taken out of the input and run, before any widget or
//! terminal sees them. Keys that are not bound reach the terminal unchanged.

use super::*;
use crate::dialogs::settings_keyboard;
use crate::keybinds::{self, Command, Scope};
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use egui::Event;

/// Turn the clipboard keys back into the copy / cut / paste events text fields
/// expect (eframe's own translation is off so terminals get the real keys).
/// Same rules as egui-winit on Windows.
pub(super) fn clipboard_events(events: &mut Vec<Event>, mut clipboard_text: impl FnMut() -> Option<String>) {
    let old = std::mem::take(events);
    for event in old {
        let Event::Key { key, pressed: true, modifiers: m, .. } = &event else {
            events.push(event);
            continue;
        };
        let (key, cmd_only) = (*key, m.command_only());
        if key == Key::Cut || (cmd_only && key == Key::X) || (m.shift && key == Key::Delete) {
            events.push(Event::Cut);
        } else if key == Key::Copy || (cmd_only && key == Key::C) || (m.ctrl && key == Key::Insert) {
            events.push(Event::Copy);
        } else if key == Key::Paste || (cmd_only && key == Key::V) || (m.shift && key == Key::Insert) {
            if let Some(text) = clipboard_text().map(|t| t.replace("\r\n", "\n")).filter(|t| !t.is_empty()) {
                events.push(Event::Paste(text));
            }
        } else {
            events.push(event);
        }
    }
}

fn term_id(tab: &Tab) -> Id {
    Id::unique(("term", tab.id))
}

impl RustXtermApp {
    /// The frame's raw input, before egui processes it.
    pub(super) fn preprocess_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Settings → Keyboard is recording a shortcut: it gets the keys untouched.
        if settings_keyboard::capture(ctx, &mut raw.events) {
            return;
        }
        // Terminals (and the active one while nothing has focus) get the real keys.
        let terminal_keys = match ctx.memory(|m| m.focused()) {
            Some(f) => self.tabs.iter().any(|t| t.term().is_some() && term_id(t) == f),
            None => self.active_term().is_some(),
        };
        if !terminal_keys {
            let clipboard = &mut self.clipboard;
            clipboard_events(&mut raw.events, || clipboard.get());
        }
    }

    /// Index of the tab whose terminal has the keyboard: the focused terminal,
    /// one whose overlay (find bar) has focus, or the active one when nothing has.
    pub(super) fn keyboard_terminal(&self, ctx: &egui::Context) -> Option<usize> {
        let is_term = |i: &usize| self.tabs[*i].term().is_some();
        match ctx.memory(|m| m.focused()) {
            None => Some(self.active).filter(|i| *i < self.tabs.len() && is_term(i)),
            Some(f) => {
                let direct = (0..self.tabs.len()).filter(is_term).find(|i| term_id(&self.tabs[*i]) == f);
                direct.or_else(|| {
                    let rect = ctx.read_response(f)?.rect;
                    (0..self.tabs.len()).filter(is_term).find(|i| {
                        ctx.read_response(term_id(&self.tabs[*i])).is_some_and(|r| r.rect.contains_rect(rect))
                    })
                })
            }
        }
    }

    /// Run the shortcuts pressed this frame (and take their keys out of the input).
    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        self.keymap.sync(&self.settings.keybindings);
        if self.settings_dialog.is_none() {
            settings_keyboard::stop_recording(ctx);
        }
        if self.any_modal_open() {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let hits = keybinds::find_hits(&self.keymap, &events, &crate::keylayout::altgr_text);
        let mut taken = Vec::new();
        for hit in hits {
            if self.any_modal_open() {
                break;
            }
            if !self.command_applies(ctx, hit.command, &hit.chord) {
                continue;
            }
            taken.push(hit.index);
            if !hit.repeat || hit.command.info().repeats {
                self.run_command(ctx, hit.command);
            }
        }
        if !taken.is_empty() {
            ctx.input_mut(|i| {
                for index in taken.into_iter().rev() {
                    if index < i.events.len() {
                        i.events.remove(index);
                    }
                }
            });
        }
    }

    /// Whether `cmd` takes its key now; otherwise the key goes on to the
    /// focused widget or terminal.
    fn command_applies(&self, ctx: &egui::Context, cmd: Command, chord: &keybinds::Chord) -> bool {
        let terminal = self.keyboard_terminal(ctx);
        if cmd.info().scope == Scope::Terminal && terminal.is_none() {
            return false;
        }
        let term = terminal.and_then(|i| self.tabs[i].term());
        let active_term = self.active_term().is_some();
        let in_alt_screen = || term.is_some_and(|t| t.terminal.core.lock().term.mode().contains(TermMode::ALT_SCREEN));
        match cmd {
            // Plain F3 belongs to terminal programs (mc, htop) unless the find bar is open.
            Command::FindNext | Command::FindPrevious => {
                chord.ctrl || chord.alt || chord.cmd || term.is_some_and(|t| t.view.find_open())
            }
            // Full-screen programs have no scrollback: they get the keys.
            Command::ScrollPageUp | Command::ScrollPageDown | Command::ScrollTop | Command::ScrollBottom => !in_alt_screen(),
            Command::MultiExecPaste => self.multiexec,
            Command::CloseTab
            | Command::DuplicateTab
            | Command::RenameTab
            | Command::RestartSession
            | Command::SaveOutput
            | Command::PrintOutput => active_term,
            Command::PrevTab | Command::NextTab => self.tabs.len() > 1,
            _ => true,
        }
    }

    /// Run a shortcut command (also used by menu entries).
    pub(super) fn run_command(&mut self, ctx: &egui::Context, cmd: Command) {
        let active_id = self.tabs.get(self.active).map(|t| t.id).unwrap_or(HOME_TAB_ID);
        let active_is_term = self.active_term().is_some();
        let target = self.keyboard_terminal(ctx).or(active_is_term.then_some(self.active));
        match cmd {
            Command::NewTerminal => self.pending.push(Action::NewLocalTerminal(None)),
            Command::CloseTab if active_id != HOME_TAB_ID => self.pending.push(Action::CloseTab(active_id)),
            Command::PrevTab | Command::NextTab => {
                let n = self.tabs.len();
                if n > 1 {
                    let idx = if cmd == Command::NextTab { (self.active + 1) % n } else { (self.active + n - 1) % n };
                    self.pending.push(Action::Activate(self.tabs[idx].id));
                }
            }
            Command::DuplicateTab if active_is_term => self.pending.push(Action::DuplicateTab(active_id)),
            Command::RenameTab if active_is_term => {
                let name = self.tabs[self.active].title();
                self.modal = Some(Modal::RenameTab { tab: active_id, name });
            }
            Command::RestartSession if active_is_term => self.pending.push(Action::RestartTab(active_id)),
            Command::SaveOutput if active_is_term => self.pending.push(Action::SaveOutput(active_id)),
            Command::PrintOutput if active_is_term => self.modal = Some(Modal::ConfirmPrint { tab: active_id }),
            Command::Find | Command::FindNext | Command::FindPrevious => {
                if let Some(t) = target.and_then(|i| self.tabs[i].term_mut()) {
                    match cmd {
                        Command::Find => t.view.open_find(),
                        Command::FindNext => t.view.find_next(false),
                        _ => t.view.find_next(true),
                    }
                }
            }
            Command::ScrollPageUp | Command::ScrollPageDown | Command::ScrollTop | Command::ScrollBottom => {
                let scroll = match cmd {
                    Command::ScrollPageUp => Scroll::PageUp,
                    Command::ScrollPageDown => Scroll::PageDown,
                    Command::ScrollTop => Scroll::Top,
                    _ => Scroll::Bottom,
                };
                if let Some(t) = target.and_then(|i| self.tabs[i].term()) {
                    t.terminal.core.lock().term.scroll_display(scroll);
                }
            }
            Command::ClearScrollback | Command::ResetTerminal | Command::SelectAll => {
                if let Some(t) = target.and_then(|i| self.tabs[i].term()) {
                    match cmd {
                        Command::ClearScrollback => t.terminal.clear_scrollback(),
                        Command::ResetTerminal => t.terminal.reset(),
                        _ => t.terminal.select_all(),
                    }
                }
            }
            Command::Copy => {
                let text = target.and_then(|i| self.tabs[i].term()).and_then(|t| t.terminal.selection_text());
                if let Some(text) = text {
                    self.clipboard.set(&text);
                }
            }
            Command::Paste => {
                let tab = target.and_then(|i| {
                    let t = self.tabs[i].term()?;
                    let ended = matches!(t.status.lock().state, ConnState::Disconnected(_));
                    (!ended).then_some(self.tabs[i].id)
                });
                if let (Some(tab), Some(text)) = (tab, self.clipboard.get()) {
                    self.paste_into(tab, text);
                }
            }
            Command::MultiExecPaste => self.multi_paste(),
            Command::LayoutSingle => self.split = SplitMode::Single,
            Command::LayoutVertical => self.split = SplitMode::Vertical,
            Command::LayoutHorizontal => self.split = SplitMode::Horizontal,
            Command::LayoutGrid => self.split = SplitMode::Grid,
            Command::ZoomIn => self.zoom_active(1),
            Command::ZoomOut => self.zoom_active(-1),
            Command::ZoomReset => self.zoom_reset(),
            Command::ToggleSidebar => {
                self.settings.show_sidebar = !self.settings.show_sidebar;
                self.mark_settings_dirty();
            }
            Command::Fullscreen => {
                self.fullscreen = !self.fullscreen;
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
            }
            Command::NewSession => self.pending.push(Action::NewSession { folder: String::new() }),
            Command::QuickConnect => ctx.memory_mut(|m| m.request_focus(Id::unique("quick-connect"))),
            Command::MultiExec => self.multiexec = !self.multiexec,
            Command::Settings => self.settings_dialog = Some(SettingsDialog::new(&self.settings)),
            Command::ShortcutsHelp => self.modal = Some(Modal::Shortcuts),
            Command::Exit => ctx.send_viewport_cmd(ViewportCommand::Close),
            Command::CloseTab
            | Command::DuplicateTab
            | Command::RenameTab
            | Command::RestartSession
            | Command::SaveOutput
            | Command::PrintOutput => {}
        }
        ctx.request_repaint();
    }

    /// Paste `text` into a terminal tab (asking first for multi-line text if set).
    pub(super) fn paste_into(&mut self, tab: u64, text: String) {
        if self.settings.warn_multiline_paste && text.contains('\n') {
            self.modal = Some(Modal::ConfirmPaste { tab, text });
        } else {
            self.pending.push(Action::Paste { tab, text });
        }
    }

    /// Zoom the active terminal's font: its own size if the session has one,
    /// otherwise the global size.
    fn zoom_active(&mut self, steps: i32) {
        let own = self.tabs.get_mut(self.active).and_then(Tab::term_mut).and_then(|t| t.session.font_size.as_mut());
        match own {
            Some(size) => *size = (*size + steps as f32).clamp(6.0, 48.0),
            None => self.zoom_font(steps),
        }
    }

    /// Back to the configured font size (the saved session's own size, or the default).
    fn zoom_reset(&mut self) {
        let saved = self
            .active_term()
            .filter(|t| t.session.font_size.is_some())
            .map(|t| t.saved_id.and_then(|id| self.store.get(id)).and_then(|s| s.font_size));
        match saved {
            Some(size) => {
                if let Some(t) = self.tabs.get_mut(self.active).and_then(Tab::term_mut) {
                    t.session.font_size = size;
                }
            }
            None => {
                self.settings.font_size = Settings::default().font_size;
                self.mark_settings_dirty();
            }
        }
    }

    /// Send a tab's terminal output to the default printer (the Windows "print" verb
    /// on a temporary text file, like MobaXterm's "Print terminal output").
    pub(super) fn print_output(&mut self, tab: u64) {
        let Some(t) = self.tab_index(tab).and_then(|i| self.tabs[i].term()) else { return };
        let name: String = t
            .session
            .display_name()
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' })
            .collect();
        let dir = std::env::temp_dir().join("RustXterm");
        let path = dir.join(format!("{name}_{}.txt", chrono::Local::now().format("%Y%m%d_%H%M%S")));
        let result = std::fs::create_dir_all(&dir)
            .and_then(|_| std::fs::write(&path, t.terminal.buffer_text()))
            .and_then(|_| print_file(&path));
        match result {
            Ok(()) => self.toast("Terminal output sent to the default printer"),
            Err(e) => self.toast_error(format!("Printing failed: {e}")),
        }
    }
}

/// Print a file with its application's "print" verb (Notepad for text).
fn print_file(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let file = wide(&path.to_string_lossy());
        std::thread::spawn(move || {
            let verb = wide("print");
            // SAFETY: plain Win32 call with valid NUL-terminated UTF-16 buffers.
            let result = unsafe {
                ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_HIDE)
            };
            if result as isize > 32 {
                Ok(())
            } else {
                Err(std::io::Error::other(format!("no application can print text files (code {})", result as isize)))
            }
        })
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("print thread panicked")))
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("lp").arg(path).status().map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Modifiers;

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    #[test]
    fn clipboard_keys_become_events_for_text_fields() {
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let mut events = vec![
            press(Key::C, ctrl),
            press(Key::Insert, ctrl),
            press(Key::X, ctrl),
            press(Key::Delete, Modifiers::SHIFT),
            press(Key::V, ctrl),
            press(Key::Insert, Modifiers::SHIFT),
            press(Key::C, ctrl | Modifiers::SHIFT),
            press(Key::A, ctrl),
            Event::Text("x".into()),
        ];
        clipboard_events(&mut events, || Some("a\r\nb".into()));
        assert_eq!(
            events,
            vec![
                Event::Copy,
                Event::Copy,
                Event::Cut,
                Event::Cut,
                Event::Paste("a\nb".into()),
                Event::Paste("a\nb".into()),
                press(Key::C, ctrl | Modifiers::SHIFT),
                press(Key::A, ctrl),
                Event::Text("x".into()),
            ]
        );
        // An empty clipboard pastes nothing (like egui-winit).
        let mut events = vec![press(Key::V, ctrl)];
        clipboard_events(&mut events, || None);
        assert!(events.is_empty());
    }
}
