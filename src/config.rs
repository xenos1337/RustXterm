//! User settings (`settings.toml` in the data folder) and terminal color schemes.
//!
//! [`Settings`] is versioned: [`SETTINGS_VERSION`] bumps run a migration on load that
//! moves values left at old defaults to the new defaults and keeps the user's choices.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::util::{data_dir, write_atomic};

pub type Rgb8 = [u8; 3];

/// Terminal color scheme: 16 ANSI colors plus default foreground/background.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Palette {
    pub name: String,
    pub foreground: Rgb8,
    pub background: Rgb8,
    pub cursor: Rgb8,
    pub selection: Rgb8,
    /// black, red, green, yellow, blue, magenta, cyan, white, then the bright variants.
    pub ansi: [Rgb8; 16],
}

impl Default for Palette {
    fn default() -> Self {
        Palette::rustxterm_dark()
    }
}

impl Palette {
    /// Modern default scheme; its background matches the app's `theme::BG_BASE`
    /// so the terminal blends into the window.
    pub fn rustxterm_dark() -> Self {
        Palette {
            name: "RustXterm Dark".into(),
            foreground: [228, 228, 234],
            background: [22, 22, 28],
            cursor: [122, 162, 247],
            selection: [45, 53, 80],
            ansi: [
                [28, 28, 35],
                [247, 118, 142],
                [158, 206, 106],
                [224, 175, 104],
                [122, 162, 247],
                [187, 154, 247],
                [125, 207, 255],
                [192, 192, 204],
                [86, 86, 99],
                [255, 143, 163],
                [181, 228, 140],
                [240, 201, 135],
                [154, 184, 255],
                [205, 180, 255],
                [164, 223, 255],
                [244, 244, 248],
            ],
        }
    }

    /// The stock MobaXterm "Windows dark theme" terminal colors.
    pub fn mobaxterm() -> Self {
        Palette {
            name: "MobaXterm".into(),
            foreground: [236, 236, 236],
            background: [30, 30, 30],
            cursor: [180, 180, 192],
            selection: [38, 79, 120],
            ansi: [
                [30, 30, 30],
                [255, 96, 96],
                [14, 177, 108],
                [190, 190, 18],
                [18, 150, 190],
                [255, 77, 255],
                [84, 204, 239],
                [204, 204, 204],
                [128, 128, 128],
                [255, 128, 128],
                [24, 237, 147],
                [222, 220, 18],
                [27, 186, 233],
                [255, 125, 255],
                [142, 221, 244],
                [255, 255, 255],
            ],
        }
    }

    pub fn presets() -> Vec<Palette> {
        vec![
            Palette::rustxterm_dark(),
            Palette::mobaxterm(),
            Palette {
                name: "Tango Dark".into(),
                foreground: [211, 215, 207],
                background: [46, 52, 54],
                cursor: [211, 215, 207],
                selection: [74, 99, 125],
                ansi: [
                    [46, 52, 54],
                    [204, 0, 0],
                    [78, 154, 6],
                    [196, 160, 0],
                    [52, 101, 164],
                    [117, 80, 123],
                    [6, 152, 154],
                    [211, 215, 207],
                    [85, 87, 83],
                    [239, 41, 41],
                    [138, 226, 52],
                    [252, 233, 79],
                    [114, 159, 207],
                    [173, 127, 168],
                    [52, 226, 226],
                    [238, 238, 236],
                ],
            },
            Palette {
                name: "Solarized Dark".into(),
                foreground: [131, 148, 150],
                background: [0, 43, 54],
                cursor: [147, 161, 161],
                selection: [7, 54, 66],
                ansi: [
                    [7, 54, 66],
                    [220, 50, 47],
                    [133, 153, 0],
                    [181, 137, 0],
                    [38, 139, 210],
                    [211, 54, 130],
                    [42, 161, 152],
                    [238, 232, 213],
                    [0, 43, 54],
                    [203, 75, 22],
                    [88, 110, 117],
                    [101, 123, 131],
                    [131, 148, 150],
                    [108, 113, 196],
                    [147, 161, 161],
                    [253, 246, 227],
                ],
            },
            Palette {
                name: "Monokai".into(),
                foreground: [248, 248, 242],
                background: [39, 40, 34],
                cursor: [248, 248, 240],
                selection: [73, 72, 62],
                ansi: [
                    [39, 40, 34],
                    [249, 38, 114],
                    [166, 226, 46],
                    [244, 191, 117],
                    [102, 217, 239],
                    [174, 129, 255],
                    [161, 239, 228],
                    [248, 248, 242],
                    [117, 113, 94],
                    [249, 38, 114],
                    [166, 226, 46],
                    [244, 191, 117],
                    [102, 217, 239],
                    [174, 129, 255],
                    [161, 239, 228],
                    [249, 248, 245],
                ],
            },
            Palette {
                name: "Dracula".into(),
                foreground: [248, 248, 242],
                background: [40, 42, 54],
                cursor: [248, 248, 242],
                selection: [68, 71, 90],
                ansi: [
                    [33, 34, 44],
                    [255, 85, 85],
                    [80, 250, 123],
                    [241, 250, 140],
                    [189, 147, 249],
                    [255, 121, 198],
                    [139, 233, 253],
                    [248, 248, 242],
                    [98, 114, 164],
                    [255, 110, 110],
                    [105, 255, 148],
                    [255, 255, 165],
                    [214, 172, 255],
                    [255, 146, 223],
                    [164, 255, 255],
                    [255, 255, 255],
                ],
            },
            Palette {
                name: "Light".into(),
                foreground: [30, 30, 30],
                background: [255, 255, 255],
                cursor: [60, 60, 60],
                selection: [173, 214, 255],
                ansi: [
                    [0, 0, 0],
                    [194, 54, 33],
                    [37, 188, 36],
                    [173, 173, 39],
                    [73, 46, 225],
                    [211, 56, 211],
                    [51, 187, 200],
                    [203, 204, 205],
                    [129, 131, 131],
                    [252, 57, 31],
                    [49, 231, 34],
                    [190, 190, 18],
                    [88, 51, 255],
                    [249, 53, 248],
                    [20, 240, 240],
                    [233, 235, 235],
                ],
            },
        ]
    }

    /// Resolve an xterm 256-color index (and the special 256+ indices) to RGB.
    pub fn indexed(&self, index: usize) -> Rgb8 {
        match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let i = index - 16;
                let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                [level(i / 36), level((i / 6) % 6), level(i % 6)]
            }
            232..=255 => {
                let v = (8 + (index - 232) * 10) as u8;
                [v, v, v]
            }
            256 => self.foreground,
            257 => self.background,
            258 => self.cursor,
            _ => self.foreground,
        }
    }
}

/// What Ctrl+Backspace sends (delete the previous word).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CtrlBackspace {
    /// Per session type: what the shell on the other side understands best.
    #[default]
    Auto,
    /// `^W` (bash/zsh/readline, vim insert mode).
    CtrlW,
    /// `^H` (Windows shells: PowerShell's "delete word").
    CtrlH,
    /// `ESC DEL` (Alt+Backspace: readline backward-kill-word).
    EscDel,
    /// Same as Backspace.
    Backspace,
}

/// When the terminal scrollbar is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ScrollbarMode {
    /// While scrolled back or hovered.
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CursorStyleSetting {
    #[default]
    Block,
    Underline,
    Beam,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RemoteClipboard {
    Allow,
    #[default]
    Ask,
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PasswordPolicy {
    #[default]
    Ask,
    Always,
    Never,
}

/// Protection on new SSH transports, including each jump host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SshProtection {
    #[default]
    PreferHybrid,
    RequireHybrid,
    RequireComposite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HostKeyPolicy {
    /// Trust new hosts automatically, warn and ask when a known key changes.
    #[default]
    AcceptNew,
    /// Ask before trusting any unknown host key.
    Ask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DefaultShell {
    PowerShell,
    Pwsh,
    Cmd,
    Wsl,
    GitBash,
    /// The user's login shell (`$SHELL`) on macOS and Linux.
    System,
}

impl Default for DefaultShell {
    fn default() -> Self {
        if cfg!(windows) { DefaultShell::PowerShell } else { DefaultShell::System }
    }
}

impl DefaultShell {
    /// The shells offered on this platform.
    pub fn available() -> &'static [DefaultShell] {
        if cfg!(windows) {
            &[DefaultShell::PowerShell, DefaultShell::Pwsh, DefaultShell::Cmd, DefaultShell::Wsl, DefaultShell::GitBash]
        } else {
            &[DefaultShell::System, DefaultShell::Pwsh]
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DefaultShell::PowerShell => "Windows PowerShell",
            DefaultShell::Pwsh => "PowerShell 7 (pwsh)",
            DefaultShell::Cmd => "Command Prompt (cmd)",
            DefaultShell::Wsl => "WSL (default distribution)",
            DefaultShell::GitBash => "Git Bash",
            DefaultShell::System => "Login shell ($SHELL)",
        }
    }
}

/// The groups of output highlighting, each of which can be turned off on its own
/// (all of them follow the master switch `Settings::highlight_output`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HighlightRules {
    /// Words such as "error", "failed", "warning", "ok" and "success".
    pub keywords: bool,
    /// HTTP methods and status codes in web server logs and `curl -v` output.
    pub http: bool,
    /// IPv4, IPv6 and MAC addresses.
    pub addresses: bool,
    /// Web links (`http://`, `https://`, `ftp://`).
    pub links: bool,
}

impl Default for HighlightRules {
    fn default() -> Self {
        HighlightRules { keywords: true, http: true, addresses: true, links: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Settings format version (missing in files written before the redesign).
    #[serde(default)]
    pub version: u32,

    // Terminal appearance
    pub font_name: String,
    pub font_size: f32,
    pub palette: Palette,
    /// App colour theme: the name of a built-in theme.
    pub ui_theme: String,
    /// Accent colour override (`None` = the theme's own accent).
    pub accent_override: Option<[u8; 3]>,
    /// The terminal uses the theme's colours (otherwise `palette` is chosen separately).
    pub terminal_follows_theme: bool,
    /// Icon pack: a built-in pack id or a folder in `icon-packs/`.
    pub icon_pack: String,
    pub bold_as_bright: bool,
    /// Colour meaningful text (keywords, HTTP status codes, addresses, links) in output
    /// that has no colours of its own, like MobaXterm. Turns off every group in `highlight`.
    #[serde(alias = "highlight_keywords")]
    pub highlight_output: bool,
    /// Which groups of output highlighting are on.
    pub highlight: HighlightRules,
    pub cursor_style: CursorStyleSetting,
    pub cursor_blink: bool,
    pub scrollback_lines: usize,
    pub padding: f32,

    // Terminal behaviour
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    pub warn_multiline_paste: bool,
    /// Whether programs in the terminal may write to the system clipboard (OSC 52).
    pub remote_clipboard: RemoteClipboard,
    pub backspace_sends_ctrl_h: bool,
    pub visual_bell: bool,
    pub term_type: String,
    pub log_sessions: bool,
    pub log_dir: String,

    // Keyboard (shortcuts and the keys sent to the terminal)
    /// Shortcut overrides: action id -> key chords like "Ctrl+Shift+C" (an empty
    /// list unbinds). Actions not listed use their defaults (MobaXterm's + modern ones).
    pub keybindings: std::collections::BTreeMap<String, Vec<String>>,
    /// Ctrl+C copies when text is selected (otherwise it always sends ^C).
    pub ctrl_c_copies_selection: bool,
    /// Ctrl+V pastes (otherwise it sends ^V).
    pub ctrl_v_pastes: bool,
    pub ctrl_backspace: CtrlBackspace,
    /// Alt+key sends ESC + key (Meta), for shells and editors.
    pub alt_is_meta: bool,

    // Terminal look & feel
    /// The cursor glides to its new position (smooth typing).
    pub smooth_cursor: bool,
    /// Mouse-wheel scrolling animates smoothly.
    pub smooth_scrolling: bool,
    /// Cursor colour override (`None` = the palette's cursor colour).
    pub cursor_color: Option<[u8; 3]>,
    /// Bar/underline cursor thickness in pixels.
    pub cursor_thickness: f32,
    /// Line height multiplier (1.0 = the font's own).
    pub line_height: f32,
    /// Extra space between characters, in pixels.
    pub letter_spacing: f32,
    pub scrollbar: ScrollbarMode,
    /// Play the system sound on BEL.
    pub bell_sound: bool,
    /// Characters that end a word for double-click selection.
    pub word_separators: String,
    /// Strip trailing spaces from copied lines.
    pub trim_trailing_whitespace: bool,
    /// Middle-click pastes.
    pub middle_click_paste: bool,
    /// Jump to the bottom when typing while scrolled back.
    pub scroll_on_keypress: bool,
    /// Jump to the bottom on new output while scrolled back.
    pub scroll_on_output: bool,
    /// Lines scrolled per mouse-wheel notch.
    pub wheel_scroll_lines: u32,

    // General
    pub default_shell: DefaultShell,
    pub confirm_exit: bool,
    pub ui_zoom: f32,
    /// Turn off UI animations.
    pub reduce_motion: bool,
    pub show_sidebar: bool,
    pub sidebar_width: f32,
    pub restore_sessions_on_start: bool,
    /// Look for a newer release on GitHub at startup (at most once a day).
    pub check_for_updates: bool,
    /// Download a newer release found by the check and install it in the app.
    pub auto_update: bool,

    // SSH
    pub ssh_keepalive_secs: u64,
    pub ssh_connect_timeout_secs: u64,
    pub ssh_remote_monitoring: bool,
    pub ssh_auto_sftp: bool,
    pub ssh_use_agent: bool,
    pub ssh_try_default_keys: bool,
    pub host_key_policy: HostKeyPolicy,
    pub ssh_protection: SshProtection,
    pub require_hybrid_tls: bool,
    pub password_policy: PasswordPolicy,
    pub x11_display: String,
    pub sftp_show_hidden: bool,

    // External viewers
    pub vnc_viewer: String,

    // Housekeeping
    pub recent_sessions: Vec<String>,
    pub last_open_sessions: Vec<String>,
    pub mobaxterm_imported: bool,
    /// Unix time of the last update check.
    pub update_checked_at: u64,
    /// The newest release found (`X.Y.Z`), shown until the user updates or skips it.
    pub update_available: String,
    /// A release the user chose to skip.
    pub update_skipped: String,
}

/// Current settings format version (see [Settings::migrate]).
pub const SETTINGS_VERSION: u32 = 6;

pub const DEFAULT_UI_THEME: &str = "RustXterm Dark";
pub const DEFAULT_ICON_PACK: &str = "outline";
/// Word boundaries for double-click selection (besides whitespace).
pub const DEFAULT_WORD_SEPARATORS: &str = " \t'\"`()[]{}<>|,;:=";

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: SETTINGS_VERSION,
            font_name: crate::fonts::default_font_name(),
            font_size: 13.0,
            palette: Palette::default(),
            ui_theme: DEFAULT_UI_THEME.into(),
            accent_override: None,
            terminal_follows_theme: true,
            icon_pack: DEFAULT_ICON_PACK.into(),
            bold_as_bright: true,
            highlight_output: true,
            highlight: HighlightRules::default(),
            cursor_style: CursorStyleSetting::Block,
            cursor_blink: false,
            scrollback_lines: 10_000,
            padding: 8.0,
            copy_on_select: true,
            right_click_paste: true,
            warn_multiline_paste: false,
            remote_clipboard: RemoteClipboard::Ask,
            backspace_sends_ctrl_h: false,
            visual_bell: true,
            term_type: "xterm-256color".into(),
            log_sessions: false,
            log_dir: data_dir().join("logs").to_string_lossy().into_owned(),
            keybindings: Default::default(),
            // On macOS Cmd+C / Cmd+V copy and paste; Ctrl+C and Ctrl+V go to the shell.
            ctrl_c_copies_selection: !cfg!(target_os = "macos"),
            ctrl_v_pastes: !cfg!(target_os = "macos"),
            ctrl_backspace: CtrlBackspace::Auto,
            // On macOS Option types characters (@, €, å on many layouts), as in Terminal.app.
            alt_is_meta: !cfg!(target_os = "macos"),
            smooth_cursor: true,
            smooth_scrolling: true,
            cursor_color: None,
            cursor_thickness: 2.0,
            line_height: 1.0,
            letter_spacing: 0.0,
            scrollbar: ScrollbarMode::Auto,
            bell_sound: false,
            word_separators: DEFAULT_WORD_SEPARATORS.into(),
            trim_trailing_whitespace: true,
            middle_click_paste: true,
            scroll_on_keypress: true,
            scroll_on_output: false,
            wheel_scroll_lines: 3,
            default_shell: DefaultShell::default(),
            confirm_exit: true,
            ui_zoom: 1.0,
            reduce_motion: false,
            show_sidebar: true,
            sidebar_width: 260.0,
            restore_sessions_on_start: false,
            check_for_updates: true,
            auto_update: true,
            ssh_keepalive_secs: 60,
            ssh_connect_timeout_secs: 15,
            ssh_remote_monitoring: true,
            ssh_auto_sftp: true,
            ssh_use_agent: true,
            ssh_try_default_keys: true,
            host_key_policy: HostKeyPolicy::AcceptNew,
            ssh_protection: SshProtection::default(),
            require_hybrid_tls: false,
            password_policy: PasswordPolicy::Ask,
            // Empty on macOS and Linux: use $DISPLAY (see [Settings::effective_x11_display]).
            x11_display: if cfg!(windows) { "127.0.0.1:0.0".into() } else { String::new() },
            sftp_show_hidden: true,
            vnc_viewer: String::new(),
            recent_sessions: Vec::new(),
            last_open_sessions: Vec::new(),
            mobaxterm_imported: false,
            update_checked_at: 0,
            update_available: String::new(),
            update_skipped: String::new(),
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        data_dir().join("settings.toml")
    }

    pub fn load() -> Settings {
        match std::fs::read_to_string(Self::path()) {
            Ok(text) => match toml::from_str::<Settings>(&text) {
                Ok(mut s) => {
                    s.migrate();
                    s.sanitize();
                    s
                }
                Err(err) => {
                    eprintln!("settings.toml is invalid ({err}); using defaults");
                    let _ = std::fs::copy(Self::path(), Self::path().with_extension("toml.bad"));
                    Settings::default()
                }
            },
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let text = toml::to_string_pretty(self)?;
        write_atomic(&Self::path(), text.as_bytes())?;
        Ok(())
    }

    /// Upgrade settings written by older versions. Values that were simply the
    /// old defaults move to the new defaults; anything the user chose is kept.
    fn migrate(&mut self) {
        if self.version < 2 {
            // v2: modern look (palette matching the window, Cascadia Mono 13, 8px padding).
            if self.palette == Palette::mobaxterm() {
                self.palette = Palette::default();
            }
            if self.font_name == "Consolas" {
                self.font_name = crate::fonts::default_font_name();
            }
            if self.padding == 4.0 {
                self.padding = 8.0;
            }
            // Compact, Phoenix-style density.
            if self.font_size == 14.0 {
                self.font_size = 13.0;
            }
        }
        if self.version < 3 {
            // v3: themes. A terminal palette the user picked stays independent of the theme.
            self.terminal_follows_theme = self.palette == Palette::default();
        }
        if self.version < 4 {
            // v4: ask before accepting the first clipboard write in each session.
            self.remote_clipboard = RemoteClipboard::Ask;
        }
        if self.version < 5 {
            // v5: keep existing sessions usable with classical-only servers.
            self.ssh_protection = SshProtection::PreferHybrid;
        }
        if self.version < 6 {
            // v6: offer hybrid TLS without stranding older servers.
            self.require_hybrid_tls = false;
        }
        self.version = SETTINGS_VERSION;
    }

    /// The output highlighting to apply, or `None` when it is turned off.
    pub fn highlight_rules(&self) -> Option<HighlightRules> {
        self.highlight_output.then_some(self.highlight)
    }

    pub fn sanitize(&mut self) {
        self.font_size = self.font_size.clamp(6.0, 48.0);
        self.ui_zoom = self.ui_zoom.clamp(0.5, 3.0);
        self.scrollback_lines = self.scrollback_lines.clamp(100, 1_000_000);
        self.padding = self.padding.clamp(0.0, 32.0);
        self.line_height = self.line_height.clamp(0.8, 2.0);
        self.letter_spacing = self.letter_spacing.clamp(-2.0, 10.0);
        self.cursor_thickness = self.cursor_thickness.clamp(1.0, 6.0);
        self.wheel_scroll_lines = self.wheel_scroll_lines.clamp(1, 20);
        self.sidebar_width = self.sidebar_width.clamp(150.0, 800.0);
        self.ssh_connect_timeout_secs = self.ssh_connect_timeout_secs.clamp(1, 600);
        if self.term_type.trim().is_empty() {
            self.term_type = "xterm-256color".into();
        }
        // Settings copied from another platform may name a shell this one lacks.
        if !DefaultShell::available().contains(&self.default_shell) {
            self.default_shell = DefaultShell::default();
        }
        self.recent_sessions.truncate(30);
    }

    /// The X display to forward X11 to: the setting, or `` (`:0` without one).
    pub fn effective_x11_display(&self) -> String {
        let set = self.x11_display.trim();
        if !set.is_empty() {
            return set.to_owned();
        }
        std::env::var("DISPLAY").ok().filter(|d| !d.trim().is_empty()).unwrap_or_else(|| ":0".to_owned())
    }

    /// Apply only the fields that changed between `original` and `edited` (a
    /// dialog's snapshot and result) on top of `current`, so changes made
    /// elsewhere while the dialog was open are kept.
    pub fn merge_changes(current: &Settings, original: &Settings, edited: &Settings) -> Settings {
        let table = |s: &Settings| toml::Table::try_from(s).ok();
        let (Some(mut cur), Some(orig), Some(ed)) = (table(current), table(original), table(edited)) else {
            return edited.clone();
        };
        // Fields cleared in the dialog (`Option` set to `None`) are absent from `ed`.
        for key in orig.keys() {
            if !ed.contains_key(key) {
                cur.remove(key);
            }
        }
        for (key, value) in ed {
            if orig.get(&key) != Some(&value) {
                cur.insert(key, value);
            }
        }
        let mut merged: Settings = toml::Value::Table(cur).try_into().unwrap_or_else(|_| edited.clone());
        merged.sanitize();
        merged
    }

    /// Push a session id to the top of the "recent sessions" list.
    pub fn touch_recent(&mut self, key: &str) {
        self.recent_sessions.retain(|k| k != key);
        self.recent_sessions.insert(0, key.to_owned());
        self.recent_sessions.truncate(30);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_through_toml() {
        let s = Settings {
            recent_sessions: vec!["a".into(), "b".into()],
            palette: Palette::presets()[2].clone(),
            ..Settings::default()
        };
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(s, back);
    }

    #[test]
    fn old_default_look_migrates_but_user_choices_stay() {
        let mut old =
            Settings { version: 0, font_name: "Consolas".into(), font_size: 14.0, padding: 4.0, ..Default::default() };
        old.palette = Palette::mobaxterm();
        let text = toml::to_string_pretty(&old).unwrap().replace("version = 0\n", "");
        assert!(!text.contains("version"), "{text}");
        let mut s: Settings = toml::from_str(&text).unwrap();
        assert_eq!(s.version, 0);
        s.migrate();
        assert_eq!(s.version, SETTINGS_VERSION);
        assert_eq!(s.palette, Palette::default());
        assert_eq!(s.font_name, crate::fonts::default_font_name());
        assert_eq!(s.padding, 8.0);
        assert_eq!(s.font_size, 13.0);

        // Customized values and current-version files are left alone.
        let mut custom = old.clone();
        custom.palette = Palette::presets().into_iter().find(|p| p.name == "Monokai").unwrap();
        custom.font_name = "Hack".into();
        custom.padding = 2.0;
        custom.font_size = 16.0;
        let expected = Settings { version: SETTINGS_VERSION, terminal_follows_theme: false, ..custom.clone() };
        custom.migrate();
        assert_eq!(custom, expected);
        let mut current = Settings { padding: 4.0, ..Default::default() };
        current.palette = Palette::mobaxterm();
        let before = current.clone();
        current.migrate();
        assert_eq!(current, before);
    }

    #[test]
    fn merge_applies_a_cleared_option_and_keeps_other_changes() {
        let original = Settings { accent_override: Some([1, 2, 3]), ..Default::default() };
        let edited = Settings { accent_override: None, ..original.clone() };
        let current = Settings { font_size: 20.0, ..original.clone() };
        let merged = Settings::merge_changes(&current, &original, &edited);
        assert_eq!(merged.accent_override, None);
        assert_eq!(merged.font_size, 20.0);
        // Set in the dialog: applied.
        let edited = Settings { accent_override: Some([9, 9, 9]), ..original.clone() };
        assert_eq!(Settings::merge_changes(&current, &original, &edited).accent_override, Some([9, 9, 9]));
    }

    #[test]
    fn merge_keeps_concurrent_changes() {
        let original = Settings::default();
        let mut edited = original.clone();
        edited.cursor_blink = true;
        edited.palette = Palette::presets().into_iter().find(|p| p.name == "Monokai").unwrap();
        let mut current = original.clone();
        current.font_size = 18.0; // changed by Ctrl+wheel while the dialog was open
        current.recent_sessions = vec!["x".into()];
        let merged = Settings::merge_changes(&current, &original, &edited);
        assert!(merged.cursor_blink);
        assert_eq!(merged.palette.name, "Monokai");
        assert_eq!(merged.font_size, 18.0);
        assert_eq!(merged.recent_sessions, vec!["x".to_owned()]);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let s: Settings = toml::from_str("font_size = 20.0\n").unwrap();
        assert_eq!(s.font_size, 20.0);
        assert_eq!(s.scrollback_lines, Settings::default().scrollback_lines);
    }

    #[test]
    fn highlighting_keeps_the_old_switch_and_defaults_new_groups_on() {
        let s: Settings = toml::from_str("highlight_keywords = false\n").unwrap();
        assert!(!s.highlight_output, "settings saved before the rename keep their choice");
        assert_eq!(s.highlight_rules(), None);
        let s: Settings = toml::from_str("[highlight]\naddresses = false\n").unwrap();
        assert_eq!(s.highlight_rules(), Some(HighlightRules { addresses: false, ..HighlightRules::default() }));
    }

    #[test]
    fn xterm_256_palette() {
        let p = Palette::mobaxterm();
        assert_eq!(p.indexed(16), [0, 0, 0]);
        assert_eq!(p.indexed(21), [0, 0, 255]);
        assert_eq!(p.indexed(196), [255, 0, 0]);
        assert_eq!(p.indexed(231), [255, 255, 255]);
        assert_eq!(p.indexed(232), [8, 8, 8]);
        assert_eq!(p.indexed(255), [238, 238, 238]);
        assert_eq!(p.indexed(1), p.ansi[1]);
    }
}
