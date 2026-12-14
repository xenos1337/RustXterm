//! Rendering of the file browser: icon toolbar, path box with history, sortable
//! file list, transfers and the sidebar footer. Compact density and quiet motion
//! (DESIGN.md "Heights" and "Motion").

use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Id, Key, Layout, Margin, Modifiers, Painter, Rect, RichText, Sense,
    Stroke, StrokeKind, Ui, UiBuilder,
};
use egui_extras::{Column, TableBuilder};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use super::{Dialog, FileBrowser, SortKey, preview};
use crate::fs::{self, Entry, RemoteFs};
use crate::icons::{self, Icon};
use crate::motion;
use crate::theme;
use crate::util::format_size;

const ROW_H: f32 = theme::ROW_H;
const TRANSFER_H: f32 = ROW_H + 4.0;
const ROW_ICON: f32 = theme::ICON_SMALL;
const TOOL_ICON: f32 = theme::ICON_TOOLBAR;
const TOOL_BTN: f32 = theme::ICON_BUTTON_H;
const FONT: f32 = theme::FONT_BODY;
const FONT_SMALL: f32 = theme::FONT_SMALL;
const RADIUS: f32 = theme::RADIUS_CONTROL as f32;
/// Corner radius of row hover/selection fills.
const ROW_RADIUS: f32 = 4.0;
/// Horizontal padding of list cells; transfers and the footer line up with it.
const PAD_X: f32 = 6.0;
/// Space between an icon and its label.
const GAP: f32 = 6.0;

fn hairline(ui: &Ui) {
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, theme::BORDER()));
}

fn text(s: impl Into<String>, color: Color32) -> RichText {
    RichText::new(s).size(FONT).color(color)
}

/// Secondary text (sizes, dates, owners).
fn small(s: impl Into<String>) -> RichText {
    RichText::new(s).size(FONT_SMALL).color(theme::TEXT_DIM())
}

/// A fill that fades in while `hot` (hover) and towards `BG_ACTIVE` while `on`.
fn ghost_fill(ctx: &egui::Context, id: Id, hot: bool, on: bool) -> (Color32, f32, f32) {
    let h = motion::toggle(ctx, id.with("hover"), hot, motion::FAST);
    let a = motion::toggle(ctx, id.with("on"), on, motion::FAST);
    (motion::mix(theme::BG_HOVER().gamma_multiply(h), theme::BG_ACTIVE(), a), h, a)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Name,
    Size,
    Modified,
    Owner,
    Group,
    Access,
}

impl Col {
    fn title(self) -> &'static str {
        match self {
            Col::Name => "Name",
            Col::Size => "Size (KB)",
            Col::Modified => "Last modified",
            Col::Owner => "Owner",
            Col::Group => "Group",
            Col::Access => "Access",
        }
    }

    fn key(self) -> SortKey {
        match self {
            Col::Name => SortKey::Name,
            Col::Size => SortKey::Size,
            Col::Modified => SortKey::Modified,
            Col::Owner => SortKey::Owner,
            Col::Group => SortKey::Group,
            Col::Access => SortKey::Perms,
        }
    }

    fn column(self, resizable: bool) -> Column {
        let c = match self {
            Col::Name => return Column::remainder().at_least(90.0).clip(true).resizable(false),
            Col::Size => Column::initial(60.0).at_least(36.0),
            Col::Modified => Column::initial(104.0).at_least(56.0),
            Col::Owner | Col::Group => Column::initial(62.0).at_least(32.0),
            Col::Access => Column::initial(70.0).at_least(36.0),
        };
        c.clip(true).resizable(resizable)
    }
}

fn format_mtime(mtime: Option<i64>) -> String {
    match mtime.and_then(|t| chrono::DateTime::from_timestamp(t, 0)) {
        Some(dt) => dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

/// Sizes as MobaXterm shows them: whole KB, rounded up.
fn size_kb(size: u64) -> String {
    let kb = size.div_ceil(1024);
    let digits = kb.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Ghost toolbar button with a line icon; hover and active states fade.
fn icon_button(ui: &mut Ui, icon: Icon, tip: &str, enabled: bool, active: bool) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(TOOL_BTN, TOOL_BTN), sense);
    if ui.is_rect_visible(rect) {
        let (fill, hover, on) = ghost_fill(ui.ctx(), resp.id, enabled && resp.hovered(), active);
        if fill.a() > 0 {
            ui.painter().rect_filled(rect, RADIUS, fill);
        }
        let color = if enabled {
            motion::mix(motion::mix(theme::TEXT_DIM(), theme::TEXT(), hover), theme::ACCENT(), on)
        } else {
            theme::TEXT_MUTED().gamma_multiply(0.6)
        };
        icons::paint_tinted(ui.painter(), icon, Rect::from_center_size(rect.center(), vec2(TOOL_ICON, TOOL_ICON)), color);
    }
    let resp = resp.on_hover_text(tip);
    enabled && resp.clicked()
}

/// Small ghost "×" button (dismiss / cancel).
fn close_glyph(ui: &mut Ui, tip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let (fill, hover, _) = ghost_fill(ui.ctx(), resp.id, resp.hovered(), false);
        if fill.a() > 0 {
            ui.painter().rect_filled(rect, ROW_RADIUS, fill);
        }
        let stroke = Stroke::new(1.25, motion::mix(theme::TEXT_DIM(), theme::TEXT(), hover));
        let c = rect.center();
        ui.painter().line_segment([c + vec2(-3.0, -3.0), c + vec2(3.0, 3.0)], stroke);
        ui.painter().line_segment([c + vec2(-3.0, 3.0), c + vec2(3.0, -3.0)], stroke);
    }
    resp.on_hover_text(tip).clicked()
}

/// The chevron button of the path box.
fn dropdown_button(ui: &mut Ui, height: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let (fill, hover, _) = ghost_fill(ui.ctx(), resp.id, resp.hovered(), false);
        if fill.a() > 0 {
            ui.painter().rect_filled(rect, RADIUS, fill);
        }
        let c = rect.center();
        let chevron = vec![c + vec2(-3.0, -1.5), c + vec2(0.0, 1.5), c + vec2(3.0, -1.5)];
        ui.painter()
            .line(chevron, Stroke::new(1.25, motion::mix(theme::TEXT_DIM(), theme::TEXT(), hover)));
    }
    resp.on_hover_text("Recent folders")
}

/// A full-width footer row (sidebar): hover fill fades, lead glyph at the list's
/// icon position, label at the list's text position.
fn footer_row(ui: &mut Ui, label: &str, tip: &str, paint_lead: impl FnOnce(&Painter, Rect, f32)) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let resp = resp.on_hover_text(tip);
    if ui.is_rect_visible(rect) {
        let (fill, hover, _) = ghost_fill(ui.ctx(), resp.id, resp.hovered(), false);
        if fill.a() > 0 {
            ui.painter().rect_filled(rect.shrink2(vec2(2.0, 0.0)), ROW_RADIUS, fill);
        }
        let lead = Rect::from_center_size(pos2(rect.left() + PAD_X + ROW_ICON / 2.0, rect.center().y), vec2(ROW_ICON, ROW_ICON));
        paint_lead(ui.painter(), lead, hover);
        ui.painter().text(
            pos2(lead.right() + GAP, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(FONT),
            motion::mix(theme::TEXT_DIM(), theme::TEXT(), hover),
        );
    }
    resp
}

impl FileBrowser {
    pub fn ui(&mut self, ui: &mut Ui, show_hidden: bool, compact: bool) {
        let ctx = ui.ctx().clone();
        self.remote_monitoring_toggled = false;
        self.poll(&ctx);
        if let Some(id) = self.drag_id {
            if let Some(t) = self.transfers.iter().find(|t| t.id == id && !t.finished.load(Ordering::Acquire)) {
                if self.dialog.is_none() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                    t.progress.cancel.store(true, Ordering::Relaxed);
                }
            } else {
                self.drag_id = None;
            }
        }

        let Some(fs) = self.fs.clone() else {
            self.placeholder(ui, compact);
            return;
        };
        let show_hidden = self.effective_hidden(show_hidden);

        // Leave the listing usable even in a short pane or with a long queue.
        let queue_height = (ui.available_height() * 0.3).min(5.0 * TRANSFER_H);
        egui::Panel::bottom("fb-bottom")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                hairline(ui);
                ui.add_space(3.0);
                if !self.transfers.is_empty() {
                    // The panel starts at its previous height. Let the scroll area
                    // grow to the cap immediately and shrink to fit shorter queues.
                    egui::ScrollArea::vertical()
                        .id_salt("fb-queue")
                        .min_scrolled_height(queue_height)
                        .max_height(queue_height)
                        .show(ui, |ui| self.transfers_ui(ui));
                }
                if compact {
                    self.footer_ui(ui);
                } else {
                    self.status_line(ui, show_hidden);
                }
                ui.add_space(3.0);
            });

        self.toolbar(ui, &fs, show_hidden, compact, &ctx);
        ui.add_space(2.0);
        self.path_bar(ui, &fs, &ctx);
        ui.add_space(4.0);
        self.messages(ui, &ctx);
        // Table styling stays local to the list.
        ui.scope(|ui| self.table(ui, &fs, show_hidden, compact, &ctx));
        if self.loading {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.dialogs(&ctx);
    }

    fn placeholder(&mut self, ui: &mut Ui, compact: bool) {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            icons::show_tinted(ui, Icon::SidebarSftp, 24.0, theme::TEXT_MUTED());
            ui.add_space(6.0);
            let (title, hint) = if compact {
                ("No SFTP connection", "Open an SSH session to browse remote files here.")
            } else {
                ("Not connected", "The connection log is shown below.")
            };
            ui.label(text(title, theme::TEXT_DIM()));
            ui.label(RichText::new(hint).size(FONT_SMALL).color(theme::TEXT_MUTED()));
        });
    }

    fn toolbar(&mut self, ui: &mut Ui, fs: &Arc<dyn RemoteFs>, show_hidden: bool, compact: bool, ctx: &egui::Context) {
        let caps = fs.caps();
        let one = self.selected.len() == 1;
        let any = !self.selected.is_empty();
        let rename_ok = self.selected.iter().next().is_some_and(|n| {
            let dir = self.entries.iter().any(|e| &e.name == n && e.is_dir && !e.is_link);
            if dir { caps.rename_dirs } else { caps.rename_files }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if icon_button(ui, Icon::ParentDir, "Parent directory (Backspace)", self.cwd != "/", false) {
                let p = fs::parent(&self.cwd);
                self.navigate(p, ctx);
            }
            if icon_button(ui, Icon::Home, "Home directory", true, false) {
                let h = self.home.clone();
                self.navigate(h, ctx);
            }
            let tip = "Download selection\nYou can also drag files and folders to your file manager.";
            if icon_button(ui, Icon::Download, tip, any, false)
                && let Some(dest) = rfd::FileDialog::new().set_title("Download to").pick_folder()
            {
                let names = self.selected_names();
                self.download(names, dest, ctx);
            }
            let tip = "Upload files to the current folder\n(drag & drop files or folders here too)";
            if icon_button(ui, Icon::Upload, tip, true, false)
                && let Some(files) = rfd::FileDialog::new().set_title("Upload files").pick_files()
            {
                let dir = self.cwd.clone();
                self.upload(files, dir, ctx);
            }
            if icon_button(ui, Icon::Refresh, "Refresh (F5)", true, false) {
                self.refresh(ctx);
            }
            if icon_button(ui, Icon::NewFolder, "Create new folder", true, false) {
                self.dialog = Some(Dialog::NewFolder(String::new()));
            }
            if icon_button(ui, Icon::NewFile, "Create new file", true, false) {
                self.dialog = Some(Dialog::NewFile(String::new()));
            }
            if icon_button(ui, Icon::Delete, "Delete selected (Del)", any, false) {
                self.dialog = Some(Dialog::ConfirmDelete(self.selected_names()));
            }
            if icon_button(ui, Icon::Rename, "Rename (F2)", one && rename_ok, false)
                && let Some(n) = self.selected.iter().next().cloned()
            {
                self.dialog = Some(Dialog::Rename { from: n.clone(), to: n });
            }
            if icon_button(ui, Icon::ShowHidden, "Show hidden files", true, show_hidden) {
                self.show_hidden = Some(!show_hidden);
            }
            if !compact {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    crate::ui_kit::input(
                        ui,
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text(RichText::new("Filter").size(FONT).color(theme::TEXT_MUTED()))
                            .font(FontId::proportional(FONT))
                            .desired_width(150.0),
                    );
                });
            }
        });
    }

    fn path_bar(&mut self, ui: &mut Ui, fs: &Arc<dyn RemoteFs>, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let width = (ui.available_width() - 24.0).max(40.0) - 16.0;
            let edit = crate::ui_kit::input(
                ui,
                egui::TextEdit::singleline(&mut self.path_edit)
                    .font(FontId::proportional(FONT))
                    .desired_width(width),
            );
            if self.loading {
                let r = Rect::from_center_size(edit.rect.right_center() - vec2(12.0, 0.0), vec2(11.0, 11.0));
                egui::Spinner::new().size(11.0).color(theme::TEXT_MUTED()).paint_at(ui, r);
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                let input = self.path_edit.clone();
                if !input.trim().is_empty() {
                    self.navigate_input(&input, ctx);
                }
            } else if !edit.has_focus() && !self.loading {
                self.path_edit = fs.display_path(&self.cwd);
            }
            let arrow = dropdown_button(ui, edit.rect.height());
            let row = edit.rect.union(arrow.rect);
            let mut go = None;
            egui::Popup::menu(&arrow)
                .anchor(row)
                .align(egui::RectAlign::BOTTOM_START)
                .width(row.width())
                .show(|ui| {
                    if self.history.is_empty() {
                        ui.label(text("No recent folders", theme::TEXT_MUTED()));
                    }
                    for p in &self.history {
                        if crate::ui_kit::combo_item(ui, *p == self.cwd, fs.display_path(p)).clicked() {
                            go = Some(p.clone());
                            ui.close();
                        }
                    }
                });
            if let Some(p) = go {
                self.navigate(p, ctx);
            }
        });
    }

    fn messages(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let mut dismiss = false;
        if let Some(err) = &self.error {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if close_glyph(ui, "Dismiss") {
                    dismiss = true;
                }
                ui.add(egui::Label::new(text(err, theme::BAD())).wrap());
            });
            ui.add_space(2.0);
        }
        if dismiss {
            self.error = None;
        }
        if let Some((msg, at)) = &self.info && at.elapsed() < Duration::from_secs(4) {
            ui.label(text(msg, theme::GOOD()));
            ui.add_space(2.0);
        }
        // Locally edited files waiting for upload.
        let mut upload_edit: Option<usize> = None;
        let mut dismiss_edit: Option<usize> = None;
        for (i, (local, remote)) in self.edited.iter().enumerate() {
            egui::Frame::new()
                .fill(theme::BG_ELEVATED())
                .inner_margin(6)
                .corner_radius(theme::RADIUS_CARD)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.0, theme::WARN());
                        ui.label(text(
                            format!(
                                "\"{}\" was modified. Upload it to {}?",
                                local.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
                                remote
                            ),
                            theme::TEXT(),
                        ));
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Upload").clicked() {
                            upload_edit = Some(i);
                        }
                        if ui.button("Ignore").clicked() {
                            dismiss_edit = Some(i);
                        }
                    });
                });
            ui.add_space(4.0);
        }
        if let Some(i) = upload_edit {
            let (local, remote) = self.edited.remove(i);
            self.upload_file_to(local, remote, ctx);
        } else if let Some(i) = dismiss_edit {
            self.edited.remove(i);
        }
    }

    /// Transfer rows: progress glides to the real value; finished rows linger,
    /// then fade out while their height collapses.
    fn transfers_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let base = ui.scope_id().with("fb-transfers");
        let mut cancel_idx = None;
        let mut gone_idx = Vec::new();
        for (i, t) in self.transfers.iter().enumerate() {
            let running = !t.finished.load(Ordering::Relaxed);
            let fading = t.finished_at.is_some_and(|f| f.elapsed() >= t.linger());
            let gone = motion::toggle(&ctx, base.with(("gone", t.id)), fading, motion::NORMAL);
            if gone >= 1.0 {
                gone_idx.push(i);
                continue;
            }
            let full_h = if running { TRANSFER_H } else { ROW_H };
            let width = ui.available_width();
            let (slot, _) = ui.allocate_exact_size(vec2(width, full_h * (1.0 - gone)), Sense::hover());
            if !ui.is_rect_visible(slot) {
                continue;
            }
            let mut row = ui.new_child(
                UiBuilder::new()
                    .id_salt(t.id)
                    .max_rect(Rect::from_min_size(slot.min, vec2(width, full_h)))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            row.set_clip_rect(slot.intersect(ui.clip_rect()));
            row.multiply_opacity(1.0 - gone);
            let line = Rect::from_min_size(slot.min, vec2(width, ROW_H));
            let icon = if t.upload { Icon::Upload } else { Icon::Download };
            let p = row.painter().clone();
            let lead = Rect::from_center_size(pos2(line.left() + PAD_X + ROW_ICON / 2.0, line.center().y), vec2(ROW_ICON, ROW_ICON));
            icons::paint_tinted(&p, icon, lead, theme::TEXT_DIM());
            let label_x = lead.right() + GAP;
            let error = t.error.lock().clone();
            let total = t.total.load(Ordering::Relaxed);
            let done = t.progress.done.load(Ordering::Relaxed);
            let mut right = line.right() - PAD_X;
            if running {
                let close = Rect::from_center_size(pos2(right - 8.0, line.center().y), vec2(16.0, 16.0));
                if row.scope_builder(UiBuilder::new().max_rect(close), |ui| close_glyph(ui, "Cancel")).inner {
                    cancel_idx = Some(i);
                }
                right = close.left() - 6.0;
                let amount = if total > 0 {
                    format!("{} / {}", format_size(done), format_size(total))
                } else {
                    format_size(done)
                };
                let g = p.layout_no_wrap(amount, FontId::proportional(FONT_SMALL), theme::TEXT_MUTED());
                let pos = pos2(right - g.size().x, line.center().y - g.size().y / 2.0);
                right = pos.x - 8.0;
                p.galley(pos, g, theme::TEXT_MUTED());
            }
            let (label, color) = match &error {
                Some(err) => (format!("{}: {err}", t.name), theme::BAD()),
                None if running => (t.name.clone(), theme::TEXT()),
                None => (format!("{}  ✓", t.name), theme::TEXT_DIM()),
            };
            let g = p.layout(
                label,
                FontId::proportional(FONT),
                color,
                f32::INFINITY,
            );
            let clip = Rect::from_x_y_ranges(label_x..=right.max(label_x), line.y_range());
            p.with_clip_rect(clip)
                .galley(pos2(label_x, line.center().y - g.size().y / 2.0), g, color);
            if running {
                // Thin bar under the label that glides towards the real value.
                let frac = if total > 0 { (done as f32 / total as f32).min(1.0) } else { 0.0 };
                let shown = motion::follow(&ctx, base.with(("progress", t.id)), frac, motion::NORMAL);
                let track = Rect::from_min_max(
                    pos2(label_x, line.bottom() - 1.0),
                    pos2(line.right() - PAD_X, line.bottom() + 1.0),
                );
                p.rect_filled(track, 1.0, theme::BG_ELEVATED());
                if shown > 0.0 {
                    let fill = Rect::from_min_max(track.min, pos2(track.left() + track.width() * shown, track.bottom()));
                    p.rect_filled(fill, 1.0, theme::ACCENT());
                }
            }
        }
        if let Some(i) = cancel_idx {
            self.transfers[i].progress.cancel.store(true, Ordering::Relaxed);
        }
        for i in gone_idx.into_iter().rev() {
            self.transfers.remove(i);
        }
    }

    fn footer_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let on = self.follow_terminal_folder;
        let id = ui.scope_id().with("fb-follow");
        let follow = footer_row(ui, "Follow terminal folder", "Show the folder the terminal is in", |p, lead, hover| {
            // Checkbox that fills with the accent colour.
            let t = motion::toggle(&ctx, id, on, motion::FAST);
            let b = Rect::from_center_size(lead.center(), vec2(12.0, 12.0));
            let border = motion::mix(motion::mix(theme::TEXT_MUTED(), theme::TEXT_DIM(), hover), theme::ACCENT(), t);
            p.rect(b, 3.0, theme::ACCENT().gamma_multiply(t), Stroke::new(1.0, border), StrokeKind::Inside);
            if t > 0.0 {
                let c = b.center();
                let check = vec![c + vec2(-3.0, 0.0), c + vec2(-1.0, 2.5), c + vec2(3.0, -2.5)];
                p.line(check, Stroke::new(1.5, theme::ON_ACCENT().gamma_multiply(t)));
            }
        });
        if follow.clicked() {
            self.follow_terminal_folder = !self.follow_terminal_folder;
            if self.follow_terminal_folder {
                self.hint_pending = self.terminal_hint.is_some();
            }
        }
        let active = self.remote_monitoring_active;
        let id = ui.scope_id().with("fb-monitoring");
        let monitor = footer_row(
            ui,
            "Remote monitoring",
            "Show CPU, memory, network and disk usage of the server in the status bar",
            |p, lead, hover| {
                let t = motion::toggle(&ctx, id, active, motion::FAST);
                let color = motion::mix(motion::mix(theme::TEXT_DIM(), theme::TEXT(), hover), theme::ACCENT(), t);
                icons::paint_tinted(p, Icon::RemoteMonitoring, lead, color);
            },
        );
        if monitor.clicked() {
            self.remote_monitoring_toggled = true;
        }
    }

    fn status_line(&mut self, ui: &mut Ui, show_hidden: bool) {
        let visible = self
            .entries
            .iter()
            .filter(|e| show_hidden || !is_hidden(e))
            .count();
        let selected: Vec<&Entry> = self.entries.iter().filter(|e| self.selected.contains(&e.name)).collect();
        let mut line = format!("{visible} item(s)");
        if !selected.is_empty() {
            let bytes: u64 = selected.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
            line.push_str(&format!(", {} selected ({})", selected.len(), format_size(bytes)));
        }
        ui.horizontal(|ui| {
            ui.add_space(PAD_X);
            ui.label(RichText::new(line).size(FONT_SMALL).color(theme::TEXT_MUTED()));
        });
    }

    fn visible_entries(&self, show_hidden: bool) -> Vec<Entry> {
        let filter = self.filter.to_lowercase();
        self.entries
            .iter()
            .filter(|e| show_hidden || !is_hidden(e))
            .filter(|e| filter.is_empty() || e.name.to_lowercase().contains(&filter))
            .cloned()
            .collect()
    }

    fn table(&mut self, ui: &mut Ui, fs: &Arc<dyn RemoteFs>, show_hidden: bool, compact: bool, ctx: &egui::Context) {
        let caps = fs.caps();
        let visible = self.visible_entries(show_hidden);
        let width = ui.available_width();
        let has_perms = self.entries.iter().any(|e| !e.perms.is_empty());
        let mut cols = vec![Col::Name, Col::Size];
        if !compact || width > 320.0 {
            cols.push(Col::Modified);
        }
        if caps.ownership && (!compact || width > 450.0) {
            cols.push(Col::Owner);
            cols.push(Col::Group);
        }
        if has_perms && (!compact || width > 530.0) {
            cols.push(Col::Access);
        }

        // Drag & drop upload; the drop target highlight fades.
        let drop_rect = ui.available_rect_before_wrap();
        let (hovering_files, dropped) = ui.input(|i| {
            let over = self.dialog.is_none() && i.pointer.latest_pos().is_none_or(|p| drop_rect.contains(p));
            (
                over && !i.raw.hovered_files.is_empty(),
                if over {
                    i.raw
                        .dropped_files
                        .iter()
                        .map(|f| f.path().to_path_buf())
                        .filter(|p| !p.as_os_str().is_empty())
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                },
            )
        });
        if !dropped.is_empty() {
            let dir = self.cwd.clone();
            self.upload(dropped, dir, ctx);
        }

        let table_id = ui.scope_id().with("fb-rows");
        // A different folder fades in (opacity only).
        let listing_alpha = motion::fade_in(motion::appear(ctx, table_id.with(("listing", self.listing_gen)), motion::NORMAL));

        let mut navigate_to: Option<String> = None;
        let mut open_file: Option<String> = None;
        let mut edit_file: Option<String> = None;
        let mut drag_row = None;
        let mut new_sort: Option<SortKey> = None;
        let mut ctx_download: Option<Vec<String>> = None;
        let mut copy_text: Option<String> = None;
        let mut take_focus = false;
        let modifiers = ui.input(|i| i.modifiers);
        let show_parent = self.cwd != "/";
        let offset = usize::from(show_parent);
        let list = ui.interact(drop_rect, table_id, Sense::focusable_noninteractive());
        let scroll_to = self.shortcuts(ui, &list, &visible, &mut navigate_to, &mut open_file);
        let sort = self.sort;
        let mut header_line = Rect::NOTHING;

        {
            let t = &mut ui.visuals_mut().table;
            t.header_fill = Color32::TRANSPARENT;
            t.header_stroke = Stroke::NONE;
            t.row_stroke = Stroke::NONE;
            t.column_stroke = Stroke::NONE;
            t.outer_stroke = Stroke::NONE;
            // Column resize lines only appear while hovered or dragged.
            t.resize_stroke = Some(Stroke::NONE);
            t.striped = false;
        }
        ui.spacing_mut().item_spacing = vec2(GAP, 0.0);

        let mut table = TableBuilder::new(ui)
            .id_salt("fb-table")
            .striped(false)
            .resizable(!compact)
            .sense(Sense::click_and_drag())
            .auto_shrink([false, true])
            .min_scrolled_height(0.0)
            .max_scroll_height(f32::INFINITY)
            .cell_margin(Margin::symmetric(PAD_X as i8, 0))
            .cell_layout(Layout::left_to_right(Align::Center));
        if let Some(index) = scroll_to {
            table = table.scroll_to_row(index + offset, None);
        }
        for c in &cols {
            table = table.column(c.column(!compact));
        }
        table
            .header(ROW_H, |mut header| {
                for c in &cols {
                    let (rect, resp) = header.col(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let active = sort.0 == c.key();
                        let color = if active { theme::TEXT_DIM() } else { theme::TEXT_MUTED() };
                        ui.add(
                            egui::Label::new(RichText::new(c.title()).size(FONT_SMALL).color(color))
                                .truncate()
                                .selectable(false),
                        );
                        if active {
                            // Small sort chevron.
                            let (r, _) = ui.allocate_exact_size(vec2(7.0, 7.0), Sense::hover());
                            let (y0, y1) = if sort.1 { (1.5, -1.5) } else { (-1.5, 1.5) };
                            let pts = vec![
                                r.center() + vec2(-2.5, y0),
                                r.center() + vec2(0.0, y1),
                                r.center() + vec2(2.5, y0),
                            ];
                            ui.painter().line(pts, Stroke::new(1.25, theme::ACCENT()));
                        }
                    });
                    header_line = header_line.union(rect);
                    if resp.clicked() {
                        new_sort = Some(c.key());
                    }
                }
            })
            .body(|mut body| {
                if listing_alpha < 1.0 {
                    body.ui_mut().multiply_opacity(listing_alpha);
                }
                let clip = body.ui_mut().clip_rect();
                // Hover/selection fill behind a whole row (only visible rows run this).
                let row_bg = |ui: &Ui, id: Id, selected: bool| {
                    let rect = Rect::from_x_y_ranges(clip.x_range(), ui.max_rect().y_range());
                    let shown = rect.intersect(clip);
                    let hovered = shown.is_positive() && ui.ctx().rect_contains_pointer(ui.layer_id(), shown);
                    let (fill, _, _) = ghost_fill(ui.ctx(), id, hovered, selected);
                    if fill.a() > 0 {
                        let mut p = Painter::new(ui.ctx().clone(), ui.layer_id(), clip);
                        p.set_opacity(ui.opacity());
                        p.rect_filled(rect.shrink2(vec2(2.0, 0.0)), ROW_RADIUS, fill);
                    }
                };
                body.rows(ROW_H, visible.len() + offset, |mut row| {
                    row.set_hovered(false);
                    let idx = row.index();
                    if show_parent && idx == 0 {
                        for (k, _) in cols.iter().enumerate() {
                            row.col(|ui| {
                                if k == 0 {
                                    row_bg(ui, table_id.with("parent-row"), false);
                                    icons::show_tinted(ui, Icon::ParentDir, ROW_ICON, theme::TEXT_DIM());
                                    ui.add(egui::Label::new(text("..", theme::TEXT_DIM())).selectable(false));
                                }
                            });
                        }
                        if row.response().double_clicked() {
                            navigate_to = Some(fs::parent(&self.cwd));
                        }
                        return;
                    }
                    let e = &visible[idx - offset];
                    let selected = self.selected.contains(&e.name);
                    let image = preview::is_image(e);
                    let mut preview_icon = Rect::NOTHING;
                    for c in &cols {
                        row.col(|ui| match c {
                            Col::Name => {
                                row_bg(ui, table_id.with(("row", &e.name)), selected);
                                let (r, icon) = ui.allocate_exact_size(vec2(ROW_ICON, ROW_ICON), Sense::hover());
                                let hidden = is_hidden(e);
                                let mut tint = if hidden { theme::TEXT_MUTED() } else { theme::TEXT_DIM() };
                                let glyph = if e.is_dir { Icon::Folder } else if image { Icon::FileImage } else { Icon::FileGeneric };
                                if image {
                                    preview_icon = r;
                                    if icon.hovered() {
                                        tint = theme::ACCENT();
                                    }
                                    icon.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Preview image (Space)");
                                }
                                icons::paint_tinted(ui.painter(), glyph, r, tint);
                                if e.is_link {
                                    // Link badge: a small accent dot on the icon.
                                    ui.painter().circle(
                                        r.right_bottom() - vec2(1.5, 1.5),
                                        2.0,
                                        theme::ACCENT(),
                                        Stroke::new(1.0, theme::BG_SURFACE()),
                                    );
                                }
                                let color = if hidden { theme::TEXT_DIM() } else { theme::TEXT() };
                                let label = ui.add(egui::Label::new(text(&e.name, color)).truncate().selectable(false));
                                if e.is_link {
                                    label.on_hover_text("Symbolic link");
                                }
                            }
                            Col::Size => {
                                if !e.is_dir {
                                    ui.add(egui::Label::new(small(size_kb(e.size))).selectable(false))
                                        .on_hover_text(format!("{} bytes", e.size));
                                }
                            }
                            Col::Modified => {
                                ui.add(egui::Label::new(small(format_mtime(e.mtime))).selectable(false));
                            }
                            Col::Owner => {
                                ui.add(egui::Label::new(small(&e.owner)).truncate().selectable(false));
                            }
                            Col::Group => {
                                ui.add(egui::Label::new(small(&e.group)).truncate().selectable(false));
                            }
                            Col::Access => {
                                ui.add(egui::Label::new(small(&e.perms).monospace()).selectable(false));
                            }
                        });
                    }
                    let resp = row.response();
                    if resp.drag_started_by(egui::PointerButton::Primary) && self.dialog.is_none() {
                        drag_row = Some(idx - offset);
                    }
                    if resp.clicked() || resp.secondary_clicked() {
                        take_focus = true;
                    }
                    if resp.clicked() {
                        if modifiers.command {
                            if !self.selected.remove(&e.name) {
                                self.selected.insert(e.name.clone());
                            }
                        } else if modifiers.shift {
                            if let Some(a) = self.anchor.as_ref().and_then(|a| visible.iter().position(|v| &v.name == a)) {
                                let b = idx - offset;
                                let (lo, hi) = (a.min(b), a.max(b));
                                self.selected.clear();
                                for v in &visible[lo..=hi] {
                                    self.selected.insert(v.name.clone());
                                }
                            }
                        } else {
                            self.selected.clear();
                            self.selected.insert(e.name.clone());
                            if resp.interact_pointer_pos().is_some_and(|p| preview_icon.contains(p)) {
                                open_file = Some(e.name.clone());
                            }
                        }
                        if !modifiers.shift {
                            self.anchor = Some(e.name.clone());
                        }
                    }
                    if resp.double_clicked() {
                        if e.is_dir {
                            navigate_to = Some(fs::join(&self.cwd, &e.name));
                        } else {
                            open_file = Some(e.name.clone());
                        }
                    }
                    let name = e.name.clone();
                    let is_dir = e.is_dir;
                    resp.context_menu(|ui| {
                        if !self.selected.contains(&name) {
                            self.selected.clear();
                            self.selected.insert(name.clone());
                        }
                        let many = self.selected.len() > 1;
                        if is_dir {
                            if ui.button("Open folder").clicked() {
                                navigate_to = Some(fs::join(&self.cwd, &name));
                                ui.close();
                            }
                        } else {
                            if image && ui.button("Preview image").clicked() {
                                open_file = Some(name.clone());
                                ui.close();
                            }
                            if ui.button("Open / edit").clicked() {
                                edit_file = Some(name.clone());
                                ui.close();
                            }
                        }
                        if ui.button("Download…").clicked() {
                            ctx_download = Some(self.selected.iter().cloned().collect());
                            ui.close();
                        }
                        let rename_ok = if is_dir { caps.rename_dirs } else { caps.rename_files };
                        if ui.add_enabled(!many && rename_ok, egui::Button::new("Rename…")).clicked() {
                            self.dialog = Some(Dialog::Rename { from: name.clone(), to: name.clone() });
                            ui.close();
                        }
                        if ui.button("Delete…").clicked() {
                            self.dialog = Some(Dialog::ConfirmDelete(self.selected.iter().cloned().collect()));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Copy path").clicked() {
                            let paths: Vec<String> = self.selected.iter().map(|n| fs::join(&self.cwd, n)).collect();
                            copy_text = Some(paths.join("\n"));
                            ui.close();
                        }
                        if ui.button("Copy name").clicked() {
                            copy_text = Some(self.selected.iter().cloned().collect::<Vec<_>>().join("\n"));
                            ui.close();
                        }
                    });
                });
            });

        if header_line.is_positive() {
            ui.painter()
                .hline(header_line.x_range(), header_line.bottom(), Stroke::new(1.0, theme::BORDER()));
        }

        // The empty space below the rows: deselect on click, folder context menu.
        let rest = ui.available_rect_before_wrap();
        if rest.height() > 0.0 {
            let bg = ui.allocate_rect(rest, Sense::click());
            if bg.clicked() {
                self.selected.clear();
                take_focus = true;
            }
            bg.context_menu(|ui| {
                if ui.button("Upload files…").clicked() {
                    if let Some(files) = rfd::FileDialog::new().set_title("Upload files").pick_files() {
                        let dir = self.cwd.clone();
                        self.upload(files, dir, ctx);
                    }
                    ui.close();
                }
                if ui.button("Upload a folder…").clicked() {
                    if let Some(folder) = rfd::FileDialog::new().set_title("Upload folder").pick_folder() {
                        let dir = self.cwd.clone();
                        self.upload(vec![folder], dir, ctx);
                    }
                    ui.close();
                }
                ui.separator();
                if ui.button("New folder…").clicked() {
                    self.dialog = Some(Dialog::NewFolder(String::new()));
                    ui.close();
                }
                if ui.button("New file…").clicked() {
                    self.dialog = Some(Dialog::NewFile(String::new()));
                    ui.close();
                }
                if ui.button("Refresh").clicked() {
                    self.refresh(ctx);
                    ui.close();
                }
                if ui.button("Copy current path").clicked() {
                    copy_text = Some(fs.display_path(&self.cwd));
                    ui.close();
                }
            });
        }

        let drop_t = motion::toggle(ctx, table_id.with("drop"), hovering_files, motion::NORMAL);
        if drop_t > 0.0 {
            ui.painter().rect(
                drop_rect.shrink(2.0),
                theme::RADIUS_CARD as f32,
                theme::ACCENT().gamma_multiply(0.08 * drop_t),
                Stroke::new(1.5, theme::ACCENT().gamma_multiply(drop_t)),
                StrokeKind::Inside,
            );
            ui.painter().text(
                drop_rect.center(),
                Align2::CENTER_CENTER,
                "Drop files to upload",
                FontId::proportional(14.0),
                theme::ACCENT().gamma_multiply(drop_t),
            );
        }

        if let Some(index) = drag_row {
            self.drag_out(&visible, index, ctx);
            take_focus = true;
        }
        if take_focus {
            list.request_focus();
        }

        if let Some(key) = new_sort {
            self.sort = if self.sort.0 == key { (key, !self.sort.1) } else { (key, true) };
            self.sort_entries();
        }
        if let Some(p) = navigate_to {
            self.navigate(p, ctx);
        }
        if let Some(name) = open_file {
            if let Some(viewer) = preview::Preview::new(fs, &self.cwd, &visible, &name, ctx) {
                self.dialog = Some(Dialog::Preview(Box::new(viewer)));
            } else {
                edit_file = Some(name);
            }
        }
        if let Some(name) = edit_file {
            self.open_remote_file(name, ctx);
        }
        if let Some(names) = ctx_download
            && let Some(dest) = rfd::FileDialog::new().set_title("Download to").pick_folder()
        {
            self.download(names, dest, ctx);
        }
        if let Some(t) = copy_text {
            ctx.copy_text(t);
        }
    }

    /// Step past the selected range in display order. With no visible selection,
    /// Down starts at the first entry and Up starts at the last.
    fn step_selection(&mut self, visible: &[Entry], down: bool) -> Option<usize> {
        let last = visible.len().checked_sub(1)?;
        let selected = |e: &Entry| self.selected.contains(&e.name);
        let index = if down {
            visible.iter().rposition(selected).map_or(0, |i| (i + 1).min(last))
        } else {
            visible.iter().position(selected).map_or(last, |i| i.saturating_sub(1))
        };
        let name = &visible[index].name;
        self.selected.clear();
        self.selected.insert(name.clone());
        self.anchor = Some(name.clone());
        Some(index)
    }

    /// Handle keys before building the table so it can scroll to the new selection.
    fn shortcuts(
        &mut self,
        ui: &Ui,
        list: &egui::Response,
        visible: &[Entry],
        navigate_to: &mut Option<String>,
        open_file: &mut Option<String>,
    ) -> Option<usize> {
        let ctx = ui.ctx();
        if self.dialog.is_some() || egui::Popup::is_any_open(ctx) || !ui.is_enabled()
            || !ui.memory(|m| m.allows_interaction(ui.layer_id()))
        {
            return None;
        }
        if !list.has_focus() && (ctx.memory(|m| m.focused().is_some()) || !ui.rect_contains_pointer(list.rect)) {
            return None;
        }
        let mut scroll_to = None;
        let (enter, space, back, delete, f2, f5, all) = ui.input_mut(|i| {
            // Preserve the order of repeated keys and leave modified arrows alone.
            i.events.retain(|event| {
                if let egui::Event::Key { key, pressed: true, modifiers, .. } = event
                    && matches!(key, Key::ArrowUp | Key::ArrowDown)
                    && !modifiers.any()
                {
                    scroll_to = self.step_selection(visible, *key == Key::ArrowDown);
                    return false;
                }
                true
            });
            (
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Space),
                i.consume_key(Modifiers::NONE, Key::Backspace),
                i.consume_key(Modifiers::NONE, Key::Delete),
                i.consume_key(Modifiers::NONE, Key::F2),
                i.consume_key(Modifiers::NONE, Key::F5),
                i.consume_key(Modifiers::COMMAND, Key::A),
            )
        });
        if scroll_to.is_some() {
            list.request_focus();
            // egui also schedules directional focus movement before widgets see input.
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        if back && self.cwd != "/" {
            *navigate_to = Some(fs::parent(&self.cwd));
        }
        if f5 {
            self.refresh(ctx);
        }
        if all {
            self.selected = visible.iter().map(|e| e.name.clone()).collect();
        }
        if delete && !self.selected.is_empty() {
            self.dialog = Some(Dialog::ConfirmDelete(self.selected_names()));
        }
        if f2 && self.selected.len() == 1 && let Some(n) = self.selected.iter().next().cloned() {
            self.dialog = Some(Dialog::Rename { from: n.clone(), to: n });
        }
        if (enter || space) && self.selected.len() == 1
            && let Some(e) = self.selected.iter().next().and_then(|n| visible.iter().find(|e| &e.name == n))
            && (enter || preview::is_image(e))
        {
            if e.is_dir {
                *navigate_to = Some(fs::join(&self.cwd, &e.name));
            } else {
                *open_file = Some(e.name.clone());
            }
        }
        scroll_to
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        use crate::dialogs::{modal, widgets};
        /// Work a confirmed dialog asks for, run once the dialog borrow ends.
        type DeferredAction = Box<dyn FnOnce(&mut FileBrowser, &egui::Context)>;
        let mut action: Option<DeferredAction> = None;
        // `Some(true)`: confirmed, `Some(false)`: cancelled, `None`: still open.
        let answer = match &mut self.dialog {
            None => return,
            Some(Dialog::Preview(viewer)) => viewer.show(ctx).then_some(false),
            Some(Dialog::NewFolder(name)) => {
                let answer = modal::prompt(ctx, "fb-new-folder", "New folder", "Folder name", name, "Create");
                if answer == Some(true) && !name.trim().is_empty() {
                    let n = name.trim().to_owned();
                    action = Some(Box::new(move |b, c| b.mkdir(n, c)));
                }
                answer.filter(|ok| !*ok || !name.trim().is_empty())
            }
            Some(Dialog::NewFile(name)) => {
                let answer = modal::prompt(ctx, "fb-new-file", "New file", "File name", name, "Create");
                if answer == Some(true) && !name.trim().is_empty() {
                    let n = name.trim().to_owned();
                    action = Some(Box::new(move |b, c| b.new_file(n, c)));
                }
                answer.filter(|ok| !*ok || !name.trim().is_empty())
            }
            Some(Dialog::Rename { from, to }) => {
                let label = format!("New name for \"{from}\"");
                let answer = modal::prompt(ctx, "fb-rename", "Rename", &label, to, "Rename");
                if answer == Some(true) && !to.trim().is_empty() && to.trim() != from {
                    let (a, b) = (from.clone(), to.trim().to_owned());
                    action = Some(Box::new(move |s, c| s.rename(a, b, c)));
                }
                answer.filter(|ok| !*ok || !to.trim().is_empty())
            }
            Some(Dialog::ConfirmDelete(names)) => {
                let dirs = names
                    .iter()
                    .filter(|n| self.entries.iter().any(|e| &e.name == *n && e.is_dir))
                    .count();
                let text = format!(
                    "Permanently delete {} item(s){}?",
                    names.len(),
                    if dirs > 0 { " (folders are deleted with everything inside)" } else { "" }
                );
                let size = modal::Size::Fit(420.0);
                let shown = modal::show(ctx, "fb-delete", "Delete", size, modal::Backdrop::Cancels, |ui, frame| {
                    ui.label(RichText::new(text).color(theme::TEXT()));
                    for n in names.iter().take(8) {
                        ui.label(RichText::new(format!("•  {n}")).size(theme::FONT_SMALL).color(theme::TEXT_DIM()));
                    }
                    if names.len() > 8 {
                        let more = format!("…and {} more", names.len() - 8);
                        ui.label(RichText::new(more).size(theme::FONT_SMALL).color(theme::TEXT_MUTED()));
                    }
                    let mut result = None;
                    widgets::footer(ui, |ui| {
                        let cancel = widgets::cancel_button(ui);
                        if cancel.clicked() {
                            result = Some(false);
                        }
                        let delete = widgets::danger_button(ui, "Delete");
                        if frame.first {
                            delete.request_focus();
                        }
                        let enter = !frame.first && ui.input(|i| i.key_pressed(Key::Enter)) && !cancel.has_focus();
                        if delete.clicked() || enter {
                            result = Some(true);
                        }
                    });
                    result
                });
                let answer = if shown.cancelled { Some(false) } else { shown.inner };
                if answer == Some(true) {
                    let n = names.clone();
                    action = Some(Box::new(move |s, c| s.delete(n, c)));
                }
                answer
            }
        };
        if answer.is_some() {
            self.dialog = None;
        }
        if let Some(a) = action {
            a(self, ctx);
        }
    }

    /// One of the browser's dialogs is open.
    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }
}
fn is_hidden(e: &Entry) -> bool {
    e.hidden || e.name.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::test_util::key;
    use egui::Event;

    #[test]
    fn sizes_in_kb() {
        assert_eq!(size_kb(0), "0");
        assert_eq!(size_kb(1), "1");
        assert_eq!(size_kb(1024), "1");
        assert_eq!(size_kb(1025), "2");
        assert_eq!(size_kb(36 * 1024), "36");
        assert_eq!(size_kb(5 * 1024 * 1024 * 1024), "5 242 880");
    }

    fn browser() -> (egui::Context, FileBrowser) {
        let ctx = egui::Context::default();
        // Avoid a background directory listing replacing the synthetic entries.
        let mut b = FileBrowser {
            fs: Some(Arc::new(crate::fs::local::LocalFs)),
            cwd: "/".into(),
            ..Default::default()
        };
        b.entries = vec![
            Entry {
                name: "dir".into(),
                is_dir: true,
                ..Default::default()
            },
            Entry {
                name: ".hidden".into(),
                size: 10,
                mtime: Some(0),
                ..Default::default()
            },
        ];
        (ctx, b)
    }

    /// Return the visible portions of painted labels in a small browser pane.
    fn render(ctx: &egui::Context, b: &mut FileBrowser, compact: bool, events: Vec<Event>) -> Vec<(String, Rect)> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 360.0))),
            events,
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| b.ui(ui, false, compact));
        let labels = out.shapes.iter()
            .filter_map(|s| {
                let egui::Shape::Text(t) = &s.shape else { return None };
                let rect = t.galley.rect.translate(t.pos.to_vec2()).intersect(s.clip_rect);
                rect.is_positive().then(|| (t.galley.text().to_owned(), rect))
            })
            .collect();
        out.drop_without_applying_deltas();
        labels
    }

    fn click(pos: egui::Pos2) -> Vec<Event> {
        let button = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        vec![Event::PointerMoved(pos), button(true), button(false)]
    }

    #[test]
    fn transfer_queue_scrolls_without_covering_the_listing() {
        for compact in [false, true] {
            let (ctx, mut b) = browser();
            for n in 0..80 {
                b.new_transfer(format!("parcel-{n}"), false, 512);
            }
            for _ in 0..15 {
                render(&ctx, &mut b, compact, vec![]);
            }
            let labels = render(&ctx, &mut b, compact, vec![]);
            let first = labels.iter().find(|(s, _)| s == "parcel-0").unwrap().1;
            assert!(first.top() > 180.0);
            assert!(labels.iter().any(|(s, r)| s == "dir" && r.bottom() < first.top()));
            assert!(!labels.iter().any(|(s, _)| s == "parcel-79"));

            let wheel = Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -3000.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            };
            render(&ctx, &mut b, compact, vec![Event::PointerMoved(first.center()), wheel]);
            for _ in 0..30 {
                render(&ctx, &mut b, compact, vec![]);
            }
            let labels = render(&ctx, &mut b, compact, vec![]);
            assert!(labels.iter().any(|(s, _)| s == "parcel-79"));
            assert!(labels.iter().any(|(s, _)| s == "dir"));
            assert_eq!(b.active_transfers(), 80);
        }
    }

    #[test]
    fn arrows_follow_visible_rows_and_scroll_after_a_click() {
        let (ctx, mut b) = browser();
        b.cwd = "/sample".into();
        b.filter = "note".into();
        b.entries.extend((0..40).rev().map(|n| Entry { name: format!("note-{n}"), ..Default::default() }));
        b.entries.insert(3, Entry { name: ".note".into(), ..Default::default() });
        b.entries.insert(4, Entry { name: "skip".into(), ..Default::default() });
        for _ in 0..15 {
            render(&ctx, &mut b, false, vec![]);
        }
        let labels = render(&ctx, &mut b, false, vec![]);
        let pos = labels.iter().find(|(s, _)| s == "note-39").unwrap().1.center();
        render(&ctx, &mut b, false, click(pos));
        assert!(b.selected.contains("note-39"));
        render(&ctx, &mut b, false, vec![Event::PointerGone, key(Key::ArrowDown)]);
        assert_eq!(b.selected_names(), ["note-38"]);
        assert_eq!(b.anchor.as_deref(), Some("note-38"));
        render(&ctx, &mut b, false, vec![key(Key::ArrowUp), key(Key::ArrowUp)]);
        assert_eq!(b.selected_names(), ["note-39"]);
        render(&ctx, &mut b, false, vec![key(Key::ArrowDown); 45]);
        assert_eq!(b.selected_names(), ["note-0"]);
        for _ in 0..30 {
            render(&ctx, &mut b, false, vec![]);
        }
        let labels = render(&ctx, &mut b, false, vec![]);
        assert!(labels.iter().any(|(s, _)| s == "note-0"));
    }

    #[test]
    fn hovering_the_listing_does_not_take_arrows_from_the_filter() {
        let (ctx, mut b) = browser();
        b.filter = "di".into();
        for _ in 0..15 {
            render(&ctx, &mut b, false, vec![]);
        }
        let labels = render(&ctx, &mut b, false, vec![]);
        let center = |name| labels.iter().find(|(s, _)| s == name).unwrap().1.center();
        render(&ctx, &mut b, false, click(center("di")));
        assert!(ctx.memory(|m| m.focused().is_some()));
        render(&ctx, &mut b, false, vec![Event::PointerMoved(center("dir")), key(Key::ArrowDown)]);
        assert!(b.selected.is_empty());
    }

    /// Run one frame; returns whether egui asked for an immediate repaint.
    fn frame(ctx: &egui::Context, b: &mut FileBrowser, compact: bool, time: f64) -> bool {
        let input = egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| b.ui(ui, false, compact));
        out.textures_delta.clear();
        out.viewport_output
            .values()
            .any(|v| v.repaint_delay < Duration::from_millis(50))
    }

    #[test]
    fn renders_without_panicking() {
        let (ctx, mut b) = browser();
        for compact in [true, false] {
            frame(&ctx, &mut b, compact, 0.0);
        }
        assert!(!b.remote_monitoring_toggled);
    }

    #[test]
    fn idle_browser_stops_repainting() {
        let mut t = 0.0;
        for compact in [true, false] {
            let (ctx, mut b) = browser();
            // The first frames may animate (the listing fades in) ...
            for _ in 0..30 {
                frame(&ctx, &mut b, compact, t);
                t += 0.05;
            }
            // ... but once settled, an idle browser asks for no further frames.
            assert!(!frame(&ctx, &mut b, compact, t), "idle browser keeps repainting (compact: {compact})");
        }
    }

    #[test]
    fn finished_transfers_fade_out_and_disappear() {
        let (ctx, mut b) = browser();
        let tr = b.new_transfer("x.bin".into(), false, 10);
        tr.complete(None);
        let mut t = 0.0;
        frame(&ctx, &mut b, true, t);
        assert_eq!(b.transfers.len(), 1);
        // Pretend it finished long ago: it fades out over a few frames, then is gone.
        b.transfers[0].finished_at = Some(std::time::Instant::now() - Duration::from_secs(5));
        for _ in 0..20 {
            t += 0.05;
            frame(&ctx, &mut b, true, t);
        }
        assert!(b.transfers.is_empty());
    }
}
