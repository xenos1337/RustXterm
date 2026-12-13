//! Application icon set with switchable built-in icon packs. `paint_tinted` /
//! `show_tinted` draw in a given color, `show(ui, icon, size)` allocates space
//! and draws in the default dim text color. All of them use the active pack
//! ([`set_pack`]); [`paint_with_pack`] renders from a given pack (previews).
//!
//! Every [`Icon`] is an SVG (24×24 grid) named `<Icon::file_stem>.svg`, embedded
//! from `assets/icons/<pack>/` ("outline-thin"/"outline-bold" are "outline" with
//! another stroke width). Icons are rasterized lazily with resvg at the exact
//! physical pixel size they are painted at and cached as egui textures per
//! (pack, icon, size). Monochrome packs draw in `currentColor`, rendered white
//! and colored by the paint tint. Full-color packs keep their own hues; see
//! [`colorful_tint`].

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

use egui::{Color32, ColorImage, Context, Id, Painter, Rect, Response, Sense, TextureHandle, TextureOptions, Ui, Vec2, pos2};
use parking_lot::Mutex;
use resvg::{tiny_skia, usvg};
use crate::session::SessionType;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    // Toolbar
    Session,
    Sessions,
    View,
    Split,
    MultiExec,
    Tunneling,
    Settings,
    Help,
    Exit,
    // Vertical sidebar tabs
    SidebarSessions,
    SidebarSftp,
    // Session types
    Ssh,
    Telnet,
    Rdp,
    Vnc,
    Ftp,
    Sftp,
    Serial,
    File,
    Shell,
    S3,
    Wsl,
    // Session tree
    UserSessions,
    Folder,
    FolderOpen,
    // File browser
    FileGeneric,
    FileImage,
    ParentDir,
    Home,
    Refresh,
    Upload,
    Download,
    NewFolder,
    NewFile,
    Delete,
    Rename,
    ShowHidden,
    RemoteMonitoring,
    // Misc
    StartTerminal,
    RecoverSessions,
    Plus,
    Close,
    Gear,
}

/// Maps every variant (in declaration order, so `icon as usize` indexes the
/// tables) to its file name and embeds the built-in packs. The `match` is
/// exhaustive, so a new variant without assets fails to compile.
macro_rules! icon_assets {
    ($($variant:ident => $file:literal,)*) => {
        impl Icon {
            /// Every icon, in declaration order.
            pub const ALL: &'static [Icon] = &[$(Icon::$variant,)*];

            /// File name (without `.svg`) of this icon inside a pack folder.
            #[cfg(test)]
            pub fn file_stem(self) -> &'static str {
                match self {
                    $(Icon::$variant => $file,)*
                }
            }
        }

        static OUTLINE_SVG: [&str; Icon::ALL.len()] = [$(include_str!(concat!("../assets/icons/outline/", $file, ".svg")),)*];
        static FILLED_SVG: [&str; Icon::ALL.len()] = [$(include_str!(concat!("../assets/icons/filled/", $file, ".svg")),)*];
        static DUOTONE_SVG: [&str; Icon::ALL.len()] = [$(include_str!(concat!("../assets/icons/duotone/", $file, ".svg")),)*];
        static COLORFUL_SVG: [&str; Icon::ALL.len()] = [$(include_str!(concat!("../assets/icons/colorful/", $file, ".svg")),)*];
    };
}

icon_assets! {
    Session => "session",
    Sessions => "sessions",
    View => "view",
    Split => "split",
    MultiExec => "multi_exec",
    Tunneling => "tunneling",
    Settings => "settings",
    Help => "help",
    Exit => "exit",
    SidebarSessions => "sidebar_sessions",
    SidebarSftp => "sidebar_sftp",
    Ssh => "ssh",
    Telnet => "telnet",
    Rdp => "rdp",
    Vnc => "vnc",
    Ftp => "ftp",
    Sftp => "sftp",
    Serial => "serial",
    File => "file",
    Shell => "shell",
    S3 => "s3",
    Wsl => "wsl",
    UserSessions => "user_sessions",
    Folder => "folder",
    FolderOpen => "folder_open",
    FileGeneric => "file_generic",
    FileImage => "file_image",
    ParentDir => "parent_dir",
    Home => "home",
    Refresh => "refresh",
    Upload => "upload",
    Download => "download",
    NewFolder => "new_folder",
    NewFile => "new_file",
    Delete => "delete",
    Rename => "rename",
    ShowHidden => "show_hidden",
    RemoteMonitoring => "remote_monitoring",
    StartTerminal => "start_terminal",
    RecoverSessions => "recover_sessions",
    Plus => "plus",
    Close => "close",
    Gear => "gear",
}

pub fn for_session(ty: SessionType) -> Icon {
    match ty {
        SessionType::Ssh => Icon::Ssh,
        SessionType::Telnet => Icon::Telnet,
        SessionType::Rdp => Icon::Rdp,
        SessionType::Vnc => Icon::Vnc,
        SessionType::Ftp => Icon::Ftp,
        SessionType::Sftp => Icon::Sftp,
        SessionType::Serial => Icon::Serial,
        SessionType::File => Icon::File,
        SessionType::Shell => Icon::Shell,
        SessionType::S3 => Icon::S3,
        SessionType::Wsl => Icon::Wsl,
    }
}

/// Color that keeps session types distinguishable (per theme).
pub fn session_tint(ty: SessionType) -> Color32 {
    crate::theme::session_tint(ty)
}

/// Install whatever the icon renderer needs. Call once at startup.
///
/// Nothing to do: icons are rasterized lazily on first paint.
pub fn install(_ctx: &egui::Context) {}

// ---- packs -------------------------------------------------------------------

/// An icon pack the user can choose in Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconPackInfo {
    pub id: String,
    pub name: String,
    /// Full-color icons (the tint only dims them, see [`colorful_tint`]).
    pub colorful: bool,
}

const FALLBACK_PACK: &str = "outline";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Builtin {
    Outline,
    OutlineThin,
    OutlineBold,
    Filled,
    Duotone,
    Colorful,
}

impl Builtin {
    const ALL: [Builtin; 6] = [
        Builtin::Outline,
        Builtin::OutlineThin,
        Builtin::OutlineBold,
        Builtin::Filled,
        Builtin::Duotone,
        Builtin::Colorful,
    ];

    fn id(self) -> &'static str {
        match self {
            Builtin::Outline => FALLBACK_PACK,
            Builtin::OutlineThin => "outline-thin",
            Builtin::OutlineBold => "outline-bold",
            Builtin::Filled => "filled",
            Builtin::Duotone => "duotone",
            Builtin::Colorful => "colorful",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Builtin::Outline => "Outline",
            Builtin::OutlineThin => "Outline (thin)",
            Builtin::OutlineBold => "Outline (bold)",
            Builtin::Filled => "Filled",
            Builtin::Duotone => "Duotone",
            Builtin::Colorful => "Colorful",
        }
    }

    fn from_id(id: &str) -> Option<Builtin> {
        Builtin::ALL.into_iter().find(|b| b.id() == id)
    }

    /// Main stroke width (24-unit grid), used by the pixel hinting.
    fn stroke_units(self) -> f32 {
        match self {
            Builtin::OutlineThin => 1.25,
            Builtin::OutlineBold => 2.25,
            _ => 1.75,
        }
    }

    fn svg(self, icon: Icon) -> Cow<'static, str> {
        let i = icon as usize;
        let restroke = |width: &str| Cow::Owned(OUTLINE_SVG[i].replace("stroke-width=\"1.75\"", &format!("stroke-width=\"{width}\"")));
        match self {
            Builtin::Outline => Cow::Borrowed(OUTLINE_SVG[i]),
            Builtin::OutlineThin => restroke("1.25"),
            Builtin::OutlineBold => restroke("2.25"),
            Builtin::Filled => Cow::Borrowed(FILLED_SVG[i]),
            Builtin::Duotone => Cow::Borrowed(DUOTONE_SVG[i]),
            Builtin::Colorful => Cow::Borrowed(COLORFUL_SVG[i]),
        }
    }
}

/// Index into [`Builtin::ALL`] of the active pack.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

fn active() -> Builtin {
    Builtin::ALL[ACTIVE.load(Ordering::Relaxed)]
}

/// The built-in pack `id`; unknown ids give "outline".
fn resolve(id: &str) -> Builtin {
    Builtin::from_id(id).unwrap_or(Builtin::Outline)
}

/// All packs, in display order.
pub fn packs() -> Vec<IconPackInfo> {
    Builtin::ALL
        .iter()
        .map(|b| IconPackInfo { id: b.id().to_string(), name: b.name().to_string(), colorful: *b == Builtin::Colorful })
        .collect()
}

/// Switches the active pack (unknown id → "outline"). Cheap, so it may be
/// called every frame; textures are cached per pack and rendered lazily.
pub fn set_pack(id: &str) {
    let index = Builtin::ALL.iter().position(|b| *b == resolve(id)).unwrap_or(0);
    ACTIVE.store(index, Ordering::Relaxed);
}
// ---- hinting -----------------------------------------------------------------
//
// Built-in icons are drawn on a 24-unit grid with two kinds of "designed"
// coordinates: stroke centers on 0.75 + 1.5k and fill edges on 1.5k (exactly
// whole pixels at 16 px). At other sizes those coordinates are snapped to the
// pixel grid of the requested size before rendering, so 14/18/20 px icons stay
// as crisp as 16 px ones. Other coordinates (curve details) are left alone.

struct Hinter {
    scale: f32,
    /// Snap stroke-center coordinates to pixel centers (odd-ish stroke widths)
    /// rather than to pixel boundaries.
    centers: bool,
}

impl Hinter {
    fn new(side_px: u32, stroke_units: f32) -> Hinter {
        let scale = side_px as f32 / 24.0;
        let width = (stroke_units * scale) % 2.0;
        Hinter { scale, centers: (0.5..=1.5).contains(&width) }
    }

    fn on_grid(value: f32, offset: f32) -> bool {
        let k = (value - offset) / 1.5;
        (k - k.round()).abs() < 1e-3
    }

    /// Rounds with a bias away from the icon center: an outer frame and the
    /// detail next to it then keep a visible gap more often than with plain
    /// rounding, without growing the icon much.
    fn snap(&self, value: f32) -> f32 {
        let px = value * self.scale;
        let away = |v: f32| if value < 12.0 { (v + 0.3).floor() } else { (v - 0.3).ceil() };
        let side = 24.0 * self.scale;
        let snapped = if Hinter::on_grid(value, 0.75) && self.centers {
            (away(px - 0.5) + 0.5).clamp(0.5, side - 0.5)
        } else if Hinter::on_grid(value, 0.75) || Hinter::on_grid(value, 0.0) {
            away(px).clamp(0.0, side)
        } else {
            return value;
        };
        snapped / self.scale
    }

    /// Snaps a length that starts at `origin` (rect width, circle radius).
    fn snap_extent(&self, origin: f32, length: f32) -> f32 {
        self.snap(origin + length) - self.snap(origin)
    }

    fn path(&self, d: &str) -> Option<String> {
        let mut out = String::with_capacity(d.len() + 16);
        let mut tokens = PathTokens { s: d.as_bytes(), i: 0 };
        let (mut cur, mut start) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32));
        let mut cmd = b'M';
        loop {
            match tokens.command() {
                Some(c) => cmd = c,
                None if tokens.done() => break,
                None if matches!(cmd, b'Z' | b'z') => return None,
                // Implicit repeat: extra pairs after a moveto are linetos.
                None => {
                    cmd = match cmd {
                        b'M' => b'L',
                        b'm' => b'l',
                        other => other,
                    }
                }
            }
            let rel = cmd.is_ascii_lowercase();
            let base = if rel { cur } else { (0.0, 0.0) };
            let point = |tokens: &mut PathTokens| -> Option<(f32, f32)> { Some((base.0 + tokens.number()?, base.1 + tokens.number()?)) };
            let push = |out: &mut String, letter: char, values: &[f32]| {
                out.push(letter);
                for (n, v) in values.iter().enumerate() {
                    if n > 0 {
                        out.push(' ');
                    }
                    out.push_str(&format!("{}", (v * 1000.0).round() / 1000.0));
                }
            };
            match cmd.to_ascii_uppercase() {
                b'M' | b'L' | b'T' => {
                    let p = point(&mut tokens)?;
                    push(&mut out, cmd.to_ascii_uppercase() as char, &[self.snap(p.0), self.snap(p.1)]);
                    cur = p;
                    if cmd.eq_ignore_ascii_case(&b'M') {
                        start = p;
                    }
                }
                b'H' => {
                    let x = base.0 + tokens.number()?;
                    push(&mut out, 'H', &[self.snap(x)]);
                    cur.0 = x;
                }
                b'V' => {
                    let y = base.1 + tokens.number()?;
                    push(&mut out, 'V', &[self.snap(y)]);
                    cur.1 = y;
                }
                b'C' => {
                    let (a, b, p) = (point(&mut tokens)?, point(&mut tokens)?, point(&mut tokens)?);
                    let v = [a.0, a.1, b.0, b.1, p.0, p.1].map(|v| self.snap(v));
                    push(&mut out, 'C', &v);
                    cur = p;
                }
                b'S' | b'Q' => {
                    let (a, p) = (point(&mut tokens)?, point(&mut tokens)?);
                    push(&mut out, cmd.to_ascii_uppercase() as char, &[a.0, a.1, p.0, p.1].map(|v| self.snap(v)));
                    cur = p;
                }
                b'A' => {
                    let (rx, ry, rot) = (tokens.number()?, tokens.number()?, tokens.number()?);
                    let (large, sweep) = (tokens.flag()?, tokens.flag()?);
                    let p = point(&mut tokens)?;
                    push(&mut out, 'A', &[rx, ry, rot, large, sweep, self.snap(p.0), self.snap(p.1)]);
                    cur = p;
                }
                b'Z' => {
                    out.push('Z');
                    cur = start;
                }
                _ => return None,
            }
            out.push(' ');
        }
        Some(out)
    }

    fn points(&self, list: &str) -> Option<String> {
        let mut tokens = PathTokens { s: list.as_bytes(), i: 0 };
        let mut out = Vec::new();
        while !tokens.done() {
            out.push(format!("{}", (self.snap(tokens.number()?) * 1000.0).round() / 1000.0));
        }
        Some(out.join(" "))
    }
}

struct PathTokens<'a> {
    s: &'a [u8],
    i: usize,
}

impl PathTokens<'_> {
    fn skip_separators(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b',' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    fn done(&mut self) -> bool {
        self.skip_separators();
        self.i >= self.s.len()
    }

    fn command(&mut self) -> Option<u8> {
        self.skip_separators();
        let c = *self.s.get(self.i)?;
        (c.is_ascii_alphabetic() && c != b'e' && c != b'E').then(|| {
            self.i += 1;
            c
        })
    }

    fn flag(&mut self) -> Option<f32> {
        self.skip_separators();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        match c {
            b'0' => Some(0.0),
            b'1' => Some(1.0),
            _ => None,
        }
    }

    fn number(&mut self) -> Option<f32> {
        self.skip_separators();
        let start = self.i;
        let mut seen_dot = false;
        let mut seen_exp = false;
        if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
            self.i += 1;
        }
        while let Some(&c) = self.s.get(self.i) {
            match c {
                b'0'..=b'9' => {}
                b'.' if !seen_dot && !seen_exp => seen_dot = true,
                b'e' | b'E' if !seen_exp => {
                    seen_exp = true;
                    if matches!(self.s.get(self.i + 1), Some(b'-' | b'+')) {
                        self.i += 1;
                    }
                }
                _ => break,
            }
            self.i += 1;
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }
}

/// Rewrites the value of attribute `name` inside one tag.
fn rewrite_attr(tag: &mut String, name: &str, f: impl FnOnce(&str) -> Option<String>) -> Option<()> {
    let key = format!(" {name}=\"");
    let Some(at) = tag.find(&key) else {
        return Some(());
    };
    let start = at + key.len();
    let end = start + tag[start..].find('"')?;
    let value = f(&tag[start..end])?;
    tag.replace_range(start..end, &value);
    Some(())
}

fn attr(tag: &str, name: &str) -> Option<f32> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    tag[start..start + tag[start..].find('"')?].trim().parse().ok()
}

/// Snaps the designed coordinates of a built-in icon to the pixel grid of
/// `side_px`. `None` means "render unhinted" (unexpected syntax, transforms).
fn hint(svg: &str, side_px: u32, stroke_units: f32) -> Option<String> {
    if svg.contains("transform") || !svg.contains("viewBox=\"0 0 24 24\"") {
        return None;
    }
    let h = Hinter::new(side_px, stroke_units);
    let mut out = String::with_capacity(svg.len() + 256);
    let mut rest = svg;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let close = open + rest[open..].find('>')? + 1;
        let mut tag = rest[open..close].to_string();
        let name: String = tag[1..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        match name.as_str() {
            "path" => rewrite_attr(&mut tag, "d", |d| h.path(d))?,
            "polygon" | "polyline" => rewrite_attr(&mut tag, "points", |p| h.points(p))?,
            "rect" => {
                let (x, y) = (attr(&tag, "x").unwrap_or(0.0), attr(&tag, "y").unwrap_or(0.0));
                let (w, ht) = (attr(&tag, "width"), attr(&tag, "height"));
                rewrite_attr(&mut tag, "x", |_| Some(h.snap(x).to_string()))?;
                rewrite_attr(&mut tag, "y", |_| Some(h.snap(y).to_string()))?;
                if let Some(w) = w {
                    rewrite_attr(&mut tag, "width", |_| Some(h.snap_extent(x, w).to_string()))?;
                }
                if let Some(ht) = ht {
                    rewrite_attr(&mut tag, "height", |_| Some(h.snap_extent(y, ht).to_string()))?;
                }
            }
            "circle" | "ellipse" => {
                let (cx, cy) = (attr(&tag, "cx").unwrap_or(0.0), attr(&tag, "cy").unwrap_or(0.0));
                rewrite_attr(&mut tag, "cx", |_| Some(h.snap(cx).to_string()))?;
                rewrite_attr(&mut tag, "cy", |_| Some(h.snap(cy).to_string()))?;
                if let Some(r) = attr(&tag, "r")
                    && Hinter::on_grid(cx + r, 0.75)
                {
                    rewrite_attr(&mut tag, "r", |_| Some(h.snap_extent(cx, r).to_string()))?;
                }
            }
            _ => {}
        }
        out.push_str(&tag);
        rest = &rest[close..];
    }
    out.push_str(rest);
    Some(out)
}

// ---- rendering ---------------------------------------------------------------

/// Largest bitmap side we rasterize; bigger requests are drawn upscaled.
const MAX_SIDE_PX: u32 = 512;

/// Renders an SVG (`currentColor` → white) centered into a square pixmap.
/// `None` if it does not parse or draws nothing.
fn render_svg(svg: &str, side_px: u32) -> Option<tiny_skia::Pixmap> {
    let svg = svg.replace("currentColor", "#ffffff");
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(side_px, side_px)?;
    let size = tree.size();
    let scale = side_px as f32 / size.width().max(size.height());
    let dx = (side_px as f32 - size.width() * scale) / 2.0;
    let dy = (side_px as f32 - size.height() * scale) / 2.0;
    resvg::render(&tree, tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, dx, dy), &mut pixmap.as_mut());
    pixmap.pixels().iter().any(|p| p.alpha() > 0).then_some(pixmap)
}

/// Built-in icons are hinted up to this size; above it the effect is invisible.
const MAX_HINTED_PX: u32 = 48;

/// Renders a built-in icon, pixel-hinted for `side_px`.
fn render_builtin(builtin: Builtin, icon: Icon, side_px: u32) -> Option<tiny_skia::Pixmap> {
    let svg = builtin.svg(icon);
    (side_px <= MAX_HINTED_PX)
        .then(|| hint(&svg, side_px, builtin.stroke_units()))
        .flatten()
        .and_then(|hinted| render_svg(&hinted, side_px))
        .or_else(|| render_svg(&svg, side_px))
}

#[derive(Clone)]
struct Tex {
    handle: TextureHandle,
    colorful: bool,
}

type SharedTexCache = Arc<Mutex<HashMap<(Builtin, Icon, u32), Option<Tex>>>>;

/// Per-context texture cache (textures belong to one `Context`).
fn cache(ctx: &Context) -> SharedTexCache {
    static ID: LazyLock<Id> = LazyLock::new(|| Id::unique("rustxterm::icons"));
    ctx.data_mut(|d| d.get_temp_mut_or_default::<SharedTexCache>(*ID).clone())
}

fn texture(ctx: &Context, pack: Builtin, icon: Icon, side_px: u32) -> Option<Tex> {
    let cache = cache(ctx);
    let mut cache = cache.lock();
    cache
        .entry((pack, icon, side_px))
        .or_insert_with(|| {
            let pixmap = render_builtin(pack, icon, side_px)?;
            let image = ColorImage::from_rgba_premultiplied([side_px as usize; 2], pixmap.data());
            let name = format!("icon-{}-{icon:?}-{side_px}", pack.id());
            Some(Tex {
                handle: ctx.load_texture(name, image, TextureOptions::LINEAR),
                colorful: pack == Builtin::Colorful,
            })
        })
        .clone()
}
fn luma(c: [u8; 4]) -> f32 {
    (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / 255.0
}

/// Image tint for a full-color icon painted with `tint` on `background`.
///
/// Full-color icons keep their own hues; only the tint's emphasis and alpha
/// carry over, as an opacity multiplier (the result is a gray `Color32` with
/// equal premultiplied channels):
/// - emphasis = luminance contrast between the tint and the background:
///   contrast ≥ 0.5 (normal, hover, accent and session tints) → 100 %, falling
///   linearly to 40 % at contrast ≤ 0.2 (muted / disabled text colors). Using
///   the contrast (not raw brightness) behaves the same on dark and light
///   themes;
/// - the tint's alpha (e.g. `color.gamma_multiply(0.5)`) multiplies on top.
pub fn colorful_tint(tint: Color32, background: Color32) -> Color32 {
    if tint.a() == 0 {
        return Color32::TRANSPARENT;
    }
    let contrast = (luma(tint.to_srgba_unmultiplied()) - luma(background.to_srgba_unmultiplied())).abs();
    let emphasis = 0.4 + 0.6 * ((contrast - 0.2) / 0.3).clamp(0.0, 1.0);
    let v = (255.0 * emphasis * tint.a() as f32 / 255.0).round() as u8;
    Color32::from_rgba_premultiplied(v, v, v, v)
}

/// The theme's dim text color, derived from the active egui visuals.
fn default_tint(ctx: &Context) -> Color32 {
    let visuals = &ctx.global_style().visuals;
    let (text, bg) = (visuals.text_color(), visuals.panel_fill);
    let mix = |a: u8, b: u8| (a as f32 * 0.7 + b as f32 * 0.3).round() as u8;
    Color32::from_rgb(mix(text.r(), bg.r()), mix(text.g(), bg.g()), mix(text.b(), bg.b()))
}

fn paint_from(painter: &Painter, pack: Builtin, icon: Icon, rect: Rect, tint: Color32) {
    if !painter.is_visible() || !painter.clip_rect().intersects(rect) {
        return;
    }
    let ppp = painter.pixels_per_point();
    let side = rect.width().min(rect.height()) * ppp;
    if !side.is_finite() || side < 1.0 {
        return;
    }
    let side_px = (side.round() as u32).min(MAX_SIDE_PX);
    let Some(texture) = texture(painter.ctx(), pack, icon, side_px) else {
        return;
    };
    let tint = if texture.colorful {
        colorful_tint(tint, painter.ctx().global_style().visuals.panel_fill)
    } else {
        tint
    };
    // Snap to the physical pixel grid so the bitmap maps 1:1 onto screen pixels.
    let size = Vec2::splat(side.round() / ppp);
    let min = ((rect.center() - size / 2.0) * ppp).round() / ppp;
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(texture.handle.id(), Rect::from_min_size(min, size), uv, tint);
}

/// Draw `icon` from the active pack into `rect` (centered square if `rect` is
/// not square) in `color`.
pub fn paint_tinted(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    paint_from(painter, active(), icon, rect, color);
}

/// Draw `icon` from pack `pack_id` (unknown → "outline"), regardless of the
/// active pack. Meant for pack previews.
pub fn paint_with_pack(painter: &Painter, pack_id: &str, icon: Icon, rect: Rect, tint: Color32) {
    paint_from(painter, resolve(pack_id), icon, rect, tint);
}

/// Allocate a `size`×`size` area and draw `icon` in it (default dim color).
pub fn show(ui: &mut Ui, icon: Icon, size: f32) -> Response {
    let color = default_tint(ui.ctx());
    show_tinted(ui, icon, size, color)
}

/// Allocate a `size`×`size` area and draw `icon` in it in `color`.
pub fn show_tinted(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_tinted(ui.painter(), icon, rect, color);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    /// Serializes tests that touch the global active pack.
    static ACTIVE_PACK_LOCK: Mutex<()> = Mutex::new(());

    const PACK_DIRS: [&str; 4] = ["outline", "filled", "duotone", "colorful"];

    #[test]
    fn icons_table_order_matches_declaration() {
        for (i, &icon) in Icon::ALL.iter().enumerate() {
            assert_eq!(icon as usize, i, "{icon:?} is out of order in icon_assets!");
        }
        assert_eq!(Icon::ALL.len(), 43);
    }

    #[test]
    fn icons_builtin_pack_folders_are_complete() {
        let stems: HashSet<&str> = Icon::ALL.iter().map(|i| i.file_stem()).collect();
        assert_eq!(stems.len(), Icon::ALL.len(), "two icons share an SVG file");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
        for dir in PACK_DIRS {
            let files: Vec<PathBuf> = std::fs::read_dir(root.join(dir)).unwrap().map(|e| e.unwrap().path()).collect();
            let on_disk: HashSet<String> = files
                .iter()
                .filter(|p| p.extension().is_some_and(|ext| ext == "svg"))
                .filter_map(|p| p.file_stem()?.to_str().map(String::from))
                .collect();
            for stem in &stems {
                assert!(on_disk.contains(*stem), "missing assets/icons/{dir}/{stem}.svg");
            }
            assert_eq!(on_disk.len(), stems.len(), "unexpected SVG files in assets/icons/{dir}");
            let licensed = files.iter().any(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("LICENSE")));
            assert!(licensed, "assets/icons/{dir} has no LICENSE file");
        }
    }

    #[test]
    fn icons_every_builtin_pack_renders_every_icon() {
        for builtin in Builtin::ALL {
            for &icon in Icon::ALL {
                for side in [14u32, 16, 18, 20, 24, 32] {
                    let svg = builtin.svg(icon);
                    let hintable = builtin != Builtin::Colorful || !svg.contains("transform");
                    assert!(!hintable || hint(&svg, side, builtin.stroke_units()).is_some(), "{builtin:?}/{icon:?} cannot be hinted");
                    let pixmap = render_builtin(builtin, icon, side).unwrap_or_else(|| panic!("{builtin:?}/{icon:?} does not render"));
                    // Thin strokes are lighter than a pixel below ~20 px by design.
                    let threshold = if builtin == Builtin::OutlineThin { 100 } else { 160 };
                    let solid = pixmap.pixels().iter().filter(|p| p.alpha() > threshold).count();
                    assert!(solid * 2 >= side as usize, "{builtin:?}/{icon:?} at {side}px is nearly empty ({solid})");
                    let gray = pixmap.pixels().iter().all(|p| p.red() == p.green() && p.green() == p.blue());
                    if builtin == Builtin::Colorful {
                        assert!(!gray, "{icon:?} in the colorful pack has no color");
                    } else {
                        // Pure white, so the paint tint fully controls the color.
                        let white = pixmap.pixels().iter().all(|p| p.red() == p.alpha() && p.green() == p.alpha() && p.blue() == p.alpha());
                        assert!(white, "{builtin:?}/{icon:?} at {side}px is not monochrome white");
                    }
                }
            }
        }
    }

    #[test]
    fn icons_thin_and_bold_change_the_stroke() {
        let ink = |b: Builtin| render_builtin(b, Icon::Folder, 24).unwrap().pixels().iter().map(|p| p.alpha() as u32).sum::<u32>();
        assert!(ink(Builtin::OutlineThin) < ink(Builtin::Outline));
        assert!(ink(Builtin::Outline) < ink(Builtin::OutlineBold));
    }

    #[test]
    fn icons_hinting_sharpens_off_grid_sizes() {
        // Share of ink in nearly opaque pixels: higher = crisper lines.
        let crispness = |pixmap: &tiny_skia::Pixmap| {
            let total: u32 = pixmap.pixels().iter().map(|p| p.alpha() as u32).sum();
            let solid: u32 = pixmap.pixels().iter().filter(|p| p.alpha() > 200).map(|p| p.alpha() as u32).sum();
            solid as f32 / total as f32
        };
        for side in [14u32, 18, 20] {
            let (mut plain, mut hinted) = (0.0, 0.0);
            for &icon in Icon::ALL {
                plain += crispness(&render_svg(&Builtin::Outline.svg(icon), side).unwrap());
                hinted += crispness(&render_builtin(Builtin::Outline, icon, side).unwrap());
            }
            assert!(hinted > plain * 1.2, "{side}px: hinted {hinted} vs plain {plain}");
        }
        // The 16 px design is already on the pixel grid: straight lines are untouched.
        let svg = Builtin::Outline.svg(Icon::Shell);
        assert_eq!(render_svg(&hint(&svg, 16, 1.75).unwrap(), 16).unwrap().data(), render_svg(&svg, 16).unwrap().data());
        // Tiny relative moves (round-cap dots) survive.
        assert!(hint(&Builtin::Outline.svg(Icon::Help), 14, 1.75).unwrap().contains("17"));
    }

    #[test]
    fn icons_set_pack_switches_and_falls_back() {
        let _guard = ACTIVE_PACK_LOCK.lock();
        set_pack("filled");
        assert_eq!(active(), Builtin::Filled);
        set_pack("no-such-pack");
        assert_eq!(active(), Builtin::Outline);
        set_pack("");
        assert_eq!(active(), Builtin::Outline);
        let ids: Vec<String> = packs().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["outline", "outline-thin", "outline-bold", "filled", "duotone", "colorful"]);
        assert!(packs().iter().filter(|p| p.colorful).all(|p| p.id == "colorful"));
    }

    #[test]
    fn icons_colorful_tint_keeps_hue() {
        let dark = Color32::from_rgb(0x1C, 0x1C, 0x23);
        let light = Color32::from_rgb(0xF5, 0xF5, 0xF7);
        let is_gray = |c: Color32| c.r() == c.g() && c.g() == c.b() && c.b() == c.a();
        // DESIGN.md session tints and accent on the dark theme.
        for hex in [0x9ECE6A, 0x7DCFFF, 0x7AA2F7, 0xBB9AF7, 0xE0AF68, 0xFF9E64, 0xA0A0AD] {
            let tint = Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
            let t = colorful_tint(tint, dark);
            assert!(is_gray(t), "{tint:?}: {t:?} would shift hues");
            assert_eq!(t.a(), 255, "{tint:?} should paint at full strength");
        }
        // Normal / hover text: full; muted text: faded but visible; alpha carries over.
        assert_eq!(colorful_tint(Color32::from_rgb(0xA0, 0xA0, 0xAD), dark).a(), 255);
        let muted = colorful_tint(Color32::from_rgb(0x6C, 0x6C, 0x78), dark).a();
        assert!((100..230).contains(&muted), "muted → {muted}");
        let half = colorful_tint(Color32::from_rgb(0xA0, 0xA0, 0xAD).gamma_multiply(0.5), dark).a();
        assert!((120..=135).contains(&half), "half alpha → {half}");
        // Light theme: dark text is emphasis, text close to the background is muted.
        assert_eq!(colorful_tint(Color32::from_rgb(0x55, 0x55, 0x60), light).a(), 255);
        assert!(colorful_tint(Color32::from_rgb(0xB8, 0xB8, 0xC0), light).a() < 230);
        assert_eq!(colorful_tint(Color32::TRANSPARENT, dark), Color32::TRANSPARENT);

        // End to end: a tinted colorful pixel keeps its channel ratios.
        let pixmap = render_builtin(Builtin::Colorful, Icon::Ssh, 24).unwrap();
        let p = pixmap.pixels().iter().find(|p| p.alpha() == 255 && p.green() > p.red() + 40).unwrap();
        let k = colorful_tint(Color32::from_rgb(0x6C, 0x6C, 0x78), dark).r() as f32 / 255.0;
        let (r, g) = (p.red() as f32 * k, p.green() as f32 * k);
        assert!((r / g - p.red() as f32 / p.green() as f32).abs() < 1e-3);
    }

    #[test]
    fn icons_cover_every_session_type() {
        let mapped: HashSet<Icon> = SessionType::ALL.iter().map(|&t| for_session(t)).collect();
        assert_eq!(mapped.len(), SessionType::ALL.len(), "two session types share an icon");
        assert!(mapped.iter().all(|i| Icon::ALL.contains(i)));
        for ty in SessionType::ALL {
            assert_eq!(session_tint(ty), crate::theme::session_tint(ty));
        }
    }

    #[test]
    fn icons_paint_through_egui() {
        let _guard = ACTIVE_PACK_LOCK.lock();
        set_pack("outline");
        let ctx = Context::default();
        let mut tiles = 0;
        for _ in 0..2 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                for &icon in Icon::ALL {
                    show(ui, icon, 16.0);
                    show_tinted(ui, icon, 16.0, Color32::from_rgb(0x7A, 0xA2, 0xF7));
                }
                let r = Rect::from_min_size(pos2(3.3, 7.7), Vec2::new(24.0, 20.0));
                paint_with_pack(ui.painter(), "colorful", Icon::Ssh, r, Color32::WHITE);
                paint_with_pack(ui.painter(), "nope", Icon::Ssh, r, Color32::WHITE);
            });
            output.textures_delta.clear();
            tiles = cache(&ctx).lock().len();
        }
        // Cached once per (pack, icon, size), not once per frame. "nope" is outline at 20 px.
        assert_eq!(tiles, Icon::ALL.len() + 2, "{tiles} cached textures");
    }
}
