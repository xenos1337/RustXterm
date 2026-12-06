//! Design tokens and egui styling (see `DESIGN.md`).
//!
//! Colour tokens are *runtime* values: the active [`Colors`] live behind a
//! read-mostly lock and every token is a function (`theme::TEXT()`), so a theme
//! switch takes effect on the next frame. Sizes and radii stay constants.

#![allow(non_snake_case)] // token functions keep their constant-style names

use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Visuals};
use parking_lot::RwLock;

use crate::config::{Palette, Rgb8, DEFAULT_UI_THEME};
use crate::session::SessionType;

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

// ---- radii (px) -------------------------------------------------------------
/// Buttons, inputs, combo boxes and other small controls.
pub const RADIUS_CONTROL: u8 = 6;
/// Cards, panels, menus and inline banners.
pub const RADIUS_CARD: u8 = 8;
/// Modal dialogs and windows.
pub const RADIUS_DIALOG: u8 = 10;
/// Tab pills in the top bar.
pub const RADIUS_TAB: u8 = 6;

// ---- heights (px, compact density) ------------------------------------------
/// Top bar holding the quick-connect field, tabs and toolbar buttons.
pub const TOP_BAR_H: f32 = 36.0;
/// Tab pills inside the top bar.
pub const TAB_H: f32 = 28.0;
/// Tree / list rows.
pub const ROW_H: f32 = 24.0;
/// SSH monitoring / status bar under a terminal.
pub const STATUS_BAR_H: f32 = 24.0;
/// Buttons and inputs.
pub const BUTTON_H: f32 = 26.0;
/// Square icon-only buttons.
pub const ICON_BUTTON_H: f32 = 24.0;

// ---- icon and text sizes (px) -----------------------------------------------
/// Icons in rows, tabs and the status bar.
pub const ICON_SMALL: f32 = 14.0;
/// Icons in toolbars (top bar, rail).
pub const ICON_TOOLBAR: f32 = 16.0;
/// Regular UI text: labels, buttons, rows, inputs.
pub const FONT_BODY: f32 = 12.0;
/// Secondary details, hints and badges.
pub const FONT_SMALL: f32 = 11.0;
/// Uppercase section titles.
pub const FONT_SECTION: f32 = 11.0;

/// Number of session-type tints in [`Colors::tints`] (mapped by [`session_tint`]).
const TINTS: usize = 7;

/// Every colour of a theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    /// Dark theme: picks egui's dark visuals and the dark-theme alpha of scrims and shadows.
    pub dark: bool,
    /// Window and terminal background.
    pub bg_base: Color32,
    /// Sidebar, top bar, status bar.
    pub bg_surface: Color32,
    /// Menus, popovers, dialogs, cards.
    pub bg_elevated: Color32,
    /// Hovered rows and buttons.
    pub bg_hover: Color32,
    /// Selected row, active tab.
    pub bg_active: Color32,
    /// 1px hairline separators.
    pub border: Color32,
    /// Outline of hovered inputs.
    pub border_hover: Color32,
    /// Primary text (at least 7:1 on every background, checked by the tests).
    pub text: Color32,
    /// Secondary text (at least 4.5:1 on every background).
    pub text_dim: Color32,
    /// Hints, placeholders, disabled text.
    pub text_muted: Color32,
    /// Focus ring, active indicators, primary buttons, selection.
    pub accent: Color32,
    /// Text and marks on an `accent` fill.
    pub on_accent: Color32,
    /// Connected, success.
    pub good: Color32,
    /// Warnings, MultiExec banner.
    pub warn: Color32,
    /// Errors, disconnected, destructive actions.
    pub bad: Color32,
    /// Fill of text inputs (darker than cards on dark themes, white-ish on light ones).
    pub input_bg: Color32,
    /// Knob of switches and sliders' ring.
    pub knob: Color32,
    /// SSH, Telnet, RDP, VNC, files (FTP/SFTP/S3/File), serial/WSL, shell.
    pub tints: [Color32; TINTS],
}

/// A theme as listed by [`themes`].
#[derive(Clone, Debug)]
pub struct ThemeInfo {
    pub name: String,
    pub dark: bool,
    pub colors: Colors,
}

#[derive(Clone, Debug)]
struct Theme {
    name: String,
    colors: Colors,
    terminal: Palette,
}

/// Hex tokens of a theme; derived values (on-accent, input fill, knob) are computed.
struct Spec {
    base: u32,
    surface: u32,
    elevated: u32,
    hover: u32,
    active: u32,
    border: u32,
    border_hover: u32,
    text: u32,
    text_dim: u32,
    text_muted: u32,
    accent: u32,
    good: u32,
    warn: u32,
    bad: u32,
    tints: [u32; TINTS],
}

/// The default theme ("RustXterm Dark"), usable in `const` context.
const DEFAULT_COLORS: Colors = Colors {
    dark: true,
    bg_base: hex(0x16161C),
    bg_surface: hex(0x1C1C23),
    bg_elevated: hex(0x24242D),
    bg_hover: hex(0x2A2A34),
    bg_active: hex(0x2D3550),
    border: hex(0x2B2B35),
    border_hover: hex(0x3A3A47),
    text: hex(0xE4E4EA),
    text_dim: hex(0xA0A0AD),
    text_muted: hex(0x6C6C78),
    accent: hex(0x7AA2F7),
    on_accent: hex(0x16161C),
    good: hex(0x9ECE6A),
    warn: hex(0xE0AF68),
    bad: hex(0xF7768E),
    input_bg: hex(0x16161C),
    knob: hex(0xE4E4EA),
    tints: [
        hex(0x9ECE6A),
        hex(0x7DCFFF),
        hex(0x7AA2F7),
        hex(0xBB9AF7),
        hex(0xE0AF68),
        hex(0xFF9E64),
        hex(0xA0A0AD),
    ],
};

static CURRENT: RwLock<Colors> = RwLock::new(DEFAULT_COLORS);
static CURRENT_NAME: RwLock<String> = RwLock::new(String::new());

fn current() -> Colors {
    *CURRENT.read()
}

// ---- colour tokens ----------------------------------------------------------
/// Window and terminal background.
pub fn BG_BASE() -> Color32 {
    CURRENT.read().bg_base
}
/// Sidebar, top bar, status bar.
pub fn BG_SURFACE() -> Color32 {
    CURRENT.read().bg_surface
}
/// Menus, popovers, dialogs, cards.
pub fn BG_ELEVATED() -> Color32 {
    CURRENT.read().bg_elevated
}
/// Hovered rows and buttons.
pub fn BG_HOVER() -> Color32 {
    CURRENT.read().bg_hover
}
/// Selected row, active tab.
pub fn BG_ACTIVE() -> Color32 {
    CURRENT.read().bg_active
}
/// 1px hairline separators.
pub fn BORDER() -> Color32 {
    CURRENT.read().border
}
/// Outline of hovered inputs and controls.
pub fn BORDER_HOVER() -> Color32 {
    CURRENT.read().border_hover
}
/// Primary text.
pub fn TEXT() -> Color32 {
    CURRENT.read().text
}
/// Secondary text and idle icons.
pub fn TEXT_DIM() -> Color32 {
    CURRENT.read().text_dim
}
/// Hints, placeholders, disabled text.
pub fn TEXT_MUTED() -> Color32 {
    CURRENT.read().text_muted
}
/// Focus ring, active indicators, primary buttons, selection.
pub fn ACCENT() -> Color32 {
    CURRENT.read().accent
}
/// Text and marks on an `ACCENT` (or `BAD`) fill.
pub fn ON_ACCENT() -> Color32 {
    CURRENT.read().on_accent
}
/// Connected, success.
pub fn GOOD() -> Color32 {
    CURRENT.read().good
}
/// Warnings, MultiExec banner.
pub fn WARN() -> Color32 {
    CURRENT.read().warn
}
/// Errors, disconnected, destructive actions.
pub fn BAD() -> Color32 {
    CURRENT.read().bad
}
/// Fill of text inputs, combo boxes and numeric fields.
pub fn INPUT_BG() -> Color32 {
    CURRENT.read().input_bg
}
/// Knob of switches; ring of slider knobs.
pub fn KNOB() -> Color32 {
    CURRENT.read().knob
}

/// Background of selected text (accent, translucent).
pub fn selection_fill() -> Color32 {
    let c = current();
    let alpha = if c.dark { 70 } else { 56 };
    Color32::from_rgba_unmultiplied(c.accent.r(), c.accent.g(), c.accent.b(), alpha)
}

/// Whether the current theme is dark.
pub fn is_dark() -> bool {
    CURRENT.read().dark
}

/// Modal backdrop at fade progress `t` (0..=1): lighter on light themes.
pub fn scrim(t: f32) -> Color32 {
    let max = if is_dark() { 160.0 } else { 90.0 };
    Color32::from_black_alpha((max * t.clamp(0.0, 1.0)) as u8)
}

/// Shadow colour for popovers (`strong` for dialogs).
pub fn shadow_color(strong: bool) -> Color32 {
    let alpha = match (is_dark(), strong) {
        (true, true) => 110,
        (true, false) => 90,
        (false, true) => 46,
        (false, false) => 34,
    };
    Color32::from_black_alpha(alpha)
}

/// A filled control's colour when hovered: a little lighter on dark themes,
/// a little darker on light ones.
pub fn hover_tint(c: Color32) -> Color32 {
    if is_dark() {
        c.lerp_to_gamma(Color32::WHITE, 0.12)
    } else {
        c.lerp_to_gamma(Color32::BLACK, 0.10)
    }
}

/// A filled control's colour while pressed.
pub fn press_tint(c: Color32) -> Color32 {
    if is_dark() {
        c.lerp_to_gamma(Color32::BLACK, 0.12)
    } else {
        c.lerp_to_gamma(Color32::BLACK, 0.18)
    }
}

/// Colour that keeps session types distinguishable (icons, card badges); readable
/// on the current theme's backgrounds.
pub fn session_tint(ty: SessionType) -> Color32 {
    let tints = CURRENT.read().tints;
    match ty {
        SessionType::Ssh => tints[0],
        SessionType::Telnet => tints[1],
        SessionType::Rdp => tints[2],
        SessionType::Vnc => tints[3],
        SessionType::Ftp | SessionType::Sftp | SessionType::S3 | SessionType::File => tints[4],
        SessionType::Serial | SessionType::Wsl => tints[5],
        SessionType::Shell => tints[6],
    }
}

/// An egui colour from a config `[r, g, b]` triple (terminal palettes, accent override).
pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

// ---- contrast ---------------------------------------------------------------

fn channel(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance.
pub fn luminance(c: Color32) -> f32 {
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// WCAG contrast ratio (1..=21).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Text colour for an `accent` fill: white on light themes when it reads well,
/// otherwise whichever of white / the darkest background contrasts more.
fn on_accent_for(accent: Color32, dark: bool, darkest: Color32) -> Color32 {
    let white = Color32::WHITE;
    if !dark && contrast(white, accent) >= 3.0 {
        return white;
    }
    if contrast(white, accent) > contrast(darkest, accent) {
        white
    } else {
        darkest
    }
}

fn derive(spec: &Spec, dark: bool) -> Colors {
    let base = hex(spec.base);
    let elevated = hex(spec.elevated);
    let text = hex(spec.text);
    let accent = hex(spec.accent);
    let darkest = if dark { base } else { text };
    Colors {
        dark,
        bg_base: base,
        bg_surface: hex(spec.surface),
        bg_elevated: elevated,
        bg_hover: hex(spec.hover),
        bg_active: hex(spec.active),
        border: hex(spec.border),
        border_hover: hex(spec.border_hover),
        text,
        text_dim: hex(spec.text_dim),
        text_muted: hex(spec.text_muted),
        accent,
        on_accent: on_accent_for(accent, dark, darkest),
        good: hex(spec.good),
        warn: hex(spec.warn),
        bad: hex(spec.bad),
        input_bg: if dark { base } else { elevated.lerp_to_gamma(Color32::WHITE, 0.6) },
        knob: if dark { text } else { Color32::WHITE },
        tints: spec.tints.map(hex),
    }
}

fn palette(name: &str, fg: u32, bg: u32, cursor: u32, selection: u32, ansi: [u32; 16]) -> Palette {
    let c = |v: u32| -> Rgb8 { [(v >> 16) as u8, (v >> 8) as u8, v as u8] };
    Palette {
        name: name.to_owned(),
        foreground: c(fg),
        background: c(bg),
        cursor: c(cursor),
        selection: c(selection),
        ansi: ansi.map(c),
    }
}

fn builtin(name: &str, dark: bool, spec: Spec, terminal: Palette) -> Theme {
    Theme {
        name: name.to_owned(),
        colors: derive(&spec, dark),
        terminal,
    }
}

/// The built-in themes, in picker order.
fn builtins() -> Vec<Theme> {
    vec![
        Theme {
            name: DEFAULT_UI_THEME.to_owned(),
            colors: DEFAULT_COLORS,
            terminal: Palette::rustxterm_dark(),
        },
        builtin(
            "RustXterm Light",
            false,
            Spec {
                base: 0xFBFBFD,
                surface: 0xF1F1F5,
                elevated: 0xFFFFFF,
                hover: 0xE6E6EE,
                active: 0xDCE5FB,
                border: 0xDCDCE4,
                border_hover: 0xC2C2CE,
                text: 0x1E1E26,
                text_dim: 0x55556A,
                text_muted: 0x8C8C99,
                accent: 0x2F6FEB,
                good: 0x2A8A3E,
                warn: 0xA66300,
                bad: 0xD13A52,
                tints: [0x2F8A2F, 0x0B7FA8, 0x2F6FEB, 0x7C4DD8, 0xA66300, 0xC4501A, 0x55556A],
            },
            palette(
                "RustXterm Light",
                0x1E1E26,
                0xFBFBFD,
                0x2F6FEB,
                0xD6E2FB,
                [
                    0x1E1E26, 0xC4314B, 0x2A8A3E, 0x9A6700, 0x2F6FEB, 0x8E44AD, 0x0E7C86, 0xA8A8B3, //
                    0x55556A, 0xD13A52, 0x34A04A, 0xB58100, 0x4C84F0, 0xA35DC7, 0x1394A0, 0xC8C8D0,
                ],
            ),
        ),
        builtin(
            "Midnight",
            true,
            Spec {
                base: 0x000000,
                surface: 0x0A0A0D,
                elevated: 0x141418,
                hover: 0x1C1C22,
                active: 0x1E2A44,
                border: 0x1E1E25,
                border_hover: 0x2E2E38,
                text: 0xE6E6EB,
                text_dim: 0xA3A3AE,
                text_muted: 0x6A6A75,
                accent: 0x8AB4F8,
                good: 0x9ECE6A,
                warn: 0xE0AF68,
                bad: 0xF7768E,
                tints: [0x9ECE6A, 0x7DCFFF, 0x8AB4F8, 0xBB9AF7, 0xE0AF68, 0xFF9E64, 0xA3A3AE],
            },
            {
                let mut p = Palette::rustxterm_dark();
                p.name = "Midnight".into();
                p.background = [0, 0, 0];
                p.ansi[0] = [20, 20, 24];
                p
            },
        ),
        builtin(
            "Nord",
            true,
            Spec {
                base: 0x2E3440,
                surface: 0x292E39,
                elevated: 0x3B4252,
                hover: 0x434C5E,
                active: 0x3E4E68,
                border: 0x434C5E,
                border_hover: 0x5A657C,
                text: 0xECEFF4,
                text_dim: 0xC2CAD8,
                text_muted: 0x8590A6,
                accent: 0x88C0D0,
                good: 0xA3BE8C,
                warn: 0xEBCB8B,
                bad: 0xBF616A,
                tints: [0xA3BE8C, 0x88C0D0, 0x81A1C1, 0xB48EAD, 0xEBCB8B, 0xD08770, 0xD8DEE9],
            },
            palette(
                "Nord",
                0xD8DEE9,
                0x2E3440,
                0xD8DEE9,
                0x434C5E,
                [
                    0x3B4252, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x88C0D0, 0xE5E9F0, //
                    0x4C566A, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x8FBCBB, 0xECEFF4,
                ],
            ),
        ),
        builtin(
            "Catppuccin Mocha",
            true,
            Spec {
                base: 0x1E1E2E,
                surface: 0x181825,
                elevated: 0x313244,
                hover: 0x3A3C51,
                active: 0x45475A,
                border: 0x45475A,
                border_hover: 0x6C7086,
                text: 0xCDD6F4,
                text_dim: 0xA6ADC8,
                text_muted: 0x7F849C,
                accent: 0xCBA6F7,
                good: 0xA6E3A1,
                warn: 0xF9E2AF,
                bad: 0xF38BA8,
                tints: [0xA6E3A1, 0x89DCEB, 0x89B4FA, 0xCBA6F7, 0xF9E2AF, 0xFAB387, 0xBAC2DE],
            },
            palette(
                "Catppuccin Mocha",
                0xCDD6F4,
                0x1E1E2E,
                0xF5E0DC,
                0x585B70,
                [
                    0x45475A, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xF5C2E7, 0x94E2D5, 0xBAC2DE, //
                    0x585B70, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xF5C2E7, 0x94E2D5, 0xA6ADC8,
                ],
            ),
        ),
        builtin(
            "Catppuccin Latte",
            false,
            Spec {
                base: 0xEFF1F5,
                surface: 0xE6E9EF,
                elevated: 0xF8F9FB,
                hover: 0xDCE0E8,
                active: 0xD8D2F5,
                border: 0xCCD0DA,
                border_hover: 0xACB0BE,
                // Latte's text (#4C4F69) darkened a touch for 7:1 on its mantle.
                text: 0x3C3F58,
                text_dim: 0x5C5F77,
                text_muted: 0x8C8FA1,
                accent: 0x8839EF,
                good: 0x40A02B,
                warn: 0xB86A0C,
                bad: 0xD20F39,
                tints: [0x40A02B, 0x179299, 0x1E66F5, 0x8839EF, 0xB86A0C, 0xE64553, 0x6C6F85],
            },
            palette(
                "Catppuccin Latte",
                0x4C4F69,
                0xEFF1F5,
                0xDC8A78,
                0xCCD0DA,
                [
                    0x5C5F77, 0xD20F39, 0x40A02B, 0xDF8E1D, 0x1E66F5, 0xEA76CB, 0x179299, 0xACB0BE, //
                    0x6C6F85, 0xD20F39, 0x40A02B, 0xDF8E1D, 0x1E66F5, 0xEA76CB, 0x179299, 0xBCC0CC,
                ],
            ),
        ),
        builtin(
            "Tokyo Night",
            true,
            Spec {
                base: 0x1A1B26,
                surface: 0x16161E,
                elevated: 0x24283B,
                hover: 0x292E42,
                active: 0x283457,
                border: 0x292E42,
                border_hover: 0x3B4261,
                text: 0xC0CAF5,
                text_dim: 0x9AA5CE,
                text_muted: 0x737AA2,
                accent: 0x7AA2F7,
                good: 0x9ECE6A,
                warn: 0xE0AF68,
                bad: 0xF7768E,
                tints: [0x9ECE6A, 0x7DCFFF, 0x7AA2F7, 0xBB9AF7, 0xE0AF68, 0xFF9E64, 0xA9B1D6],
            },
            palette(
                "Tokyo Night",
                0xC0CAF5,
                0x1A1B26,
                0xC0CAF5,
                0x283457,
                [
                    0x15161E, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xA9B1D6, //
                    0x414868, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xC0CAF5,
                ],
            ),
        ),
        builtin(
            "Dracula",
            true,
            Spec {
                base: 0x282A36,
                surface: 0x21222C,
                elevated: 0x343746,
                hover: 0x3C3F51,
                active: 0x44475A,
                border: 0x3A3D4E,
                border_hover: 0x50536A,
                text: 0xF8F8F2,
                text_dim: 0xBFC2D4,
                text_muted: 0x8A8EA6,
                accent: 0xBD93F9,
                good: 0x50FA7B,
                warn: 0xFFB86C,
                bad: 0xFF5555,
                tints: [0x50FA7B, 0x8BE9FD, 0xBD93F9, 0xFF79C6, 0xF1FA8C, 0xFFB86C, 0xBFC2D4],
            },
            palette(
                "Dracula",
                0xF8F8F2,
                0x282A36,
                0xF8F8F2,
                0x44475A,
                [
                    0x21222C, 0xFF5555, 0x50FA7B, 0xF1FA8C, 0xBD93F9, 0xFF79C6, 0x8BE9FD, 0xF8F8F2, //
                    0x6272A4, 0xFF6E6E, 0x69FF94, 0xFFFFA5, 0xD6ACFF, 0xFF92DF, 0xA4FFFF, 0xFFFFFF,
                ],
            ),
        ),
        builtin(
            "Gruvbox Dark",
            true,
            Spec {
                base: 0x282828,
                surface: 0x1D2021,
                elevated: 0x32302F,
                hover: 0x3C3836,
                active: 0x504945,
                border: 0x3C3836,
                border_hover: 0x665C54,
                text: 0xEBDBB2,
                text_dim: 0xBDAE93,
                text_muted: 0x928374,
                accent: 0xFABD2F,
                good: 0xB8BB26,
                warn: 0xFE8019,
                bad: 0xFB4934,
                tints: [0xB8BB26, 0x8EC07C, 0x83A598, 0xD3869B, 0xFABD2F, 0xFE8019, 0xBDAE93],
            },
            palette(
                "Gruvbox Dark",
                0xEBDBB2,
                0x282828,
                0xEBDBB2,
                0x504945,
                [
                    0x282828, 0xCC241D, 0x98971A, 0xD79921, 0x458588, 0xB16286, 0x689D6A, 0xA89984, //
                    0x928374, 0xFB4934, 0xB8BB26, 0xFABD2F, 0x83A598, 0xD3869B, 0x8EC07C, 0xEBDBB2,
                ],
            ),
        ),
        builtin(
            "Solarized Dark",
            true,
            Spec {
                base: 0x002B36,
                surface: 0x00232D,
                elevated: 0x073642,
                hover: 0x0B4150,
                active: 0x12475E,
                border: 0x0A3E4B,
                border_hover: 0x1C5564,
                // base2 for text: Solarized's base0/base1 stay below 7:1.
                text: 0xEEE8D5,
                text_dim: 0x93A1A1,
                text_muted: 0x657B83,
                accent: 0x268BD2,
                good: 0x859900,
                warn: 0xB58900,
                bad: 0xDC322F,
                tints: [0x859900, 0x2AA198, 0x268BD2, 0x6C71C4, 0xB58900, 0xCB4B16, 0x93A1A1],
            },
            palette(
                "Solarized Dark",
                0x839496,
                0x002B36,
                0x93A1A1,
                0x073642,
                [
                    0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5, //
                    0x002B36, 0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0xFDF6E3,
                ],
            ),
        ),
        builtin(
            "Solarized Light",
            false,
            Spec {
                base: 0xFDF6E3,
                surface: 0xEEE8D5,
                elevated: 0xFFFBF0,
                hover: 0xE4DDC8,
                active: 0xD5E4EE,
                border: 0xDDD6C1,
                border_hover: 0xC5BDA6,
                // base02 / a darkened base01: Solarized's own text greys stay below 7:1.
                text: 0x073642,
                text_dim: 0x4A5D64,
                text_muted: 0x839496,
                accent: 0x268BD2,
                good: 0x6C7D00,
                warn: 0x9A7400,
                bad: 0xDC322F,
                tints: [0x6C7D00, 0x1D8A82, 0x268BD2, 0x6C71C4, 0x9A7400, 0xCB4B16, 0x586E75],
            },
            palette(
                "Solarized Light",
                0x657B83,
                0xFDF6E3,
                0x586E75,
                0xEEE8D5,
                [
                    0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5, //
                    0x002B36, 0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0xFDF6E3,
                ],
            ),
        ),
        builtin(
            "One Dark",
            true,
            Spec {
                base: 0x282C34,
                surface: 0x21252B,
                elevated: 0x2C313A,
                hover: 0x333842,
                active: 0x3A4458,
                border: 0x181A1F,
                border_hover: 0x3E4451,
                // One Dark's #ABB2BF is used for secondary text; the brighter
                // foreground keeps primary text at 7:1.
                text: 0xD7DAE0,
                text_dim: 0xABB2BF,
                text_muted: 0x7F848E,
                accent: 0x61AFEF,
                good: 0x98C379,
                warn: 0xE5C07B,
                bad: 0xE06C75,
                tints: [0x98C379, 0x56B6C2, 0x61AFEF, 0xC678DD, 0xE5C07B, 0xD19A66, 0xABB2BF],
            },
            palette(
                "One Dark",
                0xABB2BF,
                0x282C34,
                0x528BFF,
                0x3E4451,
                [
                    0x282C34, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xABB2BF, //
                    0x5C6370, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xFFFFFF,
                ],
            ),
        ),
    ]
}

fn find(name: &str) -> Option<Theme> {
    let all = builtins();
    let exact = all.iter().position(|t| t.name == name);
    let index = exact.or_else(|| all.iter().position(|t| t.name.eq_ignore_ascii_case(name)))?;
    all.into_iter().nth(index)
}

/// Every built-in theme, in display order.
pub fn themes() -> Vec<ThemeInfo> {
    builtins().into_iter().map(|t| ThemeInfo { dark: t.colors.dark, name: t.name, colors: t.colors }).collect()
}

/// The colours of theme `name` (default theme when unknown) with an optional accent.
fn resolve(name: &str, accent_override: Option<[u8; 3]>) -> (String, Colors) {
    let theme = find(name).unwrap_or_else(|| builtins().swap_remove(0));
    let mut colors = theme.colors;
    if let Some(a) = accent_override {
        colors.accent = rgb(a);
        let darkest = if colors.dark { colors.bg_base } else { colors.text };
        colors.on_accent = on_accent_for(colors.accent, colors.dark, darkest);
    }
    (theme.name, colors)
}

/// Make `name` the current theme (unknown names select the default theme).
/// Call [`apply`] afterwards to restyle egui.
pub fn set_theme(name: &str, accent_override: Option<[u8; 3]>) {
    let (name, colors) = resolve(name, accent_override);
    *CURRENT.write() = colors;
    *CURRENT_NAME.write() = name;
}

/// Name of the current theme.
pub fn current_name() -> String {
    let name = CURRENT_NAME.read().clone();
    if name.is_empty() { DEFAULT_UI_THEME.to_owned() } else { name }
}

/// The terminal colours that go with theme `name`.
pub fn terminal_palette(name: &str) -> Option<Palette> {
    find(name).map(|t| t.terminal)
}

/// The terminal colours of every built-in theme, in picker order, so a terminal
/// can wear one theme's colours while the UI uses another.
pub fn terminal_palettes() -> Vec<Palette> {
    builtins().into_iter().map(|t| t.terminal).collect()
}

/// Restyle egui for the current theme (call after [`set_theme`]).
pub fn apply(ctx: &egui::Context) {
    let c = current();
    ctx.set_theme(if c.dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
    ctx.all_styles_mut(|style| {
        let mut v = if c.dark { Visuals::dark() } else { Visuals::light() };
        v.dark_mode = c.dark;
        v.panel_fill = c.bg_surface;
        v.window_fill = c.bg_elevated;
        v.extreme_bg_color = c.input_bg;
        v.text_edit_bg_color = Some(c.input_bg);
        v.faint_bg_color = c.bg_surface;
        v.window_stroke = Stroke::new(1.0, c.border);
        v.window_corner_radius = CornerRadius::same(RADIUS_DIALOG);
        v.menu_corner_radius = CornerRadius::same(RADIUS_CARD);
        v.window_shadow = Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: shadow_color(true),
        };
        v.popup_shadow = Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: shadow_color(false),
        };
        v.selection.bg_fill = selection_fill();
        v.selection.stroke = Stroke::new(1.0, c.accent);
        v.hyperlink_color = c.accent;
        v.warn_fg_color = c.warn;
        v.error_fg_color = c.bad;
        v.override_text_color = None;
        v.weak_text_color = Some(c.text_muted);
        v.indent_has_left_vline = false;
        v.collapsing_header_frame = false;
        v.text_cursor.stroke = Stroke::new(1.5, c.accent);
        v.disabled_alpha = 0.4;

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = c.bg_surface;
        w.noninteractive.weak_bg_fill = c.bg_surface;
        w.noninteractive.bg_stroke = Stroke::new(1.0, c.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, c.text);
        w.inactive.bg_fill = c.input_bg;
        w.inactive.weak_bg_fill = c.bg_elevated;
        w.inactive.bg_stroke = Stroke::new(1.0, c.border);
        w.inactive.fg_stroke = Stroke::new(1.0, c.text);
        w.hovered.bg_fill = c.bg_hover;
        w.hovered.weak_bg_fill = c.bg_hover;
        w.hovered.bg_stroke = Stroke::new(1.0, c.border_hover);
        w.hovered.fg_stroke = Stroke::new(1.0, c.text);
        w.active.bg_fill = c.bg_active;
        w.active.weak_bg_fill = c.bg_active;
        w.active.bg_stroke = Stroke::new(1.0, c.accent);
        w.active.fg_stroke = Stroke::new(1.0, c.text);
        w.open.bg_fill = c.bg_hover;
        w.open.weak_bg_fill = c.bg_hover;
        w.open.bg_stroke = Stroke::new(1.0, c.border);
        w.open.fg_stroke = Stroke::new(1.0, c.text);
        for wv in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            wv.corner_radius = CornerRadius::same(RADIUS_CONTROL);
            wv.expansion = 0.0;
        }

        style.visuals = v;
        style.text_styles = [
            (TextStyle::Small, FontId::new(FONT_SMALL, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(FONT_BODY, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(FONT_BODY, FontFamily::Proportional)),
            (TextStyle::Heading, FontId::new(16.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(FONT_BODY, FontFamily::Monospace)),
        ]
        .into();
        let s = &mut style.spacing;
        s.item_spacing = egui::vec2(6.0, 4.0);
        s.button_padding = egui::vec2(8.0, 3.0);
        s.interact_size.y = BUTTON_H;
        s.menu_margin = Margin::same(4);
        s.window_margin = Margin::same(14);
        s.indent = 16.0;
        s.menu_spacing = 3.0;
        s.icon_width = 14.0;
        s.icon_width_inner = 8.0;
        s.icon_spacing = 6.0;
        s.scroll = egui::style::ScrollStyle::floating();
        style.url_in_tooltip = false;
        // egui's own fades (popups, menus, tooltips, collapsing headers).
        style.animation_time = crate::motion::NORMAL;
    });
    // We implement our own font zoom for terminals; Ctrl +/- must reach the shell.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_themes_have_readable_text() {
        for theme in builtins() {
            let c = theme.colors;
            for (bg_name, bg) in [("base", c.bg_base), ("surface", c.bg_surface), ("elevated", c.bg_elevated)] {
                let text = contrast(c.text, bg);
                assert!(text >= 7.0, "{}: TEXT on {bg_name} is {text:.2}:1", theme.name);
                let dim = contrast(c.text_dim, bg);
                assert!(dim >= 4.5, "{}: TEXT_DIM on {bg_name} is {dim:.2}:1", theme.name);
            }
            let on = contrast(c.on_accent, c.accent);
            assert!(on >= 3.0, "{}: ON_ACCENT on ACCENT is {on:.2}:1", theme.name);
            for (i, tint) in c.tints.iter().enumerate() {
                let r = contrast(*tint, c.bg_surface);
                assert!(r >= 2.5, "{}: tint {i} on surface is {r:.2}:1", theme.name);
            }
            assert_eq!(theme.terminal.background, [c.bg_base.r(), c.bg_base.g(), c.bg_base.b()], "{}: terminal must blend in", theme.name);
            // Hairlines must show on cards and panels.
            for (bg_name, bg) in [("surface", c.bg_surface), ("elevated", c.bg_elevated)] {
                let r = contrast(c.border, bg);
                assert!(r >= 1.08, "{}: BORDER on {bg_name} is {r:.2}:1", theme.name);
            }
        }
    }

    #[test]
    fn built_ins_are_complete_and_unique() {
        let all = builtins();
        assert_eq!(all.len(), 12);
        assert_eq!(all[0].name, DEFAULT_UI_THEME);
        assert_eq!(all[0].colors, DEFAULT_COLORS);
        let light: Vec<&str> = all.iter().filter(|t| !t.colors.dark).map(|t| t.name.as_str()).collect();
        assert_eq!(light, ["RustXterm Light", "Catppuccin Latte", "Solarized Light"]);
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| b.name != a.name));
            assert_eq!(a.terminal.name, a.name);
        }
    }

    #[test]
    fn resolve_falls_back_and_applies_the_accent() {
        let (name, colors) = resolve("No such theme", None);
        assert_eq!(name, DEFAULT_UI_THEME);
        assert_eq!(colors, DEFAULT_COLORS);
        let (name, nord) = resolve("nord", None);
        assert_eq!(name, "Nord");
        assert!(nord.dark);
        let (_, custom) = resolve("Nord", Some([255, 0, 0]));
        assert_eq!(custom.accent, Color32::from_rgb(255, 0, 0));
        assert!(contrast(custom.on_accent, custom.accent) >= 3.0);
        assert_eq!(terminal_palette("Dracula").map(|p| p.background), Some([0x28, 0x2A, 0x36]));
    }
}
