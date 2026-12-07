//! Home page: app mark, primary actions, session finder and recent-session cards.

use super::*;
use super::toolbar::{hover_active, paint_bold, paint_glyph, paint_icon, paint_keycap, section_title, Glyph};
use crate::icons::Icon;
use crate::motion;
use egui::{pos2, Painter};

const COLUMN_W: f32 = 600.0;
const MARK: f32 = 48.0;
const SEARCH_H: f32 = 34.0;
const CARD_H: f32 = 48.0;
const CARD_GAP: f32 = 6.0;
const RECENT_MAX: usize = 9;
/// Narrowest recent-session card that still reads (badge + name + target).
const CARD_MIN_W: f32 = 150.0;

/// Recent-session cards per row for a column `width` wide: three when there is
/// room, otherwise as many as fit at [`CARD_MIN_W`] (down to one).
fn card_columns(width: f32) -> usize {
    (((width + CARD_GAP) / (CARD_MIN_W + CARD_GAP)) as usize).clamp(1, 3)
}

/// Height of `count` recent-session cards laid out in `cols` columns (0 when empty).
fn cards_height(count: usize, cols: usize) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let rows = count.div_ceil(cols) as f32;
    rows * CARD_H + (rows - 1.0) * CARD_GAP
}

fn truncated(painter: &Painter, text: &str, size: f32, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(10.0));
    painter.layout_job(job)
}

/// The app mark: a flat rounded tile with an accent prompt.
fn paint_mark(p: &Painter, rect: Rect) {
    p.rect(rect, 12.0, theme::BG_ELEVATED(), Stroke::new(1.0, theme::BORDER()), StrokeKind::Inside);
    let s = rect.width() / 56.0;
    let at = |x: f32, y: f32| rect.min + vec2(x * s, y * s);
    let stroke = Stroke::new(3.5 * s, theme::ACCENT());
    p.add(egui::Shape::line(vec![at(16.0, 19.0), at(26.0, 28.0), at(16.0, 37.0)], stroke));
    p.line_segment([at(29.0, 38.0), at(40.0, 38.0)], Stroke::new(3.5 * s, theme::TEXT()));
}

/// Primary (accent) or secondary (elevated) button with a glyph; the hover fill fades.
fn action_button(ui: &mut Ui, rect: Rect, id: Id, glyph: Glyph, label: &str, primary: bool) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    let (hover, _) = hover_active(ui, id, resp.hovered() || resp.is_pointer_button_down_on(), false);
    let (fill, fg, icon) = if primary {
        let lit = theme::hover_tint(theme::ACCENT());
        (motion::mix(theme::ACCENT(), lit, hover), theme::ON_ACCENT(), theme::ON_ACCENT())
    } else {
        (motion::mix(theme::BG_ELEVATED(), theme::BG_HOVER(), hover), theme::TEXT(), theme::TEXT_DIM())
    };
    let painter = ui.painter();
    // Secondary buttons get a hairline so they stand out on light themes too.
    let stroke = if primary { Stroke::NONE } else { Stroke::new(1.0, theme::BORDER()) };
    painter.rect(rect, theme::RADIUS_CONTROL, fill, stroke, StrokeKind::Inside);
    let galley = painter.layout_no_wrap(label.to_owned(), FontId::proportional(theme::FONT_BODY), fg);
    let icon_size = theme::ICON_SMALL;
    let x = rect.center().x - (icon_size + 7.0 + galley.size().x) / 2.0;
    paint_glyph(painter, glyph, Rect::from_min_size(pos2(x, rect.center().y - icon_size / 2.0), vec2(icon_size, icon_size)), icon);
    painter.galley(pos2(x + icon_size + 7.0, rect.center().y - galley.size().y / 2.0), galley, fg);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn button_width(ui: &Ui, label: &str) -> f32 {
    let w = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(theme::FONT_BODY), theme::TEXT()).size().x;
    (w + theme::ICON_SMALL + 7.0 + 28.0).round()
}

impl RustXtermApp {
    /// Centered, airy home page.
    pub(super) fn home_ui(&mut self, ui: &mut Ui) {
        let recent = self.recent_sessions(RECENT_MAX);
        let full = ui.max_rect();
        let cols = card_columns((full.width() - 64.0).clamp(320.0, COLUMN_W));
        let cards_h = cards_height(recent.len(), cols);
        let update = self.update_banner_version();
        let banners = usize::from(self.moba_ini.is_some()) + usize::from(update.is_some());
        let banner_h = banners as f32 * (40.0 + 20.0);
        let block_h = MARK + 14.0 + 30.0 + 2.0 + 16.0 + 22.0 + theme::BUTTON_H + 16.0 + SEARCH_H + 28.0 + 12.0 + 8.0
            + cards_h
            + banner_h
            + 28.0
            + 18.0;
        ui.painter().rect_filled(full, 0.0, theme::BG_BASE());
        // The page fades in and rises a few pixels each time Home is shown.
        let t = motion::appear(ui.ctx(), Id::unique("home-page"), motion::NORMAL);
        ui.multiply_opacity(motion::fade_in(t));
        let rise = motion::rise(t);
        egui::ScrollArea::vertical()
            .id_salt("home-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail = ui.available_size();
                let (area, _) = ui.allocate_exact_size(vec2(avail.x, avail.y.max(block_h + 48.0)), Sense::hover());
                let w = (area.width() - 64.0).clamp(320.0, COLUMN_W);
                let cx = area.center().x.round();
                let left = (cx - w / 2.0).round();
                let mut y = (area.top() + ((area.height() - block_h) / 2.0 - 8.0).max(24.0)).round() + rise;

                let painter = ui.painter().clone();
                paint_mark(&painter, Rect::from_min_size(pos2(cx - MARK / 2.0, y), vec2(MARK, MARK)));
                y += MARK + 14.0;
                paint_bold(&painter, pos2(cx, y), Align2::CENTER_TOP, "RustXterm", FontId::proportional(24.0), theme::TEXT());
                y += 30.0 + 2.0;
                painter.text(
                    pos2(cx, y),
                    Align2::CENTER_TOP,
                    "Terminal, SSH, SFTP, Telnet, serial, RDP and VNC — in one window",
                    FontId::proportional(theme::FONT_BODY),
                    theme::TEXT_DIM(),
                );
                y += 16.0 + 22.0;

                let start_label = "Start local terminal";
                let recover_label = "Recover previous sessions";
                let (w1, w2) = (button_width(ui, start_label), button_width(ui, recover_label));
                let x0 = cx - (w1 + 8.0 + w2) / 2.0;
                let start = Rect::from_min_size(pos2(x0, y), vec2(w1, theme::BUTTON_H));
                let recover = Rect::from_min_size(pos2(start.right() + 8.0, y), vec2(w2, theme::BUTTON_H));
                if action_button(ui, start, Id::unique("home-start"), Glyph::Terminal, start_label, true)
                    .on_hover_text(self.keymap.hint("New local terminal", crate::keybinds::Command::NewTerminal))
                    .clicked()
                {
                    self.pending.push(Action::NewLocalTerminal(None));
                }
                if action_button(ui, recover, Id::unique("home-recover"), Glyph::Recover, recover_label, false)
                    .on_hover_text("Reopen the sessions that were open when RustXterm was closed")
                    .clicked()
                {
                    self.recover_sessions();
                }
                y += theme::BUTTON_H + 16.0;

                let search = Rect::from_min_size(pos2(left, y), vec2(w, SEARCH_H));
                y += SEARCH_H + 28.0;

                ui.scope_builder(
                    UiBuilder::new()
                        .id_salt("home-recent-title")
                        .max_rect(Rect::from_min_size(pos2(left + 2.0, y), vec2(w, 12.0))),
                    |ui| ui.label(section_title("Recent sessions")),
                );
                y += 12.0 + 8.0;
                if recent.is_empty() {
                    painter.text(
                        pos2(left + 2.0, y + 4.0),
                        Align2::LEFT_TOP,
                        "Sessions you open will show up here.",
                        FontId::proportional(theme::FONT_BODY),
                        theme::TEXT_MUTED(),
                    );
                }
                self.home_cards(ui, &recent, Rect::from_min_size(pos2(left, y), vec2(w, cards_h)), cols);
                y += cards_h;

                if let Some(version) = update {
                    y += 20.0;
                    self.home_update_banner(ui, Rect::from_min_size(pos2(left, y), vec2(w, 40.0)), &version);
                    y += 40.0;
                }
                if let Some(path) = self.moba_ini.clone() {
                    y += 20.0;
                    self.home_import_banner(ui, Rect::from_min_size(pos2(left, y), vec2(w, 40.0)), &path);
                    y += 40.0;
                }
                y += 28.0;
                let keys = |c: crate::keybinds::Command| self.keymap.label(c);
                // macOS binds Cmd+K to quick connect; elsewhere Ctrl+K works outside terminals.
                let search_key = if crate::keybinds::MAC { keys(crate::keybinds::Command::QuickConnect) } else { "Ctrl+K".to_owned() };
                let hints = [
                    (keys(crate::keybinds::Command::NewTerminal), "new terminal"),
                    (keys(crate::keybinds::Command::NewSession), "new session"),
                    (search_key, "search"),
                ];
                Self::home_shortcuts(&painter, cx, y, &hints);

                // Last, so its suggestion popover is drawn above the cards.
                self.home_search(ui, search);
            });
    }

    fn home_search(&mut self, ui: &mut Ui, rect: Rect) {
        let id = Id::unique("home-find");
        let focused = ui.memory(|m| m.has_focus(id));
        let (hover, focus) = hover_active(ui, id, ui.rect_contains_pointer(rect), focused);
        let edge = motion::mix(motion::mix(theme::BORDER(), theme::BORDER_HOVER(), hover), theme::ACCENT(), focus);
        let painter = ui.painter().clone();
        painter.rect(rect, theme::RADIUS_CARD, theme::BG_SURFACE(), Stroke::new(1.0, edge), StrokeKind::Inside);
        paint_glyph(
            &painter,
            Glyph::Search,
            Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(theme::ICON_SMALL, theme::ICON_SMALL)),
            motion::mix(theme::TEXT_MUTED(), theme::TEXT_DIM(), focus),
        );
        let mut right = rect.right() - 10.0;
        if !self.session_filter.trim().is_empty() {
            right = paint_keycap(&painter, pos2(rect.right() - 8.0, rect.center().y), "Enter").left() - 8.0;
        }
        let edit_rect = Rect::from_min_max(pos2(rect.left() + 32.0, rect.top()), pos2(right, rect.bottom()));
        let edit = egui::TextEdit::singleline(&mut self.session_filter)
            .id(id)
            .hint_text(
                RichText::new("Find a saved session, or connect to user@host")
                    .size(13.5)
                    .color(theme::TEXT_MUTED()),
            )
            .font(FontId::proportional(13.5))
            .frame(Frame::NONE.inner_margin(Margin::symmetric(0, 8)))
            .align(Align2::LEFT_CENTER)
            .desired_width(edit_rect.width());
        let resp = ui.put(edit_rect, edit);
        let text = self.session_filter.trim().to_owned();
        let matches: Vec<Uuid> = self.matching_sessions(&text).into_iter().take(8).collect();
        let pick = super::sidebar::suggestion_pick(ui, &resp, Id::unique("home-find-pick"), matches.len());
        let (enter, escape) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        if resp.lost_focus() && escape {
            self.session_filter.clear();
        }
        if resp.lost_focus() && enter && !text.is_empty() {
            match (pick, matches.as_slice()) {
                (Some(p), _) if p < matches.len() => self.pending.push(Action::OpenSaved(matches[p])),
                (_, [only]) => self.pending.push(Action::OpenSaved(*only)),
                _ => self.pending.push(Action::QuickConnect(text.clone())),
            }
            self.session_filter.clear();
            return;
        }
        if !self.session_filter.trim().is_empty()
            && let Some(id) = self.session_suggestions(ui, rect, &matches, pick, &text)
        {
            self.pending.push(Action::OpenSaved(id));
            self.session_filter.clear();
        }
    }

    /// Recent sessions as compact cards, `cols` per row.
    fn home_cards(&mut self, ui: &mut Ui, recent: &[(Uuid, String, SessionType)], area: Rect, cols: usize) {
        let cols = cols.max(1);
        let card_w = ((area.width() - (cols - 1) as f32 * CARD_GAP) / cols as f32).floor();
        for (k, (id, name, ty)) in recent.iter().enumerate() {
            let (col, row) = ((k % cols) as f32, (k / cols) as f32);
            let rect = Rect::from_min_size(
                pos2(area.left() + col * (card_w + CARD_GAP), area.top() + row * (CARD_H + CARD_GAP)),
                vec2(card_w, CARD_H),
            );
            let card_id = Id::unique(("home-card", *id));
            let resp = ui.interact(rect, card_id, Sense::click());
            let (hover, _) = hover_active(ui, card_id, resp.hovered(), false);
            let painter = ui.painter();
            let fill = motion::mix(theme::BG_ELEVATED(), theme::BG_HOVER(), hover);
            // On light themes cards barely differ in tone from the page: outline them.
            let stroke = if theme::is_dark() { Stroke::NONE } else { Stroke::new(1.0, theme::BORDER()) };
            painter.rect(rect, theme::RADIUS_CARD, fill, stroke, StrokeKind::Inside);
            let tint = theme::session_tint(*ty);
            let badge = Rect::from_min_size(pos2(rect.left() + 10.0, rect.center().y - 14.0), vec2(28.0, 28.0));
            painter.rect_filled(badge, theme::RADIUS_CONTROL, tint.gamma_multiply(0.14));
            let icon = Rect::from_center_size(badge.center(), vec2(theme::ICON_SMALL, theme::ICON_SMALL));
            paint_icon(painter, crate::icons::for_session(*ty), icon, tint);
            let text_left = badge.right() + 10.0;
            let text_w = rect.right() - 10.0 - text_left;
            let target = self.store.get(*id).map(|s| s.target_label()).unwrap_or_default();
            let name_g = truncated(painter, name, theme::FONT_BODY, theme::TEXT(), text_w);
            let target_g = truncated(painter, &target, theme::FONT_SMALL, theme::TEXT_MUTED(), text_w);
            painter.galley(pos2(text_left, rect.center().y - name_g.size().y + 1.0), name_g, theme::TEXT());
            painter.galley(pos2(text_left, rect.center().y + 1.0), target_g, theme::TEXT_MUTED());
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                self.pending.push(Action::OpenSaved(*id));
            }
            let id = *id;
            resp.context_menu(|ui| {
                super::menu::compact_menu(ui);
                if super::menu::menu_item(ui, Some(Icon::StartTerminal), "Connect", "", true).clicked() {
                    self.pending.push(Action::OpenSaved(id));
                    ui.close();
                }
                if super::menu::menu_item(ui, Some(Icon::Rename), "Edit session…", "", true).clicked() {
                    self.pending.push(Action::EditSession(id));
                    ui.close();
                }
            });
        }
    }

    /// A quiet notice with a title, a detail line and two buttons (or none, while
    /// something is in progress). Returns `Some(true)` when the primary button is
    /// clicked, `Some(false)` for the secondary one.
    fn home_banner(ui: &mut Ui, rect: Rect, key: &str, text: (&str, &str), buttons: Option<(&str, &str)>) -> Option<bool> {
        let painter = ui.painter().clone();
        painter.rect_filled(rect, theme::RADIUS_CARD, theme::BG_SURFACE());
        painter.circle_filled(pos2(rect.left() + 16.0, rect.center().y), 3.0, theme::ACCENT());
        let text_left = rect.left() + 28.0;
        let Some((primary, secondary)) = buttons else {
            let text_w = rect.right() - 14.0 - text_left;
            let title = truncated(&painter, text.0, theme::FONT_BODY, theme::TEXT(), text_w);
            let detail = truncated(&painter, text.1, theme::FONT_SMALL, theme::TEXT_MUTED(), text_w);
            painter.galley(pos2(text_left, rect.center().y - title.size().y + 1.0), title, theme::TEXT());
            painter.galley(pos2(text_left, rect.center().y + 1.0), detail, theme::TEXT_MUTED());
            return None;
        };
        let h = theme::BUTTON_H;
        let second_w = button_width(ui, secondary) - 21.0;
        let first_w = button_width(ui, primary) - 21.0;
        let second = Rect::from_min_size(pos2(rect.right() - 7.0 - second_w, rect.center().y - h / 2.0), vec2(second_w, h));
        let first = Rect::from_min_size(pos2(second.left() - 6.0 - first_w, second.top()), vec2(first_w, h));
        let text_w = first.left() - 12.0 - text_left;
        let title = truncated(&painter, text.0, theme::FONT_BODY, theme::TEXT(), text_w);
        let detail = truncated(&painter, text.1, theme::FONT_SMALL, theme::TEXT_MUTED(), text_w);
        painter.galley(pos2(text_left, rect.center().y - title.size().y + 1.0), title, theme::TEXT());
        painter.galley(pos2(text_left, rect.center().y + 1.0), detail, theme::TEXT_MUTED());
        let mut clicked = None;
        for (r, label, is_primary) in [(first, primary, true), (second, secondary, false)] {
            let button_id = Id::unique(("home-banner", key, label));
            let resp = ui.interact(r, button_id, Sense::click());
            let (hover, _) = hover_active(ui, button_id, resp.hovered(), false);
            let idle = if is_primary { theme::BG_ELEVATED() } else { Color32::TRANSPARENT };
            let fill = motion::mix(idle, theme::BG_HOVER(), hover);
            if fill.a() > 0 {
                painter.rect_filled(r, theme::RADIUS_CONTROL, fill);
            }
            let color = if is_primary { theme::TEXT() } else { theme::TEXT_DIM() };
            painter.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(theme::FONT_BODY), color);
            if resp.clicked() {
                clicked = Some(is_primary);
            }
        }
        clicked
    }

    /// Quiet offer to import the MobaXterm configuration that was found.
    fn home_import_banner(&mut self, ui: &mut Ui, rect: Rect, path: &std::path::Path) {
        let text = ("MobaXterm configuration found", &*path.display().to_string());
        match Self::home_banner(ui, rect, "import", text, Some(("Import sessions", "Dismiss"))) {
            Some(true) => self.pending.push(Action::ImportMoba(Some(path.to_path_buf()))),
            Some(false) => {
                self.moba_ini = None;
                self.settings.mobaxterm_imported = true;
                self.mark_settings_dirty();
            }
            None => {}
        }
    }

    /// The release the update banner is about, if it is shown.
    pub(super) fn update_banner_version(&self) -> Option<String> {
        if self.update_hidden {
            return None;
        }
        self.update_job.as_ref().map(|job| job.version.clone()).or_else(|| self.offered_update())
    }

    /// A newer release is out: its download and install progress, or the offer to
    /// install it (or, where RustXterm can't update itself, its release page).
    fn home_update_banner(&mut self, ui: &mut Ui, rect: Rect, version: &str) {
        use crate::update::Stage;
        let current = env!("CARGO_PKG_VERSION");
        let stage = self.update_job.as_ref().filter(|job| job.version == version).map(|job| job.stage.lock().clone());
        let installs_on_restart = self.update_method.as_ref().is_some_and(|m| m.installs_on_restart());
        let installs_on_exit = self.update_method.as_ref().is_some_and(|m| m.installs_on_exit());
        let can_install = self.update_method.is_some();
        let ctx = ui.ctx().clone();
        match stage {
            Some(Stage::Downloading { received, total }) => {
                let title = format!("Downloading RustXterm {version}…");
                let detail = match total {
                    Some(total) => format!("{} of {}", format_size(received), format_size(total)),
                    None => format_size(received),
                };
                Self::home_banner(ui, rect, "update", (&title, &detail), None);
                // A thin progress line along the bottom edge.
                if let Some(total) = total.filter(|t| *t > 0) {
                    let done = (received as f32 / total as f32).clamp(0.0, 1.0);
                    let track = Rect::from_min_max(pos2(rect.left() + 28.0, rect.bottom() - 5.0), pos2(rect.right() - 14.0, rect.bottom() - 3.0));
                    let painter = ui.painter();
                    painter.rect_filled(track, 1.0, theme::BG_HOVER());
                    painter.rect_filled(Rect::from_min_size(track.min, vec2(track.width() * done, track.height())), 1.0, theme::ACCENT());
                }
            }
            Some(Stage::Ready) => {
                let title = format!("RustXterm {version} is ready");
                let detail = if installs_on_exit {
                    "Restart to use it now, or it installs when you close RustXterm.".to_owned()
                } else if installs_on_restart {
                    "Restart RustXterm to install it.".to_owned()
                } else {
                    "Restart to use it now, or it starts next time.".to_owned()
                };
                match Self::home_banner(ui, rect, "update", (&title, &detail), Some(("Restart now", "Later"))) {
                    Some(true) => self.request_update_restart(&ctx),
                    Some(false) => self.update_hidden = true,
                    None => {}
                }
            }
            Some(Stage::Failed(error)) => {
                let title = format!("Couldn't install RustXterm {version}");
                match Self::home_banner(ui, rect, "update", (&title, &error), Some(("Try again", "Release page"))) {
                    Some(true) => self.start_update(&ctx),
                    Some(false) => self.open_release_page(version),
                    None => {}
                }
            }
            None => {
                let title = format!("RustXterm {version} is available");
                let (detail, primary) = if can_install {
                    (format!("You have {current}."), "Update now")
                } else {
                    (format!("You have {current}. Download it from the release page."), "Download")
                };
                match Self::home_banner(ui, rect, "update", (&title, &detail), Some((primary, "Skip this version"))) {
                    Some(true) if can_install => self.start_update(&ctx),
                    Some(true) => self.open_release_page(version),
                    Some(false) => {
                        self.settings.update_skipped = version.to_owned();
                        self.mark_settings_dirty();
                    }
                    None => {}
                }
            }
        }
    }

    fn open_release_page(&mut self, version: &str) {
        if let Err(e) = crate::util::open_with_default_app(&crate::update::release_url(version)) {
            self.toast_error(format!("Couldn't open the release page: {e}"));
        }
    }

    /// Keyboard shortcut hints at the bottom of the page.
    fn home_shortcuts(painter: &Painter, cx: f32, y: f32, hints: &[(String, &str)]) {
        let hints: Vec<&(String, &str)> = hints.iter().filter(|(k, _)| !k.is_empty()).collect();
        if hints.is_empty() {
            return;
        }
        let font = FontId::proportional(theme::FONT_SMALL);
        let widths: Vec<(f32, f32)> = hints
            .iter()
            .map(|(k, l)| {
                let key = painter.layout_no_wrap((*k).to_owned(), FontId::proportional(10.5), theme::TEXT_MUTED()).size().x + 10.0;
                let label = painter.layout_no_wrap((*l).to_owned(), font.clone(), theme::TEXT_MUTED()).size().x;
                (key, label)
            })
            .collect();
        let total: f32 = widths.iter().map(|(k, l)| k + 6.0 + l).sum::<f32>() + 24.0 * (hints.len() - 1) as f32;
        let mut x = cx - total / 2.0;
        for ((key, label), (kw, lw)) in hints.iter().zip(widths) {
            paint_keycap(painter, pos2(x + kw, y + 8.0), key);
            painter.text(pos2(x + kw + 6.0, y + 8.0), Align2::LEFT_CENTER, *label, font.clone(), theme::TEXT_MUTED());
            x += kw + 6.0 + lw + 24.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_cards_reflow_with_the_column() {
        assert_eq!(card_columns(COLUMN_W), 3);
        assert_eq!(card_columns(462.0), 3, "the narrowest three-column layout");
        assert_eq!(card_columns(450.0), 2);
        assert_eq!(card_columns(320.0), 2, "the narrowest column the page draws");
        assert_eq!(card_columns(150.0), 1);
        assert_eq!(cards_height(0, 3), 0.0, "no reserved row when empty");
        assert_eq!(cards_height(3, 3), CARD_H);
        assert_eq!(cards_height(4, 3), 2.0 * CARD_H + CARD_GAP);
        assert_eq!(cards_height(4, 2), 2.0 * CARD_H + CARD_GAP);
    }
}
