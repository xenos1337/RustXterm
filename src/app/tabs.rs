//! The tab strip in the top bar and the window title.

use super::*;
use super::menu::{compact_menu, menu_item};
use super::toolbar::{ghost_button, ghost_fill, hover_active, paint_glyph, paint_icon, state_color, Glyph, ICON_BUTTON};
use crate::icons::Icon;
use crate::keybinds::Command;
use crate::motion;
use egui::pos2;

const HOME_TAB_W: f32 = 32.0;
const TAB_MIN_W: f32 = 100.0;
const TAB_MAX_W: f32 = 220.0;
const TAB_GAP: f32 = 2.0;
/// Pill padding + status dot + icon + close button around the title.
const TAB_CHROME_W: f32 = 9.0 + 6.0 + 6.0 + 14.0 + 7.0 + 24.0;

impl RustXtermApp {
    /// Pill tabs in `area` of the top bar: Home, the sessions and a "+" button.
    /// Tabs size to their title and only shrink when the bar is full; past that the
    /// strip scrolls to the active tab and a chevron lists every tab.
    pub(super) fn tab_strip(&mut self, ui: &mut Ui, area: Rect) {
        if area.width() < 60.0 {
            return;
        }
        let top = area.center().y - theme::TAB_H / 2.0;
        let font = FontId::proportional(theme::FONT_BODY);
        let natural: Vec<f32> = self
            .tabs
            .iter()
            .map(|tab| {
                if tab.id == HOME_TAB_ID {
                    return HOME_TAB_W;
                }
                let w = ui.painter().layout_no_wrap(tab.title(), font.clone(), theme::TEXT()).size().x;
                (w + TAB_CHROME_W).ceil().clamp(TAB_MIN_W, TAB_MAX_W)
            })
            .collect();
        let gaps = TAB_GAP * natural.len() as f32;
        let room = area.width() - ICON_BUTTON - 8.0;
        let total: f32 = natural.iter().sum::<f32>() + gaps;
        // Shrink the session tabs proportionally (down to the minimum) only when needed.
        let scale = if total > room {
            let flexible: f32 = natural.iter().skip(1).sum();
            ((room - HOME_TAB_W - gaps) / flexible).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mut spans = Vec::with_capacity(natural.len());
        let mut x = area.left();
        for (i, w) in natural.iter().enumerate() {
            let w = if self.tabs[i].id == HOME_TAB_ID { *w } else { (w * scale).max(TAB_MIN_W.min(*w)) };
            spans.push((x, x + w));
            x += w + TAB_GAP;
        }
        let overflow = x - TAB_GAP > area.left() + room;
        // When full, keep room for the overflow chevron and scroll to the active tab.
        let limit = area.right() - ICON_BUTTON - 8.0 - if overflow { ICON_BUTTON + 2.0 } else { 0.0 };
        let target_shift = spans.get(self.active).map(|(_, r)| (r - limit).max(0.0)).unwrap_or(0.0);
        let ctx = ui.ctx().clone();
        let shift = motion::follow(&ctx, Id::unique("tab-strip-shift"), target_shift, motion::NORMAL);
        let clip = Rect::from_min_max(area.min, pos2(limit + 2.0, area.max.y));

        // The active pill (fill + accent underline) slides from tab to tab.
        if let Some(&(l, r)) = spans.get(self.active) {
            let left = motion::follow(&ctx, Id::unique("tab-indicator-x"), l - target_shift, motion::NORMAL);
            let width = motion::follow(&ctx, Id::unique("tab-indicator-w"), r - l, motion::NORMAL);
            let pill = Rect::from_min_size(pos2(left, top), vec2(width, theme::TAB_H));
            let painter = ui.painter().with_clip_rect(clip);
            painter.rect_filled(pill, theme::RADIUS_TAB, theme::BG_ACTIVE());
            let line = Rect::from_min_max(pos2(pill.left() + 9.0, pill.bottom() - 2.0), pos2(pill.right() - 9.0, pill.bottom()));
            painter.rect_filled(line, CornerRadius::same(1), theme::ACCENT());
        }
        for (idx, (l, r)) in spans.iter().enumerate() {
            let rect = Rect::from_min_max(pos2(l - shift, top), pos2(r - shift, top + theme::TAB_H));
            if rect.right() <= clip.left() || rect.left() >= clip.right() {
                continue;
            }
            self.tab_pill(ui, idx, rect, clip);
        }

        let mut button_x = (x - shift).min(limit) + 4.0;
        if overflow {
            let more = Rect::from_center_size(pos2(button_x + ICON_BUTTON / 2.0, area.center().y), egui::Vec2::splat(ICON_BUTTON));
            let resp = ghost_button(ui, more, Id::unique("tab-overflow"), Glyph::ChevronDown, false).on_hover_text("All tabs");
            egui::Popup::menu(&resp).show(|ui| self.tab_list_menu(ui));
            button_x += ICON_BUTTON + 2.0;
        }
        let plus = Rect::from_center_size(pos2(button_x + ICON_BUTTON / 2.0, area.center().y), egui::Vec2::splat(ICON_BUTTON));
        let resp = ghost_button(ui, plus, Id::unique("tab-plus"), Glyph::Plus, false);
        if resp.clicked() {
            self.pending.push(Action::NewLocalTerminal(None));
        }
        resp.on_hover_text(format!("{}\nRight-click for other shells", self.keymap.hint("New local terminal", Command::NewTerminal)))
            .context_menu(|ui| self.shell_menu(ui));
    }

    /// Every tab, for the overflow chevron.
    fn tab_list_menu(&mut self, ui: &mut Ui) {
        compact_menu(ui);
        let entries: Vec<(u64, String, Option<SessionType>)> = self
            .tabs
            .iter()
            .map(|t| (t.id, t.title(), t.term().map(|t| t.session.session_type())))
            .collect();
        for (k, (id, title, ty)) in entries.into_iter().enumerate() {
            let icon = ty.map_or(Icon::Home, crate::icons::for_session);
            let label = if k == self.active { format!("{title}  •") } else { title };
            if menu_item(ui, Some(icon), &label, "", true).clicked() {
                self.pending.push(Action::Activate(id));
                ui.close();
            }
        }
    }

    /// One pill tab. Inactive tabs are transparent (hover fill fades in); the active
    /// one sits on the sliding pill drawn by `tab_strip`. A new tab fades in and its
    /// close button fades in on hover.
    fn tab_pill(&mut self, ui: &mut Ui, idx: usize, rect: Rect, clip: Rect) {
        let tab = &self.tabs[idx];
        let id = tab.id;
        let active = idx == self.active;
        let tab_id = Id::unique(("tab", id));
        let resp = ui.interact(rect.intersect(clip), tab_id, Sense::click());
        let mut painter = ui.painter().with_clip_rect(clip);
        painter.multiply_opacity(motion::fade_in(motion::appear(ui.ctx(), tab_id, motion::NORMAL)));
        let hovered = resp.hovered() || ui.rect_contains_pointer(rect.intersect(clip));
        let (hover, _) = hover_active(ui, tab_id, hovered && !active, false);
        let fill = ghost_fill(hover, 0.0);
        if fill.a() > 0 {
            painter.rect_filled(rect, theme::RADIUS_TAB, fill);
        }
        let cy = rect.center().y;

        if id == HOME_TAB_ID {
            let bright = motion::toggle(ui.ctx(), tab_id.with("lit"), active || hovered, motion::FAST);
            let color = motion::mix(theme::TEXT_DIM(), theme::TEXT(), bright);
            let size = theme::ICON_SMALL + 1.0;
            paint_icon(&painter, Icon::Home, Rect::from_center_size(rect.center(), vec2(size, size)), color);
            if resp.clicked() {
                self.pending.push(Action::Activate(id));
            }
            resp.on_hover_text("Home");
            return;
        }

        let Some(t) = tab.term() else { return };
        let title = tab.title();
        let state = t.status.lock().state.clone();
        let activity = t.terminal.activity.load(std::sync::atomic::Ordering::Relaxed);
        let logging = t.terminal.is_logging();
        let ty = t.session.session_type();
        let osc_title = t.terminal.take_title();

        // Layout matches TAB_CHROME_W: padding, dot, icon, title, close button.
        let dot = state_color(ui, tab_id, &state);
        painter.circle_filled(pos2(rect.left() + 12.0, cy), 2.75, dot);
        let icon_rect = Rect::from_min_size(pos2(rect.left() + 21.0, cy - 7.0), vec2(theme::ICON_SMALL, theme::ICON_SMALL));
        paint_icon(&painter, crate::icons::for_session(ty), icon_rect, theme::session_tint(ty));
        let text_left = icon_rect.right() + 7.0;

        let close_rect = Rect::from_center_size(pos2(rect.right() - 13.0, cy), vec2(16.0, 16.0));
        let close_id = Id::unique(("tab-close", id));
        let close = ui.interact(close_rect.intersect(clip), close_id, Sense::click());
        let shown = motion::toggle(ui.ctx(), close_id.with("shown"), hovered || close.hovered(), motion::FAST);
        if shown > 0.0 {
            let (close_hover, _) = hover_active(ui, close_id, close.hovered(), false);
            let fill = motion::mix(Color32::TRANSPARENT, theme::BORDER_HOVER(), close_hover);
            if fill.a() > 0 {
                painter.rect_filled(close_rect, 4.0, fill);
            }
            let color = motion::mix(theme::TEXT_DIM(), theme::TEXT(), close_hover).gamma_multiply(shown);
            paint_glyph(&painter, Glyph::Close, close_rect.shrink(3.5), color);
        }

        // New output in a background tab brightens its title.
        let lit = motion::toggle(ui.ctx(), tab_id.with("lit"), active || hovered || activity, motion::FAST);
        let text_color = motion::mix(theme::TEXT_DIM(), theme::TEXT(), lit);
        let mut job = egui::text::LayoutJob::simple_singleline(title.clone(), FontId::proportional(theme::FONT_BODY), text_color);
        job.wrap = egui::text::TextWrapping::truncate_at_width((close_rect.left() - 4.0 - text_left).max(8.0));
        let galley = painter.layout_job(job);
        painter.galley(pos2(text_left, cy - galley.size().y / 2.0), galley, text_color);

        let target = t.session.target_label();
        let resp = resp.on_hover_ui(|ui| {
            ui.label(target);
            let (gateway, destination) = {
                let status = t.status.lock();
                (status.ssh_gateway.clone(), status.ssh_destination.clone())
            };
            for (hop, details) in [("SSH gateway", gateway), ("SSH server", destination)] {
                if let Some(details) = details {
                    ui.separator();
                    ui.strong(hop);
                    ui.label(details);
                }
            }
            if let Some(text) = osc_title.filter(|text| !text.is_empty() && *text != title) {
                ui.separator();
                ui.label(format!("Terminal title · {text}"));
            }
        });
        if close.clicked() || resp.middle_clicked() {
            self.pending.push(Action::CloseTab(id));
        } else if resp.clicked() {
            self.pending.push(Action::Activate(id));
        }
        let keys = |c: Command| self.keymap.label(c);
        let (k_rename, k_duplicate, k_restart, k_save, k_close) = (
            keys(Command::RenameTab),
            keys(Command::DuplicateTab),
            keys(Command::RestartSession),
            keys(Command::SaveOutput),
            keys(Command::CloseTab),
        );
        resp.context_menu(|ui| {
            compact_menu(ui);
            if menu_item(ui, Some(Icon::Rename), "Rename tab", &k_rename, true).clicked() {
                self.modal = Some(Modal::RenameTab {
                    tab: id,
                    name: title.clone(),
                });
                ui.close();
            }
            if menu_item(ui, None, "Duplicate tab", &k_duplicate, true).clicked() {
                self.pending.push(Action::DuplicateTab(id));
                ui.close();
            }
            if menu_item(ui, Some(Icon::Refresh), "Restart session", &k_restart, true).clicked() {
                self.pending.push(Action::RestartTab(id));
                ui.close();
            }
            if menu_item(ui, None, "Save terminal output…", &k_save, true).clicked() {
                self.pending.push(Action::SaveOutput(id));
                ui.close();
            }
            if menu_item(ui, None, if logging { "Stop logging" } else { "Start logging…" }, "", true).clicked() {
                self.pending.push(Action::ToggleLogging(id));
                ui.close();
            }
            ui.separator();
            if menu_item(ui, Some(Icon::Close), "Close tab", &k_close, true).clicked() {
                self.pending.push(Action::CloseTab(id));
                ui.close();
            }
            if menu_item(ui, None, "Close other tabs", "", true).clicked() {
                self.pending.push(Action::CloseOtherTabs(id));
                ui.close();
            }
        });
    }

    /// Window title = the active session's name (like MobaXterm), "RustXterm" on Home.
    pub(super) fn update_window_title(&mut self, ctx: &egui::Context) {
        let title = match self.tabs.get(self.active) {
            Some(tab) if tab.id != HOME_TAB_ID => tab.title(),
            _ => "RustXterm".to_owned(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }
}
