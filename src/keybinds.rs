//! Keyboard shortcuts: the command registry, key chords, the default table
//! (MobaXterm's hotkeys plus modern ones), user overrides from the settings and
//! the matcher the app runs over each frame's input.

use std::collections::BTreeMap;
use std::fmt;

use egui::{Event, Key, Modifiers};

/// Settings → Keyboard groups the commands like this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Tabs,
    Terminal,
    Clipboard,
    View,
    Sessions,
    Window,
}

impl Group {
    /// Every group, in the order Settings → Keyboard and the shortcuts window list them.
    pub const ALL: [Group; 6] = [Group::Tabs, Group::Terminal, Group::Clipboard, Group::View, Group::Sessions, Group::Window];

    /// Section heading for the group.
    pub fn label(self) -> &'static str {
        match self {
            Group::Tabs => "Tabs",
            Group::Terminal => "Terminal",
            Group::Clipboard => "Clipboard",
            Group::View => "View",
            Group::Sessions => "Sessions",
            Group::Window => "Window",
        }
    }
}

/// Where a command's keys are taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Anywhere in the main window (never while a dialog is open).
    App,
    /// Only while a terminal has the keyboard; elsewhere the keys go to the
    /// focused widget (e.g. Shift+Insert pastes into a text field).
    Terminal,
}

/// An action that can be bound to keys. Its settings id, label, group, scope and
/// default keys live in [`Command::info`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Command {
    NewTerminal,
    CloseTab,
    PrevTab,
    NextTab,
    DuplicateTab,
    RenameTab,
    RestartSession,
    Find,
    FindNext,
    FindPrevious,
    SaveOutput,
    PrintOutput,
    ScrollPageUp,
    ScrollPageDown,
    ScrollTop,
    ScrollBottom,
    ClearScrollback,
    ResetTerminal,
    Copy,
    Paste,
    SelectAll,
    MultiExecPaste,
    LayoutSingle,
    LayoutVertical,
    LayoutHorizontal,
    LayoutGrid,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleSidebar,
    Fullscreen,
    NewSession,
    QuickConnect,
    MultiExec,
    Settings,
    ShortcutsHelp,
    Exit,
}

/// One default key of a command; `moba` is the name of the MobaXterm hotkey it
/// comes from (MobaXterm.ini `[HotKeys]`), if any.
pub struct DefaultKey {
    /// The chord as written for Windows and Linux; [`Chord::for_platform`] adapts it to macOS.
    pub chord: &'static str,
    pub moba: Option<&'static str>,
}

const fn key(chord: &'static str) -> DefaultKey {
    DefaultKey { chord, moba: None }
}

const fn moba(chord: &'static str, name: &'static str) -> DefaultKey {
    DefaultKey { chord, moba: Some(name) }
}

/// The registry entry of a [`Command`].
pub struct CommandInfo {
    /// Stable id used in `settings.toml`.
    pub id: &'static str,
    /// Name shown in menus, Settings → Keyboard and the shortcuts window.
    pub label: &'static str,
    pub group: Group,
    pub scope: Scope,
    /// Held keys repeat the command (tab switching, zoom, scrolling).
    pub repeats: bool,
    /// Default keys (the MobaXterm one, if any, first); [`defaults`] puts macOS conventions
    /// in front of them.
    pub defaults: &'static [DefaultKey],
}

const fn info(
    id: &'static str,
    label: &'static str,
    group: Group,
    scope: Scope,
    repeats: bool,
    defaults: &'static [DefaultKey],
) -> CommandInfo {
    CommandInfo { id, label, group, scope, repeats, defaults }
}

impl Command {
    /// Every command in registry order: lists show them in this order, and when a chord is
    /// bound to several commands the earliest one runs.
    pub const ALL: [Command; 37] = [
        Command::NewTerminal,
        Command::CloseTab,
        Command::PrevTab,
        Command::NextTab,
        Command::DuplicateTab,
        Command::RenameTab,
        Command::RestartSession,
        Command::Find,
        Command::FindNext,
        Command::FindPrevious,
        Command::SaveOutput,
        Command::PrintOutput,
        Command::ScrollPageUp,
        Command::ScrollPageDown,
        Command::ScrollTop,
        Command::ScrollBottom,
        Command::ClearScrollback,
        Command::ResetTerminal,
        Command::Copy,
        Command::Paste,
        Command::SelectAll,
        Command::MultiExecPaste,
        Command::LayoutSingle,
        Command::LayoutVertical,
        Command::LayoutHorizontal,
        Command::LayoutGrid,
        Command::ZoomIn,
        Command::ZoomOut,
        Command::ZoomReset,
        Command::ToggleSidebar,
        Command::Fullscreen,
        Command::NewSession,
        Command::QuickConnect,
        Command::MultiExec,
        Command::Settings,
        Command::ShortcutsHelp,
        Command::Exit,
    ];

    /// The command's registry entry. MobaXterm hotkey names match the `[HotKeys]` section of
    /// MobaXterm.ini so [`import_moba_hotkeys`] can map them.
    pub fn info(self) -> CommandInfo {
        use Group as G;
        use Scope::{App, Terminal as Term};
        match self {
            Command::NewTerminal => info("new_terminal", "New local terminal", G::Tabs, App, false, &const { [
                moba("Ctrl+Alt+T", "Start a new tab"),
                key("Ctrl+Shift+T"),
            ] }),
            Command::CloseTab => info("close_tab", "Close tab", G::Tabs, App, false, &const { [
                moba("Ctrl+Alt+Q", "Close current tab"),
                key("Ctrl+Shift+W"),
            ] }),
            Command::PrevTab => info("prev_tab", "Previous tab", G::Tabs, App, true, &const { [
                moba("Ctrl+Alt+Left", "Previous tab"),
                moba("Ctrl+Shift+Tab", "Reverse cycle"),
            ] }),
            Command::NextTab => info("next_tab", "Next tab", G::Tabs, App, true, &const { [
                moba("Ctrl+Alt+Right", "Next tab"),
                moba("Ctrl+Tab", "Cycle through tabs"),
            ] }),
            Command::DuplicateTab => {
                info("duplicate_tab", "Duplicate tab", G::Tabs, App, false, &const { [moba("Ctrl+Shift+U", "Duplicate current tab")] })
            }
            Command::RenameTab => info("rename_tab", "Rename tab", G::Tabs, App, false, &const { [moba("Ctrl+F2", "Rename tab")] }),
            Command::RestartSession => info("restart_session", "Restart session", G::Tabs, App, false, &const { [] }),
            Command::Find => info("find", "Find in terminal", G::Terminal, Term, false, &const { [moba("Ctrl+Shift+F", "Find in terminal")] }),
            Command::FindNext => info("find_next", "Find next", G::Terminal, Term, true, &const { [
                moba("Ctrl+Shift+F3", "Find next"),
                key("F3"),
            ] }),
            Command::FindPrevious => info("find_previous", "Find previous", G::Terminal, Term, true, &const { [key("Shift+F3")] }),
            Command::SaveOutput => {
                info("save_output", "Save terminal output", G::Terminal, App, false, &const { [moba("Ctrl+Shift+S", "Save terminal output")] })
            }
            Command::PrintOutput => {
                info("print_output", "Print terminal output", G::Terminal, App, false, &const { [moba("Ctrl+Shift+P", "Print terminal output")] })
            }
            Command::ScrollPageUp => info("scroll_page_up", "Scroll up one page", G::Terminal, Term, true, &const { [key("Shift+PageUp")] }),
            Command::ScrollPageDown => {
                info("scroll_page_down", "Scroll down one page", G::Terminal, Term, true, &const { [key("Shift+PageDown")] })
            }
            Command::ScrollTop => info("scroll_top", "Scroll to the top", G::Terminal, Term, false, &const { [key("Ctrl+Shift+Home")] }),
            Command::ScrollBottom => info("scroll_bottom", "Scroll to the bottom", G::Terminal, Term, false, &const { [key("Ctrl+Shift+End")] }),
            Command::ClearScrollback => info("clear_scrollback", "Clear scrollback", G::Terminal, Term, false, &const { [] }),
            Command::ResetTerminal => info("reset_terminal", "Reset terminal", G::Terminal, Term, false, &const { [] }),
            Command::Copy => info("copy", "Copy selection", G::Clipboard, Term, false, &const { [key("Ctrl+Insert"), key("Ctrl+Shift+C")] }),
            Command::Paste => info("paste", "Paste", G::Clipboard, Term, false, &const { [
                moba("Shift+Insert", "Paste in terminal"),
                key("Ctrl+Shift+V"),
            ] }),
            Command::SelectAll => info("select_all", "Select all", G::Clipboard, Term, false, &const { [key("Ctrl+Shift+A")] }),
            Command::MultiExecPaste => {
                info("multiexec_paste", "Paste into all terminals (MultiExec)", G::Clipboard, Term, false, &const { [key("Ctrl+Shift+Insert")] })
            }
            Command::LayoutSingle => info("layout_single", "Single terminal", G::View, App, false, &const { [moba("Ctrl+Alt+1", "1-terminal mode")] }),
            Command::LayoutVertical => info("layout_vertical", "2 terminals side by side", G::View, App, false, &const { [moba(
                "Ctrl+Alt+2",
                "2-terminals mode (Vertical split)",
            )] }),
            Command::LayoutHorizontal => info("layout_horizontal", "2 terminals stacked", G::View, App, false, &const { [moba(
                "Ctrl+Alt+3",
                "2-terminals mode (Horizontal split)",
            )] }),
            Command::LayoutGrid => info("layout_grid", "4 terminals (2×2)", G::View, App, false, &const { [moba("Ctrl+Alt+4", "4-terminals mode")] }),
            Command::ZoomIn => info("zoom_in", "Larger font", G::View, App, true, &const { [
                moba("Ctrl+Plus", "Terminal zoom"),
                key("Ctrl+Shift+Plus"),
                key("Ctrl+="),
                key("Ctrl+Shift+="),
            ] }),
            Command::ZoomOut => info("zoom_out", "Smaller font", G::View, App, true, &const { [
                moba("Ctrl+-", "Terminal unzoom"),
                key("Ctrl+Shift+-"),
            ] }),
            Command::ZoomReset => info("zoom_reset", "Default font size", G::View, App, false, &const { [key("Ctrl+0")] }),
            Command::ToggleSidebar => {
                info("toggle_sidebar", "Show / hide side panel", G::View, App, false, &const { [moba("Ctrl+Shift+B", "Show/hide sidebar")] })
            }
            Command::Fullscreen => info("fullscreen", "Full screen", G::View, App, false, &const { [moba(
                "F11",
                "Toggle fullscreen / maximize terminal",
            )] }),
            Command::NewSession => {
                info("new_session", "New session", G::Sessions, App, false, &const { [moba("Ctrl+Shift+N", "Start a new remote session")] })
            }
            Command::QuickConnect => info("quick_connect", "Search / quick connect", G::Sessions, App, false, &const { [
                moba("Ctrl+Shift+Q", "Quick connect"),
                key("Ctrl+Shift+K"),
            ] }),
            Command::MultiExec => info("multiexec", "MultiExec on / off", G::Sessions, App, false, &const { [] }),
            Command::Settings => info("settings", "Settings", G::Window, App, false, &const { [key("Ctrl+,")] }),
            Command::ShortcutsHelp => {
                info("shortcuts_help", "Keyboard shortcuts", G::Window, App, false, &const { [moba("Ctrl+Shift+H", "Help and documentation")] })
            }
            Command::Exit => info("exit", "Exit RustXterm", G::Window, App, false, &const { [moba("Alt+F4", "Exit MobaXterm")] }),
        }
    }

    /// Stable id: the key of this command's entry in `Settings::keybindings`.
    pub fn id(self) -> &'static str {
        self.info().id
    }

    /// Human-readable name (see [`CommandInfo::label`]).
    pub fn label(self) -> &'static str {
        self.info().label
    }

    /// Position in [`Command::ALL`], used to index [`Keymap`]'s table.
    fn index(self) -> usize {
        Command::ALL.iter().position(|c| *c == self).unwrap_or(0)
    }
}

// ------------------------------------------------------------------- chords

/// macOS: shortcuts use Cmd (the defaults' Ctrl becomes Cmd) and Alt is called
/// Option; Ctrl is the terminal's own Control key.
pub const MAC: bool = cfg!(target_os = "macos");

/// The Alt key, for texts: Option on macOS.
pub const ALT_NAME: &str = if MAC { "Option" } else { "Alt" };

/// A key with modifiers, e.g. Ctrl+Shift+C. Written as `Cmd+Ctrl+Alt+Shift+Key`;
/// MobaXterm's `Ctrl + Shift + V` / `Ctrl+ADD` spellings parse too. `cmd` is
/// the macOS Command key (elsewhere "Cmd" means Ctrl and `cmd` stays false).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
    pub key: Key,
}

/// Physical modifier keys (egui reports them as key presses of their own).
pub fn is_modifier_key(key: Key) -> bool {
    matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
            | Key::CapsLock
            | Key::NumLock
            | Key::ScrollLock
            | Key::Fn
    )
}

/// Keys whose name is a symbol in chords (`Ctrl+-`, `Ctrl+,`).
fn key_symbol(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::Semicolon => ";",
        Key::Quote => "'",
        Key::Backtick => "`",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::OpenCurlyBracket => "{",
        Key::CloseCurlyBracket => "}",
        Key::Colon => ":",
        Key::Pipe => "|",
        Key::Questionmark => "?",
        Key::Exclamationmark => "!",
        _ => return None,
    })
}

/// The canonical name of `key` in a chord.
pub fn key_name(key: Key) -> &'static str {
    match key {
        Key::Escape => "Esc",
        Key::IntlBackslash => "IntlBackslash",
        other => key_symbol(other).unwrap_or_else(|| other.name()),
    }
}

/// `name` as a key: egui's names and symbols, case-insensitive, plus the
/// spellings of MobaXterm and other tools (INSERT, PGUP, ADD, SUBTRACT, ...).
pub fn parse_key(name: &str) -> Option<Key> {
    let name = name.trim();
    let lower = name.to_ascii_lowercase().replace([' ', '_'], "");
    let alias = match lower.as_str() {
        "ins" | "insert" => Some(Key::Insert),
        "del" | "delete" => Some(Key::Delete),
        "left" | "arrowleft" | "leftarrow" => Some(Key::ArrowLeft),
        "right" | "arrowright" | "rightarrow" => Some(Key::ArrowRight),
        "up" | "arrowup" | "uparrow" => Some(Key::ArrowUp),
        "down" | "arrowdown" | "downarrow" => Some(Key::ArrowDown),
        "pgup" | "pageup" | "prior" => Some(Key::PageUp),
        "pgdn" | "pgdown" | "pagedown" | "next" => Some(Key::PageDown),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "tab" => Some(Key::Tab),
        "space" | "spacebar" => Some(Key::Space),
        "enter" | "return" => Some(Key::Enter),
        "esc" | "escape" => Some(Key::Escape),
        "backspace" | "bksp" | "back" | "bkspace" => Some(Key::Backspace),
        "add" | "plus" | "numpadadd" | "num+" | "numpad+" | "kpadd" => Some(Key::Plus),
        "subtract" | "minus" | "numpadsubtract" | "num-" | "numpad-" | "kpsubtract" => Some(Key::Minus),
        "divide" | "numpaddivide" => Some(Key::Slash),
        "decimal" | "numpaddecimal" => Some(Key::Period),
        "equal" | "equals" => Some(Key::Equals),
        "comma" => Some(Key::Comma),
        "period" | "dot" => Some(Key::Period),
        "apps" | "menu" | "contextmenu" => Some(Key::Menu),
        "pause" | "break" => Some(Key::Pause),
        "printscreen" | "prtsc" | "print" => Some(Key::PrintScreen),
        _ => None,
    };
    let key = alias
        .or_else(|| Key::from_name(name))
        .or_else(|| Key::from_name(&name.to_ascii_uppercase()))
        .or_else(|| {
            // "pageup" -> "PageUp" style names.
            Key::ALL.iter().copied().find(|k| k.name().eq_ignore_ascii_case(name))
        })?;
    (!is_modifier_key(key)).then_some(key)
}

impl Chord {
    /// A chord without the macOS Command key.
    pub const fn new(ctrl: bool, alt: bool, shift: bool, key: Key) -> Chord {
        Chord { ctrl, alt, shift, cmd: false, key }
    }

    /// The chord of a key press.
    pub fn from_event(key: Key, m: Modifiers) -> Chord {
        if MAC {
            Chord { ctrl: m.ctrl, alt: m.alt, shift: m.shift, cmd: m.mac_cmd, key }
        } else {
            Chord { ctrl: m.ctrl || m.command, alt: m.alt, shift: m.shift, cmd: false, key }
        }
    }

    /// A default written for Windows, on this platform: on macOS Ctrl becomes
    /// Cmd (Ctrl+Tab stays, as in every Mac app). Chords that already use Cmd are
    /// macOS chords and stay as they are (Cmd+Ctrl+F must not become Cmd+F).
    pub fn for_platform(self) -> Chord {
        if MAC && self.ctrl && !self.cmd && self.key != Key::Tab {
            Chord { ctrl: false, cmd: true, ..self }
        } else {
            self
        }
    }

    /// Parse `Ctrl+Shift+C`, `ctrl + shift + v`, `Ctrl+ADD`, `Ctrl++`, `F11`, ...
    pub fn parse(text: &str) -> Result<Chord, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("empty shortcut".into());
        }
        let parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let (mods, key_name) = match parts.as_slice() {
            // "Ctrl++" / "+" : the key is the plus sign itself.
            [rest @ .., "", ""] => (rest, "+"),
            [rest @ .., key] => (rest, *key),
            [] => return Err("empty shortcut".into()),
        };
        if key_name.is_empty() {
            return Err(format!("\"{text}\" has no key"));
        }
        let mut chord = Chord::new(false, false, false, Key::A);
        for m in mods {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "ctl" | "strg" => chord.ctrl = true,
                "cmd" | "command" | "super" | "meta" if MAC => chord.cmd = true,
                "cmd" | "command" => chord.ctrl = true,
                "alt" | "option" | "opt" => chord.alt = true,
                "shift" | "shft" => chord.shift = true,
                "win" | "super" | "meta" | "windows" => {
                    return Err(format!("\"{text}\": the Windows key can't be used in shortcuts"));
                }
                "" => return Err(format!("\"{text}\" has an empty part")),
                other => return Err(format!("\"{text}\": unknown modifier \"{other}\"")),
            }
        }
        chord.key = parse_key(key_name).ok_or_else(|| format!("\"{text}\": unknown key \"{key_name}\""))?;
        Ok(chord)
    }

    /// The modifiers and the key, e.g. `["Ctrl", "Shift", "C"]` (for key caps).
    pub fn parts(&self) -> Vec<&'static str> {
        let mut parts = Vec::with_capacity(5);
        if self.cmd {
            parts.push("Cmd");
        }
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push(ALT_NAME);
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(key_name(self.key));
        parts
    }

    /// Whether the chord can be a shortcut: keys that type text or edit the
    /// command line need Ctrl or Alt (function keys and Shift+Insert-style
    /// editing keys are fine). Returns why not.
    pub fn bindable(&self) -> Result<(), &'static str> {
        if self.ctrl || self.alt || self.cmd {
            return Ok(());
        }
        let function_key = Key::ALL
            .iter()
            .position(|k| *k == self.key)
            .zip(Key::ALL.iter().position(|k| *k == Key::F1))
            .is_some_and(|(i, f1)| i >= f1 && i < f1 + 35);
        let editing = matches!(
            self.key,
            Key::Insert
                | Key::Delete
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
                | Key::ArrowLeft
                | Key::ArrowRight
                | Key::ArrowUp
                | Key::ArrowDown
                | Key::Tab
                | Key::Enter
                | Key::Backspace
                | Key::Escape
        );
        if function_key || matches!(self.key, Key::Pause | Key::PrintScreen | Key::Menu) || (editing && self.shift) {
            Ok(())
        } else if editing {
            Err(if MAC {
                "Add Cmd, Ctrl, Option or Shift: on its own this key is needed in the terminal"
            } else {
                "Add Ctrl, Alt or Shift: on its own this key is needed in the terminal"
            })
        } else {
            Err(if MAC { "Add Cmd, Ctrl or Option: this key types text" } else { "Add Ctrl or Alt: this key types text" })
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.parts().join("+"))
    }
}

// --------------------------------------------------------- effective keymap

/// A chord of the default table, for this platform.
fn default_chord(text: &str) -> Chord {
    Chord::parse(text).unwrap_or_else(|e| panic!("bad default shortcut: {e}")).for_platform()
}

/// macOS conventions, ahead of the (translated) defaults.
fn mac_defaults(cmd: Command) -> &'static [&'static str] {
    match cmd {
        Command::NewTerminal => &["Cmd+T"],
        Command::CloseTab => &["Cmd+W"],
        // Shift+[ may arrive as "{" depending on the layout.
        Command::PrevTab => &["Cmd+Shift+[", "Cmd+Shift+{"],
        Command::NextTab => &["Cmd+Shift+]", "Cmd+Shift+}"],
        Command::Find => &["Cmd+F"],
        Command::FindNext => &["Cmd+G"],
        Command::FindPrevious => &["Cmd+Shift+G"],
        Command::Copy => &["Cmd+C"],
        Command::Paste => &["Cmd+V"],
        Command::SelectAll => &["Cmd+A"],
        Command::NewSession => &["Cmd+N"],
        Command::QuickConnect => &["Cmd+K"],
        Command::Fullscreen => &["Cmd+Ctrl+F"],
        Command::Exit => &["Cmd+Q"],
        _ => &[],
    }
}

/// The default chords of `cmd`.
pub fn defaults(cmd: Command) -> Vec<Chord> {
    let mac = if MAC { mac_defaults(cmd) } else { &[] };
    let mut out = Vec::new();
    for text in mac.iter().copied().chain(cmd.info().defaults.iter().map(|d| d.chord)) {
        let chord = default_chord(text);
        if !out.contains(&chord) {
            out.push(chord);
        }
    }
    out
}

/// The chords of `cmd` after the user's overrides (unparseable entries are skipped).
pub fn effective(overrides: &BTreeMap<String, Vec<String>>, cmd: Command) -> Vec<Chord> {
    match overrides.get(cmd.id()) {
        Some(list) => {
            let mut out = Vec::new();
            for chord in list.iter().filter_map(|s| Chord::parse(s).ok()) {
                if !out.contains(&chord) {
                    out.push(chord);
                }
            }
            out
        }
        None => defaults(cmd),
    }
}

/// Store `chords` as `cmd`'s keys (dropping the override when they equal the defaults).
pub fn set_chords(overrides: &mut BTreeMap<String, Vec<String>>, cmd: Command, chords: &[Chord]) {
    let mut unique: Vec<Chord> = Vec::new();
    for c in chords {
        if !unique.contains(c) {
            unique.push(*c);
        }
    }
    if unique == defaults(cmd) {
        overrides.remove(cmd.id());
    } else {
        overrides.insert(cmd.id().to_owned(), unique.iter().map(Chord::to_string).collect());
    }
}

/// Whether `cmd` has keys of its own (not the defaults).
pub fn is_customized(overrides: &BTreeMap<String, Vec<String>>, cmd: Command) -> bool {
    overrides.contains_key(cmd.id())
}

/// The effective shortcuts, rebuilt when the settings change.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    /// The overrides this map was built from; `None` for `Keymap::default()`, which binds
    /// nothing until the first [`Keymap::sync`].
    source: Option<BTreeMap<String, Vec<String>>>,
    /// Effective chords of each command, indexed like [`Command::ALL`].
    chords: Vec<Vec<Chord>>,
}

impl Keymap {
    /// The keymap for `overrides` (`Settings::keybindings`: command id → chords).
    pub fn new(overrides: &BTreeMap<String, Vec<String>>) -> Keymap {
        Keymap {
            source: Some(overrides.clone()),
            chords: Command::ALL.iter().map(|c| effective(overrides, *c)).collect(),
        }
    }

    /// Rebuild if `overrides` changed since the last call.
    pub fn sync(&mut self, overrides: &BTreeMap<String, Vec<String>>) {
        if self.source.as_ref() != Some(overrides) {
            *self = Keymap::new(overrides);
        }
    }

    /// The effective chords of `cmd` (empty when unbound); the first is the one shown in menus.
    pub fn chords(&self, cmd: Command) -> &[Chord] {
        self.chords.get(cmd.index()).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The first shortcut of `cmd` as text (for menus and tooltips), or "".
    pub fn label(&self, cmd: Command) -> String {
        self.chords(cmd).first().map(Chord::to_string).unwrap_or_default()
    }

    /// `text` followed by the first shortcut in parentheses, if there is one.
    pub fn hint(&self, text: &str, cmd: Command) -> String {
        match self.chords(cmd).first() {
            Some(c) => format!("{text}  ({c})"),
            None => text.to_owned(),
        }
    }

    /// The commands bound to `chord`, in registry order (the first one wins).
    pub fn commands_for(&self, chord: &Chord) -> Vec<Command> {
        Command::ALL.iter().copied().filter(|c| self.chords(*c).contains(chord)).collect()
    }

    /// The command `chord` runs: the first one in registry order bound to it.
    pub fn lookup(&self, chord: &Chord) -> Option<Command> {
        Command::ALL.iter().copied().find(|c| self.chords(*c).contains(chord))
    }

    /// Chords bound to more than one command.
    pub fn conflicts(&self) -> Vec<(Chord, Vec<Command>)> {
        let mut seen: Vec<(Chord, Vec<Command>)> = Vec::new();
        for cmd in Command::ALL {
            for chord in self.chords(cmd) {
                match seen.iter_mut().find(|(c, _)| c == chord) {
                    Some((_, cmds)) => cmds.push(cmd),
                    None => seen.push((*chord, vec![cmd])),
                }
            }
        }
        seen.retain(|(_, cmds)| cmds.len() > 1);
        seen
    }
}

// -------------------------------------------------------------- matching

/// A shortcut found in a frame's input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    /// Index of the key event in the frame's events.
    pub index: usize,
    pub command: Command,
    pub chord: Chord,
    /// A key-repeat (only commands that repeat run again; the key is still taken).
    pub repeat: bool,
}

/// Whether the key press at `index` typed text: a `Text` event follows it
/// before the next key press.
pub fn text_follows(events: &[Event], index: usize) -> bool {
    for event in events.iter().skip(index + 1) {
        match event {
            Event::Text(t) if !t.is_empty() => return true,
            Event::Key { pressed: true, key, .. } if !is_modifier_key(*key) => return false,
            _ => {}
        }
    }
    false
}

/// Whether a Ctrl+Alt press is really AltGr typing a character: either egui
/// delivered its text, or the keyboard layout types something for it
/// (`altgr_text`, see [`crate::keylayout::altgr_text`]). On macOS, Option
/// types characters instead (Option+2 is "@" on many layouts).
pub fn is_altgr_text(
    events: &[Event],
    index: usize,
    altgr_text: &dyn Fn(Key, Option<Key>, bool) -> Option<String>,
) -> bool {
    let Some(Event::Key { key, physical_key, modifiers, .. }) = events.get(index) else {
        return false;
    };
    if MAC {
        return modifiers.alt && !modifiers.ctrl && !modifiers.mac_cmd && text_follows(events, index);
    }
    let ctrl = modifiers.ctrl || modifiers.command;
    ctrl && modifiers.alt && (text_follows(events, index) || altgr_text(*key, *physical_key, modifiers.shift).is_some())
}

/// The shortcuts pressed in `events`, in order. AltGr characters (Ctrl+Alt keys
/// that type text on the current layout) never match.
pub fn find_hits(
    keymap: &Keymap,
    events: &[Event],
    altgr_text: &dyn Fn(Key, Option<Key>, bool) -> Option<String>,
) -> Vec<Hit> {
    let mut hits = Vec::new();
    for (index, event) in events.iter().enumerate() {
        let Event::Key { key, pressed: true, repeat, modifiers, .. } = event else {
            continue;
        };
        if is_modifier_key(*key) || is_altgr_text(events, index, altgr_text) {
            continue;
        }
        let chord = Chord::from_event(*key, *modifiers);
        if let Some(command) = keymap.lookup(&chord) {
            hits.push(Hit { index, command, chord, repeat: *repeat });
        }
    }
    hits
}

// ---------------------------------------------------- MobaXterm [HotKeys]

/// What importing MobaXterm's `[HotKeys]` changed.
#[derive(Debug, Default, PartialEq)]
pub struct MobaImport {
    /// (MobaXterm hotkey, its keys, our command).
    pub applied: Vec<(String, String, Command)>,
    /// MobaXterm hotkeys without an equivalent, or with keys we can't read.
    pub skipped: Vec<String>,
}

/// Apply MobaXterm hotkeys (`name`, `keys` pairs from `[HotKeys]`) to `overrides`:
/// each one replaces the default key that came from that MobaXterm hotkey and
/// keeps the other defaults. An empty value removes the key. With
/// `shift_insert_pastes` (MobaXterm's `PasteUsingShiftInsert`, on by default)
/// Shift+Insert keeps pasting next to a changed "Paste in terminal" key.
pub fn import_moba_hotkeys(
    overrides: &mut BTreeMap<String, Vec<String>>,
    hotkeys: &[(String, String)],
    shift_insert_pastes: bool,
) -> MobaImport {
    /// One key slot of a command: the MobaXterm hotkey it came from (if any) and its chord.
    type Slot = (Option<&'static str>, Option<Chord>);
    let mut report = MobaImport::default();
    let mut touched: Vec<(Command, Vec<Slot>)> = Vec::new();
    for (name, value) in hotkeys {
        let name = name.trim();
        let owner = Command::ALL
            .iter()
            .copied()
            .find(|c| c.info().defaults.iter().any(|d| d.moba.is_some_and(|m| m.eq_ignore_ascii_case(name))));
        let Some(cmd) = owner else {
            report.skipped.push(name.to_owned());
            continue;
        };
        let value = value.trim();
        let chord = if value.is_empty() || value.eq_ignore_ascii_case("none") {
            None
        } else {
            match Chord::parse(value) {
                Ok(c) => Some(c.for_platform()),
                Err(_) => {
                    report.skipped.push(format!("{name} ({value})"));
                    continue;
                }
            }
        };
        let pos = match touched.iter().position(|(c, _)| *c == cmd) {
            Some(pos) => pos,
            None => {
                let mac = if MAC { mac_defaults(cmd) } else { &[] };
                let slots = mac
                    .iter()
                    .map(|c| (None, Some(default_chord(c))))
                    .chain(cmd.info().defaults.iter().map(|d| (d.moba, Some(default_chord(d.chord)))))
                    .collect();
                touched.push((cmd, slots));
                touched.len() - 1
            }
        };
        let slots = &mut touched[pos].1;
        if shift_insert_pastes && cmd == Command::Paste {
            // Shift+Insert stays: the imported key comes in addition.
            slots.push((None, chord));
        } else {
            for slot in slots.iter_mut() {
                if slot.0.is_some_and(|m| m.eq_ignore_ascii_case(name)) {
                    slot.1 = chord;
                }
            }
        }
        report.applied.push((name.to_owned(), chord.map(|c| c.to_string()).unwrap_or_default(), cmd));
    }
    for (cmd, slots) in touched {
        let chords: Vec<Chord> = slots.into_iter().filter_map(|(_, c)| c).collect();
        set_chords(overrides, cmd, &chords);
    }
    report
}

/// macOS: Cmd shortcuts, Option for Alt.
#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::*;

    #[test]
    fn mac_defaults_use_cmd() {
        let keymap = Keymap::new(&BTreeMap::new());
        assert_eq!(keymap.conflicts(), vec![]);
        let c = |s: &str| Chord::parse(s).unwrap();
        assert!(c("Cmd+T").cmd && !c("Cmd+T").ctrl);
        assert_eq!(keymap.lookup(&c("Cmd+T")), Some(Command::NewTerminal));
        assert_eq!(keymap.lookup(&c("Cmd+C")), Some(Command::Copy));
        assert_eq!(keymap.lookup(&c("Cmd+V")), Some(Command::Paste));
        assert_eq!(keymap.lookup(&c("Cmd+Option+T")), Some(Command::NewTerminal));
        assert_eq!(keymap.lookup(&c("Ctrl+Tab")), Some(Command::NextTab));
        // Mac-written defaults keep their modifiers: Cmd+Ctrl+F is not Cmd+F.
        assert_eq!(keymap.lookup(&c("Cmd+F")), Some(Command::Find));
        assert_eq!(keymap.lookup(&c("Cmd+Ctrl+F")), Some(Command::Fullscreen));
        assert_eq!(keymap.label(Command::Copy), "Cmd+C");
        assert_eq!(c("Ctrl+Alt+T").to_string(), "Ctrl+Option+T");
        // The terminal's Control keys stay free.
        for free in ["Ctrl+C", "Ctrl+V", "Ctrl+K", "Ctrl+W", "Ctrl+A", "Option+B"] {
            assert_eq!(keymap.lookup(&c(free)), None, "{free} must reach the terminal");
        }
        let cmd_c = Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE };
        assert_eq!(Chord::from_event(Key::C, cmd_c), c("Cmd+C"));
        assert_eq!(Chord::from_event(Key::C, Modifiers::CTRL), c("Ctrl+C"));
    }

    #[test]
    fn option_typing_is_text() {
        let keymap = Keymap::new(&BTreeMap::new());
        let option = Modifiers { alt: true, ..Modifiers::NONE };
        let events = [
            Event::Key { key: Key::F4, physical_key: None, pressed: true, repeat: false, modifiers: option },
            Event::Key { key: Key::Num2, physical_key: None, pressed: true, repeat: false, modifiers: option },
            Event::Text("@".into()),
        ];
        assert!(!is_altgr_text(&events, 0, &|_, _, _| None));
        assert!(is_altgr_text(&events, 1, &|_, _, _| None));
        let hits = find_hits(&keymap, &events, &|_, _, _| None);
        assert_eq!(hits.iter().map(|h| h.command).collect::<Vec<_>>(), [Command::Exit]);
    }
}

/// The default table as on Windows and Linux.
#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::*;

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn no_altgr(_: Key, _: Option<Key>, _: bool) -> Option<String> {
        None
    }

    fn german(key: Key, physical: Option<Key>, shift: bool) -> Option<String> {
        if shift {
            return None;
        }
        crate::keylayout::test_layout::german_altgr(physical.unwrap_or(key)).map(str::to_owned)
    }

    const CTRL_ALT: Modifiers = Modifiers { alt: true, ctrl: true, shift: false, mac_cmd: false, command: true };

    #[test]
    fn chords_parse_and_format_round_trip() {
        for text in [
            "Ctrl+Shift+C",
            "Ctrl+Alt+T",
            "Shift+Insert",
            "Ctrl+Alt+Left",
            "Ctrl+Shift+Tab",
            "F11",
            "Ctrl+F2",
            "Ctrl+Plus",
            "Ctrl+-",
            "Ctrl+=",
            "Ctrl+,",
            "Ctrl+0",
            "Alt+F4",
            "Ctrl+Shift+PageUp",
            "Ctrl+Alt+Shift+Esc",
            "Ctrl+[",
            "Ctrl+\\",
        ] {
            let chord = Chord::parse(text).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(chord.to_string(), text);
            assert_eq!(Chord::parse(&chord.to_string()), Ok(chord));
        }
        // Every key egui knows survives a round trip.
        for key in Key::ALL.iter().copied().filter(|k| !is_modifier_key(*k)) {
            let chord = Chord::new(true, false, true, key);
            assert_eq!(Chord::parse(&chord.to_string()), Ok(chord), "{key:?} -> {chord}");
        }
    }

    #[test]
    fn mobaxterm_spellings_parse() {
        let parse = |s: &str| Chord::parse(s).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(parse("Ctrl + Shift + V"), Chord::new(true, false, true, Key::V));
        assert_eq!(parse("Shift+INSERT"), Chord::new(false, false, true, Key::Insert));
        assert_eq!(parse("Ctrl+Alt+LEFT"), Chord::new(true, true, false, Key::ArrowLeft));
        assert_eq!(parse("Ctrl+Alt+RIGHT"), Chord::new(true, true, false, Key::ArrowRight));
        assert_eq!(parse("Ctrl+TAB"), Chord::new(true, false, false, Key::Tab));
        assert_eq!(parse("Ctrl+ADD"), Chord::new(true, false, false, Key::Plus));
        assert_eq!(parse("Ctrl+SUBTRACT"), Chord::new(true, false, false, Key::Minus));
        assert_eq!(parse("Ctrl+SPACE"), Chord::new(true, false, false, Key::Space));
        assert_eq!(parse("ctrl+shift+f3"), Chord::new(true, false, true, Key::F3));
        assert_eq!(parse("Ctrl++"), Chord::new(true, false, false, Key::Plus));
        assert_eq!(parse("Ctrl + +"), Chord::new(true, false, false, Key::Plus));
        assert_eq!(parse("Ctrl+NumpadAdd"), Chord::new(true, false, false, Key::Plus));
        assert_eq!(parse("CTRL+PGDN"), Chord::new(true, false, false, Key::PageDown));
        assert_eq!(parse("Strg+Alt+Q"), Chord::new(true, true, false, Key::Q));
        for bad in ["", "Ctrl+", "Ctrl+Foo", "Hyper+A", "Win+E", "Ctrl+ShiftLeft", "+Ctrl"] {
            assert!(Chord::parse(bad).is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn defaults_parse_and_do_not_conflict() {
        let keymap = Keymap::new(&BTreeMap::new());
        assert_eq!(keymap.conflicts(), vec![]);
        let mut ids = std::collections::HashSet::new();
        for cmd in Command::ALL {
            assert!(ids.insert(cmd.id()), "duplicate id {}", cmd.id());
            for chord in defaults(cmd) {
                assert_eq!(chord.bindable(), Ok(()), "{cmd:?} {chord}");
            }
        }
        // MobaXterm's table, as shipped in MobaXterm.exe.
        let c = |s: &str| Chord::parse(s).unwrap();
        assert_eq!(keymap.lookup(&c("Ctrl+Alt+T")), Some(Command::NewTerminal));
        assert_eq!(keymap.lookup(&c("Ctrl+Alt+Q")), Some(Command::CloseTab));
        assert_eq!(keymap.lookup(&c("Shift+Insert")), Some(Command::Paste));
        assert_eq!(keymap.lookup(&c("Ctrl+Shift+F3")), Some(Command::FindNext));
        assert_eq!(keymap.lookup(&c("Ctrl+ADD")), Some(Command::ZoomIn));
        assert_eq!(keymap.lookup(&c("Ctrl+F2")), Some(Command::RenameTab));
        // Keys terminal programs need stay free.
        for free in ["Ctrl+C", "Ctrl+V", "Ctrl+K", "Ctrl+W", "Ctrl+Left", "Ctrl+Backspace", "Ctrl+Delete", "Alt+B", "Shift+Home"] {
            assert_eq!(keymap.lookup(&c(free)), None, "{free} must reach the terminal");
        }
    }

    #[test]
    fn overrides_replace_unbind_and_reset() {
        let mut overrides = BTreeMap::new();
        let c = |s: &str| Chord::parse(s).unwrap();
        set_chords(&mut overrides, Command::Copy, &[c("Ctrl+C"), c("Ctrl+C")]);
        assert_eq!(overrides.get("copy"), Some(&vec!["Ctrl+C".to_owned()]));
        set_chords(&mut overrides, Command::CloseTab, &[]);
        assert_eq!(overrides.get("close_tab"), Some(&vec![]));
        let keymap = Keymap::new(&overrides);
        assert_eq!(keymap.lookup(&c("Ctrl+C")), Some(Command::Copy));
        assert_eq!(keymap.lookup(&c("Ctrl+Shift+C")), None);
        assert_eq!(keymap.lookup(&c("Ctrl+Shift+W")), None);
        assert_eq!(keymap.label(Command::CloseTab), "");
        assert_eq!(keymap.label(Command::NewTerminal), "Ctrl+Alt+T");
        assert!(is_customized(&overrides, Command::Copy));
        // Setting the defaults again removes the override.
        set_chords(&mut overrides, Command::Copy, &defaults(Command::Copy));
        assert!(!overrides.contains_key("copy"));
        // Garbage in settings.toml is skipped, unknown ids are ignored.
        overrides.insert("paste".into(), vec!["Ctrl+Nope".into(), "ctrl + shift + v".into()]);
        overrides.insert("teleport".into(), vec!["Ctrl+Alt+X".into()]);
        let keymap = Keymap::new(&overrides);
        assert_eq!(keymap.chords(Command::Paste), &[c("Ctrl+Shift+V")]);
        assert_eq!(keymap.lookup(&c("Ctrl+Alt+X")), None);
        // A chord bound twice is a conflict; the first command in the registry wins.
        set_chords(&mut overrides, Command::Find, &[c("Ctrl+Shift+V")]);
        let keymap = Keymap::new(&overrides);
        assert_eq!(keymap.conflicts(), vec![(c("Ctrl+Shift+V"), vec![Command::Find, Command::Paste])]);
        assert_eq!(keymap.lookup(&c("Ctrl+Shift+V")), Some(Command::Find));
    }

    #[test]
    fn keymap_resyncs_only_on_change() {
        let mut overrides = BTreeMap::new();
        let mut keymap = Keymap::default();
        keymap.sync(&overrides);
        assert_eq!(keymap.label(Command::Copy), "Ctrl+Insert");
        overrides.insert("copy".to_owned(), vec!["Ctrl+Shift+C".to_owned()]);
        keymap.sync(&overrides);
        assert_eq!(keymap.label(Command::Copy), "Ctrl+Shift+C");
        assert_eq!(keymap.hint("Copy", Command::Copy), "Copy  (Ctrl+Shift+C)");
    }

    #[test]
    fn matcher_finds_shortcuts_in_order() {
        let keymap = Keymap::new(&BTreeMap::new());
        let events = vec![
            Event::Text("ls".into()),
            press(Key::T, Modifiers::CTRL | Modifiers::SHIFT),
            press(Key::ControlLeft, Modifiers::CTRL),
            press(Key::C, Modifiers::CTRL),
            press(Key::Tab, Modifiers::CTRL),
            Event::Key { key: Key::W, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::CTRL | Modifiers::SHIFT },
            press(Key::F11, Modifiers::NONE),
        ];
        let hits = find_hits(&keymap, &events, &no_altgr);
        let found: Vec<(usize, Command)> = hits.iter().map(|h| (h.index, h.command)).collect();
        assert_eq!(found, vec![(1, Command::NewTerminal), (4, Command::NextTab), (6, Command::Fullscreen)]);
        // Shift must match exactly: Ctrl+Shift+Tab is "previous", Ctrl+Tab "next".
        let hits = find_hits(&keymap, &[press(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT)], &no_altgr);
        assert_eq!(hits[0].command, Command::PrevTab);
    }

    #[test]
    fn altgr_text_never_triggers_ctrl_alt_shortcuts() {
        let keymap = Keymap::new(&BTreeMap::new());
        // Ctrl+Alt+Q closes the tab on a US layout...
        let q = press(Key::Q, CTRL_ALT);
        assert_eq!(find_hits(&keymap, std::slice::from_ref(&q), &no_altgr)[0].command, Command::CloseTab);
        // ...but types "@" on a German one (AltGr+Q), as do AltGr+2 = ² and AltGr+7 = {.
        for key in [Key::Q, Key::Num2, Key::Num3, Key::Num7, Key::E] {
            let events = [press(key, CTRL_ALT)];
            assert_eq!(find_hits(&keymap, &events, &german), vec![], "AltGr+{key:?}");
        }
        // Ctrl+Alt+1 / Ctrl+Alt+T type nothing on German: still shortcuts there.
        assert_eq!(find_hits(&keymap, &[press(Key::Num1, CTRL_ALT)], &german)[0].command, Command::LayoutSingle);
        assert_eq!(find_hits(&keymap, &[press(Key::T, CTRL_ALT)], &german)[0].command, Command::NewTerminal);
        // The physical key decides (QWERTZ: the logical Z sits on the US Y key).
        let z = Event::Key { key: Key::Z, physical_key: Some(Key::Q), pressed: true, repeat: false, modifiers: CTRL_ALT };
        assert!(is_altgr_text(&[z], 0, &german));
        // Whatever the layout, a key whose text egui delivered is text.
        for key in [Key::Q, Key::Num2, Key::Num7] {
            let events = [press(key, CTRL_ALT), Event::Text("@".into())];
            assert_eq!(find_hits(&keymap, &events, &no_altgr), vec![], "{key:?} + text");
            assert!(text_follows(&events, 0));
        }
        // Text of a later key press doesn't count.
        let events = [press(Key::Q, CTRL_ALT), press(Key::X, Modifiers::NONE), Event::Text("x".into())];
        assert_eq!(find_hits(&keymap, &events, &no_altgr)[0].command, Command::CloseTab);
        // Real AltGr arrives without Ctrl/Alt (winit filters them): plain text, no shortcut.
        let events = [press(Key::AltRight, Modifiers::NONE), press(Key::Q, Modifiers::NONE), Event::Text("@".into())];
        assert_eq!(find_hits(&keymap, &events, &german), vec![]);
    }

    #[test]
    fn bindable_chords() {
        let c = |s: &str| Chord::parse(s).unwrap();
        assert!(c("A").bindable().is_err());
        assert!(c("Shift+A").bindable().is_err());
        assert!(c("Space").bindable().is_err());
        assert!(c("Left").bindable().is_err());
        assert!(c("Enter").bindable().is_err());
        assert!(c("Ctrl+A").bindable().is_ok());
        assert!(c("Alt+A").bindable().is_ok());
        assert!(c("F3").bindable().is_ok());
        assert!(c("Shift+Insert").bindable().is_ok());
        assert!(c("Shift+PageUp").bindable().is_ok());
    }

    #[test]
    fn mobaxterm_hotkeys_import() {
        let mut overrides = BTreeMap::new();
        let hotkeys = vec![
            ("Paste in terminal".to_owned(), "Ctrl + Shift + V".to_owned()),
            ("Close current tab".to_owned(), "Ctrl+Shift+F4".to_owned()),
            ("Cycle through tabs".to_owned(), "".to_owned()),
            ("Start the X server".to_owned(), "Ctrl+Shift+X".to_owned()),
            ("Terminal zoom".to_owned(), "Ctrl+Bogus".to_owned()),
        ];
        let report = import_moba_hotkeys(&mut overrides, &hotkeys, false);
        assert_eq!(
            report.applied,
            vec![
                ("Paste in terminal".to_owned(), "Ctrl+Shift+V".to_owned(), Command::Paste),
                ("Close current tab".to_owned(), "Ctrl+Shift+F4".to_owned(), Command::CloseTab),
                ("Cycle through tabs".to_owned(), String::new(), Command::NextTab),
            ]
        );
        assert_eq!(report.skipped, vec!["Start the X server".to_owned(), "Terminal zoom (Ctrl+Bogus)".to_owned()]);
        let keymap = Keymap::new(&overrides);
        let c = |s: &str| Chord::parse(s).unwrap();
        // The MobaXterm key is replaced, the modern extra stays (and is not doubled).
        assert_eq!(keymap.chords(Command::Paste), &[c("Ctrl+Shift+V")]);
        assert_eq!(keymap.chords(Command::CloseTab), &[c("Ctrl+Shift+F4"), c("Ctrl+Shift+W")]);
        assert_eq!(keymap.chords(Command::NextTab), &[c("Ctrl+Alt+Right")]);
        assert_eq!(keymap.chords(Command::ZoomIn), defaults(Command::ZoomIn).as_slice());
        // Importing MobaXterm's own defaults changes nothing.
        let mut clean = BTreeMap::new();
        let report = import_moba_hotkeys(&mut clean, &[("Start a new tab".into(), "Ctrl+Alt+T".into())], true);
        assert_eq!(report.applied.len(), 1);
        assert!(clean.is_empty());
        // MobaXterm keeps Shift+Insert pasting by default (PasteUsingShiftInsert): the
        // user's "Paste in terminal=Ctrl + Shift + V" then equals RustXterm's defaults.
        let mut user = BTreeMap::new();
        import_moba_hotkeys(&mut user, &hotkeys[..1], true);
        assert!(user.is_empty(), "{user:?}");
        let mut other = BTreeMap::new();
        import_moba_hotkeys(&mut other, &[("Paste in terminal".into(), "Ctrl+Alt+V".into())], true);
        assert_eq!(Keymap::new(&other).chords(Command::Paste), &[c("Shift+Insert"), c("Ctrl+Shift+V"), c("Ctrl+Alt+V")]);
    }
}
