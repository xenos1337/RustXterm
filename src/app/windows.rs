//! Dialog plumbing: shows the open editor or modal each frame, applies their
//! results, and draws toast notifications.

use super::*;
use crate::dialogs::{modal, widgets};
use crate::keybinds::MAC;

/// The multi-line paste warning with a preview: `Some(true)` to paste.
fn paste_dialog(ctx: &egui::Context, text: &str) -> Option<bool> {
    let lines = text.lines().count();
    let size = modal::Size::Fit(560.0);
    let shown = modal::show(ctx, "confirm-paste", "Paste multiple lines?", size, modal::Backdrop::Cancels, |ui, frame| {
        ui.label(
            RichText::new(format!("The clipboard contains {lines} lines. Each line may run as a command."))
                .color(theme::TEXT_DIM()),
        );
        Frame::new()
            .fill(theme::BG_BASE())
            .stroke(Stroke::new(1.0, theme::BORDER()))
            .corner_radius(6)
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::both()
                    .max_height(220.0f32.min(ui.available_height() - 90.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).monospace().color(theme::TEXT())).extend());
                    });
            });
        let mut result = None;
        widgets::footer(ui, |ui| {
            let cancel = widgets::cancel_button(ui);
            if cancel.clicked() {
                result = Some(false);
            }
            let paste = widgets::primary_button(ui, "Paste");
            if frame.first {
                paste.request_focus();
            }
            let enter = !frame.first && ui.input(|i| i.key_pressed(Key::Enter)) && !cancel.has_focus();
            if paste.clicked() || enter {
                result = Some(true);
            }
        });
        result
    });
    if shown.cancelled { Some(false) } else { shown.inner }
}
/// Help → Keyboard shortcuts: the effective bindings (Settings → Keyboard),
/// the terminal keys and the mouse.
fn shortcuts_contents(ui: &mut Ui, keymap: &crate::keybinds::Keymap, settings: &Settings) {
    use crate::dialogs::settings_keyboard::{chord_caps, text_caps};
    use crate::keybinds::{Command, Group};
    ui.spacing_mut().interact_size.y = 20.0;
    let row = |ui: &mut Ui, label: &str, add_keys: &mut dyn FnMut(&mut Ui)| {
        ui.label(RichText::new(label).color(theme::TEXT_DIM()));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            add_keys(ui);
        });
        ui.end_row();
    };
    for group in Group::ALL {
        let commands: Vec<Command> = Command::ALL
            .into_iter()
            .filter(|c| c.info().group == group && !keymap.chords(*c).is_empty())
            .collect();
        if commands.is_empty() {
            continue;
        }
        crate::dialogs::widgets::section_title(ui, group.label());
        egui::Grid::new(("shortcuts", group.label())).num_columns(2).min_col_width(200.0).spacing([16.0, 4.0]).show(ui, |ui| {
            for cmd in commands {
                row(ui, cmd.label(), &mut |ui| {
                    for (i, chord) in keymap.chords(cmd).iter().enumerate() {
                        if i > 0 {
                            ui.label(RichText::new("or").small().color(theme::TEXT_MUTED()));
                        }
                        chord_caps(ui, chord);
                    }
                });
            }
        });
        ui.add_space(6.0);
    }
    let ctrl_backspace = match settings.ctrl_backspace {
        crate::config::CtrlBackspace::Auto => "Delete the previous word (^W, or ^H in Windows shells)",
        crate::config::CtrlBackspace::CtrlW => "Delete the previous word (^W)",
        crate::config::CtrlBackspace::CtrlH => "Delete the previous word (^H)",
        crate::config::CtrlBackspace::EscDel => "Delete the previous word (ESC DEL)",
        crate::config::CtrlBackspace::Backspace => "Backspace",
    };
    let ctrl_c = if settings.ctrl_c_copies_selection { "Copy the selection, otherwise interrupt (^C)" } else { "Interrupt (^C)" };
    let ctrl_v = if settings.ctrl_v_pastes { "Paste" } else { "Send ^V" };
    let terminal_keys: [(&str, &str); 6] = [
        ("Ctrl+C", ctrl_c),
        ("Ctrl+V", ctrl_v),
        ("Ctrl+Backspace", ctrl_backspace),
        ("Ctrl+Delete", "Delete the next word"),
        ("Ctrl+Left / Ctrl+Right", "Previous / next word"),
        (if MAC { "Option+key" } else { "Alt+key" }, if settings.alt_is_meta { "Meta (ESC + key)" } else { "The key itself" }),
    ];
    let mouse: [(&str, &str); 8] = [
        ("Select", if settings.copy_on_select { "Copy (automatic)" } else { "Select text" }),
        ("Right-click", if settings.right_click_paste { "Paste (Ctrl+right-click: menu)" } else { "Terminal menu" }),
        ("Middle-click", "Paste"),
        ("Double / triple click", "Select word / line"),
        (if MAC { "Option+drag" } else { "Alt+drag" }, "Block selection"),
        ("Shift+click", "Extend the selection"),
        (if MAC { "Cmd+click" } else { "Ctrl+click" }, "Open link"),
        (if MAC { "Cmd+Wheel" } else { "Ctrl+Wheel" }, "Font size"),
    ];
    for (title, rows) in [("Terminal keys", &terminal_keys[..]), ("Mouse", &mouse[..])] {
        crate::dialogs::widgets::section_title(ui, title);
        egui::Grid::new(("shortcuts", title)).num_columns(2).min_col_width(200.0).spacing([16.0, 4.0]).show(ui, |ui| {
            for (keys, what) in rows {
                row(ui, what, &mut |ui| text_caps(ui, keys));
            }
        });
        ui.add_space(6.0);
    }
}

fn about_contents(ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 4.0;
    ui.horizontal(|ui| {
        crate::icons::show(ui, crate::icons::Icon::Shell, 48.0);
        ui.vertical(|ui| {
            ui.label(RichText::new("RustXterm").size(22.0).strong().color(theme::TEXT()));
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
        });
    });
    ui.add_space(6.0);
    ui.label("A remote terminal with a built-in SFTP browser, for Windows, macOS and Linux.");
    ui.add_space(4.0);
    for line in [
        "Tabbed terminals with full xterm emulation (alacritty_terminal)",
        "SSH with keys, agent, passwords, 2FA, jump hosts, tunnels, X11 forwarding",
        "File browser for SFTP, FTP/FTPS, S3 and local folders, with drag & drop",
        if cfg!(windows) {
            "Telnet, serial ports, local shells (PowerShell, cmd, WSL, Git Bash)"
        } else {
            "Telnet, serial ports, local shells (your login shell, bash, zsh, fish, pwsh)"
        },
        "RDP and VNC launchers, remote monitoring, MultiExec, split view",
        "Imports MobaXterm sessions and colors",
    ] {
        ui.label(format!("•  {line}"));
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new(format!("Data folder: {}", crate::util::data_dir().display()))
            .small()
            .color(theme::TEXT_MUTED()),
    );
}

fn tunnels_contents(ui: &mut Ui, tunnels: &[(String, Vec<String>)]) {
    if tunnels.is_empty() {
        ui.label(RichText::new("No tunnels are active.").color(theme::TEXT_MUTED()));
    }
    for (session, forwards) in tunnels {
        ui.label(RichText::new(session).strong());
        for f in forwards {
            ui.label(format!("    🔀 {f}"));
        }
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new("Add tunnels to an SSH session in its settings (Network settings tab).")
            .small()
            .color(theme::TEXT_MUTED()),
    );
}

/// Give every open terminal the colours and keyword highlighting of `settings`;
/// returns whether any of them changed.
fn show_terminal_colors(tabs: &[Tab], settings: &Settings) -> bool {
    tabs.iter().filter_map(Tab::term).fold(false, |changed, t| t.terminal.apply_colors(settings) | changed)
}

impl RustXtermApp {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        // Actions queued by this frame's UI may open a dialog: run them now, so the
        // dialog (and its input-blocking scrim) appears in this very frame.
        self.process_actions(ctx);
        let open_now = self.session_dialog.is_some() || self.settings_dialog.is_some();
        if open_now && !self.dialog_was_open {
            // Typing must go to the new dialog, not to the shell behind it.
            self.surrender_terminal_focus(ctx);
        }
        self.dialog_was_open = open_now;

        if let Some(dialog) = &mut self.session_dialog {
            let folders = self.store.folders.clone();
            if let Some(outcome) = dialog.show(ctx, &folders, &self.settings) {
                self.session_dialog = None;
                match outcome {
                    SessionDialogOutcome::Save { mut session, launch } => {
                        let is_new = self.store.get(session.id).is_none();
                        if is_new {
                            session.name = self.store.unique_name(&session.folder, &session.name);
                        }
                        self.store.upsert(session.clone());
                        self.save_store();
                        if launch {
                            let id = session.id;
                            self.pending.push(Action::OpenSession {
                                session: Box::new(session),
                                saved_id: Some(id),
                            });
                        }
                    }
                    SessionDialogOutcome::LaunchOnly(session) => {
                        self.pending.push(Action::OpenSession { session: Box::new(session), saved_id: None });
                    }
                    SessionDialogOutcome::Cancel => {}
                }
            }
        }

        let settings_outcome = match &mut self.settings_dialog {
            Some(dialog) => {
                let outcome = dialog.show(ctx);
                // Colour changes show in open terminals while the dialog is still open.
                if outcome.is_none() && show_terminal_colors(&self.tabs, dialog.draft()) {
                    ctx.request_repaint();
                }
                outcome
            }
            None => None,
        };
        if let Some(outcome) = settings_outcome {
            self.settings_dialog = None;
            match outcome {
                SettingsOutcome::Apply { original, edited } => {
                    let new = Settings::merge_changes(&self.settings, &original, &edited);
                    let font_changed = new.font_name != self.settings.font_name;
                    let tls_changed = new.require_hybrid_tls != self.settings.require_hybrid_tls;
                    self.settings = new;
                    if tls_changed {
                        self.poll_update_check(ctx);
                    }
                    if font_changed {
                        fonts::install_fonts(ctx, &self.settings.font_name);
                        self.font_generation += 1;
                    }
                    Self::apply_appearance(ctx, &mut self.settings);
                    ctx.set_zoom_factor(self.settings.ui_zoom);
                    for t in self.tabs.iter().filter_map(Tab::term) {
                        t.terminal.apply_settings(&self.settings);
                    }
                    self.save_settings();
                }
                // The dialog previews themes, icon packs and terminal colours live: put ours back.
                SettingsOutcome::Cancel => {
                    Self::apply_appearance(ctx, &mut self.settings);
                    show_terminal_colors(&self.tabs, &self.settings);
                }
            }
        }

        if self.dialog_was_open && self.session_dialog.is_none() && self.settings_dialog.is_none() {
            self.dialog_was_open = false;
            self.refocus_active();
        }
        self.modal_ui(ctx);
        modal::end_frame(ctx);
        if self.any_modal_open() {
            // Keys typed into a dialog must never reach a shell behind it.
            self.surrender_terminal_focus(ctx);
        }
    }

    /// Switch to the theme, accent colour and icon pack of `settings` (instantly);
    /// when the terminal follows the theme, take over the theme's terminal colours.
    pub(super) fn apply_appearance(ctx: &egui::Context, settings: &mut Settings) {
        theme::set_theme(&settings.ui_theme, settings.accent_override);
        crate::icons::set_pack(&settings.icon_pack);
        theme::apply(ctx);
        if settings.terminal_follows_theme
            && let Some(palette) = theme::terminal_palette(&theme::current_name())
        {
            settings.palette = palette;
        }
    }

    /// A dialog is open: the app behind it takes no input.
    pub(super) fn any_modal_open(&self) -> bool {
        self.session_dialog.is_some()
            || self.settings_dialog.is_some()
            || self.modal.is_some()
            || self.tabs.iter().filter_map(Tab::term).any(|t| t.sftp.dialog_open())
    }

    /// Show the current modal (stacked over an open editor, if any).
    pub(super) fn modal_ui(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.modal.take() else { return };
        let done = self.modal_dialog(ctx, &mut modal);
        if !done {
            self.modal = Some(modal);
        } else if self.modal.is_none() && self.session_dialog.is_none() && self.settings_dialog.is_none() {
            self.refocus_active();
        }
    }

    /// Show one frame of `modal`; returns whether it is finished.
    fn modal_dialog(&mut self, ctx: &egui::Context, modal: &mut Modal) -> bool {
        match modal {
            Modal::ConfirmExit { running } => {
                let text = format!("{running} session(s) are still running and will be closed.");
                let answer = modal::confirm(ctx, "confirm-exit", "Exit RustXterm?", &text, "Exit", true);
                if answer == Some(true) {
                    self.allow_close = true;
                    self.save_on_exit();
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
                }
                answer.is_some()
            }
            Modal::ConfirmDeleteSessions(ids) => {
                let (title, text) = match ids.as_slice() {
                    [id] => {
                        let name = self.store.get(*id).map(|s| s.display_name()).unwrap_or_default();
                        ("Delete session?", format!("\"{name}\" will be removed from your saved sessions."))
                    }
                    _ => ("Delete sessions?", format!("{} sessions will be removed from your saved sessions.", ids.len())),
                };
                let answer = modal::confirm(ctx, "confirm-delete-session", title, &text, "Delete", true);
                if answer == Some(true) {
                    for id in ids.iter() {
                        self.store.remove(*id);
                    }
                    self.save_store();
                }
                answer.is_some()
            }
            Modal::ConfirmDeleteFolder(folder) => {
                let count = self
                    .store
                    .sessions
                    .iter()
                    .filter(|s| s.folder == *folder || s.folder.starts_with(&format!("{folder}/")))
                    .count();
                let text = format!("\"{folder}\" and the {count} session(s) inside it will be deleted.");
                let answer = modal::confirm(ctx, "confirm-delete-folder", "Delete folder?", &text, "Delete", true);
                if answer == Some(true) {
                    self.store.remove_folder(folder);
                    self.save_store();
                }
                answer.is_some()
            }
            Modal::Message { title, text } => modal::info(ctx, "message", title, 460.0, |ui| {
                ui.label(RichText::new(text.as_str()).color(theme::TEXT_DIM()));
            }),
            Modal::Question { key, pending } => {
                // The session was closed or restarted meanwhile: nothing to answer.
                if pending.abandoned() {
                    return true;
                }
                match crate::dialogs::question::show(ctx, key, &pending.question) {
                    Some(answer) => {
                        pending.answer(answer);
                        ctx.request_repaint();
                        true
                    }
                    None => false,
                }
            }
            Modal::ConfirmUpdateRestart { running } => {
                let text = format!("{running} session(s) are still running and will be closed.");
                let answer = modal::confirm(ctx, "confirm-update-restart", "Restart to update?", &text, "Restart", true);
                if answer == Some(true) {
                    self.restart_for_update(ctx);
                }
                answer.is_some()
            }
            Modal::ConfirmPaste { tab, text } => match paste_dialog(ctx, text) {
                Some(paste) => {
                    if paste {
                        self.pending.push(Action::Paste { tab: *tab, text: std::mem::take(text) });
                    }
                    true
                }
                None => false,
            },
            Modal::RenameFolder { folder, name } => {
                let label = format!("New name for folder \"{folder}\"");
                match modal::prompt(ctx, "rename-folder", "Rename folder", &label, name, "Rename") {
                    Some(true) if name.trim().is_empty() => false,
                    Some(true) => {
                        self.store.rename_folder(folder, name);
                        self.save_store();
                        true
                    }
                    Some(false) => true,
                    None => false,
                }
            }
            Modal::NewFolder { parent, name } => {
                let label = if parent.is_empty() {
                    "Folder name".to_owned()
                } else {
                    format!("Folder name (in \"{parent}\")")
                };
                match modal::prompt(ctx, "new-folder", "New folder", &label, name, "Create") {
                    Some(true) if name.trim().is_empty() => false,
                    Some(true) => {
                        let clean = name.trim().replace(['/', '\\'], " ");
                        let path = if parent.is_empty() { clean } else { format!("{parent}/{clean}") };
                        self.store.add_folder(&path);
                        self.save_store();
                        true
                    }
                    Some(false) => true,
                    None => false,
                }
            }
            Modal::RenameTab { tab, name } => {
                let label = "Tab title (leave empty for the default)";
                match modal::prompt(ctx, "rename-tab", "Rename tab", label, name, "Rename") {
                    Some(true) => {
                        let id = *tab;
                        let title = name.trim().to_owned();
                        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                            t.custom_title = (!title.is_empty()).then_some(title);
                        }
                        true
                    }
                    Some(false) => true,
                    None => false,
                }
            }
            Modal::Shortcuts => {
                let (keymap, settings) = (&self.keymap, &self.settings);
                modal::info(ctx, "shortcuts", "Keyboard & mouse shortcuts", 560.0, |ui| shortcuts_contents(ui, keymap, settings))
            }
            Modal::ConfirmPrint { tab } => {
                let tab = *tab;
                let lines = self
                    .tab_index(tab)
                    .and_then(|i| self.tabs[i].term())
                    .map_or(0, |t| t.terminal.buffer_text().lines().count());
                let text = format!("{lines} lines of terminal output will be sent to the default printer.");
                let answer = modal::confirm(ctx, "confirm-print", "Print terminal output?", &text, "Print", false);
                if answer == Some(true) {
                    self.print_output(tab);
                }
                answer.is_some()
            }
            Modal::About => modal::info(ctx, "about", "About RustXterm", 520.0, about_contents),
            Modal::Tunnels => {
                let tunnels: Vec<(String, Vec<String>)> = self
                    .tabs
                    .iter()
                    .filter_map(Tab::term)
                    .map(|t| (t.session.display_name(), t.status.lock().forwards.clone()))
                    .filter(|(_, forwards)| !forwards.is_empty())
                    .collect();
                modal::info(ctx, "tunnels", "Active SSH tunnels", 480.0, |ui| tunnels_contents(ui, &tunnels))
            }
        }
    }
    /// Toasts in the bottom-right corner: they rise a few pixels while fading in,
    /// and fade out before they expire. Repaints only while one is animating.
    pub(super) fn toasts_ui(&mut self, ctx: &egui::Context) {
        let life = |t: &Toast| Duration::from_secs(if t.error { 8 } else { 4 }).as_secs_f32();
        self.toasts.retain(|t| t.at.elapsed().as_secs_f32() < life(t));
        if self.toasts.is_empty() {
            return;
        }
        let fade = if crate::motion::reduced() { 0.0 } else { crate::motion::NORMAL };
        // Seconds until the next frame that needs drawing (0 = animating now).
        let mut wake = f32::MAX;
        egui::Area::new(Id::unique("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-12.0, -(theme::STATUS_BAR_H + 10.0)))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for t in &self.toasts {
                    let age = t.at.elapsed().as_secs_f32();
                    let left = life(t) - age;
                    let (t_in, t_out) = if fade > 0.0 {
                        ((age / fade).min(1.0), (left / fade).clamp(0.0, 1.0))
                    } else {
                        (1.0, 1.0)
                    };
                    wake = if t_in < 1.0 || t_out < 1.0 { 0.0 } else { wake.min(left - fade) };
                    let rise = crate::motion::rise(t_in).round() as i8;
                    ui.scope(|ui| {
                        ui.multiply_opacity(crate::motion::fade_in(t_in) * crate::motion::ease(t_out));
                        Frame::new()
                            .fill(theme::BG_ELEVATED())
                            .stroke(Stroke::new(1.0, theme::BORDER()))
                            .corner_radius(theme::RADIUS_CARD)
                            .shadow(ui.style().visuals.popup_shadow)
                            .inner_margin(Margin::symmetric(12, 8))
                            // Constant total height: the card itself moves, not the stack.
                            .outer_margin(Margin {
                                top: rise,
                                bottom: crate::motion::TOAST_RISE as i8 - rise,
                                ..Default::default()
                            })
                            .show(ui, |ui| {
                                ui.set_max_width(340.0);
                                ui.horizontal(|ui| {
                                    let dot = if t.error { theme::BAD() } else { theme::GOOD() };
                                    let (r, _) = ui.allocate_exact_size(vec2(6.0, 14.0), Sense::hover());
                                    ui.painter().circle_filled(r.center(), 3.0, dot);
                                    ui.add(egui::Label::new(RichText::new(&t.text).color(theme::TEXT())).wrap());
                                });
                            });
                    });
                }
            });
        if wake <= 0.0 {
            ctx.request_repaint();
        } else if wake < f32::MAX {
            ctx.request_repaint_after(Duration::from_secs_f32(wake.max(0.02)));
        }
    }
}
