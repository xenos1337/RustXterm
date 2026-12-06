//! End-to-end checks of the word-editing keys against real local shells through
//! ConPTY: the bytes the keyboard layer sends for Ctrl+Backspace, Ctrl+Delete and
//! Ctrl+Left must edit words in PowerShell (PSReadLine), cmd and bash (WSL, Git
//! Bash). Run with `cargo test keys_e2e -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use egui::{Key, Modifiers};

use super::input::{key_target, key_to_bytes, KeyContext};
use crate::backend::{self, local};
use crate::config::{DefaultShell, Settings};
use crate::session::{SessionKind, ShellKind, ShellParams, WslParams};
use crate::terminal::{BackendCmd, Terminal};

struct Shell {
    term: Terminal,
    tx: tokio::sync::mpsc::UnboundedSender<BackendCmd>,
    keys: KeyContext,
}

impl Shell {
    fn start(program: &str, args: &[&str], kind: &SessionKind) -> Option<Shell> {
        let ctx = egui::Context::default();
        let mut term = Terminal::new(&ctx, &Settings::default());
        term.resize(120, 30, 8.0, 16.0);
        let cmd = local::LocalCommand {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: Some(std::env::temp_dir()),
            label: program.into(),
        };
        let tx = local::spawn(cmd, term.size, term.feeder(), backend::new_status()).ok()?;
        term.set_backend(Some(tx.clone()));
        // The same key context the terminal view builds for this kind of session.
        let keys = KeyContext { target: key_target(kind, DefaultShell::PowerShell), ..Default::default() };
        Some(Shell { term, tx, keys })
    }

    fn text(&self) -> String {
        self.term.buffer_text()
    }

    fn wait_for(&self, needle: &str, secs: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if self.text().contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn send(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(BackendCmd::Input(bytes));
        std::thread::sleep(Duration::from_millis(80));
    }

    fn typed(&self, text: &str) {
        self.send(text.as_bytes().to_vec());
    }

    /// A key press as the terminal view encodes it.
    fn key(&self, key: Key, m: Modifiers) {
        self.send(key_to_bytes(key, m, &self.keys).expect("key has bytes"));
    }

    fn enter(&self) {
        self.key(Key::Enter, Modifiers::NONE);
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.tx.send(BackendCmd::Close);
    }
}

const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };

/// PowerShell and pwsh: PSReadLine's BackwardKillWord, KillWord and BackwardWord.
fn check_psreadline(program: &str, shell: ShellKind) {
    let kind = SessionKind::Shell(ShellParams { shell, ..Default::default() });
    let Some(sh) = Shell::start(program, &["-NoLogo", "-NoProfile"], &kind) else {
        println!("{program} not available");
        return;
    };
    assert!(sh.wait_for("PS ", 30), "no prompt: {}", sh.text());
    std::thread::sleep(Duration::from_millis(800));
    sh.typed("$x='keep drop");
    sh.key(Key::Backspace, CTRL);
    sh.typed("kept'; \"[$x]\"");
    sh.enter();
    assert!(sh.wait_for("[keep kept]", 10), "Ctrl+Backspace in {program}: {}", sh.text());

    sh.typed("\"<one two three>\"");
    sh.key(Key::ArrowLeft, CTRL);
    sh.key(Key::ArrowLeft, CTRL);
    sh.key(Key::Delete, CTRL);
    sh.key(Key::End, Modifiers::NONE);
    sh.enter();
    assert!(sh.wait_for("<one  three>", 10), "Ctrl+Left / Ctrl+Delete in {program}: {}", sh.text());
    println!("----- {program}\n{}", sh.text());
}

#[test]
#[ignore]
fn keys_e2e_powershell() {
    check_psreadline("powershell.exe", ShellKind::PowerShell);
}

#[test]
#[ignore]
fn keys_e2e_pwsh() {
    if crate::util::which("pwsh.exe").is_none() {
        return;
    }
    check_psreadline("pwsh.exe", ShellKind::Pwsh);
}

#[test]
#[ignore]
fn keys_e2e_cmd() {
    let kind = SessionKind::Shell(ShellParams { shell: ShellKind::Cmd, ..Default::default() });
    let sh = Shell::start("cmd.exe", &[], &kind).expect("cmd starts");
    assert!(sh.wait_for(">", 30), "no prompt: {}", sh.text());
    std::thread::sleep(Duration::from_millis(500));
    sh.typed("echo [keep drop");
    sh.key(Key::Backspace, CTRL);
    sh.typed("kept]");
    sh.enter();
    assert!(sh.wait_for("\r\n[keep kept]", 10), "Ctrl+Backspace in cmd: {}", sh.text());
    println!("----- cmd\n{}", sh.text());
}

/// bash's readline: unix-word-rubout (^W), kill-word and backward-word.
fn check_bash(sh: Shell, name: &str) {
    sh.typed("PS1='bash$ '");
    sh.enter();
    assert!(sh.wait_for("bash$ ", 30), "no prompt in {name}: {}", sh.text());
    sh.typed("echo \"[keep drop");
    sh.key(Key::Backspace, CTRL);
    sh.typed("kept]\"");
    sh.enter();
    assert!(sh.wait_for("\n[keep kept]", 10), "Ctrl+Backspace in {name}: {}", sh.text());

    sh.typed("echo \"<one two three>\"");
    sh.key(Key::ArrowLeft, CTRL);
    sh.key(Key::ArrowLeft, CTRL);
    sh.key(Key::Delete, CTRL);
    sh.key(Key::End, Modifiers::NONE);
    sh.enter();
    assert!(sh.wait_for("\n<one  three>", 10), "Ctrl+Left / Ctrl+Delete in {name}: {}", sh.text());

    sh.typed("echo \"<alpha beta>\"");
    sh.key(Key::ArrowLeft, CTRL);
    sh.typed("X");
    sh.enter();
    assert!(sh.wait_for("\n<alpha Xbeta>", 10), "Ctrl+Left in {name}: {}", sh.text());

    // Alt+Backspace (Meta DEL): backward-kill-word.
    sh.typed("echo \"[A drop");
    sh.key(Key::Backspace, Modifiers::ALT);
    sh.typed("B]\"");
    sh.enter();
    assert!(sh.wait_for("\n[A B]", 10), "Alt+Backspace in {name}: {}", sh.text());
    println!("----- {name}\n{}", sh.text());
}

#[test]
#[ignore]
fn keys_e2e_wsl_bash() {
    if crate::util::list_wsl_distros().is_empty() {
        println!("WSL not installed");
        return;
    }
    let kind = SessionKind::Wsl(WslParams::default());
    let sh = Shell::start("wsl.exe", &["--cd", "~", "--", "bash", "--norc", "-i"], &kind).expect("wsl starts");
    std::thread::sleep(Duration::from_secs(2));
    check_bash(sh, "WSL bash");
}

#[test]
#[ignore]
fn keys_e2e_git_bash() {
    let Some(bash) = crate::util::git_bash_path() else {
        println!("Git Bash not installed");
        return;
    };
    let kind = SessionKind::Shell(ShellParams { shell: ShellKind::GitBash, ..Default::default() });
    let bash = bash.to_string_lossy().into_owned();
    let sh = Shell::start(&bash, &["--norc", "-i"], &kind).expect("git bash starts");
    std::thread::sleep(Duration::from_secs(2));
    check_bash(sh, "Git Bash");
}
