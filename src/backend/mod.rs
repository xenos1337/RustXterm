//! Session backends. Each one runs on the shared tokio runtime, writes output into the
//! terminal through a [`Feeder`], and reports its state in a [`SessionStatus`] the UI
//! polls. Questions that need the user (host keys, certificates, saving passwords) go
//! through [`ask`] and appear as popups.

mod browse;
#[cfg(test)]
mod e2e_tests;
pub mod ftp;
pub mod local;
pub mod localfs;
pub mod monitor;
pub mod s3;
pub mod serial;
pub mod ssh;
pub mod telnet;

use parking_lot::Mutex;
use std::sync::Arc;

use crate::fs::RemoteFs;
use crate::terminal::Feeder;
pub use monitor::MonitorStats;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    Connected,
    Disconnected(String),
}

/// A decision a backend needs from the user, shown as an in-app popup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// First connection to a server (host key policy "Ask").
    UnknownHostKey { host: String, algorithm: String, fingerprint: String },
    /// A known_hosts entry exists for the server but could not be read.
    UnverifiableHostKey { host: String, algorithm: String, fingerprint: String },
    /// The server's key differs from the saved one: possible man-in-the-middle.
    ChangedHostKey { host: String, algorithm: String, fingerprint: String },
    /// A TLS certificate (FTPS, S3) that the system does not trust.
    UntrustedCertificate { host: String, error: String, fingerprint: String },
    /// Save a password / secret that just worked (password policy "Ask").
    SaveSecret { what: String, target: String },
    /// A program in the terminal wants to write to the system clipboard.
    RemoteClipboard { session: String, bytes: usize },
}

/// The user's answer to a [`Question`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Accept and remember (save the key, certificate or password).
    Always,
    /// Accept for this connection only.
    Once,
    Decline,
}

/// A question waiting for the UI. Dropping it (tab closed) answers `Decline`.
pub struct PendingQuestion {
    pub question: Question,
    pub reply: Option<tokio::sync::oneshot::Sender<Answer>>,
}

impl PendingQuestion {
    /// The asking backend is gone (session closed or restarted).
    pub fn abandoned(&self) -> bool {
        self.reply.as_ref().is_none_or(|r| r.is_closed())
    }

    pub fn answer(&mut self, answer: Answer) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(answer);
        }
    }
}

/// Ask the user `question` in a popup and wait for the answer.
pub async fn ask(status: &SharedStatus, feeder: &Feeder, question: Question) -> Answer {
    let (tx, rx) = tokio::sync::oneshot::channel();
    status.lock().question = Some(PendingQuestion { question, reply: Some(tx) });
    feeder.wake();
    rx.await.unwrap_or(Answer::Decline)
}

/// State shared between a backend task and the UI.
pub struct SessionStatus {
    pub state: ConnState,
    /// Negotiated algorithms from the SSH client, independent of terminal output.
    pub ssh_gateway: Option<String>,
    pub ssh_destination: Option<String>,
    /// Filesystem for the file browser (SFTP of an SSH session, FTP, S3, local).
    pub fs: Option<Arc<dyn RemoteFs>>,
    pub fs_home: String,
    /// Bumped whenever `fs` is replaced so file browsers know to reload.
    pub fs_generation: u64,
    pub monitor: Option<MonitorStats>,
    /// Whether remote monitoring should run (toggled from the file panel's
    /// "Remote monitoring" button; SSH shell sessions watch it).
    pub monitoring: tokio::sync::watch::Sender<bool>,
    pub forwards: Vec<String>,
    /// A question for the user (host key, certificate, ...), shown as a popup.
    pub question: Option<PendingQuestion>,
}

impl SessionStatus {
    /// Publish the session's filesystem unless the session already ended.
    pub fn publish_fs(&mut self, fs: Arc<dyn RemoteFs>, home: String) -> bool {
        if self.state != ConnState::Connected {
            return false;
        }
        self.fs = Some(fs);
        self.fs_home = home;
        self.fs_generation = next_generation();
        true
    }
}

/// Globally unique file-browser generation numbers, so a restarted session can
/// never repeat a value a file browser has already seen.
pub fn next_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Default for SessionStatus {
    fn default() -> Self {
        SessionStatus {
            state: ConnState::Connecting,
            ssh_gateway: None,
            ssh_destination: None,
            fs: None,
            fs_home: String::new(),
            fs_generation: next_generation(),
            monitor: None,
            monitoring: tokio::sync::watch::Sender::new(false),
            forwards: Vec::new(),
            question: None,
        }
    }
}

pub type SharedStatus = Arc<Mutex<SessionStatus>>;

pub fn new_status() -> SharedStatus {
    Arc::new(Mutex::new(SessionStatus::default()))
}

pub fn set_connected(status: &SharedStatus) {
    status.lock().state = ConnState::Connected;
}

/// Mark the session as finished and print the "Session stopped" footer.
pub fn finish(feeder: &Feeder, status: &SharedStatus, reason: &str) {
    {
        let mut s = status.lock();
        if matches!(s.state, ConnState::Disconnected(_)) {
            return;
        }
        feeder.end_clipboard_session();
        s.state = ConnState::Disconnected(reason.to_owned());
        s.ssh_gateway = None;
        s.ssh_destination = None;
        s.fs = None;
        s.fs_generation = next_generation();
        s.monitor = None;
        s.forwards.clear();
        s.question = None;
    }
    // Leave the alternate screen and disable input modes a crashed program may have left on.
    let reset = "\x1b[0m\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?25h";
    let reason_line = if reason.is_empty() {
        String::new()
    } else {
        format!("\x1b[1;31m{reason}\x1b[0m\r\n")
    };
    feeder.print(&format!(
        "{reset}\r\n{reason_line}\r\n\x1b[1;37mSession stopped\x1b[0m\r\n    - Press \x1b[1;32m<Return>\x1b[0m to exit tab\r\n    - Press \x1b[1;32mR\x1b[0m to restart session\r\n    - Press \x1b[1;32mS\x1b[0m to save terminal output to file\r\n"
    ));
}

/// The lines printed when a shell session starts, each behind a thin accent bar.
pub fn session_header(lines: &[String]) -> String {
    lines.iter().map(|line| format!(" \x1b[34m▎\x1b[0m {line}\r\n")).collect()
}

/// A session feature for [`session_header`]: a green dot when on, dimmed when off.
pub fn feature(on: bool, name: &str) -> String {
    if on { format!("\x1b[32m●\x1b[0m {name}") } else { format!("\x1b[2m○ {name}\x1b[0m") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_header_puts_each_line_behind_the_bar() {
        let header = session_header(&["root@host".into(), feature(true, "compression")]);
        assert_eq!(header, " \x1b[34m▎\x1b[0m root@host\r\n \x1b[34m▎\x1b[0m \x1b[32m●\x1b[0m compression\r\n");
        assert_eq!(feature(false, "X11"), "\x1b[2m○ X11\x1b[0m");
    }
}
