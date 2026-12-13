//! The ☰ main menu (every action of MobaXterm's menu bar) and shared menu helpers.

use super::*;
use super::toolbar::{ghost_fill, hover_active, paint_icon};
use crate::icons::Icon;
use crate::keybinds::Command;
use crate::motion;

const ICON_SLOT: f32 = 14.0;

/// A 14px icon slot for sub-menu buttons (keeps labels aligned when `icon` is `None`).
pub(super) fn icon_atom(icon: Option<Icon>) -> egui::Atom<'static> {
    egui::Atom::paint(vec2(ICON_SLOT, ICON_SLOT), move |ui, args| {
        if let Some(icon) = icon {
            paint_icon(ui.painter(), icon, args.rect, theme::TEXT_DIM());
        }
    })
}

/// Compact rows for a menu or context menu (call first in the menu's contents).
pub(super) fn compact_menu(ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 1.0;
    ui.spacing_mut().interact_size.y = theme::ROW_H;
}

/// A 24px menu entry: icon slot, label and an optional right-aligned shortcut.
/// Its hover fill and colours fade.
pub(super) fn menu_item(ui: &mut Ui, icon: Option<Icon>, text: &str, shortcut: &str, enabled: bool) -> egui::Response {
    let text_color = if enabled { theme::TEXT() } else { theme::TEXT_MUTED() };
    let label = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(theme::FONT_BODY), text_color);
    let keys = (!shortcut.is_empty())
        .then(|| ui.painter().layout_no_wrap(shortcut.to_owned(), FontId::proportional(theme::FONT_SMALL), theme::TEXT_MUTED()));
    let keys_w = keys.as_ref().map_or(0.0, |k| k.size().x + 24.0);
    let width = 8.0 + ICON_SLOT + 8.0 + label.size().x + keys_w + 8.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    // Menus lay out top-down justified, so the row spans the menu's full width.
    let resp = ui.allocate_response(vec2(width, theme::ROW_H), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let hot = enabled && (resp.hovered() || resp.has_focus());
    let (hover, _) = hover_active(ui, resp.id, hot, false);
    let rect = resp.rect;
    let painter = ui.painter();
    let fill = ghost_fill(hover, 0.0);
    if fill.a() > 0 {
        painter.rect_filled(rect, 4.0, fill);
    }
    let cy = rect.center().y;
    if let Some(icon) = icon {
        let tint = if enabled { motion::mix(theme::TEXT_DIM(), theme::TEXT(), hover) } else { theme::TEXT_MUTED() };
        let r = Rect::from_min_size(egui::pos2(rect.left() + 8.0, cy - ICON_SLOT / 2.0), vec2(ICON_SLOT, ICON_SLOT));
        paint_icon(painter, icon, r, tint);
    }
    let x = rect.left() + 8.0 + ICON_SLOT + 8.0;
    painter.galley(egui::pos2(x, cy - label.size().y / 2.0), label, text_color);
    if let Some(keys) = keys {
        let pos = egui::pos2(rect.right() - 8.0 - keys.size().x, cy - keys.size().y / 2.0);
        painter.galley(pos, keys, theme::TEXT_MUTED());
    }
    resp
}

/// A compact submenu entry that opens `add_contents` beside it.
pub(super) fn submenu(ui: &mut Ui, icon: Option<Icon>, text: &str, add_contents: impl FnOnce(&mut Ui)) {
    ui.menu_button((icon_atom(icon), text.to_owned()), |ui| {
        compact_menu(ui);
        add_contents(ui);
    });
}

impl RustXtermApp {
    /// Content of the ☰ button in the top bar.
    pub(super) fn main_menu(&mut self, ui: &mut Ui) {
        compact_menu(ui);
        if menu_item(ui, Some(Icon::Session), "New session…", &self.keymap.label(Command::NewSession), true).clicked() {
            self.pending.push(Action::NewSession { folder: String::new() });
            ui.close();
        }
        if menu_item(ui, Some(Icon::StartTerminal), "New local terminal", &self.keymap.label(Command::NewTerminal), true).clicked() {
            self.pending.push(Action::NewLocalTerminal(None));
            ui.close();
        }
        submenu(ui, Some(Icon::Shell), "Open shell", |ui| self.shell_menu(ui));
        ui.separator();
        submenu(ui, None, "Terminal", |ui| self.terminal_menu(ui));
        submenu(ui, None, "Sessions", |ui| self.sessions_menu(ui));
        submenu(ui, None, "View", |ui| self.view_menu(ui));
        submenu(ui, Some(Icon::Split), "Split", |ui| self.split_menu(ui));
        ui.separator();
        if menu_item(ui, Some(Icon::Settings), "Settings…", &self.keymap.label(Command::Settings), true).clicked() {
            self.settings_dialog = Some(SettingsDialog::new(&self.settings));
            ui.close();
        }
        submenu(ui, None, "Data & files", |ui| self.data_menu(ui));
        submenu(ui, Some(Icon::Help), "Help", |ui| self.help_menu(ui));
        ui.separator();
        if menu_item(ui, Some(Icon::Exit), "Exit", &self.keymap.label(Command::Exit), true).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            ui.close();
        }
    }

    fn terminal_menu(&mut self, ui: &mut Ui) {
        let active_id = self.tabs.get(self.active).map(|t| t.id).unwrap_or(HOME_TAB_ID);
        let has_term = self.active_term().is_some();
        let entries = [
            (None, "Copy selection", Command::Copy),
            (None, "Paste", Command::Paste),
            (None, "Select all", Command::SelectAll),
            (None, "Find…", Command::Find),
            (None, "Clear scrollback", Command::ClearScrollback),
            (Some(Icon::Refresh), "Reset terminal", Command::ResetTerminal),
            (None, "Save output…", Command::SaveOutput),
            (None, "Print output…", Command::PrintOutput),
        ];
        for (icon, label, cmd) in entries {
            if menu_item(ui, icon, label, &self.keymap.label(cmd), has_term).clicked() {
                self.run_command(ui.ctx(), cmd);
                ui.close();
            }
        }
        let logging = self.active_term().is_some_and(|t| t.terminal.is_logging());
        if menu_item(ui, None, if logging { "Stop logging" } else { "Start logging…" }, "", has_term).clicked() {
            self.pending.push(Action::ToggleLogging(active_id));
            ui.close();
        }
        ui.separator();
        let multiexec = if self.multiexec { "Exit MultiExec" } else { "MultiExec" };
        if menu_item(ui, Some(Icon::MultiExec), multiexec, &self.keymap.label(Command::MultiExec), true).clicked() {
            self.multiexec = !self.multiexec;
            ui.close();
        }
        if menu_item(ui, Some(Icon::Close), "Close tab", &self.keymap.label(Command::CloseTab), has_term).clicked() {
            self.pending.push(Action::CloseTab(active_id));
            ui.close();
        }
    }

    fn sessions_menu(&mut self, ui: &mut Ui) {
        if menu_item(ui, Some(Icon::Folder), "New folder…", "", true).clicked() {
            self.modal = Some(Modal::NewFolder {
                parent: String::new(),
                name: String::new(),
            });
            ui.close();
        }
        if menu_item(ui, Some(Icon::RecoverSessions), "Recover previous sessions", "", true).clicked() {
            self.recover_sessions();
            ui.close();
        }
        if menu_item(ui, None, "Import from MobaXterm…", "", true).clicked() {
            let path = rfd::FileDialog::new()
                .set_title("Select MobaXterm.ini")
                .add_filter("MobaXterm configuration", &["ini"])
                .set_directory(
                    self.moba_ini
                        .as_ref()
                        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                        .unwrap_or_else(|| {
                            if cfg!(windows) {
                                PathBuf::from(r"C:\Program Files (x86)\Mobatek\MobaXterm")
                            } else {
                                dirs::home_dir().unwrap_or_default()
                            }
                        }),
                )
                .pick_file();
            if path.is_some() {
                self.pending.push(Action::ImportMoba(path));
            }
            ui.close();
        }
        let recent = self.recent_sessions(10);
        if !recent.is_empty() {
            ui.separator();
            ui.label(super::toolbar::section_title("Recent"));
        }
        for (id, name, ty) in recent {
            if menu_item(ui, Some(crate::icons::for_session(ty)), &name, "", true).clicked() {
                self.pending.push(Action::OpenSaved(id));
                ui.close();
            }
        }
    }

    pub(super) fn view_menu(&mut self, ui: &mut Ui) {
        let mut open = self.sidebar_open();
        if crate::ui_kit::checkbox(ui, &mut open, "Show side panel").changed() {
            self.toggle_sidebar();
        }
        let sessions = open && self.sidebar == SidebarTab::Sessions;
        if crate::ui_kit::radio(ui, sessions, "Sessions").clicked() {
            self.show_sidebar_tab(SidebarTab::Sessions);
            ui.close();
        }
        let files = open && self.sidebar == SidebarTab::Sftp;
        if self.sidebar_available(SidebarTab::Sftp) && crate::ui_kit::radio(ui, files, "Files (SFTP)").clicked() {
            self.show_sidebar_tab(SidebarTab::Sftp);
            ui.close();
        }
        ui.separator();
        for (label, cmd) in [
            ("Larger font", Command::ZoomIn),
            ("Smaller font", Command::ZoomOut),
            ("Default font size", Command::ZoomReset),
        ] {
            if menu_item(ui, None, label, &self.keymap.label(cmd), true).clicked() {
                self.run_command(ui.ctx(), cmd);
            }
        }
        let label = if self.fullscreen { "Exit full screen" } else { "Full screen" };
        if menu_item(ui, None, label, &self.keymap.label(Command::Fullscreen), true).clicked() {
            self.fullscreen = !self.fullscreen;
            ui.ctx().send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
            ui.close();
        }
        ui.separator();
        if menu_item(ui, Some(Icon::Tunneling), "SSH tunnels…", "", true).clicked() {
            self.modal = Some(Modal::Tunnels);
            ui.close();
        }
    }

    pub(super) fn split_menu(&mut self, ui: &mut Ui) {
        compact_menu(ui);
        for mode in [SplitMode::Single, SplitMode::Vertical, SplitMode::Horizontal, SplitMode::Grid] {
            if crate::ui_kit::radio(ui, self.split == mode, mode.label()).clicked() {
                self.split = mode;
                ui.close();
            }
        }
        ui.separator();
        if menu_item(ui, None, "Next layout", "", true).clicked() {
            self.split = self.split.next();
            ui.close();
        }
    }

    fn data_menu(&mut self, ui: &mut Ui) {
        if menu_item(ui, Some(Icon::Folder), "Open configuration folder", "", true).clicked() {
            let _ = open_with_default_app(&crate::util::data_dir().to_string_lossy());
            ui.close();
        }
        if menu_item(ui, Some(Icon::Folder), "Open session logs folder", "", true).clicked() {
            let dir = PathBuf::from(&self.settings.log_dir);
            let _ = std::fs::create_dir_all(&dir);
            let _ = open_with_default_app(&dir.to_string_lossy());
            ui.close();
        }
        if menu_item(ui, None, "Edit known hosts", "", true).clicked() {
            let path = crate::util::data_dir().join("known_hosts");
            if !path.exists() {
                let _ = std::fs::write(&path, "");
            }
            let _ = open_with_default_app(&path.to_string_lossy());
            ui.close();
        }
        if menu_item(ui, Some(Icon::Delete), "Forget all saved passwords", "", true).clicked() {
            let keys = crate::secrets::list_keys();
            for k in &keys {
                crate::secrets::delete_password(k);
            }
            self.toast(format!("{} saved password(s) deleted", keys.len()));
            ui.close();
        }
    }

    pub(super) fn help_menu(&mut self, ui: &mut Ui) {
        if menu_item(ui, None, "Keyboard shortcuts", &self.keymap.label(Command::ShortcutsHelp), true).clicked() {
            self.modal = Some(Modal::Shortcuts);
            ui.close();
        }
        if menu_item(ui, None, "Check for updates", "", true).clicked() {
            self.start_update_check(ui.ctx(), true);
            ui.close();
        }
        if menu_item(ui, Some(Icon::Help), "About RustXterm", "", true).clicked() {
            self.modal = Some(Modal::About);
            ui.close();
        }
    }

    pub(super) fn shell_menu(&mut self, ui: &mut Ui) {
        compact_menu(ui);
        let mut shells: Vec<(String, ShellParams)> = if cfg!(windows) {
            vec![
                ("Windows PowerShell".into(), ShellParams { shell: ShellKind::PowerShell, ..Default::default() }),
                ("Command Prompt".into(), ShellParams { shell: ShellKind::Cmd, ..Default::default() }),
            ]
        } else {
            let login = crate::util::login_shell();
            let name = login.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let login = ShellParams { shell: ShellKind::System, ..Default::default() };
            let mut list = vec![(format!("Login shell ({name})"), login)];
            // Other installed shells, as custom commands.
            for other in ["bash", "zsh", "fish"] {
                if other != name && let Some(path) = crate::util::which(other) {
                    let argument = path.to_string_lossy().into_owned();
                    list.push((other.to_owned(), ShellParams { shell: ShellKind::Custom, argument, ..Default::default() }));
                }
            }
            list
        };
        if self.has_pwsh {
            shells.push(("PowerShell 7".into(), ShellParams { shell: ShellKind::Pwsh, ..Default::default() }));
        }
        if self.has_git_bash {
            shells.push(("Git Bash".into(), ShellParams { shell: ShellKind::GitBash, ..Default::default() }));
        }
        for d in self.wsl_distros.lock().iter() {
            shells.push((
                format!("WSL: {d}"),
                ShellParams {
                    shell: ShellKind::Wsl,
                    argument: d.clone(),
                    ..Default::default()
                },
            ));
        }
        for (label, params) in shells {
            let icon = if params.shell == ShellKind::Wsl { Icon::Wsl } else { Icon::Shell };
            if menu_item(ui, Some(icon), &label, "", true).clicked() {
                self.pending.push(Action::NewLocalTerminal(Some(params)));
                ui.close();
            }
        }
    }

    pub(super) fn recent_sessions(&self, limit: usize) -> Vec<(Uuid, String, SessionType)> {
        self.settings
            .recent_sessions
            .iter()
            .filter_map(|k| Uuid::parse_str(k).ok())
            .filter_map(|id| self.store.get(id))
            .take(limit)
            .map(|s| (s.id, s.display_name(), s.session_type()))
            .collect()
    }

    /// Reopen the saved sessions that were open when RustXterm was last closed.
    pub(super) fn recover_sessions(&mut self) {
        let ids: Vec<Uuid> = self
            .settings
            .last_open_sessions
            .iter()
            .filter_map(|k| Uuid::parse_str(k).ok())
            .filter(|id| self.store.get(*id).is_some())
            .collect();
        if ids.is_empty() {
            self.toast("No previous sessions to recover");
        }
        for id in ids {
            self.pending.push(Action::OpenSaved(id));
        }
    }

    /// Open the side panel on `tab`.
    pub(super) fn show_sidebar_tab(&mut self, tab: SidebarTab) {
        self.settings.show_sidebar = true;
        self.sidebar = tab;
        self.mark_settings_dirty();
    }
}
