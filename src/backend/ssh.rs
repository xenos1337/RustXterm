//! SSH sessions: host key verification, authentication (key, agent,
//! password, keyboard-interactive), interactive shell, SFTP browser, port
//! forwarding, X11 forwarding, SSH gateways and remote monitoring.

use anyhow::{anyhow, bail, Context as _};
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse, Msg};
use russh::keys::{self, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, Disconnect, MethodKind, MethodSet, Preferred, Pty};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::watch;

use super::monitor::{MonitorParser, SCRIPT};
use super::{feature, finish, session_header, set_connected, Answer, ConnState, Question, SharedStatus};
use crate::config::{HostKeyPolicy, PasswordPolicy, Settings, SshProtection};
use crate::secrets;
use crate::session::{PortForward, SshParams};
use crate::terminal::{BackendCmd, Feeder};
use alacritty_terminal::event::WindowSize;
use crate::util::{data_dir, runtime};

#[derive(Clone, Debug)]
pub struct SshOptions {
    pub params: SshParams,
    pub term_type: String,
    pub keepalive_secs: u64,
    pub connect_timeout_secs: u64,
    pub use_agent: bool,
    pub try_default_keys: bool,
    pub host_key_policy: HostKeyPolicy,
    pub protection: SshProtection,
    pub password_policy: PasswordPolicy,
    pub x11_display: String,
    pub monitoring: bool,
    pub sftp: bool,
    pub open_shell: bool,
    pub backspace_ctrl_h: bool,
}

impl SshOptions {
    pub fn new(params: &SshParams, settings: &Settings, open_shell: bool) -> Self {
        SshOptions {
            params: params.clone(),
            term_type: settings.term_type.clone(),
            keepalive_secs: settings.ssh_keepalive_secs,
            connect_timeout_secs: settings.ssh_connect_timeout_secs,
            use_agent: settings.ssh_use_agent,
            try_default_keys: settings.ssh_try_default_keys,
            host_key_policy: settings.host_key_policy,
            protection: settings.ssh_protection,
            password_policy: settings.password_policy,
            x11_display: settings.effective_x11_display(),
            monitoring: settings.ssh_remote_monitoring && open_shell,
            sftp: (settings.ssh_auto_sftp && params.sftp_browser) || !open_shell,
            open_shell,
            backspace_ctrl_h: settings.backspace_sends_ctrl_h,
        }
    }
}

// --------------------------------------------------------------------------
// In-terminal prompts (passwords, host keys, ...)

pub struct Prompter {
    feeder: Feeder,
    rx: tokio::sync::Mutex<UnboundedReceiver<BackendCmd>>,
    /// Live terminal size (shared with the UI's terminal).
    size: Arc<parking_lot::Mutex<WindowSize>>,
    /// For questions shown as popups (host keys, saving passwords).
    status: SharedStatus,
}

impl Prompter {
    fn new(
        feeder: Feeder,
        rx: UnboundedReceiver<BackendCmd>,
        size: Arc<parking_lot::Mutex<WindowSize>>,
        status: SharedStatus,
    ) -> Self {
        Prompter {
            feeder,
            rx: tokio::sync::Mutex::new(rx),
            size,
            status,
        }
    }

    /// Current (cols, rows, pixel width, pixel height) of the terminal window.
    fn current_size(&self) -> (u32, u32, u32, u32) {
        let w = *self.size.lock();
        let (cols, rows) = (u32::from(w.num_cols).max(2), u32::from(w.num_lines).max(1));
        (cols, rows, cols * u32::from(w.cell_width), rows * u32::from(w.cell_height))
    }

    fn print(&self, text: &str) {
        self.feeder.print(text);
    }

    /// Read a line typed in the terminal. Returns `None` if the user cancels
    /// (Ctrl+C / Ctrl+D) or the tab is closed.
    async fn read_line(&self, echo: bool) -> Option<String> {
        let mut rx = self.rx.lock().await;
        let mut buf: Vec<u8> = Vec::new();
        // 0 = normal, 1 = after ESC, 2 = inside CSI, 3 = after ESC O,
        // 4 = inside an OSC/DCS/APC/PM/SOS string, 5 = ESC seen inside such a string.
        // Terminal replies (e.g. colour queries) must never end up in a password.
        let mut esc = 0u8;
        loop {
            match rx.recv().await {
                None | Some(BackendCmd::Close) => return None,
                // The size is read live from the terminal when the PTY is requested.
                Some(BackendCmd::Resize { .. }) => {}
                Some(BackendCmd::Input(bytes)) => {
                    for b in bytes {
                        match esc {
                            1 => {
                                esc = match b {
                                    b'[' => 2,
                                    b'O' => 3,
                                    b']' | b'P' | b'_' | b'^' | b'X' => 4,
                                    _ => 0,
                                };
                                continue;
                            }
                            2 => {
                                if (0x40..=0x7e).contains(&b) {
                                    esc = 0;
                                }
                                continue;
                            }
                            3 => {
                                esc = 0;
                                continue;
                            }
                            4 => {
                                if b == 0x07 {
                                    esc = 0;
                                } else if b == 0x1b {
                                    esc = 5;
                                }
                                continue;
                            }
                            5 => {
                                esc = if b == b'\\' { 0 } else { 4 };
                                continue;
                            }
                            _ => {}
                        }
                        match b {
                            b'\r' | b'\n' => {
                                self.print("\r\n");
                                return Some(String::from_utf8_lossy(&buf).into_owned());
                            }
                            0x7f | 0x08 => {
                                let mut removed = false;
                                while let Some(last) = buf.pop() {
                                    removed = true;
                                    if last & 0xC0 != 0x80 {
                                        break;
                                    }
                                }
                                if removed && echo {
                                    self.feeder.feed(b"\x08 \x08");
                                }
                            }
                            0x03 => {
                                self.print("^C\r\n");
                                return None;
                            }
                            0x04 if buf.is_empty() => return None,
                            0x15 => {
                                if echo {
                                    let chars = String::from_utf8_lossy(&buf).chars().count();
                                    for _ in 0..chars {
                                        self.feeder.feed(b"\x08 \x08");
                                    }
                                }
                                buf.clear();
                            }
                            0x1b => esc = 1,
                            b if b >= 0x20 => {
                                buf.push(b);
                                if echo {
                                    self.feeder.feed(&[b]);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    /// Ask the user in a popup (see [super::ask]).
    async fn ask(&self, question: Question) -> Answer {
        super::ask(&self.status, &self.feeder, question).await
    }
}

/// Strip control characters (including ESC and C1 controls) from server-provided
/// text that we print locally, so it cannot drive the terminal (OSC 52, queries, ...).
fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

// --------------------------------------------------------------------------
// Host keys

fn host_label(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    }
}

fn known_hosts_file() -> PathBuf {
    data_dir().join("known_hosts")
}

/// Append one OpenSSH entry through the handle whose permissions we checked.
/// A changed key replaces the old one in a single atomic write.
fn save_host_key(path: &Path, label: &str, algorithm: &str, key: &str, replace: bool) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};

    let mut file = crate::util::private_append(path, true)?;
    if !replace {
        // A file edited by hand may lack a final newline.
        let mut last = *b"\n";
        if file.metadata()?.len() > 0 {
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
        }
        let separator = if last[0] == b'\n' { "" } else { "\n" };
        return file.write_all(format!("{separator}{label} {key}\n").as_bytes());
    }

    let mut text = String::new();
    file.rewind()?;
    file.read_to_string(&mut text)?;
    drop(file); // Close the destination before replacing it on Windows.
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let mut fields = line.split_whitespace();
        let hosts = fields.next().unwrap_or("");
        let algo = fields.next().unwrap_or("");
        if algo != algorithm || !hosts.split(',').any(|h| h == label) {
            out.push_str(line);
            continue;
        }
        // Only the confirmed label changes trust. Keep the other aliases
        // with their original key, spacing and comment.
        let aliases = hosts.split(',').filter(|h| *h != label).collect::<Vec<_>>().join(",");
        if !aliases.is_empty() {
            out.push_str(&line.replacen(hosts, &aliases, 1));
        }
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("{label} {key}\n"));
    crate::util::write_atomic(path, out.as_bytes())
}

enum HostCheck {
    Known,
    Unknown,
    Changed,
    /// An entry for this host exists but could not be parsed (unsupported key
    /// type, odd formatting): never trust silently.
    Unverifiable,
}

fn check_host(host: &str, port: u16, key: &PublicKey) -> HostCheck {
    let mut unreadable = false;
    let ours = {
        // Never read the file halfway through a replacement (see `remember_host_key`).
        let _guard = KNOWN_HOSTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        keys::check_known_hosts_path(host, port, key, known_hosts_file())
    };
    match ours {
        Ok(true) => return HostCheck::Known,
        Ok(false) => {}
        Err(keys::Error::KeyChanged { .. }) => return HostCheck::Changed,
        Err(_) => unreadable = true,
    }
    // Also trust the user's OpenSSH known_hosts.
    match keys::check_known_hosts(host, port, key) {
        Ok(true) => return HostCheck::Known,
        Ok(false) | Err(keys::Error::NoHomeDir) => {}
        Err(keys::Error::KeyChanged { .. }) => return HostCheck::Changed,
        Err(_) => unreadable = true,
    }
    if unreadable {
        HostCheck::Unverifiable
    } else {
        HostCheck::Unknown
    }
}

/// Serializes edits of our known_hosts file: connections that open at the same time
/// must never lose each other's entries (a lost entry would hide a later key change).
static KNOWN_HOSTS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Save `key` as the known key of `host:port`. With `replace`, older entries of
/// that key type are removed first (changed or unreadable keys); a new host is appended.
fn remember_host_key(host: &str, port: u16, key: &PublicKey, prompter: &Prompter, replace: bool) {
    let _guard = KNOWN_HOSTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let label = host_label(host, port);
    let result = key.to_openssh().map_err(std::io::Error::other).and_then(|entry| {
        save_host_key(&known_hosts_file(), &label, key.algorithm().as_str(), &entry, replace)
    });
    if let Err(e) = result {
        prompter.print(&format!("\x1b[33mCould not save the host key: {e}\x1b[0m\r\n"));
    }
}

async fn verify_host_key(host: &str, port: u16, key: &PublicKey, policy: HostKeyPolicy, prompter: &Prompter) -> bool {
    let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
    let algorithm = key.algorithm().as_str().to_owned();
    let label = host_label(host, port);
    let question = match check_host(host, port, key) {
        HostCheck::Known => return true,
        HostCheck::Unknown if policy == HostKeyPolicy::AcceptNew => {
            prompter.print(&format!(
                "\x1b[33mWarning: Permanently added '{label}' ({algorithm}) to the list of known hosts.\x1b[0m\r\n"
            ));
            remember_host_key(host, port, key, prompter, false);
            return true;
        }
        HostCheck::Unknown => {
            prompter.print(&format!("Unknown host key for '{label}': {algorithm} {fingerprint}\r\n"));
            Question::UnknownHostKey { host: label.clone(), algorithm, fingerprint }
        }
        HostCheck::Unverifiable => {
            prompter.print(&format!(
                "\x1b[33mThe saved host key entry for '{label}' could not be read; \
                 the server cannot be verified automatically.\x1b[0m\r\n"
            ));
            Question::UnverifiableHostKey { host: label.clone(), algorithm, fingerprint }
        }
        HostCheck::Changed => {
            prompter.print(&format!(
                "\x1b[1;31mWARNING: the host key of '{label}' has changed!\x1b[0m New {algorithm} key: {fingerprint}\r\n"
            ));
            Question::ChangedHostKey { host: label.clone(), algorithm, fingerprint }
        }
    };
    let replace = !matches!(question, Question::UnknownHostKey { .. });
    match prompter.ask(question).await {
        Answer::Always => {
            remember_host_key(host, port, key, prompter, replace);
            prompter.print("Host key accepted and saved.\r\n");
            true
        }
        Answer::Once => {
            prompter.print("Host key accepted for this connection only.\r\n");
            true
        }
        Answer::Decline => {
            prompter.print("\x1b[31mHost key verification failed: connection declined.\x1b[0m\r\n");
            false
        }
    }
}

// --------------------------------------------------------------------------
// russh client handler

/// Where agent keys come from (shown in the settings and session dialogs).
pub const AGENT_NAME: &str = if cfg!(windows) { "Pageant / OpenSSH agent" } else { "ssh-agent" };

/// X11 forwarding: the local X server, the fake MIT-MAGIC-COOKIE-1 we gave the
/// server, and the local server's real cookie (from `xauth`), if it has one.
#[derive(Clone)]
struct X11Forward {
    target: X11Target,
    cookie: [u8; 16],
    local_cookie: Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
enum Hop {
    Gateway,
    Destination,
}

struct ClientHandler {
    hop: Hop,
    protection: SshProtection,
    host: String,
    port: u16,
    policy: HostKeyPolicy,
    prompter: Arc<Prompter>,
    x11: Option<X11Forward>,
    warned_weak: bool,
}

impl client::Handler for ClientHandler {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, server_public_key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let key = server_public_key.public_key();
        if self.protection == SshProtection::RequireComposite && !composite(&key.algorithm()) {
            bail!("SSH requires an ML-DSA composite host key");
        }
        Ok(verify_host_key(&self.host, self.port, &key, self.policy, &self.prompter).await)
    }

    async fn auth_banner(&mut self, banner: &str, _session: &mut client::Session) -> Result<(), Self::Error> {
        self.prompter.print(&sanitize(banner));
        Ok(())
    }

    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &russh::Names,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // russh calls this on the initial exchange and every rekey.
        // Publish only the public algorithm names, separately for each leg.
        let kind = if Preferred::POST_QUANTUM.kex.contains(&names.kex) { "Hybrid" } else { "Classical" };
        let details = format!(
            "{kind} key exchange · {}\nHost signature · {}\nCiphers · {} / {}",
            names.kex.as_ref(), names.key.as_str(), names.client_cipher.as_ref(), names.server_cipher.as_ref()
        );
        {
            let mut status = self.prompter.status.lock();
            if !matches!(status.state, ConnState::Disconnected(_)) {
                match self.hop {
                    Hop::Gateway => status.ssh_gateway = Some(details),
                    Hop::Destination => status.ssh_destination = Some(details),
                }
            }
        }
        // Like PuTTY: say so when the server only offers weak algorithms (once per connection).
        if !self.warned_weak {
            let weak = weak_algorithms(names);
            if !weak.is_empty() {
                self.warned_weak = true;
                self.prompter.print(&format!(
                    "\x1b[33mWarning: {} only supports outdated algorithms; using {}.\x1b[0m\r\n",
                    host_label(&self.host, self.port),
                    weak.join(", ")
                ));
            }
        }
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        match self.x11.clone() {
            Some(x11) => {
                reply.accept().await;
                // into_stream() first: dropping the stream closes the channel on any error.
                let stream = channel.into_stream();
                tokio::spawn(async move {
                    let _ = x11_proxy(stream, &x11).await;
                });
            }
            None => reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await,
        }
        Ok(())
    }
}

/// Validate the fake cookie in the X11 connection setup (as OpenSSH does), then
/// forward the connection to the local X server with its real cookie, or with
/// no authentication data when it has none.
async fn x11_proxy(mut channel: russh::ChannelStream<Msg>, x11: &X11Forward) -> anyhow::Result<()> {
    use tokio::io::AsyncReadExt;
    let mut header = [0u8; 12];
    channel.read_exact(&mut header).await?;
    let big_endian = match header[0] {
        b'B' => true,
        b'l' => false,
        _ => bail!("invalid X11 connection setup"),
    };
    let read16 = |i: usize| -> usize {
        let pair = [header[i], header[i + 1]];
        (if big_endian { u16::from_be_bytes(pair) } else { u16::from_le_bytes(pair) }) as usize
    };
    let (name_len, data_len) = (read16(6), read16(8));
    let mut auth = vec![0u8; x11_pad(name_len) + x11_pad(data_len)];
    channel.read_exact(&mut auth).await?;
    let name = &auth[..name_len];
    let data = &auth[x11_pad(name_len)..x11_pad(name_len) + data_len];
    if name != b"MIT-MAGIC-COOKIE-1" || data != x11.cookie {
        bail!("X11 connection rejected: wrong authentication cookie");
    }
    let setup = x11_setup(header, big_endian, x11.local_cookie.as_deref());
    match &x11.target {
        X11Target::Tcp(addr) => {
            let tcp = TcpStream::connect(addr).await?;
            let _ = tcp.set_nodelay(true);
            x11_relay(channel, tcp, &setup).await
        }
        #[cfg(unix)]
        X11Target::Unix(paths) => {
            let mut last = None;
            for path in paths {
                match tokio::net::UnixStream::connect(path).await {
                    Ok(socket) => return x11_relay(channel, socket, &setup).await,
                    Err(e) => last = Some(e),
                }
            }
            Err(last.map_or_else(|| anyhow!("no X11 socket"), Into::into))
        }
        #[cfg(not(unix))]
        X11Target::Unix(_) => bail!("X11 Unix sockets are not supported on this platform"),
    }
}

/// X11 pads strings to four bytes.
fn x11_pad(len: usize) -> usize {
    (len + 3) & !3
}

/// The connection setup sent to the local X server: the client's header with
/// the authentication replaced by `cookie` (or removed).
fn x11_setup(mut header: [u8; 12], big_endian: bool, cookie: Option<&[u8]>) -> Vec<u8> {
    const NAME: &[u8] = b"MIT-MAGIC-COOKIE-1";
    let (name, data) = cookie.map_or((&[][..], &[][..]), |c| (NAME, c));
    let write16 = |v: usize| -> [u8; 2] {
        let v = v as u16;
        if big_endian { v.to_be_bytes() } else { v.to_le_bytes() }
    };
    header[6..8].copy_from_slice(&write16(name.len()));
    header[8..10].copy_from_slice(&write16(data.len()));
    let mut setup = header.to_vec();
    for part in [name, data] {
        setup.extend_from_slice(part);
        setup.resize(setup.len() + x11_pad(part.len()) - part.len(), 0);
    }
    setup
}

async fn x11_relay<S>(mut channel: russh::ChannelStream<Msg>, mut local: S, setup: &[u8]) -> anyhow::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    use tokio::io::AsyncWriteExt;
    local.write_all(setup).await?;
    tokio::io::copy_bidirectional(&mut channel, &mut local).await?;
    Ok(())
}

/// Where the local X server listens.
#[derive(Clone, Debug, PartialEq)]
pub enum X11Target {
    /// `host:port`
    Tcp(String),
    /// Unix sockets, tried in order (macOS and Linux).
    Unix(Vec<PathBuf>),
}

/// An X display name, parsed: `"127.0.0.1:0.0"` is TCP port 6000, screen 0. On
/// macOS and Linux, `":1"` and `"unix:1"` are the socket `/tmp/.X11-unix/X1`,
/// and a path (XQuartz: `/private/tmp/com.apple.launchd.…/org.xquartz:0`) is
/// the socket itself.
pub fn parse_x11_display(display: &str) -> Option<(X11Target, u32)> {
    let display = display.trim();
    let (host, rest) = display.rsplit_once(':')?;
    let (num, screen) = match rest.split_once('.') {
        Some((n, s)) => (n.parse::<u16>().ok()?, s.parse::<u32>().ok()?),
        None => (rest.parse::<u16>().ok()?, 0),
    };
    let port = 6000u16.checked_add(num)?;
    let unix = !cfg!(windows);
    let target = if unix && host.starts_with('/') {
        // libxcb tries the whole name first, then the name without ":N".
        X11Target::Unix(vec![PathBuf::from(format!("{host}:{num}")), PathBuf::from(host)])
    } else if unix && (host.is_empty() || host == "unix") {
        X11Target::Unix(vec![PathBuf::from(format!("/tmp/.X11-unix/X{num}"))])
    } else {
        let host = if host.is_empty() || host == "unix" { "127.0.0.1" } else { host };
        X11Target::Tcp(format!("{host}:{port}"))
    };
    Some((target, screen))
}

/// The local X server's MIT-MAGIC-COOKIE-1, from `xauth list` (macOS, Linux).
fn local_x11_cookie(display: &str) -> Option<Vec<u8>> {
    if cfg!(windows) {
        return None;
    }
    // XQuartz's xauth is not on the PATH of apps started from Finder.
    let xauth = crate::util::which("xauth")
        .or_else(|| ["/opt/X11/bin/xauth", "/usr/X11/bin/xauth"].map(PathBuf::from).into_iter().find(|p| p.is_file()))?;
    let out = std::process::Command::new(xauth).arg("list").arg(display.trim()).output().ok()?;
    parse_xauth_list(&String::from_utf8_lossy(&out.stdout))
}

/// The first MIT-MAGIC-COOKIE-1 in `xauth list` output (`display  protocol  hexkey`).
fn parse_xauth_list(text: &str) -> Option<Vec<u8>> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let (_display, protocol, key) = (parts.next()?, parts.next()?, parts.next()?);
        if protocol != "MIT-MAGIC-COOKIE-1" || key.len() % 2 != 0 {
            return None;
        }
        (0..key.len()).step_by(2).map(|i| u8::from_str_radix(key.get(i..i + 2)?, 16).ok()).collect()
    })
}

/// Every key exchange russh implements: modern first, legacy SHA-1 groups last
/// (used only when a server offers nothing better, e.g. old routers/switches).
const KEX_ORDER: &[russh::kex::Name] = &[
    russh::kex::MLKEM768X25519_SHA256,
    russh::kex::SNTRUP761X25519_SHA512,
    russh::kex::SNTRUP761X25519_SHA512_OPENSSH,
    russh::kex::MLKEM768NISTP256_SHA256,
    russh::kex::MLKEM1024NISTP384_SHA384,
    russh::kex::CURVE25519,
    russh::kex::CURVE25519_PRE_RFC_8731,
    russh::kex::ECDH_SHA2_NISTP256,
    russh::kex::ECDH_SHA2_NISTP384,
    russh::kex::ECDH_SHA2_NISTP521,
    russh::kex::DH_GEX_SHA256,
    russh::kex::DH_G18_SHA512,
    russh::kex::DH_G17_SHA512,
    russh::kex::DH_G16_SHA512,
    russh::kex::DH_G15_SHA512,
    russh::kex::DH_G14_SHA256,
    // Legacy:
    russh::kex::DH_G14_SHA1,
    russh::kex::DH_GEX_SHA1,
    russh::kex::DH_G1_SHA1,
    russh::kex::EXTENSION_SUPPORT_AS_CLIENT,
    russh::kex::EXTENSION_SUPPORT_AS_SERVER,
    russh::kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
    russh::kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER,
];

const CIPHER_ORDER: &[russh::cipher::Name] = &[
    russh::cipher::CHACHA20_POLY1305,
    russh::cipher::AES_256_GCM,
    russh::cipher::AES_128_GCM,
    russh::cipher::AES_256_CTR,
    russh::cipher::AES_192_CTR,
    russh::cipher::AES_128_CTR,
    // Legacy:
    russh::cipher::AES_256_CBC,
    russh::cipher::AES_192_CBC,
    russh::cipher::AES_128_CBC,
    russh::cipher::TRIPLE_DES_CBC,
];

const MAC_ORDER: &[russh::mac::Name] = &[
    russh::mac::HMAC_SHA512_ETM,
    russh::mac::HMAC_SHA256_ETM,
    russh::mac::HMAC_SHA512,
    russh::mac::HMAC_SHA256,
    // Legacy:
    russh::mac::HMAC_SHA1_ETM,
    russh::mac::HMAC_SHA1,
];

fn composite(key: &keys::Algorithm) -> bool {
    matches!(key, keys::Algorithm::MlDsa44Ed25519 | keys::Algorithm::MlDsa87P384)
}

fn preferences(mode: SshProtection, compression: bool) -> Preferred {
    let mut preferred = if mode == SshProtection::PreferHybrid {
        // Keep legacy servers usable only when fallback is permitted.
        let mut key = Preferred::DEFAULT.key.to_vec();
        if !key.contains(&keys::Algorithm::Dsa) {
            key.push(keys::Algorithm::Dsa);
        }
        Preferred {
            kex: Cow::Borrowed(KEX_ORDER),
            key: Cow::Owned(key),
            cipher: Cow::Borrowed(CIPHER_ORDER),
            mac: Cow::Borrowed(MAC_ORDER),
            ..Preferred::default()
        }
    } else {
        // Restrict the proposal itself, before host trust and authentication.
        // POST_QUANTUM retains the SSH negotiation extension markers.
        let mut strict = Preferred::POST_QUANTUM;
        strict.cipher = Cow::Borrowed(&[russh::cipher::CHACHA20_POLY1305, russh::cipher::AES_256_GCM]);
        strict.key.to_mut().retain(|key| match mode {
            SshProtection::RequireComposite => composite(key),
            _ => !matches!(key, keys::Algorithm::Dsa | keys::Algorithm::Rsa { hash: None }),
        });
        strict
    };
    if compression {
        preferred.compression = Cow::Borrowed(&[
            russh::compression::ZLIB_LEGACY,
            russh::compression::ZLIB,
            russh::compression::NONE,
        ]);
    }
    preferred
}

/// Human-readable list of weak algorithms in a negotiated set (empty if all are fine).
fn weak_algorithms(names: &russh::Names) -> Vec<String> {
    let mut weak = Vec::new();
    let kex = names.kex.as_ref();
    if kex.ends_with("-sha1") {
        weak.push(format!("key exchange {kex}"));
    }
    for cipher in [names.client_cipher.as_ref(), names.server_cipher.as_ref()] {
        if (cipher.ends_with("-cbc")) && !weak.iter().any(|w| w.contains(cipher)) {
            weak.push(format!("cipher {cipher}"));
        }
    }
    let aead = |c: &str| c.contains("gcm") || c.contains("chacha20");
    for (cipher, mac) in [
        (names.client_cipher.as_ref(), names.client_mac.as_ref()),
        (names.server_cipher.as_ref(), names.server_mac.as_ref()),
    ] {
        if !aead(cipher) && mac.starts_with("hmac-sha1") && !weak.iter().any(|w| w.contains(mac)) {
            weak.push(format!("MAC {mac}"));
        }
    }
    match &names.key {
        keys::Algorithm::Dsa => weak.push("host key ssh-dss".into()),
        keys::Algorithm::Rsa { hash: None } => weak.push("host key signature ssh-rsa (SHA-1)".into()),
        _ => {}
    }
    weak
}

fn client_config(opts: &SshOptions) -> Arc<client::Config> {
    let preferred = preferences(opts.protection, opts.params.compression);
    Arc::new(client::Config {
        // russh replenishes channel credit below half the receive window.
        // Leave a round trip of data in flight while the adjustment travels.
        window_size: 8 * 1024 * 1024,
        keepalive_interval: (opts.keepalive_secs > 0).then(|| Duration::from_secs(opts.keepalive_secs)),
        keepalive_max: 3,
        preferred,
        nodelay: true,
        ..Default::default()
    })
}

async fn tcp_connect(host: &str, port: u16, timeout_secs: u64) -> anyhow::Result<TcpStream> {
    let stream = tokio::time::timeout(Duration::from_secs(timeout_secs), TcpStream::connect((host, port)))
        .await
        .map_err(|_| anyhow!("Network error: connection to {host}:{port} timed out"))?
        .map_err(|e| anyhow!("Network error: {e}"))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

async fn handshake<S>(
    stream: S,
    hop: Hop,
    host: &str,
    port: u16,
    opts: &SshOptions,
    prompter: &Arc<Prompter>,
    x11: Option<X11Forward>,
) -> anyhow::Result<Handle<ClientHandler>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let handler = ClientHandler {
        hop,
        protection: opts.protection,
        host: host.to_owned(),
        port,
        policy: opts.host_key_policy,
        prompter: prompter.clone(),
        x11,
        warned_weak: false,
    };
    // Generous bound (sshd's LoginGraceTime is 120 s); closing the tab cancels earlier.
    let fut = client::connect_stream(client_config(opts), stream, handler);
    match tokio::time::timeout(Duration::from_secs(180), fut).await {
        Err(_) => bail!("SSH handshake with {host}:{port} timed out"),
        Ok(Err(e)) => {
            use russh::{AlgorithmKind, Error};
            let requirement = match e.downcast_ref::<Error>() {
                Some(Error::UnknownKey) => bail!("Host key verification failed for {}", host_label(host, port)),
                Some(Error::NoCommonAlgo { kind, .. }) if opts.protection != SshProtection::PreferHybrid => match kind {
                    AlgorithmKind::Kex => Some("a hybrid key exchange"),
                    AlgorithmKind::Key if opts.protection == SshProtection::RequireComposite => Some("an ML-DSA composite host key"),
                    AlgorithmKind::Key => Some("a compatible host signature"),
                    AlgorithmKind::Cipher => Some("a 256-bit AEAD cipher"),
                    _ => None,
                },
                _ => None,
            };
            if let Some(need) = requirement {
                bail!("SSH connection to {host}:{port} refused. This SSH policy requires {need}.");
            }
            Err(e.context(format!("SSH connection to {host}:{port} failed")))
        }
        Ok(Ok(handle)) => Ok(handle),
    }
}

/// Disconnects the SSH connection when dropped (also when the session task is
/// cancelled), so helper tasks holding the handle cannot keep it alive.
struct DisconnectOnDrop(Arc<Handle<ClientHandler>>);

impl Drop for DisconnectOnDrop {
    fn drop(&mut self) {
        let handle = self.0.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            });
        }
    }
}

// --------------------------------------------------------------------------
// Authentication

fn allows(methods: &Option<MethodSet>, kind: MethodKind) -> bool {
    methods.as_ref().is_none_or(|m| m.contains(&kind))
}

fn update_methods(result: &AuthResult, methods: &mut Option<MethodSet>) {
    if let AuthResult::Failure { remaining_methods, .. } = result {
        *methods = Some(remaining_methods.clone());
    }
}

fn expand_tilde(path: &str) -> PathBuf {
    let path = path.trim().trim_matches('"');
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"))
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}

async fn load_key_interactive(path: &str, prompter: &Prompter) -> Option<anyhow::Result<PrivateKey>> {
    let path = expand_tilde(path);
    if !path.is_file() {
        return Some(Err(anyhow!("file not found")));
    }
    match keys::load_secret_key(&path, None) {
        Ok(key) => return Some(Ok(key)),
        Err(keys::Error::KeyIsEncrypted) => {}
        Err(e) => return Some(Err(e.into())),
    }
    for _ in 0..3 {
        prompter.print(&format!("Passphrase for key \"{}\": ", path.display()));
        let pass = prompter.read_line(false).await?;
        match keys::load_secret_key(&path, Some(&pass)) {
            Ok(key) => return Some(Ok(key)),
            Err(_) => prompter.print("Wrong passphrase.\r\n"),
        }
    }
    Some(Err(anyhow!("wrong passphrase")))
}

async fn rsa_hash(handle: &Handle<ClientHandler>, algorithm: &keys::Algorithm) -> Option<HashAlg> {
    if !matches!(algorithm, keys::Algorithm::Rsa { .. }) {
        return None;
    }
    match handle.best_supported_rsa_hash().await {
        Ok(Some(hash)) => hash,
        Ok(None) => None,
        Err(_) => Some(HashAlg::Sha256),
    }
}

async fn try_key(handle: &mut Handle<ClientHandler>, user: &str, key: PrivateKey) -> anyhow::Result<AuthResult> {
    let hash = rsa_hash(handle, &key.algorithm()).await;
    Ok(handle
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
        .await?)
}

async fn try_agent_client<S>(
    handle: &mut Handle<ClientHandler>,
    user: &str,
    mut agent: keys::agent::client::AgentClient<S>,
    methods: &mut Option<MethodSet>,
) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let Ok(identities) = agent.request_identities().await else {
        return false;
    };
    for identity in identities.into_iter().take(5) {
        let keys::agent::AgentIdentity::PublicKey { key, .. } = identity else {
            continue;
        };
        if !allows(methods, MethodKind::PublicKey) {
            break;
        }
        let hash = rsa_hash(handle, &key.algorithm()).await;
        match handle.authenticate_publickey_with(user, key, hash, &mut agent).await {
            Ok(AuthResult::Success) => return true,
            Ok(result) => update_methods(&result, methods),
            Err(_) => continue,
        }
    }
    false
}

async fn try_agent(handle: &mut Handle<ClientHandler>, user: &str, methods: &mut Option<MethodSet>) -> bool {
    #[cfg(windows)]
    {
        if let Ok(agent) =
            keys::agent::client::AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await
            && try_agent_client(handle, user, agent, methods).await
        {
            return true;
        }
        if let Ok(agent) = keys::agent::client::AgentClient::connect_pageant().await
            && try_agent_client(handle, user, agent, methods).await
        {
            return true;
        }
    }
    #[cfg(unix)]
    {
        if let Ok(agent) = keys::agent::client::AgentClient::connect_env().await
            && try_agent_client(handle, user, agent, methods).await
        {
            return true;
        }
    }
    false
}

struct KbdOutcome {
    success: bool,
    typed_password: Option<String>,
    used_saved: bool,
    remaining: Option<MethodSet>,
}

/// One keyboard-interactive exchange. `saved` is offered (once) to a single
/// password prompt and consumed if used.
async fn try_keyboard_interactive(
    handle: &mut Handle<ClientHandler>,
    user: &str,
    saved: &mut Option<String>,
    prompter: &Prompter,
) -> anyhow::Result<KbdOutcome> {
    let mut response = handle
        .authenticate_keyboard_interactive_start(user, None::<String>)
        .await?;
    let mut outcome = KbdOutcome {
        success: false,
        typed_password: None,
        used_saved: false,
        remaining: None,
    };
    for _ in 0..20 {
        match response {
            KeyboardInteractiveAuthResponse::Success => {
                outcome.success = true;
                return Ok(outcome);
            }
            KeyboardInteractiveAuthResponse::Failure { remaining_methods, .. } => {
                outcome.remaining = Some(remaining_methods);
                return Ok(outcome);
            }
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                let name = sanitize(name.trim());
                let instructions = sanitize(instructions.trim());
                if !name.is_empty() {
                    prompter.print(&format!("{name}\r\n"));
                }
                if !instructions.is_empty() {
                    prompter.print(&format!("{instructions}\r\n"));
                }
                let single = prompts.len() == 1;
                let mut answers = Vec::with_capacity(prompts.len());
                for p in &prompts {
                    let is_password = !p.echo && p.prompt.to_ascii_lowercase().contains("password");
                    if single && is_password && let Some(pw) = saved.take() {
                        outcome.used_saved = true;
                        answers.push(pw);
                        continue;
                    }
                    prompter.print(&sanitize(&p.prompt));
                    let answer = prompter
                        .read_line(p.echo)
                        .await
                        .ok_or_else(|| anyhow!("Authentication cancelled"))?;
                    if is_password {
                        outcome.typed_password = Some(answer.clone());
                    }
                    answers.push(answer);
                }
                response = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await?;
            }
        }
    }
    Ok(outcome)
}

async fn maybe_save_password(
    policy: PasswordPolicy,
    cred_key: &str,
    target: &str,
    password: &str,
    prompter: &Prompter,
) {
    if password.is_empty() {
        return;
    }
    let save = match policy {
        PasswordPolicy::Never => false,
        PasswordPolicy::Always => true,
        PasswordPolicy::Ask => {
            let question = Question::SaveSecret { what: "password".into(), target: target.to_owned() };
            prompter.ask(question).await == Answer::Always
        }
    };
    if save && let Err(e) = secrets::set_password(cred_key, password) {
        prompter.print(&format!("\x1b[33mCould not save password: {e}\x1b[0m\r\n"));
    }
}

struct AuthTarget<'a> {
    user: &'a str,
    host: &'a str,
    port: u16,
    key_path: &'a str,
}

fn is_partial(result: &AuthResult) -> bool {
    matches!(result, AuthResult::Failure { partial_success: true, .. })
}

/// Authenticate, trying methods in OpenSSH order. Supports multi-factor
/// servers (partial success) and returns a description of the methods used.
async fn authenticate(
    handle: &mut Handle<ClientHandler>,
    target: AuthTarget<'_>,
    opts: &SshOptions,
    prompter: &Prompter,
) -> anyhow::Result<String> {
    let AuthTarget {
        user,
        host,
        port,
        key_path,
    } = target;
    let cred_key = secrets::credential_key("ssh", user, host, port);
    let save_target = format!("{user}@{}", host_label(host, port));
    let mut methods: Option<MethodSet> = None;
    // Factors already accepted on a multi-factor server.
    let mut steps: Vec<&'static str> = Vec::new();
    let done = |steps: &Vec<&'static str>, last: &'static str| -> String {
        let mut all = steps.clone();
        all.push(last);
        all.join(" + ")
    };

    let result = handle.authenticate_none(user).await?;
    if result.success() {
        return Ok("none".into());
    }
    update_methods(&result, &mut methods);

    if !key_path.trim().is_empty() && allows(&methods, MethodKind::PublicKey) {
        match load_key_interactive(key_path, prompter).await {
            Some(Ok(key)) => {
                let comment = key.comment().as_str_lossy().trim().to_owned();
                let label = if comment.is_empty() {
                    expand_tilde(key_path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                } else {
                    comment
                };
                prompter.print(&format!("Authenticating with public key \"{}\"\r\n", sanitize(&label)));
                let result = try_key(handle, user, key).await?;
                if result.success() {
                    return Ok(done(&steps, "public key"));
                }
                update_methods(&result, &mut methods);
                if is_partial(&result) {
                    steps.push("public key");
                    prompter.print("Key accepted; further authentication required.\r\n");
                } else {
                    prompter.print("\x1b[33mServer refused our key.\x1b[0m\r\n");
                }
            }
            Some(Err(e)) => prompter.print(&format!(
                "\x1b[33mUnable to use key file \"{}\": {e}\x1b[0m\r\n",
                key_path.trim()
            )),
            None => bail!("Authentication cancelled"),
        }
    }

    if opts.use_agent
        && !steps.contains(&"public key")
        && allows(&methods, MethodKind::PublicKey)
        && try_agent(handle, user, &mut methods).await
    {
        return Ok(done(&steps, "SSH agent"));
    }

    if opts.try_default_keys
        && key_path.trim().is_empty()
        && !steps.contains(&"public key")
        && allows(&methods, MethodKind::PublicKey)
        && let Some(home) = dirs::home_dir()
    {
        for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
            let path = home.join(".ssh").join(name);
            if !path.is_file() || !allows(&methods, MethodKind::PublicKey) {
                continue;
            }
            if let Ok(key) = keys::load_secret_key(&path, None) {
                let result = try_key(handle, user, key).await?;
                if result.success() {
                    return Ok(done(&steps, "public key"));
                }
                update_methods(&result, &mut methods);
                if is_partial(&result) {
                    steps.push("public key");
                    break;
                }
            }
        }
    }

    let mut saved = secrets::get_password(&cred_key);

    if allows(&methods, MethodKind::Password) {
        let mut password_done = false;
        if let Some(pw) = saved.take() {
            let result = handle.authenticate_password(user, pw).await?;
            if result.success() {
                return Ok(done(&steps, "saved password"));
            }
            update_methods(&result, &mut methods);
            if is_partial(&result) {
                steps.push("saved password");
                password_done = true;
            } else {
                prompter.print("\x1b[33mThe saved password was rejected and has been forgotten.\x1b[0m\r\n");
                secrets::delete_password(&cred_key);
            }
        }
        for _ in 0..3 {
            if password_done || !allows(&methods, MethodKind::Password) {
                break;
            }
            prompter.print(&format!("{user}@{host}'s password: "));
            let password = prompter
                .read_line(false)
                .await
                .ok_or_else(|| anyhow!("Authentication cancelled"))?;
            let result = handle.authenticate_password(user, password.clone()).await?;
            if result.success() {
                maybe_save_password(opts.password_policy, &cred_key, &save_target, &password, prompter).await;
                return Ok(done(&steps, "password"));
            }
            update_methods(&result, &mut methods);
            if is_partial(&result) {
                steps.push("password");
                prompter.print("Password accepted; further authentication required.\r\n");
                maybe_save_password(opts.password_policy, &cred_key, &save_target, &password, prompter).await;
                break;
            }
            prompter.print("Access denied\r\n");
        }
    }

    for attempt in 0..3 {
        if !allows(&methods, MethodKind::KeyboardInteractive) {
            break;
        }
        // A password that already counted as a factor must not be replayed as the OTP.
        if steps.iter().any(|s| s.contains("password")) {
            saved = None;
        }
        let outcome = try_keyboard_interactive(handle, user, &mut saved, prompter).await?;
        if outcome.success {
            if let Some(typed) = outcome.typed_password.filter(|p| !p.is_empty()) {
                maybe_save_password(opts.password_policy, &cred_key, &save_target, &typed, prompter).await;
            }
            return Ok(done(&steps, "keyboard-interactive"));
        }
        if outcome.used_saved {
            prompter.print("\x1b[33mThe saved password was rejected and has been forgotten.\x1b[0m\r\n");
            secrets::delete_password(&cred_key);
        }
        if let Some(remaining) = outcome.remaining {
            methods = Some(remaining);
        }
        if attempt < 2 && allows(&methods, MethodKind::KeyboardInteractive) {
            prompter.print("Access denied\r\n");
        }
    }

    bail!("Authentication failed: no more authentication methods to try")
}

// --------------------------------------------------------------------------
// Session

pub fn spawn(
    opts: SshOptions,
    size: Arc<parking_lot::Mutex<WindowSize>>,
    feeder: Feeder,
    status: SharedStatus,
) -> UnboundedSender<BackendCmd> {
    let (tx, rx) = unbounded_channel();
    // The UI owns the only sender; once it is dropped (tab closed or session
    // restarted) the whole connection attempt is cancelled, whatever phase it is in.
    let weak = tx.downgrade();
    let prompter = Arc::new(Prompter::new(feeder.clone(), rx, size, status.clone()));
    runtime().spawn(async move {
        let abandoned = async move {
            while weak.strong_count() > 0 {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        };
        let reason = tokio::select! {
            result = run(opts, prompter, status.clone(), feeder.clone()) => match result {
                Ok(reason) => reason,
                Err(e) => format!("{e:#}"),
            },
            _ = abandoned => String::new(),
        };
        finish(&feeder, &status, &reason);
    });
    tx
}

/// Wait for the reply to a `want_reply` channel request, buffering any data
/// that arrives in the meantime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Success,
    Failure,
    /// No answer in time: some embedded servers never acknowledge requests.
    Timeout,
    Closed,
}

async fn wait_reply(channel: &mut Channel<Msg>, pending: &mut Vec<Vec<u8>>, timeout: Duration) -> Reply {
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => return Reply::Timeout,
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Success) => return Reply::Success,
                Some(ChannelMsg::Failure) => return Reply::Failure,
                Some(ChannelMsg::Data { data }) => pending.push(data.to_vec()),
                Some(ChannelMsg::ExtendedData { data, .. }) => pending.push(data.to_vec()),
                Some(ChannelMsg::Close) | Some(ChannelMsg::Eof) | None => return Reply::Closed,
                Some(_) => {}
            }
        }
    }
}

fn is_connected(status: &SharedStatus) -> bool {
    matches!(status.lock().state, ConnState::Connected)
}

async fn start_sftp(handle: Arc<Handle<ClientHandler>>, status: SharedStatus) -> anyhow::Result<()> {
    let open = || async {
        let channel = handle.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        anyhow::Ok(channel.into_stream())
    };
    // A second channel (optional) lists folders with owner/group names.
    let (fs, home) = crate::fs::sftp::SftpFs::connect(open().await?, open().await.ok()).await?;
    // The session may have ended while SFTP was starting.
    status.lock().publish_fs(Arc::new(fs), home);
    Ok(())
}

async fn start_forward(
    handle: Arc<Handle<ClientHandler>>,
    forward: PortForward,
    prompter: &Prompter,
    status: &SharedStatus,
    mut shutdown: watch::Receiver<bool>,
) {
    let bind = format!("{}:{}", forward.bind_address.trim(), forward.local_port);
    let target = format!("{}:{}", forward.remote_host.trim(), forward.remote_port);
    let listener = match TcpListener::bind(&bind).await {
        Ok(l) => l,
        Err(e) => {
            prompter.print(&format!("\x1b[33mPort forwarding {bind} -> {target} failed: {e}\x1b[0m\r\n"));
            return;
        }
    };
    status.lock().forwards.push(format!("{bind} → {target}"));
    let remote_host = forward.remote_host.trim().to_owned();
    let remote_port = forward.remote_port as u32;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                accepted = listener.accept() => {
                    let (mut socket, peer) = match accepted {
                        Ok(a) => a,
                        Err(_) => {
                            // e.g. out of sockets: back off instead of spinning.
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    };
                    if handle.is_closed() {
                        break;
                    }
                    let handle = handle.clone();
                    let remote_host = remote_host.clone();
                    tokio::spawn(async move {
                        let _ = socket.set_nodelay(true);
                        if let Ok(channel) = handle
                            .channel_open_direct_tcpip(remote_host, remote_port, peer.ip().to_string(), peer.port() as u32)
                            .await
                        {
                            let mut stream = channel.into_stream();
                            let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
                        }
                    });
                }
            }
        }
    });
}

/// Runs remote monitoring whenever it is wanted (toggled from the UI) for the
/// lifetime of the shell session; aborted when the session ends.
async fn monitor_supervisor(
    handle: Arc<Handle<ClientHandler>>,
    status: SharedStatus,
    mut wanted: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        while !*wanted.borrow_and_update() {
            if wanted.changed().await.is_err() {
                return;
            }
        }
        if status.lock().state != ConnState::Connected {
            return;
        }
        let stopped_by_user = monitor_task(&handle, &status, &mut wanted).await;
        status.lock().monitor = None;
        if !stopped_by_user {
            // The script failed or ended on its own: retry only when the user
            // switches monitoring off and on again.
            loop {
                if wanted.changed().await.is_err() {
                    return;
                }
                if !*wanted.borrow_and_update() {
                    break;
                }
            }
        }
    }
}

/// Stream stats from the monitoring script until it ends (returns false) or
/// monitoring is switched off (returns true).
async fn monitor_task(
    handle: &Handle<ClientHandler>,
    status: &SharedStatus,
    wanted: &mut tokio::sync::watch::Receiver<bool>,
) -> bool {
    let Ok(mut channel) = handle.channel_open_session().await else {
        return false;
    };
    if channel.exec(true, SCRIPT).await.is_err() {
        let _ = channel.close().await;
        return false;
    }
    let mut parser = MonitorParser::default();
    let stopped_by_user = loop {
        tokio::select! {
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Data { data }) => {
                    if let Some(stats) = parser.feed(&data, Instant::now()) {
                        let mut s = status.lock();
                        if s.state != ConnState::Connected {
                            break false;
                        }
                        s.monitor = Some(stats);
                    }
                }
                Some(ChannelMsg::Failure | ChannelMsg::Eof | ChannelMsg::Close | ChannelMsg::ExitStatus { .. })
                | None => break false,
                Some(_) => {}
            },
            changed = wanted.changed() => {
                if changed.is_err() || !*wanted.borrow_and_update() {
                    break true;
                }
            }
        }
    };
    // Closing the channel stops the remote script.
    let _ = channel.close().await;
    stopped_by_user
}

async fn read_username(prompter: &Prompter) -> anyhow::Result<String> {
    for _ in 0..3 {
        prompter.print("login as: ");
        let user = prompter
            .read_line(true)
            .await
            .ok_or_else(|| anyhow!("Authentication cancelled"))?;
        let user = user.trim().to_owned();
        if !user.is_empty() {
            return Ok(user);
        }
    }
    bail!("No user name given")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn run(opts: SshOptions, prompter: Arc<Prompter>, status: SharedStatus, feeder: Feeder) -> anyhow::Result<String> {
    let p = opts.params.clone();
    let host = p.host.trim().to_owned();
    let port = p.port;
    let mut user = p.username.trim().to_owned();

    let x11 = match parse_x11_display(&opts.x11_display) {
        Some((target, _)) if p.x11_forwarding => {
            let display = opts.x11_display.clone();
            let local_cookie = tokio::task::spawn_blocking(move || local_x11_cookie(&display)).await.ok().flatten();
            Some(X11Forward { target, cookie: *uuid::Uuid::new_v4().as_bytes(), local_cookie })
        }
        _ => None,
    };

    // Guards disconnect on every exit path, including cancellation.
    let mut _gateway_guard: Option<DisconnectOnDrop> = None;
    let mut handle = if p.use_jump_host {
        let jhost = p.jump.host.trim().to_owned();
        let jport = p.jump.port;
        prompter.print(&format!("\x1b[2mConnecting to SSH gateway {jhost}:{jport} ...\x1b[0m\r\n"));
        let tcp = tcp_connect(&jhost, jport, opts.connect_timeout_secs).await?;
        let mut gw = handshake(tcp, Hop::Gateway, &jhost, jport, &opts, &prompter, None).await?;
        let mut juser = p.jump.username.trim().to_owned();
        if juser.is_empty() {
            juser = if user.is_empty() { read_username(&prompter).await? } else { user.clone() };
        }
        let jkey = if p.jump.private_key.trim().is_empty() {
            p.private_key.clone()
        } else {
            p.jump.private_key.clone()
        };
        authenticate(
            &mut gw,
            AuthTarget {
                user: &juser,
                host: &jhost,
                port: jport,
                key_path: &jkey,
            },
            &opts,
            &prompter,
        )
        .await
        .context("SSH gateway")?;
        let gw = Arc::new(gw);
        _gateway_guard = Some(DisconnectOnDrop(gw.clone()));
        prompter.print(&format!("\x1b[2mConnecting to {host}:{port} through the gateway ...\x1b[0m\r\n"));
        let channel = gw
            .channel_open_direct_tcpip(host.clone(), port as u32, "127.0.0.1", 0)
            .await
            .map_err(|e| anyhow!("The SSH gateway could not reach {host}:{port}: {e}"))?;
        handshake(channel.into_stream(), Hop::Destination, &host, port, &opts, &prompter, x11.clone()).await?
    } else {
        prompter.print(&format!("\x1b[2mConnecting to {host}:{port} ...\x1b[0m\r\n"));
        let tcp = tcp_connect(&host, port, opts.connect_timeout_secs).await?;
        handshake(tcp, Hop::Destination, &host, port, &opts, &prompter, x11.clone()).await?
    };
    let via_gateway = _gateway_guard.is_some();

    if user.is_empty() {
        user = read_username(&prompter).await?;
    }
    let auth_method = authenticate(
        &mut handle,
        AuthTarget {
            user: &user,
            host: &host,
            port,
            key_path: &p.private_key,
        },
        &opts,
        &prompter,
    )
    .await?;
    set_connected(&status);
    let handle = Arc::new(handle);
    let _guard = DisconnectOnDrop(handle.clone());
    // Dropping the sender (on any exit path) stops the port-forward listeners.
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);

    if opts.sftp {
        let h = handle.clone();
        let st = status.clone();
        let pr = prompter.clone();
        tokio::spawn(async move {
            if let Err(e) = start_sftp(h, st.clone()).await && is_connected(&st) {
                pr.print(&format!("\x1b[33mSFTP browser unavailable: {e:#}\x1b[0m\r\n"));
            }
        });
    }
    for forward in p.forwards.iter().filter(|f| f.enabled) {
        start_forward(handle.clone(), forward.clone(), &prompter, &status, shutdown_rx.clone()).await;
    }

    if opts.open_shell {
        let ctx = ShellContext {
            opts: &opts,
            handle: &handle,
            prompter: &prompter,
            status: &status,
            feeder: &feeder,
            user: &user,
            host: &host,
            auth_method: &auth_method,
            via_gateway,
            x11_cookie: x11.as_ref().map(|x| x.cookie),
        };
        shell_session(ctx).await
    } else {
        prompter.print(&format!(
            "\x1b[1;32mSFTP session to {user}@{host} established ({auth_method}).\x1b[0m\r\n"
        ));
        let mut rx = prompter.rx.lock().await;
        loop {
            tokio::select! {
                cmd = rx.recv() => match cmd {
                    Some(BackendCmd::Close) | None => break Ok(String::new()),
                    _ => {}
                },
                _ = tokio::time::sleep(Duration::from_secs(1)) => {
                    if handle.is_closed() {
                        break Ok("Connection closed".to_owned());
                    }
                }
            }
        }
    }
}

struct ShellContext<'a> {
    opts: &'a SshOptions,
    handle: &'a Arc<Handle<ClientHandler>>,
    prompter: &'a Arc<Prompter>,
    status: &'a SharedStatus,
    feeder: &'a Feeder,
    user: &'a str,
    host: &'a str,
    auth_method: &'a str,
    via_gateway: bool,
    x11_cookie: Option<[u8; 16]>,
}

async fn shell_session(ctx: ShellContext<'_>) -> anyhow::Result<String> {
    let ShellContext {
        opts,
        handle,
        prompter,
        status,
        feeder,
        user,
        host,
        auth_method,
        via_gateway,
        x11_cookie,
    } = ctx;
    let p = &opts.params;
    let mut channel = handle.channel_open_session().await?;
    let mut pending: Vec<Vec<u8>> = Vec::new();

    let x11_ok = match (x11_cookie, parse_x11_display(&opts.x11_display)) {
        (Some(cookie), Some((_, screen))) => {
            channel
                .request_x11(true, false, "MIT-MAGIC-COOKIE-1", hex(&cookie), screen)
                .await?;
            wait_reply(&mut channel, &mut pending, Duration::from_secs(5)).await == Reply::Success
        }
        _ => false,
    };

    let (cols, rows, pw, ph) = prompter.current_size();
    let verase = if opts.backspace_ctrl_h { 8 } else { 127 };
    channel
        .request_pty(
            true,
            &opts.term_type,
            cols.max(2),
            rows.max(1),
            pw,
            ph,
            &[(Pty::VERASE, verase), (Pty::IUTF8, 1)],
        )
        .await?;
    let pty_reply = wait_reply(&mut channel, &mut pending, Duration::from_secs(5)).await;
    if pty_reply == Reply::Closed {
        bail!("The server closed the session while allocating a terminal");
    }
    let pty_ok = pty_reply != Reply::Failure;

    let command = p.remote_command.trim();
    if command.is_empty() {
        channel.request_shell(true).await?;
    } else {
        channel.exec(true, command).await?;
    }
    match wait_reply(&mut channel, &mut pending, Duration::from_secs(8)).await {
        Reply::Success | Reply::Timeout => {}
        Reply::Failure => bail!("The server refused to start a shell"),
        Reply::Closed => bail!("The server closed the session instead of starting a shell"),
    }

    let route = if via_gateway { "SSH via jump host" } else { "SSH" };
    let login = if auth_method == "none" { String::new() } else { format!(", {auth_method}") };
    let x11 = if x11_ok {
        feature(true, &format!("X11 → {}", opts.x11_display))
    } else if x11_cookie.is_some() {
        "\x1b[33m● X11 refused by server\x1b[0m".to_owned()
    } else {
        feature(false, "X11")
    };
    let mut lines = vec![
        format!("\x1b[1m{user}@{host}\x1b[0m\x1b[2m  ·  {route}{login}\x1b[0m"),
        [feature(p.compression, "compression"), feature(opts.sftp, "file browser"), x11].join("   "),
    ];
    if !pty_ok {
        lines.push("\x1b[33mThe server did not allocate a terminal (PTY)\x1b[0m".to_owned());
    }
    feeder.print(&format!("\r\n{}\r\n", session_header(&lines)));
    for chunk in pending {
        feeder.feed(&chunk);
    }

    let wanted = {
        let s = status.lock();
        s.monitoring.send_replace(opts.monitoring);
        s.monitoring.subscribe()
    };
    let monitor = tokio::spawn(monitor_supervisor(handle.clone(), status.clone(), wanted));

    // Reading and writing run independently: a blocked write (remote window
    // full) must never stop us from draining incoming data, or both sides stall.
    let (mut reader, writer) = channel.split();
    let (wtx, mut wrx) = unbounded_channel::<BackendCmd>();
    let writer_task = tokio::spawn(async move {
        while let Some(cmd) = wrx.recv().await {
            match cmd {
                BackendCmd::Input(bytes) => {
                    if writer.data_bytes(bytes).await.is_err() {
                        break;
                    }
                }
                BackendCmd::Resize {
                    cols,
                    rows,
                    pixel_width,
                    pixel_height,
                } => {
                    let _ = writer
                        .window_change(cols.into(), rows.into(), pixel_width.into(), pixel_height.into())
                        .await;
                }
                BackendCmd::Close => break,
            }
        }
    });

    let mut rx = prompter.rx.lock().await;
    // Apply any resize that happened while authenticating.
    let (c2, r2, pw2, ph2) = prompter.current_size();
    if (c2, r2, pw2, ph2) != (cols, rows, pw, ph) {
        let _ = wtx.send(BackendCmd::Resize {
            cols: c2 as u16,
            rows: r2 as u16,
            pixel_width: pw2 as u16,
            pixel_height: ph2 as u16,
        });
    }
    let mut exit_status: Option<u32> = None;
    let mut exit_signal: Option<String> = None;
    let mut user_closed = false;
    loop {
        tokio::select! {
            msg = reader.wait() => match msg {
                Some(ChannelMsg::Data { data }) => feeder.feed(&data),
                Some(ChannelMsg::ExtendedData { data, .. }) => feeder.feed(&data),
                Some(ChannelMsg::ExitStatus { exit_status: code }) => exit_status = Some(code),
                Some(ChannelMsg::ExitSignal { signal_name, .. }) => exit_signal = Some(format!("{signal_name:?}")),
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
            cmd = rx.recv() => match cmd {
                Some(BackendCmd::Close) | None => {
                    user_closed = true;
                    break;
                }
                Some(cmd) => {
                    let _ = wtx.send(cmd);
                }
            }
        }
    }
    drop(rx);
    writer_task.abort();
    monitor.abort();
    let reason = if user_closed {
        String::new()
    } else if let Some(sig) = exit_signal {
        format!("Remote process was killed by signal {sig}")
    } else {
        match exit_status {
            Some(0) => String::new(),
            Some(code) => format!("Remote command exited with status {code}"),
            None if handle.is_closed() => "Remote side unexpectedly closed network connection".to_owned(),
            None => String::new(),
        }
    };
    Ok(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_display_parsing() {
        let tcp = |addr: &str, screen| Some((X11Target::Tcp(addr.into()), screen));
        assert_eq!(parse_x11_display("127.0.0.1:0.0"), tcp("127.0.0.1:6000", 0));
        assert_eq!(parse_x11_display("localhost:10"), tcp("localhost:6010", 0));
        assert_eq!(parse_x11_display("nonsense"), None);
        assert_eq!(parse_x11_display(":65000"), None);
        if cfg!(windows) {
            assert_eq!(parse_x11_display(":1.2"), tcp("127.0.0.1:6001", 2));
        } else {
            let unix = |paths: &[&str], screen| Some((X11Target::Unix(paths.iter().map(PathBuf::from).collect()), screen));
            assert_eq!(parse_x11_display(":1.2"), unix(&["/tmp/.X11-unix/X1"], 2));
            assert_eq!(parse_x11_display("unix:0"), unix(&["/tmp/.X11-unix/X0"], 0));
            assert_eq!(
                parse_x11_display("/private/tmp/com.apple.launchd.Ab1/org.xquartz:0"),
                unix(&["/private/tmp/com.apple.launchd.Ab1/org.xquartz:0", "/private/tmp/com.apple.launchd.Ab1/org.xquartz"], 0)
            );
        }
    }

    #[test]
    fn x11_setup_swaps_the_cookie() {
        let header = *b"l\0\x0b\0\0\0\x12\0\x10\0\0\0";
        let setup = x11_setup(header, false, Some(&[0xaa; 16]));
        assert_eq!(&setup[6..10], &[18, 0, 16, 0]);
        assert_eq!(&setup[12..30], b"MIT-MAGIC-COOKIE-1");
        assert_eq!(&setup[30..32], &[0, 0], "name padded to 20 bytes");
        assert_eq!(&setup[32..], &[0xaa; 16]);
        let setup = x11_setup(*b"B\0\0\x0b\0\0\0\x12\0\x10\0\0", true, None);
        assert_eq!(setup.len(), 12);
        assert_eq!(&setup[6..10], &[0; 4]);
        let cookie = parse_xauth_list("host/unix:0  MIT-MAGIC-COOKIE-1  00ff10\n");
        assert_eq!(cookie, Some(vec![0x00, 0xff, 0x10]));
        assert_eq!(parse_xauth_list("host/unix:0  XDM-AUTHORIZATION-1  00ff\n"), None);
    }

    #[test]
    fn server_text_is_sanitized() {
        assert_eq!(sanitize("hi\x1b]52;c;ZXZpbA==\x07 there\r\n\tok\u{9b}2J"), "hi]52;c;ZXZpbA== there\r\n\tok2J");
        assert_eq!(hex(&[0x00, 0xab, 0xff]), "00abff");
    }

    #[test]
    fn prompter_ignores_terminal_replies() {
        let ctx = egui::Context::default();
        let term = crate::terminal::Terminal::new(&ctx, &crate::config::Settings::default());
        let (tx, rx) = unbounded_channel();
        let prompter = Prompter::new(term.feeder(), rx, term.size_handle(), crate::backend::new_status());
        // An OSC colour reply and a CSI cursor report arrive mid-typing; Ctrl+U clears.
        tx.send(BackendCmd::Input(b"junk\x15se\x1b]11;rgb:0000/0000/0000\x1b\\cr\x1b[12;5Ret\x7fT\r".to_vec()))
            .unwrap();
        let line = runtime().block_on(prompter.read_line(false));
        assert_eq!(line.as_deref(), Some("secreT"));
        tx.send(BackendCmd::Input(b"abc\x03".to_vec())).unwrap();
        assert_eq!(runtime().block_on(prompter.read_line(true)), None);
    }

    #[test]
    fn forgetting_hosts_only_removes_matching_entries() {
        let dir = std::env::temp_dir().join(format!("rustxterm-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("known_hosts");
        std::fs::write(
            &path,
            "a.example ssh-ed25519 AAAA1\n[a.example]:2222 ssh-ed25519 AAAA2\na.example ssh-rsa AAAA3\nb.example ssh-ed25519 AAAA4\n",
        )
        .unwrap();
        save_host_key(&path, "a.example", "ssh-ed25519", "ssh-ed25519 AAAA5", true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("AAAA1"));
        assert!(text.contains("AAAA2"));
        assert!(text.contains("AAAA3"));
        assert!(text.contains("AAAA4"));
        assert!(text.contains("a.example ssh-ed25519 AAAA5"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tilde_expansion() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_tilde("~/.ssh/id_rsa"), home.join(".ssh/id_rsa"));
        assert_eq!(expand_tilde("\"C:\\keys\\k\""), PathBuf::from("C:\\keys\\k"));
    }
}
