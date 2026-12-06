//! Translation of keyboard and mouse input into terminal byte sequences.

use egui::{Key, Modifiers};

use crate::config::{CtrlBackspace, DefaultShell};
use crate::session::{FunctionKeys, HomeEndKeys, SessionKind, ShellKind};

/// What reads the keys on the other end, for keys without one standard encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyTarget {
    /// A Unix shell with readline/zle line editing (SSH, Telnet, serial, WSL, Git Bash).
    #[default]
    Unix,
    /// A Windows console program behind ConPTY (PowerShell, pwsh, cmd): ConPTY
    /// turns `^H` into a Ctrl+Backspace key event (PSReadLine's BackwardKillWord).
    WindowsConsole,
}

/// The key target of a session.
pub fn key_target(kind: &SessionKind, default_shell: DefaultShell) -> KeyTarget {
    if cfg!(windows) { key_target_windows(kind, default_shell) } else { KeyTarget::Unix }
}

/// On Windows, local console programs sit behind ConPTY.
fn key_target_windows(kind: &SessionKind, default_shell: DefaultShell) -> KeyTarget {
    let windows = |shell: ShellKind| match shell {
        ShellKind::PowerShell | ShellKind::Pwsh | ShellKind::Cmd => true,
        ShellKind::Default => matches!(default_shell, DefaultShell::PowerShell | DefaultShell::Pwsh | DefaultShell::Cmd),
        ShellKind::Wsl | ShellKind::GitBash | ShellKind::Custom | ShellKind::System => false,
    };
    match kind {
        SessionKind::Shell(p) if p.shell == ShellKind::Custom => {
            // A Windows console program unless it is a Unix-style shell or client.
            let program = crate::util::split_windows(&p.argument).into_iter().next().unwrap_or_default();
            let name = program.rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
            let stem = name.strip_suffix(".exe").unwrap_or(&name);
            let unix = ["bash", "sh", "zsh", "fish", "wsl", "ssh", "plink", "mosh", "telnet", "busybox", "ubuntu", "debian"];
            if unix.contains(&stem) { KeyTarget::Unix } else { KeyTarget::WindowsConsole }
        }
        SessionKind::Shell(p) if windows(p.shell) => KeyTarget::WindowsConsole,
        _ => KeyTarget::Unix,
    }
}

/// What Ctrl+Backspace sends after resolving `Auto` for `target`.
pub fn resolve_ctrl_backspace(setting: CtrlBackspace, target: KeyTarget) -> CtrlBackspace {
    match (setting, target) {
        (CtrlBackspace::Auto, KeyTarget::WindowsConsole) => CtrlBackspace::CtrlH,
        (CtrlBackspace::Auto, KeyTarget::Unix) => CtrlBackspace::CtrlW,
        (other, _) => other,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct KeyContext {
    pub app_cursor: bool,
    pub backspace_ctrl_h: bool,
    pub home_end: HomeEndKeys,
    pub function_keys: FunctionKeys,
    pub delete_sends_del: bool,
    pub enter_sends_crlf: bool,
    /// Who reads the keys (decides Ctrl+Backspace in `Auto`).
    pub target: KeyTarget,
    pub ctrl_backspace: CtrlBackspace,
    /// Alt+key sends ESC + key (Meta).
    pub alt_is_meta: bool,
}

impl Default for KeyContext {
    fn default() -> Self {
        KeyContext {
            app_cursor: false,
            backspace_ctrl_h: false,
            home_end: HomeEndKeys::default(),
            function_keys: FunctionKeys::default(),
            delete_sends_del: false,
            enter_sends_crlf: false,
            target: KeyTarget::default(),
            ctrl_backspace: CtrlBackspace::Auto,
            alt_is_meta: true,
        }
    }
}

/// F1..F12 → bytes for the non-xterm function-key styles (modifiers ignored,
/// as those terminals have no modifier encoding).
fn legacy_function_key(n: u8, style: FunctionKeys) -> Option<Vec<u8>> {
    let s = match style {
        FunctionKeys::Xterm => return None,
        FunctionKeys::Vt220 => match n {
            1..=4 => format!("\x1b[{}~", 10 + n),
            _ => return None,
        },
        FunctionKeys::Linux => match n {
            1..=5 => format!("\x1b[[{}", (b'A' + n - 1) as char),
            _ => return None,
        },
        FunctionKeys::Vt100 => format!("\x1bO{}", (b'P' + n - 1) as char),
        FunctionKeys::Sco => format!("\x1b[{}", (b'M' + n - 1) as char),
    };
    Some(s.into_bytes())
}

fn function_key(n: u8, m: Modifiers, ctx: &KeyContext) -> Vec<u8> {
    if let Some(bytes) = legacy_function_key(n, ctx.function_keys) {
        return bytes;
    }
    match n {
        1 => ss3_function('P', m),
        2 => ss3_function('Q', m),
        3 => ss3_function('R', m),
        4 => ss3_function('S', m),
        5 => tilde_key(15, m),
        6 => tilde_key(17, m),
        7 => tilde_key(18, m),
        8 => tilde_key(19, m),
        9 => tilde_key(20, m),
        10 => tilde_key(21, m),
        11 => tilde_key(23, m),
        _ => tilde_key(24, m),
    }
}

fn home_end_key(home: bool, m: Modifiers, ctx: &KeyContext) -> Vec<u8> {
    match ctx.home_end {
        HomeEndKeys::Xterm => cursor_key(if home { 'H' } else { 'F' }, m, ctx),
        HomeEndKeys::Vt220 => tilde_key(if home { 1 } else { 4 }, m),
        HomeEndKeys::Rxvt => tilde_key(if home { 7 } else { 8 }, m),
    }
}

/// xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
fn modifier_param(m: Modifiers) -> u8 {
    1 + (m.shift as u8) + 2 * (m.alt as u8) + 4 * (m.ctrl as u8)
}

fn cursor_key(letter: char, m: Modifiers, ctx: &KeyContext) -> Vec<u8> {
    let p = modifier_param(m);
    if p > 1 {
        format!("\x1b[1;{p}{letter}").into_bytes()
    } else if ctx.app_cursor {
        format!("\x1bO{letter}").into_bytes()
    } else {
        format!("\x1b[{letter}").into_bytes()
    }
}

fn tilde_key(code: u8, m: Modifiers) -> Vec<u8> {
    let p = modifier_param(m);
    if p > 1 {
        format!("\x1b[{code};{p}~").into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

fn ss3_function(letter: char, m: Modifiers) -> Vec<u8> {
    let p = modifier_param(m);
    if p > 1 {
        format!("\x1b[1;{p}{letter}").into_bytes()
    } else {
        format!("\x1bO{letter}").into_bytes()
    }
}

/// Alt as Meta: prefix ESC (unless the user turned Meta off).
fn with_alt(m: Modifiers, ctx: &KeyContext, bytes: Vec<u8>) -> Vec<u8> {
    if m.alt && ctx.alt_is_meta {
        let mut out = vec![0x1b];
        out.extend(bytes);
        out
    } else {
        bytes
    }
}

fn letter_index(key: Key) -> Option<u8> {
    use Key::*;
    let letters = [
        A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    ];
    letters.iter().position(|k| *k == key).map(|i| i as u8)
}

/// The character of a letter, digit or punctuation key without Option (US
/// positions), for Option as Meta on macOS.
pub fn meta_char(key: Key, shift: bool) -> Option<u8> {
    if let Some(i) = letter_index(key) {
        return Some(if shift { b'A' } else { b'a' } + i);
    }
    let (plain, shifted) = match key {
        Key::Num0 => (b'0', b')'),
        Key::Num1 => (b'1', b'!'),
        Key::Num2 => (b'2', b'@'),
        Key::Num3 => (b'3', b'#'),
        Key::Num4 => (b'4', b'$'),
        Key::Num5 => (b'5', b'%'),
        Key::Num6 => (b'6', b'^'),
        Key::Num7 => (b'7', b'&'),
        Key::Num8 => (b'8', b'*'),
        Key::Num9 => (b'9', b'('),
        Key::Minus => (b'-', b'_'),
        Key::Equals => (b'=', b'+'),
        Key::OpenBracket => (b'[', b'{'),
        Key::CloseBracket => (b']', b'}'),
        Key::Backslash => (b'\\', b'|'),
        Key::Semicolon => (b';', b':'),
        Key::Quote => (b'\'', b'"'),
        Key::Comma => (b',', b'<'),
        Key::Period => (b'.', b'>'),
        Key::Slash => (b'/', b'?'),
        Key::Backtick => (b'`', b'~'),
        _ => return None,
    };
    Some(if shift { shifted } else { plain })
}

/// Bytes for a key press, or `None` if the key produces text (handled via
/// `Event::Text`) or has no terminal meaning.
pub fn key_to_bytes(key: Key, m: Modifiers, ctx: &KeyContext) -> Option<Vec<u8>> {
    // macOS: Cmd is for shortcuts; unbound Cmd keys send nothing (as in Terminal.app).
    if m.mac_cmd {
        return None;
    }
    let bytes = match key {
        Key::ArrowUp => cursor_key('A', m, ctx),
        Key::ArrowDown => cursor_key('B', m, ctx),
        Key::ArrowRight => cursor_key('C', m, ctx),
        Key::ArrowLeft => cursor_key('D', m, ctx),
        Key::Home => home_end_key(true, m, ctx),
        Key::End => home_end_key(false, m, ctx),
        Key::Insert => tilde_key(2, m),
        Key::Delete if ctx.delete_sends_del && modifier_param(m) == 1 => vec![0x7f],
        Key::Delete => tilde_key(3, m),
        Key::PageUp => tilde_key(5, m),
        Key::PageDown => tilde_key(6, m),
        Key::F1 => function_key(1, m, ctx),
        Key::F2 => function_key(2, m, ctx),
        Key::F3 => function_key(3, m, ctx),
        Key::F4 => function_key(4, m, ctx),
        Key::F5 => function_key(5, m, ctx),
        Key::F6 => function_key(6, m, ctx),
        Key::F7 => function_key(7, m, ctx),
        Key::F8 => function_key(8, m, ctx),
        Key::F9 => function_key(9, m, ctx),
        Key::F10 => function_key(10, m, ctx),
        Key::F11 => function_key(11, m, ctx),
        Key::F12 => function_key(12, m, ctx),
        Key::Enter if ctx.enter_sends_crlf => with_alt(m, ctx, b"\r\n".to_vec()),
        Key::Enter => with_alt(m, ctx, b"\r".to_vec()),
        Key::Escape => with_alt(m, ctx, b"\x1b".to_vec()),
        Key::Tab => {
            if m.shift {
                b"\x1b[Z".to_vec()
            } else {
                with_alt(m, ctx, b"\t".to_vec())
            }
        }
        Key::Backspace => {
            let erase = if ctx.backspace_ctrl_h { 0x08 } else { 0x7f };
            // Ctrl+Backspace deletes the previous word: ^W for readline (bash/zsh),
            // ^H for Windows shells (ConPTY makes it Ctrl+Backspace for PSReadLine/cmd).
            let bytes = if m.ctrl {
                match resolve_ctrl_backspace(ctx.ctrl_backspace, ctx.target) {
                    CtrlBackspace::CtrlW => vec![0x17],
                    CtrlBackspace::CtrlH => vec![0x08],
                    CtrlBackspace::EscDel => vec![0x1b, 0x7f],
                    CtrlBackspace::Backspace | CtrlBackspace::Auto => vec![erase],
                }
            } else {
                vec![erase]
            };
            with_alt(m, ctx, bytes)
        }
        Key::Space if m.ctrl => with_alt(m, ctx, vec![0x00]),
        // On Windows, winit clears both Ctrl and Alt while a real AltGr key is held
        // (keyboard_layout.rs `get_agnostic_mods`), so Ctrl+Alt here is a deliberate
        // chord: Meta (ESC) + control code, like xterm.
        _ if m.ctrl => {
            let code = if let Some(i) = letter_index(key) {
                i + 1
            } else {
                match key {
                    Key::OpenBracket | Key::Num3 => 0x1b,
                    Key::Backslash | Key::Num4 => 0x1c,
                    Key::CloseBracket | Key::Num5 => 0x1d,
                    Key::Num6 => 0x1e,
                    Key::Minus | Key::Slash | Key::Num7 => 0x1f,
                    Key::Num2 => 0x00,
                    Key::Num8 => 0x7f,
                    _ => return None,
                }
            };
            with_alt(m, ctx, vec![code])
        }
        _ => return None,
    };
    Some(bytes)
}

/// Text typed by the user (from `Event::Text`), with Alt acting as Meta.
pub fn text_to_bytes(text: &str, m: Modifiers, ctx: &KeyContext) -> Vec<u8> {
    if m.alt && !m.ctrl && ctx.alt_is_meta {
        let mut out = vec![0x1b];
        out.extend_from_slice(text.as_bytes());
        out
    } else {
        text.as_bytes().to_vec()
    }
}

/// Clipboard text prepared for the terminal: newlines become CR, and the
/// text is wrapped in bracketed-paste markers when the application asked for it.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        // Strip any embedded end marker so the paste cannot escape the bracket.
        let cleaned = normalized.replace("\x1b[201~", "");
        let mut out = b"\x1b[200~".to_vec();
        out.extend_from_slice(cleaned.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        normalized.into_bytes()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// No button held: use with [`MouseAction::Drag`] for hover motion (mode 1003).
    NoButton,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    /// Pointer motion (adds 32 to the button code).
    Drag,
}

/// Encode a mouse event in SGR (1006) or legacy X10 format.
pub fn mouse_report(
    button: MouseButton,
    action: MouseAction,
    col: usize,
    row: usize,
    m: Modifiers,
    sgr: bool,
) -> Vec<u8> {
    let base: u32 = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
        MouseButton::NoButton => 3,
    };
    let mut code = base;
    if m.shift {
        code += 4;
    }
    if m.alt {
        code += 8;
    }
    if m.ctrl {
        code += 16;
    }
    if action == MouseAction::Drag {
        code += 32;
    }
    if sgr {
        let suffix = if action == MouseAction::Release { 'm' } else { 'M' };
        format!("\x1b[<{code};{};{}{suffix}", col + 1, row + 1).into_bytes()
    } else {
        if action == MouseAction::Release {
            code = (code & !0b11) | 3;
        }
        let enc = |v: usize| (32 + 1 + v).min(255) as u8;
        vec![0x1b, b'[', b'M', (32 + code).min(255) as u8, enc(col), enc(row)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers::NONE;

    fn ctrl() -> Modifiers {
        Modifiers { ctrl: true, ..Default::default() }
    }

    #[test]
    fn arrows_respect_application_cursor_mode() {
        let normal = KeyContext::default();
        let app = KeyContext { app_cursor: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::ArrowUp, NONE, &normal).unwrap(), b"\x1b[A");
        assert_eq!(key_to_bytes(Key::ArrowUp, NONE, &app).unwrap(), b"\x1bOA");
        assert_eq!(key_to_bytes(Key::ArrowLeft, ctrl(), &app).unwrap(), b"\x1b[1;5D");
        assert_eq!(key_to_bytes(Key::Home, NONE, &normal).unwrap(), b"\x1b[H");
    }

    #[test]
    fn control_characters() {
        let k = KeyContext::default();
        assert_eq!(key_to_bytes(Key::C, ctrl(), &k).unwrap(), vec![3]);
        assert_eq!(key_to_bytes(Key::A, ctrl(), &k).unwrap(), vec![1]);
        assert_eq!(key_to_bytes(Key::Z, ctrl(), &k).unwrap(), vec![26]);
        assert_eq!(key_to_bytes(Key::OpenBracket, ctrl(), &k).unwrap(), vec![0x1b]);
        assert_eq!(key_to_bytes(Key::Space, ctrl(), &k).unwrap(), vec![0]);
        // Plain letters are delivered as text events, not key events.
        assert!(key_to_bytes(Key::C, NONE, &k).is_none());
        // winit strips Ctrl+Alt for a real AltGr, so Ctrl+Alt is a Meta+control chord.
        let ctrl_alt = Modifiers { ctrl: true, alt: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Q, ctrl_alt, &k).unwrap(), vec![0x1b, 0x11]);
        assert_eq!(key_to_bytes(Key::Space, ctrl_alt, &k).unwrap(), vec![0x1b, 0x00]);
        assert!(key_to_bytes(Key::Comma, ctrl_alt, &k).is_none());
    }

    #[test]
    fn editing_keys() {
        let k = KeyContext::default();
        assert_eq!(key_to_bytes(Key::Backspace, NONE, &k).unwrap(), vec![0x7f]);
        let h = KeyContext { backspace_ctrl_h: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Backspace, NONE, &h).unwrap(), vec![0x08]);
        assert_eq!(key_to_bytes(Key::Delete, NONE, &k).unwrap(), b"\x1b[3~");
        let shift = Modifiers { shift: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Tab, shift, &k).unwrap(), b"\x1b[Z");
        assert_eq!(key_to_bytes(Key::F1, NONE, &k).unwrap(), b"\x1bOP");
        assert_eq!(key_to_bytes(Key::F5, NONE, &k).unwrap(), b"\x1b[15~");
        assert_eq!(key_to_bytes(Key::F12, shift, &k).unwrap(), b"\x1b[24;2~");
        let alt = Modifiers { alt: true, ..Default::default() };
        assert_eq!(text_to_bytes("b", alt, &k), b"\x1bb");
        assert_eq!(key_to_bytes(Key::Enter, NONE, &k).unwrap(), b"\r");
    }

    #[test]
    fn ctrl_backspace_per_session_kind() {
        use crate::session::{SessionKind, ShellParams, SshParams, TelnetParams, SerialParams, WslParams};
        let shell = |shell: ShellKind, argument: &str| {
            SessionKind::Shell(ShellParams { shell, argument: argument.into(), ..Default::default() })
        };
        let ps = DefaultShell::PowerShell;
        let windows = [
            shell(ShellKind::PowerShell, ""),
            shell(ShellKind::Pwsh, ""),
            shell(ShellKind::Cmd, ""),
            shell(ShellKind::Default, ""),
            shell(ShellKind::Custom, r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#),
            shell(ShellKind::Custom, "nu.exe"),
        ];
        let unix = [
            SessionKind::Ssh(SshParams::default()),
            SessionKind::Telnet(TelnetParams::default()),
            SessionKind::Serial(SerialParams::default()),
            SessionKind::Wsl(WslParams::default()),
            shell(ShellKind::Wsl, "Ubuntu"),
            shell(ShellKind::GitBash, ""),
            shell(ShellKind::Custom, r"C:\Windows\System32\OpenSSH\ssh.exe user@host"),
            shell(ShellKind::Custom, "wsl.exe -d Debian"),
        ];
        // The Windows rules (ConPTY); macOS and Linux shells all use readline-style keys.
        if !cfg!(windows) {
            assert!(windows.iter().chain(&unix).all(|k| key_target(k, ps) == KeyTarget::Unix));
        }
        let ctrl_bs = |kind: &SessionKind, default_shell, setting| {
            let ctx = KeyContext { target: key_target_windows(kind, default_shell), ctrl_backspace: setting, ..Default::default() };
            key_to_bytes(Key::Backspace, ctrl(), &ctx).unwrap()
        };
        for kind in &windows {
            // PSReadLine BackwardKillWord / cmd's delete-word (verified in keys_e2e).
            assert_eq!(ctrl_bs(kind, ps, CtrlBackspace::Auto), vec![0x08], "{kind:?}");
        }
        for kind in &unix {
            // readline unix-word-rubout.
            assert_eq!(ctrl_bs(kind, ps, CtrlBackspace::Auto), vec![0x17], "{kind:?}");
        }
        // The default shell decides for "Default".
        assert_eq!(ctrl_bs(&shell(ShellKind::Default, ""), DefaultShell::Wsl, CtrlBackspace::Auto), vec![0x17]);
        assert_eq!(ctrl_bs(&shell(ShellKind::Default, ""), DefaultShell::Cmd, CtrlBackspace::Auto), vec![0x08]);
        // Explicit choices apply to every session.
        let ssh = SessionKind::Ssh(SshParams::default());
        assert_eq!(ctrl_bs(&ssh, ps, CtrlBackspace::CtrlH), vec![0x08]);
        assert_eq!(ctrl_bs(&windows[0], ps, CtrlBackspace::CtrlW), vec![0x17]);
        assert_eq!(ctrl_bs(&ssh, ps, CtrlBackspace::EscDel), vec![0x1b, 0x7f]);
        assert_eq!(ctrl_bs(&ssh, ps, CtrlBackspace::Backspace), vec![0x7f]);
        // Plain Backspace is untouched; Alt+Backspace is Meta+DEL.
        let k = KeyContext::default();
        assert_eq!(key_to_bytes(Key::Backspace, NONE, &k).unwrap(), vec![0x7f]);
        let alt = Modifiers { alt: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Backspace, alt, &k).unwrap(), vec![0x1b, 0x7f]);
    }

    #[test]
    fn word_movement_keys_are_xterm_sequences() {
        // Understood by PSReadLine (through ConPTY), bash/readline and vim (keys_e2e).
        let k = KeyContext::default();
        assert_eq!(key_to_bytes(Key::ArrowLeft, ctrl(), &k).unwrap(), b"\x1b[1;5D");
        assert_eq!(key_to_bytes(Key::ArrowRight, ctrl(), &k).unwrap(), b"\x1b[1;5C");
        assert_eq!(key_to_bytes(Key::Delete, ctrl(), &k).unwrap(), b"\x1b[3;5~");
        let w = KeyContext { target: KeyTarget::WindowsConsole, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Delete, ctrl(), &w).unwrap(), b"\x1b[3;5~");
    }

    #[test]
    fn alt_as_meta_can_be_turned_off() {
        let alt = Modifiers { alt: true, ..Default::default() };
        let meta = KeyContext::default();
        let plain = KeyContext { alt_is_meta: false, ..Default::default() };
        assert_eq!(text_to_bytes("f", alt, &meta), b"\x1bf");
        assert_eq!(text_to_bytes("f", alt, &plain), b"f");
        assert_eq!(key_to_bytes(Key::Enter, alt, &meta).unwrap(), b"\x1b\r");
        assert_eq!(key_to_bytes(Key::Enter, alt, &plain).unwrap(), b"\r");
        // Modified cursor keys keep their xterm modifier parameter either way.
        assert_eq!(key_to_bytes(Key::ArrowLeft, alt, &plain).unwrap(), b"\x1b[1;3D");
    }

    #[test]
    fn keyboard_compatibility_profiles() {
        let none = Modifiers::NONE;
        let vt220 = KeyContext { home_end: HomeEndKeys::Vt220, function_keys: FunctionKeys::Vt220, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Home, none, &vt220).unwrap(), b"\x1b[1~");
        assert_eq!(key_to_bytes(Key::End, none, &vt220).unwrap(), b"\x1b[4~");
        assert_eq!(key_to_bytes(Key::F1, none, &vt220).unwrap(), b"\x1b[11~");
        assert_eq!(key_to_bytes(Key::F4, none, &vt220).unwrap(), b"\x1b[14~");
        assert_eq!(key_to_bytes(Key::F5, none, &vt220).unwrap(), b"\x1b[15~");
        let rxvt = KeyContext { home_end: HomeEndKeys::Rxvt, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Home, none, &rxvt).unwrap(), b"\x1b[7~");
        assert_eq!(key_to_bytes(Key::End, none, &rxvt).unwrap(), b"\x1b[8~");
        let linux = KeyContext { function_keys: FunctionKeys::Linux, ..Default::default() };
        assert_eq!(key_to_bytes(Key::F1, none, &linux).unwrap(), b"\x1b[[A");
        assert_eq!(key_to_bytes(Key::F5, none, &linux).unwrap(), b"\x1b[[E");
        assert_eq!(key_to_bytes(Key::F6, none, &linux).unwrap(), b"\x1b[17~");
        let vt100 = KeyContext { function_keys: FunctionKeys::Vt100, ..Default::default() };
        assert_eq!(key_to_bytes(Key::F1, none, &vt100).unwrap(), b"\x1bOP");
        assert_eq!(key_to_bytes(Key::F12, none, &vt100).unwrap(), b"\x1bO[");
        let sco = KeyContext { function_keys: FunctionKeys::Sco, ..Default::default() };
        assert_eq!(key_to_bytes(Key::F1, none, &sco).unwrap(), b"\x1b[M");
        assert_eq!(key_to_bytes(Key::F12, none, &sco).unwrap(), b"\x1b[X");
        let other = KeyContext { delete_sends_del: true, enter_sends_crlf: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Delete, none, &other).unwrap(), vec![0x7f]);
        assert_eq!(key_to_bytes(Key::Enter, none, &other).unwrap(), b"\r\n");
        // Defaults stay xterm-compatible.
        let x = KeyContext::default();
        assert_eq!(key_to_bytes(Key::Home, none, &x).unwrap(), b"\x1b[H");
        assert_eq!(key_to_bytes(Key::F1, none, &x).unwrap(), b"\x1bOP");
    }

    #[test]
    fn paste_normalization() {
        assert_eq!(paste_bytes("a\r\nb\nc", false), b"a\rb\rc");
        assert_eq!(paste_bytes("x", true), b"\x1b[200~x\x1b[201~");
        assert_eq!(paste_bytes("x\x1b[201~y", true), b"\x1b[200~xy\x1b[201~");
    }

    #[test]
    fn mouse_encoding() {
        assert_eq!(
            mouse_report(MouseButton::Left, MouseAction::Press, 0, 0, NONE, true),
            b"\x1b[<0;1;1M"
        );
        assert_eq!(
            mouse_report(MouseButton::Left, MouseAction::Release, 4, 2, NONE, true),
            b"\x1b[<0;5;3m"
        );
        assert_eq!(
            mouse_report(MouseButton::WheelDown, MouseAction::Press, 0, 0, NONE, true),
            b"\x1b[<65;1;1M"
        );
        assert_eq!(
            mouse_report(MouseButton::Left, MouseAction::Press, 0, 0, NONE, false),
            vec![0x1b, b'[', b'M', 32, 33, 33]
        );
        assert_eq!(
            mouse_report(MouseButton::Right, MouseAction::Release, 1, 1, NONE, false),
            vec![0x1b, b'[', b'M', 35, 34, 34]
        );
    }

    #[test]
    fn mouse_motion_encoding() {
        // Drag with the left button held (mode 1002/1003).
        assert_eq!(
            mouse_report(MouseButton::Left, MouseAction::Drag, 2, 3, NONE, true),
            b"\x1b[<32;3;4M"
        );
        // Hover motion without a button (mode 1003): 3 + 32.
        assert_eq!(
            mouse_report(MouseButton::NoButton, MouseAction::Drag, 2, 3, NONE, true),
            b"\x1b[<35;3;4M"
        );
        assert_eq!(
            mouse_report(MouseButton::NoButton, MouseAction::Drag, 2, 3, NONE, false),
            vec![0x1b, b'[', b'M', 32 + 35, 35, 36]
        );
        let ctrl_shift = Modifiers { ctrl: true, shift: true, ..Default::default() };
        assert_eq!(
            mouse_report(MouseButton::NoButton, MouseAction::Drag, 0, 0, ctrl_shift, true),
            b"\x1b[<55;1;1M"
        );
    }
}
