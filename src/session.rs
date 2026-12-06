//! Saved sessions: the per-protocol connection parameters, the session tree
//! (folders) and its storage in `sessions.toml`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::util::{data_dir, write_atomic};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PortForward {
    pub enabled: bool,
    pub bind_address: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
}

impl Default for PortForward {
    fn default() -> Self {
        PortForward {
            enabled: true,
            bind_address: "127.0.0.1".into(),
            local_port: 8080,
            remote_host: "127.0.0.1".into(),
            remote_port: 80,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JumpHost {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub private_key: String,
}

impl Default for JumpHost {
    fn default() -> Self {
        JumpHost {
            host: String::new(),
            port: 22,
            username: String::new(),
            private_key: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshParams {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub private_key: String,
    pub x11_forwarding: bool,
    pub compression: bool,
    pub remote_command: String,
    pub use_jump_host: bool,
    pub jump: JumpHost,
    pub forwards: Vec<PortForward>,
    pub sftp_browser: bool,
}

impl Default for SshParams {
    fn default() -> Self {
        SshParams {
            host: String::new(),
            port: 22,
            username: String::new(),
            private_key: String::new(),
            x11_forwarding: false,
            compression: true,
            remote_command: String::new(),
            use_jump_host: false,
            jump: JumpHost::default(),
            forwards: Vec::new(),
            sftp_browser: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelnetParams {
    pub host: String,
    pub port: u16,
}

impl Default for TelnetParams {
    fn default() -> Self {
        TelnetParams {
            host: String::new(),
            port: 23,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Parity {
    #[default]
    None,
    Odd,
    Even,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FlowControl {
    #[default]
    None,
    Software,
    Hardware,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SerialParams {
    pub port: String,
    pub baud: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow_control: FlowControl,
    pub local_echo: bool,
}

/// A typical first serial port name on this platform.
pub fn example_serial_port() -> &'static str {
    if cfg!(windows) {
        "COM1"
    } else if cfg!(target_os = "macos") {
        "/dev/cu.usbserial"
    } else {
        "/dev/ttyUSB0"
    }
}

impl Default for SerialParams {
    fn default() -> Self {
        SerialParams {
            port: example_serial_port().into(),
            baud: 115_200,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
            flow_control: FlowControl::None,
            local_echo: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ShellKind {
    #[default]
    Default,
    PowerShell,
    Pwsh,
    Cmd,
    Wsl,
    GitBash,
    Custom,
    /// The user's login shell (`$SHELL`) on macOS and Linux.
    System,
}

impl ShellKind {
    /// The shells offered on this platform.
    pub fn available() -> &'static [ShellKind] {
        if cfg!(windows) {
            &[
                ShellKind::Default,
                ShellKind::PowerShell,
                ShellKind::Pwsh,
                ShellKind::Cmd,
                ShellKind::Wsl,
                ShellKind::GitBash,
                ShellKind::Custom,
            ]
        } else {
            &[ShellKind::Default, ShellKind::System, ShellKind::Pwsh, ShellKind::Custom]
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ShellKind::Default => "Default shell (from settings)",
            ShellKind::PowerShell => "Windows PowerShell",
            ShellKind::Pwsh => "PowerShell 7 (pwsh)",
            ShellKind::Cmd => "Command Prompt (cmd)",
            ShellKind::Wsl => "WSL",
            ShellKind::GitBash => "Git Bash",
            ShellKind::Custom => "Custom command",
            ShellKind::System => "Login shell ($SHELL)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ShellParams {
    pub shell: ShellKind,
    /// WSL distribution name (for `Wsl`) or full command line (for `Custom`).
    pub argument: String,
    pub start_dir: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RdpParams {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub fullscreen: bool,
    pub width: u32,
    pub height: u32,
}

impl Default for RdpParams {
    fn default() -> Self {
        RdpParams {
            host: String::new(),
            port: 3389,
            username: String::new(),
            fullscreen: false,
            width: 1600,
            height: 900,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VncParams {
    pub host: String,
    pub port: u16,
}

impl Default for VncParams {
    fn default() -> Self {
        VncParams {
            host: String::new(),
            port: 5900,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FtpSecurity {
    /// Plain FTP.
    #[default]
    None,
    /// FTPS with explicit TLS (AUTH TLS on port 21).
    Explicit,
    /// FTPS with implicit TLS (usually port 990).
    Implicit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FtpParams {
    pub host: String,
    pub port: u16,
    /// Empty = anonymous login.
    pub username: String,
    pub security: FtpSecurity,
    pub passive: bool,
    pub start_dir: String,
}

impl Default for FtpParams {
    fn default() -> Self {
        FtpParams {
            host: String::new(),
            port: 21,
            username: String::new(),
            security: FtpSecurity::None,
            passive: true,
            start_dir: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum S3Provider {
    #[default]
    Aws,
    BackblazeB2,
    CloudflareR2,
    /// Any other S3-compatible endpoint (MinIO, Wasabi, ...).
    Custom,
}

impl S3Provider {
    pub const ALL: [S3Provider; 4] = [S3Provider::Aws, S3Provider::BackblazeB2, S3Provider::CloudflareR2, S3Provider::Custom];

    pub fn label(self) -> &'static str {
        match self {
            S3Provider::Aws => "Amazon S3",
            S3Provider::BackblazeB2 => "Backblaze B2",
            S3Provider::CloudflareR2 => "Cloudflare R2",
            S3Provider::Custom => "Other S3-compatible",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct S3Params {
    pub provider: S3Provider,
    /// Full endpoint URL. Empty = derived from provider/region/account.
    pub endpoint: String,
    /// AWS/B2 region (e.g. `eu-central-1`, `us-west-004`); `auto` for R2.
    pub region: String,
    /// Cloudflare account id (R2 only).
    pub account_id: String,
    pub access_key_id: String,
    /// Optional bucket to open directly (empty = list buckets).
    pub bucket: String,
    pub path_style: bool,
}

impl Default for S3Params {
    fn default() -> Self {
        S3Params {
            provider: S3Provider::Aws,
            endpoint: String::new(),
            region: "us-east-1".into(),
            account_id: String::new(),
            access_key_id: String::new(),
            bucket: String::new(),
            path_style: false,
        }
    }
}

impl S3Params {
    /// Endpoint URL actually used for requests.
    pub fn effective_endpoint(&self) -> String {
        if !self.endpoint.trim().is_empty() {
            return self.endpoint.trim().trim_end_matches('/').to_owned();
        }
        let region = self.region.trim();
        match self.provider {
            S3Provider::Aws => format!("https://s3.{}.amazonaws.com", if region.is_empty() { "us-east-1" } else { region }),
            S3Provider::BackblazeB2 => format!("https://s3.{region}.backblazeb2.com"),
            S3Provider::CloudflareR2 => format!("https://{}.r2.cloudflarestorage.com", self.account_id.trim()),
            S3Provider::Custom => String::new(),
        }
    }

    pub fn effective_region(&self) -> String {
        match self.provider {
            S3Provider::CloudflareR2 => "auto".into(),
            _ if self.region.trim().is_empty() => "us-east-1".into(),
            _ => self.region.trim().to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FileParams {
    /// Local folder to browse (empty = home folder).
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WslParams {
    /// Distribution name (empty = default distribution).
    pub distro: String,
    pub start_dir: String,
}

/// What the Backspace key sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BackspaceKey {
    /// Use the global setting.
    #[default]
    Default,
    /// DEL (0x7F, `^?`) — Linux/xterm default.
    Del,
    /// Backspace (0x08, `^H`) — some Unix systems, network equipment.
    CtrlH,
}

/// Escape sequences sent by Home/End.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HomeEndKeys {
    /// `ESC[H` / `ESC[F` (xterm).
    #[default]
    Xterm,
    /// `ESC[1~` / `ESC[4~` (VT220, Linux console, PuTTY "Standard").
    Vt220,
    /// `ESC[7~` / `ESC[8~` (rxvt).
    Rxvt,
}

/// Escape sequences sent by F1–F12.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FunctionKeys {
    /// xterm: F1–F4 `ESC O P..S`, F5+ `ESC[15~`...
    #[default]
    Xterm,
    /// VT220 / PuTTY "ESC[n~": F1–F4 `ESC[11~..14~`.
    Vt220,
    /// Linux console: F1–F5 `ESC[[A..E`.
    Linux,
    /// VT100+: F1–F12 `ESC O P..[`.
    Vt100,
    /// SCO: F1–F12 `ESC[M..X`.
    Sco,
}

/// Per-session terminal / keyboard compatibility options.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TerminalOptions {
    /// `TERM` reported to the server (empty = global setting, e.g. xterm-256color).
    pub term_type: String,
    pub backspace: BackspaceKey,
    pub home_end: HomeEndKeys,
    pub function_keys: FunctionKeys,
    /// Delete sends DEL (0x7F) instead of `ESC[3~`.
    pub delete_sends_del: bool,
    /// Enter sends CR LF instead of CR.
    pub enter_sends_crlf: bool,
}

pub const TERM_TYPES: &[&str] = &[
    "xterm-256color",
    "xterm",
    "xterm-color",
    "screen-256color",
    "tmux-256color",
    "linux",
    "vt100",
    "vt102",
    "vt220",
    "ansi",
    "rxvt",
    "putty",
    "dumb",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SessionKind {
    Ssh(SshParams),
    Sftp(SshParams),
    Telnet(TelnetParams),
    Serial(SerialParams),
    Shell(ShellParams),
    Rdp(RdpParams),
    Vnc(VncParams),
    Ftp(FtpParams),
    S3(S3Params),
    File(FileParams),
    Wsl(WslParams),
}

impl Default for SessionKind {
    fn default() -> Self {
        SessionKind::Ssh(SshParams::default())
    }
}

/// Session types, in the order of MobaXterm's session dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionType {
    Ssh,
    Telnet,
    Rdp,
    Vnc,
    Ftp,
    Sftp,
    Serial,
    File,
    Shell,
    S3,
    Wsl,
}

impl SessionType {
    pub const ALL: [SessionType; 11] = [
        SessionType::Ssh,
        SessionType::Telnet,
        SessionType::Rdp,
        SessionType::Vnc,
        SessionType::Ftp,
        SessionType::Sftp,
        SessionType::Serial,
        SessionType::File,
        SessionType::Shell,
        SessionType::S3,
        SessionType::Wsl,
    ];

    /// The types offered for new sessions on this platform (WSL is Windows-only).
    pub fn available() -> impl Iterator<Item = SessionType> {
        SessionType::ALL.into_iter().filter(|t| cfg!(windows) || *t != SessionType::Wsl)
    }

    pub fn label(self) -> &'static str {
        match self {
            SessionType::Ssh => "SSH",
            SessionType::Telnet => "Telnet",
            SessionType::Rdp => "RDP",
            SessionType::Vnc => "VNC",
            SessionType::Ftp => "FTP",
            SessionType::Sftp => "SFTP",
            SessionType::Serial => "Serial",
            SessionType::File => "File",
            SessionType::Shell => "Shell",
            SessionType::S3 => "S3 / B2 / R2",
            SessionType::Wsl => "WSL",
        }
    }

    pub fn default_kind(self) -> SessionKind {
        match self {
            SessionType::Ssh => SessionKind::Ssh(SshParams::default()),
            SessionType::Sftp => SessionKind::Sftp(SshParams::default()),
            SessionType::Telnet => SessionKind::Telnet(TelnetParams::default()),
            SessionType::Serial => SessionKind::Serial(SerialParams::default()),
            SessionType::Shell => SessionKind::Shell(ShellParams::default()),
            SessionType::Rdp => SessionKind::Rdp(RdpParams::default()),
            SessionType::Vnc => SessionKind::Vnc(VncParams::default()),
            SessionType::Ftp => SessionKind::Ftp(FtpParams::default()),
            SessionType::S3 => SessionKind::S3(S3Params::default()),
            SessionType::File => SessionKind::File(FileParams::default()),
            SessionType::Wsl => SessionKind::Wsl(WslParams::default()),
        }
    }

    /// How a session of this type is presented.
    pub fn presentation(self) -> Presentation {
        match self {
            SessionType::Ssh | SessionType::Telnet | SessionType::Serial | SessionType::Shell | SessionType::Wsl => {
                Presentation::Terminal
            }
            SessionType::Sftp | SessionType::Ftp | SessionType::S3 | SessionType::File => Presentation::FileBrowser,
            SessionType::Rdp | SessionType::Vnc => Presentation::External,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presentation {
    /// A terminal tab.
    Terminal,
    /// A file-browser tab (SFTP, FTP, S3, local folder).
    FileBrowser,
    /// Launched in an external program (RDP, VNC).
    External,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub id: Uuid,
    pub name: String,
    /// Folder path, components separated by '/'. Empty = root ("User sessions").
    pub folder: String,
    pub comment: String,
    pub kind: SessionKind,
    /// Terminal font size override for this session.
    pub font_size: Option<f32>,
    /// Terminal type and keyboard compatibility options.
    pub terminal: TerminalOptions,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            id: Uuid::new_v4(),
            name: String::new(),
            folder: String::new(),
            comment: String::new(),
            kind: SessionKind::default(),
            font_size: None,
            terminal: TerminalOptions::default(),
        }
    }
}

impl Session {
    pub fn new(kind: SessionKind) -> Self {
        Session {
            kind,
            ..Default::default()
        }
    }

    pub fn session_type(&self) -> SessionType {
        match &self.kind {
            SessionKind::Ssh(_) => SessionType::Ssh,
            SessionKind::Sftp(_) => SessionType::Sftp,
            SessionKind::Telnet(_) => SessionType::Telnet,
            SessionKind::Serial(_) => SessionType::Serial,
            // Legacy sessions stored WSL as a shell flavour.
            SessionKind::Shell(p) if p.shell == ShellKind::Wsl => SessionType::Wsl,
            SessionKind::Shell(_) => SessionType::Shell,
            SessionKind::Rdp(_) => SessionType::Rdp,
            SessionKind::Vnc(_) => SessionType::Vnc,
            SessionKind::Ftp(_) => SessionType::Ftp,
            SessionKind::S3(_) => SessionType::S3,
            SessionKind::File(_) => SessionType::File,
            SessionKind::Wsl(_) => SessionType::Wsl,
        }
    }

    /// Change the session type, carrying over host/port/user where it makes sense.
    pub fn set_type(&mut self, ty: SessionType) {
        if ty == self.session_type() {
            return;
        }
        let (host, user) = self.host_and_user();
        let mut kind = ty.default_kind();
        match &mut kind {
            SessionKind::Ssh(p) | SessionKind::Sftp(p) => {
                if let SessionKind::Ssh(old) | SessionKind::Sftp(old) = &self.kind {
                    *p = old.clone();
                } else {
                    p.host = host;
                    p.username = user;
                }
            }
            SessionKind::Telnet(p) => p.host = host,
            SessionKind::Rdp(p) => {
                p.host = host;
                p.username = user;
            }
            SessionKind::Vnc(p) => p.host = host,
            SessionKind::Ftp(p) => {
                p.host = host;
                p.username = user;
            }
            SessionKind::Serial(_)
            | SessionKind::Shell(_)
            | SessionKind::S3(_)
            | SessionKind::File(_)
            | SessionKind::Wsl(_) => {}
        }
        self.kind = kind;
    }

    pub fn host_and_user(&self) -> (String, String) {
        match &self.kind {
            SessionKind::Ssh(p) | SessionKind::Sftp(p) => (p.host.clone(), p.username.clone()),
            SessionKind::Telnet(p) => (p.host.clone(), String::new()),
            SessionKind::Rdp(p) => (p.host.clone(), p.username.clone()),
            SessionKind::Vnc(p) => (p.host.clone(), String::new()),
            SessionKind::Ftp(p) => (p.host.clone(), p.username.clone()),
            SessionKind::Serial(_)
            | SessionKind::Shell(_)
            | SessionKind::S3(_)
            | SessionKind::File(_)
            | SessionKind::Wsl(_) => (String::new(), String::new()),
        }
    }

    /// Short human readable target, e.g. `root@192.0.2.10:22` or `COM3 @ 115200`.
    pub fn target_label(&self) -> String {
        match &self.kind {
            SessionKind::Ssh(p) | SessionKind::Sftp(p) => {
                let mut s = String::new();
                if !p.username.is_empty() {
                    s.push_str(&p.username);
                    s.push('@');
                }
                s.push_str(&p.host);
                if p.port != 22 {
                    s.push_str(&format!(":{}", p.port));
                }
                s
            }
            SessionKind::Telnet(p) => format!("{}:{}", p.host, p.port),
            SessionKind::Serial(p) => format!("{} @ {}", p.port, p.baud),
            SessionKind::Shell(p) => match p.shell {
                ShellKind::Wsl if !p.argument.is_empty() => format!("WSL {}", p.argument),
                ShellKind::Custom => p.argument.clone(),
                ShellKind::Default => "Local terminal".to_owned(),
                other => other.label().to_owned(),
            },
            SessionKind::Rdp(p) => {
                if p.username.is_empty() {
                    format!("{}:{}", p.host, p.port)
                } else {
                    format!("{}@{}:{}", p.username, p.host, p.port)
                }
            }
            SessionKind::Vnc(p) => format!("{}:{}", p.host, p.port),
            SessionKind::Ftp(p) => {
                let scheme = if p.security == FtpSecurity::None { "ftp" } else { "ftps" };
                if p.username.is_empty() {
                    format!("{scheme}://{}:{}", p.host, p.port)
                } else {
                    format!("{scheme}://{}@{}:{}", p.username, p.host, p.port)
                }
            }
            SessionKind::S3(p) => {
                if p.bucket.trim().is_empty() {
                    p.provider.label().to_owned()
                } else {
                    format!("{} ({})", p.bucket.trim(), p.provider.label())
                }
            }
            SessionKind::File(p) => {
                if p.path.trim().is_empty() {
                    "Home folder".to_owned()
                } else {
                    p.path.trim().to_owned()
                }
            }
            SessionKind::Wsl(p) => {
                if p.distro.trim().is_empty() {
                    "WSL (default distribution)".to_owned()
                } else {
                    format!("WSL {}", p.distro.trim())
                }
            }
        }
    }

    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() {
            self.target_label()
        } else {
            self.name.clone()
        }
    }

    /// Validate before saving/launching. Returns a user-facing error message.
    pub fn validate(&self) -> Result<(), String> {
        let host_required = |host: &str| {
            if host.trim().is_empty() {
                Err("Remote host is required".to_owned())
            } else {
                Ok(())
            }
        };
        match &self.kind {
            SessionKind::Ssh(p) | SessionKind::Sftp(p) => {
                host_required(&p.host)?;
                if p.port == 0 {
                    return Err("Port must be between 1 and 65535".into());
                }
                if p.use_jump_host && p.jump.host.trim().is_empty() {
                    return Err("SSH gateway host is required when the gateway is enabled".into());
                }
                for f in p.forwards.iter().filter(|f| f.enabled) {
                    if f.local_port == 0 || f.remote_port == 0 || f.remote_host.trim().is_empty() {
                        return Err("Port forwards need a local port, remote host and remote port".into());
                    }
                }
                Ok(())
            }
            SessionKind::Telnet(p) => host_required(&p.host),
            SessionKind::Rdp(p) => host_required(&p.host),
            SessionKind::Vnc(p) => host_required(&p.host),
            SessionKind::Ftp(p) => {
                host_required(&p.host)?;
                if p.port == 0 {
                    return Err("Port must be between 1 and 65535".into());
                }
                Ok(())
            }
            SessionKind::Serial(p) => {
                if p.port.trim().is_empty() {
                    Err("Serial port is required".into())
                } else if p.baud == 0 {
                    Err("Speed (baud) must be positive".into())
                } else {
                    Ok(())
                }
            }
            SessionKind::Shell(p) => {
                if p.shell == ShellKind::Custom && p.argument.trim().is_empty() {
                    Err("Custom shell needs a command".into())
                } else {
                    Ok(())
                }
            }
            SessionKind::S3(p) => {
                if p.access_key_id.trim().is_empty() {
                    return Err("Access key ID is required".into());
                }
                match p.provider {
                    S3Provider::CloudflareR2 if p.account_id.trim().is_empty() && p.endpoint.trim().is_empty() => {
                        Err("Cloudflare account ID (or an endpoint URL) is required".into())
                    }
                    S3Provider::BackblazeB2 if p.region.trim().is_empty() && p.endpoint.trim().is_empty() => {
                        Err("Backblaze region (e.g. us-west-004) or an endpoint URL is required".into())
                    }
                    S3Provider::Custom if p.endpoint.trim().is_empty() => Err("Endpoint URL is required".into()),
                    _ => Ok(()),
                }
            }
            SessionKind::File(_) | SessionKind::Wsl(_) => Ok(()),
        }
    }

    pub fn presentation(&self) -> Presentation {
        self.session_type().presentation()
    }

    /// Does this session open a terminal tab?
    pub fn opens_terminal(&self) -> bool {
        self.presentation() == Presentation::Terminal
    }
}

pub fn normalize_folder(folder: &str) -> String {
    folder
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// Parse a quick-connect string such as `user@host:2222`, `ssh://host`,
/// `telnet://host:23`, `[::1]:22` or `COM3`.
pub fn parse_quick_connect(input: &str) -> Option<Session> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let (scheme, rest) = match input.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => ("ssh".to_owned(), input),
    };

    let upper = rest.to_ascii_uppercase();
    if scheme == "ssh"
        && upper.starts_with("COM")
        && upper.len() > 3
        && upper[3..].chars().all(|c| c.is_ascii_digit())
    {
        return Some(Session::new(SessionKind::Serial(SerialParams {
            port: upper,
            ..Default::default()
        })));
    }
    // macOS and Linux serial devices: /dev/ttyUSB0, /dev/cu.usbserial-1410, ...
    if scheme == "ssh" && (rest.starts_with("/dev/tty") || rest.starts_with("/dev/cu.")) {
        return Some(Session::new(SessionKind::Serial(SerialParams {
            port: rest.to_owned(),
            ..Default::default()
        })));
    }

    let (user, hostport) = match rest.rsplit_once('@') {
        Some((u, h)) => (u.to_owned(), h),
        None => (String::new(), rest),
    };
    let hostport = hostport.trim_end_matches('/');
    let (host, port) = split_host_port(hostport)?;
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }

    let kind = match scheme.as_str() {
        "ssh" => SessionKind::Ssh(SshParams {
            host,
            port: port.unwrap_or(22),
            username: user,
            ..Default::default()
        }),
        "sftp" => SessionKind::Sftp(SshParams {
            host,
            port: port.unwrap_or(22),
            username: user,
            ..Default::default()
        }),
        "telnet" => SessionKind::Telnet(TelnetParams {
            host,
            port: port.unwrap_or(23),
        }),
        "rdp" => SessionKind::Rdp(RdpParams {
            host,
            port: port.unwrap_or(3389),
            username: user,
            ..Default::default()
        }),
        "vnc" => SessionKind::Vnc(VncParams {
            host,
            port: port.unwrap_or(5900),
        }),
        _ => return None,
    };
    Some(Session::new(kind))
}

fn split_host_port(s: &str) -> Option<(String, Option<u16>)> {
    if let Some(stripped) = s.strip_prefix('[') {
        let (host, after) = stripped.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p.parse().ok()?),
            None if after.is_empty() => None,
            None => return None,
        };
        return Some((host.to_owned(), port));
    }
    // A bare IPv6 address has several colons; treat it as host only.
    if s.matches(':').count() > 1 {
        return Some((s.to_owned(), None));
    }
    match s.rsplit_once(':') {
        Some((h, p)) => {
            let port: u16 = p.parse().ok()?;
            if port == 0 {
                return None;
            }
            Some((h.to_owned(), Some(port)))
        }
        None => Some((s.to_owned(), None)),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionStore {
    pub folders: Vec<String>,
    pub sessions: Vec<Session>,
}

impl SessionStore {
    pub fn path() -> PathBuf {
        data_dir().join("sessions.toml")
    }

    pub fn load() -> SessionStore {
        match std::fs::read_to_string(Self::path()) {
            Ok(text) => match toml::from_str::<SessionStore>(&text) {
                Ok(mut store) => {
                    store.normalize();
                    store
                }
                Err(err) => {
                    eprintln!("sessions.toml is invalid ({err}); starting with an empty list");
                    let _ = std::fs::copy(Self::path(), Self::path().with_extension("toml.bad"));
                    SessionStore::default()
                }
            },
            Err(_) => SessionStore::default(),
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let text = toml::to_string_pretty(self)?;
        write_atomic(&Self::path(), text.as_bytes())?;
        Ok(())
    }

    pub fn normalize(&mut self) {
        for s in &mut self.sessions {
            s.folder = normalize_folder(&s.folder);
            // Older versions stored WSL as a shell flavour; WSL is its own type now.
            if let SessionKind::Shell(p) = &s.kind && p.shell == ShellKind::Wsl {
                s.kind = SessionKind::Wsl(WslParams {
                    distro: p.argument.clone(),
                    start_dir: p.start_dir.clone(),
                });
            }
        }
        let mut folders: Vec<String> = self
            .folders
            .iter()
            .map(|f| normalize_folder(f))
            .filter(|f| !f.is_empty())
            .collect();
        for s in &self.sessions {
            if !s.folder.is_empty() {
                folders.push(s.folder.clone());
            }
        }
        // Make sure all parent folders exist too.
        let mut all = Vec::new();
        for f in folders {
            let parts: Vec<&str> = f.split('/').collect();
            for i in 1..=parts.len() {
                all.push(parts[..i].join("/"));
            }
        }
        all.sort_by_key(|a| a.to_lowercase());
        all.dedup();
        self.folders = all;
    }

    pub fn get(&self, id: Uuid) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn upsert(&mut self, session: Session) {
        match self.sessions.iter_mut().find(|s| s.id == session.id) {
            Some(existing) => *existing = session,
            None => self.sessions.push(session),
        }
        self.normalize();
    }

    pub fn remove(&mut self, id: Uuid) {
        self.sessions.retain(|s| s.id != id);
    }

    pub fn add_folder(&mut self, folder: &str) {
        let f = normalize_folder(folder);
        if !f.is_empty() {
            self.folders.push(f);
            self.normalize();
        }
    }

    /// Delete a folder and everything below it (sessions included).
    pub fn remove_folder(&mut self, folder: &str) {
        let prefix = format!("{folder}/");
        self.folders.retain(|f| f != folder && !f.starts_with(&prefix));
        self.sessions
            .retain(|s| s.folder != folder && !s.folder.starts_with(&prefix));
    }

    pub fn rename_folder(&mut self, folder: &str, new_name: &str) {
        let new_name = new_name.replace(['/', '\\'], " ");
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return;
        }
        let parent = folder.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        let new_path = if parent.is_empty() {
            new_name.to_owned()
        } else {
            format!("{parent}/{new_name}")
        };
        let prefix = format!("{folder}/");
        let rewrite = |path: &str| -> Option<String> {
            if path == folder {
                Some(new_path.clone())
            } else {
                path.strip_prefix(&prefix)
                    .map(|rest| format!("{new_path}/{rest}"))
            }
        };
        for f in &mut self.folders {
            if let Some(n) = rewrite(f) {
                *f = n;
            }
        }
        for s in &mut self.sessions {
            if let Some(n) = rewrite(&s.folder) {
                s.folder = n;
            }
        }
        self.normalize();
    }

    /// Move sessions into `folder` (`""` is the top level). A name already taken there
    /// gets a number ("name (2)"). Returns how many sessions moved.
    pub fn move_sessions(&mut self, ids: &[Uuid], folder: &str) -> usize {
        let folder = normalize_folder(folder);
        let mut moved = 0;
        for id in ids {
            let Some(i) = self.sessions.iter().position(|s| s.id == *id && s.folder != folder) else { continue };
            let name = self.sessions[i].name.clone();
            // Take the session out first so it doesn't collide with itself.
            let mut session = self.sessions.remove(i);
            if !name.is_empty() {
                session.name = self.unique_name(&folder, &name);
            }
            session.folder = folder.clone();
            self.sessions.insert(i, session);
            moved += 1;
        }
        self.normalize();
        moved
    }

    /// Unique session name within a folder ("name", "name (2)", ...).
    pub fn unique_name(&self, folder: &str, base: &str) -> String {
        let exists = |n: &str| {
            self.sessions
                .iter()
                .any(|s| s.folder == folder && s.name.eq_ignore_ascii_case(n))
        };
        if !exists(base) {
            return base.to_owned();
        }
        (2..)
            .map(|i| format!("{base} ({i})"))
            .find(|n| !exists(n))
            .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_connect_parsing() {
        let s = parse_quick_connect("root@192.0.2.10").unwrap();
        assert_eq!(s.kind, SessionKind::Ssh(SshParams { host: "192.0.2.10".into(), username: "root".into(), ..Default::default() }));

        let s = parse_quick_connect("admin@example.com:2222").unwrap();
        match s.kind {
            SessionKind::Ssh(p) => {
                assert_eq!(p.port, 2222);
                assert_eq!(p.username, "admin");
                assert_eq!(p.host, "example.com");
            }
            _ => panic!(),
        }

        match parse_quick_connect("telnet://router").unwrap().kind {
            SessionKind::Telnet(p) => assert_eq!((p.host.as_str(), p.port), ("router", 23)),
            _ => panic!(),
        }
        match parse_quick_connect("[fe80::1]:2200").unwrap().kind {
            SessionKind::Ssh(p) => assert_eq!((p.host.as_str(), p.port), ("fe80::1", 2200)),
            _ => panic!(),
        }
        match parse_quick_connect("fe80::1").unwrap().kind {
            SessionKind::Ssh(p) => assert_eq!((p.host.as_str(), p.port), ("fe80::1", 22)),
            _ => panic!(),
        }
        match parse_quick_connect("com3").unwrap().kind {
            SessionKind::Serial(p) => assert_eq!(p.port, "COM3"),
            _ => panic!(),
        }
        for port in ["/dev/ttyUSB0", "/dev/cu.usbserial-1410"] {
            match parse_quick_connect(port).unwrap().kind {
                SessionKind::Serial(p) => assert_eq!(p.port, port),
                _ => panic!(),
            }
        }
        assert!(parse_quick_connect("").is_none());
        assert!(parse_quick_connect("host:notaport").is_none());
        assert!(parse_quick_connect("gopher://x").is_none());
        assert!(parse_quick_connect("two words").is_none());
    }

    #[test]
    fn store_roundtrip_through_toml() {
        let mut store = SessionStore::default();
        let mut ssh = Session::new(SessionKind::Ssh(SshParams {
            host: "h".into(),
            username: "u".into(),
            use_jump_host: true,
            jump: JumpHost { host: "j".into(), ..Default::default() },
            forwards: vec![PortForward::default()],
            ..Default::default()
        }));
        ssh.name = "My server".into();
        ssh.folder = "Prod/Web".into();
        ssh.font_size = Some(12.0);
        store.upsert(ssh);
        store.upsert(Session::new(SessionKind::Serial(SerialParams::default())));
        store.upsert(Session::new(SessionKind::Shell(ShellParams { shell: ShellKind::Wsl, argument: "Ubuntu".into(), ..Default::default() })));
        store.upsert(Session::new(SessionKind::Rdp(RdpParams::default())));
        store.upsert(Session::new(SessionKind::Vnc(VncParams::default())));
        store.upsert(Session::new(SessionKind::Telnet(TelnetParams::default())));
        store.upsert(Session::new(SessionKind::Sftp(SshParams::default())));
        let text = toml::to_string_pretty(&store).unwrap();
        let back: SessionStore = toml::from_str(&text).unwrap();
        assert_eq!(store, back);
        assert_eq!(back.folders, vec!["Prod".to_owned(), "Prod/Web".to_owned()]);
    }

    #[test]
    fn folder_operations() {
        let mut store = SessionStore::default();
        let mut a = Session::new(SessionKind::default());
        a.folder = "A/B".into();
        let mut c = Session::new(SessionKind::default());
        c.folder = "C".into();
        store.upsert(a.clone());
        store.upsert(c.clone());
        store.rename_folder("A", "Z");
        assert_eq!(store.get(a.id).unwrap().folder, "Z/B");
        assert!(store.folders.contains(&"Z/B".to_owned()));
        assert!(!store.folders.iter().any(|f| f.starts_with('A')));
        store.remove_folder("Z");
        assert!(store.get(a.id).is_none());
        assert!(store.get(c.id).is_some());
        assert_eq!(normalize_folder("\\x\\ y //z/"), "x/y/z");
    }

    #[test]
    fn unique_names() {
        let mut store = SessionStore::default();
        let mut s = Session::new(SessionKind::default());
        s.name = "srv".into();
        store.upsert(s);
        assert_eq!(store.unique_name("", "srv"), "srv (2)");
        assert_eq!(store.unique_name("", "other"), "other");
        assert_eq!(store.unique_name("folder", "srv"), "srv");
    }

    #[test]
    fn moving_sessions_renames_on_clashes_only() {
        let mut store = SessionStore::default();
        let session = |name: &str, folder: &str| {
            let mut s = Session::new(SessionKind::default());
            s.name = name.into();
            s.folder = folder.into();
            s
        };
        let (web, db, there, unnamed) = (session("web", ""), session("db", "Old"), session("web", "Prod"), session("", ""));
        for s in [&web, &db, &there, &unnamed] {
            store.upsert(s.clone());
        }
        let ids = [web.id, db.id, there.id, unnamed.id];
        assert_eq!(store.move_sessions(&ids, "/Prod/"), 3, "the one already in Prod stays put");
        let get = |id| store.get(id).unwrap();
        assert_eq!((get(web.id).folder.as_str(), get(web.id).name.as_str()), ("Prod", "web (2)"));
        assert_eq!((get(db.id).folder.as_str(), get(db.id).name.as_str()), ("Prod", "db"));
        assert_eq!(get(there.id).name, "web");
        assert_eq!(get(unnamed.id).name, "", "an unnamed session keeps showing its address");
        assert!(store.folders.contains(&"Prod".to_owned()));
        assert_eq!(store.move_sessions(&[db.id], ""), 1);
        assert_eq!(store.get(db.id).unwrap().folder, "");
    }
}
