//! The top bar (menu, search / quick connect, tabs, actions) and the small
//! drawing and motion helpers shared by the window chrome.

use super::*;
use super::sidebar::suggestion_pick;
use crate::icons::Icon;
use crate::motion;
use egui::{pos2, Painter, Pos2};

/// Square ghost buttons in the top bar, rail and headers.
pub(super) const ICON_BUTTON: f32 = theme::ICON_BUTTON_H;
const SEARCH_MIN_W: f32 = 260.0;
const ACTIONS: usize = 5;

/// Hover (fast) and active (normal) progress of an interactive element, eased 0..1.
pub(super) fn hover_active(ui: &Ui, id: Id, hovered: bool, active: bool) -> (f32, f32) {
    let ctx = ui.ctx();
    (
        motion::toggle(ctx, id.with("hover"), hovered, motion::FAST),
        motion::toggle(ctx, id.with("active"), active, motion::NORMAL),
    )
}

/// Fill for transparent controls: nothing → `BG_HOVER` on hover → `BG_ACTIVE` when active.
pub(super) fn ghost_fill(hover: f32, active: f32) -> Color32 {
    motion::mix(motion::mix(Color32::TRANSPARENT, theme::BG_HOVER(), hover), theme::BG_ACTIVE(), active)
}

/// Connection-state colour that fades between green / amber / red.
pub(super) fn state_color(ui: &Ui, id: Id, state: &ConnState) -> Color32 {
    let ctx = ui.ctx();
    let up = motion::toggle(ctx, id.with("up"), matches!(state, ConnState::Connected), motion::NORMAL);
    let down = motion::toggle(ctx, id.with("down"), matches!(state, ConnState::Disconnected(_)), motion::NORMAL);
    motion::mix(motion::mix(theme::WARN(), theme::GOOD(), up), theme::BAD(), down)
}

/// A `›` chevron rotated by `turn` (0 = pointing right, 1 = pointing down).
pub(super) fn paint_chevron(p: &Painter, center: Pos2, size: f32, turn: f32, color: Color32) {
    let s = size / 16.0;
    let (sin, cos) = (turn * std::f32::consts::FRAC_PI_2).sin_cos();
    let rot = |x: f32, y: f32| center + vec2((x * cos - y * sin) * s, (x * sin + y * cos) * s);
    let points = vec![rot(-2.0, -4.5), rot(2.5, 0.0), rot(-2.0, 4.5)];
    p.add(egui::Shape::line(points, Stroke::new(1.5, color)));
}

/// Draw a line icon from the icon set, tinted with `color`.
pub(super) fn paint_icon(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    crate::icons::paint_tinted(painter, icon, rect, color);
}

/// Simple stroked glyphs for UI affordances that are not in the icon set.
#[derive(Clone, Copy)]
pub(super) enum Glyph {
    Icon(Icon),
    Menu,
    Search,
    Plus,
    Close,
    ChevronDown,
    Terminal,
    Recover,
    Cpu,
    Memory,
    ArrowUp,
    ArrowDown,
    Clock,
    User,
    Disk,
    Link,
}

fn stroke(color: Color32) -> Stroke {
    Stroke::new(1.5, color)
}

fn polyline(p: &Painter, points: &[Pos2], color: Color32) {
    p.add(egui::Shape::line(points.to_vec(), stroke(color)));
}

/// Paint `glyph` centered in `rect`, Lucide-style (outline, ~1.5px strokes).
pub(super) fn paint_glyph(p: &Painter, glyph: Glyph, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) / 16.0; // glyphs are designed on a 16px grid
    let at = |x: f32, y: f32| c + vec2(x * s, y * s);
    match glyph {
        Glyph::Icon(icon) => paint_icon(p, icon, rect, color),
        Glyph::Menu => {
            for y in [-4.5, 0.0, 4.5] {
                p.line_segment([at(-6.0, y), at(6.0, y)], stroke(color));
            }
        }
        Glyph::Search => {
            p.circle_stroke(at(-1.2, -1.2), 4.8 * s, stroke(color));
            p.line_segment([at(2.4, 2.4), at(6.0, 6.0)], stroke(color));
        }
        Glyph::Plus => {
            p.line_segment([at(-5.5, 0.0), at(5.5, 0.0)], stroke(color));
            p.line_segment([at(0.0, -5.5), at(0.0, 5.5)], stroke(color));
        }
        Glyph::Close => {
            p.line_segment([at(-4.0, -4.0), at(4.0, 4.0)], stroke(color));
            p.line_segment([at(-4.0, 4.0), at(4.0, -4.0)], stroke(color));
        }
        Glyph::ChevronDown => polyline(p, &[at(-4.5, -2.0), at(0.0, 2.5), at(4.5, -2.0)], color),
        Glyph::Terminal => {
            polyline(p, &[at(-6.0, -4.0), at(-1.5, 0.0), at(-6.0, 4.0)], color);
            p.line_segment([at(0.5, 5.0), at(6.5, 5.0)], stroke(color));
        }
        Glyph::Recover => {
            let pts: Vec<Pos2> = (0..=18)
                .map(|k| {
                    let a = std::f32::consts::PI * (0.15 + 1.45 * k as f32 / 18.0);
                    at(5.5 * a.cos(), 5.5 * a.sin())
                })
                .collect();
            let tip = *pts.last().unwrap_or(&c);
            polyline(p, &pts, color);
            polyline(p, &[tip + vec2(-3.0 * s, -s), tip, tip + vec2(-0.5 * s, 3.2 * s)], color);
        }
        Glyph::Cpu => {
            let body = Rect::from_center_size(c, vec2(9.0 * s, 9.0 * s));
            p.rect_stroke(body, 1.5, stroke(color), StrokeKind::Middle);
            p.rect_stroke(Rect::from_center_size(c, vec2(3.0 * s, 3.0 * s)), 0.5, Stroke::new(1.0, color), StrokeKind::Middle);
            for k in [-2.0, 2.0] {
                p.line_segment([at(k, -4.5), at(k, -7.0)], stroke(color));
                p.line_segment([at(k, 4.5), at(k, 7.0)], stroke(color));
                p.line_segment([at(-4.5, k), at(-7.0, k)], stroke(color));
                p.line_segment([at(4.5, k), at(7.0, k)], stroke(color));
            }
        }
        Glyph::Memory => {
            let body = Rect::from_min_max(at(-7.0, -4.0), at(7.0, 3.0));
            p.rect_stroke(body, 1.0, stroke(color), StrokeKind::Middle);
            for k in [-3.5, 0.0, 3.5] {
                p.line_segment([at(k, 3.0), at(k, 6.0)], stroke(color));
            }
            p.line_segment([at(-3.0, -1.5), at(-3.0, 0.5)], Stroke::new(1.0, color));
            p.line_segment([at(3.0, -1.5), at(3.0, 0.5)], Stroke::new(1.0, color));
        }
        Glyph::ArrowUp => {
            p.line_segment([at(0.0, 6.0), at(0.0, -5.5)], stroke(color));
            polyline(p, &[at(-4.5, -1.0), at(0.0, -5.5), at(4.5, -1.0)], color);
        }
        Glyph::ArrowDown => {
            p.line_segment([at(0.0, -6.0), at(0.0, 5.5)], stroke(color));
            polyline(p, &[at(-4.5, 1.0), at(0.0, 5.5), at(4.5, 1.0)], color);
        }
        Glyph::Clock => {
            p.circle_stroke(c, 6.5 * s, stroke(color));
            polyline(p, &[at(0.0, -3.5), at(0.0, 0.0), at(2.5, 1.5)], color);
        }
        Glyph::User => {
            p.circle_stroke(at(0.0, -3.0), 3.0 * s, stroke(color));
            let shoulders: Vec<Pos2> = (0..=12)
                .map(|k| {
                    let a = std::f32::consts::PI * (1.0 + k as f32 / 12.0);
                    at(5.5 * a.cos(), 7.0 + 5.0 * a.sin())
                })
                .collect();
            polyline(p, &shoulders, color);
        }
        Glyph::Disk => {
            let body = Rect::from_min_max(at(-7.0, -2.5), at(7.0, 4.5));
            p.rect_stroke(body, 2.0, stroke(color), StrokeKind::Middle);
            polyline(p, &[at(-7.0, -2.0), at(-4.5, -5.5), at(4.5, -5.5), at(7.0, -2.0)], color);
            p.circle_filled(at(4.0, 1.0), 1.0 * s, color);
        }
        Glyph::Link => {
            p.circle_stroke(at(-3.0, 0.0), 3.2 * s, stroke(color));
            p.circle_stroke(at(3.0, 0.0), 3.2 * s, stroke(color));
        }
    }
}

/// A transparent square button with a glyph: hover fill, accent when active
/// (both fade). Icons are 16px in toolbar-sized buttons, 14px in smaller ones.
pub(super) fn ghost_button(ui: &mut Ui, rect: Rect, id: Id, glyph: Glyph, active: bool) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    let hot = resp.hovered() || resp.is_pointer_button_down_on() || resp.has_focus();
    let (hover, act) = hover_active(ui, id, hot, active);
    let painter = ui.painter();
    let fill = ghost_fill(hover, act);
    if fill.a() > 0 {
        painter.rect_filled(rect, theme::RADIUS_CONTROL, fill);
    }
    let color = motion::mix(motion::mix(theme::TEXT_DIM(), theme::TEXT(), hover), theme::ACCENT(), act);
    let icon = if rect.height() >= theme::ICON_BUTTON_H { theme::ICON_TOOLBAR } else { theme::ICON_SMALL };
    paint_glyph(painter, glyph, Rect::from_center_size(rect.center(), vec2(icon, icon)), color);
    resp
}

/// Small uppercase, letter-spaced section title in `TEXT_MUTED`.
pub(super) fn section_title(text: &str) -> RichText {
    RichText::new(text.to_uppercase())
        .size(theme::FONT_SECTION)
        .extra_letter_spacing(0.7)
        .color(theme::TEXT_MUTED())
}

/// Text painted twice half a pixel apart: a semibold stand-in for the regular UI font.
pub(super) fn paint_bold(painter: &Painter, pos: Pos2, anchor: Align2, text: &str, font: FontId, color: Color32) -> Rect {
    let rect = painter.text(pos, anchor, text, font.clone(), color);
    let shift = (0.5f32).max(1.0 / painter.pixels_per_point());
    painter.text(rect.min + vec2(shift, 0.0), Align2::LEFT_TOP, text, font, color);
    rect
}

/// A keyboard shortcut drawn as a small key cap, right-aligned at `right`.
pub(super) fn paint_keycap(painter: &Painter, right: Pos2, text: &str) -> Rect {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(10.5), theme::TEXT_MUTED());
    let rect = Rect::from_min_max(
        pos2(right.x - galley.size().x - 10.0, right.y - 8.0),
        pos2(right.x, right.y + 8.0),
    );
    painter.rect(rect, 4.0, theme::BG_ELEVATED(), Stroke::new(1.0, theme::BORDER()), StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, theme::TEXT_MUTED());
    rect
}

impl RustXtermApp {
    /// Top bar: ☰ menu and search on the left (above the sidebar), tabs in the
    /// middle and the session actions on the right.
    pub(super) fn top_bar(&mut self, ui: &mut Ui) {
        egui::Panel::top("top-bar")
            .exact_size(theme::TOP_BAR_H)
            .show_separator_line(false)
            .frame(Frame::new().fill(theme::BG_SURFACE()))
            .show(ui, |ui| {
                let bar = ui.max_rect();
                ui.painter()
                    .hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, theme::BORDER()));
                let cy = bar.center().y;
                let button = |x: f32| Rect::from_center_size(pos2(x + ICON_BUTTON / 2.0, cy), egui::Vec2::splat(ICON_BUTTON));

                // ☰ menu with every action of the classic menu bar.
                let menu_rect = button(bar.left() + 6.0);
                let menu_open = egui::Popup::is_id_open(ui.ctx(), Id::unique("main-menu"));
                let menu = ghost_button(ui, menu_rect, Id::unique("main-menu-button"), Glyph::Menu, menu_open)
                    .on_hover_text("Menu");
                egui::Popup::menu(&menu)
                    .id(Id::unique("main-menu"))
                    .width(232.0)
                    .show(|ui| self.main_menu(ui));

                // Search / quick connect, as wide as the sidebar below it.
                let left_w = self.settings.sidebar_width.max(SEARCH_MIN_W);
                let search = Rect::from_min_max(
                    pos2(menu_rect.right() + 6.0, cy - theme::BUTTON_H / 2.0),
                    pos2(bar.left() + left_w - 8.0, cy + theme::BUTTON_H / 2.0),
                );
                self.search_field(ui, search);

                // Actions on the right.
                let mut x = bar.right() - 8.0 - ACTIONS as f32 * (ICON_BUTTON + 2.0);
                let actions_left = x;
                let mut next = || {
                    let r = button(x);
                    x += ICON_BUTTON + 2.0;
                    r
                };
                if ghost_button(ui, next(), Id::unique("tb-new-session"), Glyph::Icon(Icon::Session), false)
                    .on_hover_text(self.keymap.hint("New session", crate::keybinds::Command::NewSession))
                    .clicked()
                {
                    self.pending.push(Action::NewSession { folder: String::new() });
                }
                let split = ghost_button(ui, next(), Id::unique("tb-split"), Glyph::Icon(Icon::Split), self.split != SplitMode::Single)
                    .on_hover_text(format!("Split view — {}", self.split.label().to_lowercase()));
                egui::Popup::menu(&split).show(|ui| self.split_menu(ui));
                if ghost_button(ui, next(), Id::unique("tb-multiexec"), Glyph::Icon(Icon::MultiExec), self.multiexec)
                    .on_hover_text("MultiExec — type in all terminals at once")
                    .clicked()
                {
                    self.multiexec = !self.multiexec;
                }
                if ghost_button(ui, next(), Id::unique("tb-tunnels"), Glyph::Icon(Icon::Tunneling), false)
                    .on_hover_text("SSH tunnels")
                    .clicked()
                {
                    self.modal = Some(Modal::Tunnels);
                }
                if ghost_button(ui, next(), Id::unique("tb-settings"), Glyph::Icon(Icon::Settings), self.settings_dialog.is_some())
                    .on_hover_text(self.keymap.hint("Settings", crate::keybinds::Command::Settings))
                    .clicked()
                {
                    self.settings_dialog = Some(SettingsDialog::new(&self.settings));
                }

                let tabs = Rect::from_min_max(pos2(bar.left() + left_w + 4.0, bar.top()), pos2(actions_left - 12.0, bar.bottom()));
                self.tab_strip(ui, tabs);
            });
    }

    /// The quick-connect field: filters the session tree, Enter connects.
    fn search_field(&mut self, ui: &mut Ui, rect: Rect) {
        let id = Id::unique("quick-connect");
        let terminal_focused = ui.memory(|m| {
            m.focused()
                .is_some_and(|f| self.tabs.iter().any(|t| Id::unique(("term", t.id)) == f))
        });
        // The "quick_connect" shortcuts (Ctrl+Shift+Q / Ctrl+Shift+K) focus the field
        // from anywhere; plain Ctrl+K too while no terminal has the keyboard (the
        // shell keeps its own Ctrl+K). Dialogs own the keyboard while open.
        let focus_now = !self.any_modal_open()
            && !terminal_focused
            && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K));
        if focus_now {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let focused = ui.memory(|m| m.has_focus(id));
        let (hover, focus) = hover_active(ui, id, ui.rect_contains_pointer(rect), focused);
        let edge = motion::mix(motion::mix(theme::BORDER(), theme::BORDER_HOVER(), hover), theme::ACCENT(), focus);
        let painter = ui.painter().clone();
        painter.rect(rect, theme::RADIUS_CONTROL, theme::BG_BASE(), Stroke::new(1.0, edge), StrokeKind::Inside);
        paint_glyph(
            &painter,
            Glyph::Search,
            Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(13.0, 13.0)),
            motion::mix(theme::TEXT_MUTED(), theme::TEXT_DIM(), focus),
        );
        let mut text_right = rect.right() - 8.0;
        // macOS binds Cmd+K to quick connect: it never reaches the shell.
        let own_key = terminal_focused || crate::keybinds::MAC;
        let hint = if own_key { self.keymap.label(crate::keybinds::Command::QuickConnect) } else { "Ctrl+K".to_owned() };
        if self.quick_connect.is_empty() && !focused && !hint.is_empty() {
            text_right = paint_keycap(&painter, pos2(rect.right() - 5.0, rect.center().y), &hint).left() - 6.0;
        }
        let edit_rect = Rect::from_min_max(pos2(rect.left() + 26.0, rect.top()), pos2(text_right, rect.bottom()));
        let edit = egui::TextEdit::singleline(&mut self.quick_connect)
            .id(id)
            .hint_text(RichText::new("Search or connect…").color(theme::TEXT_MUTED()))
            .frame(Frame::NONE.inner_margin(Margin::symmetric(0, 4)))
            .align(Align2::LEFT_CENTER)
            .desired_width(edit_rect.width());
        let resp = ui.put(edit_rect, edit);

        let text = self.quick_connect.trim().to_owned();
        let tree_visible = self.settings.show_sidebar && self.sidebar == SidebarTab::Sessions;
        let matches: Vec<Uuid> = self.matching_sessions(&text).into_iter().take(8).collect();
        let pick_id = Id::unique("quick-connect-pick");
        let pick = if tree_visible { None } else { suggestion_pick(ui, &resp, pick_id, matches.len()) };
        if resp.changed() && !text.is_empty() && self.settings.show_sidebar {
            self.sidebar = SidebarTab::Sessions;
        }
        let (enter, escape) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        if resp.lost_focus() && escape {
            self.quick_connect.clear();
            self.refocus_active();
        }
        if resp.lost_focus() && enter && !text.is_empty() {
            // A highlighted suggestion, or a filter matching exactly one session, opens it.
            match (pick, matches.as_slice()) {
                (Some(p), _) if p < matches.len() => self.pending.push(Action::OpenSaved(matches[p])),
                (_, [only]) => self.pending.push(Action::OpenSaved(*only)),
                _ => self.pending.push(Action::QuickConnect(text.clone())),
            }
            self.quick_connect.clear();
        }
        if !tree_visible && focused && !self.quick_connect.trim().is_empty()
            && let Some(id) = self.session_suggestions(ui, rect, &matches, pick, &text)
        {
            self.pending.push(Action::OpenSaved(id));
            self.quick_connect.clear();
        }
    }
}
