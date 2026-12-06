//! test-sshd: a small, self-contained SSH/SFTP server used to exercise the
//! RustXterm SSH client end to end (auth flows, PTY shell, exec, SFTP,
//! local port forwarding and the remote-monitoring exec loop).

mod session;
mod sftp;
mod shell;

use std::borrow::Cow;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use russh::keys::ssh_key::{HashAlg, LineEnding};
use russh::keys::{Algorithm, Certificate, PrivateKey, PublicKey};
use russh::server::{
    Auth, ChannelOpenHandle, Msg, PublicKeyOffer, Response, Session, VerifiedPublicKey,
};
use russh::{Channel, ChannelId, ChannelOpenFailure, MethodKind, MethodSet, Pty, Sig, SshId};
use tokio::net::{TcpListener, TcpStream};

use crate::session::ChanCtx;

/// Second-factor code expected by the keyboard-interactive flow.
pub const KBD_CODE: &str = "123456";

static START: OnceLock<Instant> = OnceLock::new();

/// Print a timestamped log line (seconds since server start) to stdout.
pub fn log(msg: impl AsRef<str>) {
    let t = START.get_or_init(Instant::now).elapsed();
    println!("[{:>9.3}s] {}", t.as_secs_f64(), msg.as_ref());
}

pub struct AppConfig {
    pub user: String,
    pub password: String,
    pub root: PathBuf,
    pub authorized_key: Option<PublicKey>,
    pub kbd_interactive: bool,
    pub banner: Option<String>,
    pub methods: MethodSet,
    pub started: Instant,
}

struct Args {
    bind: String,
    port: u16,
    user: String,
    password: String,
    root: Option<PathBuf>,
    authorized_key: Option<PathBuf>,
    kbd_interactive: bool,
    host_key: Option<PathBuf>,
    banner: Option<String>,
    host_key_type: String,
    kex: Option<String>,
    ciphers: Option<String>,
    macs: Option<String>,
    host_key_algs: Option<String>,
}

const USAGE: &str = "\
test-sshd - end-to-end test SSH/SFTP server for RustXterm

USAGE:
    test-sshd [OPTIONS]

OPTIONS:
    --port <N>               TCP port to listen on (default 2222)
    --bind <ADDR>            Address to bind (default 127.0.0.1; use 0.0.0.0 for all interfaces)
    --user <NAME>            Accepted user name (default \"test\")
    --password <PASS>        Accepted password (default \"test\")
    --root <DIR>             SFTP root directory (default: a fresh temp dir with sample files)
    --authorized-key <FILE>  OpenSSH public key file; enables publickey auth for that key
    --kbd-interactive        Require keyboard-interactive 2FA: password + \"Verification code:\" (123456)
    --host-key <FILE>        Load the ed25519 host key from FILE (created if missing) so that
                             the host key survives restarts (known_hosts tests)
    --banner <TEXT>          Send TEXT as the SSH pre-auth banner
    --host-key-type <T>      Type of a generated host key: ed25519 (default), rsa, ecdsa, dsa
    --kex <LIST>             Only offer these key exchanges (comma-separated SSH names)
    --ciphers <LIST>         Only offer these ciphers, e.g. aes128-cbc,3des-cbc
    --macs <LIST>            Only offer these MACs, e.g. hmac-sha1
    --host-key-algs <LIST>   Only offer these host key signature algorithms, e.g. ssh-rsa
                             (together these emulate old servers / network equipment)
    -h, --help               Show this help
";

fn take_value(
    name: &str,
    inline: Option<String>,
    it: &mut impl Iterator<Item = String>,
) -> Result<String> {
    inline
        .or_else(|| it.next())
        .ok_or_else(|| anyhow!("missing value for {name}"))
}

fn parse_args() -> Result<Args> {
    let mut args = Args {
        bind: "127.0.0.1".into(),
        port: 2222,
        user: "test".into(),
        password: "test".into(),
        root: None,
        authorized_key: None,
        kbd_interactive: false,
        host_key: None,
        banner: None,
        host_key_type: "ed25519".into(),
        kex: None,
        ciphers: None,
        macs: None,
        host_key_algs: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        match name.as_str() {
            "--port" | "-p" => {
                args.port = take_value(&name, inline, &mut it)?
                    .parse()
                    .context("invalid --port")?
            }
            "--bind" => args.bind = take_value(&name, inline, &mut it)?,
            "--user" => args.user = take_value(&name, inline, &mut it)?,
            "--password" => args.password = take_value(&name, inline, &mut it)?,
            "--root" => args.root = Some(take_value(&name, inline, &mut it)?.into()),
            "--authorized-key" => {
                args.authorized_key = Some(take_value(&name, inline, &mut it)?.into())
            }
            "--host-key" => args.host_key = Some(take_value(&name, inline, &mut it)?.into()),
            "--banner" => args.banner = Some(take_value(&name, inline, &mut it)?),
            "--kbd-interactive" => args.kbd_interactive = true,
            "--host-key-type" => args.host_key_type = take_value(&name, inline, &mut it)?,
            "--kex" => args.kex = Some(take_value(&name, inline, &mut it)?),
            "--ciphers" => args.ciphers = Some(take_value(&name, inline, &mut it)?),
            "--macs" => args.macs = Some(take_value(&name, inline, &mut it)?),
            "--host-key-algs" => args.host_key_algs = Some(take_value(&name, inline, &mut it)?),
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            other => bail!("unknown argument: {other} (try --help)"),
        }
    }
    Ok(args)
}

fn generate_host_key(kind: &str) -> Result<PrivateKey> {
    use russh::keys::ssh_key::private::{KeypairData, RsaKeypair};
    let mut rng = rand::rng();
    Ok(match kind {
        "ed25519" => PrivateKey::random(&mut rng, Algorithm::Ed25519)?,
        // 2048 bits keeps start-up fast; plenty for a test server.
        "rsa" => PrivateKey::new(KeypairData::from(RsaKeypair::random(&mut rng, 2048)?), "test-sshd")?,
        "ecdsa" => PrivateKey::random(
            &mut rng,
            Algorithm::Ecdsa { curve: russh::keys::EcdsaCurve::NistP256 },
        )?,
        "dsa" => PrivateKey::random(&mut rng, Algorithm::Dsa)?,
        other => bail!("unknown --host-key-type {other:?} (ed25519, rsa, ecdsa, dsa)"),
    })
}

/// Parse a comma-separated list of SSH algorithm names.
fn parse_names<T>(list: &str, flag: &str) -> Result<Vec<T>>
where
    T: for<'a> TryFrom<&'a str>,
{
    list.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| T::try_from(s).map_err(|_| anyhow!("{flag}: unsupported algorithm {s:?}")))
        .collect()
}

fn load_or_create_host_key(path: Option<&Path>, kind: &str) -> Result<PrivateKey> {
    match path {
        Some(p) if p.exists() => {
            let key = russh::keys::load_secret_key(p, None)
                .with_context(|| format!("failed to load host key {}", p.display()))?;
            log(format!("Loaded host key from {}", p.display()));
            Ok(key)
        }
        Some(p) => {
            let key = generate_host_key(kind)?;
            if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            let pem = key.to_openssh(LineEnding::LF)?;
            std::fs::write(p, pem.as_bytes())
                .with_context(|| format!("failed to write host key {}", p.display()))?;
            log(format!("Generated new host key and saved it to {}", p.display()));
            Ok(key)
        }
        None => {
            log(format!("Generated ephemeral {kind} host key (use --host-key <file> to persist it)"));
            generate_host_key(kind)
        }
    }
}

/// Fill a fresh SFTP root with a few files and folders to browse.
fn populate_sample_root(root: &Path) -> Result<()> {
    let sub = root.join("subfolder");
    std::fs::create_dir_all(sub.join("deeper"))?;
    std::fs::create_dir_all(root.join("empty-dir"))?;
    std::fs::write(root.join("hello.txt"), "Hello from test-sshd!\n")?;
    std::fs::write(
        root.join("README.md"),
        "# test-sshd sample root\n\nThis directory is served over SFTP by test-sshd.\n\
         Upload, download, rename and delete freely.\n",
    )?;
    let numbers: String = (1..=10_000).map(|i| format!("line {i}\n")).collect();
    std::fs::write(root.join("numbers.txt"), numbers)?;
    let binary: Vec<u8> = (0..64 * 1024).map(|i| (i * 31 % 256) as u8).collect();
    std::fs::write(root.join("binary.bin"), binary)?;
    let big: Vec<u8> = (0..4 * 1024 * 1024u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    std::fs::write(root.join("big-4MiB.bin"), big)?;
    std::fs::write(root.join("unicode-名前.txt"), "你好, こんにちは, 안녕하세요 😀\n")?;
    std::fs::write(sub.join("nested.txt"), "A file inside subfolder.\n")?;
    std::fs::write(sub.join("deeper").join("deep.txt"), "Two levels down.\n")?;
    Ok(())
}

/// Returns the absolute SFTP root and whether it is a temp dir we created.
fn prepare_root(arg: Option<PathBuf>) -> Result<(PathBuf, bool)> {
    match arg {
        Some(p) => {
            std::fs::create_dir_all(&p)
                .with_context(|| format!("cannot create --root {}", p.display()))?;
            Ok((std::path::absolute(&p)?, false))
        }
        None => {
            let p = std::env::temp_dir().join(format!("test-sshd-root-{}", std::process::id()));
            populate_sample_root(&p)
                .with_context(|| format!("cannot create sample root {}", p.display()))?;
            Ok((std::path::absolute(&p)?, true))
        }
    }
}

fn methods_to_string(methods: &MethodSet) -> String {
    methods
        .iter()
        .map(<&str>::from)
        .collect::<Vec<_>>()
        .join(",")
}

/// Algorithm preferences, optionally restricted to emulate old servers.
fn preferred(args: &Args) -> Result<russh::Preferred> {
    let mut p = russh::Preferred::default();
    if let Some(list) = &args.kex {
        p.kex = Cow::Owned(parse_names(list, "--kex")?);
    }
    if let Some(list) = &args.ciphers {
        p.cipher = Cow::Owned(parse_names(list, "--ciphers")?);
    }
    if let Some(list) = &args.macs {
        p.mac = Cow::Owned(parse_names(list, "--macs")?);
    }
    if let Some(list) = &args.host_key_algs {
        let algs = list
            .split(',')
            .map(|s| Algorithm::new(s.trim()).map_err(|e| anyhow!("--host-key-algs {s:?}: {e}")))
            .collect::<Result<Vec<_>>>()?;
        p.key = Cow::Owned(algs);
    } else if args.host_key_type == "dsa" {
        p.key = Cow::Owned(vec![Algorithm::Dsa]);
    }
    Ok(p)
}

#[tokio::main]
async fn main() -> Result<()> {
    START.get_or_init(Instant::now);
    let args = parse_args()?;

    let host_key = load_or_create_host_key(args.host_key.as_deref(), &args.host_key_type)?;
    let fingerprint = host_key.public_key().fingerprint(HashAlg::Sha256);
    let host_pub = host_key.public_key().to_openssh()?;

    let authorized_key = match &args.authorized_key {
        Some(p) => Some(
            russh::keys::load_public_key(p)
                .with_context(|| format!("failed to load authorized key {}", p.display()))?,
        ),
        None => None,
    };
    let (root, temp_root) = prepare_root(args.root.clone())?;

    let mut methods = MethodSet::empty();
    if authorized_key.is_some() {
        methods.push(MethodKind::PublicKey);
    }
    if args.kbd_interactive {
        methods.push(MethodKind::KeyboardInteractive);
    }
    methods.push(MethodKind::Password);

    let config = Arc::new(russh::server::Config {
        server_id: SshId::Standard(Cow::Borrowed("SSH-2.0-test-sshd_0.1")),
        methods: methods.clone(),
        auth_rejection_time: Duration::from_millis(250),
        auth_rejection_time_initial: Some(Duration::ZERO),
        keys: vec![host_key],
        inactivity_timeout: None,
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 4,
        nodelay: true,
        preferred: preferred(&args)?,
        ..Default::default()
    });

    let app = Arc::new(AppConfig {
        user: args.user.clone(),
        password: args.password.clone(),
        root: root.clone(),
        authorized_key,
        kbd_interactive: args.kbd_interactive,
        banner: args.banner.clone(),
        methods: methods.clone(),
        started: Instant::now(),
    });

    let listener = TcpListener::bind((args.bind.as_str(), args.port))
        .await
        .with_context(|| format!("cannot listen on {}:{}", args.bind, args.port))?;
    let local = listener.local_addr()?;

    log(format!("test-sshd listening on {local}"));
    log(format!("  host key fingerprint: {fingerprint}"));
    log(format!("  host public key:      {host_pub}"));
    log(format!(
        "  login: user={:?} password={:?}  auth methods: {}",
        app.user,
        app.password,
        methods_to_string(&methods)
    ));
    if let Some(k) = &app.authorized_key {
        log(format!(
            "  authorized key:       {} {}",
            k.algorithm().as_str(),
            k.fingerprint(HashAlg::Sha256)
        ));
    }
    if app.kbd_interactive {
        log(format!(
            "  keyboard-interactive 2FA enabled: Password + \"Verification code:\" = {KBD_CODE}"
        ));
    }
    log(format!(
        "  sftp root:            {}{}",
        root.display(),
        if temp_root { " (temporary, removed on shutdown)" } else { "" }
    ));
    log("Press Ctrl-C (or send Ctrl-Break / SIGTERM) to stop.");

    let counter = AtomicU64::new(0);
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((sock, peer)) => {
                    let id = counter.fetch_add(1, Ordering::Relaxed) + 1;
                    spawn_connection(id, sock, peer, config.clone(), app.clone());
                }
                Err(e) => log(format!("accept error: {e}")),
            },
            signal = &mut shutdown => {
                log(format!("{signal} received, shutting down"));
                break;
            }
        }
    }

    if temp_root {
        match std::fs::remove_dir_all(&root) {
            Ok(()) => log(format!("Removed temporary sftp root {}", root.display())),
            Err(e) => log(format!("Could not remove {}: {e}", root.display())),
        }
    }
    Ok(())
}

/// Resolves with the name of the signal that asked us to stop.
async fn shutdown_signal() -> &'static str {
    #[cfg(windows)]
    {
        match tokio::signal::windows::ctrl_break() {
            Ok(mut brk) => tokio::select! {
                _ = tokio::signal::ctrl_c() => "Ctrl-C",
                _ = brk.recv() => "Ctrl-Break",
            },
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                "Ctrl-C"
            }
        }
    }
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => tokio::select! {
                _ = tokio::signal::ctrl_c() => "Ctrl-C",
                _ = term.recv() => "SIGTERM",
            },
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                "Ctrl-C"
            }
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "Ctrl-C"
    }
}

fn spawn_connection(
    id: u64,
    sock: TcpStream,
    peer: SocketAddr,
    config: Arc<russh::server::Config>,
    app: Arc<AppConfig>,
) {
    log(format!("[conn {id}] connected from {peer}"));
    let _ = sock.set_nodelay(true);
    let handler = ConnHandler {
        id,
        app,
        user: String::new(),
        password_ok_user: None,
        kbd_stage: KbdStage::Idle,
    };
    tokio::spawn(async move {
        let started = Instant::now();
        match russh::server::run_stream(config, sock, handler).await {
            Ok(session) => match session.await {
                Ok(()) => log(format!(
                    "[conn {id}] disconnected after {:.1}s",
                    started.elapsed().as_secs_f64()
                )),
                Err(e) => log(format!(
                    "[conn {id}] disconnected after {:.1}s: {e:#}",
                    started.elapsed().as_secs_f64()
                )),
            },
            Err(e) => log(format!("[conn {id}] handshake failed: {e:#}")),
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum KbdStage {
    Idle,
    Password,
    Code,
}

/// Per-connection SSH handler: authentication plus request bookkeeping.
/// Channel payloads are processed by per-channel tasks (see `session.rs`).
struct ConnHandler {
    id: u64,
    app: Arc<AppConfig>,
    user: String,
    /// User whose password was verified by the `password` method while
    /// keyboard-interactive 2FA is required (partial success).
    password_ok_user: Option<String>,
    kbd_stage: KbdStage,
}

impl ConnHandler {
    fn log(&self, msg: impl AsRef<str>) {
        log(format!("[conn {}] {}", self.id, msg.as_ref()));
    }

    fn chan_log(&self, channel: ChannelId, msg: impl AsRef<str>) {
        log(format!("[conn {}] [ch {channel}] {}", self.id, msg.as_ref()));
    }

    fn reject(&self) -> Auth {
        Auth::Reject {
            proceed_with_methods: Some(self.app.methods.clone()),
            partial_success: false,
        }
    }

    fn key_allowed(&self, user: &str, key: &PublicKey) -> bool {
        user == self.app.user
            && self
                .app
                .authorized_key
                .as_ref()
                .is_some_and(|k| k.key_data() == key.key_data())
    }

    fn password_prompt() -> Auth {
        Auth::Partial {
            name: Cow::Borrowed("test-sshd login"),
            instructions: Cow::Borrowed(""),
            prompts: Cow::Owned(vec![(Cow::Borrowed("Password: "), false)]),
        }
    }

    fn code_prompt() -> Auth {
        Auth::Partial {
            name: Cow::Borrowed("test-sshd two-factor authentication"),
            instructions: Cow::Owned(format!(
                "Enter the verification code from your authenticator (hint: {KBD_CODE})"
            )),
            prompts: Cow::Owned(vec![(Cow::Borrowed("Verification code: "), true)]),
        }
    }

    fn ctx(&self, channel: ChannelId) -> ChanCtx {
        ChanCtx {
            conn: self.id,
            chan: channel,
            app: self.app.clone(),
            user: if self.user.is_empty() {
                self.app.user.clone()
            } else {
                self.user.clone()
            },
        }
    }
}

fn verdict(ok: bool) -> &'static str {
    if ok { "ACCEPT" } else { "REJECT" }
}

impl russh::server::Handler for ConnHandler {
    type Error = anyhow::Error;

    async fn authentication_banner(&mut self) -> Result<Option<String>, Self::Error> {
        Ok(self.app.banner.clone().map(|b| format!("{b}\r\n")))
    }

    async fn auth_none(&mut self, user: &str) -> Result<Auth, Self::Error> {
        self.log(format!(
            "auth none user={user:?} -> REJECT (offering: {})",
            methods_to_string(&self.app.methods)
        ));
        Ok(self.reject())
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let ok = user == self.app.user && password == self.app.password;
        if !ok {
            self.log(format!("auth password user={user:?} -> REJECT (bad credentials)"));
            return Ok(self.reject());
        }
        if self.app.kbd_interactive {
            self.password_ok_user = Some(user.to_string());
            self.log(format!(
                "auth password user={user:?} -> PARTIAL SUCCESS (password ok, keyboard-interactive verification code still required)"
            ));
            return Ok(Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(&[MethodKind::KeyboardInteractive][..])),
                partial_success: true,
            });
        }
        self.user = user.to_string();
        self.log(format!("auth password user={user:?} -> ACCEPT"));
        Ok(Auth::Accept)
    }

    async fn auth_publickey_offered(
        &mut self,
        user: &str,
        offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        let ok = self.key_allowed(user, offer.public_key);
        self.log(format!(
            "auth publickey (probe) user={user:?} alg={} key={} -> {}",
            offer.algorithm.as_str(),
            offer.public_key.fingerprint(HashAlg::Sha256),
            verdict(ok)
        ));
        Ok(if ok { Auth::Accept } else { self.reject() })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let ok = self.key_allowed(user, key.public_key);
        self.log(format!(
            "auth publickey (signed) user={user:?} alg={} key={} -> {}",
            key.algorithm.as_str(),
            key.public_key.fingerprint(HashAlg::Sha256),
            verdict(ok)
        ));
        if ok {
            self.user = user.to_string();
            Ok(Auth::Accept)
        } else {
            Ok(self.reject())
        }
    }

    async fn auth_openssh_certificate(
        &mut self,
        user: &str,
        _certificate: &Certificate,
    ) -> Result<Auth, Self::Error> {
        self.log(format!("auth openssh-certificate user={user:?} -> REJECT (unsupported)"));
        Ok(self.reject())
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        if !self.app.kbd_interactive {
            self.log(format!(
                "auth keyboard-interactive user={user:?} -> REJECT (not enabled, use --kbd-interactive)"
            ));
            return Ok(self.reject());
        }
        let Some(response) = response else {
            if self.password_ok_user.as_deref() == Some(user) {
                self.kbd_stage = KbdStage::Code;
                self.log(format!(
                    "auth keyboard-interactive user={user:?} submethods={submethods:?} -> prompting \"Verification code:\" (password already verified)"
                ));
                return Ok(Self::code_prompt());
            }
            self.kbd_stage = KbdStage::Password;
            self.log(format!(
                "auth keyboard-interactive user={user:?} submethods={submethods:?} -> prompting \"Password:\""
            ));
            return Ok(Self::password_prompt());
        };
        let answers: Vec<String> = response
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .collect();
        let first = answers.first().map(String::as_str).unwrap_or("");
        match self.kbd_stage {
            KbdStage::Password => {
                if user == self.app.user && first == self.app.password {
                    self.kbd_stage = KbdStage::Code;
                    self.log(format!(
                        "auth keyboard-interactive user={user:?} password ok -> prompting \"Verification code:\""
                    ));
                    Ok(Self::code_prompt())
                } else {
                    self.kbd_stage = KbdStage::Idle;
                    self.log(format!(
                        "auth keyboard-interactive user={user:?} -> REJECT (bad password)"
                    ));
                    Ok(self.reject())
                }
            }
            KbdStage::Code => {
                self.kbd_stage = KbdStage::Idle;
                if user == self.app.user && first == KBD_CODE {
                    self.user = user.to_string();
                    self.log(format!(
                        "auth keyboard-interactive user={user:?} verification code ok -> ACCEPT"
                    ));
                    Ok(Auth::Accept)
                } else {
                    self.log(format!(
                        "auth keyboard-interactive user={user:?} -> REJECT (wrong verification code {first:?})"
                    ));
                    Ok(self.reject())
                }
            }
            KbdStage::Idle => {
                self.log(format!(
                    "auth keyboard-interactive user={user:?} -> REJECT (unexpected response)"
                ));
                Ok(self.reject())
            }
        }
    }

    async fn auth_succeeded(&mut self, _session: &mut Session) -> Result<(), Self::Error> {
        self.log(format!("authenticated as {:?}", self.ctx_user()));
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let id = channel.id();
        self.chan_log(id, "open session channel");
        reply.accept().await;
        tokio::spawn(session::session_channel(channel, self.ctx(id)));
        Ok(())
    }

    async fn channel_open_x11(
        &mut self,
        channel: Channel<Msg>,
        originator_address: &str,
        originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.chan_log(
            channel.id(),
            format!("x11 channel open from {originator_address}:{originator_port} -> rejected"),
        );
        reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        originator_address: &str,
        originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let ctx = self.ctx(channel.id());
        let host = host_to_connect.to_string();
        let port = port_to_connect;
        ctx.log(format!(
            "direct-tcpip open -> {host}:{port} (originator {originator_address}:{originator_port})"
        ));
        tokio::spawn(session::direct_tcpip(channel, reply, host, port, ctx));
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.chan_log(channel, "EOF from client");
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.chan_log(channel, "closed by client");
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        col_width: u32,
        row_height: u32,
        pix_width: u32,
        pix_height: u32,
        modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.chan_log(
            channel,
            format!(
                "pty-req term={term:?} size={col_width}x{row_height} pixels={pix_width}x{pix_height} modes={}",
                modes.len()
            ),
        );
        session.channel_success(channel)?;
        Ok(())
    }

    async fn x11_request(
        &mut self,
        channel: ChannelId,
        single_connection: bool,
        x11_auth_protocol: &str,
        _x11_auth_cookie: &str,
        x11_screen_number: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.chan_log(
            channel,
            format!(
                "x11-req single={single_connection} proto={x11_auth_protocol:?} screen={x11_screen_number} -> accepted (no display is actually forwarded)"
            ),
        );
        session.channel_success(channel)?;
        Ok(())
    }

    async fn env_request(
        &mut self,
        channel: ChannelId,
        variable_name: &str,
        variable_value: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.chan_log(channel, format!("env {variable_name}={variable_value:?}"));
        session.channel_success(channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.chan_log(channel, "shell request");
        session.channel_success(channel)?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let cmd = String::from_utf8_lossy(data);
        let shown: String = cmd.chars().take(200).collect();
        self.chan_log(
            channel,
            format!(
                "exec request ({} bytes): {shown:?}{}",
                data.len(),
                if shown.len() < cmd.len() { "..." } else { "" }
            ),
        );
        session.channel_success(channel)?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if name == "sftp" {
            self.chan_log(channel, "subsystem \"sftp\" -> accepted");
            session.channel_success(channel)?;
        } else {
            self.chan_log(channel, format!("subsystem {name:?} -> rejected"));
            session.channel_failure(channel)?;
        }
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        col_width: u32,
        row_height: u32,
        pix_width: u32,
        pix_height: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.chan_log(
            channel,
            format!("window-change {col_width}x{row_height} pixels={pix_width}x{pix_height}"),
        );
        session.channel_success(channel)?;
        Ok(())
    }

    async fn agent_request(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.chan_log(channel, "auth-agent-req -> rejected");
        Ok(false)
    }

    async fn signal(
        &mut self,
        channel: ChannelId,
        signal: Sig,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.chan_log(channel, format!("signal {signal:?}"));
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.log(format!("tcpip-forward {address}:{port} -> rejected (not supported)"));
        Ok(false)
    }
}

impl ConnHandler {
    fn ctx_user(&self) -> &str {
        if self.user.is_empty() { &self.app.user } else { &self.user }
    }
}
