//! The main window: tabs, sidebar, top bar and the session workspace.
//!
//! [`RustXtermApp`] owns every open tab and the saved sessions. UI code queues an
//! [`Action`] instead of mutating state mid-frame; [`RustXtermApp::process_actions`]
//! applies them. The submodules in `app/` split the drawing by area.

use egui::{
    vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Id, Key, Layout, Margin, Modifiers,
    Rect, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, ViewportCommand,
};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::backend::{self, local, serial, ssh, telnet, ConnState, SharedStatus};
use crate::clipboard::Clipboard;
use crate::config::Settings;
use crate::dialogs::{SessionDialog, SessionDialogOutcome, SettingsDialog, SettingsOutcome};
use crate::fonts;
use crate::launch;
use crate::mobaimport;
use crate::session::{
    parse_quick_connect, Session, SessionKind, SessionStore, SessionType, ShellKind, ShellParams,
};
use crate::filebrowser::FileBrowser as SftpBrowser;
use crate::terminal::view::{self, EndedKey, MenuAction, ViewParams, ViewState};
use crate::terminal::{BackendCmd, Terminal};
use crate::theme;
use crate::util::{format_size, format_uptime, git_bash_path, open_with_default_app};

mod home;
mod menu;
mod shortcuts;
mod sidebar;
mod statusbar;
mod tabs;
mod toolbar;
mod windows;
mod workspace;

const HOME_TAB_ID: u64 = 0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Sessions,
    Sftp,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SplitMode {
    Single,
    Vertical,
    Horizontal,
    Grid,
}

impl SplitMode {
    fn panes(self) -> usize {
        match self {
            SplitMode::Single => 1,
            SplitMode::Vertical | SplitMode::Horizontal => 2,
            SplitMode::Grid => 4,
        }
    }

    fn next(self) -> Self {
        match self {
            SplitMode::Single => SplitMode::Vertical,
            SplitMode::Vertical => SplitMode::Horizontal,
            SplitMode::Horizontal => SplitMode::Grid,
            SplitMode::Grid => SplitMode::Single,
        }
    }

    fn label(self) -> &'static str {
        match self {
            SplitMode::Single => "Single terminal",
            SplitMode::Vertical => "2 terminals side by side",
            SplitMode::Horizontal => "2 terminals stacked",
            SplitMode::Grid => "4 terminals (2×2)",
        }
    }
}

struct TermTab {
    session: Session,
    saved_id: Option<Uuid>,
    terminal: Terminal,
    view: ViewState,
    status: SharedStatus,
    sftp: SftpBrowser,
    sftp_only: bool,
    sftp_shown_generation: u64,
    /// Excluded from MultiExec broadcasting (MobaXterm's per-terminal checkbox).
    multiexec_excluded: bool,
}

enum TabKind {
    Home,
    Term(Box<TermTab>),
}

struct Tab {
    id: u64,
    custom_title: Option<String>,
    kind: TabKind,
}

impl Tab {
    fn title(&self) -> String {
        if let Some(t) = &self.custom_title {
            return t.clone();
        }
        match &self.kind {
            TabKind::Home => "Home".into(),
            TabKind::Term(t) => t.session.display_name(),
        }
    }

    fn term(&self) -> Option<&TermTab> {
        match &self.kind {
            TabKind::Term(t) => Some(t),
            TabKind::Home => None,
        }
    }

    fn term_mut(&mut self) -> Option<&mut TermTab> {
        match &mut self.kind {
            TabKind::Term(t) => Some(t),
            TabKind::Home => None,
        }
    }
}

struct Toast {
    text: String,
    error: bool,
    at: Instant,
}

enum Modal {
    ConfirmExit { running: usize },
    /// Restart into a downloaded update while sessions are running.
    ConfirmUpdateRestart { running: usize },
    ConfirmPaste { tab: u64, text: String },
    /// "Print terminal output" sends the tab's text to the default printer.
    ConfirmPrint { tab: u64 },
    /// Delete saved sessions (one, or a multi-selection from the session tree).
    ConfirmDeleteSessions(Vec<Uuid>),
    ConfirmDeleteFolder(String),
    RenameFolder { folder: String, name: String },
    NewFolder { parent: String, name: String },
    RenameTab { tab: u64, name: String },
    Message { title: String, text: String },
    Shortcuts,
    About,
    Tunnels,
    /// A session backend asks the user something (host key, certificate, ...).
    Question {
        /// Unique per question (keeps each popup's animation and focus state apart).
        key: String,
        pending: crate::backend::PendingQuestion,
    },
}

enum Action {
    /// Boxed: a `Session` is much larger than every other action.
    OpenSession { session: Box<Session>, saved_id: Option<Uuid> },
    OpenSaved(Uuid),
    EditSession(Uuid),
    DuplicateSession(Uuid),
    NewSession { folder: String },
    NewLocalTerminal(Option<ShellParams>),
    CloseTab(u64),
    CloseOtherTabs(u64),
    RestartTab(u64),
    DuplicateTab(u64),
    SaveOutput(u64),
    ToggleLogging(u64),
    Activate(u64),
    ImportMoba(Option<PathBuf>),
    Paste { tab: u64, text: String },
    Broadcast { from: u64, bytes: Vec<u8> },
    QuickConnect(String),
    /// Turn output highlighting on or off in every terminal (and save it).
    ToggleHighlight,
    /// Move saved sessions into a folder (`""` is the top level).
    MoveSessions { ids: Vec<Uuid>, folder: String },
}

struct UpdateCheck {
    pending: crate::update::Pending,
    manual: bool,
    require_hybrid_tls: bool,
}

pub struct RustXtermApp {
    settings: Settings,
    settings_dirty: Option<Instant>,
    store: SessionStore,
    tabs: Vec<Tab>,
    active: usize,
    next_tab_id: u64,
    clipboard: Clipboard,
    font_generation: u64,
    sidebar: SidebarTab,
    session_filter: String,
    quick_connect: String,
    session_dialog: Option<SessionDialog>,
    settings_dialog: Option<SettingsDialog>,
    split: SplitMode,
    multiexec: bool,
    /// MultiExec state the workspace last laid out (to react when it is toggled).
    multiexec_shown: bool,
    toasts: Vec<Toast>,
    modal: Option<Modal>,
    wsl_distros: Arc<Mutex<Vec<String>>>,
    has_pwsh: bool,
    has_git_bash: bool,
    allow_close: bool,
    moba_ini: Option<PathBuf>,
    last_term_size: Option<(usize, usize)>,
    pending: Vec<Action>,
    fullscreen: bool,
    dialog_was_open: bool,
    /// Last title sent to the window (the active session's name).
    window_title: String,
    /// Remote-monitoring CPU history per tab id (status bar sparkline).
    cpu_history: std::collections::HashMap<u64, statusbar::CpuHistory>,
    /// Effective keyboard shortcuts (defaults + `settings.keybindings`).
    keymap: crate::keybinds::Keymap,
    /// A running update check, and whether the user asked for it (then the
    /// result is always reported, not only a newer release).
    update_check: Option<UpdateCheck>,
    /// How this copy installs updates (`None`: only the release page is offered).
    update_method: Option<crate::update::Method>,
    /// The update being downloaded or waiting for a restart.
    update_job: Option<crate::update::Job>,
    /// The user chose "Later": no update banner until the next start.
    update_hidden: bool,
}

impl RustXtermApp {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, args: Vec<String>) -> Self {
        let ctx = &cc.egui_ctx;
        #[cfg(all(unix, not(target_os = "macos")))]
        crate::filebrowser::drag::install(cc);
        crate::motion::set_reduced_motion(settings.reduce_motion);
        let mut settings = settings;
        Self::apply_appearance(ctx, &mut settings);
        crate::icons::install(ctx);
        fonts::install_fonts(ctx, &settings.font_name);
        ctx.set_zoom_factor(settings.ui_zoom);

        let wsl_distros = Arc::new(Mutex::new(Vec::new()));
        {
            let list = wsl_distros.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                *list.lock() = crate::util::list_wsl_distros();
                ctx.request_repaint();
            });
        }

        // Remote files opened for editing / .rdp files from earlier runs.
        std::thread::spawn(|| crate::util::clean_temp(Duration::from_secs(3 * 24 * 3600)));
        std::thread::spawn(crate::update::clean_up);

        let store = SessionStore::load();
        let moba_ini = if settings.mobaxterm_imported {
            None
        } else {
            mobaimport::candidate_ini_paths().into_iter().next()
        };

        let mut app = RustXtermApp {
            settings,
            settings_dirty: None,
            store,
            tabs: vec![Tab {
                id: HOME_TAB_ID,
                custom_title: None,
                kind: TabKind::Home,
            }],
            active: 0,
            next_tab_id: 1,
            clipboard: Clipboard::new(),
            font_generation: 1,
            sidebar: SidebarTab::Sessions,
            session_filter: String::new(),
            quick_connect: String::new(),
            session_dialog: None,
            settings_dialog: None,
            split: SplitMode::Single,
            multiexec: false,
            multiexec_shown: false,
            toasts: Vec::new(),
            modal: None,
            wsl_distros,
            has_pwsh: local::pwsh_path().is_some(),
            has_git_bash: git_bash_path().is_some(),
            allow_close: false,
            moba_ini,
            last_term_size: None,
            pending: Vec::new(),
            fullscreen: false,
            dialog_was_open: false,
            window_title: "RustXterm".to_owned(),
            cpu_history: Default::default(),
            keymap: Default::default(),
            update_check: None,
            update_method: crate::update::method(),
            update_job: None,
            update_hidden: false,
        };
        app.keymap.sync(&app.settings.keybindings);
        if app.settings.check_for_updates && crate::util::unix_now().saturating_sub(app.settings.update_checked_at) >= 24 * 3600 {
            app.start_update_check(ctx, false);
        }
        // A release found by an earlier run that wasn't installed yet.
        app.auto_update(ctx);

        // A restart into an update reopens the sessions that were open.
        let restore = args.iter().any(|a| a == crate::update::RESTORE_ARG);
        if app.settings.restore_sessions_on_start || restore {
            for id in app.settings.last_open_sessions.clone() {
                if let Ok(uuid) = Uuid::parse_str(&id) && app.store.get(uuid).is_some() {
                    app.pending.push(Action::OpenSaved(uuid));
                }
            }
        }
        // Command line: `rustxterm [--local|-l] [--wsl] [user@host | session name | telnet://...]...`
        for arg in args {
            match arg.as_str() {
                "--local" | "-l" => app.pending.push(Action::NewLocalTerminal(None)),
                "--wsl" => app.pending.push(Action::NewLocalTerminal(Some(ShellParams {
                    shell: ShellKind::Wsl,
                    ..Default::default()
                }))),
                "--cmd" => app.pending.push(Action::NewLocalTerminal(Some(ShellParams {
                    shell: ShellKind::Cmd,
                    ..Default::default()
                }))),
                other if !other.starts_with('-') => app.pending.push(Action::QuickConnect(other.to_owned())),
                _ => {}
            }
        }
        app
    }

    // ------------------------------------------------------------------ updates

    /// Look for a newer release in the background. A `manual` check also reports
    /// "up to date" and errors; automatic ones stay quiet unless there is news.
    fn start_update_check(&mut self, ctx: &egui::Context, manual: bool) {
        self.request_update_check(manual, |required| crate::update::spawn(ctx.clone(), required));
    }

    fn request_update_check(&mut self, manual: bool, start: impl FnOnce(bool) -> crate::update::Pending) {
        let required = self.settings.require_hybrid_tls;
        if let Some(check) = &mut self.update_check && check.require_hybrid_tls == required {
            check.manual |= manual;
            return;
        }
        let was_manual = self.update_check.take().is_some_and(|check| check.manual);
        let manual = manual || was_manual;
        self.update_check = Some(UpdateCheck { pending: start(required), manual, require_hybrid_tls: required });
    }

    /// Take the result of a finished update check.
    fn poll_update_check(&mut self, ctx: &egui::Context) {
        self.poll_update_check_with(ctx, |required| crate::update::spawn(ctx.clone(), required));
    }

    fn poll_update_check_with(&mut self, ctx: &egui::Context, start: impl FnOnce(bool) -> crate::update::Pending) {
        let Some(check) = &self.update_check else { return };
        let manual = check.manual;
        if check.require_hybrid_tls != self.settings.require_hybrid_tls {
            // A previous check can still finish, but its result is no longer applicable.
            self.update_check = None;
            if manual || self.settings.check_for_updates {
                self.request_update_check(manual, start);
            }
            return;
        }
        let Some(outcome) = check.pending.result.lock().take() else { return };
        self.update_check = None;
        let current = env!("CARGO_PKG_VERSION");
        match outcome {
            crate::update::Outcome::Latest(version) => {
                self.settings.update_checked_at = crate::util::unix_now();
                if crate::update::is_newer(&version, current) {
                    if manual {
                        // Asking again shows a skipped version too.
                        self.settings.update_skipped.clear();
                        self.toast(format!("RustXterm {version} is available (see the Home tab)"));
                    }
                    self.settings.update_available = version;
                    self.auto_update(ctx);
                } else {
                    self.settings.update_available.clear();
                    if manual {
                        self.toast(format!("RustXterm {current} is the latest version"));
                    }
                }
                self.mark_settings_dirty();
            }
            crate::update::Outcome::Failed(e) if manual => self.toast_error(format!("Couldn't check for updates: {e}")),
            crate::update::Outcome::Failed(_) => {}
        }
    }

    /// The release the Home tab offers, if a newer one was found and not skipped.
    fn offered_update(&self) -> Option<String> {
        let version = &self.settings.update_available;
        let offer = crate::update::is_newer(version, env!("CARGO_PKG_VERSION")) && *version != self.settings.update_skipped;
        offer.then(|| version.clone())
    }

    /// Start installing the offered release when updates are automatic.
    fn auto_update(&mut self, ctx: &egui::Context) {
        if self.settings.check_for_updates && self.settings.auto_update {
            self.start_update(ctx);
        }
    }

    /// Download and install the offered release in the background (once).
    fn start_update(&mut self, ctx: &egui::Context) {
        let (Some(version), Some(method)) = (self.offered_update(), self.update_method.clone()) else { return };
        let running = self.update_job.as_ref().is_some_and(|job| !matches!(*job.stage.lock(), crate::update::Stage::Failed(_)));
        if !running {
            self.update_job = Some(crate::update::start(ctx.clone(), version, method, self.settings.require_hybrid_tls));
        }
    }

    /// Announce an update that finished downloading.
    fn poll_update_job(&mut self) {
        let Some(job) = &mut self.update_job else { return };
        if *job.stage.lock() == crate::update::Stage::Ready && !job.announced {
            job.announced = true;
            let text = format!("RustXterm {} is ready: restart to use it (see the Home tab)", job.version);
            self.toast(text);
        }
    }

    /// "Restart now": ask first when sessions would be closed.
    fn request_update_restart(&mut self, ctx: &egui::Context) {
        let running = self.running_sessions();
        if self.settings.confirm_exit && running > 0 {
            self.modal = Some(Modal::ConfirmUpdateRestart { running });
        } else {
            self.restart_for_update(ctx);
        }
    }

    /// Close RustXterm and start the new version (or the setup that installs it).
    fn restart_for_update(&mut self, ctx: &egui::Context) {
        let Some(job) = self.update_job.take() else { return };
        // Saved first: the new version may start before this one has exited.
        self.remember_open_sessions();
        if let Err(e) = job.finish(true) {
            self.toast_error(format!("Couldn't restart into the update: {e}"));
            self.update_job = Some(job);
            return;
        }
        self.allow_close = true;
        self.save_on_exit();
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
    }

    // ------------------------------------------------------------------ helpers

    fn toast(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast {
            text: text.into(),
            error: false,
            at: Instant::now(),
        });
    }

    fn toast_error(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast {
            text: text.into(),
            error: true,
            at: Instant::now(),
        });
    }

    fn mark_settings_dirty(&mut self) {
        if self.settings_dirty.is_none() {
            self.settings_dirty = Some(Instant::now());
        }
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save() {
            self.toast_error(format!("Could not save settings: {e}"));
        }
        self.settings_dirty = None;
    }

    fn save_store(&mut self) {
        if let Err(e) = self.store.save() {
            self.toast_error(format!("Could not save sessions: {e}"));
        }
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn active_term(&self) -> Option<&TermTab> {
        self.tabs.get(self.active).and_then(Tab::term)
    }

    fn running_sessions(&self) -> usize {
        self.tabs
            .iter()
            .filter_map(Tab::term)
            .filter(|t| !matches!(t.status.lock().state, ConnState::Disconnected(_)))
            .count()
    }

    fn local_shell_session(&self, params: Option<ShellParams>) -> Session {
        let params = params.unwrap_or_default();
        let label = match local::resolve(&params, &self.settings) {
            Ok(cmd) => cmd.label,
            Err(_) => "Terminal".into(),
        };
        let mut s = Session::new(SessionKind::Shell(params));
        s.name = label;
        s
    }

    fn start_backend(tab: &mut TermTab, settings: &Settings) {
        // Drop the previous backend's sender first so it releases exclusive
        // resources (COM ports) before we open them again.
        tab.terminal.set_backend(None);
        tab.status = backend::new_status();
        tab.terminal.new_gate();
        let feeder = tab.terminal.feeder();
        let size = tab.terminal.size;
        let status = tab.status.clone();
        // Per-session terminal type and keyboard compatibility profile.
        let term_options = tab.session.terminal.clone();
        tab.terminal.set_key_options(term_options.clone());
        tab.terminal
            .set_key_target(crate::terminal::input::key_target(&tab.session.kind, settings.default_shell));
        let term_type = if term_options.term_type.trim().is_empty() {
            settings.term_type.clone()
        } else {
            term_options.term_type.trim().to_owned()
        };
        let backspace_ctrl_h = match term_options.backspace {
            crate::session::BackspaceKey::Default => settings.backspace_sends_ctrl_h,
            crate::session::BackspaceKey::Del => false,
            crate::session::BackspaceKey::CtrlH => true,
        };
        let ssh_options = |p: &crate::session::SshParams, open_shell: bool| {
            let mut o = ssh::SshOptions::new(p, settings, open_shell);
            o.term_type = term_type.clone();
            o.backspace_ctrl_h = backspace_ctrl_h;
            o
        };
        let result: anyhow::Result<tokio::sync::mpsc::UnboundedSender<BackendCmd>> = match &tab.session.kind {
            SessionKind::Ssh(p) => Ok(ssh::spawn(
                ssh_options(p, true),
                tab.terminal.size_handle(),
                feeder.clone(),
                status.clone(),
            )),
            SessionKind::Sftp(p) => Ok(ssh::spawn(
                ssh_options(p, false),
                tab.terminal.size_handle(),
                feeder.clone(),
                status.clone(),
            )),
            SessionKind::Telnet(p) => Ok(telnet::spawn(
                p.host.trim().to_owned(),
                p.port,
                term_type.clone(),
                settings.ssh_connect_timeout_secs,
                size,
                feeder.clone(),
                status.clone(),
            )),
            SessionKind::Serial(p) => serial::spawn(p.clone(), feeder.clone(), status.clone()),
            SessionKind::Shell(p) => local::resolve(p, settings)
                .map_err(|e| anyhow::anyhow!(e))
                .and_then(|cmd| local::spawn(cmd, size, feeder.clone(), status.clone())),
            SessionKind::Wsl(p) => {
                local::wsl_command(p).and_then(|cmd| local::spawn(cmd, size, feeder.clone(), status.clone()))
            }
            SessionKind::Ftp(p) => Ok(backend::ftp::spawn(
                backend::ftp::FtpOptions::new(p, settings),
                feeder.clone(),
                status.clone(),
            )),
            SessionKind::S3(p) => Ok(backend::s3::spawn(
                backend::s3::S3Options::new(p, settings),
                feeder.clone(),
                status.clone(),
            )),
            SessionKind::File(p) => Ok(backend::localfs::spawn(p.clone(), feeder.clone(), status.clone())),
            SessionKind::Rdp(_) | SessionKind::Vnc(_) => Err(anyhow::anyhow!("not a terminal session")),
        };
        match result {
            Ok(tx) => tab.terminal.set_backend(Some(tx)),
            Err(e) => {
                tab.terminal.set_backend(None);
                backend::finish(&feeder, &status, &format!("{e:#}"));
            }
        }
        if settings.log_sessions && !tab.terminal.is_logging() {
            let safe: String = tab
                .session
                .display_name()
                .chars()
                .map(|c| if c.is_alphanumeric() || "-_.@".contains(c) { c } else { '_' })
                .collect();
            let name = format!("{}_{}.log", safe, chrono::Local::now().format("%Y%m%d_%H%M%S"));
            let _ = tab.terminal.start_logging(&PathBuf::from(&settings.log_dir).join(name));
        }
    }

    fn open_session(&mut self, ctx: &egui::Context, session: Session, saved_id: Option<Uuid>) {
        if let Err(e) = session.validate() {
            self.toast_error(e);
            return;
        }
        match &session.kind {
            SessionKind::Rdp(p) => match launch::launch_rdp(p) {
                Ok(()) => self.toast(format!("Remote Desktop started for {}", p.host)),
                Err(e) => self.toast_error(format!("{e:#}")),
            },
            SessionKind::Vnc(p) => match launch::launch_vnc(p, &self.settings.vnc_viewer) {
                Ok(()) => self.toast(format!("VNC viewer started for {}:{}", p.host, p.port)),
                Err(e) => self.toast_error(format!("{e:#}")),
            },
            _ => {
                // File-browser sessions: the browser fills the tab, a small log terminal below.
                let sftp_only = session.presentation() == crate::session::Presentation::FileBrowser;
                let mut terminal = Terminal::new(ctx, &self.settings);
                if let Some((cols, rows)) = self.last_term_size && !sftp_only {
                    terminal.resize(cols, rows, 8.0, 16.0);
                }
                let mut tab = TermTab {
                    session,
                    saved_id,
                    terminal,
                    view: ViewState::default(),
                    status: backend::new_status(),
                    sftp: SftpBrowser::default(),
                    sftp_only,
                    sftp_shown_generation: 0,
                    multiexec_excluded: false,
                };
                Self::start_backend(&mut tab, &self.settings);
                let id = self.next_tab_id;
                self.next_tab_id += 1;
                self.tabs.push(Tab {
                    id,
                    custom_title: None,
                    kind: TabKind::Term(Box::new(tab)),
                });
                self.active = self.tabs.len() - 1;
            }
        }
        if let Some(id) = saved_id {
            self.settings.touch_recent(&id.to_string());
            self.mark_settings_dirty();
        }
    }

    fn close_tab(&mut self, id: u64) {
        if id == HOME_TAB_ID {
            return;
        }
        if let Some(idx) = self.tab_index(id) {
            if let Some(t) = self.tabs[idx].term() {
                t.terminal.send(BackendCmd::Close);
                t.terminal.set_backend(None);
            }
            self.tabs.remove(idx);
            if self.active >= idx && self.active > 0 {
                self.active -= 1;
            }
            self.active = self.active.min(self.tabs.len() - 1);
            self.refocus_active();
        }
    }

    fn import_mobaxterm(&mut self, path: Option<PathBuf>) {
        let path = match path.or_else(|| self.moba_ini.clone()) {
            Some(p) => p,
            None => match rfd::FileDialog::new()
                .set_title("Select MobaXterm.ini")
                .add_filter("MobaXterm configuration", &["ini"])
                .pick_file()
            {
                Some(p) => p,
                None => return,
            },
        };
        match mobaimport::import_file(&path) {
            Ok(result) => {
                let mut added = 0;
                for mut s in result.sessions {
                    let exists = self.store.sessions.iter().any(|e| {
                        e.folder == s.folder && e.name == s.name && e.kind == s.kind
                    });
                    if exists {
                        continue;
                    }
                    s.name = self.store.unique_name(&s.folder, &s.name);
                    self.store.sessions.push(s);
                    added += 1;
                }
                self.store.normalize();
                self.save_store();
                let mut text = format!("Imported {added} session(s) from\n{}", path.display());
                if !result.skipped.is_empty() {
                    text.push_str(&format!(
                        "\n\nSkipped {} unsupported bookmark(s): {}",
                        result.skipped.len(),
                        result.skipped.join(", ")
                    ));
                }
                // Only adopt MobaXterm's colors/font size while ours are still the defaults,
                // so a later re-import never overwrites the user's own choices.
                let defaults = Settings::default();
                if let Some(p) = result.palette && self.settings.palette == defaults.palette {
                    self.settings.palette = p;
                    text.push_str("\n\nTerminal colors were imported too.");
                }
                if let Some(size) = result.font_size && self.settings.font_size == defaults.font_size {
                    self.settings.font_size = size.clamp(6.0, 48.0);
                }
                self.settings.mobaxterm_imported = true;
                self.moba_ini = None;
                self.save_settings();
                for t in self.tabs.iter().filter_map(Tab::term) {
                    t.terminal.apply_settings(&self.settings);
                }
                self.modal = Some(Modal::Message {
                    title: "MobaXterm import".into(),
                    text,
                });
            }
            Err(e) => self.toast_error(format!("Import failed: {e:#}")),
        }
    }

    // ---------------------------------------------------------------- actions

    fn process_actions(&mut self, ctx: &egui::Context) {
        let actions = std::mem::take(&mut self.pending);
        for action in actions {
            match action {
                Action::OpenSession { session, saved_id } => self.open_session(ctx, *session, saved_id),
                Action::OpenSaved(id) => {
                    if let Some(s) = self.store.get(id).cloned() {
                        self.open_session(ctx, s, Some(id));
                    }
                }
                Action::EditSession(id) => {
                    if let Some(s) = self.store.get(id).cloned() {
                        self.session_dialog = Some(SessionDialog::new(s, false, self.wsl_distros.lock().clone()));
                    }
                }
                Action::DuplicateSession(id) => {
                    if let Some(mut s) = self.store.get(id).cloned() {
                        s.id = Uuid::new_v4();
                        s.name = self.store.unique_name(&s.folder, &s.name);
                        self.store.upsert(s);
                        self.save_store();
                    }
                }
                Action::NewSession { folder } => {
                    let mut s = Session::new(SessionKind::default());
                    s.folder = folder;
                    self.session_dialog = Some(SessionDialog::new(s, true, self.wsl_distros.lock().clone()));
                }
                Action::NewLocalTerminal(params) => {
                    let s = self.local_shell_session(params);
                    self.open_session(ctx, s, None);
                }
                Action::CloseTab(id) => self.close_tab(id),
                Action::CloseOtherTabs(id) => {
                    let ids: Vec<u64> = self
                        .tabs
                        .iter()
                        .map(|t| t.id)
                        .filter(|t| *t != id && *t != HOME_TAB_ID)
                        .collect();
                    for t in ids {
                        self.close_tab(t);
                    }
                }
                Action::RestartTab(id) => {
                    if let Some(idx) = self.tab_index(id) {
                        let settings = self.settings.clone();
                        let saved = self.tabs[idx]
                            .term()
                            .and_then(|t| t.saved_id)
                            .and_then(|sid| self.store.get(sid).cloned());
                        if let Some(t) = self.tabs[idx].term_mut() {
                            t.terminal.send(BackendCmd::Close);
                            // Pick up edits saved since the tab was opened (keep a zoomed font size).
                            if let Some(mut s) = saved {
                                if t.session.font_size.is_some() {
                                    s.font_size = t.session.font_size;
                                }
                                t.session = s;
                            }
                            t.terminal
                                .feeder()
                                .print("\r\n\x1b[2m────────── Restarting session ──────────\x1b[0m\r\n");
                            // The SFTP browser keeps its folder and pending edits; it
                            // reconnects when the new session's SFTP generation appears.
                            Self::start_backend(t, &settings);
                            t.view.focus_requested = true;
                        }
                        self.active = idx;
                    }
                }
                Action::DuplicateTab(id) => {
                    if let Some(t) = self.tab_index(id).and_then(|i| self.tabs[i].term()) {
                        let (s, saved) = (t.session.clone(), t.saved_id);
                        self.open_session(ctx, s, saved);
                    }
                }
                Action::SaveOutput(id) => {
                    if let Some(t) = self.tab_index(id).and_then(|i| self.tabs[i].term()) {
                        let name = format!(
                            "{}_{}.txt",
                            t.session.display_name().replace(|c: char| !c.is_alphanumeric() && c != '-', "_"),
                            chrono::Local::now().format("%Y%m%d_%H%M%S")
                        );
                        let text = t.terminal.buffer_text();
                        if let Some(path) = rfd::FileDialog::new()
                            .set_title("Save terminal output")
                            .set_file_name(name)
                            .add_filter("Text", &["txt", "log"])
                            .save_file()
                        {
                            match std::fs::write(&path, text) {
                                Ok(()) => self.toast(format!("Saved {}", path.display())),
                                Err(e) => self.toast_error(format!("Save failed: {e}")),
                            }
                        }
                    }
                }
                Action::ToggleLogging(id) => {
                    let mut msg = None;
                    if let Some(t) = self.tab_index(id).and_then(|i| self.tabs[i].term()) {
                        if t.terminal.is_logging() {
                            t.terminal.stop_logging();
                            msg = Some(Ok("Logging stopped".to_owned()));
                        } else if let Some(path) = rfd::FileDialog::new()
                            .set_title("Log terminal output to")
                            .set_file_name(format!("{}.log", t.session.display_name().replace(['/', '\\', ':'], "_")))
                            .save_file()
                        {
                            msg = Some(match t.terminal.start_logging(&path) {
                                Ok(()) => Ok(format!("Logging to {}", path.display())),
                                Err(e) => Err(format!("Cannot log to {}: {e}", path.display())),
                            });
                        }
                    }
                    match msg {
                        Some(Ok(m)) => self.toast(m),
                        Some(Err(m)) => self.toast_error(m),
                        None => {}
                    }
                }
                Action::Activate(id) => {
                    if let Some(idx) = self.tab_index(id) {
                        self.active = idx;
                        if let Some(t) = self.tabs[idx].term_mut() {
                            t.view.focus_requested = true;
                            t.terminal.activity.store(false, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                }
                Action::ImportMoba(path) => self.import_mobaxterm(path),
                Action::Paste { tab, text } => {
                    if let Some(t) = self.tab_index(tab).and_then(|i| self.tabs[i].term()) {
                        t.terminal.send_input(t.terminal.paste_bytes(&text));
                        // Excluded terminals neither send nor receive MultiExec input.
                        if self.multiexec && !t.multiexec_excluded {
                            // Encode per target: bracketed paste depends on each terminal's mode.
                            for o in self.tabs.iter().filter(|o| o.id != tab).filter_map(Tab::term) {
                                let running = matches!(o.status.lock().state, ConnState::Connected);
                                if running && !o.sftp_only && !o.multiexec_excluded {
                                    o.terminal.send_input(o.terminal.paste_bytes(&text));
                                }
                            }
                        }
                    }
                }
                Action::Broadcast { from, bytes } => {
                    for t in self.tabs.iter().filter(|t| t.id != from).filter_map(Tab::term) {
                        let running = matches!(t.status.lock().state, ConnState::Connected);
                        if running && !t.sftp_only && !t.multiexec_excluded {
                            t.terminal.send_input(bytes.clone());
                        }
                    }
                }
                Action::MoveSessions { ids, folder } => {
                    if self.store.move_sessions(&ids, &folder) > 0 {
                        self.save_store();
                    }
                }
                Action::ToggleHighlight => {
                    self.settings.highlight_output = !self.settings.highlight_output;
                    for t in self.tabs.iter().filter_map(Tab::term) {
                        t.terminal.apply_colors(&self.settings);
                    }
                    self.mark_settings_dirty();
                    ctx.request_repaint();
                    let state = if self.settings.highlight_output { "on" } else { "off" };
                    self.toast(format!("Output highlighting {state}"));
                }
                Action::QuickConnect(text) => {
                    let text = text.trim().to_owned();
                    if text.is_empty() {
                        continue;
                    }
                    let saved = self
                        .store
                        .sessions
                        .iter()
                        .find(|s| s.name.eq_ignore_ascii_case(&text))
                        .map(|s| s.id);
                    if let Some(id) = saved {
                        self.pending.push(Action::OpenSaved(id));
                    } else if let Some(s) = parse_quick_connect(&text) {
                        self.open_session(ctx, s, None);
                    } else {
                        self.toast_error(format!("Cannot connect to \"{text}\": use user@host[:port] or a session name"));
                    }
                }
            }
        }
        // Actions may queue more actions (e.g. paste + broadcast).
        if !self.pending.is_empty() {
            ctx.request_repaint();
        }
    }

    // ----------------------------------------------------------- per frame

    fn poll_tabs(&mut self, ctx: &egui::Context) {
        let active = self.active;
        let mut show_sftp_panel = false;
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            if let TabKind::Term(t) = &mut tab.kind {
                let (sftp, home, generation) = {
                    let s = t.status.lock();
                    (s.fs.clone(), s.fs_home.clone(), s.fs_generation)
                };
                // Like MobaXterm: when the SSH browser of the active session comes up,
                // switch the side panel to it (once per connection).
                if sftp.is_some() && !t.sftp_only && t.sftp_shown_generation != generation {
                    t.sftp_shown_generation = generation;
                    if idx == active {
                        show_sftp_panel = true;
                    }
                }
                t.sftp.sync_session(sftp, &home, generation, ctx);
                if !t.sftp_only {
                    // "Follow terminal folder": shells announce their folder in the title.
                    let folder = t.terminal.take_title().as_deref().and_then(crate::filebrowser::cwd_from_title);
                    t.sftp.set_terminal_folder_hint(folder);
                }
                // Expire synchronized updates even for tabs that are not on screen.
                if let Some(wait) = t.terminal.poll_sync() {
                    ctx.request_repaint_after(wait);
                }
                // OSC 52 clipboard writes from remote programs.
                if let Some(text) = t.terminal.take_clipboard_write() {
                    self.clipboard.set(&text);
                }
            }
        }
        if let Some(t) = self.tabs.get(self.active).and_then(Tab::term) {
            t.terminal.activity.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        if show_sftp_panel && self.settings.ssh_auto_sftp && self.settings.show_sidebar {
            self.sidebar = SidebarTab::Sftp;
        }
        self.take_backend_question();
    }

    /// Show the next question a session backend is waiting on (one popup at a time)
    /// and bring its tab to the front.
    fn take_backend_question(&mut self) {
        if self.modal.is_some() {
            return;
        }
        let asked = self.tabs.iter().find_map(|tab| {
            let pending = tab.term()?.status.lock().question.take()?;
            Some((tab.id, pending))
        });
        let asked = asked.or_else(|| self.tabs.iter().find_map(|tab| {
            let t = tab.term()?;
            let pending = t.terminal.take_clipboard_question(|| t.session.display_name())?;
            Some((tab.id, pending))
        }));
        let Some((tab_id, pending)) = asked else { return };
        if pending.abandoned() {
            return;
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.modal = Some(Modal::Question { key: format!("question-{n}"), pending });
        self.pending.push(Action::Activate(tab_id));
    }

    fn zoom_font(&mut self, steps: i32) {
        self.settings.font_size = (self.settings.font_size + steps as f32).clamp(6.0, 48.0);
        self.mark_settings_dirty();
    }

    /// Give keyboard focus back to the active terminal (after dialogs, modals, closing tabs).
    fn refocus_active(&mut self) {
        let active = self.active;
        if let Some(t) = self.tabs.get_mut(active).and_then(Tab::term_mut) {
            t.view.focus_requested = true;
        }
    }

    /// Take keyboard focus away from terminals (so keys typed into a dialog or a
    /// modal never reach a shell behind it).
    fn surrender_terminal_focus(&self, ctx: &egui::Context) {
        let ids: Vec<Id> = self.tabs.iter().map(|t| Id::unique(("term", t.id))).collect();
        ctx.memory_mut(|m| {
            if let Some(focused) = m.focused().filter(|f| ids.contains(f)) {
                m.surrender_focus(focused);
            }
        });
    }

    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            let running = self.running_sessions();
            if self.settings.confirm_exit && running > 0 {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                // The request may come from the taskbar while minimized.
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                self.modal = Some(Modal::ConfirmExit { running });
            } else {
                self.allow_close = true;
                self.save_on_exit();
            }
        }
    }

    /// Save settings with the list of saved sessions that are open.
    fn remember_open_sessions(&mut self) {
        self.settings.last_open_sessions = self
            .tabs
            .iter()
            .filter_map(Tab::term)
            .filter_map(|t| t.saved_id.map(|id| id.to_string()))
            .collect();
        self.save_settings();
    }

    fn save_on_exit(&mut self) {
        self.remember_open_sessions();
        for t in self.tabs.iter().filter_map(Tab::term) {
            t.terminal.send(BackendCmd::Close);
        }
    }

    // ---------------------------------------------------------------- UI parts

    // ----------------------------------------------------------------- dialogs

}

impl eframe::App for RustXtermApp {
    /// Runs every frame, also while the window is minimized or hidden (when `ui` is not called).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(all(unix, not(target_os = "macos")))]
        crate::filebrowser::drag::poll(ctx);
        self.handle_close_request(ctx);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.preprocess_input(ctx, raw_input);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        crate::motion::set_reduced_motion(self.settings.reduce_motion);
        crate::ui_kit::hold_scroll_under_popups(&ctx);
        self.handle_shortcuts(&ctx);
        self.poll_tabs(&ctx);
        self.poll_update_check(&ctx);
        self.poll_update_job();
        self.update_cpu_history();
        self.update_window_title(&ctx);
        self.top_bar(ui);
        self.sidebar(ui);
        self.central(ui);
        self.dialogs(&ctx);
        self.toasts_ui(&ctx);
        self.process_actions(&ctx);
        if let Some(t) = self.settings_dirty {
            if t.elapsed() > Duration::from_secs(2) {
                self.save_settings();
            } else {
                ctx.request_repaint_after(Duration::from_secs(2));
            }
        }
        // Keep the monitoring bar fresh while an SSH session is active.
        if self.active_term().is_some_and(|t| t.status.lock().monitor.is_some()) {
            ctx.request_repaint_after(Duration::from_secs(2));
        }
        // Last: every popup drawn this frame slides in.
        crate::motion::animate_popups(&ctx);
    }

    fn on_exit(&mut self) {
        #[cfg(all(unix, not(target_os = "macos")))]
        crate::filebrowser::drag::shutdown();
        if !self.allow_close {
            self.save_on_exit();
        }
        // A downloaded setup that needs no elevation installs once RustXterm is closed.
        if let Some(job) = self.update_job.take()
            && job.method.installs_on_exit()
            && *job.stage.lock() == crate::update::Stage::Ready
        {
            let _ = job.finish(false);
        }
    }
}
