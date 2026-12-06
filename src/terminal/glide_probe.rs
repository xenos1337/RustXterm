//! Experiment behind the smooth-cursor rules: drive real shells (PowerShell,
//! cmd, bash and vim in WSL) through ConPTY, and after every key print how the
//! cursor moved, how much output arrived, whether the screen was scrolled or
//! redrawn, and what the glide rules decide. Run with
//! `cargo test glide_probe -- --ignored --nocapture --test-threads 1`.

use std::time::Duration;

use alacritty_terminal::term::TermDamage;
use egui::vec2;

use super::smooth::{self, glides};
use super::{BackendCmd, Terminal};
use crate::backend::{self, local};
use crate::config::Settings;

struct Probe {
    term: Terminal,
    tx: tokio::sync::mpsc::UnboundedSender<BackendCmd>,
    last: Option<(i32, usize)>,
    bytes: u64,
    glided: usize,
    snapped: usize,
}

impl Probe {
    fn start(program: &str, args: &[&str]) -> Option<Probe> {
        let ctx = egui::Context::default();
        let mut term = Terminal::new(&ctx, &Settings::default());
        term.resize(100, 30, 8.0, 16.0);
        let cmd = local::LocalCommand {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: std::env::temp_dir().into(),
            label: program.into(),
        };
        let tx = local::spawn(cmd, term.size, term.feeder(), backend::new_status()).ok()?;
        term.set_backend(Some(tx.clone()));
        Some(Probe { term, tx, last: None, bytes: 0, glided: 0, snapped: 0 })
    }

    fn wait_for(&self, needle: &str, secs: u64) -> bool {
        for _ in 0..secs * 20 {
            if self.term.buffer_text().contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Forget what happened so far (startup output).
    fn settle(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
        self.sample(None);
    }

    /// Send `bytes` like one key press, wait for the echo, then report.
    fn key(&mut self, label: &str, bytes: &[u8]) {
        let _ = self.tx.send(BackendCmd::Input(bytes.to_vec()));
        std::thread::sleep(Duration::from_millis(120));
        self.sample(Some(label));
    }

    fn sample(&mut self, label: Option<&str>) {
        let (full, cell, visible) = {
            let mut core = self.term.core.lock();
            let full = matches!(core.term.damage(), TermDamage::Full);
            core.term.reset_damage();
            let content = core.term.renderable_content();
            let c = content.cursor;
            let row = c.point.line.0 + content.display_offset as i32;
            (full, (row, c.point.column.0), c.shape != alacritty_terminal::vte::ansi::CursorShape::Hidden)
        };
        let total = self.term.output_count();
        let bytes = total - self.bytes;
        self.bytes = total;
        let prev = self.last.replace(cell);
        let Some(label) = label else { return };
        let Some(prev) = prev else { return };
        let from = vec2(prev.1 as f32, prev.0 as f32);
        let to = vec2(cell.1 as f32, cell.0 as f32);
        let decision = if from == to {
            "-"
        } else if full {
            "snap (scrolled/redrawn)"
        } else if bytes > smooth::HEAVY_OUTPUT {
            "snap (heavy output)"
        } else if glides(from, to) {
            "GLIDE"
        } else {
            "snap (far)"
        };
        match decision {
            "GLIDE" => self.glided += 1,
            "-" => {}
            _ => self.snapped += 1,
        }
        println!(
            "{label:<22} ({:>2},{:>3}) -> ({:>2},{:>3})  dy {:>3} dx {:>4}  {:>6} B  {}  {}{decision}",
            prev.0,
            prev.1,
            cell.0,
            cell.1,
            cell.0 - prev.0,
            cell.1 as i64 - prev.1 as i64,
            bytes,
            if full { "full" } else { "part" },
            if visible { "" } else { "[hidden] " },
        );
    }

    fn typed(&mut self, text: &str) {
        for c in text.chars() {
            self.key(&format!("type {c:?}"), c.to_string().as_bytes());
        }
    }

    fn summary(&self, name: &str) {
        println!("== {name}: {} glides, {} snaps\n", self.glided, self.snapped);
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.tx.send(BackendCmd::Close);
    }
}

#[test]
#[ignore]
fn glide_probe_powershell() {
    let Some(mut p) = Probe::start("powershell.exe", &["-NoLogo", "-NoProfile"]) else { return };
    assert!(p.wait_for("PS ", 30));
    p.settle(1500);
    println!("----- powershell (PSReadLine)");
    p.typed("Get-Chi");
    p.key("Tab (complete)", b"\t");
    p.key("Backspace", b"\x7f");
    p.key("Backspace", b"\x7f");
    p.key("Left", b"\x1b[D");
    p.key("Left", b"\x1b[D");
    p.key("Home", b"\x1b[H");
    p.key("End", b"\x1b[F");
    p.key("Ctrl+Left (word)", b"\x1b[1;5D");
    p.key("Escape (clear line)", b"\x1b");
    p.typed("echo hi");
    p.key("Enter (1 line out)", b"\r");
    p.key("Up (history)", b"\x1b[A");
    p.key("Escape", b"\x1b");
    p.typed("dir");
    p.key("Enter (listing)", b"\r");
    std::thread::sleep(Duration::from_millis(800));
    p.sample(Some("after listing"));
    p.typed("1..400");
    p.key("Enter (heavy output)", b"\r");
    std::thread::sleep(Duration::from_millis(1500));
    p.sample(Some("after heavy output"));
    p.typed(&"x".repeat(5));
    p.summary("powershell");
}

#[test]
#[ignore]
fn glide_probe_cmd() {
    let Some(mut p) = Probe::start("cmd.exe", &[]) else { return };
    assert!(p.wait_for(">", 30));
    p.settle(800);
    println!("----- cmd");
    p.typed("echo hello");
    p.key("Backspace", b"\x08");
    p.key("Left", b"\x1b[D");
    p.key("Home", b"\x1b[H");
    p.key("End", b"\x1b[F");
    p.key("Enter", b"\r");
    p.typed("ver");
    p.key("Enter", b"\r");
    p.summary("cmd");
}

#[test]
#[ignore]
fn glide_probe_wsl_vim() {
    if crate::util::list_wsl_distros().is_empty() {
        return;
    }
    let Some(mut p) = Probe::start("wsl.exe", &["--cd", "~", "--", "bash", "--norc", "-i"]) else { return };
    std::thread::sleep(Duration::from_secs(3));
    let _ = p.tx.send(BackendCmd::Input(b"PS1='bash$ '\r".to_vec()));
    assert!(p.wait_for("bash$ ", 30));
    p.settle(500);
    println!("----- bash (readline)");
    p.typed("ls -la");
    p.key("Ctrl+A", b"\x01");
    p.key("Ctrl+E", b"\x05");
    p.key("Alt+B (word)", b"\x1bb");
    p.key("Ctrl+U", b"\x15");
    p.typed("seq 3");
    p.key("Enter", b"\r");
    // A long line that wraps at 100 columns.
    p.typed(&"w".repeat(110));
    p.key("Ctrl+U", b"\x15");
    p.summary("bash");

    // With GLIDE_LOG_DIR set, `script` also records vim's raw output (as an SSH
    // client would get it, without ConPTY in between) for `glide_probe_vim_raw_replay`.
    let dir = log_dir();
    let vim: &[u8] = match &dir {
        Some(dir) => {
            let _ = std::fs::create_dir_all(dir);
            b"script -q --log-io /tmp/rxvim.io --log-timing /tmp/rxvim.tm -c 'vim -u NONE -N /etc/services'\r"
        }
        None => b"vim -u NONE -N /etc/services\r",
    };
    let _ = p.tx.send(BackendCmd::Input(vim.to_vec()));
    std::thread::sleep(Duration::from_millis(2000));
    p.sample(None);
    println!("----- vim");
    for (label, key) in [
        ("j", &b"j"[..]),
        ("j", b"j"),
        ("j", b"j"),
        ("k", b"k"),
        ("w", b"w"),
        ("w", b"w"),
        ("w", b"w"),
        ("b", b"b"),
        ("l", b"l"),
        ("l", b"l"),
        ("h", b"h"),
        ("$", b"$"),
        ("0", b"0"),
        ("} (paragraph)", b"}"),
        ("G (end)", b"G"),
        ("gg (top)", b"gg"),
        ("Ctrl+D (half page)", b"\x04"),
        ("Ctrl+E (scroll 1)", b"\x05"),
        ("j at bottom", b"30j"),
        ("j", b"j"),
        ("o (open line)", b"o"),
    ] {
        p.key(label, key);
    }
    p.typed("insert");
    p.key("Backspace", b"\x7f");
    p.key("Escape", b"\x1b");
    p.key("u (undo)", b"u");
    p.key(":q!", b":q!\r");
    p.summary("vim");
    if let Some(dir) = dir {
        let copy = format!("cp /tmp/rxvim.io /tmp/rxvim.tm \"$(wslpath '{}')\"; rm /tmp/rxvim.*\r", dir.display());
        let _ = p.tx.send(BackendCmd::Input(copy.into_bytes()));
        std::thread::sleep(Duration::from_millis(1500));
    }
}

/// Where the raw vim recording goes (`GLIDE_LOG_DIR`; no recording without it).
fn log_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("GLIDE_LOG_DIR").map(Into::into)
}

/// Replay vim's raw output recorded by `glide_probe_wsl_vim` key by key (as it
/// would arrive over SSH) and report what the glide rules decide.
#[test]
#[ignore]
fn glide_probe_vim_raw_replay() {
    let Some(dir) = log_dir() else { return };
    let (Ok(io), Ok(timing)) = (std::fs::read(dir.join("rxvim.io")), std::fs::read_to_string(dir.join("rxvim.tm"))) else {
        return;
    };
    let ctx = egui::Context::default();
    let mut term = Terminal::new(&ctx, &Settings::default());
    term.resize(100, 30, 8.0, 16.0);
    let mut probe_last: Option<(i32, usize)> = None;
    let mut bytes = 0u64;
    // The log may start with a header line that the timing file does not count.
    let counted: usize = timing
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            matches!(f.next(), Some("I" | "O")).then(|| f.nth(1)?.parse::<usize>().ok()).flatten()
        })
        .sum();
    let mut at = io.iter().position(|b| *b == b'\n').map_or(0, |i| i + 1);
    if io.len() < at + counted {
        at = 0;
    }
    println!("----- vim (raw output, {} bytes)", counted);
    let mut pending_input = String::new();
    for line in timing.lines() {
        let mut f = line.split_whitespace();
        let (Some(kind), Some(_delay), Some(n)) = (f.next(), f.next(), f.next().and_then(|n| n.parse::<usize>().ok())) else {
            continue;
        };
        let chunk = &io[at.min(io.len())..(at + n).min(io.len())];
        at += n;
        match kind {
            "O" => {
                term.feeder().feed(chunk);
                bytes += n as u64;
            }
            "I" => {
                // Report the state the previous key left, then start the next key.
                let (full, cell) = {
                    let mut core = term.core.lock();
                    let full = matches!(core.term.damage(), TermDamage::Full);
                    core.term.reset_damage();
                    let content = core.term.renderable_content();
                    let c = content.cursor;
                    (full, (c.point.line.0 + content.display_offset as i32, c.point.column.0))
                };
                if let Some(prev) = probe_last.replace(cell) {
                    let from = vec2(prev.1 as f32, prev.0 as f32);
                    let to = vec2(cell.1 as f32, cell.0 as f32);
                    let decision = if from == to {
                        "-"
                    } else if full {
                        "snap (scrolled/redrawn)"
                    } else if bytes > smooth::HEAVY_OUTPUT {
                        "snap (heavy output)"
                    } else if glides(from, to) {
                        "GLIDE"
                    } else {
                        "snap (far)"
                    };
                    println!(
                        "{pending_input:<10} ({:>2},{:>3}) -> ({:>2},{:>3})  {:>6} B  {}  {decision}",
                        prev.0,
                        prev.1,
                        cell.0,
                        cell.1,
                        bytes,
                        if full { "full" } else { "part" }
                    );
                }
                bytes = 0;
                pending_input = String::from_utf8_lossy(chunk).escape_debug().to_string();
            }
            _ => {}
        }
    }
}
