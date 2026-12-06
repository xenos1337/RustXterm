//! Shared plumbing for file-browser sessions (FTP, S3, local folders): the task
//! that runs them, prompts typed in the log terminal and saving secrets.

use std::future::Future;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use super::{ask, finish, Answer, Question, SharedStatus};
use crate::config::PasswordPolicy;
use crate::fs::tls::Verifier;
use crate::secrets;
use crate::terminal::{BackendCmd, Feeder};
use crate::util::runtime;

/// Reads answers typed in the session's terminal.
pub struct LinePrompter {
    feeder: Feeder,
    rx: UnboundedReceiver<BackendCmd>,
    /// For questions shown as popups (certificates, saving secrets).
    status: SharedStatus,
}

impl LinePrompter {
    pub fn print(&self, text: &str) {
        self.feeder.print(text);
    }

    /// Read a line typed in the terminal (without echo for secrets). `None` if the
    /// user cancels (Ctrl+C / Ctrl+D) or the tab is closed.
    pub async fn read_line(&mut self, echo: bool) -> Option<String> {
        let mut buf: Vec<u8> = Vec::new();
        // 0 = normal, 1 = after ESC, 2 = inside CSI, 3 = after ESC O,
        // 4 = inside an OSC/DCS/APC/PM/SOS string, 5 = ESC seen inside such a string.
        // Terminal replies (e.g. colour queries) must never end up in a password.
        let mut esc = 0u8;
        loop {
            match self.rx.recv().await {
                None | Some(BackendCmd::Close) => return None,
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

    /// Ask the user in a popup (see [`super::ask`]).
    pub async fn ask(&self, question: Question) -> Answer {
        ask(&self.status, &self.feeder, question).await
    }

    /// Keep the session open until the tab is closed.
    pub async fn wait_close(&mut self) {
        while let Some(cmd) = self.rx.recv().await {
            if matches!(cmd, BackendCmd::Close) {
                break;
            }
        }
    }

    /// If the last TLS handshake failed on an untrusted certificate, ask whether to
    /// trust it (for this session, or always). Returns true to retry.
    pub async fn confirm_certificate(&mut self, verifier: &Verifier, host: &str, port: u16) -> anyhow::Result<bool> {
        let Some(rejection) = verifier.last_rejection.lock().take() else {
            return Ok(false);
        };
        let error = crate::fs::sanitize(&rejection.error);
        self.print(&format!(
            "\x1b[33mThe certificate of {host}:{port} is not trusted: {error}\x1b[0m\r\nSHA-256 fingerprint: {}\r\n",
            rejection.fingerprint
        ));
        let question = Question::UntrustedCertificate {
            host: format!("{host}:{port}"),
            error,
            fingerprint: rejection.fingerprint.clone(),
        };
        match self.ask(question).await {
            Answer::Always => {
                if let Err(e) = crate::fs::tls::remember(host, port, &rejection.fingerprint) {
                    self.print(&format!("\x1b[33mCould not save the certificate: {e}\x1b[0m\r\n"));
                }
                self.print("Certificate accepted and saved.\r\n");
            }
            Answer::Once => self.print("Certificate accepted for this session.\r\n"),
            Answer::Decline => return Ok(false),
        }
        verifier.accept(&rejection.fingerprint);
        Ok(true)
    }
}

/// Offer to save a password/secret that just worked, following the password policy.
pub async fn maybe_save_secret(
    policy: PasswordPolicy,
    key: &str,
    target: &str,
    secret: &str,
    what: &str,
    p: &mut LinePrompter,
) {
    if secret.is_empty() {
        return;
    }
    let save = match policy {
        PasswordPolicy::Never => false,
        PasswordPolicy::Always => true,
        PasswordPolicy::Ask => {
            let question = Question::SaveSecret { what: what.to_owned(), target: target.to_owned() };
            p.ask(question).await == Answer::Always
        }
    };
    if save && let Err(e) = secrets::set_password(key, secret) {
        p.print(&format!("\x1b[33mCould not save the {what}: {e}\x1b[0m\r\n"));
    }
}

/// Run a file-browser session task. `run` returns the reason the session ended.
/// Dropping the returned sender (tab closed or restarted) cancels the task.
pub fn spawn_session<F, Fut>(feeder: Feeder, status: SharedStatus, run: F) -> UnboundedSender<BackendCmd>
where
    F: FnOnce(LinePrompter) -> Fut + Send + 'static,
    Fut: Future<Output = anyhow::Result<String>> + Send + 'static,
{
    let (tx, rx) = unbounded_channel();
    let weak = tx.downgrade();
    let prompter = LinePrompter {
        feeder: feeder.clone(),
        rx,
        status: status.clone(),
    };
    runtime().spawn(async move {
        let abandoned = async move {
            while weak.strong_count() > 0 {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        };
        let reason = tokio::select! {
            result = run(prompter) => match result {
                Ok(reason) => reason,
                Err(e) => format!("{e:#}"),
            },
            _ = abandoned => String::new(),
        };
        finish(&feeder, &status, &reason);
    });
    tx
}
