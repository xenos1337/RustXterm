//! A tiny fake line-based shell used to exercise terminal emulation:
//! echo + line editing, colors/unicode, scrollback, alternate screen,
//! mouse reporting, OSC title and bell.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::mem::take;

use russh::server::Msg;
use russh::{Channel, ChannelMsg, ChannelWriteHalf};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::sync::watch;

use crate::session::{ChanCtx, PtyInfo};

const HELP: &str = "\
Commands:\r
  help            this help\r
  echo <text>     print <text>\r
  size            print the pty size (cols x rows) as last reported by window-change\r
  colors          16 ANSI colors, 256-color palette, truecolor gradient, text\r
                  attributes, box drawing, CJK and emoji\r
  seq N           print 1..N as fast as possible (scrollback test; Ctrl-C stops)\r
  alt             switch to the alternate screen, draw a box, any key returns\r
  mouse [drag|all] enable SGR mouse reporting and echo mouse events ('q' quits)\r
  title <text>    set the window title (OSC 0)\r
  bell            ring the bell (BEL)\r
  env             show the environment variables sent by the client\r
  clear           clear the screen\r
  exit [code]     exit with the given status (default 0)\r
Line editing: Backspace (0x7f/0x08), Ctrl-C, Ctrl-U, Ctrl-L, Ctrl-D (on empty line).\r
";

/// One unit of keyboard/mouse input.
#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Char(char),
    Ctrl(u8),
    /// A complete escape sequence, including the leading ESC.
    Esc(Vec<u8>),
}

#[derive(Default)]
struct Tokenizer {
    buf: Vec<u8>,
}

impl Tokenizer {
    fn feed(&mut self, data: &[u8], out: &mut VecDeque<Tok>) {
        self.buf.extend_from_slice(data);
        let buf = &self.buf;
        let mut i = 0;
        while i < buf.len() {
            let b = buf[i];
            if b == 0x1b {
                match escape_len(&buf[i..]) {
                    Some(n) => {
                        out.push_back(Tok::Esc(buf[i..i + n].to_vec()));
                        i += n;
                    }
                    // A lone ESC at the end of a write is the Escape key itself.
                    None if buf.len() - i == 1 && data.len() <= 1 => {
                        out.push_back(Tok::Esc(vec![0x1b]));
                        i += 1;
                    }
                    None => break,
                }
            } else if b < 0x20 || b == 0x7f {
                out.push_back(Tok::Ctrl(b));
                i += 1;
            } else {
                let need = match b {
                    0x00..=0x7f => 1,
                    0xc0..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf7 => 4,
                    _ => {
                        i += 1;
                        continue;
                    }
                };
                if i + need > buf.len() {
                    break;
                }
                if let Ok(s) = std::str::from_utf8(&buf[i..i + need])
                    && let Some(c) = s.chars().next()
                {
                    out.push_back(Tok::Char(c));
                }
                i += need;
            }
        }
        self.buf.drain(..i);
    }
}

/// Length of the escape sequence at the start of `s` (which begins with ESC),
/// or None if more bytes are needed.
fn escape_len(s: &[u8]) -> Option<usize> {
    let second = *s.get(1)?;
    match second {
        b'[' => {
            // Legacy X10 mouse: ESC [ M Cb Cx Cy
            if s.get(2) == Some(&b'M') {
                return if s.len() >= 6 { Some(6) } else { None };
            }
            for (j, &c) in s.iter().enumerate().skip(2) {
                match c {
                    0x20..=0x3f => continue,
                    0x40..=0x7e => return Some(j + 1),
                    _ => return Some(j),
                }
            }
            None
        }
        b'O' => {
            if s.len() >= 3 {
                Some(3)
            } else {
                None
            }
        }
        b']' | b'P' | b'_' => {
            for j in 2..s.len() {
                if s[j] == 0x07 {
                    return Some(j + 1);
                }
                if s[j] == 0x1b && s.get(j + 1) == Some(&b'\\') {
                    return Some(j + 2);
                }
            }
            None
        }
        _ => Some(2),
    }
}

fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD)
}

fn printable(bytes: &[u8]) -> String {
    let mut s = String::new();
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\x1b' => s.push_str("ESC"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(s, "^{}", ((c as u8) + 0x40) as char);
                }
                '\x7f' => s.push_str("^?"),
                c => s.push(c),
            }
        }
        for b in chunk.invalid() {
            let _ = write!(s, "\\x{b:02x}");
        }
    }
    s
}

fn describe_mouse(seq: &[u8]) -> Option<String> {
    let (b, x, y, pressed, raw) = if let Some(body) = seq.strip_prefix(b"\x1b[<") {
        let (&last, params) = body.split_last()?;
        if last != b'M' && last != b'm' {
            return None;
        }
        let params = std::str::from_utf8(params).ok()?;
        let mut it = params.split(';').map(|p| p.parse::<u32>().ok());
        let (b, x, y) = (it.next()??, it.next()??, it.next()??);
        (b, x, y, last == b'M', format!("SGR {}", printable(seq)))
    } else if seq.len() == 6 && seq.starts_with(b"\x1b[M") {
        let b = u32::from(seq[3]).saturating_sub(32);
        let x = u32::from(seq[4]).saturating_sub(32);
        let y = u32::from(seq[5]).saturating_sub(32);
        (b, x, y, b & 3 != 3, "legacy X10".to_string())
    } else {
        return None;
    };
    let wheel = b & 64 != 0;
    let motion = b & 32 != 0;
    let button = match (wheel, b & 3) {
        (true, 0) => "wheel-up",
        (true, 1) => "wheel-down",
        (true, 2) => "wheel-left",
        (true, _) => "wheel-right",
        (false, 0) => "left",
        (false, 1) => "middle",
        (false, 2) => "right",
        (false, _) => "no-button",
    };
    let action = if wheel {
        "scroll"
    } else if motion {
        "motion"
    } else if pressed {
        "press"
    } else {
        "release"
    };
    let mut mods = Vec::new();
    if b & 4 != 0 {
        mods.push("shift");
    }
    if b & 8 != 0 {
        mods.push("alt");
    }
    if b & 16 != 0 {
        mods.push("ctrl");
    }
    let mods = if mods.is_empty() {
        String::new()
    } else {
        format!(" +{}", mods.join("+"))
    };
    Some(format!(
        "mouse {action:<7} {button:<10} col={x:<4} row={y:<4}{mods}  [{raw}]"
    ))
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (u8, u8, u8) {
    let c = v * s;
    let hp = (h / 60.0) % 6.0;
    let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to = |f: f64| ((f + m) * 255.0).round() as u8;
    (to(r), to(g), to(b))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Line,
    Alt,
    Mouse,
}

enum Action {
    None,
    Exit(u32),
    Seq(u64),
}

enum SeqResult {
    Done,
    Interrupted,
    Closed,
}

/// Channel writer that gives up as soon as the channel is closed (so a big
/// `seq` never hangs on a dead window).
struct Out {
    wr: ChannelWriteHalf<Msg>,
    closed: watch::Receiver<bool>,
}

impl Out {
    async fn send(&mut self, data: Vec<u8>) -> bool {
        if data.is_empty() {
            return true;
        }
        let already_closed = *self.closed.borrow();
        if already_closed {
            return false;
        }
        tokio::select! {
            r = self.wr.data_bytes(data) => r.is_ok(),
            _ = wait_closed(&mut self.closed) => false,
        }
    }
}

async fn wait_closed(rx: &mut watch::Receiver<bool>) {
    loop {
        let closed = *rx.borrow_and_update();
        if closed || rx.changed().await.is_err() {
            return;
        }
    }
}

struct Shell {
    ctx: ChanCtx,
    has_pty: bool,
    term: String,
    cols: u32,
    rows: u32,
    px_w: u32,
    px_h: u32,
    env: Vec<(String, String)>,
    line: String,
    mode: Mode,
    tokenizer: Tokenizer,
    pending: VecDeque<Tok>,
    last_cr: bool,
    eof: bool,
}

pub async fn run(
    channel: Channel<Msg>,
    ctx: ChanCtx,
    pty: Option<PtyInfo>,
    env: Vec<(String, String)>,
) {
    let (mut rd, wr) = channel.split();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<ChannelMsg>();
    let (closed_tx, closed_rx) = watch::channel(false);
    // Pump channel messages into an unbounded queue so that slow output never
    // stalls the SSH session loop.
    tokio::spawn(async move {
        while let Some(msg) = rd.wait().await {
            let close = matches!(msg, ChannelMsg::Close);
            if ev_tx.send(msg).is_err() || close {
                break;
            }
        }
        let _ = closed_tx.send(true);
    });
    let mut out = Out {
        wr,
        closed: closed_rx,
    };

    let pty_desc = match &pty {
        Some(p) => format!("pty {} {}x{}", p.term, p.cols, p.rows),
        None => "no pty".to_string(),
    };
    ctx.log(format!("shell started ({pty_desc})"));
    let mut sh = Shell {
        has_pty: pty.is_some(),
        term: pty.as_ref().map(|p| p.term.clone()).unwrap_or_default(),
        cols: pty.as_ref().map_or(0, |p| p.cols),
        rows: pty.as_ref().map_or(0, |p| p.rows),
        px_w: pty.as_ref().map_or(0, |p| p.px_w),
        px_h: pty.as_ref().map_or(0, |p| p.px_h),
        env,
        line: String::new(),
        mode: Mode::Line,
        tokenizer: Tokenizer::default(),
        pending: VecDeque::new(),
        last_cr: false,
        eof: false,
        ctx,
    };

    let mut buf = Vec::new();
    sh.welcome(&mut buf);
    if !out.send(take(&mut buf)).await {
        return;
    }

    loop {
        while let Some(tok) = sh.pending.pop_front() {
            match sh.handle_token(tok, &mut buf) {
                Action::None => {}
                Action::Seq(n) => {
                    if !out.send(take(&mut buf)).await {
                        return;
                    }
                    match sh.stream_seq(n, &mut out, &mut ev_rx).await {
                        SeqResult::Done => {}
                        SeqResult::Interrupted => buf.extend_from_slice(b"^C\r\n"),
                        SeqResult::Closed => return,
                    }
                    sh.prompt(&mut buf);
                }
                Action::Exit(code) => {
                    let _ = out.send(take(&mut buf)).await;
                    finish(&out, &sh.ctx, code).await;
                    return;
                }
            }
        }
        if !out.send(take(&mut buf)).await {
            return;
        }
        if sh.eof {
            sh.ctx.log("shell: EOF from client, exiting");
            finish(&out, &sh.ctx, 0).await;
            return;
        }
        let Some(msg) = ev_rx.recv().await else {
            return;
        };
        sh.on_msg(msg, &mut buf);
    }
}

async fn finish(out: &Out, ctx: &ChanCtx, code: u32) {
    let _ = out.wr.exit_status(code).await;
    let _ = out.wr.eof().await;
    let _ = out.wr.close().await;
    ctx.log(format!("shell exited with status {code}"));
}

impl Shell {
    /// Returns false if the channel is gone.
    fn on_msg(&mut self, msg: ChannelMsg, buf: &mut Vec<u8>) -> bool {
        match msg {
            ChannelMsg::Data { data } => self.tokenizer.feed(&data, &mut self.pending),
            ChannelMsg::WindowChange {
                col_width,
                row_height,
                pix_width,
                pix_height,
            } => {
                self.cols = col_width;
                self.rows = row_height;
                self.px_w = pix_width;
                self.px_h = pix_height;
                if self.mode == Mode::Alt {
                    self.draw_alt(buf);
                }
            }
            ChannelMsg::Eof => self.eof = true,
            ChannelMsg::Close => return false,
            _ => {}
        }
        true
    }

    fn prompt_str(&self) -> String {
        format!("{}@test-sshd:~$ ", self.ctx.user)
    }

    fn prompt(&self, buf: &mut Vec<u8>) {
        buf.extend_from_slice(self.prompt_str().as_bytes());
    }

    fn welcome(&self, buf: &mut Vec<u8>) {
        buf.extend_from_slice(
            b"Welcome to test-sshd, the RustXterm end-to-end test server.\r\nType 'help' for the list of commands.\r\n",
        );
        self.prompt(buf);
    }

    fn handle_token(&mut self, tok: Tok, buf: &mut Vec<u8>) -> Action {
        match self.mode {
            Mode::Alt => {
                self.mode = Mode::Line;
                buf.extend_from_slice(b"\x1b[?25h\x1b[?1049l");
                buf.extend_from_slice(b"Back from the alternate screen.\r\n");
                self.prompt(buf);
                return Action::None;
            }
            Mode::Mouse => return self.mouse_token(tok, buf),
            Mode::Line => {}
        }
        let after_cr = std::mem::replace(&mut self.last_cr, tok == Tok::Ctrl(b'\r'));
        match tok {
            Tok::Char(c) => {
                self.line.push(c);
                if self.has_pty {
                    let mut tmp = [0u8; 4];
                    buf.extend_from_slice(c.encode_utf8(&mut tmp).as_bytes());
                }
            }
            Tok::Ctrl(b'\r') => return self.enter(buf),
            Tok::Ctrl(b'\n') => {
                if !after_cr {
                    return self.enter(buf);
                }
            }
            Tok::Ctrl(0x7f) | Tok::Ctrl(0x08) => {
                if let Some(c) = self.line.pop()
                    && self.has_pty
                {
                    if is_wide(c) {
                        buf.extend_from_slice(b"\x08\x08  \x08\x08");
                    } else {
                        buf.extend_from_slice(b"\x08 \x08");
                    }
                }
            }
            Tok::Ctrl(0x03) => {
                self.line.clear();
                buf.extend_from_slice(b"^C\r\n");
                self.prompt(buf);
            }
            Tok::Ctrl(0x04) => {
                if self.line.is_empty() {
                    buf.extend_from_slice(b"logout\r\n");
                    return Action::Exit(0);
                }
            }
            Tok::Ctrl(0x0c) => {
                buf.extend_from_slice(b"\x1b[H\x1b[2J");
                self.prompt(buf);
                buf.extend_from_slice(self.line.as_bytes());
            }
            Tok::Ctrl(0x15) => {
                self.line.clear();
                buf.extend_from_slice(b"\r\x1b[K");
                self.prompt(buf);
            }
            Tok::Ctrl(b'\t') => buf.push(0x07),
            Tok::Ctrl(_) | Tok::Esc(_) => {}
        }
        Action::None
    }

    fn enter(&mut self, buf: &mut Vec<u8>) -> Action {
        // Without a pty the input is not echoed, so the newline isn't either.
        if self.has_pty {
            buf.extend_from_slice(b"\r\n");
        }
        let line = take(&mut self.line);
        let line = line.trim();
        if !line.is_empty() {
            self.ctx.log(format!("shell command: {line:?}"));
        }
        let action = self.run_command(line, buf);
        if matches!(action, Action::None) && self.mode == Mode::Line {
            self.prompt(buf);
        }
        action
    }

    fn run_command(&mut self, line: &str, buf: &mut Vec<u8>) -> Action {
        let (cmd, rest) = match line.split_once(char::is_whitespace) {
            Some((c, r)) => (c, r.trim_start()),
            None => (line, ""),
        };
        let mut s = String::new();
        match cmd {
            "" => {}
            "help" => s.push_str(HELP),
            "echo" => {
                s.push_str(rest);
                s.push_str("\r\n");
            }
            "size" => {
                if self.has_pty {
                    let _ = write!(
                        s,
                        "{}x{} (cols x rows; term={}, pixels={}x{})\r\n",
                        self.cols, self.rows, self.term, self.px_w, self.px_h
                    );
                } else {
                    s.push_str("size: no pty allocated\r\n");
                }
            }
            "colors" | "colours" => self.colors(&mut s),
            "seq" => match rest.parse::<u64>() {
                Ok(n) => return Action::Seq(n),
                Err(_) => s.push_str("seq: usage: seq N\r\n"),
            },
            "alt" => {
                self.mode = Mode::Alt;
                buf.extend_from_slice(b"\x1b[?1049h\x1b[?25l");
                self.draw_alt(buf);
            }
            "mouse" => {
                let (enable, what) = match rest {
                    "drag" => ("\x1b[?1000h\x1b[?1002h\x1b[?1006h", "clicks + drags"),
                    "all" => ("\x1b[?1000h\x1b[?1003h\x1b[?1006h", "clicks + all motion"),
                    _ => ("\x1b[?1000h\x1b[?1006h", "clicks + wheel"),
                };
                self.mode = Mode::Mouse;
                s.push_str(enable);
                let _ = write!(
                    s,
                    "Mouse reporting ON ({what}, SGR 1006). Click or scroll in the terminal; press 'q' to quit.\r\n"
                );
            }
            "title" => {
                let _ = write!(s, "\x1b]0;{rest}\x07title set to {rest:?}\r\n");
            }
            "bell" => s.push_str("\x07bell sent (BEL)\r\n"),
            "env" => {
                let _ = write!(s, "TERM={}\r\n", self.term);
                for (k, v) in &self.env {
                    let _ = write!(s, "{k}={v}\r\n");
                }
                if self.env.is_empty() {
                    s.push_str("(no env requests received)\r\n");
                }
            }
            "clear" => s.push_str("\x1b[H\x1b[2J"),
            "exit" | "logout" => {
                let code = rest.parse::<u32>().unwrap_or(0);
                buf.extend_from_slice(b"logout\r\n");
                return Action::Exit(code);
            }
            other => {
                let _ = write!(s, "{other}: command not found\r\n");
            }
        }
        buf.extend_from_slice(s.as_bytes());
        Action::None
    }

    fn colors(&self, s: &mut String) {
        s.push_str("16 ANSI colors (foreground):\r\n  ");
        for i in 0..8 {
            let _ = write!(s, "\x1b[3{i}m color{i} \x1b[0m");
        }
        s.push_str("\r\n  ");
        for i in 0..8 {
            let _ = write!(s, "\x1b[9{i}m bright{i}\x1b[0m");
        }
        s.push_str("\r\n16 ANSI colors (background):\r\n  ");
        for i in 0..8 {
            let _ = write!(s, "\x1b[4{i}m  {i:<2}  \x1b[0m");
        }
        s.push_str("\r\n  ");
        for i in 0..8 {
            let _ = write!(s, "\x1b[10{i}m  {:<2}  \x1b[0m", i + 8);
        }
        s.push_str("\r\n256-color palette:\r\n  ");
        for n in 0..16 {
            let _ = write!(s, "\x1b[48;5;{n}m  ");
        }
        s.push_str("\x1b[0m\r\n");
        for row in 0..6 {
            s.push_str("  ");
            for col in 0..36 {
                let n = 16 + row * 36 + col;
                let _ = write!(s, "\x1b[48;5;{n}m  ");
            }
            s.push_str("\x1b[0m\r\n");
        }
        s.push_str("  ");
        for n in 232..=255 {
            let _ = write!(s, "\x1b[48;5;{n}m   ");
        }
        s.push_str("\x1b[0m\r\nTruecolor (24-bit) gradients:\r\n  ");
        let width = if self.cols >= 20 {
            (self.cols - 4).min(96) as usize
        } else {
            72
        };
        for i in 0..width {
            let t = i as f64 / (width - 1) as f64;
            let r = (255.0 * t) as u8;
            let _ = write!(s, "\x1b[48;2;{r};{};{}m ", 255 - r, 128);
        }
        s.push_str("\x1b[0m\r\n  ");
        for i in 0..width {
            let (r, g, b) = hsv_to_rgb(360.0 * i as f64 / width as f64, 1.0, 1.0);
            let _ = write!(s, "\x1b[48;2;{r};{g};{b}m ");
        }
        s.push_str("\x1b[0m\r\n  ");
        for i in 0..width {
            let v = (255.0 * i as f64 / (width - 1) as f64) as u8;
            let _ = write!(s, "\x1b[38;2;{v};{v};{v}m█");
        }
        s.push_str("\x1b[0m\r\nText attributes:\r\n  ");
        s.push_str(
            "\x1b[1mbold\x1b[0m \x1b[2mdim\x1b[0m \x1b[3mitalic\x1b[0m \x1b[4munderline\x1b[0m \
             \x1b[1;3;4mbold+italic+underline\x1b[0m \x1b[7minverse\x1b[0m \x1b[9mstrikethrough\x1b[0m \
             \x1b[5mblink\x1b[0m \x1b[8mhidden\x1b[0m(hidden)\r\n",
        );
        s.push_str("Box drawing:\r\n");
        s.push_str("  ┌──────────┬──────────┐  ╔══════╗  ╭──────╮\r\n");
        s.push_str("  │ cell one │ cell two │  ║ dbl  ║  │ arc  │\r\n");
        s.push_str("  ├──────────┼──────────┤  ╚══════╝  ╰──────╯\r\n");
        s.push_str("  │ ░░▒▒▓▓██ │ ▁▂▃▄▅▆▇█ │\r\n");
        s.push_str("  └──────────┴──────────┘\r\n");
        s.push_str("CJK (double width): 你好，世界  こんにちは  안녕하세요\r\n");
        s.push_str("Emoji: 😀 🚀 👍 🎉 🔥 ✅ ❤️  (flags: 🇯🇵 🇺🇸)\r\n");
        s.push_str("Combining: e\u{301} a\u{308} n\u{303}   Arrows: ← ↑ → ↓ ⇐ ⇒   Powerline: \u{e0b0} \u{e0b2}\r\n");
    }

    fn draw_alt(&self, buf: &mut Vec<u8>) {
        let cols = if self.cols > 0 { self.cols } else { 80 } as usize;
        let rows = if self.rows > 0 { self.rows } else { 24 } as usize;
        let mut s = String::from("\x1b[H\x1b[2J");
        // Corner markers make it easy to see whether the whole grid is used.
        let _ = write!(s, "\x1b[1;1HTL\x1b[1;{}HTR", cols.saturating_sub(1).max(1));
        let _ = write!(
            s,
            "\x1b[{rows};1HBL\x1b[{rows};{}HBR",
            cols.saturating_sub(1).max(1)
        );
        let lines = [
            "test-sshd alternate screen".to_string(),
            String::new(),
            format!("terminal size: {cols} x {rows}"),
            "resize the window to redraw".to_string(),
            String::new(),
            "press any key to return".to_string(),
        ];
        let w = cols.saturating_sub(4).clamp(10, 50);
        let h = (lines.len() + 2).min(rows.max(3));
        let top = rows.saturating_sub(h) / 2 + 1;
        let left = cols.saturating_sub(w) / 2 + 1;
        let inner = w - 2;
        for r in 0..h {
            let _ = write!(s, "\x1b[{};{}H", top + r, left);
            if r == 0 {
                let _ = write!(s, "\x1b[1;36m┌{}┐\x1b[0m", "─".repeat(inner));
            } else if r == h - 1 {
                let _ = write!(s, "\x1b[1;36m└{}┘\x1b[0m", "─".repeat(inner));
            } else {
                let text = lines.get(r - 1).map(String::as_str).unwrap_or("");
                let text: String = text.chars().take(inner).collect();
                let pad = inner - text.chars().count();
                let _ = write!(
                    s,
                    "\x1b[1;36m│\x1b[0m{}{}{}\x1b[1;36m│\x1b[0m",
                    " ".repeat(pad / 2),
                    text,
                    " ".repeat(pad - pad / 2)
                );
            }
        }
        buf.extend_from_slice(s.as_bytes());
    }

    fn mouse_token(&mut self, tok: Tok, buf: &mut Vec<u8>) -> Action {
        let quit = matches!(
            tok,
            Tok::Char('q') | Tok::Char('Q') | Tok::Ctrl(0x03) | Tok::Ctrl(0x04)
        );
        if quit {
            self.mode = Mode::Line;
            buf.extend_from_slice(b"\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l");
            buf.extend_from_slice(b"Mouse reporting OFF.\r\n");
            self.prompt(buf);
            return Action::None;
        }
        let line = match &tok {
            Tok::Esc(seq) => describe_mouse(seq)
                .unwrap_or_else(|| format!("key: escape sequence {}", printable(seq))),
            Tok::Char(c) => format!("key: {c:?}"),
            Tok::Ctrl(b) => format!("key: {}", printable(&[*b])),
        };
        buf.extend_from_slice(line.as_bytes());
        buf.extend_from_slice(b"\r\n");
        Action::None
    }

    async fn stream_seq(
        &mut self,
        n: u64,
        out: &mut Out,
        ev_rx: &mut UnboundedReceiver<ChannelMsg>,
    ) -> SeqResult {
        const CHUNK: usize = 32 * 1024;
        let mut chunk = String::with_capacity(CHUNK + 32);
        let mut i = 1u64;
        while i <= n {
            let _ = write!(chunk, "{i}\r\n");
            i += 1;
            if chunk.len() >= CHUNK || i > n {
                let mut scratch = Vec::new();
                while let Ok(msg) = ev_rx.try_recv() {
                    if !self.on_msg(msg, &mut scratch) {
                        return SeqResult::Closed;
                    }
                }
                if let Some(pos) = self.pending.iter().position(|t| *t == Tok::Ctrl(0x03)) {
                    self.pending.drain(..=pos);
                    self.ctx.log(format!("seq interrupted by Ctrl-C at {}", i - 1));
                    return SeqResult::Interrupted;
                }
                if !out.send(take(&mut chunk).into_bytes()).await {
                    return SeqResult::Closed;
                }
            }
        }
        SeqResult::Done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(chunks: &[&[u8]]) -> Vec<Tok> {
        let mut t = Tokenizer::default();
        let mut out = VecDeque::new();
        for c in chunks {
            t.feed(c, &mut out);
        }
        out.into_iter().collect()
    }

    #[test]
    fn tokenizes_text_controls_and_escapes() {
        let t = toks(&[b"a\x1b[A\x7f\r", "你".as_bytes()]);
        assert_eq!(
            t,
            vec![
                Tok::Char('a'),
                Tok::Esc(b"\x1b[A".to_vec()),
                Tok::Ctrl(0x7f),
                Tok::Ctrl(b'\r'),
                Tok::Char('你'),
            ]
        );
    }

    #[test]
    fn handles_split_sequences() {
        let t = toks(&[b"\x1b[<0;1", b"0;5M", &"好".as_bytes()[..1], &"好".as_bytes()[1..]]);
        assert_eq!(t, vec![Tok::Esc(b"\x1b[<0;10;5M".to_vec()), Tok::Char('好')]);
    }

    #[test]
    fn lone_escape_is_a_key() {
        assert_eq!(toks(&[b"\x1b"]), vec![Tok::Esc(vec![0x1b])]);
    }

    #[test]
    fn describes_sgr_mouse() {
        let d = describe_mouse(b"\x1b[<0;10;5M").unwrap();
        assert!(d.contains("press") && d.contains("left") && d.contains("col=10"));
        let d = describe_mouse(b"\x1b[<65;3;4M").unwrap();
        assert!(d.contains("wheel-down"));
        let d = describe_mouse(b"\x1b[<16;1;1m").unwrap();
        assert!(d.contains("release") && d.contains("ctrl"));
    }
}
