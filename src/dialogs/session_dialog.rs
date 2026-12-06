//! The Session settings editor: pick a session type and edit its parameters.
//! Values entered for one type are kept while switching to another and back.

use std::collections::HashMap;

use egui::{vec2, Align2, Color32, CornerRadius, FontId, Key, Response, RichText, Sense, Stroke, StrokeKind, Ui};

use super::modal::{self, DialogFrame};
use super::widgets;
use crate::backend::serial::available_ports;
use crate::config::Settings;
use crate::icons;
use crate::session::{
    normalize_folder, BackspaceKey, FlowControl, FunctionKeys, HomeEndKeys, Parity, PortForward, Session,
    SessionKind, SessionType, ShellKind, TERM_TYPES,
};
use crate::{motion, theme, ui_kit};

/// Size of the "Session settings" dialog (clamped to the window).
const DIALOG_SIZE: egui::Vec2 = vec2(740.0, 560.0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Advanced,
    Terminal,
    Network,
    Bookmark,
}

pub enum SessionDialogOutcome {
    /// Save the session; `launch` = also open it right away.
    Save { session: Session, launch: bool },
    /// Open without saving (quick session).
    LaunchOnly(Session),
    Cancel,
}

pub struct SessionDialog {
    pub session: Session,
    pub is_new: bool,
    tab: Tab,
    error: Option<String>,
    specify_user: bool,
    use_key: bool,
    serial_ports: Vec<String>,
    wsl_distros: Vec<String>,
    font_override: bool,
    /// Settings of the session types switched away from, restored when switching
    /// back. SSH and SFTP share one entry (under `Ssh`) since they share parameters.
    stash: HashMap<SessionType, SessionKind>,
}

const BAUD_RATES: [u32; 12] = [
    300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115_200, 230_400, 460_800, 921_600,
];

/// "Specify username" and "Use private key" checkbox states matching `kind`.
fn checkbox_states(kind: &SessionKind) -> (bool, bool) {
    match kind {
        SessionKind::Ssh(p) | SessionKind::Sftp(p) => (!p.username.is_empty(), !p.private_key.is_empty()),
        SessionKind::Rdp(p) => (!p.username.is_empty(), false),
        SessionKind::Ftp(p) => (!p.username.is_empty(), false),
        _ => (false, false),
    }
}

fn is_ssh_family(ty: SessionType) -> bool {
    matches!(ty, SessionType::Ssh | SessionType::Sftp)
}

fn stash_key(ty: SessionType) -> SessionType {
    if is_ssh_family(ty) { SessionType::Ssh } else { ty }
}

/// Fill in host and user from the previous session type when `kind` has no host yet.
fn fill_host_and_user(kind: &mut SessionKind, host: String, user: String) {
    let (kind_host, kind_user) = match kind {
        SessionKind::Ssh(p) | SessionKind::Sftp(p) => (&mut p.host, Some(&mut p.username)),
        SessionKind::Rdp(p) => (&mut p.host, Some(&mut p.username)),
        SessionKind::Telnet(p) => (&mut p.host, None),
        SessionKind::Vnc(p) => (&mut p.host, None),
        SessionKind::Ftp(p) => (&mut p.host, Some(&mut p.username)),
        SessionKind::Serial(_)
        | SessionKind::Shell(_)
        | SessionKind::S3(_)
        | SessionKind::File(_)
        | SessionKind::Wsl(_) => return,
    };
    if !kind_host.trim().is_empty() {
        return;
    }
    *kind_host = host;
    if let Some(kind_user) = kind_user
        && kind_user.is_empty()
    {
        *kind_user = user;
    }
}

/// The session type's line icon, in the type's tint.
fn paint_type_icon(painter: &egui::Painter, ty: SessionType, rect: egui::Rect) {
    icons::paint_tinted(painter, icons::for_session(ty), rect, icons::session_tint(ty));
}

/// Label under a session type button (kept short).
fn short_label(ty: SessionType) -> &'static str {
    match ty {
        SessionType::S3 => "S3",
        other => other.label(),
    }
}

/// A single-line text field; Enter in it submits the dialog.
fn field(ui: &mut Ui, text: &mut String, width: f32, hint: &str, focus: bool, submit: &mut bool) -> Response {
    let r = ui_kit::input(ui, egui::TextEdit::singleline(text).desired_width(width).hint_text(hint));
    if focus {
        r.request_focus();
    }
    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        *submit = true;
    }
    r
}

fn port_field(ui: &mut Ui, port: &mut u16) {
    ui.label("Port");
    ui.add(ui_kit::NumberInput::new(port).range(1..=65535).width(72.0));
}

const TERM_TYPE_HELP: &str = "The terminal type (TERM) the server is told. Use \"xterm\" or \"vt100\" when the \
    remote system has no terminfo entry for xterm-256color (older Unix, network equipment), \"linux\" for a \
    Linux console, \"vt220\" for Cisco/HP devices.";
const BACKSPACE_HELP: &str = "Most Linux and BSD systems expect DEL (^?). Choose Backspace (^H) for older Unix \
    systems, routers and switches where Backspace prints ^? or doesn't erase.";
const HOME_END_HELP: &str = "xterm suits modern Linux. Use VT220 for Cisco/HP equipment, older Unix and servers \
    set up for PuTTY; rxvt for hosts configured for rxvt.";
const FUNCTION_KEYS_HELP: &str = "xterm for modern systems. VT220 for Cisco/HP equipment and older Unix, Linux \
    console for TERM=linux, VT100+ for VT100 applications, SCO for SCO Unix.";

fn home_end_label(keys: HomeEndKeys) -> &'static str {
    match keys {
        HomeEndKeys::Xterm => "xterm (ESC[H / ESC[F)",
        HomeEndKeys::Vt220 => "VT220 (ESC[1~ / ESC[4~)",
        HomeEndKeys::Rxvt => "rxvt (ESC[7~ / ESC[8~)",
    }
}

fn function_keys_label(keys: FunctionKeys) -> &'static str {
    match keys {
        FunctionKeys::Xterm => "xterm (ESC OP.., ESC[15~..)",
        FunctionKeys::Vt220 => "VT220 (ESC[11~..)",
        FunctionKeys::Linux => "Linux console (ESC[[A..)",
        FunctionKeys::Vt100 => "VT100+ (ESC OP..)",
        FunctionKeys::Sco => "SCO (ESC[M..)",
    }
}

impl SessionDialog {
    pub fn new(session: Session, is_new: bool, wsl_distros: Vec<String>) -> Self {
        let (specify_user, use_key) = checkbox_states(&session.kind);
        SessionDialog {
            font_override: session.font_size.is_some(),
            session,
            is_new,
            tab: Tab::Advanced,
            error: None,
            specify_user,
            use_key,
            serial_ports: available_ports(),
            wsl_distros,
            stash: HashMap::new(),
        }
    }

    /// Switch the session type, keeping the settings of every type used so far.
    fn switch_type(&mut self, ty: SessionType) {
        let current = self.session.session_type();
        if ty == current {
            return;
        }
        // What the unchecked options disable is dropped on save anyway: don't carry it
        // to another type or bring it back (re-checked) when switching back.
        match &mut self.session.kind {
            SessionKind::Ssh(p) | SessionKind::Sftp(p) => {
                if !self.specify_user {
                    p.username.clear();
                }
                if !self.use_key {
                    p.private_key.clear();
                }
            }
            SessionKind::Rdp(p) if !self.specify_user => p.username.clear(),
            SessionKind::Ftp(p) if !self.specify_user => p.username.clear(),
            _ => {}
        }
        self.error = None;
        if is_ssh_family(current) && is_ssh_family(ty) {
            // Same parameters (and checkboxes), only the protocol changes.
            self.session.set_type(ty);
            return;
        }
        let (host, user) = self.session.host_and_user();
        self.stash.insert(stash_key(current), self.session.kind.clone());
        match self.stash.remove(&stash_key(ty)) {
            Some(mut kind) => {
                kind = match (kind, ty) {
                    (SessionKind::Ssh(p) | SessionKind::Sftp(p), SessionType::Sftp) => SessionKind::Sftp(p),
                    (SessionKind::Ssh(p) | SessionKind::Sftp(p), SessionType::Ssh) => SessionKind::Ssh(p),
                    (kind, _) => kind,
                };
                fill_host_and_user(&mut kind, host, user);
                self.session.kind = kind;
            }
            None => self.session.set_type(ty),
        }
        (self.specify_user, self.use_key) = checkbox_states(&self.session.kind);
    }

    /// One cell of the session type picker: a line icon over its label.
    fn type_button(ui: &mut Ui, ty: SessionType, selected: bool, width: f32) -> Response {
        let id = ui.scope_id().with(("session-type", ty.label()));
        let fade = widgets::PointerFade::of(ui, id);
        let ctx = ui.ctx().clone();
        let selected_t = motion::toggle(&ctx, id.with("selected"), selected, motion::FAST);
        let fill = motion::mix(fade.color(Color32::TRANSPARENT, theme::BG_HOVER(), theme::BG_ACTIVE()), theme::BG_ACTIVE(), selected_t);
        let border = motion::mix(Color32::TRANSPARENT, theme::ACCENT(), selected_t);
        let label = motion::mix(fade.color(theme::TEXT_DIM(), theme::TEXT(), theme::TEXT()), theme::TEXT(), selected_t);
        let (rect, _) = ui.allocate_exact_size(vec2(width, 46.0), Sense::hover());
        let resp = ui.interact(rect, id, Sense::click());
        let painter = ui.painter();
        let radius = CornerRadius::same(theme::RADIUS_CONTROL);
        painter.rect_filled(rect, radius, fill);
        painter.rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);
        let icon_rect = egui::Rect::from_center_size(rect.center_top() + vec2(0.0, 16.0), egui::Vec2::splat(theme::ICON_TOOLBAR));
        paint_type_icon(painter, ty, icon_rect);
        painter.text(
            rect.center_bottom() - vec2(0.0, 10.0),
            Align2::CENTER_CENTER,
            short_label(ty),
            FontId::proportional(theme::FONT_SMALL),
            label,
        );        if ty == SessionType::S3 {
            resp.on_hover_text("Amazon S3, Backblaze B2, Cloudflare R2 and other S3-compatible storage")
        } else {
            resp
        }
    }

    /// The "Basic ... settings" fields. Returns whether Enter was pressed in a text field.
    fn basic(&mut self, ui: &mut Ui, first: bool) -> bool {
        let mut submit = false;
        let specify_user = &mut self.specify_user;
        match &mut self.session.kind {
            SessionKind::Ssh(p) | SessionKind::Sftp(p) => {
                ui.horizontal(|ui| {
                    ui.label("Remote host *");
                    field(ui, &mut p.host, 200.0, "", first, &mut submit);
                    ui.add_space(10.0);
                    ui_kit::checkbox(ui, specify_user, "Specify username");
                    ui.add_enabled_ui(*specify_user, |ui| {
                        field(ui, &mut p.username, 130.0, "", false, &mut submit);
                    });
                    ui.add_space(10.0);
                    port_field(ui, &mut p.port);
                });
            }
            SessionKind::Telnet(p) => {
                ui.horizontal(|ui| {
                    ui.label("Remote host *");
                    field(ui, &mut p.host, 260.0, "", first, &mut submit);
                    ui.add_space(10.0);
                    port_field(ui, &mut p.port);
                });
            }
            SessionKind::Rdp(p) => {
                ui.horizontal(|ui| {
                    ui.label("Remote host *");
                    field(ui, &mut p.host, 200.0, "", first, &mut submit);
                    ui.add_space(10.0);
                    ui_kit::checkbox(ui, specify_user, "Specify username");
                    ui.add_enabled_ui(*specify_user, |ui| {
                        field(ui, &mut p.username, 130.0, "", false, &mut submit);
                    });
                    ui.add_space(10.0);
                    port_field(ui, &mut p.port);
                });
            }
            SessionKind::Vnc(p) => {
                ui.horizontal(|ui| {
                    ui.label("Remote hostname or IP address *");
                    field(ui, &mut p.host, 240.0, "", first, &mut submit);
                    ui.add_space(10.0);
                    port_field(ui, &mut p.port);
                });
            }
            SessionKind::Ftp(p) => {
                ui.horizontal(|ui| {
                    ui.label("Remote host *");
                    field(ui, &mut p.host, 200.0, "", first, &mut submit);
                    ui.add_space(10.0);
                    ui_kit::checkbox(ui, specify_user, "Specify username");
                    ui.add_enabled_ui(*specify_user, |ui| {
                        field(ui, &mut p.username, 130.0, "", false, &mut submit);
                    });
                    ui.add_space(10.0);
                    port_field(ui, &mut p.port);
                });
                ui.label(RichText::new("Anonymous login is used when no username is specified.").small().color(theme::TEXT_MUTED()));
            }
            SessionKind::Serial(p) => {
                ui.horizontal(|ui| {
                    ui.label("Serial port *");
                    ui_kit::ComboBox::from_id_salt("serial-port")
                        .selected_text(p.port.clone())
                        .width(110.0)
                        .show_ui(ui, |ui| {
                            for port in &self.serial_ports {
                                ui_kit::combo_value(ui, &mut p.port, port.clone(), port);
                            }
                            if self.serial_ports.is_empty() {
                                ui.label("No serial ports detected");
                            }
                        });
                    field(ui, &mut p.port, 120.0, crate::session::example_serial_port(), first, &mut submit);
                    if ui.button("Rescan").on_hover_text("Look for serial ports again").clicked() {
                        self.serial_ports = available_ports();
                    }
                    ui.add_space(10.0);
                    ui.label("Speed (bps) *");
                    ui_kit::ComboBox::from_id_salt("serial-baud")
                        .selected_text(p.baud.to_string())
                        .show_ui(ui, |ui| {
                            for b in BAUD_RATES {
                                ui_kit::combo_value(ui, &mut p.baud, b, b.to_string());
                            }
                        });
                });
            }
            SessionKind::Shell(p) => {
                ui.horizontal(|ui| {
                    ui.label("Terminal shell");
                    ui_kit::ComboBox::from_id_salt("shell-kind")
                        .selected_text(p.shell.label())
                        .width(230.0)
                        .show_ui(ui, |ui| {
                            for &k in ShellKind::available() {
                                ui_kit::combo_value(ui, &mut p.shell, k, k.label());
                            }
                        });
                    if p.shell == ShellKind::Wsl {
                        ui.add_space(10.0);
                        ui.label("Distribution");
                        let text = if p.argument.is_empty() { "(default)".to_owned() } else { p.argument.clone() };
                        ui_kit::ComboBox::from_id_salt("wsl-distro").selected_text(text).show_ui(ui, |ui| {
                            ui_kit::combo_value(ui, &mut p.argument, String::new(), "(default)");
                            for d in &self.wsl_distros {
                                ui_kit::combo_value(ui, &mut p.argument, d.clone(), d);
                            }
                        });
                    }
                });
                if p.shell == ShellKind::Custom {
                    ui.horizontal(|ui| {
                        ui.label("Command *");
                        let example = if cfg!(windows) { r#"e.g. "C:\tools\bash.exe" --login"# } else { "e.g. /usr/bin/fish --login" };
                        field(ui, &mut p.argument, 420.0, example, false, &mut submit);
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("Startup directory");
                    field(ui, &mut p.start_dir, 380.0, "home folder", false, &mut submit);
                    if ui.button("Browse…").clicked()
                        && let Some(dir) = rfd::FileDialog::new().pick_folder()
                    {
                        p.start_dir = dir.to_string_lossy().into_owned();
                    }
                });
            }
            SessionKind::S3(p) => {
                ui.horizontal(|ui| {
                    ui.label("Provider");
                    ui_kit::ComboBox::from_id_salt("s3-provider")
                        .selected_text(p.provider.label())
                        .show_ui(ui, |ui| {
                            for prov in crate::session::S3Provider::ALL {
                                ui_kit::combo_value(ui, &mut p.provider, prov, prov.label());
                            }
                        });
                    match p.provider {
                        crate::session::S3Provider::CloudflareR2 => {
                            ui.label("Account ID *");
                            field(ui, &mut p.account_id, 240.0, "", false, &mut submit);
                        }
                        crate::session::S3Provider::Custom => {}
                        _ => {
                            ui.label("Region");
                            field(ui, &mut p.region, 140.0, "", false, &mut submit);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Access key ID *");
                    field(ui, &mut p.access_key_id, 240.0, "", first, &mut submit);
                    ui.add_space(10.0);
                    ui.label("Bucket");
                    field(ui, &mut p.bucket, 160.0, "(all buckets)", false, &mut submit);
                });
                let derived = p.effective_endpoint();
                ui.horizontal(|ui| {
                    ui.label("Endpoint");
                    field(ui, &mut p.endpoint, 420.0, &derived, false, &mut submit);
                });
            }
            SessionKind::File(p) => {
                ui.horizontal(|ui| {
                    ui.label("Folder");
                    field(ui, &mut p.path, 460.0, "home folder", first, &mut submit);
                    if ui.button("Browse…").clicked()
                        && let Some(dir) = rfd::FileDialog::new().pick_folder()
                    {
                        p.path = dir.to_string_lossy().into_owned();
                    }
                });
            }
            SessionKind::Wsl(p) => {
                ui.horizontal(|ui| {
                    ui.label("Distribution");
                    let text = if p.distro.is_empty() { "(default)".to_owned() } else { p.distro.clone() };
                    ui_kit::ComboBox::from_id_salt("wsl-distro2")
                        .selected_text(text)
                        .width(180.0)
                        .show_ui(ui, |ui| {
                            ui_kit::combo_value(ui, &mut p.distro, String::new(), "(default)");
                            for d in &self.wsl_distros {
                                ui_kit::combo_value(ui, &mut p.distro, d.clone(), d);
                            }
                        });
                    ui.add_space(10.0);
                    ui.label("Startup directory");
                    field(ui, &mut p.start_dir, 220.0, "~", false, &mut submit);
                });
            }
        }
        submit
    }

    fn advanced(&mut self, ui: &mut Ui) {
        let use_key = &mut self.use_key;
        let is_ssh = matches!(self.session.kind, SessionKind::Ssh(_));
        match &mut self.session.kind {
            SessionKind::Ssh(p) | SessionKind::Sftp(p) => {
                if is_ssh {
                    ui.horizontal(|ui| {
                        ui_kit::checkbox(ui, &mut p.x11_forwarding, "X11-Forwarding");
                        ui.add_space(12.0);
                        ui_kit::checkbox(ui, &mut p.compression, "Compression");
                        ui.add_space(12.0);
                        ui_kit::checkbox(ui, &mut p.sftp_browser, "Display SFTP browser");
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Execute command");
                        ui_kit::input(
                            ui,
                            egui::TextEdit::singleline(&mut p.remote_command)
                                .desired_width(420.0)
                                .hint_text("(optional) run instead of the login shell"),
                        );
                    });
                } else {
                    ui_kit::checkbox(ui, &mut p.compression, "Compression");
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui_kit::checkbox(ui, use_key, "Use private key");
                    ui.add_enabled_ui(*use_key, |ui| ui_kit::input(ui, egui::TextEdit::singleline(&mut p.private_key).desired_width(380.0)));
                    if ui.add_enabled(*use_key, egui::Button::new("Browse…")).clicked() {
                        let mut dlg = rfd::FileDialog::new().set_title("Private key");
                        if let Some(ssh) = dirs::home_dir().map(|h| h.join(".ssh")).filter(|d| d.is_dir()) {
                            dlg = dlg.set_directory(ssh);
                        }
                        if let Some(f) = dlg.pick_file() {
                            p.private_key = f.to_string_lossy().into_owned();
                        }
                    }
                });
                ui.label(
                    RichText::new(format!("OpenSSH, PEM, PKCS#8 and PuTTY (.ppk) keys are supported. {} keys are tried automatically.", crate::backend::ssh::AGENT_NAME))
                        .small()
                        .color(theme::TEXT_MUTED()),
                );
            }
            SessionKind::Serial(p) => {
                egui::Grid::new("serial-advanced").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Data bits");
                    ui_kit::ComboBox::from_id_salt("databits").selected_text(p.data_bits.to_string()).show_ui(ui, |ui| {
                        for b in [5u8, 6, 7, 8] {
                            ui_kit::combo_value(ui, &mut p.data_bits, b, b.to_string());
                        }
                    });
                    ui.end_row();
                    ui.label("Parity");
                    ui_kit::ComboBox::from_id_salt("parity").selected_text(format!("{:?}", p.parity)).show_ui(ui, |ui| {
                        for v in [Parity::None, Parity::Odd, Parity::Even] {
                            ui_kit::combo_value(ui, &mut p.parity, v, format!("{v:?}"));
                        }
                    });
                    ui.end_row();
                    ui.label("Stop bits");
                    ui_kit::ComboBox::from_id_salt("stopbits").selected_text(p.stop_bits.to_string()).show_ui(ui, |ui| {
                        for v in [1u8, 2] {
                            ui_kit::combo_value(ui, &mut p.stop_bits, v, v.to_string());
                        }
                    });
                    ui.end_row();
                    ui.label("Flow control");
                    ui_kit::ComboBox::from_id_salt("flow").selected_text(format!("{:?}", p.flow_control)).show_ui(ui, |ui| {
                        for v in [FlowControl::None, FlowControl::Software, FlowControl::Hardware] {
                            ui_kit::combo_value(ui, &mut p.flow_control, v, format!("{v:?}"));
                        }
                    });
                    ui.end_row();
                    ui.label("");
                    ui_kit::checkbox(ui, &mut p.local_echo, "Local echo");
                    ui.end_row();
                });
            }
            SessionKind::Rdp(p) => {
                ui_kit::checkbox(ui, &mut p.fullscreen, "Full screen");
                ui.add_enabled_ui(!p.fullscreen, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Resolution");
                        ui.add(ui_kit::NumberInput::new(&mut p.width).range(640..=7680));
                        ui.label("×");
                        ui.add(ui_kit::NumberInput::new(&mut p.height).range(480..=4320));
                    });
                });
                ui.label(
                    RichText::new(crate::launch::RDP_CLIENT_NOTE)
                        .small()
                        .color(theme::TEXT_MUTED()),
                );
            }
            SessionKind::Vnc(_) => {
                ui.label(
                    RichText::new("VNC sessions open in your VNC viewer (configure it in Settings ▸ General).")
                        .color(theme::TEXT_MUTED()),
                );
            }
            SessionKind::Ftp(p) => {
                ui.horizontal(|ui| {
                    ui.label("Security");
                    for (v, label) in [
                        (crate::session::FtpSecurity::None, "Plain FTP"),
                        (crate::session::FtpSecurity::Explicit, "FTPS (explicit TLS)"),
                        (crate::session::FtpSecurity::Implicit, "FTPS (implicit TLS)"),
                    ] {
                        ui_kit::radio_value(ui, &mut p.security, v, label);
                    }
                });
                ui_kit::checkbox(ui, &mut p.passive, "Passive mode");
                ui.horizontal(|ui| {
                    ui.label("Initial folder");
                    ui_kit::input(ui, egui::TextEdit::singleline(&mut p.start_dir).desired_width(300.0).hint_text("/"));
                });
            }
            SessionKind::S3(p) => {
                ui_kit::checkbox(ui, &mut p.path_style, "Use path-style URLs (needed by some S3-compatible servers)");
                ui.label(
                    RichText::new("The secret access key is asked for when connecting and can be saved (encrypted).")
                        .small()
                        .color(theme::TEXT_MUTED()),
                );
            }
            SessionKind::Telnet(_) | SessionKind::Shell(_) | SessionKind::File(_) | SessionKind::Wsl(_) => {
                ui.label(RichText::new("No advanced settings for this session type.").color(theme::TEXT_MUTED()));
            }
        }
    }

    fn network(&mut self, ui: &mut Ui) {
        let (SessionKind::Ssh(p) | SessionKind::Sftp(p)) = &mut self.session.kind else {
            ui.label(RichText::new("Network settings apply to SSH sessions.").color(theme::TEXT_MUTED()));
            return;
        };
        ui_kit::checkbox(ui, &mut p.use_jump_host, "Connect through an SSH gateway (jump host)");
        ui.add_enabled_ui(p.use_jump_host, |ui| {
            ui.horizontal(|ui| {
                ui.label("Gateway host");
                ui_kit::input(ui, egui::TextEdit::singleline(&mut p.jump.host).desired_width(180.0));
                ui.label("Port");
                ui.add(ui_kit::NumberInput::new(&mut p.jump.port).range(1..=65535).speed(0.0));
                ui.label("User");
                ui_kit::input(ui, egui::TextEdit::singleline(&mut p.jump.username).desired_width(110.0).hint_text("same"));
            });
            ui.horizontal(|ui| {
                ui.label("Gateway key");
                ui_kit::input(ui, egui::TextEdit::singleline(&mut p.jump.private_key).desired_width(300.0).hint_text("same as session"));
                if ui.button("Browse…").clicked()
                    && let Some(f) = rfd::FileDialog::new().set_title("Gateway private key").pick_file()
                {
                    p.jump.private_key = f.to_string_lossy().into_owned();
                }
            });
        });
        ui.separator();
        ui.label(RichText::new("Local port forwarding (SSH tunnels)").strong());
        let mut remove = None;
        egui::Grid::new("forwards").num_columns(6).spacing([6.0, 4.0]).show(ui, |ui| {
            ui.label("On");
            ui.label("Bind address");
            ui.label("Local port");
            ui.label("Remote host");
            ui.label("Remote port");
            ui.label("");
            ui.end_row();
            for (i, f) in p.forwards.iter_mut().enumerate() {
                ui_kit::checkbox(ui, &mut f.enabled, "");
                ui_kit::input(ui, egui::TextEdit::singleline(&mut f.bind_address).desired_width(100.0));
                ui.add(ui_kit::NumberInput::new(&mut f.local_port).range(1..=65535).speed(0.0));
                ui_kit::input(ui, egui::TextEdit::singleline(&mut f.remote_host).desired_width(140.0));
                ui.add(ui_kit::NumberInput::new(&mut f.remote_port).range(1..=65535).speed(0.0));
                if ui.small_button("✖").on_hover_text("Remove this tunnel").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            p.forwards.remove(i);
        }
        if ui.button("Add tunnel").clicked() {
            p.forwards.push(PortForward::default());
        }
    }

    /// Terminal type and keyboard compatibility (like PuTTY's Terminal ▸ Keyboard page).
    fn terminal(&mut self, ui: &mut Ui, settings: &Settings) {
        let t = &mut self.session.terminal;
        egui::Grid::new("terminal-settings").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Terminal type").on_hover_text(TERM_TYPE_HELP);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let default = format!("(default: {})", settings.term_type);
                ui_kit::input(ui, egui::TextEdit::singleline(&mut t.term_type).desired_width(200.0).hint_text(&default))
                    .on_hover_text(TERM_TYPE_HELP);
                ui_kit::ComboBox::from_id_salt("term-type").selected_text("").width(28.0).show_ui(ui, |ui| {
                    ui_kit::combo_value(ui, &mut t.term_type, String::new(), default.as_str());
                    for ty in TERM_TYPES {
                        ui_kit::combo_value(ui, &mut t.term_type, (*ty).to_owned(), *ty);
                    }
                });
            });
            ui.end_row();

            ui.label("Backspace key sends").on_hover_text(BACKSPACE_HELP);
            let global = if settings.backspace_sends_ctrl_h { "Backspace (^H)" } else { "DEL (^?)" };
            let default = format!("(default: {global})");
            let label = |b: BackspaceKey| match b {
                BackspaceKey::Default => default.clone(),
                BackspaceKey::Del => "DEL (^?)".to_owned(),
                BackspaceKey::CtrlH => "Backspace (^H)".to_owned(),
            };
            ui_kit::ComboBox::from_id_salt("backspace-key")
                .selected_text(label(t.backspace))
                .width(260.0)
                .show_ui(ui, |ui| {
                    for b in [BackspaceKey::Default, BackspaceKey::Del, BackspaceKey::CtrlH] {
                        ui_kit::combo_value(ui, &mut t.backspace, b, label(b));
                    }
                })
                .response
                .on_hover_text(BACKSPACE_HELP);
            ui.end_row();

            ui.label("Home and End keys").on_hover_text(HOME_END_HELP);
            ui_kit::ComboBox::from_id_salt("home-end-keys")
                .selected_text(home_end_label(t.home_end))
                .width(260.0)
                .show_ui(ui, |ui| {
                    for k in [HomeEndKeys::Xterm, HomeEndKeys::Vt220, HomeEndKeys::Rxvt] {
                        ui_kit::combo_value(ui, &mut t.home_end, k, home_end_label(k));
                    }
                })
                .response
                .on_hover_text(HOME_END_HELP);
            ui.end_row();

            ui.label("Function keys").on_hover_text(FUNCTION_KEYS_HELP);
            ui_kit::ComboBox::from_id_salt("function-keys")
                .selected_text(function_keys_label(t.function_keys))
                .width(260.0)
                .show_ui(ui, |ui| {
                    for k in [
                        FunctionKeys::Xterm,
                        FunctionKeys::Vt220,
                        FunctionKeys::Linux,
                        FunctionKeys::Vt100,
                        FunctionKeys::Sco,
                    ] {
                        ui_kit::combo_value(ui, &mut t.function_keys, k, function_keys_label(k));
                    }
                })
                .response
                .on_hover_text(FUNCTION_KEYS_HELP);
            ui.end_row();

            ui.label("");
            ui.vertical(|ui| {
                ui_kit::checkbox(ui, &mut t.delete_sends_del, "Delete key sends DEL (0x7F)").on_hover_text(
                    "Instead of ESC[3~. Some older Unix systems and devices expect DEL from the Delete key.",
                );
                ui_kit::checkbox(ui, &mut t.enter_sends_crlf, "Enter key sends CR+LF").on_hover_text(
                    "Instead of CR alone. For devices and serial consoles that need a line feed \
                     (otherwise lines overwrite each other or commands aren't accepted).",
                );
            });
            ui.end_row();

            ui.label("Font size");
            ui.horizontal(|ui| {
                ui_kit::checkbox(ui, &mut self.font_override, "Override for this session");
                let mut size = self.session.font_size.unwrap_or(14.0);
                ui.add_enabled(
                    self.font_override,
                    ui_kit::NumberInput::new(&mut size).range(6.0..=48.0).speed(0.2).suffix(" px"),
                );
                self.session.font_size = self.font_override.then_some(size);
            });
            ui.end_row();
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new("Colors, font family, cursor and scrollback are configured globally in Settings.")
                .small()
                .color(theme::TEXT_MUTED()),
        );
    }

    fn bookmark(&mut self, ui: &mut Ui, folders: &[String]) {
        let hint = self.session.target_label();
        egui::Grid::new("bookmark").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label("Session name");
            ui_kit::input(
                ui,
                egui::TextEdit::singleline(&mut self.session.name)
                    .desired_width(320.0)
                    .hint_text(hint),
            );
            ui.end_row();
            ui.label("Folder");
            ui.horizontal(|ui| {
                ui_kit::input(ui, egui::TextEdit::singleline(&mut self.session.folder).desired_width(240.0).hint_text("User sessions"));
                ui_kit::ComboBox::from_id_salt("folder-pick").selected_text("").width(28.0).show_ui(ui, |ui| {
                    ui_kit::combo_value(ui, &mut self.session.folder, String::new(), "User sessions");
                    for f in folders {
                        ui_kit::combo_value(ui, &mut self.session.folder, f.clone(), f.replace('/', " ▸ "));
                    }
                });
            });
            ui.end_row();
            ui.label("Comment");
            ui_kit::input_multiline(ui, egui::TextEdit::multiline(&mut self.session.comment).desired_rows(3).desired_width(320.0));
            ui.end_row();
        });
    }

    fn finalize(&mut self) -> Result<Session, String> {
        let mut s = self.session.clone();
        match &mut s.kind {
            SessionKind::Ssh(p) | SessionKind::Sftp(p) => {
                p.host = p.host.trim().to_owned();
                if !self.specify_user {
                    p.username.clear();
                }
                p.username = p.username.trim().to_owned();
                if !self.use_key {
                    p.private_key.clear();
                }
            }
            SessionKind::Rdp(p) => {
                p.host = p.host.trim().to_owned();
                if !self.specify_user {
                    p.username.clear();
                }
            }
            SessionKind::Telnet(p) => p.host = p.host.trim().to_owned(),
            SessionKind::Vnc(p) => p.host = p.host.trim().to_owned(),
            SessionKind::Ftp(p) => {
                p.host = p.host.trim().to_owned();
                if !self.specify_user {
                    p.username.clear();
                }
                p.username = p.username.trim().to_owned();
            }
            SessionKind::S3(p) => {
                p.access_key_id = p.access_key_id.trim().to_owned();
                p.bucket = p.bucket.trim().to_owned();
                p.endpoint = p.endpoint.trim().to_owned();
            }
            SessionKind::Serial(_) | SessionKind::Shell(_) | SessionKind::File(_) | SessionKind::Wsl(_) => {}
        }
        s.folder = normalize_folder(&s.folder);
        s.name = s.name.trim().to_owned();
        s.terminal.term_type = s.terminal.term_type.trim().to_owned();
        s.validate()?;
        if s.name.is_empty() {
            s.name = s.target_label();
        }
        Ok(s)
    }

    /// `make` the outcome from the finished session, or show why it can't be finished.
    fn finish(&mut self, make: impl FnOnce(Session) -> SessionDialogOutcome) -> Option<SessionDialogOutcome> {
        match self.finalize() {
            Ok(s) => Some(make(s)),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    fn contents(
        &mut self,
        ui: &mut Ui,
        folders: &[String],
        settings: &Settings,
        frame: DialogFrame,
    ) -> Option<SessionDialogOutcome> {
        let mut outcome = None;
        widgets::section_title(ui, "Session type");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            // This platform's types, plus the session's own (a WSL session opened on Linux).
            let current = self.session.session_type();
            let types: Vec<SessionType> = SessionType::ALL
                .into_iter()
                .filter(|t| *t == current || SessionType::available().any(|a| a == *t))
                .collect();
            let n = types.len() as f32;
            let width = ((ui.available_width() - 4.0 * (n - 1.0)) / n).floor();
            for ty in types {
                let selected = self.session.session_type() == ty;
                if Self::type_button(ui, ty, selected, width).clicked() && !selected {
                    self.switch_type(ty);
                }
            }
        });
        widgets::hairline(ui);

        let ty = self.session.session_type();
        widgets::section_title(ui, &format!("Basic {} settings", ty.label()));
        let submit = ui
            .vertical(|ui| {
                ui.set_min_height(2.0 * theme::BUTTON_H + 6.0);
                self.basic(ui, frame.first)
            })
            .inner;
        widgets::hairline(ui);

        let mut tabs = vec![(Tab::Advanced, format!("Advanced {} settings", ty.label()))];
        if self.session.opens_terminal() {
            tabs.push((Tab::Terminal, "Terminal settings".to_owned()));
        }
        if is_ssh_family(ty) {
            tabs.push((Tab::Network, "Network settings".to_owned()));
        }
        tabs.push((Tab::Bookmark, "Bookmark settings".to_owned()));
        if !tabs.iter().any(|(t, _)| *t == self.tab) {
            self.tab = Tab::Advanced;
        }
        widgets::tab_strip(ui, &mut self.tab, &tabs);
        let height = widgets::tab_body_height(ui);
        widgets::tab_body(ui, height, |ui| match self.tab {
            Tab::Advanced => self.advanced(ui),
            Tab::Terminal => self.terminal(ui, settings),
            Tab::Network => self.network(ui),
            Tab::Bookmark => self.bookmark(ui, folders),
        });

        widgets::footer(ui, |ui| {
            if widgets::cancel_button(ui).clicked() {
                outcome = Some(SessionDialogOutcome::Cancel);
            }
            let ok_hint = if self.is_new { "Save the session and connect" } else { "Save the session" };
            if widgets::primary_button(ui, "OK").on_hover_text(ok_hint).clicked() || submit {
                let launch = self.is_new;
                outcome = self.finish(|session| SessionDialogOutcome::Save { session, launch });
            }
            if self.is_new {
                if widgets::secondary_button(ui, "Connect without saving").clicked() {
                    outcome = self.finish(SessionDialogOutcome::LaunchOnly);
                }
            } else if widgets::secondary_button(ui, "Save & connect").clicked() {
                outcome = self.finish(|session| SessionDialogOutcome::Save { session, launch: true });
            }
            if let Some(err) = &self.error {
                ui.add(egui::Label::new(RichText::new(err).color(theme::BAD())).truncate());
            }
        });
        outcome
    }

    /// Show the dialog; returns what to do once it is closed. Escape or the close
    /// button cancel it (a click beside it doesn't). `settings` provide the global
    /// defaults shown for the per-session terminal options.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        folders: &[String],
        settings: &Settings,
    ) -> Option<SessionDialogOutcome> {
        let size = modal::Size::Fixed(DIALOG_SIZE);
        let shown = modal::show(ctx, "session-settings", "Session settings", size, modal::Backdrop::Ignored, |ui, frame| {
            self.contents(ui, folders, settings, frame)
        });
        if shown.cancelled {
            return Some(SessionDialogOutcome::Cancel);
        }
        shown.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::test_util::{input, key};
    use crate::session::{JumpHost, SshParams, TerminalOptions};

    fn ssh_dialog() -> SessionDialog {
        let session = Session::new(SessionKind::Ssh(SshParams {
            host: "example.com".into(),
            port: 2222,
            username: "root".into(),
            private_key: r"C:\keys\id_ed25519".into(),
            use_jump_host: true,
            jump: JumpHost {
                host: "gateway".into(),
                ..Default::default()
            },
            forwards: vec![PortForward::default()],
            ..Default::default()
        }));
        SessionDialog::new(session, true, Vec::new())
    }

    fn ssh_params(d: &SessionDialog) -> &SshParams {
        match &d.session.kind {
            SessionKind::Ssh(p) | SessionKind::Sftp(p) => p,
            other => panic!("expected SSH parameters, got {other:?}"),
        }
    }

    #[test]
    fn switching_away_and_back_keeps_ssh_settings() {
        let mut d = ssh_dialog();
        let original = d.session.kind.clone();
        d.switch_type(SessionType::Telnet);
        let SessionKind::Telnet(t) = &d.session.kind else { panic!("expected Telnet") };
        assert_eq!((t.host.as_str(), t.port), ("example.com", 23));
        assert!(!d.use_key);

        d.switch_type(SessionType::Ssh);
        assert_eq!(d.session.kind, original);
        assert!(d.specify_user && d.use_key);
    }

    #[test]
    fn telnet_settings_survive_a_round_trip_too() {
        let mut d = ssh_dialog();
        d.switch_type(SessionType::Telnet);
        if let SessionKind::Telnet(t) = &mut d.session.kind {
            t.port = 2323;
        }
        d.switch_type(SessionType::Ssh);
        d.switch_type(SessionType::Telnet);
        assert!(matches!(&d.session.kind, SessionKind::Telnet(t) if t.port == 2323));
    }

    #[test]
    fn sftp_reuses_stashed_ssh_settings() {
        let mut d = ssh_dialog();
        d.switch_type(SessionType::Serial);
        d.switch_type(SessionType::Sftp);
        assert_eq!(d.session.session_type(), SessionType::Sftp);
        let p = ssh_params(&d);
        assert_eq!((p.port, p.forwards.len(), p.jump.host.as_str()), (2222, 1, "gateway"));
        assert!(d.use_key);
    }

    #[test]
    fn restored_session_without_host_takes_the_current_one() {
        let mut d = SessionDialog::new(Session::default(), true, Vec::new());
        d.switch_type(SessionType::Telnet);
        if let SessionKind::Telnet(t) = &mut d.session.kind {
            t.host = "router".into();
        }
        d.switch_type(SessionType::Ssh);
        assert_eq!(ssh_params(&d).host, "router");
    }

    #[test]
    fn unchecked_fields_are_not_revived() {
        let mut d = ssh_dialog();
        d.use_key = false;
        d.switch_type(SessionType::Telnet);
        d.switch_type(SessionType::Ssh);
        assert!(ssh_params(&d).private_key.is_empty());
        assert!(!d.use_key && d.specify_user);
    }

    #[test]
    fn ftp_username_checkbox_follows_the_session() {
        let mut d = ssh_dialog();
        d.switch_type(SessionType::Ftp);
        assert!(d.specify_user, "the SSH username carries over to FTP");
        d.specify_user = false;
        d.switch_type(SessionType::Ssh);
        d.switch_type(SessionType::Ftp);
        assert!(matches!(&d.session.kind, SessionKind::Ftp(p) if p.username.is_empty()));
        assert!(!d.specify_user);
    }

    fn compat_options() -> TerminalOptions {
        TerminalOptions {
            term_type: " vt220 ".into(),
            backspace: BackspaceKey::CtrlH,
            home_end: HomeEndKeys::Vt220,
            function_keys: FunctionKeys::Sco,
            delete_sends_del: true,
            enter_sends_crlf: true,
        }
    }

    #[test]
    fn terminal_options_survive_finalize() {
        let mut d = ssh_dialog();
        d.session.terminal = compat_options();
        let saved = d.finalize().expect("valid session");
        let expected = TerminalOptions { term_type: "vt220".into(), ..compat_options() };
        assert_eq!(saved.terminal, expected);
        assert_eq!(d.session.terminal, compat_options(), "the draft is left as typed");
    }

    #[test]
    fn terminal_options_survive_switching_types() {
        let mut d = ssh_dialog();
        d.session.terminal = compat_options();
        for ty in [SessionType::Telnet, SessionType::Sftp, SessionType::Serial, SessionType::Ssh] {
            d.switch_type(ty);
            assert_eq!(d.session.terminal, compat_options(), "after switching to {ty:?}");
        }
        assert_eq!(d.finalize().expect("valid session").terminal.backspace, BackspaceKey::CtrlH);
    }

    #[test]
    fn every_session_type_renders() {
        let ctx = egui::Context::default();
        let mut d = ssh_dialog();
        for ty in SessionType::ALL {
            d.switch_type(ty);
            for tab in [Tab::Advanced, Tab::Terminal, Tab::Network, Tab::Bookmark] {
                d.tab = tab;
                assert!(show(&ctx, &mut d, false, vec![]).is_none());
            }
        }
    }

    /// One frame with a focusable widget behind the dialog (like the terminal),
    /// which takes keyboard focus when `focus_behind` is set.
    fn show(
        ctx: &egui::Context,
        d: &mut SessionDialog,
        focus_behind: bool,
        events: Vec<egui::Event>,
    ) -> Option<SessionDialogOutcome> {
        let mut outcome = None;
        ctx.run_ui(input(events), |ui| {
            let id = egui::Id::unique("widget-behind");
            let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(50.0, 50.0));
            let behind = ui.interact(rect, id, egui::Sense::click());
            if focus_behind {
                behind.request_focus();
                let filter = egui::EventFilter { escape: true, ..Default::default() };
                ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
            } else {
                behind.surrender_focus();
            }
            outcome = d.show(ui.ctx(), &[], &Settings::default());
        })
        .drop_without_applying_deltas();
        outcome
    }

    #[test]
    fn escape_cancels_only_when_it_is_for_the_dialog() {
        let ctx = egui::Context::default();
        let mut d = ssh_dialog();
        let esc = || vec![key(egui::Key::Escape)];
        assert!(show(&ctx, &mut d, false, vec![]).is_none());

        // An open popup (e.g. a combo box list) takes the Escape.
        egui::Popup::open_id(&ctx, egui::Id::unique("some-popup"));
        assert!(show(&ctx, &mut d, false, esc()).is_none());

        // A focused widget outside the dialog that claims Escape keeps it.
        show(&ctx, &mut d, true, vec![]);
        show(&ctx, &mut d, true, vec![]);
        assert!(show(&ctx, &mut d, true, esc()).is_none());

        show(&ctx, &mut d, false, vec![]);
        assert!(matches!(show(&ctx, &mut d, false, esc()), Some(SessionDialogOutcome::Cancel)));
    }
}
