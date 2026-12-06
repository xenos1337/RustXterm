//! Local shells: PowerShell, cmd, WSL and Git Bash through the Windows pseudo
//! console (ConPTY); the login shell (`$SHELL`) through a pseudo-terminal on
//! macOS and Linux.

use parking_lot::Mutex;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

use super::{finish, set_connected, SharedStatus};
use crate::config::{DefaultShell, Settings};
use crate::session::{ShellKind, ShellParams};
use crate::terminal::{BackendCmd, Feeder, TermSize};
use crate::util::{git_bash_path, split_command_line, which};

#[derive(Clone, Debug)]
pub struct LocalCommand {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub label: String,
}

fn from_default(shell: DefaultShell) -> ShellKind {
    match shell {
        DefaultShell::PowerShell => ShellKind::PowerShell,
        DefaultShell::Pwsh => ShellKind::Pwsh,
        DefaultShell::Cmd => ShellKind::Cmd,
        DefaultShell::Wsl => ShellKind::Wsl,
        DefaultShell::GitBash => ShellKind::GitBash,
        DefaultShell::System => ShellKind::System,
    }
}

/// A start directory as typed: `~` and `~/...` mean the home folder.
fn start_dir(dir: &str) -> Option<PathBuf> {
    let dir = dir.trim();
    if dir.is_empty() || dir == "~" {
        return dirs::home_dir();
    }
    match dir.strip_prefix("~/").or_else(|| dir.strip_prefix("~\\")) {
        Some(rest) => dirs::home_dir().map(|h| h.join(rest)),
        None => Some(PathBuf::from(dir)),
    }
}

/// Where PowerShell 7 is installed, if it is.
pub fn pwsh_path() -> Option<PathBuf> {
    if cfg!(windows) {
        which("pwsh.exe").or_else(|| {
            let p = PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe");
            p.is_file().then_some(p)
        })
    } else {
        which("pwsh")
    }
}

/// Turn shell session parameters into a concrete command line.
pub fn resolve(params: &ShellParams, settings: &Settings) -> Result<LocalCommand, String> {
    let kind = match params.shell {
        ShellKind::Default => from_default(settings.default_shell),
        other => other,
    };
    // A session saved on another platform.
    let kind = match kind {
        ShellKind::System if cfg!(windows) => from_default(DefaultShell::default()),
        ShellKind::PowerShell if !cfg!(windows) => ShellKind::Pwsh,
        ShellKind::Cmd | ShellKind::Wsl | ShellKind::GitBash if !cfg!(windows) => {
            return Err(format!("{} is only available on Windows: edit the session to pick another shell", kind.label()));
        }
        other => other,
    };
    let cwd = start_dir(&params.start_dir);
    let cmd = match kind {
        ShellKind::Default | ShellKind::PowerShell => LocalCommand {
            program: "powershell.exe".into(),
            args: vec!["-NoLogo".into()],
            cwd,
            label: "PowerShell".into(),
        },
        ShellKind::System => {
            let shell = crate::util::login_shell();
            let label = shell.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "shell".into());
            LocalCommand {
                program: shell.to_string_lossy().into_owned(),
                // Like Terminal.app, macOS shells start as login shells.
                args: if cfg!(target_os = "macos") { vec!["-l".into()] } else { Vec::new() },
                cwd,
                label,
            }
        }
        ShellKind::Pwsh => {
            let exe = pwsh_path().ok_or("PowerShell 7 (pwsh) was not found")?;
            LocalCommand {
                program: exe.to_string_lossy().into_owned(),
                args: vec!["-NoLogo".into()],
                cwd,
                label: "pwsh".into(),
            }
        }
        ShellKind::Cmd => LocalCommand {
            program: "cmd.exe".into(),
            args: Vec::new(),
            cwd,
            label: "cmd".into(),
        },
        ShellKind::Wsl => {
            let mut args = Vec::new();
            let distro = params.argument.trim();
            if !distro.is_empty() {
                args.push("-d".into());
                args.push(distro.to_owned());
            }
            if params.start_dir.trim().is_empty() {
                args.push("--cd".into());
                args.push("~".into());
            }
            LocalCommand {
                program: "wsl.exe".into(),
                args,
                cwd,
                label: if distro.is_empty() { "WSL".into() } else { distro.to_owned() },
            }
        }
        ShellKind::GitBash => {
            let exe = git_bash_path().ok_or("Git Bash (bash.exe) was not found")?;
            LocalCommand {
                program: exe.to_string_lossy().into_owned(),
                args: vec!["--login".into(), "-i".into()],
                cwd,
                label: "Git Bash".into(),
            }
        }
        ShellKind::Custom => {
            let mut parts = split_command_line(&params.argument);
            if parts.is_empty() {
                return Err("The custom shell command is empty".into());
            }
            let program = parts.remove(0);
            let label = PathBuf::from(&program)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| program.clone());
            LocalCommand {
                program,
                args: parts,
                cwd,
                label,
            }
        }
    };
    Ok(cmd)
}

/// Command line for a standalone WSL session.
pub fn wsl_command(params: &crate::session::WslParams) -> anyhow::Result<LocalCommand> {
    anyhow::ensure!(cfg!(windows), "WSL sessions are only available on Windows");
    Ok(resolve_shell_wsl(params.distro.trim(), params.start_dir.trim()))
}

fn resolve_shell_wsl(distro: &str, start_dir: &str) -> LocalCommand {
    let mut args = Vec::new();
    if !distro.is_empty() {
        args.push("-d".into());
        args.push(distro.to_owned());
    }
    args.push("--cd".into());
    args.push(if start_dir.is_empty() { "~".to_owned() } else { start_dir.to_owned() });
    LocalCommand {
        program: "wsl.exe".into(),
        args,
        cwd: dirs::home_dir(),
        label: if distro.is_empty() { "WSL".into() } else { distro.to_owned() },
    }
}

pub fn spawn(
    cmd: LocalCommand,
    size: TermSize,
    feeder: Feeder,
    status: SharedStatus,
) -> anyhow::Result<UnboundedSender<BackendCmd>> {
    let pty = native_pty_system();
    let pair = pty.openpty(PtySize {
        rows: size.rows as u16,
        cols: size.cols as u16,
        pixel_width: 0,
        pixel_height: 0,
    })?;

    let mut builder = CommandBuilder::new(&cmd.program);
    builder.args(&cmd.args);
    if let Some(cwd) = cmd.cwd.as_ref().filter(|p| p.is_dir()) {
        builder.cwd(cwd);
    }
    builder.env("TERM", "xterm-256color");
    builder.env("COLORTERM", "truecolor");
    // Apps started from Finder or a desktop launcher may have no locale: without
    // one, shells and programs fall back to ASCII.
    if cfg!(unix) && ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|v| std::env::var_os(v).is_none_or(|s| s.is_empty())) {
        builder.env("LANG", "en_US.UTF-8");
    }

    let mut child = pair
        .slave
        .spawn_command(builder)
        .map_err(|e| anyhow::anyhow!("failed to start {}: {e}", cmd.program))?;
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>> = Arc::new(Mutex::new(Some(pair.master)));
    let mut killer = child.clone_killer();
    let exit_code: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
    set_connected(&status);

    let (tx, mut rx) = unbounded_channel::<BackendCmd>();

    // Output reader.
    {
        let feeder = feeder.clone();
        let status = status.clone();
        let exit_code = exit_code.clone();
        std::thread::Builder::new()
            .name("pty-reader".into())
            .spawn(move || {
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => feeder.feed(&buf[..n]),
                    }
                }
                // Give the waiter a moment to record the exit code.
                for _ in 0..20 {
                    if exit_code.lock().is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                let reason = match *exit_code.lock() {
                    Some(0) | None => String::new(),
                    Some(code) => format!("Process exited with code {code}"),
                };
                finish(&feeder, &status, &reason);
            })?;
    }

    // Child waiter: once the process exits, close the pseudo console so the
    // reader sees EOF (ConPTY keeps the pipe open otherwise).
    {
        let master = master.clone();
        let exit_code = exit_code.clone();
        std::thread::Builder::new()
            .name("pty-waiter".into())
            .spawn(move || {
                let code = child.wait().map(|s| s.exit_code()).unwrap_or(1);
                *exit_code.lock() = Some(code);
                std::thread::sleep(Duration::from_millis(150));
                master.lock().take();
            })?;
    }

    // Input writer / resize handler.
    std::thread::Builder::new()
        .name("pty-writer".into())
        .spawn(move || {
            while let Some(cmd) = rx.blocking_recv() {
                match cmd {
                    BackendCmd::Input(bytes) => {
                        if writer.write_all(&bytes).is_err() {
                            break;
                        }
                        let _ = writer.flush();
                    }
                    BackendCmd::Resize { cols, rows, .. } => {
                        if let Some(m) = master.lock().as_ref() {
                            let _ = m.resize(PtySize {
                                rows: rows.max(1),
                                cols: cols.max(2),
                                pixel_width: 0,
                                pixel_height: 0,
                            });
                        }
                    }
                    BackendCmd::Close => {
                        let _ = killer.kill();
                        break;
                    }
                }
            }
            // Channel closed (tab closed): make sure the process goes away.
            let _ = killer.kill();
        })?;

    Ok(tx)
}

/// macOS and Linux: real shells through a pseudo-terminal.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::backend::{new_status, ConnState};
    use crate::terminal::Terminal;
    use std::time::Instant;

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(15);
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    #[test]
    fn login_shell_session() {
        let params = ShellParams { shell: ShellKind::System, start_dir: "~".into(), ..Default::default() };
        let cmd = resolve(&params, &Settings::default()).unwrap();
        assert_eq!(PathBuf::from(&cmd.program), crate::util::login_shell());
        assert_eq!(cmd.cwd, dirs::home_dir());
        // Sessions saved on Windows still open: PowerShell becomes pwsh, cmd is refused.
        let cmd_session = ShellParams { shell: ShellKind::Cmd, ..Default::default() };
        assert!(resolve(&cmd_session, &Settings::default()).unwrap_err().contains("only available on Windows"));
    }

    #[test]
    fn shell_runs_in_a_pty() {
        let ctx = egui::Context::default();
        let mut term = Terminal::new(&ctx, &Settings::default());
        term.resize(100, 30, 8.0, 16.0);
        let cmd = LocalCommand {
            program: "/bin/sh".into(),
            args: Vec::new(),
            cwd: Some(std::env::temp_dir()),
            label: "sh".into(),
        };
        let status = new_status();
        let tx = spawn(cmd, term.size, term.feeder(), status.clone()).unwrap();
        term.set_backend(Some(tx.clone()));
        let send = |text: &str| tx.send(BackendCmd::Input(text.as_bytes().to_vec())).unwrap();
        send("echo \"product=$((6*7)) term=$TERM\"; stty size\r");
        wait("command output", || term.buffer_text().contains("product=42 term=xterm-256color"));
        wait("pty size", || term.buffer_text().contains("30 100"));
        // Resizing reaches the program.
        tx.send(BackendCmd::Resize { cols: 80, rows: 24, pixel_width: 0, pixel_height: 0 }).unwrap();
        send("stty size\r");
        wait("new pty size", || term.buffer_text().contains("24 80"));
        send("exit 3\r");
        wait("exit", || matches!(status.lock().state, ConnState::Disconnected(_)));
        assert_eq!(status.lock().state, ConnState::Disconnected("Process exited with code 3".into()));
    }
}
