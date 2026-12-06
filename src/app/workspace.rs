//! The central area: single terminal, split views, the MultiExec grid, and the
//! file browser for file-only sessions.

use super::*;
use crate::motion;
use egui::pos2;
use egui::text::{LayoutJob, TextFormat, TextWrapping};

/// Gap between terminal panes (split view and MultiExec grid).
const PANE_GAP: f32 = 4.0;
/// Title strip above each split-view / MultiExec pane.
const PANE_HEADER_H: f32 = 22.0;
/// Thin MultiExec banner above the panes.
const MULTIEXEC_BANNER_H: f32 = 28.0;
/// Compact buttons inside the banner.
const BANNER_BUTTON_H: f32 = 24.0;
/// Icons in pane headers, the banner and its buttons (DESIGN.md: 14px in rows).
const CHROME_ICON: f32 = 14.0;
/// Smallest MultiExec pane (header + terminal); more panes are paginated.
const MULTIEXEC_MIN_PANE: egui::Vec2 = vec2(240.0, 120.0);

/// Columns × rows used to tile `n` MultiExec panes, like MobaXterm: 2 side by side,
/// 3–4 in 2×2, 5–6 in 3×2, 7–9 in 3×3, then the smallest near-square grid.
fn multiexec_grid(n: usize) -> (usize, usize) {
    match n {
        0 | 1 => (1, 1),
        2 => (2, 1),
        3 | 4 => (2, 2),
        5 | 6 => (3, 2),
        7..=9 => (3, 3),
        _ => {
            let cols = (n as f32).sqrt().ceil() as usize;
            (cols, n.div_ceil(cols))
        }
    }
}

/// The first `n` cells (row by row) of a `cols` × `rows` grid filling `area`.
fn grid_rects(area: Rect, cols: usize, rows: usize, n: usize) -> Vec<Rect> {
    let (cols, rows) = (cols.max(1), rows.max(1));
    let w = ((area.width() - PANE_GAP * (cols - 1) as f32) / cols as f32).floor();
    let h = ((area.height() - PANE_GAP * (rows - 1) as f32) / rows as f32).floor();
    (0..n.min(cols * rows))
        .map(|k| {
            let (c, r) = ((k % cols) as f32, (k / cols) as f32);
            Rect::from_min_size(area.min + vec2(c * (w + PANE_GAP), r * (h + PANE_GAP)), vec2(w, h))
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonKind {
    /// Transparent, fill on hover.
    Ghost,
    /// `BG_ELEVATED` fill.
    Secondary,
}

/// UI text font (12px in the compact theme).
fn body_font(ui: &Ui) -> FontId {
    egui::TextStyle::Body.resolve(ui.style())
}

/// Compact chrome button (DESIGN.md: ghost / secondary, 6px radius); hover fades.
fn chrome_button(ui: &mut Ui, icon: Option<crate::icons::Icon>, label: &str, kind: ButtonKind, enabled: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), body_font(ui), theme::TEXT());
    let icon_w = if icon.is_some() { CHROME_ICON + 6.0 } else { 0.0 };
    let pad = if label.chars().count() <= 1 { 8.0 } else { 10.0 };
    let size = vec2(pad * 2.0 + icon_w + galley.size().x, BANNER_BUTTON_H);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hovered = enabled && resp.hovered();
    let idle_fill = match kind {
        ButtonKind::Secondary => theme::BG_ELEVATED(),
        ButtonKind::Ghost => Color32::TRANSPARENT,
    };
    let idle_text = match (enabled, kind) {
        (false, _) => theme::TEXT_MUTED(),
        (true, ButtonKind::Secondary) => theme::TEXT(),
        (true, ButtonKind::Ghost) => theme::TEXT_DIM(),
    };
    let ctx = ui.ctx().clone();
    let fill = motion::fade_color(&ctx, resp.id.with("fill"), hovered, idle_fill, theme::BG_HOVER());
    let color = motion::fade_color(&ctx, resp.id.with("text"), hovered, idle_text, theme::TEXT());
    let painter = ui.painter();
    painter.rect_filled(rect, theme::RADIUS_CONTROL, fill);
    let mut x = rect.left() + pad;
    if let Some(icon) = icon {
        let r = Rect::from_center_size(pos2(x + CHROME_ICON / 2.0, rect.center().y), egui::Vec2::splat(CHROME_ICON));
        crate::icons::paint_tinted(painter, icon, r, color);
        x += icon_w;
    }
    painter.galley_with_override_text_color(pos2(x, rect.center().y - galley.size().y / 2.0), galley, color);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

impl RustXtermApp {
    pub(super) fn show_terminal_tab(&mut self, ui: &mut Ui, idx: usize) {
        let font_generation = self.font_generation;
        let multiexec = self.multiexec;
        let Self {
            tabs,
            settings,
            clipboard,
            pending,
            last_term_size,
            active,
            ..
        } = self;
        let tab = &mut tabs[idx];
        let tab_id = tab.id;
        let Some(t) = tab.term_mut() else {
            return;
        };
        // Excluded terminals neither send nor receive MultiExec input.
        let broadcast = multiexec && !t.multiexec_excluded && !t.sftp_only;
        let ended = matches!(t.status.lock().state, ConnState::Disconnected(_));
        let params = ViewParams {
            settings,
            font_size: t.session.font_size.unwrap_or(settings.font_size),
            font_generation,
            ended,
            border: None,
        };
        let mut out = None;
        if t.sftp_only {
            let show_hidden = settings.sftp_show_hidden;
            egui::Panel::bottom(Id::unique(("sftp-log", tab_id)))
                .resizable(true)
                .default_size(150.0)
                .size_range(60.0..=500.0)
                .show(ui, |ui| {
                    out = Some(view::show(
                        ui,
                        Id::unique(("term", tab_id)),
                        &mut t.terminal,
                        &mut t.view,
                        &params,
                        clipboard,
                    ));
                });
            egui::CentralPanel::default()
                .frame(Frame::new().fill(theme::BG_BASE()).inner_margin(Margin::same(8)))
                .show(ui, |ui| {
                    t.sftp.ui(ui, show_hidden, false);
                });
        } else {
            out = Some(view::show(
                ui,
                Id::unique(("term", tab_id)),
                &mut t.terminal,
                &mut t.view,
                &params,
                clipboard,
            ));
            if idx == *active {
                *last_term_size = Some((t.terminal.size.cols, t.terminal.size.rows));
            }
        }
        let Some(out) = out else { return };
        // Mouse/focus reports belong to this terminal only (never MultiExec-broadcast).
        if !out.local.is_empty() {
            t.terminal.send_input(out.local.clone());
        }
        if !out.input.is_empty() {
            t.terminal.send_input(out.input.clone());
            if broadcast {
                pending.push(Action::Broadcast {
                    from: tab_id,
                    bytes: out.input,
                });
            }
        }
        if let Some(text) = out.paste {
            if settings.warn_multiline_paste && text.contains('\n') {
                self.modal = Some(Modal::ConfirmPaste { tab: tab_id, text });
            } else {
                pending.push(Action::Paste { tab: tab_id, text });
            }
        }
        match out.ended_key {
            Some(EndedKey::Close) => pending.push(Action::CloseTab(tab_id)),
            Some(EndedKey::Restart) => pending.push(Action::RestartTab(tab_id)),
            Some(EndedKey::Save) => pending.push(Action::SaveOutput(tab_id)),
            None => {}
        }
        match out.action {
            Some(MenuAction::SaveOutput) => pending.push(Action::SaveOutput(tab_id)),
            Some(MenuAction::ToggleLogging) => pending.push(Action::ToggleLogging(tab_id)),
            Some(MenuAction::ToggleHighlight) => pending.push(Action::ToggleHighlight),
            None => {}
        }
        if out.interacted && *active != idx {
            pending.push(Action::Activate(tab_id));
        }
        if let Some(url) = out.open_url {
            // Links come from remote output (incl. OSC 8 hyperlinks): only open web URLs,
            // never arbitrary protocol handlers or local files.
            let lower = url.to_ascii_lowercase();
            let safe = ["http://", "https://", "ftp://"].iter().any(|s| lower.starts_with(s))
                && !url.chars().any(|c| c.is_control() || c.is_whitespace());
            if safe {
                let _ = open_with_default_app(&url);
            }
        }
        if out.zoom_steps != 0 {
            // Tabs with their own font size zoom on their own.
            match t.session.font_size.as_mut() {
                Some(size) => *size = (*size + out.zoom_steps as f32).clamp(6.0, 48.0),
                None => self.zoom_font(out.zoom_steps),
            }
        }
    }

    pub(super) fn split_rects(rect: Rect, mode: SplitMode, n: usize) -> Vec<Rect> {
        let gap = PANE_GAP;
        match (mode, n) {
            (_, 0) | (_, 1) | (SplitMode::Single, _) => vec![rect],
            (SplitMode::Vertical, _) => {
                let w = ((rect.width() - gap) / 2.0).floor();
                vec![
                    Rect::from_min_size(rect.min, vec2(w, rect.height())),
                    Rect::from_min_max(rect.min + vec2(w + gap, 0.0), rect.max),
                ]
            }
            (SplitMode::Horizontal, _) => {
                let h = ((rect.height() - gap) / 2.0).floor();
                vec![
                    Rect::from_min_size(rect.min, vec2(rect.width(), h)),
                    Rect::from_min_max(rect.min + vec2(0.0, h + gap), rect.max),
                ]
            }
            (SplitMode::Grid, 2) => Self::split_rects(rect, SplitMode::Vertical, 2),
            (SplitMode::Grid, n) => grid_rects(rect, 2, 2, n.min(4)),
        }
    }

    /// Tabs that get a pane in split view / MultiExec (terminals, not SFTP browsers).
    fn terminal_tabs(&self) -> Vec<usize> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.term().is_some_and(|t| !t.sftp_only))
            .map(|(i, _)| i)
            .collect()
    }

    /// React to MultiExec being switched on or off (toolbar, menu, banner, ...).
    fn sync_multiexec(&mut self) {
        if self.multiexec == self.multiexec_shown {
            return;
        }
        self.multiexec_shown = self.multiexec;
        if self.multiexec {
            // The grid only shows terminals: make one of them the active tab.
            let in_grid = self.active_term().is_some_and(|t| !t.sftp_only);
            if !in_grid && let Some(&idx) = self.terminal_tabs().first() {
                self.active = idx;
            }
        }
        self.refocus_active();
    }

    /// Paste the clipboard into every terminal taking part in MultiExec.
    pub(super) fn multi_paste(&mut self) {
        let Some(text) = self.clipboard.get() else {
            return;
        };
        let takes_part = |t: &Tab| {
            t.term().is_some_and(|t| {
                !t.sftp_only && !t.multiexec_excluded && matches!(t.status.lock().state, ConnState::Connected)
            })
        };
        // Paste into one participant; Action::Paste broadcasts it (encoded per target).
        let source = self
            .tabs
            .get(self.active)
            .filter(|t| takes_part(t))
            .or_else(|| self.tabs.iter().find(|t| takes_part(t)))
            .map(|t| t.id);
        if let Some(tab) = source {
            if self.settings.warn_multiline_paste && text.contains('\n') {
                self.modal = Some(Modal::ConfirmPaste { tab, text });
            } else {
                self.pending.push(Action::Paste { tab, text });
            }
        }
        self.refocus_active();
    }

    fn multiexec_banner(&mut self, ui: &mut Ui, rect: Rect, page: usize, pages: usize, prev: Option<u64>, next: Option<u64>) {
        // Fades in when the mode turns on. Only opacity: the banner has its full
        // height from the first frame, so the terminals are resized just once.
        let opacity = motion::fade_in(motion::appear(ui.ctx(), Id::unique("multiexec-banner"), motion::NORMAL));
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, theme::WARN().gamma_multiply(0.10 * opacity));
        painter.hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0, theme::WARN().gamma_multiply(0.35 * opacity)),
        );
        let (mut paste, mut exit, mut goto) = (false, false, None);
        let paste_keys = self.keymap.label(crate::keybinds::Command::MultiExecPaste);
        let paste_hint = if paste_keys.is_empty() { String::new() } else { format!(" (use {paste_keys} to paste)") };
        ui.scope_builder(
            UiBuilder::new()
                .id_salt("multiexec-banner")
                .max_rect(rect.shrink2(vec2(8.0, 0.0)))
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.shrink_clip_rect(rect);
                ui.multiply_opacity(opacity);
                ui.spacing_mut().item_spacing.x = 4.0;
                exit = chrome_button(
                    ui,
                    Some(crate::icons::Icon::Close),
                    "Exit multi-execution mode",
                    ButtonKind::Secondary,
                    true,
                )
                .on_hover_text("Leave MultiExec: keys go to the focused terminal only")
                .clicked();
                paste = chrome_button(ui, None, "Multi-paste", ButtonKind::Ghost, true)
                    .on_hover_text(format!("Paste the clipboard into all terminals that are not excluded{paste_hint}"))
                    .clicked();
                if pages > 1 {
                    ui.add_space(4.0);
                    if chrome_button(ui, None, "›", ButtonKind::Ghost, next.is_some()).on_hover_text("Next terminals").clicked() {
                        goto = next;
                    }
                    let font = body_font(ui);
                    ui.label(RichText::new(format!("{}/{}", page + 1, pages)).font(font).color(theme::TEXT_MUTED()));
                    if chrome_button(ui, None, "‹", ButtonKind::Ghost, prev.is_some()).on_hover_text("Previous terminals").clicked() {
                        goto = prev;
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    crate::icons::show_tinted(ui, crate::icons::Icon::MultiExec, CHROME_ICON, theme::WARN());
                    let font = body_font(ui);
                    let mut job = LayoutJob::default();
                    job.append("Multi-execution mode:", 0.0, TextFormat::simple(font.clone(), theme::WARN()));
                    job.append(
                        &format!(" commands are typed to all terminals{paste_hint}"),
                        0.0,
                        TextFormat::simple(font, theme::TEXT_DIM()),
                    );
                    job.wrap = TextWrapping::truncate_at_width(ui.available_width().max(10.0));
                    let galley = ui.painter().layout_job(job);
                    let (r, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
                    ui.painter().galley(r.min, galley, theme::TEXT());
                });
            },
        );
        if paste {
            self.multi_paste();
        }
        if exit {
            self.multiexec = false;
            ui.ctx().request_repaint();
        }
        if let Some(id) = goto {
            self.pending.push(Action::Activate(id));
        }
    }

    /// Thin strip above a pane: session icon + title, and in MultiExec the
    /// "exclude" checkbox. Clicking it activates the tab.
    fn pane_header(&mut self, ui: &mut Ui, rect: Rect, idx: usize, active: bool, multiexec: bool) {
        let tab = &self.tabs[idx];
        let id = tab.id;
        let title = tab.title();
        let icon = tab.term().map(|t| {
            let ty = t.session.session_type();
            (crate::icons::for_session(ty), crate::icons::session_tint(ty))
        });
        let ctx = ui.ctx().clone();
        let resp = ui.interact(rect, Id::unique(("pane-header", id)), Sense::click());
        let hot = resp.hovered() && !active;
        let fill = motion::fade_color(&ctx, resp.id.with("fill"), hot, theme::BG_SURFACE(), theme::BG_HOVER());
        ui.painter().rect_filled(rect, 0.0, fill);
        let mut changed = false;
        ui.scope_builder(
            UiBuilder::new()
                .id_salt(("pane-header-ui", id))
                .max_rect(rect.shrink2(vec2(8.0, 0.0)))
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.shrink_clip_rect(rect);
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().interact_size.y = PANE_HEADER_H - 4.0;
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                let font = body_font(ui);
                let mut excluded = false;
                if multiexec && let Some(t) = self.tabs[idx].term_mut() {
                    let color = motion::fade_color(
                        &ctx,
                        Id::unique(("pane-exclude", id)),
                        t.multiexec_excluded,
                        theme::TEXT_MUTED(),
                        theme::WARN(),
                    );
                    changed = crate::ui_kit::checkbox(ui, &mut t.multiexec_excluded, RichText::new("Exclude").font(font.clone()).color(color))
                        .on_hover_text(format!(
                            "Exclude \"{title}\" from MultiExec mode: it neither receives nor sends typed input"
                        ))
                        .changed();
                    excluded = t.multiexec_excluded;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if let Some((icon, tint)) = icon {
                        crate::icons::show_tinted(ui, icon, CHROME_ICON, tint);
                    }
                    let color = if excluded {
                        theme::TEXT_MUTED()
                    } else if active {
                        theme::TEXT()
                    } else {
                        theme::TEXT_DIM()
                    };
                    let mut job = LayoutJob::simple_singleline(title.clone(), font, color);
                    job.wrap = TextWrapping::truncate_at_width(ui.available_width().max(10.0));
                    let galley = ui.painter().layout_job(job);
                    let (r, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
                    ui.painter().galley(r.min, galley, color);
                });
            },
        );
        if changed {
            // The click took keyboard focus away from the terminals.
            self.refocus_active();
        } else if resp.clicked() && !active {
            self.pending.push(Action::Activate(id));
        }
    }

    /// A header + terminal pane (split view and MultiExec). The active pane gets a
    /// 1px accent outline, the others a hairline so same-tone terminals stay apart.
    /// `veil` (0..1) covers the pane with the window background while a page fades in.
    fn terminal_pane(&mut self, ui: &mut Ui, idx: usize, rect: Rect, multiexec: bool, veil: f32) {
        let tab_id = self.tabs[idx].id;
        let active = idx == self.active;
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), PANE_HEADER_H));
        self.pane_header(ui, header, idx, active, multiexec);
        let body = Rect::from_min_max(pos2(rect.left(), header.bottom()), rect.max);
        ui.scope_builder(UiBuilder::new().id_salt(("pane", tab_id)).max_rect(body), |ui| {
            self.show_terminal_tab(ui, idx)
        });
        let outline = motion::fade_color(ui.ctx(), Id::unique(("pane-outline", tab_id)), active, theme::BORDER(), theme::ACCENT());
        ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, outline), StrokeKind::Inside);
        if veil > 0.0 {
            ui.painter().rect_filled(rect, 0.0, theme::BG_BASE().gamma_multiply(veil));
        }
    }

    /// MobaXterm's multi-execution mode: banner instead of the tab strip, and every
    /// terminal tiled in a grid (paginated when the panes would get too small).
    fn multiexec_view(&mut self, ui: &mut Ui, terminals: &[usize]) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let banner = Rect::from_min_size(full.min, vec2(full.width(), MULTIEXEC_BANNER_H));
        let area = Rect::from_min_max(
            pos2(full.left() + PANE_GAP, banner.bottom() + PANE_GAP),
            pos2(full.right() - PANE_GAP, full.bottom() - PANE_GAP),
        );
        let fit = |len: f32, min: f32| (((len + PANE_GAP) / (min + PANE_GAP)).floor() as usize).max(1);
        let (max_cols, max_rows) = (fit(area.width(), MULTIEXEC_MIN_PANE.x), fit(area.height(), MULTIEXEC_MIN_PANE.y));
        let per_page = max_cols * max_rows;
        let pages = terminals.len().div_ceil(per_page).max(1);
        let page = terminals.iter().position(|i| *i == self.active).unwrap_or(0) / per_page;
        let first_of = |p: usize| terminals.get(p * per_page).map(|i| self.tabs[*i].id);
        let prev = page.checked_sub(1).and_then(first_of);
        let next = first_of(page + 1);
        self.multiexec_banner(ui, banner, page, pages, prev, next);

        let shown = &terminals[page * per_page..((page + 1) * per_page).min(terminals.len())];
        let (mut cols, mut rows) = multiexec_grid(shown.len());
        if cols > max_cols {
            cols = max_cols;
            rows = shown.len().div_ceil(cols);
        }
        if rows > max_rows {
            rows = max_rows;
            cols = shown.len().div_ceil(rows);
        }
        // Switching pages fades the new page in (opacity only). The page after the
        // last one is tracked too, so a page that appears later fades in as well.
        let mut veil = 0.0;
        for p in 0..=pages {
            let shown_t = motion::toggle(ui.ctx(), Id::unique(("multiexec-page", p)), p == page, motion::NORMAL);
            if p == page {
                veil = 1.0 - shown_t;
            }
        }
        for (&idx, rect) in shown.iter().zip(grid_rects(area, cols, rows, shown.len())) {
            self.terminal_pane(ui, idx, rect, true, veil);
        }
    }

    /// Split view: the page of terminal tabs that contains the active one.
    fn split_view(&mut self, ui: &mut Ui, terminals: &[usize]) {
        let n = self.split.panes();
        let pos = terminals.iter().position(|i| *i == self.active).unwrap_or(0);
        let page_start = (pos / n) * n;
        let shown: Vec<usize> = terminals.iter().skip(page_start).take(n).copied().collect();
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let area = full.shrink(PANE_GAP);
        for (idx, rect) in shown.iter().copied().zip(Self::split_rects(area, self.split, shown.len())) {
            self.terminal_pane(ui, idx, rect, false, 0.0);
        }
    }

    pub(super) fn central(&mut self, ui: &mut Ui) {
        self.sync_multiexec();
        egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::BG_BASE()))
            .show(ui, |ui| {
                let terminals = self.terminal_tabs();
                if self.multiexec && !terminals.is_empty() {
                    self.multiexec_view(ui, &terminals);
                    return;
                }
                if self.active_term().is_none() {
                    Frame::new().fill(theme::BG_BASE()).show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.home_ui(ui);
                    });
                    return;
                }
                let active_sftp_only = self.active_term().is_some_and(|t| t.sftp_only);
                if self.split == SplitMode::Single || terminals.len() < 2 || active_sftp_only {
                    let idx = self.active;
                    if !active_sftp_only {
                        // MobaXterm's per-session status/monitoring bar under the terminal.
                        egui::Panel::bottom("session-status-bar")
                            .frame(Frame::NONE)
                            .resizable(false)
                            .show_separator_line(false)
                            .min_size(0.0)
                            .show(ui, |ui| self.session_status_bar(ui, idx));
                    }
                    self.show_terminal_tab(ui, idx);
                    return;
                }
                self.split_view(ui, &terminals);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiexec_grid_matches_mobaxterm() {
        assert_eq!(multiexec_grid(1), (1, 1));
        assert_eq!(multiexec_grid(2), (2, 1));
        assert_eq!(multiexec_grid(3), (2, 2));
        assert_eq!(multiexec_grid(4), (2, 2));
        assert_eq!(multiexec_grid(6), (3, 2));
        assert_eq!(multiexec_grid(9), (3, 3));
        for n in 1..40 {
            let (c, r) = multiexec_grid(n);
            assert!(c * r >= n, "{n} panes do not fit in {c}x{r}");
        }
    }

    #[test]
    fn grid_rects_tile_without_overlap() {
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(1000.0, 600.0));
        let rects = grid_rects(area, 2, 2, 3);
        assert_eq!(rects.len(), 3);
        for (i, a) in rects.iter().enumerate() {
            assert!(area.contains_rect(*a));
            for b in &rects[i + 1..] {
                assert!(!a.intersects(b.shrink(0.5)));
            }
        }
        assert_eq!(rects[2].min, pos2(10.0, rects[0].max.y + PANE_GAP));
    }

    #[test]
    fn split_rects_cover_each_mode() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(801.0, 601.0));
        assert_eq!(RustXtermApp::split_rects(area, SplitMode::Single, 3), vec![area]);
        for (mode, n, want) in [
            (SplitMode::Vertical, 2, 2),
            (SplitMode::Horizontal, 2, 2),
            (SplitMode::Grid, 2, 2),
            (SplitMode::Grid, 3, 3),
            (SplitMode::Grid, 4, 4),
        ] {
            let rects = RustXtermApp::split_rects(area, mode, n);
            assert_eq!(rects.len(), want, "{mode:?} with {n} panes");
            assert!(rects.iter().all(|r| area.contains_rect(*r) && r.width() > 300.0 && r.height() > 250.0));
        }
    }
}
