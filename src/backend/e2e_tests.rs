//! End-to-end tests of the SSH backend against tools/test-sshd.
//!
//! Build the server first (`cargo build --release` in tools/test-sshd), then run
//! `cargo test e2e -- --ignored`. Everything is isolated in a temp directory:
//! RUSTXTERM_HOME points there, so the real known_hosts/passwords are untouched.
//!
//! The FTP/FTPS/S3 tests need Python with pyftpdlib, pyOpenSSL and moto[server]:
//! run `tools\setup-e2e.ps1` (Windows) or `tools/setup-e2e.sh` (macOS, Linux)
//! once (both build test-sshd and create tools/.venv), or point
//! RUSTXTERM_FTP_PYTHON at another Python that has them; without one they are skipped.
//!
//! Each run's home lives in target\e2e-tmp (not %TEMP%); test servers' folders are
//! removed when they stop, and leftovers of crashed runs are swept on the next run.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::ssh::{self, SshOptions};
use super::{new_status, Answer, ConnState, Question, SharedStatus};
use crate::config::{PasswordPolicy, Settings};
use crate::session::{JumpHost, PortForward, SshParams};
use crate::terminal::{BackendCmd, Terminal};
use tokio::sync::mpsc::UnboundedSender;

struct Env {
    dir: PathBuf,
    client_key: PathBuf,
}

fn env() -> &'static Env {
    static ENV: OnceLock<Env> = OnceLock::new();
    ENV.get_or_init(|| {
        sweep_stale_temp_dirs();
        let dir = e2e_tmp().join(format!("run-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: set once, before any test thread reads it (guarded by OnceLock).
        unsafe { std::env::set_var("RUSTXTERM_HOME", dir.join("home")) };
        let client_key = dir.join("id_e2e");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "e2e", "-f"])
            .arg(&client_key)
            .stdin(Stdio::null())
            .status()
            .expect("ssh-keygen (Windows OpenSSH client) is required for the e2e tests");
        assert!(status.success());
        Env { dir, client_key }
    })
}

/// Parent of the per-run homes, inside the build directory.
fn e2e_tmp() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("e2e-tmp")
}

/// Remove run homes and test-sshd sample roots left behind by earlier (crashed or
/// interrupted) runs. Only folders untouched for an hour, so parallel runs are safe.
fn sweep_stale_temp_dirs() {
    // Only our own names in each folder: %TEMP% is shared with everything else.
    // (rustxterm-e2e-*: homes of older test versions, which lived in %TEMP%.)
    sweep_stale(&e2e_tmp(), &["run-"]);
    sweep_stale(&std::env::temp_dir(), &["rustxterm-e2e-", "test-sshd-root-"]);
}

fn sweep_stale(dir: &Path, prefixes: &[&str]) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !prefixes.iter().any(|p| name.to_string_lossy().starts_with(p)) {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > Duration::from_secs(3600)));
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn server_exe() -> PathBuf {
    let exe = format!("test-sshd{}", std::env::consts::EXE_SUFFIX);
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/test-sshd/target/release").join(exe);
    assert!(p.is_file(), "build tools/test-sshd first: {}", p.display());
    p
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Server {
    child: Child,
    port: u16,
}

impl Server {
    fn start(port: u16, host_key: &str, extra: &[&str]) -> Server {
        let e = env();
        let mut pubkey = e.client_key.clone().into_os_string();
        pubkey.push(".pub");
        let child = Command::new(server_exe())
            .arg("--port")
            .arg(port.to_string())
            .arg("--authorized-key")
            .arg(&pubkey)
            .arg("--host-key")
            .arg(e.dir.join(host_key))
            .args(extra)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "test-sshd did not start");
            std::thread::sleep(Duration::from_millis(50));
        }
        Server { child, port }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let pid = self.child.id();
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Without --root, test-sshd creates a sample root it only removes on a clean exit.
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("test-sshd-root-{pid}")));
    }
}

struct Client {
    term: Terminal,
    status: SharedStatus,
    tx: Option<UnboundedSender<BackendCmd>>,
}

impl Client {
    fn connect(params: SshParams, open_shell: bool) -> Client {
        Self::connect_with(params, open_shell, |_, _| {})
    }

    fn connect_with(
        params: SshParams,
        open_shell: bool,
        setup: impl FnOnce(&mut Terminal, &mut SshOptions),
    ) -> Client {
        let ctx = egui::Context::default();
        let settings = Settings {
            ssh_use_agent: false,
            ssh_try_default_keys: false,
            password_policy: PasswordPolicy::Never,
            ..Default::default()
        };
        let mut term = Terminal::new(&ctx, &settings);
        let status = new_status();
        let mut opts = SshOptions::new(&params, &settings, open_shell);
        setup(&mut term, &mut opts);
        let tx = ssh::spawn(opts, term.size_handle(), term.feeder(), status.clone());
        term.set_backend(Some(tx.clone()));
        Client { term, status, tx: Some(tx) }
    }

    fn send(&self, text: &str) {
        self.tx.as_ref().unwrap().send(BackendCmd::Input(text.as_bytes().to_vec())).unwrap();
    }

    fn text(&self) -> String {
        self.term.buffer_text()
    }

    #[track_caller]
    fn wait_for(&self, needle: &str) {
        self.wait_count(needle, 1);
    }

    #[track_caller]
    fn wait_count(&self, needle: &str, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let text = self.text();
            if text.matches(needle).count() >= count {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count}x {needle:?}; terminal:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// Wait for the popup question the backend asks and answer it like the user.
    #[track_caller]
    fn answer(&self, expected: impl Fn(&Question) -> bool, answer: Answer) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let pending = self.status.lock().question.take();
            if let Some(mut pending) = pending {
                assert!(expected(&pending.question), "unexpected question {:?}", pending.question);
                assert!(!pending.abandoned());
                pending.answer(answer);
                return;
            }
            assert!(Instant::now() < deadline, "no question was asked; terminal:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    #[track_caller]
    fn wait_state(&self, pred: impl Fn(&ConnState) -> bool) -> ConnState {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let state = self.status.lock().state.clone();
            if pred(&state) {
                return state;
            }
            assert!(Instant::now() < deadline, "state stuck at {state:?}; terminal:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn close(mut self) -> ConnState {
        self.term.set_backend(None);
        self.tx = None;
        self.wait_state(|s| matches!(s, ConnState::Disconnected(_)))
    }
}

fn key_params(port: u16) -> SshParams {
    SshParams {
        host: "127.0.0.1".into(),
        port,
        username: "test".into(),
        private_key: env().client_key.to_string_lossy().into_owned(),
        ..Default::default()
    }
}

const PROMPT: &str = "test@test-sshd:~$";

#[test]
#[ignore]
fn e2e_key_auth_shell_sftp_monitor_and_exit() {
    let server = Server::start(free_port(), "host_a", &[]);
    let c = Client::connect(key_params(server.port), true);
    c.wait_for(PROMPT);
    let text = c.text();
    assert!(text.contains("test@127.0.0.1  ·  SSH, public key"), "{text}");
    assert!(text.contains("● file browser"), "{text}");
    assert!(text.contains("Authenticating with public key \"e2e\""), "{text}");
    assert!(text.contains("public key"), "{text}");
    assert!(text.contains("Permanently added"), "{text}");
    assert_eq!(c.status.lock().state, ConnState::Connected);

    c.send("echo hello-e2e\r");
    c.wait_count("hello-e2e", 2);

    c.tx.as_ref()
        .unwrap()
        .send(BackendCmd::Resize { cols: 100, rows: 30, pixel_width: 800, pixel_height: 480 })
        .unwrap();
    c.send("size\r");
    c.wait_for("100x30");

    // SFTP browser session comes up in the background.
    let deadline = Instant::now() + Duration::from_secs(20);
    let fs = loop {
        if let Some(s) = c.status.lock().fs.clone() {
            break s;
        }
        assert!(Instant::now() < deadline, "no SFTP session");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(fs.protocol(), "SFTP");
    let entries = crate::util::runtime().block_on(fs.list("/")).unwrap();
    let hello = entries.iter().find(|e| e.name == "hello.txt");
    assert!(hello.is_some(), "{entries:?}");
    // Owner names come from the long names of the listing channel.
    assert_eq!(hello.unwrap().owner, "test", "{entries:?}");

    // Remote monitoring stats arrive.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let host = c.status.lock().monitor.as_ref().map(|m| m.hostname.clone());
        if host.as_deref() == Some("test-sshd") {
            break;
        }
        assert!(Instant::now() < deadline, "no monitoring data");
        std::thread::sleep(Duration::from_millis(50));
    }

    // The "Remote monitoring" button switches it off and on again.
    c.status.lock().monitoring.send_replace(false);
    let deadline = Instant::now() + Duration::from_secs(10);
    while c.status.lock().monitor.is_some() {
        assert!(Instant::now() < deadline, "monitoring did not stop");
        std::thread::sleep(Duration::from_millis(30));
    }
    std::thread::sleep(Duration::from_millis(2500));
    assert!(c.status.lock().monitor.is_none(), "stats arrived while monitoring was off");
    c.status.lock().monitoring.send_replace(true);
    let deadline = Instant::now() + Duration::from_secs(20);
    while c.status.lock().monitor.is_none() {
        assert!(Instant::now() < deadline, "monitoring did not restart");
        std::thread::sleep(Duration::from_millis(50));
    }

    c.send("exit 3\r");
    let state = c.wait_state(|s| matches!(s, ConnState::Disconnected(_)));
    assert_eq!(state, ConnState::Disconnected("Remote command exited with status 3".into()));
    c.wait_for("Session stopped");
    assert!(c.status.lock().fs.is_none());
    drop(server);
}

#[test]
#[ignore]
fn e2e_pty_reports_live_window_size_and_term_type() {
    let server = Server::start(free_port(), "host_a", &[]);
    let c = Client::connect_with(key_params(server.port), true, |term, opts| {
        // 9x19 physical-pixel cells, as on a 125% display.
        term.resize(137, 41, 9.0, 19.0);
        opts.term_type = "vt220".into();
    });
    c.wait_for(PROMPT);
    c.send("size\r");
    c.wait_for("137x41 (cols x rows; term=vt220, pixels=1233x779)");

    // Later resizes reach the server as window-change requests.
    let mut c = c;
    c.term.resize(120, 35, 10.0, 20.0);
    c.send("size\r");
    c.wait_for("120x35 (cols x rows; term=vt220, pixels=1200x700)");
    // A font/DPI change keeps the grid but changes the pixel size.
    c.term.resize(120, 35, 12.0, 24.0);
    c.send("size\r");
    c.wait_for("120x35 (cols x rows; term=vt220, pixels=1440x840)");
    c.close();
    drop(server);
}

/// Old servers (routers, switches, appliances) that only speak SHA-1 / CBC /
/// 3DES / ssh-dss must still connect, with a warning in the terminal.
#[test]
#[ignore]
fn e2e_legacy_algorithm_servers() {
    let profiles: &[(&str, &[&str], &[&str])] = &[
        (
            "host_legacy_rsa",
            &[
                "--host-key-type", "rsa",
                "--host-key-algs", "ssh-rsa",
                "--kex", "diffie-hellman-group1-sha1",
                "--ciphers", "aes128-cbc",
                "--macs", "hmac-sha1",
            ],
            &["diffie-hellman-group1-sha1", "aes128-cbc", "hmac-sha1", "ssh-rsa (SHA-1)"],
        ),
        (
            "host_legacy_gex",
            &[
                "--kex", "diffie-hellman-group-exchange-sha1",
                "--ciphers", "3des-cbc",
                "--macs", "hmac-sha1",
            ],
            &["diffie-hellman-group-exchange-sha1", "3des-cbc", "hmac-sha1"],
        ),
        (
            "host_legacy_dsa",
            &["--host-key-type", "dsa", "--kex", "diffie-hellman-group14-sha1", "--ciphers", "aes256-ctr"],
            &["diffie-hellman-group14-sha1", "ssh-dss"],
        ),
    ];
    for (host_key, args, expected) in profiles {
        let server = Server::start(free_port(), host_key, args);
        let c = Client::connect(key_params(server.port), true);
        c.wait_for(PROMPT);
        let text = c.text();
        assert!(text.contains("only supports outdated algorithms"), "{args:?}\n{text}");
        for alg in *expected {
            assert!(text.contains(alg), "{args:?}: missing {alg:?}\n{text}");
        }
        c.send("echo legacy-ok\r");
        c.wait_count("legacy-ok", 2);
        c.close();
        drop(server);
    }

    // Modern servers never trigger the warning.
    let server = Server::start(free_port(), "host_a", &[]);
    let c = Client::connect(key_params(server.port), true);
    c.wait_for(PROMPT);
    assert!(!c.text().contains("outdated"), "{}", c.text());
    c.close();
    drop(server);
}

#[test]
#[ignore]
fn e2e_password_retry_and_cancel() {
    let server = Server::start(free_port(), "host_b", &[]);
    let params = SshParams {
        private_key: String::new(),
        ..key_params(server.port)
    };
    let c = Client::connect(params.clone(), true);
    c.wait_for("test@127.0.0.1's password:");
    c.send("wrong\r");
    c.wait_for("Access denied");
    c.wait_count("test@127.0.0.1's password:", 2);
    c.send("test\r");
    c.wait_for(PROMPT);
    assert!(!c.text().contains("test\r\n"), "password must not be echoed");
    c.close();

    // Closing the tab while a prompt is pending ends the session promptly.
    let c = Client::connect(params, true);
    c.wait_for("password:");
    let started = Instant::now();
    let state = c.close();
    assert!(matches!(state, ConnState::Disconnected(_)));
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
#[ignore]
fn e2e_two_factor_keyboard_interactive() {
    let server = Server::start(free_port(), "host_c", &["--kbd-interactive"]);
    let params = SshParams {
        private_key: String::new(),
        ..key_params(server.port)
    };
    let c = Client::connect(params, true);
    c.wait_for("password:");
    c.send("test\r");
    c.wait_for("further authentication required");
    c.wait_for("Verification code:");
    c.send("123456\r");
    c.wait_for(PROMPT);
    assert!(!c.text().contains("Access denied"));
    c.close();
}

#[test]
#[ignore]
fn e2e_changed_host_key_is_refused_unless_confirmed() {
    let changed = |q: &Question| matches!(q, Question::ChangedHostKey { algorithm, .. } if algorithm == "ssh-ed25519");
    let port = free_port();
    {
        let _server = Server::start(port, "host_d1", &[]);
        let c = Client::connect(key_params(port), true);
        c.wait_for(PROMPT);
        c.close();
    }
    let _server = Server::start(port, "host_d2", &[]);
    // Decline: the connection is refused.
    let c = Client::connect(key_params(port), true);
    c.wait_for("has changed");
    c.answer(changed, Answer::Decline);
    let state = c.wait_state(|s| matches!(s, ConnState::Disconnected(_)));
    match state {
        ConnState::Disconnected(reason) => assert!(reason.contains("Host key verification failed"), "{reason}"),
        _ => unreachable!(),
    }
    // Accept once: connects, but the next connection asks again.
    let c = Client::connect(key_params(port), true);
    c.answer(changed, Answer::Once);
    c.wait_for(PROMPT);
    c.close();
    let c = Client::connect(key_params(port), true);
    c.answer(changed, Answer::Always);
    c.wait_for(PROMPT);
    c.close();
    // Accept replaced the old entry: the next login is silent.
    let c = Client::connect(key_params(port), true);
    c.wait_for(PROMPT);
    assert!(!c.text().contains("has changed") && !c.text().contains("Permanently added"));
    assert!(c.status.lock().question.is_none());
    c.close();
}

/// With the "ask" policy, a first connection shows the unknown-host popup.
#[test]
#[ignore]
fn e2e_unknown_host_key_popup_with_ask_policy() {
    let server = Server::start(free_port(), "host_ask", &[]);
    let ask = |_: &mut Terminal, o: &mut SshOptions| o.host_key_policy = crate::config::HostKeyPolicy::Ask;
    let unknown = |q: &Question| matches!(q, Question::UnknownHostKey { fingerprint, .. } if fingerprint.starts_with("SHA256:"));
    let c = Client::connect_with(key_params(server.port), true, ask);
    c.answer(unknown, Answer::Decline);
    c.wait_state(|s| matches!(s, ConnState::Disconnected(_)));
    let c = Client::connect_with(key_params(server.port), true, ask);
    c.answer(unknown, Answer::Always);
    c.wait_for(PROMPT);
    c.close();
    let c = Client::connect_with(key_params(server.port), true, ask);
    c.wait_for(PROMPT);
    assert!(c.status.lock().question.is_none(), "saved key must not be asked again");
    c.close();
}
#[test]
#[ignore]
fn e2e_tunnel_and_jump_host() {
    let server = Server::start(free_port(), "host_e", &[]);
    // Local echo service that the tunnel points at.
    let echo = TcpListener::bind("127.0.0.1:0").unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in echo.incoming().flatten() {
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 || s.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    let local_port = free_port();
    let params = SshParams {
        use_jump_host: true,
        jump: JumpHost {
            host: "127.0.0.1".into(),
            port: server.port,
            username: "test".into(),
            private_key: String::new(),
        },
        forwards: vec![PortForward {
            enabled: true,
            bind_address: "127.0.0.1".into(),
            local_port,
            remote_host: "127.0.0.1".into(),
            remote_port: echo_port,
        }],
        ..key_params(server.port)
    };
    let c = Client::connect(params, true);
    c.wait_for(PROMPT);
    assert!(c.text().contains("through the gateway"), "{}", c.text());
    assert_eq!(c.status.lock().forwards.len(), 1);

    let mut s = TcpStream::connect(("127.0.0.1", local_port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let payload = vec![0xA5u8; 200_000];
    let mut writer = s.try_clone().unwrap();
    let to_send = payload.clone();
    let w = std::thread::spawn(move || writer.write_all(&to_send).unwrap());
    let mut got = vec![0u8; payload.len()];
    s.read_exact(&mut got).unwrap();
    w.join().unwrap();
    assert_eq!(got, payload);

    let state = c.close();
    assert!(matches!(state, ConnState::Disconnected(_)));
    // The tunnel listener is gone once the session ends.
    std::thread::sleep(Duration::from_millis(500));
    assert!(TcpStream::connect(("127.0.0.1", local_port)).is_err());
}

#[test]
#[ignore]
fn e2e_sftp_only_session() {
    let server = Server::start(free_port(), "host_f", &[]);
    let c = Client::connect(key_params(server.port), false);
    c.wait_for("SFTP session to test@127.0.0.1 established");
    let deadline = Instant::now() + Duration::from_secs(20);
    while c.status.lock().fs.is_none() {
        assert!(Instant::now() < deadline, "no SFTP session");
        std::thread::sleep(Duration::from_millis(50));
    }
    let fs = c.status.lock().fs.clone().unwrap();
    crate::util::runtime().block_on(async {
        use crate::fs::Progress;
        let mut data = Vec::new();
        fs.read("/hello.txt", &mut data, &Progress::default()).await.unwrap();
        assert!(!data.is_empty());

        // Browser operations through the generic filesystem interface.
        let dir = format!("/e2e-{}", uuid::Uuid::new_v4().simple());
        fs.mkdir(&dir).await.unwrap();
        let file = format!("{dir}/up.bin");
        let payload = vec![0x5Au8; 700_000];
        let progress = Progress::default();
        fs.write(&file, &mut &payload[..], payload.len() as u64, &progress).await.unwrap();
        assert_eq!(progress.done.load(std::sync::atomic::Ordering::Relaxed), payload.len() as u64);
        let listing = fs.list(&dir).await.unwrap();
        assert_eq!(listing.len(), 1);
        assert_eq!((listing[0].name.as_str(), listing[0].size), ("up.bin", payload.len() as u64));
        let renamed = format!("{dir}/renamed.bin");
        fs.rename(&file, &renamed).await.unwrap();
        assert!(!fs.exists(&file).await.unwrap() && fs.exists(&renamed).await.unwrap());
        let mut back = Vec::new();
        fs.read(&renamed, &mut back, &Progress::default()).await.unwrap();
        assert_eq!(back, payload);
        let missing = fs.read(&file, &mut Vec::new(), &Progress::default()).await.unwrap_err();
        assert!(crate::fs::is_not_found(&missing), "{missing:#}");
        assert!(fs.canonicalize(&format!("{dir}/./")).await.unwrap().ends_with(&dir[1..]));
        fs.remove_file(&renamed).await.unwrap();
        fs.remove_dir(&dir).await.unwrap();
        assert!(!fs.exists(&dir).await.unwrap());
    });
    c.close();
}

#[test]
#[ignore]
fn e2e_large_output_and_paste_do_not_stall() {
    let server = Server::start(free_port(), "host_g", &[]);
    let c = Client::connect(key_params(server.port), true);
    c.wait_for(PROMPT);
    // Flood output while also sending a large paste: the split reader/writer must not deadlock.
    c.send("seq 200000\r");
    let big: String = "x".repeat(300_000);
    c.send(&big);
    c.send("\x15");
    c.wait_for("200000");
    c.send("echo done-e2e\r");
    c.wait_count("done-e2e", 2);
    c.close();
}

// --------------------------------------------------------------------------
// FTP / FTPS (pyftpdlib)

fn ftp_python() -> Option<PathBuf> {
    python_with("pyftpdlib")
}

const CERT_SCRIPT: &str = r#"
import datetime, ipaddress, sys
from cryptography import x509
from cryptography.x509.oid import NameOID
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
key = ec.generate_private_key(ec.SECP256R1())
name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "127.0.0.1")])
now = datetime.datetime.now(datetime.timezone.utc)
cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
    .serial_number(x509.random_serial_number())
    .not_valid_before(now - datetime.timedelta(days=1)).not_valid_after(now + datetime.timedelta(days=30))
    .add_extension(x509.SubjectAlternativeName([x509.IPAddress(ipaddress.ip_address("127.0.0.1"))]), False)
    .sign(key, hashes.SHA256()))
open(sys.argv[1], "wb").write(key.private_bytes(serialization.Encoding.PEM,
    serialization.PrivateFormat.TraditionalOpenSSL, serialization.NoEncryption()))
open(sys.argv[2], "wb").write(cert.public_bytes(serialization.Encoding.PEM))
"#;

struct FtpServer {
    child: Child,
    port: u16,
    root: PathBuf,
}

impl FtpServer {
    /// `None` (test skipped) when no Python with pyftpdlib is available.
    fn start(tls: bool) -> Option<FtpServer> {
        let Some(py) = ftp_python() else {
            eprintln!("skipped: run tools\\setup-e2e.ps1 (or set RUSTXTERM_FTP_PYTHON) for pyftpdlib + pyOpenSSL");
            return None;
        };
        let dir = env().dir.join(format!("ftp-{}", uuid::Uuid::new_v4().simple()));
        let root = dir.join("root");
        std::fs::create_dir_all(root.join("sub dir")).unwrap();
        std::fs::write(root.join("hello.txt"), b"hello from ftp\n").unwrap();
        std::fs::write(root.join(".hidden"), b"x").unwrap();
        let port = free_port();
        let mut cmd = Command::new(&py);
        cmd.args(["-m", "pyftpdlib", "-i", "127.0.0.1", "-w", "-u", "test", "-P", "secret", "-p"])
            .arg(port.to_string())
            .arg("-d")
            .arg(&root);
        if tls {
            let (key, cert) = (dir.join("key.pem"), dir.join("cert.pem"));
            let ok = Command::new(&py)
                .args(["-c", CERT_SCRIPT])
                .arg(&key)
                .arg(&cert)
                .status()
                .is_ok_and(|s| s.success());
            assert!(ok, "could not create a test certificate (pyOpenSSL/cryptography missing?)");
            cmd.arg("--tls")
                .arg("--keyfile")
                .arg(&key)
                .arg("--certfile")
                .arg(&cert)
                .args(["--tls-control-required", "--tls-data-required"]);
        }
        let child = cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "pyftpdlib did not start");
            std::thread::sleep(Duration::from_millis(50));
        }
        Some(FtpServer { child, port, root })
    }
}

impl Drop for FtpServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ftp_client(params: crate::session::FtpParams) -> Client {
    env();
    let ctx = egui::Context::default();
    let settings = Settings {
        password_policy: PasswordPolicy::Never,
        ..Default::default()
    };
    let term = Terminal::new(&ctx, &settings);
    let status = new_status();
    let opts = super::ftp::FtpOptions::new(&params, &settings);
    let tx = super::ftp::spawn(opts, term.feeder(), status.clone());
    term.set_backend(Some(tx.clone()));
    Client { term, status, tx: Some(tx) }
}

fn wait_fs(c: &Client) -> std::sync::Arc<dyn crate::fs::RemoteFs> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(fs) = c.status.lock().fs.clone() {
            return fs;
        }
        assert!(Instant::now() < deadline, "no filesystem published; terminal:\n{}", c.text());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Browser operations over FTP: listing, transfers, folders, rename, errors,
/// and concurrent commands (connection pool).
async fn exercise_ftp(fs: &dyn crate::fs::RemoteFs, root: &Path) {
    use crate::fs::Progress;
    let listing = fs.list("/").await.unwrap();
    let hello = listing.iter().find(|e| e.name == "hello.txt").expect("hello.txt listed");
    assert_eq!(hello.size, 15);
    assert!(hello.mtime.is_some());
    assert!(listing.iter().any(|e| e.name == "sub dir" && e.is_dir), "{listing:?}");
    assert!(listing.iter().any(|e| e.name == ".hidden"), "dot files are listed: {listing:?}");
    assert_eq!(fs.canonicalize("/sub dir/..").await.unwrap(), "/");

    let payload: Vec<u8> = (0..1_500_000u32).map(|i| (i % 251) as u8).collect();
    let progress = Progress::default();
    fs.write("/sub dir/big.bin", &mut &payload[..], payload.len() as u64, &progress).await.unwrap();
    assert_eq!(std::fs::read(root.join("sub dir").join("big.bin")).unwrap(), payload);
    assert_eq!(progress.done.load(std::sync::atomic::Ordering::Relaxed), payload.len() as u64);

    // A download and listings at the same time use separate connections.
    let (read, list_a, list_b) = tokio::join!(
        async {
            let mut out = Vec::new();
            fs.read("/sub dir/big.bin", &mut out, &Progress::default()).await.map(|_| out)
        },
        fs.list("/sub dir"),
        fs.list("/")
    );
    assert_eq!(read.unwrap(), payload);
    assert_eq!(list_a.unwrap().len(), 1);
    assert!(!list_b.unwrap().is_empty());

    fs.mkdir("/new folder").await.unwrap();
    assert!(fs.exists("/new folder").await.unwrap());
    fs.rename("/sub dir/big.bin", "/new folder/moved.bin").await.unwrap();
    assert!(!fs.exists("/sub dir/big.bin").await.unwrap());
    assert!(fs.exists("/new folder/moved.bin").await.unwrap());
    let err = fs.read("/nope.txt", &mut Vec::new(), &Progress::default()).await.unwrap_err();
    assert!(crate::fs::is_not_found(&err), "{err:#}");
    assert!(fs.remove_dir("/new folder").await.is_err(), "not empty");
    fs.remove_file("/new folder/moved.bin").await.unwrap();
    fs.remove_dir("/new folder").await.unwrap();
    assert!(!root.join("new folder").exists());
    // Still usable after errors.
    assert!(fs.list("/").await.unwrap().iter().any(|e| e.name == "hello.txt"));
}

#[test]
#[ignore]
fn e2e_ftp_login_retry_and_operations() {
    let Some(server) = FtpServer::start(false) else { return };
    let c = ftp_client(crate::session::FtpParams {
        host: "127.0.0.1".into(),
        port: server.port,
        username: "test".into(),
        ..Default::default()
    });
    c.wait_for("test@127.0.0.1's password:");
    c.send("wrong\r");
    c.wait_for("530");
    c.wait_count("test@127.0.0.1's password:", 2);
    c.send("secret\r");
    c.wait_for("FTP session to test@127.0.0.1 established (plain FTP)");
    assert!(!c.text().contains("secret"), "password must not be echoed");
    let fs = wait_fs(&c);
    assert_eq!(fs.protocol(), "FTP");
    crate::util::runtime().block_on(exercise_ftp(&*fs, &server.root));
    let state = c.close();
    assert!(matches!(state, ConnState::Disconnected(_)));
    assert!(c_status_cleared(&fs));
}

fn c_status_cleared(fs: &std::sync::Arc<dyn crate::fs::RemoteFs>) -> bool {
    // Only the test still holds the filesystem once the session is gone.
    std::sync::Arc::strong_count(fs) == 1
}

#[test]
#[ignore]
fn e2e_ftps_untrusted_certificate() {
    let Some(server) = FtpServer::start(true) else { return };
    let params = crate::session::FtpParams {
        host: "127.0.0.1".into(),
        port: server.port,
        username: "test".into(),
        security: crate::session::FtpSecurity::Explicit,
        ..Default::default()
    };
    // Refusing the self-signed certificate ends the session.
    let c = ftp_client(params.clone());
    let untrusted = |q: &Question| matches!(q, Question::UntrustedCertificate { .. });
    c.wait_for("is not trusted");
    c.answer(untrusted, Answer::Decline);
    match c.wait_state(|s| matches!(s, ConnState::Disconnected(_))) {
        ConnState::Disconnected(reason) => assert!(reason.contains("certificate"), "{reason}"),
        _ => unreachable!(),
    }

    // Accepting it for the session works for control and data connections.
    let c = ftp_client(params);
    c.answer(untrusted, Answer::Once);
    c.wait_for("password:");
    c.send("secret\r");
    c.wait_for("established (explicit TLS)");
    let fs = wait_fs(&c);
    assert_eq!(fs.protocol(), "FTPS");
    crate::util::runtime().block_on(exercise_ftp(&*fs, &server.root));
    c.close();
}

// --------------------------------------------------------------------------
// S3 (moto server)

/// A Python that can import `module`: RUSTXTERM_FTP_PYTHON, then tools/.venv
/// (`tools/setup-e2e.ps1` / `.sh`), then `python` (or `python3`) on PATH.
fn python_with(module: &str) -> Option<PathBuf> {
    let venv = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/.venv");
    let venv = if cfg!(windows) { venv.join(r"Scripts\python.exe") } else { venv.join("bin/python") };
    std::env::var_os("RUSTXTERM_FTP_PYTHON")
        .map(PathBuf::from)
        .into_iter()
        .chain([venv, PathBuf::from("python"), PathBuf::from("python3")])
        .find(|py| {
            Command::new(py)
                .args(["-c", &format!("import {module}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        })
}

#[test]
#[ignore]
fn e2e_s3_moto_operations() {
    let Some(py) = python_with("moto.server") else {
        eprintln!("skipped: run tools\\setup-e2e.ps1 (or set RUSTXTERM_FTP_PYTHON) for moto[server]");
        return;
    };
    env();
    let port = free_port();
    let child = Command::new(py)
        .args(["-m", "moto.server", "-H", "127.0.0.1", "-p"])
        .arg(port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    struct Kill(Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _server = Kill(child);
    let deadline = Instant::now() + Duration::from_secs(30);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "moto did not start");
        std::thread::sleep(Duration::from_millis(100));
    }

    let ctx = egui::Context::default();
    let settings = Settings {
        password_policy: PasswordPolicy::Never,
        ..Default::default()
    };
    let params = crate::session::S3Params {
        provider: crate::session::S3Provider::Custom,
        endpoint: format!("http://127.0.0.1:{port}"),
        region: "us-east-1".into(),
        access_key_id: "AKIDE2ETEST".into(),
        path_style: true,
        ..Default::default()
    };
    let term = Terminal::new(&ctx, &settings);
    let status = new_status();
    let tx = super::s3::spawn(super::s3::S3Options::new(&params, &settings), term.feeder(), status.clone());
    term.set_backend(Some(tx.clone()));
    let c = Client { term, status, tx: Some(tx) };
    c.wait_for("Secret access key for AKIDE2ETEST:");
    c.send("e2e-secret\r");
    c.wait_for("bucket(s) found");
    assert!(!c.text().contains("e2e-secret"), "secrets must not be echoed");
    let fs = wait_fs(&c);
    assert_eq!(fs.protocol(), "S3");

    crate::util::runtime().block_on(async {
        use crate::fs::Progress;
        fs.mkdir("/e2e-bucket").await.unwrap();
        assert!(fs.list("/").await.unwrap().iter().any(|e| e.name == "e2e-bucket" && e.is_dir));
        assert!(fs.check_remove("/e2e-bucket").is_err(), "whole buckets are never deleted");

        fs.mkdir("/e2e-bucket/folder").await.unwrap();
        fs.write("/e2e-bucket/folder/a b.txt", &mut &b"hello s3"[..], 8, &Progress::default())
            .await
            .unwrap();
        // Larger than one part: multipart upload.
        let big: Vec<u8> = (0..9 * 1024 * 1024u32).map(|i| (i % 253) as u8).collect();
        let progress = Progress::default();
        fs.write("/e2e-bucket/big.bin", &mut &big[..], big.len() as u64, &progress).await.unwrap();
        assert_eq!(progress.done.load(std::sync::atomic::Ordering::Relaxed), big.len() as u64);

        let top = fs.list("/e2e-bucket").await.unwrap();
        assert!(top.iter().any(|e| e.name == "folder" && e.is_dir), "{top:?}");
        assert!(top.iter().any(|e| e.name == "big.bin" && e.size == big.len() as u64), "{top:?}");
        let inner = fs.list("/e2e-bucket/folder").await.unwrap();
        assert_eq!(inner.len(), 1, "the folder marker is not listed: {inner:?}");
        assert_eq!(inner[0].name, "a b.txt");

        let mut out = Vec::new();
        fs.read("/e2e-bucket/big.bin", &mut out, &Progress::default()).await.unwrap();
        assert_eq!(out, big);
        assert!(fs.exists("/e2e-bucket/folder").await.unwrap());
        assert!(fs.exists("/e2e-bucket/folder/a b.txt").await.unwrap());
        assert!(!fs.exists("/e2e-bucket/nope").await.unwrap());
        let err = fs.read("/e2e-bucket/nope", &mut Vec::new(), &Progress::default()).await.unwrap_err();
        assert!(crate::fs::is_not_found(&err), "{err:#}");

        fs.rename("/e2e-bucket/folder/a b.txt", "/e2e-bucket/folder/c.txt").await.unwrap();
        let inner = fs.list("/e2e-bucket/folder").await.unwrap();
        assert_eq!(inner.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["c.txt"]);
        let mut out = Vec::new();
        fs.read("/e2e-bucket/folder/c.txt", &mut out, &Progress::default()).await.unwrap();
        assert_eq!(out, b"hello s3");

        fs.remove_file("/e2e-bucket/folder/c.txt").await.unwrap();
        fs.remove_dir("/e2e-bucket/folder").await.unwrap();
        fs.remove_file("/e2e-bucket/big.bin").await.unwrap();
        assert!(fs.list("/e2e-bucket").await.unwrap().is_empty());
    });
    let state = c.close();
    assert!(matches!(state, ConnState::Disconnected(_)));
}
